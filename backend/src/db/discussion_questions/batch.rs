//! #1076 — several cards of one message answered together: every decision is
//! recorded, and the asker takes one turn with all of them.

use super::*;

/// More cards than one message holds: a bound, not a feature.
const MAX_ANSWERS: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct DiscussionQuestionBatchAnswer {
    pub question_id: String,
    pub answer: AnswerDiscussionQuestionRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct AnswerDiscussionQuestionsRequest {
    pub answers: Vec<DiscussionQuestionBatchAnswer>,
}

/// A card left as it was, and why. The other answers are recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionQuestionBatchError {
    pub question_id: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AnsweredDiscussionQuestions {
    pub questions: Vec<DiscussionQuestion>,
    pub errors: Vec<DiscussionQuestionBatchError>,
}

/// Who tells the asker about an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnswerTurn {
    /// This answer, alone.
    Own,
    /// A later answer to the same message.
    Carried,
    /// This answer, with the other decisions of its message.
    Carrying,
}

/// A card that Kronn itself acts on: it can grant access, write documents,
/// raise a budget or relaunch an execution, each under its own checks.
fn answered_on_its_own(card: &DiscussionQuestion) -> bool {
    [
        crate::db::discussion_mcp::PREFIX,
        crate::db::discussion_ceiling_requests::QUESTION_KEY_PREFIX,
        crate::core::cross_audit::QUESTION_KEY_PREFIX,
    ]
    .iter()
    .any(|prefix| card.key.starts_with(prefix))
        || [
            crate::db::orchestration::DOCKER_ELEVATION_PREFIX,
            crate::db::orchestration::ENVIRONMENT_REPEAT_PREFIX,
        ]
        .iter()
        .any(|prefix| card.source_message_id.starts_with(prefix))
        || card.task_ref.as_deref().is_some_and(|task| {
            task.starts_with(briefing::TASK_REF_PREFIX) || task.starts_with("audit-td")
        })
}

fn refusal(
    card: Option<&DiscussionQuestion>,
    request: &AnswerDiscussionQuestionRequest,
) -> Option<String> {
    let Some(card) = card else {
        return Some(AnswerError::NotFound.to_string());
    };
    if answered_on_its_own(card) {
        return Some("This card must be answered on its own".into());
    }
    match card.state {
        DiscussionQuestionState::Pending if names_revision(card, request.revision) => {
            answer_refusal(card, request).map(Into::into)
        }
        // A resent batch: the stored answer is compared below, but only once
        // this one could have been recorded.
        DiscussionQuestionState::Answered => answer_refusal(card, request).map(Into::into),
        _ => Some(AnswerError::Conflict.to_string()),
    }
}

/// Records the answers that can be, in one transaction, and wakes each asker
/// once. A refused answer stops no other; a failed write records none.
pub fn answer_together(
    conn: &Connection,
    discussion_id: &str,
    request: &AnswerDiscussionQuestionsRequest,
    author_pseudo: &str,
    author_avatar_email: Option<&str>,
) -> Result<AnsweredDiscussionQuestions, AnswerError> {
    let answers = &request.answers;
    let distinct = answers
        .iter()
        .map(|item| item.question_id.as_str())
        .collect::<std::collections::HashSet<_>>();
    if answers.is_empty() || answers.len() > MAX_ANSWERS || distinct.len() != answers.len() {
        return Err(AnswerError::Invalid(format!(
            "Send 1 to {MAX_ANSWERS} answers, one per card"
        )));
    }
    conn.execute_batch("SAVEPOINT answer_discussion_questions")
        .map_err(anyhow::Error::from)?;
    let outcome = record(
        conn,
        discussion_id,
        answers,
        (author_pseudo, author_avatar_email),
    );
    let end = if outcome.is_ok() {
        "RELEASE answer_discussion_questions"
    } else {
        "ROLLBACK TO answer_discussion_questions; RELEASE answer_discussion_questions"
    };
    conn.execute_batch(end).map_err(anyhow::Error::from)?;
    outcome
}

fn record(
    conn: &Connection,
    discussion_id: &str,
    answers: &[DiscussionQuestionBatchAnswer],
    author: (&str, Option<&str>),
) -> Result<AnsweredDiscussionQuestions, AnswerError> {
    let cards = list(conn, discussion_id)?.questions;
    let mut done = AnsweredDiscussionQuestions {
        questions: Vec::new(),
        errors: Vec::new(),
    };
    let mut accepted = Vec::new();
    for item in answers {
        let card = cards.iter().find(|card| card.id == item.question_id);
        match (refusal(card, &item.answer), card) {
            (None, Some(card)) => accepted.push((card, &item.answer)),
            (why, _) => done.errors.push(DiscussionQuestionBatchError {
                question_id: item.question_id.clone(),
                error: why.unwrap_or_default(),
            }),
        }
    }
    accepted.sort_by_key(|(card, _)| card.fence_index);
    for (index, (card, answer)) in accepted.iter().enumerate() {
        let carried = accepted[index + 1..].iter().any(|(later, _)| {
            later.source_message_id == card.source_message_id
                && later.state == DiscussionQuestionState::Pending
        });
        let turn = if carried {
            AnswerTurn::Carried
        } else {
            AnswerTurn::Carrying
        };
        match answer_inner(
            conn,
            discussion_id,
            &card.id,
            answer,
            author,
            false,
            &mut None,
            turn,
        ) {
            Ok(question) => done.questions.push(question),
            // Only a card already answered otherwise gets here, before any write.
            Err(why @ AnswerError::Conflict) => done.errors.push(DiscussionQuestionBatchError {
                question_id: card.id.clone(),
                error: why.to_string(),
            }),
            Err(why) => return Err(why),
        }
    }
    Ok(done)
}
