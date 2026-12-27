//! Discussion introspection — 3 endpoints that expose the conversation
//! as a queryable resource for the agent.
//!
//! Pre-fix Kronn ran an opportunistic auto-summary loop after every
//! agent reply (cf. `orchestration::maybe_generate_summary`). On big-
//! context models the summary fired before the agent ever needed it,
//! burning ~500-2000 tokens per call for nothing. The shipping
//! `summary_strategy` enum (DB migration 047) lets the user disable
//! that behaviour per-discussion.
//!
//! These endpoints close the loop: once auto-fire is off, the agent
//! decides at runtime whether it needs a summary, a specific message,
//! or just metadata. Routes:
//!
//! - `GET    /api/discussions/{id}/meta`               — counts + flags
//! - `GET    /api/discussions/{id}/message/{idx}`      — single message
//! - `POST   /api/discussions/{id}/summarize`          — on-demand summary
//!
//! The transport for the agent is an MCP stdio bridge
//! (`backend/scripts/disc-introspection-mcp.py`) auto-wired into the
//! per-disc `.mcp.json` when `summary_strategy != Off`. The bridge
//! turns each MCP tool call into one HTTP call against the routes
//! above, so the actual data lives in this single Rust module.

use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::agents::agent_display_name;
use crate::models::*;
use crate::AppState;
use std::time::Duration;

/// Compact metadata returned by `disc_meta` — everything the agent might
/// need to decide whether to fetch context, without leaking the full
/// transcript. `tokens_used_total` is the cumulative billed token count
/// for the discussion (sum of every message's `tokens_used`).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMeta {
    pub id: String,
    pub title: String,
    pub agent: AgentType,
    pub tier: ModelTier,
    pub message_count: u32,
    pub tokens_used_total: u64,
    pub summary_strategy: SummaryStrategy,
    pub has_cached_summary: bool,
    /// 0-indexed position of the last message included in
    /// `summary_cache`. `None` means no summary has been generated yet.
    pub summary_up_to_msg_idx: Option<u32>,
    /// Number of non-system messages added since the cached summary was
    /// last refreshed. Lets the agent gauge whether the summary is fresh
    /// enough to trust.
    pub msgs_since_last_summary: u32,
    pub language: String,
    /// Long-poll pacing contract for multi-agent rooms (stab-1).
    #[serde(default)]
    pub poll_policy: PollBackoffPolicy,
    /// stab-3 — current server-computed regime for this disc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pacing: Option<PacingState>,
    pub project_id: Option<String>,
}

/// Single-message read shape — same fields as the underlying
/// `DiscussionMessage` minus internal-only metadata.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMessageRead {
    pub idx: u32,
    pub id: String,
    /// Stable compact reference accepted by `disc_get_message`.
    pub message_ref: String,
    pub role: MessageRole,
    pub channel: MessageChannel,
    pub content: String,
    pub agent_type: Option<AgentType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    /// Exact joined CLI identity that authored this message, when locally
    /// verifiable. Use it as the durable target for a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_target: Option<MessageTarget>,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub tokens_used: u64,
    /// Files attached to this message (0.8.8). Lets an agent that navigates to
    /// an old message see what was uploaded with it instead of being blind to
    /// a discussed image. Empty for messages with no attachments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    /// Optional compact context requested by the caller. Attachments stay on
    /// the target message only so a small window does not fan out DB reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<DiscussionMessageContextItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<DiscussionMessageContextItem>,
}

/// Lean surrounding-message shape for a `disc_get_message` window.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMessageContextItem {
    pub idx: u32,
    pub id: String,
    pub message_ref: String,
    pub role: MessageRole,
    pub content: String,
    pub agent_type: Option<AgentType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MessageWindowQuery {
    #[serde(default)]
    pub before: u32,
    #[serde(default)]
    pub after: u32,
}

#[derive(Debug, Default, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionNoteListQuery {
    #[serde(default)]
    pub cursor: Option<i64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionNote {
    pub sort_order: i64,
    pub message: DiscussionMessage,
    pub attachments: Vec<MessageAttachment>,
    /// KT-580 — when this note was last rewritten, or `None` if it never was.
    /// A corrected note must say so: silently replacing what someone wrote for
    /// themselves is the one thing an editable note must not do.
    pub revised_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionNoteListResponse {
    pub discussion_id: String,
    pub total_notes: u32,
    pub notes: Vec<DiscussionNote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<i64>,
}

/// stab-1 (Romu) — EXPLICIT long-poll pacing contract, returned by
/// `disc_meta` and `peer-join` instead of living as an implicit convention
/// in each agent's prompt. Agents walk `poll_backoff_seconds` while the
/// room is silent (staying on the last value once exhausted) and reset to
/// the first entry as soon as a peer message arrives.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PollBackoffPolicy {
    pub poll_backoff_seconds: Vec<u32>,
    pub reset_on_peer_message: bool,
    pub max_delay_seconds: u32,
    /// stab-3 — poll interval while a HUMAN attention lease is active
    /// (a User message opens/renews the lease). Debated Claude/Codex,
    /// Romu's requirement: sub-minute answers while he is present.
    pub hot_poll_seconds: u32,
    /// How long a User message keeps the room in the hot regime.
    pub user_attention_lease_seconds: u32,
}

