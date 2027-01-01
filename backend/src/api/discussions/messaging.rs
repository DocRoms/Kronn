// HTTP-facing endpoints that drive an agent: send_message (user
// types something → agent runs), run_agent (re-fire on existing
// thread), dismiss_partial (wipe a dangling boot-recovered partial),
// stop_agent (cancel a running agent via the cancel registry).
//
// All four either delegate to `super::streaming::make_agent_stream`
// or touch `state.cancel_registry` — they're the thin glue between
// the route layer and the streaming/runtime modules.

use std::convert::Infallible;

use anyhow::Context;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::sse::{Event, Sse},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;

use crate::models::*;
use crate::AppState;

use super::routing::{route_human_turn, DispatchRoute};
use super::streaming::make_agent_stream;
use super::{prompt_limit, SseStream};

/// A stream that says everything it has to say, then ends.
///
/// The frontend treats a stream that closes without a terminal event as an
/// interruption — a backend restart mid-reply — and that rule is what keeps a
/// partial answer from being thrown away. These streams end on purpose, so
/// they say so: `complete` is terminal for the client and read by nothing
/// else. Without it, every message in a room with joined CLIs, every human-only
/// room, every duplicate and every revision surfaced as a broken stream.
fn sse_events(mut events: Vec<Event>) -> Sse<SseStream> {
    events.push(Event::default().event("complete").data("{}"));
    let stream: SseStream = Box::pin(futures::stream::iter(
        events.into_iter().map(Ok::<_, Infallible>),
    ));
    Sse::new(stream)
}

fn accepted_event(
    message_id: &str,
    sort_order: i64,
    duplicate: bool,
    description_masked: Option<bool>,
) -> Event {
    let receipt = MessageAcceptedReceipt {
        message_id: message_id.to_string(),
        sort_order,
        duplicate,
        description_masked,
    };
    Event::default()
        .event("accepted")
        .data(serde_json::to_string(&receipt).unwrap_or_default())
}

fn same_target_identity(left: &MessageTarget, right: &MessageTarget) -> bool {
    left.kind == right.kind
        && left.agent_type == right.agent_type
        && left.connection_id == right.connection_id
        && left.cli_session_id == right.cli_session_id
}

/// Native responders represented by a message's typed targets.
///
/// `None` means the discussion's principal agent; `Some(agent)` is a
/// punctual native agent. Joined CLI identities are deliberately excluded:
/// `/run` may start local processes, but it must never impersonate a joined
/// CLI session. An entirely untargeted message keeps the legacy principal
/// fallback.
#[derive(Debug, Clone, PartialEq)]
struct NativeDispatchTarget {
    agent_override: Option<AgentType>,
    connection_id: Option<String>,
}

fn native_dispatch_agents_for_targets(
    targets: &[MessageTarget],
    // KT-545 — the discussion's sticky connection, used only when no
    // explicit target was persisted for this message (a plain reply with no
    // @mention). Without it, a Custom-connection discussion's ordinary
    // replies dispatch with no connection and fail.
    fallback_connection_id: Option<&str>,
) -> Vec<NativeDispatchTarget> {
    if targets.is_empty() {
        return vec![NativeDispatchTarget {
            agent_override: None,
            connection_id: fallback_connection_id.map(str::to_string),
        }];
    }

    let mut agents = Vec::new();
    for target in targets {
        let candidate = match target.kind {
            MessageTargetKind::DiscussionAgent => Some(NativeDispatchTarget {
                agent_override: None,
                connection_id: target.connection_id.clone(),
            }),
            MessageTargetKind::Agent => Some(NativeDispatchTarget {
                agent_override: Some(target.agent_type.clone()),
                connection_id: target.connection_id.clone(),
            }),
            MessageTargetKind::Cli => None,
        };
        if let Some(candidate) = candidate {
            if !agents.contains(&candidate) {
                agents.push(candidate);
            }
        }
    }
    agents
}

fn enqueue_dispatches_for_trigger(
    conn: &Connection,
    discussion_id: &str,
    trigger_message_id: &str,
    trigger_sort_order: i64,
    run_key: &str,
) -> anyhow::Result<Vec<crate::db::agent_dispatch::AgentDispatchJob>> {
    let targets = crate::db::discussions::list_message_targets(conn, trigger_message_id)?;
    let fallback_connection_id =
        crate::db::discussions::get_discussion_connection_id(conn, discussion_id)?;
    let dispatch_agents =
        native_dispatch_agents_for_targets(&targets, fallback_connection_id.as_deref());
    let mut jobs = Vec::with_capacity(dispatch_agents.len());
    for (position, dispatch_target) in dispatch_agents.iter().enumerate() {
        let job_id = Uuid::new_v4().to_string();
        let target_key = dispatch_target
            .agent_override
            .as_ref()
            .map(|agent| format!("{agent:?}"))
            .unwrap_or_else(|| "discussion-agent".to_string());
        let connection_key = dispatch_target
            .connection_id
            .as_deref()
            .unwrap_or("default");
        let dedupe_key = format!("force:{run_key}:{position}:{target_key}:{connection_key}");
        let job = crate::db::agent_dispatch::enqueue_with_connection(
            conn,
            crate::db::agent_dispatch::NewAgentDispatchJob {
                id: &job_id,
                discussion_id,
                trigger_message_id,
                trigger_sort_order,
                dedupe_key: &dedupe_key,
                agent_override: dispatch_target.agent_override.as_ref(),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
            dispatch_target.connection_id.as_deref(),
        )?;
        jobs.push(job);
    }
    Ok(jobs)
}

pub(crate) fn normalized_targets(
    targets: Vec<MessageTarget>,
    target_agents: Vec<AgentType>,
    legacy_target: Option<AgentType>,
) -> Vec<MessageTarget> {
    let mut targets = if !targets.is_empty() {
        targets
    } else if target_agents.is_empty() {
        legacy_target
            .into_iter()
            .map(MessageTarget::agent)
            .collect()
    } else {
        target_agents
            .into_iter()
            .map(MessageTarget::agent)
            .collect()
    };
    let mut deduped = Vec::with_capacity(targets.len());
    for target in targets.drain(..) {
        if !deduped
            .iter()
            .any(|existing| same_target_identity(existing, &target))
        {
            deduped.push(target);
        }
    }
    deduped
}

pub async fn canonical_targets(
    state: &AppState,
    discussion_id: &str,
    requested: Vec<MessageTarget>,
    target_all: bool,
) -> Result<Vec<MessageTarget>, String> {
    let did = discussion_id.to_string();
    let context = state
        .db
        .with_conn(move |conn| {
            let discussion = crate::db::discussions::get_discussion(conn, &did)?
                .ok_or_else(|| anyhow::anyhow!("discussion not found"))?;
            let sessions = crate::db::discussion_sessions::list_sessions(conn, &did, false)?;
            let connections = crate::db::external_api_connections::list(conn)?;
            let no_agent = crate::db::discussions::disc_is_no_agent(conn, &did)?;
            Ok((discussion, sessions, connections, no_agent))
        })
        .await
        .map_err(|error| error.to_string())?;
    let (discussion, sessions, connections, no_agent) = context;

    // A room whose native agent is off still has readers: the sessions joined
    // to it. Without this, an ordinary turn there resolves to no target at
    // all — the native responder is disabled and no peer was named — so the
    // message reaches nobody and the writer is told nothing. Three of Romu's
    // turns went that way on 03/09 before anyone noticed.
    //
    // Naming the joined sessions is what `no_agent` already promises: "joined
    // peers remain participants and continue receiving turns".
    if !target_all && requested.is_empty() && no_agent && !sessions.is_empty() {
        let targets: Vec<MessageTarget> = sessions
            .iter()
            .filter_map(|session| {
                crate::db::discussions::session_cli_target(&session.agent_type, session.id)
            })
            .collect();
        if !targets.is_empty() {
            return Ok(targets);
        }
    }

    let mut candidates = if target_all {
        let mut all = if no_agent {
            Vec::new()
        } else {
            vec![MessageTarget::discussion_agent(discussion.agent.clone())
                .with_tier(discussion.tier)]
        };
        all.extend(
            discussion
                .participants
                .iter()
                .filter(|agent| **agent != discussion.agent)
                .cloned()
                .map(|agent| MessageTarget::agent(agent).with_tier(ModelTier::Default)),
        );
        all.extend(sessions.iter().filter_map(|session| {
            crate::db::discussions::session_cli_target(&session.agent_type, session.id)
        }));
        all
    } else {
        Vec::new()
    };
    candidates.extend(requested);

    let mut targets = Vec::with_capacity(candidates.len());
    for target in candidates {
        let canonical = match target.kind {
            MessageTargetKind::DiscussionAgent => {
                // KT-2399 — never answered by the room's agent in place of the one named.
                if target.agent_type != discussion.agent {
                    let named = crate::agents::agent_display_name(&target.agent_type);
                    return Err(format!(
                        "this discussion's agent is {}, not {named}: address {named} with a \
                         target of kind `agent`, or make it the discussion's agent first",
                        crate::agents::agent_display_name(&discussion.agent)
                    ));
                }
                let mut canonical = MessageTarget::discussion_agent(discussion.agent.clone());
                // KT-545 — the implicit "reply as the discussion's own agent"
                // target must carry the discussion's sticky connection, or a
                // Custom-connection discussion loses its target on every
                // ordinary reply (no explicit @mention resends it).
                canonical.connection_id = discussion.connection_id.clone();
                canonical.tier = target.tier;
                canonical
            }
            MessageTargetKind::Agent => {
                let mut canonical = if let Some(connection_id) = target.connection_id.as_deref() {
                    let Some(connection) = connections.iter().find(|item| item.id == connection_id)
                    else {
                        return Err(format!("unknown connection target {connection_id}"));
                    };
                    let canonical =
                        crate::db::external_api_connections::target_for_connection(connection);
                    if canonical.agent_type != target.agent_type {
                        return Err(format!(
                            "connection target {connection_id} does not match the requested agent"
                        ));
                    }
                    canonical
                } else {
                    MessageTarget::agent(target.agent_type)
                };
                canonical.tier = target.tier;
                canonical
            }
            MessageTargetKind::Cli => {
                let Some(session_id) = target.cli_session_id else {
                    return Err("CLI target requires cli_session_id".to_string());
                };
                let Some(session) = sessions.iter().find(|session| session.id == session_id) else {
                    return Err(format!(
                        "CLI target {session_id} is not part of this discussion"
                    ));
                };
                let session_agent = crate::db::discussions::parse_agent_type(&session.agent_type)
                    .map_err(|error| error.to_string())?;
                if session_agent != target.agent_type {
                    return Err(format!(
                        "CLI target {session_id} does not match the requested agent"
                    ));
                }
                MessageTarget::cli(session_agent, session_id)
            }
        };
        if !targets
            .iter()
            .any(|existing| same_target_identity(existing, &canonical))
        {
            targets.push(canonical);
        }
    }
    fold_the_principal_named_by_its_connection(&mut targets, &discussion, &connections);
    Ok(targets)
}

/// KT-2347 — the principal named by its own connection (« @litellm » in a
/// LiteLLM room) is the principal: one run, not a second one through the
/// connection. The connection is the room's, or, for a room with none, the
/// only one serving its agent; another connection of that agent stays a
/// target of its own.
fn fold_the_principal_named_by_its_connection(
    targets: &mut Vec<MessageTarget>,
    discussion: &crate::models::Discussion,
    connections: &[crate::models::ExternalApiConnection],
) {
    let Some(principal) = targets
        .iter()
        .position(|target| target.kind == MessageTargetKind::DiscussionAgent)
    else {
        return;
    };
    let serving: Vec<&str> = connections
        .iter()
        .filter(|connection| {
            crate::db::external_api_connections::target_for_connection(connection).agent_type
                == discussion.agent
        })
        .map(|connection| connection.id.as_str())
        .collect();
    let is_the_principal = |target: &MessageTarget| {
        target.kind == MessageTargetKind::Agent
            && target.agent_type == discussion.agent
            && match (
                target.connection_id.as_deref(),
                discussion.connection_id.as_deref(),
            ) {
                (Some(own), Some(room)) => own == room,
                (Some(own), None) => serving == [own],
                (None, room) => room.is_none(),
            }
    };
    if targets[principal].tier.is_none() {
        targets[principal].tier = targets
            .iter()
            .find(|target| is_the_principal(target))
            .and_then(|target| target.tier);
    }
    targets.retain(|target| !is_the_principal(target));
}

/// The composer's `proseOnly`: quotations and blockquotes cite agents, they
/// never call them (`frontend/src/lib/messageTargets.ts`).
fn without_quotations(content: &str) -> String {
    static QUOTED: std::sync::OnceLock<Vec<regex_lite::Regex>> = std::sync::OnceLock::new();
    let patterns = QUOTED.get_or_init(|| {
        [
            r"(?m)^[ \t]*>[^\n]*(?:\n|$)",
            r#""[\s\S]*?(?:"|$)"#,
            r"“[\s\S]*?(?:”|$)",
            r"«[\s\S]*?(?:»|$)",
            r"(^|[\s(\[{,:;])'[\s\S]*?(?:'|$)",
        ]
        .iter()
        .map(|pattern| regex_lite::Regex::new(pattern).expect("static pattern"))
        .collect()
    });
    let mut prose = crate::core::anti_halluc::strip_inline_code(
        &crate::core::anti_halluc::strip_fenced_code(content),
    );
    for pattern in patterns {
        prose = pattern.replace_all(&prose, " ").into_owned();
    }
    prose
}

/// KT-2319 — the room agents a text-only message names, in textual order, as
/// the composer would target them: an API client that sends no `targets` is
/// otherwise heard only through its connection aliases. Empty when the text
/// names no one but the principal, or in a room whose agent is off: both keep
/// the untargeted path (the principal, or the joined sessions) they had.
pub(crate) fn named_room_agents(
    content: &str,
    principal: &AgentType,
    participants: &[AgentType],
    no_agent: bool,
) -> Vec<MessageTarget> {
    if no_agent {
        return Vec::new();
    }
    let named: Vec<MessageTarget> =
        crate::agents::agent_mentions_in_prose(&without_quotations(content))
            .into_iter()
            .filter_map(|agent| {
                if agent == *principal {
                    Some(MessageTarget::discussion_agent(agent))
                } else {
                    participants
                        .contains(&agent)
                        .then(|| MessageTarget::agent(agent).with_tier(ModelTier::Default))
                }
            })
            .collect();
    if named
        .iter()
        .all(|target| target.kind == MessageTargetKind::DiscussionAgent)
    {
        return Vec::new();
    }
    named
}

/// Drops the requested targets that no longer exist in the discussion: a CLI
/// session that left, or a connection that was deleted. Returns what is left
/// and how many were dropped. Used by retry, which resends a turn whose
/// original targets may be gone; a default-responder fallback is what an empty
/// result means to `canonical_targets`.
async fn drop_departed_targets(
    state: &AppState,
    discussion_id: &str,
    requested: Vec<MessageTarget>,
) -> Result<(Vec<MessageTarget>, u32), String> {
    let did = discussion_id.to_string();
    let (sessions, connections) = state
        .db
        .with_conn(move |conn| {
            let sessions = crate::db::discussion_sessions::list_sessions(conn, &did, false)?;
            let connections = crate::db::external_api_connections::list(conn)?;
            Ok((sessions, connections))
        })
        .await
        .map_err(|error| error.to_string())?;
    let total = requested.len();
    let kept: Vec<MessageTarget> = requested
        .into_iter()
        .filter(|target| match target.kind {
            MessageTargetKind::DiscussionAgent => true,
            MessageTargetKind::Agent => target
                .connection_id
                .as_deref()
                .is_none_or(|id| connections.iter().any(|connection| connection.id == id)),
            MessageTargetKind::Cli => target
                .cli_session_id
                .is_some_and(|id| sessions.iter().any(|session| session.id == id)),
        })
        .collect();
    let dropped = u32::try_from(total - kept.len()).unwrap_or(u32::MAX);
    Ok((kept, dropped))
}

async fn human_dispatch_route(
    state: &AppState,
    discussion_id: &str,
    target: Option<&MessageTarget>,
) -> DispatchRoute {
    let no_agent_id = discussion_id.to_string();
    let no_agent = state
        .db
        .with_conn(move |conn| crate::db::discussions::disc_is_no_agent(conn, &no_agent_id))
        .await
        .unwrap_or(false);
    route_human_turn(no_agent, target)
}

/// KT-2512 — a native dispatch a human turn owes: its job id, the punctual
/// agent (`None` for the principal) and the connection it runs on.
type LocalDispatch = (String, Option<AgentType>, Option<String>);

/// KT-2512 — the dispatch a route owes, if any. A punctual target runs on the
/// connection it names; the principal carries none and reads the room's own at
/// launch.
fn local_dispatch(route: &DispatchRoute, target: Option<&MessageTarget>) -> Option<LocalDispatch> {
    let (agent, connection) = match route {
        DispatchRoute::NativePrincipal => (None, None),
        DispatchRoute::TargetedNative(agent) => (
            Some(agent.clone()),
            target.and_then(|target| target.connection_id.clone()),
        ),
        DispatchRoute::NoNativeResponder | DispatchRoute::JoinedPeers => return None,
    };
    Some((Uuid::new_v4().to_string(), agent, connection))
}

fn user_dispatch_specs(
    dispatches: &[LocalDispatch],
) -> Vec<crate::db::discussions::UserDispatchSpec<'_>> {
    dispatches
        .iter()
        .map(
            |(job_id, agent, connection)| crate::db::discussions::UserDispatchSpec {
                job_id,
                agent_override: agent.as_ref(),
                dedupe_key: None,
                connection_id: connection.as_deref(),
            },
        )
        .collect()
}

/// GET /api/discussions/running — disc ids with an in-flight agent run RIGHT
/// NOW, server-side. Page-independent: the frontend polls this so a run still
/// working after you navigate away keeps showing as running, instead of
/// looking dead and tempting a needless re-launch (2026-06-24).
///
/// The cancel registry is the source of truth for "something is running", but
/// its keys are NOT discussion ids. It is a shared namespace: a durable reply
/// registers under its `dispatch_job_id` (`streaming.rs`, so one queued reply
/// can be stopped without killing a sibling), a legacy stream under the
/// discussion id, an agent job under `agent-job:<id>`, a workflow under its
/// run id. Returning the keys verbatim therefore both MISSED every durable
/// reply — the common case — and counted workflow runs as discussions.
///
/// Keys are resolved to discussion ids: a dispatch id through its job row, a
/// discussion id kept as-is, anything else dropped. An unknown key is dropped
/// rather than surfaced, because a caller asking "which discussions are
/// running" cannot do anything with a workflow run id.
pub async fn running_discussions(State(state): State<AppState>) -> Json<ApiResponse<Vec<String>>> {
    let keys: Vec<String> = match state.cancel_registry.lock() {
        Ok(reg) => reg.keys().cloned().collect(),
        Err(poisoned) => poisoned.into_inner().keys().cloned().collect(),
    };
    if keys.is_empty() {
        return Json(ApiResponse::ok(Vec::new()));
    }
    let resolved = state
        .db
        .with_read_conn(move |conn| Ok(crate::db::discussions::resolve_running_keys(conn, &keys)))
        .await
        .unwrap_or_default();
    Json(ApiResponse::ok(resolved))
}

fn refused_stream(code: ApiErrorCode, detail: impl Into<String>) -> Sse<SseStream> {
    let payload = serde_json::json!({ "error": detail.into(), "error_code": code.as_str() });
    sse_events(vec![Event::default()
        .event("error")
        .data(payload.to_string())])
}

fn text_limit_stream(detail: String, max: usize) -> Sse<SseStream> {
    let payload = serde_json::json!({
        "error": detail, "error_code": ApiErrorCode::DiscussionTextLimit.as_str(),
        "error_params": { "max": max.to_string() },
    });
    sse_events(vec![Event::default()
        .event("error")
        .data(payload.to_string())])
}

fn message_id_conflict() -> Sse<SseStream> {
    let detail = serde_json::json!({
        "error": "Message ID already used for a different message",
        "error_code": ApiErrorCode::DiscussionMessageConflict.as_str(),
        "code": "message_id_conflict"
    });
    sse_events(vec![Event::default()
        .event("error")
        .data(detail.to_string())])
}

