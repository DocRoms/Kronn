//! KT-1492 — storage, resolution (narrowest explicit setting wins) and journal.
use super::*;
use crate::db::migrations;
use crate::models::TrustWithdrawal;

fn connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrations::run(&connection).unwrap();
    connection
}

fn set(conn: &Connection, scope: TrustScope, id: Option<&str>, level: TrustLevel) {
    set_level(conn, scope, id, level, "Romu").unwrap();
}

#[test]
fn the_default_is_standard_and_not_explicit() {
    let conn = connection();
    let trust = effective(&conn, &TrustOrigin::room("room")).unwrap();
    assert_eq!(trust.level, TrustLevel::Standard);
    assert_eq!(trust.source, TrustScope::Instance);
    assert!(!trust.explicit);
}

#[test]
fn the_instance_level_is_the_default_for_every_room_and_workflow() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    for origin in [
        TrustOrigin::room("room"),
        TrustOrigin::workflow("wf"),
        TrustOrigin::default(),
    ] {
        let trust = effective(&conn, &origin).unwrap();
        assert_eq!(trust.level, TrustLevel::Trusted);
        assert_eq!(trust.source, TrustScope::Instance);
        assert!(trust.explicit);
    }
}

#[test]
fn a_workflow_overrides_the_instance_and_a_room_overrides_both() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Full);
    let origin = TrustOrigin {
        discussion_ids: vec!["room".into()],
        workflow_id: Some("wf".into()),
        ..TrustOrigin::default()
    };
    let by_workflow = effective(&conn, &origin).unwrap();
    assert_eq!(
        (by_workflow.level, by_workflow.source),
        (TrustLevel::Full, TrustScope::Workflow)
    );
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    let by_room = effective(&conn, &origin).unwrap();
    assert_eq!(
        (by_room.level, by_room.source, by_room.source_id.as_deref()),
        (TrustLevel::Trusted, TrustScope::Room, Some("room"))
    );
}

#[test]
fn an_explicit_standard_on_a_room_beats_a_wider_instance() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Standard);
    let trust = effective(&conn, &TrustOrigin::room("room")).unwrap();
    assert_eq!(trust.level, TrustLevel::Standard);
    assert!(grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "x",
        None,
        None
    )
    .unwrap()
    .is_none());
    // Another room still follows the instance.
    assert_eq!(
        effective(&conn, &TrustOrigin::room("other")).unwrap().level,
        TrustLevel::Full
    );
}

#[test]
fn clearing_a_scope_makes_it_inherit_again() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Full);
    assert!(clear_level(&conn, TrustScope::Room, Some("room"), "Romu").unwrap());
    assert!(!clear_level(&conn, TrustScope::Room, Some("room"), "Romu").unwrap());
    assert_eq!(
        effective(&conn, &TrustOrigin::room("room")).unwrap().level,
        TrustLevel::Trusted
    );
}

#[test]
fn a_run_resolves_the_level_of_its_workflow() {
    let conn = connection();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
         VALUES ('wf', 'wf', '{}', '[]', ?1, ?1)",
        [&now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, started_at) \
         VALUES ('run', 'wf', 'Running', ?1)",
        [&now],
    )
    .unwrap();
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Trusted);
    let origin = TrustOrigin {
        workflow_run_id: Some("run".into()),
        ..TrustOrigin::default()
    };
    let trust = effective(&conn, &origin).unwrap();
    assert_eq!(
        (trust.level, trust.source, trust.source_id.as_deref()),
        (TrustLevel::Trusted, TrustScope::Workflow, Some("wf"))
    );
}

#[test]
fn rooms_that_disagree_resolve_to_the_lowest_level() {
    let conn = connection();
    set(&conn, TrustScope::Room, Some("a"), TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("b"), TrustLevel::Trusted);
    let origin = TrustOrigin {
        discussion_ids: vec!["a".into(), "b".into()],
        ..TrustOrigin::default()
    };
    assert_eq!(
        effective(&conn, &origin).unwrap().level,
        TrustLevel::Trusted
    );
}

/// DoD 2: every approval kind is granted at its minimum level and journalled
/// as "granted by trust level X"; below it nothing is granted or journalled.
#[test]
fn each_approval_kind_is_granted_at_its_level_and_journalled() {
    for approval in TrustApproval::ALL {
        let minimum = policy::minimum_level(approval);
        let conn = connection();
        let origin = TrustOrigin::room("room");

        set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
        assert!(grant(&conn, &origin, approval, "subject", None, None)
            .unwrap()
            .is_none());
        let grants_before = grants_logged(&conn);

        if minimum == TrustLevel::Full {
            set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
            assert!(
                grant(&conn, &origin, approval, "subject", None, None)
                    .unwrap()
                    .is_none(),
                "{approval:?} must still ask under Trusted"
            );
        }
        assert_eq!(
            grants_logged(&conn),
            grants_before,
            "{approval:?}: a refusal is not journalled"
        );

        set(&conn, TrustScope::Instance, None, minimum);
        let trust = grant(&conn, &origin, approval, "the subject", Some("p1"), None)
            .unwrap()
            .unwrap_or_else(|| panic!("{approval:?} must be granted from {minimum:?}"));
        assert_eq!(trust.level, minimum);

        let entry = audit_entries(&conn, 50)
            .unwrap()
            .into_iter()
            .find(|entry| entry.event == "grant")
            .unwrap_or_else(|| panic!("{approval:?} must be journalled"));
        assert_eq!(entry.approval, Some(approval));
        assert_eq!(entry.level, minimum);
        assert_eq!(entry.subject, "the subject");
        assert_eq!(entry.discussion_id.as_deref(), Some("room"));
        assert_eq!(entry.project_id.as_deref(), Some("p1"));
        assert!(
            entry
                .detail
                .starts_with(&format!("granted by trust level {}", minimum.as_str())),
            "{}",
            entry.detail
        );
    }
}

fn grants_logged(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM trust_audit_log WHERE event = 'grant'",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn a_setting_change_is_journalled_with_who_and_what_it_replaced() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
    let entries = audit_entries(&conn, 10).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.event == "setting"));
    assert_eq!(entries[0].level, TrustLevel::Standard);
    assert!(
        entries[0].detail.contains("by Romu; was trusted"),
        "{}",
        entries[0].detail
    );
}

#[test]
fn the_journal_survives_deleting_the_room_it_names() {
    let conn = connection();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO discussions(id, title, created_at, updated_at) VALUES ('room', 'room', ?1, ?1)",
        [&now],
    )
    .unwrap();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "x",
        None,
        None,
    )
    .unwrap();
    conn.execute("DELETE FROM discussions WHERE id = 'room'", [])
        .unwrap();
    assert_eq!(grants_logged(&conn), 1);
}

#[test]
fn a_gate_fails_closed_when_the_setting_cannot_be_read() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    conn.execute_batch("DROP TABLE trust_settings").unwrap();
    // A launch that names a room: one naming nothing is refused before any read.
    assert!(grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "x",
        None,
        None
    )
    .is_err());
}

// ── D: lowering a level withdraws what it granted ─────────────────────────

fn quick_exec_row(conn: &Connection, id: &str, approved: bool, by_trust: bool) {
    use crate::models::{CollectQuickExecOutputFormat, QuickExec};
    crate::db::quick_execs::insert_quick_exec(
        conn,
        &QuickExec {
            id: id.into(),
            name: format!("exec {id}"),
            icon: "x".into(),
            description: String::new(),
            project_id: None,
            command: "aws".into(),
            args: vec!["s3".into(), "ls".into(), "{{bucket}}".into()],
            timeout_secs: 30,
            output_format: CollectQuickExecOutputFormat::Json,
            variables: vec![],
            pinned: false,
            unmodelled_args_approved: approved.then_some(true),
            agent_written: Some(true),
            approved_by_trust: by_trust.then_some(true),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        },
    )
    .unwrap();
}

fn approved(conn: &Connection, id: &str) -> (Option<bool>, Option<bool>) {
    let row = crate::db::quick_execs::get_quick_exec(conn, id)
        .unwrap()
        .unwrap();
    (row.unmodelled_args_approved, row.approved_by_trust)
}

fn withdrawn_logged(conn: &Connection) -> Vec<crate::models::TrustAuditEntry> {
    audit_entries(conn, 100)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.event == "withdrawn")
        .collect()
}

#[test]
fn the_journal_keeps_the_granted_name_and_the_reason_for_a_withdrawal() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    let object = TrustObject::quick_exec("qe1");
    grant_named(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "English subject",
        Some("Mesures « A »"),
        None,
        Some(object.clone()),
    )
    .unwrap();
    let reason = TrustWithdrawal::BinaryBlocked {
        binary: "curl".into(),
    };
    assert_eq!(
        withdraw_object(&conn, &object, "English reason", reason.clone()).unwrap(),
        1
    );
    let rows = audit_entries(&conn, 2).unwrap();
    assert_eq!(rows[0].withdrawal.as_ref(), Some(&reason));
    assert_eq!(rows[1].withdrawal, None);
    assert_eq!(rows[0].detail, "withdrawn: English reason");
    for row in rows {
        assert!(!row.active);
        assert_eq!(row.grant_name.as_deref(), Some("Mesures « A »"));
    }
}

#[test]
fn a_grant_names_its_object_and_stays_active_until_withdrawn() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "Quick Exec « exec qe1 »",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();
    let entry = audit_entries(&conn, 10)
        .unwrap()
        .into_iter()
        .find(|entry| entry.event == "grant")
        .unwrap();
    assert_eq!(entry.object_kind.as_deref(), Some("quick_exec"));
    assert_eq!(entry.object_id.as_deref(), Some("qe1"));
    assert!(entry.active);
    assert_eq!(entry.source, TrustScope::Instance);
}

#[test]
fn lowering_the_level_takes_back_the_quick_exec_approval_and_the_journal_lists_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant_named(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "Quick Exec « exec qe1 »",
        Some("exec qe1"),
        Some("p1"),
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();
    assert_eq!(approved(&conn, "qe1"), (Some(true), Some(true)));

    let withdrawn = set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();

    assert_eq!(withdrawn.len(), 1);
    assert_eq!(withdrawn[0].kind, "quick_exec");
    assert_eq!(withdrawn[0].id, "qe1");
    assert_eq!(
        approved(&conn, "qe1"),
        (None, None),
        "the line waits for a human again"
    );
    let journal = withdrawn_logged(&conn);
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].object_id.as_deref(), Some("qe1"));
    assert_eq!(journal[0].approval, Some(TrustApproval::QuickExecLine));
    assert!(!journal[0].active);
    assert!(
        journal[0].detail.contains("withdrawn by Romu"),
        "{}",
        journal[0].detail
    );
    assert_eq!(journal[0].grant_name.as_deref(), Some("exec qe1"));
    assert_eq!(
        journal[0].withdrawal,
        Some(TrustWithdrawal::Level {
            by: Some("Romu".into()),
            level: TrustLevel::Standard,
            source: TrustScope::Instance,
        })
    );
    // The grant itself is no longer active: a second lowering finds nothing.
    assert!(set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Standard,
        "Romu"
    )
    .unwrap()
    .is_empty());
    assert_eq!(withdrawn_logged(&conn).len(), 1);
}

#[test]
fn a_line_a_human_approved_meanwhile_is_not_taken_back() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    // Approved by a human since: no `by trust` mark.
    quick_exec_row(&conn, "qe1", true, false);
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "x",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();
    set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();
    assert_eq!(approved(&conn, "qe1"), (Some(true), None));
}

