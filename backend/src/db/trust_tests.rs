//! KT-1492 — storage, resolution (narrowest explicit setting wins) and journal.
use super::*;
use crate::db::migrations;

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
    grant(
        &conn,
        &TrustOrigin::room("room"),
        TrustApproval::QuickExecLine,
        "Quick Exec « exec qe1 »",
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
fn the_journal_keeps_at_most_ten_thousand_rows() {
    let conn = connection();
    let recent = Utc::now().to_rfc3339();
    insert_old_rows(&conn, AUDIT_MAX_ROWS + 50, &recent, 0);
    set(&conn, TrustScope::Instance, None, TrustLevel::Trusted);
    assert!(
        journal_rows(&conn) <= AUDIT_MAX_ROWS,
        "{}",
        journal_rows(&conn)
    );
    // The newest line, the one just written, is the one kept.
    assert_eq!(audit_entries(&conn, 1).unwrap()[0].event, "setting");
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