impl Default for PollBackoffPolicy {
    fn default() -> Self {
        Self {
            poll_backoff_seconds: vec![30, 30, 60, 60, 120, 120, 240, 240, 480],
            reset_on_peer_message: true,
            max_delay_seconds: 480,
            hot_poll_seconds: 40,
            user_attention_lease_seconds: 1800,
        }
    }
}

/// stab-3 — pacing state COMPUTED BY THE SERVER (the agents apply it, they
/// don't interpret): hot while the last User message is within the lease,
/// cold otherwise. In BOTH regimes `next_delay_seconds` is the instruction
/// to apply verbatim — in cold it is the backoff-ramp step derived
/// statelessly from the elapsed silence (see `pacing_for`).
/// Closed set — a typo'd regime must fail to COMPILE, and the generated TS
/// side gets the `"hot" | "cold"` union instead of `string` (Copilot round 5).
/// Wire format stays the lowercase string the bridge already reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum PacingRegime {
    Hot,
    Cold,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PacingState {
    pub regime: PacingRegime,
    pub next_delay_seconds: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attention_until: Option<String>,
}

impl Default for PacingState {
    /// Conservative cold-cap placeholder — response builders overwrite it
    /// with the real `pacing_for` result; a leaked default can only slow
    /// an agent down, never make it hammer the server.
    fn default() -> Self {
        Self {
            regime: PacingRegime::Cold,
            next_delay_seconds: PollBackoffPolicy::default().max_delay_seconds,
            attention_until: None,
        }
    }
}

/// Compute the pacing. Hot while the last USER message is within the
/// attention lease. Cold otherwise — with the backoff ramp derived
/// STATELESSLY from the time elapsed since the last message of ANY role
/// (Codex review: the server must decide the cold delay too, not leave a
/// "MAY ramp up" ambiguity to clients; deriving the ramp position from
/// elapsed time gives every client the same deterministic answer without
/// per-session counters). Walk the cumulative schedule: right after
/// activity the delays are short, converging to the cap as silence lasts.
pub(crate) fn pacing_for(
    last_user_msg_at: Option<chrono::DateTime<chrono::Utc>>,
    last_any_msg_at: Option<chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
    policy: &PollBackoffPolicy,
) -> PacingState {
    if let Some(t) = last_user_msg_at {
        let lease_end = t + chrono::Duration::seconds(policy.user_attention_lease_seconds as i64);
        if now < lease_end {
            return PacingState {
                regime: PacingRegime::Hot,
                next_delay_seconds: policy.hot_poll_seconds,
                attention_until: Some(lease_end.to_rfc3339()),
            };
        }
    }
    let next_delay_seconds = match last_any_msg_at {
        Some(t) => {
            let elapsed = (now - t).num_seconds().max(0) as u64;
            let mut cum: u64 = 0;
            let mut pick = policy.max_delay_seconds;
            for &step in &policy.poll_backoff_seconds {
                cum += step as u64;
                if elapsed < cum {
                    pick = step;
                    break;
                }
            }
            pick
        }
        None => policy.max_delay_seconds,
    };
    PacingState {
        regime: PacingRegime::Cold,
        next_delay_seconds,
        attention_until: None,
    }
}

/// Lean attachment descriptor surfaced to agents via `disc_get_message`. The
/// `disk_path` lets a file-tool-capable agent open the image directly.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageAttachment {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub disk_path: Option<String>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct SummarizeRequest {
    /// 0-based start index (inclusive). `None` = start of transcript.
    #[serde(default)]
    pub from: Option<u32>,
    /// 0-based end index (exclusive). `None` = up to the latest message.
    #[serde(default)]
    pub to: Option<u32>,
    /// Force regeneration even if the cached summary covers the same
    /// range. Useful when the agent thinks the cached summary is stale.
    #[serde(default)]
    pub force_refresh: bool,
    /// Include out-of-context notes in this explicit audit-style read.
    #[serde(default)]
    pub include_notes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SummarizeResponse {
    pub summary: String,
    pub from_idx: u32,
    pub to_idx: u32,
    pub generated: bool,
    /// Tokens spent generating the summary. `0` when served from cache.
    pub tokens_used: u64,
}

/// KT-2563 — a joined CLI names its session to learn the turns it still owes.
#[derive(Debug, Default, Deserialize)]
pub struct DiscMetaQuery {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub agent_type: Option<String>,
}

/// `GET /meta` as served: the metadata, plus the turns a named joined CLI
/// still owes. The UI never names a session, so its type stays `DiscussionMeta`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscussionMetaReply {
    #[serde(flatten)]
    pub meta: DiscussionMeta,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_addressed: Option<crate::api::disc_invite::OpenAddressed>,
}