#[test]
fn lowering_withdraws_only_what_the_new_level_no_longer_grants() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    quick_exec_row(&conn, "trusted-one", true, true);
    quick_exec_row(&conn, "full-one", true, true);
    let origin = TrustOrigin::room("room");
    grant(
        &conn,
        &origin,
        TrustApproval::QuickExecLine,
        "a",
        None,
        Some(TrustObject::quick_exec("trusted-one")),
    )
    .unwrap();
    // A Full-only approval, attached to the second object.
    grant(
        &conn,
        &origin,
        TrustApproval::CodeWriteOtherProject,
        "b",
        None,
        Some(TrustObject::quick_exec("full-one")),
    )
    .unwrap();

    let withdrawn = set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Trusted,
        "Romu",
    )
    .unwrap();

    assert_eq!(withdrawn.len(), 1);
    assert_eq!(withdrawn[0].approval, TrustApproval::CodeWriteOtherProject);
    assert_eq!(approved(&conn, "trusted-one"), (Some(true), Some(true)));
    assert_eq!(approved(&conn, "full-one"), (None, None));
}

#[test]
fn a_room_override_withdraws_only_what_that_room_granted() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Full);
    quick_exec_row(&conn, "by-instance", true, true);
    quick_exec_row(&conn, "by-room", true, true);
    grant(
        &conn,
        &TrustOrigin::room("other"),
        TrustApproval::QuickExecLine,
        "i",
        None,
        Some(TrustObject::quick_exec("by-instance")),
    )
    .unwrap();
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "r",
        None,
        Some(TrustObject::quick_exec("by-room")),
    )
    .unwrap();

    // Dropping the room's override falls back to Trusted, which still grants it.
    assert!(clear_level(&conn, TrustScope::Room, Some("room"), "Romu").unwrap());
    assert_eq!(approved(&conn, "by-room"), (Some(true), Some(true)));
    // Setting the room to Standard takes back the room's grants only.
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Standard);
    assert_eq!(approved(&conn, "by-room"), (None, None));
    assert_eq!(approved(&conn, "by-instance"), (Some(true), Some(true)));
}

#[test]
fn clearing_a_room_override_withdraws_what_the_inherited_level_does_not_grant() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "r",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();
    assert!(clear_level(&conn, TrustScope::Room, Some("room"), "Romu").unwrap());
    assert_eq!(approved(&conn, "qe1"), (None, None));
    assert_eq!(withdrawn_logged(&conn).len(), 1);
}

#[test]
fn deleting_a_room_takes_its_setting_with_it_whatever_deleted_it() {
    let conn = connection();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO discussions(id, title, created_at, updated_at) VALUES ('room', 'room', ?1, ?1)",
        [&now],
    )
    .unwrap();
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "r",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();

    conn.execute("DELETE FROM discussions WHERE id = 'room'", [])
        .unwrap();

    assert_eq!(
        get_setting(&conn, TrustScope::Room, Some("room"))
            .unwrap()
            .level,
        None
    );
    // SQL cannot take an approval back from its object, so the trigger leaves
    // the grant active instead of orphaning it: flipping the flag alone would
    // leave the Quick Exec approved with no grant a revoke could find.
    assert_eq!(approved(&conn, "qe1"), (Some(true), Some(true)));
    assert!(audit_entries(&conn, 50)
        .unwrap()
        .iter()
        .any(|entry| entry.event == "grant" && entry.active));

    // The next sweep judges it against the level now in force and withdraws it.
    withdraw(&conn, "Romu").unwrap();
    assert_eq!(approved(&conn, "qe1"), (None, None));
    assert!(audit_entries(&conn, 50)
        .unwrap()
        .iter()
        .filter(|entry| entry.event == "grant")
        .all(|entry| !entry.active));
    assert_eq!(withdrawn_logged(&conn).len(), 1);
}

#[test]
fn deleting_one_of_several_rooms_keeps_the_grant_the_others_still_justify() {
    let conn = connection();
    let now = Utc::now().to_rfc3339();
    for room in ["a", "b"] {
        conn.execute(
            "INSERT INTO discussions(id, title, created_at, updated_at) VALUES (?1, ?1, ?2, ?2)",
            params![room, now],
        )
        .unwrap();
        set(&conn, TrustScope::Room, Some(room), TrustLevel::Trusted);
    }
    quick_exec_row(&conn, "qe1", true, true);
    let origin = TrustOrigin {
        discussion_ids: vec!["a".into(), "b".into()],
        ..TrustOrigin::default()
    };
    grant(
        &conn,
        &origin,
        TrustApproval::QuickExecLine,
        "r",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();

    // A grant carrying several rooms is not matched by a `source = 'room'`
    // predicate: deleting room `a` must not deactivate it behind the journal.
    conn.execute("DELETE FROM discussions WHERE id = 'a'", [])
        .unwrap();
    assert!(audit_entries(&conn, 50)
        .unwrap()
        .iter()
        .any(|entry| entry.event == "grant" && entry.active));

    // Room `b` still holds Trusted, so the sweep keeps the grant; lowering `b`
    // then withdraws it, object included.
    withdraw(&conn, "Romu").unwrap();
    assert_eq!(approved(&conn, "qe1"), (Some(true), Some(true)));
    set(&conn, TrustScope::Room, Some("b"), TrustLevel::Standard);
    assert_eq!(approved(&conn, "qe1"), (None, None));
}

#[test]
fn deleting_a_workflow_takes_its_setting_with_it() {
    let conn = connection();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
         VALUES ('wf', 'wf', '{}', '[]', ?1, ?1)",
        [&now],
    )
    .unwrap();
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Full);
    conn.execute("DELETE FROM workflows WHERE id = 'wf'", [])
        .unwrap();
    assert_eq!(
        get_setting(&conn, TrustScope::Workflow, Some("wf"))
            .unwrap()
            .level,
        None
    );
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM trust_settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

// ── F: the journal is bounded ─────────────────────────────────────────────

fn journal_rows(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM trust_audit_log", [], |row| row.get(0))
        .unwrap()
}

fn insert_old_rows(conn: &Connection, count: i64, at: &str, active: i64) {
    let mut statement = conn
        .prepare(
            "INSERT INTO trust_audit_log (id, at, event, approval, level, source, subject, detail, active) \
             VALUES (?1, ?2, 'grant', 'quick_exec_line', 'trusted', 'instance', 's', 'd', ?3)",
        )
        .unwrap();
    for _ in 0..count {
        statement
            .execute(params![uuid::Uuid::new_v4().to_string(), at, active])
            .unwrap();
    }
}

#[test]
fn grants_and_older_lines_keep_at_most_ten_thousand_rows() {
    let conn = connection();
    let recent = Utc::now().to_rfc3339();
    insert_old_rows(&conn, AUDIT_MAX_ROWS + 50, &recent, 0);
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    assert!(grant(
        &conn,
        &TrustOrigin::room("r"),
        TrustApproval::QuickExecLine,
        "x",
        None,
        None
    )
    .unwrap()
    .is_some());
    // The owner's setting line sits outside that count.
    assert_eq!(journal_rows(&conn), AUDIT_MAX_ROWS + 1);
    // The newest line, the one just written, is the one kept.
    assert_eq!(audit_entries(&conn, 1).unwrap()[0].event, "grant");
}

#[test]
fn the_journal_keeps_rows_for_a_hundred_and_eighty_days() {
    let conn = connection();
    let old = (Utc::now() - chrono::Duration::days(AUDIT_MAX_DAYS + 1)).to_rfc3339();
    let recent = (Utc::now() - chrono::Duration::days(AUDIT_MAX_DAYS - 1)).to_rfc3339();
    insert_old_rows(&conn, 3, &old, 0);
    insert_old_rows(&conn, 2, &recent, 0);
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    assert_eq!(
        journal_rows(&conn),
        2 + 1,
        "three expired rows went, the setting line came"
    );
}

#[test]
fn a_grant_that_can_still_be_withdrawn_is_never_pruned() {
    let conn = connection();
    let old = (Utc::now() - chrono::Duration::days(AUDIT_MAX_DAYS + 30)).to_rfc3339();
    insert_old_rows(&conn, 2, &old, 1);
    insert_old_rows(&conn, 2, &old, 0);
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    let active: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM trust_audit_log WHERE active = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(active, 2, "an active grant outlives the retention");
}

// ── Owner review (P1): grants are judged by their origin's level now ──────

#[test]
fn lowering_a_room_withdraws_the_grants_it_inherited_from_the_instance() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    quick_exec_row(&conn, "mine", true, true);
    quick_exec_row(&conn, "other", true, true);
    for (id, room) in [("mine", "room"), ("other", "other-room")] {
        grant(
            &conn,
            &TrustOrigin::room(room),
            TrustApproval::QuickExecLine,
            id,
            None,
            Some(TrustObject::quick_exec(id)),
        )
        .unwrap();
    }

    let withdrawn = set_level(
        &conn,
        TrustScope::Room,
        Some("room"),
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();

    assert_eq!(withdrawn.len(), 1);
    assert_eq!(withdrawn[0].id, "mine");
    assert_eq!(approved(&conn, "mine"), (None, None));
    assert_eq!(approved(&conn, "other"), (Some(true), Some(true)));
}

#[test]
fn a_room_with_its_own_level_keeps_its_grants_when_the_instance_goes_down() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    quick_exec_row(&conn, "mine", true, true);
    quick_exec_row(&conn, "other", true, true);
    for (id, room) in [("mine", "room"), ("other", "other-room")] {
        grant(
            &conn,
            &TrustOrigin::room(room),
            TrustApproval::QuickExecLine,
            id,
            None,
            Some(TrustObject::quick_exec(id)),
        )
        .unwrap();
    }

    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);

    assert_eq!(approved(&conn, "mine"), (Some(true), Some(true)));
    assert_eq!(approved(&conn, "other"), (None, None));
}

// ── Owner review (P1-2): a grant keeps every room of its caller ───────────

fn multi_room_origin() -> TrustOrigin {
    TrustOrigin {
        discussion_ids: vec!["room-a".into(), "room-b".into()],
        ..TrustOrigin::default()
    }
}

fn grant_from_two_rooms(conn: &Connection) {
    set(conn, TrustScope::Instance, None, TrustLevel::Trusted);
    quick_exec_row(conn, "mine", true, true);
    grant(
        conn,
        &multi_room_origin(),
        TrustApproval::QuickExecLine,
        "mine",
        None,
        Some(TrustObject::quick_exec("mine")),
    )
    .unwrap();
}

