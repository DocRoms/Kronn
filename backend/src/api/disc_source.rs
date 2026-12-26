//! 0.8.4 (#294) — Cross-agent memory HTTP routes.
//!
//! HTTP endpoints that let an external CLI agent (Claude Code, Cursor,
//! Codex, …) push its conversation history into Kronn so the SAME
//! discussion thread can be picked up by a DIFFERENT agent later.
//! Wired through `disc-introspection-mcp.py` so each route is also a
//! standard MCP tool reachable from any compatible agent runtime.
//!
//! Endpoints:
//!
//! - `POST /api/disc/create` — create a fresh disc, optionally bound
//!   to a source session.
//! - `POST /api/disc/append` — append messages, idempotent on
//!   `(disc_id, source_msg_id)`.
//! - `POST /api/disc/link` — bind an existing disc to a source session.
//! - `POST /api/disc/transfer-session` — explicitly move one durable session.
//! - `POST /api/disc/unlink` — release the binding.
//! - `GET  /api/disc/find_by_session` — lookup by
//!   (source_agent, source_session_id).
//! - `GET  /api/disc/search` — LIKE search across titles + content.
//! - `GET  /api/disc/load_other` — load N messages from a disc other
//!   than the current one.
//!
//! Each route returns the standard `ApiResponse<T>` envelope so the
//! MCP bridge can unwrap success/error uniformly.

use axum::{
    extract::{Query, State},
    Json,
};
use chrono::Utc;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::models::*;
use crate::AppState;

use super::discussions::messaging::canonical_targets;
use super::discussions::routing::{route_human_turn, route_joined_peer_turn, DispatchRoute};

/// Body of `POST /api/disc/create`. The triple `(source_agent,
/// source_session_id, project_id)` is enough to disambiguate: if a
/// disc already exists for the (agent, session) pair, we return its
/// id instead of creating a duplicate.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscCreateRequest {
    pub title: String,
    /// An agent type, or a `target` of `model_list`.
    #[ts(type = "string")]
    pub agent: AskedAgent,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    /// When set, the new disc is immediately bound to this
    /// (source_agent, source_session_id) pair.
    #[serde(default)]
    pub source_agent: Option<String>,
    #[serde(default)]
    pub source_session_id: Option<String>,
    /// Disable Kronn's native discussion runner. Multi-agent rooms created
    /// through `disc_create_room` set this so only explicitly joined peers
    /// answer live MCP appends.
    #[serde(default)]
    pub no_agent: bool,
    /// Exact model of the agent, checked against its catalogue. Absent keeps
    /// the tier's.
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum AskedAgent {
    Type(AgentType),
    Target(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscCreateResponse {
    pub disc_id: String,
    /// `true` when a fresh row was inserted; `false` when an existing
    /// disc was returned because (source_agent, source_session_id)
    /// already mapped.
    pub created: bool,
}

/// `POST /api/disc/create`
pub async fn disc_create(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<DiscCreateRequest>,
) -> Json<ApiResponse<DiscCreateResponse>> {
    // A room an agent opens is held to that agent's level.
    let opener = bridge.map(|axum::Extension(caller)| caller.trust_origin());
    // Idempotency: if a binding for this (agent, session) is already
    // open, return its disc rather than creating a duplicate. This is
    // what makes `disc_create` safe to call on every CLI session
    // bootstrap.
    let source = match (
        req.source_agent.as_deref(),
        req.source_session_id.as_deref(),
    ) {
        (Some(agent), Some(session)) => {
            crate::db::discussion_sessions::named_session(agent, session)
        }
        _ => None,
    };
    if let Some((src_agent, src_sess)) = source.clone() {
        let held = opener.clone();
        let lookup = state
            .db
            .with_conn(move |conn| {
                let found = crate::db::disc_source::find_disc_by_source_session(
                    conn, &src_agent, &src_sess,
                )?;
                // The room handed back is held to this caller's level too: a
                // lender only ever lowers it.
                if let (Some(disc_id), Some(opener)) = (&found, &held) {
                    crate::db::trust::record_opener(
                        conn,
                        crate::db::trust::Opened::Room(disc_id),
                        opener,
                    )?;
                }
                Ok(found)
            })
            .await;
        match lookup {
            Ok(Some(disc_id)) => {
                return Json(ApiResponse::ok(DiscCreateResponse {
                    disc_id,
                    created: false,
                }))
            }
            Ok(None) => {}
            Err(e) if opener.is_some() => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionReadFailed,
                    format!("DB error: {e}"),
                ));
            }
            Err(_) => {}
        }
    }

    let asked = match req.agent {
        AskedAgent::Type(agent) => Ok((agent, None)),
        AskedAgent::Target(target) => super::agent_run::resolve_target(&state, &target).await,
    };
    let (agent, connection_id) = match asked {
        Ok(asked) => asked,
        Err(refusal) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, refusal)),
    };
    let model = match req.model.as_deref() {
        None => None,
        Some(model) => {
            match super::agent_run::offered_model(&state, &agent, connection_id.as_deref(), model)
                .await
            {
                Ok(model) => Some(model),
                Err(refusal) => {
                    return Json(ApiResponse::err_coded(ApiErrorCode::Validation, refusal))
                }
            }
        }
    };

    let no_agent = req.no_agent;
    let disc = super::agent_run::new_discussion(
        req.title,
        agent,
        connection_id,
        model,
        req.language.unwrap_or_else(|| "en".to_string()),
        req.project_id,
    );
    let disc_id = disc.id.clone();

    let disc_for_insert = disc.clone();
    let inserted = state
        .db
        .with_conn(move |conn| {
            // The room and its opener commit together: never a room an agent
            // opened without the level it is held to.
            let tx = conn.unchecked_transaction()?;
            crate::db::discussions::insert_discussion(&tx, &disc_for_insert)?;
            if no_agent {
                crate::db::discussions::set_disc_no_agent_within_tx(
                    &tx,
                    &disc_for_insert.id,
                    true,
                )?;
            }
            if let Some(opener) = &opener {
                crate::db::trust::record_opener(
                    &tx,
                    crate::db::trust::Opened::Room(&disc_for_insert.id),
                    opener,
                )?;
            }
            tx.commit()?;
            Ok::<_, anyhow::Error>(())
        })
        .await;
    if let Err(e) = inserted {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionCreation,
            format!("DB error inserting disc: {}", e),
        ));
    }

    // Bind to source if requested. Failure to bind is fatal because
    // the caller is going to rely on `find_by_session` to find this
    // disc next time — silent skip would leave them orphaned.
    if let Some((src_agent, src_sess)) = source {
        let disc_for_bind = disc_id.clone();
        let bind_result = state
            .db
            .with_conn(move |conn| {
                crate::db::disc_source::bind_to_source(conn, &disc_for_bind, &src_agent, &src_sess)
            })
            .await;
        if let Err(e) = bind_result {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::SourceBind,
                format!("DB error binding source: {}", e),
            ));
        }
    }

    Json(ApiResponse::ok(DiscCreateResponse {
        disc_id,
        created: true,
    }))
}

/// One message in a `disc_append` payload. `source_msg_id` is REQUIRED
/// because it's how the dedup pass works — without it we'd duplicate
/// every message on every reconnect.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscAppendMessage {
    pub source_msg_id: String,
    pub role: MessageRole,
    #[serde(default)]
    pub channel: MessageChannel,
    pub content: String,
    #[serde(default)]
    pub agent_type: Option<AgentType>,
    /// Authoritative responder identities for this live peer turn. This is the
    /// same typed model as human messages, so `@codex` (native) and one exact
    /// joined Codex CLI session are never conflated.
    #[serde(default)]
    pub targets: Vec<MessageTarget>,
    /// Explicit one-shot responder requested by a structured `@agent`
    /// mention. Compatibility projection for older bridges; new callers use
    /// `targets`.
    #[serde(default)]
    pub target_agent: Option<AgentType>,
    /// Durable id of an existing message in this same discussion. Message ids
    /// are opaque (federated peers may use non-UUID ids).
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    /// KT-2571 — `false`: the addressees read it and owe no answer. Absent
    /// keeps the turn owed, as before. Its routing does not change.
    #[serde(default)]
    pub expects_reply: Option<bool>,
    /// Additional peer turns this reply acknowledges for its author alone.
    #[serde(default)]
    #[ts(optional)]
    pub ack: Option<Vec<String>>,
}

/// A bridge-held secret, carried without ever being printed.
///
/// KT-619 — `DiscAppendRequest` derives `Debug`, and a tracing line or a test
/// failure that dumps the request would put the credential in a log. The
/// redacting `Debug` makes that impossible rather than unlikely; there is no
/// `Serialize`, so it cannot travel back out either.
#[derive(Clone, Deserialize, TS)]
#[ts(export)]
pub struct SessionCredential(String);

impl std::fmt::Debug for SessionCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionCredential(<redacted>)")
    }
}

impl SessionCredential {
    /// Deliberately crate-visible and named: every read is greppable.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscAppendRequest {
    pub disc_id: String,
    pub messages: Vec<DiscAppendMessage>,
    /// Calling bridge session. New bridges always send this so heartbeat and
    /// activity cleanup cannot affect a sibling of the same agent type.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Highest message position the calling bridge has actually consumed.
    /// Used only to report whether peer traffic arrived while it was working;
    /// it never advances the durable read cursor.
    #[serde(default)]
    pub since_sort_order: Option<i64>,
    /// KT-619 — the resume credential the bridge already holds, injected by the
    /// transport rather than offered as a tool parameter.
    ///
    /// Keeping it out of the MCP schema **reduces the surface a model reaches
    /// for**; it proves nothing on its own, because any direct HTTP caller can
    /// still set this field. What makes it an identity is the server-side hash
    /// comparison, not its absence from a catalogue.
    ///
    /// `session_id` above stays what it always was: a declared hint for
    /// provenance and heartbeats, never an authority.
    #[serde(default)]
    pub session_credential: Option<SessionCredential>,
    /// KT-619 — the publication grant the caller holds, read by the bridge from
    /// its own private file and injected here. Attached to no session, so no
    /// amount of inviting, joining or transferring produces one.
    #[serde(default)]
    pub publication_grant: Option<SessionCredential>,
    /// KT-619 — the single-use proof issued for THIS card, in this room, over
    /// this body. An id rather than a secret, so it is the one publication
    /// field that is not sensitive; it is still useless without the grant.
    #[serde(default)]
    pub publication_proof: Option<String>,
    /// KT-1151 — the room agent context Kronn injected into a native runner's
    /// bridge (`KRONN_ROOM_AGENT_CONTEXT`), never offered as a tool parameter.
    /// Verified against the running dispatch job before it means anything.
    #[serde(default)]
    #[ts(skip)]
    pub room_agent: Option<RoomAgentAppendContext>,
}

/// A native runner's own turn, as its bridge names it.
#[derive(Debug, Clone, Deserialize)]
pub struct RoomAgentAppendContext {
    pub discussion_id: String,
    pub agent_type: String,
    pub dispatch_job_id: String,
    pub source_message_id: String,
}

/// The verified running turn a native runner's append belongs to.
struct NativeRunnerTurn {
    job_id: String,
    trigger_message_id: String,
    root_turn_agents: Vec<AgentType>,
}

mod append_lint;
pub use append_lint::AppendLintSummary;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscAppendResponse {
    pub appended: u32,
    /// Number of distinct additional turns acknowledged by this reply.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub acknowledged: Option<u32>,
    pub skipped_as_duplicates: u32,
    /// When true, the disc has been edited inside Kronn since the
    /// last import — the caller should warn the user before pushing
    /// MORE messages (they might be applying stale state on top).
    pub diverged: bool,
    /// Present only for a live single Agent append whose lint had a signal.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lint: Option<AppendLintSummary>,
    /// KT-619 — what a `kronn-important` fence produced, present only when the
    /// append carried one. A refusal is reported rather than dropped: a worker
    /// that cannot publish must learn it did not, instead of assuming it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub important: Option<crate::db::discussion_important::ImportantIngest>,
    /// KT-1401 — `kronn-question` fences of the appended message that no card
    /// could be recorded from, each with its reason: the author reposts them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::core::anti_halluc::InvalidCard>>", optional)]
    pub invalid_cards: Vec<crate::core::anti_halluc::InvalidCard>,
    /// `sort_order` of the LAST appended message (stab-1). This is a write
    /// receipt, not a read cursor: another message may have landed between
    /// the caller's last read and this append. `None` when nothing was appended.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_sort_order: Option<i64>,
    /// Durable id of the last message addressed by this append, including an
    /// idempotent duplicate retry. Follow-up operations such as MCP attachment
    /// uploads must target the message id, never guess from its sort order.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_message_id: Option<String>,
    /// Number of main-channel messages written by somebody other than this
    /// exact CLI session since its consumed read cursor. Content stays on the
    /// explicit wait/read path.
    pub peer_messages_since_cursor: u32,
    /// Role of the newest peer message in that window, when one exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub latest_peer_role: Option<String>,
    /// The message named nobody and no other session is here to read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub started_nobody: Option<StartedNobody>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StartedNobody {
    pub hint: String,
    /// The `targets` to send for the one agent that could answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub targets: Option<Vec<MessageTarget>>,
}

/// Why nobody answers a live message without a recipient.
fn started_nobody(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    session_id: &str,
    agent: &AgentType,
) -> anyhow::Result<Option<StartedNobody>> {
    let read_by_others: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussion_sessions
          WHERE disc_id = ?1 AND status = 'active' AND session_id IS NOT ?2)",
        rusqlite::params![discussion_id, session_id],
        |row| row.get(0),
    )?;
    if read_by_others {
        return Ok(None);
    }
    let targets = (!crate::db::discussions::disc_is_no_agent(conn, discussion_id)?)
        .then(|| vec![MessageTarget::discussion_agent(agent.clone())]);
    let next = match targets {
        Some(_) => "Send it again with these `targets` to start the agent of this discussion.",
        None => "This discussion has no agent of its own and no other session is in it.",
    };
    Ok(Some(StartedNobody {
        hint: format!("Message posted. It names nobody, so no agent was started. {next}"),
        targets,
    }))
}

fn is_live_peer_turn(single_agent_append: bool, session_id: Option<&str>, appended: u32) -> bool {
    single_agent_append && session_id.is_some() && appended == 1
}