/// Resolve connection aliases for both sends and edits before checking the
/// resulting targets. Only a new text-only send infers additional room agents.
async fn resolve_mentions(
    state: &AppState,
    did: String,
    content: String,
    requested_targets: &mut Vec<MessageTarget>,
    infer_room_agents: bool,
) -> anyhow::Result<()> {
    let (named_targets, connection_targets) = state
        .db
        .with_conn(move |conn| {
            let connections = crate::db::external_api_connections::list(conn)?;
            let mut named = Vec::new();
            if infer_room_agents {
                if let Some(discussion) = crate::db::discussions::get_discussion(conn, &did)? {
                    let no_agent = crate::db::discussions::disc_is_no_agent(conn, &did)?;
                    named = named_room_agents(
                        &content,
                        &discussion.agent,
                        &discussion.participants,
                        no_agent,
                    );
                }
            }
            Ok((
                named,
                crate::db::external_api_connections::resolve_connection_mentions(
                    &content,
                    &connections,
                ),
            ))
        })
        .await?;
    if infer_room_agents {
        *requested_targets = named_targets;
    }
    crate::db::external_api_connections::merge_connection_mention_targets(
        requested_targets,
        connection_targets,
    );
    Ok(())
}

/// POST /api/discussions/:id/messages
pub async fn send_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(mut req): Json<SendMessageRequest>,
) -> Sse<SseStream> {
    // KT-1111 — before the content is stored, dispatched or even measured.
    let transient = std::mem::take(&mut req.assistant_secrets);
    let description = req.assistant_description.take();
    let description_masked = match crate::api::assistant_conversations::protect_message(
        &state,
        &id,
        &mut req.content,
        &transient,
        description.as_deref(),
    )
    .await
    {
        Ok(masked) => masked,
        Err(error) => {
            if let Some(outdated) =
                error.downcast_ref::<crate::api::assistant_conversations::PageOutdated>()
            {
                return sse_events(vec![Event::default().event("error").data(
                    serde_json::json!({
                        "error": outdated.0,
                        "error_code": crate::models::ApiErrorCode::PageOutdated.as_str(),
                    })
                    .to_string(),
                )]);
            }
            tracing::warn!(target: "kronn::assistant", discussion_id = %id, "secret masking failed: {error}");
            return refused_stream(ApiErrorCode::DiscussionMask, "Secret masking failed");
        }
    };
    drop(description);
    // Input validation
    // KT-1529 — the hard ceiling first (cheap, before any DB work); the
    // model-derived limit follows once the targets are known.
    let ceiling = prompt_limit::hard_ceiling(&state).await;
    if let Err(detail) = prompt_limit::check_hard_ceiling(req.content.len(), ceiling, "Message") {
        return text_limit_stream(detail, ceiling);
    }

    let message_id = match req.client_message_id.as_deref() {
        Some(raw) => match Uuid::parse_str(raw) {
            Ok(id) => id.to_string(),
            Err(_) => {
                return refused_stream(ApiErrorCode::DiscussionKey, "Invalid client_message_id");
            }
        },
        None => Uuid::new_v4().to_string(),
    };
    // Message ids are durable opaque identifiers, not guaranteed UUIDs:
    // federated/legacy peers legitimately use ids such as `wsl-…`. The
    // same-discussion existence check below is the actual integrity boundary.
    let reply_to_message_id = req.reply_to_message_id.clone();
    if let Some(reply_id) = reply_to_message_id.as_deref() {
        let did = id.clone();
        let reply_id = reply_id.to_string();
        let belongs_to_discussion = state
            .db
            .with_conn(move |conn| {
                conn.query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM messages
                         WHERE id = ?1 AND discussion_id = ?2
                     )",
                    rusqlite::params![reply_id, did],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(anyhow::Error::from)
            })
            .await
            .unwrap_or(false);
        if !belongs_to_discussion {
            return refused_stream(
                ApiErrorCode::DiscussionReply,
                "Reply target not found in this discussion",
            );
        }
    }

    if matches!(req.channel, MessageChannel::Note) {
        let (author_pseudo, author_avatar_email) = {
            let config = state.config.read().await;
            (
                config.server.pseudo.clone(),
                config.server.avatar_email.clone(),
            )
        };
        let note = DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: message_id.clone(),
            role: MessageRole::User,
            channel: MessageChannel::Note,
            content: req.content,
            agent_type: None,
            timestamp: Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo,
            author_avatar_email,
            source_msg_id: None,
            duration_ms: None,
            target_agent: None,
            reply_to_message_id,
        };
        let did = id.clone();
        let outcome = state
            .db
            .with_conn(move |conn| {
                let outcome = crate::db::discussions::insert_note_message(conn, &did, &note)?;
                if matches!(
                    &outcome,
                    crate::db::discussions::InsertUserMessageOutcome::Inserted { .. }
                ) {
                    if let Err(error) =
                        crate::db::discussions::link_pending_context_files_to_message(
                            conn, &did, &note.id,
                        )
                    {
                        tracing::warn!(
                            "Failed to link pending context files to note {}: {error}",
                            note.id
                        );
                    }
                }
                Ok(outcome)
            })
            .await;
        return match outcome {
            Ok(crate::db::discussions::InsertUserMessageOutcome::Inserted {
                message,
                sort_order,
                ..
            }) => {
                crate::api::federation::federate_message(&state, &id, &message).await;
                sse_events(vec![accepted_event(
                    &message_id,
                    sort_order,
                    false,
                    description_masked,
                )])
            }
            Ok(crate::db::discussions::InsertUserMessageOutcome::Duplicate { sort_order }) => {
                sse_events(vec![accepted_event(
                    &message_id,
                    sort_order,
                    true,
                    description_masked,
                )])
            }
            Ok(crate::db::discussions::InsertUserMessageOutcome::MessageIdConflict) => {
                message_id_conflict()
            }
            Ok(crate::db::discussions::InsertUserMessageOutcome::PartialPending) => {
                unreachable!("notes never participate in partial-response recovery")
            }
            Err(error) => {
                tracing::error!("Failed to save out-of-context note: {error}");
                refused_stream(ApiErrorCode::DiscussionNoteSave, "Failed to save note")
            }
        };
    }

    let mut requested_targets = normalized_targets(
        req.targets.clone(),
        req.target_agents.clone(),
        req.target_agent.clone(),
    );
    let text_only = requested_targets.is_empty() && !req.target_all;
    if let Err(error) = resolve_mentions(
        &state,
        id.clone(),
        req.content.clone(),
        &mut requested_targets,
        text_only,
    )
    .await
    {
        return refused_stream(
            ApiErrorCode::DiscussionTargets,
            format!("Failed to resolve connection aliases: {error}"),
        );
    }
    let targets = match canonical_targets(&state, &id, requested_targets, req.target_all).await {
        Ok(targets) => targets,
        Err(error) => {
            return refused_stream(ApiErrorCode::DiscussionTargets, error);
        }
    };
    if let Err((detail, max)) =
        prompt_limit::enforce_for_discussion(&state, &id, &targets, req.content.len(), "Message")
            .await
    {
        return text_limit_stream(detail, max);
    }
    let target = targets.first().map(|target| target.agent_type.clone());
    // Resolve responder ownership before the acceptance transaction so human-
    // only/shared rooms never expose briefly-runnable local dispatch jobs.
    // Explicit plural targets are evaluated independently: a joined Claude can
    // own its reply while an absent Codex gets a durable native obligation.
    let mut routes = Vec::new();
    let mut local_dispatches = Vec::new();
    if targets.is_empty() {
        let route = human_dispatch_route(&state, &id, None).await;
        local_dispatches.extend(local_dispatch(&route, None));
        routes.push(route);
    } else {
        for target in &targets {
            let route = human_dispatch_route(&state, &id, Some(target)).await;
            local_dispatches.extend(local_dispatch(&route, Some(target)));
            routes.push(route);
        }
    }
    let no_native_responder = routes
        .iter()
        .all(|route| matches!(route, DispatchRoute::NoNativeResponder));
    let joined_peers_only = !routes.is_empty()
        && routes
            .iter()
            .all(|route| matches!(route, DispatchRoute::JoinedPeers));
    // KT-157 — candidate for one-shot CLI catch-up: untargeted, main channel,
    // owned by the native principal. The CLI-presence check runs inside the
    // insert transaction, next to the row it marks.
    let mark_native_fallback = targets.is_empty()
        && matches!(req.channel, MessageChannel::Main)
        && routes
            .iter()
            .any(|route| matches!(route, DispatchRoute::NativePrincipal));

    // Read user identity from config for message attribution
    let (author_pseudo, author_avatar_email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };

    // Add user message to DB
    let user_msg = DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: message_id.clone(),
        role: MessageRole::User,
        channel: req.channel,
        content: req.content.clone(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo,
        author_avatar_email,
        source_msg_id: None,
        duration_ms: None,
        target_agent: target.clone(),
        reply_to_message_id,
    };
    let disc_id = id.clone();
    let msg = user_msg;
    let targets_clone = targets.clone();
    // KT-1111 — the values named with this message also mask the replies of
    // the dispatches it starts, in memory, until each dispatch ends.
    let turns = crate::api::assistant_conversations::TurnRegistration::begin(
        &state,
        &id,
        local_dispatches
            .iter()
            .map(|(job_id, _, _)| job_id.clone())
            .collect(),
        &transient,
    );
    drop(transient);
    let defer_dispatch = req.defer_dispatch;
    // KT-619 — cloned before the `move` closure, like `defer_dispatch` above.
    let publication_grant = req.publication_grant.clone();
    let publication_proof = req.publication_proof.clone();

    let limits = {
        let config = state.config.read().await;
        crate::agents::runner::dispatch_concurrency_limits(&config)
    };
    let insert_outcome = match state
        .db
        .with_conn(move |conn| {
            let dispatch_specs = user_dispatch_specs(&local_dispatches);
            let outcome = if defer_dispatch {
                crate::db::discussions::insert_user_message_with_pending_dispatches(
                    conn,
                    &disc_id,
                    &msg,
                    &targets_clone,
                    &dispatch_specs,
                    mark_native_fallback,
                )?
            } else {
                crate::db::discussions::insert_user_message_with_dispatch_limits(
                    conn,
                    &disc_id,
                    &msg,
                    &targets_clone,
                    &dispatch_specs,
                    mark_native_fallback,
                    &limits,
                )?
            };
            if matches!(
                &outcome,
                crate::db::discussions::InsertUserMessageOutcome::Inserted { .. }
            ) {
                // Pin any files the user staged in the composer to THIS message (0.8.8),
                // so they render in its bubble and clear from the input. Non-fatal: a
                // link failure must not drop the message the user just sent.
                if let Err(e) = crate::db::discussions::link_pending_context_files_to_message(
                    conn, &disc_id, &msg.id,
                ) {
                    tracing::warn!(
                        "Failed to link pending context files to message {}: {e}",
                        msg.id
                    );
                }
                // Track new participant
                for target in &targets_clone {
                    if target.kind != MessageTargetKind::Agent {
                        continue;
                    }
                    let t = &target.agent_type;
                    let disc = crate::db::discussions::get_discussion(conn, &disc_id)?;
                    if let Some(d) = disc {
                        if !d.participants.contains(t) {
                            let mut participants = d.participants;
                            participants.push(t.clone());
                            crate::db::discussions::update_discussion_participants(
                                conn,
                                &disc_id,
                                &participants,
                            )?;
                        }
                    }
                }
                // KT-619 — a `kronn-important` fence here publishes only when
                // the sender presents a grant AND the proof issued for this
                // exact body.
                //
                // This handler has no caller identity of its own, and
                // `auth_middleware` waives authentication for every local
                // request, so nothing about the REQUEST distinguishes the
                // browser from a worker. The grant is what does: it is enrolled
                // by an authority the operator established, it is held rather
                // than named, and a worker has no path to one.
                if msg.content.contains("kronn-important") {
                    let publisher =
                        match (publication_grant.as_deref(), publication_proof.as_deref()) {
                            (Some(grant), Some(proof)) => {
                                crate::db::discussion_important::publisher_for_human_grant(
                                    conn,
                                    grant,
                                    proof,
                                    &disc_id,
                                    &msg.content,
                                    msg.timestamp,
                                )?
                            }
                            // No grant, or a grant without its proof: no card. The
                            // message itself is already written and stays.
                            _ => crate::db::discussion_important::ImportantPublisher::Unverified,
                        };
                    let label = msg
                        .author_pseudo
                        .clone()
                        .unwrap_or_else(|| "Human".to_string());
                    let ingest = crate::db::discussion_important::ingest_message_important(
                        conn,
                        &disc_id,
                        &msg.id,
                        &msg.content,
                        &publisher.with_label(label),
                        &msg.timestamp.to_rfc3339(),
                    )?;
                    if !ingest.is_empty() && ingest.published == 0 {
                        tracing::info!(
                            "important fence in message {} not published: no verified grant",
                            msg.id
                        );
                    }
                }
            }
            Ok(outcome)
        })
        .await
    {
        Ok(outcome) => outcome,
        Err(e) => {
            tracing::error!("Failed to save user message: {e}");
            return refused_stream(ApiErrorCode::DiscussionSend, "Failed to save message");
        }
    };

    let (stored_user_msg, sort_order, claimed_dispatch) = match insert_outcome {
        crate::db::discussions::InsertUserMessageOutcome::Inserted {
            message,
            sort_order,
            dispatch_job,
        } => {
            turns.keep();
            (*message, sort_order, dispatch_job.map(|job| *job))
        }
        crate::db::discussions::InsertUserMessageOutcome::Duplicate { sort_order } => {
            return sse_events(vec![accepted_event(
                &message_id,
                sort_order,
                true,
                description_masked,
            )]);
        }
        crate::db::discussions::InsertUserMessageOutcome::MessageIdConflict => {
            return message_id_conflict()
        }
        crate::db::discussions::InsertUserMessageOutcome::PartialPending => {
            // KT-251 DoD 3 — name the answer that is blocking. Without this the
            // user sees a banner about "a previous reply" they cannot identify,
            // which is exactly what was reported: "je ne vois pas encore d'id […]
            // ça t'aurait aidé au debug". The id exists from the first checkpoint
            // (migration 109), so there is nothing to compute — only to pass on.
            let blocking_id = {
                // `id` rather than `disc_id`: the latter was moved into the
                // insert closure above.
                let did = id.clone();
                state
                    .db
                    .with_read_conn(move |conn| {
                        crate::db::discussions::pending_partial_message_id(conn, &did)
                    })
                    .await
                    .ok()
                    .flatten()
            };
            return sse_events(vec![Event::default().event("error").data(
                serde_json::json!({
                    "error": "partial_pending",
                    // `null` when the checkpoint predates migration 109: unknown,
                    // which must not read as "no answer in flight".
                    "blocking_message_id": blocking_id,
                    "message": "Une réponse d'agent précédente est en cours de récupération. Patientez ou fermez la notification de récupération avant de renvoyer."
                }).to_string(),
            )]);
        }
    };
    let accepted = accepted_event(&message_id, sort_order, false, description_masked);

    // F9 — human-only disc: never spawn an agent. Persist + federate the human
    // message (done above) and stop. Guarantees true human↔human chat even on
    // an instance that has an agent installed.
    if no_native_responder {
        crate::api::federation::federate_message(&state, &id, &stored_user_msg).await;
        let reason = if target.is_some() {
            "target_not_joined"
        } else {
            "no_agent"
        };
        let payload = serde_json::json!({
            "skipped": true,
            "reason": reason,
            "target_agent": target,
            "target_agents": targets,
        })
        .to_string();
        return sse_events(vec![
            accepted,
            Event::default().event("skipped_no_agent").data(payload),
        ]);
    }

    // Double-responder guard (2026-06-04, flagged by Romuald; made
    // presence-sticky 2026-06-08) — for an untargeted message, any active MCP
    // agent answers; for `@agent`, only an active session of that concrete
    // target suppresses the local runner. This lets an absent mentioned agent
    // join via the normal durable dispatch even while another peer is present.
    // Spawning the local runner too made BOTH reply to the same message
    // (reproduced on disc ca495847: Kronn's native reply + the CLI peer's
    // MCP reply to one user turn). The user message is already persisted
    // + broadcast above, so the connected agent picks it up — we simply
    // don't spawn. Emit one informational SSE event and let the stream end:
    // `parseSSEStream` fires onDone on stream-close, so the frontend's
    // "sending" state clears with no empty agent bubble (the peer's reply
    // arrives separately via the disc message list / WS).
    //
    // Membership remains sticky for the participant header, but dispatch
    // ownership requires fresh listening/reading activity. Otherwise a peer
    // that left without calling disc_leave suppresses the durable local
    // fallback until the 24h reaper runs and the room appears silent.
    if joined_peers_only {
        crate::api::federation::federate_message(&state, &id, &stored_user_msg).await;
        tracing::info!(
            "send_message: {} joined CLI target(s) on disc {id} — skipping local runner",
            targets.len()
        );
        let payload = serde_json::json!({
            "skipped": true,
            "reason": "live_mcp_agents",
            "live_agents": targets.len(),
        })
        .to_string();
        return sse_events(vec![
            accepted,
            Event::default().event("skipped_live_agents").data(payload),
        ]);
    }

    let stream = match claimed_dispatch {
        Some(job) => {
            super::runtime::stream_claimed_dispatch_job(state.clone(), job, Some(accepted)).await
        }
        None => None,
    };
    // Start/track the local durable run before awaiting federation I/O: once
    // the DB transaction returned a Running claim, no slow peer can strand it
    // between claim and execution.
    crate::api::federation::federate_message(&state, &id, &stored_user_msg).await;
    state.agent_dispatch_notify.notify_one();
    stream.unwrap_or_else(|| {
        sse_events(vec![accepted_event(
            &message_id,
            sort_order,
            false,
            description_masked,
        )])
    })
}