#[test]
fn lowering_the_non_first_room_of_a_multi_room_grant_withdraws_it() {
    let conn = connection();
    grant_from_two_rooms(&conn);
    assert_eq!(approved(&conn, "mine"), (Some(true), Some(true)));

    let withdrawn = set_level(
        &conn,
        TrustScope::Room,
        Some("room-b"),
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();

    assert_eq!(withdrawn.len(), 1);
    assert_eq!(withdrawn[0].id, "mine");
    assert_eq!(approved(&conn, "mine"), (None, None));
}

#[test]
fn lowering_the_first_room_of_a_multi_room_grant_withdraws_it() {
    let conn = connection();
    grant_from_two_rooms(&conn);

    let withdrawn = set_level(
        &conn,
        TrustScope::Room,
        Some("room-a"),
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();

    assert_eq!(withdrawn.len(), 1);
    assert_eq!(approved(&conn, "mine"), (None, None));
}

#[test]
fn lowering_a_room_outside_the_grants_rooms_keeps_it() {
    let conn = connection();
    grant_from_two_rooms(&conn);

    let withdrawn = set_level(
        &conn,
        TrustScope::Room,
        Some("room-c"),
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();

    assert!(withdrawn.is_empty());
    assert_eq!(approved(&conn, "mine"), (Some(true), Some(true)));
}

#[test]
fn a_grant_journalled_before_the_room_set_column_falls_back_to_its_one_room() {
    let conn = connection();
    grant_from_two_rooms(&conn);
    conn.execute("UPDATE trust_audit_log SET discussion_ids = NULL", [])
        .unwrap();

    // Only `discussion_id` (the first room) survives on such a row.
    let kept = set_level(
        &conn,
        TrustScope::Room,
        Some("room-b"),
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();
    assert!(kept.is_empty());
    let withdrawn = set_level(
        &conn,
        TrustScope::Room,
        Some("room-a"),
        TrustLevel::Standard,
        "Romu",
    )
    .unwrap();
    assert_eq!(withdrawn.len(), 1);
    assert_eq!(approved(&conn, "mine"), (None, None));
}

#[test]
fn a_run_grant_keeps_its_rooms_and_follows_its_workflow() {
    let conn = connection();
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Trusted);
    quick_exec_row(&conn, "mine", true, true);
    let origin = TrustOrigin {
        workflow_id: Some("wf".into()),
        ..multi_room_origin()
    };
    // Rooms without a level of their own: the workflow's level is in force.
    grant(
        &conn,
        &origin,
        TrustApproval::QuickExecLine,
        "mine",
        None,
        Some(TrustObject::quick_exec("mine")),
    )
    .unwrap();

    set(
        &conn,
        TrustScope::Room,
        Some("room-b"),
        TrustLevel::Standard,
    );

    assert_eq!(approved(&conn, "mine"), (None, None));
}

#[test]
fn a_workflow_run_grant_follows_the_level_of_its_workflow() {
    let conn = connection();
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant(
        &conn,
        &TrustOrigin::workflow("wf"),
        TrustApproval::QuickExecLine,
        "w",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();

    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );

    assert_eq!(approved(&conn, "qe1"), (None, None));
}

#[test]
fn a_grant_is_refused_and_nothing_written_when_the_level_no_longer_grants_it() {
    let conn = connection();
    let written = std::cell::Cell::new(false);
    let granted = grant_and_write(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "late",
        None,
        TrustObject::quick_exec("qe1"),
        |_| {
            written.set(true);
            Ok(())
        },
    )
    .unwrap();
    assert!(!granted);
    assert!(!written.get());
    assert_eq!(grants_logged(&conn), 0);
}

#[test]
fn a_failed_write_rolls_the_grant_back_with_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    let result = grant_and_write(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "boom",
        None,
        TrustObject::quick_exec("qe1"),
        |_| anyhow::bail!("disk full"),
    );
    assert!(result.is_err());
    assert_eq!(grants_logged(&conn), 0);
}

// ── Gemini review: every delete path takes the approvals back at once ─────

fn room_with_grant(conn: &Connection, room: &str, project: Option<&str>, qe: &str) {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO discussions(id, title, project_id, created_at, updated_at) \
         VALUES (?1, 'room', ?2, ?3, ?3)",
        params![room, project, now],
    )
    .unwrap();
    set(conn, TrustScope::Room, Some(room), TrustLevel::Trusted);
    quick_exec_row(conn, qe, true, true);
    grant(
        conn,
        &TrustOrigin::room(room),
        TrustApproval::QuickExecLine,
        "r",
        None,
        Some(TrustObject::quick_exec(qe)),
    )
    .unwrap();
    assert_eq!(approved(conn, qe), (Some(true), Some(true)), "control");
}

fn assert_taken_back(conn: &Connection, qe: &str) {
    assert_eq!(
        approved(conn, qe),
        (None, None),
        "the approval is withdrawn"
    );
    assert_eq!(withdrawn_logged(conn).len(), 1);
    let active: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM trust_audit_log WHERE event = 'grant' AND active = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(active, 0, "no active grant is left behind");
}

fn bare_workflow(conn: &Connection, id: &str) {
    conn.execute(
        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
         VALUES (?1, ?1, '{}', '[]', ?2, ?2)",
        params![id, Utc::now().to_rfc3339()],
    )
    .unwrap();
}

#[test]
fn deleting_a_room_withdraws_what_its_level_approved() {
    let conn = connection();
    room_with_grant(&conn, "room", None, "qe1");
    crate::db::discussions::delete_discussion(&conn, "room").unwrap();
    assert_taken_back(&conn, "qe1");
}

#[test]
fn deleting_a_workflow_withdraws_what_its_level_approved() {
    let conn = connection();
    bare_workflow(&conn, "wf");
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant(
        &conn,
        &TrustOrigin::workflow("wf"),
        TrustApproval::QuickExecLine,
        "w",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();
    crate::db::workflows::delete_workflow(&conn, "wf").unwrap();
    assert_taken_back(&conn, "qe1");
}

#[test]
fn deleting_a_projects_rooms_withdraws_what_their_level_approved() {
    let conn = connection();
    room_with_grant(&conn, "room", Some("p1"), "qe1");
    crate::db::projects::delete_project_discussions(&conn, "p1").unwrap();
    assert_taken_back(&conn, "qe1");
}

#[test]
fn deleting_a_batch_run_withdraws_what_its_rooms_levels_approved() {
    let conn = connection();
    bare_workflow(&conn, "wf");
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, started_at, run_type) \
         VALUES ('run', 'wf', 'Success', ?1, 'batch')",
        [Utc::now().to_rfc3339()],
    )
    .unwrap();
    room_with_grant(&conn, "room", None, "qe1");
    conn.execute(
        "UPDATE discussions SET workflow_run_id = 'run' WHERE id = 'room'",
        [],
    )
    .unwrap();
    crate::db::workflows::delete_batch_run_with_discussions(&conn, "run").unwrap();
    assert_taken_back(&conn, "qe1");
}

/// The control: a grant whose level still holds is not touched by a sweep after
/// an unrelated deletion (the instance is Trusted, the room is gone).
#[test]
fn a_deletion_keeps_the_grants_the_level_in_force_still_covers() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    room_with_grant(&conn, "room", Some("p1"), "qe1");
    crate::db::projects::delete_project_discussions(&conn, "p1").unwrap();
    assert_eq!(approved(&conn, "qe1"), (Some(true), Some(true)));
    assert!(withdrawn_logged(&conn).is_empty());
}

// ── a deletion and its withdrawal stand or fall together ─────────────────

/// A trigger that makes the withdrawal of a Quick Exec approval fail.
fn make_withdrawal_fail(conn: &Connection) {
    conn.execute_batch(
        "CREATE TRIGGER refuse_withdrawal BEFORE UPDATE ON quick_execs \
         BEGIN SELECT RAISE(ABORT, 'withdrawal refused'); END;",
    )
    .unwrap();
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn assert_nothing_changed(conn: &Connection, qe: &str) {
    assert_eq!(approved(conn, qe), (Some(true), Some(true)));
    assert_eq!(
        count(
            conn,
            "SELECT COUNT(*) FROM trust_audit_log WHERE event = 'grant' AND active = 1"
        ),
        1,
        "the grant stays active"
    );
    assert!(withdrawn_logged(conn).is_empty());
}

#[test]
fn a_failed_withdrawal_keeps_the_room_with_its_level_and_its_grants() {
    let conn = connection();
    room_with_grant(&conn, "room", None, "qe1");
    make_withdrawal_fail(&conn);
    assert!(crate::db::discussions::delete_discussion(&conn, "room").is_err());
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM discussions"), 1);
    assert_eq!(
        get_setting(&conn, TrustScope::Room, Some("room"))
            .unwrap()
            .level,
        Some(TrustLevel::Trusted)
    );
    assert_nothing_changed(&conn, "qe1");
}

#[test]
fn a_failed_withdrawal_keeps_the_workflow_with_its_level_and_its_grants() {
    let conn = connection();
    bare_workflow(&conn, "wf");
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Trusted);
    quick_exec_row(&conn, "qe1", true, true);
    grant(
        &conn,
        &TrustOrigin::workflow("wf"),
        TrustApproval::QuickExecLine,
        "w",
        None,
        Some(TrustObject::quick_exec("qe1")),
    )
    .unwrap();
    make_withdrawal_fail(&conn);
    assert!(crate::db::workflows::delete_workflow(&conn, "wf").is_err());
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM workflows"), 1);
    assert_eq!(
        get_setting(&conn, TrustScope::Workflow, Some("wf"))
            .unwrap()
            .level,
        Some(TrustLevel::Trusted)
    );
    assert_nothing_changed(&conn, "qe1");
}

#[test]
fn a_failed_withdrawal_keeps_a_projects_rooms() {
    let conn = connection();
    room_with_grant(&conn, "room", Some("p1"), "qe1");
    make_withdrawal_fail(&conn);
    assert!(crate::db::projects::delete_project_discussions(&conn, "p1").is_err());
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM discussions"), 1);
    assert_nothing_changed(&conn, "qe1");
}

#[test]
fn deleting_a_room_that_does_not_exist_withdraws_nothing_and_keeps_every_grant() {
    let conn = connection();
    room_with_grant(&conn, "room", None, "qe1");
    assert!(!crate::db::discussions::delete_discussion(&conn, "ghost").unwrap());
    assert_nothing_changed(&conn, "qe1");
}

#[test]
fn a_failed_deletion_withdraws_nothing() {
    let conn = connection();
    room_with_grant(&conn, "room", None, "qe1");
    let failed: Result<()> =
        delete_and_withdraw(&conn, "test", |_| anyhow::bail!("deletion failed"));
    assert!(failed.is_err());
    assert_nothing_changed(&conn, "qe1");
    assert!(conn.is_autocommit(), "no transaction is left open");
}

#[test]
fn inside_a_caller_transaction_the_deletion_and_withdrawal_join_it() {
    let conn = connection();
    room_with_grant(&conn, "room", None, "qe1");
    conn.execute_batch("BEGIN").unwrap();
    crate::db::discussions::delete_discussion(&conn, "room").unwrap();
    conn.execute_batch("ROLLBACK").unwrap();
    // The caller rolled back: the room, its level and its grant are all back.
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM discussions"), 1);
    assert_nothing_changed(&conn, "qe1");
}

/// A worker room `child` opened from `parent`, without the rows around it.
fn delegate(conn: &Connection, parent: &str, child: &str) {
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    conn.execute(
        "INSERT INTO task_executions
             (id, orchestration_run_id, task_id, parent_discussion_id, sub_discussion_id,
              status, review_rounds, max_review_rounds, attempt_no, worker_target_kind,
              worker_agent_type, worker_model_tier, created_at, updated_at)
         VALUES (?2, 'run', ?2, ?1, ?2, 'Working', 0, 3, 0, 'agent',
                 'ClaudeCode', 'reasoning', 'now', 'now')",
        [parent, child],
    )
    .unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
}

#[test]
fn a_worker_room_is_held_to_the_level_of_the_room_that_delegated_to_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(
        &conn,
        TrustScope::Room,
        Some("principal"),
        TrustLevel::Standard,
    );
    delegate(&conn, "principal", "worker");
    delegate(&conn, "worker", "sub-worker");
    for room in ["worker", "sub-worker"] {
        let trust = effective(&conn, &TrustOrigin::room(room)).unwrap();
        assert_eq!(
            (trust.level, trust.source, trust.source_id.as_deref()),
            (TrustLevel::Standard, TrustScope::Room, Some("principal")),
            "{room}"
        );
        assert!(
            level_grants(
                &conn,
                &TrustOrigin::room(room),
                TrustApproval::QuickExecLine
            )
            .unwrap()
            .is_none(),
            "{room}"
        );
    }
    // A room nobody delegated to keeps the instance level.
    let other = effective(&conn, &TrustOrigin::room("other")).unwrap();
    assert_eq!(other.level, TrustLevel::Full);
}

