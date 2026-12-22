//! KT-2588, KT-2568 — the author of a pending card takes it back: withdrawn
//! (the decision was made elsewhere) or replaced (a corrected card takes over).
//!
//! Both leave `pending` by one conditional write on the state and the revision,
//! as an answer does: whichever comes first wins and the other is refused.
//! Taking a card back is never an answer: nothing is granted, applied, resumed
//! or launched. Only the human reopens a withdrawn card.

use super::*;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DiscussionQuestionEventKind {
    Withdrawn,
    Replaced,
    Reopened,
    /// The human answered a card its replacement had just closed.
    LateAnswer,
}

/// One entry of a card's history, besides its answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionQuestionEvent {
    pub kind: DiscussionQuestionEventKind,
    /// The revision of the card the event ended or, reopened, started.
    pub revision: u32,
    pub actor: String,
    pub at: String,
    /// The message that took the card back, or that carries a late answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<String>,
    /// Why the card was withdrawn, or what a late answer said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// Where the decision was made, as its author names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub decision_ref: Option<String>,
    /// The id and the key of the card that replaced this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaced_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaced_by_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ReopenDiscussionQuestionRequest {
    /// The revision of the card the human saw withdrawn.
    pub revision: u32,
}

/// The body of a `kronn-question` fence that takes a card back.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WithdrawalSpec {
    version: u32,
    withdraw: String,
    reason: String,
    decision_ref: String,
}

/// Whether a fence takes a card back rather than asking something.
pub(super) fn is_withdrawal(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body)
        .is_ok_and(|value| value.get("withdraw").is_some())
}

/// Whether a card may have left `pending` with this message: what it held can
/// then be released.
pub fn may_take_back(content: &str) -> bool {
    content.contains("kronn-question")
        && (content.contains("\"withdraw\"") || content.contains("\"replaces\""))
}

/// Who wrote a message, as far as Kronn itself knows.
#[derive(PartialEq, Eq)]
enum Author {
    /// One joined CLI session; two sessions of one provider are two authors.
    Cli(i64),
    /// An agent Kronn runs, with the connection it answers through.
    Native(String, Option<String>, Option<String>),
}