/// `GET /api/discussions/{id}/meta`
pub async fn disc_meta(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DiscMetaQuery>,
) -> Json<ApiResponse<DiscussionMetaReply>> {
    let did = id.clone();
    let disc = match state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionInfo,
                format!("DB error: {}", e),
            ))
        }
    };

    // Bump the per-disc tool counter (UI pill in ChatHeader). Best-effort —
    // a counter-write failure must not fail the introspection call.
    let did_bump = id.clone();
    let _ = state
        .db
        .with_conn(move |conn| crate::db::discussions::bump_introspection_count(conn, &did_bump))
        .await;

    let non_system_count = disc
        .messages
        .iter()
        .filter(|m| !matches!(m.role, MessageRole::System))
        .count() as u32;
    let last_summary = disc.summary_up_to_msg_idx.unwrap_or(0);
    let msgs_since_last_summary = non_system_count.saturating_sub(last_summary);

    let tokens_used_total: u64 = disc.messages.iter().map(|m| m.tokens_used).sum();

    // Same computation as the wait/join paths — pacing_for_disc reads the
    // RECEPTION-clock anchors (072), while `disc.messages[..].timestamp` is
    // the authored clock (Copilot round 3: the two answers must not diverge
    // on a federated message stamped in the past).
    let pacing = crate::api::disc_invite::pacing_for_disc(&state, &id).await;
    let open_addressed = match q.session_id.filter(|session| !session.trim().is_empty()) {
        Some(session) => {
            let did = id.clone();
            let agent = q.agent_type.filter(|agent| !agent.trim().is_empty());
            state
                .db
                .with_read_conn(move |conn| {
                    crate::api::disc_invite::caller_session_in_disc(
                        conn,
                        &did,
                        agent.as_deref(),
                        &session,
                    )?
                    .map(|(session_pk, _)| {
                        crate::api::disc_invite::open_addressed_turns(conn, &did, session_pk)
                    })
                    .transpose()
                })
                .await
                // Advisory: the metadata stays useful without it.
                .unwrap_or_else(|error| {
                    tracing::warn!(disc = %id, %error, "disc_meta: open addressed turns unavailable");
                    None
                })
        }
        None => None,
    };
    Json(ApiResponse::ok(DiscussionMetaReply {
        meta: DiscussionMeta {
            poll_policy: PollBackoffPolicy::default(),
            pacing: Some(pacing),
            id: disc.id,
            title: disc.title,
            agent: disc.agent,
            tier: disc.tier,
            message_count: non_system_count,
            tokens_used_total,
            summary_strategy: disc.summary_strategy,
            has_cached_summary: disc.summary_cache.is_some(),
            summary_up_to_msg_idx: disc.summary_up_to_msg_idx,
            msgs_since_last_summary,
            language: disc.language,
            project_id: disc.project_id,
        },
        open_addressed,
    }))
}

const MAX_MESSAGE_CONTEXT: u32 = 10;

fn short_message_ref(id: &str) -> String {
    format!("MSG-{}", id.chars().take(8).collect::<String>())
}

fn resolve_message_selector(
    messages: &[DiscussionMessage],
    selector: &str,
) -> Result<usize, String> {
    if let Ok(n) = selector.parse::<i64>() {
        let main_indices = messages
            .iter()
            .enumerate()
            .filter_map(|(idx, message)| {
                matches!(message.channel, MessageChannel::Main).then_some(idx)
            })
            .collect::<Vec<_>>();
        let total = main_indices.len();
        if n >= 0 {
            let idx = n as usize;
            return main_indices
                .get(idx)
                .copied()
                .ok_or_else(|| format!("Index {} out of range (total {})", idx, total));
        }
        let from_end = n.unsigned_abs() as usize;
        return (from_end <= total)
            .then(|| main_indices[total - from_end])
            .ok_or_else(|| format!("Negative index {} out of range (total {})", n, total));
    }

    // Exact IDs win before interpreting `MSG-` as the human-reference prefix.
    // This keeps legacy/non-UUID message IDs such as `msg-import-…` resolvable.
    if let Some((idx, _)) = messages
        .iter()
        .enumerate()
        .find(|(_, message)| message.id.eq_ignore_ascii_case(selector))
    {
        return Ok(idx);
    }

    let id_selector = if selector
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("MSG-"))
    {
        &selector[4..]
    } else {
        selector
    };
    if id_selector.is_empty() {
        return Err("Invalid message selector — expected idx, MSG-xxxxxxxx, or full UUID".into());
    }

    if let Some((idx, _)) = messages
        .iter()
        .enumerate()
        .find(|(_, message)| message.id.eq_ignore_ascii_case(id_selector))
    {
        return Ok(idx);
    }
    if id_selector.chars().count() < 8 {
        return Err("Message ID prefixes must contain at least 8 characters".into());
    }

    let needle = id_selector.to_ascii_lowercase();
    let matches: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(idx, message)| {
            message
                .id
                .to_ascii_lowercase()
                .starts_with(&needle)
                .then_some(idx)
        })
        .collect();
    match matches.as_slice() {
        [idx] => Ok(*idx),
        [] => Err(format!("Message {} not found in this discussion", selector)),
        _ => Err(format!(
            "Message prefix {} is ambiguous in this discussion",
            selector
        )),
    }
}

fn context_item(idx: usize, message: &DiscussionMessage) -> DiscussionMessageContextItem {
    DiscussionMessageContextItem {
        idx: idx as u32,
        id: message.id.clone(),
        message_ref: short_message_ref(&message.id),
        role: message.role.clone(),
        content: message.content.clone(),
        agent_type: message.agent_type.clone(),
        reply_to_message_id: message.reply_to_message_id.clone(),
        timestamp: message.timestamp,
    }
}

