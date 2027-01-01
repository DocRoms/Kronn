use rusqlite::{params, Connection};

use super::workflow_revisions::{current, delete, get, list, matching, prune, put_back, Reader};
use super::workflows::{
    delete_workflow, get_workflow, insert_workflow_by, update_workflow_by, written_revision,
};
use crate::models::{Workflow, WorkflowAuthor, WorkflowAuthorKind};

fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn
}

fn workflow(prompt: &str) -> Workflow {
    serde_json::from_value(serde_json::json!({
        "id": "w", "name": "W", "project_id": null, "trigger": {"type": "Manual"},
        "steps": [{"id": "s", "name": "Ask", "step_type": {"type": "Agent"}, "agent": "ClaudeCode",
                   "prompt_template": prompt, "mode": {"type": "Normal"}}],
        "actions": [], "safety": {"sandbox": false, "require_approval": false},
        "enabled": true, "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap()
}

fn person() -> WorkflowAuthor {
    WorkflowAuthor::new(WorkflowAuthorKind::Person, None)
}

fn save(conn: &Connection, workflow: &Workflow) {
    assert!(update_workflow_by(conn, workflow, &person()).unwrap());
}

fn count(conn: &Connection, table: &str) -> u32 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

fn numbers(conn: &Connection) -> Vec<u32> {
    list(conn, "w", Reader::Any)
        .unwrap()
        .iter()
        .map(|r| r.revision)
        .collect()
}

fn run_of(conn: &Connection, id: &str, revision: &str) {
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, started_at, workflow_revision_id)
         VALUES (?1, 'w', 'Success', '2026-01-01T00:00:00Z', ?2)",
        params![id, revision],
    )
    .unwrap();
}

#[test]
fn each_change_of_the_definition_is_a_revision_and_nothing_else_is() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("A"), &WorkflowAuthor::import()).unwrap();
    save(&conn, &workflow("A"));
    let mut local = workflow("A");
    local.pinned = true;
    local.enabled = false;
    save(&conn, &local);
    assert_eq!(numbers(&conn), [1], "pinning and turning off is no change");

    save(&conn, &workflow("B"));
    save(&conn, &workflow("A"));
    let revisions = list(&conn, "w", Reader::Any).unwrap();
    assert_eq!(numbers(&conn), [3, 2, 1], "going back is a change too");
    assert_eq!(revisions[2].author_kind, WorkflowAuthorKind::Import);
    assert_eq!(revisions[0].author_kind, WorkflowAuthorKind::Person);
    assert_eq!(revisions[0].changed, ["prompts/ask.md"]);
    assert!(revisions[2].changed.is_empty());
    assert_eq!(count(&conn, "workflow_revision_blobs"), 3, "A is kept once");
    let second = get(&conn, "w", 2, Reader::Any).unwrap().unwrap();
    assert_eq!(second.files["prompts/ask.md"], "B");
    assert_eq!(second.summary.changed, ["prompts/ask.md"]);
    assert!(get(&conn, "w", 9, Reader::Any).unwrap().is_none());
}

#[test]
fn a_workflow_older_than_its_history_keeps_what_it_was_before_the_first_save() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("old"), &person()).unwrap();
    conn.execute_batch("DELETE FROM workflow_revisions")
        .unwrap();
    save(&conn, &workflow("new"));
    let revisions = list(&conn, "w", Reader::Any).unwrap();
    assert_eq!(revisions[1].author_kind, WorkflowAuthorKind::Unknown);
    let first = get(&conn, "w", 1, Reader::Any).unwrap().unwrap();
    assert_eq!(first.files["prompts/ask.md"], "old");
}

/// The save and its revision are one: with or without the caller's own transaction.
#[test]
fn a_save_whose_revision_cannot_be_kept_changes_nothing() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("A"), &person()).unwrap();
    let before = written_revision(&conn, "w").unwrap();
    conn.execute_batch(
        "CREATE TRIGGER refuse BEFORE INSERT ON workflow_revision_files
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    assert!(update_workflow_by(&conn, &workflow("B"), &person()).is_err());
    assert_eq!(written_revision(&conn, "w").unwrap(), before);

    let tx = conn.unchecked_transaction().unwrap();
    tx.execute("UPDATE workflows SET pinned = 1", []).unwrap();
    assert!(update_workflow_by(&tx, &workflow("B"), &person()).is_err());
    let mut other = workflow("C");
    other.id = "other".into();
    assert!(insert_workflow_by(&tx, &other, &person()).is_err());
    tx.commit().unwrap();
    let stored = get_workflow(&conn, "w").unwrap().unwrap();
    assert!(stored.pinned, "the caller's own work is kept");
    assert_eq!(stored.steps[0].prompt_template, "A");
    assert!(get_workflow(&conn, "other").unwrap().is_none());
    assert_eq!(numbers(&conn), [1]);
}

#[test]
fn an_approval_is_no_part_of_a_revision_but_who_wrote_the_lines_is() {
    let conn = conn();
    let mut stored = workflow("A");
    stored.steps[0].exec_unmodelled_args_approved = Some(true);
    stored.steps[0].exec_agent_written = Some(true);
    stored.steps[0].exec_agent_lines = vec!["main".into()];
    insert_workflow_by(&conn, &stored, &person()).unwrap();
    let past = get(&conn, "w", 1, Reader::Any).unwrap().unwrap();
    let mut now = workflow("B");
    now.enabled = false;
    now.pinned = true;
    now.project_id = Some("p".into());
    let restored = put_back(&now, &past.files).unwrap();
    assert_eq!(restored.steps[0].prompt_template, "A");
    assert_eq!(restored.steps[0].exec_unmodelled_args_approved, None);
    assert_eq!(restored.steps[0].exec_agent_lines, ["main"]);
    assert!(!restored.enabled && restored.pinned);
    assert_eq!(restored.project_id.as_deref(), Some("p"));
}

