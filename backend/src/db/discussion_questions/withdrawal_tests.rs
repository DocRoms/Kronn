//! KT-2588, KT-2568 — an author takes its own pending card back. Selected by
//! `card_withdrawal`.

use super::tests::{database, dispatch_count, insert, message, payload};
use super::*;

fn card(conn: &Connection, id: &str) -> DiscussionQuestion {
    list(conn, "d")
        .unwrap()
        .questions
        .into_iter()
        .find(|card| card.id == id)
        .unwrap()
}

fn refusal(revision: Option<u32>, reason: &str) -> DeclineDiscussionQuestionRequest {
    DeclineDiscussionQuestionRequest {
        revision,
        idempotency_key: "decline".into(),
        reason: Some(reason.into()),
    }
}

fn ask(key: &str) -> serde_json::Value {
    serde_json::json!({"version": 1, "key": key, "question": format!("Question {key} ?"),
        "options": [{"id": "yes", "label": "Oui"}, {"id": "no", "label": "Non"}]})
}

fn withdraw_fence(key: &str) -> serde_json::Value {
    serde_json::json!({"version": 1, "withdraw": key, "reason": "decided in the CLI",
        "decision_ref": "KT-2597"})
}

fn replacing(key: &str, old: &str) -> serde_json::Value {
    let mut value = ask(key);
    value["replaces"] = old.into();
    value
}

fn answer_with(revision: Option<u32>, key: &str) -> AnswerDiscussionQuestionRequest {
    AnswerDiscussionQuestionRequest {
        revision,
        selected_option_ids: vec!["yes".into()],
        item_answers: Vec::new(),
        text: None,
        idempotency_key: key.into(),
    }
}

fn click(
    conn: &Connection,
    id: &str,
    revision: Option<u32>,
) -> Result<DiscussionQuestion, AnswerError> {
    answer(conn, "d", id, &answer_with(revision, "click"), "Romu", None)
}

/// Why the fences of a message changed nothing.
fn refusals(conn: &Connection, message_id: &str) -> String {
    conn.query_row(
        "SELECT COALESCE(lint_report, '') FROM messages WHERE id=?1",
        [message_id],
        |row| row.get(0),
    )
    .unwrap()
}

fn sessions(conn: &Connection) {
    for id in [41, 42] {
        conn.execute(
            "INSERT INTO discussion_sessions (id,disc_id,agent_type,session_id,role,status,joined_at)
             VALUES (?1,'d','Codex','cli-'||?1,'peer','active','now')",
            [id],
        )
        .unwrap();
    }
}

fn insert_from_cli(conn: &Connection, id: &str, value: serde_json::Value, session: i64) {
    let mut msg = message(id, format!("```kronn-question\n{value}\n```"));
    msg.source_msg_id = Some(id.into());
    crate::db::discussions::insert_cli_message_with_targets_and_dispatches(
        conn,
        "d",
        &msg,
        &[],
        &[],
        session,
    )
    .unwrap();
}

#[test]
fn card_withdrawal_closes_the_card_with_its_reason_and_decides_nothing() {
    let conn = database();
    let mut parked = ask("a");
    parked["resume"] = serde_json::json!({"workflow_id": "wf"});
    insert(&conn, "m", parked);
    insert(&conn, "w", withdraw_fence("a"));

    let closed = card(&conn, "question:m:0");
    assert_eq!(closed.state, DiscussionQuestionState::Withdrawn);
    assert!(closed.answer.is_none() && closed.cancellation.is_none());
    let event = &closed.history[0];
    assert_eq!(event.kind, DiscussionQuestionEventKind::Withdrawn);
    assert_eq!(event.actor, "Codex");
    assert_eq!(event.message_id.as_deref(), Some("w"));
    assert_eq!(event.text.as_deref(), Some("decided in the CLI"));
    assert_eq!(event.decision_ref.as_deref(), Some("KT-2597"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 0);
    assert_eq!(dispatch_count(&conn), 0);
    assert!(claim_resume(&conn, "d", "question:m:0").unwrap().is_none());

    // A late click, a refusal with or without a message, and a second withdrawal.
    assert!(matches!(
        click(&conn, "question:m:0", None),
        Err(AnswerError::Conflict)
    ));
    for reason in ["", "no"] {
        let refused = decline(
            &conn,
            "d",
            "question:m:0",
            &refusal(None, reason),
            "Romu",
            None,
        );
        assert!(matches!(refused, Err(AnswerError::Conflict)));
    }
    insert(&conn, "again", withdraw_fence("a"));
    assert!(refusals(&conn, "again").contains("already withdrawn"));
    assert_eq!(card(&conn, "question:m:0"), closed);
}

#[test]
fn card_withdrawal_never_overrides_a_human_answer() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    let answered = click(&conn, "question:m:0", None).unwrap();
    insert(&conn, "w", withdraw_fence("a"));
    insert(&conn, "r", replacing("b", "a"));
    assert_eq!(card(&conn, "question:m:0"), answered);
    assert!(refusals(&conn, "w").contains("was answered by the human"));
    // The replacement is not asked either: the decision exists.
    assert!(refusals(&conn, "r").contains("was answered by the human"));
    assert_eq!(list(&conn, "d").unwrap().questions.len(), 1);
}

