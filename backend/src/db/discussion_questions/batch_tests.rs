//! #1076 — several cards answered together. Selected by `batch_tests`.

use super::tests::{card, database, dispatch_count, finished_step_cards, message};
use super::*;

/// Message `m` of discussion `d`, asking every card of `values`.
fn room(values: &[serde_json::Value]) -> Connection {
    let conn = database();
    ask(&conn, "m", values);
    conn
}

fn ask(conn: &Connection, id: &str, values: &[serde_json::Value]) {
    let content = values
        .iter()
        .map(|value| format!("```kronn-question\n{value}\n```"))
        .collect::<Vec<_>>()
        .join("\n");
    crate::db::discussions::insert_message(conn, "d", &message(id, content)).unwrap();
}

fn choice(question_id: &str, option: &str) -> DiscussionQuestionBatchAnswer {
    DiscussionQuestionBatchAnswer {
        question_id: question_id.into(),
        answer: AnswerDiscussionQuestionRequest {
            revision: None,
            selected_option_ids: vec![option.into()],
            item_answers: vec![],
            text: None,
            idempotency_key: format!("key-{question_id}"),
        },
    }
}

fn send(
    conn: &Connection,
    answers: Vec<DiscussionQuestionBatchAnswer>,
) -> Result<AnsweredDiscussionQuestions, AnswerError> {
    let request = AnswerDiscussionQuestionsRequest { answers };
    answer_together(conn, "d", &request, "Romu", None)
}

fn content(conn: &Connection, question_id: &str) -> String {
    conn.query_row(
        "SELECT content FROM messages WHERE id=?1",
        [format!("question-answer:{question_id}")],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn answers_sent_together_give_the_asker_one_turn_with_all_of_them() {
    let conn = room(&[card("first"), card("second"), card("third")]);
    let answers = || {
        vec![
            choice("question:m:2", "retry"),
            choice("question:m:0", "retry"),
            choice("question:m:1", "wait"),
        ]
    };
    let done = send(&conn, answers()).unwrap();
    assert_eq!((done.questions.len(), done.errors.len()), (3, 0));
    assert_eq!(dispatch_count(&conn), 1);
    let trigger: String = conn
        .query_row(
            "SELECT trigger_message_id FROM agent_dispatch_jobs",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(trigger, "question-answer:question:m:2");
    let told = content(&conn, "question:m:2");
    assert!(told.contains("Question first ? → Réarmer"), "{told}");
    assert!(told.contains("Question second ? → Attendre"), "{told}");
    // The others stay readable in the discussion and call nobody.
    assert!(content(&conn, "question:m:0").contains("Réarmer"));
    let early = crate::db::discussions::list_message_targets(&conn, "question-answer:question:m:0");
    assert!(early.unwrap().is_empty());

    // Sent again after a lost response: same answers, no second turn.
    let again = send(&conn, answers()).unwrap();
    assert_eq!((again.questions.len(), again.errors.len()), (3, 0));
    assert_eq!(dispatch_count(&conn), 1);
}

#[test]
fn each_message_gets_its_own_turn_and_a_waiting_card_holds_nothing_back() {
    let conn = room(&[card("first"), card("second"), card("third")]);
    ask(&conn, "n", &[card("other")]);
    send(
        &conn,
        vec![
            choice("question:m:0", "retry"),
            choice("question:m:1", "retry"),
            choice("question:n:0", "wait"),
        ],
    )
    .unwrap();
    assert_eq!(dispatch_count(&conn), 2);
    assert!(!content(&conn, "question:n:0").contains("Question first"));
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
}

#[test]
fn a_refused_answer_is_named_and_does_not_cost_the_others_their_turn() {
    let conn = room(&[card("first"), card("second")]);
    let done = send(
        &conn,
        vec![
            choice("question:m:0", "retry"),
            choice("question:m:1", "no-such-option"),
            choice("question:gone:0", "retry"),
        ],
    )
    .unwrap();
    assert_eq!(done.questions.len(), 1);
    let refused = done
        .errors
        .iter()
        .map(|error| error.question_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(refused, ["question:m:1", "question:gone:0"]);
    // The last card was refused: the one before it carries the turn.
    assert_eq!(dispatch_count(&conn), 1);
}

#[test]
fn an_invalid_answer_to_an_answered_card_does_not_undo_the_others() {
    for option in ["no-such-option", "wait"] {
        let conn = room(&[card("first"), card("second")]);
        send(&conn, vec![choice("question:m:0", "retry")]).unwrap();
        let answers = vec![
            choice("question:m:0", option),
            choice("question:m:1", "retry"),
        ];
        let done = send(&conn, answers).unwrap();
        assert_eq!(done.questions[0].id, "question:m:1", "{option}");
        assert_eq!(done.errors[0].question_id, "question:m:0", "{option}");
        assert_eq!(list(&conn, "d").unwrap().pending_count, 0);
        assert_eq!(dispatch_count(&conn), 2);
    }
}

#[test]
fn a_card_kronn_acts_on_is_never_answered_in_a_batch() {
    for (key, task) in [
        ("kronn-mcp-tool", None),
        ("kronn-ceiling-1", None),
        ("cross-audit.finding", None),
        ("plain", Some("audit-td-batch")),
        ("plain", Some("audit-briefing:p:d:1")),
    ] {
        let conn = room(&[card("first"), card("second")]);
        conn.execute(
            "UPDATE discussion_questions SET question_key=?1,
                payload_json=json_set(payload_json, '$.key', ?1, '$.task_ref', ?2)
              WHERE id='question:m:1'",
            params![key, task],
        )
        .unwrap();
        let done = send(
            &conn,
            vec![
                choice("question:m:0", "retry"),
                choice("question:m:1", "retry"),
            ],
        )
        .unwrap();
        assert_eq!(done.questions.len(), 1, "{key} {task:?}");
        assert_eq!(done.errors[0].question_id, "question:m:1");
        assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
    }
}

#[test]
fn an_ended_step_still_waits_for_its_last_card() {
    let conn = finished_step_cards(&[card("first"), card("second"), card("third")]);
    let id = |index| format!("question:step-question:{index}");
    send(&conn, vec![choice(&id(0), "retry"), choice(&id(1), "wait")]).unwrap();
    assert_eq!(dispatch_count(&conn), 0);
    send(&conn, vec![choice(&id(2), "retry")]).unwrap();
    assert_eq!(dispatch_count(&conn), 1);
    assert!(content(&conn, &id(2)).contains("Question second ? → Attendre"));
}

#[test]
fn an_empty_or_repeated_batch_records_nothing() {
    let conn = room(&[card("first")]);
    let twice = vec![
        choice("question:m:0", "retry"),
        choice("question:m:0", "wait"),
    ];
    for answers in [vec![], twice] {
        assert!(matches!(send(&conn, answers), Err(AnswerError::Invalid(_))));
    }
    assert_eq!(list(&conn, "d").unwrap().pending_count, 1);
}