/// `POST /api/disc/append`
pub async fn disc_append(
    State(state): State<AppState>,
    Json(req): Json<DiscAppendRequest>,
) -> Json<ApiResponse<DiscAppendResponse>> {
    let did = req.disc_id.clone();
    let exists = state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await;
    let disc = match exists {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    // Validate every reply before inserting anything so a malformed bulk call
    // cannot partially append. The relation always targets an already durable
    // local message; bulk transcript remapping belongs to portable import.
    let reply_targets = req
        .messages
        .iter()
        .filter_map(|message| message.reply_to_message_id.clone())
        .collect::<Vec<_>>();
    if !reply_targets.is_empty() {
        let did = req.disc_id.clone();
        let missing = state
            .db
            .with_conn(move |conn| {
                let mut statement = conn.prepare(
                    "SELECT EXISTS(
                         SELECT 1 FROM messages
                         WHERE id = ?1 AND discussion_id = ?2
                     )",
                )?;
                for target in reply_targets {
                    let exists = statement
                        .query_row(rusqlite::params![target, did], |row| row.get::<_, bool>(0))?;
                    if !exists {
                        return Ok(Some(target));
                    }
                }
                Ok(None)
            })
            .await;
        match missing {
            Ok(Some(target)) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionReply,
                    format!("Reply target `{target}` not found in this discussion"),
                ));
            }
            Ok(None) => {}
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SourceReply,
                    format!("DB error: {error}"),
                ))
            }
        }
    }

    // 0.8.4 (#294) — `diverged_at` lives on the table but NOT on the
    // `Discussion` struct (see migration 054 + the model comment).
    // Read the column directly so we can warn the caller their import
    // is landing on a user-edited disc.
    let did_div = req.disc_id.clone();
    let diverged = state
        .db
        .with_conn(move |conn| crate::db::disc_source::get_diverged_at(conn, &did_div))
        .await
        .ok()
        .flatten()
        .is_some();
    // Lint-on-append (contract 2026-07-13): ONLY a live single Agent append
    // is linted — bulk imports, User/System messages and project-less discs
    // are exempt — and the insert is NEVER blocked. The full report rides the
    // stored message (UI badge); the summary rides the response (tool result)
    // so the posting agent can self-correct.
    let single_agent_append =
        req.messages.len() == 1 && matches!(req.messages[0].role, MessageRole::Agent);
    let live_agent_append =
        single_agent_append && matches!(req.messages[0].channel, MessageChannel::Main);
    // KT-116 — live peer turns now carry the same durable identities as human
    // turns. The compatibility `target_agent` field is projected to one native
    // target only when an older bridge did not send `targets`.
    let routing_candidate = live_agent_append && req.session_id.is_some();
    let mut requested_targets = if routing_candidate && !req.messages[0].targets.is_empty() {
        match canonical_targets(&state, &req.disc_id, req.messages[0].targets.clone(), false).await
        {
            Ok(targets) => targets,
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionTargets,
                    error,
                ))
            }
        }
    } else {
        Vec::new()
    };
    let legacy_requested_target = if routing_candidate && requested_targets.is_empty() {
        req.messages[0]
            .target_agent
            .clone()
            .filter(|target| req.messages[0].agent_type.as_ref() != Some(target))
    } else {
        None
    };
    // KT-127 — bind this live MCP append to the exact durable CLI session that
    // authored it. Provider identity alone cannot distinguish two Codex CLIs
    // joined to the same room. A missing/mismatched session fails closed: bulk
    // imports and unverifiable callers never acquire local CLI provenance.
    let author_cli_session_id = if single_agent_append && req.session_id.is_some() {
        match (req.messages[0].agent_type.as_ref(), req.session_id.as_ref()) {
            (Some(agent_type), Some(session_id)) => {
                let did = req.disc_id.clone();
                let agent = format!("{agent_type:?}");
                let session = session_id.clone();
                match state
                    .db
                    .with_read_conn(move |conn| {
                        Ok(crate::db::discussion_sessions::find_active_session(
                            conn, &agent, &session,
                        )?
                        .filter(|row| row.disc_id == did)
                        .map(|row| row.id))
                    })
                    .await
                {
                    Ok(session) => session,
                    Err(error) => {
                        return Json(ApiResponse::err_coded(
                            ApiErrorCode::SourceAuthor,
                            format!("DB error resolving CLI author: {error}"),
                        ))
                    }
                }
            }
            _ => None,
        }
    } else {
        None
    };
    if req.messages.iter().any(|message| message.ack.is_some())
        && !(live_agent_append
            && author_cli_session_id.is_some()
            && req.messages[0].reply_to_message_id.is_some()
            && req.messages[0].ack.as_ref().is_some_and(|ids| {
                !ids.is_empty() && ids.len() <= crate::api::disc_turns::MAX_SETTLED_PER_CALL
            }))
    {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Validation,
            "ack needs one joined CLI reply on the main channel and 1 to 200 peer turn ids",
        ));
    }
    // KT-1151 — a native runner posting through MCP during its own run is still
    // inside that turn. Only a context matching the RUNNING job, its trigger
    // and its agent counts; a joined CLI session never holds one.
    let native_turn = match (
        req.room_agent.as_ref(),
        req.messages.first().and_then(|m| m.agent_type.clone()),
    ) {
        (Some(context), Some(agent))
            if live_agent_append
                && author_cli_session_id.is_none()
                && context.discussion_id == req.disc_id =>
        {
            let did = req.disc_id.clone();
            let context = context.clone();
            state
                .db
                .with_read_conn(move |conn| {
                    let declared =
                        crate::db::orchestration::agent_type_from_db(context.agent_type.trim())
                            .ok();
                    if declared.as_ref() != Some(&agent) {
                        return Ok(None);
                    }
                    let Some(job) = crate::db::agent_dispatch::running_room_agent_job(
                        conn,
                        &did,
                        &context.dispatch_job_id,
                        &context.source_message_id,
                        &agent,
                    )?
                    else {
                        return Ok(None);
                    };
                    let root_turn_agents =
                        crate::db::discussions::native_agents_scheduled_for_root_turn(
                            conn,
                            &did,
                            Some(&job.trigger_message_id),
                        )?;
                    Ok(Some(NativeRunnerTurn {
                        job_id: job.id,
                        trigger_message_id: job.trigger_message_id,
                        root_turn_agents,
                    }))
                })
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!("disc_append: native runner turn lookup failed: {error}");
                    None
                })
        }
        _ => None,
    };
    // An explicit typed target or legacy one-shot target always wins. With no
    // explicit responder, replying to a CLI-authored message targets that
    // exact session — never the provider's native agent or a sibling CLI.
    // A native runner's post with no explicit reply_to answers its job trigger
    // (KT-1171), so that trigger's CLI author is the default target (KT-1201).
    if routing_candidate && requested_targets.is_empty() && legacy_requested_target.is_none() {
        if let Some(reply_to_message_id) =
            req.messages[0].reply_to_message_id.clone().or_else(|| {
                native_turn
                    .as_ref()
                    .map(|turn| turn.trigger_message_id.clone())
            })
        {
            let did = req.disc_id.clone();
            requested_targets = match state
                .db
                .with_read_conn(move |conn| {
                    Ok(crate::db::discussions::message_cli_author_target(
                        conn,
                        &did,
                        &reply_to_message_id,
                    )?
                    .into_iter()
                    .collect())
                })
                .await
            {
                Ok(targets) => targets,
                Err(error) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::SourceReply,
                        format!("DB error resolving reply target: {error}"),
                    ))
                }
            };
        }
    }
    if routing_candidate {
        let content = req.messages[0].content.clone();
        let connection_targets = match state
            .db
            .with_read_conn(move |conn| {
                let connections = crate::db::external_api_connections::list(conn)?;
                Ok(
                    crate::db::external_api_connections::resolve_connection_mentions(
                        &content,
                        &connections,
                    ),
                )
            })
            .await
        {
            Ok(targets) => targets,
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SourceMentions,
                    format!("DB error resolving connection mentions: {error}"),
                ))
            }
        };
        crate::db::external_api_connections::merge_connection_mention_targets(
            &mut requested_targets,
            connection_targets,
        );
    }
    // KT-330 — resolve joined-CLI room-alias mentions (`@claude-cli`) in the body
    // into Cli wake targets, server-side, via the SAME shared resolver as the
    // native path. New bridges resolve mentions client-side, but an older or
    // plain-text bridge sends none; this fallback means a prose mention of a
    // joined peer wakes it regardless of the client. Additive: explicit targets
    // win, the author never self-targets, joined-only, deduplicated by session.
    if routing_candidate {
        let did = req.disc_id.clone();
        let content = req.messages[0].content.clone();
        let author = author_cli_session_id;
        match state
            .db
            .with_read_conn(move |conn| {
                let views = crate::db::discussion_sessions::list_participant_views(conn, &did)?;
                let joined: Vec<crate::db::discussion_sessions::JoinedCliSession> = views
                    .iter()
                    .map(|v| crate::db::discussion_sessions::JoinedCliSession {
                        agent_type: v.agent_type.clone(),
                        ordinal: v.cli_ordinal,
                        session_pk: v.id,
                    })
                    .collect();
                crate::db::discussion_sessions::resolve_cli_session_mentions(&content, &joined)
                    .into_iter()
                    .filter(|pk| Some(*pk) != author)
                    .map(|pk| {
                        let view = views
                            .iter()
                            .find(|view| view.id == pk)
                            .ok_or_else(|| anyhow::anyhow!("resolved CLI session is missing"))?;
                        Ok(crate::db::discussions::session_cli_target(
                            &view.agent_type,
                            pk,
                        ))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()
                    .map(|targets| {
                        targets
                            .into_iter()
                            .flatten()
                            .collect::<Vec<MessageTarget>>()
                    })
            })
            .await
        {
            Ok(mention_targets) => {
                for target in mention_targets {
                    if !requested_targets
                        .iter()
                        .any(|existing| existing.cli_session_id == target.cli_session_id)
                    {
                        requested_targets.push(target);
                    }
                }
            }
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SourceMentions,
                    format!("DB error resolving CLI mentions: {error}"),
                ))
            }
        }
    }
    // Agents already scheduled on the root turn answer it on their own: the
    // native runner mentioning them must not start them a second time. Same
    // rule as the handoff path.
    if let Some(turn) = native_turn.as_ref() {
        requested_targets.retain(|target| {
            !matches!(
                target.kind,
                MessageTargetKind::Agent | MessageTargetKind::DiscussionAgent
            ) || !turn.root_turn_agents.contains(&target.agent_type)
        });
    }
    // KT-1201 — a native runner's short alias (`@claude`) names the joined CLI
    // of that provider it is answering, or the only one: never a punctual spawn
    // impersonating that session. Joined CLIs and humans keep KT-211 literal.
    if let Some(turn) = native_turn.as_ref() {
        if requested_targets
            .iter()
            .any(|target| target.kind == MessageTargetKind::Agent && target.connection_id.is_none())
        {
            let did = req.disc_id.clone();
            let parent = req.messages[0]
                .reply_to_message_id
                .clone()
                .unwrap_or_else(|| turn.trigger_message_id.clone());
            let room_agent = disc.agent.clone();
            let targets = std::mem::take(&mut requested_targets);
            requested_targets = match state
                .db
                .with_read_conn(move |conn| {
                    let author =
                        crate::db::discussions::message_cli_author_target(conn, &did, &parent)?;
                    let joined = crate::db::discussions::joined_cli_targets(conn, &did)?;
                    let mut resolved: Vec<MessageTarget> = Vec::with_capacity(targets.len());
                    for target in targets {
                        let target = if target.kind == MessageTargetKind::Agent
                            && target.connection_id.is_none()
                        {
                            crate::db::discussions::agent_alias_cli_target(
                                &target.agent_type,
                                author.as_ref(),
                                &joined,
                                &room_agent,
                            )
                            .unwrap_or(target)
                        } else {
                            target
                        };
                        if !resolved.contains(&target) {
                            resolved.push(target);
                        }
                    }
                    Ok(resolved)
                })
                .await
            {
                Ok(targets) => targets,
                Err(error) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::SourceMentions,
                        format!("DB error resolving agent aliases: {error}"),
                    ))
                }
            };
        }
    }
    let legacy_requested_target = match native_turn.as_ref() {
        Some(turn) => {
            legacy_requested_target.filter(|target| !turn.root_turn_agents.contains(target))
        }
        None => legacy_requested_target,
    };
    // A report without a recipient is complete. A human message can still
    // use the room default. Only a legacy one-shot target needs a presence
    // lookup: typed targets already distinguish native and joined identities.
    let mut dispatch_routes = Vec::new();
    if routing_candidate && (!requested_targets.is_empty() || legacy_requested_target.is_some()) {
        let did = req.disc_id.clone();
        let legacy = legacy_requested_target
            .as_ref()
            .map(|target| format!("{target:?}"));
        let (no_agent, target_live) = state
            .db
            .with_read_conn(move |conn| {
                let no_agent = crate::db::discussions::disc_is_no_agent(conn, &did)?;
                let target_live = match legacy {
                    Some(target) => {
                        crate::db::discussion_sessions::count_eligible_responders_for_agent(
                            conn, &did, &target,
                        )? > 0
                    }
                    None => false,
                };
                Ok((no_agent, target_live))
            })
            .await
            .unwrap_or((true, true));
        if requested_targets.is_empty() {
            dispatch_routes.push((
                route_joined_peer_turn(no_agent, legacy_requested_target.as_ref(), target_live),
                None,
            ));
        } else {
            dispatch_routes.extend(requested_targets.iter().map(|target| {
                (
                    route_human_turn(no_agent, Some(target)),
                    target.connection_id.clone(),
                )
            }));
        }
    }
    // KT-2515 — a punctual target keeps its connection, so two connection
    // agents of one turn each get a dispatch, as on a human turn (KT-2512).
    let mut dispatch_agents = Vec::<(Option<AgentType>, Option<String>)>::new();
    for (route, connection) in &dispatch_routes {
        let agent = match route {
            DispatchRoute::NativePrincipal => Some((None, None)),
            DispatchRoute::TargetedNative(agent) => Some((Some(agent.clone()), connection.clone())),
            DispatchRoute::NoNativeResponder | DispatchRoute::JoinedPeers => None,
        };
        if let Some(agent) = agent {
            if !dispatch_agents.contains(&agent) {
                dispatch_agents.push(agent);
            }
        }
    }
    let mut live_lint_report: Option<crate::core::anti_halluc::LintReport> = None;
    let mut lint_summary: Option<AppendLintSummary> = None;
    if live_agent_append && crate::core::anti_halluc::current_mode().is_active() {
        if let Some(pid) = disc.project_id.clone() {
            let roots = state
                .db
                .with_conn(move |conn| {
                    let p = crate::db::projects::get_project(conn, &pid)?;
                    Ok(p.map(|p| {
                        let linked = p
                            .linked_repos
                            .iter()
                            .map(|lr| lr.location.clone())
                            .filter(|loc| {
                                !loc.starts_with("http://") && !loc.starts_with("https://")
                            })
                            .collect::<Vec<_>>();
                        (p.path, linked)
                    }))
                })
                .await
                .ok()
                .flatten();
            if let Some((project_path, linked)) = roots.filter(|(p, _)| !p.is_empty()) {
                live_lint_report = crate::core::anti_halluc::finalize_lint_report(
                    &req.messages[0].content,
                    None,
                    &project_path,
                    &linked,
                );
                lint_summary = live_lint_report
                    .as_ref()
                    .and_then(|report| append_lint::summarize(&req.messages[0].content, report));
            }
        }
    }

    let mut acknowledged = None;
    let mut appended = 0u32;
    let mut skipped = 0u32;
    let mut last_sort_order: Option<i64> = None;
    let mut last_message_id: Option<String> = None;
    // KT-619 — reported back so a refused publisher learns it was refused. A
    // silently dropped fence would leave a worker believing it had published.
    let mut important_ingest: Option<crate::db::discussion_important::ImportantIngest> = None;
    let mut invalid_cards: Vec<crate::core::anti_halluc::InvalidCard> = Vec::new();
    // Freshly-inserted messages, federated to peers after the loop IF this is a
    // single-message (live-turn) append on a shared disc — see the F3 gate below.
    let mut inserted_msgs: Vec<DiscussionMessage> = Vec::new();

    let did_for_loop = req.disc_id.clone();
    for incoming in req.messages.iter() {
        let did_check = did_for_loop.clone();
        let src_id_check = incoming.source_msg_id.clone();
        let existing_message_id = state
            .db
            .with_conn(move |conn| {
                crate::db::disc_source::message_id_for_source_id(conn, &did_check, &src_id_check)
            })
            .await
            .unwrap_or(None);
        if let Some(message_id) = existing_message_id {
            skipped += 1;
            last_message_id = Some(message_id);
            continue;
        }

        let msg = DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            // Only a live single Agent append carries a report (loop runs once).
            lint_report: live_lint_report.take(),
            id: Uuid::new_v4().to_string(),
            role: incoming.role.clone(),
            channel: incoming.channel,
            content: incoming.content.clone(),
            agent_type: incoming.agent_type.clone(),
            timestamp: Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: Some(incoming.source_msg_id.clone()),
            // 0.8.5 — imported messages don't carry an authoritative
            // wall-clock duration (the source CLI may not have tracked
            // it). Always NULL on import; metrics aggregator excludes
            // NULLs from the AVG so this doesn't skew per-version data.
            duration_ms: None,
            // Compatibility projection for readers that predate
            // `message_targets`. The authoritative identity (including an
            // exact CLI session) is persisted below.
            target_agent: requested_targets
                .first()
                .map(|target| target.agent_type.clone())
                .or_else(|| legacy_requested_target.clone()),
            reply_to_message_id: incoming.reply_to_message_id.clone().or_else(|| {
                native_turn
                    .as_ref()
                    .map(|turn| turn.trigger_message_id.clone())
            }),
        };
        let stamp_job_id = native_turn.as_ref().map(|turn| turn.job_id.clone());
        let no_reply = incoming.expects_reply == Some(false);
        let mut ack = incoming.ack.clone().unwrap_or_default();
        ack.retain(|id| Some(id) != incoming.reply_to_message_id.as_ref());
        let did_insert = did_for_loop.clone();
        let msg_clone = msg.clone();
        let typed_targets = requested_targets.clone();
        // The typed credential travels into the closure, NOT a `String` pulled
        // out of it: `expose()` would leave the redacting `Debug` behind and
        // leave a bare secret in scope, protected by nothing but care.
        let important_credential = req.session_credential.clone();
        let important_grant = req.publication_grant.clone();
        let important_proof = req.publication_proof.clone();
        let dispatch_jobs = dispatch_agents
            .iter()
            .cloned()
            .map(|(agent, connection)| (Uuid::new_v4().to_string(), agent, connection))
            .collect::<Vec<_>>();
        let insert_result = state
            .db
            .with_conn(move |conn| {
                let dispatches = dispatch_jobs
                    .iter()
                    .map(
                        |(job_id, agent, connection)| crate::db::discussions::UserDispatchSpec {
                            job_id,
                            agent_override: agent.as_ref(),
                            dedupe_key: None,
                            connection_id: connection.as_deref(),
                        },
                    )
                    .collect::<Vec<_>>();
                // KT-619 — ONE transaction for the whole turn: message, CLI
                // author, targets, dispatches and any important card commit
                // together or roll back together.
                //
                // The earlier version wrapped a SAVEPOINT around
                // `insert_cli_message_with_targets_and_dispatches`, which opens
                // its own transaction — so a genuinely joined CLI got
                // "cannot start a transaction within a transaction" on every
                // append. The authorisation fixtures never took that path, which
                // is why the suite stayed green while the real path was broken.
                let tx = conn.unchecked_transaction()?;
                let closed = if let Some(author) = author_cli_session_id.filter(|_| !ack.is_empty())
                {
                    let result =
                        crate::api::disc_turns::settle_within_tx(&tx, &did_insert, author, &ack)?;
                    if let Some(refused) = result.refused.first() {
                        return Ok(Err(format!(
                            "ack refused for {}: {}",
                            refused.message_id, refused.reason
                        )));
                    }
                    Some(result.settled + result.already_settled)
                } else {
                    None
                };
                let (sort_order, _jobs) =
                    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
                        &tx,
                        &did_insert,
                        &msg_clone,
                        &typed_targets,
                        &dispatches,
                        author_cli_session_id,
                    )?;
                if no_reply {
                    tx.execute(
                        "INSERT INTO message_no_reply (message_id) VALUES (?1)",
                        rusqlite::params![msg_clone.id],
                    )?;
                }
                if let Some(job_id) = stamp_job_id.as_deref() {
                    tx.execute(
                        "UPDATE messages SET agent_dispatch_job_id = ?2 WHERE id = ?1",
                        rusqlite::params![msg_clone.id, job_id],
                    )?;
                }

                let ingest = if msg_clone.content.contains("kronn-important") {
                    let label = if matches!(msg_clone.role, crate::models::MessageRole::User) {
                        msg_clone
                            .author_pseudo
                            .clone()
                            .unwrap_or_else(|| "Human".to_string())
                    } else {
                        msg_clone
                            .agent_type
                            .as_ref()
                            .map(|agent| format!("{agent:?}"))
                            .unwrap_or_else(|| "Orchestrator".to_string())
                    };
                    // Authority comes from the GRANT the caller holds. The
                    // session credential is passed only so an active worker is
                    // refused even when its grant is perfectly valid.
                    let publisher = crate::db::discussion_important::publisher_for_grant(
                        &tx,
                        important_grant.as_ref().map(SessionCredential::expose),
                        important_proof.as_deref(),
                        &did_insert,
                        &msg_clone.content,
                        important_credential.as_ref().map(SessionCredential::expose),
                        &label,
                        msg_clone.timestamp,
                    )?;
                    crate::db::discussion_important::ingest_message_important(
                        &tx,
                        &did_insert,
                        &msg_clone.id,
                        &msg_clone.content,
                        &publisher,
                        &msg_clone.timestamp.to_rfc3339(),
                    )?
                } else {
                    Default::default()
                };

                // KT-1401 — what the question ingest refused rides the stored
                // lint report; hand it back so the author can repost.
                let invalid_cards = tx
                    .query_row(
                        "SELECT lint_report FROM messages WHERE id = ?1",
                        rusqlite::params![msg_clone.id],
                        |row| row.get::<_, Option<String>>(0),
                    )?
                    .and_then(|json| {
                        serde_json::from_str::<crate::core::anti_halluc::LintReport>(&json).ok()
                    })
                    .map(|report| report.invalid_cards)
                    .unwrap_or_default();

                tx.commit()?;
                Ok(Ok((sort_order, ingest, invalid_cards, closed)))
            })
            .await;
        match insert_result {
            Ok(Err(reason)) => {
                return Json(ApiResponse::err_coded(
                    crate::models::ApiErrorCode::Validation,
                    reason,
                ))
            }
            Ok(Ok((sort_order, ingest, invalid, closed))) => {
                acknowledged = closed;
                invalid_cards.extend(invalid);
                last_sort_order = Some(sort_order);
                if !ingest.is_empty() {
                    important_ingest = Some(ingest);
                }
            }
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionSend,
                    format!("DB error appending message: {}", e),
                ))
            }
        }
        last_message_id = Some(msg.id.clone());
        inserted_msgs.push(msg);
        appended += 1;
    }

    // KT-2588 — a card its author took back held a review: propose it now.
    if inserted_msgs
        .iter()
        .any(|m| crate::db::discussion_questions::may_take_back(&m.content))
    {
        crate::api::orchestration::release_held_reviews_in_room(&state, &req.disc_id).await;
    }

    // Federate to peers via the shared helper (carries role + agent_type so an
    // agent reply lands as Agent, not User). F3: ONLY for a single-message
    // append — the live agent-turn case. Bulk transcript imports
    // (messages.len() > 1) are historical catch-up, not live chat: replaying N
    // frames would re-announce old turns AND can overflow the broadcast bus,
    // silently truncating the peer's copy.
    if req.messages.len() == 1 {
        if let Some(m) = inserted_msgs.first() {
            crate::api::federation::federate_message(&state, &req.disc_id, m).await;
        }
    }

    // Liveness heartbeat (migration 064). Posting is proof the agent is
    // alive — bump last_seen for each distinct agent_type that appended,
    // so `count_live_participants` (the double-responder guard) keeps
    // counting it as a live responder. Best-effort; a failure here must
    // not fail the append.
    if appended > 0 {
        let heartbeat_session_id = req.session_id.clone();
        let mut seen_agents = std::collections::HashSet::new();
        for incoming in req.messages.iter() {
            if let Some(at) = incoming.agent_type.clone() {
                let agent_type = format!("{at:?}");
                if seen_agents.insert(agent_type.clone()) {
                    let Some(session_id) = heartbeat_session_id.clone() else {
                        continue;
                    };
                    let did_touch = req.disc_id.clone();
                    if let Err(e) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::discussion_sessions::touch_session(
                                conn,
                                &did_touch,
                                &agent_type,
                                &session_id,
                            )?;
                            // 0.8.12 PR B — the agent just replied: the
                            // listening/reading placeholder vanishes the
                            // instant its message lands.
                            crate::db::discussion_sessions::clear_session_activity(
                                conn,
                                &did_touch,
                                &agent_type,
                                Some(&session_id),
                            )?;
                            // 0.9.2-G — a landed append IS proof the write path
                            // works: write-liveness becomes `ok`.
                            crate::db::discussion_sessions::mark_write_ok(
                                conn,
                                &did_touch,
                                &agent_type,
                                Some(&session_id),
                                chrono::Utc::now(),
                            )
                        })
                        .await
                    {
                        tracing::warn!(
                            "disc_append: failed to bump heartbeat / clear activity / write-state: {e}"
                        );
                    }
                }
            }
        }
    }

    // Notify only after the targeted append and its jobs have committed.
    // Reports, duplicate imports and exact CLI replies have no native job.
    let appended_live_turn =
        is_live_peer_turn(live_agent_append, req.session_id.as_deref(), appended);
    if appended_live_turn && !dispatch_agents.is_empty() {
        state.agent_dispatch_notify.notify_one();
        tracing::info!(
            "disc_append: live peer turn on {} queued {} durable native target(s)",
            req.disc_id,
            dispatch_agents.len()
        );
    }

    let (peer_messages_since_cursor, latest_peer_role) =
        match (author_cli_session_id, req.since_sort_order) {
            (Some(session_pk), Some(cursor)) => {
                let did = req.disc_id.clone();
                state
                    .db
                    .with_read_conn(move |conn| {
                        let count = conn.query_row(
                            "SELECT COUNT(*)
                           FROM messages m
                          WHERE m.discussion_id = ?1
                            AND m.channel = 'main'
                            AND m.sort_order > ?2
                            AND NOT EXISTS (
                                SELECT 1 FROM message_cli_authors own
                                 WHERE own.message_id = m.id
                                   AND own.cli_session_id = ?3
                            )",
                            rusqlite::params![&did, cursor, session_pk],
                            |row| row.get::<_, i64>(0),
                        )?;
                        let role = conn
                            .query_row(
                                "SELECT m.role
                               FROM messages m
                              WHERE m.discussion_id = ?1
                                AND m.channel = 'main'
                                AND m.sort_order > ?2
                                AND NOT EXISTS (
                                    SELECT 1 FROM message_cli_authors own
                                     WHERE own.message_id = m.id
                                       AND own.cli_session_id = ?3
                                )
                              ORDER BY m.sort_order DESC
                              LIMIT 1",
                                rusqlite::params![&did, cursor, session_pk],
                                |row| row.get::<_, String>(0),
                            )
                            .optional()?;
                        Ok((u32::try_from(count).unwrap_or(u32::MAX), role))
                    })
                    .await
                    .unwrap_or_else(|error| {
                        tracing::warn!(
                            disc = %req.disc_id,
                            %error,
                            "disc_append: peer-message receipt unavailable"
                        );
                        (0, None)
                    })
            }
            _ => (0, None),
        };

    let named_nobody = appended_live_turn
        && native_turn.is_none()
        && requested_targets.is_empty()
        && legacy_requested_target.is_none()
        && req.messages[0].expects_reply != Some(false);
    let started_nobody = match req.session_id.clone().filter(|_| named_nobody) {
        Some(session) => {
            let (did, agent) = (req.disc_id.clone(), disc.agent.clone());
            state
                .db
                .with_read_conn(move |conn| started_nobody(conn, &did, &session, &agent))
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!("disc_append: who reads this message is unknown: {error}");
                    None
                })
        }
        None => None,
    };

    Json(ApiResponse::ok(DiscAppendResponse {
        started_nobody,
        appended,
        acknowledged,
        skipped_as_duplicates: skipped,
        last_sort_order,
        last_message_id,
        peer_messages_since_cursor,
        latest_peer_role,
        diverged,
        lint: lint_summary,
        important: important_ingest,
        invalid_cards,
    }))
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscLinkRequest {
    pub disc_id: String,
    pub source_agent: String,
    pub source_session_id: String,
    /// Reassign a session that is already owned by another discussion.
    /// Defaults to false so the UI/MCP cannot steal a live thread silently.
    #[serde(default)]
    pub force_reassign: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscTransferSessionRequest {
    pub from_disc_id: String,
    pub to_disc_id: String,
    pub source_agent: String,
    pub source_session_id: String,
    /// A transfer changes which room survives an MCP reload. Callers must make
    /// that destructive ownership change explicit.
    pub confirm_transfer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscTransferSessionResponse {
    pub previous_disc_id: String,
    pub disc_id: String,
    pub session_bound: bool,
    pub transferred: bool,
    pub binding_version: i64,
}

const MAX_SOURCE_AGENT_CHARS: usize = 80;
const MAX_SOURCE_SESSION_CHARS: usize = 512;
const MAX_TRANSFER_DISC_CHARS: usize = 128;

/// `POST /api/disc/link`
pub async fn disc_link(
    State(state): State<AppState>,
    Json(req): Json<DiscLinkRequest>,
) -> Json<ApiResponse<bool>> {
    let Some((source_agent, source_session_id)) =
        crate::db::discussion_sessions::named_session(&req.source_agent, &req.source_session_id)
    else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SourceSession,
            "source_agent and source_session_id are required",
        ));
    };
    if source_agent.chars().count() > MAX_SOURCE_AGENT_CHARS
        || source_session_id.chars().count() > MAX_SOURCE_SESSION_CHARS
    {
        return Json(
            ApiResponse::err_coded(
                ApiErrorCode::SourceLength,
                "source_agent or source_session_id exceeds the supported length",
            )
            .with_error_params(
                [
                    ("agent".into(), MAX_SOURCE_AGENT_CHARS.to_string()),
                    ("session".into(), MAX_SOURCE_SESSION_CHARS.to_string()),
                ]
                .into(),
            ),
        );
    }

    let result = state
        .db
        .with_conn(move |conn| {
            let existing = crate::db::disc_source::find_disc_by_source_session(
                conn,
                &source_agent,
                &source_session_id,
            )?;
            if existing.as_deref().is_some_and(|id| id != req.disc_id) && !req.force_reassign {
                // Name the remedy the CALLER can actually reach. This surfaces
                // through `disc_join`, which never forwards `force_reassign` —
                // advertising that flag alone sent MCP callers down a dead end.
                // Returned, not bailed: the caller branches on the `conflict`
                // code (KT-1566), never on this wording.
                return Ok(Some(format!(
                    "session already linked to discussion {} — from MCP call \
                     disc_transfer_session (human-confirmed); direct API callers \
                     may pass force_reassign=true",
                    existing.expect("checked as Some")
                )));
            }
            crate::db::disc_source::bind_to_source(
                conn,
                &req.disc_id,
                &source_agent,
                &source_session_id,
            )?;
            Ok(None)
        })
        .await;
    match result {
        Ok(None) => Json(ApiResponse::ok(true)),
        Ok(Some(conflict)) => Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Conflict,
            format!("DB error linking: {conflict}"),
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceLink,
            format!("DB error linking: {}", e),
        )),
    }
}