#[test]
fn card_withdrawal_is_for_the_author_of_the_card_only() {
    let conn = database();
    sessions(&conn);
    insert_from_cli(&conn, "m", ask("a"), 41);
    // Another session of the same provider, the native agent of that provider,
    // and an import that claims no session.
    insert_from_cli(&conn, "w42", withdraw_fence("a"), 42);
    insert(&conn, "native", withdraw_fence("a"));
    let mut import = message(
        "import",
        format!("```kronn-question\n{}\n```", withdraw_fence("a")),
    );
    import.source_msg_id = Some("import".into());
    crate::db::discussions::insert_message(&conn, "d", &import).unwrap();
    for id in ["w42", "native", "import"] {
        assert!(refusals(&conn, id).contains("another author"), "{id}");
    }
    assert_eq!(
        card(&conn, "question:m:0").state,
        DiscussionQuestionState::Pending
    );
    insert_from_cli(&conn, "w41", withdraw_fence("a"), 41);
    assert_eq!(
        card(&conn, "question:m:0").state,
        DiscussionQuestionState::Withdrawn
    );
}

#[test]
fn card_withdrawal_leaves_the_cards_kronn_applies() {
    let conn = database();
    let mut td = ask("td");
    td["task_ref"] = "audit-td:TD-1".into();
    insert(&conn, "m", td);
    insert(&conn, "w", withdraw_fence("td"));
    insert(&conn, "r", replacing("b", "td"));
    for id in ["w", "r"] {
        assert!(refusals(&conn, id).contains("only the human settles it"));
    }
    // A card Kronn posted, whatever its key.
    insert(&conn, "o", ask("env"));
    conn.execute("UPDATE messages SET kind='orchestration' WHERE id='o'", [])
        .unwrap();
    insert(&conn, "w2", withdraw_fence("env"));
    assert!(refusals(&conn, "w2").contains("only the human settles it"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 2);
}

#[test]
fn card_withdrawal_needs_a_reason_and_a_decision() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    let mut bare = withdraw_fence("a");
    bare["reason"] = " ".into();
    insert(&conn, "w1", bare);
    let mut nowhere = withdraw_fence("a");
    nowhere.as_object_mut().unwrap().remove("decision_ref");
    insert(&conn, "w2", nowhere);
    insert(&conn, "w3", withdraw_fence("unknown"));
    for (id, why) in [
        ("w1", "needs a `reason`"),
        ("w2", "decision_ref"),
        ("w3", "no card has the key"),
    ] {
        assert!(refusals(&conn, id).contains(why), "{id}");
    }
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
}

#[test]
fn card_withdrawal_can_be_reopened_and_an_old_click_no_longer_answers() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    insert(&conn, "w", withdraw_fence("a"));
    let id = "question:m:0";
    let seen = ReopenDiscussionQuestionRequest { revision: 1 };
    let open = reopen(&conn, "d", id, &seen, "Romu").unwrap();
    assert_eq!(
        (open.state, open.revision),
        (DiscussionQuestionState::Pending, 2)
    );
    let event = open.history.last().unwrap();
    assert_eq!(
        (event.kind, event.actor.as_str()),
        (DiscussionQuestionEventKind::Reopened, "Romu")
    );
    // A double click finds it reopened.
    assert_eq!(reopen(&conn, "d", id, &seen, "Romu").unwrap(), open);

    // Clicks from before the withdrawal, naming no revision or the first one.
    for revision in [None, Some(1)] {
        assert!(matches!(
            click(&conn, id, revision),
            Err(AnswerError::Conflict)
        ));
        for reason in ["", "no"] {
            let old = refusal(revision, reason);
            assert!(matches!(
                decline(&conn, "d", id, &old, "Romu", None),
                Err(AnswerError::Conflict)
            ));
        }
    }
    // The message replayed does not withdraw it again.
    let replayed = format!("```kronn-question\n{}\n```", withdraw_fence("a"));
    assert!(ingest_message_questions(&conn, "d", "w", &replayed)
        .unwrap()
        .is_empty());
    assert_eq!(card(&conn, id).state, DiscussionQuestionState::Pending);

    let answered = click(&conn, id, Some(2)).unwrap();
    assert_eq!(answered.state, DiscussionQuestionState::Answered);
    assert!(matches!(
        reopen(&conn, "d", id, &seen, "Romu"),
        Err(AnswerError::Conflict)
    ));
}