#[test]
fn a_long_or_shared_delegation_chain_never_opens_a_higher_level() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("r0"), TrustLevel::Standard);
    for depth in 0..20 {
        delegate(&conn, &format!("r{depth}"), &format!("r{}", depth + 1));
    }
    let deep = effective(&conn, &TrustOrigin::room("r20")).unwrap();
    assert_eq!(
        (deep.level, deep.source_id.as_deref()),
        (TrustLevel::Standard, Some("r0"))
    );
    // Too long to follow, with no setting anywhere: Standard, not the instance.
    for depth in 0..80 {
        delegate(&conn, &format!("x{depth}"), &format!("x{}", depth + 1));
    }
    let endless = effective(&conn, &TrustOrigin::room("x80")).unwrap();
    assert_eq!(endless.level, TrustLevel::Standard);
    // Two rooms delegated to the same room: the lowest holds, whichever came first.
    set(&conn, TrustScope::Room, Some("wide"), TrustLevel::Full);
    set(
        &conn,
        TrustScope::Room,
        Some("narrow"),
        TrustLevel::Standard,
    );
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    for (id, parent) in [("e-wide", "wide"), ("e-narrow", "narrow")] {
        conn.execute(
            "INSERT INTO task_executions
                 (id, orchestration_run_id, task_id, parent_discussion_id, sub_discussion_id,
                  status, review_rounds, max_review_rounds, attempt_no, worker_target_kind,
                  worker_agent_type, worker_model_tier, created_at, updated_at)
             VALUES (?1, 'run', ?1, ?2, 'shared', 'Done', 0, 3, 0, 'agent',
                     'ClaudeCode', 'reasoning', 'now', 'now')",
            [id, parent],
        )
        .unwrap();
    }
    let shared = effective(&conn, &TrustOrigin::room("shared")).unwrap();
    assert_eq!(
        (shared.level, shared.source_id.as_deref()),
        (TrustLevel::Standard, Some("narrow"))
    );
}

#[test]
fn a_delegating_room_lowers_a_worker_and_never_raises_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
    set(&conn, TrustScope::Room, Some("principal"), TrustLevel::Full);
    delegate(&conn, "principal", "worker");
    let trust = effective(&conn, &TrustOrigin::room("worker")).unwrap();
    assert_eq!(
        (trust.level, trust.source),
        (TrustLevel::Standard, TrustScope::Instance)
    );
    // The delegating room caps even a level set on the worker's own room:
    // a worker never runs above the room that delegated to it.
    set(
        &conn,
        TrustScope::Room,
        Some("principal"),
        TrustLevel::Standard,
    );
    set(&conn, TrustScope::Room, Some("worker"), TrustLevel::Trusted);
    let own = effective(&conn, &TrustOrigin::room("worker")).unwrap();
    assert_eq!(
        (own.level, own.source_id.as_deref()),
        (TrustLevel::Standard, Some("principal"))
    );
    // Its own setting still lowers it below the delegating room.
    set(&conn, TrustScope::Room, Some("principal"), TrustLevel::Full);
    let lower = effective(&conn, &TrustOrigin::room("worker")).unwrap();
    assert_eq!(
        (lower.level, lower.source_id.as_deref()),
        (TrustLevel::Trusted, Some("worker"))
    );
}

#[test]
fn lowering_a_room_takes_back_what_its_worker_was_granted() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    delegate(&conn, "principal", "worker");
    quick_exec_row(&conn, "by-worker", true, true);
    grant(
        &conn,
        &TrustOrigin::room("worker"),
        TrustApproval::QuickExecLine,
        "w",
        None,
        Some(TrustObject::quick_exec("by-worker")),
    )
    .unwrap();
    set(
        &conn,
        TrustScope::Room,
        Some("principal"),
        TrustLevel::Standard,
    );
    assert_eq!(approved(&conn, "by-worker"), (None, None));
}

// ---- KT-2103: one level per room and agent ----

const CLAUDE: &str = "ClaudeCode";
const CODEX: &str = "Codex";

fn set_agent(
    conn: &Connection,
    scope: TrustScope,
    id: Option<&str>,
    agent: &str,
    level: TrustLevel,
) {
    set_agent_level(
        conn,
        scope,
        id,
        agent,
        level,
        AgentLevelOrigin::Human,
        "Romu",
    )
    .unwrap();
}

fn for_agent(conn: &Connection, origin: &TrustOrigin, agent: &str) -> AgentTrust {
    effective_for_agent(conn, origin, agent).unwrap()
}

#[test]
fn an_agent_with_no_exception_follows_the_existing_resolution() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Full);
    let origin = TrustOrigin::room("room");
    let plain = effective(&conn, &origin).unwrap();
    let agent = for_agent(&conn, &origin, CLAUDE);
    assert_eq!((agent.level, agent.source), (plain.level, plain.source));
    assert!(!agent.agent_exception && agent.explicit);
    let none = for_agent(&conn, &TrustOrigin::default(), CLAUDE);
    assert_eq!((none.level, none.explicit), (TrustLevel::Trusted, true));
    assert_eq!(
        for_agent(&connection(), &origin, CLAUDE).level,
        TrustLevel::Standard
    );
}

#[test]
fn the_resolution_runs_room_agent_room_workflow_agent_workflow_instance_agent_instance() {
    let conn = connection();
    let origin = TrustOrigin {
        discussion_ids: vec!["room".into()],
        workflow_id: Some("wf".into()),
        ..TrustOrigin::default()
    };
    let level_of = |conn: &Connection| {
        let found = for_agent(conn, &origin, CLAUDE);
        (found.level, found.source, found.agent_exception)
    };
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    assert_eq!(
        level_of(&conn),
        (TrustLevel::Trusted, TrustScope::Instance, false)
    );
    set_agent(&conn, TrustScope::Instance, None, CLAUDE, TrustLevel::Full);
    assert_eq!(
        level_of(&conn),
        (TrustLevel::Full, TrustScope::Instance, true)
    );
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );
    assert_eq!(
        level_of(&conn),
        (TrustLevel::Standard, TrustScope::Workflow, false)
    );
    set_agent(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        CLAUDE,
        TrustLevel::Trusted,
    );
    assert_eq!(
        level_of(&conn),
        (TrustLevel::Trusted, TrustScope::Workflow, true)
    );
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Standard);
    assert_eq!(
        level_of(&conn),
        (TrustLevel::Standard, TrustScope::Room, false)
    );
    set_agent(
        &conn,
        TrustScope::Room,
        Some("room"),
        CLAUDE,
        TrustLevel::Full,
    );
    assert_eq!(level_of(&conn), (TrustLevel::Full, TrustScope::Room, true));
    // Another agent is untouched by Claude's exceptions.
    let codex = for_agent(&conn, &origin, CODEX);
    assert_eq!(
        (codex.level, codex.agent_exception),
        (TrustLevel::Standard, false)
    );
}

#[test]
fn the_lowest_room_wins_with_exceptions_too() {
    let conn = connection();
    set_agent(&conn, TrustScope::Room, Some("a"), CLAUDE, TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("b"), TrustLevel::Trusted);
    let origin = TrustOrigin {
        discussion_ids: vec!["a".into(), "b".into()],
        ..TrustOrigin::default()
    };
    let found = for_agent(&conn, &origin, CLAUDE);
    assert_eq!(
        (found.level, found.source_id.as_deref()),
        (TrustLevel::Trusted, Some("b"))
    );
    assert!(!found.agent_exception);
}

#[test]
fn a_migrated_exception_says_so_and_a_human_rewrite_clears_it() {
    let conn = connection();
    set_agent_level(
        &conn,
        TrustScope::Instance,
        None,
        CODEX,
        TrustLevel::Full,
        AgentLevelOrigin::Migration,
        "migration",
    )
    .unwrap();
    let found = for_agent(&conn, &TrustOrigin::room("room"), CODEX);
    assert!(found.agent_exception && found.migrated);
    set_agent(&conn, TrustScope::Instance, None, CODEX, TrustLevel::Full);
    assert!(!for_agent(&conn, &TrustOrigin::room("room"), CODEX).migrated);
}

#[test]
fn clearing_an_exception_follows_the_scope_again_and_journals_the_agent() {
    let conn = connection();
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    set_agent(
        &conn,
        TrustScope::Room,
        Some("room"),
        CLAUDE,
        TrustLevel::Full,
    );
    assert!(clear_agent_level(&conn, TrustScope::Room, Some("room"), CLAUDE, "Romu").unwrap());
    assert!(!clear_agent_level(&conn, TrustScope::Room, Some("room"), CLAUDE, "Romu").unwrap());
    let found = for_agent(&conn, &TrustOrigin::room("room"), CLAUDE);
    assert_eq!(
        (found.level, found.agent_exception),
        (TrustLevel::Trusted, false)
    );
    let logged: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM trust_audit_log WHERE agent = ?1 AND event = 'setting'",
            [CLAUDE],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(logged, 2);
}

#[test]
fn deleting_a_room_or_a_workflow_drops_its_exceptions() {
    let conn = connection();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO discussions(id, title, created_at, updated_at) VALUES ('room', 'room', ?1, ?1)",
        [&now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
         VALUES ('wf', 'wf', '{}', '[]', ?1, ?1)",
        [&now],
    )
    .unwrap();
    set_agent(
        &conn,
        TrustScope::Room,
        Some("room"),
        CLAUDE,
        TrustLevel::Full,
    );
    set_agent(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        CLAUDE,
        TrustLevel::Full,
    );
    set_agent(&conn, TrustScope::Instance, None, CLAUDE, TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    conn.execute("DELETE FROM discussions WHERE id = 'room'", [])
        .unwrap();
    conn.execute("DELETE FROM workflows WHERE id = 'wf'", [])
        .unwrap();
    let left: Vec<String> = conn
        .prepare("SELECT scope FROM trust_agent_levels")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(left, vec!["instance".to_string()]);
    assert_eq!(
        get_setting(&conn, TrustScope::Room, Some("room"))
            .unwrap()
            .level,
        None
    );
}

#[test]
fn an_exception_decides_confinement_never_what_a_gate_grants() {
    let conn = connection();
    set_agent(
        &conn,
        TrustScope::Room,
        Some("room"),
        CLAUDE,
        TrustLevel::Full,
    );
    let origin = TrustOrigin::room("room");
    assert!(
        level_grants(&conn, &origin, TrustApproval::CodeWriteOtherProject)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        effective(&conn, &origin).unwrap().level,
        TrustLevel::Standard
    );
}

#[test]
fn the_agent_key_is_the_serialized_name() {
    assert_eq!(agent_key(&crate::models::AgentType::ClaudeCode), CLAUDE);
    assert_eq!(agent_key(&crate::models::AgentType::Codex), CODEX);
    assert_eq!(agent_key(&crate::models::AgentType::GeminiCli), "GeminiCli");
}

fn switches(claude: bool, codex: bool) -> Vec<(String, bool)> {
    vec![(CLAUDE.into(), claude), (CODEX.into(), codex)]
}

fn agent_row(
    conn: &Connection,
    scope: TrustScope,
    id: Option<&str>,
    agent: &str,
) -> Option<(TrustLevel, AgentLevelOrigin)> {
    get_agent_level(conn, scope, id, agent).unwrap()
}

#[test]
fn a_switch_that_is_on_becomes_a_migrated_full_row_for_the_instance_and_each_own_level() {
    let conn = connection();
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Standard);
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Trusted);
    let written = migrate_agent_switches(&conn, &switches(true, false)).unwrap();
    let full = Some((TrustLevel::Full, AgentLevelOrigin::Migration));
    assert_eq!(agent_row(&conn, TrustScope::Instance, None, CLAUDE), full);
    assert_eq!(
        agent_row(&conn, TrustScope::Room, Some("room"), CLAUDE),
        full
    );
    assert_eq!(
        agent_row(&conn, TrustScope::Workflow, Some("wf"), CLAUDE),
        full
    );
    assert_eq!(written, 3);
    // The room keeps its own level for reach: the row decides confinement only.
    let origin = TrustOrigin::room("room");
    assert_eq!(
        effective(&conn, &origin).unwrap().level,
        TrustLevel::Standard
    );
    let for_agent = effective_for_agent(&conn, &origin, CLAUDE).unwrap();
    assert_eq!(
        (for_agent.level, for_agent.migrated),
        (TrustLevel::Full, true)
    );
}