/// POST /api/discussions/:id/messages/revise
///
/// Atomic edit/resend: CAS-edit the target User message, archive the trailing
/// reply projection, emit a fresh cursor-visible revision event and create
/// (or intentionally omit) the durable dispatch obligation in one transaction.
pub async fn revise_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<ReviseMessageRequest>,
) -> Response {
    if request.content.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::DiscussionEmptyMessage,
                "Invalid revised message content",
            )),
        )
            .into_response();
    }
    let ceiling = prompt_limit::hard_ceiling(&state).await;
    if let Err(detail) = prompt_limit::check_hard_ceiling(request.content.len(), ceiling, "Message")
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(super::text_limit_refusal::<()>(detail, ceiling)),
        )
            .into_response();
    }
    if Uuid::parse_str(&request.idempotency_key).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::DiscussionKey,
                "Invalid idempotency_key",
            )),
        )
            .into_response();
    }
    // KT-2369 — a message a contact delivered is its author's to edit, never this side's.
    let (origin_disc, origin_message) = (id.clone(), request.message_id.clone());
    let origin = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::message_origin(conn, &origin_disc, &origin_message)
        })
        .await;
    // An origin that cannot be read is refused like a contact's (fail closed).
    let origin = match origin {
        Ok(origin) => origin.flatten(),
        Err(error) => {
            tracing::warn!("revise: the message origin cannot be read: {error}");
            Some(String::new())
        }
    };
    if origin.as_deref() == Some(crate::db::discussions::UNKNOWN_ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiResponse::<()>::err_coded(
                crate::models::ApiErrorCode::MessageOriginUnknown,
                "This message of a shared discussion predates Kronn 0.15.4: who wrote it \
                 cannot be told, so it is not edited",
            )),
        )
            .into_response();
    }
    if origin.is_some() {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiResponse::<()>::err_coded(
                crate::models::ApiErrorCode::Validation,
                "This message was written on another Kronn: only its author can edit it",
            )),
        )
            .into_response();
    }

    let mut requested_targets = normalized_targets(
        request.targets.clone(),
        request.target_agents.clone(),
        request.target_agent.clone(),
    );
    if let Err(error) = resolve_mentions(
        &state,
        id.clone(),
        request.content.clone(),
        &mut requested_targets,
        false,
    )
    .await
    {
        tracing::error!("Revise connection alias lookup failed for {id}: {error}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::Internal,
                "Failed to revise message",
            )),
        )
            .into_response();
    }
    let mut dropped_targets = 0;
    if request.drop_departed_targets {
        match drop_departed_targets(&state, &id, requested_targets).await {
            Ok((kept, dropped)) => {
                requested_targets = kept;
                dropped_targets = dropped;
            }
            Err(error) => {
                tracing::error!("Revise target presence check failed for {id}: {error}");
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ApiResponse::<()>::err_coded(
                        ApiErrorCode::DiscussionRevise,
                        "Failed to revise message",
                    )),
                )
                    .into_response();
            }
        }
    }
    let targets = match canonical_targets(&state, &id, requested_targets, request.target_all).await
    {
        Ok(targets) => targets,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::DiscussionTargets,
                    error,
                )),
            )
                .into_response();
        }
    };
    if let Err((detail, max)) = prompt_limit::enforce_for_discussion(
        &state,
        &id,
        &targets,
        request.content.len(),
        "Message",
    )
    .await
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(super::text_limit_refusal::<()>(detail, max)),
        )
            .into_response();
    }
    let mut dispatches = Vec::new();
    if targets.is_empty() {
        let route = human_dispatch_route(&state, &id, None).await;
        dispatches.extend(local_dispatch(&route, None));
    } else {
        for target in &targets {
            let route = human_dispatch_route(&state, &id, Some(target)).await;
            dispatches.extend(local_dispatch(&route, Some(target)));
        }
    }
    let has_local_dispatch = !dispatches.is_empty();
    let db_request = request.clone();
    let limits = {
        let config = state.config.read().await;
        crate::agents::runner::dispatch_concurrency_limits(&config)
    };
    let db_discussion_id = id.clone();
    let outcome = state
        .db
        .with_conn(move |connection| {
            let dispatch_specs = user_dispatch_specs(&dispatches);
            Ok(crate::db::discussions::revise_message_with_dispatch_limits(
                connection,
                crate::db::discussions::ReviseMessageParams {
                    discussion_id: &db_discussion_id,
                    message_id: &db_request.message_id,
                    content: db_request.content.trim(),
                    expected_revision: &db_request.expected_revision,
                    idempotency_key: &db_request.idempotency_key,
                    targets: &targets,
                    dispatches: &dispatch_specs,
                },
                Some(&limits),
            ))
        })
        .await;

    let outcome = match outcome {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(crate::db::discussions::ReviseMessageError::Conflict { current_revision })) => {
            return (
                StatusCode::CONFLICT,
                Json(ApiResponse::<serde_json::Value>::err_coded(
                    ApiErrorCode::Conflict,
                    serde_json::json!({
                        "error": "revision_conflict",
                        "current_revision": current_revision,
                    })
                    .to_string(),
                )),
            )
                .into_response();
        }
        Ok(Err(crate::db::discussions::ReviseMessageError::IdempotencyConflict)) => {
            return (
                StatusCode::CONFLICT,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::Conflict,
                    "Idempotency key already belongs to a different revision",
                )),
            )
                .into_response();
        }
        Ok(Err(crate::db::discussions::ReviseMessageError::DispatchInProgress)) => {
            return (
                StatusCode::CONFLICT,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::Conflict,
                    "An agent response is already in progress",
                )),
            )
                .into_response();
        }
        Ok(Err(crate::db::discussions::ReviseMessageError::NotFound)) => {
            return (
                StatusCode::NOT_FOUND,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::NotFound,
                    "Editable user message not found",
                )),
            )
                .into_response();
        }
        Ok(Err(error)) => {
            tracing::error!("Atomic message revision failed for {id}: {error}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::DiscussionRevise,
                    "Failed to revise message",
                )),
            )
                .into_response();
        }
        Err(error) => {
            tracing::error!("Atomic message revision DB task failed for {id}: {error}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::DiscussionRevise,
                    "Failed to revise message",
                )),
            )
                .into_response();
        }
    };

    let mut receipt = outcome.receipt.clone();
    receipt.dropped_targets = dropped_targets;
    let revision_event = Event::default()
        .event("message_revised")
        .data(serde_json::to_string(&receipt).unwrap_or_else(|_| "{}".into()));
    if !outcome.receipt.duplicate {
        crate::api::federation::federate_message_revision(&state, &outcome.event).await;
        // The edit deleted every later reply: a decision card among them held a review.
        crate::api::orchestration::release_held_reviews_in_room(&state, &id).await;
    }

    if !has_local_dispatch || outcome.receipt.duplicate {
        return sse_events(vec![revision_event]).into_response();
    }

    let stream = match outcome.claimed_dispatch {
        Some(job) => {
            super::runtime::stream_claimed_dispatch_job(state.clone(), job, Some(revision_event))
                .await
        }
        // The edit was accepted even if its resend must wait for a slot.
        None => Some(sse_events(vec![revision_event])),
    };
    state.agent_dispatch_notify.notify_one();
    stream
        .unwrap_or_else(|| sse_events(Vec::new()))
        .into_response()
}

/// POST /api/discussions/:id/run
pub async fn run_agent(
    State(state): State<AppState>,
    Path(id): Path<String>,
    request: Option<Json<RunAgentRequest>>,
) -> Sse<SseStream> {
    let enqueue_discussion_id = id.clone();
    let requested_key = request
        .and_then(|Json(request)| request.idempotency_key)
        .filter(|key| !key.trim().is_empty());
    if requested_key
        .as_ref()
        .is_some_and(|key| Uuid::parse_str(key).is_err())
    {
        return refused_stream(ApiErrorCode::DiscussionKey, "Invalid idempotency_key");
    }
    let run_key = requested_key.unwrap_or_else(|| Uuid::new_v4().to_string());
    let jobs = state
        .db
        .with_conn(move |conn| {
            if let Some(active) =
                crate::db::agent_dispatch::find_active_for_discussion(conn, &enqueue_discussion_id)?
            {
                return Ok((true, vec![active]));
            }
            let trigger = conn
                .query_row(
                    "SELECT id, sort_order FROM messages
                     WHERE discussion_id = ?1 AND role = 'User' AND channel = 'main'
                     ORDER BY sort_order DESC LIMIT 1",
                    [&enqueue_discussion_id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )
                .optional()?;
            let Some((trigger_message_id, trigger_sort_order)) = trigger else {
                return Ok((false, Vec::new()));
            };
            let transaction = conn.unchecked_transaction()?;
            let jobs = enqueue_dispatches_for_trigger(
                &transaction,
                &enqueue_discussion_id,
                &trigger_message_id,
                trigger_sort_order,
                &run_key,
            )?;
            if !jobs.is_empty() {
                crate::db::discussions::set_awaiting_agent(
                    &transaction,
                    &enqueue_discussion_id,
                    true,
                )?;
            }
            transaction.commit()?;
            Ok((true, jobs))
        })
        .await;
    let job = match jobs {
        Ok((_, jobs)) if !jobs.is_empty() => jobs.into_iter().next().expect("non-empty jobs"),
        // Legacy/empty discussions have no User message to anchor a durable
        // obligation. Preserve the force-run behaviour for those rare cases.
        Ok((false, _)) => return make_agent_stream(state, id, None).await,
        // The latest message explicitly targets joined CLI identities only.
        // Its local `/run` launch is intentionally a no-op.
        Ok((true, _)) => return sse_events(Vec::new()),
        Err(error) => {
            tracing::error!("Force-run durable enqueue failed for {id}: {error}");
            return refused_stream(ApiErrorCode::DiscussionQueue, "Failed to queue agent run");
        }
    };
    state.agent_dispatch_notify.notify_one();
    let job_id = job.id;
    if let Some(stream) =
        super::runtime::stream_dispatch_job(state.clone(), job_id.clone(), None).await
    {
        return stream;
    }
    // No stream means the job was not claimed here: the dispatcher may have taken
    // it first, in which case the run is going and `complete` is the truth. But a
    // job that already failed or was cancelled — a replayed idempotency key, a
    // refused start — must not read as a finished run (KT-1607).
    let lookup = job_id.clone();
    let settled = state
        .db
        .with_read_conn(move |conn| crate::db::agent_dispatch::get(conn, &lookup))
        .await;
    let events = match settled {
        Ok(Some(job)) => run_not_started_event(&job).into_iter().collect(),
        Ok(None) => vec![Event::default().event("error").data(
            serde_json::json!({ "error": "The agent run was not found", "error_code": ApiErrorCode::DiscussionResponseMissing.as_str(), "dispatch_id": job_id })
                .to_string(),
        )],
        Err(error) => {
            tracing::error!("Unable to read dispatch {job_id} after an unclaimed /run: {error}");
            Vec::new()
        }
    };
    sse_events(events)
}

/// The event for a dispatch `/run` could not start. A settled failure (failed,
/// cancelled, or pending with its attempts used up) is a terminal `error` with
/// the cause and the dispatch it concerns. A pending job still owed an automatic
/// retry is NOT a failure — the client treats `error` as terminal, so it gets a
/// non-terminal `log` event with the reason and the next attempt time instead.
/// `None` while it is queued, running or done, where the absence of a stream is
/// not a failure.
fn run_not_started_event(job: &crate::db::agent_dispatch::AgentDispatchJob) -> Option<Event> {
    use crate::db::agent_dispatch::{DispatchStatus, MAX_DISPATCH_ATTEMPTS};
    let last_error = job.last_error.as_deref().filter(|e| !e.trim().is_empty());
    let reason = match (job.status, last_error) {
        (DispatchStatus::Failed, Some(error)) => format!("The agent run failed: {error}"),
        (DispatchStatus::Failed, None) => "The agent run failed without a recorded cause".into(),
        (DispatchStatus::Cancelled, Some(cause)) => {
            format!("The agent run was cancelled before it started ({cause})")
        }
        (DispatchStatus::Cancelled, None) => "The agent run was cancelled".into(),
        (DispatchStatus::Pending, Some(error)) if job.attempts >= MAX_DISPATCH_ATTEMPTS => {
            format!(
                "The agent run failed after {} attempts: {error}",
                job.attempts
            )
        }
        (DispatchStatus::Pending, Some(error)) => {
            let retry = format!(
                "Retrying: the agent run failed ({error}); next attempt at {}",
                job.available_at.to_rfc3339()
            );
            return Some(
                Event::default().event("log").data(
                    serde_json::json!({
                        "text": retry,
                        "dispatch_id": job.id,
                        "retry_at": job.available_at.to_rfc3339(),
                    })
                    .to_string(),
                ),
            );
        }
        _ => return None,
    };
    Some(
        Event::default()
            .event("error")
            .data(serde_json::json!({ "error": reason, "dispatch_id": job.id }).to_string()),
    )
}

/// POST /api/discussions/:id/agent-dispatches/retry
///
/// Retry exactly one failed native target without deleting sibling replies or
/// rebinding the request to the discussion's latest User message.
pub async fn retry_agent_dispatch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RetryAgentDispatchRequest>,
) -> Response {
    if Uuid::parse_str(&request.idempotency_key).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::DiscussionKey,
                "Invalid idempotency_key",
            )),
        )
            .into_response();
    }

    let discussion_id = id.clone();
    let failed_dispatch_id = request.dispatch_id.clone();
    let idempotency_key = request.idempotency_key.clone();
    let new_job_id = Uuid::new_v4().to_string();
    let default_agent_id = id.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let default_agent =
                crate::db::discussions::get_discussion(&transaction, &default_agent_id)?
                    .context("discussion not found")?
                    .agent;
            let (job, duplicate) = crate::db::agent_dispatch::enqueue_retry(
                &transaction,
                &discussion_id,
                &failed_dispatch_id,
                &idempotency_key,
                &new_job_id,
            )?;
            crate::db::agent_dispatch::mark_error_retried(&transaction, &failed_dispatch_id)?;
            let should_wake = matches!(
                job.status,
                crate::db::agent_dispatch::DispatchStatus::Pending
                    | crate::db::agent_dispatch::DispatchStatus::Running
            );
            if should_wake {
                crate::db::discussions::set_awaiting_agent(&transaction, &discussion_id, true)?;
            }
            transaction.commit()?;
            Ok((job, duplicate, default_agent, should_wake))
        })
        .await;

    let (job, duplicate, default_agent, should_wake) = match result {
        Ok(value) => value,
        Err(error) => {
            let message = error.to_string();
            let status = if message.contains("not found") {
                StatusCode::NOT_FOUND
            } else if message.contains("another discussion")
                || message.contains("not failed")
                || message.contains("not supported")
            {
                StatusCode::CONFLICT
            } else {
                tracing::error!(discussion_id = %id, "Failed to retry agent dispatch: {error}");
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return (
                status,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::DiscussionRetry,
                    &message,
                )),
            )
                .into_response();
        }
    };
    if should_wake {
        state.agent_dispatch_notify.notify_one();
    }
    Json(ApiResponse::ok(RetryAgentDispatchResponse {
        dispatch_id: job.id,
        trigger_message_id: job.trigger_message_id,
        agent_type: job.agent_override.unwrap_or(default_agent),
        duplicate,
    }))
    .into_response()
}

/// POST /api/discussions/:id/dismiss-partial
///
/// Force-recover a pending partial_response on demand. Used by the
/// "Dismiss" button the frontend shows next to the PartialResponseRecovered
/// toast and as a fallback when the WS event missed: calls the same
/// recovery path used at boot, scoped to this one disc.
///
/// Returns `{ recovered: true }` if there was a partial to recover,
/// `{ recovered: false }` if the disc was clean (no-op, idempotent).
pub async fn dismiss_partial(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<serde_json::Value>> {
    let ids = match state
        .db
        .with_conn(move |conn| {
            // Reuses the boot recovery — process-wide (handles every disc with
            // a non-null partial), so a "dismiss" click incidentally cleans up
            // any other dangling partials too. Cheap (one indexed scan).
            crate::db::discussions::recover_partial_responses(conn)
        })
        .await
    {
        Ok(list) => list,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionRecovery,
                format!("Recovery failed: {}", e),
            ))
        }
    };
    let recovered_this = ids.iter().any(|d| d == &id);
    if !ids.is_empty() {
        let _ = state
            .ws_broadcast
            .send(WsMessage::PartialResponseRecovered {
                discussion_ids: ids,
            });
    }
    Json(ApiResponse::ok(
        serde_json::json!({ "recovered": recovered_this }),
    ))
}

/// POST /api/discussions/:id/stop
///
/// Abort the currently-running agent for this discussion. Triggers the active
/// dispatch token (or the discussion token for a legacy stream) when one is
/// registered in `state.cancel_registry`.
/// The agent task's `select!` picks up the cancellation, kills the spawned
/// child process, saves a partial response with an "⏹️ Interrompu" footer,
/// and broadcasts `batch_run_progress` if the disc was part of a batch.
///
/// Returns `{ cancelled: true }` if a token was registered and triggered,
/// `{ cancelled: false }` if nothing was running (agent already finished,
/// disc never started, race with backend restart, etc.) — which lets the
/// frontend show a "Rien à arrêter" toast rather than fake-confirming.
pub async fn stop_agent(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<serde_json::Value>> {
    // Legacy streams without a durable dispatch remain discussion-keyed.
    let cancelled_legacy_process = {
        let mut map = match state.cancel_registry.lock() {
            Ok(m) => m,
            Err(_) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionStop,
                    "Cancel registry poisoned",
                ))
            }
        };
        if let Some(token) = map.remove(&id) {
            token.cancel();
            true
        } else {
            false
        }
    };
    let cancel_id = id.clone();
    let cancelled_job = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let active =
                crate::db::agent_dispatch::find_active_for_discussion(&transaction, &cancel_id)?;
            let count = crate::db::agent_dispatch::cancel_for_discussion(&transaction, &cancel_id)?;
            if count > 0 {
                // KT-1782 — same commit as the cancel, and never a reason for the
                // stop to fail: the stopped worker's execution is not left `Working`.
                super::runtime::park_stopped_worker_of_room(&transaction, &cancel_id);
            }
            let resume_job_ids =
                crate::db::agent_jobs::cancel_for_discussion(&transaction, &cancel_id)?;
            // KT-1481 — the wakes still armed on running generations. Their
            // results keep landing in the room, but nobody is called back: a
            // late callback would otherwise start the agent the human just
            // stopped. Same transaction, so no callback slips between the two.
            let cleared_wakes = crate::db::media_jobs::clear_wake_requests_for_discussion(
                &transaction,
                &cancel_id,
            )?;
            // KT-2757 — the rest of its batches is not sent.
            let unsent_media = crate::db::media_batches::stop_discussion(
                &transaction,
                &cancel_id,
                chrono::Utc::now(),
            )?;
            let still_awaiting =
                crate::db::agent_dispatch::has_active_for_discussion(&transaction, &cancel_id)?;
            crate::db::discussions::set_awaiting_agent(&transaction, &cancel_id, still_awaiting)?;
            let mut batch_run = None;
            if count > 0 {
                if let Some(run_id) = active.as_ref().and_then(|job| job.group_id.as_deref()) {
                    batch_run = crate::db::workflows::increment_batch_progress(
                        &transaction,
                        run_id,
                        false,
                    )?;
                }
            }
            transaction.commit()?;
            Ok((
                active.map(|job| job.id),
                count,
                resume_job_ids,
                batch_run,
                cleared_wakes,
                unsent_media,
            ))
        })
        .await;
    let (
        active_dispatch_id,
        cancelled_jobs,
        resume_job_ids,
        batch_run,
        cleared_wakes,
        unsent_media,
    ) = cancelled_job.unwrap_or_else(|error| {
        tracing::error!("Failed to cancel durable dispatch for {id}: {error}");
        (None, 0, Vec::new(), None, 0, Vec::new())
    });
    for job in unsent_media {
        if let Err(error) = crate::api::shared_runs::publish_media_job(&state, &job).await {
            tracing::warn!(%job, "media run publication failed: {error}");
        }
    }
    let cancelled_dispatch_process = active_dispatch_id.is_some_and(|dispatch_id| {
        let token = state
            .cancel_registry
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&dispatch_id));
        if let Some(token) = token {
            token.cancel();
            true
        } else {
            false
        }
    });
    let cancelled_resume_process = if let Ok(mut registry) = state.cancel_registry.lock() {
        let mut cancelled = false;
        for job_id in &resume_job_ids {
            if let Some(token) = registry.remove(&format!("agent-job:{job_id}")) {
                token.cancel();
                cancelled = true;
            }
        }
        cancelled
    } else {
        false
    };
    if let Some(updated_run) = batch_run {
        super::streaming::broadcast_batch_progress(&state, &id, &updated_run);
    }
    let cancelled = cancelled_legacy_process
        || cancelled_dispatch_process
        || cancelled_resume_process
        || cancelled_jobs > 0
        || cleared_wakes > 0
        || !resume_job_ids.is_empty();
    state.agent_dispatch_notify.notify_waiters();
    Json(ApiResponse::ok(
        serde_json::json!({ "cancelled": cancelled }),
    ))
}

/// KT-1491 — a revoked `code` grant must not outlive the turn that already has
/// the checkout open for writing: the room's access is read once per turn, so
/// the running replies are stopped and the next one launches without it. Only
/// running replies are stopped; a queued one reads the scope when it starts, so it
/// already runs under the revoke. Returns whether something was stopped.
pub(crate) async fn stop_running_turn(state: &AppState, discussion_id: &str) -> bool {
    let lookup = discussion_id.to_owned();
    // Every running reply, not the first: two agents may answer in parallel.
    let running = state
        .db
        .with_conn(move |conn| crate::db::agent_dispatch::running_ids_for_discussion(conn, &lookup))
        .await;
    let running = match running {
        Ok(running) => running,
        // None can be shown to keep the old access: every running process stops.
        Err(error) => {
            stop_everything_running(state, &format!("running replies not read: {error}"));
            return true;
        }
    };
    let mut stopped = false;
    for job in running {
        let reply =
            stop_agent_dispatch(State(state.clone()), Path((discussion_id.to_owned(), job))).await;
        stopped |= reply.0.data.is_some_and(|data| data["cancelled"] == true);
    }
    // A stream launched without a durable dispatch is keyed by the discussion,
    // a running debate by its own key.
    let legacy: Vec<_> = state
        .cancel_registry
        .lock()
        .map(|mut registry| {
            [discussion_id.to_owned(), debate_cancel_key(discussion_id)]
                .iter()
                .filter_map(|key| registry.remove(key))
                .collect()
        })
        .unwrap_or_default();
    for token in legacy {
        token.cancel();
        stopped = true;
    }
    stopped
}