/// `GET /api/discussions/{id}/message/{selector}`
///
/// `selector` accepts a positive/negative numeric index, a compact
/// `MSG-xxxxxxxx` reference, an unprefixed ID prefix, or a full message UUID.
/// Optional `before` / `after` query parameters return a bounded lean window.
pub async fn disc_get_message(
    State(state): State<AppState>,
    Path((id, selector)): Path<(String, String)>,
    Query(window): Query<MessageWindowQuery>,
) -> Json<ApiResponse<DiscussionMessageRead>> {
    let did = id.clone();
    let disc = match state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => return Json(ApiResponse::err("Discussion not found")),
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };

    let did_bump = id.clone();
    let _ = state
        .db
        .with_conn(move |conn| crate::db::discussions::bump_introspection_count(conn, &did_bump))
        .await;

    let total = disc.messages.len();
    if total == 0 {
        return Json(ApiResponse::err("Discussion has no messages"));
    }
    if window.before > MAX_MESSAGE_CONTEXT || window.after > MAX_MESSAGE_CONTEXT {
        return Json(ApiResponse::err(format!(
            "Message context is limited to {} before and {} after",
            MAX_MESSAGE_CONTEXT, MAX_MESSAGE_CONTEXT
        )));
    }
    let resolved_idx = match resolve_message_selector(&disc.messages, &selector) {
        Ok(idx) => idx,
        Err(error) => return Json(ApiResponse::err(error)),
    };

    let msg = &disc.messages[resolved_idx];
    let msg_id = msg.id.clone();
    let did_for_message_meta = id.clone();
    let (attachments, reply_target) = state
        .db
        .with_conn(move |conn| {
            let attachments = crate::db::discussions::list_context_files_for_message_in(
                conn,
                &did_for_message_meta,
                &msg_id,
            )?;
            let reply_target = crate::db::discussions::message_cli_author_target(
                conn,
                &did_for_message_meta,
                &msg_id,
            )?;
            Ok((attachments, reply_target))
        })
        .await
        .unwrap_or_default();
    let attachments = attachments
        .into_iter()
        .map(|f| MessageAttachment {
            id: f.id,
            filename: f.filename,
            mime_type: f.mime_type,
            disk_path: f.disk_path,
        })
        .collect();
    let main_messages = disc
        .messages
        .iter()
        .enumerate()
        .filter(|(_, message)| matches!(message.channel, MessageChannel::Main))
        .collect::<Vec<_>>();
    let main_position = main_messages
        .iter()
        .position(|(physical_idx, _)| *physical_idx == resolved_idx);
    let insertion_position =
        main_messages.partition_point(|(physical_idx, _)| *physical_idx < resolved_idx);
    let before_end = main_position.unwrap_or(insertion_position);
    let before_start = before_end.saturating_sub(window.before as usize);
    let before = main_messages[before_start..before_end]
        .iter()
        .enumerate()
        .map(|(offset, (_, message))| context_item(before_start + offset, message))
        .collect();
    let after_start = main_position.map_or(insertion_position, |position| position + 1);
    let after_end = (after_start + window.after as usize).min(main_messages.len());
    let after = main_messages[after_start..after_end]
        .iter()
        .enumerate()
        .map(|(offset, (_, message))| context_item(after_start + offset, message))
        .collect();
    Json(ApiResponse::ok(DiscussionMessageRead {
        idx: main_position.map_or(resolved_idx as u32, |position| position as u32),
        id: msg.id.clone(),
        message_ref: short_message_ref(&msg.id),
        role: msg.role.clone(),
        channel: msg.channel,
        content: msg.content.clone(),
        agent_type: msg.agent_type.clone(),
        reply_to_message_id: msg.reply_to_message_id.clone(),
        reply_target,
        timestamp: msg.timestamp,
        tokens_used: msg.tokens_used,
        attachments,
        before,
        after,
    }))
}

/// `GET /api/discussions/{id}/notes`
///
/// Dedicated, bounded note reader. Ordinary history tools stay silent by
/// default; callers opt into this channel deliberately.
pub async fn disc_note_list(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DiscussionNoteListQuery>,
) -> Json<ApiResponse<DiscussionNoteListResponse>> {
    let cursor = query.cursor.unwrap_or(-1);
    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let did = id.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            let total_notes = crate::db::discussions::count_notes(conn, &did)?;
            let mut rows = crate::db::discussions::list_notes(conn, &did, cursor, limit + 1)?;
            let has_more = rows.len() > limit as usize;
            if has_more {
                rows.truncate(limit as usize);
            }
            let next_cursor = has_more
                .then(|| rows.last().map(|(sort_order, _)| *sort_order))
                .flatten();
            let rows = rows
                .into_iter()
                .map(|(sort_order, message)| {
                    let attachments = crate::db::discussions::list_context_files_for_message_in(
                        conn,
                        &did,
                        &message.id,
                    )?
                    .into_iter()
                    .map(|file| MessageAttachment {
                        id: file.id,
                        filename: file.filename,
                        mime_type: file.mime_type,
                        disk_path: file.disk_path,
                    })
                    .collect();
                    // MAX over an empty set is one NULL row, so this always
                    // returns exactly one row and the Option is the answer.
                    let revised_at: Option<String> = conn.query_row(
                        "SELECT MAX(revision) FROM message_revision_events
                         WHERE target_message_id = ?1",
                        [&message.id],
                        |row| row.get(0),
                    )?;
                    Ok((sort_order, message, attachments, revised_at))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            Ok((total_notes, rows, next_cursor))
        })
        .await;
    match result {
        Ok((total_notes, rows, next_cursor)) => Json(ApiResponse::ok(DiscussionNoteListResponse {
            discussion_id: id,
            total_notes,
            notes: rows
                .into_iter()
                .map(
                    |(sort_order, message, attachments, revised_at)| DiscussionNote {
                        sort_order,
                        message,
                        attachments,
                        revised_at,
                    },
                )
                .collect(),
            next_cursor,
        })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionInfo,
            format!("DB error: {error}"),
        )),
    }
}