#[test]
fn a_switch_that_is_off_writes_nothing_unless_a_scope_is_already_at_full() {
    let conn = connection();
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    assert_eq!(
        migrate_agent_switches(&conn, &switches(false, false)).unwrap(),
        0
    );
    assert!(agent_levels_of(&conn, TrustScope::Room, Some("room"))
        .unwrap()
        .is_empty());

    let conn = connection();
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Full);
    migrate_agent_switches(&conn, &switches(false, true)).unwrap();
    assert_eq!(
        agent_row(&conn, TrustScope::Room, Some("room"), CLAUDE),
        Some((TrustLevel::Standard, AgentLevelOrigin::Migration))
    );
    assert_eq!(
        agent_row(&conn, TrustScope::Room, Some("room"), CODEX)
            .unwrap()
            .0,
        TrustLevel::Full
    );
}

#[test]
fn the_migration_runs_once_and_never_overwrites_a_human_row() {
    let conn = connection();
    set_agent_level(
        &conn,
        TrustScope::Instance,
        None,
        CLAUDE,
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "Romu",
    )
    .unwrap();
    migrate_agent_switches(&conn, &switches(true, false)).unwrap();
    assert_eq!(
        agent_row(&conn, TrustScope::Instance, None, CLAUDE),
        Some((TrustLevel::Trusted, AgentLevelOrigin::Human))
    );
    // A later boot writes nothing, even for a scope created since.
    set(&conn, TrustScope::Room, Some("later"), TrustLevel::Standard);
    assert_eq!(
        migrate_agent_switches(&conn, &switches(true, true)).unwrap(),
        0
    );
    assert_eq!(
        agent_row(&conn, TrustScope::Room, Some("later"), CLAUDE),
        None
    );
    // The marker is no agent's level.
    assert!(agent_levels_of(&conn, TrustScope::Instance, None)
        .unwrap()
        .iter()
        .all(|(agent, ..)| !agent.starts_with("__")));
}

#[test]
fn the_switch_shim_rewrites_the_rows_it_stands_for_and_never_a_humans() {
    let conn = connection();
    let agent = "ClaudeCode";
    set(&conn, TrustScope::Room, Some("room"), TrustLevel::Trusted);
    apply_agent_switch(&conn, agent, true, "t").unwrap();
    for (scope, id) in [
        (TrustScope::Instance, None),
        (TrustScope::Room, Some("room")),
    ] {
        assert_eq!(
            effective_for_agent(&conn, &TrustOrigin::room("room"), agent)
                .unwrap()
                .level,
            TrustLevel::Full
        );
        assert!(get_agent_level(&conn, scope, id, agent).unwrap().is_some());
    }
    // Off: every row the switch wrote is gone, and the agent follows the level again.
    apply_agent_switch(&conn, agent, false, "t").unwrap();
    assert!(get_agent_level(&conn, TrustScope::Instance, None, agent)
        .unwrap()
        .is_none());
    assert!(
        get_agent_level(&conn, TrustScope::Room, Some("room"), agent)
            .unwrap()
            .is_none()
    );
    // A human's row survives both positions.
    set_agent_level(
        &conn,
        TrustScope::Instance,
        None,
        agent,
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "t",
    )
    .unwrap();
    apply_agent_switch(&conn, agent, true, "t").unwrap();
    apply_agent_switch(&conn, agent, false, "t").unwrap();
    assert_eq!(
        get_agent_level(&conn, TrustScope::Instance, None, agent)
            .unwrap()
            .unwrap()
            .0,
        TrustLevel::Trusted
    );
}

#[test]
fn the_switch_shim_keeps_a_switched_off_agent_confined_under_a_full_scope() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    apply_agent_switch(&conn, "Codex", false, "t").unwrap();
    assert_eq!(
        effective_for_agent(&conn, &TrustOrigin::default(), "Codex")
            .unwrap()
            .level,
        TrustLevel::Standard
    );
}

// KT-2103 §4 — a row written without the gates resolves to the lower of its
// own level and what the agent or scope would get without it.
#[test]
fn a_row_written_without_the_gates_only_confines() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set_agent_level_as(
        &conn,
        TrustScope::Instance,
        None,
        CODEX,
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "agent",
        Gated::No,
    )
    .unwrap();
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("r"),
        TrustLevel::Trusted,
        "agent",
        Gated::No,
    )
    .unwrap();
    let origin = TrustOrigin::default();
    assert_eq!(for_agent(&conn, &origin, CODEX).level, TrustLevel::Trusted);
    assert_eq!(
        effective(&conn, &TrustOrigin::room("r")).unwrap().level,
        TrustLevel::Trusted
    );
    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
    assert_eq!(for_agent(&conn, &origin, CODEX).level, TrustLevel::Standard);
    assert_eq!(
        effective(&conn, &TrustOrigin::room("r")).unwrap().level,
        TrustLevel::Standard
    );
    // A lowering of a granting row keeps it granting; a migration row never counts.
    set_agent(&conn, TrustScope::Instance, None, CLAUDE, TrustLevel::Full);
    set_agent_level_as(
        &conn,
        TrustScope::Instance,
        None,
        CLAUDE,
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "agent",
        Gated::No,
    )
    .unwrap();
    assert_eq!(for_agent(&conn, &origin, CLAUDE).level, TrustLevel::Trusted);
    assert_eq!(
        get_agent_row(&conn, TrustScope::Instance, None, CLAUDE).unwrap(),
        Some((TrustLevel::Trusted, AgentLevelOrigin::Human, true))
    );
}

// Argon RED-1 — a room whose level only confines caps the rooms it delegated
// to and lets the walk go on to the rooms that delegated to it.
#[test]
fn a_room_that_only_confines_does_not_stop_the_delegation_walk() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    delegate(&conn, "gp", "p");
    delegate(&conn, "p", "c");
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("p"),
        TrustLevel::Trusted,
        "agent",
        Gated::No,
    )
    .unwrap();
    set(&conn, TrustScope::Room, Some("gp"), TrustLevel::Standard);
    let level = |origin: &TrustOrigin| effective(&conn, origin).unwrap().level;
    assert_eq!(level(&TrustOrigin::room("p")), TrustLevel::Standard);
    assert_eq!(level(&TrustOrigin::room("c")), TrustLevel::Standard);
    assert_eq!(
        effective_under(&conn, "p").unwrap().level,
        TrustLevel::Standard
    );
    assert_eq!(
        for_agent(&conn, &TrustOrigin::room("c"), CODEX).level,
        TrustLevel::Standard
    );
    assert_eq!(
        effective_for_agent_under(&conn, "p", CODEX).unwrap().level,
        TrustLevel::Standard
    );
}

fn bare_room(conn: &Connection, id: &str, project: Option<&str>) {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO discussions(id, title, project_id, created_at, updated_at) \
         VALUES (?1, 'room', ?2, ?3, ?3)",
        params![id, project, now],
    )
    .unwrap();
}

fn room_level(conn: &Connection, room: &str) -> TrustLevel {
    effective(conn, &TrustOrigin::room(room)).unwrap().level
}

// Item 6: deleting a principal room never lifts the worker rooms it capped.
#[test]
fn deleting_a_principal_room_keeps_its_worker_rooms_at_its_level() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["p", "c", "g"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Standard);
    delegate(&conn, "p", "c");
    delegate(&conn, "c", "g");
    assert_eq!(room_level(&conn, "c"), TrustLevel::Standard, "control");
    assert!(crate::db::discussions::delete_discussion(&conn, "p").unwrap());
    assert_eq!(room_level(&conn, "c"), TrustLevel::Standard);
    assert_eq!(room_level(&conn, "g"), TrustLevel::Standard);
    let kept = get_setting(&conn, TrustScope::Room, Some("c")).unwrap();
    assert_eq!(kept.level, Some(TrustLevel::Standard));
    assert!(!kept.grants, "the kept cap only confines");
    assert_eq!(
        for_agent(&conn, &TrustOrigin::room("c"), CODEX).level,
        TrustLevel::Standard
    );
}

#[test]
fn deleting_a_room_that_only_passed_a_cap_on_holds_its_workers_to_standard() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["gp", "p", "c", "low", "own"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("gp"), TrustLevel::Trusted);
    delegate(&conn, "gp", "p");
    delegate(&conn, "p", "c");
    // `low` confines at Full and is lowered to the cap; `own` grants its own level.
    delegate(&conn, "p", "low");
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("low"),
        TrustLevel::Full,
        "agent",
        Gated::No,
    )
    .unwrap();
    delegate(&conn, "p", "own");
    set(&conn, TrustScope::Room, Some("own"), TrustLevel::Full);
    crate::db::discussions::delete_discussion(&conn, "p").unwrap();
    // The deleted principal holds what it lent to Standard.
    assert_eq!(room_level(&conn, "c"), TrustLevel::Standard);
    let low = get_setting(&conn, TrustScope::Room, Some("low")).unwrap();
    assert_eq!((low.level, low.grants), (Some(TrustLevel::Trusted), false));
    let own = get_setting(&conn, TrustScope::Room, Some("own")).unwrap();
    assert_eq!((own.level, own.grants), (Some(TrustLevel::Full), true));
}

#[test]
fn deleting_a_projects_rooms_holds_the_rooms_they_capped_to_standard() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at) \
         VALUES ('proj', 'proj', '/nowhere', 'now', 'now')",
        [],
    )
    .unwrap();
    bare_room(&conn, "p", Some("proj"));
    bare_room(&conn, "c", None);
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Trusted);
    delegate(&conn, "p", "c");
    crate::db::projects::delete_project_discussions(&conn, "proj").unwrap();
    // The deleted principal holds what it lent to Standard.
    assert_eq!(room_level(&conn, "c"), TrustLevel::Standard);
}

fn run_with_room(conn: &Connection, workflow: &str, run: &str, room: &str) {
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, started_at, run_type) \
         VALUES (?1, ?2, 'Success', ?3, 'linear')",
        params![run, workflow, Utc::now().to_rfc3339()],
    )
    .unwrap();
    bare_room(conn, room, None);
    conn.execute(
        "UPDATE discussions SET workflow_run_id = ?1 WHERE id = ?2",
        [run, room],
    )
    .unwrap();
}

fn run_origin(room: &str, run: &str) -> TrustOrigin {
    TrustOrigin {
        discussion_ids: vec![room.to_owned()],
        workflow_run_id: Some(run.to_owned()),
        ..TrustOrigin::default()
    }
}

// Item 6: the rooms of a run keep its workflow's levels once the run is gone.
#[test]
fn deleting_a_workflow_holds_the_rooms_of_its_runs_to_standard() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    bare_workflow(&conn, "wf");
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );
    set_agent(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        CODEX,
        TrustLevel::Standard,
    );
    run_with_room(&conn, "wf", "run", "x");
    run_with_room(&conn, "wf", "run2", "granting");
    set(&conn, TrustScope::Room, Some("granting"), TrustLevel::Full);
    let origin = run_origin("x", "run");
    assert_eq!(
        effective(&conn, &origin).unwrap().level,
        TrustLevel::Standard,
        "control"
    );
    crate::db::workflows::delete_workflow(&conn, "wf").unwrap();
    assert_eq!(
        effective(&conn, &origin).unwrap().level,
        TrustLevel::Standard
    );
    assert_eq!(room_level(&conn, "x"), TrustLevel::Standard);
    assert_eq!(for_agent(&conn, &origin, CODEX).level, TrustLevel::Standard);
    assert_eq!(
        for_agent(&conn, &origin, CLAUDE).level,
        TrustLevel::Standard
    );
    // The deleted run holds its rooms to Standard, even over their own level.
    assert_eq!(room_level(&conn, "granting"), TrustLevel::Standard);
}

#[test]
fn deleting_a_run_holds_its_rooms_to_standard_for_every_agent() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    bare_workflow(&conn, "wf");
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Full);
    set_agent(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        CODEX,
        TrustLevel::Trusted,
    );
    run_with_room(&conn, "wf", "run", "x");
    let origin = run_origin("x", "run");
    assert_eq!(
        for_agent(&conn, &origin, CODEX).level,
        TrustLevel::Trusted,
        "control"
    );
    crate::db::workflows::delete_run(&conn, "run").unwrap();
    // The deleted run holds its rooms to Standard for every agent.
    assert_eq!(for_agent(&conn, &origin, CODEX).level, TrustLevel::Standard);
    assert_eq!(
        for_agent(&conn, &origin, CLAUDE).level,
        TrustLevel::Standard
    );
}