#[test]
fn card_withdrawal_is_not_reopened_once_its_key_is_asked_again() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    insert(&conn, "w", withdraw_fence("a"));
    insert(&conn, "n", ask("a"));
    let seen = ReopenDiscussionQuestionRequest { revision: 1 };
    assert!(matches!(
        reopen(&conn, "d", "question:m:0", &seen, "Romu"),
        Err(AnswerError::Conflict)
    ));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
}

#[test]
fn card_withdrawal_replaced_card_names_the_new_one_and_never_reopens() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    insert(&conn, "r", replacing("b", "a"));
    let old = card(&conn, "question:m:0");
    assert_eq!(old.state, DiscussionQuestionState::Replaced);
    assert_eq!(old.history[0].replaced_by.as_deref(), Some("question:r:0"));
    assert_eq!(old.history[0].replaced_by_key.as_deref(), Some("b"));
    let seen = ReopenDiscussionQuestionRequest { revision: 1 };
    assert!(matches!(
        reopen(&conn, "d", "question:m:0", &seen, "Romu"),
        Err(AnswerError::Conflict)
    ));
    // Asking the old key again would leave two cards for one decision.
    insert(&conn, "again", ask("a"));
    assert!(refusals(&conn, "again").contains("same decision as the card `b`"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);

    // A corrected card may keep the key.
    insert(&conn, "same", replacing("b", "b"));
    let cards = list(&conn, "d").unwrap();
    assert_eq!((cards.pending_count, cards.questions.len()), (1, 3));
    assert_eq!(
        card(&conn, "question:r:0").state,
        DiscussionQuestionState::Replaced
    );
}