fn author_of(conn: &Connection, message_id: &str) -> Result<Option<Author>> {
    let row = conn
        .query_row(
            "SELECT mca.cli_session_id, m.agent_type, m.author_pseudo,
                    COALESCE(j.connection_id,
                             CASE WHEN m.agent_type=d.agent THEN d.connection_id END),
                    m.source_msg_id IS NOT NULL OR m.origin_contact_id IS NOT NULL
                      OR m.role <> 'Agent' OR COALESCE(m.kind, 'standard') <> 'standard'
               FROM messages m JOIN discussions d ON d.id = m.discussion_id
               LEFT JOIN message_cli_authors mca ON mca.message_id = m.id
               LEFT JOIN agent_dispatch_jobs j ON j.id = m.agent_dispatch_job_id
              WHERE m.id = ?1",
            [message_id],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    Ok(match row {
        Some((Some(session), ..)) => Some(Author::Cli(session)),
        // Imported, received from a contact, or posted by Kronn: no agent of
        // this instance is known to have written it.
        Some((None, Some(agent), pseudo, connection, false)) => {
            Some(Author::Native(agent, pseudo, connection))
        }
        _ => None,
    })
}

/// Cards whose answer Kronn itself applies: only a human settles them, whoever
/// wrote the message that carries them.
fn kronn_applies(conn: &Connection, question: &DiscussionQuestion) -> Result<bool> {
    let key = &question.key;
    let task = question.task_ref.as_deref().unwrap_or_default();
    Ok(key.starts_with("kronn-")
        || key.starts_with(super::super::discussion_ceiling_requests::QUESTION_KEY_PREFIX)
        || key.starts_with(crate::core::cross_audit::QUESTION_KEY_PREFIX)
        || key.starts_with(crate::db::orchestration::DOCKER_ELEVATION_KEY_PREFIX)
        || key.starts_with(super::super::discussion_mcp::PREFIX)
        || task.starts_with("audit-td")
        || task.starts_with(crate::api::audit::briefing_cards::TASK_REF_PREFIX)
        || conn.query_row(
            "SELECT COALESCE(kind, 'standard') <> 'standard' FROM messages WHERE id=?1",
            [&question.source_message_id],
            |row| row.get::<_, bool>(0),
        )?)
}

/// The latest round of `key`, when the author of `message_id` may take it back;
/// otherwise why not.
fn own_pending(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    key: &str,
) -> Result<std::result::Result<DiscussionQuestion, String>> {
    let Some(question) = list(conn, discussion_id)?
        .questions
        .into_iter()
        .rfind(|question| question.key == key)
    else {
        return Ok(Err(format!("no card has the key `{key}`")));
    };
    let source = &question.source_message_id;
    if kronn_applies(conn, &question)? {
        return Ok(Err(format!(
            "key `{key}` belongs to a card whose answer Kronn applies: only the human settles it"
        )));
    }
    let author = author_of(conn, source)?;
    if author.is_none() || author != author_of(conn, message_id)? {
        return Ok(Err(format!(
            "key `{key}` was asked by another author in message {source}: only its author takes \
             it back"
        )));
    }
    let settled = match question.state {
        DiscussionQuestionState::Pending => return Ok(Ok(question)),
        DiscussionQuestionState::Answered => "was answered by the human",
        DiscussionQuestionState::Declined => "was declined by the human",
        DiscussionQuestionState::Cancelled => "was closed by the human",
        DiscussionQuestionState::Withdrawn => "is already withdrawn",
        DiscussionQuestionState::Replaced => "is already replaced",
    };
    Ok(Err(format!(
        "key `{key}` {settled}: nothing changed, read it with disc_question_list"
    )))
}

/// Ends the pending revision of a card. False when it is no longer pending:
/// something else settled it first.
fn end_pending(
    conn: &Connection,
    question: &DiscussionQuestion,
    state: &str,
    event: DiscussionQuestionEvent,
) -> Result<bool> {
    let at = event.at.clone();
    let history = with_event(question, event)?;
    Ok(conn.execute(
        "UPDATE discussion_questions SET state=?2, history_json=?3, updated_at=?4
          WHERE id=?1 AND state='pending' AND revision=?5",
        params![question.id, state, history, at, question.revision],
    )? == 1)
}

fn with_event(question: &DiscussionQuestion, event: DiscussionQuestionEvent) -> Result<String> {
    let mut history = question.history.clone();
    history.push(event);
    Ok(serde_json::to_string(&history)?)
}

fn actor_of(conn: &Connection, message_id: &str) -> Result<String> {
    Ok(conn.query_row(
        "SELECT COALESCE(author_pseudo, agent_type, 'Agent') FROM messages WHERE id=?1",
        [message_id],
        |row| row.get(0),
    )?)
}

/// Whether this message already took a card of this key back: a replay does
/// nothing, even once the human has reopened the card.
fn took_back(conn: &Connection, discussion_id: &str, message_id: &str, key: &str) -> Result<bool> {
    Ok(list(conn, discussion_id)?.questions.iter().any(|question| {
        question.key == key
            && question.history.iter().any(|event| {
                event.kind == DiscussionQuestionEventKind::Withdrawn
                    && event.message_id.as_deref() == Some(message_id)
            })
    }))
}

/// Applies a withdrawal fence; returns why it changed nothing.
pub(super) fn withdraw(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    body: &str,
) -> Result<Option<crate::core::anti_halluc::InvalidCard>> {
    let refused = |key: Option<String>, reason: String| {
        Ok(Some(crate::core::anti_halluc::InvalidCard { key, reason }))
    };
    let spec: WithdrawalSpec = match serde_json::from_str(body) {
        Ok(spec) => spec,
        Err(error) => return refused(None, format!("not a valid withdrawal: {error}")),
    };
    let key = Some(cut_at_word(&spec.withdraw, 100));
    if spec.version != 1 {
        return refused(key, "`version` must be 1".into());
    }
    if !stable_key(&spec.withdraw) {
        return refused(key, "`withdraw` must be the key of a card".into());
    }
    if !nonempty_bounded(&spec.reason, 1000) || !nonempty_bounded(&spec.decision_ref, 300) {
        return refused(
            key,
            "a withdrawal needs a `reason` (1-1000 characters) and a `decision_ref` (1-300)".into(),
        );
    }
    if took_back(conn, discussion_id, message_id, &spec.withdraw)? {
        return Ok(None);
    }
    let question = match own_pending(conn, discussion_id, message_id, &spec.withdraw)? {
        Ok(question) => question,
        Err(reason) => return refused(key, reason),
    };
    let event = DiscussionQuestionEvent {
        kind: DiscussionQuestionEventKind::Withdrawn,
        revision: question.revision,
        actor: actor_of(conn, message_id)?,
        at: Utc::now().to_rfc3339(),
        message_id: Some(message_id.into()),
        text: Some(spec.reason.trim().into()),
        decision_ref: Some(spec.decision_ref.trim().into()),
        replaced_by: None,
        replaced_by_key: None,
    };
    if end_pending(conn, &question, "withdrawn", event)? {
        return Ok(None);
    }
    refused(key, "the card was settled meanwhile".into())
}

/// Closes the card `key` for the card `(new_id, new_key)` about to be recorded.
/// Returns why it cannot be; the caller then records no new card either.
pub(super) fn replace(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    key: &str,
    (new_id, new_key): (&str, &str),
) -> Result<Option<String>> {
    let question = match own_pending(conn, discussion_id, message_id, key)? {
        Ok(question) => question,
        Err(reason) => return Ok(Some(reason)),
    };
    let event = DiscussionQuestionEvent {
        kind: DiscussionQuestionEventKind::Replaced,
        revision: question.revision,
        actor: actor_of(conn, message_id)?,
        at: Utc::now().to_rfc3339(),
        message_id: Some(message_id.into()),
        text: None,
        decision_ref: None,
        replaced_by: Some(new_id.into()),
        replaced_by_key: Some(new_key.into()),
    };
    Ok((!end_pending(conn, &question, "replaced", event)?)
        .then(|| format!("key `{key}` was settled meanwhile")))
}

/// The keys that stand for one decision with `key`: a card of one replaced a
/// card of the other, directly or through others.
fn decision_keys<'a>(cards: &'a [DiscussionQuestion], key: &'a str) -> HashSet<&'a str> {
    let links: Vec<(&str, &str)> = cards
        .iter()
        .filter_map(|card| {
            let by = replacement_of(card)?.replaced_by_key.as_deref()?;
            Some((card.key.as_str(), by))
        })
        .collect();
    let mut keys = HashSet::from([key]);
    loop {
        let known = keys.len();
        for (old, new) in &links {
            if keys.contains(old) || keys.contains(new) {
                keys.extend([*old, *new]);
            }
        }
        if keys.len() == known {
            return keys;
        }
    }
}

/// The key of a card that still waits for the decision of `key`, in any round
/// of any key linked to it: asking `key` again would leave two cards open.
pub(super) fn waiting_replacement(
    conn: &Connection,
    discussion_id: &str,
    key: &str,
) -> Result<Option<String>> {
    let cards = list(conn, discussion_id)?.questions;
    let keys = decision_keys(&cards, key);
    let waiting = cards.iter().rfind(|card| {
        card.state == DiscussionQuestionState::Pending && keys.contains(card.key.as_str())
    });
    Ok(waiting.map(|card| card.key.clone()))
}

fn replacement_of(question: &DiscussionQuestion) -> Option<&DiscussionQuestionEvent> {
    question
        .history
        .iter()
        .rfind(|event| event.kind == DiscussionQuestionEventKind::Replaced)
}

/// The human puts a withdrawn card back to `pending`, under a new revision. A
/// second click finds it reopened; a card whose decision was asked again since,
/// under its key or a linked one, stays closed: it never waits twice.
pub fn reopen(
    conn: &Connection,
    discussion_id: &str,
    question_id: &str,
    request: &ReopenDiscussionQuestionRequest,
    author_pseudo: &str,
) -> Result<DiscussionQuestion, AnswerError> {
    let cards = list(conn, discussion_id)?.questions;
    let question = cards
        .iter()
        .find(|card| card.id == question_id)
        .ok_or(AnswerError::NotFound)?;
    let reopened = question.history.iter().any(|event| {
        event.kind == DiscussionQuestionEventKind::Reopened
            && Some(event.revision) == request.revision.checked_add(1)
    });
    if question.state == DiscussionQuestionState::Pending && reopened {
        return Ok(question.clone());
    }
    let keys = decision_keys(&cards, &question.key);
    let latest = cards.iter().rfind(|card| keys.contains(card.key.as_str()));
    if question.state != DiscussionQuestionState::Withdrawn
        || question.revision != request.revision
        || latest.is_none_or(|card| card.id != question.id)
    {
        return Err(AnswerError::Conflict);
    }
    let at = Utc::now().to_rfc3339();
    let revision = question.revision + 1;
    let history = with_event(
        question,
        DiscussionQuestionEvent {
            kind: DiscussionQuestionEventKind::Reopened,
            revision,
            actor: author_pseudo.into(),
            at: at.clone(),
            message_id: None,
            text: None,
            decision_ref: None,
            replaced_by: None,
            replaced_by_key: None,
        },
    )?;
    let changed = conn
        .execute(
            "UPDATE discussion_questions
                SET state='pending', revision=?2, history_json=?3, updated_at=?4
              WHERE id=?1 AND state='withdrawn' AND revision=?5",
            params![question_id, revision, history, at, question.revision],
        )
        .map_err(anyhow::Error::from)?;
    if changed == 0 {
        return Err(AnswerError::Conflict);
    }
    list(conn, discussion_id)?
        .questions
        .into_iter()
        .find(|card| card.id == question_id)
        .ok_or(AnswerError::NotFound)
}

/// An answer sent to a card while its replacement was closing it: kept on the
/// card and told to its author, who learns which card it came from. It decides
/// nothing, and a second one is refused.
pub(super) fn record_late_answer(
    conn: &Connection,
    discussion_id: &str,
    mut question: DiscussionQuestion,
    said: &str,
    author_pseudo: &str,
    author_avatar_email: Option<&str>,
) -> Result<DiscussionQuestion, AnswerError> {
    let late = question
        .history
        .iter()
        .find(|event| event.kind == DiscussionQuestionEventKind::LateAnswer);
    if let Some(late) = late {
        return if late.text.as_deref() == Some(said) {
            Ok(question)
        } else {
            Err(AnswerError::Conflict)
        };
    }
    let by = replacement_of(&question)
        .and_then(|event| event.replaced_by_key.clone())
        .unwrap_or_default();
    let now = Utc::now();
    let message_id = format!("question-late:{}", question.id);
    let (key, asked) = (&question.key, &question.question);
    let content = crate::db::discussions::room_lang(conn, discussion_id).pick(
        format!(
            "Réponse arrivée sur la carte remplacée `{key}` — {asked}\n\n{said}\n\nElle ne \
             décide rien : la carte `{by}` a remplacé celle-ci."
        ),
        format!(
            "Answer received on the replaced card `{key}` — {asked}\n\n{said}\n\nIt decides \
             nothing: the card `{by}` replaced this one."
        ),
        format!(
            "Respuesta recibida en la tarjeta sustituida `{key}` — {asked}\n\n{said}\n\nNo \
             decide nada: la tarjeta `{by}` ha sustituido a esta."
        ),
        format!(
            "已被替换的卡片 `{key}` 收到回答 — {asked}\n\n{said}\n\n该回答不作任何决定：\
             卡片 `{by}` 已替换此卡片。"
        ),
    );
    publish_human_resolution(
        conn,
        discussion_id,
        &question,
        &message_id,
        content,
        &message_id,
        now,
        author_pseudo,
        author_avatar_email,
        true,
        RoomAgentWake::Never,
    )?;
    let event = DiscussionQuestionEvent {
        kind: DiscussionQuestionEventKind::LateAnswer,
        revision: question.revision,
        actor: author_pseudo.into(),
        at: now.to_rfc3339(),
        message_id: Some(message_id),
        text: Some(said.into()),
        decision_ref: None,
        replaced_by: None,
        replaced_by_key: None,
    };
    let history = with_event(&question, event.clone())?;
    conn.execute(
        "UPDATE discussion_questions SET history_json=?2, updated_at=?3
          WHERE id=?1 AND state='replaced'",
        params![question.id, history, event.at],
    )
    .map_err(anyhow::Error::from)?;
    question.updated_at = event.at.clone();
    question.history.push(event);
    Ok(question)
}