#[test]
fn pruning_spares_the_newest_revisions_and_those_runs_executed() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("0"), &person()).unwrap();
    run_of(&conn, "r", &current(&conn, "w").unwrap().unwrap());
    save(&conn, &workflow("1"));
    let frozen = current(&conn, "w").unwrap().unwrap();
    run_of(&conn, "parent", "none");
    conn.execute(
        "INSERT INTO workflow_run_pins (run_id, kind, resource_id, content_json)
         VALUES ('parent', 'workflow_revision', 'w', ?1)",
        [&frozen],
    )
    .unwrap();
    for prompt in ["2", "3", "4"] {
        save(&conn, &workflow(prompt));
    }
    assert_eq!(prune(&conn, 2).unwrap(), 1);
    assert_eq!(numbers(&conn), [5, 4, 2, 1]);
    assert_eq!(list(&conn, "w", Reader::Any).unwrap()[3].runs, 1);
    conn.execute_batch("DELETE FROM workflow_runs").unwrap();
    assert_eq!(prune(&conn, 2).unwrap(), 2);
    assert_eq!(count(&conn, "workflow_revision_blobs"), 3);
    save(&conn, &workflow("5"));
    assert_eq!(numbers(&conn), [6, 5, 4], "a number is never given twice");
}

#[test]
fn a_revision_removed_by_hand_does_not_count_among_those_kept() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("0"), &person()).unwrap();
    for prompt in ["1", "2", "3", "4"] {
        save(&conn, &workflow(prompt));
    }
    assert!(delete(&conn, "w", 4).unwrap());
    prune(&conn, 2).unwrap();
    assert_eq!(numbers(&conn), [5, 3]);
}

/// A first read makes the revision of an older workflow: whole, or not at all.
#[test]
fn a_first_revision_that_fails_is_made_again_by_the_next_read() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("old"), &person()).unwrap();
    conn.execute_batch(
        "DELETE FROM workflow_revisions;
         CREATE TRIGGER refuse BEFORE INSERT ON workflow_revision_files
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    assert!(current(&conn, "w").is_err());
    assert_eq!(count(&conn, "workflow_revisions"), 0);
    conn.execute_batch("DROP TRIGGER refuse").unwrap();
    current(&conn, "w").unwrap();
    let first = get(&conn, "w", 1, Reader::Any).unwrap().unwrap();
    assert_eq!(first.files["prompts/ask.md"], "old");
}

#[test]
fn an_agent_held_to_a_project_reads_nothing_written_in_another() {
    let conn = conn();
    conn.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    let at = |project: &str, name: &str, prompt: &str| {
        let mut workflow = workflow(prompt);
        workflow.project_id = (!project.is_empty()).then(|| project.to_string());
        workflow.steps[0].name = name.into();
        workflow
    };
    let scoped = || list(&conn, "w", Reader::Scoped).unwrap();
    insert_workflow_by(&conn, &at("", "General", "0"), &person()).unwrap();
    save(&conn, &at("a", "Secret", "1"));
    save(&conn, &at("a", "Secret", "2"));
    save(&conn, &at("b", "Secret", "2"));
    assert_eq!(scoped().len(), 1, "the present one follows its workflow");
    save(&conn, &at("b", "Plain", "3"));
    let read = scoped();
    assert_eq!(read.iter().map(|r| r.revision).collect::<Vec<_>>(), [4, 3]);
    assert!(read[1].changed.is_empty(), "{:?}", read[1].changed);
    assert!(get(&conn, "w", 2, Reader::Scoped).unwrap().is_none());
    let third = get(&conn, "w", 3, Reader::Scoped).unwrap().unwrap();
    assert!(third.summary.changed.is_empty());
    assert_eq!(numbers(&conn), [4, 3, 2, 1], "a person reads them all");

    // What an archive being restored leaves for a moment.
    conn.execute_batch("DELETE FROM workflows").unwrap();
    assert!(scoped().is_empty());
    assert!(get(&conn, "w", 4, Reader::Scoped).unwrap().is_none());
}

#[test]
fn a_person_removes_a_past_revision_and_never_the_present_one() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("secret"), &person()).unwrap();
    save(&conn, &workflow("clean"));
    assert!(!delete(&conn, "w", 2).unwrap());
    assert!(delete(&conn, "w", 1).unwrap());
    assert!(!delete(&conn, "w", 1).unwrap());
    let kept: u32 = conn
        .query_row(
            "SELECT COUNT(*) FROM workflow_revision_blobs WHERE content LIKE '%secret%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 0, "its text is gone from the base");
}

#[test]
fn deleting_a_workflow_takes_its_history_and_replacing_its_row_does_not() {
    let conn = conn();
    insert_workflow_by(&conn, &workflow("A"), &person()).unwrap();
    save(&conn, &workflow("B"));
    // As a run reads it: with the ids the write gave its steps.
    let frozen = get_workflow(&conn, "w").unwrap().unwrap();
    // What restoring a full archive does.
    conn.execute_batch("DELETE FROM workflows").unwrap();
    insert_workflow_by(&conn, &workflow("A"), &WorkflowAuthor::import()).unwrap();
    assert_eq!(numbers(&conn), [3, 2, 1]);
    assert!(matching(&conn, &frozen).unwrap().is_some());
    assert!(matching(&conn, &workflow("Z")).unwrap().is_none());
    delete_workflow(&conn, "w").unwrap();
    assert_eq!(count(&conn, "workflow_revisions"), 0);
    assert_eq!(count(&conn, "workflow_revision_blobs"), 0);
}