// RED-5 — a worker room follows its principal's level for each agent: the
// owner's row for an agent in the principal holds that agent in the worker.
#[test]
fn a_worker_room_follows_its_principals_row_for_each_agent() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    delegate(&conn, "p", "c");
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Full);
    set_agent(
        &conn,
        TrustScope::Room,
        Some("p"),
        CODEX,
        TrustLevel::Standard,
    );
    let worker = TrustOrigin::room("c");
    assert_eq!(for_agent(&conn, &worker, CODEX).level, TrustLevel::Standard);
    assert_eq!(for_agent(&conn, &worker, CLAUDE).level, TrustLevel::Full);
    assert_eq!(effective(&conn, &worker).unwrap().level, TrustLevel::Full);
    assert_eq!(
        effective_for_agent_under(&conn, "p", CODEX).unwrap().level,
        TrustLevel::Standard
    );
}

// Argon (b) — the walk goes on past a room that only confines, keeping its
// stricter cap: a granting room further up never lifts it.
#[test]
fn continuing_past_a_confining_room_keeps_its_stricter_cap() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    delegate(&conn, "gp", "p");
    delegate(&conn, "p", "c");
    set(&conn, TrustScope::Room, Some("gp"), TrustLevel::Trusted);
    conn.execute(
        "INSERT INTO trust_settings (scope, scope_id, level, set_by, set_at, grants) \
         VALUES ('room', 'p', 'standard', 'agent', 'now', 0)",
        [],
    )
    .unwrap();
    let worker = TrustOrigin::room("c");
    assert_eq!(
        effective(&conn, &worker).unwrap().level,
        TrustLevel::Standard
    );
    assert_eq!(for_agent(&conn, &worker, CODEX).level, TrustLevel::Standard);
    assert_eq!(
        effective_under(&conn, "p").unwrap().level,
        TrustLevel::Standard
    );
}

// RED-5 on deletion — the deleted principal's row for an agent stays the
// worker's cap for that agent.
#[test]
fn deleting_a_principal_room_holds_its_worker_rooms_to_standard_for_every_agent() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["p", "c"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Trusted);
    set_agent(
        &conn,
        TrustScope::Room,
        Some("p"),
        CODEX,
        TrustLevel::Standard,
    );
    delegate(&conn, "p", "c");
    let worker = TrustOrigin::room("c");
    assert_eq!(
        for_agent(&conn, &worker, CODEX).level,
        TrustLevel::Standard,
        "control"
    );
    crate::db::discussions::delete_discussion(&conn, "p").unwrap();
    // The deleted principal holds its worker to Standard for every agent.
    assert_eq!(for_agent(&conn, &worker, CODEX).level, TrustLevel::Standard);
    assert_eq!(
        for_agent(&conn, &worker, CLAUDE).level,
        TrustLevel::Standard
    );
    assert_eq!(room_level(&conn, "c"), TrustLevel::Standard);
}

/// Codex's launch level from `origin` (switch off) and what human rows alone give it.
fn codex_levels(conn: &Connection, origin: &TrustOrigin) -> (TrustLevel, TrustLevel) {
    let codex = crate::models::AgentType::Codex;
    let launch = crate::core::access_launch::level_for(conn, origin, &codex, false)
        .unwrap()
        .0;
    let human = human_effective_for_agent(conn, origin, CODEX)
        .unwrap()
        .level;
    (launch, human)
}

/// A Full row the old switch left for Codex, granting as the switch wrote it.
fn switch_row(conn: &Connection, room: &str) {
    set_agent_level_as(
        conn,
        TrustScope::Room,
        Some(room),
        CODEX,
        TrustLevel::Full,
        AgentLevelOrigin::Migration,
        "boot",
        Gated::Yes,
    )
    .unwrap();
}

// Note 3 — an old-switch row on a worker room never passes its principal.
#[test]
fn an_old_switch_row_on_a_worker_room_stays_under_its_principal() {
    let conn = connection();
    for room in ["p", "c"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Trusted);
    delegate(&conn, "p", "c");
    switch_row(&conn, "c");
    assert_eq!(
        codex_levels(&conn, &TrustOrigin::room("p")).0,
        TrustLevel::Trusted
    );
    assert_eq!(
        codex_levels(&conn, &TrustOrigin::room("c")),
        (TrustLevel::Trusted, TrustLevel::Standard)
    );
}

// RED-7a — deleting a principal that held Codex at Standard keeps the worker's
// old-switch row under it, with no instance level and under a Full one.
#[test]
fn deleting_a_principal_lowers_the_old_switch_row_of_its_worker() {
    for instance in [None, Some(TrustLevel::Full)] {
        let conn = connection();
        if let Some(level) = instance {
            set(&conn, TrustScope::Instance, None, level);
        }
        for room in ["p", "c"] {
            bare_room(&conn, room, None);
        }
        set_agent(
            &conn,
            TrustScope::Room,
            Some("p"),
            CODEX,
            TrustLevel::Standard,
        );
        delegate(&conn, "p", "c");
        switch_row(&conn, "c");
        let worker = TrustOrigin::room("c");
        let held = codex_levels(&conn, &worker);
        assert_eq!(
            held.0,
            TrustLevel::Standard,
            "control, instance {instance:?}"
        );
        assert!(crate::db::discussions::delete_discussion(&conn, "p").unwrap());
        assert_eq!(codex_levels(&conn, &worker), held, "instance {instance:?}");
        assert_eq!(
            get_agent_row(&conn, TrustScope::Room, Some("c"), CODEX).unwrap(),
            Some((TrustLevel::Standard, AgentLevelOrigin::Migration, false)),
            "lowered, it keeps its origin and only confines"
        );
    }
}

// RED-7a through a middle room: G holds Codex at Standard over M, M over C.
#[test]
fn deleting_a_middle_room_lowers_the_old_switch_row_below_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["g", "m", "c"] {
        bare_room(&conn, room, None);
    }
    set_agent(
        &conn,
        TrustScope::Room,
        Some("g"),
        CODEX,
        TrustLevel::Standard,
    );
    delegate(&conn, "g", "m");
    delegate(&conn, "m", "c");
    switch_row(&conn, "c");
    let worker = TrustOrigin::room("c");
    let held = codex_levels(&conn, &worker);
    assert_eq!(held.0, TrustLevel::Standard, "control");
    assert!(crate::db::discussions::delete_discussion(&conn, "m").unwrap());
    assert_eq!(codex_levels(&conn, &worker), held);
}

// RED-7b — the principal's own Standard, handed on as a confining level, holds
// the worker's old-switch row too.
#[test]
fn deleting_a_standard_principal_keeps_the_old_switch_row_of_its_worker_at_standard() {
    let conn = connection();
    for room in ["p", "c"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Standard);
    delegate(&conn, "p", "c");
    switch_row(&conn, "c");
    let worker = TrustOrigin::room("c");
    assert_eq!(
        codex_levels(&conn, &worker).0,
        TrustLevel::Standard,
        "control"
    );
    assert!(crate::db::discussions::delete_discussion(&conn, "p").unwrap());
    assert_eq!(codex_levels(&conn, &worker).0, TrustLevel::Standard);
}

// The rooms of a deleted run: an old-switch row above the workflow's level
// for the agent is lowered to it, its origin kept.
#[test]
fn deleting_a_run_lowers_the_old_switch_rows_of_its_rooms() {
    let conn = connection();
    bare_workflow(&conn, "wf");
    set_agent(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        CODEX,
        TrustLevel::Trusted,
    );
    run_with_room(&conn, "wf", "run", "room");
    switch_row(&conn, "room");
    conn.execute("DELETE FROM workflow_runs WHERE id = 'run'", [])
        .unwrap();
    assert_eq!(
        get_agent_row(&conn, TrustScope::Room, Some("room"), CODEX).unwrap(),
        Some((TrustLevel::Trusted, AgentLevelOrigin::Migration, false))
    );
}

// Turning the switch either way keeps an old-switch row that only confines.
#[test]
fn the_switch_keeps_an_old_switch_row_that_only_confines() {
    for switch_on in [true, false] {
        let conn = connection();
        bare_room(&conn, "c", None);
        set(&conn, TrustScope::Room, Some("c"), TrustLevel::Trusted);
        set_agent_level_as(
            &conn,
            TrustScope::Room,
            Some("c"),
            CODEX,
            TrustLevel::Trusted,
            AgentLevelOrigin::Migration,
            "Kronn",
            Gated::No,
        )
        .unwrap();
        apply_agent_switch(&conn, CODEX, switch_on, "Romu").unwrap();
        assert_eq!(
            get_agent_row(&conn, TrustScope::Room, Some("c"), CODEX).unwrap(),
            Some((TrustLevel::Trusted, AgentLevelOrigin::Migration, false)),
            "switch on: {switch_on}"
        );
    }
}

/// The old switch's Standard row for Codex in `room`, left by turning it off
/// under a Full room.
fn switch_off_row(conn: &Connection, room: &str) {
    set_agent_level_as(
        conn,
        TrustScope::Room,
        Some(room),
        CODEX,
        TrustLevel::Standard,
        AgentLevelOrigin::Migration,
        "boot",
        Gated::Yes,
    )
    .unwrap();
}

// A principal confined by the old switch confines its workers too, though
// human rows alone would give them Full.
#[test]
fn a_worker_room_stays_under_its_principals_old_switch_row() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["p", "c"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Full);
    switch_off_row(&conn, "p");
    delegate(&conn, "p", "c");
    assert_eq!(
        codex_levels(&conn, &TrustOrigin::room("p")).0,
        TrustLevel::Standard
    );
    assert_eq!(
        codex_levels(&conn, &TrustOrigin::room("c")).0,
        TrustLevel::Standard
    );
}

// Deleting a middle room hands on the cap an old-switch row put above it.
#[test]
fn deleting_a_middle_room_keeps_the_cap_an_old_switch_row_put_above_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["g", "m", "c"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("g"), TrustLevel::Full);
    switch_off_row(&conn, "g");
    delegate(&conn, "g", "m");
    delegate(&conn, "m", "c");
    let worker = TrustOrigin::room("c");
    assert_eq!(
        codex_levels(&conn, &worker).0,
        TrustLevel::Standard,
        "control"
    );
    assert!(crate::db::discussions::delete_discussion(&conn, "m").unwrap());
    assert_eq!(codex_levels(&conn, &worker).0, TrustLevel::Standard);
}

// A worker's old-switch row already at the cap still only confines once its
// principal is gone, so human rows are read under the cap too.
#[test]
fn deleting_a_principal_turns_an_old_switch_row_at_its_cap_into_a_cap() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["p", "c"] {
        bare_room(&conn, room, None);
    }
    set_agent(
        &conn,
        TrustScope::Room,
        Some("p"),
        CODEX,
        TrustLevel::Standard,
    );
    delegate(&conn, "p", "c");
    switch_off_row(&conn, "c");
    let worker = TrustOrigin::room("c");
    let held = codex_levels(&conn, &worker);
    assert_eq!(
        held,
        (TrustLevel::Standard, TrustLevel::Standard),
        "control"
    );
    assert!(crate::db::discussions::delete_discussion(&conn, "p").unwrap());
    assert_eq!(codex_levels(&conn, &worker), held);
    assert_eq!(
        get_agent_row(&conn, TrustScope::Room, Some("c"), CODEX).unwrap(),
        Some((TrustLevel::Standard, AgentLevelOrigin::Migration, false))
    );
}

fn agent_row_set_by(conn: &Connection, room: &str) -> String {
    conn.query_row(
        "SELECT set_by FROM trust_agent_levels WHERE scope = 'room' AND scope_id = ?1 AND agent = ?2",
        [room, CODEX],
        |row| row.get(0),
    )
    .unwrap()
}