pub(super) use crate::core::discussion_cancel::debate_cancel_key;

/// A lowering whose affected turns or runs cannot be read fails closed: every
/// running process is stopped, since none can be shown to keep its level.
pub(crate) fn stop_everything_running(state: &AppState, why: &str) {
    tracing::error!(
        "access lowered but the running work could not be read ({why}): stopping all of it"
    );
    if let Ok(mut registry) = state.cancel_registry.lock() {
        for (_, token) in registry.drain() {
            token.cancel();
        }
    }
}

/// A system line in each of `rooms` (KT-2103).
pub(crate) async fn post_access_notice(state: &AppState, rooms: &[String], text: &str) {
    for room in rooms {
        let notice = DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: Uuid::new_v4().to_string(),
            role: MessageRole::System,
            channel: MessageChannel::Main,
            content: text.to_string(),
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
            target_agent: None,
            reply_to_message_id: None,
        };
        let (id, message) = (room.clone(), notice);
        if let Err(error) = state
            .db
            .with_conn(move |conn| crate::db::discussions::insert_message(conn, &id, &message))
            .await
        {
            tracing::warn!(room, "The access notice could not be written: {error}");
        }
    }
}

/// KT-2103 — a lowered access level stops the running turns it tightens: a
/// Claude or Codex process was launched under the old confinement and cannot be
/// narrowed in flight, so it is stopped, and the room says so. The next turn
/// launches at the new level. Returns the rooms it stopped.
pub(crate) async fn stop_turns_for_lowered_access(
    state: &AppState,
    rooms: &[String],
    level: TrustLevel,
) -> Vec<String> {
    let mut stopped = Vec::new();
    for room in rooms {
        if !stop_running_turn(state, room).await {
            continue;
        }
        post_access_notice(
            state,
            std::slice::from_ref(room),
            &format!(
                "Access was lowered to {}: the running turn kept the old level, so it was stopped. The next turn starts at the new level.",
                level.as_str()
            ),
        )
        .await;
        stopped.push(room.clone());
    }
    stopped
}