/// `POST /api/disc/transfer-session`
pub async fn disc_transfer_session(
    State(state): State<AppState>,
    Json(req): Json<DiscTransferSessionRequest>,
) -> Json<ApiResponse<DiscTransferSessionResponse>> {
    let from_disc_id = req.from_disc_id.trim().to_string();
    let to_disc_id = req.to_disc_id.trim().to_string();
    let (source_agent, source_session_id) =
        crate::db::discussion_sessions::named_session(&req.source_agent, &req.source_session_id)
            .unwrap_or_default();
    if !req.confirm_transfer {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SourceConfirm,
            "confirm_transfer=true is required for an explicit session handoff",
        ));
    }
    if from_disc_id.is_empty()
        || to_disc_id.is_empty()
        || source_agent.is_empty()
        || source_session_id.is_empty()
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SourceTransferFields,
            "from_disc_id, to_disc_id, source_agent and source_session_id are required",
        ));
    }
    if from_disc_id.chars().count() > MAX_TRANSFER_DISC_CHARS
        || to_disc_id.chars().count() > MAX_TRANSFER_DISC_CHARS
        || source_agent.chars().count() > MAX_SOURCE_AGENT_CHARS
        || source_session_id.chars().count() > MAX_SOURCE_SESSION_CHARS
    {
        return Json(
            ApiResponse::err_coded(
                ApiErrorCode::SourceTransferLength,
                "session transfer identity exceeds the supported length",
            )
            .with_error_params(
                [
                    ("agent".into(), MAX_SOURCE_AGENT_CHARS.to_string()),
                    ("session".into(), MAX_SOURCE_SESSION_CHARS.to_string()),
                    ("discussion".into(), MAX_TRANSFER_DISC_CHARS.to_string()),
                ]
                .into(),
            ),
        );
    }

    let response_from = from_disc_id.clone();
    let response_to = to_disc_id.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::disc_source::transfer_source_binding(
                conn,
                &from_disc_id,
                &to_disc_id,
                &source_agent,
                &source_session_id,
            )
        })
        .await;
    match result {
        Ok(transferred) => Json(ApiResponse::ok(DiscTransferSessionResponse {
            previous_disc_id: response_from,
            disc_id: response_to,
            session_bound: true,
            transferred,
            binding_version: crate::db::disc_source::SOURCE_BINDING_VERSION,
        })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceTransfer,
            format!("DB error transferring session: {error}"),
        )),
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscSessionStatusQuery {
    pub source_agent: String,
    pub source_session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscSessionStatusResponse {
    pub binding_version: i64,
    pub bound_disc_id: Option<String>,
    /// Discussion currently carrying a non-left live peer with this identity.
    pub connected_disc_id: Option<String>,
    /// Native session state when connected (`active` / `paused`), otherwise null.
    pub connection_status: Option<String>,
}

/// `GET /api/disc/session-status?source_agent=…&source_session_id=…`
///
/// Source ownership and live peer presence are deliberately separate: an
/// imported Claude/Codex session may remain a valid resume key while its CLI is
/// currently offline.
pub async fn disc_session_status(
    State(state): State<AppState>,
    Query(query): Query<DiscSessionStatusQuery>,
) -> Json<ApiResponse<DiscSessionStatusResponse>> {
    let Some((source_agent, source_session_id)) = crate::db::discussion_sessions::named_session(
        &query.source_agent,
        &query.source_session_id,
    ) else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SourceSession,
            "source_agent and source_session_id are required",
        ));
    };
    let result = state
        .db
        .with_read_conn(move |conn| {
            let bound_disc_id = crate::db::disc_source::find_disc_by_source_session(
                conn,
                &source_agent,
                &source_session_id,
            )?;
            let connected = crate::db::discussion_sessions::find_active_session(
                conn,
                &source_agent,
                &source_session_id,
            )?;
            Ok::<_, anyhow::Error>(DiscSessionStatusResponse {
                binding_version: crate::db::disc_source::SOURCE_BINDING_VERSION,
                bound_disc_id,
                connected_disc_id: connected.as_ref().map(|session| session.disc_id.clone()),
                connection_status: connected.map(|session| session.status),
            })
        })
        .await;
    match result {
        Ok(status) => Json(ApiResponse::ok(status)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceStatus,
            format!("DB error resolving session status: {error}"),
        )),
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscUnlinkRequest {
    pub disc_id: String,
    /// KT-85 — release only THIS session's binding. Omitting both fields
    /// releases every binding of the discussion, which a shared room must never
    /// do implicitly: it is reserved for an explicit human "detach this thread".
    #[serde(default)]
    pub source_agent: Option<String>,
    #[serde(default)]
    pub source_session_id: Option<String>,
}

/// `POST /api/disc/unlink`
pub async fn disc_unlink(
    State(state): State<AppState>,
    Json(req): Json<DiscUnlinkRequest>,
) -> Json<ApiResponse<bool>> {
    let result = state
        .db
        .with_conn(move |conn| {
            // Half a pair is a caller bug, not an instruction to detach the whole
            // room: falling through to the global unlink would evict every peer.
            let only = match (
                req.source_agent.as_deref(),
                req.source_session_id.as_deref(),
            ) {
                (Some(agent), Some(session)) => Some(
                    crate::db::discussion_sessions::named_session(agent, session).ok_or_else(
                        || anyhow::anyhow!("source_agent and source_session_id are required"),
                    )?,
                ),
                (None, None) => None,
                _ => anyhow::bail!("source_agent and source_session_id must be provided together"),
            };
            let only = only
                .as_ref()
                .map(|(agent, session)| (agent.as_str(), session.as_str()));
            crate::db::disc_source::unbind_from_source(conn, &req.disc_id, only)
        })
        .await;
    match result {
        Ok(closed) => Json(ApiResponse::ok(closed)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceUnlink,
            format!("DB error unlinking: {}", e),
        )),
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscFindBySessionQuery {
    pub source_agent: String,
    pub source_session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscFindBySessionResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_id: Option<String>,
    /// KT-247 — the agent's own room alias (`@claude-cli`, `@claude-cli-2`…),
    /// re-surfaced on the idempotent resume lookup so a CLI recovers its
    /// identity after an MCP reload without a fresh join. `None` when no bound
    /// session resolves or the provider is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_ordinal: Option<i64>,
}

/// `GET /api/disc/find_by_session?source_agent=…&source_session_id=…`
pub async fn disc_find_by_session(
    State(state): State<AppState>,
    Query(q): Query<DiscFindBySessionQuery>,
) -> Json<ApiResponse<DiscFindBySessionResponse>> {
    let result = state
        .db
        .with_conn(move |conn| {
            use rusqlite::OptionalExtension;
            let Some((source_agent, source_session_id)) =
                crate::db::discussion_sessions::named_session(
                    &q.source_agent,
                    &q.source_session_id,
                )
            else {
                return Ok((None, None, None));
            };
            let disc_id = crate::db::disc_source::find_disc_by_source_session(
                conn,
                &source_agent,
                &source_session_id,
            )?;
            // Resolve the bound session's stable identity within the located
            // room. A miss (no active row for this durable key) leaves alias
            // None rather than guessing — the lookup stays a pure read.
            let (cli_ordinal, self_alias) = match &disc_id {
                Some(id) => {
                    let pk: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM discussion_sessions
                               WHERE disc_id = ?1 AND agent_type = ?2 AND session_id = ?3
                                 AND status != 'left'
                               ORDER BY id DESC LIMIT 1",
                            rusqlite::params![id, &source_agent, &source_session_id],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?;
                    match pk {
                        Some(pk) => crate::db::discussion_sessions::cli_session_identity(conn, pk)?,
                        None => (None, None),
                    }
                }
                None => (None, None),
            };
            Ok::<_, anyhow::Error>((disc_id, cli_ordinal, self_alias))
        })
        .await;
    match result {
        Ok((disc_id, cli_ordinal, self_alias)) => {
            Json(ApiResponse::ok(DiscFindBySessionResponse {
                disc_id,
                self_alias,
                cli_ordinal,
            }))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceFind,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscSearchQuery {
    pub q: String,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub include_notes: bool,
    /// Where the term may match. Absent means `all`, so an existing caller
    /// keeps the behaviour it had.
    #[serde(default)]
    pub scope: crate::db::disc_source::DiscSearchScope,
}

/// `GET /api/disc/search?q=…&limit=…`
pub async fn disc_search(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Query(q): Query<DiscSearchQuery>,
) -> Json<ApiResponse<Vec<crate::db::disc_source::DiscSearchHit>>> {
    if q.q.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SourceQuery,
            "query string `q` must not be empty",
        ));
    }
    let limit = q.limit.unwrap_or(20);
    let caller = bridge.map(|axum::Extension(caller)| caller);
    let result = state
        .db
        .with_conn(move |conn| {
            let Some(caller) = caller else {
                return crate::db::disc_source::search_discussions(
                    conn,
                    &q.q,
                    limit,
                    q.include_notes,
                    q.scope,
                );
            };
            // A Kronn-launched agent searches its project's and its own
            // discussions: hits elsewhere are skipped before the limit applies.
            let wide = crate::db::disc_source::search_discussions(
                conn,
                &q.q,
                limit.saturating_mul(20).clamp(limit, 2_000),
                q.include_notes,
                q.scope,
            )?;
            let mut kept = Vec::new();
            for hit in wide {
                let project: Option<Option<String>> =
                    rusqlite::OptionalExtension::optional(conn.query_row(
                        "SELECT project_id FROM discussions WHERE id = ?1",
                        [&hit.disc_id],
                        |row| row.get(0),
                    ))?;
                let in_scope = caller.own_discussions.contains(&hit.disc_id)
                    || matches!((&project, &caller.project),
                        (Some(Some(found)), Some(bound)) if found == bound);
                if in_scope {
                    kept.push(hit);
                }
                if kept.len() as u32 >= limit {
                    break;
                }
            }
            Ok(kept)
        })
        .await;
    match result {
        Ok(hits) => Json(ApiResponse::ok(hits)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceSearch,
            format!("DB error: {}", e),
        )),
    }
}

/// KT-65 — filters for the message-level search. Every field is optional and
/// they combine with AND, so the caller narrows instead of paging blindly.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct MessageSearchQuery {
    pub q: String,
    /// Where the term may match: `all` (default), `title` or `content`.
    #[serde(default)]
    pub scope: crate::db::disc_source::DiscSearchScope,
    #[serde(default)]
    pub discussion_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    /// Agent type ("Codex") or federated human pseudo ("Romu - mac").
    #[serde(default)]
    pub author: Option<String>,
    /// Inclusive RFC3339 bounds.
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub offset: Option<u32>,
}