/// w0 at Full holding Codex at Standard, and its run's room with the old
/// switch's Full row for Codex.
fn workflow_holding_codex_over_its_run_room(conn: &Connection) {
    bare_workflow(conn, "w0");
    set(conn, TrustScope::Workflow, Some("w0"), TrustLevel::Full);
    set_agent(
        conn,
        TrustScope::Workflow,
        Some("w0"),
        CODEX,
        TrustLevel::Standard,
    );
    run_with_room(conn, "w0", "run0", "r5");
    switch_row(conn, "r5");
}

// RED-9 — deleting the workflow hands its caps to its runs' rooms exactly as
// deleting the run does, though the cascade has already removed the workflow.
#[test]
fn deleting_a_workflow_caps_its_run_rooms_as_deleting_the_run_does() {
    let by_run = connection();
    workflow_holding_codex_over_its_run_room(&by_run);
    by_run
        .execute("DELETE FROM workflow_runs WHERE id = 'run0'", [])
        .unwrap();
    let by_workflow = connection();
    workflow_holding_codex_over_its_run_room(&by_workflow);
    crate::db::workflows::delete_workflow(&by_workflow, "w0").unwrap();
    let paths = [(&by_run, "run run0"), (&by_workflow, "workflow w0")];
    for (conn, what) in paths {
        assert_eq!(
            get_agent_row(conn, TrustScope::Room, Some("r5"), CODEX).unwrap(),
            Some((TrustLevel::Standard, AgentLevelOrigin::Migration, false)),
            "{what}"
        );
        assert_eq!(
            codex_levels(conn, &TrustOrigin::room("r5")).0,
            TrustLevel::Standard,
            "{what}"
        );
    }
    for (conn, what) in paths {
        assert_eq!(
            agent_row_set_by(conn, "r5"),
            format!("Kronn ({what} was deleted)")
        );
    }
}

// A row a deletion lowers says so; one it leaves keeps its writer.
#[test]
fn a_row_a_deletion_lowers_names_the_deletion() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["p", "c", "own"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Standard);
    set_agent(
        &conn,
        TrustScope::Room,
        Some("p"),
        CODEX,
        TrustLevel::Standard,
    );
    delegate(&conn, "p", "c");
    delegate(&conn, "p", "own");
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("c"),
        TrustLevel::Full,
        "agent",
        Gated::No,
    )
    .unwrap();
    switch_row(&conn, "c");
    set(&conn, TrustScope::Room, Some("own"), TrustLevel::Full);
    // `low` confines at q's cap already: the deletion of q leaves its rows.
    for room in ["q", "low"] {
        bare_room(&conn, room, None);
    }
    set(&conn, TrustScope::Room, Some("q"), TrustLevel::Trusted);
    delegate(&conn, "q", "low");
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("low"),
        TrustLevel::Trusted,
        "agent",
        Gated::No,
    )
    .unwrap();
    set_agent_level_as(
        &conn,
        TrustScope::Room,
        Some("low"),
        CODEX,
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "agent",
        Gated::No,
    )
    .unwrap();
    crate::db::discussions::delete_discussion(&conn, "p").unwrap();
    crate::db::discussions::delete_discussion(&conn, "q").unwrap();
    let lowered = "Kronn (room p was deleted)";
    assert_eq!(agent_row_set_by(&conn, "c"), lowered);
    let setting = get_setting(&conn, TrustScope::Room, Some("c")).unwrap();
    assert_eq!(setting.level, Some(TrustLevel::Standard));
    assert_eq!(setting.set_by.as_deref(), Some(lowered));
    let own = get_setting(&conn, TrustScope::Room, Some("own")).unwrap();
    assert_eq!(own.set_by.as_deref(), Some("Romu"));
    let low = get_setting(&conn, TrustScope::Room, Some("low")).unwrap();
    assert_eq!(
        (low.level, low.set_by.as_deref()),
        (Some(TrustLevel::Trusted), Some("agent"))
    );
    assert_eq!(
        get_agent_row(&conn, TrustScope::Room, Some("low"), CODEX).unwrap(),
        Some((TrustLevel::Trusted, AgentLevelOrigin::Human, false))
    );
    assert_eq!(agent_row_set_by(&conn, "low"), "agent");
}

/// A discussion `room` of workflow run `run` (of `workflow`), without the rows
/// around them.
fn run_room(conn: &Connection, workflow: &str, run: &str, room: &str) {
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO workflow_runs (id, workflow_id, started_at) VALUES (?1, ?2, 'now')",
        [run, workflow],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO discussions (id, title, workflow_run_id, created_at, updated_at) \
         VALUES (?1, ?1, ?2, 'now', 'now')",
        [room, run],
    )
    .unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
}

/// A workflow lowered to Standard holds the workers its rooms
/// delegate to (a Delegate Subtasks room), though their tokens carry no run.
#[test]
fn a_worker_is_held_to_the_workflow_of_the_room_that_delegated_to_it() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );
    run_room(&conn, "wf", "run-wf", "wf-delegate-1");
    delegate(&conn, "wf-delegate-1", "worker");
    delegate(&conn, "worker", "sub-worker");
    for room in ["wf-delegate-1", "worker", "sub-worker"] {
        let trust = effective(&conn, &TrustOrigin::room(room)).unwrap();
        assert_eq!(
            (trust.level, trust.source, trust.source_id.as_deref()),
            (TrustLevel::Standard, TrustScope::Workflow, Some("wf")),
            "{room}"
        );
        assert!(level_grants(
            &conn,
            &TrustOrigin::room(room),
            TrustApproval::QuickExecLine
        )
        .unwrap()
        .is_none());
    }
    // A Full workflow never raises a Standard instance.
    set(&conn, TrustScope::Instance, None, TrustLevel::Standard);
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Full);
    let held = effective(&conn, &TrustOrigin::room("worker")).unwrap();
    assert_eq!(held.level, TrustLevel::Standard);
}

/// A room or a run a held launch opens is held to that launch's
/// level: what is launched there later (a Quick Prompt's agent, a native
/// responder, a workflow's steps) gets nothing above it.
#[test]
fn what_a_held_launch_opens_is_held_to_its_level() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(
        &conn,
        TrustScope::Room,
        Some("principal"),
        TrustLevel::Standard,
    );
    delegate(&conn, "principal", "worker");
    let worker = TrustOrigin::room("worker");
    record_opener(&conn, Opened::Room("opened"), &worker).unwrap();
    let opened = effective(&conn, &TrustOrigin::room("opened")).unwrap();
    assert_eq!(
        (opened.level, opened.source_id.as_deref()),
        (TrustLevel::Standard, Some("principal"))
    );
    // A run it started: its rooms, and its steps (whose tokens carry the run).
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf-full"),
        TrustLevel::Full,
    );
    run_room(&conn, "wf-full", "run-x", "step-room");
    record_opener(&conn, Opened::Run("run-x"), &worker).unwrap();
    let step = TrustOrigin {
        discussion_ids: vec!["step-room".into()],
        workflow_run_id: Some("run-x".into()),
        ..TrustOrigin::default()
    };
    for origin in [step, TrustOrigin::room("step-room")] {
        let trust = effective(&conn, &origin).unwrap();
        assert_eq!(trust.level, TrustLevel::Standard, "{origin:?}");
    }
    // Forgotten when nothing was opened after all.
    forget_opener(&conn, Opened::Room("opened")).unwrap();
    let forgotten = effective(&conn, &TrustOrigin::room("opened")).unwrap();
    assert_eq!(forgotten.level, TrustLevel::Full);
    // Lowering the opener's own chain later takes back what was granted there.
    set(&conn, TrustScope::Room, Some("principal"), TrustLevel::Full);
    quick_exec_row(&conn, "by-step", true, true);
    grant(
        &conn,
        &TrustOrigin::room("step-room"),
        TrustApproval::QuickExecLine,
        "s",
        None,
        Some(TrustObject::quick_exec("by-step")),
    )
    .unwrap()
    .expect("granted while the opener is Full");
    set(
        &conn,
        TrustScope::Room,
        Some("principal"),
        TrustLevel::Standard,
    );
    assert_eq!(approved(&conn, "by-step"), (None, None));
}

/// An agent whose launch names no room, run or workflow (a host CLI
/// known by its marker only) is never granted by a level; the panel still
/// shows the instance level.
#[test]
fn a_launch_that_names_nothing_is_never_granted_by_a_level() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    let unknown = TrustOrigin {
        project_id: Some("p".into()),
        ..TrustOrigin::default()
    };
    assert!(level_grants(&conn, &unknown, TrustApproval::QuickExecLine)
        .unwrap()
        .is_none());
    assert_eq!(effective(&conn, &unknown).unwrap().level, TrustLevel::Full);
}

fn room_row(conn: &Connection, room: &str) {
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) VALUES (?1, ?1, 'now', 'now')",
        [room],
    )
    .unwrap();
}

/// A launch that names no room or run (an audit step agent, a host
/// CLI seen by its marker) holds what it opens to Standard: nothing it was
/// held to can be read back, so nothing it opens runs at the instance level.
#[test]
fn what_a_launch_naming_nothing_opens_is_held_to_standard() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    let unnamed = TrustOrigin {
        project_id: Some("p".into()),
        ..TrustOrigin::default()
    };
    record_opener(&conn, Opened::Room("opened-room"), &unnamed).unwrap();
    record_opener(&conn, Opened::Run("opened-run"), &unnamed).unwrap();
    let room = effective(&conn, &TrustOrigin::room("opened-room")).unwrap();
    assert_eq!(
        (room.level, room.source_id.as_deref()),
        (TrustLevel::Standard, Some(UNNAMED_OPENER))
    );
    let step = TrustOrigin {
        workflow_run_id: Some("opened-run".into()),
        ..TrustOrigin::default()
    };
    assert_eq!(effective(&conn, &step).unwrap().level, TrustLevel::Standard);
    assert!(level_grants(&conn, &step, TrustApproval::QuickExecLine)
        .unwrap()
        .is_none());
}

/// A lender that is deleted holds what it lent to Standard instead
/// of freeing it: a principal room (its task rows go with it), a room that
/// opened another, and a run (its rooms, the runs it started, what it opened).
#[test]
fn a_deleted_lender_holds_what_it_lent_to_standard() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    for room in ["principal", "opener"] {
        room_row(&conn, room);
    }
    delegate(&conn, "principal", "worker");
    record_opener(&conn, Opened::Room("opened"), &TrustOrigin::room("opener")).unwrap();
    run_room(&conn, "wf", "run-gone", "run-room");
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, started_at, parent_run_id) \
         VALUES ('child-run', 'wf', 'now', 'run-gone')",
        [],
    )
    .unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    let opened_by_run = TrustOrigin {
        workflow_run_id: Some("run-gone".into()),
        ..TrustOrigin::default()
    };
    record_opener(&conn, Opened::Room("run-opened"), &opened_by_run).unwrap();
    let child = TrustOrigin {
        workflow_run_id: Some("child-run".into()),
        ..TrustOrigin::default()
    };
    let held = |conn: &Connection, origin: &TrustOrigin| effective(conn, origin).unwrap().level;
    for origin in [
        TrustOrigin::room("worker"),
        TrustOrigin::room("opened"),
        TrustOrigin::room("run-room"),
        TrustOrigin::room("run-opened"),
        child.clone(),
    ] {
        assert_eq!(held(&conn, &origin), TrustLevel::Full, "{origin:?}");
    }
    for room in ["principal", "opener"] {
        conn.execute("DELETE FROM discussions WHERE id = ?1", [room])
            .unwrap();
    }
    conn.execute("DELETE FROM workflow_runs WHERE id = 'run-gone'", [])
        .unwrap();
    for origin in [
        TrustOrigin::room("worker"),
        TrustOrigin::room("opened"),
        TrustOrigin::room("run-room"),
        TrustOrigin::room("run-opened"),
        child,
    ] {
        assert_eq!(held(&conn, &origin), TrustLevel::Standard, "{origin:?}");
    }
}

