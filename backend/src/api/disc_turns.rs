//! KT-2571 — the turns a joined CLI still owes, and settling them in bulk
//! without posting. A settlement belongs to one session: it wakes nobody and
//! changes nothing for the other addressees.

use std::collections::HashSet;

use axum::{
    extract::{Path, State},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    models::{ApiErrorCode, ApiResponse},
    AppState,
};

/// Turns of discussion `?1` that session `?2` owes, as the CTE `owed`: the
/// main-channel turns addressed to it (the rule of `addressed_to_session`)
/// that expect an answer, that no message of its own names in
/// `reply_to_message_id`, and that it has not settled.
pub(crate) const OWED_TURNS: &str = "WITH owed AS (
    SELECT m.id, m.sort_order, m.role, m.agent_type, m.timestamp, m.content
      FROM messages m
     WHERE m.discussion_id = ?1
       AND m.channel = 'main'
       AND m.id NOT IN (
           SELECT own.message_id FROM message_cli_authors own
            WHERE own.cli_session_id = ?2)
       AND (
           EXISTS (
               SELECT 1 FROM message_targets mt
                WHERE mt.message_id = m.id
                  AND mt.target_kind = 'cli'
                  AND mt.cli_session_id = ?2)
           OR (
               NOT EXISTS (
                   SELECT 1 FROM message_targets mt WHERE mt.message_id = m.id)
               AND m.target_agent IS NULL
               AND m.role = 'Agent'
               AND EXISTS (
                   SELECT 1 FROM messages parent
                     JOIN message_cli_authors pa ON pa.message_id = parent.id
                    WHERE parent.id = m.reply_to_message_id
                      AND parent.discussion_id = m.discussion_id
                      AND pa.cli_session_id = ?2)))
       AND m.id NOT IN (
           SELECT reply.reply_to_message_id
             FROM messages reply
             JOIN message_cli_authors closer ON closer.message_id = reply.id
            WHERE reply.discussion_id = ?1
              AND closer.cli_session_id = ?2
              AND reply.reply_to_message_id IS NOT NULL)
       AND NOT EXISTS (
           SELECT 1 FROM message_no_reply nr WHERE nr.message_id = m.id)
       AND NOT EXISTS (
           SELECT 1 FROM message_turn_settlements s
            WHERE s.cli_session_id = ?2 AND s.message_id = m.id)
)";

/// Bound on one call: `disc_meta` lists ten turns, a longer history takes a
/// few calls.
pub const MAX_SETTLED_PER_CALL: usize = 200;

#[derive(Debug, Clone, Deserialize)]
pub struct SettleTurnsRequest {
    pub session_id: String,
    #[serde(default)]
    pub agent_type: Option<String>,
    pub message_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnsettledTurn {
    pub message_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SettleTurnsReply {
    pub settled: u32,
    /// Settled by an earlier call: repeating a call is harmless.
    pub already_settled: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<UnsettledTurn>,
}

/// Settles, for `session_pk` alone, the turns it owes among `message_ids`. A
/// human's turn and one carrying a pending decision card stay open.
pub(crate) fn settle_turns(
    conn: &rusqlite::Connection,
    disc_id: &str,
    session_pk: i64,
    message_ids: &[String],
) -> anyhow::Result<SettleTurnsReply> {
    let tx = conn.unchecked_transaction()?;
    let reply = settle_within_tx(&tx, disc_id, session_pk, message_ids)?;
    tx.commit()?;
    Ok(reply)
}

/// The caller owns the transaction so a rejected extra acknowledgement can
/// roll back the whole reply. Both entry points enforce the same protections.
pub fn settle_within_tx(
    tx: &rusqlite::Transaction<'_>,
    disc_id: &str,
    session_pk: i64,
    message_ids: &[String],
) -> anyhow::Result<SettleTurnsReply> {
    let mut reply = SettleTurnsReply::default();
    {
        let mut owed = tx.prepare(&format!(
            "{OWED_TURNS}
             SELECT role, EXISTS(
                        SELECT 1 FROM discussion_questions q
                         WHERE q.source_message_id = owed.id AND q.state = 'pending')
               FROM owed WHERE id = ?3"
        ))?;
        let mut before = tx.prepare(
            "SELECT 1 FROM message_turn_settlements s
               JOIN messages m ON m.id = s.message_id
              WHERE m.discussion_id = ?1 AND s.cli_session_id = ?2 AND s.message_id = ?3",
        )?;
        let mut settle = tx.prepare(
            "INSERT INTO message_turn_settlements (message_id, cli_session_id, settled_at)
             VALUES (?1, ?2, ?3)",
        )?;
        let now = chrono::Utc::now().to_rfc3339();
        let mut seen = HashSet::new();
        for id in message_ids.iter().filter(|id| seen.insert(id.as_str())) {
            let turn = {
                let mut rows = owed.query(rusqlite::params![disc_id, session_pk, id])?;
                match rows.next()? {
                    Some(row) => Some((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
                    None => None,
                }
            };
            let refusal = match turn {
                Some((role, _)) if role == "User" => {
                    "a human wrote it: answer it, or acknowledge it with a note"
                }
                Some((_, true)) => "it carries a decision card still waiting for the human",
                Some(_) => {
                    settle.execute(rusqlite::params![id, session_pk, now])?;
                    reply.settled += 1;
                    continue;
                }
                None if before.exists(rusqlite::params![disc_id, session_pk, id])? => {
                    reply.already_settled += 1;
                    continue;
                }
                None => "not an open turn of this session in this discussion",
            };
            reply.refused.push(UnsettledTurn {
                message_id: id.clone(),
                reason: refusal.to_string(),
            });
        }
    }
    Ok(reply)
}

/// `POST /api/discussions/{id}/turns/settle`
pub async fn settle(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SettleTurnsRequest>,
) -> Json<ApiResponse<SettleTurnsReply>> {
    if req.session_id.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "session_id required",
        ));
    }
    if req.message_ids.is_empty() || req.message_ids.len() > MAX_SETTLED_PER_CALL {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            format!("message_ids takes 1 to {MAX_SETTLED_PER_CALL} ids"),
        ));
    }
    let result = state
        .db
        .with_conn(move |conn| {
            let agent = req.agent_type.filter(|agent| !agent.trim().is_empty());
            crate::api::disc_invite::caller_session_in_disc(
                conn,
                &id,
                agent.as_deref(),
                &req.session_id,
            )?
            .map(|(session_pk, _)| settle_turns(conn, &id, session_pk, &req.message_ids))
            .transpose()
        })
        .await;
    Json(match result {
        Ok(Some(reply)) => ApiResponse::ok(reply),
        Ok(None) => ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "This session is not live in this discussion",
        ),
        Err(error) => ApiResponse::err_coded(ApiErrorCode::Internal, format!("DB error: {error}")),
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "disc_turns_tests.rs"]
mod tests;