/// Codex's sequences on KT-2568: a replaced by b, b withdrawn, then one of the
/// two asked again. Two cards never wait for one decision, from either side.
#[test]
fn card_withdrawal_linked_keys_never_wait_together() {
    let conn = database();
    let reopen_b = |id: &str, revision| {
        let seen = ReopenDiscussionQuestionRequest { revision };
        reopen(&conn, "d", id, &seen, "Romu")
    };
    insert(&conn, "m1", ask("a"));
    insert(&conn, "m2", replacing("b", "a"));
    insert(&conn, "m3", withdraw_fence("b"));
    // Nothing waits any more: a is asked again, and b then stays closed.
    insert(&conn, "m4", ask("a"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
    let b = card(&conn, "question:m2:0");
    assert!(matches!(
        reopen_b(&b.id, b.revision),
        Err(AnswerError::Conflict)
    ));
    insert(&conn, "m5", ask("b"));
    assert!(refusals(&conn, "m5").contains("same decision as the card `a`"));

    // The other way round, then through a third key.
    insert(&conn, "m6", withdraw_fence("a"));
    insert(&conn, "m7", ask("b"));
    insert(&conn, "m8", ask("a"));
    assert!(refusals(&conn, "m8").contains("same decision as the card `b`"));
    insert(&conn, "m9", replacing("c", "b"));
    insert(&conn, "n1", ask("a"));
    assert!(refusals(&conn, "n1").contains("same decision as the card `c`"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);

    // The last card of the decision still reopens; an unrelated key is free.
    insert(&conn, "n2", withdraw_fence("c"));
    let c = card(&conn, "question:m9:0");
    reopen_b(&c.id, c.revision).unwrap();
    insert(&conn, "n3", ask("other"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 2);
}

#[test]
fn card_withdrawal_late_answer_speaks_the_room_language() {
    for (code, said) in [
        ("en", "decides nothing"),
        ("es", "decide nada"),
        ("zh", "不作任何决定"),
    ] {
        let conn = database();
        conn.execute("UPDATE discussions SET language=?1 WHERE id='d'", [code])
            .unwrap();
        insert(&conn, "m", ask("a"));
        insert(&conn, "r", replacing("b", "a"));
        click(&conn, "question:m:0", Some(1)).unwrap();
        let told: String = conn
            .query_row(
                "SELECT content FROM messages WHERE id='question-late:question:m:0'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(told.contains(said), "{told}");
    }
}

#[test]
fn card_withdrawal_keeps_the_old_card_when_the_new_one_is_refused() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    insert(&conn, "other", ask("taken"));
    insert(&conn, "r", replacing("taken", "a"));
    assert!(refusals(&conn, "r").contains("still waiting"));
    assert_eq!(
        card(&conn, "question:m:0").state,
        DiscussionQuestionState::Pending
    );
    assert!(card(&conn, "question:m:0").history.is_empty());
}

#[test]
fn card_withdrawal_late_answer_to_a_replaced_card_is_told_and_decides_nothing() {
    let conn = database();
    let mut parked = ask("a");
    parked["resume"] = serde_json::json!({"workflow_id": "wf"});
    insert(&conn, "m", parked);
    insert(&conn, "r", replacing("b", "a"));
    let id = "question:m:0";
    let late = click(&conn, id, Some(1)).unwrap();
    assert_eq!(late.state, DiscussionQuestionState::Replaced);
    assert!(late.answer.is_none());
    let event = late.history.last().unwrap();
    assert_eq!(event.kind, DiscussionQuestionEventKind::LateAnswer);
    assert_eq!(event.text.as_deref(), Some("- Oui"));
    let told: String = conn
        .query_row(
            "SELECT content FROM messages WHERE id=?1",
            [event.message_id.as_deref().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(told.contains("`a`") && told.contains("`b`") && told.contains("Oui"));
    assert!(told.contains("ne décide rien"));
    assert_eq!(dispatch_count(&conn), 1, "its author is told");
    assert!(claim_resume(&conn, "d", id).unwrap().is_none());
    assert_eq!(
        card(&conn, "question:r:0").state,
        DiscussionQuestionState::Pending
    );

    // The same click retried tells nothing twice; another answer is refused.
    assert_eq!(click(&conn, id, Some(1)).unwrap(), card(&conn, id));
    assert_eq!(dispatch_count(&conn), 1);
    let mut other = answer_with(Some(1), "other");
    other.selected_option_ids = vec!["no".into()];
    assert!(matches!(
        answer(&conn, "d", id, &other, "Romu", None),
        Err(AnswerError::Conflict)
    ));
}

/// KT-2641 — the card was reopened, then replaced: a click from before the
/// withdrawal is not a late answer to it.
#[test]
fn card_withdrawal_a_click_from_before_a_reopening_is_no_late_answer() {
    let conn = database();
    insert(&conn, "m", ask("a"));
    insert(&conn, "w", withdraw_fence("a"));
    let id = "question:m:0";
    let seen = ReopenDiscussionQuestionRequest { revision: 1 };
    reopen(&conn, "d", id, &seen, "Romu").unwrap();
    insert(&conn, "r", replacing("b", "a"));
    let replaced = card(&conn, id);
    for revision in [None, Some(1)] {
        assert!(matches!(
            click(&conn, id, revision),
            Err(AnswerError::Conflict)
        ));
    }
    assert_eq!(card(&conn, id), replaced);
    let late = click(&conn, id, Some(2)).unwrap();
    assert_eq!(
        late.history.last().unwrap().kind,
        DiscussionQuestionEventKind::LateAnswer
    );
}

/// Two rounds of a key recorded in the same instant: the later one stays the
/// latest, whatever the ids of their messages.
#[test]
fn card_withdrawal_cards_of_one_instant_keep_their_order() {
    let conn = database();
    insert(&conn, "z", ask("a"));
    insert(&conn, "w", withdraw_fence("a"));
    insert(&conn, "b", ask("a"));
    conn.execute("UPDATE discussion_questions SET created_at='now'", [])
        .unwrap();
    let seen = ReopenDiscussionQuestionRequest { revision: 1 };
    assert!(matches!(
        reopen(&conn, "d", "question:z:0", &seen, "Romu"),
        Err(AnswerError::Conflict)
    ));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
}

/// Two writers on one file: whichever transaction commits first settles the
/// card, and the other changes nothing.
#[test]
fn card_withdrawal_and_an_answer_racing_settle_the_card_once() {
    for round in 0..8 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kronn.db");
        let open = || {
            let conn = Connection::open(&path).unwrap();
            conn.busy_timeout(std::time::Duration::from_secs(30))
                .unwrap();
            conn
        };
        let conn = open();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute("INSERT INTO discussions (id,title,agent,created_at,updated_at) VALUES ('d','D','Codex','now','now')", []).unwrap();
        insert(&conn, "m", payload());
        let start = std::sync::Barrier::new(2);
        let key = payload()["key"].as_str().unwrap().to_string();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let conn = open();
                start.wait();
                conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                insert(&conn, "w", withdraw_fence(&key));
                conn.execute_batch("COMMIT").unwrap();
            });
            scope.spawn(|| {
                let conn = open();
                let mut request = answer_with(None, "race");
                request.selected_option_ids = vec!["retry".into()];
                start.wait();
                conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                let _ = answer(&conn, "d", "question:m:0", &request, "Romu", None);
                conn.execute_batch("COMMIT").unwrap();
            });
        });
        let settled = card(&conn, "question:m:0");
        let withdrawn = settled.state == DiscussionQuestionState::Withdrawn;
        assert_eq!(settled.answer.is_none(), withdrawn, "round {round}");
        assert_eq!(settled.history.len(), usize::from(withdrawn));
        assert_eq!(refusals(&conn, "w").is_empty(), withdrawn);
        assert_eq!(dispatch_count(&conn), i64::from(!withdrawn));
    }
}