/// A grant a run's step got is judged again by that run's lenders:
/// lowering the room that started the run takes it back.
#[test]
fn lowering_the_opener_of_a_run_takes_back_what_its_steps_were_granted() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    run_room(&conn, "wf", "run-y", "run-y-room");
    record_opener(&conn, Opened::Run("run-y"), &TrustOrigin::room("opener")).unwrap();
    let step = TrustOrigin {
        workflow_run_id: Some("run-y".into()),
        ..TrustOrigin::default()
    };
    quick_exec_row(&conn, "by-run", true, true);
    grant(
        &conn,
        &step,
        TrustApproval::QuickExecLine,
        "s",
        None,
        Some(TrustObject::quick_exec("by-run")),
    )
    .unwrap()
    .expect("granted while the opener is Full");
    set(
        &conn,
        TrustScope::Room,
        Some("opener"),
        TrustLevel::Standard,
    );
    assert_eq!(approved(&conn, "by-run"), (None, None));
}

/// The validation room of an audit an agent launched is held to
/// that agent's level; one a human launched keeps the instance level.
#[test]
fn the_validation_room_of_an_agent_s_audit_is_held_to_its_level() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("held"), TrustLevel::Standard);
    conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
    for (run, room) in [
        ("audit-agent", "validate-agent"),
        ("audit-human", "validate-human"),
    ] {
        crate::db::audit_runs::insert_running(&conn, run, "p", "Full", "ClaudeCode", Utc::now())
            .unwrap();
        room_row(&conn, room);
        crate::db::audit_runs::set_validation_discussion(&conn, run, room).unwrap();
    }
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    record_opener(
        &conn,
        Opened::Audit("audit-agent"),
        &TrustOrigin::room("held"),
    )
    .unwrap();
    let agent = effective(&conn, &TrustOrigin::room("validate-agent")).unwrap();
    assert_eq!(
        (agent.level, agent.source_id.as_deref()),
        (TrustLevel::Standard, Some("held"))
    );
    let human = effective(&conn, &TrustOrigin::room("validate-human")).unwrap();
    assert_eq!(human.level, TrustLevel::Full);
}

/// A deleted audit run an agent opened holds its validation room
/// to Standard: a project deleted without its rooms takes its audit runs
/// (cascade) and leaves the room. A human's audit room keeps its level.
#[test]
fn a_deleted_audit_keeps_its_validation_room_held() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    set(
        &conn,
        TrustScope::Room,
        Some("agent-room"),
        TrustLevel::Standard,
    );
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at) \
         VALUES ('p', 'P', '/srv/p', 'now', 'now')",
        [],
    )
    .unwrap();
    for (run, room) in [
        ("audit-agent", "validate-agent"),
        ("audit-human", "validate-human"),
    ] {
        crate::db::audit_runs::insert_running(&conn, run, "p", "Full", "ClaudeCode", Utc::now())
            .unwrap();
        room_row(&conn, room);
        crate::db::audit_runs::set_validation_discussion(&conn, run, room).unwrap();
    }
    // Agent audits whose room is gone or was never named: nothing to hold.
    for (run, room) in [("audit-orphan", "gone-room"), ("audit-blank", "")] {
        crate::db::audit_runs::insert_running(&conn, run, "p", "Full", "ClaudeCode", Utc::now())
            .unwrap();
        crate::db::audit_runs::set_validation_discussion(&conn, run, room).unwrap();
    }
    for run in ["audit-agent", "audit-orphan", "audit-blank"] {
        record_opener(&conn, Opened::Audit(run), &TrustOrigin::room("agent-room")).unwrap();
    }
    let level =
        |conn: &Connection, room: &str| effective(conn, &TrustOrigin::room(room)).unwrap().level;
    assert_eq!(level(&conn, "validate-agent"), TrustLevel::Standard);
    assert_eq!(level(&conn, "validate-human"), TrustLevel::Full);

    assert!(crate::db::projects::delete_project(&conn, "p").unwrap());
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        count("SELECT COUNT(*) FROM audit_runs"),
        0,
        "the delete cascades to the audit runs"
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM discussions WHERE id IN ('validate-agent', 'validate-human')"),
        2,
        "the validation rooms survive"
    );
    assert_eq!(level(&conn, "validate-agent"), TrustLevel::Standard);
    assert_eq!(level(&conn, "validate-human"), TrustLevel::Full);
    assert_eq!(
        count("SELECT COUNT(*) FROM trust_lenders WHERE opened_kind = 'audit'"),
        0
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM trust_lenders \
             WHERE opened_id IN ('validate-human', 'gone-room', '')"
        ),
        0
    );
}

/// A row that only confines an agent on a run's room does not make the room's
/// level its own: the run's workflow, lowered later, still caps that agent.
#[test]
fn a_confining_agent_row_leaves_the_run_workflow_capping_its_room() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    bare_workflow(&conn, "wf");
    set(&conn, TrustScope::Workflow, Some("wf"), TrustLevel::Full);
    run_with_room(&conn, "wf", "run", "r");
    set_agent_level_as(
        &conn,
        TrustScope::Room,
        Some("r"),
        CLAUDE,
        TrustLevel::Trusted,
        AgentLevelOrigin::Human,
        "agent",
        Gated::No,
    )
    .unwrap();
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );
    let room = TrustOrigin::room("r");
    assert_eq!(for_agent(&conn, &room, CLAUDE).level, TrustLevel::Standard);
    let (level, _, _) = crate::core::access_launch::level_for(
        &conn,
        &room,
        &crate::models::AgentType::ClaudeCode,
        false,
    )
    .unwrap();
    assert_eq!(level, TrustLevel::Standard);
}

/// An agent's row in the room that opened another holds that agent in the
/// room it opened; another agent follows the opener's level.
#[test]
fn an_agents_row_in_the_opener_caps_that_agent_in_the_room_it_opened() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    room_row(&conn, "opener");
    set_agent(
        &conn,
        TrustScope::Room,
        Some("opener"),
        CODEX,
        TrustLevel::Standard,
    );
    record_opener(&conn, Opened::Room("opened"), &TrustOrigin::room("opener")).unwrap();
    let opened = TrustOrigin::room("opened");
    assert_eq!(for_agent(&conn, &opened, CODEX).level, TrustLevel::Standard);
    assert_eq!(for_agent(&conn, &opened, CLAUDE).level, TrustLevel::Full);
    set(&conn, TrustScope::Room, Some("opener"), TrustLevel::Trusted);
    assert_eq!(for_agent(&conn, &opened, CLAUDE).level, TrustLevel::Trusted);
    assert_eq!(
        effective(&conn, &opened).unwrap().level,
        TrustLevel::Trusted
    );
}

/// Owner decision 01/12: an exception the owner gave an agent in a lender
/// follows it into what that lender opened, and never goes past it.
#[test]
fn an_agents_exception_in_the_opener_follows_it_into_the_room_it_opened() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    room_row(&conn, "opener");
    set(
        &conn,
        TrustScope::Room,
        Some("opener"),
        TrustLevel::Standard,
    );
    set_agent(
        &conn,
        TrustScope::Room,
        Some("opener"),
        CODEX,
        TrustLevel::Trusted,
    );
    record_opener(&conn, Opened::Room("opened"), &TrustOrigin::room("opener")).unwrap();
    let opened = TrustOrigin::room("opened");
    assert_eq!(for_agent(&conn, &opened, CODEX).level, TrustLevel::Trusted);
    assert_eq!(
        for_agent(&conn, &opened, CLAUDE).level,
        TrustLevel::Standard
    );
    assert_eq!(
        effective(&conn, &opened).unwrap().level,
        TrustLevel::Standard
    );
}

fn launch_level(conn: &Connection, origin: &TrustOrigin, switch_on: bool) -> TrustLevel {
    crate::core::access_launch::level_for(
        conn,
        origin,
        &crate::models::AgentType::ClaudeCode,
        switch_on,
    )
    .unwrap()
    .0
}

/// Argon merge review, finding 1: an old-switch row at Full in a lender whose
/// human level is Standard never lifts what that lender opened.
#[test]
fn an_old_switch_row_in_a_lender_never_lifts_what_it_opened() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    room_row(&conn, "lender");
    set(
        &conn,
        TrustScope::Room,
        Some("lender"),
        TrustLevel::Standard,
    );
    set_agent_level(
        &conn,
        TrustScope::Room,
        Some("lender"),
        CLAUDE,
        TrustLevel::Full,
        AgentLevelOrigin::Migration,
        "migration",
    )
    .unwrap();
    record_opener(&conn, Opened::Room("opened"), &TrustOrigin::room("lender")).unwrap();
    set(&conn, TrustScope::Room, Some("opened"), TrustLevel::Full);
    let opened = TrustOrigin::room("opened");
    for switch_on in [false, true] {
        assert_eq!(
            launch_level(&conn, &opened, switch_on),
            TrustLevel::Standard
        );
    }
}

/// Argon merge review, finding 2: a room level that only confines leaves its
/// run's workflow capping the room, as the rooms' walk and a launch read it.
#[test]
fn a_confining_room_level_leaves_the_run_workflow_capping_its_room() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    bare_workflow(&conn, "wf");
    run_with_room(&conn, "wf", "run", "r");
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("r"),
        TrustLevel::Trusted,
        "agent",
        Gated::No,
    )
    .unwrap();
    assert!(
        !get_setting(&conn, TrustScope::Room, Some("r"))
            .unwrap()
            .grants
    );
    let room = TrustOrigin::room("r");
    assert_eq!(effective(&conn, &room).unwrap().level, TrustLevel::Standard);
    assert_eq!(for_agent(&conn, &room, CLAUDE).level, TrustLevel::Standard);
    assert_eq!(launch_level(&conn, &room, false), TrustLevel::Standard);
}

/// Argon merge review, finding 3: a room a parent will delegate to is capped by
/// the parent's run as it will be once it exists, even when the parent's own
/// level grants.
#[test]
fn a_room_not_created_yet_is_capped_by_its_parents_run() {
    let conn = connection();
    set(&conn, TrustScope::Instance, None, TrustLevel::Full);
    bare_workflow(&conn, "wf");
    run_with_room(&conn, "wf", "run", "p");
    set(
        &conn,
        TrustScope::Workflow,
        Some("wf"),
        TrustLevel::Standard,
    );
    set(&conn, TrustScope::Room, Some("p"), TrustLevel::Trusted);
    assert_eq!(
        effective_under(&conn, "p").unwrap().level,
        TrustLevel::Standard
    );
    assert_eq!(
        effective_for_agent_under(&conn, "p", CODEX).unwrap().level,
        TrustLevel::Standard
    );
    // Once the room exists, it reads the same.
    delegate(&conn, "p", "c");
    assert_eq!(
        effective(&conn, &TrustOrigin::room("c")).unwrap().level,
        TrustLevel::Standard
    );
    assert_eq!(
        for_agent(&conn, &TrustOrigin::room("c"), CODEX).level,
        TrustLevel::Standard
    );
}

/// Argon merge review, finding 4: two rooms with the same rows but different
/// lenders are not twins for the judge.
#[test]
fn rooms_with_the_same_rows_but_other_lenders_are_measured_apart() {
    let conn = connection();
    bare_workflow(&conn, "wf");
    run_with_room(&conn, "wf", "run", "with-run");
    room_row(&conn, "plain");
    room_row(&conn, "opened");
    room_row(&conn, "opener");
    record_opener(&conn, Opened::Room("opened"), &TrustOrigin::room("opener")).unwrap();
    for room in ["with-run", "plain", "opened"] {
        set(&conn, TrustScope::Room, Some(room), TrustLevel::Full);
    }
    let mut kept = scopes_by_rows(&conn, TrustScope::Room, None).unwrap();
    kept.sort();
    assert_eq!(kept, vec!["opened", "plain", "with-run"]);
}