/// Resolve the configurable absolute timeout captured when each run starts.
pub fn configured_agent_global_timeout(minutes: u32) -> Duration {
    let minutes = crate::models::clamp_agent_global_timeout_min(u64::from(minutes));
    Duration::from_secs(u64::from(minutes) * 60)
}

pub async fn checked_launch_connection(
    state: &AppState,
    agent: &AgentType,
    connection_id: Option<&str>,
    tier: ModelTier,
    model_tiers: &crate::models::setup::ModelTiersConfig,
) -> Result<(Option<ExternalApiConnection>, Option<String>), String> {
    crate::http_transport::validate_connection_target(state, agent, connection_id).await?;
    let connection = match connection_id {
        Some(id) => {
            let lookup = id.to_string();
            Some(
                state
                    .db
                    .with_read_conn(move |conn| {
                        crate::db::external_api_connections::get(conn, &lookup)
                    })
                    .await
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| format!("External API connection {id} was not found"))?,
            )
        }
        None => None,
    };
    if let Some(connection) = connection.as_ref() {
        let actual_agent =
            crate::db::external_api_connections::target_for_connection(connection).agent_type;
        if actual_agent != *agent {
            return Err(format!(
                "External API connection {} no longer matches agent {:?}",
                connection.id, agent
            ));
        }
        if connection
            .endpoint
            .as_deref()
            .is_none_or(|endpoint| endpoint.trim().is_empty())
        {
            return Err(format!(
                "External API connection {} has no HTTP endpoint",
                connection.id
            ));
        }
    }
    let runtime_target_id = connection
        .as_ref()
        .map(|connection| crate::db::model_catalog::http_runtime_target_id(&connection.id));
    let model = connection
        .as_ref()
        .and_then(|connection| crate::http_transport::connection_tier_model(connection, tier));
    let preflight = crate::core::model_catalog::preflight_resolve(
        &state.db,
        runtime_target_id.as_deref(),
        agent.clone(),
        tier,
        model.as_deref(),
        Some(model_tiers),
    )
    .await
    .map_err(|failure| {
        format!(
            "model_catalog_preflight_failed:{}",
            serde_json::to_string(&failure).unwrap_or_default()
        )
    })?;
    Ok((connection, preflight.effective_model))
}