/// `GET /api/disc/search/messages?q=…&discussion_id=…&author=…&since=…`
///
/// Unlike `/api/disc/search` (which answers "which rooms mention X"), this
/// returns the matching MESSAGES so the UI can open the exact turn. The query is
/// bounded server-side — limit clamped, offset capped — so a large history can't
/// turn one keystroke into a full scan streamed to the client.
pub async fn message_search(
    State(state): State<AppState>,
    Query(q): Query<MessageSearchQuery>,
) -> Json<ApiResponse<Vec<crate::db::disc_source::MessageSearchHit>>> {
    if q.q.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::SourceQuery,
            "query string `q` must not be empty",
        ));
    }
    let limit = q.limit.unwrap_or(20);
    let offset = q.offset.unwrap_or(0);
    let result = state
        .db
        .with_conn(move |conn| {
            let filters = crate::db::disc_source::MessageSearchFilters {
                scope: q.scope,
                discussion_id: q.discussion_id.as_deref(),
                project_id: q.project_id.as_deref(),
                author: q.author.as_deref(),
                since: q.since.as_deref(),
                until: q.until.as_deref(),
            };
            crate::db::disc_source::search_messages(conn, &q.q, &filters, limit, offset)
        })
        .await;
    match result {
        Ok(hits) => Json(ApiResponse::ok(hits)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceSearch,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscLoadOtherQuery {
    pub disc_id: String,
    #[serde(default)]
    #[ts(type = "number | null")]
    pub from: Option<i64>,
    #[serde(default)]
    pub to: Option<u32>,
    #[serde(default)]
    pub include_notes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscLoadOtherMessage {
    pub idx: u32,
    pub role: MessageRole,
    pub channel: MessageChannel,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<AgentType>,
    pub timestamp: String,
    /// Files attached to this message (0.8.8). Mirrors `disc_get_message` so a
    /// cross-disc reader can discover an image's `disk_path` and open it with
    /// its file tools — without this, an agent browsing ANOTHER disc only sees
    /// the text and is blind to the attached images. Empty for most messages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::api::disc_introspection::MessageAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscLoadOtherResponse {
    pub disc_id: String,
    pub title: String,
    pub total_messages: u32,
    pub from_idx: u32,
    pub to_idx: u32,
    pub messages: Vec<DiscLoadOtherMessage>,
}

/// `GET /api/disc/sources`
///
/// 0.8.4 (#294) — batch endpoint that returns every currently-bound
/// disc with its source binding. The frontend sidebar calls this
/// once per mount to decorate disc rows with a "bound to X" badge +
/// drive the source-filter dropdown. Returns `[]` when no disc has a
/// binding (the common case on fresh installs).
///
/// A binding is NOT an import (KT-74): a portable bundle's provenance lives in
/// `discussion_imports` and is served by `GET /api/disc/imports`.
pub async fn list_source_bindings(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<crate::db::disc_source::DiscSourceBinding>>> {
    let result = state
        .db
        .with_conn(crate::db::disc_source::list_all_source_bindings)
        .await;
    match result {
        Ok(bindings) => Json(ApiResponse::ok(bindings)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::SourceBindings,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscSourceDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<crate::db::disc_source::DiscSourceBinding>,
    pub history: Vec<crate::db::disc_source::DiscSourceHistoryEntry>,
}

/// `GET /api/discussions/{id}/source`
///
/// Returns the current binding (if any) + the full append-only
/// history chain for tooltip rendering ("first owned by ClaudeCode
/// sess A, then Cursor sess B"). Empty `history: []` for discs that
/// have never been imported.
pub async fn disc_source_detail(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Json<ApiResponse<DiscSourceDetail>> {
    // KT-85 — read the discussion's CURRENT binding. Scanning the full list and
    // taking the first hit returned the OLDEST binding once a room could hold
    // several, so the panel named a session the user had long since replaced.
    let id_for_bindings = id.clone();
    let current = state
        .db
        .with_conn(move |conn| {
            crate::db::disc_source::current_source_binding(conn, &id_for_bindings)
        })
        .await
        .unwrap_or_default();

    let id_for_hist = id.clone();
    let history = state
        .db
        .with_conn(move |conn| crate::db::disc_source::list_source_history(conn, &id_for_hist))
        .await
        .unwrap_or_default();
    Json(ApiResponse::ok(DiscSourceDetail { current, history }))
}

/// `GET /api/disc/load_other?disc_id=…&from=…&to=…`
///
/// Defaults: `from=0`, `to=total` (full disc). Clamped to the actual
/// length so a curious caller can't OOM us with a huge range.
pub async fn disc_load_other(
    State(state): State<AppState>,
    Query(q): Query<DiscLoadOtherQuery>,
) -> Json<ApiResponse<DiscLoadOtherResponse>> {
    let did = q.disc_id.clone();
    let result = state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await;
    let disc = match result {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    let non_system: Vec<&DiscussionMessage> = disc
        .messages
        .iter()
        .filter(|m| {
            !matches!(m.role, MessageRole::System)
                && (q.include_notes || matches!(m.channel, MessageChannel::Main))
        })
        .collect();
    let total = non_system.len() as u32;
    // KT-193 DoD 4 — retrieval stays TARGETED. Omitting the range used to mean
    // "everything": on the real database that is 1 427 messages and 1 320 210
    // bytes of one discussion, which is precisely the re-read this release exists
    // to stop. Defaulting to the most RECENT window instead — an unqualified
    // request is nearly always "show me where this got to", and `total` comes
    // back so a caller who wants more can ask for a specific range.
    let (from, to) = load_other_window(q.from, q.to, total);

    // Group the disc's attachments by message id in one read, so each returned
    // message can carry the files pinned to it (0.8.8). list_context_files is
    // a single indexed query — cheaper than one query per message.
    let did_files = q.disc_id.clone();
    let files = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::list_context_files(conn, &did_files)
                .map_err(|e| anyhow::anyhow!(e))
        })
        .await
        .unwrap_or_default();
    let mut by_msg: std::collections::HashMap<
        String,
        Vec<crate::api::disc_introspection::MessageAttachment>,
    > = std::collections::HashMap::new();
    for f in files {
        if let Some(mid) = f.message_id.clone() {
            by_msg.entry(mid).or_default().push(
                crate::api::disc_introspection::MessageAttachment {
                    id: f.id,
                    filename: f.filename,
                    mime_type: f.mime_type,
                    disk_path: f.disk_path,
                },
            );
        }
    }

    let msgs = non_system[(from as usize)..(to as usize)]
        .iter()
        .enumerate()
        .map(|(rel, m)| DiscLoadOtherMessage {
            idx: from + rel as u32,
            role: m.role.clone(),
            channel: m.channel,
            content: m.content.clone(),
            agent_type: m.agent_type.clone(),
            timestamp: m.timestamp.to_rfc3339(),
            attachments: by_msg.get(&m.id).cloned().unwrap_or_default(),
        })
        .collect();

    Json(ApiResponse::ok(DiscLoadOtherResponse {
        disc_id: q.disc_id,
        title: disc.title,
        total_messages: total,
        from_idx: from,
        to_idx: to,
        messages: msgs,
    }))
}

/// Default window when a caller gives no range. Enough to see where a thread got
/// to, far from the whole history.
const LOAD_OTHER_DEFAULT_WINDOW: u32 = 40;

/// KT-193 DoD 4 — resolve the requested slice of a discussion.
///
/// Omitting the range used to mean "everything": on the real database that is
/// 1 427 messages and 1 320 210 bytes of one discussion, which is precisely the
/// re-read this release exists to stop. An unqualified request now returns the
/// most RECENT window — an unqualified ask is nearly always "show me where this
/// got to" — and the response still carries `total`, so a caller who wants more
/// asks for a specific range.
///
/// An EXPLICIT range is honoured as given: retrieval stays on demand, and a
/// caller who names a span owns its size.
pub(crate) fn load_other_window(from: Option<i64>, to: Option<u32>, total: u32) -> (u32, u32) {
    // A negative start requests a tail of the visible messages ending at
    // the exclusive upper bound. Even i64::MIN clamps to the first message.
    if let Some(offset) = from.filter(|offset| *offset < 0) {
        let end = to.unwrap_or(total).min(total);
        return (u32::try_from(i64::from(end) + offset).unwrap_or(0), end);
    }
    let from = from.map(|value| u32::try_from(value).unwrap_or(total));
    let (from, to) = match (from, to) {
        (Some(from), Some(to)) => (from.min(total), to.min(total)),
        (Some(from), None) => {
            let from = from.min(total);
            (
                from,
                from.saturating_add(LOAD_OTHER_DEFAULT_WINDOW).min(total),
            )
        }
        (None, Some(to)) => {
            let to = to.min(total);
            (to.saturating_sub(LOAD_OTHER_DEFAULT_WINDOW), to)
        }
        (None, None) => (total.saturating_sub(LOAD_OTHER_DEFAULT_WINDOW), total),
    };
    if from > to {
        (to, from)
    } else {
        (from, to)
    }
}

/// `disc_append` for an Agent step in its room (`uplink_state::StepRoomAppend`).
fn step_room_append(
    state: AppState,
    member: crate::workflows::step_room::StepRoomMember,
    content: String,
) -> crate::core::uplink_state::Async<'static, Result<serde_json::Value, String>> {
    Box::pin(async move {
        let request = DiscAppendRequest {
            disc_id: member.context.discussion_id.clone(),
            messages: vec![DiscAppendMessage {
                source_msg_id: format!("step-{}", uuid::Uuid::new_v4()),
                role: crate::models::MessageRole::Agent,
                channel: crate::models::MessageChannel::Main,
                content,
                agent_type: Some(member.agent_type),
                targets: Vec::new(),
                target_agent: None,
                reply_to_message_id: None,
                expects_reply: None,
                ack: None,
            }],
            // The session the orchestrator joined for the step: it is what
            // makes the step's agent the author of the message.
            session_id: Some(member.session_id),
            since_sort_order: None,
            session_credential: None,
            publication_grant: None,
            publication_proof: None,
            room_agent: None,
        };
        let Json(res) = disc_append(State(state), Json(request)).await;
        match res.data.filter(|_| res.success) {
            Some(data) => serde_json::to_value(data)
                .map_err(|error| format!("could not serialise result: {error}")),
            None => Err(res.error.unwrap_or_else(|| "call failed".into())),
        }
    })
}
inventory::submit! { crate::core::uplink_state::StepRoomAppend(step_room_append) }

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    //! Route-level unit tests live in `backend/tests/api_tests.rs` —
    //! the in-memory DB integration there is what exercises the full
    //! HTTP→DB→response loop. This block only pins shape-level
    //! invariants (no I/O).

    use super::*;
    use serial_test::serial;

    /// In-memory state with a project rooted at a real tempdir + one disc.
    async fn lint_state(bind_project: bool) -> (crate::AppState, tempfile::TempDir) {
        use std::sync::Arc;
        use tokio::sync::RwLock;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/real.rs"), "fn real() {}\n").unwrap();
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let path = tmp.path().to_string_lossy().to_string();
        let bind = bind_project;
        db.with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-lint', 'LintProj', ?1, ?2, ?2)",
                rusqlite::params![path, now],
            )?;
            conn.execute(
                "INSERT INTO discussions (id, project_id, title, agent, language, participants_json,
                 created_at, updated_at, message_count, workspace_mode, no_agent)
                 VALUES ('d-lint', ?1, 'T', 'ClaudeCode', 'fr', '[]', datetime('now'), datetime('now'), 0, 'Direct', 1)",
                rusqlite::params![if bind { Some("p-lint") } else { None }],
            )?;
            Ok(())
        }).await.unwrap();
        let cfg = Arc::new(RwLock::new(crate::core::config::default_config()));
        (
            crate::AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS),
            tmp,
        )
    }

    fn agent_msg(id: &str, content: &str) -> DiscAppendMessage {
        DiscAppendMessage {
            source_msg_id: id.into(),
            role: MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content: content.into(),
            agent_type: Some(AgentType::Codex),
            targets: Vec::new(),
            target_agent: None,
            reply_to_message_id: None,
            expects_reply: None,
            ack: None,
        }
    }

    async fn append_as(
        state: &crate::AppState,
        msgs: Vec<DiscAppendMessage>,
        session_id: Option<&str>,
    ) -> DiscAppendResponse {
        let resp = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: msgs,
                session_id: session_id.map(str::to_owned),
                since_sort_order: None,
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await;
        resp.0.data.expect("append succeeds")
    }

    async fn append(state: &crate::AppState, msgs: Vec<DiscAppendMessage>) -> DiscAppendResponse {
        append_as(state, msgs, None).await
    }

    /// Enrol an orchestrator grant and issue a proof over `content`.
    ///
    /// Since B3 a session credential is not an authority: publishing needs a
    /// grant AND the proof issued for that exact body.
    async fn granted(state: &crate::AppState, content: &str) -> (String, String) {
        let body = content.to_string();
        state
            .db
            .with_conn(move |conn| {
                // Minted in this test's own database, never through the shared
                // secret file that parallel test processes would overwrite.
                let admin = crate::db::human_credentials::create_admin_secret(conn, "test")?;
                let authority = crate::db::human_credentials::authorise_enrolment(conn, &admin)?
                    .expect("the admin secret authorises");
                let (_row, grant) = crate::db::human_credentials::enrol(
                    conn,
                    &authority,
                    crate::db::human_credentials::GrantRole::Orchestrator,
                    "principal",
                )?;
                let proof = crate::db::human_credentials::issue_proof(
                    conn,
                    &grant,
                    IMPORTANT_PARENT,
                    &body,
                    chrono::Utc::now(),
                )
                .expect("a live grant is issued a proof");
                Ok((grant.expose().to_string(), proof))
            })
            .await
            .unwrap()
    }

    /// KT-619 — append declaring an id AND (optionally) holding a credential.
    ///
    /// The old attack entry was the declared `session_id`; the new field must
    /// not become the only thing tested, or that door stops being locked.
    #[allow(clippy::too_many_arguments)]
    async fn append_declaring_with_grant(
        state: &crate::AppState,
        msgs: Vec<DiscAppendMessage>,
        session_id: Option<&str>,
        credential: Option<&str>,
        grant: Option<&str>,
        proof: Option<&str>,
    ) -> DiscAppendResponse {
        let resp = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: msgs,
                session_id: session_id.map(str::to_owned),
                since_sort_order: None,
                session_credential: credential
                    .map(|c| serde_json::from_value(serde_json::json!(c)).unwrap()),
                publication_grant: grant
                    .map(|g| serde_json::from_value(serde_json::json!(g)).unwrap()),
                publication_proof: proof.map(str::to_owned),
                room_agent: None,
            }),
        )
        .await;
        resp.0.data.expect("append succeeds")
    }

    async fn append_declaring(
        state: &crate::AppState,
        msgs: Vec<DiscAppendMessage>,
        session_id: Option<&str>,
        credential: Option<&str>,
    ) -> DiscAppendResponse {
        let resp = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: msgs,
                session_id: session_id.map(str::to_owned),
                since_sort_order: None,
                session_credential: credential
                    .map(|c| serde_json::from_value(serde_json::json!(c)).unwrap()),
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await;
        resp.0.data.expect("append succeeds")
    }

    /// KT-619 — append the way an up-to-date bridge does: carrying the resume
    /// credential it holds, and declaring nothing it cannot prove.
    async fn append_holding(
        state: &crate::AppState,
        msgs: Vec<DiscAppendMessage>,
        credential: Option<&str>,
    ) -> DiscAppendResponse {
        let resp = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: msgs,
                session_id: None,
                since_sort_order: None,
                session_credential: credential
                    .map(|c| serde_json::from_value(serde_json::json!(c)).unwrap()),
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await;
        resp.0.data.expect("append succeeds")
    }

    #[tokio::test]
    #[serial]
    async fn live_peer_dynamic_connection_alias_persists_exact_target_with_static_precedence() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                for (id, alias, preset) in [
                    ("groq-primary", "groq", ExternalApiConnectionPreset::Other),
                    (
                        "nvidia-primary",
                        "nvidia",
                        ExternalApiConnectionPreset::Nvidia,
                    ),
                ] {
                    let now = chrono::Utc::now();
                    crate::db::external_api_connections::insert(
                        conn,
                        &ExternalApiConnection {
                            id: id.into(),
                            display_name: id.into(),
                            mention_alias: alias.into(),
                            endpoint: Some("https://api.example.test".into()),
                            credential_slug: format!("credential-{id}"),
                            origin_preset: preset,
                            economy_model: None,
                            default_model: Some("model".into()),
                            reasoning_model: None,
                            created_at: now,
                            updated_at: now,
                            image_model: None,
                            video_model: None,
                            decision_model: None,
                            tools_enabled: None,
                            media_endpoint: None,
                        },
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();

        append_as(
            &state,
            vec![agent_msg("dynamic-groq", "Ask @groq to review this.")],
            Some("joined-session"),
        )
        .await;
        let groq_targets = state
            .db
            .with_conn(|conn| {
                let message_id = crate::db::disc_source::message_id_for_source_id(
                    conn,
                    "d-lint",
                    "dynamic-groq",
                )?
                .expect("dynamic alias message persisted");
                crate::db::discussions::list_message_targets(conn, &message_id)
            })
            .await
            .unwrap();
        assert_eq!(
            groq_targets,
            vec![MessageTarget::agent(AgentType::Custom).with_connection("groq-primary")]
        );

        let mut static_nvidia = agent_msg("dynamic-nvidia", "Ask @nvidia to review this.");
        static_nvidia.targets =
            vec![MessageTarget::agent(AgentType::Nvidia).with_tier(ModelTier::Reasoning)];
        append_as(&state, vec![static_nvidia], Some("joined-session")).await;
        let nvidia_targets = state
            .db
            .with_conn(|conn| {
                let message_id = crate::db::disc_source::message_id_for_source_id(
                    conn,
                    "d-lint",
                    "dynamic-nvidia",
                )?
                .expect("static alias message persisted");
                crate::db::discussions::list_message_targets(conn, &message_id)
            })
            .await
            .unwrap();
        assert_eq!(
            nvidia_targets,
            vec![MessageTarget::agent(AgentType::Nvidia)
                .with_connection("nvidia-primary")
                .with_tier(ModelTier::Reasoning)]
        );
    }

    #[tokio::test]
    #[serial]
    async fn append_reports_peer_traffic_since_the_consumed_cursor_without_content() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("cli-me"),
                    "peer",
                )?;
                let user = DiscussionMessage {
                    id: "peer-user".into(),
                    role: MessageRole::User,
                    channel: MessageChannel::Main,
                    content: "private payload that must not be echoed".into(),
                    agent_type: None,
                    timestamp: Utc::now(),
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: None,
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    lint_report: None,
                    model: None,
                    target_agent: None,
                    reply_to_message_id: None,
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                };
                crate::db::discussions::insert_message(conn, "d-lint", &user)?;
                Ok(())
            })
            .await
            .unwrap();

        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![agent_msg("my-reply", "ack")],
                session_id: Some("cli-me".into()),
                since_sort_order: Some(0),
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await
        .0
        .data
        .expect("append succeeds");

        assert_eq!(response.peer_messages_since_cursor, 1);
        assert_eq!(response.latest_peer_role.as_deref(), Some("User"));
        let json = serde_json::to_string(&response).unwrap();
        assert!(!json.contains("private payload"));
    }

    #[tokio::test]
    #[serial]
    async fn append_reports_zero_peer_messages_when_only_the_caller_wrote() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("cli-me"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![DiscAppendMessage {
                    expects_reply: Some(false),
                    ..agent_msg("my-only-message", "still working")
                }],
                session_id: Some("cli-me".into()),
                since_sort_order: Some(0),
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await
        .0
        .data
        .expect("append succeeds");

        assert_eq!(response.peer_messages_since_cursor, 0);
        assert!(response.latest_peer_role.is_none());
        let json = serde_json::to_string(&response).unwrap();
        assert!(
            json.contains("\"peer_messages_since_cursor\":0"),
            "zero is a durable protocol signal, not an omitted optional field"
        );
        let baseline = serde_json::to_string(&serde_json::json!({
            "appended": response.appended,
            "skipped_as_duplicates": response.skipped_as_duplicates,
            "last_sort_order": response.last_sort_order,
            "diverged": response.diverged,
        }))
        .unwrap();
        assert!(
            json.len().saturating_sub(baseline.len()) <= 96,
            "the explicit receipt must remain a sub-100-byte hint, not a hidden backlog"
        );
    }

    #[tokio::test]
    #[serial]
    async fn append_counts_a_same_provider_sibling_but_not_the_exact_caller() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("cli-me"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("cli-sibling"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        append_as(
            &state,
            vec![agent_msg("mine-before", "my earlier progress")],
            Some("cli-me"),
        )
        .await;
        append_as(
            &state,
            vec![agent_msg("sibling-before", "same provider, different peer")],
            Some("cli-sibling"),
        )
        .await;

        let response = disc_append(
            axum::extract::State(state),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![agent_msg("mine-now", "new progress")],
                session_id: Some("cli-me".into()),
                since_sort_order: Some(0),
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await
        .0
        .data
        .expect("append succeeds");

        assert_eq!(
            response.peer_messages_since_cursor, 1,
            "peer means exact CLI identity, not provider name"
        );
        assert_eq!(response.latest_peer_role.as_deref(), Some("Agent"));
    }

    #[tokio::test]
    #[serial]
    async fn append_peer_receipt_respects_cursor_and_ignores_notes() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let cursor = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("cli-me"),
                    "peer",
                )?;
                let old = DiscussionMessage {
                    id: "peer-old".into(),
                    role: MessageRole::User,
                    channel: MessageChannel::Main,
                    content: "already consumed".into(),
                    agent_type: None,
                    timestamp: Utc::now(),
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: None,
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    lint_report: None,
                    model: None,
                    target_agent: None,
                    reply_to_message_id: None,
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                };
                let cursor = crate::db::discussions::insert_message(conn, "d-lint", &old)?;
                let mut note = old.clone();
                note.id = "peer-note".into();
                note.channel = MessageChannel::Note;
                note.content = "out of context".into();
                crate::db::discussions::insert_note_message(conn, "d-lint", &note)?;
                Ok(cursor)
            })
            .await
            .unwrap();

        let response = disc_append(
            axum::extract::State(state),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![agent_msg("mine-after-note", "progress")],
                session_id: Some("cli-me".into()),
                since_sort_order: Some(cursor),
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await
        .0
        .data
        .expect("append succeeds");
        assert_eq!(response.peer_messages_since_cursor, 0);
        assert!(response.latest_peer_role.is_none());
    }

    #[tokio::test]
    async fn append_persists_an_opaque_same_discussion_reply_target() {
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order)
                     VALUES ('wsl-original', 'd-lint', 'User', 'Question', datetime('now'), 1)",
                    [],
                )?;
                conn.execute(
                    "UPDATE discussions
                     SET next_message_seq = 2, message_count = 1
                     WHERE id = 'd-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut reply = agent_msg("reply-source", "Precise answer");
        reply.reply_to_message_id = Some("wsl-original".into());
        let response = append(&state, vec![reply]).await;
        assert_eq!(response.appended, 1);

        let messages = state
            .db
            .with_conn(|conn| crate::db::discussions::list_messages(conn, "d-lint"))
            .await
            .unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[1].reply_to_message_id.as_deref(),
            Some("wsl-original")
        );
    }

    #[tokio::test]
    async fn append_rejects_a_reply_target_outside_the_discussion() {
        let (state, _tmp) = lint_state(false).await;
        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![DiscAppendMessage {
                    reply_to_message_id: Some("missing-message".into()),
                    ..agent_msg("reply-source", "Precise answer")
                }],
                session_id: None,
                since_sort_order: None,
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: None,
            }),
        )
        .await;
        assert_eq!(response.0.error_code.as_deref(), Some("discussion_reply"));
        let error = response.0.error.expect("invalid target rejected");
        assert!(error.contains("not found in this discussion"));

        let messages = state
            .db
            .with_conn(|conn| crate::db::discussions::list_messages(conn, "d-lint"))
            .await
            .unwrap();
        assert!(messages.is_empty());
    }

    #[tokio::test]
    #[serial] // global anti-halluc mode cell
    async fn append_clears_the_activity_placeholder() {
        // 0.8.12 PR B (Copilot review): the REAL disc_append path must
        // clear only the posting session's placeholder and heartbeat. A
        // sibling Codex process in the same room must remain untouched.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::join_disc_session(conn, "d-lint", "Codex", "s-x")
                    .map(|_| ())?;
                crate::db::discussion_sessions::join_disc_session(conn, "d-lint", "Codex", "s-y")
                    .map(|_| ())?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("s-x"),
                    "reading",
                    300,
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("s-y"),
                    "reading",
                    300,
                )?;
                conn.execute(
                    "UPDATE discussion_sessions SET last_seen = '2000-01-01T00:00:00Z'\
                     WHERE disc_id = 'd-lint' AND agent_type = 'Codex'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        append_as(
            &state,
            vec![agent_msg("s-act", "voilà ma réponse")],
            Some("s-x"),
        )
        .await;

        let sessions = state
            .db
            .with_conn(|conn| crate::db::discussion_sessions::list_sessions(conn, "d-lint", false))
            .await
            .unwrap();
        let poster = sessions
            .iter()
            .find(|s| s.session_id.as_deref() == Some("s-x"))
            .unwrap();
        let sibling = sessions
            .iter()
            .find(|s| s.session_id.as_deref() == Some("s-y"))
            .unwrap();
        assert!(
            poster.activity.is_none(),
            "disc_append must clear the poster's activity"
        );
        assert_ne!(poster.last_seen.as_deref(), Some("2000-01-01T00:00:00Z"));
        assert_eq!(sibling.activity.as_deref(), Some("reading"));
        assert_eq!(sibling.last_seen.as_deref(), Some("2000-01-01T00:00:00Z"));
        assert!(
            state.cancel_registry.lock().unwrap().is_empty(),
            "a no-agent room persists the peer message without starting a native runner"
        );
    }

    #[tokio::test]
    #[serial]
    async fn a_message_without_a_recipient_says_nobody_was_started() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let sql = |text: &'static str| {
            let db = state.db.clone();
            async move { db.with_conn(move |conn| Ok(conn.execute(text, [])?)).await }
        };
        sql("UPDATE discussions SET agent='Ollama', no_agent=0 WHERE id='d-lint'")
            .await
            .unwrap();
        let said = |id: &'static str, expects: Option<bool>| {
            let mut message = agent_msg(id, "What do you think?");
            message.expects_reply = expects;
            append_as(&state, vec![message], Some("mine"))
        };
        let nobody = said("a", None).await.started_nobody.expect("said so");
        assert!(nobody.hint.contains("no agent was started"));
        assert_eq!(
            nobody.targets,
            Some(vec![MessageTarget::discussion_agent(AgentType::Ollama)])
        );
        assert_eq!(said("a", None).await.started_nobody, None, "a repeat");
        assert_eq!(said("b", Some(false)).await.started_nobody, None, "news");
        let mut named = agent_msg("c", "And you?");
        named.targets = nobody.targets.unwrap();
        let named = append_as(&state, vec![named], Some("mine")).await;
        assert_eq!(named.started_nobody, None);

        sql("UPDATE discussions SET no_agent=1 WHERE id='d-lint'")
            .await
            .unwrap();
        assert_eq!(said("d", None).await.started_nobody.unwrap().targets, None);
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("theirs"),
                    "peer",
                )
            })
            .await
            .unwrap();
        assert_eq!(said("e", None).await.started_nobody, None, "a peer reads");
    }

    #[tokio::test]
    async fn disc_create_takes_the_target_of_model_list() {
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO external_api_connections
                         (id, display_name, mention_alias, credential_slug, origin_preset, endpoint)
                     VALUES ('c', 'C', 'c', 'c', 'other', 'http://127.0.0.1:9')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        for (agent, expected) in [
            ("http:c", Some((AgentType::Custom, Some("c")))),
            ("agent:codex", Some((AgentType::Codex, None))),
            ("Codex", Some((AgentType::Codex, None))),
            ("http:gone", None),
            ("Nobody", None),
        ] {
            let body = serde_json::json!({"title": "Asked", "agent": agent});
            let Json(reply) = disc_create(
                State(state.clone()),
                None,
                Json(serde_json::from_value(body).unwrap()),
            )
            .await;
            let Some((kind, connection)) = expected else {
                assert!(reply.error.unwrap().contains("model_list"), "{agent}");
                continue;
            };
            let id = reply.data.expect(agent).disc_id;
            let disc = state
                .db
                .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &id))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(disc.agent, kind);
            assert_eq!(disc.connection_id.as_deref(), connection);
        }
    }

    #[tokio::test]
    #[serial]
    async fn joined_cli_report_does_not_restart_opencode_with_either_handoff_policy() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state.db.with_conn(|conn| {
            conn.execute(
                "UPDATE discussions SET agent='OpenCode', no_agent=0, agent_handoffs_disabled=1 WHERE id='d-lint'", [])?;
            crate::db::discussion_sessions::create_session(conn,"d-lint","Codex",Some("joined-session"),"peer")?;
            Ok(())
        }).await.unwrap();
        let reply = append_as(
            &state,
            vec![agent_msg("report", "Three repositories updated.")],
            Some("joined-session"),
        )
        .await;
        assert_eq!(reply.appended, 1);
        state.config.write().await.server.agent_handoffs_enabled = true;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions SET agent_handoffs_disabled=0 WHERE id='d-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let reply = append_as(
            &state,
            vec![agent_msg("report2", "@user Finished.")],
            Some("joined-session"),
        )
        .await;
        assert_eq!(reply.appended, 1);
        state
            .db
            .with_conn(|conn| {
                assert!(crate::db::disc_source::message_id_for_source_id(
                    conn, "d-lint", "report"
                )?
                .is_some());
                assert!(
                    crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?
                        .is_none()
                );
                assert!(!conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id='d-lint'",
                    [],
                    |row| row.get::<_, bool>(0)
                )?);
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    #[serial]
    async fn targeted_live_peer_append_commits_a_durable_native_dispatch() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions SET no_agent = 0 WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut message = agent_msg("s-durable", "@claude relisez cette réponse");
        message.targets = vec![MessageTarget::discussion_agent(AgentType::ClaudeCode)];
        append_as(&state, vec![message], Some("joined-session")).await;

        let (job, awaiting) = state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd-lint'",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                Ok((job, awaiting))
            })
            .await
            .unwrap();
        let job = job.expect("peer turn must own a durable native response");
        assert_eq!(
            job.status,
            crate::db::agent_dispatch::DispatchStatus::Pending
        );
        assert!(awaiting);
    }

    /// KT-2515 — a peer turn naming two connection agents queued one dispatch:
    /// both shared the key `peer:{message}:Custom`. A burst to one connection
    /// still folds into its waiting wake.
    #[tokio::test]
    #[serial]
    async fn a_peer_turn_wakes_each_connection_agent_it_names_once() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions SET no_agent = 0 WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "peer",
                )?;
                for id in ["router-a", "router-b"] {
                    let now = chrono::Utc::now();
                    crate::db::external_api_connections::insert(
                        conn,
                        &ExternalApiConnection {
                            id: id.into(),
                            display_name: id.into(),
                            mention_alias: id.into(),
                            endpoint: Some("https://api.example.test".into()),
                            credential_slug: format!("credential-{id}"),
                            origin_preset: ExternalApiConnectionPreset::OpenRouter,
                            economy_model: None,
                            default_model: Some("model".into()),
                            reasoning_model: None,
                            created_at: now,
                            updated_at: now,
                            image_model: None,
                            video_model: None,
                            decision_model: None,
                            tools_enabled: None,
                            media_endpoint: None,
                        },
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let on = |id: &str| MessageTarget::agent(AgentType::Custom).with_connection(id);
        let turns = [
            ("s-both", vec![on("router-a"), on("router-b")]),
            ("s-a-again", vec![on("router-a")]),
            ("s-a-once-more", vec![on("router-a")]),
        ];
        for (source, targets) in turns {
            let mut message = agent_msg(source, "please review");
            message.targets = targets;
            append_as(&state, vec![message], Some("joined-session")).await;
        }

        let jobs = state
            .db
            .with_conn(|conn| {
                let mut statement = conn.prepare(
                    "SELECT agent_override_json, connection_id, status
                     FROM agent_dispatch_jobs WHERE discussion_id = 'd-lint' ORDER BY rowid",
                )?;
                let rows = statement.query_map([], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap();
        let pending_on = |id: &str| {
            (
                Some("\"Custom\"".to_string()),
                Some(id.to_string()),
                "Pending".to_string(),
            )
        };
        assert_eq!(jobs, vec![pending_on("router-a"), pending_on("router-b")]);
    }

    #[tokio::test]
    #[serial]
    async fn native_mcp_append_with_an_unjoined_session_never_restarts_the_principal() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions SET no_agent = 0, agent = 'Codex' WHERE id = 'd-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // Native MCP bridges have a runtime session id without a disc_join.
        let receipt = append_as(
            &state,
            vec![agent_msg("native-tool-post", "MCP write succeeded")],
            Some("native-runtime-session"),
        )
        .await;
        let retry = append_as(
            &state,
            vec![agent_msg("native-tool-post", "MCP write succeeded")],
            Some("native-runtime-session"),
        )
        .await;
        assert_eq!(receipt.appended, 1);
        assert_eq!(retry.appended, 0);
        state
            .db
            .with_read_conn(|conn| {
                let messages = crate::db::discussions::list_messages(conn, "d-lint")?;
                assert_eq!(messages.len(), 1);
                assert_eq!(messages[0].content, "MCP write succeeded");
                assert!(crate::db::discussions::message_cli_author_target(
                    conn,
                    "d-lint",
                    &messages[0].id,
                )?
                .is_none());
                assert!(
                    crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?
                        .is_none(),
                    "a native runner's own tool post must not queue another answer"
                );
                Ok(())
            })
            .await
            .unwrap();
    }

    /// KT-1151 — the judge room: a human turn targets OpenCode (principal),
    /// Codex and Ollama. OpenCode's job is running; the other two are queued on
    /// the same root turn. Returns OpenCode's job id.
    async fn judge_room(state: &crate::AppState) -> String {
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "UPDATE discussions SET no_agent = 0, agent = 'OpenCode',
                            next_message_seq = 2
                     WHERE id = 'd-lint'",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order, received_at)
                     VALUES ('root', 'd-lint', 'User',
                             '@opencode juge les blagues de @codex et @ollama', ?1, 1, ?1)",
                    [&now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "root",
                    &[
                        MessageTarget::discussion_agent(AgentType::OpenCode),
                        MessageTarget::agent(AgentType::Codex),
                        MessageTarget::agent(AgentType::Ollama),
                    ],
                )?;
                for (id, agent) in [
                    ("job-judge", None),
                    ("job-codex", Some(AgentType::Codex)),
                    ("job-ollama", Some(AgentType::Ollama)),
                ] {
                    crate::db::agent_dispatch::enqueue(
                        conn,
                        crate::db::agent_dispatch::NewAgentDispatchJob {
                            id,
                            discussion_id: "d-lint",
                            trigger_message_id: "root",
                            trigger_sort_order: 1,
                            dedupe_key: &format!("force:root:{id}"),
                            agent_override: agent.as_ref(),
                            chain_prompt_ids: &[],
                            batch_item: None,
                            group_id: None,
                            group_concurrency_limit: None,
                        },
                    )?;
                }
                crate::db::agent_dispatch::claim(conn, "job-judge")?.expect("the judge runs first");
                Ok(())
            })
            .await
            .unwrap();
        "job-judge".to_string()
    }

    /// `legacy` sends the pre-KT-116 one-shot `target_agent` instead of typed
    /// targets: both shapes must stay inside the runner's turn.
    async fn append_from_native_runner(
        state: &crate::AppState,
        room_agent: Option<RoomAgentAppendContext>,
        legacy: bool,
    ) {
        let mut message = agent_msg("judge-mcp-post", "@codex et @ollama déposez une blague");
        message.agent_type = Some(AgentType::OpenCode);
        if legacy {
            message.target_agent = Some(AgentType::Codex);
        } else {
            message.targets = vec![
                MessageTarget::agent(AgentType::Codex),
                MessageTarget::agent(AgentType::Ollama),
            ];
        }
        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![message],
                session_id: Some("opencode-runtime-session".into()),
                since_sort_order: None,
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent,
            }),
        )
        .await;
        assert_eq!(response.0.data.expect("append succeeds").appended, 1);
    }

    /// (job count, reply_to, agent_dispatch_job_id, native targets) of the post.
    async fn judge_post_state(
        state: &crate::AppState,
    ) -> (i64, Option<String>, Option<String>, Vec<AgentType>) {
        state
            .db
            .with_read_conn(|conn| {
                let jobs = conn.query_row(
                    "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE discussion_id = 'd-lint'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?;
                let (id, reply_to, job_id) = conn.query_row(
                    "SELECT id, reply_to_message_id, agent_dispatch_job_id FROM messages
                     WHERE source_msg_id = 'judge-mcp-post'",
                    [],
                    |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?)),
                )?;
                let native_targets = crate::db::discussions::list_message_targets(conn, &id)?
                    .into_iter()
                    .filter(|target| target.kind != MessageTargetKind::Cli)
                    .map(|target| target.agent_type)
                    .collect();
                Ok((jobs, reply_to, job_id, native_targets))
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    #[serial]
    async fn a_native_runner_post_joins_its_turn_without_restarting_scheduled_agents() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        for legacy in [false, true] {
            let (state, _tmp) = lint_state(false).await;
            let job_id = judge_room(&state).await;

            append_from_native_runner(
                &state,
                Some(RoomAgentAppendContext {
                    discussion_id: "d-lint".into(),
                    agent_type: "OpenCode".into(),
                    dispatch_job_id: job_id.clone(),
                    source_message_id: "root".into(),
                }),
                legacy,
            )
            .await;

            let (jobs, reply_to, stamped, native_targets) = judge_post_state(&state).await;
            assert_eq!(
                jobs, 3,
                "legacy={legacy}: Codex and Ollama already own a job"
            );
            assert_eq!(
                reply_to.as_deref(),
                Some("root"),
                "the post joins the root turn"
            );
            assert_eq!(stamped.as_deref(), Some(job_id.as_str()));
            assert!(
                !native_targets.contains(&AgentType::Codex)
                    && !native_targets.contains(&AgentType::Ollama),
                "legacy={legacy}: no stored native target without its job: {native_targets:?}"
            );
        }
    }

    /// The control: a context that does not match the running job carries no
    /// authority, so the append keeps the historical peer routing.
    #[tokio::test]
    #[serial]
    async fn an_unverified_runner_context_keeps_the_peer_routing() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        for forged in [
            None,
            Some(RoomAgentAppendContext {
                discussion_id: "d-lint".into(),
                agent_type: "OpenCode".into(),
                dispatch_job_id: "job-judge".into(),
                source_message_id: "not-the-trigger".into(),
            }),
            Some(RoomAgentAppendContext {
                discussion_id: "d-lint".into(),
                agent_type: "OpenCode".into(),
                dispatch_job_id: "job-codex".into(),
                source_message_id: "root".into(),
            }),
        ] {
            let (state, _tmp) = lint_state(false).await;
            judge_room(&state).await;
            append_from_native_runner(&state, forged, false).await;
            let (jobs, reply_to, stamped, _) = judge_post_state(&state).await;
            assert_eq!(jobs, 5, "unverified: the mentions still dispatch");
            assert_eq!(reply_to, None);
            assert_eq!(stamped, None);
        }
    }

    // KT-1171 — which reply_to a native runner's plain MCP post is stored with.

    fn judge_context(discussion_id: &str, job_id: &str, trigger: &str) -> RoomAgentAppendContext {
        RoomAgentAppendContext {
            discussion_id: discussion_id.into(),
            agent_type: "OpenCode".into(),
            dispatch_job_id: job_id.into(),
            source_message_id: trigger.into(),
        }
    }

    /// A mention-free OpenCode post; returns its stored reply_to.
    async fn native_post_reply_to(
        state: &crate::AppState,
        room_agent: Option<RoomAgentAppendContext>,
        explicit_reply_to: Option<&str>,
    ) -> Option<String> {
        let mut message = agent_msg("judge-plain-post", "Audience ouverte.");
        message.agent_type = Some(AgentType::OpenCode);
        message.reply_to_message_id = explicit_reply_to.map(str::to_owned);
        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![message],
                session_id: Some("opencode-runtime-session".into()),
                since_sort_order: None,
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent,
            }),
        )
        .await;
        assert_eq!(response.0.data.expect("append succeeds").appended, 1);
        state
            .db
            .with_read_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT reply_to_message_id FROM messages
                     WHERE source_msg_id = 'judge-plain-post'",
                    [],
                    |row| row.get::<_, Option<String>>(0),
                )?)
            })
            .await
            .unwrap()
    }

    /// KT-1201 — the native runner writes `@claude` (the bridge sends a
    /// punctual target). Returns (job count, the post's targets).
    async fn native_runner_claude_post(
        state: &crate::AppState,
        job_id: &str,
    ) -> (i64, Vec<MessageTarget>) {
        let mut message = agent_msg("judge-claude-post", "@claude relis ce verdict");
        message.agent_type = Some(AgentType::OpenCode);
        message.targets = vec![MessageTarget::agent(AgentType::ClaudeCode)];
        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: "d-lint".into(),
                messages: vec![message],
                session_id: Some("opencode-runtime-session".into()),
                since_sort_order: None,
                session_credential: None,
                publication_grant: None,
                publication_proof: None,
                room_agent: Some(judge_context("d-lint", job_id, "root")),
            }),
        )
        .await;
        assert_eq!(response.0.data.expect("append succeeds").appended, 1);
        state
            .db
            .with_read_conn(|conn| {
                let jobs = conn.query_row(
                    "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE discussion_id = 'd-lint'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?;
                let id: String = conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'judge-claude-post'",
                    [],
                    |row| row.get(0),
                )?;
                Ok((
                    jobs,
                    crate::db::discussions::list_message_targets(conn, &id)?,
                ))
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    #[serial]
    async fn a_native_runner_short_alias_reaches_the_only_joined_cli_of_that_provider() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let job_id = judge_room(&state).await;
        let cli = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "ClaudeCode",
                    Some("claude-joined"),
                    "peer",
                )
            })
            .await
            .unwrap();

        let (jobs, targets) = native_runner_claude_post(&state, &job_id).await;
        assert_eq!(jobs, 3, "no punctual Claude is spawned in place of the CLI");
        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::ClaudeCode, cli)]
        );
    }

    #[tokio::test]
    #[serial]
    async fn a_native_runner_short_alias_spawns_when_no_cli_of_that_provider_is_joined() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let job_id = judge_room(&state).await;

        let (jobs, targets) = native_runner_claude_post(&state, &job_id).await;
        assert_eq!(jobs, 4);
        assert_eq!(targets, vec![MessageTarget::agent(AgentType::ClaudeCode)]);
    }

    #[tokio::test]
    #[serial]
    async fn a_native_runner_post_inherits_its_job_trigger_as_reply_to() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let job_id = judge_room(&state).await;
        let reply_to =
            native_post_reply_to(&state, Some(judge_context("d-lint", &job_id, "root")), None)
                .await;
        assert_eq!(reply_to.as_deref(), Some("root"));
    }

    #[tokio::test]
    #[serial]
    async fn an_explicit_reply_to_wins_over_the_job_trigger() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let job_id = judge_room(&state).await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                      received_at, reply_to_message_id)
                     VALUES ('codex-joke', 'd-lint', 'Agent', 'une blague', 'Codex', ?1, 2, ?1,
                             'root')",
                    [&now],
                )?;
                conn.execute(
                    "UPDATE discussions SET next_message_seq = 3 WHERE id = 'd-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let reply_to = native_post_reply_to(
            &state,
            Some(judge_context("d-lint", &job_id, "root")),
            Some("codex-joke"),
        )
        .await;
        assert_eq!(reply_to.as_deref(), Some("codex-joke"));
    }

    #[tokio::test]
    #[serial]
    async fn no_running_job_means_no_inherited_reply_to() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        for status in ["Completed", "Failed", "Cancelled", "Pending"] {
            let (state, _tmp) = lint_state(false).await;
            let job_id = judge_room(&state).await;
            state
                .db
                .with_conn(move |conn| {
                    conn.execute(
                        "UPDATE agent_dispatch_jobs SET status = ?1 WHERE id = 'job-judge'",
                        [status],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let reply_to =
                native_post_reply_to(&state, Some(judge_context("d-lint", &job_id, "root")), None)
                    .await;
            assert_eq!(reply_to, None, "status {status}: no running turn");
        }
        let (state, _tmp) = lint_state(false).await;
        judge_room(&state).await;
        let reply_to = native_post_reply_to(
            &state,
            Some(judge_context("d-lint", "job-missing", "root")),
            None,
        )
        .await;
        assert_eq!(reply_to, None, "an unknown job carries no turn");
    }

    #[tokio::test]
    #[serial]
    async fn a_job_of_another_discussion_never_lends_its_trigger() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        judge_room(&state).await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO discussions (id, title, agent, language, participants_json,
                     created_at, updated_at, message_count, workspace_mode, no_agent,
                     next_message_seq)
                     VALUES ('d-other', 'O', 'OpenCode', 'fr', '[]', datetime('now'),
                             datetime('now'), 1, 'Direct', 0, 2)",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order, received_at)
                     VALUES ('root-other', 'd-other', 'User', '@opencode ailleurs', ?1, 1, ?1)",
                    [&now],
                )?;
                crate::db::agent_dispatch::enqueue(
                    conn,
                    crate::db::agent_dispatch::NewAgentDispatchJob {
                        id: "job-other",
                        discussion_id: "d-other",
                        trigger_message_id: "root-other",
                        trigger_sort_order: 1,
                        dedupe_key: "force:root-other:job-other",
                        agent_override: None,
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                crate::db::agent_dispatch::claim(conn, "job-other")?.expect("it runs");
                Ok(())
            })
            .await
            .unwrap();
        // Another room's job, named honestly or claimed for this room, and a
        // context naming another room: none carries a turn here.
        for context in [
            judge_context("d-other", "job-other", "root-other"),
            judge_context("d-lint", "job-other", "root-other"),
            judge_context("d-other", "job-judge", "root"),
        ] {
            let reply_to = native_post_reply_to(&state, Some(context), None).await;
            assert_eq!(reply_to, None);
            state
                .db
                .with_conn(|conn| {
                    conn.execute(
                        "DELETE FROM messages WHERE source_msg_id = 'judge-plain-post'",
                        [],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    #[serial]
    async fn a_joined_cli_session_never_inherits_a_job_trigger() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let job_id = judge_room(&state).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "OpenCode",
                    Some("opencode-runtime-session"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let reply_to =
            native_post_reply_to(&state, Some(judge_context("d-lint", &job_id, "root")), None)
                .await;
        assert_eq!(reply_to, None, "a joined CLI is not the job's runner");
    }

    /// The point of the inheritance: the other agents of the turn see the post
    /// in their frozen view of the trigger (KT-1153).
    #[tokio::test]
    #[serial]
    async fn an_inherited_post_shows_in_the_frozen_thread_view() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let job_id = judge_room(&state).await;
        native_post_reply_to(&state, Some(judge_context("d-lint", &job_id, "root")), None).await;
        let disc = state
            .db
            .with_read_conn(|conn| crate::db::discussions::get_discussion(conn, "d-lint"))
            .await
            .unwrap()
            .expect("room exists");
        let view =
            crate::api::discussions::streaming::discussion_at_dispatch_trigger(&disc, Some("root"));
        assert!(
            view.messages
                .iter()
                .any(|message| message.content == "Audience ouverte."),
            "the judge's post is in the turn's thread"
        );
    }

    #[tokio::test]
    #[serial]
    async fn unjoined_native_mcp_agent_can_still_address_an_explicit_responder() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        for typed in [false, true] {
            let (state, _tmp) = lint_state(false).await;
            state
                .db
                .with_conn(|conn| {
                    conn.execute(
                        "UPDATE discussions SET no_agent = 0 WHERE id = 'd-lint'",
                        [],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let mut message = agent_msg("explicit-native-target", "Ollama, confirm this result");
            if typed {
                message.targets = vec![MessageTarget::agent(AgentType::Ollama)];
            } else {
                message.target_agent = Some(AgentType::Ollama);
            }
            append_as(&state, vec![message], Some("native-runtime-session")).await;
            let job = state
                .db
                .with_read_conn(|conn| {
                    crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")
                })
                .await
                .unwrap()
                .expect("an explicit addressee still receives a durable job");
            assert_eq!(job.agent_override, Some(AgentType::Ollama));
        }
    }

    #[tokio::test]
    #[serial]
    async fn live_native_agent_session_prevents_a_duplicate_dispatch() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'Codex'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "reading",
                    300,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        append_as(
            &state,
            vec![agent_msg(
                "same-agent-turn",
                "réponse du Codex déjà connecté",
            )],
            Some("joined-session"),
        )
        .await;

        let (job, awaiting) = state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd-lint'",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                Ok((job, awaiting))
            })
            .await
            .unwrap();
        assert!(
            job.is_none(),
            "a live session of the native agent type already owns the reply"
        );
        assert!(!awaiting);
    }

    #[tokio::test]
    #[serial]
    async fn live_peer_mention_dispatches_targeted_agent_bypassing_native_gate() {
        // 0.9.2-G: a joined Codex peer mentions @ollama. Even though the native
        // principal (Codex) is live — which suppresses the NATIVE dispatch — the
        // structured target must still queue a durable one-shot for Ollama, or
        // the mentioned agent never answers (the peer→peer targeting gap).
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'Codex'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "reading",
                    300,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut msg = agent_msg("mention-ollama", "@ollama peux-tu confirmer ?");
        msg.target_agent = Some(AgentType::Ollama);
        append_as(&state, vec![msg], Some("joined-session")).await;

        let (job, awaiting) = state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd-lint'",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                Ok((job, awaiting))
            })
            .await
            .unwrap();
        let job = job.expect("a structured mention must own a durable targeted response");
        assert_eq!(
            job.status,
            crate::db::agent_dispatch::DispatchStatus::Pending
        );
        assert_eq!(
            job.agent_override,
            Some(AgentType::Ollama),
            "the durable job must target the mentioned agent, not the native principal"
        );
        assert!(awaiting);
    }

    #[tokio::test]
    #[serial]
    async fn typed_cli_target_is_durable_and_never_spawns_a_native_agent() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let cli_session_id = state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'ClaudeCode'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-author"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-exact"),
                    "peer",
                )
            })
            .await
            .unwrap();

        let mut msg = agent_msg("typed-exact-cli", "@codex-cli confirme");
        msg.agent_type = Some(AgentType::Vibe);
        msg.targets = vec![MessageTarget::cli(AgentType::Codex, cli_session_id)];
        append_as(&state, vec![msg], Some("vibe-author")).await;

        let (job, targets) = state
            .db
            .with_conn(move |conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let message_id = conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'typed-exact-cli'",
                    [],
                    |row| row.get::<_, String>(0),
                )?;
                let targets = crate::db::discussions::list_message_targets(conn, &message_id)?;
                Ok((job, targets))
            })
            .await
            .unwrap();
        assert!(job.is_none(), "an exact CLI owns its turn through polling");
        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::Codex, cli_session_id)]
        );
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_wakes_a_prose_mentioned_peer_and_excludes_the_author() {
        // KT-330 DoD-4(a): the `disc_append` authoring path resolves a bare
        // prose mention (no typed target — an older/plain-text bridge) into an
        // exact Cli target, and never routes the message back to its own author.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let peer = state
            .db
            .with_conn(|conn| {
                // Author: the Codex CLI that appends (@codex-cli).
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-author"),
                    "peer",
                )?;
                // Peer: a joined ClaudeCode CLI, mentionable as @claude-cli.
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "ClaudeCode",
                    Some("claude-peer"),
                    "peer",
                )
            })
            .await
            .unwrap();

        // Bold + inline code, the room's real corpus. The author names its OWN
        // alias too: the fallback must wake the peer from prose yet drop the
        // author from its own routing.
        let msg = agent_msg(
            "prose-cli-mention",
            "**@claude-cli** relis, et `@codex-cli` je continue.",
        );
        append_as(&state, vec![msg], Some("codex-author")).await;

        let targets = state
            .db
            .with_conn(move |conn| {
                let message_id = conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'prose-cli-mention'",
                    [],
                    |row| row.get::<_, String>(0),
                )?;
                crate::db::discussions::list_message_targets(conn, &message_id)
            })
            .await
            .unwrap();

        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::ClaudeCode, peer)],
            "a prose mention wakes the named joined peer, never the author itself"
        );
    }

    #[tokio::test]
    #[serial]
    async fn a_workflow_step_report_never_wakes_the_native_principal() {
        // KT-1253: a Codex room with a Claude workflow step joined by room_id.
        // Neither an ordinary CLI nor a workflow step owes a native reply by default.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "UPDATE discussions SET agent = 'Codex', no_agent = 0 WHERE id = 'd-lint'",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                     VALUES ('wf-1253', 'autoCode', '{}', '[]', ?1, ?1)",
                    [&now],
                )?;
                conn.execute(
                    "INSERT INTO workflow_runs (id, workflow_id, status, started_at)
                     VALUES ('run-1253', 'wf-1253', 'Running', ?1)",
                    [&now],
                )?;
                crate::db::workflow_step_rooms::begin_activity(
                    conn,
                    "run-1253",
                    "orchestrateur",
                    "orchestrateur",
                    "d-lint",
                    "ClaudeCode",
                )?;
                crate::db::workflow_step_rooms::join(
                    conn,
                    "run-1253",
                    "orchestrateur",
                    "d-lint",
                    "ClaudeCode",
                    "step-session",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "ClaudeCode",
                    Some("human-cli"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let jobs = |state: crate::AppState| async move {
            state
                .db
                .with_read_conn(|conn| {
                    Ok(conn.query_row(
                        "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE discussion_id = 'd-lint'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap()
        };

        let mut report = agent_msg("step-report", "Compte rendu : le plan est publié.");
        report.agent_type = Some(AgentType::ClaudeCode);
        append_as(&state, vec![report], Some("step-session")).await;
        assert_eq!(
            jobs(state.clone()).await,
            0,
            "an untargeted step report reaches the room without waking Codex"
        );

        let mut ask = agent_msg("step-asks-native", "Codex, relis ce plan.");
        ask.agent_type = Some(AgentType::ClaudeCode);
        ask.targets = vec![MessageTarget::discussion_agent(AgentType::Codex)];
        append_as(&state, vec![ask], Some("step-session")).await;
        assert_eq!(
            jobs(state.clone()).await,
            1,
            "a step that targets the native principal still wakes it"
        );

        // KT-1539 — a wake-up still waiting for the principal absorbs the next
        // one, so the first turn has to have run for the hand-back to need its own.
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE agent_dispatch_jobs SET status = 'Completed'
                     WHERE discussion_id = 'd-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut handback = agent_msg("human-cli-handback", "À vous pour la suite.");
        handback.agent_type = Some(AgentType::ClaudeCode);
        append_as(&state, vec![handback], Some("human-cli")).await;
        assert_eq!(
            jobs(state.clone()).await,
            1,
            "a joined CLI report also stays in the room without a second native turn"
        );
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_dedups_a_prose_mention_against_an_explicit_target() {
        // KT-330 DoD-4(a): the fallback is additive — when the same peer is
        // named by BOTH an explicit typed target and a prose alias, it is
        // persisted once, not duplicated.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let peer = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-author"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "ClaudeCode",
                    Some("claude-peer"),
                    "peer",
                )
            })
            .await
            .unwrap();

        let mut msg = agent_msg("dedup-cli-mention", "**@claude-cli** double-checké");
        msg.targets = vec![MessageTarget::cli(AgentType::ClaudeCode, peer)];
        append_as(&state, vec![msg], Some("codex-author")).await;

        let targets = state
            .db
            .with_conn(move |conn| {
                let message_id = conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'dedup-cli-mention'",
                    [],
                    |row| row.get::<_, String>(0),
                )?;
                crate::db::discussions::list_message_targets(conn, &message_id)
            })
            .await
            .unwrap();

        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::ClaudeCode, peer)],
            "an explicit target and a prose mention of the same session collapse to one"
        );
    }

    #[tokio::test]
    #[serial]
    async fn reply_to_routes_to_the_exact_cli_author_across_session_resume() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let (author_session, author_resume, responder_session) = state
            .db
            .with_conn(|conn| {
                let author = crate::db::discussion_sessions::join_disc_session_resumable(
                    conn,
                    "d-lint",
                    "Codex",
                    "codex-author-old",
                )?;
                let responder = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-responder"),
                    "peer",
                )?;
                Ok((author.session_pk, author.resume_token, responder))
            })
            .await
            .unwrap();

        append_as(
            &state,
            vec![agent_msg("exact-author", "message from exact Codex CLI")],
            Some("codex-author-old"),
        )
        .await;

        let original_message_id =
            state
                .db
                .with_conn(move |conn| {
                    let message_id = conn.query_row(
                        "SELECT id FROM messages WHERE source_msg_id = 'exact-author'",
                        [],
                        |row| row.get::<_, String>(0),
                    )?;
                    assert_eq!(
                        crate::db::discussions::message_cli_author_target(
                            conn,
                            "d-lint",
                            &message_id,
                        )?,
                        Some(MessageTarget::cli(AgentType::Codex, author_session))
                    );
                    let resumed = crate::db::discussion_sessions::resume_disc_session(
                        conn,
                        "Codex",
                        &author_resume,
                        "codex-author-reloaded",
                        None,
                    )?;
                    assert_eq!(
                        resumed.session_pk, author_session,
                        "a bridge reload must preserve the durable exact author identity"
                    );
                    Ok(message_id)
                })
                .await
                .unwrap();

        let mut reply = agent_msg("exact-reply", "reply from Vibe");
        reply.agent_type = Some(AgentType::Vibe);
        reply.reply_to_message_id = Some(original_message_id);
        append_as(&state, vec![reply], Some("vibe-responder")).await;

        let (targets, reply_author, job) = state
            .db
            .with_conn(move |conn| {
                let reply_message_id = conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'exact-reply'",
                    [],
                    |row| row.get::<_, String>(0),
                )?;
                Ok((
                    crate::db::discussions::list_message_targets(conn, &reply_message_id)?,
                    crate::db::discussions::message_cli_author_target(
                        conn,
                        "d-lint",
                        &reply_message_id,
                    )?,
                    crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?,
                ))
            })
            .await
            .unwrap();

        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::Codex, author_session)]
        );
        assert_eq!(
            reply_author,
            Some(MessageTarget::cli(AgentType::Vibe, responder_session))
        );
        assert!(
            job.is_none(),
            "replying to a CLI must never wake a same-provider native agent"
        );
    }

    #[tokio::test]
    #[serial]
    async fn explicit_target_overrides_the_reply_to_cli_author() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let explicit_session = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-original"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-responder"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-explicit"),
                    "peer",
                )
            })
            .await
            .unwrap();

        append_as(
            &state,
            vec![agent_msg("override-author", "original Codex CLI")],
            Some("codex-original"),
        )
        .await;
        let original_message_id = state
            .db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'override-author'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .map_err(anyhow::Error::from)
            })
            .await
            .unwrap();

        let mut reply = agent_msg("override-reply", "explicitly for another CLI");
        reply.agent_type = Some(AgentType::Vibe);
        reply.reply_to_message_id = Some(original_message_id);
        reply.targets = vec![MessageTarget::cli(AgentType::Codex, explicit_session)];
        append_as(&state, vec![reply], Some("vibe-responder")).await;

        let targets = state
            .db
            .with_conn(move |conn| {
                let reply_message_id = conn.query_row(
                    "SELECT id FROM messages WHERE source_msg_id = 'override-reply'",
                    [],
                    |row| row.get::<_, String>(0),
                )?;
                crate::db::discussions::list_message_targets(conn, &reply_message_id)
            })
            .await
            .unwrap();
        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::Codex, explicit_session)]
        );
    }

    #[tokio::test]
    #[serial]
    async fn reply_to_a_native_message_does_not_invent_a_cli_target() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-native-reply"),
                    "peer",
                )?;
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type,
                         timestamp, sort_order
                     ) VALUES (
                         'native-message', 'd-lint', 'Agent', 'native answer',
                         'Codex', datetime('now'), 1
                     )",
                    [],
                )?;
                conn.execute(
                    "UPDATE discussions
                     SET next_message_seq = 2, message_count = 1
                     WHERE id = 'd-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut reply = agent_msg("native-message-reply", "Vibe follows up");
        reply.agent_type = Some(AgentType::Vibe);
        reply.reply_to_message_id = Some("native-message".into());
        append_as(&state, vec![reply], Some("vibe-native-reply")).await;

        let targets = state
            .db
            .with_conn(|conn| {
                let reply_message_id = conn.query_row(
                    "SELECT id FROM messages
                     WHERE source_msg_id = 'native-message-reply'",
                    [],
                    |row| row.get::<_, String>(0),
                )?;
                crate::db::discussions::list_message_targets(conn, &reply_message_id)
            })
            .await
            .unwrap();
        assert!(
            targets.is_empty(),
            "a native author has no exact local CLI identity to infer"
        );
    }

    #[tokio::test]
    #[serial]
    async fn bulk_import_reply_to_never_infers_a_local_cli_target() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                let cli_session_id = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-local-author"),
                    "peer",
                )?;
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type,
                         timestamp, sort_order
                     ) VALUES (
                         'local-cli-message', 'd-lint', 'Agent', 'local answer',
                         'Codex', datetime('now'), 1
                     )",
                    [],
                )?;
                crate::db::discussions::set_message_cli_author(
                    conn,
                    "local-cli-message",
                    cli_session_id,
                )?;
                conn.execute(
                    "UPDATE discussions
                     SET next_message_seq = 2, message_count = 1
                     WHERE id = 'd-lint'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut first_imported = agent_msg("bulk-reply", "historical reply");
        first_imported.reply_to_message_id = Some("local-cli-message".into());
        append(
            &state,
            vec![
                first_imported,
                agent_msg("bulk-follow-up", "historical follow-up"),
            ],
        )
        .await;

        let imported = state
            .db
            .with_conn(|conn| {
                let mut statement = conn.prepare(
                    "SELECT id, target_agent
                     FROM messages
                     WHERE source_msg_id IN ('bulk-reply', 'bulk-follow-up')
                     ORDER BY sort_order",
                )?;
                let rows = statement
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let rows = rows
                    .into_iter()
                    .map(|(message_id, target_agent)| {
                        let targets =
                            crate::db::discussions::list_message_targets(conn, &message_id)?;
                        Ok((target_agent, targets))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .await
            .unwrap();

        assert_eq!(imported.len(), 2);
        assert!(imported
            .iter()
            .all(|(target_agent, targets)| target_agent.is_none() && targets.is_empty()));
    }

    #[tokio::test]
    #[serial]
    async fn typed_native_target_never_wakes_a_same_provider_cli_by_coincidence() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'ClaudeCode'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-author"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-cli"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut msg = agent_msg("typed-native-codex", "@codex confirme");
        msg.agent_type = Some(AgentType::Vibe);
        msg.targets = vec![MessageTarget::agent(AgentType::Codex)];
        append_as(&state, vec![msg], Some("vibe-author")).await;

        let job = state
            .db
            .with_conn(|conn| crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint"))
            .await
            .unwrap()
            .expect("the typed native identity must own a durable job");
        assert_eq!(job.agent_override, Some(AgentType::Codex));
    }

    #[tokio::test]
    #[serial]
    async fn live_peer_mention_does_not_spawn_duplicate_native_target() {
        // Regression (live room 0.9.2): Vibe mentioned @codex while a joined
        // Codex peer was actively watching. The targeted path bypassed every
        // liveness gate and spawned a second native Codex, producing two near-
        // identical replies. A live target owns the mention; no job is needed.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'ClaudeCode'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-session"),
                    "reading",
                    300,
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("codex-session"),
                    "listening",
                    300,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut msg = agent_msg("vibe-mentions-live-codex", "@codex peux-tu confirmer ?");
        msg.agent_type = Some(AgentType::Vibe);
        msg.target_agent = Some(AgentType::Codex);
        append_as(&state, vec![msg], Some("vibe-session")).await;

        let (job, awaiting) = state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd-lint'",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                Ok((job, awaiting))
            })
            .await
            .unwrap();
        assert!(
            job.is_none(),
            "the joined Codex peer owns @codex; a native Codex would duplicate it"
        );
        assert!(
            !awaiting,
            "no native response is owed while the peer is live"
        );

        // KT-58 — no dispatch job, but the addressee must still be recorded:
        // this is the common case in a populated room, and it is exactly when a
        // reader needs to see WHO is expected to answer.
        let stored = state
            .db
            .with_conn(|conn| crate::db::discussions::list_messages(conn, "d-lint"))
            .await
            .unwrap();
        let mention = stored
            .iter()
            .find(|m| m.source_msg_id.as_deref() == Some("vibe-mentions-live-codex"))
            .expect("the mention must be persisted");
        assert_eq!(
            mention.target_agent,
            Some(AgentType::Codex),
            "the addressee must survive even when a live peer owns the reply"
        );
    }

    #[tokio::test]
    #[serial]
    async fn expired_target_peer_falls_back_to_a_durable_targeted_dispatch() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'ClaudeCode'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-session"),
                    "reading",
                    300,
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("stale-codex-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("stale-codex-session"),
                    "listening",
                    -100,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut msg = agent_msg("vibe-mentions-stale-codex", "@codex peux-tu confirmer ?");
        msg.agent_type = Some(AgentType::Vibe);
        msg.target_agent = Some(AgentType::Codex);
        append_as(&state, vec![msg], Some("vibe-session")).await;

        let (job, sticky_target_count) = state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let sticky_target_count =
                    crate::db::discussion_sessions::count_live_participants_for_agent(
                        conn, "d-lint", "Codex",
                    )?;
                Ok((job, sticky_target_count))
            })
            .await
            .unwrap();
        let job = job.expect("an expired target peer must not swallow the turn");
        assert_eq!(job.agent_override, Some(AgentType::Codex));
        assert_eq!(
            sticky_target_count, 1,
            "routing freshness must not detach the stale participant"
        );
    }

    #[tokio::test]
    #[serial]
    async fn no_agent_room_never_spawns_an_absent_mentioned_agent() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 1, agent = 'ClaudeCode'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Vibe",
                    Some("vibe-session"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut msg = agent_msg("vibe-mentions-absent-codex", "@codex peux-tu confirmer ?");
        msg.agent_type = Some(AgentType::Vibe);
        msg.target_agent = Some(AgentType::Codex);
        append_as(&state, vec![msg], Some("vibe-session")).await;

        let (job, awaiting, stored_target) = state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint")?;
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd-lint'",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                let stored_target = crate::db::discussions::list_messages(conn, "d-lint")?
                    .into_iter()
                    .find(|message| {
                        message.source_msg_id.as_deref() == Some("vibe-mentions-absent-codex")
                    })
                    .and_then(|message| message.target_agent);
                Ok((job, awaiting, stored_target))
            })
            .await
            .unwrap();
        assert!(job.is_none(), "no-agent rooms never start native runners");
        assert!(!awaiting);
        assert_eq!(
            stored_target,
            Some(AgentType::Codex),
            "the intended addressee remains visible even without a dispatch"
        );
    }

    #[tokio::test]
    #[serial]
    async fn self_mention_does_not_dispatch() {
        // Anti-loop: an agent mentioning its own type is a no-op for targeting.
        // With the native principal (Codex) live, neither the targeted nor the
        // native path fires — so a self-mention never spawns a responder.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 0, agent = 'Codex'
                     WHERE id = 'd-lint'",
                    [],
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-lint",
                    "Codex",
                    Some("joined-session"),
                    "reading",
                    300,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let mut msg = agent_msg("self-mention", "@codex je me réponds ?");
        msg.target_agent = Some(AgentType::Codex);
        append_as(&state, vec![msg], Some("joined-session")).await;

        let job = state
            .db
            .with_conn(|conn| crate::db::agent_dispatch::find_active_for_discussion(conn, "d-lint"))
            .await
            .unwrap();
        assert!(
            job.is_none(),
            "a self-mention must not create a dispatch, and the live native session suppresses the native path"
        );
    }

    #[tokio::test]
    #[serial] // global anti-halluc mode cell
    async fn append_returns_the_real_sort_order_of_the_last_message() {
        // stab-1 — agents estimated their position (+1 per post) because the
        // response carried no sort_order; concurrent posters made the
        // estimate drift and long-polls silently skipped messages.
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;

        let first = append(&state, vec![agent_msg("s1", "un")]).await;
        let a = first.last_sort_order.expect("appended → position present");
        let first_message_id = first
            .last_message_id
            .clone()
            .expect("appended → durable message id present");

        let second = append(
            &state,
            vec![agent_msg("s2", "deux"), agent_msg("s3", "trois")],
        )
        .await;
        let b = second
            .last_sort_order
            .expect("batch → position of the LAST message");
        assert_eq!(b, a + 2, "two more rows after the first");

        // Pure duplicate: nothing appended → no position (the caller keeps
        // its previous marker).
        let dup = append(&state, vec![agent_msg("s3", "trois")]).await;
        assert_eq!(dup.skipped_as_duplicates, 1);
        assert!(dup.last_sort_order.is_none());
        assert_eq!(
            dup.last_message_id, second.last_message_id,
            "a duplicate retry must resolve the existing durable message id"
        );
        assert_ne!(
            first_message_id,
            dup.last_message_id.unwrap(),
            "the receipt must identify the source message addressed by this call"
        );
    }

    #[tokio::test]
    #[serial] // global anti-halluc mode cell
    async fn live_agent_append_with_fabricated_source_carries_lint() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("warn");
        let (state, _tmp) = lint_state(true).await;
        let out = append(
            &state,
            vec![agent_msg(
                "m1",
                "Confirmed the bug. [src: file: src/does-not-exist.rs:42]",
            )],
        )
        .await;
        assert_eq!(out.appended, 1, "insert is NEVER blocked");
        let lint = out
            .lint
            .expect("fabricated citation must produce a summary");
        assert!(lint.fabricated_count >= 1, "{lint:?}");
        // The stored message carries the full report (UI badge).
        let msg = state
            .db
            .with_conn(|conn| crate::db::discussions::list_messages(conn, "d-lint"))
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert!(msg.lint_report.is_some());
    }

    #[tokio::test]
    #[serial]
    async fn live_agent_append_with_valid_source_has_no_fabricated() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("warn");
        let (state, _tmp) = lint_state(true).await;
        let out = append(
            &state,
            vec![agent_msg("m1", "Verified. [src: file: src/real.rs:1]")],
        )
        .await;
        assert_eq!(out.appended, 1);
        if let Some(l) = out.lint {
            assert_eq!(
                l.fabricated_count, 0,
                "valid citation must not read as fabricated: {l:?}"
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn live_lint_locates_claims_and_citations_without_exposing_text() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("warn");
        let (state, tmp) = lint_state(true).await;
        let claim = "La fonction de cache se trouve dans le coeur du serveur résilient.";
        let good = "[src: file: src/real.rs:1]";
        let bad = format!("[src: file: {}/private-name.rs:23]", tmp.path().display());
        let clean = append(&state, vec![agent_msg("clean", good)]).await;
        assert!(clean.lint.is_none());

        let prose = format!("{good}\n  {claim}");
        let out = append(&state, vec![agent_msg("prose", &prose)]).await;
        assert_eq!(out.appended, 1);
        assert!(out.last_message_id.is_some());
        let lint = out.lint.unwrap();
        assert_eq!((lint.fabricated_count, lint.unsourced_count), (0, 1));
        assert!(!lint.note.contains("citation"));
        assert_eq!(lint.diagnostics.len(), 1);
        let diagnostic = &lint.diagnostics[0];
        assert_eq!(diagnostic.kind, "claim");
        assert_eq!((diagnostic.line, diagnostic.column), (Some(2), Some(3)));
        assert!(diagnostic.marker.is_none());

        for (id, prefix, claims) in [("only", good, 0), ("both", prose.as_str(), 1)] {
            let text = format!("{prefix}\nÉ🦀 {bad} {good}");
            let out = append(&state, vec![agent_msg(id, &text)]).await;
            assert_eq!(out.appended, 1);
            assert!(out.last_message_id.is_some());
            let lint = out.lint.unwrap();
            assert_eq!((lint.fabricated_count, lint.unsourced_count), (1, claims));
            assert_eq!(lint.diagnostics.len(), 1 + claims as usize);
            let citation = &lint.diagnostics[0];
            assert_eq!(citation.kind, "citation");
            assert_eq!(citation.marker, Some(2));
            assert_eq!(citation.line, Some(2 + claims as usize));
            assert_eq!(citation.column, Some(4));
            assert!(!citation.reason.is_empty());
            assert_eq!(lint.omitted_count, 0);
            let json = serde_json::to_string(&lint).unwrap();
            for private in [
                tmp.path().to_str().unwrap(),
                "private-name",
                "real.rs",
                "résilient",
                "fn real",
            ] {
                assert!(!json.contains(private), "{json}");
            }
        }
    }

    #[test]
    fn live_lint_bounds_receipt_and_reports_ambiguous_locations_as_unknown() {
        let claim = "The retry logic is implemented with an exponential backoff loop.";
        let text = format!("{claim}\n").repeat(40);
        let report = crate::core::anti_halluc::lint_assertions(&text);
        let lint = append_lint::summarize(&text, &report).unwrap();
        assert_eq!(lint.unsourced_count, 40);
        assert_eq!(lint.diagnostics.len(), 6);
        assert_eq!(lint.omitted_count, 34);
        assert!(lint
            .diagnostics
            .iter()
            .all(|d| d.line.is_none() && d.column.is_none()));
        assert!(!serde_json::to_string(&lint)
            .unwrap()
            .contains("exponential"));
    }

    #[tokio::test]
    async fn an_append_with_an_invalid_question_fence_returns_its_reason_to_the_author() {
        let (state, _tmp) = lint_state(true).await;
        let invalid = "```kronn-question\n{\"version\":1,\"key\":\"quota-policy\",\
            \"question\":\"Which ?\",\"options\":[{\"id\":\"a\",\"label\":\"A\"},\
            {\"id\":\"b\",\"label\":\"B\"}],\"recommended_option_ids\":[\"missing\"]}\n```";
        let out = append(&state, vec![agent_msg("m-invalid", invalid)]).await;
        assert_eq!(out.appended, 1, "the message itself is never refused");
        assert_eq!(out.invalid_cards.len(), 1, "{:?}", out.invalid_cards);
        assert_eq!(out.invalid_cards[0].key.as_deref(), Some("quota-policy"));
        assert!(
            out.invalid_cards[0]
                .reason
                .contains("recommended_option_ids"),
            "{:?}",
            out.invalid_cards[0]
        );
        let wire = serde_json::to_value(&out).unwrap();
        assert_eq!(wire["invalid_cards"][0]["key"], "quota-policy");

        let valid = "```kronn-question\n{\"version\":1,\"key\":\"fine\",\"question\":\"Which ?\",\
            \"options\":[{\"id\":\"a\",\"label\":\"A\"},{\"id\":\"b\",\"label\":\"B\"}]}\n```";
        let ok = append(&state, vec![agent_msg("m-valid", valid)]).await;
        assert!(ok.invalid_cards.is_empty());
        assert!(
            serde_json::to_value(&ok)
                .unwrap()
                .get("invalid_cards")
                .is_none(),
            "nothing to report: the field stays off the wire"
        );
    }

    #[tokio::test]
    #[serial]
    async fn bulk_import_and_user_messages_are_never_linted() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("warn");
        let (state, _tmp) = lint_state(true).await;
        // Bulk (2 messages) with a fabricated citation → no lint.
        let out = append(
            &state,
            vec![
                agent_msg("b1", "one [src: file: src/ghost.rs:1]"),
                agent_msg("b2", "two"),
            ],
        )
        .await;
        assert!(out.lint.is_none(), "bulk import must not lint");
        // Single USER message with a fabricated citation → no lint.
        let user = DiscAppendMessage {
            source_msg_id: "u1".into(),
            role: MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            content: "look at [src: file: src/ghost.rs:1]".into(),
            agent_type: None,
            targets: Vec::new(),
            target_agent: None,
            reply_to_message_id: None,
            expects_reply: None,
            ack: None,
        };
        let out = append(&state, vec![user]).await;
        assert!(out.lint.is_none(), "user messages must not lint");
    }

    #[tokio::test]
    #[serial]
    async fn projectless_disc_and_off_mode_skip_lint() {
        // Project-less disc: no roots → no lint, no false fabricated.
        let mode = crate::core::anti_halluc::ModeOverride::set("warn");
        let (state, _tmp) = lint_state(false).await;
        let out = append(
            &state,
            vec![agent_msg("m1", "x [src: file: src/ghost.rs:1]")],
        )
        .await;
        assert!(out.lint.is_none(), "no project → no lint");
        // Mode off: bound project but lint disabled.
        mode.switch("off");
        let (state2, _tmp2) = lint_state(true).await;
        let out = append(
            &state2,
            vec![agent_msg("m1", "x [src: file: src/ghost.rs:1]")],
        )
        .await;
        assert!(out.lint.is_none(), "mode off → no lint");
    }

    #[tokio::test]
    async fn source_link_checks_identity_before_accessing_a_discussion() {
        let (state, _tmp) = lint_state(false).await;
        for (agent, code) in [
            (" ".to_string(), "source_session"),
            ("x".repeat(81), "source_length"),
        ] {
            let Json(reply) = disc_link(
                State(state.clone()),
                Json(DiscLinkRequest {
                    disc_id: "d-lint".into(),
                    source_agent: agent,
                    source_session_id: "local".into(),
                    force_reassign: false,
                }),
            )
            .await;
            assert_eq!(reply.error_code.as_deref(), Some(code));
            if code == "source_length" {
                assert_eq!(reply.error_params["agent"], "80");
                assert_eq!(reply.error_params["session"], "512");
            }
        }
    }

    #[test]
    fn disc_create_request_deserializes_with_optional_source_binding() {
        // Without source binding — pure local create.
        let minimal: DiscCreateRequest = serde_json::from_str(
            r#"{
            "title": "test",
            "agent": "ClaudeCode"
        }"#,
        )
        .expect("minimal create body must parse");
        assert_eq!(minimal.title, "test");
        assert!(minimal.source_agent.is_none());
        assert!(!minimal.no_agent);

        // With source binding — CLI-initiated import.
        let bound: DiscCreateRequest = serde_json::from_str(
            r#"{
            "title": "imported",
            "agent": "ClaudeCode",
            "source_agent": "ClaudeCode",
            "source_session_id": "abc-123"
        }"#,
        )
        .expect("bound create body must parse");
        assert_eq!(bound.source_agent.as_deref(), Some("ClaudeCode"));
        assert_eq!(bound.source_session_id.as_deref(), Some("abc-123"));
    }

    #[tokio::test]
    async fn disc_create_can_persist_a_no_agent_room() {
        use std::sync::Arc;
        use tokio::sync::RwLock;

        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let config = Arc::new(RwLock::new(crate::core::config::default_config()));
        let state = crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);

        let response = disc_create(
            State(state.clone()),
            None,
            Json(DiscCreateRequest {
                title: "Peer-only room".into(),
                agent: AskedAgent::Type(AgentType::Codex),
                language: Some("fr".into()),
                project_id: None,
                source_agent: None,
                source_session_id: None,
                no_agent: true,
                model: None,
            }),
        )
        .await;
        let created = response.0.data.expect("room creation succeeds");
        let disc_id = created.disc_id;

        let is_no_agent = state
            .db
            .with_conn(move |conn| crate::db::discussions::disc_is_no_agent(conn, &disc_id))
            .await
            .unwrap();
        assert!(
            is_no_agent,
            "a peer-only room must never wake the persisted placeholder agent"
        );
    }

    #[test]
    fn disc_append_requires_source_msg_id_per_entry() {
        // The dedup pass depends on `source_msg_id` being present —
        // missing it is a programmer error, not a runtime fallback.
        // serde_json refuses to deserialize without it.
        let bad = serde_json::from_str::<DiscAppendMessage>(
            r#"{
            "role": "User",
            "content": "no id"
        }"#,
        );
        assert!(
            bad.is_err(),
            "missing source_msg_id must fail deser (dedup invariant)"
        );
    }

    #[test]
    fn disc_append_target_agent_is_optional_and_typed() {
        let without_target = serde_json::from_str::<DiscAppendMessage>(
            r#"{
                "source_msg_id": "source-1",
                "role": "Agent",
                "content": "plain peer message",
                "agent_type": "Codex"
            }"#,
        )
        .unwrap();
        assert_eq!(without_target.target_agent, None);
        assert!(without_target.targets.is_empty());

        let targeted = serde_json::from_str::<DiscAppendMessage>(
            r#"{
                "source_msg_id": "source-2",
                "role": "Agent",
                "content": "@ollama continue",
                "agent_type": "ClaudeCode",
                "target_agent": "Ollama"
            }"#,
        )
        .unwrap();
        assert_eq!(targeted.target_agent, Some(AgentType::Ollama));

        let typed = serde_json::from_str::<DiscAppendMessage>(
            r#"{
                "source_msg_id": "source-3",
                "role": "Agent",
                "content": "@codex-cli réponds",
                "agent_type": "ClaudeCode",
                "targets": [{
                    "kind": "cli",
                    "agent_type": "Codex",
                    "cli_session_id": 42
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(
            typed.targets,
            vec![MessageTarget::cli(AgentType::Codex, 42)]
        );
    }

    #[test]
    fn only_a_fresh_live_peer_turn_can_notify_a_native_target() {
        assert!(is_live_peer_turn(true, Some("joined-session"), 1));
        assert!(
            !is_live_peer_turn(true, None, 1),
            "historical imports have no live session"
        );
        assert!(
            !is_live_peer_turn(false, Some("joined-session"), 1),
            "User/System appends do not wake the native principal"
        );
        assert!(
            !is_live_peer_turn(true, Some("joined-session"), 0),
            "a duplicate append must not retrigger a reply"
        );
        assert!(
            !is_live_peer_turn(true, Some("joined-session"), 2),
            "bulk transcript imports are not live turns"
        );
    }

    // KT-619 — `publisher_for_author`'s own unit tests (in
    // `db::discussion_important::tests`) cover `Some(worker)` called
    // directly; they cannot see the resolution `disc_append` itself performs
    // (or fails to). These exercise the real handler end to end so a
    // spoofed/omitted identity is refused here, not just in the helper.

    const IMPORTANT_PARENT: &str = "d-lint";
    const IMPORTANT_CHILD: &str = "d-lint-child";
    const IMPORTANT_WORKER_SESSION: &str = "important-worker-session";
    const IMPORTANT_WORKER_SECRET: &str = "kr-resume-important-worker";
    const IMPORTANT_ORCH_SESSION: &str = "orchestrator-session";
    const IMPORTANT_ORCH_SECRET: &str = "kr-resume-orchestrator";

    /// Give an existing session the resume credential its bridge would hold.
    async fn hold_credential(state: &crate::AppState, session_id: &str, secret: &str) {
        let session_id = session_id.to_string();
        let hash = crate::db::discussion_sessions::sha256_hex(secret);
        state
            .db
            .with_conn(move |conn| {
                let updated = conn.execute(
                    "UPDATE discussion_sessions SET resume_token_hash = ?2 WHERE session_id = ?1",
                    rusqlite::params![session_id, hash],
                )?;
                assert_eq!(updated, 1, "fixture must target exactly one session");
                Ok(())
            })
            .await
            .unwrap();
    }

    /// Give `child` a `task_executions` row anchored at `parent`, and park a
    /// worker CLI session inside `child` — the way a real delegation does.
    async fn execution_room(state: &crate::AppState, parent: &str, child: &str) {
        let parent = parent.to_string();
        let child = child.to_string();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO discussions (id, title, agent, created_at, updated_at) \
                     VALUES (?1, ?1, 'ClaudeCode', datetime('now'), datetime('now'))",
                    rusqlite::params![child],
                )?;
                conn.execute(
                    "INSERT INTO orchestration_runs (id, kind, discussion_id, created_at, updated_at) \
                     VALUES ('run', 'single_task', ?1, 'now', 'now')",
                    rusqlite::params![parent],
                )?;
                conn.execute(
                    "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at) \
                     VALUES ('task', 619, 'Important messages', 'now', 'now')",
                    [],
                )?;
                let worker = crate::db::discussion_sessions::create_session(
                    conn,
                    &child,
                    "ClaudeCode",
                    Some(IMPORTANT_WORKER_SESSION),
                    "peer",
                )?;
                conn.execute(
                    "INSERT INTO task_executions (id, orchestration_run_id, task_id, \
                         parent_discussion_id, sub_discussion_id, status, worker_target_kind, \
                         worker_agent_type, worker_cli_session_id, created_at, updated_at) \
                     VALUES ('x','run','task',?1,?2,'Working','cli','ClaudeCode',?3,'now','now')",
                    rusqlite::params![parent, child, worker],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        // The worker's bridge holds a credential, like every real one does.
        hold_credential(state, IMPORTANT_WORKER_SESSION, IMPORTANT_WORKER_SECRET).await;
    }

    fn important_fence(dedup_key: &str) -> String {
        format!(
            "Decision made.\n\n```kronn-important\n{}\n```\n",
            serde_json::json!({
                "version": crate::db::discussion_important::IMPORTANT_SCHEMA_VERSION,
                "category": "decision",
                "dedup_key": dedup_key,
                "title": "Title",
                "highlight": "Highlight.",
                "impact": "Impact.",
                "action_required": { "required": false },
            })
        )
    }

    fn role_msg(
        id: &str,
        role: MessageRole,
        agent_type: Option<AgentType>,
        content: &str,
    ) -> DiscAppendMessage {
        DiscAppendMessage {
            source_msg_id: id.into(),
            role,
            channel: crate::models::MessageChannel::Main,
            content: content.into(),
            agent_type,
            targets: Vec::new(),
            target_agent: None,
            reply_to_message_id: None,
            expects_reply: None,
            ack: None,
        }
    }

    async fn important_card_count(state: &crate::AppState, disc_id: &str) -> u32 {
        let disc_id = disc_id.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::discussion_important::count(conn, &disc_id))
            .await
            .unwrap()
    }

    /// KT-619 — the path the authorisation fixtures never took, and the one a
    /// real CLI uses on every single append: a session id that actually
    /// resolves, so `insert_cli_message_with_targets_and_dispatches` runs.
    ///
    /// A SAVEPOINT wrapped around that call made every such append fail with
    /// "cannot start a transaction within a transaction". The suite stayed
    /// green because no test declared a resolvable session. This is that test.
    #[tokio::test]
    #[serial]
    async fn a_joined_cli_can_append_an_ordinary_message() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    IMPORTANT_PARENT,
                    "ClaudeCode",
                    Some(IMPORTANT_ORCH_SESSION),
                    "peer",
                )
            })
            .await
            .unwrap();

        // No fence at all: this is the ordinary turn, and it must not have been
        // made to depend on anything KT-619 added.
        let plain = append_as(
            &state,
            vec![agent_msg("m1", "just talking")],
            Some(IMPORTANT_ORCH_SESSION),
        )
        .await;
        assert_eq!(
            plain.appended, 1,
            "a joined CLI must still be able to speak"
        );

        // And with a fence, still through the CLI-author path. Since B3 that
        // needs a grant and its proof: the session credential proves which
        // session this is, and nothing about what it may publish.
        hold_credential(&state, IMPORTANT_ORCH_SESSION, IMPORTANT_ORCH_SECRET).await;
        let content = important_fence("kt-619.joined-cli");
        let (grant, proof) = granted(&state, &content).await;
        let carded = append_declaring_with_grant(
            &state,
            vec![agent_msg("m2", &content)],
            Some(IMPORTANT_ORCH_SESSION),
            Some(IMPORTANT_ORCH_SECRET),
            Some(&grant),
            Some(&proof),
        )
        .await;
        assert_eq!(carded.appended, 1);
        assert_eq!(carded.important.map(|i| i.published), Some(1));
    }

    // KT-2682 — exercise the HTTP shape, including retry and a partial refusal.
    #[tokio::test]
    #[serial]
    async fn one_reply_closes_several_peer_turns_for_its_session_only() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let (claude, sibling) = state
            .db
            .with_conn(|conn| {
                let join = crate::db::discussion_sessions::join_disc_session;
                Ok((
                    join(conn, "d-lint", "ClaudeCode", "first")?,
                    join(conn, "d-lint", "ClaudeCode", "second")?,
                ))
            })
            .await
            .unwrap();
        let mut ids = Vec::new();
        for id in ["one", "two", "three"] {
            let mut turn = agent_msg(id, id);
            turn.targets = vec![
                MessageTarget::cli(AgentType::ClaudeCode, claude),
                MessageTarget::cli(AgentType::ClaudeCode, sibling),
            ];
            ids.push(
                append_as(&state, vec![turn], Some("author"))
                    .await
                    .last_message_id
                    .unwrap(),
            );
        }
        let owed = |session| {
            state.db.with_conn(move |conn| {
                crate::api::disc_invite::open_addressed_turns(conn, "d-lint", session)
            })
        };
        assert_eq!(owed(claude).await.unwrap().total, 3);
        let reply = |session: &str, extra: &str| {
            let body = serde_json::from_value(serde_json::json!({
                "disc_id": "d-lint", "session_id": session, "messages": [{
                    "source_msg_id": "batch-answer", "role": "Agent", "agent_type": "ClaudeCode",
                    "content": "All three reviewed.", "reply_to_message_id": ids[0],
                    "ack": [ids[1], extra, ids[1], ids[0]]
                }]
            }))
            .unwrap();
            disc_append(axum::extract::State(state.clone()), Json(body))
        };
        assert!(!reply("first", "foreign").await.0.success);
        assert!(!reply("unknown", &ids[2]).await.0.success);
        assert_eq!(owed(claude).await.unwrap().total, 3);
        let first = reply("first", &ids[2]).await.0;
        assert!(first.success, "{:?}", first.error);
        let saved = first.data.unwrap();
        assert_eq!((saved.appended, saved.acknowledged), (1, Some(2)));
        assert_eq!(owed(claude).await.unwrap().total, 0);
        assert_eq!(owed(sibling).await.unwrap().total, 3);
        let retry = reply("first", &ids[2]).await.0.data.unwrap();
        assert_eq!(retry.skipped_as_duplicates, 1);
        assert_eq!(retry.appended, 0);
    }

    /// KT-2571 — `expects_reply: false` wakes and reaches the addressee like any
    /// other turn, says so, and is not owed. Left out, the turn is owed.
    #[tokio::test]
    #[serial]
    async fn a_message_expecting_no_reply_is_delivered_and_not_owed() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let (claude, codex) = state
            .db
            .with_conn(|conn| {
                let join = crate::db::discussion_sessions::join_disc_session;
                Ok((
                    join(conn, "d-lint", "ClaudeCode", "claude-news")?,
                    join(conn, "d-lint", "Codex", "codex-news")?,
                ))
            })
            .await
            .unwrap();
        let to_claude = |id: &str, expects_reply| DiscAppendMessage {
            targets: vec![MessageTarget::cli(AgentType::ClaudeCode, claude)],
            expects_reply,
            ..agent_msg(id, id)
        };
        for message in [
            to_claude("news", Some(false)),
            to_claude("review", None),
            to_claude("explicit", Some(true)),
        ] {
            append_as(&state, vec![message], Some("codex-news")).await;
        }
        let wait = crate::api::disc_invite::wait_for_peer(
            axum::extract::State(state.clone()),
            axum::extract::Path("d-lint".into()),
            axum::extract::Query(
                serde_json::from_value(serde_json::json!({
                    "since_sort_order": -1, "timeout_secs": 0,
                    "exclude_agent_type": "ClaudeCode", "session_id": "claude-news",
                }))
                .unwrap(),
            ),
        )
        .await
        .0
        .data
        .unwrap();
        let seen: Vec<_> = wait
            .messages
            .iter()
            .map(|m| {
                (
                    m.content.as_str(),
                    m.addressed_to_caller,
                    m.no_reply_expected,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("news", true, true),
                ("review", true, false),
                ("explicit", true, false)
            ]
        );
        let (owed, author) = state
            .db
            .with_conn(move |conn| {
                let owed = |session| {
                    crate::api::disc_invite::open_addressed_turns(conn, "d-lint", session)
                };
                Ok((owed(claude)?, owed(codex)?))
            })
            .await
            .unwrap();
        let owed: Vec<_> = owed
            .items
            .iter()
            .map(|turn| turn.excerpt.as_str())
            .collect();
        assert_eq!(owed, ["review", "explicit"]);
        assert_eq!(author.total, 0);
    }

    /// KT-619 — the card and its message share one transaction, so a failure
    /// after the message is written must leave neither behind.
    #[tokio::test]
    #[serial]
    async fn a_failed_card_takes_its_message_down_with_it() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    IMPORTANT_PARENT,
                    "ClaudeCode",
                    Some(IMPORTANT_ORCH_SESSION),
                    "peer",
                )
            })
            .await
            .unwrap();
        hold_credential(&state, IMPORTANT_ORCH_SESSION, IMPORTANT_ORCH_SECRET).await;
        let content = important_fence("kt-619.rollback");
        let (grant, proof) = granted(&state, &content).await;

        // Drop the table the card needs. The message insert succeeds, the card
        // insert cannot, and the whole turn must roll back rather than leave a
        // message whose fence silently produced nothing.
        state
            .db
            .with_conn(|conn| {
                conn.execute("DROP TABLE discussion_important_messages", [])?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: IMPORTANT_PARENT.into(),
                messages: vec![agent_msg("m1", &content)],
                session_id: Some(IMPORTANT_ORCH_SESSION.into()),
                since_sort_order: None,
                session_credential: Some(
                    serde_json::from_value(serde_json::json!(IMPORTANT_ORCH_SECRET)).unwrap(),
                ),
                publication_grant: Some(serde_json::from_value(serde_json::json!(grant)).unwrap()),
                publication_proof: Some(proof),
                room_agent: None,
            }),
        )
        .await;
        assert!(resp.0.data.is_none(), "the append must report failure");

        let orphan: i64 = state
            .db
            .with_conn(|conn| {
                Ok(
                    conn.query_row("SELECT COUNT(*) FROM messages WHERE id = 'm1'", [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .await
            .unwrap();
        assert_eq!(orphan, 0, "the message must roll back with the card");
    }

    /// KT-619 — rotating a SESSION credential changes nothing about publishing.
    ///
    /// This used to assert the opposite, and it was right until B3: publication
    /// hung off the session credential, so rotating it moved authority. It does
    /// not any more, and the test now guards against the two being coupled back
    /// together. Grant rotation is covered in `kt619_credential_routes`.
    #[tokio::test]
    #[serial]
    async fn rotating_a_session_credential_does_not_move_publication_authority() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    IMPORTANT_PARENT,
                    "ClaudeCode",
                    Some(IMPORTANT_ORCH_SESSION),
                    "peer",
                )
            })
            .await
            .unwrap();
        hold_credential(&state, IMPORTANT_ORCH_SESSION, IMPORTANT_ORCH_SECRET).await;

        // The pre-rotation session credential publishes nothing on its own.
        let alone = append_holding(
            &state,
            vec![agent_msg("m1", &important_fence("kt-619.session-only"))],
            Some(IMPORTANT_ORCH_SECRET),
        )
        .await;
        assert_eq!(alone.important.map(|i| i.published), Some(0));

        // Rotate it. A grant issued before still publishes afterwards, because
        // the two were never connected.
        let content = important_fence("kt-619.after-session-rotation");
        let (grant, proof) = granted(&state, &content).await;
        hold_credential(&state, IMPORTANT_ORCH_SESSION, "kr-resume-rotated-session").await;

        let after = append_declaring_with_grant(
            &state,
            vec![agent_msg("m2", &content)],
            None,
            Some("kr-resume-rotated-session"),
            Some(&grant),
            Some(&proof),
        )
        .await;
        assert_eq!(
            after.important.map(|i| i.published),
            Some(1),
            "a session rotation must not touch publication authority"
        );
    }

    /// KT-619 — a bridge whose binding file vanished between two appends sends
    /// no credential at all. It must lose the card and keep the message, and be
    /// told what to do — not be mistaken for an attacker.
    #[tokio::test]
    #[serial]
    async fn a_binding_lost_between_two_appends_keeps_the_message_and_says_so() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    IMPORTANT_PARENT,
                    "ClaudeCode",
                    Some(IMPORTANT_ORCH_SESSION),
                    "peer",
                )
            })
            .await
            .unwrap();
        hold_credential(&state, IMPORTANT_ORCH_SESSION, IMPORTANT_ORCH_SECRET).await;

        let content = important_fence("kt-619.with-binding");
        let (grant, proof) = granted(&state, &content).await;
        let first = append_declaring_with_grant(
            &state,
            vec![agent_msg("m1", &content)],
            None,
            Some(IMPORTANT_ORCH_SECRET),
            Some(&grant),
            Some(&proof),
        )
        .await;
        assert_eq!(first.important.map(|i| i.published), Some(1));

        // Binding file gone: the bridge still declares who it is, and can no
        // longer prove it.
        let after = append_declaring(
            &state,
            vec![agent_msg("m2", &important_fence("kt-619.binding-lost"))],
            Some(IMPORTANT_ORCH_SESSION),
            None,
        )
        .await;
        let ingest = after.important.expect("a refusal is reported, not dropped");
        assert_eq!(ingest.refused_unverified, 1);
        assert_eq!(ingest.refused_worker, 0);
        assert_eq!(after.appended, 1, "the message itself must survive");
        assert!(ingest.hint.is_some_and(|hint| hint.contains("Reload")));
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 1);
    }

    /// KT-619 — the credential must not reach a log or a test failure. This is
    /// the property, not the intention: `DiscAppendRequest` derives `Debug`, and
    /// one `tracing::warn!("{req:?}")` would otherwise print the secret.
    #[test]
    fn the_session_credential_never_prints_itself() {
        let request = DiscAppendRequest {
            disc_id: "d-lint".into(),
            messages: vec![],
            session_id: Some("visible-and-harmless".into()),
            since_sort_order: None,
            session_credential: Some(
                serde_json::from_value(serde_json::json!("kr-resume-super-secret")).unwrap(),
            ),
            publication_grant: Some(
                serde_json::from_value(serde_json::json!("kr-human-also-never-appears")).unwrap(),
            ),
            publication_proof: Some("proof-visible-and-harmless".into()),
            room_agent: None,
        };
        let printed = format!("{request:?}");
        assert!(
            !printed.contains("super-secret"),
            "the session credential leaked into Debug: {printed}"
        );
        assert!(
            !printed.contains("never-appears"),
            "the publication grant leaked into Debug: {printed}"
        );
        assert!(printed.contains("<redacted>"));
        // The declared id is not a secret and stays readable, which is what
        // makes a debug line useful at all.
        assert!(printed.contains("visible-and-harmless"));
    }

    /// KT-619 — the orchestrator publishes with a GRANT, not with its session.
    ///
    /// This test used to prove the opposite, and it was right about the code
    /// and wrong about the contract: a session is acquired by inviting and
    /// joining, which anybody local can do.
    #[tokio::test]
    #[serial]
    async fn disc_append_lets_a_granted_orchestrator_publish() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        let grant = state
            .db
            .with_conn(|conn| {
                let admin = crate::db::human_credentials::create_admin_secret(conn, "/p")?;
                let authority = crate::db::human_credentials::authorise_enrolment(conn, &admin)?
                    .expect("the admin secret authorises");
                let (_row, grant) = crate::db::human_credentials::enrol(
                    conn,
                    &authority,
                    crate::db::human_credentials::GrantRole::Orchestrator,
                    "principal",
                )?;
                Ok(grant.expose().to_string())
            })
            .await
            .unwrap();

        // The proof is issued over the exact body about to be posted.
        let content = important_fence("kt-619.granted");
        let grant_for_proof = grant.clone();
        let body_for_proof = content.clone();
        let proof = state
            .db
            .with_conn(move |conn| {
                Ok(crate::db::human_credentials::issue_proof(
                    conn,
                    &crate::db::human_credentials::Secret::new(grant_for_proof),
                    IMPORTANT_PARENT,
                    &body_for_proof,
                    chrono::Utc::now(),
                )
                .expect("the grant is live"))
            })
            .await
            .unwrap();

        // A grant is no longer enough on its own: publishing also requires
        // saying who you are, so an active worker cannot skip its own check by
        // leaving the session credential out.
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    IMPORTANT_PARENT,
                    "ClaudeCode",
                    Some(IMPORTANT_ORCH_SESSION),
                    "peer",
                )
            })
            .await
            .unwrap();
        hold_credential(&state, IMPORTANT_ORCH_SESSION, IMPORTANT_ORCH_SECRET).await;

        let response = disc_append(
            axum::extract::State(state.clone()),
            Json(DiscAppendRequest {
                disc_id: IMPORTANT_PARENT.into(),
                messages: vec![agent_msg("m1", &content)],
                session_id: None,
                since_sort_order: None,
                session_credential: Some(
                    serde_json::from_value(serde_json::json!(IMPORTANT_ORCH_SECRET)).unwrap(),
                ),
                publication_grant: Some(serde_json::from_value(serde_json::json!(grant)).unwrap()),
                publication_proof: Some(proof),
                room_agent: None,
            }),
        )
        .await;
        let data = response.0.data.expect("append succeeds");
        assert_eq!(data.important.map(|i| i.published), Some(1));
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 1);
    }

    /// KT-619 — the hole the review found, recorded rather than argued about.
    ///
    /// `session_id` arrives in the JSON body and nothing proves the caller owns
    /// it. A worker that reads an orchestrator's session id — they are visible
    /// in room metadata — can present it and publish. Resolving the row proves
    /// the row exists, never possession.
    ///
    /// Fixed: authority now comes from the credential the caller holds, so
    /// presenting an id proves nothing. The `#[ignore]` this carried while the
    /// hole was open is gone with the hole.
    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_a_worker_presenting_an_orchestrators_session_id() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        execution_room(&state, IMPORTANT_PARENT, IMPORTANT_CHILD).await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    IMPORTANT_PARENT,
                    "ClaudeCode",
                    Some(IMPORTANT_ORCH_SESSION),
                    "peer",
                )
            })
            .await
            .unwrap();
        hold_credential(&state, IMPORTANT_ORCH_SESSION, IMPORTANT_ORCH_SECRET).await;

        // The worker never sends its own credential. It sends the
        // orchestrator's session ID, which it did not have to steal — only read.
        let response = append_holding(
            &state,
            vec![agent_msg(
                "m1",
                &important_fence("kt-619.borrowed-identity"),
            )],
            Some(IMPORTANT_ORCH_SESSION),
        )
        .await;

        assert_eq!(
            response.important.map(|i| i.published),
            Some(0),
            "presenting an identity must not be the same as holding it"
        );

        // The ORIGINAL entry point: the public id in `session_id`, with no
        // credential at all. This is what used to publish, and it is the door
        // that must stay locked — testing only the new field would quietly
        // stop covering it.
        let declared = append_declaring(
            &state,
            vec![agent_msg("m2", &important_fence("kt-619.declared-id"))],
            Some(IMPORTANT_ORCH_SESSION),
            None,
        )
        .await;
        assert_eq!(declared.important.map(|i| i.published), Some(0));

        // And the same declaration backed by the worker's OWN credential: it
        // authenticates, so it is refused as a worker rather than as unknown —
        // the declared id buys it nothing either way.
        let borrowed = append_declaring(
            &state,
            vec![agent_msg(
                "m3",
                &important_fence("kt-619.declared-plus-own"),
            )],
            Some(IMPORTANT_ORCH_SESSION),
            Some(IMPORTANT_WORKER_SECRET),
        )
        .await;
        let ingest = borrowed.important.expect("a refusal is reported");
        assert_eq!(ingest.published, 0);
        assert_eq!(
            ingest.refused_worker, 1,
            "authenticated, and still a worker"
        );

        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_a_worker_claiming_the_user_role() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        execution_room(&state, IMPORTANT_PARENT, IMPORTANT_CHILD).await;

        // The payload bypass Codex flagged: a worker labels its own turn
        // `User` so the (buggy) fallback would read it as a human.
        let msg = role_msg(
            "m1",
            MessageRole::User,
            None,
            &important_fence("kt-619.user-bypass"),
        );
        let response = append_holding(&state, vec![msg], Some(IMPORTANT_WORKER_SECRET)).await;

        assert_eq!(response.important.map(|i| i.refused_worker), Some(1));
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_a_worker_claiming_the_system_role() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        execution_room(&state, IMPORTANT_PARENT, IMPORTANT_CHILD).await;

        let msg = role_msg(
            "m1",
            MessageRole::System,
            Some(AgentType::Codex),
            &important_fence("kt-619.system-bypass"),
        );
        let response = append_holding(&state, vec![msg], Some(IMPORTANT_WORKER_SECRET)).await;

        assert_eq!(response.important.map(|i| i.refused_worker), Some(1));
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_worker_fences_inside_a_bulk_import() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        execution_room(&state, IMPORTANT_PARENT, IMPORTANT_CHILD).await;

        // Two messages in one call is never a "single live Agent append", the
        // gate the old `author_cli_session_id` relied on — and must not read
        // as "no CLI session, trust the payload" for either one.
        let msgs = vec![
            agent_msg("m1", &important_fence("kt-619.bulk-1")),
            agent_msg("m2", &important_fence("kt-619.bulk-2")),
        ];
        append_holding(&state, msgs, Some(IMPORTANT_WORKER_SECRET)).await;

        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_when_the_session_id_is_missing() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;

        let response = append(
            &state,
            vec![agent_msg("m1", &important_fence("kt-619.no-session"))],
        )
        .await;

        let ingest = response
            .important
            .expect("a refusal is reported, not dropped");
        assert_eq!(ingest.refused_unverified, 1);
        assert_eq!(ingest.refused_worker, 0, "an old bridge is not an impostor");
        // The message still landed; only the card was refused, and the caller
        // is told what to do about it.
        assert_eq!(response.appended, 1);
        assert!(ingest.hint.is_some_and(|h| h.contains("Reload")));
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_when_the_session_id_does_not_resolve() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;

        let response = append_holding(
            &state,
            vec![agent_msg("m1", &important_fence("kt-619.bad-session"))],
            Some("kr-resume-no-such-session"),
        )
        .await;

        assert_eq!(
            response.important.map(|i| i.refused_unverified),
            Some(1),
            "a credential that authenticates nothing proves nothing"
        );
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }

    #[tokio::test]
    #[serial]
    async fn disc_append_refuses_a_worker_targeting_its_parent_room() {
        let _mode = crate::core::anti_halluc::ModeOverride::set("off");
        let (state, _tmp) = lint_state(false).await;
        execution_room(&state, IMPORTANT_PARENT, IMPORTANT_CHILD).await;

        // The route bypass: the worker's session lives in `IMPORTANT_CHILD`,
        // but it appends to `IMPORTANT_PARENT` (what `append_as` always
        // targets) instead of its own room. Resolution reads the session by
        // id alone, with no `disc_id` filter, so it is still found and refused.
        let response = append_holding(
            &state,
            vec![agent_msg("m1", &important_fence("kt-619.parent-bypass"))],
            Some(IMPORTANT_WORKER_SECRET),
        )
        .await;

        assert_eq!(response.important.map(|i| i.refused_worker), Some(1));
        assert_eq!(important_card_count(&state, IMPORTANT_PARENT).await, 0);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod load_other_window_tests {
    //! KT-193 DoD 4 — retrieval must stay targeted.
    //!
    //! The defect: an unqualified request returned the WHOLE discussion. On the
    //! real database that is 1 427 messages / 1 320 210 bytes — the re-read this
    //! release exists to stop.

    use super::*;

    #[test]
    fn a_negative_start_reads_the_last_n_visible_messages_in_one_call() {
        let window = |from: i64, to: Option<u32>, total| {
            let query: DiscLoadOtherQuery = serde_json::from_value(serde_json::json!({
                "disc_id": "d", "from": from, "to": to
            }))
            .unwrap();
            load_other_window(query.from, query.to, total)
        };
        assert_eq!(window(-3, None, 100), (97, 100));
        assert_eq!(window(-62, None, 100), (38, 100));
        assert_eq!(window(-5, Some(30), 100), (25, 30));
        assert_eq!(window(i64::MIN, None, 7), (0, 7));
        assert_eq!(window(-1, None, 0), (0, 0));
        assert_eq!(window(i64::from(u32::MAX), None, 4), (4, 4));
    }

    #[test]
    fn no_range_returns_the_most_recent_window_not_everything() {
        // THE fix. An unqualified ask is "show me where this got to".
        let (from, to) = load_other_window(None, None, 1_427);
        assert_eq!(to, 1_427);
        assert_eq!(from, 1_427 - LOAD_OTHER_DEFAULT_WINDOW);
        assert!(
            to - from <= LOAD_OTHER_DEFAULT_WINDOW,
            "an unqualified request still pulled {} messages",
            to - from
        );
    }

    #[test]
    fn an_explicit_range_is_honoured_as_given() {
        // Retrieval stays ON DEMAND: a caller who names a span owns its size,
        // even a large one. Silently shrinking it would break a legitimate
        // export.
        let (from, to) = load_other_window(Some(0), Some(1_000), 1_427);
        assert_eq!((from, to), (0, 1_000));
    }

    #[test]
    fn a_start_without_an_end_reads_forward_by_one_window() {
        let (from, to) = load_other_window(Some(100), None, 1_427);
        assert_eq!((from, to), (100, 100 + LOAD_OTHER_DEFAULT_WINDOW));
    }

    #[test]
    fn an_end_without_a_start_reads_backward_by_one_window() {
        let (from, to) = load_other_window(None, Some(100), 1_427);
        assert_eq!((from, to), (100 - LOAD_OTHER_DEFAULT_WINDOW, 100));
    }

    #[test]
    fn a_short_discussion_is_returned_whole() {
        // Below the window there is nothing to trim, and clamping to zero would
        // return an empty slice for a five-message thread.
        assert_eq!(load_other_window(None, None, 5), (0, 5));
    }

    #[test]
    fn an_empty_discussion_yields_an_empty_slice() {
        assert_eq!(load_other_window(None, None, 0), (0, 0));
    }

    #[test]
    fn a_range_beyond_the_end_is_clamped_not_rejected() {
        assert_eq!(load_other_window(Some(0), Some(9_999), 10), (0, 10));
    }

    #[test]
    fn a_reversed_range_is_swapped_rather_than_returning_nothing() {
        assert_eq!(load_other_window(Some(80), Some(20), 100), (20, 80));
    }

    #[test]
    fn an_end_below_the_window_does_not_underflow() {
        // `to - WINDOW` on a u32 would wrap to four billion and read the whole
        // discussion — the opposite of the fix.
        assert_eq!(load_other_window(None, Some(3), 100), (0, 3));
    }
}
