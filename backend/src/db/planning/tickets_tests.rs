//! KT-2695 — one creator per ticket, one owner per task.
use super::*;

fn connection() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) VALUES ('d', 'Plan', 'now', 'now')",
        [],
    )
    .unwrap();
    for (pk, session) in [(1, "one"), (2, "two")] {
        conn.execute(
            "INSERT INTO discussion_sessions (id, disc_id, agent_type, session_id, role, status, joined_at)
             VALUES (?1, 'd', 'Codex', ?2, 'peer', 'active', 'now')",
            params![pk, session],
        )
        .unwrap();
    }
    conn
}

fn cli(session: &str) -> PlanningActor {
    PlanningActor {
        kind: PlanningActorKind::Agent,
        id: Some("Codex".into()),
        session_id: Some(session.into()),
        ..Default::default()
    }
}

fn task(conn: &Connection) -> String {
    let request = serde_json::from_value(serde_json::json!({"title": "One", "status": "todo"}));
    create_task(conn, &request.unwrap()).unwrap().summary.id
}

fn linked() -> PlanningTicket {
    PlanningTicket {
        kind: "github".into(),
        state: "linked".into(),
        key: Some("#7".into()),
        url: Some("https://forge.example/o/r/issues/7".into()),
        error: None,
    }
}

#[test]
fn of_two_agents_one_gets_the_task_and_the_other_learns_who_has_it() {
    let conn = connection();
    let id = task(&conn);
    let taken = take_task(&conn, &id, None, &cli("one")).unwrap();
    assert!(!taken.already);
    assert_eq!(taken.task.summary.status, PlanningTaskStatus::InProgress);
    assert_eq!(taken.task.summary.assignees[0].cli_session_id, Some(1));

    let refused = take_task(&conn, &id, None, &cli("two")).unwrap_err();
    assert!(refused.downcast_ref::<NotFree>().is_some(), "{refused}");
    assert!(refused.to_string().contains("taken by Codex"), "{refused}");
    assert!(take_task(&conn, &id, None, &cli("one")).unwrap().already);
}

#[test]
fn undoing_gives_back_only_what_this_take_changed() {
    let conn = connection();
    let id = task(&conn);
    let taken = take_task(&conn, &id, None, &cli("one")).unwrap();
    let again = take_task(&conn, &id, None, &cli("one")).unwrap();
    assert!(
        !undo_take(&conn, &again, &cli("one")).unwrap(),
        "it was already theirs"
    );
    assert!(undo_take(&conn, &taken, &cli("one")).unwrap());
    let free = get_task(&conn, &id).unwrap().unwrap();
    assert_eq!(free.summary.status, PlanningTaskStatus::Todo);
    assert!(free.summary.assignees.is_empty());

    let taken = take_task(&conn, &id, None, &cli("one")).unwrap();
    let edit = serde_json::from_value(serde_json::json!({"description": "changed"})).unwrap();
    update_task(&conn, &id, &edit).unwrap();
    assert!(!undo_take(&conn, &taken, &cli("one")).unwrap());
    let kept = get_task(&conn, &id).unwrap().unwrap();
    assert_eq!(kept.summary.status, PlanningTaskStatus::InProgress);
}

#[test]
fn a_closed_or_waiting_task_is_not_taken() {
    let conn = connection();
    for status in ["done", "blocked"] {
        let id = task(&conn);
        let edit = serde_json::from_value(serde_json::json!({"status": status})).unwrap();
        update_task(&conn, &id, &edit).unwrap();
        let refused = take_task(&conn, &id, None, &cli("one")).unwrap_err();
        assert!(refused.downcast_ref::<NotFree>().is_some(), "{refused}");
    }
}

#[test]
fn one_call_creates_a_lost_answer_is_looked_for_and_the_address_names_the_task() {
    let conn = connection();
    let id = task(&conn);
    let claim = || claim_ticket(&conn, &id, "github").unwrap();
    let TicketClaim::Create { marker } = claim() else {
        panic!("nothing exists yet")
    };
    assert_eq!(claim(), TicketClaim::Busy, "a second call at the same time");

    let lost = PlanningTicket {
        state: "uncertain".into(),
        key: None,
        url: None,
        ..linked()
    };
    settle_ticket(&conn, &id, &lost, &cli("one")).unwrap();
    assert_eq!(
        claim(),
        TicketClaim::Find {
            marker: marker.clone()
        }
    );
    assert_eq!(claim(), TicketClaim::Busy, "two retries at the same time");
    conn.execute(
        "UPDATE planning_task_tickets SET updated_at = '2026-01-01T00:00:00Z'",
        [],
    )
    .unwrap();
    assert_eq!(claim(), TicketClaim::Find { marker }, "its call is gone");

    settle_ticket(&conn, &id, &linked(), &cli("one")).unwrap();
    assert_eq!(claim(), TicketClaim::Linked(linked()));
    let url = "https://forge.example/o/r/issues/7/";
    assert_eq!(resolve_task_id(&conn, url).unwrap(), id);
    assert_eq!(get_task(&conn, &id).unwrap().unwrap().links.len(), 1);
}

#[test]
fn undoing_keeps_the_role_the_caller_had_before() {
    let conn = connection();
    for role in ["owner", "reviewer"] {
        let id = task(&conn);
        let before = serde_json::from_value(serde_json::json!({
            "assignee": {"kind": "cli", "agent_type": "Codex", "cli_session_id": 1, "role": role}
        }));
        assign_task(&conn, &id, &before.unwrap()).unwrap();
        let taken = take_task(&conn, &id, None, &cli("one")).unwrap();
        assert!(undo_take(&conn, &taken, &cli("one")).unwrap());
        let after = get_task(&conn, &id).unwrap().unwrap().summary;
        assert_eq!(after.status, PlanningTaskStatus::Todo);
        assert_eq!(after.assignees.len(), 1);
        assert_eq!(
            after.assignees[0].role.map(PlanningAssigneeRole::as_str),
            Some(role)
        );
    }
}

#[test]
fn a_reviewer_who_takes_a_running_task_owns_it_and_can_give_it_back() {
    let conn = connection();
    let id = task(&conn);
    let edit = serde_json::from_value(serde_json::json!({"status": "in_progress"})).unwrap();
    update_task(&conn, &id, &edit).unwrap();
    let review = serde_json::from_value(serde_json::json!({
        "assignee": {"kind": "cli", "agent_type": "Codex", "cli_session_id": 1, "role": "reviewer"}
    }));
    assign_task(&conn, &id, &review.unwrap()).unwrap();
    let taken = take_task(&conn, &id, None, &cli("one")).unwrap();
    assert!(!taken.already);
    let role = |conn: &Connection| {
        let task = get_task(conn, &id).unwrap().unwrap().summary;
        (
            task.status,
            task.assignees[0].role.map(PlanningAssigneeRole::as_str),
        )
    };
    assert_eq!(role(&conn), (PlanningTaskStatus::InProgress, Some("owner")));
    assert!(take_task(&conn, &id, None, &cli("two")).is_err());
    assert!(undo_take(&conn, &taken, &cli("one")).unwrap());
    assert_eq!(
        role(&conn),
        (PlanningTaskStatus::InProgress, Some("reviewer"))
    );
}