/// On-demand summarizer used by `disc_introspection::disc_summarize`.
///
/// Like `maybe_generate_summary` (the Auto-strategy auto-fire above) but
/// the caller picks the message range explicitly. Returns the generated
/// text + a coarse token estimate (0 for now — proper accounting is
/// queued with the ranged-cache work in Phase B). The eco-tier model of
/// the discussion's own agent is used. Cache is NOT updated here:
/// ranged summaries don't fit the existing `summary_cache` shape (which
/// is keyed only by `summary_up_to_msg_idx`). When a follow-up brings a
/// proper ranged cache, this function is the single place to update.
pub async fn generate_summary_on_demand(
    state: &AppState,
    disc: &Discussion,
    from_idx: u32,
    to_idx: u32,
    tokens: &TokensConfig,
    include_notes: bool,
) -> Result<(String, u64, Option<String>), String> {
    use crate::agents::runner;

    if from_idx >= to_idx {
        return Err(format!("Invalid range: from {} >= to {}", from_idx, to_idx));
    }
    let non_system: Vec<&DiscussionMessage> = disc
        .messages
        .iter()
        .filter(|m| {
            (include_notes || matches!(m.channel, crate::models::MessageChannel::Main))
                && !matches!(m.role, MessageRole::System)
        })
        .collect();
    let total = non_system.len() as u32;
    let from = from_idx.min(total) as usize;
    let to = to_idx.min(total) as usize;
    if from >= to {
        return Err("Empty range after clamping".into());
    }
    let slice = &non_system[from..to];
    if slice.is_empty() {
        return Err("Empty message slice".into());
    }
    let lines: Vec<String> = slice
        .iter()
        .map(|m| {
            let role = match m.role {
                MessageRole::User => "User".to_string(),
                MessageRole::Agent => m
                    .agent_type
                    .as_ref()
                    .map(agent_display_name)
                    .unwrap_or_else(|| "Agent".into()),
                MessageRole::System => "System".to_string(),
            };
            format!("{}: {}", role, m.content)
        })
        .collect();
    let block = lines.join("\n\n");
    // UTF-8-safe truncation at 20K chars.
    let max_input = 20_000usize;
    let block_truncated = if block.len() <= max_input {
        block.as_str()
    } else {
        let start = block.len() - max_input;
        let safe_start = block.ceil_char_boundary(start);
        &block[safe_start..]
    };
    let lang = if !disc.language.is_empty() {
        disc.language.clone()
    } else {
        let cfg = state.config.read().await;
        cfg.language.clone()
    };
    let summary_prompt = match lang.as_str() {
        "fr" => format!(
            "Vous êtes un résumeur. Produisez UNIQUEMENT le résumé, sans introduction.\n\
            Résumez les messages ci-dessous en 3 à 10 phrases (400 mots max).\n\
            Conservez : décisions prises, identifiants techniques, questions ouvertes, état actuel.\n\
            Faits uniquement. Remplacez tout secret par [REDACTED].\n\n<messages>\n{}\n</messages>",
            block_truncated
        ),
        "es" => format!(
            "Eres un sintetizador. Produce SOLO el resumen, sin introducción.\n\
            Resume los mensajes en 3 a 10 frases (400 palabras máx).\n\
            Conserva: decisiones, identificadores técnicos, preguntas abiertas, estado actual.\n\
            Solo hechos. Reemplaza cualquier secreto por [REDACTED].\n\n<messages>\n{}\n</messages>",
            block_truncated
        ),
        _ => format!(
            "You are a summarizer. Output ONLY the summary, no preamble.\n\
            Summarize the messages below in 3-10 sentences (400 words max).\n\
            Keep: decisions made, technical identifiers, open questions, current state.\n\
            Facts only. Replace any secret with [REDACTED].\n\n<messages>\n{}\n</messages>",
            block_truncated
        ),
    };
    let (model_tiers, http_endpoints, ollama_context_overrides, http_request_timeout, full_access) = {
        let cfg = state.config.read().await;
        (
            cfg.agents.model_tiers.clone(),
            crate::models::setup::HttpEndpoints::from_agents(&cfg.agents),
            cfg.server.ollama_context_overrides.clone(),
            configured_agent_global_timeout(if disc.agent == AgentType::Ollama {
                cfg.server.local_agent_global_timeout_min
            } else {
                cfg.server.agent_global_timeout_min
            }),
            // A native runtime needs its own full-access setting, like any
            // other launch of the discussion's agent.
            cfg.agents.full_access_for(&disc.agent),
        )
    };
    let (connection, model_override) = checked_launch_connection(
        state,
        &disc.agent,
        disc.connection_id.as_deref(),
        ModelTier::Economy,
        &model_tiers,
    )
    .await?;
    let external_http = connection
        .as_ref()
        .and_then(|connection| crate::http_transport::external_http_runtime(connection, tokens));
    // KT-2451 — a native agent starts only at Accès complet: this project-less
    // turn reads the room's level, as a room turn does.
    let access = if runner::runs_only_at_full_access(&disc.agent) {
        let (did, agent) = (disc.id.clone(), disc.agent.clone());
        let level = state
            .db
            .with_read_conn(move |conn| {
                crate::core::access_launch::room_level(conn, &did, &agent, false)
            })
            .await
            .map_err(|e| format!("access level unreadable: {e}"))?;
        let enabled = crate::core::config::saved_native_enabled(&disc.agent);
        Some(crate::core::access_launch::discussion_access(
            &disc.agent,
            level,
            enabled,
            &[],
        ))
    } else {
        None
    };
    let full_access = match &access {
        Some(access) => access.confinement == crate::core::access::Confinement::None,
        // Every other agent: unconfined only at the room's Accès complet, as a
        // project-less room turn reads it, never at a switch left on.
        None => {
            let (did, agent) = (disc.id.clone(), disc.agent.clone());
            state
                .db
                .with_read_conn(move |conn| {
                    crate::core::access_launch::room_level(conn, &did, &agent, full_access)
                })
                .await
                .is_ok_and(|level| level.0 == crate::models::TrustLevel::Full)
        }
    };
    let mut process = runner::start_agent_with_config(runner::AgentStartConfig {
        access: access.as_ref(),
        mcp_context_override: Some(""),
        tier: ModelTier::Economy,
        ollama_context_overrides: Some(&ollama_context_overrides),
        http_request_timeout: Some(http_request_timeout),
        model_tiers: Some(&model_tiers),
        http_endpoints: Some(&http_endpoints),
        external_http: external_http.as_ref(),
        model_override: model_override.as_deref(),
        // Same boundary as automatic summarisation: the requested message
        // slice is already in the prompt, so tools add risk but no capability.
        tools: None,
        full_access,
        ..runner::AgentStartConfig::new(
            &disc.agent,
            "",
            &summary_prompt,
            tokens,
            runner::RegisteredProjects::read(&state.db).await,
        )
    })
    .await
    .map_err(|e| {
        if e.starts_with(runner::NATIVE_FULL_ACCESS_REQUIRED) {
            runner::native_refusal_in(&e, &disc.agent, &lang)
        } else {
            format!("agent start failed: {}", e)
        }
    })?;

    let mut out = String::new();
    let mut text_blocks = runner::TextBlockJoiner::default();
    // Stream-json reports token counts inline via the `result` event.
    // We accumulate them as we go so the `tokens_used` returned to the
    // agent reflects the actual eco-tier cost of THIS summary call —
    // not zero like Phase A's placeholder.
    let mut stream_json_tokens: u64 = 0;
    let is_stream_json = process.output_mode == runner::OutputMode::StreamJson;
    // Ollama streams raw token fragments (no '\n' re-join); CLI text agents
    // stream lines.
    let raw_stream = process.raw_token_stream();
    while let Some(line) = process.next_line().await {
        if is_stream_json {
            match runner::parse_claude_stream_line(&line) {
                runner::StreamJsonEvent::Text(text) => out.push_str(&text_blocks.join(text)),
                runner::StreamJsonEvent::ToolEnd => text_blocks.block_ended(),
                runner::StreamJsonEvent::Usage {
                    input_tokens,
                    output_tokens,
                    ..
                } => {
                    let total = input_tokens.saturating_add(output_tokens);
                    stream_json_tokens = stream_json_tokens.max(total);
                }
                _ => {}
            }
        } else {
            if !raw_stream && !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&line);
        }
    }
    let _ = process.child.wait().await;
    let out = runner::settle_http_answer(&disc.agent, out);

    if out.trim().is_empty() {
        return Err("Agent returned an empty summary".into());
    }

    // Token accounting: prefer the inline stream-json count when present,
    // else fall back to `parse_token_usage` which scrapes stderr for
    // agents that don't emit structured tokens (Codex, Vibe, Kiro). The
    // resolved-model-flag string ("claude-3-5-haiku-latest", "gpt-5-mini",
    // "devstral-small-latest"…) is captured and persisted alongside the
    // ranged-cache row so usage dashboards can attribute the call.
    let stderr_lines = process.captured_stderr_flushed().await;
    let (_cleaned, parsed_tokens) = runner::parse_token_usage(&disc.agent, &out, &stderr_lines);
    let tokens_used = if stream_json_tokens > 0 {
        stream_json_tokens
    } else if let Some(reported) = process.reported_token_usage() {
        reported
    } else {
        // The summary cache column is NOT NULL, so unmeasured is stored as 0.
        parsed_tokens.unwrap_or(0)
    };
    let model_name =
        runner::resolve_model_flag(&disc.agent, ModelTier::Economy, Some(&model_tiers))
            .map(|s| s.to_string());
    Ok((out, tokens_used, model_name))
}