/// POST /api/discussions/:id/agent-dispatches/:dispatch_id/stop
///
/// Stop one exact pending/running response while preserving every sibling
/// dispatch in the discussion. A running provider process is keyed by the
/// durable dispatch id, so cancelling an older reply cannot hit the newer one
/// that may start immediately afterwards.
pub async fn stop_agent_dispatch(
    State(state): State<AppState>,
    Path((id, dispatch_id)): Path<(String, String)>,
) -> Json<ApiResponse<serde_json::Value>> {
    let cancel_discussion_id = id.clone();
    let cancel_dispatch_id = dispatch_id.clone();
    let cancelled_job = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let job = crate::db::agent_dispatch::get(&transaction, &cancel_dispatch_id)?;
            let Some(job) = job else {
                return Ok(None);
            };
            if job.discussion_id != cancel_discussion_id {
                return Ok(None);
            }
            let changed = crate::db::agent_dispatch::cancel_for_discussion_by_id(
                &transaction,
                &cancel_discussion_id,
                &cancel_dispatch_id,
            )?;
            if changed {
                // KT-1782 — same commit as the cancel, and never a reason for the
                // stop to fail: the stopped worker's execution is not left `Working`.
                super::runtime::park_stopped_worker(
                    &transaction,
                    &cancel_dispatch_id,
                    &cancel_discussion_id,
                );
            }
            let still_awaiting = crate::db::agent_dispatch::has_active_for_discussion(
                &transaction,
                &cancel_discussion_id,
            )?;
            crate::db::discussions::set_awaiting_agent(
                &transaction,
                &cancel_discussion_id,
                still_awaiting,
            )?;
            let batch_run = if changed {
                if let Some(run_id) = job.group_id.as_deref() {
                    crate::db::workflows::increment_batch_progress(&transaction, run_id, false)?
                } else {
                    None
                }
            } else {
                None
            };
            transaction.commit()?;
            Ok(Some((changed, still_awaiting, batch_run)))
        })
        .await;

    let Some((cancelled, still_awaiting, batch_run)) = (match cancelled_job {
        Ok(result) => result,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionStop,
                format!("Failed to stop agent response: {error}"),
            ))
        }
    }) else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionResponseMissing,
            "Agent response not found in this discussion",
        ));
    };

    if cancelled {
        // Annuler le token retourné par remove() : un job réclamé Running après
        // l'entrée du handler enregistre un token vivant qu'un snapshot perdrait.
        match state.cancel_registry.lock() {
            Ok(mut registry) => {
                if let Some(token) = registry.remove(&dispatch_id) {
                    token.cancel();
                }
            }
            // Mutex empoisonné : le job est déjà Cancelled en base, mais le process
            // ne peut plus être arrêté. Le signaler (comme `delete`) plutôt que sauter.
            Err(_) => tracing::warn!(
                "Cancel registry poisoned while stopping dispatch {dispatch_id}; \
                 process token left running"
            ),
        }
    }
    if let Some(updated_run) = batch_run {
        super::streaming::broadcast_batch_progress(&state, &id, &updated_run);
    }
    state.agent_dispatch_notify.notify_waiters();
    Json(ApiResponse::ok(serde_json::json!({
        "cancelled": cancelled,
        "dispatch_id": dispatch_id,
        "still_awaiting": still_awaiting,
    })))
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::config::default_config;
    use crate::db::Database;
    use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
    use axum::response::IntoResponse;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    #[test]
    fn a_text_only_message_targets_the_room_agents_it_names_in_order() {
        let participants = [AgentType::Ollama, AgentType::Nvidia];
        let connection = MessageTarget {
            connection_id: Some("nvidia-conn".into()),
            ..MessageTarget::agent(AgentType::Nvidia)
        };
        let mut targets = named_room_agents(
            "@claude @ollama @nvidia @codex each of you, `@gemini` is code",
            &AgentType::ClaudeCode,
            &participants,
            false,
        );
        crate::db::external_api_connections::merge_connection_mention_targets(
            &mut targets,
            vec![connection.clone()],
        );
        assert_eq!(
            targets,
            vec![
                MessageTarget::discussion_agent(AgentType::ClaudeCode),
                MessageTarget::agent(AgentType::Ollama).with_tier(ModelTier::Default),
                MessageTarget {
                    tier: Some(ModelTier::Default),
                    ..connection
                },
            ]
        );
        for (text, no_agent, why) in [
            (
                "@claude @ollama",
                true,
                "a room whose agent is off keeps its joined sessions",
            ),
            (
                "@claude, over to you",
                false,
                "the principal alone keeps the untargeted path",
            ),
            (
                "> @ollama said so\nthoughts?",
                false,
                "a blockquote cites, it does not call",
            ),
            (
                "the label \"@ollama\" is wrong",
                false,
                "a quotation cites, it does not call",
            ),
            (
                "« @nvidia » est cité",
                false,
                "a French quotation cites too",
            ),
        ] {
            assert!(
                named_room_agents(text, &AgentType::ClaudeCode, &participants, no_agent).is_empty(),
                "{why}: {text}"
            );
        }
    }

    #[test]
    fn plural_message_targets_create_independent_native_dispatches() {
        let targets = vec![
            MessageTarget::discussion_agent(AgentType::Codex).with_tier(ModelTier::Economy),
            MessageTarget::agent(AgentType::ClaudeCode).with_tier(ModelTier::Reasoning),
        ];

        assert_eq!(
            native_dispatch_agents_for_targets(&targets, None),
            vec![
                NativeDispatchTarget {
                    agent_override: None,
                    connection_id: None,
                },
                NativeDispatchTarget {
                    agent_override: Some(AgentType::ClaudeCode),
                    connection_id: None,
                },
            ]
        );
    }

    #[test]
    fn native_dispatch_targets_ignore_joined_cli_and_deduplicate_agents() {
        let targets = vec![
            MessageTarget::cli(AgentType::Codex, 42),
            MessageTarget::agent(AgentType::Ollama),
            MessageTarget::agent(AgentType::Ollama),
        ];

        assert_eq!(
            native_dispatch_agents_for_targets(&targets, None),
            vec![NativeDispatchTarget {
                agent_override: Some(AgentType::Ollama),
                connection_id: None,
            }]
        );
        assert_eq!(
            native_dispatch_agents_for_targets(&[], None),
            vec![NativeDispatchTarget {
                agent_override: None,
                connection_id: None,
            }]
        );
    }

    #[test]
    fn custom_connections_keep_distinct_dispatch_identities() {
        let targets = vec![
            MessageTarget::agent(AgentType::Custom).with_connection("openrouter"),
            MessageTarget::agent(AgentType::Custom).with_connection("groq"),
        ];

        assert_eq!(
            native_dispatch_agents_for_targets(&targets, None),
            vec![
                NativeDispatchTarget {
                    agent_override: Some(AgentType::Custom),
                    connection_id: Some("openrouter".into()),
                },
                NativeDispatchTarget {
                    agent_override: Some(AgentType::Custom),
                    connection_id: Some("groq".into()),
                },
            ]
        );
    }

    #[test]
    fn empty_targets_fall_back_to_the_discussion_sticky_connection() {
        // KT-545 — an ordinary reply with no explicit @mention persists no
        // MessageTarget rows; without the fallback, a Custom-connection
        // discussion's plain replies would dispatch with no connection.
        assert_eq!(
            native_dispatch_agents_for_targets(&[], Some("groq")),
            vec![NativeDispatchTarget {
                agent_override: None,
                connection_id: Some("groq".into()),
            }]
        );
    }

    #[test]
    fn explicit_targets_ignore_the_discussion_fallback_connection() {
        // An explicit target's own connection (or lack of one) always wins —
        // the fallback only fires when nothing was resolved for the message.
        let targets = vec![MessageTarget::agent(AgentType::ClaudeCode)];
        assert_eq!(
            native_dispatch_agents_for_targets(&targets, Some("groq")),
            vec![NativeDispatchTarget {
                agent_override: Some(AgentType::ClaudeCode),
                connection_id: None,
            }]
        );
    }

    #[test]
    fn initial_run_enqueues_one_durable_job_per_native_target() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO discussions (id, title, agent, participants_json, created_at, updated_at)
             VALUES ('d-initial-plural', 'Plural', 'Codex', '[\"Codex\",\"ClaudeCode\"]', ?1, ?1)",
            [&now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (
                 id, discussion_id, role, channel, content, timestamp,
                 sort_order, received_at
             ) VALUES ('u-initial', 'd-initial-plural', 'User', 'main', 'go', ?1, 0, ?1)",
            [&now],
        )
        .unwrap();
        crate::db::discussions::replace_message_targets(
            &conn,
            "u-initial",
            &[
                MessageTarget::discussion_agent(AgentType::Codex),
                MessageTarget::agent(AgentType::ClaudeCode),
            ],
        )
        .unwrap();

        let jobs =
            enqueue_dispatches_for_trigger(&conn, "d-initial-plural", "u-initial", 0, "test-run")
                .unwrap();

        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].agent_override, None);
        assert_eq!(jobs[1].agent_override, Some(AgentType::ClaudeCode));
        assert!(jobs.iter().all(|job| job.trigger_message_id == "u-initial"));
    }

    /// State with one project + one disc, mirroring the disc_invite test
    /// harness. `send_message` is a free function over extractors, so we
    /// drive it directly without spinning up axum.
    async fn make_state_with_disc(disc_id: &str) -> AppState {
        let db = Arc::new(Database::open_in_memory().expect("in-memory DB"));
        let disc_id = disc_id.to_string();
        db.with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-test', 'Test', '/tmp', ?1, ?1)",
                rusqlite::params![now],
            )?;
            conn.execute(
                "INSERT INTO discussions (id, project_id, title, created_at, updated_at)
                 VALUES (?1, 'p-test', 'Test disc', ?2, ?2)",
                rusqlite::params![disc_id, now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let cfg = Arc::new(RwLock::new(default_config()));
        AppState::new_defaults(cfg, db, DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    async fn sse_body_to_string(resp: Sse<SseStream>) -> String {
        let response = resp.into_response();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("collect SSE body");
        String::from_utf8_lossy(&bytes).to_string()
    }

    #[tokio::test]
    async fn discussion_text_limit_is_the_same_in_the_stream_and_the_edit_response() {
        let id = "refused-long-message";
        let state = make_state_with_disc(id).await;
        state.config.write().await.server.max_prompt_bytes = 12_345;
        let text = "é".repeat(6_173);
        let send = serde_json::from_value(serde_json::json!({"content": text})).unwrap();
        let body = sse_body_to_string(
            send_message(State(state.clone()), Path(id.into()), Json(send)).await,
        )
        .await;
        assert!(!body.contains("event: accepted"));
        let data = body
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .expect("error event");
        let sent: serde_json::Value = serde_json::from_str(data).unwrap();
        let revision = serde_json::from_value(serde_json::json!({
            "content": text, "message_id": "original", "expected_revision": "one",
            "idempotency_key": Uuid::new_v4().to_string()
        }))
        .unwrap();
        let response = revise_message(State(state), Path(id.into()), Json(revision)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let revised: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for refusal in [sent, revised] {
            assert_eq!(refusal["error_code"], "discussion_text_limit");
            assert_eq!(refusal["error_params"]["max"], "12345");
            assert!(refusal["error"]
                .as_str()
                .is_some_and(|s| s.contains("12346")));
        }
    }

    #[tokio::test]
    async fn discussion_attachment_refusal_reports_the_link_limit() {
        let id = "attachment-limit";
        let state = make_state_with_disc(id).await;
        let max = crate::core::context_files::MAX_PENDING_FILES_PER_DISCUSSION;
        let request = crate::api::discussions::LinkPendingRequest {
            message_id: "original".into(),
            file_ids: Some(vec!["attachment".into(); max + 1]),
        };
        let Json(response) = crate::api::discussions::link_pending_context_files(
            State(state),
            Path(id.into()),
            Json(request),
        )
        .await;
        assert_eq!(
            response.error_code.as_deref(),
            Some("discussion_file_count")
        );
        assert_eq!(response.error_params["max"], max.to_string());
    }

    #[tokio::test]
    async fn retry_endpoint_targets_only_the_failed_agent_and_original_turn() {
        let disc = "d-targeted-retry";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                let user = DiscussionMessage {
                    id: "u-targeted-retry".into(),
                    role: MessageRole::User,
                    channel: MessageChannel::Main,
                    content: "@claude @codex @litellm compare".into(),
                    agent_type: None,
                    timestamp: Utc::now(),
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: None,
                    model: None,
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    lint_report: None,
                    target_agent: None,
                    reply_to_message_id: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                    session_tokens_at_message: None,
                    recovered_partial: false,
                };
                let sort_order = crate::db::discussions::insert_message(conn, disc, &user)?;
                let lite = crate::db::agent_dispatch::enqueue(
                    conn,
                    crate::db::agent_dispatch::NewAgentDispatchJob {
                        id: "j-lite-failed",
                        discussion_id: disc,
                        trigger_message_id: &user.id,
                        trigger_sort_order: sort_order,
                        dedupe_key: "turn:lite",
                        agent_override: Some(&AgentType::LiteLlm),
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                crate::db::agent_dispatch::mark_failed(conn, &lite.id, "vpn")?;
                Ok(())
            })
            .await
            .unwrap();

        let response = retry_agent_dispatch(
            State(state.clone()),
            Path(disc.into()),
            Json(RetryAgentDispatchRequest {
                dispatch_id: "j-lite-failed".into(),
                idempotency_key: "77777777-7777-4777-8777-777777777777".into(),
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let jobs = state
            .db
            .with_conn(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT agent_override_json, trigger_message_id FROM agent_dispatch_jobs
                     WHERE dedupe_key LIKE 'retry:%'",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?))
                })?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap();
        assert_eq!(
            jobs,
            vec![(Some("\"LiteLlm\"".into()), "u-targeted-retry".into())]
        );
    }

    /// Orphan subcase: a dispatch claimed Running with its live token registered
    /// between handler entry and the cancel commit must have that token actually
    /// cancelled — not merely removed from the registry, which left the process
    /// running with no way to stop it.
    #[tokio::test]
    async fn stop_agent_dispatch_cancels_the_live_token_not_a_stale_snapshot() {
        let disc = "d-stop-orphan";
        let state = make_state_with_disc(disc).await;
        let claimed = state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, channel, content,
                                           timestamp, sort_order, received_at)
                     VALUES ('u-orphan', ?1, 'User', 'main', 'go', ?2, 0, ?2)",
                    rusqlite::params![disc, now],
                )?;
                crate::db::agent_dispatch::enqueue(
                    conn,
                    crate::db::agent_dispatch::NewAgentDispatchJob {
                        id: "j-orphan",
                        discussion_id: disc,
                        trigger_message_id: "u-orphan",
                        trigger_sort_order: 0,
                        dedupe_key: "turn:orphan",
                        agent_override: None,
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                Ok(crate::db::agent_dispatch::claim(conn, "j-orphan")?.is_some())
            })
            .await
            .unwrap();
        assert!(claimed, "job must reach Running before the stop");

        // The worker registered its live cancellation token under the dispatch id.
        let token = tokio_util::sync::CancellationToken::new();
        state
            .cancel_registry
            .lock()
            .unwrap()
            .insert("j-orphan".to_string(), token.clone());
        assert!(!token.is_cancelled());

        let _ =
            stop_agent_dispatch(State(state.clone()), Path((disc.into(), "j-orphan".into()))).await;

        // Core assertion: the live process token is actually cancelled, and the
        // DB row is Cancelled (proving the cancel branch ran).
        assert!(
            token.is_cancelled(),
            "the removed token must be cancelled, not orphaned"
        );
        let status = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT status FROM agent_dispatch_jobs WHERE id = 'j-orphan'",
                    [],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(status, "Cancelled");
    }

    /// Gate subcase: a job Cancelled before the worker reaches
    /// `mark_agent_started` must fail the start gate (no provider launched), and
    /// the worker's `CancelGuard` must clean its registry entry on scope exit.
    #[tokio::test]
    async fn cancel_before_mark_agent_started_fails_the_start_gate_and_guard_cleans_up() {
        let disc = "d-stop-gate";
        let state = make_state_with_disc(disc).await;
        {
            let _guard = crate::CancelGuard::insert(&state.cancel_registry, "j-gate".to_string());
            assert!(state.cancel_registry.lock().unwrap().contains_key("j-gate"));

            let started = state
                .db
                .with_conn(move |conn| {
                    let now = chrono::Utc::now().to_rfc3339();
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, channel, content,
                                               timestamp, sort_order, received_at)
                         VALUES ('u-gate', ?1, 'User', 'main', 'go', ?2, 0, ?2)",
                        rusqlite::params![disc, now],
                    )?;
                    crate::db::agent_dispatch::enqueue(
                        conn,
                        crate::db::agent_dispatch::NewAgentDispatchJob {
                            id: "j-gate",
                            discussion_id: disc,
                            trigger_message_id: "u-gate",
                            trigger_sort_order: 0,
                            dedupe_key: "turn:gate",
                            agent_override: None,
                            chain_prompt_ids: &[],
                            batch_item: None,
                            group_id: None,
                            group_concurrency_limit: None,
                        },
                    )?;
                    crate::db::agent_dispatch::claim(conn, "j-gate")?; // Pending -> Running
                                                                       // A stop lands before the provider starts.
                    crate::db::agent_dispatch::cancel_for_discussion_by_id(conn, disc, "j-gate")?;
                    // The gate the worker checks before launching the provider.
                    crate::db::agent_dispatch::mark_agent_started(conn, "j-gate")
                })
                .await
                .unwrap();
            assert!(
                !started,
                "a cancelled job must not pass the start gate — no provider launched"
            );
        }
        // CancelGuard removed its entry on drop — nothing dangling in the registry.
        assert!(!state.cancel_registry.lock().unwrap().contains_key("j-gate"));
    }

    #[tokio::test]
    async fn an_unidentified_peer_is_skipped_as_a_target_instead_of_failing_the_turn() {
        // The bridge joins a CLI it cannot identify as `Unknown`; that peer
        // cannot be addressed by type, but it must not break every turn.
        let disc = "d-unknown-peer";
        let state = make_state_with_disc(disc).await;
        let codex = state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::set_disc_no_agent(conn, disc, true)?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "Unknown",
                    Some("sess-unknown"),
                    "peer",
                )?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-codex"),
                    "peer",
                )
            })
            .await
            .unwrap();

        for target_all in [false, true] {
            let targets = canonical_targets(&state, disc, Vec::new(), target_all)
                .await
                .unwrap();
            assert_eq!(
                targets,
                vec![MessageTarget::cli(AgentType::Codex, codex)],
                "target_all={target_all}"
            );
        }
    }

    #[tokio::test]
    async fn target_all_excludes_the_disabled_discussion_agent() {
        let disc = "d-all-no-agent";
        let state = make_state_with_disc(disc).await;
        let cli_session_id = state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::set_disc_no_agent(conn, disc, true)?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-all"),
                    "peer",
                )
            })
            .await
            .unwrap();

        let targets = canonical_targets(&state, disc, Vec::new(), true)
            .await
            .unwrap();
        assert_eq!(
            targets,
            vec![MessageTarget::cli(AgentType::Codex, cli_session_id)]
        );
    }

    #[tokio::test]
    async fn canonical_targets_keep_explicit_tiers_and_default_target_all_punctual_agents() {
        let disc = "d-tiered-targets";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::update_discussion_agent(conn, disc, &AgentType::LiteLlm)?;
                crate::db::discussions::update_discussion_tier(conn, disc, &ModelTier::Reasoning)?;
                crate::db::discussions::update_discussion_participants(
                    conn,
                    disc,
                    &[AgentType::LiteLlm, AgentType::Codex],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let explicit = canonical_targets(
            &state,
            disc,
            vec![MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Economy)],
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            explicit,
            vec![MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Economy)]
        );

        let all = canonical_targets(&state, disc, Vec::new(), true)
            .await
            .unwrap();
        assert_eq!(
            all,
            vec![
                MessageTarget::discussion_agent(AgentType::LiteLlm).with_tier(ModelTier::Reasoning),
                MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Default),
            ]
        );
    }

    // KT-2399 — a target naming another agent was answered by the room's, silently.
    #[tokio::test]
    async fn a_discussion_agent_target_naming_another_agent_is_refused() {
        let disc = "d-other-agent";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::update_discussion_agent(conn, disc, &AgentType::ClaudeCode)
            })
            .await
            .unwrap();
        let resolve = |target| canonical_targets(&state, disc, vec![target], false);

        let refusal = resolve(MessageTarget::discussion_agent(AgentType::LiteLlm))
            .await
            .unwrap_err();
        assert!(
            refusal.contains("LiteLLM") && refusal.contains("kind `agent`"),
            "{refusal}"
        );
        for target in [
            MessageTarget::discussion_agent(AgentType::ClaudeCode),
            MessageTarget::agent(AgentType::LiteLlm),
        ] {
            assert_eq!(resolve(target.clone()).await.unwrap(), vec![target]);
        }
    }

    #[tokio::test]
    async fn canonical_discussion_agent_target_carries_the_sticky_connection() {
        // KT-545 — the implicit "reply as the discussion's own agent" target
        // must resolve the discussion's sticky connection, or a
        // Custom-connection discussion loses it on every target_all/no-mention
        // round.
        let disc = "d-sticky-connection";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO external_api_connections
                     (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
                     VALUES ('conn-groq', 'Groq', 'groq', 'https://api.groq.com', 'conn-groq', 'other')",
                    [],
                )?;
                crate::db::discussions::update_discussion_agent(conn, disc, &AgentType::Custom)?;
                crate::db::discussions::update_discussion_connection(
                    conn,
                    disc,
                    Some("conn-groq"),
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let all = canonical_targets(&state, disc, Vec::new(), true)
            .await
            .unwrap();
        let discussion_agent_target = all
            .iter()
            .find(|target| target.kind == MessageTargetKind::DiscussionAgent)
            .expect("target_all must include the discussion-agent target");
        assert_eq!(
            discussion_agent_target.connection_id.as_deref(),
            Some("conn-groq")
        );
    }

    /// KT-2347 — « @litellm » in a LiteLLM room names the principal: one run.
    /// Another LiteLLM connection named beside it still runs on its own.
    #[tokio::test]
    async fn the_principal_named_by_its_connection_alias_runs_once() {
        let disc = "d-principal-alias";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO external_api_connections
                     (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
                     VALUES ('conn-litellm', 'LiteLLM', 'litellm', 'http://127.0.0.1:4000', 'conn-litellm', 'litellm')",
                    [],
                )?;
                crate::db::discussions::update_discussion_agent(conn, disc, &AgentType::LiteLlm)?;
                Ok(())
            })
            .await
            .unwrap();
        let alias = MessageTarget {
            connection_id: Some("conn-litellm".into()),
            ..MessageTarget::agent(AgentType::LiteLlm)
        };
        let requested = vec![
            MessageTarget::agent(AgentType::Ollama).with_tier(ModelTier::Default),
            MessageTarget::discussion_agent(AgentType::LiteLlm),
            alias.clone(),
        ];

        let targets = canonical_targets(&state, disc, requested.clone(), false)
            .await
            .unwrap();
        assert_eq!(
            targets
                .iter()
                .map(|target| (target.kind, target.agent_type.clone()))
                .collect::<Vec<_>>(),
            vec![
                (MessageTargetKind::Agent, AgentType::Ollama),
                (MessageTargetKind::DiscussionAgent, AgentType::LiteLlm),
            ]
        );

        // A second LiteLLM connection is another endpoint: the alias of the
        // first is no longer the room's own by elimination, so both run.
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO external_api_connections
                     (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
                     VALUES ('conn-litellm-2', 'LiteLLM 2', 'litellm2', 'http://127.0.0.1:4001', 'conn-litellm-2', 'litellm')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let targets = canonical_targets(&state, disc, requested, false)
            .await
            .unwrap();
        assert_eq!(targets.len(), 3, "{targets:?}");
    }

    async fn response_body_to_string(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("collect response body");
        String::from_utf8_lossy(&bytes).to_string()
    }

    /// The double-responder fix (2026-06-04): with a LIVE MCP agent on the
    /// disc, send_message must persist the human message + broadcast, then
    /// SKIP the local runner (emit `skipped_live_agents`) so the connected
    /// agent is the sole responder. We assert: (a) the skip event is on the
    /// wire, (b) the User message is persisted, (c) NO Agent reply was added
    /// (the runner never ran).
    #[tokio::test]
    async fn send_message_skips_local_runner_when_live_agent_connected() {
        let disc = "d-live-1";
        let state = make_state_with_disc(disc).await;
        // A live MCP agent is connected (status='active', fresh last_seen
        // from create_session).
        let cli_session_id = state
            .db
            .with_conn(move |conn| {
                let session_id = crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-x"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-x"),
                    "listening",
                    300,
                )?;
                Ok(session_id)
            })
            .await
            .unwrap();

        let resp = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "hello peers".into(),
                channel: MessageChannel::Main,
                targets: vec![MessageTarget::cli(AgentType::Codex, cli_session_id)],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some("5fa2fc3c-4b92-4472-9729-faba80bf0525".into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(resp).await;
        assert!(
            body.contains("skipped_live_agents"),
            "expected skip event, got: {body}"
        );
        assert!(body.contains("live_mcp_agents"), "skip reason present");
        let accepted_pos = body.find("event: accepted").expect("accepted event");
        let skipped_pos = body.find("event: skipped_live_agents").expect("skip event");
        assert!(
            accepted_pos < skipped_pos,
            "accepted receipt must be the first event: {body}"
        );

        // User message persisted, and NO Agent message (runner never ran).
        let msgs = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert_eq!(msgs.len(), 1, "only the human message is persisted");
        assert_eq!(msgs[0].role, MessageRole::User);
        assert!(
            !msgs.iter().any(|m| m.role == MessageRole::Agent),
            "no agent reply — the connected agent answers, not Kronn's runner"
        );
    }

    #[tokio::test]
    async fn a_reused_client_message_id_must_match_the_saved_text_and_channel() {
        let disc = "d-content-collision";
        let state = make_state_with_disc(disc).await;
        for (text, channel, accepted) in [
            ("payload-aaa", "note", true),
            ("payload-aaa", "note", true),
            ("payload-bbb", "note", false),
            ("payload-aaa", "main", false),
        ] {
            let req: SendMessageRequest = serde_json::from_value(serde_json::json!({
                "content": text,
                "channel": channel,
                "client_message_id":"50ddb122-3d5d-4d00-9001-f77e7c2ef450"
            }))
            .unwrap();
            let response = send_message(State(state.clone()), Path(disc.into()), Json(req)).await;
            let body = sse_body_to_string(response).await;
            assert_eq!(body.contains("event: accepted"), accepted, "{body}");
            if !accepted {
                assert!(
                    body.contains("event: error") && body.contains("message_id_conflict"),
                    "{body}"
                );
                assert!(!body.contains("payload-aaa") && !body.contains("payload-bbb"));
            }
        }
        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "payload-aaa");
    }

    #[tokio::test]
    async fn retrying_client_message_id_returns_duplicate_receipt_without_rerun() {
        let disc = "d-idempotent";
        let state = make_state_with_disc(disc).await;
        let cli_session_id = state
            .db
            .with_conn(move |conn| {
                let session_id = crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-idempotent"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-idempotent"),
                    "listening",
                    300,
                )?;
                Ok(session_id)
            })
            .await
            .unwrap();

        let client_message_id = "e8618b06-f4ce-42c8-9cb2-cbc0062bc995";
        let first = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "only once".into(),
                channel: MessageChannel::Main,
                targets: vec![MessageTarget::cli(AgentType::Codex, cli_session_id)],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some(client_message_id.into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let first_body = sse_body_to_string(first).await;
        assert!(first_body.contains(r#""duplicate":false"#));
        assert!(first_body.contains("skipped_live_agents"));

        let retry = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "only once".into(),
                channel: MessageChannel::Main,
                targets: vec![MessageTarget::cli(AgentType::Codex, cli_session_id)],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some(client_message_id.into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let retry_body = sse_body_to_string(retry).await;
        assert!(retry_body.contains("event: accepted"));
        assert!(retry_body.contains(r#""duplicate":true"#));
        assert!(
            !retry_body.contains("skipped_live_agents"),
            "duplicate request must stop after the receipt: {retry_body}"
        );
        let changed: SendMessageRequest = serde_json::from_value(serde_json::json!({
            "content":"different request",
            "client_message_id":client_message_id,
            "targets":[MessageTarget::cli(AgentType::Codex,cli_session_id)]
        }))
        .unwrap();
        let response = send_message(State(state.clone()), Path(disc.into()), Json(changed)).await;
        let error = sse_body_to_string(response).await;
        assert!(
            error.contains("message_id_conflict") && !error.contains("event: accepted"),
            "{error}"
        );

        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, client_message_id);
    }

    #[tokio::test]
    async fn deferred_message_receipt_commits_one_pending_dispatch() {
        let disc = "d-durable-outbox";
        let state = make_state_with_disc(disc).await;
        let client_message_id = "4bebde44-bab4-4c86-a14d-8d9cf60e0fa1";

        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "persist this follow-up".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some(client_message_id.into()),
                defer_dispatch: true,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("event: accepted"));
        assert!(body.contains(r#""duplicate":false"#));

        let active = state
            .db
            .with_conn(move |conn| {
                crate::db::agent_dispatch::list_active_for_discussion(
                    conn,
                    disc,
                    &AgentType::ClaudeCode,
                )
            })
            .await
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].trigger_message_id, client_message_id);
        assert_eq!(active[0].status, "Pending");

        let retry = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "persist this follow-up".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some(client_message_id.into()),
                defer_dispatch: true,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let retry_body = sse_body_to_string(retry).await;
        assert!(retry_body.contains(r#""duplicate":true"#));

        let counts = state
            .db
            .with_conn(move |conn| {
                let messages: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM messages WHERE id = ?1",
                    [client_message_id],
                    |row| row.get(0),
                )?;
                let jobs: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE trigger_message_id = ?1",
                    [client_message_id],
                    |row| row.get(0),
                )?;
                Ok((messages, jobs))
            })
            .await
            .unwrap();
        assert_eq!(counts, (1, 1));
    }

    /// A room led by Ollama, with two OpenRouter connections (`@openrouter`,
    /// `@router2`) serving the `Custom` agent.
    async fn ollama_room_with_two_connections(disc: &'static str) -> AppState {
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                for (id, alias) in [("conn-router", "openrouter"), ("conn-router-2", "router2")] {
                    conn.execute(
                        "INSERT INTO external_api_connections
                         (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
                         VALUES (?1, ?2, ?2, 'https://openrouter.ai/api/v1', ?1, 'open_router')",
                        rusqlite::params![id, alias],
                    )?;
                }
                crate::db::discussions::update_discussion_agent(conn, disc, &AgentType::Ollama)?;
                Ok(())
            })
            .await
            .unwrap();
        state
    }

    fn custom_on(connection_id: &str) -> MessageTarget {
        MessageTarget {
            connection_id: Some(connection_id.into()),
            ..MessageTarget::agent(AgentType::Custom)
        }
    }

    /// (trigger, agent override, connection) of every dispatch, in queue order.
    async fn queued_dispatches(state: &AppState) -> Vec<(String, Option<String>, Option<String>)> {
        state
            .db
            .with_conn(|conn| {
                let mut statement = conn.prepare(
                    "SELECT trigger_message_id, agent_override_json, connection_id
                     FROM agent_dispatch_jobs ORDER BY trigger_sort_order, rowid",
                )?;
                let rows =
                    statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap()
    }

    /// KT-2512 — in a room led by Ollama, a Custom connection agent addressed
    /// as a punctual target or by its @mention answers on its own connection;
    /// two connections addressed together each keep theirs, and the principal
    /// still takes the room's own at launch.
    #[tokio::test]
    async fn a_connection_agent_addressed_in_a_room_led_by_another_dispatches_on_its_connection() {
        let disc = "d-connection-target";
        let state = ollama_room_with_two_connections(disc).await;
        let turns = [
            (
                "3c1b0a52-7a1e-4c55-9d0e-0b8f1d2a5e01",
                "a punctual target",
                vec![custom_on("conn-router")],
            ),
            (
                "3c1b0a52-7a1e-4c55-9d0e-0b8f1d2a5e02",
                "@openrouter what do you think?",
                vec![],
            ),
            (
                "3c1b0a52-7a1e-4c55-9d0e-0b8f1d2a5e03",
                "all three of you",
                vec![
                    MessageTarget::discussion_agent(AgentType::Ollama),
                    custom_on("conn-router"),
                    custom_on("conn-router-2"),
                ],
            ),
        ];
        for (message_id, content, targets) in turns.clone() {
            let response = send_message(
                State(state.clone()),
                Path(disc.to_string()),
                Json(SendMessageRequest {
                    content: content.into(),
                    channel: MessageChannel::Main,
                    targets,
                    target_all: false,
                    target_agents: vec![],
                    target_agent: None,
                    client_message_id: Some(message_id.into()),
                    defer_dispatch: true,
                    reply_to_message_id: None,
                    publication_grant: None,
                    publication_proof: None,
                    assistant_secrets: Default::default(),
                    assistant_description: None,
                }),
            )
            .await;
            let body = sse_body_to_string(response).await;
            assert!(body.contains("event: accepted"), "{body}");
        }

        let custom = || Some("\"Custom\"".to_string());
        let on = |id: &str| Some(id.to_string());
        let turn = |index: usize| turns[index].0.to_string();
        assert_eq!(
            queued_dispatches(&state).await,
            vec![
                (turn(0), custom(), on("conn-router")),
                (turn(1), custom(), on("conn-router")),
                (turn(2), None, None),
                (turn(2), custom(), on("conn-router")),
                (turn(2), custom(), on("conn-router-2")),
            ]
        );
    }

    /// KT-2512 — a dispatch runs on the connection it carries, not on the first
    /// connection target of its turn: here the first target dispatches nothing,
    /// on an edit as on a new turn.
    #[tokio::test]
    async fn a_dispatch_keeps_its_own_connection_when_an_earlier_target_dispatches_nothing() {
        let disc = "d-connection-skipped";
        let state = ollama_room_with_two_connections(disc).await;
        let message_id = "5d2e7c41-0f3a-4b8e-a9d6-1c7e2b4f8a10";
        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "before".into(),
                channel: MessageChannel::Main,
                targets: vec![custom_on("conn-router")],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some(message_id.into()),
                defer_dispatch: true,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        assert!(sse_body_to_string(response)
            .await
            .contains("event: accepted"));
        let connections = state
            .db
            .with_conn(move |conn| {
                conn.execute("UPDATE agent_dispatch_jobs SET status = 'Failed'", [])?;
                let targets = [custom_on("conn-router"), custom_on("conn-router-2")];
                let dispatch = |job_id| crate::db::discussions::UserDispatchSpec {
                    job_id,
                    agent_override: Some(&AgentType::Custom),
                    dedupe_key: None,
                    connection_id: Some("conn-router-2"),
                };
                let before = crate::db::discussions::list_messages(conn, disc)?[0].clone();
                crate::db::discussions::revise_message_with_dispatch(
                    conn,
                    crate::db::discussions::ReviseMessageParams {
                        discussion_id: disc,
                        message_id,
                        content: "after",
                        expected_revision: &before.timestamp.to_rfc3339(),
                        idempotency_key: "kt-2512-revision",
                        targets: &targets,
                        dispatches: &[dispatch("j-revised")],
                    },
                )
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
                let next = DiscussionMessage {
                    id: "5d2e7c41-0f3a-4b8e-a9d6-1c7e2b4f8a11".into(),
                    content: "next".into(),
                    ..before
                };
                crate::db::discussions::insert_user_message_with_pending_dispatches(
                    conn,
                    disc,
                    &next,
                    &targets,
                    &[dispatch("j-sent")],
                    false,
                )?;
                let mut statement = conn.prepare(
                    "SELECT id, connection_id FROM agent_dispatch_jobs
                     WHERE id IN ('j-revised', 'j-sent') ORDER BY id",
                )?;
                let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
                Ok(rows.collect::<rusqlite::Result<Vec<(String, Option<String>)>>>()?)
            })
            .await
            .unwrap();
        assert_eq!(
            connections,
            [
                ("j-revised".to_string(), Some("conn-router-2".to_string())),
                ("j-sent".to_string(), Some("conn-router-2".to_string())),
            ],
        );
    }

    #[tokio::test]
    async fn a_text_only_message_starts_every_room_agent_it_names() {
        let disc = "d-text-mentions";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::update_discussion_participants(
                    conn,
                    disc,
                    &[AgentType::Ollama],
                )
            })
            .await
            .unwrap();
        let client_message_id = "0b7f3a52-2f0e-4c71-9a0e-5e3f9d1c2b47";
        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "@claude @ollama each of you, write your file".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some(client_message_id.into()),
                defer_dispatch: true,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        assert!(sse_body_to_string(response)
            .await
            .contains("event: accepted"));

        let started = state
            .db
            .with_conn(move |conn| {
                crate::db::agent_dispatch::list_active_for_discussion(
                    conn,
                    disc,
                    &AgentType::ClaudeCode,
                )
            })
            .await
            .unwrap();
        let mut agents: Vec<AgentType> = started.into_iter().map(|job| job.agent_type).collect();
        agents.sort_by_key(|agent| format!("{agent:?}"));
        assert_eq!(agents, vec![AgentType::ClaudeCode, AgentType::Ollama]);
    }

    #[tokio::test]
    async fn revise_message_is_idempotent_and_rejects_divergent_key_reuse() {
        let disc = "d-revise-handler";
        let state = make_state_with_disc(disc).await;
        let message_id = "2878216c-8d4e-4479-96af-5c801b98b1f1";
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("live-reviser"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("live-reviser"),
                    "listening",
                    300,
                )?;
                crate::db::discussions::insert_message(
                    conn,
                    disc,
                    &DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: Default::default(),
                        id: message_id.into(),
                        role: MessageRole::User,
                        channel: MessageChannel::Main,
                        content: "before".into(),
                        timestamp: Utc::now(),
                        model: None,
                        lint_report: None,
                        agent_type: None,
                        tokens_used: 0,
                        auth_mode: None,
                        model_tier: None,
                        cost_usd: None,
                        author_pseudo: None,
                        author_avatar_email: None,
                        source_msg_id: None,
                        duration_ms: None,
                        target_agent: None,
                        reply_to_message_id: None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let expected_revision = state
            .db
            .with_conn(move |conn| {
                let messages = crate::db::discussions::list_messages(conn, disc)?;
                Ok(serde_json::to_value(&messages[0])?["timestamp"]
                    .as_str()
                    .expect("serialized message timestamp")
                    .to_string())
            })
            .await
            .unwrap();
        assert!(expected_revision.ends_with('Z'));
        let idempotency_key = "de60829d-250d-41b1-bb45-632c22c59f7c";
        let request = ReviseMessageRequest {
            message_id: message_id.into(),
            content: "after".into(),
            expected_revision,
            idempotency_key: idempotency_key.into(),
            targets: vec![],
            target_all: false,
            target_agent: None,
            target_agents: vec![],
            drop_departed_targets: false,
        };

        let first = revise_message(
            State(state.clone()),
            Path(disc.into()),
            Json(request.clone()),
        )
        .await;
        assert_eq!(first.status(), StatusCode::OK);
        let first_body = response_body_to_string(first).await;
        assert!(first_body.contains("event: message_revised"));
        assert!(first_body.contains("\"duplicate\":false"));

        let retry = revise_message(
            State(state.clone()),
            Path(disc.into()),
            Json(request.clone()),
        )
        .await;
        assert_eq!(retry.status(), StatusCode::OK);
        let retry_body = response_body_to_string(retry).await;
        assert!(retry_body.contains("\"duplicate\":true"));

        let conflict = revise_message(
            State(state),
            Path(disc.into()),
            Json(ReviseMessageRequest {
                content: "different payload".into(),
                ..request
            }),
        )
        .await;
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
    }

    /// A joined MCP peer, one User turn addressed to it and one trailing reply.
    /// Returns the peer's session id and the turn's revision.
    async fn seed_peer_turn_with_reply(
        state: &AppState,
        disc: &'static str,
        user_id: &'static str,
    ) -> (i64, String) {
        let session_id = state
            .db
            .with_conn(move |conn| {
                let session_id = crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("live-retry-peer"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("live-retry-peer"),
                    "listening",
                    300,
                )?;
                let message = |id: &str, role: MessageRole, agent_type: Option<AgentType>| {
                    DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: Default::default(),
                        id: id.into(),
                        role,
                        channel: MessageChannel::Main,
                        content: "review this diff".into(),
                        timestamp: Utc::now(),
                        model: None,
                        lint_report: None,
                        agent_type,
                        tokens_used: 0,
                        auth_mode: None,
                        model_tier: None,
                        cost_usd: None,
                        author_pseudo: None,
                        author_avatar_email: None,
                        source_msg_id: None,
                        duration_ms: None,
                        target_agent: None,
                        reply_to_message_id: None,
                    }
                };
                crate::db::discussions::insert_message(
                    conn,
                    disc,
                    &message(user_id, MessageRole::User, None),
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    user_id,
                    &[MessageTarget::cli(AgentType::ClaudeCode, session_id)],
                )?;
                crate::db::discussions::insert_message(
                    conn,
                    disc,
                    &message(
                        "peer-reply",
                        MessageRole::Agent,
                        Some(AgentType::ClaudeCode),
                    ),
                )?;
                Ok(session_id)
            })
            .await
            .unwrap();
        let revision = state
            .db
            .with_conn(move |conn| {
                let messages = crate::db::discussions::list_messages(conn, disc)?;
                let turn = messages
                    .iter()
                    .find(|message| message.id == user_id)
                    .expect("seeded turn");
                Ok(serde_json::to_value(turn)?["timestamp"]
                    .as_str()
                    .expect("serialized message timestamp")
                    .to_string())
            })
            .await
            .unwrap();
        (session_id, revision)
    }

    #[tokio::test]
    async fn a_text_only_revision_dispatches_once_to_the_named_connection() {
        let disc = "d-revise-connection";
        let state = ollama_room_with_two_connections(disc).await;
        let message_id = "u-revise-connection";
        let (_, expected_revision) = seed_peer_turn_with_reply(&state, disc, message_id).await;
        // Only inspect the queued route. No service is needed to answer the turn.
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE external_api_connections SET endpoint = 'http://127.0.0.1:1'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let request = ReviseMessageRequest {
            message_id: message_id.into(),
            content: "@openrouter check this too @openrouter".into(),
            expected_revision,
            idempotency_key: Uuid::new_v4().to_string(),
            targets: vec![],
            target_all: false,
            target_agent: None,
            target_agents: vec![],
            drop_departed_targets: false,
        };
        for _ in 0..2 {
            let response = revise_message(
                State(state.clone()),
                Path(disc.into()),
                Json(request.clone()),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
        }
        let jobs = queued_dispatches(&state).await;
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert_eq!(jobs[0].0, message_id);
        assert_eq!(jobs[0].2.as_deref(), Some("conn-router"));
    }

    async fn count_rows(state: &AppState, table: &'static str, disc: &'static str) -> i64 {
        state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE discussion_id = ?1"),
                    [disc],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap()
    }

    /// KT-1598 — "Retry" is a revision of the last User turn, not a DELETE
    /// followed by an unguarded run. With a joined MCP peer owning the turn it
    /// archives the reply, publishes a revision event and starts no local CLI:
    /// no dispatch job exists and the stream carries nothing but the receipt.
    #[tokio::test]
    async fn retry_through_revise_with_a_live_mcp_peer_starts_no_local_cli() {
        let disc = "d-retry-peer";
        let state = make_state_with_disc(disc).await;
        let (session_id, revision) = seed_peer_turn_with_reply(&state, disc, "u-retry-peer").await;

        let response = revise_message(
            State(state.clone()),
            Path(disc.into()),
            Json(ReviseMessageRequest {
                message_id: "u-retry-peer".into(),
                content: "review this diff".into(),
                expected_revision: revision,
                idempotency_key: Uuid::new_v4().to_string(),
                targets: vec![MessageTarget::cli(AgentType::ClaudeCode, session_id)],
                target_all: false,
                target_agent: None,
                target_agents: vec![],
                drop_departed_targets: false,
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = response_body_to_string(response).await;
        assert!(body.contains("event: message_revised"), "{body}");
        assert!(body.contains("\"dispatch_job_id\":null"), "{body}");
        assert!(
            !body.contains("event: start") && !body.contains("event: chunk"),
            "no local agent may stream: {body}"
        );

        assert_eq!(
            count_rows(&state, "agent_dispatch_jobs", disc).await,
            0,
            "a peer-owned retry must not enqueue a local dispatch"
        );
        assert_eq!(count_rows(&state, "message_revision_events", disc).await, 1);
        assert_eq!(
            count_rows(&state, "message_tombstones", disc).await,
            1,
            "the superseded reply is tombstoned, not just deleted"
        );
        assert_eq!(
            count_rows(&state, "messages", disc).await,
            1,
            "only the retried turn stays in the live projection"
        );
    }

    /// KT-1598 — a retry whose original peer has since left the room must not
    /// dead-end: the departed target is dropped, the default responder takes
    /// the turn (a durable local dispatch) and the receipt says a target was
    /// dropped so the UI can tell the user.
    #[tokio::test]
    async fn retry_drops_a_departed_target_and_falls_back_to_the_default_responder() {
        let disc = "d-retry-departed";
        let state = make_state_with_disc(disc).await;
        let (session_id, revision) =
            seed_peer_turn_with_reply(&state, disc, "u-retry-departed").await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::mark_session_left(conn, session_id)
            })
            .await
            .unwrap();

        let request = |drop_departed_targets: bool| ReviseMessageRequest {
            message_id: "u-retry-departed".into(),
            content: "review this diff".into(),
            expected_revision: revision.clone(),
            idempotency_key: Uuid::new_v4().to_string(),
            targets: vec![MessageTarget::cli(AgentType::ClaudeCode, session_id)],
            target_all: false,
            target_agent: None,
            target_agents: vec![],
            drop_departed_targets,
        };

        // An explicit edit stays strict: naming a departed peer is refused.
        let strict = revise_message(
            State(state.clone()),
            Path(disc.into()),
            Json(request(false)),
        )
        .await;
        assert_eq!(strict.status(), StatusCode::BAD_REQUEST);
        assert_eq!(count_rows(&state, "message_revision_events", disc).await, 0);

        let response =
            revise_message(State(state.clone()), Path(disc.into()), Json(request(true))).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = response_body_to_string(response).await;
        assert!(body.contains("event: message_revised"), "{body}");
        assert!(body.contains("\"dropped_targets\":1"), "{body}");
        assert_eq!(
            count_rows(&state, "agent_dispatch_jobs", disc).await,
            1,
            "the default responder takes the turn through a durable dispatch"
        );
        assert_eq!(
            count_rows(&state, "message_tombstones", disc).await,
            1,
            "the superseded reply is still tombstoned"
        );
    }

    /// KT-1598 — retry while a reply is already running is a 409 whose body
    /// says so, so the UI can show "a reply is already running".
    #[tokio::test]
    async fn retry_while_a_dispatch_is_active_is_a_409_naming_the_running_reply() {
        let disc = "d-retry-busy";
        let state = make_state_with_disc(disc).await;
        let (_, revision) = seed_peer_turn_with_reply(&state, disc, "u-retry-busy").await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::replace_message_targets(conn, "u-retry-busy", &[])?;
                let transaction = conn.unchecked_transaction()?;
                enqueue_dispatches_for_trigger(&transaction, disc, "u-retry-busy", 1, "k-busy")?;
                transaction.commit()?;
                Ok(())
            })
            .await
            .unwrap();

        let response = revise_message(
            State(state.clone()),
            Path(disc.into()),
            Json(ReviseMessageRequest {
                message_id: "u-retry-busy".into(),
                content: "review this diff".into(),
                expected_revision: revision,
                idempotency_key: Uuid::new_v4().to_string(),
                targets: vec![],
                target_all: false,
                target_agent: None,
                target_agents: vec![],
                drop_departed_targets: true,
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = response_body_to_string(response).await;
        assert!(body.contains("already in progress"), "{body}");
        assert_eq!(count_rows(&state, "message_revision_events", disc).await, 0);
    }

    /// KT-1598 — `/run` is the explicit force-retry escape hatch. It takes a
    /// durable local-runner obligation (a pending `force:` dispatch bound to
    /// the latest User turn) instead of launching a bare stream.
    #[tokio::test]
    async fn forced_run_takes_a_durable_runner_obligation() {
        let disc = "d-force-obligation";
        let state = make_state_with_disc(disc).await;
        let _ = seed_peer_turn_with_reply(&state, disc, "u-force").await;
        state
            .db
            .with_conn(move |conn| {
                // A native turn: the discussion agent owns it, not the peer.
                crate::db::discussions::replace_message_targets(conn, "u-force", &[])?;
                let transaction = conn.unchecked_transaction()?;
                let jobs = enqueue_dispatches_for_trigger(&transaction, disc, "u-force", 1, "k-1")?;
                transaction.commit()?;
                assert_eq!(jobs.len(), 1);
                assert_eq!(jobs[0].trigger_message_id, "u-force");
                assert!(jobs[0].dedupe_key.starts_with("force:k-1:"), "{jobs:?}");
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(count_rows(&state, "agent_dispatch_jobs", disc).await, 1);
    }

    /// The same escape hatch on a turn owned by a joined peer must not start a
    /// local CLI either: it takes no obligation and streams nothing.
    #[tokio::test]
    async fn forced_run_on_a_peer_owned_turn_starts_no_local_cli() {
        let disc = "d-force-peer";
        let state = make_state_with_disc(disc).await;
        let _ = seed_peer_turn_with_reply(&state, disc, "u-force-peer").await;

        let response = run_agent(State(state.clone()), Path(disc.into()), None).await;
        let body = sse_body_to_string(response).await;
        assert!(
            !body.contains("event: start") && !body.contains("event: chunk"),
            "{body}"
        );
        assert_eq!(count_rows(&state, "agent_dispatch_jobs", disc).await, 0);
    }

    #[tokio::test]
    async fn no_agent_receives_accepted_before_skip() {
        let disc = "d-no-agent";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                conn.execute("UPDATE discussions SET no_agent = 1 WHERE id = ?1", [disc])?;
                Ok(())
            })
            .await
            .unwrap();

        let response = send_message(
            State(state),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "human only".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some("6661b620-162d-4a8a-9552-33f0896c6835".into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        let accepted_pos = body.find("event: accepted").expect("accepted event");
        let skipped_pos = body
            .find("event: skipped_no_agent")
            .expect("no-agent skip event");
        assert!(
            accepted_pos < skipped_pos,
            "accepted receipt must precede no-agent skip: {body}"
        );
    }

    /// KT-578 — a room whose native agent is off still has readers.
    ///
    /// Without this, an ordinary turn there resolved to no target at all: the
    /// native responder is disabled and no peer was named, so the message
    /// reached nobody and the writer was told nothing. Three turns went that
    /// way on 03/09 before the silence was noticed — and the header, reading
    /// the discussion's `agent` (which survives being switched off), announced
    /// a destination that received none of them.
    #[tokio::test]
    async fn a_turn_naming_nobody_reaches_the_joined_sessions_when_the_native_agent_is_off() {
        let disc = "d-no-agent-joined";
        let state = make_state_with_disc(disc).await;
        let cli_session_id = state
            .db
            .with_conn(move |conn| {
                conn.execute("UPDATE discussions SET no_agent = 1 WHERE id = ?1", [disc])?;
                let session_id = crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("sess-joined"),
                    "peer",
                )?;
                Ok(session_id)
            })
            .await
            .unwrap();

        let resolved = canonical_targets(&state, disc, Vec::new(), false)
            .await
            .expect("an ordinary turn resolves");

        assert_eq!(resolved.len(), 1, "the joined session is the destination");
        assert_eq!(resolved[0].kind, MessageTargetKind::Cli);
        assert_eq!(resolved[0].cli_session_id, Some(cli_session_id));
        assert_eq!(resolved[0].agent_type, AgentType::ClaudeCode);
    }

    /// The other half of the same rule: with the native agent ON, an ordinary
    /// turn still belongs to it. Joined sessions do not steal a turn nobody
    /// addressed to them.
    #[tokio::test]
    async fn a_turn_naming_nobody_still_belongs_to_an_enabled_native_agent() {
        let disc = "d-native-on-joined";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("sess-bystander"),
                    "peer",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resolved = canonical_targets(&state, disc, Vec::new(), false)
            .await
            .expect("an ordinary turn resolves");

        assert!(
            resolved.is_empty(),
            "an enabled native agent owns the turn through its own route, got {resolved:?}"
        );
    }

    #[tokio::test]
    async fn send_message_persists_explicit_target_agent() {
        let disc = "d-target-stamp";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                // Keep the test deterministic: persistence is under test, not
                // launching a real Codex process.
                conn.execute("UPDATE discussions SET no_agent = 1 WHERE id = ?1", [disc])?;
                Ok(())
            })
            .await
            .unwrap();

        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "@codex pouvez-vous vérifier ?".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: Some(AgentType::Codex),
                client_message_id: Some("c4a768c8-48b5-4d64-9fe4-121ebf9c36ac".into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("event: accepted"));
        assert!(
            body.contains("target_not_joined"),
            "an absent target in a no-agent room needs an actionable reason: {body}"
        );

        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].target_agent, Some(AgentType::Codex));
    }

    #[tokio::test]
    async fn accepted_receipt_precedes_agent_preflight_error() {
        let state = make_state_with_disc("existing-disc").await;
        let (response, _completion) =
            super::super::streaming::make_agent_stream_tracked_with_initial_event(
                state,
                "missing-disc".into(),
                None,
                None,
                "test-dispatch".into(),
                accepted_event("3d966785-b7b4-446b-8303-ac28f02a5427", 9, false, None),
            )
            .await;
        let body = sse_body_to_string(response).await;
        let accepted_pos = body.find("event: accepted").expect("accepted event");
        let error_pos = body.find("event: error").expect("preflight error event");
        assert!(
            accepted_pos < error_pos,
            "accepted receipt must precede runner preflight errors: {body}"
        );
    }

    #[tokio::test]
    async fn invalid_client_message_id_is_rejected_without_insert() {
        let disc = "d-invalid-client-id";
        let state = make_state_with_disc(disc).await;
        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "must not persist".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some("not-a-uuid".into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("Invalid client_message_id"));
        assert!(!body.contains("event: accepted"));

        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert!(messages.is_empty());
    }

    #[tokio::test]
    async fn send_message_persists_a_reply_target_from_the_same_discussion() {
        let disc = "d-reply-target";
        // Federated and legacy messages can carry opaque, non-UUID ids.
        let source_id = "wsl-1726cd13dff6";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                let now = Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, timestamp, sort_order
                     ) VALUES (?1, ?2, 'Agent', 'Original answer', ?3, 1)",
                    rusqlite::params![source_id, disc, now],
                )?;
                conn.execute(
                    "UPDATE discussions
                     SET no_agent = 1, next_message_seq = 2, message_count = 1
                     WHERE id = ?1",
                    [disc],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "Follow-up".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some("22222222-2222-4222-8222-222222222222".into()),
                defer_dispatch: false,
                reply_to_message_id: Some(source_id.into()),
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("event: accepted"));

        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].reply_to_message_id.as_deref(), Some(source_id));
    }

    #[tokio::test]
    async fn send_message_rejects_a_reply_target_outside_the_discussion() {
        let disc = "d-missing-reply-target";
        let state = make_state_with_disc(disc).await;

        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: "Follow-up".into(),
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some("33333333-3333-4333-8333-333333333333".into()),
                defer_dispatch: false,
                reply_to_message_id: Some("44444444-4444-4444-8444-444444444444".into()),
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("Reply target not found in this discussion"));
        assert!(!body.contains("event: accepted"));

        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert!(messages.is_empty());
    }

    #[tokio::test]
    async fn stop_cancels_only_the_current_durable_turn() {
        let disc = "d-stop-durable";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                let first = DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                    id: "d9158714-19d4-4dbf-9b7d-0839c93458b7".into(),
                    role: MessageRole::User,
                    channel: MessageChannel::Main,
                    content: "first".into(),
                    timestamp: Utc::now(),
                    model: None,
                    lint_report: None,
                    agent_type: None,
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: None,
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    target_agent: None,
                    reply_to_message_id: None,
                };
                let second = DiscussionMessage {
                    id: "812ee54a-62d6-4426-bf19-b970416958d7".into(),
                    content: "second".into(),
                    ..first.clone()
                };
                crate::db::discussions::insert_user_message_with_dispatch(
                    conn,
                    disc,
                    &first,
                    "j-running",
                    None,
                )?;
                crate::db::discussions::insert_user_message_with_dispatch(
                    conn,
                    disc,
                    &second,
                    "j-pending",
                    None,
                )?;
                crate::db::workflows::ensure_batch_placeholder_workflow(
                    conn,
                    "qp-stop",
                    "Stop batch",
                    None,
                )?;
                crate::db::workflows::insert_run(
                    conn,
                    &crate::models::WorkflowRun {
                        workflow_revision: None,
                        outcome: None,
                        id: "batch-stop".into(),
                        workflow_id: "qp:qp-stop".into(),
                        status: crate::models::RunStatus::Running,
                        trigger_context: None,
                        step_results: vec![],
                        tokens_used: 0,
                        shadow_tokens_used: 0,
                        workspace_path: None,
                        started_at: Utc::now(),
                        finished_at: None,
                        run_type: "batch".into(),
                        batch_total: 2,
                        batch_completed: 0,
                        batch_failed: 0,
                        batch_no_response: 0,
                        batch_name: Some("Stop batch".into()),
                        parent_run_id: None,
                        state: std::collections::HashMap::new(),
                        produced_branches: vec![],
                        concurrency_key: None,
                        triggered_by_run_id: None,
                        relaunched_from_run_id: None,
                        relaunched_as_run_id: None,
                        project_id: None,
                        parent_workflow_id: None,
                        parent_workflow_name: None,
                        parent_run_started_at: None,
                    },
                )?;
                conn.execute(
                    "UPDATE agent_dispatch_jobs
                     SET group_id = 'batch-stop'
                     WHERE id IN ('j-running', 'j-pending')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        state
            .db
            .with_conn(|conn| {
                conn.execute_batch(
                    "CREATE TRIGGER reject_stop_batch_progress
                     BEFORE UPDATE ON workflow_runs
                     BEGIN
                       SELECT RAISE(ABORT, 'forced cancellation progress failure');
                     END;",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let refused = stop_agent(State(state.clone()), Path(disc.into())).await;
        assert_eq!(
            refused.0.data.unwrap()["cancelled"],
            serde_json::Value::Bool(false),
            "a failed batch update must roll the cancellation back"
        );
        state
            .db
            .with_conn(|conn| {
                let job = crate::db::agent_dispatch::get(conn, "j-running")?.unwrap();
                assert!(
                    matches!(
                        job.status,
                        crate::db::agent_dispatch::DispatchStatus::Pending
                            | crate::db::agent_dispatch::DispatchStatus::Running
                    ),
                    "the job must remain retryable after rollback"
                );
                let batch = crate::db::workflows::get_run(conn, "batch-stop")?.unwrap();
                assert_eq!(batch.batch_failed, 0);
                conn.execute_batch("DROP TRIGGER reject_stop_batch_progress;")?;
                Ok(())
            })
            .await
            .unwrap();

        let response = stop_agent(State(state.clone()), Path(disc.into())).await;
        assert_eq!(
            response.0.data.unwrap()["cancelled"],
            serde_json::Value::Bool(true)
        );
        let (running, pending, awaiting, batch) = state
            .db
            .with_conn(move |conn| {
                let running = crate::db::agent_dispatch::get(conn, "j-running")?.unwrap();
                let pending = crate::db::agent_dispatch::get(conn, "j-pending")?.unwrap();
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = ?1",
                    [disc],
                    |row| row.get::<_, bool>(0),
                )?;
                let batch = crate::db::workflows::get_run(conn, "batch-stop")?.unwrap();
                Ok((running, pending, awaiting, batch))
            })
            .await
            .unwrap();
        assert_eq!(
            running.status,
            crate::db::agent_dispatch::DispatchStatus::Cancelled
        );
        assert_eq!(
            pending.status,
            crate::db::agent_dispatch::DispatchStatus::Pending
        );
        assert!(awaiting, "the queued follow-up is still owed");
        assert_eq!(batch.batch_failed, 1);
        assert_eq!(batch.status, crate::models::RunStatus::Running);
    }

    #[tokio::test]
    async fn stop_repairs_stale_awaiting_marker_without_an_active_job() {
        let disc = "d-stale-awaiting";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| crate::db::discussions::set_awaiting_agent(conn, disc, true))
            .await
            .unwrap();

        let response = stop_agent(State(state.clone()), Path(disc.into())).await;
        assert_eq!(
            response.0.data.unwrap()["cancelled"],
            serde_json::Value::Bool(false)
        );

        let awaiting = state
            .db
            .with_conn(move |conn| {
                conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = ?1",
                    [disc],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(anyhow::Error::from)
            })
            .await
            .unwrap();
        assert!(!awaiting);
    }

    #[tokio::test]
    async fn targeted_stop_cancels_only_the_selected_reply_and_its_process() {
        let disc = "d-targeted-stop";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                let now = Utc::now();
                for (sort_order, (message_id, job_id)) in
                    [(1, ("u-old", "j-old")), (2, ("u-new", "j-new"))]
                {
                    conn.execute(
                        "INSERT INTO messages
                         (id, discussion_id, role, channel, content, timestamp, sort_order)
                         VALUES (?1, ?2, 'User', 'main', ?1, ?3, ?4)",
                        rusqlite::params![message_id, disc, now.to_rfc3339(), sort_order],
                    )?;
                    crate::db::agent_dispatch::enqueue(
                        conn,
                        crate::db::agent_dispatch::NewAgentDispatchJob {
                            id: job_id,
                            discussion_id: disc,
                            trigger_message_id: message_id,
                            trigger_sort_order: sort_order,
                            dedupe_key: job_id,
                            agent_override: Some(&AgentType::ClaudeCode),
                            chain_prompt_ids: &[],
                            batch_item: None,
                            group_id: None,
                            group_concurrency_limit: None,
                        },
                    )?;
                }
                crate::db::discussions::set_awaiting_agent(conn, disc, true)?;
                crate::db::agent_dispatch::claim(conn, "j-old")?;
                Ok(())
            })
            .await
            .unwrap();

        let old_token = tokio_util::sync::CancellationToken::new();
        let new_token = tokio_util::sync::CancellationToken::new();
        {
            let mut registry = state.cancel_registry.lock().unwrap();
            registry.insert("j-old".into(), old_token.clone());
            registry.insert("j-new".into(), new_token.clone());
        }

        let response =
            stop_agent_dispatch(State(state.clone()), Path((disc.into(), "j-old".into()))).await;
        let data = response.0.data.unwrap();
        assert_eq!(data["cancelled"], true);
        assert_eq!(data["still_awaiting"], true);
        assert!(old_token.is_cancelled());
        assert!(
            !new_token.is_cancelled(),
            "the newer sibling must keep running"
        );

        state
            .db
            .with_conn(move |conn| {
                assert_eq!(
                    crate::db::agent_dispatch::get(conn, "j-old")?
                        .unwrap()
                        .status,
                    crate::db::agent_dispatch::DispatchStatus::Cancelled,
                );
                assert_eq!(
                    crate::db::agent_dispatch::get(conn, "j-new")?
                        .unwrap()
                        .status,
                    crate::db::agent_dispatch::DispatchStatus::Pending,
                );
                assert!(crate::db::agent_dispatch::has_active_for_discussion(
                    conn, disc
                )?);
                Ok(())
            })
            .await
            .unwrap();
    }

    /// A `paused` session is NOT a live responder, so send_message must
    /// NOT skip. We can't drive make_agent_stream (it launches a real CLI)
    /// in a unit test, so we assert the decision input directly: with only
    /// a paused session, count_live_participants is 0 → the guard is not
    /// taken. (The skip-path behaviour itself is covered above.)
    #[tokio::test]
    async fn send_message_does_not_skip_when_only_paused_agent() {
        let disc = "d-paused-1";
        let state = make_state_with_disc(disc).await;
        let pk = state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "Codex",
                    Some("sess-p"),
                    "peer",
                )
            })
            .await
            .unwrap();
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::set_session_status(conn, pk, "paused")
            })
            .await
            .unwrap();

        let live = state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::count_live_participants(conn, disc)
            })
            .await
            .unwrap();
        assert_eq!(
            live, 0,
            "paused agent is not a live responder → Kronn would still answer"
        );
    }

    #[tokio::test]
    async fn typed_target_identity_selects_exact_responder_class() {
        let disc = "d-targeted-policy";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-live"),
                    "owner",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-live"),
                    "listening",
                    300,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let untargeted = human_dispatch_route(&state, disc, None).await;
        let codex =
            human_dispatch_route(&state, disc, Some(&MessageTarget::agent(AgentType::Codex))).await;
        let claude_cli = human_dispatch_route(
            &state,
            disc,
            Some(&MessageTarget::cli(AgentType::ClaudeCode, 1)),
        )
        .await;

        assert_eq!(untargeted, DispatchRoute::NativePrincipal);
        assert_eq!(
            codex,
            DispatchRoute::TargetedNative(AgentType::Codex),
            "a punctual Codex target must not be swallowed by a joined Claude CLI"
        );
        assert_eq!(
            claude_cli,
            DispatchRoute::JoinedPeers,
            "an exact CLI identity owns only its explicitly addressed turn"
        );
    }

    #[tokio::test]
    async fn paced_waiting_peer_owns_turn_until_its_poll_deadline_expires() {
        let disc = "d-paced-responder";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-paced"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-paced"),
                    "waiting",
                    -1,
                )?;
                crate::db::discussion_sessions::set_next_poll_at(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-paced"),
                    chrono::Utc::now() + chrono::Duration::seconds(60),
                )
            })
            .await
            .unwrap();

        let target = MessageTarget::cli(AgentType::ClaudeCode, 1);
        let waiting_route = human_dispatch_route(&state, disc, Some(&target)).await;
        assert_eq!(
            waiting_route,
            DispatchRoute::JoinedPeers,
            "a human turn inside the server-paced gap must not spawn a duplicate native agent"
        );

        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::set_next_poll_at(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-paced"),
                    chrono::Utc::now() - chrono::Duration::seconds(121),
                )
            })
            .await
            .unwrap();
        let expired_route = human_dispatch_route(&state, disc, Some(&target)).await;
        assert_eq!(
            expired_route,
            DispatchRoute::JoinedPeers,
            "a durable CLI addressee remains the owner across pacing windows"
        );
    }

    #[tokio::test]
    async fn expired_peer_activity_falls_back_without_removing_sticky_membership() {
        let disc = "d-expired-responder";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-expired"),
                    "peer",
                )?;
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    disc,
                    "ClaudeCode",
                    Some("claude-expired"),
                    "listening",
                    -100,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let targeted_route = human_dispatch_route(
            &state,
            disc,
            Some(&MessageTarget::agent(AgentType::ClaudeCode)),
        )
        .await;
        let untargeted_route = human_dispatch_route(&state, disc, None).await;
        let sticky_members = state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::count_live_participants(conn, disc)
            })
            .await
            .unwrap();

        assert_eq!(
            targeted_route,
            DispatchRoute::TargetedNative(AgentType::ClaudeCode)
        );
        assert_eq!(untargeted_route, DispatchRoute::NativePrincipal);
        assert_eq!(
            sticky_members, 1,
            "dispatch freshness must not detach the participant from the room"
        );
    }

    /// A run that dies in make_agent_stream's
    /// preflight (here: Isolated disc whose worktree re-lock fails because
    /// the project path isn't a git repo) must NOT leave awaiting_agent=1,
    /// or the next boot reconcile appends a bogus interruption notice.
    /// The marker is set after every preflight early-return, so this path
    /// never touches it.
    #[tokio::test]
    async fn run_agent_preflight_failure_leaves_no_awaiting_marker() {
        let disc = "d-relock-fail";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE discussions SET workspace_mode = 'Isolated',
                            workspace_path = NULL, worktree_branch = 'kronn/test-relock'
                     WHERE id = ?1",
                    rusqlite::params![disc],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = run_agent(State(state.clone()), Path(disc.to_string()), None).await;
        let body = sse_body_to_string(resp).await;
        assert!(
            body.contains("error"),
            "re-lock preflight must fail, got: {body}"
        );

        let awaiting: i64 = state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = ?1",
                    rusqlite::params![disc],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(
            awaiting, 0,
            "failed preflight must not leave the disc marked as owed a run"
        );
    }

    /// KT-1607 — `/run` on a dispatch that already failed (here a replayed
    /// idempotency key) used to answer a bare `complete`, which read as a run
    /// that finished. It must say the run failed and why.
    #[tokio::test]
    async fn run_on_a_failed_dispatch_reports_the_failure_not_a_bare_complete() {
        let disc = "d-run-replay";
        let key = Uuid::new_v4().to_string();
        let state = make_state_with_disc(disc).await;
        let dedupe_key = format!("force:{key}:0:discussion-agent:default");
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::insert_message(
                    conn,
                    disc,
                    &DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: Default::default(),
                        id: "user-run-replay".into(),
                        role: MessageRole::User,
                        channel: MessageChannel::Main,
                        content: "review this diff".into(),
                        timestamp: Utc::now(),
                        model: None,
                        lint_report: None,
                        agent_type: None,
                        tokens_used: 0,
                        auth_mode: None,
                        model_tier: None,
                        cost_usd: None,
                        author_pseudo: None,
                        author_avatar_email: None,
                        source_msg_id: None,
                        duration_ms: None,
                        target_agent: None,
                        reply_to_message_id: None,
                    },
                )?;
                crate::db::agent_dispatch::enqueue_for_latest_user(
                    conn,
                    crate::db::agent_dispatch::NewLatestUserDispatch {
                        id: "job-run-replay",
                        discussion_id: disc,
                        dedupe_key: &dedupe_key,
                        agent_override: None,
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                crate::db::agent_dispatch::mark_failed(
                    conn,
                    "job-run-replay",
                    "HTTP 413 from the provider",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = run_agent(
            State(state.clone()),
            Path(disc.to_string()),
            Some(Json(RunAgentRequest {
                idempotency_key: Some(key),
            })),
        )
        .await;
        let body = sse_body_to_string(resp).await;
        assert!(
            body.contains("event: error"),
            "must report an error: {body}"
        );
        assert!(body.contains("HTTP 413 from the provider"), "{body}");
        assert!(body.contains("job-run-replay"), "{body}");
    }

    /// The counterpart: a dispatch that is merely queued or running is not a
    /// failure, so the absence of a stream there stays a plain `complete`.
    #[tokio::test]
    async fn a_queued_or_running_dispatch_is_not_reported_as_a_failed_run() {
        use crate::db::agent_dispatch::{AgentDispatchJob, DispatchStatus, MAX_DISPATCH_ATTEMPTS};
        let job_after = |status, last_error: Option<&str>, attempts: u32| {
            let now = Utc::now();
            AgentDispatchJob {
                id: "j".into(),
                discussion_id: "d".into(),
                trigger_message_id: "m".into(),
                trigger_sort_order: 1,
                dedupe_key: "k".into(),
                agent_override: None,
                chain_prompt_ids: Vec::new(),
                next_chain_index: 0,
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
                status,
                attempts,
                turn_attempts: 0,
                available_at: now,
                claimed_at: None,
                agent_started_at: None,
                completed_at: None,
                last_error: last_error.map(str::to_string),
                failure_kind: None,
                watchdog_redispatches: 0,
                created_at: now,
                updated_at: now,
                progress_phase: None,
                progress_detail: None,
                last_progress_at: None,
                connection_id: None,
            }
        };
        let job = |status, last_error: Option<&str>| job_after(status, last_error, 0);
        assert!(run_not_started_event(&job(DispatchStatus::Running, None)).is_none());
        assert!(run_not_started_event(&job(DispatchStatus::Pending, None)).is_none());
        assert!(run_not_started_event(&job(DispatchStatus::Completed, None)).is_none());
        assert!(run_not_started_event(&job(DispatchStatus::Failed, None)).is_some());
        assert!(run_not_started_event(&job(DispatchStatus::Cancelled, None)).is_some());
        // What the client actually receives, `complete` included.
        let wire = |event: Event| sse_body_to_string(sse_events(vec![event]));
        // Failed and cancelled are settled: a terminal `error`.
        for settled in [DispatchStatus::Failed, DispatchStatus::Cancelled] {
            let body = wire(run_not_started_event(&job(settled, Some("boom"))).unwrap()).await;
            assert!(body.contains("event: error"), "{body}");
        }
        // Pending with attempts left is waiting for its automatic retry: the
        // client treats `error` as terminal, so it must NOT be one.
        let retrying = job_after(
            DispatchStatus::Pending,
            Some("boom"),
            MAX_DISPATCH_ATTEMPTS - 1,
        );
        let body = wire(run_not_started_event(&retrying).unwrap()).await;
        assert!(
            !body.contains("event: error"),
            "retry-pending is not an error: {body}"
        );
        assert!(body.contains("event: log"), "{body}");
        assert!(body.contains("Retrying") && body.contains("boom"), "{body}");
        assert!(body.contains("retry_at"), "{body}");
        // Pending with the attempts used up will never retry: settled failure.
        let exhausted = job_after(DispatchStatus::Pending, Some("boom"), MAX_DISPATCH_ATTEMPTS);
        let body = wire(run_not_started_event(&exhausted).unwrap()).await;
        assert!(
            body.contains("event: error"),
            "exhausted is an error: {body}"
        );
        assert!(
            body.contains("boom") && !body.contains("event: log"),
            "{body}"
        );
    }

    /// A BATCH child is pre-marked awaiting_agent=1 at enqueue
    /// (create_batch_run) and its SSE stream has no consumer. A preflight
    /// failure must behave like the agent-start-failed arm: persist the
    /// error in the thread, clear the marker (no bogus boot notice) and
    /// bump the batch counters (no run stuck at n-1/N).
    #[tokio::test]
    async fn batch_child_preflight_failure_persists_error_and_settles_the_batch() {
        let disc = "d-batch-relock";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                     VALUES ('wf-r12', 'r12', '{}', '[]', ?1, ?1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO workflow_runs (id, workflow_id, run_type, status, started_at, batch_total)
                     VALUES ('run-r12', 'wf-r12', 'batch', 'Running', ?1, 1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "UPDATE discussions SET workflow_run_id = 'run-r12', awaiting_agent = 1,
                            workspace_mode = 'Isolated', workspace_path = NULL,
                            worktree_branch = 'kronn/test-relock'
                     WHERE id = ?1",
                    rusqlite::params![disc],
                )?;
                crate::db::discussions::insert_message(
                    conn,
                    disc,
                    &DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: Default::default(),
                        id: "user-batch-relock".into(),
                        role: MessageRole::User,
                        channel: MessageChannel::Main,
                        content: "run batch child".into(),
                        timestamp: Utc::now(),
                        model: None,
                        lint_report: None,
                        agent_type: None,
                        tokens_used: 0,
                        auth_mode: None,
                        model_tier: None,
                        cost_usd: None,
                        author_pseudo: None,
                        author_avatar_email: None,
                        source_msg_id: None,
                        duration_ms: None,
                        target_agent: None,
        reply_to_message_id: None,
                    },
                )?;
                crate::db::agent_dispatch::enqueue_for_latest_user(
                    conn,
                    crate::db::agent_dispatch::NewLatestUserDispatch {
                        id: "job-batch-relock",
                        discussion_id: disc,
                        dedupe_key: "message:user-batch-relock",
                        agent_override: None,
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: Some("run-r12"),
                        group_concurrency_limit: None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = crate::api::discussions::runtime::stream_dispatch_job(
            state.clone(),
            "job-batch-relock".to_string(),
            None,
        )
        .await
        .expect("durable batch child stream");
        let body = sse_body_to_string(resp).await;
        assert!(
            body.contains("error"),
            "re-lock preflight must fail, got: {body}"
        );

        let settled = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                let failed = state
                    .db
                    .with_conn(|conn| {
                        Ok(conn.query_row(
                            "SELECT batch_failed FROM workflow_runs WHERE id = 'run-r12'",
                            [],
                            |row| row.get::<_, i64>(0),
                        )?)
                    })
                    .await
                    .unwrap();
                if failed == 1 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(settled.is_ok(), "durable preflight settlement timed out");

        let (awaiting, batch_failed): (i64, i64) = state
            .db
            .with_conn(move |conn| {
                let awaiting = conn.query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = ?1",
                    rusqlite::params![disc],
                    |r| r.get(0),
                )?;
                let failed = conn.query_row(
                    "SELECT batch_failed FROM workflow_runs WHERE id = 'run-r12'",
                    [],
                    |r| r.get(0),
                )?;
                Ok((awaiting, failed))
            })
            .await
            .unwrap();
        assert_eq!(
            awaiting, 0,
            "enqueue-time marker must be cleared on preflight failure"
        );
        assert_eq!(
            batch_failed, 1,
            "the child must count as failed so the batch can finish"
        );

        let msgs = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert!(
            msgs.iter()
                .any(|m| m.role == MessageRole::System && m.content.starts_with("Erreur:")),
            "the preflight error must be persisted in the thread (fire-and-forget child)"
        );
    }

    /// KT-619 — this endpoint cannot tell a human from a worker (no caller
    /// identity, and loopback waives auth), so it publishes no card at all
    /// until a verified publication authority exists.
    #[tokio::test]
    async fn send_message_does_not_publish_an_unverified_human_card() {
        let disc = "d-human-important";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                conn.execute("UPDATE discussions SET no_agent = 1 WHERE id = ?1", [disc])?;
                Ok(())
            })
            .await
            .unwrap();

        let fence = format!(
            "Décision prise.\n\n```kronn-important\n{}\n```\n",
            serde_json::json!({
                "version": crate::db::discussion_important::IMPORTANT_SCHEMA_VERSION,
                "category": "decision",
                "dedup_key": "kt-619.human-card",
                "title": "Titre",
                "highlight": "Le point essentiel.",
                "impact": "Conséquence concrète.",
                "action_required": { "required": false },
            })
        );

        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(SendMessageRequest {
                content: fence,
                channel: MessageChannel::Main,
                targets: vec![],
                target_all: false,
                target_agents: vec![],
                target_agent: None,
                client_message_id: Some("f2f1a6a0-9e2b-4c9a-9b1d-9f7e9a9c5d21".into()),
                defer_dispatch: false,
                reply_to_message_id: None,
                publication_grant: None,
                publication_proof: None,
                assistant_secrets: Default::default(),
                assistant_description: None,
            }),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("event: accepted"), "message accepted: {body}");

        let disc_owned = disc.to_string();
        let list = state
            .db
            .with_conn(move |conn| crate::db::discussion_important::list(conn, &disc_owned, None))
            .await
            .unwrap();
        assert_eq!(
            list.total, 0,
            "an unverified caller must not publish, however it labels itself"
        );
    }

    /// KT-619 — the human path, which exists again now that there is something
    /// to verify. A grant plus its proof publishes; the review found that a
    /// human could enrol a credential and still not publish anything, because
    /// this endpoint refused every fence unconditionally.
    #[tokio::test]
    async fn send_message_publishes_a_card_for_a_human_grant_and_its_proof() {
        assert_human_card_receipt(false, "valid", "decision").await;
    }

    #[tokio::test]
    async fn deferred_human_card_survives_a_lost_receipt_without_duplicate_publication() {
        assert_human_card_receipt(true, "valid", "decision").await;
    }

    #[tokio::test]
    async fn deferred_human_card_refusals_preserve_text_and_never_upgrade_a_replayed_message() {
        for proof_case in ["missing", "revoked", "expired", "wrong_body"] {
            assert_human_card_receipt(true, proof_case, "decision").await;
        }
    }

    #[tokio::test]
    async fn information_human_card_uses_the_same_authority_and_retry_contract() {
        assert_human_card_receipt(true, "valid", "information").await;
        assert_human_card_receipt(true, "missing", "information").await;
    }

    async fn assert_human_card_receipt(
        defer_dispatch: bool,
        proof_case: &'static str,
        category: &'static str,
    ) {
        let disc = "d-human-grant";
        let state = make_state_with_disc(disc).await;
        state
            .db
            .with_conn(move |conn| {
                conn.execute("UPDATE discussions SET no_agent = 1 WHERE id = ?1", [disc])?;
                Ok(())
            })
            .await
            .unwrap();

        let fence = format!(
            "Décision prise.\n\n```kronn-important\n{}\n```\n",
            serde_json::json!({
                "version": crate::db::discussion_important::IMPORTANT_SCHEMA_VERSION,
                "category": category,
                "dedup_key": "kt-619.human-grant",
                "title": "Titre",
                "highlight": "Le point essentiel.",
                "impact": "Conséquence concrète.",
                "action_required": { "required": false },
            })
        );

        let body_for_proof = fence.clone();
        let disc_for_proof = disc.to_string();
        let (grant, proof) = state
            .db
            .with_conn(move |conn| {
                // This handler test needs database authority, not delivery to
                // a host file. Bootstrap file semantics have dedicated tests.
                let admin = crate::db::human_credentials::create_admin_secret(
                    conn,
                    "/synthetic/operator/private/credential",
                )?;
                let authority = crate::db::human_credentials::authorise_enrolment(conn, &admin)?
                    .expect("the admin secret authorises");
                let (row, grant) = crate::db::human_credentials::enrol(
                    conn,
                    &authority,
                    crate::db::human_credentials::GrantRole::Human,
                    "Romu",
                )?;
                let issued_body = if proof_case == "wrong_body" {
                    format!("{body_for_proof}different")
                } else {
                    body_for_proof
                };
                let issued_at = if proof_case == "expired" {
                    chrono::Utc::now() - chrono::Duration::days(1)
                } else {
                    chrono::Utc::now()
                };
                let proof = crate::db::human_credentials::issue_proof(
                    conn,
                    &grant,
                    &disc_for_proof,
                    &issued_body,
                    issued_at,
                )
                .expect("a live human grant is issued a proof");
                if proof_case == "revoked" {
                    assert!(crate::db::human_credentials::revoke(
                        conn,
                        &row.id,
                        "test revoke"
                    )?);
                }
                Ok((grant.expose().to_string(), proof))
            })
            .await
            .unwrap();

        let request = |grant, proof| SendMessageRequest {
            content: fence.clone(),
            channel: MessageChannel::Main,
            targets: vec![],
            target_all: false,
            target_agents: vec![],
            target_agent: None,
            client_message_id: Some("9c1f0d2e-77aa-4f3b-9d51-4b2e6a8c1f70".into()),
            defer_dispatch,
            reply_to_message_id: None,
            publication_grant: grant,
            publication_proof: proof,
            assistant_secrets: Default::default(),
            assistant_description: None,
        };
        let response = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(request(
                (proof_case != "missing").then(|| grant.clone()),
                Some(proof),
            )),
        )
        .await;
        let body = sse_body_to_string(response).await;
        assert!(body.contains("event: accepted"), "message accepted: {body}");

        // A retry has a fresh proof (or none if the grant was revoked), but
        // the same message UUID. It must not create a second message/card or
        // retroactively promote text whose original card was refused.
        let retry_grant = grant.clone();
        let retry_body = fence.clone();
        let fresh_proof = state
            .db
            .with_conn(move |conn| {
                Ok(crate::db::human_credentials::issue_proof(
                    conn,
                    &crate::db::human_credentials::Secret::new(retry_grant),
                    disc,
                    &retry_body,
                    chrono::Utc::now(),
                )
                .ok())
            })
            .await
            .unwrap();
        let retry = send_message(
            State(state.clone()),
            Path(disc.to_string()),
            Json(request(Some(grant), fresh_proof)),
        )
        .await;
        let retry_body = sse_body_to_string(retry).await;
        assert!(
            retry_body.contains(r#""duplicate":true"#),
            "duplicate receipt: {retry_body}"
        );
        let messages = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, disc))
            .await
            .unwrap();
        assert_eq!(messages.len(), 1, "{proof_case}: stable message identity");
        assert_eq!(messages[0].content, fence, "{proof_case}: text survives");

        let disc_owned = disc.to_string();
        let list = state
            .db
            .with_conn(move |conn| crate::db::discussion_important::list(conn, &disc_owned, None))
            .await
            .unwrap();
        if proof_case == "valid" {
            assert_eq!(list.total, 1, "a human grant and its proof must publish");
            assert_eq!(list.items[0].category.as_str(), category);
            assert_eq!(
                list.items[0].author_kind,
                crate::db::discussion_important::ImportantAuthorKind::Human
            );
            assert_eq!(list.items[0].author_label, "Human");
        } else {
            assert_eq!(
                list.total, 0,
                "{proof_case}: refused card is never added on replay"
            );
        }
        let (status, Json(filtered)) = crate::api::discussion_important::list(
            State(state.clone()),
            Path(disc.to_string()),
            axum::extract::Query(crate::api::discussion_important::ImportantQuery {
                category: Some(category.into()),
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
        assert_eq!(filtered.data.unwrap().total, list.total);
        let (status, _) = crate::api::discussion_important::list(
            State(state),
            Path(disc.to_string()),
            axum::extract::Query(crate::api::discussion_important::ImportantQuery {
                category: Some("unknown".into()),
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    }

    const STOP_PARENT: &str = "d-stop-parent";
    const STOP_CHILD: &str = "d-stop-child";
    const STOP_DISPATCH: &str = "j-stop-worker";

    fn stop_test_actor() -> crate::models::PlanningActor {
        crate::models::PlanningActor {
            kind: crate::models::PlanningActorKind::Backend,
            id: Some("orchestrator".into()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        }
    }

    /// KT-1782 — a task worker at work: a `Working` execution whose running
    /// dispatch `STOP_DISPATCH` sits in its own room `STOP_CHILD`, under the
    /// principal room `STOP_PARENT`. Returns the state and the execution id.
    async fn task_worker_at_work() -> (AppState, String) {
        let state = make_state_with_disc(STOP_PARENT).await;
        let execution_id = state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at)
                     VALUES (?1, 'Worker room', ?2, ?2)",
                    rusqlite::params![STOP_CHILD, now],
                )?;
                conn.execute(
                    "INSERT INTO planning_tasks
                     (id, task_number, title, status, created_at, updated_at)
                     VALUES ('t-stop', 9910, 'Stopped', 'todo', ?1, ?1)",
                    [&now],
                )?;
                let actor = stop_test_actor();
                let execution = crate::db::orchestration::launch_single_task(
                    conn,
                    &crate::models::LaunchSingleTaskInput::new("t-stop", STOP_PARENT),
                    &actor,
                )?
                .execution;
                for status in [
                    crate::models::TaskExecutionStatus::Provisioning,
                    crate::models::TaskExecutionStatus::Working,
                ] {
                    crate::db::orchestration::transition_execution(
                        conn,
                        &execution.id,
                        status,
                        &actor,
                        serde_json::json!({}),
                    )?;
                }
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order, received_at)
                     VALUES ('u-stop', ?1, 'User', 'go', ?2, 1, ?2)",
                    rusqlite::params![STOP_CHILD, now],
                )?;
                crate::db::agent_dispatch::enqueue_for_latest_user(
                    conn,
                    crate::db::agent_dispatch::NewLatestUserDispatch {
                        id: STOP_DISPATCH,
                        discussion_id: STOP_CHILD,
                        dedupe_key: "message:u-stop",
                        agent_override: Some(&AgentType::Ollama),
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                crate::db::agent_dispatch::claim(conn, STOP_DISPATCH)?
                    .expect("the worker dispatch must reach Running");
                crate::db::orchestration::attach_execution_dispatch(
                    conn,
                    &execution.id,
                    STOP_DISPATCH,
                )?;
                crate::db::orchestration::set_execution_sub_discussion(
                    conn,
                    &execution.id,
                    STOP_CHILD,
                )?;
                Ok(execution.id)
            })
            .await
            .unwrap();
        (state, execution_id)
    }

    async fn stopped_worker_notices(state: &AppState) -> i64 {
        state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM messages WHERE id LIKE 'orch-worker-stopped:%'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap()
    }

    async fn dispatch_status(state: &AppState, dispatch_id: &'static str) -> String {
        state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT status FROM agent_dispatch_jobs WHERE id = ?1",
                    [dispatch_id],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap()
    }

    /// What a stop leaves behind: the execution parked for one resume, and the
    /// principal told about this exact dispatch in its own room.
    async fn assert_parked_by_the_stop(state: &AppState, execution_id: &str) {
        let execution_id = execution_id.to_string();
        state
            .db
            .with_conn(move |conn| {
                let execution = crate::db::orchestration::get_task_execution(conn, &execution_id)?
                    .expect("execution must remain queryable");
                assert_eq!(
                    execution.status,
                    crate::models::TaskExecutionStatus::Interrupted
                );
                assert_eq!(
                    execution.interrupted_from_status,
                    Some(crate::models::TaskExecutionStatus::Working)
                );
                let recovery =
                    crate::db::orchestration::get_execution_recovery(conn, &execution_id)?
                        .expect("a stopped worker is parked for a decision");
                assert_eq!(
                    recovery.recovery_action,
                    crate::models::ExecutionRecoveryAction::ResumeWorker
                );
                assert!(recovery.pending);
                assert_eq!(recovery.recovery_reason, "worker_stopped_without_delivery");
                let notice_id = format!("orch-worker-stopped:{execution_id}:{STOP_DISPATCH}");
                let (room, notice): (String, String) = conn.query_row(
                    "SELECT discussion_id, content FROM messages WHERE id = ?1",
                    [&notice_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                assert_eq!(room, STOP_PARENT);
                assert!(
                    notice.contains("Worker arrêté sans livraison durable"),
                    "{notice}"
                );
                let targets = crate::db::discussions::list_message_targets(conn, &notice_id)?;
                assert_eq!(targets.len(), 1, "the notice is aimed at the principal");
                assert_eq!(targets[0].kind, MessageTargetKind::DiscussionAgent);
                Ok(())
            })
            .await
            .unwrap();
    }

    /// KT-1782 — the Stop of one response parks the worker's execution before
    /// the handler answers: no clock and no restart is needed to free it.
    #[tokio::test]
    async fn stopping_a_task_worker_dispatch_interrupts_its_execution_in_the_same_request() {
        let (state, execution_id) = task_worker_at_work().await;

        let Json(reply) = stop_agent_dispatch(
            State(state.clone()),
            Path((STOP_CHILD.into(), STOP_DISPATCH.into())),
        )
        .await;

        assert_eq!(reply.data.expect("stop answer")["cancelled"], true);
        assert_eq!(dispatch_status(&state, STOP_DISPATCH).await, "Cancelled");
        assert_parked_by_the_stop(&state, &execution_id).await;
    }

    /// KT-1782 — the room Stop names no dispatch: it parks the execution whose
    /// worker it just stopped.
    #[tokio::test]
    async fn the_room_stop_interrupts_the_working_execution_of_that_room() {
        let (state, execution_id) = task_worker_at_work().await;

        let Json(reply) = stop_agent(State(state.clone()), Path(STOP_CHILD.to_string())).await;

        assert_eq!(reply.data.expect("stop answer")["cancelled"], true);
        assert_eq!(dispatch_status(&state, STOP_DISPATCH).await, "Cancelled");
        assert_parked_by_the_stop(&state, &execution_id).await;
    }

    /// KT-1782 — the stop never fails on the parking: a refused notice undoes
    /// the parking alone, the dispatch is cancelled and the handler answers.
    #[tokio::test]
    async fn a_parking_that_fails_never_fails_the_stop() {
        for room_stop in [false, true] {
            let (state, execution_id) = task_worker_at_work().await;
            state
                .db
                .with_conn(|conn| {
                    conn.execute_batch(
                        "CREATE TRIGGER refuse_stopped_notice BEFORE INSERT ON messages
                         WHEN NEW.id LIKE 'orch-worker-stopped:%'
                         BEGIN SELECT RAISE(ABORT, 'notice refused'); END;",
                    )?;
                    Ok(())
                })
                .await
                .unwrap();

            let Json(reply) = if room_stop {
                stop_agent(State(state.clone()), Path(STOP_CHILD.to_string())).await
            } else {
                stop_agent_dispatch(
                    State(state.clone()),
                    Path((STOP_CHILD.into(), STOP_DISPATCH.into())),
                )
                .await
            };

            assert_eq!(
                reply.data.expect("the stop must answer")["cancelled"],
                true,
                "room_stop={room_stop}"
            );
            assert_eq!(dispatch_status(&state, STOP_DISPATCH).await, "Cancelled");
            assert_eq!(stopped_worker_notices(&state).await, 0);
            state
                .db
                .with_conn(move |conn| {
                    let execution =
                        crate::db::orchestration::get_task_execution(conn, &execution_id)?
                            .expect("execution must remain queryable");
                    assert_eq!(
                        execution.status,
                        crate::models::TaskExecutionStatus::Working,
                        "a parking without its notice is undone whole (room_stop={room_stop})"
                    );
                    Ok(())
                })
                .await
                .unwrap();
        }
    }

    /// KT-1782 — a delivery that landed just before the stop is kept: the
    /// dispatch is stopped, the review obligation is not undone.
    #[tokio::test]
    async fn a_delivery_raced_with_the_stop_stays_awaiting_review() {
        let (state, execution_id) = task_worker_at_work().await;
        let id = execution_id.clone();
        let delivered = state
            .db
            .with_conn(move |conn| {
                crate::db::orchestration::transition_execution(
                    conn,
                    &id,
                    crate::models::TaskExecutionStatus::AwaitingReview,
                    &stop_test_actor(),
                    serde_json::json!({}),
                )
            })
            .await
            .unwrap();
        assert!(delivered, "the fixture must reach AwaitingReview");

        let Json(reply) = stop_agent_dispatch(
            State(state.clone()),
            Path((STOP_CHILD.into(), STOP_DISPATCH.into())),
        )
        .await;

        assert_eq!(reply.data.expect("stop answer")["cancelled"], true);
        assert_eq!(dispatch_status(&state, STOP_DISPATCH).await, "Cancelled");
        let stopped_reason = state
            .db
            .with_conn(move |conn| {
                let execution = crate::db::orchestration::get_task_execution(conn, &execution_id)?
                    .expect("execution must remain queryable");
                assert_eq!(
                    execution.status,
                    crate::models::TaskExecutionStatus::AwaitingReview
                );
                Ok(
                    crate::db::orchestration::get_execution_recovery(conn, &execution_id)?
                        .is_some_and(|recovery| {
                            recovery
                                .recovery_reason
                                .starts_with("worker_stopped_without_delivery")
                        }),
                )
            })
            .await
            .unwrap();
        assert!(!stopped_reason, "a delivered attempt is not parked");
        assert_eq!(stopped_worker_notices(&state).await, 0);
    }

    /// KT-1782 — once stopped, the execution accepts another worker at once.
    #[tokio::test]
    async fn a_stopped_worker_is_reassigned_at_once() {
        let (state, execution_id) = task_worker_at_work().await;
        let _ = stop_agent_dispatch(
            State(state.clone()),
            Path((STOP_CHILD.into(), STOP_DISPATCH.into())),
        )
        .await;

        let (before, reassigned, after) = state
            .db
            .with_conn(move |conn| {
                let generation = |conn: &Connection| -> anyhow::Result<u32> {
                    Ok(
                        crate::db::orchestration::get_execution_recovery(conn, &execution_id)?
                            .map(|recovery| recovery.assignment_generation)
                            .unwrap_or(0),
                    )
                };
                let before = generation(conn)?;
                let selection = crate::models::CampaignWorkerSelection {
                    target: MessageTarget::agent(AgentType::ClaudeCode)
                        .with_tier(ModelTier::Reasoning),
                    model: Some("claude-reasoning".into()),
                    profile_id: Some("profile-reviewer".into()),
                };
                let reassigned =
                    crate::db::orchestration::reassign_execution_worker_keeping_origin(
                        conn,
                        &execution_id,
                        &selection,
                        "the owner stopped the previous worker",
                        &stop_test_actor(),
                        false,
                    )?;
                let after = generation(conn)?;
                Ok((before, reassigned, after))
            })
            .await
            .expect("a stopped worker must be reassignable without waiting");

        assert_eq!(after, before + 1, "the assignment generation advances");
        assert_eq!(reassigned.worker_agent_type.as_deref(), Some("ClaudeCode"));
        assert_eq!(
            reassigned.dispatch_job_id.as_deref(),
            None,
            "the stopped dispatch no longer owns the execution"
        );
    }

    /// KT-1782 — a `Working` execution whose dispatch FAILED is being handed to
    /// a fallback (KT-1758): a room Stop that cancels another turn leaves it be.
    #[tokio::test]
    async fn a_stop_during_a_fallback_handover_leaves_the_execution_alone() {
        let (state, execution_id) = task_worker_at_work().await;
        state
            .db
            .with_conn(|conn| {
                assert!(crate::db::agent_dispatch::mark_failed(
                    conn,
                    STOP_DISPATCH,
                    "provider crashed"
                )?);
                crate::db::agent_dispatch::enqueue_for_latest_user(
                    conn,
                    crate::db::agent_dispatch::NewLatestUserDispatch {
                        id: "j-stop-other-turn",
                        discussion_id: STOP_CHILD,
                        dedupe_key: "turn:stop-other",
                        agent_override: Some(&AgentType::Ollama),
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let Json(reply) = stop_agent(State(state.clone()), Path(STOP_CHILD.to_string())).await;

        assert_eq!(reply.data.expect("stop answer")["cancelled"], true);
        assert_eq!(
            dispatch_status(&state, "j-stop-other-turn").await,
            "Cancelled",
            "the stop did cancel a turn of that room"
        );
        assert_eq!(dispatch_status(&state, STOP_DISPATCH).await, "Failed");
        let execution = state
            .db
            .with_conn(move |conn| {
                Ok(
                    crate::db::orchestration::get_task_execution(conn, &execution_id)?
                        .expect("execution must remain queryable"),
                )
            })
            .await
            .unwrap();
        assert_eq!(
            execution.status,
            crate::models::TaskExecutionStatus::Working
        );
        assert_eq!(execution.dispatch_job_id.as_deref(), Some(STOP_DISPATCH));
        assert_eq!(stopped_worker_notices(&state).await, 0);
    }
}