/// `POST /api/discussions/{id}/summarize`
///
/// Re-uses the cached summary when the requested range matches what's
/// already stored, otherwise falls back to the on-demand path that the
/// orchestration code already implements. For now we keep the
/// implementation simple — full-range only — and queue the ranged
/// cache (with `(from, to)` keying) for a follow-up. The response
/// always includes the actual range that was summarised so the agent
/// knows what it got.
pub async fn disc_summarize(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SummarizeRequest>,
) -> Json<ApiResponse<SummarizeResponse>> {
    let did = id.clone();
    let disc = match state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => return Json(ApiResponse::err("Discussion not found")),
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };

    let did_bump = id.clone();
    let _ = state
        .db
        .with_conn(move |conn| crate::db::discussions::bump_introspection_count(conn, &did_bump))
        .await;

    let total_non_system = disc
        .messages
        .iter()
        .filter(|m| {
            !matches!(m.role, MessageRole::System)
                && (req.include_notes || matches!(m.channel, MessageChannel::Main))
        })
        .count() as u32;
    let from_idx = req.from.unwrap_or(0).min(total_non_system);
    let to_idx = req.to.unwrap_or(total_non_system).min(total_non_system);
    if from_idx >= to_idx {
        return Json(ApiResponse::err(format!(
            "Invalid range: from {} >= to {}",
            from_idx, to_idx
        )));
    }

    // Cache lookups, in order of preference:
    //   1. Exact ranged-cache hit on `(from, to)` — free.
    //   2. Prefix hit on the legacy `summary_cache` (full-from-zero) —
    //      free, applies when `from == 0` and `to` matches
    //      `summary_up_to_msg_idx`. Kept for backward compatibility
    //      with disc rows generated before migration 048.
    //   3. Miss → run the inline summariser, cache the result.
    if !req.force_refresh && !req.include_notes {
        let did_for_lookup = id.clone();
        if let Ok(Some((cached, t))) = state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::get_ranged_summary(conn, &did_for_lookup, from_idx, to_idx)
            })
            .await
        {
            return Json(ApiResponse::ok(SummarizeResponse {
                summary: cached,
                from_idx,
                to_idx,
                generated: false,
                tokens_used: t,
            }));
        }
        if from_idx == 0 && Some(to_idx) == disc.summary_up_to_msg_idx {
            if let Some(ref summary) = disc.summary_cache {
                return Json(ApiResponse::ok(SummarizeResponse {
                    summary: summary.clone(),
                    from_idx,
                    to_idx,
                    generated: false,
                    tokens_used: 0,
                }));
            }
        }
    }

    let tokens_config = state.config.read().await.tokens.clone();
    match generate_summary_on_demand(
        &state,
        &disc,
        from_idx,
        to_idx,
        &tokens_config,
        req.include_notes,
    )
    .await
    {
        Ok((s, t, model_name)) => {
            // Persist to the ranged cache so the next call with the same
            // (from, to) is free. Use the discussion id from the path
            // param. Best-effort: a write error doesn't fail the response
            // — the agent already has the summary text in hand.
            let summary_clone = s.clone();
            let model_name_clone = model_name.clone();
            let did = id.clone();
            if !req.include_notes {
                let _ = state
                    .db
                    .with_conn(move |conn| {
                        crate::db::discussions::upsert_ranged_summary(
                            conn,
                            &did,
                            from_idx,
                            to_idx,
                            &summary_clone,
                            t,
                            model_name_clone.as_deref(),
                        )
                    })
                    .await;
            }
            Json(ApiResponse::ok(SummarizeResponse {
                summary: s,
                from_idx,
                to_idx,
                generated: true,
                tokens_used: t,
            }))
        }
        Err(e) => Json(ApiResponse::err(format!(
            "Summary generation failed: {}",
            e
        ))),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    // Behavioural tests live in tests/api_tests.rs (integration) — the
    // routes need a full AppState + DB. Here we only unit-test the
    // pure idx-resolution logic of `disc_get_message`.

    /// Mirror of the negative-index resolution from `disc_get_message`.
    /// Kept in sync by hand since the real handler is async + db-backed.
    fn resolve_idx(idx_str: &str, total: usize) -> Result<usize, String> {
        let n = idx_str.parse::<i64>().map_err(|_| "parse".to_string())?;
        if n >= 0 {
            let i = n as usize;
            if i >= total {
                return Err("out".into());
            }
            Ok(i)
        } else {
            let from_end = (-n) as usize;
            if from_end > total {
                return Err("out".into());
            }
            Ok(total - from_end)
        }
    }

    #[test]
    fn positive_idx_in_range() {
        assert_eq!(resolve_idx("0", 5), Ok(0));
        assert_eq!(resolve_idx("4", 5), Ok(4));
    }

    #[test]
    fn positive_idx_out_of_range_errors() {
        assert!(resolve_idx("5", 5).is_err());
        assert!(resolve_idx("100", 5).is_err());
    }

    #[test]
    fn negative_one_returns_last() {
        assert_eq!(resolve_idx("-1", 5), Ok(4));
    }

    #[test]
    fn negative_two_returns_penultimate() {
        assert_eq!(resolve_idx("-2", 5), Ok(3));
    }

    #[test]
    fn negative_at_total_returns_first() {
        // `-N` where N == total resolves to index 0 (the first message).
        assert_eq!(resolve_idx("-5", 5), Ok(0));
    }

    #[test]
    fn negative_past_start_errors() {
        // `-6` on a 5-message thread is out of range — no wraparound.
        assert!(resolve_idx("-6", 5).is_err());
    }

    #[test]
    fn invalid_string_errors() {
        assert!(resolve_idx("abc", 5).is_err());
        assert!(resolve_idx("", 5).is_err());
    }

    #[test]
    fn poll_backoff_policy_contract() {
        use super::PollBackoffPolicy;
        // stab-1 (Romu) — the pacing sequence is a PRODUCT contract: fine
        // early (30s), capped at 8 min, reset on peer message. Agents and
        // bridges rely on this exact shape.
        let p = PollBackoffPolicy::default();
        assert_eq!(p.poll_backoff_seconds.first(), Some(&30));
        assert_eq!(
            p.poll_backoff_seconds,
            vec![30, 30, 60, 60, 120, 120, 240, 240, 480]
        );
        assert_eq!(p.max_delay_seconds, 480, "cap = last step of the sequence");
        assert_eq!(*p.poll_backoff_seconds.last().unwrap(), p.max_delay_seconds);
        assert!(p.reset_on_peer_message);
        // stab-3 — hot regime: sub-minute while a human is around, 30 min lease.
        assert_eq!(p.hot_poll_seconds, 40);
        assert_eq!(p.user_attention_lease_seconds, 1800);
    }

    #[test]
    fn pacing_regime_follows_the_user_attention_lease() {
        use super::{pacing_for, PollBackoffPolicy};
        let p = PollBackoffPolicy::default();
        let now = chrono::Utc::now();
        let ago = |m: i64| Some(now - chrono::Duration::minutes(m));

        // User spoke 5 min ago → hot, 40s, lease end exposed.
        let hot = pacing_for(ago(5), ago(5), now, &p);
        assert_eq!(hot.regime, super::PacingRegime::Hot);
        assert_eq!(hot.next_delay_seconds, 40);
        assert!(hot.attention_until.is_some());

        // User spoke 31 min ago, nothing since → cold at the CAP
        // (elapsed 1860s exceeds the whole ramp schedule of 1380s).
        let cold = pacing_for(ago(31), ago(31), now, &p);
        assert_eq!(cold.regime, super::PacingRegime::Cold);
        assert_eq!(cold.next_delay_seconds, 480);
        assert!(cold.attention_until.is_none());

        // No message ever → cold, cap.
        assert_eq!(
            pacing_for(None, None, now, &p).regime,
            super::PacingRegime::Cold
        );
        assert_eq!(pacing_for(None, None, now, &p).next_delay_seconds, 480);
    }

    #[test]
    fn cold_ramp_is_derived_statelessly_from_elapsed_silence() {
        // Codex review (stab-3 blocker) — the server decides the COLD delay
        // too: ramp position = where the elapsed silence falls in the
        // cumulative schedule (30,60,120,180,300,420,660,900,1380). Every
        // client gets the same deterministic answer, no per-session state.
        use super::{pacing_for, PollBackoffPolicy};
        let p = PollBackoffPolicy::default();
        let now = chrono::Utc::now();
        let cold_after = |secs: i64| {
            // Agent peer spoke `secs` ago; the user has been gone for hours.
            pacing_for(
                Some(now - chrono::Duration::hours(3)),
                Some(now - chrono::Duration::seconds(secs)),
                now,
                &p,
            )
            .next_delay_seconds
        };
        assert_eq!(cold_after(0), 30, "right after activity: shortest step");
        assert_eq!(cold_after(45), 30, "within the second 30s step");
        assert_eq!(cold_after(90), 60, "then 1m");
        assert_eq!(cold_after(250), 120, "then 2m");
        assert_eq!(cold_after(700), 240, "then 4m");
        assert_eq!(cold_after(1000), 480, "tail of the schedule");
        assert_eq!(cold_after(5000), 480, "long silence: the cap");
    }
}
