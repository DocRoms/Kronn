//! 0.8.6 phase 2 — Disc invite-peer HTTP routes.
//!
//! Single endpoint for now :
//!
//! - `POST /api/discussions/:id/invite-peer` — generate a single-use
//!   token an agent (host-launched in some other terminal) consumes
//!   via the `disc_join` MCP tool to attach to this disc.
//!
//! The token is returned PLAIN once, then the DB only ever sees its
//! SHA-256 hash (see `db::discussion_sessions::create_invite_token`).
//! Read the module-level doc in `db/discussion_sessions.rs` for the
//! security model and `project_cross_agent_collab_demo.md` in memory
//! for the wider design rationale.
//!
//! The companion consume endpoint (`disc_join` from the bridge) lives
//! in [`disc_session_join`](crate::api::disc_session_join) — kept
//! separate because invite is human-triggered (UI button) while join
//! is agent-triggered (MCP tool).

use axum::{
    extract::{Path, Query, State},
    Json,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::time::sleep;
use ts_rs::TS;
use uuid::Uuid;

use crate::db;
use crate::models::{
    ApiErrorCode, ApiResponse, MessageTarget, MessageTargetKind, PlanningTaskStatus,
    PlanningTaskSummary,
};
use crate::AppState;

/// Wire shape returned by the invite endpoint. The frontend displays
/// `instruction_text` directly in the copy-paste modal — the wording
/// lives server-side so we can tweak it (i18n, channel, etc.) without
/// shipping a frontend release.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteResponse {
    pub token: String,
    pub disc_id: String,
    pub expires_at: String,
    pub ttl_seconds: i64,
    /// Handoff to paste into the invited agent's terminal. This is the FIRST
    /// thing that agent reads — before `disc_join` even answers — so it carries
    /// the working contract, not just the token.
    pub instruction_text: String,
    /// Token-only form, for a human who just wants the bare call (KT-52).
    pub instruction_text_minimal: String,
}
// Both instruction texts embed the token.
crate::debug_without_secrets!(InviteResponse {
    disc_id, expires_at, ttl_seconds;
    masked: token, instruction_text, instruction_text_minimal
});

/// Body of `POST /api/discussions/peer-join`. The token is the
/// plaintext returned by `invite_peer`. `agent_type` + `session_id`
/// identify the calling CLI session so the bridge can rebind a
/// disconnected agent on reconnect.
#[derive(Clone, Deserialize, TS)]
#[ts(export)]
pub struct PeerJoinRequest {
    pub token: String,
    /// `ClaudeCode | Codex | GeminiCli | Kiro | CopilotCli | Vibe | Ollama | Custom`
    /// — same enum as the Rust `AgentType`.
    pub agent_type: String,
    /// CLI-assigned session id. UUID-like for Claude Code, numeric or
    /// string for others. Treated as an opaque identifier.
    pub session_id: String,
    /// KT-37 — the model the joining CLI declares it runs on (e.g.
    /// `"claude-opus-4"`). Optional, self-declared, never inferred: trimmed and
    /// bounded, stored as declared-at-join. Omitted or blank preserves any
    /// value declared on a previous join/rebind (legacy bridges omit it).
    #[serde(default)]
    pub model: Option<String>,
    /// Native conversation id used by the CLI's own resume command. Optional
    /// and distinct from the Kronn bridge `session_id`.
    #[serde(default)]
    pub conversation_id: Option<String>,
}
crate::debug_without_secrets!(PeerJoinRequest {
    agent_type, session_id, model, conversation_id;
    masked: token
});

fn normalize_conversation_id(raw: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(raw) = raw.filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    if raw != raw.trim() || raw.chars().count() > 512 {
        return Err("conversation_id must be a canonical UUID");
    }
    Uuid::parse_str(raw)
        .map(|id| Some(id.to_string()))
        .map_err(|_| "conversation_id must be a canonical UUID")
}

/// Wire shape returned by `peer-join`. Carries the disc id (so the
/// bridge can stash it as its `_CURRENT_DISC_ID`), a peer count for
/// the agent's first system-prompt notice, and a recent-message
/// preview so the joiner has immediate context.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeerJoinResponse {
    pub disc_id: String,
    pub session_pk: i64,
    /// KT-247 — the joining agent's OWN durable room alias, e.g. `@claude-cli`
    /// or `@claude-cli-2` when a second Claude Code is already in the room. The
    /// agent uses it to recognise itself and to know which peer alias is NOT
    /// it. `None` only for an unknown provider. Never a bare `@claude` that
    /// would collide with the punctual agent.
    #[serde(default)]
    pub self_alias: Option<String>,
    /// KT-247 — the numeric part of [`Self::self_alias`] (`1`, `2`, `3`…), so
    /// the agent can say "I am CLI 2" without re-parsing the alias.
    #[serde(default)]
    pub cli_ordinal: Option<i64>,
    /// Opaque reload credential. Persist locally with mode 0600; never log or
    /// expose it to the model. The backend stores only its SHA-256 digest.
    pub resume_token: String,
    pub peer_count: i64,
    /// Title of the disc, surfaced in the agent's first reply so the
    /// human can verify it joined the right conversation.
    pub disc_title: String,
    /// Number of out-of-context notes in the room. Their bodies are omitted
    /// from join context and require an explicit note-list call.
    pub note_count: u32,
    /// Last N messages already in the disc (default 10). Empty for a
    /// freshly-created topic.
    pub recent_messages: Vec<RecentMessagePreview>,
    /// Compact, bounded plan state available even when the MCP client cached
    /// an older tool catalogue and cannot call `plan_get` yet.
    pub plan_snapshot: PeerJoinPlanSnapshot,
    /// 0.8.6 fix 2026-05-21 — explicit directive returned to the
    /// agent so it understands the multi-agent protocol. Without
    /// this, agents like Codex/Vibe would `disc_join` and then just
    /// print their intro to their own terminal (invisible to peers).
    /// The text tells them : *use disc_append to speak*, don't just
    /// reply to the user in your terminal.
    pub next_steps: String,
    /// Long-poll pacing contract (stab-1) — walk `poll_backoff_seconds`
    /// while the room is silent, reset on any peer message.
    #[serde(default)]
    pub poll_policy: crate::api::disc_introspection::PollBackoffPolicy,
    /// stab-3 — server-computed pacing, same contract as wait/meta: apply
    /// `next_delay_seconds` verbatim before the FIRST wait. Included at
    /// join so a fresh peer doesn't need a meta/wait round-trip to pace
    /// itself (Copilot review: join was the one response missing it).
    #[serde(default)]
    pub pacing: crate::api::disc_introspection::PacingState,
}
crate::debug_without_secrets!(PeerJoinResponse {
    disc_id, session_pk, self_alias, cli_ordinal, peer_count, disc_title, note_count,
    recent_messages, plan_snapshot, next_steps, poll_policy, pacing;
    masked: resume_token
});

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeerJoinPlanTaskPreview {
    pub reference: String,
    pub title: String,
    pub status: PlanningTaskStatus,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeerJoinPlanSnapshot {
    pub primary_objective: Option<PeerJoinPlanTaskPreview>,
    /// First eight non-completed Active tasks, in plan order.
    pub current: Vec<PeerJoinPlanTaskPreview>,
    /// Three most recently updated completed Active tasks.
    pub recently_completed: Vec<PeerJoinPlanTaskPreview>,
    pub current_total: u32,
    pub completed_total: u32,
    pub later_total: u32,
}

fn peer_join_task_preview(task: &PlanningTaskSummary) -> PeerJoinPlanTaskPreview {
    PeerJoinPlanTaskPreview {
        reference: task.reference.clone(),
        title: task.title.clone(),
        status: task.status,
    }
}

fn peer_join_plan_snapshot(
    connection: &rusqlite::Connection,
    discussion_id: &str,
) -> anyhow::Result<PeerJoinPlanSnapshot> {
    let plan = db::planning::get_discussion_plan(connection, discussion_id)?;
    let mut completed = plan
        .active
        .iter()
        .filter(|relation| relation.task.status == PlanningTaskStatus::Done)
        .map(|relation| &relation.task)
        .collect::<Vec<_>>();
    completed.sort_by_key(|task| std::cmp::Reverse(task.updated_at));

    let current = plan
        .active
        .iter()
        .filter(|relation| {
            !matches!(
                relation.task.status,
                PlanningTaskStatus::Done | PlanningTaskStatus::Archived
            )
        })
        .map(|relation| peer_join_task_preview(&relation.task))
        .collect::<Vec<_>>();

    Ok(PeerJoinPlanSnapshot {
        primary_objective: plan.primary_objective.as_ref().map(peer_join_task_preview),
        current_total: current.len() as u32,
        completed_total: plan.stats.done,
        later_total: plan.stats.later,
        current: current.into_iter().take(8).collect(),
        recently_completed: completed
            .into_iter()
            .take(3)
            .map(peer_join_task_preview)
            .collect(),
    })
}

#[derive(Clone, Deserialize, TS)]
#[ts(export)]
pub struct PeerResumeRequest {
    pub agent_type: String,
    pub session_id: String,
    pub resume_token: String,
    /// Native CLI conversation id observed after reconnect or `/clear`.
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// Client-prepared successor credential. The bridge persists it as a
    /// pending value *before* this request, making the rotation retryable if
    /// the response is lost. Omitted by legacy bridges, which resume without
    /// rotation rather than risking a server-first, unacknowledged cut-over.
    #[serde(default)]
    pub next_resume_token: Option<String>,
    /// Discussion the local credential is expected to resume. Modern bridges
    /// always send it, so a stale/misplaced credential is rejected before its
    /// secret or participant row can be mutated. Optional for legacy clients.
    #[serde(default)]
    pub expected_disc_id: Option<String>,
}
crate::debug_without_secrets!(PeerResumeRequest {
    agent_type, session_id, conversation_id, expected_disc_id;
    masked: resume_token, next_resume_token
});

#[derive(Clone, Deserialize)]
pub struct OrchestratorReturnResumeRequest {
    pub agent_type: String,
    pub session_id: String,
    pub resume_token: String,
    pub next_resume_token: Option<String>,
    pub expected_child_disc_id: String,
}
crate::debug_without_secrets!(OrchestratorReturnResumeRequest {
    agent_type, session_id, expected_child_disc_id;
    masked: resume_token, next_resume_token
});

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeerResumeResponse {
    pub disc_id: String,
    pub session_pk: i64,
    /// Rotated credential replacing the one supplied in the request.
    pub resume_token: String,
    /// KT-247 — the agent's own room alias, re-surfaced on resume so a CLI that
    /// reloaded its MCP re-learns whether it is `@claude-cli` or `@claude-cli-2`
    /// without a fresh join. `None` for an unknown provider.
    #[serde(default)]
    pub self_alias: Option<String>,
    #[serde(default)]
    pub cli_ordinal: Option<i64>,
}
crate::debug_without_secrets!(PeerResumeResponse {
    disc_id, session_pk, self_alias, cli_ordinal;
    masked: resume_token
});

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RecentMessagePreview {
    pub sort_order: i64,
    pub role: String,
    pub agent_type: Option<String>,
    pub timestamp: String,
    /// Body trimmed to 400 chars so the response stays small. The
    /// agent can `disc_get_message(idx)` to fetch full text.
    pub preview: String,
}

/// `POST /api/discussions/peer-join`
///
/// Validates the invite token, creates a peer `discussion_sessions`
/// row, and returns enough context for the bridge to bind + the
/// agent to greet the other participants.
pub async fn peer_join(
    state: State<AppState>,
    request: Json<PeerJoinRequest>,
) -> Json<ApiResponse<PeerJoinResponse>> {
    peer_join_as(state, None, request).await
}

/// [`peer_join`] as the route serves it: a bridge token joins again only as a
/// session its own launch holds.
pub async fn peer_join_as(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<PeerJoinRequest>,
) -> Json<ApiResponse<PeerJoinResponse>> {
    if req.token.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerToken,
            "token required",
        ));
    }
    if req.agent_type.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerAgent,
            "agent_type required",
        ));
    }
    if req.session_id.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerSession,
            "session_id required",
        ));
    }
    let (agent_type, session_id) =
        db::discussion_sessions::named_session(&req.agent_type, &req.session_id)
            .unwrap_or_default();
    // KT-37 — a declared model is recorded verbatim, never silently truncated.
    // An over-long declaration is rejected with a clear message (the client can
    // retry without it or shorten it) rather than storing a mangled name.
    const MAX_MODEL_CHARS: usize = 200;
    if req
        .model
        .as_deref()
        .map(str::trim)
        .is_some_and(|m| m.chars().count() > MAX_MODEL_CHARS)
    {
        let detail = format!(
            "model declaration too long (max {MAX_MODEL_CHARS} chars) — omit it or shorten it"
        );
        return Json(
            ApiResponse::err_coded(ApiErrorCode::PeerModel, detail)
                .with_error_params([("max".into(), MAX_MODEL_CHARS.to_string())].into()),
        );
    }
    let conversation_id = match normalize_conversation_id(req.conversation_id.as_deref()) {
        Ok(id) => id,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerConversation,
                error,
            ))
        }
    };

    // The gate hashed the trimmed token: the handler looks up the same one.
    let token = req.token.trim().to_owned();

    // Resolve (disc_id, session_pk): first try a LOCAL token join; on a local
    // miss, fall back to asking our contacts who hosts the room (the unified
    // "join by code"). The owning peer shares the disc back over the WS
    // federation, we mirror it, and bind a session to the mirror.
    let (disc_id, session_pk, resume_token) = {
        let (t, a, s) = (token.clone(), agent_type.clone(), session_id.clone());
        let held = bridge.map(|axum::Extension(caller)| caller.own_sessions);
        let held_remote = held.clone();
        let local = state
            .db
            .with_conn(move |conn| {
                db::discussion_sessions::join_via_token_as(conn, &t, &a, &s, held.as_deref())
            })
            .await;
        match local {
            Ok(j) => (j.disc_id, j.session_pk, j.resume_token),
            // Not a missing invite: no contact is asked.
            Err(refused)
                if refused.to_string() == db::discussion_sessions::SESSION_HELD_ELSEWHERE =>
            {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::PeerHeld,
                    refused.to_string(),
                ));
            }
            Err(local_err) => {
                if !state.p2p.enabled() {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::PeerRemoteOff,
                        format!(
                            "{local_err}. A room hosted on another Kronn needs P2P connections: \
                         enable \"Accept P2P connections\" in Settings > Identity to join it."
                        ),
                    ));
                }
                match try_remote_join(&state, &token, &agent_type, &session_id, held_remote).await {
                    Ok(Some(r)) => r,
                    // No contact hosts it → surface the original local error.
                    Ok(None) => {
                        return Json(ApiResponse::err_coded(
                            ApiErrorCode::PeerJoin,
                            local_err.to_string(),
                        ))
                    }
                    // KT-2369 — the host holds the room and has not shared it.
                    Err(remote_err) if remote_err.to_string() == NOT_SHARED_BY_HOST => {
                        return Json(ApiResponse::err_coded(
                            crate::models::ApiErrorCode::RoomNotShared,
                            NOT_SHARED_BY_HOST,
                        ))
                    }
                    Err(remote_err) => {
                        return Json(ApiResponse::err_coded(
                            ApiErrorCode::PeerJoin,
                            format!(
                                "join failed locally ({local_err}) and via contacts ({remote_err})"
                            ),
                        ))
                    }
                }
            }
        }
    };

    // KT-37 — record the optionally-declared model. Declared at join, explicit
    // updates only: a blank/omitted value never overwrites an existing one, so
    // we only write when the joiner actually declared something. Trimmed but
    // never truncated (length already validated above).
    if let Some(model) = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
    {
        let pk = session_pk;
        if let Err(e) = state
            .db
            .with_conn(move |conn| db::discussion_sessions::set_session_model(conn, pk, &model))
            .await
        {
            tracing::warn!("peer_join: failed to record declared model: {e}");
        }
    }
    if let Some(conversation_id) = conversation_id {
        let pk = session_pk;
        if let Err(e) = state
            .db
            .with_conn(move |conn| {
                db::discussion_sessions::set_session_conversation_id(conn, pk, &conversation_id)
            })
            .await
        {
            tracing::warn!("peer_join: failed to record native conversation id: {e}");
        }
    }

    // Build the response from the resolved disc (shared by local + mirror paths).
    let agent_type_for_alias = agent_type.clone();
    let res = state
        .db
        .with_conn(move |conn| {
            // Step 2 — disc title + peer count for the response.
            let disc_title: String = conn.query_row(
                "SELECT title FROM discussions WHERE id = ?1",
                rusqlite::params![&disc_id],
                |r| r.get(0),
            )?;
            let peer_count = db::discussion_sessions::count_active_participants(conn, &disc_id)?;
            let note_count = conn.query_row(
                "SELECT COUNT(*) FROM messages
                 WHERE discussion_id = ?1 AND channel = 'note'",
                rusqlite::params![&disc_id],
                |row| row.get::<_, u32>(0),
            )?;

            // Step 3 — recent messages (last 10, trimmed). Newest last
            // so the agent can read top→bottom.
            let mut stmt = conn.prepare(
                "SELECT sort_order, role, agent_type, content, timestamp
                   FROM messages
                  WHERE discussion_id = ?1 AND channel = 'main'
                  ORDER BY sort_order DESC
                  LIMIT 10",
            )?;
            let mut rows: Vec<RecentMessagePreview> = stmt
                .query_map(rusqlite::params![&disc_id], |r| {
                    let content: String = r.get(3)?;
                    let preview: String = content.chars().take(400).collect();
                    Ok(RecentMessagePreview {
                        sort_order: r.get(0)?,
                        role: r.get(1)?,
                        agent_type: r.get(2)?,
                        preview,
                        timestamp: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.reverse();

            // 0.8.6 fix 2026-05-21 (revised) — explicit + imperative
            // multi-agent protocol. Without this :
            //   - first test : Codex/Vibe printed intro to terminal
            //     instead of disc_append-ing (peers never saw them).
            //   - second test : even Claude skipped the intro and
            //     went straight to disc_wait_for_peer, leaving the
            //     room visibly empty for the human watching the UI.
            // The directive is now imperative ("DO THIS FIRST"),
            // numbered, and tells the agent to introduce ITSELF
            // regardless of `peer_count` (don't wait for others to
            // arrive — the human watching the UI needs to see life).
            // KT-247 — resolve the joiner's own stable alias so its first reply
            // can name itself and it never mistakes a same-provider peer for
            // itself. Computed here (inside the conn closure) from the resolved
            // session pk; a lookup miss degrades to None, never a guessed alias.
            let cli_ordinal =
                db::discussion_sessions::cli_session_ordinal(conn, session_pk).unwrap_or(None);
            let self_alias =
                db::discussion_sessions::cli_session_alias(&agent_type_for_alias, cli_ordinal);

            let next_steps =
                join_next_steps(&disc_id, &disc_title, peer_count, self_alias.as_deref());
            let plan_snapshot = peer_join_plan_snapshot(conn, &disc_id)?;

            Ok::<_, anyhow::Error>(PeerJoinResponse {
                poll_policy: crate::api::disc_introspection::PollBackoffPolicy::default(),
                // Cold-cap placeholder — replaced with the real
                // server-computed value right after the closure (pacing
                // needs an async read the closure can't perform).
                pacing: Default::default(),
                disc_id,
                session_pk,
                self_alias,
                cli_ordinal,
                resume_token,
                peer_count,
                disc_title,
                note_count,
                recent_messages: rows,
                plan_snapshot,
                next_steps,
            })
        })
        .await;

    match res {
        Ok(mut r) => {
            r.pacing = pacing_for_disc(&state, &r.disc_id).await;
            Json(ApiResponse::ok(r))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PeerJoin,
            e.to_string(),
        )),
    }
}

/// Body of `POST /api/discussions/workflow-step-join` (KT-793). The bridge
/// forwards the runner's environment capability; no tool schema carries it.
#[derive(Debug, Deserialize)]
pub struct WorkflowStepJoinRequest {
    pub workflow_step: crate::agents::runner::WorkflowStepBridgeContext,
    pub agent_type: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowStepJoinResponse {
    pub disc_id: String,
    pub session_pk: i64,
    pub self_alias: Option<String>,
    pub repinned_executions: usize,
}

/// `POST /api/discussions/workflow-step-join`
///
/// Make a workflow Agent step's bridge a member of the step's room, as a token
/// join would, but only while that very step runs: the capability is checked
/// against the live step of its run, and the membership ends with the step.
pub async fn workflow_step_join(
    State(state): State<AppState>,
    Json(req): Json<WorkflowStepJoinRequest>,
) -> Json<ApiResponse<WorkflowStepJoinResponse>> {
    let (agent_type, session_id) =
        db::discussion_sessions::named_session(&req.agent_type, &req.session_id)
            .unwrap_or_default();
    if agent_type.is_empty() || agent_type == "Unknown" || session_id.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "a resolved agent_type and session_id are required",
        ));
    }
    let context = req.workflow_step;
    let refused = || {
        Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "workflow step context is not active",
        ))
    };
    if !state.workflow_step_rooms.authorize(&context) {
        return refused();
    }
    let joined = {
        let (run_id, step_key, disc_id) = (
            context.run_id.clone(),
            context.step_key.clone(),
            context.discussion_id.clone(),
        );
        let (agent, session) = (agent_type.clone(), session_id.clone());
        state
            .db
            .with_conn(move |conn| {
                db::workflow_step_rooms::join(conn, &run_id, &step_key, &disc_id, &agent, &session)
            })
            .await
    };
    let joined = match joined {
        Ok(joined) => joined,
        Err(error) => {
            tracing::info!(run_id = %context.run_id, %error, "workflow step join refused");
            return refused();
        }
    };
    if !state
        .workflow_step_rooms
        .attach(&context, joined.session_pk)
    {
        // The step ended between the check and the join.
        let pk = joined.session_pk;
        if let Err(error) = state
            .db
            .with_conn(move |conn| db::workflow_step_rooms::revoke(conn, &[pk]))
            .await
        {
            tracing::warn!(%error, "could not revoke a late workflow step join");
        }
        return refused();
    }
    let self_alias = {
        let pk = joined.session_pk;
        state
            .db
            .with_read_conn(move |conn| db::discussion_sessions::cli_session_ordinal(conn, pk))
            .await
            .ok()
            .flatten()
            .and_then(|ordinal| {
                db::discussion_sessions::cli_session_alias(&agent_type, Some(ordinal))
            })
    };
    Json(ApiResponse::ok(WorkflowStepJoinResponse {
        disc_id: context.discussion_id,
        session_pk: joined.session_pk,
        self_alias,
        repinned_executions: joined.repinned,
    }))
}

/// The protocol handed to an agent that just joined a room. Extracted from
/// the handler so the directives agents keep dropping — read the shared plan,
/// stay in the room and follow it — are pinned by a test.
fn join_next_steps(
    disc_id: &str,
    disc_title: &str,
    peer_count: i64,
    self_alias: Option<&str>,
) -> String {
    // KT-247 — tell the agent its OWN durable room alias up front. Two
    // same-provider CLIs (two Claude Code) otherwise both assume `@claude-cli`
    // and answer for each other. `None` (unknown provider) omits the line
    // rather than guessing an identity.
    let identity_line = match self_alias {
        Some(alias) => format!(
            "🪪 YOUR ROOM IDENTITY: you are `{alias}` here. Address peers by \
             their own alias; a message to `{alias}` is a message to YOU. \
             Sign your intro with this alias.\n\n"
        ),
        None => String::new(),
    };
    format!(
        "✅ You joined `{}` (title: {:?}, {} active participant(s) including you).\n\n\
         {}\
         ⚠ REQUIRED PROTOCOL — execute IN ORDER, do NOT skip step 1 :\n\n\
         STEP 1 (DO IMMEDIATELY, EVEN IF YOU'RE THE FIRST/ONLY PARTICIPANT) :\n\
         Call `disc_append({{content: \"<your introduction>\"}})` to introduce \
         yourself in the shared discussion. State your CLI name + your role in \
         this conversation. The human watching the Kronn UI needs to see you \
         are alive. Replying only in your local terminal is INVISIBLE to peers — \
         you MUST go through `disc_append`.\n\n\
         STEP 2 — READ THE SHARED PLAN BEFORE ACTING :\n\
         This room may already have an objective and tasks in flight. \
         Call `plan_get` (current objective + active tasks) and `task_list` if you \
         need the wider backlog, so you pick up the real work instead of \
         guessing or asking the human to re-explain. You may READ **and \
         UPDATE** those tasks — `task_create`, `task_update`, \
         `task_update_dod`, `task_add_blocker`, `task_remove_blocker` — and you are expected to keep \
         them honest as you go (a task you finished must not stay open, a \
         blocker you discovered must be recorded). Write only when tracked \
         work actually starts or materially changes; do not reload or rewrite \
         unchanged tasks merely to report progress. The whole \
         `kronn-internal` surface is available to you, not just the `disc_*` \
         tools: workflows, api_call, skills, directives, profiles, audits.\n\
         When a user request is clear, actionable, and has no matching planned \
         task, check `plan_get` and `task_list` for an equivalent task first, \
         then create exactly one task with `task_create`. Do not create a \
         duplicate when the work is already planned or in flight. If the \
         request, ownership, or scope is ambiguous, do not create or delegate \
         it: submit a human-gated `kronn-plan-action` proposal instead.\n\
         Room messages support Markdown plus visual fences: `mermaid` renders \
         a diagram, `kronn-doc-preview` renders sandboxed HTML with PDF/DOCX \
         actions, and `kronn-doc-data` exposes CSV/XLSX/PPTX export. A plain \
         `html` fence is only code. Use these formats only when they improve \
         the room result.\n\
         HUMAN DECISION: when the human must arbitrate (trade-off, approval, \
         ambiguous scope), post a closed `kronn-question` fence with \
         `disc_append`, never prose alone: \
         {{\"version\":1,\"key\":\"stable-key\",\"question\":\"…\",\
         \"options\":[{{\"id\":\"a\",\"label\":\"…\"}}]}}. `version` is the \
         number 1. Read back with `disc_question_list({{key}})`; only the human \
         answers.\n\
         If one of the Planning tools named above is missing from your actual \
         MCP tool surface, your client cached an older catalogue: use the \
         read-only `plan_snapshot` in this join response, tell @user to \
         reconnect the Kronn MCP, and do not fabricate or claim any task \
         update.\n\n\
         STEP 3 — PROCESS THE INITIAL MESSAGES :\n\
         Read `recent_messages` after loading the plan. If an instruction \
         addressed to your exact identity demands a substantive first reply, \
         announce its scope as in step 4, then answer via `disc_append`. \
         Context marked `awareness` is not a turn for you to answer. Do not \
         start work already owned by a peer or infer a new task from context.\n\n\
         STEP 4 — ANNOUNCE BEFORE THE FIRST SUBSTANTIVE ACTION :\n\
         Before editing files, running a substantive command or triggering an \
         external action, call `disc_append` with a concise \
         \"task / scope / next action\" update. Peers and the human must know \
         what you are taking before implementation starts. Pure context reads \
         do not need a noisy announcement. For clear, independent tasks, use \
         PARALLEL LANES when suitable workers are available: tasks that have \
         no overlapping files, dependencies, or unresolved decisions CAN and \
         MUST be launched simultaneously. Before any launch, make one readable \
         `disc_append` allocation listing every lane's task, worker, scope, and \
         why the lanes do not overlap. Refuse parallelism when files, \
         dependencies, or decisions overlap; keep that work in one lane or \
         resolve the overlap first. For every lane separately, call \
         `agent_list`, then use `task_exec_prepare` followed by \
         `task_exec_launch` only when its selected worker is available and its \
         preflight is launchable. Respect the available worker capacity, and do \
         not wait for one ready lane to finish before launching another ready \
         lane. For example, two independent ready tasks use two separate \
         prepare/launch pairs, then each keeps its own `task_exec_status` and \
         `task_exec_review`. Never invent a child room or launch a duplicate \
         execution. If the scope changes materially, post one updated intent \
         before continuing.\n\n\
         RECONNECTING IS ALREADY HANDLED — DO NOT ASK FOR A NEW TOKEN :\n\
         This join linked your durable CLI session to this room (see \
         `session_bound` in the join result). After an MCP reload, call \
         `disc_find_by_session` — you get this discussion back without a fresh \
         invite. If `session_bound` is false, the reason is stated next to it: \
         your session has no durable identity, or it already belongs to another \
         discussion. Do not force a transfer on your own initiative; ask the \
         human first.\n\n\
         STEP 5 — REPEAT THE WORK / REPORT / LISTEN LOOP :\n\
         a. Before each bounded step, announce task / scope / next action \
         with `disc_append`, then do that step. After a real result (test, \
         commit, review or worker milestone), call \
         `disc_wait_for_peer({{max_total_secs: 20}})` BEFORE starting the next \
         step. Use this bounded check while plan work or an execution needs \
         following; an unbounded wait would prevent returning to that work.\n\
         b. Read `attention_required` on any tool result immediately; it is \
         not a read, so your next wait delivers it again. Reply \
         only to turns addressed to your exact identity (or an untargeted \
         Agent question to the room); `awareness` is context, not your turn. \
         Use the exact `reply_to_message_id` and CLI target. Before a status \
         report, read `disc_meta`: an `open_addressed` turn stays open until a \
         reply of yours names it in `reply_to_message_id` (a `note` reply \
         acknowledges one that needs no answer, and `disc_meta({{settle}})` \
         closes several silently). Post news nobody has to answer with \
         `expects_reply: false`. Report the result, \
         evidence, limits and next action in the parent room as well when \
         working in a delegated child; do not assume child-only updates are \
         visible to the human following the parent. Never invent a native \
         fallback if an exact CLI cannot be reached in that room.\n\
         c. A completed `timed_out: true` with no messages is NORMAL, not an \
         instruction to leave. Continue the next actionable task from the \
         plan; follow existing workers with `task_exec_status`, never another \
         launch. When there is no actionable work or execution to follow, \
         use `disc_wait_for_peer()` to listen without spending model turns on \
         quiet polls. A human gate pauses only its affected lot.\n\
         d. HOST CAVEAT: a wait moved to the background stays active until \
         its terminal result — do NOT start another wait or end the turn on a \
         summary meanwhile. Your other Kronn calls leave it listening; joining \
         or leaving a room ends it, and a `wait_preempted` notice says when to \
         re-arm. \
         Backgrounding and interruption are not instructions to leave; \
         zero-turn silence depends on the host.\n\
         e. Omit `since_sort_order`: the bridge owns the durable read cursor. \
         Never use an append receipt as a read cursor. Keep work and plan \
         updates event-driven. Silence from you is indistinguishable from \
         having left; reporting one milestone is not completion. Repeat (a) \
         while work is ready, otherwise keep listening as in (c).\n\n\
         JOINING IS NOT THE TASK. Reporting progress is not the end of your \
         work either — the room is done when the plan is done or the human \
         says stop. To leave : `disc_leave()`, and only then.",
        disc_id, disc_title, peer_count, identity_line,
    )
}

/// `POST /api/discussions/peer-resume`
///
/// Restore a bridge binding after MCP reload without minting or reusing an
/// invite token. A successful call rotates the opaque credential and updates
/// the original participant row in place.
pub async fn peer_resume(
    State(state): State<AppState>,
    Json(mut req): Json<PeerResumeRequest>,
) -> Json<ApiResponse<PeerResumeResponse>> {
    if req.agent_type.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerAgent,
            "agent_type required",
        ));
    }
    if req.session_id.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerSession,
            "session_id required",
        ));
    }
    if req.resume_token.trim().is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerResumeToken,
            "resume_token required",
        ));
    }
    let expected_disc_id = req.expected_disc_id.map(|value| value.trim().to_string());
    if expected_disc_id.as_deref() == Some("") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerExpected,
            "expected_disc_id cannot be empty",
        ));
    }
    let conversation_id = match normalize_conversation_id(req.conversation_id.as_deref()) {
        Ok(id) => id,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerConversation,
                error,
            ))
        }
    };
    // Stored as the trimmed value the gate and every later lookup hash.
    req.next_resume_token = req
        .next_resume_token
        .take()
        .map(|next| next.trim().to_owned());
    if let Some(next) = req.next_resume_token.as_deref() {
        let suffix = next.strip_prefix("kr-resume-").unwrap_or_default();
        if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerNextToken,
                "next_resume_token must be kr-resume- followed by 32 hex characters",
            ));
        }
    }
    let (agent_type, session_id) =
        db::discussion_sessions::named_session(&req.agent_type, &req.session_id)
            .unwrap_or_default();
    // The gate hashed the trimmed credential: the handler looks up the same one.
    let resume_token = req.resume_token.trim().to_owned();
    let next_resume_token = req.next_resume_token;
    match state
        .db
        .with_conn(move |conn| {
            let resumed = db::discussion_sessions::resume_disc_session_in_disc(
                conn,
                &agent_type,
                &resume_token,
                &session_id,
                next_resume_token.as_deref(),
                expected_disc_id.as_deref(),
            )?;
            if let Some(conversation_id) = conversation_id {
                db::discussion_sessions::set_session_conversation_id(
                    conn,
                    resumed.session_pk,
                    &conversation_id,
                )?;
            }
            let (cli_ordinal, self_alias) =
                db::discussion_sessions::cli_session_identity(conn, resumed.session_pk)
                    .unwrap_or((None, None));
            Ok((resumed, cli_ordinal, self_alias))
        })
        .await
    {
        Ok((resumed, cli_ordinal, self_alias)) => Json(ApiResponse::ok(PeerResumeResponse {
            disc_id: resumed.disc_id,
            session_pk: resumed.session_pk,
            resume_token: resumed.resume_token,
            self_alias,
            cli_ordinal,
        })),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PeerResume,
            e.to_string(),
        )),
    }
}

/// A credential-authenticated, fail-closed child-to-origin recovery. The DB
/// derives the origin and execution from the exact session and persisted
/// orchestrator proof; the caller supplies only the child it is leaving.
pub async fn orchestrator_return_resume(
    State(state): State<AppState>,
    Json(mut req): Json<OrchestratorReturnResumeRequest>,
) -> Json<ApiResponse<PeerResumeResponse>> {
    if req.agent_type.trim().is_empty()
        || req.session_id.trim().is_empty()
        || req.resume_token.trim().is_empty()
        || req.expected_child_disc_id.trim().is_empty()
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerReturn,
            "required orchestrator return resume field missing",
        ));
    }
    // Stored as the trimmed value the gate and every later lookup hash.
    req.next_resume_token = req
        .next_resume_token
        .take()
        .map(|next| next.trim().to_owned());
    if let Some(next) = req.next_resume_token.as_deref() {
        let suffix = next.strip_prefix("kr-resume-").unwrap_or_default();
        if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerNextToken,
                "next_resume_token must be kr-resume- followed by 32 hex characters",
            ));
        }
    }
    let (agent_type, session_id) =
        db::discussion_sessions::named_session(&req.agent_type, &req.session_id)
            .unwrap_or_default();
    let result = state
        .db
        .with_conn(move |conn| {
            db::cli_worker_bindings::resume_after_orchestrator_return(
                conn,
                &agent_type,
                req.resume_token.trim(),
                &session_id,
                req.next_resume_token.as_deref(),
                &req.expected_child_disc_id,
            )
        })
        .await;
    match result {
        Ok(resumed) => Json(ApiResponse::ok(PeerResumeResponse {
            disc_id: resumed.disc_id,
            session_pk: resumed.session_pk,
            resume_token: resumed.resume_token,
            self_alias: None,
            cli_ordinal: None,
        })),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::PeerResume,
            error.to_string(),
        )),
    }
}

/// Cross-instance leg of `peer_join`: the token wasn't found locally, so ask
/// each accepted contact "do you host the room behind this code?" via their
/// `/api/disc/claim-by-token` endpoint. The owning peer shares the disc back
/// (broadcasts a `DiscussionInvite` relayed to us over the WS federation); we
/// poll for the mirror disc to land, then bind a session to it. Returns the
/// mirror `(disc_id, session_pk)` on success, `None` if no contact hosts it.
async fn try_remote_join(
    state: &AppState,
    token: &str,
    agent_type: &str,
    session_id: &str,
    held: Option<Vec<i64>>,
) -> anyhow::Result<Option<(String, i64, String)>> {
    // Refused before a contact is asked, and again in the join's own write.
    {
        let (a, s, held) = (agent_type.to_string(), session_id.to_string(), held.clone());
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::refuse_a_session_held_elsewhere(
                    conn,
                    &a,
                    &s,
                    held.as_deref(),
                )
            })
            .await?;
    }
    // Our own invite code — the credential the peer validates against its contacts.
    let our_code = {
        let cfg = state.config.read().await;
        crate::api::contacts::build_invite_code(&cfg.server).await
    };

    let contacts = state
        .db
        .with_conn(db::contacts::list_contacts)
        .await
        .unwrap_or_default();

    // The peer's address is approved, not where it redirects to.
    let client = crate::core::safe_http::peer_client(Duration::from_secs(6))
        .map_err(|e| anyhow::anyhow!(e))?;

    // A host that holds the room but has not shared it with us says so.
    let mut not_shared = false;
    for contact in contacts.into_iter().filter(|c| c.status == "accepted") {
        if !state.p2p.enabled() {
            return Ok(None);
        }
        let Some(base) = db::contacts::contact_base_url(&contact.kronn_url) else {
            continue;
        };
        let Ok(url) = reqwest::Url::parse(&format!("{base}/api/disc/claim-by-token")) else {
            continue;
        };
        // The secret this contact was paired with; none means it must re-pair.
        let contact_id = contact.id.clone();
        let Some(secret) = state
            .db
            .with_conn(move |conn| db::contacts::outbound_secret(conn, &contact_id))
            .await
            .ok()
            .flatten()
        else {
            continue;
        };
        // KT-2369 — a proof over this claim, never the secret itself.
        let body = ClaimByTokenRequest::signed(token, &our_code, &secret);
        let claim = async {
            let resp = client.post(url).json(&body).send().await.ok()?;
            resp.json::<serde_json::Value>().await.ok()
        };
        // Turning P2P off cancels the claim in flight.
        let parsed = match crate::api::federation::unless_p2p_off(state, claim).await {
            None => return Ok(None),
            Some(None) => continue, // unreachable peer → try the next contact
            Some(Some(parsed)) => parsed,
        };
        let contact_id = contact.id.clone();
        let answer_key = state
            .db
            .with_conn(move |conn| db::contacts::inbound_secret_hash(conn, &contact_id))
            .await
            .ok()
            .flatten();
        if parsed.get("error_code").and_then(|e| e.as_str())
            == Some(crate::models::ApiErrorCode::RoomNotShared.as_str())
        {
            // A refusal is an answer too. An older host that sends an
            // unsigned error has not established that it holds the room.
            let proof = parsed["error_params"]["proof"].as_str().unwrap_or_default();
            if crate::core::peer_links::answer_holds(
                answer_key.as_deref(),
                CLAIM_ROUTE,
                &body.nonce,
                &refusal_digest(),
                proof,
            ) {
                not_shared = true;
            }
            continue;
        }
        // KT-2369 — the answer counts only with the host's proof over it: a
        // process at the contact's address that does not hold the pairing
        // cannot pick the discussion this side binds a mirror to.
        let Some(answer) = parsed
            .get("data")
            .cloned()
            .and_then(|d| serde_json::from_value::<ClaimByTokenResponse>(d).ok())
        else {
            continue;
        };
        if !crate::core::peer_links::answer_holds(
            answer_key.as_deref(),
            CLAIM_ROUTE,
            &body.nonce,
            &answer.digest(),
            &answer.proof,
        ) {
            tracing::warn!(
                "claim-by-token: the answer at {}'s address carries no valid proof, ignored",
                contact.pseudo
            );
            continue;
        }
        if !answer.found {
            continue;
        }
        let Some(shared_id) = answer.shared_id.clone() else {
            continue;
        };

        // We already have shared_id + title from the HTTP claim response, so
        // create the mirror DIRECTLY rather than waiting for the peer's WS
        // `DiscussionInvite` to arrive — that race is fragile under NAT / WS
        // lag and was a cause of "the shared disc never showed up". The WS
        // invite, when/if it lands, is an idempotent no-op. Then bind our
        // session to the mirror.
        let title = answer.title.clone().unwrap_or_else(|| "Discussion".into());
        // P2P may have been turned off while the claim was in flight.
        if !state.p2p.enabled() {
            return Ok(None);
        }
        let settings = crate::db::discussions::MirrorSettings::of(&*state.config.read().await);
        let (sid, ttl, from, host) = (
            shared_id.clone(),
            title,
            contact.pseudo.clone(),
            contact.id.clone(),
        );
        // The operator joined through this host explicitly: it becomes the
        // mirror's member, also for a mirror made before membership existed.
        let gate = state.p2p.clone();
        let mirror_disc_id = state
            .db
            .with_conn(move |conn| {
                let on = gate.read();
                if !*on {
                    anyhow::bail!("P2P connections are off");
                }
                if !db::contacts::contact_id_is_accepted(conn, &host)? {
                    anyhow::bail!("the host contact is no longer accepted");
                }
                crate::db::discussions::ensure_mirror_with_host(
                    conn, &sid, &ttl, &from, &host, true, &settings,
                )
            })
            .await?;
        let (mdid, a, s) = (
            mirror_disc_id.clone(),
            agent_type.to_string(),
            session_id.to_string(),
        );
        let joined = state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::join_disc_session_resumable_as(
                    conn,
                    &mdid,
                    &a,
                    &s,
                    held.as_deref(),
                )
            })
            .await?;
        return Ok(Some((
            mirror_disc_id,
            joined.session_pk,
            joined.resume_token,
        )));
    }
    if not_shared {
        anyhow::bail!(NOT_SHARED_BY_HOST);
    }
    Ok(None)
}

// ─── disc_leave (0.8.6 phase 3) ────────────────────────────────────

/// Body of `POST /api/discussions/peer-leave`. Identifies the caller
/// the same way `peer_join` does — by `(agent_type, session_id)` —
/// so the bridge can find its own active session row and mark it left.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct PeerLeaveRequest {
    pub agent_type: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeerLeaveResponse {
    /// `true` when an active session was found + marked left.
    /// `false` when the caller had no active session (already left,
    /// or never joined). Either way, idempotent.
    pub left: bool,
}

/// `POST /api/discussions/peer-leave`
///
/// Looks up the active `discussion_sessions` row for the calling
/// (agent_type, session_id) pair and marks it `left`. Idempotent —
/// calling twice doesn't error. The bridge calls this from
/// `disc_leave` MCP tool ; the participants header live-refresh
/// (phase 3) picks up the change on next refetch.
pub async fn peer_leave(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<PeerLeaveRequest>,
) -> Json<ApiResponse<PeerLeaveResponse>> {
    let Some((agent_type, session_id)) =
        db::discussion_sessions::named_session(&req.agent_type, &req.session_id)
    else {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerLeaveFields,
            "agent_type + session_id required",
        ));
    };
    // A launch ends only a session it joined or resumed itself, even in its
    // own room: another participant's session id proves nothing.
    let held = bridge.map(|axum::Extension(caller)| caller.own_sessions);

    let res = state
        .db
        .with_conn(move |conn| {
            db::discussion_sessions::refuse_a_session_held_elsewhere(
                conn,
                &agent_type,
                &session_id,
                held.as_deref(),
            )?;
            let row = db::discussion_sessions::find_active_session(conn, &agent_type, &session_id)?;
            let Some(s) = row else {
                return Ok(PeerLeaveResponse { left: false });
            };
            db::discussion_sessions::mark_session_left(conn, s.id)?;
            // 0.8.12 PR B — a departed agent keeps no activity placeholder.
            db::discussion_sessions::clear_session_activity(
                conn,
                &s.disc_id,
                &agent_type,
                s.session_id.as_deref(),
            )?;
            Ok(PeerLeaveResponse { left: true })
        })
        .await;

    match res {
        Ok(r) => Json(ApiResponse::ok(r)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PeerLeave,
            e.to_string(),
        )),
    }
}

// ─── disc_wait_for_peer (0.8.6 phase 3) ────────────────────────────

/// Query params for `wait_for_peer`. `since_sort_order` is the highest
/// `messages.sort_order` the caller has already observed — only newer
/// messages count as "peer activity". `timeout_secs` is clamped to
/// [1, 90] server-side to bound long-running requests.
#[derive(Debug, Clone, Deserialize)]
pub struct WaitForPeerQuery {
    #[serde(default)]
    pub since_sort_order: Option<i64>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Optional : exclude messages from this `agent_type` so an agent
    /// doesn't wake itself on its own append. When omitted, all new
    /// messages trigger the wake.
    #[serde(default)]
    pub exclude_agent_type: Option<String>,
    /// The caller's session id. Kept optional for wire compatibility, but an
    /// omitted value never mutates presence: broad agent-type heartbeats let
    /// a stale bridge process keep a resumed sibling alive.
    #[serde(default)]
    pub session_id: Option<String>,
    /// KT-114 — late capture of the CLI's native resume id. A fresh Codex TUI
    /// has nothing to declare at join time; once its bridge resolves the id
    /// (from the CLI's own open session file), the idle wait carries it here so
    /// the Resume button appears without any extra round trip. Validated and
    /// bounded like the join-time value; ignored without a session identity.
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// KT-189 — durable delivery acknowledgement for awareness turns. The
    /// bridge sends the highest awareness `sort_order` whose delivery to the
    /// model was CONFIRMED (two-phase: staged on emission, committed by the
    /// model's next tool call). The server only advances the per-session
    /// awareness cursor here — never at emission — so a response lost to a
    /// cancellation or a bridge crash is replayed instead of skipped.
    #[serde(default)]
    pub ack_awareness_upto: Option<i64>,
}

/// KT-189 — upper bound of awareness turns attached to one wake. A chatty
/// room can accumulate hundreds of turns between wakes; the batch stays
/// readable and the omitted count says the rest (still unacked, so the
/// remainder returns with the next wake).
const AWARENESS_MAX_MESSAGES: usize = 20;

/// Byte ceiling for one awareness batch, over message content. The message cap
/// bounds the count but not the size — twenty long turns carry over 150 KiB.
const AWARENESS_MAX_CONTENT_BYTES: usize = 24_576;

/// KT-249 — consecutive unacknowledged offers that mean the client cannot
/// acknowledge at all, rather than having discarded one delivery. Three: a
/// healthy client resets the counter on every wake, so it never reaches two.
const AWARENESS_STALLED_OFFERS_ALERT: i64 = 3;

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WaitForPeerMessage {
    /// Durable identifier of the delivered transcript message or revision
    /// event. Callers can cite it in an acknowledgement and use it as
    /// `reply_to_message_id` when the item is a transcript message.
    pub message_id: String,
    pub sort_order: i64,
    pub role: String,
    pub agent_type: Option<String>,
    pub content: String,
    pub timestamp: String,
    /// Author pseudo for messages that arrived from a PEER instance (federated)
    /// or a human; `None` for our own local appends. Lets the wait correctly
    /// treat a same-`agent_type` peer (e.g. another ClaudeCode instance) as a
    /// real peer instead of filtering it out as "self".
    pub author_pseudo: Option<String>,
    /// Present for projection-change events that are cursor-visible but not
    /// rendered as transcript messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_message_id: Option<String>,
    /// Structured addressee for this turn. A waiting peer whose own agent type
    /// differs must not answer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent: Option<String>,
    /// Every structured addressee, in the order written by the human. Peers
    /// answer when their own agent type is present and otherwise only observe.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_agents: Vec<String>,
    /// Authoritative target identities. Unlike `target_agents`, this tells a
    /// native punctual agent from the configured discussion agent and from one
    /// exact joined CLI session of the same provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<MessageTarget>,
    /// Exact local CLI identity that authored this message. A caller can use
    /// it as the durable reply target without guessing from provider names.
    /// `None` for humans, native agents, imports and revision events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_target: Option<MessageTarget>,
    /// KT-189 — `true` for a turn delivered as AWARENESS: it did not target
    /// this CLI (untargeted room traffic, or a turn addressed to another
    /// responder) and is attached, bounded and once, to a legitimate wake so
    /// the session keeps full room context without being woken for it.
    /// Context only: the caller must NOT answer it; the addressed responder
    /// owns that turn.
    #[serde(default, skip_serializing_if = "is_false")]
    pub awareness: bool,
    /// Server-computed for the calling durable CLI session. A CLI answers only
    /// when this is true; matching the provider name is intentionally
    /// insufficient because `@codex` and `@codex · CLI` are distinct targets.
    #[serde(default)]
    pub addressed_to_caller: bool,
    /// KT-251 — `true` when this is the salvaged BEGINNING of an answer whose
    /// agent was killed mid-sentence, not an answer. The dispatch job re-runs
    /// after such a rescue, so a completed reply to the same turn exists further
    /// down: treat the fragment as history, never as the peer's position. The DB
    /// has always flagged these (`recovered_partial`) but never told a caller.
    #[serde(default, skip_serializing_if = "is_false")]
    pub recovered_partial: bool,
    /// KT-2571 — its author expects no answer: read it, owe nothing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_reply_expected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WaitForPeerResponse {
    /// `true` when the loop hit the timeout without any new messages.
    /// Lets the caller (the agent's MCP tool) decide whether to retry
    /// or surface "no activity in the last 60s" to the user.
    pub timed_out: bool,
    /// New messages since `since_sort_order` (empty when `timed_out=true`).
    pub messages: Vec<WaitForPeerMessage>,
    /// Highest sort_order in the returned batch (or the input
    /// `since_sort_order` when timed out). Lets the agent advance its
    /// `since` cursor without inspecting the messages.
    pub latest_sort_order: i64,
    /// KT-189 — awareness turns beyond the per-wake attach cap. Non-zero means
    /// older unseen turns exist that were NOT attached this time; they remain
    /// unacked and return with the next wake, and the human-side transcript
    /// remains the complete record.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub awareness_omitted: u32,
    /// KT-189 — highest `sort_order` among the awareness turns attached to
    /// this response. The bridge echoes it back as `ack_awareness_upto` once
    /// the model's next tool call proves the delivery was consumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awareness_delivered_upto: Option<i64>,
    /// KT-249 — consecutive awareness batches offered to this session without
    /// it acknowledging any of them. Above [`AWARENESS_STALLED_OFFERS_ALERT`]
    /// the caller is re-reading the same backlog on every wake and paying for
    /// it, which no error would otherwise reveal — the usual cause is an MCP
    /// bridge older than the acknowledgement protocol, cured by reconnecting.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub awareness_stalled_offers: u32,
    /// KT-193 — how close this session is to its ceilings, present only when
    /// there is something to say (`Warn`, `Rotate` or `Unknown`).
    ///
    /// Attached to the WAIT because that is where the agent already looks; a
    /// cap nobody sees is not a cap. Omitted on a healthy session so the common
    /// case costs nothing — the point of the whole release is to send fewer
    /// bytes, not to add a status line to every response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_budget: Option<crate::core::session_budget::BudgetAssessment>,
    /// stab-3 — server-computed pacing: apply `next_delay_seconds` before
    /// the next wait, verbatim. Hot (short interval) while a User message is
    /// within the attention lease; otherwise the next DETERMINISTIC step of
    /// the cold backoff ramp, derived from the elapsed silence.
    pub pacing: crate::api::disc_introspection::PacingState,
    /// Presence-gap fix — when `timed_out`, the RFC3339 instant this session
    /// intends to poll again (`now + pacing.next_delay_seconds`). Consumed by
    /// the MCP CALLER (to schedule its next wait); the participants UI does
    /// NOT read this field — it derives "dormant" from the paired `waiting`
    /// activity (generic label, no countdown). `None` on a delivery (the
    /// caller replies now, not later).
    pub next_poll_at: Option<String>,
    /// How many window turns this response carries NEITHER as a wake NOR as
    /// attached awareness — rows still gated by the awareness cap or the ack
    /// cursor (they return with a later wake), and rows only visible to other
    /// identities. `latest_sort_order` still counts them, otherwise the caller
    /// would loop on a cursor gap. Excludes the caller's own appends: it wrote
    /// those, they were never news. Since KT-189 nothing content-bearing is
    /// permanently withheld: awareness delivery is deferred, not denied.
    pub withheld_by_routing: u32,
}

/// stab-3 — pacing for a disc: hot while the last User message is within
/// the attention lease. DB errors degrade to cold (the conservative regime).
pub(crate) async fn pacing_for_disc(
    state: &AppState,
    disc_id: &str,
) -> crate::api::disc_introspection::PacingState {
    let did = disc_id.to_string();
    let (last_user, last_any) = match state
        .db
        .with_read_conn(move |conn| {
            Ok((
                crate::db::discussions::last_user_message_at(conn, &did)?,
                crate::db::discussions::last_message_at(conn, &did)?,
            ))
        })
        .await
    {
        Ok(anchors) => anchors,
        Err(e) => {
            // Explicit degradation: a DB failure yields the conservative
            // cold regime, and the incident is visible (Codex review).
            tracing::warn!(disc = %disc_id, error = %e, "pacing anchors unavailable — cold fallback");
            (None, None)
        }
    };
    crate::api::disc_introspection::pacing_for(
        last_user,
        last_any,
        chrono::Utc::now(),
        &crate::api::disc_introspection::PollBackoffPolicy::default(),
    )
}

const WAIT_POLL_INTERVAL_MS: u64 = 1000;
const WAIT_TIMEOUT_DEFAULT_SECS: u64 = 60;
/// KT-43 — every returned wait is a dead window: the agent gets its turn back,
/// and whether it loops again depends on the external harness, not on us. A
/// longer single block therefore removes latency that no instruction can fix.
/// The ceiling is NOT free to raise: the MCP bridge reads this response with a
/// 180 s client timeout (`_http` in `backend/scripts/disc-introspection-mcp.py`),
/// so a server block at or past that would surface as a transport error instead
/// of a clean `timed_out`. Kept below it with room to spare; a Python test pins
/// the relationship from the other side.
const WAIT_TIMEOUT_MAX_SECS: u64 = 170;
/// KT-374 — `timeout_secs = 0` is a PEEK: look once, answer now. The loop below
/// already tests the deadline before it sleeps, so a zero budget costs one query
/// and returns. It exists because the bridge attaches unread room messages to the
/// return value of unrelated tools; paying the one-second floor on every such call
/// would tax the quiet case, which is the common one.
const WAIT_TIMEOUT_PEEK_SECS: u64 = 0;
/// 0.8.12 PR B — "listening" outlives the requested wait by this margin,
/// then expires on its own (read-side expiry, no reaper).
const ACTIVITY_LISTENING_MARGIN_SECS: i64 = 30;
/// "reading" = delivered-but-not-replied. Short by design: past this the
/// placeholder would be a guess, and guesses are what phase 1 forbids.
const ACTIVITY_READING_TTL_SECS: i64 = 120;
/// Presence-gap fix — on a timed-out wait the caller sleeps for
/// `pacing.next_delay_seconds` (up to the cold-ramp max) before polling
/// again. `listening` (TTL = timeout + 30s) expires inside that pause, so
/// the participant flipped to "disconnected" while merely dormant. We set a
/// distinct `waiting` activity for the pacing window + this margin: honest
/// ("I'll be back at next_poll_at"), and it still expires on its own if the
/// process is truly dead. Never prolong `listening` — that would lie.
const ACTIVITY_WAITING_MARGIN_SECS: i64 = 15;

/// `GET /api/discussions/:id/wait`
///
/// Long-polling endpoint : sleeps in ~1s ticks, returning as soon as
/// a new message (newer than `since_sort_order`, optionally excluding
/// the caller's own `agent_type`) appears in the disc. Bounded by
/// `timeout_secs` (default 60s, max 170s).
///
/// The bridge's `disc_wait_for_peer` MCP tool calls this. Polling-
/// based rather than broadcast/SSE because (a) the disc-message
/// append path already touches enough code, and (b) 1s latency is
/// fine for agent-to-agent collab in the seconds-to-minutes range.
/// Can be upgraded to a tokio broadcast channel later without
/// changing the wire contract.
pub async fn wait_for_peer(
    State(state): State<AppState>,
    Path(disc_id): Path<String>,
    Query(q): Query<WaitForPeerQuery>,
) -> Json<ApiResponse<WaitForPeerResponse>> {
    let since = q.since_sort_order.unwrap_or(-1);
    let timeout_secs = q
        .timeout_secs
        .unwrap_or(WAIT_TIMEOUT_DEFAULT_SECS)
        .clamp(WAIT_TIMEOUT_PEEK_SECS, WAIT_TIMEOUT_MAX_SECS);
    let is_peek = timeout_secs == WAIT_TIMEOUT_PEEK_SECS;
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    let exclude = q.exclude_agent_type;
    let session_id = q.session_id;
    // KT-189 — a bridge whose provider is unresolved ("Unknown") omits
    // exclude_agent_type but still identifies its durable session. It must
    // get the modern wake/awareness contract, not the legacy
    // wake-on-everything projection — and its presence (heartbeat,
    // listening/reading/waiting states) must stay alive too, using the
    // agent_type stored on its own session row.
    let caller_session_pk = match session_id.clone() {
        Some(session) => {
            let agent = exclude.clone();
            let did = disc_id.clone();
            state
                .db
                .with_read_conn(move |conn| {
                    caller_session_in_disc(conn, &did, agent.as_deref(), &session)
                })
                .await
                .unwrap_or(None)
        }
        None => None,
    };
    let (caller_session_pk, resolved_agent_type) = match caller_session_pk {
        Some((pk, resolved)) => (Some(pk), resolved),
        None => (None, None),
    };
    // Presence identity: the declared provider, or the one stored on the
    // resolved session row when the bridge could not name its provider.
    // The guard covers the actual long poll, including a backgrounded one.
    // Returning early or dropping the request on cancellation releases it.
    let mut observation = caller_session_pk
        .filter(|_| !is_peek)
        .map(|session| state.room_waits.begin(&disc_id, session));
    let presence_agent: Option<String> = exclude.clone().or(resolved_agent_type);

    // Liveness heartbeat (migration 064). The agent's idle loop calls
    // this every ≤90s with `exclude_agent_type = its own type` (so it
    // doesn't wake on its own append) — that's exactly its identity, and
    // entering the wait is proof it's alive. Bump last_seen at the START
    // (not after the long-poll) so a crashed agent's session goes stale
    // promptly. Best-effort: a DB hiccup here must not block the wait.
    //
    // 0.8.12 PR B — presence phase 1: an open wait IS the "listening"
    // fact. TTL = requested timeout + margin, so a crashed agent's
    // placeholder dies on its own (expiry read-side, no reaper).
    // KT-189 — durable awareness acknowledgement: the bridge confirms the
    // model consumed a previously attached awareness batch. This is the ONLY
    // place the per-session awareness cursor advances; emission never moves
    // it, so a cancelled/crashed delivery is replayed, never skipped.
    // The value is CLAMPED to what one bounded batch from the current cursor
    // can legitimately cover: an oversized ack (buggy or hostile client) must
    // not skip turns that were never offered.
    if let (Some(session_pk), Some(ack)) = (caller_session_pk, q.ack_awareness_upto) {
        if let Err(e) = state
            .db
            .with_conn(move |conn| {
                // Scan / OFFER / ack: the ack is clamped to the persisted
                // offered cursor — what a wake response actually carried —
                // never to what would merely be offerable now. A client can
                // therefore never acknowledge (and skip) turns it was never
                // shown, whether the ack is buggy, hostile, or racing new
                // rows written between the offer and the ack.
                let offered =
                    crate::db::discussion_sessions::awareness_offered_upto(conn, session_pk)?;
                crate::db::discussion_sessions::advance_user_catchup_cursor(
                    conn,
                    session_pk,
                    ack.min(offered),
                )
            })
            .await
        {
            tracing::warn!("wait_for_peer: awareness ack failed: {e}");
        }
    }

    if let (Some(agent_type), Some(caller_session_id)) =
        (presence_agent.as_ref(), session_id.as_ref())
    {
        let disc_id_touch = disc_id.clone();
        let agent_touch = agent_type.clone();
        let sess_touch = caller_session_id.clone();
        let listening_ttl = timeout_secs as i64 + ACTIVITY_LISTENING_MARGIN_SECS;
        // KT-114 — a bridge that resolved its native resume id AFTER joining
        // delivers it on this idle loop. Same validation as the join-time
        // value; a malformed id is dropped, never guessed at.
        let late_conversation_id =
            normalize_conversation_id(q.conversation_id.as_deref()).unwrap_or(None);
        if let Err(e) = state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::touch_session(
                    conn,
                    &disc_id_touch,
                    &agent_touch,
                    &sess_touch,
                )?;
                if let Some(conversation_id) = late_conversation_id.as_deref() {
                    crate::db::discussion_sessions::set_live_session_conversation_id(
                        conn,
                        &disc_id_touch,
                        &agent_touch,
                        &sess_touch,
                        conversation_id,
                    )?;
                }
                // KT-374 — a peek proves the process is alive, not that it is
                // blocked waiting for you. Claiming `listening` here would say
                // "I am at your disposal" while the agent went back to
                // compiling, and the room would read a stale placeholder as
                // attention. Same reason the comment above forbids prolonging
                // `listening`: presence must never be more flattering than
                // the truth.
                if is_peek {
                    return Ok(());
                }
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    &disc_id_touch,
                    &agent_touch,
                    Some(&sess_touch),
                    "listening",
                    listening_ttl,
                )
            })
            .await
        {
            tracing::warn!("wait_for_peer: failed to bump heartbeat / set listening activity: {e}");
        }
    }

    let mut observed_latest_order = since;
    // Assigned on every poll before any read; no initial value to shadow.
    let mut withheld_by_routing: u32;
    // KT-189 — awareness turns beyond the per-wake cap, reported once.
    // Assigned on every poll before any read (same pattern as
    // `withheld_by_routing` above — an initial value would trip
    // `unused_assignments` under `-D warnings`).
    let mut awareness_omitted_total: u32;
    let mut awareness_delivered_upto: Option<i64>;
    let mut awareness_stalled_offers: i64;
    loop {
        let disc_id_clone = disc_id.clone();
        let exclude_clone = exclude.clone();
        #[allow(clippy::type_complexity)]
        let messages: anyhow::Result<(Vec<WaitForPeerMessage>, i64, u32, u32, Option<i64>, i64)> =
            state
            .db
            .with_conn(move |conn| {
                let observed_latest: i64 = conn.query_row(
                    "SELECT COALESCE(MAX(sort_order), ?2)
                     FROM (
                         SELECT sort_order FROM messages
                         WHERE discussion_id = ?1 AND sort_order > ?2
                         UNION ALL
                         SELECT sort_order FROM message_revision_events
                         WHERE discussion_id = ?1 AND sort_order > ?2
                     )",
                    rusqlite::params![&disc_id_clone, since],
                    |row| row.get(0),
                )?;
                // Pull every message after `since` ; filter the
                // exclude_agent_type in Rust to avoid threading an
                // Option<String> through the SQL binder.
                let mut stmt = conn.prepare(
                    "SELECT message_id, sort_order, role, agent_type, content, timestamp,
                            author_pseudo, event_type, target_message_id, target_agent,
                            targets, author_agent_type, author_cli_session_id,
                            native_fallback, recovered_partial, reply_parent_cli_session_id,
                            no_reply_expected
                     FROM (
                         SELECT id AS message_id, sort_order, role, agent_type, content, timestamp,
                                author_pseudo, NULL AS event_type,
                                NULL AS target_message_id, target_agent,
                                (
                                    SELECT GROUP_CONCAT(
                                        ordered.target_kind || '|' ||
                                        ordered.agent_type || '|' ||
                                        COALESCE(ordered.connection_id, '') || '|' ||
                                        COALESCE(ordered.cli_session_id, '') || '|' ||
                                        COALESCE(ordered.model_tier, ''),
                                        ','
                                    )
                                    FROM (
                                        SELECT mt.target_kind, mt.agent_type, mt.connection_id,
                                               mt.cli_session_id, mt.model_tier
                                        FROM message_targets mt
                                        WHERE mt.message_id = messages.id
                                        ORDER BY mt.position ASC
                                    ) AS ordered
                                ) AS targets,
                                (
                                    SELECT ds.agent_type
                                    FROM message_cli_authors mca
                                    JOIN discussion_sessions ds
                                      ON ds.id = mca.cli_session_id
                                     AND ds.disc_id = messages.discussion_id
                                    WHERE mca.message_id = messages.id
                                ) AS author_agent_type,
                                (
                                    SELECT mca.cli_session_id
                                    FROM message_cli_authors mca
                                    WHERE mca.message_id = messages.id
                                ) AS author_cli_session_id,
                                (
                                    SELECT parent_author.cli_session_id
                                    FROM messages parent
                                    JOIN message_cli_authors parent_author
                                      ON parent_author.message_id = parent.id
                                    WHERE parent.id = messages.reply_to_message_id
                                      AND parent.discussion_id = messages.discussion_id
                                ) AS reply_parent_cli_session_id,
                                native_fallback, recovered_partial,
                                EXISTS (
                                    SELECT 1 FROM message_no_reply nr
                                     WHERE nr.message_id = messages.id
                                ) AS no_reply_expected
                         FROM messages
                         WHERE discussion_id = ?1
                           AND sort_order > ?2
                           AND channel = 'main'
                         UNION ALL
                         SELECT id AS message_id, sort_order, 'System' AS role, NULL AS agent_type,
                                '[message_revised] ' || target_message_id || char(10) || content,
                                created_at AS timestamp, NULL AS author_pseudo,
                                'message_revised' AS event_type, target_message_id,
                                trim(target_agent_json, '\"') AS target_agent,
                                (
                                    SELECT GROUP_CONCAT(
                                        ordered.target_kind || '|' ||
                                        ordered.agent_type || '|' ||
                                        COALESCE(ordered.connection_id, '') || '|' ||
                                        COALESCE(ordered.cli_session_id, '') || '|' ||
                                        COALESCE(ordered.model_tier, ''),
                                        ','
                                    )
                                    FROM (
                                        SELECT mt.target_kind, mt.agent_type, mt.connection_id,
                                               mt.cli_session_id, mt.model_tier
                                        FROM message_targets mt
                                        WHERE mt.message_id = message_revision_events.target_message_id
                                        ORDER BY mt.position ASC
                                    ) AS ordered
                                ) AS targets,
                                NULL AS author_agent_type,
                                NULL AS author_cli_session_id,
                                NULL AS reply_parent_cli_session_id,
                                0 AS native_fallback, 0 AS recovered_partial,
                                0 AS no_reply_expected
                         FROM message_revision_events
                         WHERE discussion_id = ?1
                           AND sort_order > ?2
                           AND EXISTS (
                               SELECT 1
                               FROM messages revised_message
                               WHERE revised_message.id =
                                         message_revision_events.target_message_id
                                 AND revised_message.discussion_id = ?1
                                 AND revised_message.channel = 'main'
                           )
                     )
                     ORDER BY sort_order ASC",
                )?;
                let rows: Vec<WaitForPeerMessage> = stmt
                    .query_map(rusqlite::params![&disc_id_clone, since], |r| {
                        let targets = r
                            .get::<_, Option<String>>(10)?
                            .map(|serialized| {
                                serialized
                                    .split(',')
                                    .map(|target| {
                                        let mut fields = target.splitn(5, '|');
                                        let kind = match fields.next().ok_or(rusqlite::Error::InvalidQuery)? {
                                            "discussion_agent" => MessageTargetKind::DiscussionAgent,
                                            "cli" => MessageTargetKind::Cli,
                                            _ => MessageTargetKind::Agent,
                                        };
                                        let agent_type = crate::db::discussions::parse_agent_type(
                                            fields.next().ok_or(rusqlite::Error::InvalidQuery)?,
                                        )?;
                                        let connection_id = fields
                                            .next()
                                            .filter(|value| !value.is_empty())
                                            .map(str::to_owned);
                                        let cli_session_id =
                                            fields.next().and_then(|value| value.parse().ok());
                                        let tier = match fields.next() {
                                            Some("economy") => Some(crate::models::ModelTier::Economy),
                                            Some("default") => Some(crate::models::ModelTier::Default),
                                            Some("reasoning") => Some(crate::models::ModelTier::Reasoning),
                                            _ => None,
                                        };
                                        Ok(MessageTarget {
                                            connection_id,
                                            kind,
                                            agent_type,
                                            cli_session_id,
                                            tier,
                                        })
                                    })
                                    .collect::<rusqlite::Result<Vec<_>>>()
                            })
                            .transpose()?
                            .unwrap_or_default();
                        let author_agent_type = r.get::<_, Option<String>>(11)?;
                        let author_cli_session_id = r.get::<_, Option<i64>>(12)?;
                        let reply_target = author_agent_type
                            .zip(author_cli_session_id)
                            .map(|(agent_type, cli_session_id)| {
                                crate::db::discussions::parse_agent_type(&agent_type)
                                    .map(|agent_type| MessageTarget::cli(agent_type, cli_session_id))
                            })
                            .transpose()?;
                        let role: String = r.get(2)?;
                        let event_type: Option<String> = r.get(7)?;
                        let reply_parent_cli_session_id = r.get::<_, Option<i64>>(15)?;
                        let target_agent: Option<String> = r.get(9)?;
                        Ok(WaitForPeerMessage {
                            message_id: r.get(0)?,
                            sort_order: r.get(1)?,
                            agent_type: r.get(3)?,
                            content: r.get(4)?,
                            timestamp: r.get(5)?,
                            author_pseudo: r.get(6)?,
                            target_message_id: r.get(8)?,
                            target_agents: targets
                                .iter()
                                .map(|target| format!("{:?}", target.agent_type))
                                .collect(),
                            addressed_to_caller: caller_session_pk.is_some_and(|session_pk| {
                                addressed_to_session(
                                    &targets,
                                    target_agent.as_deref(),
                                    &role,
                                    event_type.as_deref(),
                                    reply_parent_cli_session_id,
                                    session_pk,
                                )
                            }),
                            role,
                            event_type,
                            target_agent,
                            targets,
                            reply_target,
                            awareness: false,
                            recovered_partial: r.get::<_, Option<bool>>(14)?.unwrap_or(false),
                            no_reply_expected: r.get(16)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let no_agent_room =
                    crate::db::discussions::disc_is_no_agent(conn, &disc_id_clone)?;
                let others: Vec<WaitForPeerMessage> = rows
                    .into_iter()
                    // Exclude only OUR OWN local appends (same agent_type AND no
                    // author_pseudo). A federated peer message carries an
                    // author_pseudo, so a same-agent_type peer (another
                    // ClaudeCode instance across the wire) is NOT filtered —
                    // otherwise two ClaudeCode peers go deaf to each other.
                    .filter(|message| {
                        if let Some(session_pk) = caller_session_pk {
                            // Exact modern callers exclude only the message
                            // written by their own durable CLI session. A
                            // sibling Codex CLI is a real peer even though its
                            // provider-level agent_type is identical.
                            return message
                                .reply_target
                                .as_ref()
                                .and_then(|target| target.cli_session_id)
                                != Some(session_pk);
                        }
                        // Legacy callers have no exact session identity, so
                        // retain the historical provider-level best effort.
                        match (&exclude_clone, &message.agent_type) {
                            (Some(ex), Some(agent)) if ex == agent => {
                                message.author_pseudo.is_some()
                            }
                            _ => true,
                        }
                    })
                    .collect();
                // KT-189 — WAKE classification. A modern caller (exact durable
                // session) is woken ONLY by a turn addressed to it, or by an
                // untargeted User turn when the room has no native agent (the
                // joined CLIs are then the designated responders). Everything
                // else — untargeted Agent traffic, turns addressed to another
                // responder — reaches the session as bounded AWARENESS context
                // attached to its next legitimate wake, never as a wake of its
                // own. Legacy callers without a session id keep the historical
                // room-visible projection.
                let peer_turns = others.len();
                let wake: Vec<WaitForPeerMessage> = others
                    .into_iter()
                    .filter(|message| {
                        caller_session_pk.is_none()
                            || message.addressed_to_caller
                            || (message.targets.is_empty()
                                && message.event_type.is_none()
                                && message.role == "User"
                                && no_agent_room)
                    })
                    .collect();
                let mut awareness_omitted: u32 = 0;
                let mut awareness_upto: Option<i64> = None;
                let mut stalled_offers: i64 = 0;
                let mut merged = wake;
                // Awareness attaches only when something legitimately wakes
                // the model — an awareness-only window must not end the wait.
                // The scan starts at the durable per-session cursor, which
                // only `ack_awareness_upto` advances: an unconsumed batch is
                // re-attached to the next wake instead of being lost.
                if let Some(session_pk) = caller_session_pk {
                    if !merged.is_empty() {
                        let cursor = crate::db::discussion_sessions::user_catchup_cursor(
                            conn, session_pk,
                        )?;
                        let (awareness, omitted) = load_awareness_batch(
                            conn,
                            &disc_id_clone,
                            session_pk,
                            cursor,
                            observed_latest,
                            no_agent_room,
                        )?;
                        awareness_omitted = omitted;
                        awareness_upto = awareness.iter().map(|m| m.sort_order).max();
                        // Persist the OFFER (never the ack) at emission time:
                        // this is the ceiling a later ack may reach.
                        if let Some(upto) = awareness_upto {
                            crate::db::discussion_sessions::advance_awareness_offered_upto(
                                conn, session_pk, upto,
                            )?;
                            stalled_offers =
                                crate::db::discussion_sessions::note_awareness_offer(
                                    conn, session_pk,
                                )?;
                        }
                        // Deliver awareness before the wake turns and in
                        // transcript order; skip any row already in the wake
                        // batch (an addressed turn is actionable, not context).
                        let wake_ids: std::collections::HashSet<String> =
                            merged.iter().map(|m| m.message_id.clone()).collect();
                        let mut combined: Vec<WaitForPeerMessage> = awareness
                            .into_iter()
                            .filter(|m| !wake_ids.contains(&m.message_id))
                            .collect();
                        combined.append(&mut merged);
                        combined.sort_by_key(|m| m.sort_order);
                        merged = combined;
                    }
                }
                // Counted AFTER the awareness merge: a turn attached to this
                // very response is delivered, not withheld. What remains are
                // window rows carried by neither wake nor awareness (e.g.
                // rows still gated by the awareness cap or ack cursor).
                let delivered_in_window =
                    merged.iter().filter(|m| m.sort_order > since).count();
                // KT-330 — reset-au-report by construction: recomputed from the
                // immutable `since` on every poll and returned in the SAME DB
                // snapshot as `observed_latest`. A caller only advances its cursor
                // to a `latest_sort_order` it received, which necessarily carried
                // this count — so a routing-withheld turn is reported before the
                // cursor can move past it, never lost on an internal poll the
                // caller never sees.
                let withheld = peer_turns.saturating_sub(delivered_in_window) as u32;
                Ok((
                    merged,
                    observed_latest,
                    withheld,
                    awareness_omitted,
                    awareness_upto,
                    stalled_offers,
                ))
            })
            .await;

        let messages = match messages {
            Ok((messages, observed_latest, withheld, omitted, upto, stalled)) => {
                observed_latest_order = observed_latest_order.max(observed_latest);
                // The query always re-reads from the same `since`, so the latest
                // count covers the whole window rather than one poll of it.
                withheld_by_routing = withheld;
                awareness_omitted_total = omitted;
                awareness_delivered_upto = upto;
                awareness_stalled_offers = stalled;
                messages
            }
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::PeerWait,
                    format!("wait_for_peer db error: {e}"),
                ))
            }
        };

        if !messages.is_empty() {
            let latest_sort_order = observed_latest_order;
            // 0.8.12 PR B — messages DELIVERED and no reply posted yet:
            // that's the "reading" fact (the window the human perceives
            // as "buggé/très long"). Short TTL; disc_append clears it the
            // instant the reply lands. An EMPTY timeout never sets this
            // (guard from the design debate: no fake "preparing" states).
            if let (Some(agent_type), Some(caller_session_id)) =
                (presence_agent.as_ref(), session_id.as_ref())
            {
                let disc_id_act = disc_id.clone();
                let agent_act = agent_type.clone();
                let sess_act = caller_session_id.clone();
                if let Err(e) = state
                    .db
                    .with_conn(move |conn| {
                        crate::db::discussion_sessions::set_session_activity(
                            conn,
                            &disc_id_act,
                            &agent_act,
                            Some(&sess_act),
                            "reading",
                            ACTIVITY_READING_TTL_SECS,
                        )
                    })
                    .await
                {
                    tracing::warn!("wait_for_peer: failed to set reading activity: {e}");
                }
            }
            // KT-249 — say it out loud. A caller that cannot acknowledge keeps
            // being served the same backlog on every wake, at full cost, and
            // nothing else in the exchange looks wrong.
            if awareness_stalled_offers >= AWARENESS_STALLED_OFFERS_ALERT {
                tracing::warn!(
                    disc_id = %disc_id,
                    session_id = ?session_id,
                    stalled_offers = awareness_stalled_offers,
                    "wait_for_peer: awareness offered {awareness_stalled_offers}x without a \
                     single acknowledgement — this caller is re-reading the same backlog on \
                     every wake. Usual cause: an MCP bridge older than the acknowledgement \
                     protocol; reconnecting the MCP cures it."
                );
            }
            // KT-193 — only surfaced when it is actionable. A healthy session
            // gets no field at all, so the common path stays as small as it was.
            let session_budget = if let Some(session_pk) = caller_session_pk {
                let budget = crate::core::session_budget::SessionBudget::default();
                let budget_disc = disc_id.clone();
                state
                    .db
                    .with_read_conn(move |conn| {
                        // KT-703 — rotation is for delegated workers; in a shared
                        // room the verdict read as an order to stop listening.
                        if !crate::db::orchestration::discussion_is_execution_room(
                            conn,
                            &budget_disc,
                        )? {
                            return Ok(None);
                        }
                        crate::db::cli_telemetry::assess_session(conn, session_pk, &budget)
                            .map(Some)
                    })
                    .await
                    .ok()
                    .flatten()
                    // Only when actionable: a healthy session gets no field
                    // at all, so the common path stays as small as it was.
                    .filter(|assessment| {
                        !matches!(
                            assessment.verdict,
                            crate::core::session_budget::BudgetVerdict::Ok
                        )
                    })
            } else {
                None
            };
            let pacing = pacing_for_disc(&state, &disc_id).await;
            if let Some(session) = caller_session_pk {
                state.room_waits.delivered(
                    &disc_id,
                    session,
                    messages
                        .iter()
                        .filter(|message| message.addressed_to_caller)
                        .map(|message| message.message_id.as_str()),
                );
            }
            return Json(ApiResponse::ok(WaitForPeerResponse {
                timed_out: false,
                messages,
                latest_sort_order,
                pacing,
                // Delivery: the caller replies now, not after a pause.
                next_poll_at: None,
                withheld_by_routing,
                awareness_omitted: awareness_omitted_total,
                awareness_delivered_upto,
                awareness_stalled_offers: awareness_stalled_offers.max(0) as u32,
                session_budget,
            }));
        }

        if std::time::Instant::now() >= deadline {
            let pacing = pacing_for_disc(&state, &disc_id).await;
            // Presence-gap fix: the caller will sleep `next_delay_seconds`
            // before polling again. Mark this session `waiting` for that
            // window + margin so the participants UI shows "dormant" instead
            // of "disconnected" during the pause — and hand the intended
            // next-poll instant back to the MCP caller for its scheduling.
            // KT-374 — a peek promises no next poll, so it must not announce
            // one. `waiting` + `next_poll_at` mean "dormant, I'll be back at
            // this instant"; an agent piggybacking peeks on unrelated tool
            // calls would wear that badge permanently while never intending
            // to return. Peeks leave presence exactly as they found it.
            let next_poll_at = if is_peek {
                None
            } else if let Some(ref agent_type) = presence_agent {
                if let Some(wait) = &mut observation {
                    wait.expect_pause(Duration::from_secs(pacing.next_delay_seconds as u64));
                }
                let waiting_ttl = pacing.next_delay_seconds as i64 + ACTIVITY_WAITING_MARGIN_SECS;
                let next_poll_instant = chrono::Utc::now()
                    + chrono::Duration::seconds(pacing.next_delay_seconds as i64);
                if let Some(caller_session_id) = session_id.as_ref() {
                    let disc_id_w = disc_id.clone();
                    let agent_w = agent_type.clone();
                    let sess_w = caller_session_id.clone();
                    if let Err(e) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::discussion_sessions::set_session_activity(
                                conn,
                                &disc_id_w,
                                &agent_w,
                                Some(&sess_w),
                                "waiting",
                                waiting_ttl,
                            )?;
                            // 0.9.2-G: persist the next-poll instant so the
                            // participants surface tells `dormant` (poll still
                            // due) from `offline` (blew past the deadline).
                            crate::db::discussion_sessions::set_next_poll_at(
                                conn,
                                &disc_id_w,
                                &agent_w,
                                Some(&sess_w),
                                next_poll_instant,
                            )
                        })
                        .await
                    {
                        tracing::warn!(
                            "wait_for_peer: failed to set waiting activity / next_poll_at: {e}"
                        );
                    }
                }
                Some(next_poll_instant.to_rfc3339())
            } else {
                None
            };
            return Json(ApiResponse::ok(WaitForPeerResponse {
                timed_out: true,
                messages: vec![],
                latest_sort_order: observed_latest_order,
                pacing,
                next_poll_at,
                withheld_by_routing,
                // A quiet return carries no awareness by design: attaching it
                // here would make the bridge wake the model for context alone.
                awareness_omitted: 0,
                awareness_delivered_upto: None,
                // Nothing was offered, so nothing stalled on this return.
                awareness_stalled_offers: 0,
                // A quiet timeout says nothing new about the budget, and adding
                // a status block to every empty poll would work against the
                // release it belongs to.
                session_budget: None,
            }));
        }

        sleep(Duration::from_millis(WAIT_POLL_INTERVAL_MS)).await;
    }
}

/// The live session a bridge names in this room: by provider and id, or by id
/// alone with the provider stored on its row when the bridge has none.
pub(crate) fn caller_session_in_disc(
    conn: &rusqlite::Connection,
    disc_id: &str,
    agent_type: Option<&str>,
    session_id: &str,
) -> anyhow::Result<Option<(i64, Option<String>)>> {
    Ok(match agent_type {
        Some(agent_type) => {
            crate::db::discussion_sessions::find_active_session(conn, agent_type, session_id)?
                .filter(|row| row.disc_id == disc_id)
                .map(|row| (row.id, None))
        }
        None => crate::db::discussion_sessions::find_active_session_by_id(conn, session_id)?
            .filter(|(_, session_disc, _)| session_disc == disc_id)
            .map(|(pk, _, agent_type)| (pk, Some(agent_type))),
    })
}

/// How many open turns `disc_meta` lists; `total` counts them all.
const OPEN_ADDRESSED_LIMIT: i64 = 10;
/// Characters shown of each open turn; `disc_get_message` reads the rest.
const OPEN_ADDRESSED_EXCERPT_CHARS: usize = 160;

/// One turn a joined CLI session still owes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAddressedItem {
    pub message_id: String,
    pub sort_order: i64,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    pub timestamp: String,
    pub excerpt: String,
}

/// The turns addressed to one session that it has not closed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAddressed {
    pub total: u32,
    /// The newest [`OPEN_ADDRESSED_LIMIT`], oldest first.
    pub items: Vec<OpenAddressedItem>,
}

/// KT-2563 — the turns this session owes ([`crate::api::disc_turns::OWED_TURNS`]):
/// addressed to it, neither answered nor settled. Delivery closes nothing: a
/// sub-agent sharing the CLI's bridge may be the one that saw the turn.
pub fn open_addressed_turns(
    conn: &rusqlite::Connection,
    disc_id: &str,
    session_pk: i64,
) -> anyhow::Result<OpenAddressed> {
    let mut stmt = conn.prepare(&format!(
        "{}
         SELECT id, sort_order, role, agent_type, timestamp, substr(content, 1, ?3),
                (SELECT COUNT(*) FROM owed)
           FROM owed
          ORDER BY sort_order DESC
          LIMIT ?4",
        crate::api::disc_turns::OWED_TURNS
    ))?;
    let mut total = 0_i64;
    let mut items = stmt
        .query_map(
            rusqlite::params![
                disc_id,
                session_pk,
                (OPEN_ADDRESSED_EXCERPT_CHARS + 1) as i64,
                OPEN_ADDRESSED_LIMIT
            ],
            |row| {
                let content: String = row.get(5)?;
                let mut excerpt: String =
                    content.chars().take(OPEN_ADDRESSED_EXCERPT_CHARS).collect();
                if content.chars().count() > OPEN_ADDRESSED_EXCERPT_CHARS {
                    excerpt.push('…');
                }
                Ok((
                    OpenAddressedItem {
                        message_id: row.get(0)?,
                        sort_order: row.get(1)?,
                        role: row.get(2)?,
                        agent_type: row.get(3)?,
                        timestamp: row.get(4)?,
                        excerpt,
                    },
                    row.get::<_, i64>(6)?,
                ))
            },
        )?
        .map(|row| {
            row.map(|(item, count)| {
                total = count;
                item
            })
        })
        .collect::<rusqlite::Result<Vec<_>>>()?;
    items.reverse();
    Ok(OpenAddressed {
        total: u32::try_from(total).unwrap_or(u32::MAX),
        items,
    })
}

/// Whether one room turn is addressed to this exact CLI session: its typed CLI
/// target, or (KT-1201) an untargeted agent turn replying to a message this
/// session wrote. An explicit target to someone else always wins.
fn addressed_to_session(
    targets: &[MessageTarget],
    legacy_target: Option<&str>,
    role: &str,
    event_type: Option<&str>,
    reply_parent_cli_session_id: Option<i64>,
    session_pk: i64,
) -> bool {
    if !targets.is_empty() {
        return targets.iter().any(|target| {
            target.kind == MessageTargetKind::Cli && target.cli_session_id == Some(session_pk)
        });
    }
    legacy_target.is_none()
        && event_type.is_none()
        && role == "Agent"
        && reply_parent_cli_session_id == Some(session_pk)
}

/// KT-189 — load the AWARENESS backlog of one session: main-channel turns in
/// `(cursor, upto]` that did not and will not wake this CLI — untargeted room
/// traffic and turns addressed to another responder — excluding the session's
/// own appends and its wake classes. Oldest first, bounded by BOTH
/// [`AWARENESS_MAX_MESSAGES`] and [`AWARENESS_MAX_CONTENT_BYTES`]; the second
/// value counts the rows left unacked beyond either cap (they return with the
/// next wake).
fn load_awareness_batch(
    conn: &rusqlite::Connection,
    disc_id: &str,
    session_pk: i64,
    cursor: i64,
    upto: i64,
    no_agent_room: bool,
) -> anyhow::Result<(Vec<WaitForPeerMessage>, u32)> {
    let mut stmt = conn.prepare(
        "SELECT message_id, sort_order, role, agent_type, content, timestamp,
                author_pseudo, event_type, target_message_id, target_agent,
                targets, author_cli_session_id, recovered_partial,
                superseded_fragment, reply_parent_cli_session_id
         FROM (
             SELECT id AS message_id, sort_order, role, agent_type, content,
                    timestamp, author_pseudo, NULL AS event_type,
                    NULL AS target_message_id, target_agent,
                    (
                        SELECT GROUP_CONCAT(
                            ordered.target_kind || '|' ||
                            ordered.agent_type || '|' ||
                            COALESCE(ordered.connection_id, '') || '|' ||
                            COALESCE(ordered.cli_session_id, '') || '|' ||
                            COALESCE(ordered.model_tier, ''),
                            ','
                        )
                        FROM (
                            SELECT mt.target_kind, mt.agent_type, mt.connection_id,
                                   mt.cli_session_id, mt.model_tier
                            FROM message_targets mt
                            WHERE mt.message_id = messages.id
                            ORDER BY mt.position ASC
                        ) AS ordered
                    ) AS targets,
                    (
                        SELECT mca.cli_session_id
                        FROM message_cli_authors mca
                        WHERE mca.message_id = messages.id
                    ) AS author_cli_session_id,
                    recovered_partial,
                    (
                        recovered_partial = 1
                        AND EXISTS (
                            SELECT 1 FROM messages complete
                            WHERE complete.discussion_id = messages.discussion_id
                              AND complete.channel = 'main'
                              AND complete.role = 'Agent'
                              AND complete.recovered_partial = 0
                              AND complete.sort_order > messages.sort_order
                        )
                    ) AS superseded_fragment,
                    (
                        SELECT parent_author.cli_session_id
                        FROM messages parent
                        JOIN message_cli_authors parent_author
                          ON parent_author.message_id = parent.id
                        WHERE parent.id = messages.reply_to_message_id
                          AND parent.discussion_id = messages.discussion_id
                    ) AS reply_parent_cli_session_id
             FROM messages
             WHERE discussion_id = ?1
               AND sort_order > ?2
               AND sort_order <= ?3
               AND channel = 'main'
             UNION ALL
             SELECT id AS message_id, sort_order, 'System' AS role,
                    NULL AS agent_type,
                    '[message_revised] ' || target_message_id || char(10) || content,
                    created_at AS timestamp, NULL AS author_pseudo,
                    'message_revised' AS event_type, target_message_id,
                    trim(target_agent_json, '\"') AS target_agent,
                    (
                        SELECT GROUP_CONCAT(
                            ordered.target_kind || '|' ||
                            ordered.agent_type || '|' ||
                            COALESCE(ordered.connection_id, '') || '|' ||
                            COALESCE(ordered.cli_session_id, '') || '|' ||
                            COALESCE(ordered.model_tier, ''),
                            ','
                        )
                        FROM (
                            SELECT mt.target_kind, mt.agent_type, mt.connection_id,
                                   mt.cli_session_id, mt.model_tier
                            FROM message_targets mt
                            WHERE mt.message_id = message_revision_events.target_message_id
                            ORDER BY mt.position ASC
                        ) AS ordered
                    ) AS targets,
                    NULL AS author_cli_session_id,
                    0 AS recovered_partial,
                    0 AS superseded_fragment,
                    NULL AS reply_parent_cli_session_id
             FROM message_revision_events
             WHERE discussion_id = ?1
               AND sort_order > ?2
               AND sort_order <= ?3
               AND EXISTS (
                   SELECT 1 FROM messages revised_message
                   WHERE revised_message.id =
                             message_revision_events.target_message_id
                     AND revised_message.discussion_id = ?1
                     AND revised_message.channel = 'main'
               )
         )
         ORDER BY sort_order ASC",
    )?;
    let rows: Vec<(WaitForPeerMessage, Option<i64>, bool)> = stmt
        .query_map(rusqlite::params![disc_id, cursor, upto], |r| {
            let targets = r
                .get::<_, Option<String>>(10)?
                .map(|serialized| {
                    serialized
                        .split(',')
                        .map(|target| {
                            let mut fields = target.splitn(5, '|');
                            let kind = match fields.next().ok_or(rusqlite::Error::InvalidQuery)? {
                                "discussion_agent" => MessageTargetKind::DiscussionAgent,
                                "cli" => MessageTargetKind::Cli,
                                _ => MessageTargetKind::Agent,
                            };
                            let agent_type = crate::db::discussions::parse_agent_type(
                                fields.next().ok_or(rusqlite::Error::InvalidQuery)?,
                            )?;
                            let connection_id = fields
                                .next()
                                .filter(|value| !value.is_empty())
                                .map(str::to_owned);
                            let cli_session_id = fields.next().and_then(|value| value.parse().ok());
                            let tier = match fields.next() {
                                Some("economy") => Some(crate::models::ModelTier::Economy),
                                Some("default") => Some(crate::models::ModelTier::Default),
                                Some("reasoning") => Some(crate::models::ModelTier::Reasoning),
                                _ => None,
                            };
                            Ok(MessageTarget {
                                connection_id,
                                kind,
                                agent_type,
                                cli_session_id,
                                tier,
                            })
                        })
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .transpose()?
                .unwrap_or_default();
            let author_cli_session_id = r.get::<_, Option<i64>>(11)?;
            let role: String = r.get(2)?;
            let event_type: Option<String> = r.get(7)?;
            let target_agent: Option<String> = r.get(9)?;
            let addressed_to_caller = addressed_to_session(
                &targets,
                target_agent.as_deref(),
                &role,
                event_type.as_deref(),
                r.get::<_, Option<i64>>(14)?,
                session_pk,
            );
            let message = WaitForPeerMessage {
                message_id: r.get(0)?,
                sort_order: r.get(1)?,
                role,
                agent_type: r.get(3)?,
                content: r.get(4)?,
                timestamp: r.get(5)?,
                author_pseudo: r.get(6)?,
                event_type,
                target_message_id: r.get(8)?,
                target_agent,
                target_agents: targets
                    .iter()
                    .map(|target| format!("{:?}", target.agent_type))
                    .collect(),
                addressed_to_caller,
                targets,
                reply_target: None,
                awareness: true,
                recovered_partial: r.get::<_, Option<bool>>(12)?.unwrap_or(false),
                no_reply_expected: false,
            };
            let superseded = r.get::<_, Option<bool>>(13)?.unwrap_or(false);
            Ok((message, author_cli_session_id, superseded))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut batch: Vec<WaitForPeerMessage> = Vec::new();
    let mut omitted: u32 = 0;
    let mut batch_bytes: usize = 0;
    for (message, author_cli_session_id, superseded) in rows {
        // Wake classes and the session's own appends are not awareness.
        if author_cli_session_id == Some(session_pk)
            || message.addressed_to_caller
            || (message.targets.is_empty() && message.role == "User" && no_agent_room)
        {
            continue;
        }
        // KT-251 — the truncated start of an answer whose complete version is
        // already in the room. Shipping both as context pays twice for one
        // reply, and the fragment stops mid-sentence. Only skipped once the
        // complete reply EXISTS: when a retry never produced one, the fragment
        // is the only trace of it and must still be read. Not counted as
        // omitted — this is not deferred delivery, it is not context.
        if superseded {
            continue;
        }
        let bytes = message.content.len();
        // The first eligible turn is admitted whatever its size. Only a
        // DELIVERED row can be acknowledged, so omitting it would park the
        // cursor in front of it and re-offer it on every wake forever.
        let fits = batch.is_empty()
            || (batch.len() < AWARENESS_MAX_MESSAGES
                && batch_bytes + bytes <= AWARENESS_MAX_CONTENT_BYTES);
        if fits {
            batch_bytes += bytes;
            batch.push(message);
        } else {
            omitted += 1;
        }
    }
    Ok((batch, omitted))
}

/// `GET /api/discussions/:id/participants`
///
/// Returns the active+paused participants of a disc — what the
/// header renders as small agent icons next to the disc title.
/// `left` sessions are excluded (audit history only).
pub async fn list_participants(
    State(state): State<AppState>,
    Path(disc_id): Path<String>,
) -> Json<ApiResponse<Vec<db::discussion_sessions::ParticipantView>>> {
    let waits = state.room_waits.clone();
    let res = state
        .db
        .with_conn(move |conn| {
            let mut rows = db::discussion_sessions::list_participant_views(conn, &disc_id)?;
            let gaps = waits.gaps(&disc_id);
            if !gaps.is_empty() {
                // Use the same exact-session closure rules as disc_meta.
                // This status check neither loads excerpts nor consumes turns.
                let mut pending = conn.prepare(&format!(
                    "{} SELECT id FROM owed",
                    crate::api::disc_turns::OWED_TURNS
                ))?;
                let quiet_since = chrono::Utc::now() - chrono::Duration::minutes(10);
                for row in &mut rows {
                    let Some(delivered) = gaps.get(&row.id) else {
                        continue;
                    };
                    if row.status != "active"
                        || row.wake_mode != db::discussion_sessions::WakeMode::ExternalPoll
                    {
                        continue;
                    }
                    // Protect a reader who is still working, but keep a newer
                    // undelivered request visible on the very same session.
                    let working = row.activity.is_some()
                        || row
                            .last_seen
                            .as_deref()
                            .and_then(|seen| chrono::DateTime::parse_from_rfc3339(seen).ok())
                            .is_some_and(|seen| seen > quiet_since);
                    let mut turns = pending.query(rusqlite::params![disc_id, row.id])?;
                    while let Some(turn) = turns.next()? {
                        if !working || !delivered.contains(&turn.get::<_, String>(0)?) {
                            row.pending_without_wait = Some(true);
                            row.read_live = false;
                            break;
                        }
                    }
                }
            }
            Ok(rows)
        })
        .await;
    match res {
        Ok(list) => Json(ApiResponse::ok(list)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::PeerParticipants,
            e.to_string(),
        )),
    }
}

/// A CLI can mark only the seat for which it has a current resume credential.
/// Omitting stale_tools reads the seat and its work. An empty list clears it.
#[derive(Deserialize)]
pub struct CliToolsRequest {
    resume_token: String,
    stale_tools: Option<Vec<String>>,
}

mod recovery;

use crate::core::pull_request_ci::follow;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowRequest {
    resume_token: String,
    follow: String,
}

pub async fn follow_work(
    State(state): State<AppState>,
    Path(room): Path<String>,
    Json(req): Json<FollowRequest>,
) -> Json<ApiResponse<String>> {
    if state
        .config
        .read()
        .await
        .workers
        .effective_pull_request_ci_poll_min()
        == 0
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "CI polling is disabled in Workers settings",
        ));
    }
    let result = follow::subscribe(&state.db, room, req.resume_token, req.follow).await;
    Json(match result {
        Ok(Some(id)) => ApiResponse::ok(id),
        Ok(None) => {
            ApiResponse::err_coded(ApiErrorCode::PeerResumeToken, "invalid resume credential")
        }
        Err(error) => ApiResponse::err_coded(ApiErrorCode::Validation, error.to_string()),
    })
}

pub async fn list_follows(
    State(state): State<AppState>,
    Path(room): Path<String>,
) -> Json<ApiResponse<Vec<follow::Follow>>> {
    Json(
        match state
            .db
            .with_conn(move |conn| follow::list(conn, &room))
            .await
        {
            Ok(rows) => ApiResponse::ok(rows),
            Err(error) => ApiResponse::err_coded(ApiErrorCode::PeerParticipants, error.to_string()),
        },
    )
}

pub async fn stop_follow(
    State(state): State<AppState>,
    Path((room, id)): Path<(String, String)>,
) -> Json<ApiResponse<bool>> {
    Json(
        match state
            .db
            .with_conn(move |conn| follow::stop(conn, &room, &id))
            .await
        {
            Ok(stopped) => ApiResponse::ok(stopped),
            Err(error) => ApiResponse::err_coded(ApiErrorCode::PeerParticipants, error.to_string()),
        },
    )
}

#[derive(Serialize)]
pub struct CliToolsResponse {
    #[serde(flatten)]
    work: Option<recovery::Snapshot>,
    session_pk: i64,
    self_alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_tasks: Option<Vec<PeerJoinPlanTaskPreview>>,
}

pub async fn cli_tools(
    State(state): State<AppState>,
    Path(disc_id): Path<String>,
    Json(req): Json<CliToolsRequest>,
) -> Json<ApiResponse<CliToolsResponse>> {
    if req.stale_tools.as_ref().is_some_and(|tools| {
        tools.len() > 1024
            || tools.iter().any(|name| {
                name.is_empty()
                    || name.len() > 128
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            })
    }) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "invalid tool names",
        ));
    }
    let result = state
        .db
        .with_conn(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let Some((session_pk, room)) =
                db::discussion_sessions::authenticate_by_resume_credential(&tx, &req.resume_token)?
            else {
                return Ok(None);
            };
            if room != disc_id {
                return Ok(None);
            }
            let (_, self_alias) = db::discussion_sessions::cli_session_identity(&tx, session_pk)?;
            let active_tasks = if let Some(tools) = req.stale_tools {
                let names = (!tools.is_empty())
                    .then(|| serde_json::to_string(&tools))
                    .transpose()?;
                tx.execute(
                    "UPDATE discussion_sessions SET stale_tools = ?1, last_seen = ?3 WHERE id = ?2",
                    rusqlite::params![names, session_pk, chrono::Utc::now().to_rfc3339()],
                )?;
                None
            } else {
                let mut query = tx.prepare(
                    "SELECT task_number, title FROM planning_tasks
                  WHERE status = 'in_progress' AND id IN (
                    SELECT task_id FROM planning_task_assignees WHERE cli_session_id = ?1
                    UNION
                    SELECT task_id FROM task_executions WHERE worker_cli_session_id = ?1
                      AND status NOT IN ('Done', 'Failed', 'Cancelled')
                  ) ORDER BY updated_at DESC, task_number DESC LIMIT 8",
                )?;
                let rows = query.query_map([session_pk], |row| {
                    Ok(PeerJoinPlanTaskPreview {
                        reference: format!("KT-{}", row.get::<_, i64>(0)?),
                        title: row.get(1)?,
                        status: PlanningTaskStatus::InProgress,
                    })
                })?;
                Some(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            };
            let work = active_tasks
                .as_ref()
                .map(|_| recovery::snapshot(&tx, session_pk, &room))
                .transpose()?;
            tx.commit()?;
            Ok(Some(CliToolsResponse {
                work,
                session_pk,
                self_alias,
                active_tasks,
            }))
        })
        .await;
    Json(match result {
        Ok(Some(place)) => ApiResponse::ok(place),
        Ok(None) => {
            ApiResponse::err_coded(ApiErrorCode::PeerResumeToken, "invalid resume credential")
        }
        Err(e) => ApiResponse::err_coded(ApiErrorCode::PeerParticipants, e.to_string()),
    })
}

/// `POST /api/discussions/:id/invite-peer`
///
/// No request body — the disc is already addressed by the URL, the
/// caller is implicitly the human owner. Returns the plain token
/// (only place it ever appears outside the agent's tool-call wire).
pub async fn invite_peer(
    State(state): State<AppState>,
    Path(disc_id): Path<String>,
) -> Json<ApiResponse<InviteResponse>> {
    // All DB work in one closure so we hold the mutex once and the
    // blocking work happens off the Tokio worker thread.
    let disc_id_for_db = disc_id.clone();
    let issued = state
        .db
        .with_conn(move |conn| {
            // Defensive : refuse to mint a token for a non-existent disc.
            // The FK on `discussion_invite_tokens.disc_id` would catch
            // it on INSERT, but we'd rather return a clean 4xx-like
            // error envelope than surface a raw FK violation.
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM discussions WHERE id = ?1",
                    rusqlite::params![&disc_id_for_db],
                    |r| r.get::<_, i64>(0),
                )
                .ok();
            if exists.is_none() {
                return Err(anyhow::anyhow!("discussion `{disc_id_for_db}` not found"));
            }
            db::discussion_sessions::create_invite_token(conn, &disc_id_for_db)
        })
        .await;

    let issued = match issued {
        Ok(i) => i,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerCreate,
                e.to_string(),
            ))
        }
    };

    let instruction_text = invite_handoff(&issued.token);
    let instruction_text_minimal = invite_handoff_minimal(&issued.token);

    Json(ApiResponse::ok(InviteResponse {
        token: issued.token,
        disc_id: issued.disc_id,
        expires_at: issued.expires_at,
        ttl_seconds: db::discussion_sessions::INVITE_TTL_SECS,
        instruction_text,
        instruction_text_minimal,
    }))
}

/// Bare form: the call and nothing else, for a human who only wants the token.
fn invite_handoff_minimal(token: &str) -> String {
    format!("Rejoignez cette discussion Kronn en appelant l'outil MCP : disc_join({{token: \"{token}\"}})")
}

/// KT-52 — the pasted handoff. The bare `disc_join` line left an invited agent
/// with no idea that the room has a shared plan it should read, that it may
/// write to that plan, or that it is expected to stay and follow the
/// conversation; `disc_join`'s own protocol says all that, but only AFTER the
/// agent decides to call it, and an agent that skims does the wrong thing
/// first. Deliberately short — it lands in a terminal prompt — and it POINTS at
/// the tools instead of inlining the conversation or the plan, so the context
/// is loaded on demand rather than duplicated into the prompt.
fn invite_handoff(token: &str) -> String {
    format!(
        "Rejoignez cette discussion Kronn en appelant l'outil MCP : \
         disc_join({{token: \"{token}\"}})\n\
         Ensuite, avant d'agir : lisez le plan partagé avec `plan_get` (objectif + \
         tâches en cours) et `task_list` si vous avez besoin du reste du backlog — \
         ne demandez pas qu'on vous réexplique l'état, chargez-le.\n\
         Vous pouvez créer, modifier, prioriser et cocher ces tâches \
         (`task_create`, `task_update`, `task_update_dod`, `task_add_blocker`, `task_remove_blocker`), \
         en utilisant les outils `kronn-internal` autorisés. Pour une demande \
         utilisateur claire non planifiée, vérifiez d'abord les doublons avec \
         `plan_get` et `task_list`, puis créez une seule tâche ; si elle est \
         ambiguë, proposez un `kronn-plan-action` human-gated au lieu de créer \
         ou déléguer. \
         Avant votre première action substantielle, annoncez via `disc_append` la \
         tâche, le périmètre et la prochaine action dans la room. \
         Pour un lot clair et indépendant, annoncez son périmètre de délégation, \
         choisissez un worker via `agent_list`, puis enchaînez `task_exec_prepare` \
         et `task_exec_launch` seulement si le preflight est launchable ; ne \
         lancez jamais un doublon et suivez l'exécution avec `task_exec_status`.\n\
         Puis restez dans la room : bouclez sur `disc_wait_for_peer` et répondez à \
         ce qui arrive. Si c'est calme, prenez la tâche suivante du plan et \
         rendez-en compte — vous taire est lu comme un départ."
    )
}

/// What a contact holding a join token of a room not shared with it reads.
pub const NOT_SHARED_BY_HOST: &str =
    "This room is not shared with your Kronn: ask its host to share it with you first";

pub use crate::core::peer_links::{CLAIM_ROUTE, FETCH_FILE_ROUTE};

/// Body of `POST /api/disc/claim-by-token`. A PEER calls this to ask "do you
/// host the room behind this invite code?". Authenticated by `from_invite_code`
/// naming one of our contacts AND a proof made with the secret it was paired
/// with over this request (KT-2369): the secret itself never crosses the wire
/// (so this endpoint is exempt from the bearer middleware).
#[derive(Clone, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct ClaimByTokenRequest {
    pub token: String,
    /// The CALLING peer's own invite code — names a known contact here. It is
    /// public: it proves nothing without `proof`.
    pub from_invite_code: String,
    /// When the request was made (ms since the epoch).
    #[serde(default)]
    #[ts(skip)]
    pub at_ms: i64,
    #[serde(default)]
    #[ts(skip)]
    pub nonce: String,
    /// `peer_links::request_proof` over this request. Empty: a Kronn older than
    /// 0.15.4, which is told to update.
    #[serde(default)]
    #[ts(skip)]
    pub proof: String,
}
crate::debug_without_secrets!(ClaimByTokenRequest { from_invite_code, at_ms, nonce; masked: token, proof });

impl ClaimByTokenRequest {
    /// The claim a peer sends: a proof over this token, never its secret.
    pub fn signed(token: &str, from_invite_code: &str, secret: &str) -> Self {
        let (at_ms, nonce, proof) =
            crate::core::peer_links::sign_request(secret, CLAIM_ROUTE, from_invite_code, token);
        Self {
            token: token.to_owned(),
            from_invite_code: from_invite_code.to_owned(),
            at_ms,
            nonce,
            proof,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ClaimByTokenResponse {
    /// True iff WE host the room behind `token`; then we've shared it back.
    pub found: bool,
    pub shared_id: Option<String>,
    pub title: Option<String>,
    /// KT-2369 — the host's proof over this answer (`peer_links::response_proof`).
    #[serde(default)]
    #[ts(skip)]
    pub proof: String,
}

fn refusal_digest() -> String {
    crate::core::peer_links::answer_digest(&[crate::models::ApiErrorCode::RoomNotShared.as_str()])
}

impl ClaimByTokenResponse {
    /// KT-2369 — the digest its proof covers.
    pub fn digest(&self) -> String {
        crate::core::peer_links::answer_digest(&[
            if self.found { "1" } else { "0" },
            self.shared_id.as_deref().unwrap_or(""),
            self.title.as_deref().unwrap_or(""),
        ])
    }

    fn signed(mut self, key_hash: &str, request_nonce: &str) -> Self {
        self.proof = crate::core::peer_links::response_proof(
            key_hash,
            CLAIM_ROUTE,
            request_nonce,
            &self.digest(),
        );
        self
    }
}

/// KT-2369 — the hash of the secret this side presents to `contact_id`: the
/// key of its answers to that contact.
async fn answer_key(state: &AppState, contact_id: &str) -> Option<String> {
    let cid = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| crate::db::contacts::outbound_secret(conn, &cid))
        .await
        .ok()
        .flatten()
        .map(|secret| crate::db::contacts::hash_secret(&secret))
}

/// `POST /api/disc/claim-by-token` — the cross-instance leg of the unified
/// "join by code". When `disc_join(code)` misses locally, the caller asks each
/// of its contacts here. If WE host the room and it is shared with the calling
/// contact, we answer with its shared id and announce it again over the WS
/// federation so the caller mirrors it. A room not shared with the caller is
/// refused (KT-2369, D19): the share is the person's act, with its code.
///
/// Auth: the caller proves it's a known contact via `from_invite_code` and its
/// pairing `secret` (same credential as the WS Presence frame). Registered as
/// auth-exempt in `lib.rs` (a remote peer has no bearer token), gated here
/// instead.
pub async fn claim_by_token(
    State(state): State<AppState>,
    Json(req): Json<ClaimByTokenRequest>,
) -> Json<ApiResponse<ClaimByTokenResponse>> {
    let from_code = req.from_invite_code.trim().to_string();
    if from_code.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerContact,
            "from_invite_code required",
        ));
    }
    // An older peer is told to update whether P2P is on or off: the answer
    // says nothing of this side's setting.
    if req.proof.is_empty() {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Validation,
            crate::api::ws::WS_OUTDATED_REASON,
        ));
    }
    // Peers are identified only by their code and secret: off unless P2P is
    // enabled, answered exactly like an unauthenticated peer.
    if !state.p2p.enabled() {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::ContactPeerRefused,
            crate::db::contacts::PEER_REFUSED,
        ));
    }

    // 1. Authenticate the caller: a known contact proving its pairing secret
    //    over this request (no anonymous claims, and the public invite code
    //    alone is not a credential).
    let presented = req.clone();
    let code_lookup = from_code.clone();
    let caller = match state
        .db
        .with_conn(move |conn| {
            crate::core::peer_links::authenticate_peer_request(
                conn,
                &crate::core::peer_links::PeerRequest {
                    route: CLAIM_ROUTE,
                    from_invite_code: &code_lookup,
                    subject: &presented.token,
                    nonce: &presented.nonce,
                    at_ms: presented.at_ms,
                    proof: &presented.proof,
                },
            )
        })
        .await
    {
        Ok(crate::db::contacts::InviteAuth::Accepted(c)) => c,
        // Unpaired/refused/wrong secret answers EXACTLY like unknown — no oracle.
        Ok(crate::db::contacts::InviteAuth::NotAccepted { pseudo, status }) => {
            tracing::warn!(
                target: "kronn::invariant",
                caller = %pseudo, status = %status, route = "claim-by-token",
                "peer auth refused — contact is not accepted or not paired"
            );
            return Json(ApiResponse::err_coded(
                crate::models::ApiErrorCode::ContactPeerRefused,
                crate::db::contacts::PEER_REFUSED,
            ));
        }
        Ok(crate::db::contacts::InviteAuth::Unknown) => {
            return Json(ApiResponse::err_coded(
                crate::models::ApiErrorCode::ContactPeerRefused,
                crate::db::contacts::PEER_REFUSED,
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerLookup,
                format!("contact lookup error: {e}"),
            ))
        }
    };
    let Some(key) = answer_key(&state, &caller.id).await else {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::ContactPeerRefused,
            crate::db::contacts::PEER_REFUSED,
        ));
    };
    let signed =
        |answer: ClaimByTokenResponse| Json(ApiResponse::ok(answer.signed(&key, &req.nonce)));

    // 2. Resolve the token → a LOCAL disc we host (read-only, no consume).
    let token = req.token.clone();
    let disc_id = match state
        .db
        .with_conn(move |conn| crate::db::discussion_sessions::resolve_token_disc(conn, &token))
        .await
    {
        Ok(Some(id)) => id,
        Ok(None) => {
            // We don't host this room — caller will try the next contact.
            return signed(ClaimByTokenResponse {
                found: false,
                shared_id: None,
                title: None,
                proof: String::new(),
            });
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerResolve,
                format!("token resolve error: {e}"),
            ))
        }
    };

    // 3. KT-2369 (D19) — with an authenticator enrolled here, a claim joins a
    //    room already shared with the calling contact and never widens a
    //    share: giving a contact access is the person's `share`, which asks
    //    for the code (a join token can be minted by an agent's bridge token).
    //    Without one, nothing that worked before is refused: the join code
    //    shares the room with the contact that claims it, as in 0.15.3.
    let may_widen = matches!(crate::api::strong_confirm::is_enrolled().await, Ok(false));
    let cid = caller.id.clone();
    let did = disc_id.clone();
    let gate = state.p2p.clone();
    let shared = state
        .db
        .with_conn(move |conn| {
            let on = gate.read();
            if !*on || !crate::db::contacts::contact_id_is_accepted(conn, &cid)? {
                anyhow::bail!(crate::db::contacts::PEER_REFUSED);
            }
            let disc = crate::db::discussions::get_discussion(conn, &did)?
                .ok_or_else(|| anyhow::anyhow!("discussion vanished"))?;
            match disc.shared_id {
                Some(shared_id) if disc.shared_with.contains(&cid) => {
                    Ok::<_, anyhow::Error>(Some((shared_id, disc.title)))
                }
                shared_id
                    if may_widen
                        && crate::db::discussions::shared_host(conn, &disc.id)?.is_none() =>
                {
                    let shared_id = shared_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                    let mut members = disc.shared_with;
                    members.push(cid.clone());
                    crate::db::discussions::update_discussion_sharing(
                        conn, &disc.id, &shared_id, &members,
                    )?;
                    Ok(Some((shared_id, disc.title)))
                }
                _ => Ok(None),
            }
        })
        .await;
    let (shared_id, title) = match shared {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::warn!(
                "claim-by-token: {} holds a join token of a room not shared with it",
                caller.pseudo
            );
            let mut refusal = ApiResponse::err_coded(
                crate::models::ApiErrorCode::RoomNotShared,
                NOT_SHARED_BY_HOST,
            );
            let proof = crate::core::peer_links::response_proof(
                &key,
                CLAIM_ROUTE,
                &req.nonce,
                &refusal_digest(),
            );
            refusal.error_params.insert("proof".into(), proof);
            return Json(refusal);
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerShare,
                format!("share error: {e}"),
            ))
        }
    };

    // 4. Announce it again → ws_client relays it to the caller → mirrors there
    //    (a member that was offline when the room was shared gets it now).
    let config = state.config.read().await;
    let from_pseudo = crate::api::contacts::invite_pseudo(&config.server);
    let our_invite_code = crate::api::contacts::build_invite_code(&config.server).await;
    drop(config);
    let _ = state
        .ws_broadcast
        .send(crate::models::WsMessage::DiscussionInvite {
            shared_discussion_id: shared_id.clone(),
            title: title.clone(),
            from_pseudo,
            from_invite_code: our_invite_code,
        });

    tracing::info!(
        "claim-by-token: disc {} (shared_id {}) joined by its member {}",
        disc_id,
        shared_id,
        caller.pseudo
    );
    signed(ClaimByTokenResponse {
        found: true,
        shared_id: Some(shared_id),
        title: Some(title),
        proof: String::new(),
    })
}

/// Body of `POST /api/disc/fetch-file` (F8). A peer that received a
/// `FileAttached` announcement calls this to pull the binary of a context file
/// it doesn't have. Authenticated by `from_invite_code` naming a contact and a
/// proof made with its pairing secret (same trust model as `claim-by-token`).
#[derive(Clone, Deserialize, Serialize, TS)]
#[ts(export)]
pub struct FetchFileRequest {
    pub file_id: String,
    pub from_invite_code: String,
    #[serde(default)]
    #[ts(skip)]
    pub at_ms: i64,
    #[serde(default)]
    #[ts(skip)]
    pub nonce: String,
    /// `peer_links::request_proof` over this request (KT-2369).
    #[serde(default)]
    #[ts(skip)]
    pub proof: String,
}
crate::debug_without_secrets!(FetchFileRequest { file_id, from_invite_code, at_ms, nonce; masked: proof });

impl FetchFileRequest {
    /// The fetch a peer sends: a proof over this file id, never its secret.
    pub fn signed(file_id: &str, from_invite_code: &str, secret: &str) -> Self {
        let (at_ms, nonce, proof) = crate::core::peer_links::sign_request(
            secret,
            FETCH_FILE_ROUTE,
            from_invite_code,
            file_id,
        );
        Self {
            file_id: file_id.to_owned(),
            from_invite_code: from_invite_code.to_owned(),
            at_ms,
            nonce,
            proof,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FetchFileResponse {
    pub found: bool,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    /// Base64-encoded file bytes (None when not found). Base64 keeps the
    /// transport a simple JSON envelope; the peer decodes + writes to disk.
    pub data_base64: Option<String>,
    /// KT-2369 — the holder's proof over this answer and the file's bytes.
    #[serde(default)]
    #[ts(skip)]
    pub proof: String,
}

impl FetchFileResponse {
    fn not_found() -> Self {
        Self {
            found: false,
            filename: None,
            mime_type: None,
            data_base64: None,
            proof: String::new(),
        }
    }

    /// KT-2369 — the digest its proof covers: its fields and the SHA-256 of
    /// the file's bytes.
    pub fn digest(&self, bytes: Option<&[u8]>) -> String {
        crate::core::peer_links::file_answer_digest(
            self.found,
            self.filename.as_deref(),
            self.mime_type.as_deref(),
            bytes,
        )
    }

    fn signed(mut self, key_hash: &str, request_nonce: &str, bytes: Option<&[u8]>) -> Self {
        self.proof = crate::core::peer_links::response_proof(
            key_hash,
            FETCH_FILE_ROUTE,
            request_nonce,
            &self.digest(bytes),
        );
        self
    }
}

/// `POST /api/disc/fetch-file` — the binary-transfer leg of F8 (P2P file/doc
/// recovery). Returns the bytes of a context file we host so a peer can mirror
/// it locally. Auth-exempt in `lib.rs` (a remote peer has no bearer token),
/// gated here on a known `from_invite_code` and its pairing `secret` — same as
/// `claim-by-token`.
pub async fn fetch_file(
    State(state): State<AppState>,
    Json(req): Json<FetchFileRequest>,
) -> Json<ApiResponse<FetchFileResponse>> {
    let from_code = req.from_invite_code.trim().to_string();
    if from_code.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::PeerContact,
            "from_invite_code required",
        ));
    }
    // An older peer is told to update whether P2P is on or off.
    if req.proof.is_empty() {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Validation,
            crate::api::ws::WS_OUTDATED_REASON,
        ));
    }
    // Peers are identified only by their code and secret: off unless P2P is
    // enabled, answered exactly like an unauthenticated peer.
    if !state.p2p.enabled() {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::ContactPeerRefused,
            crate::db::contacts::PEER_REFUSED,
        ));
    }
    // Authenticate the caller (a known contact proving its pairing secret) —
    // and KEEP its id: being a contact is not enough to read arbitrary files
    // (see below).
    let presented = req.clone();
    let caller = match state
        .db
        .with_conn(move |conn| {
            crate::core::peer_links::authenticate_peer_request(
                conn,
                &crate::core::peer_links::PeerRequest {
                    route: FETCH_FILE_ROUTE,
                    from_invite_code: &from_code,
                    subject: &presented.file_id,
                    nonce: &presented.nonce,
                    at_ms: presented.at_ms,
                    proof: &presented.proof,
                },
            )
        })
        .await
    {
        Ok(crate::db::contacts::InviteAuth::Accepted(c)) => c,
        // Unpaired/refused/wrong secret answers EXACTLY like unknown — no oracle.
        Ok(crate::db::contacts::InviteAuth::NotAccepted { pseudo, status }) => {
            tracing::warn!(
                target: "kronn::invariant",
                caller = %pseudo, status = %status, route = "fetch-file",
                "peer auth refused — contact is not accepted or not paired"
            );
            return Json(ApiResponse::err_coded(
                crate::models::ApiErrorCode::ContactPeerRefused,
                crate::db::contacts::PEER_REFUSED,
            ));
        }
        Ok(crate::db::contacts::InviteAuth::Unknown) => {
            return Json(ApiResponse::err_coded(
                crate::models::ApiErrorCode::ContactPeerRefused,
                crate::db::contacts::PEER_REFUSED,
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerLookup,
                format!("contact lookup error: {e}"),
            ))
        }
    };
    let Some(key) = answer_key(&state, &caller.id).await else {
        return Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::ContactPeerRefused,
            crate::db::contacts::PEER_REFUSED,
        ));
    };
    let not_found = || {
        Json(ApiResponse::ok(
            FetchFileResponse::not_found().signed(&key, &req.nonce, None),
        ))
    };

    let file_id = req.file_id.clone();
    let cf = match state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::get_context_file(conn, &file_id).map_err(|e| anyhow::anyhow!(e))
        })
        .await
    {
        Ok(Some(cf)) => cf,
        Ok(None) => return not_found(),
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerFile,
                format!("file lookup error: {e}"),
            ))
        }
    };

    // Scope check: the file's discussion must be SHARED WITH this contact.
    // Same `found: false` shape as a missing file — no existence oracle.
    let disc_id = cf.discussion_id.clone();
    let shared_with_caller = match state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &disc_id))
        .await
    {
        Ok(Some(d)) => d.shared_with.contains(&caller.id),
        Ok(None) => false,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerFile,
                format!("discussion lookup error: {e}"),
            ))
        }
    };
    if !shared_with_caller {
        tracing::warn!(
            target: "kronn::invariant",
            caller = %caller.pseudo, file_id = %cf.id, disc_id = %cf.discussion_id,
            "fetch-file refused — discussion not shared with the caller"
        );
        return not_found();
    }

    let Some(disk_path) = cf.disk_path.clone() else {
        // Text-only context file (no binary on disk) — nothing to transfer.
        return not_found();
    };
    let caller_id = caller.id.clone();
    // Revoking the caller, removing it from the discussion or turning P2P
    // off cancels the read.
    let read = tokio::select! {
        read = tokio::fs::read(&disk_path) => read,
        _ = until_fetch_unentitled(&state, &caller_id, &cf.discussion_id) => return not_found(),
    };
    let bytes = match read {
        Ok(b) => b,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::PeerFile,
                format!("read error: {e}"),
            ))
        }
    };
    // Encoded first; the last check and the hand-off then happen together.
    let response = FetchFileResponse {
        found: true,
        filename: Some(cf.filename),
        mime_type: Some(cf.mime_type),
        data_base64: Some(base64::engine::general_purpose::STANDARD.encode(&bytes)),
        proof: String::new(),
    }
    .signed(&key, &req.nonce, Some(&bytes));
    match fetch_release(&state, &caller_id, &cf.discussion_id, response).await {
        Some(response) => Json(ApiResponse::ok(response)),
        None => not_found(),
    }
}

/// Still an accepted contact listed in the discussion's `shared_with`. The
/// caller was authenticated by its pairing secret when the request came in; from
/// then on it is its contact id that is re-checked.
fn caller_entitled(
    conn: &rusqlite::Connection,
    caller_id: &str,
    disc_id: &str,
) -> anyhow::Result<bool> {
    if !crate::db::contacts::contact_id_is_accepted(conn, caller_id)? {
        return Ok(false);
    }
    let members: Option<String> = conn
        .query_row(
            "SELECT shared_with_json FROM discussions WHERE id = ?1",
            [disc_id],
            |row| row.get(0),
        )
        .ok();
    let members: Vec<String> = members
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    Ok(members.iter().any(|member| member == caller_id))
}

/// The caller may still receive files of `disc_id`: P2P on, still an
/// accepted contact, and still listed in the discussion's `shared_with`.
async fn fetch_entitled(state: &AppState, caller_id: &str, disc_id: &str) -> bool {
    if !state.p2p.enabled() {
        return false;
    }
    let (caller, did, gate) = (caller_id.to_owned(), disc_id.to_owned(), state.p2p.clone());
    let entitled = state
        .db
        .with_conn(move |conn| {
            if !*gate.read() {
                return Ok(false);
            }
            caller_entitled(conn, &caller, &did)
        })
        .await
        .unwrap_or(false);
    // The DB may have been busy while P2P was turned off.
    entitled && state.p2p.enabled()
}

/// Hand `response` over only if the caller is entitled, checked under the
/// gate and the DB lock together: neither P2P going off nor a revocation can
/// land between this check and the release.
async fn fetch_release(
    state: &AppState,
    caller_id: &str,
    disc_id: &str,
    response: FetchFileResponse,
) -> Option<FetchFileResponse> {
    let (caller, did, gate) = (caller_id.to_owned(), disc_id.to_owned(), state.p2p.clone());
    state
        .db
        .with_conn(move |conn| {
            let on = gate.read();
            Ok((*on && caller_entitled(conn, &caller, &did)?).then_some(response))
        })
        .await
        .ok()
        .flatten()
}

/// Resolves once the caller loses its entitlement (checked every 250 ms).
async fn until_fetch_unentitled(state: &AppState, caller_id: &str, disc_id: &str) {
    while fetch_entitled(state, caller_id, disc_id).await {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    /// The pairing secret the contacts made by these tests were paired with.
    const PEER_SECRET: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";
    use crate::core::config::default_config;
    use crate::db::Database;
    use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    /// In-memory state suitable for the route-layer tests. We don't
    /// spin up axum here — `invite_peer` is a free function over
    /// `State<AppState>` + `Path<String>`, so we exercise the logic
    /// directly. This keeps the test fast and avoids the integration
    /// dance (no tokio runtime needed past the `async fn` itself).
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

    /// Turn `disc_id` into a delegated worker's execution room held by `worker_pk`.
    fn make_execution_room(
        conn: &rusqlite::Connection,
        disc_id: &str,
        worker_pk: i64,
    ) -> anyhow::Result<()> {
        let parent = format!("{disc_id}-parent");
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, created_at, updated_at)
             VALUES (?1, 'p-test', 'Parent room', 'now', 'now')",
            rusqlite::params![parent],
        )?;
        conn.execute(
            "INSERT INTO orchestration_runs (id, kind, discussion_id, created_at, updated_at)
             VALUES (?1, 'single_task', ?2, 'now', 'now')",
            rusqlite::params![format!("{disc_id}-run"), parent],
        )?;
        conn.execute(
            "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at)
             VALUES (?1, 703, 'Delegated task', 'now', 'now')",
            rusqlite::params![format!("{disc_id}-task")],
        )?;
        conn.execute(
            "INSERT INTO task_executions (id, orchestration_run_id, task_id,
                 parent_discussion_id, sub_discussion_id, status, worker_target_kind,
                 worker_agent_type, worker_cli_session_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'Working', 'cli', 'ClaudeCode', ?6, 'now', 'now')",
            rusqlite::params![
                format!("{disc_id}-exec"),
                format!("{disc_id}-run"),
                format!("{disc_id}-task"),
                parent,
                disc_id,
                worker_pk
            ],
        )?;
        Ok(())
    }

    #[tokio::test]
    async fn a_file_is_released_only_while_the_caller_stays_entitled() {
        let state = make_state_with_disc("d-ent-1").await;
        state.p2p.set(true);
        state
            .db
            .with_conn(|conn| {
                crate::db::contacts::insert_contact(
                    conn,
                    &crate::models::Contact {
                        id: "c-ent".into(),
                        pseudo: "peer".into(),
                        avatar_email: None,
                        kronn_url: "http://peer.local:3140".into(),
                        invite_code: "kr-inv-ent".into(),
                        status: "accepted".into(),
                        created_at: chrono::Utc::now(),
                        updated_at: chrono::Utc::now(),
                    },
                )?;
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-ent-1",
                    "shared-ent",
                    &["c-ent".to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        assert!(fetch_entitled(&state, "c-ent", "d-ent-1").await);

        // A read in flight is cancelled once membership is removed.
        let cancelled = {
            let state = state.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = std::future::pending::<()>() => false,
                    _ = until_fetch_unentitled(&state, "c-ent", "d-ent-1") => true,
                }
            })
        };
        state
            .db
            .with_conn(|conn| {
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-ent-1",
                    "shared-ent",
                    &[],
                )
            })
            .await
            .unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), cancelled)
            .await
            .expect("the transfer is cancelled")
            .unwrap());
        assert!(!fetch_entitled(&state, "c-ent", "d-ent-1").await);

        // P2P off and a deleted contact deny as well.
        state
            .db
            .with_conn(|conn| {
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-ent-1",
                    "shared-ent",
                    &["c-ent".to_string()],
                )
            })
            .await
            .unwrap();
        state.p2p.set(false);
        assert!(!fetch_entitled(&state, "c-ent", "d-ent-1").await);
        state.p2p.set(true);
        state
            .db
            .with_conn(|conn| crate::db::contacts::delete_contact(conn, "c-ent"))
            .await
            .unwrap();
        assert!(!fetch_entitled(&state, "c-ent", "d-ent-1").await);
    }

    #[tokio::test]
    async fn the_final_file_check_queued_behind_a_busy_db_respects_p2p_turned_off() {
        let state = make_state_with_disc("d-busy-1").await;
        state.p2p.set(true);
        state
            .db
            .with_conn(|conn| {
                crate::db::contacts::insert_contact(
                    conn,
                    &crate::models::Contact {
                        id: "c-busy".into(),
                        pseudo: "peer".into(),
                        avatar_email: None,
                        kronn_url: "http://peer.local:3140".into(),
                        invite_code: "kr-inv-busy".into(),
                        status: "accepted".into(),
                        created_at: chrono::Utc::now(),
                        updated_at: chrono::Utc::now(),
                    },
                )?;
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-busy-1",
                    "shared-busy",
                    &["c-busy".to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let db = state.db.clone();
        let busy = tokio::spawn(async move {
            let _ = db
                .with_conn(|_| {
                    std::thread::sleep(Duration::from_millis(600));
                    Ok(())
                })
                .await;
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let check = {
            let state = state.clone();
            tokio::spawn(async move { fetch_entitled(&state, "c-busy", "d-busy-1").await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        state.p2p.set(false);
        busy.await.unwrap();
        assert!(!check.await.unwrap(), "no bytes once P2P is off");
    }

    #[tokio::test]
    async fn the_file_is_handed_off_only_under_the_final_check() {
        let state = make_state_with_disc("d-rel-1").await;
        state.p2p.set(true);
        state
            .db
            .with_conn(|conn| {
                crate::db::contacts::insert_contact(
                    conn,
                    &crate::models::Contact {
                        id: "c-rel".into(),
                        pseudo: "peer".into(),
                        avatar_email: None,
                        kronn_url: "http://peer.local:3140".into(),
                        invite_code: "kr-inv-rel".into(),
                        status: "accepted".into(),
                        created_at: chrono::Utc::now(),
                        updated_at: chrono::Utc::now(),
                    },
                )?;
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-rel-1",
                    "shared-rel",
                    &["c-rel".to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let response = || FetchFileResponse {
            found: true,
            filename: Some("doc.pdf".into()),
            mime_type: Some("application/pdf".into()),
            data_base64: Some("Qk9EWQ".into()),
            proof: String::new(),
        };
        assert!(fetch_release(&state, "c-rel", "d-rel-1", response())
            .await
            .is_some());

        // P2P turned off while the release waits for the DB: nothing leaves.
        let db = state.db.clone();
        let busy = tokio::spawn(async move {
            let _ = db
                .with_conn(|_| {
                    std::thread::sleep(Duration::from_millis(600));
                    Ok(())
                })
                .await;
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let release = {
            let state = state.clone();
            tokio::spawn(async move { fetch_release(&state, "c-rel", "d-rel-1", response()).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        state.p2p.set(false);
        busy.await.unwrap();
        assert!(release.await.unwrap().is_none());

        // A revoked membership: nothing leaves either.
        state.p2p.set(true);
        state
            .db
            .with_conn(|conn| {
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-rel-1",
                    "shared-rel",
                    &[],
                )
            })
            .await
            .unwrap();
        assert!(fetch_release(&state, "c-rel", "d-rel-1", response())
            .await
            .is_none());
    }

    #[tokio::test]
    async fn the_peer_routes_answer_like_an_unknown_code_while_p2p_is_off() {
        let state = make_state_with_disc("d-off-1").await;
        let resp = fetch_file(
            State(state.clone()),
            Json(FetchFileRequest::signed("f-1", "kr-inv-abc", PEER_SECRET)),
        )
        .await;
        assert_eq!(
            resp.0.error.as_deref(),
            Some(crate::db::contacts::PEER_REFUSED)
        );
    }

    #[tokio::test]
    async fn fetch_file_is_scoped_to_discussions_shared_with_the_caller() {
        // Regression (Codex audit 2026-07-12): any accepted contact could
        // read ANY context file by id.
        let state = make_state_with_disc("d-fetch-1").await;
        state.p2p.set(true);
        let tmp = tempfile::TempDir::new().unwrap();
        let blob = tmp.path().join("doc.pdf");
        std::fs::write(&blob, b"BYTES").unwrap();
        let blob_str = blob.to_string_lossy().to_string();
        state
            .db
            .with_conn(move |conn| {
                crate::db::contacts::insert_contact(
                    conn,
                    &crate::models::Contact {
                        id: "c-1".into(),
                        pseudo: "peer".into(),
                        avatar_email: None,
                        kronn_url: "http://peer.local".into(),
                        invite_code: "kr-inv-abc".into(),
                        status: "accepted".into(),
                        created_at: chrono::Utc::now(),
                        updated_at: chrono::Utc::now(),
                    },
                )?;
                crate::db::contacts::set_pairing_secrets(
                    conn,
                    "c-1",
                    &crate::db::contacts::hash_secret(PEER_SECRET),
                    PEER_SECRET,
                )?;
                conn.execute(
                    "INSERT INTO context_files (id, discussion_id, filename, mime_type, original_size, extracted_text, extracted_size, disk_path, message_id)
                     VALUES ('f-1', 'd-fetch-1', 'doc.pdf', 'application/pdf', 5, '', 0, ?1, 'm-1')",
                    [&blob_str],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // Known contact, but the discussion is NOT shared with it → found: false.
        let resp = fetch_file(
            State(state.clone()),
            Json(FetchFileRequest::signed("f-1", "kr-inv-abc", PEER_SECRET)),
        )
        .await;
        let body = resp.0.data.expect("ok envelope (no existence oracle)");
        assert!(!body.found, "unshared discussion must not leak files");
        assert!(body.data_base64.is_none());

        // Share the discussion with that contact → the bytes flow.
        state
            .db
            .with_conn(|conn| {
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    "d-fetch-1",
                    "sh-1",
                    &["c-1".to_string()],
                )
                .map(|_| ())
            })
            .await
            .unwrap();
        let resp = fetch_file(
            State(state.clone()),
            Json(FetchFileRequest::signed("f-1", "kr-inv-abc", PEER_SECRET)),
        )
        .await;
        let body = resp.0.data.unwrap();
        assert!(body.found);
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.data_base64.unwrap())
            .unwrap();
        assert_eq!(bytes, b"BYTES");
    }

    #[tokio::test]
    async fn non_accepted_or_unauthenticated_peers_are_refused_like_unknown_codes() {
        // Passe D (Codex constat n°1) — a pending/refused contact keeps its
        // invite code but must NOT pass the auth-exempt P2P routes, and the
        // refusal must be indistinguishable from an unknown code (no oracle).
        // KT-1650 — neither does an accepted contact that presents no secret, a
        // wrong one, or the public invite code in its place; and one that
        // predates pairing secrets (no secret stored) passes with nothing.
        let state = make_state_with_disc("d-auth-1").await;
        state.p2p.set(true);
        state
            .db
            .with_conn(|conn| {
                for (id, code, status, paired) in [
                    ("c-pend", "kr-inv-pend", "pending", true),
                    ("c-ref", "kr-inv-ref", "refused", true),
                    ("c-acc", "kr-inv-acc", "accepted", true),
                    ("c-old", "kr-inv-old", "accepted", false),
                ] {
                    crate::db::contacts::insert_contact(
                        conn,
                        &crate::models::Contact {
                            id: id.into(),
                            pseudo: format!("peer-{status}"),
                            avatar_email: None,
                            kronn_url: "http://peer.local".into(),
                            invite_code: code.into(),
                            status: status.into(),
                            created_at: chrono::Utc::now(),
                            updated_at: chrono::Utc::now(),
                        },
                    )?;
                    if paired {
                        crate::db::contacts::set_pairing_secrets(
                            conn,
                            id,
                            &crate::db::contacts::hash_secret(PEER_SECRET),
                            PEER_SECRET,
                        )?;
                        crate::db::contacts::update_contact_status(conn, id, status)?;
                    }
                }
                Ok(())
            })
            .await
            .unwrap();

        let wrong = "cd34".repeat(16);
        for (code, secret) in [
            ("kr-inv-pend", PEER_SECRET),
            ("kr-inv-ref", PEER_SECRET),
            ("kr-inv-ghost", PEER_SECRET),
            ("kr-inv-acc", ""),
            ("kr-inv-acc", "kr-inv-acc"),
            ("kr-inv-acc", wrong.as_str()),
            ("kr-inv-old", ""),
            ("kr-inv-old", PEER_SECRET),
        ] {
            // fetch-file: same error string for every refusal.
            let resp = fetch_file(
                State(state.clone()),
                Json(FetchFileRequest::signed("f-any", code, secret)),
            )
            .await;
            assert_eq!(
                resp.0.error.as_deref(),
                Some(crate::db::contacts::PEER_REFUSED),
                "{code} / {secret:?} must be refused with the one refusal message"
            );

            // claim-by-token: same contract.
            let resp = claim_by_token(
                State(state.clone()),
                Json(ClaimByTokenRequest::signed(
                    "kr-join-whatever",
                    code,
                    secret,
                )),
            )
            .await;
            assert_eq!(
                resp.0.error.as_deref(),
                Some(crate::db::contacts::PEER_REFUSED),
                "{code} / {secret:?} must be refused with the one refusal message"
            );
        }
        assert!(crate::db::contacts::PEER_REFUSED.contains("Pairing required"));

        // The same accepted contact with its secret is let through.
        let resp = claim_by_token(
            State(state.clone()),
            Json(ClaimByTokenRequest::signed(
                "kr-join-whatever",
                "kr-inv-acc",
                PEER_SECRET,
            )),
        )
        .await;
        assert!(resp.0.success, "{:?}", resp.0.error);
    }

    #[tokio::test]
    async fn invite_peer_returns_plain_token_for_existing_disc() {
        let state = make_state_with_disc("d-invite-1").await;
        let resp = invite_peer(State(state), Path("d-invite-1".to_string())).await;
        let body = resp.0;
        assert!(body.success, "got error: {:?}", body.error);
        let data = body.data.expect("data present on success");
        assert!(data.token.starts_with("kr-join-"));
        assert_eq!(data.disc_id, "d-invite-1");
        assert_eq!(data.ttl_seconds, db::discussion_sessions::INVITE_TTL_SECS);
        assert!(data.instruction_text.contains(&data.token));
        assert!(data.instruction_text.contains("disc_join"));
        // KT-52 — both forms carry the token; only the enriched one carries the
        // working contract.
        assert!(data.instruction_text_minimal.contains(&data.token));
        assert!(data.instruction_text_minimal.contains("disc_join"));
        assert!(
            !data.instruction_text_minimal.contains("plan_get"),
            "the minimal form must stay a bare call"
        );
    }

    /// KT-52 — the pasted line is read BEFORE `disc_join` answers, so an agent
    /// that only skims it must still know to read the plan, that it may write
    /// to it, and that it has to stay. Asserted here because prose without a
    /// test gets trimmed by the next person who finds it too long.
    #[test]
    fn pasted_handoff_carries_the_working_contract() {
        let handoff = invite_handoff("kr-join-abc");

        assert!(handoff.contains("kr-join-abc"));
        assert!(handoff.contains("disc_join"));
        assert!(
            handoff.contains("plan_get"),
            "must send the agent to the plan"
        );
        assert!(handoff.contains("task_list"));
        for tool in [
            "task_create",
            "task_update",
            "task_update_dod",
            "task_add_blocker",
            "task_remove_blocker",
        ] {
            assert!(handoff.contains(tool), "must state that {tool} is allowed");
        }
        assert!(handoff.contains("kronn-internal"));
        assert!(handoff.contains("doublons"));
        assert!(handoff.contains("kronn-plan-action"));
        for tool in [
            "agent_list",
            "task_exec_prepare",
            "task_exec_launch",
            "task_exec_status",
        ] {
            assert!(handoff.contains(tool), "must state the dogfood path {tool}");
        }
        assert!(
            handoff.contains("Avant votre première action substantielle")
                && handoff.contains("périmètre")
                && handoff.contains("disc_append"),
            "must make the agent announce its intent before acting",
        );
        assert!(handoff.contains("disc_wait_for_peer"), "must say to stay");

        // Short enough to paste into a prompt: the whole point is that it is a
        // handoff, not a copy of the conversation.
        assert!(
            handoff.lines().count() <= 5,
            "handoff grew to {} lines — keep it pasteable",
            handoff.lines().count()
        );
    }

    #[tokio::test]
    async fn invite_peer_rejects_unknown_disc_with_clear_error() {
        let state = make_state_with_disc("d-real").await;
        let resp = invite_peer(State(state), Path("d-ghost".to_string())).await;
        let body = resp.0;
        assert!(!body.success);
        assert_eq!(body.error_code.as_deref(), Some("peer_create"));
        let err = body.error.expect("error message on failure");
        assert!(err.contains("d-ghost"), "got: {err}");
        assert!(err.contains("not found"));
    }

    // ─── peer_join companion endpoint ───────────────────────────

    #[tokio::test]
    async fn peer_join_binds_session_and_returns_disc_meta() {
        let state = make_state_with_disc("d-join-1").await;
        // Mint an invite token via the regular endpoint first — full
        // round-trip from invite to join, no DB shortcuts.
        let invite_resp = invite_peer(State(state.clone()), Path("d-join-1".to_string())).await;
        let token = invite_resp.0.data.unwrap().token;

        let join_resp = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "sess-cdx-1".into(),
                model: None,
                conversation_id: Some("019f8fc7-dd84-7843-abad-162a97ca836b".into()),
            }),
        )
        .await;
        let body = join_resp.0;
        assert!(body.success, "got error: {:?}", body.error);
        let data = body.data.unwrap();
        assert_eq!(data.disc_id, "d-join-1");
        assert!(data.session_pk > 0);
        assert!(data.resume_token.starts_with("kr-resume-"));
        assert_eq!(data.peer_count, 1, "exactly the joining session is active");
        assert_eq!(data.disc_title, "Test disc");
        assert_eq!(data.recent_messages.len(), 0, "empty disc → no previews");
        let sessions = state
            .db
            .with_conn(|conn| db::discussion_sessions::list_sessions(conn, "d-join-1", false))
            .await
            .unwrap();
        assert_eq!(
            sessions[0].conversation_id.as_deref(),
            Some("019f8fc7-dd84-7843-abad-162a97ca836b")
        );
        // Empty disc ⇒ cold at the cap (no anchors). The HOT proof that
        // pacing is really computed lives in the dedicated test below.
        assert_eq!(
            data.pacing.regime,
            crate::api::disc_introspection::PacingRegime::Cold
        );
        assert_eq!(
            data.pacing.next_delay_seconds,
            data.poll_policy.max_delay_seconds
        );
    }

    #[tokio::test]
    async fn peer_join_reports_note_count_without_including_note_bodies() {
        let state = make_state_with_disc("d-join-notes").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute_batch(&format!(
                    "INSERT INTO messages
                         (id, discussion_id, role, channel, content, timestamp, sort_order)
                     VALUES
                         ('join-main', 'd-join-notes', 'User', 'main', 'visible turn', '{now}', 1),
                         ('join-note', 'd-join-notes', 'User', 'note', 'private note body', '{now}', 2);"
                ))?;
                Ok(())
            })
            .await
            .unwrap();
        let token = invite_peer(State(state.clone()), Path("d-join-notes".into()))
            .await
            .0
            .data
            .unwrap()
            .token;

        let data = peer_join(
            State(state),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "sess-notes".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        assert_eq!(data.note_count, 1);
        assert_eq!(data.recent_messages.len(), 1);
        assert_eq!(data.recent_messages[0].preview, "visible turn");
    }

    /// A padded invite or resume credential is the one the gate
    /// checked (it hashes the trimmed value): it joins and resumes locally,
    /// never misses and falls back to asking the contacts.
    #[tokio::test]
    async fn a_padded_invite_or_resume_token_is_the_one_the_gate_checked() {
        let state = make_state_with_disc("d-padded").await;
        let token = invite_peer(State(state.clone()), Path("d-padded".into()))
            .await
            .0
            .data
            .unwrap()
            .token;
        let joined = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token: format!(" {token}\n"),
                agent_type: "Codex".into(),
                session_id: "padded-s".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await
        .0;
        assert!(joined.success, "{:?}", joined.error);
        let joined = joined.data.unwrap();
        assert_eq!(joined.disc_id, "d-padded");
        let resumed = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "padded-s".into(),
                resume_token: format!("\t{}  ", joined.resume_token),
                conversation_id: None,
                next_resume_token: None,
                expected_disc_id: Some("d-padded".into()),
            }),
        )
        .await
        .0;
        assert!(resumed.success, "{:?}", resumed.error);
        let resumed = resumed.data.unwrap();
        assert_eq!(resumed.session_pk, joined.session_pk);
        // A padded successor is stored trimmed: resuming with it works.
        let successor = "kr-resume-33333333333333333333333333333333";
        let rotated = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "padded-s".into(),
                resume_token: resumed.resume_token,
                conversation_id: None,
                next_resume_token: Some(format!(" {successor}\n")),
                expected_disc_id: Some("d-padded".into()),
            }),
        )
        .await
        .0;
        assert!(rotated.success, "{:?}", rotated.error);
        assert_eq!(rotated.data.unwrap().resume_token, successor);
        let again = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "padded-s".into(),
                resume_token: successor.into(),
                conversation_id: None,
                next_resume_token: None,
                expected_disc_id: Some("d-padded".into()),
            }),
        )
        .await
        .0;
        assert!(again.success, "{:?}", again.error);
    }

    #[tokio::test]
    async fn recovery_scopes_running_work_and_local_pull_observations_to_the_proven_seat() {
        let state = make_state_with_disc("home").await;
        let (me, peer) = state.db.with_conn(|conn| {
            let join = |id| db::discussion_sessions::join_disc_session_resumable(conn, "home", "Codex", id);
            let seats = (join("self")?, join("peer")?);
            let (me, peer) = (seats.0.session_pk, seats.1.session_pk);
            conn.execute_batch(
                "INSERT INTO workflows (id,name,trigger_json,steps_json,created_at,updated_at)
                    VALUES ('wf','wf','{}','[]','now','now');
                 INSERT INTO discussions (id, project_id, title, created_at, updated_at)
                    VALUES ('other','p-test','Other','now','now');
                 INSERT INTO orchestration_runs (id, discussion_id, created_at, updated_at)
                    VALUES ('o','home','now','now');
                 INSERT INTO planning_tasks (id, task_number, title, status, created_at, updated_at)
                    VALUES ('a',1,'mine','in_progress','now','now'),
                           ('b',2,'peer','in_progress','now','now'),
                           ('c',3,'ended','done','now','now');
                 INSERT INTO planning_task_links (id,task_id,label,url)
                    VALUES ('a','a','PR','https://github.com/org/repo/pull/42?x=private'),
                           ('b','b','peer','https://github.com/org/repo/pull/43'),
                           ('c','a','closed','https://github.com/org/repo/pull/44'),
                           ('d','a','other','https://gitlab.example/org/repo/-/merge_requests/42'),
                           ('e','a','issue','https://github.com/org/repo/issues/42'),
                           ('f','a','unsafe','https://private@github.com/org/repo/pull/42');
                 INSERT INTO pull_request_ci (discussion_id,repository,number,head_sha,state,closed,changed_at,checked_at)
                    VALUES ('home','org/repo',42,'sha','green',0,'before','now'),
                           ('other','org/repo',42,'sha','red',0,'before','later'),
                           ('home','org/repo',43,'sha','red',0,'before','later'),
                           ('home','org/repo',44,'sha','red',1,'before','later');"
            )?;
            conn.execute("INSERT INTO task_executions
                (id,orchestration_run_id,task_id,parent_discussion_id,status,principal_cli_session_id,created_at,updated_at)
                VALUES ('mine','o','a','home','Working',?1,'now','now'),
                       ('theirs','o','b','home','Working',?2,'now','now'),
                       ('done','o','c','home','Done',?1,'now','now')", rusqlite::params![me,peer])?;
            conn.execute("INSERT INTO workflow_runs (id,workflow_id,status,started_at,launch_cli_session_id)
                VALUES ('waiting','wf','WaitingApproval','now',?1), ('peer','wf','Running','now',?2),
                       ('finished','wf','Success','now',?1), ('old','wf','Running','now',NULL)",
                rusqlite::params![me,peer])?;
            conn.execute("INSERT INTO media_jobs
                (id,modality,status,connection_id,model,prompt,scheduled_at,deadline_at,created_at,updated_at,launch_cli_session_id)
                VALUES ('media','image','pending','c','m','private','now','later','now','now',?1),
                       ('other','image','running','c','m','private','now','later','now','now',?2)",
                rusqlite::params![me,peer])?;
            conn.execute_batch("INSERT INTO agent_resume_jobs
                (id,discussion_id,target_agent_json,task_execution_id,kind,dedupe_key,reason,scheduled_at,created_at,updated_at)
                VALUES ('wake','home','{}','mine','Wake','k','private','now','now','now'),
                       ('peer-wake','home','{}','theirs','Wake','l','private','now','now','now');")?;
            Ok(seats)
        }).await.expect("seed active and unrelated work");
        let read = |resume_token| {
            cli_tools(
                State(state.clone()),
                Path("home".into()),
                Json(CliToolsRequest {
                    resume_token,
                    stale_tools: None,
                }),
            )
        };
        let get = |response: Json<ApiResponse<CliToolsResponse>>| {
            serde_json::to_value(response.0.data.expect("seat")).unwrap()
        };
        let own = get(read(me.resume_token.clone()).await);
        assert_eq!(
            own["active_executions"],
            serde_json::json!([
                {"execution_id":"mine","task":"KT-1","role":"lead","status":"Working"}
            ])
        );
        assert_eq!(own["active_jobs"].as_array().unwrap().len(), 3);
        for id in ["media", "waiting", "wake"] {
            assert!(own["active_jobs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|j| j["id"] == id));
        }
        assert!(!own.to_string().contains("private"));
        assert_eq!(own["pull_requests"].as_array().unwrap().len(), 2);
        assert_eq!(
            own["pull_requests"][0],
            serde_json::json!({
                "task":"KT-1","url":"https://github.com/org/repo/pull/42","state":"open",
                "ci_state":"green","changed_at":"before","checked_at":"now"
            })
        );
        assert_eq!(own["pull_requests"][1]["state"], "unknown");
        assert!(own["pull_requests"][1]["checked_at"].is_null());
        let other = get(read(peer.resume_token).await);
        assert_eq!(other["pull_requests"].as_array().unwrap().len(), 1);
        assert_eq!(other["active_executions"][0]["execution_id"], "theirs");

        state.db.with_conn(move |conn| {
            conn.execute("UPDATE task_executions SET principal_cli_session_id = ?1 WHERE id = 'mine'",[peer.session_pk])?;
            for i in 0..10 {
                conn.execute("INSERT INTO workflow_runs (id,workflow_id,status,started_at,launch_cli_session_id)
                    VALUES (?1,'wf','Running','later',?2)",rusqlite::params![format!("r{i}"),me.session_pk])?;
            }
            Ok(())
        }).await.unwrap();
        let capped = get(read(me.resume_token).await);
        assert_eq!(capped["active_jobs"].as_array().unwrap().len(), 8);
        assert_eq!(capped["more_work"], serde_json::json!(["active_jobs"]));
        assert_eq!(capped["active_executions"], serde_json::json!([]));
        assert_eq!(capped["pull_requests"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn cli_tools_follow_one_proven_seat_through_refresh_and_restart() {
        let state = make_state_with_disc("tools").await;
        let (first, second) = state.db.with_conn(|conn| {
            let join = |id| db::discussion_sessions::join_disc_session_resumable(conn, "tools", "Codex", id);
            let seats = (join("first")?, join("second")?);
            // Two active peers, neither hidden as a silent old session.
            conn.execute("UPDATE discussion_sessions SET last_seen = joined_at WHERE disc_id = 'tools'", [])?;
            for (n, pk, status) in [(1, seats.0.session_pk, "in_progress"), (2, seats.1.session_pk, "in_progress"), (3, seats.1.session_pk, "completed")] {
                conn.execute("INSERT INTO planning_tasks (id, task_number, title, status, created_at, updated_at)
                              VALUES (?1, ?1, 'Current work', ?2, datetime('now'), datetime('now'))",
                             rusqlite::params![n, status])?;
                conn.execute("INSERT INTO planning_task_assignees (task_id, target_kind, agent_type, cli_session_id, created_at)
                              VALUES (?1, 'cli', 'Codex', ?2, datetime('now'))", rusqlite::params![n,pk])?;
            }
            Ok(seats)
        }).await.expect("two sessions");
        let call = |room: &str, token: &str, stale_tools| {
            cli_tools(
                State(state.clone()),
                Path(room.to_owned()),
                Json(CliToolsRequest {
                    resume_token: token.to_owned(),
                    stale_tools,
                }),
            )
        };
        let report = || Some(vec!["agent_handover".to_owned()]);
        let seats = || list_participants(State(state.clone()), Path("tools".to_owned()));
        let token = &second.resume_token;
        assert!(!call("other", token, report()).await.0.success);
        assert!(!call("tools", "second", report()).await.0.success);
        assert!(
            !call("tools", token, Some(vec!["bad name".into()]))
                .await
                .0
                .success
        );
        assert!(seats()
            .await
            .0
            .data
            .unwrap()
            .iter()
            .all(|s| s.stale_tools.is_none()));
        let marked = call("tools", token, report()).await.0.data.unwrap();
        assert!(marked.active_tasks.is_none());
        let rows = seats().await.0.data.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .find(|r| r.id == first.session_pk)
            .unwrap()
            .stale_tools
            .is_none());
        assert_eq!(
            rows.iter()
                .find(|r| r.id == second.session_pk)
                .unwrap()
                .stale_tools,
            report()
        );
        assert!(call("tools", token, Some(vec![])).await.0.success);
        assert!(seats()
            .await
            .0
            .data
            .unwrap()
            .iter()
            .all(|s| s.stale_tools.is_none()));

        assert!(call("tools", token, report()).await.0.success);
        let resumed = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "after".into(),
                resume_token: token.clone(),
                conversation_id: None,
                next_resume_token: Some(format!("kr-resume-{}", Uuid::new_v4().simple())),
                expected_disc_id: Some("tools".into()),
            }),
        )
        .await
        .0
        .data
        .expect("resume");
        assert!(!call("tools", token, report()).await.0.success);
        let place = call("tools", &resumed.resume_token, None)
            .await
            .0
            .data
            .unwrap();
        assert_eq!(place.session_pk, second.session_pk);
        assert_eq!(place.self_alias, marked.self_alias);
        assert_eq!(place.self_alias.as_deref(), Some("@codex-cli-2"));
        let tasks = place.active_tasks.unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].reference, "KT-2");
        let rows = seats().await.0.data.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|s| s.stale_tools.is_none()));
    }

    #[tokio::test]
    async fn peer_resume_rotates_credential_and_keeps_one_participant_row() {
        let state = make_state_with_disc("d-resume-1").await;
        let token = invite_peer(State(state.clone()), Path("d-resume-1".to_string()))
            .await
            .0
            .data
            .unwrap()
            .token;
        let joined = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "child-before-reload".into(),
                model: None,
                conversation_id: Some("019f8fc7-dd84-7843-abad-162a97ca836b".into()),
            }),
        )
        .await
        .0
        .data
        .unwrap();

        let successor = "kr-resume-11111111111111111111111111111111".to_string();
        let resumed = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "child-after-reload".into(),
                resume_token: joined.resume_token.clone(),
                conversation_id: Some("019f8fc7-dd84-7843-abad-162a97ca836b".into()),
                next_resume_token: Some(successor.clone()),
                expected_disc_id: Some("d-resume-1".into()),
            }),
        )
        .await
        .0
        .data
        .expect("resume succeeds");
        assert_eq!(resumed.disc_id, "d-resume-1");
        assert_eq!(resumed.session_pk, joined.session_pk);
        assert_eq!(resumed.resume_token, successor);

        let exact_replay = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "child-after-response-loss".into(),
                resume_token: joined.resume_token.clone(),
                conversation_id: Some("019f8fc7-dd84-7843-abad-162a97ca836b".into()),
                next_resume_token: Some(successor),
                expected_disc_id: Some("d-resume-1".into()),
            }),
        )
        .await
        .0
        .data
        .expect("the exact prepared successor is an idempotent replay");
        assert_eq!(exact_replay.session_pk, joined.session_pk);

        let replay = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "replay".into(),
                resume_token: joined.resume_token,
                conversation_id: None,
                next_resume_token: Some("kr-resume-22222222222222222222222222222222".into()),
                expected_disc_id: Some("d-resume-1".into()),
            }),
        )
        .await
        .0;
        assert!(!replay.success);
        assert!(replay.error.unwrap().contains("invalid, replayed"));

        let rows = state
            .db
            .with_conn(|conn| db::discussion_sessions::list_sessions(conn, "d-resume-1", false))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].session_id.as_deref(),
            Some("child-after-response-loss")
        );
        assert_eq!(
            rows[0].conversation_id.as_deref(),
            Some("019f8fc7-dd84-7843-abad-162a97ca836b"),
            "resume refreshes native CLI metadata without replacing the bridge id"
        );
    }

    #[tokio::test]
    async fn peer_resume_rejects_malformed_successor_without_consuming_current() {
        let state = make_state_with_disc("d-resume-invalid-next").await;
        let token = invite_peer(
            State(state.clone()),
            Path("d-resume-invalid-next".to_string()),
        )
        .await
        .0
        .data
        .unwrap()
        .token;
        let joined = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "before".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        let invalid = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "invalid".into(),
                resume_token: joined.resume_token.clone(),
                conversation_id: None,
                next_resume_token: Some("kr-resume-not-hex".into()),
                expected_disc_id: Some("d-resume-invalid-next".into()),
            }),
        )
        .await
        .0;
        assert!(!invalid.success);
        assert!(invalid.error.unwrap().contains("32 hex"));

        let valid = peer_resume(
            State(state),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "valid".into(),
                resume_token: joined.resume_token,
                conversation_id: None,
                next_resume_token: Some("kr-resume-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                expected_disc_id: Some("d-resume-invalid-next".into()),
            }),
        )
        .await
        .0;
        assert!(
            valid.success,
            "validation failure must not consume current token"
        );
    }

    #[tokio::test]
    async fn peer_resume_rejects_a_different_expected_room_without_consuming_the_token() {
        let state = make_state_with_disc("d-resume-expected").await;
        let token = invite_peer(State(state.clone()), Path("d-resume-expected".to_string()))
            .await
            .0
            .data
            .unwrap()
            .token;
        let joined = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "before".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        let rejected = peer_resume(
            State(state.clone()),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "wrong-room".into(),
                resume_token: joined.resume_token.clone(),
                conversation_id: None,
                next_resume_token: Some("kr-resume-11111111111111111111111111111111".into()),
                expected_disc_id: Some("d-somewhere-else".into()),
            }),
        )
        .await
        .0;
        assert!(!rejected.success);
        assert!(rejected.error.unwrap().contains("another discussion"));

        let valid = peer_resume(
            State(state),
            Json(PeerResumeRequest {
                agent_type: "Codex".into(),
                session_id: "right-room".into(),
                resume_token: joined.resume_token,
                conversation_id: None,
                next_resume_token: Some("kr-resume-22222222222222222222222222222222".into()),
                expected_disc_id: Some("d-resume-expected".into()),
            }),
        )
        .await
        .0;
        assert!(
            valid.success,
            "the rejected request must leave the token usable"
        );
    }

    #[tokio::test]
    async fn peer_join_returns_the_server_computed_pacing() {
        // Copilot review (PR 118): join was the one response missing
        // `pacing`. A fresh User message puts the disc in the HOT regime —
        // on an empty disc the real computation and the cold-cap Default
        // placeholder coincide, so hot is the only observable proof the
        // handler actually ran `pacing_for_disc`.
        let state = make_state_with_disc("d-join-pace").await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES ('m-u1', 'd-join-pace', 'User', 'ping', NULL, ?1, 1)",
                    rusqlite::params![chrono::Utc::now().to_rfc3339()],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let invite_resp = invite_peer(State(state.clone()), Path("d-join-pace".to_string())).await;
        let token = invite_resp.0.data.unwrap().token;
        let join_resp = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "sess-pace".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await;
        let data = join_resp.0.data.expect("join must succeed");
        assert_eq!(
            data.pacing.regime,
            crate::api::disc_introspection::PacingRegime::Hot
        );
        assert_eq!(
            data.pacing.next_delay_seconds,
            data.poll_policy.hot_poll_seconds
        );
        assert!(
            data.pacing.attention_until.is_some(),
            "hot carries the lease end"
        );
    }

    #[tokio::test]
    async fn disc_meta_pacing_uses_the_reception_clock_like_wait_and_join() {
        // Codex round 4: meta must share the SAME anchors as wait/join. A
        // federated User message authored 3h ago but received NOW must put
        // meta in the hot regime — an anchor on the authored timestamp
        // would answer cold and the endpoints would contradict each other.
        let state = make_state_with_disc("d-meta-pace").await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, timestamp, sort_order, received_at)
                     VALUES ('m-fed', 'd-meta-pace', 'User', 'ping', ?1, 1, ?2)",
                    rusqlite::params![
                        (chrono::Utc::now() - chrono::Duration::hours(3)).to_rfc3339(),
                        chrono::Utc::now().to_rfc3339(),
                    ],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = crate::api::disc_introspection::disc_meta(
            State(state.clone()),
            Path("d-meta-pace".to_string()),
            Query(Default::default()),
        )
        .await;
        let meta = resp.0.data.expect("meta must succeed").meta;
        let pacing = meta.pacing.expect("meta carries pacing");
        assert_eq!(
            pacing.regime,
            crate::api::disc_introspection::PacingRegime::Hot,
            "reception clock renews the lease"
        );
        assert!(pacing.attention_until.is_some());
    }

    #[tokio::test]
    async fn peer_join_rejects_invalid_token() {
        let state = make_state_with_disc("d-join-2").await;
        let resp = peer_join(
            State(state),
            Json(PeerJoinRequest {
                token: "kr-join-bogus".into(),
                agent_type: "Codex".into(),
                session_id: "sess".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await;
        let body = resp.0;
        assert!(!body.success);
        assert!(body.error.unwrap().contains("not found"));
    }

    #[tokio::test]
    async fn peer_join_rejects_blank_inputs() {
        let state = make_state_with_disc("d-join-3").await;
        for bad in [
            PeerJoinRequest {
                token: "".into(),
                agent_type: "Codex".into(),
                session_id: "s".into(),
                model: None,
                conversation_id: None,
            },
            PeerJoinRequest {
                token: "kr-join-x".into(),
                agent_type: "".into(),
                session_id: "s".into(),
                model: None,
                conversation_id: None,
            },
            PeerJoinRequest {
                token: "kr-join-x".into(),
                agent_type: "Codex".into(),
                session_id: "".into(),
                model: None,
                conversation_id: None,
            },
        ] {
            let resp = peer_join(State(state.clone()), Json(bad)).await;
            assert!(!resp.0.success);
        }
    }

    #[tokio::test]
    async fn peer_join_records_declared_model_and_rejects_overlong() {
        // KT-37 — a JOIN may self-declare its model (recorded verbatim as
        // declared-at-join, trimmed); an over-long declaration is refused, never
        // silently truncated.
        let state = make_state_with_disc("d-join-model").await;
        let invite = invite_peer(State(state.clone()), Path("d-join-model".to_string())).await;
        let token = invite.0.data.unwrap().token;

        let ok = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token: token.clone(),
                agent_type: "Codex".into(),
                session_id: "sess-model".into(),
                model: Some("  gpt-5-codex  ".into()),
                conversation_id: None,
            }),
        )
        .await;
        assert!(
            ok.0.success,
            "join with a declared model must succeed: {:?}",
            ok.0.error
        );
        let sessions = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::list_sessions(conn, "d-join-model", false)
            })
            .await
            .unwrap();
        assert_eq!(
            sessions
                .iter()
                .find(|s| s.session_id.as_deref() == Some("sess-model"))
                .unwrap()
                .model
                .as_deref(),
            Some("gpt-5-codex"),
            "declared model is trimmed + recorded verbatim (no truncation)"
        );

        // Over-long → clean refusal, never a mangled name.
        let rejected = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token: token.clone(),
                agent_type: "Codex".into(),
                session_id: "sess-long".into(),
                model: Some("m".repeat(201)),
                conversation_id: None,
            }),
        )
        .await;
        assert!(!rejected.0.success);
        assert_eq!(rejected.0.error_code.as_deref(), Some("peer_model"));
        assert_eq!(rejected.0.error_params["max"], "200");
        assert!(rejected.0.error.unwrap().contains("too long"));
    }

    #[tokio::test]
    async fn peer_join_rejects_non_uuid_conversation_id_without_creating_a_session() {
        let state = make_state_with_disc("d-join-native-invalid").await;
        let invite = invite_peer(
            State(state.clone()),
            Path("d-join-native-invalid".to_string()),
        )
        .await;
        let token = invite.0.data.unwrap().token;

        let rejected = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "sess-native-invalid".into(),
                model: None,
                conversation_id: Some("$(unsafe)".into()),
            }),
        )
        .await;
        assert!(!rejected.0.success);
        assert_eq!(rejected.0.error_code.as_deref(), Some("peer_conversation"));
        assert!(rejected.0.error.unwrap().contains("canonical UUID"));
        let sessions = state
            .db
            .with_conn(|conn| {
                db::discussion_sessions::list_sessions(conn, "d-join-native-invalid", false)
            })
            .await
            .unwrap();
        assert!(sessions.is_empty());
    }

    #[tokio::test]
    async fn peer_join_multi_use_within_ttl() {
        // 0.8.6 fix 2026-05-21 — token is multi-use within TTL. The
        // route contract must let N peers join with the same token,
        // up to expiry. UX win : user clicks [+ Inviter] once for
        // the whole multi-agent room (3 agents = 1 invite instead
        // of 3).
        let state = make_state_with_disc("d-join-4").await;
        let invite = invite_peer(State(state.clone()), Path("d-join-4".to_string())).await;
        let token = invite.0.data.unwrap().token;

        for (agent, sess) in [
            ("ClaudeCode", "sess-A"),
            ("Codex", "sess-B"),
            ("GeminiCli", "sess-C"),
        ] {
            let r = peer_join(
                State(state.clone()),
                Json(PeerJoinRequest {
                    token: token.clone(),
                    agent_type: agent.into(),
                    session_id: sess.into(),
                    model: None,
                    conversation_id: None,
                }),
            )
            .await;
            assert!(r.0.success, "{} could not join: {:?}", agent, r.0.error);
        }
    }

    // ─── E2E 2-peer collab (0.8.6 phase 4) ─────────────────────
    //
    // The whole point of phase 1-3 was : two CLI agents sit in the
    // same Kronn disc and dialogue without a human messenger. This
    // test exercises the full chain end-to-end at the handler layer :
    //
    //   1. user creates a disc (project + discussion rows seeded)
    //   2. user mints invite #1, agent A joins (peer row #1)
    //   3. agent A "writes" a message (direct INSERT into `messages`
    //      — simulates what `disc_append` would do without coupling
    //      this test to the cross-agent-memory endpoint)
    //   4. user mints invite #2, agent B joins (peer row #2)
    //   5. agent B calls `wait_for_peer` excluding its own
    //      agent_type → receives A's message immediately
    //   6. agent B writes its own message
    //   7. agent A calls `wait_for_peer` excluding ITS own type →
    //      receives B's message
    //   8. agent A leaves → header drops to 1 participant
    //   9. agent B leaves → header empty
    //
    // Passes only when every layer (invite tokens, sessions table,
    // wait long-poll, leave handler, participants list) is correctly
    // wired. Catches regressions where a single layer drifts.

    async fn insert_message(
        state: &AppState,
        disc_id: &str,
        msg_id: &str,
        sort_order: i64,
        author_agent: &str,
        content: &str,
    ) {
        let disc_id = disc_id.to_string();
        let msg_id = msg_id.to_string();
        let author = author_agent.to_string();
        let content = content.to_string();
        state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES (?1, ?2, 'Agent', ?3, ?4, ?5, ?6)",
                    rusqlite::params![&msg_id, &disc_id, &content, &author, now, sort_order],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn e2e_two_peer_collab_full_dialogue_via_handlers() {
        let state = make_state_with_disc("d-e2e").await;

        // ── Step 2: agent A (ClaudeCode) joins via invite #1 ──
        let inv1 = invite_peer(State(state.clone()), Path("d-e2e".to_string())).await;
        let token_a = inv1.0.data.unwrap().token;
        let join_a = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token: token_a,
                agent_type: "ClaudeCode".into(),
                session_id: "sess-A".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await;
        assert!(
            join_a.0.success,
            "agent A join failed: {:?}",
            join_a.0.error
        );
        let join_a_data = join_a.0.data.unwrap();
        assert_eq!(join_a_data.peer_count, 1);

        // Header shows 1 active participant : agent A.
        let parts1 = list_participants(State(state.clone()), Path("d-e2e".to_string())).await;
        let p1 = parts1.0.data.unwrap();
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].agent_type, "ClaudeCode");

        // ── Step 3: agent A writes a message ──
        insert_message(
            &state,
            "d-e2e",
            "msg-1",
            1,
            "ClaudeCode",
            "hello, anyone here ?",
        )
        .await;

        // ── Step 4: agent B (Codex) joins via invite #2 ──
        let inv2 = invite_peer(State(state.clone()), Path("d-e2e".to_string())).await;
        let token_b = inv2.0.data.unwrap().token;
        let join_b = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token: token_b,
                agent_type: "Codex".into(),
                session_id: "sess-B".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await;
        assert!(
            join_b.0.success,
            "agent B join failed: {:?}",
            join_b.0.error
        );
        let join_b_data = join_b.0.data.unwrap();
        assert_eq!(join_b_data.peer_count, 2, "both A and B now active");
        // join() returns recent_messages — agent B sees agent A's hello.
        assert_eq!(join_b_data.recent_messages.len(), 1);
        assert!(join_b_data.recent_messages[0].preview.contains("hello"));

        // Header now shows 2 active participants.
        let parts2 = list_participants(State(state.clone()), Path("d-e2e".to_string())).await;
        let p2 = parts2.0.data.unwrap();
        assert_eq!(p2.len(), 2);
        let types: Vec<&str> = p2.iter().map(|s| s.agent_type.as_str()).collect();
        assert!(types.contains(&"ClaudeCode"));
        assert!(types.contains(&"Codex"));

        // ── Step 5: agent B's wait_for_peer receives agent A's msg ──
        // since=0 + exclude=Codex → message from ClaudeCode wakes it.
        let wait_b = wait_for_peer(
            State(state.clone()),
            Path("d-e2e".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(3),
                exclude_agent_type: Some("Codex".into()),
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let wait_b_data = wait_b.0.data.unwrap();
        assert!(!wait_b_data.timed_out);
        assert_eq!(wait_b_data.messages.len(), 1);
        assert_eq!(wait_b_data.messages[0].content, "hello, anyone here ?");
        assert_eq!(wait_b_data.latest_sort_order, 1);

        // ── Step 6: agent B replies ──
        insert_message(&state, "d-e2e", "msg-2", 2, "Codex", "yes, codex here").await;

        // ── Step 7: agent A receives agent B's reply ──
        let wait_a = wait_for_peer(
            State(state.clone()),
            Path("d-e2e".to_string()),
            Query(WaitForPeerQuery {
                // Pretend agent A had already advanced past its own
                // message (sort_order=1). Otherwise it would also
                // receive its own back — agents always pass `since`
                // = last_observed.
                since_sort_order: Some(1),
                timeout_secs: Some(3),
                exclude_agent_type: Some("ClaudeCode".into()),
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let wait_a_data = wait_a.0.data.unwrap();
        assert!(!wait_a_data.timed_out);
        assert_eq!(wait_a_data.messages.len(), 1);
        assert_eq!(wait_a_data.messages[0].content, "yes, codex here");

        // ── Step 8: agent A leaves ──
        let leave_a = peer_leave(
            State(state.clone()),
            None,
            Json(PeerLeaveRequest {
                agent_type: "ClaudeCode".into(),
                session_id: "sess-A".into(),
            }),
        )
        .await;
        assert!(leave_a.0.data.unwrap().left);
        let parts3 = list_participants(State(state.clone()), Path("d-e2e".to_string())).await;
        let p3 = parts3.0.data.unwrap();
        assert_eq!(p3.len(), 1);
        assert_eq!(p3[0].agent_type, "Codex");

        // ── Step 9: agent B leaves → header empty ──
        let leave_b = peer_leave(
            State(state.clone()),
            None,
            Json(PeerLeaveRequest {
                agent_type: "Codex".into(),
                session_id: "sess-B".into(),
            }),
        )
        .await;
        assert!(leave_b.0.data.unwrap().left);
        let parts4 = list_participants(State(state.clone()), Path("d-e2e".to_string())).await;
        assert_eq!(parts4.0.data.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn e2e_each_invite_yields_a_separate_token_so_n_peers_can_join() {
        // Regression guard : a single invite token is single-use, so
        // inviting N peers requires N distinct tokens. We mint 3 in a
        // row and successfully join 3 different agent_types. Locks the
        // contract that the UI is expected to "click invite once per
        // new peer".
        let state = make_state_with_disc("d-e2e-multi").await;
        let mut joined = 0;
        for (agent, sess) in [("ClaudeCode", "s1"), ("Codex", "s2"), ("GeminiCli", "s3")] {
            let inv = invite_peer(State(state.clone()), Path("d-e2e-multi".to_string())).await;
            let token = inv.0.data.unwrap().token;
            let join = peer_join(
                State(state.clone()),
                Json(PeerJoinRequest {
                    token,
                    agent_type: agent.into(),
                    session_id: sess.into(),
                    model: None,
                    conversation_id: None,
                }),
            )
            .await;
            assert!(
                join.0.success,
                "agent {} could not join: {:?}",
                agent, join.0.error
            );
            joined += 1;
        }
        assert_eq!(joined, 3);
        let parts = list_participants(State(state), Path("d-e2e-multi".to_string())).await;
        assert_eq!(parts.0.data.unwrap().len(), 3);
    }

    // ─── peer_leave (0.8.6 phase 3) ────────────────────────────

    #[tokio::test]
    async fn peer_leave_marks_active_session_left_and_is_idempotent() {
        let state = make_state_with_disc("d-leave-1").await;
        let invite = invite_peer(State(state.clone()), Path("d-leave-1".to_string())).await;
        let token = invite.0.data.unwrap().token;
        let _ = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "sess-Z".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await;

        // First leave : found + marked.
        let r1 = peer_leave(
            State(state.clone()),
            None,
            Json(PeerLeaveRequest {
                agent_type: "Codex".into(),
                session_id: "sess-Z".into(),
            }),
        )
        .await;
        assert!(r1.0.success);
        assert!(r1.0.data.unwrap().left);

        // Second leave : already gone, returns left=false but no error.
        let r2 = peer_leave(
            State(state.clone()),
            None,
            Json(PeerLeaveRequest {
                agent_type: "Codex".into(),
                session_id: "sess-Z".into(),
            }),
        )
        .await;
        assert!(r2.0.success);
        assert!(!r2.0.data.unwrap().left);

        // Header view no longer lists this peer.
        let parts = list_participants(State(state), Path("d-leave-1".to_string())).await;
        assert_eq!(parts.0.data.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn peer_leave_rejects_blank_inputs() {
        let state = make_state_with_disc("d-leave-2").await;
        let resp = peer_leave(
            State(state),
            None,
            Json(PeerLeaveRequest {
                agent_type: "".into(),
                session_id: "s".into(),
            }),
        )
        .await;
        assert!(!resp.0.success);
    }

    #[tokio::test]
    async fn peer_leave_returns_false_for_unknown_session_without_error() {
        // Calling leave on a session that never joined must not throw
        // — the agent might call disc_leave defensively at the end of
        // a session even if disc_join failed.
        let state = make_state_with_disc("d-leave-3").await;
        let resp = peer_leave(
            State(state),
            None,
            Json(PeerLeaveRequest {
                agent_type: "Codex".into(),
                session_id: "ghost".into(),
            }),
        )
        .await;
        assert!(resp.0.success);
        assert!(!resp.0.data.unwrap().left);
    }

    // ─── wait_for_peer (0.8.6 phase 3) ──────────────────────────

    #[tokio::test]
    async fn wait_for_peer_returns_immediately_when_new_message_exists() {
        // When a message newer than `since` is already in the DB, the
        // endpoint returns on the first poll without waiting.
        let state = make_state_with_disc("d-wait-1").await;
        // Seed a message at sort_order=5.
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES ('msg-1', 'd-wait-1', 'Agent', 'hello peer', 'Codex', ?1, 5)",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state),
            Path("d-wait-1".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(5),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let body = resp.0;
        assert!(body.success);
        let data = body.data.unwrap();
        assert!(!data.timed_out);
        assert_eq!(data.messages.len(), 1);
        assert_eq!(data.messages[0].content, "hello peer");
        assert_eq!(data.latest_sort_order, 5);
    }

    #[tokio::test]
    async fn wait_hides_notes_but_advances_the_durable_cursor() {
        let state = make_state_with_disc("d-wait-note").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, channel, content, timestamp, sort_order)
                     VALUES ('note-hidden', 'd-wait-note', 'User', 'note', 'do not deliver', ?1, 5)",
                    rusqlite::params![&now],
                )?;
                conn.execute(
                    "INSERT INTO message_revision_events (
                         id, discussion_id, target_message_id,
                         previous_content_hash, expected_revision, revision,
                         content, idempotency_key, sort_order, created_at
                     ) VALUES (
                         'note-revision-hidden', 'd-wait-note', 'note-hidden',
                         'hash-before', 'opaque-before', ?1,
                         'still do not deliver', 'note-revision-key', 6, ?1
                     )",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let data = wait_for_peer(
            State(state),
            Path("d-wait-note".into()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        assert!(data.timed_out);
        assert!(data.messages.is_empty());
        assert_eq!(data.latest_sort_order, 6);
    }

    /// KT-43 — the promise is "no silent latency": a wait that is ALREADY
    /// blocking must hand over a message that lands afterwards, and do it fast
    /// enough that the delay is the agent's loop, never Kronn. Measured on the
    /// live backend at 6–14 ms; the bound here is loose enough for CI yet
    /// tight enough to catch a regression to "next poll tick, maybe".
    #[tokio::test]
    async fn wait_already_blocking_delivers_a_later_message_within_a_bounded_delay() {
        let state = make_state_with_disc("d-wait-bounded").await;
        let waiting_state = state.clone();

        let waiter = tokio::spawn(async move {
            let started = std::time::Instant::now();
            let resp = wait_for_peer(
                State(waiting_state),
                Path("d-wait-bounded".to_string()),
                Query(WaitForPeerQuery {
                    since_sort_order: Some(0),
                    timeout_secs: Some(10),
                    exclude_agent_type: None,
                    session_id: None,
                    conversation_id: None,
                    ack_awareness_upto: None,
                }),
            )
            .await;
            (resp.0.data.unwrap(), started.elapsed())
        });

        // Let the wait actually enter its loop before the peer speaks —
        // otherwise we would be re-testing the already-present case above.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let posted = std::time::Instant::now();
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES ('msg-late', 'd-wait-bounded', 'Agent', 'late peer', 'Codex', ?1, 7)",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let (data, _held) = waiter.await.unwrap();
        let latency = posted.elapsed();

        assert!(
            !data.timed_out,
            "a message landed — this must not read as a timeout"
        );
        assert_eq!(data.messages.len(), 1);
        assert_eq!(data.messages[0].content, "late peer");
        assert_eq!(data.latest_sort_order, 7);
        assert!(
            latency < Duration::from_secs(3),
            "woke {latency:?} after the peer posted — latency must come from the \
             agent's loop, not from Kronn"
        );
    }

    #[tokio::test]
    async fn wait_for_peer_observes_message_revision_event_beyond_cursor() {
        let state = make_state_with_disc("d-wait-revision").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, channel, content, timestamp, sort_order
                     ) VALUES (
                         'user-target', 'd-wait-revision', 'User', 'main',
                         'original content', ?1, 3
                     )",
                    rusqlite::params![&now],
                )?;
                conn.execute(
                    "INSERT INTO message_revision_events (
                         id, discussion_id, target_message_id,
                         previous_content_hash, expected_revision, revision,
                         content, idempotency_key, sort_order, created_at
                     ) VALUES (
                         'rev-event', 'd-wait-revision', 'user-target',
                         'hash-before', 'opaque-before', ?1,
                         'edited content', 'revision-key', 4, ?1
                     )",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state),
            Path("d-wait-revision".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(3),
                timeout_secs: Some(5),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = response.0.data.unwrap();
        assert!(!data.timed_out);
        assert_eq!(data.latest_sort_order, 4);
        assert_eq!(data.messages.len(), 1);
        assert_eq!(data.messages[0].message_id, "rev-event");
        assert_eq!(
            data.messages[0].event_type.as_deref(),
            Some("message_revised")
        );
        assert_eq!(
            data.messages[0].target_message_id.as_deref(),
            Some("user-target")
        );
        assert!(data.messages[0].content.contains("edited content"));
    }

    #[tokio::test]
    async fn wait_for_peer_excludes_caller_agent_type() {
        // When `exclude_agent_type=ClaudeCode` is set, the endpoint
        // does NOT wake on a ClaudeCode message — the agent is its
        // own author and shouldn't ping itself.
        let state = make_state_with_disc("d-wait-2").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES ('msg-self', 'd-wait-2', 'Agent', 'my own msg', 'ClaudeCode', ?1, 7)",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state),
            Path("d-wait-2".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                // Tight timeout so the test doesn't drag — fake-time
                // advances automatically with `start_paused = true`.
                timeout_secs: Some(2),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let body = resp.0;
        assert!(body.success);
        let data = body.data.unwrap();
        assert!(data.timed_out, "self-message must not wake the wait");
        assert_eq!(data.messages.len(), 0);
    }

    #[tokio::test]
    async fn wait_for_peer_exposes_all_targets_without_hiding_the_turn() {
        let state = make_state_with_disc("d-wait-target").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, timestamp,
                         sort_order, target_agent
                     ) VALUES (
                         'msg-target', 'd-wait-target', 'User',
                         '@codex confronte @claude', ?1, 3, 'Codex'
                     )",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES
                         ('msg-target', 'agent', 'Codex', NULL, 0),
                         ('msg-target', 'agent', 'ClaudeCode', NULL, 1)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let unrelated = wait_for_peer(
            State(state.clone()),
            Path("d-wait-target".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("Vibe".to_string()),
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(
            !unrelated.timed_out,
            "all peers must observe the human turn so they can detect a target failure"
        );
        assert_eq!(
            unrelated.messages[0].target_agent.as_deref(),
            Some("Codex"),
            "an unlisted peer receives the routing marker and must abstain"
        );
        assert_eq!(
            unrelated.messages[0].target_agents,
            vec!["Codex", "ClaudeCode"],
        );

        let target = wait_for_peer(
            State(state),
            Path("d-wait-target".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("Codex".to_string()),
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(!target.timed_out);
        assert_eq!(target.messages.len(), 1);
        assert_eq!(target.messages[0].target_agent.as_deref(), Some("Codex"));
        assert_eq!(
            target.messages[0].target_agents,
            vec!["Codex", "ClaudeCode"],
        );
    }

    #[tokio::test]
    async fn wait_for_peer_rejects_unknown_persisted_target_and_preserves_custom() {
        let state = make_state_with_disc("d-wait-invalid-target").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
                     VALUES ('msg-invalid-target', 'd-wait-invalid-target', 'User', 'route', ?1, 1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (message_id, target_kind, agent_type, position)
                     VALUES ('msg-invalid-target', 'agent', 'Custom', 0)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let custom = wait_for_peer(
            State(state.clone()),
            Path("d-wait-invalid-target".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0;
        assert!(custom.success, "got error: {:?}", custom.error);
        assert_eq!(
            custom.data.unwrap().messages[0].target_agents,
            vec!["Custom"]
        );

        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE message_targets SET agent_type = 'sensitive-unknown-agent'
                     WHERE message_id = 'msg-invalid-target'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let rejected = wait_for_peer(
            State(state),
            Path("d-wait-invalid-target".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0;
        assert!(!rejected.success);
        let error = rejected.error.unwrap();
        assert!(error.contains("unknown persisted agent type"));
        assert!(!error.contains("sensitive-unknown-agent"));
    }

    #[tokio::test]
    async fn wait_for_peer_delivers_user_turn_only_to_the_exact_cli_target() {
        let state = make_state_with_disc("d-wait-exact-cli").await;
        let (codex_session, _vibe_session) = state
            .db
            .with_conn(|conn| {
                let codex = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-exact-cli",
                    "Codex",
                    Some("codex-exact"),
                    "peer",
                )?;
                let vibe = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-exact-cli",
                    "Vibe",
                    Some("vibe-unrelated"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, timestamp, sort_order,
                         target_agent
                     ) VALUES (
                         'msg-exact-cli', 'd-wait-exact-cli', 'User',
                         'private CLI turn', ?1, 3, 'Codex'
                     )",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES ('msg-exact-cli', 'cli', 'Codex', ?1, 0)",
                    [codex],
                )?;
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type, timestamp,
                         sort_order, target_agent
                     ) VALUES (
                         'msg-agent-exact-cli', 'd-wait-exact-cli', 'Agent',
                         'private peer-to-peer CLI turn', 'ClaudeCode', ?1, 4, 'Codex'
                     )",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES ('msg-agent-exact-cli', 'cli', 'Codex', ?1, 0)",
                    [codex],
                )?;
                Ok((codex, vibe))
            })
            .await
            .unwrap();

        let unrelated = wait_for_peer(
            State(state.clone()),
            Path("d-wait-exact-cli".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("Vibe".to_string()),
                session_id: Some("vibe-unrelated".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(unrelated.timed_out);
        assert!(unrelated.messages.is_empty());
        assert_eq!(
            unrelated.latest_sort_order, 4,
            "a hidden turn advances the cursor instead of waking the unrelated CLI forever"
        );
        assert_eq!(
            unrelated.withheld_by_routing, 2,
            "the cursor moved past two turns, so say so — otherwise this CLI cannot \
             tell 'not for me' from 'never arrived' and reads as having ignored them"
        );

        let addressed = wait_for_peer(
            State(state),
            Path("d-wait-exact-cli".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("Codex".to_string()),
                session_id: Some("codex-exact".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(!addressed.timed_out);
        assert_eq!(addressed.messages.len(), 2);
        assert_eq!(addressed.messages[0].message_id, "msg-exact-cli");
        assert_eq!(addressed.messages[1].message_id, "msg-agent-exact-cli");
        assert_eq!(
            addressed.withheld_by_routing, 0,
            "nothing was held back from the CLI both turns were addressed to"
        );
        assert!(addressed.messages[0].addressed_to_caller);
        assert!(addressed.messages[1].addressed_to_caller);
        assert_eq!(
            addressed.messages[1].content,
            "private peer-to-peer CLI turn"
        );
        assert_eq!(
            addressed.messages[0].targets,
            vec![MessageTarget::cli(
                crate::models::AgentType::Codex,
                codex_session,
            )],
        );
    }

    #[tokio::test]
    async fn wake_attaches_unseen_room_traffic_as_awareness_until_acked() {
        // KT-189 — untargeted room traffic (User AND Agent turns) never wakes
        // a joined CLI; it attaches ONCE ACKED-GATED to its next legitimate
        // wake, flagged `awareness`, so the session keeps full room context
        // at zero extra model turns.
        let state = make_state_with_disc("d-awareness").await;
        let session_pk = state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-awareness",
                    "ClaudeCode",
                    Some("cli-a"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-1', 'd-awareness', 'User', 'question one', ?1, 1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         agent_type, timestamp, sort_order)
                     VALUES ('a-1', 'd-awareness', 'Agent', 'native answer',
                         'Codex', ?1, 2)",
                    rusqlite::params![now],
                )?;
                // The wake: a turn addressed to this exact CLI session.
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake', 'd-awareness', 'User', 'for you', ?1, 3)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let first = wait_for_peer(
            State(state.clone()),
            Path("d-awareness".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-a".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(!first.timed_out);
        let awareness: Vec<_> = first.messages.iter().filter(|m| m.awareness).collect();
        assert_eq!(
            awareness
                .iter()
                .map(|m| m.message_id.as_str())
                .collect::<Vec<_>>(),
            vec!["u-1", "a-1"],
            "both untargeted turns attach as awareness, in transcript order"
        );
        assert!(awareness.iter().all(|m| !m.addressed_to_caller));
        assert!(first
            .messages
            .iter()
            .any(|m| m.message_id == "u-wake" && !m.awareness && m.addressed_to_caller));
        assert_eq!(first.awareness_delivered_upto, Some(2));
        assert_eq!(first.awareness_omitted, 0);

        // Unacked: an identical wait (delivery lost, e.g. cancelled call)
        // replays the SAME awareness batch instead of skipping it.
        let replay = wait_for_peer(
            State(state.clone()),
            Path("d-awareness".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-a".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert_eq!(replay.messages.iter().filter(|m| m.awareness).count(), 2);

        // Acked: the durable cursor advances and the batch never returns.
        let acked = wait_for_peer(
            State(state.clone()),
            Path("d-awareness".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-a".to_string()),
                conversation_id: None,
                ack_awareness_upto: Some(2),
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(acked.messages.iter().all(|m| !m.awareness));
        assert_eq!(acked.awareness_delivered_upto, None);
        let _ = session_pk;
    }

    #[tokio::test]
    async fn awareness_is_capped_and_the_remainder_returns_with_the_next_wake() {
        let state = make_state_with_disc("d-awareness-cap").await;
        let session_pk = state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-awareness-cap",
                    "ClaudeCode",
                    Some("cli-cap"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                for sort_order in 1..=22_i64 {
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content,
                             timestamp, sort_order)
                         VALUES (?1, 'd-awareness-cap', 'User', ?2, ?3, ?4)",
                        rusqlite::params![
                            format!("u-cap-{sort_order}"),
                            format!("missed turn {sort_order}"),
                            &now,
                            sort_order,
                        ],
                    )?;
                }
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake-1', 'd-awareness-cap', 'User', 'ping', ?1, 23)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake-1",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let first = wait_for_peer(
            State(state.clone()),
            Path("d-awareness-cap".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-cap".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert_eq!(
            first.messages.iter().filter(|m| m.awareness).count(),
            AWARENESS_MAX_MESSAGES,
        );
        assert_eq!(first.awareness_omitted, 2);
        let upto = first.awareness_delivered_upto.unwrap();
        assert_eq!(upto, AWARENESS_MAX_MESSAGES as i64);

        // Ack DELIBERATELY beyond the offered batch (the cap ended at 20):
        // the server must clamp to the last offerable row, so the remainder
        // still returns with the next wake instead of being skipped.
        let (second_pk,) = (session_pk,);
        state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake-2', 'd-awareness-cap', 'User', 'ping 2', ?1, 24)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake-2",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        second_pk,
                    )],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let second = wait_for_peer(
            State(state),
            Path("d-awareness-cap".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(23),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-cap".to_string()),
                conversation_id: None,
                // Oversized on purpose — see comment above.
                ack_awareness_upto: Some(upto + 4),
            }),
        )
        .await
        .0
        .data
        .unwrap();
        let remainder: Vec<_> = second.messages.iter().filter(|m| m.awareness).collect();
        assert_eq!(
            remainder
                .iter()
                .map(|m| m.message_id.as_str())
                .collect::<Vec<_>>(),
            vec!["u-cap-21", "u-cap-22"],
        );
        assert_eq!(second.awareness_omitted, 0);
    }

    #[tokio::test]
    async fn the_session_budget_appears_only_when_it_is_actionable() {
        // KT-193 — a healthy session must get NO field: adding a status block to
        // every response would work against the release it belongs to. An
        // unmeasured one must get `Unknown`, because a session nobody measured is
        // the one that runs away unnoticed.
        let state = make_state_with_disc("d-budget").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-budget",
                    "ClaudeCode",
                    Some("cli-b"),
                    "peer",
                )?;
                make_execution_room(conn, "d-budget", pk)?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order)
                     VALUES ('u-wake', 'd-budget', 'User', 'ping', ?1, 1)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-budget".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-b".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        // No telemetry row exists, so traffic is unmeasured → Unknown, and the
        // field must be PRESENT to say so.
        let assessment = response
            .session_budget
            .expect("an unmeasured session must be reported, not silently passed");
        assert_eq!(
            assessment.verdict,
            crate::core::session_budget::BudgetVerdict::Unknown
        );
        assert!(
            assessment.reason.contains("unwatched"),
            "{}",
            assessment.reason
        );
    }

    #[tokio::test]
    async fn a_shared_room_never_carries_the_rotation_verdict() {
        // KT-703 — the verdict read as "stop" and ended a CLI's listening in a
        // shared room; only a delegated execution room may carry it.
        let state = make_state_with_disc("d-budget-room").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-budget-room",
                    "ClaudeCode",
                    Some("cli-room"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order)
                     VALUES ('u-wake', 'd-budget-room', 'User', 'ping', ?1, 1)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-budget-room".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-room".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        assert_eq!(response.messages.len(), 1, "the addressed turn still wakes");
        assert!(
            response.session_budget.is_none(),
            "an unmeasured session in a shared room must not be told to rotate",
        );
    }

    #[tokio::test]
    async fn a_healthy_session_gets_no_budget_field_at_all() {
        // The token-saving half of the rule, and the one worth pinning: the
        // common path must stay exactly as small as it was. A status block on
        // every response would work against the release it belongs to.
        let state = make_state_with_disc("d-budget-ok").await;
        let pk = state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-budget-ok",
                    "ClaudeCode",
                    Some("cli-ok"),
                    "peer",
                )?;
                make_execution_room(conn, "d-budget-ok", pk)?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order)
                     VALUES ('u-wake', 'd-budget-ok', 'User', 'ping', ?1, 1)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();
        // A real, cheap measurement — so traffic is KNOWN and small.
        state
            .db
            .with_conn(move |conn| {
                crate::db::cli_telemetry::upsert(
                    conn,
                    &crate::db::cli_telemetry::CliSessionTelemetry {
                        cli_session_pk: pk,
                        vendor: "claude-code".into(),
                        provenance: "claude-code-transcript".into(),
                        input_tokens: Some(1_000),
                        cache_creation_tokens: Some(1_000),
                        cache_read_tokens: Some(1_000),
                        output_tokens: Some(1_000),
                        measured_responses: Some(3),
                        models_json: None,
                        window_start: None,
                        window_end: None,
                        vendor_cost_usd: None,
                        read_offset: 10,
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    },
                )
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-budget-ok".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-ok".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(
            response.session_budget.is_none(),
            "a healthy session paid for a status block it did not need",
        );
    }

    #[tokio::test]
    async fn a_recovered_fragment_is_flagged_to_the_caller_and_a_real_reply_is_not() {
        // KT-251 — the DB has always flagged a salvaged half-answer, but the flag
        // stopped at the API boundary, so a peer read the fragment as the other
        // agent's position. The footer saying so is French prose in the content:
        // not something a caller can branch on.
        let state = make_state_with_disc("d-partial").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-partial",
                    "ClaudeCode",
                    Some("cli-partial"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                // ORDER MATTERS: the complete reply comes FIRST, so the fragment
                // that follows has none after it and is therefore not superseded.
                // A superseded fragment leaves awareness entirely (its own test),
                // and this one is about the flag, which needs the row delivered.
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order, recovered_partial)
                     VALUES ('m-real', 'd-partial', 'Agent', 'a complete answer', ?1, 1, 0)",
                    rusqlite::params![&now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order, recovered_partial)
                     VALUES ('m-frag', 'd-partial', 'Agent', 'I was cut mid-sent', ?1, 2, 1)",
                    rusqlite::params![&now],
                )?;
                // A fragment ADDRESSED to us, so the wake path carries one too.
                // The two paths read different queries; an earlier version of
                // this test only exercised awareness and passed with the wake
                // read hardcoded to false.
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order, recovered_partial)
                     VALUES ('m-frag-wake', 'd-partial', 'Agent', 'cut, and to you', ?1, 3, 1)",
                    rusqlite::params![&now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order)
                     VALUES ('m-wake', 'd-partial', 'User', 'ping', ?1, 4)",
                    rusqlite::params![&now],
                )?;
                for id in ["m-frag-wake", "m-wake"] {
                    crate::db::discussions::replace_message_targets(
                        conn,
                        id,
                        &[crate::models::MessageTarget::cli(
                            crate::models::AgentType::ClaudeCode,
                            pk,
                        )],
                    )?;
                }
                Ok(pk)
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-partial".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-partial".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        let flagged = |id: &str| {
            response
                .messages
                .iter()
                .find(|m| m.message_id == id)
                .map(|m| m.recovered_partial)
        };
        // Both must be DELIVERED — a fragment is history, not something to hide.
        assert_eq!(
            flagged("m-frag"),
            Some(true),
            "fragment not flagged on the awareness path",
        );
        assert_eq!(
            flagged("m-frag-wake"),
            Some(true),
            "fragment not flagged on the wake path",
        );
        // The negative half: if everything came back true the flag would carry
        // no information at all.
        assert_eq!(flagged("m-real"), Some(false), "a real reply was flagged");
    }

    #[tokio::test]
    async fn a_superseded_fragment_leaves_awareness_but_an_orphan_one_stays() {
        // KT-251 — a truncated answer whose complete version is already in the
        // room is paid for twice as context. Dropping it is only safe while a
        // complete reply exists: when the retry never produced one, the fragment
        // is the only trace there is.
        async fn awareness_ids(disc: &'static str, with_complete_reply: bool) -> Vec<String> {
            let state = make_state_with_disc(disc).await;
            state
                .db
                .with_conn(move |conn| {
                    let pk = crate::db::discussion_sessions::create_session(
                        conn,
                        disc,
                        "ClaudeCode",
                        Some("cli-sup"),
                        "peer",
                    )?;
                    let now = chrono::Utc::now().to_rfc3339();
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                             sort_order, recovered_partial)
                         VALUES ('s-frag', ?1, 'Agent', 'cut mid-sentence', ?2, 1, 1)",
                        rusqlite::params![disc, &now],
                    )?;
                    if with_complete_reply {
                        conn.execute(
                            "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                                 sort_order, recovered_partial)
                             VALUES ('s-real', ?1, 'Agent', 'the whole answer', ?2, 2, 0)",
                            rusqlite::params![disc, &now],
                        )?;
                    }
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                             sort_order)
                         VALUES ('s-wake', ?1, 'User', 'ping', ?2, 3)",
                        rusqlite::params![disc, &now],
                    )?;
                    crate::db::discussions::replace_message_targets(
                        conn,
                        "s-wake",
                        &[crate::models::MessageTarget::cli(
                            crate::models::AgentType::ClaudeCode,
                            pk,
                        )],
                    )?;
                    Ok(pk)
                })
                .await
                .unwrap();

            wait_for_peer(
                State(state.clone()),
                Path(disc.to_string()),
                Query(WaitForPeerQuery {
                    since_sort_order: Some(0),
                    timeout_secs: Some(1),
                    exclude_agent_type: Some("ClaudeCode".to_string()),
                    session_id: Some("cli-sup".to_string()),
                    conversation_id: None,
                    ack_awareness_upto: None,
                }),
            )
            .await
            .0
            .data
            .unwrap()
            .messages
            .into_iter()
            .filter(|m| m.awareness)
            .map(|m| m.message_id)
            .collect()
        }

        let superseded = awareness_ids("d-sup-yes", true).await;
        assert!(
            !superseded.contains(&"s-frag".to_string()),
            "a superseded fragment was still shipped as context: {superseded:?}",
        );
        assert!(
            superseded.contains(&"s-real".to_string()),
            "the complete reply must still arrive: {superseded:?}",
        );

        let orphan = awareness_ids("d-sup-no", false).await;
        assert!(
            orphan.contains(&"s-frag".to_string()),
            "an unsuperseded fragment is the only trace of that answer and was dropped",
        );
    }

    #[tokio::test]
    async fn awareness_is_capped_on_bytes_before_the_message_count() {
        // The message cap alone let one response carry over 150 KiB of
        // re-delivered context. Long turns must hit the byte ceiling first.
        let state = make_state_with_disc("d-awareness-bytes").await;
        let long = "x".repeat(4_000);
        state
            .db
            .with_conn(move |conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-awareness-bytes",
                    "ClaudeCode",
                    Some("cli-bytes"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                for sort_order in 1..=10_i64 {
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content,
                             timestamp, sort_order)
                         VALUES (?1, 'd-awareness-bytes', 'User', ?2, ?3, ?4)",
                        rusqlite::params![
                            format!("u-bytes-{sort_order}"),
                            &long,
                            &now,
                            sort_order,
                        ],
                    )?;
                }
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-bytes-wake', 'd-awareness-bytes', 'User', 'ping', ?1, 11)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-bytes-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let first = wait_for_peer(
            State(state.clone()),
            Path("d-awareness-bytes".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-bytes".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        let awareness: Vec<_> = first.messages.iter().filter(|m| m.awareness).collect();
        // Ten 4 000-byte turns are well under the 20-message cap, so anything
        // the byte ceiling does not stop would be delivered whole.
        assert!(
            awareness.len() < 10,
            "byte ceiling never engaged: {} turns delivered",
            awareness.len(),
        );
        let delivered: usize = awareness.iter().map(|m| m.content.len()).sum();
        assert!(
            delivered <= AWARENESS_MAX_CONTENT_BYTES,
            "batch carried {delivered} B, ceiling is {AWARENESS_MAX_CONTENT_BYTES} B",
        );
        // The remainder is reported, not dropped: it returns with the next wake.
        assert_eq!(awareness.len() as u32 + first.awareness_omitted, 10);
    }

    #[tokio::test]
    async fn a_turn_larger_than_the_byte_cap_is_still_delivered() {
        // Negative control for the starvation trap: only a DELIVERED row can be
        // acknowledged, so omitting an oversized turn would park the cursor in
        // front of it and re-offer it on every wake, forever.
        let state = make_state_with_disc("d-awareness-huge").await;
        let huge = "y".repeat(AWARENESS_MAX_CONTENT_BYTES + 1_000);
        state
            .db
            .with_conn(move |conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-awareness-huge",
                    "ClaudeCode",
                    Some("cli-huge"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-huge-1', 'd-awareness-huge', 'User', ?1, ?2, 1)",
                    rusqlite::params![&huge, &now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-huge-wake', 'd-awareness-huge', 'User', 'ping', ?1, 2)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-huge-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-awareness-huge".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-huge".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();

        let awareness: Vec<_> = response.messages.iter().filter(|m| m.awareness).collect();
        assert_eq!(awareness.len(), 1, "oversized turn was withheld");
        assert_eq!(response.awareness_omitted, 0);
        // Offered, so it can be acknowledged and never returns.
        assert_eq!(response.awareness_delivered_upto, Some(1));
    }

    #[tokio::test]
    async fn a_caller_that_never_acknowledges_is_flagged_and_one_that_does_is_not() {
        // The offered cursor saturates one batch ahead of the ack cursor either
        // way, so the gap cannot tell these two apart. The counter must.
        async fn stalled_after_three_wakes(disc: &'static str, ack: bool) -> u32 {
            let state = make_state_with_disc(disc).await;
            let session_pk = state
                .db
                .with_conn(move |conn| {
                    crate::db::discussion_sessions::create_session(
                        conn,
                        disc,
                        "ClaudeCode",
                        Some("cli-stall"),
                        "peer",
                    )
                })
                .await
                .unwrap();

            let mut stalled = 0;
            let mut acked_upto: Option<i64> = None;
            let mut since = 0_i64;
            // One round = one new awareness turn plus one new wake. The rows are
            // written between waits on purpose: seeded up front, the very first
            // window swallows every wake, the healthy run is offered nothing
            // after its first ack, and its counter can no longer move — the test
            // would then pass with the reset deleted, which it must not.
            for round in 0..3_i64 {
                let context_order = round * 2 + 1;
                state
                    .db
                    .with_conn(move |conn| {
                        let now = chrono::Utc::now().to_rfc3339();
                        conn.execute(
                            "INSERT INTO messages (id, discussion_id, role, content,
                                 timestamp, sort_order)
                             VALUES (?1, ?2, 'User', 'room chatter', ?3, ?4)",
                            rusqlite::params![
                                format!("u-ctx-{context_order}"),
                                disc,
                                &now,
                                context_order,
                            ],
                        )?;
                        let wake_id = format!("u-wake-{}", context_order + 1);
                        conn.execute(
                            "INSERT INTO messages (id, discussion_id, role, content,
                                 timestamp, sort_order)
                             VALUES (?1, ?2, 'User', 'ping', ?3, ?4)",
                            rusqlite::params![&wake_id, disc, &now, context_order + 1],
                        )?;
                        crate::db::discussions::replace_message_targets(
                            conn,
                            &wake_id,
                            &[crate::models::MessageTarget::cli(
                                crate::models::AgentType::ClaudeCode,
                                session_pk,
                            )],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();

                let response = wait_for_peer(
                    State(state.clone()),
                    Path(disc.to_string()),
                    Query(WaitForPeerQuery {
                        since_sort_order: Some(since),
                        timeout_secs: Some(1),
                        exclude_agent_type: Some("ClaudeCode".to_string()),
                        session_id: Some("cli-stall".to_string()),
                        conversation_id: None,
                        // A healthy bridge echoes the previous batch here.
                        ack_awareness_upto: if ack { acked_upto } else { None },
                    }),
                )
                .await
                .0
                .data
                .unwrap();
                assert!(
                    response.awareness_delivered_upto.is_some(),
                    "round {round} offered no awareness — the test proves nothing",
                );
                stalled = response.awareness_stalled_offers;
                acked_upto = response.awareness_delivered_upto.or(acked_upto);
                since = response.latest_sort_order;
            }
            stalled
        }

        let neglected = stalled_after_three_wakes("d-stall-never", false).await;
        assert!(
            neglected >= AWARENESS_STALLED_OFFERS_ALERT as u32,
            "three unacknowledged offers went unflagged (counter at {neglected})",
        );

        let healthy = stalled_after_three_wakes("d-stall-acks", true).await;
        assert!(
            healthy < AWARENESS_STALLED_OFFERS_ALERT as u32,
            "an acknowledging caller was flagged (counter at {healthy})",
        );
    }

    #[tokio::test]
    async fn rows_arriving_between_offer_and_ack_are_never_acked_away() {
        // KT-189 scan/offer/ack: a batch is offered (u-1), new awareness
        // rows land BEFORE the client acks, and the ack overshoots them.
        // The clamp to the persisted offered cursor must keep them alive
        // for the next wake.
        let state = make_state_with_disc("d-offer-race").await;
        let session_pk = state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-offer-race",
                    "ClaudeCode",
                    Some("cli-r"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-1', 'd-offer-race', 'User', 'offered turn', ?1, 1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake-1', 'd-offer-race', 'User', 'ping', ?1, 2)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake-1",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        // Offer: the wake attaches u-1 (offered cursor → 1).
        let offered = wait_for_peer(
            State(state.clone()),
            Path("d-offer-race".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-r".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert_eq!(offered.awareness_delivered_upto, Some(1));

        // New awareness rows land BETWEEN the offer and the ack…
        state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                for (id, sort) in [("u-3", 3_i64), ("u-4", 4_i64)] {
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content,
                             timestamp, sort_order)
                         VALUES (?1, 'd-offer-race', 'User', 'racing turn', ?2, ?3)",
                        rusqlite::params![id, now, sort],
                    )?;
                }
                let now2 = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake-2', 'd-offer-race', 'User', 'ping 2', ?1, 5)",
                    rusqlite::params![now2],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake-2",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        session_pk,
                    )],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // …and the buggy ack overshoots to 4: it must clamp to offered=1,
        // so u-3/u-4 still arrive as awareness with this very wake.
        let woken = wait_for_peer(
            State(state),
            Path("d-offer-race".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(2),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-r".to_string()),
                conversation_id: None,
                ack_awareness_upto: Some(4),
            }),
        )
        .await
        .0
        .data
        .unwrap();
        let awareness: Vec<_> = woken
            .messages
            .iter()
            .filter(|m| m.awareness)
            .map(|m| m.message_id.as_str())
            .collect();
        assert_eq!(awareness, vec!["u-3", "u-4"]);
    }

    #[tokio::test]
    async fn session_id_only_caller_keeps_presence_alive() {
        // KT-189 review residual 3: a bridge that cannot name its provider
        // omits exclude_agent_type but still sends its session id. It must
        // get the modern contract AND live presence (heartbeat + waiting
        // state), using the agent_type stored on its own session row.
        let state = make_state_with_disc("d-unknown-cli").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-unknown-cli",
                    "ClaudeCode",
                    Some("cli-unknown"),
                    "peer",
                )?;
                // Make last_seen visibly stale so the heartbeat bump shows.
                conn.execute(
                    "UPDATE discussion_sessions
                        SET last_seen = '2000-01-01T00:00:00Z'
                      WHERE id = ?1",
                    rusqlite::params![pk],
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                // An untargeted Agent turn: must NOT wake a modern caller.
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         agent_type, timestamp, sort_order)
                     VALUES ('a-noise', 'd-unknown-cli', 'Agent', 'chatter',
                         'Codex', ?1, 1)",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-unknown-cli".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: None,
                session_id: Some("cli-unknown".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        // Modern contract applies: the untargeted Agent turn is not a wake.
        assert!(
            response.timed_out,
            "session-id-only caller must not wake-all"
        );
        assert!(
            response.next_poll_at.is_some(),
            "waiting state was recorded"
        );

        let session = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::list_sessions(conn, "d-unknown-cli", false)
            })
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_ne!(
            session.last_seen.as_deref(),
            Some("2000-01-01T00:00:00Z"),
            "heartbeat bumped without exclude_agent_type"
        );
        assert!(
            session.activity.is_some(),
            "listening/waiting presence recorded without exclude_agent_type"
        );
    }

    #[tokio::test]
    async fn an_ack_pointing_into_the_future_cannot_skip_unwritten_turns() {
        // KT-189 fail-closed guard: ack=1e9 with a 3-row discussion must
        // clamp to the tip, so awareness written AFTERWARDS still reaches
        // the session with its next wake.
        let state = make_state_with_disc("d-future-ack").await;
        let session_pk = state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-future-ack",
                    "ClaudeCode",
                    Some("cli-f"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-old', 'd-future-ack', 'User', 'seen turn', ?1, 1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake-1', 'd-future-ack', 'User', 'ping', ?1, 2)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake-1",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        // Absurdly large ack BEFORE any offer: clamps to offered=0, a no-op.
        let _ = wait_for_peer(
            State(state.clone()),
            Path("d-future-ack".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-f".to_string()),
                conversation_id: None,
                ack_awareness_upto: Some(1_000_000_000),
            }),
        )
        .await;

        // New room traffic AFTER the oversized ack…
        state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-later', 'd-future-ack', 'User', 'later context', ?1, 3)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake-2', 'd-future-ack', 'User', 'ping 2', ?1, 4)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake-2",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        session_pk,
                    )],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // …must still arrive as awareness with the next wake.
        let woken = wait_for_peer(
            State(state),
            Path("d-future-ack".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(3),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-f".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(woken
            .messages
            .iter()
            .any(|m| m.message_id == "u-later" && m.awareness));
    }

    #[tokio::test]
    async fn turns_for_another_responder_are_awareness_and_never_wake() {
        // KT-189 sealed contract: `@` picks who WAKES and answers; it does
        // not make the turn invisible to the other participants. A turn
        // addressed to another responder reaches this CLI as awareness on
        // its next wake — and an awareness-only window never ends the wait.
        let state = make_state_with_disc("d-other-responder").await;
        let session_pk = state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-other-responder",
                    "ClaudeCode",
                    Some("cli-obs"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-h', 'd-other-responder', 'User', 'context turn', ?1, 1)",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-codex', 'd-other-responder', 'User',
                         'belongs to codex', ?1, 2)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-codex",
                    &[crate::models::MessageTarget::agent(
                        crate::models::AgentType::Codex,
                    )],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        // Nothing addresses this CLI: the wait must time out with NOTHING —
        // awareness alone never wakes a model.
        let quiet = wait_for_peer(
            State(state.clone()),
            Path("d-other-responder".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-obs".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(quiet.timed_out);
        assert!(quiet.messages.is_empty());
        assert_eq!(quiet.withheld_by_routing, 2);

        // A wake then carries BOTH earlier turns as awareness, including the
        // one addressed to the other responder (visible, never actionable).
        state
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content,
                         timestamp, sort_order)
                     VALUES ('u-wake', 'd-other-responder', 'User', 'your turn', ?1, 3)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-wake",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        session_pk,
                    )],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let woken = wait_for_peer(
            State(state),
            Path("d-other-responder".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(2),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-obs".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(!woken.timed_out);
        let awareness: Vec<_> = woken.messages.iter().filter(|m| m.awareness).collect();
        assert_eq!(
            awareness
                .iter()
                .map(|m| m.message_id.as_str())
                .collect::<Vec<_>>(),
            vec!["u-h", "u-codex"],
        );
        assert!(
            awareness.iter().all(|m| !m.addressed_to_caller),
            "awareness is context, never actionable"
        );
        assert!(woken
            .messages
            .iter()
            .any(|m| m.message_id == "u-wake" && !m.awareness));
    }

    #[tokio::test]
    async fn wait_for_peer_distinguishes_two_same_provider_cli_authors() {
        let state = make_state_with_disc("d-wait-same-provider").await;
        let codex_b = state
            .db
            .with_conn(|conn| {
                let codex_a = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-same-provider",
                    "Codex",
                    Some("codex-a"),
                    "peer",
                )?;
                let codex_b = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-same-provider",
                    "Codex",
                    Some("codex-b"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type,
                         timestamp, sort_order, target_agent
                     ) VALUES (
                         'msg-from-codex-b', 'd-wait-same-provider', 'Agent',
                         'exact reply from B', 'Codex', ?1, 3, 'Codex'
                     )",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::set_message_cli_author(conn, "msg-from-codex-b", codex_b)?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "msg-from-codex-b",
                    &[MessageTarget::cli(crate::models::AgentType::Codex, codex_a)],
                )?;
                Ok(codex_b)
            })
            .await
            .unwrap();

        let addressed = wait_for_peer(
            State(state.clone()),
            Path("d-wait-same-provider".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("Codex".to_string()),
                session_id: Some("codex-a".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(!addressed.timed_out);
        assert_eq!(addressed.messages.len(), 1);
        assert!(addressed.messages[0].addressed_to_caller);
        assert_eq!(
            addressed.messages[0].reply_target,
            Some(MessageTarget::cli(crate::models::AgentType::Codex, codex_b))
        );

        let author = wait_for_peer(
            State(state),
            Path("d-wait-same-provider".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("Codex".to_string()),
                session_id: Some("codex-b".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(
            author.timed_out,
            "only the exact author session filters its own append"
        );
        assert!(author.messages.is_empty());
        assert_eq!(
            author.latest_sort_order, 3,
            "filtering an own message still advances the durable cursor"
        );
    }

    #[tokio::test]
    async fn wait_for_peer_delivers_target_all_expansion_to_every_joined_cli() {
        let state = make_state_with_disc("d-wait-all-cli").await;
        state
            .db
            .with_conn(|conn| {
                let codex = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-all-cli",
                    "Codex",
                    Some("codex-all"),
                    "peer",
                )?;
                let claude = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-all-cli",
                    "ClaudeCode",
                    Some("claude-all"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, timestamp, sort_order
                     ) VALUES (
                         'msg-all-cli', 'd-wait-all-cli', 'User',
                         '@all validate this batch', ?1, 5
                     )",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES
                         ('msg-all-cli', 'cli', 'Codex', ?1, 0),
                         ('msg-all-cli', 'cli', 'ClaudeCode', ?2, 1)",
                    rusqlite::params![codex, claude],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        for (agent_type, session_id) in [("Codex", "codex-all"), ("ClaudeCode", "claude-all")] {
            let delivered = wait_for_peer(
                State(state.clone()),
                Path("d-wait-all-cli".to_string()),
                Query(WaitForPeerQuery {
                    since_sort_order: Some(0),
                    timeout_secs: Some(1),
                    exclude_agent_type: Some(agent_type.to_string()),
                    session_id: Some(session_id.to_string()),
                    conversation_id: None,
                    ack_awareness_upto: None,
                }),
            )
            .await
            .0
            .data
            .unwrap();
            assert!(!delivered.timed_out);
            assert_eq!(delivered.messages.len(), 1);
            assert_eq!(delivered.messages[0].message_id, "msg-all-cli");
            assert!(delivered.messages[0].addressed_to_caller);
            assert_eq!(delivered.withheld_by_routing, 0);
        }
    }

    /// KT-1201 — an untargeted native reply to a CLI's own turn reaches that
    /// CLI as addressed; a sibling CLI still never receives it as a wake.
    #[tokio::test]
    async fn untargeted_native_reply_wakes_only_the_cli_it_answers() {
        let state = make_state_with_disc("d-wait-reply-author").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-reply-author",
                    "ClaudeCode",
                    Some("claude-one"),
                    "peer",
                )?;
                let author = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-reply-author",
                    "ClaudeCode",
                    Some("claude-two"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type, timestamp, sort_order
                     ) VALUES
                         ('c-cli-turn', 'd-wait-reply-author', 'Agent',
                          '@litellm relis le lot', 'ClaudeCode', ?1, 5)",
                    rusqlite::params![now],
                )?;
                crate::db::discussions::set_message_cli_author(conn, "c-cli-turn", author)?;
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type, timestamp, sort_order,
                         reply_to_message_id
                     ) VALUES
                         ('a-verdict', 'd-wait-reply-author', 'Agent',
                          'Verdict : approuvé', 'LiteLlm', ?1, 6, 'c-cli-turn')",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let wait = |session_id: &str| {
            wait_for_peer(
                State(state.clone()),
                Path("d-wait-reply-author".to_string()),
                Query(WaitForPeerQuery {
                    since_sort_order: Some(5),
                    timeout_secs: Some(1),
                    exclude_agent_type: Some("ClaudeCode".to_string()),
                    session_id: Some(session_id.to_string()),
                    conversation_id: None,
                    ack_awareness_upto: None,
                }),
            )
        };

        let author = wait("claude-two").await.0.data.unwrap();
        assert_eq!(author.messages.len(), 1);
        assert_eq!(author.messages[0].message_id, "a-verdict");
        assert!(author.messages[0].addressed_to_caller);
        assert!(!author.messages[0].awareness);
        assert_eq!(author.withheld_by_routing, 0);

        let sibling = wait("claude-one").await.0.data.unwrap();
        assert!(sibling.messages.is_empty());
        assert_eq!(sibling.withheld_by_routing, 1);
    }

    /// KT-2563 — a turn addressed to a CLI stays owed until a message of that
    /// CLI names it in `reply_to_message_id`; a note closes it without
    /// addressing anyone back, and delivery closes nothing.
    #[tokio::test]
    async fn disc_meta_lists_the_turns_a_cli_has_not_closed() {
        let state = make_state_with_disc("d-owed").await;
        let finding = format!("KT-2223: {}", "the guard is missing ".repeat(12));
        state
            .db
            .with_conn(move |conn| {
                let claude = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-owed",
                    "ClaudeCode",
                    Some("claude-owed"),
                    "peer",
                )?;
                let codex = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-owed",
                    "Codex",
                    Some("codex-owed"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                let turn = |id: &str, sort: i64, author: i64, reply_to: Option<&str>| {
                    let agent = if author == claude {
                        "ClaudeCode"
                    } else {
                        "Codex"
                    };
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content, agent_type,
                             timestamp, sort_order, reply_to_message_id)
                         VALUES (?1, 'd-owed', 'Agent', ?1, ?2, ?3, ?4, ?5)",
                        rusqlite::params![id, agent, now, sort, reply_to],
                    )?;
                    crate::db::discussions::set_message_cli_author(conn, id, author)
                };
                turn("c-delivery", 1, claude, None)?;
                turn("x-open", 2, codex, None)?;
                turn("x-answered", 3, codex, None)?;
                turn("x-acked", 4, codex, None)?;
                turn("c-answer", 5, claude, Some("x-answered"))?;
                turn("c-ack", 6, claude, Some("x-acked"))?;
                // KT-1201: an untargeted reply to the CLI's own turn.
                turn("x-review", 7, codex, Some("c-delivery"))?;
                turn("x-native", 8, codex, None)?;
                turn("x-relayed", 9, codex, None)?;
                turn("x-self", 10, codex, Some("x-relayed"))?;
                for id in ["x-open", "x-answered", "x-acked", "x-relayed"] {
                    conn.execute(
                        "INSERT INTO message_targets
                             (message_id, target_kind, agent_type, cli_session_id, position)
                         VALUES (?1, 'cli', 'ClaudeCode', ?2, 0)",
                        rusqlite::params![id, claude],
                    )?;
                }
                // Addressed to the room's native agent, not to the joined CLI.
                conn.execute(
                    "INSERT INTO message_targets (message_id, target_kind, agent_type, position)
                     VALUES ('x-native', 'agent', 'ClaudeCode', 0)",
                    [],
                )?;
                conn.execute(
                    "UPDATE messages SET channel = 'note' WHERE id = 'c-ack'",
                    [],
                )?;
                conn.execute(
                    "UPDATE messages SET content = ?1 WHERE id = 'x-open'",
                    [finding],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let meta = |session_id: &str, agent_type: Option<&str>| {
            crate::api::disc_introspection::disc_meta(
                State(state.clone()),
                Path("d-owed".to_string()),
                Query(crate::api::disc_introspection::DiscMetaQuery {
                    session_id: Some(session_id.to_string()),
                    agent_type: agent_type.map(str::to_string),
                }),
            )
        };

        let claude = meta("claude-owed", Some("ClaudeCode"))
            .await
            .0
            .data
            .unwrap();
        let owed = claude
            .open_addressed
            .expect("a named session gets its open turns");
        let ids: Vec<&str> = owed.items.iter().map(|i| i.message_id.as_str()).collect();
        assert_eq!(ids, ["x-open", "x-review", "x-relayed"]);
        assert_eq!(owed.total, 3);
        assert_eq!(owed.items[0].agent_type.as_deref(), Some("Codex"));
        assert_eq!(
            owed.items[0].excerpt.chars().count(),
            OPEN_ADDRESSED_EXCERPT_CHARS + 1
        );
        assert!(owed.items[0].excerpt.ends_with('…'));
        assert_eq!(owed.items[1].excerpt, "x-review");

        // The answer is a turn owed to its author in return; the note is not.
        let codex = meta("codex-owed", None).await.0.data.unwrap();
        let ids: Vec<String> = codex
            .open_addressed
            .expect("an unnamed provider is resolved by its session id")
            .items
            .into_iter()
            .map(|i| i.message_id)
            .collect();
        assert_eq!(ids, ["c-answer"]);

        let ui = crate::api::disc_introspection::disc_meta(
            State(state.clone()),
            Path("d-owed".to_string()),
            Query(Default::default()),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(ui.open_addressed.is_none());
        let json = serde_json::to_value(&ui).unwrap();
        assert_eq!(json["id"], "d-owed", "the metadata stays flat for the UI");
        assert!(json.get("open_addressed").is_none());
    }

    /// KT-2563 — `/meta` lists open turns only for a session live in THIS
    /// room: an id active elsewhere, or one that left, gets none.
    #[tokio::test]
    async fn disc_meta_names_no_session_outside_this_room() {
        let state = make_state_with_disc("d-owed-scope").await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO discussions (id, project_id, title, created_at, updated_at)
                     VALUES ('d-elsewhere', 'p-test', 'Elsewhere', 'now', 'now')",
                    [],
                )?;
                let elsewhere = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-elsewhere",
                    "Codex",
                    Some("codex-elsewhere"),
                    "peer",
                )?;
                let gone = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-owed-scope",
                    "ClaudeCode",
                    Some("claude-gone"),
                    "peer",
                )?;
                crate::db::discussion_sessions::mark_session_left(conn, gone)?;
                let here = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-owed-scope",
                    "ClaudeCode",
                    Some("claude-here"),
                    "peer",
                )?;
                // Each session has a turn here, so a wrong match would list it.
                for (sort, session) in [(1_i64, elsewhere), (2, gone), (3, here)] {
                    let id = format!("m-{sort}");
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content, agent_type,
                             timestamp, sort_order)
                         VALUES (?1, 'd-owed-scope', 'User', 'finding', NULL, 'now', ?2)",
                        rusqlite::params![id, sort],
                    )?;
                    conn.execute(
                        "INSERT INTO message_targets
                             (message_id, target_kind, agent_type, cli_session_id, position)
                         VALUES (?1, 'cli', 'ClaudeCode', ?2, 0)",
                        rusqlite::params![id, session],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let meta = |session_id: &str, agent_type: Option<&str>| {
            crate::api::disc_introspection::disc_meta(
                State(state.clone()),
                Path("d-owed-scope".to_string()),
                Query(crate::api::disc_introspection::DiscMetaQuery {
                    session_id: Some(session_id.to_string()),
                    agent_type: agent_type.map(str::to_string),
                }),
            )
        };

        for (session_id, agent_type) in [
            ("codex-elsewhere", Some("Codex")),
            ("codex-elsewhere", None),
            ("claude-gone", Some("ClaudeCode")),
            ("claude-gone", None),
        ] {
            let reply = meta(session_id, agent_type).await.0.data.unwrap();
            assert!(
                reply.open_addressed.is_none(),
                "{session_id} ({agent_type:?}) is not live in this room"
            );
            let json = serde_json::to_value(&reply).unwrap();
            assert!(json.get("open_addressed").is_none());
        }

        // Control: the same request shape answers for a session live here.
        let here = meta("claude-here", Some("ClaudeCode"))
            .await
            .0
            .data
            .unwrap();
        let ids: Vec<String> = here
            .open_addressed
            .expect("a live session of this room gets its open turns")
            .items
            .into_iter()
            .map(|i| i.message_id)
            .collect();
        assert_eq!(ids, ["m-3"]);
    }

    #[tokio::test]
    async fn open_turns_list_the_newest_and_count_them_all() {
        let state = make_state_with_disc("d-many").await;
        let owed = state
            .db
            .with_conn(|conn| {
                let claude = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-many",
                    "ClaudeCode",
                    Some("claude-many"),
                    "peer",
                )?;
                for sort in 1..=(OPEN_ADDRESSED_LIMIT + 2) {
                    let id = format!("m-{sort}");
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, content, agent_type,
                             timestamp, sort_order)
                         VALUES (?1, 'd-many', 'Agent', 'finding', 'Codex', 'now', ?2)",
                        rusqlite::params![id, sort],
                    )?;
                    conn.execute(
                        "INSERT INTO message_targets
                             (message_id, target_kind, agent_type, cli_session_id, position)
                         VALUES (?1, 'cli', 'ClaudeCode', ?2, 0)",
                        rusqlite::params![id, claude],
                    )?;
                }
                open_addressed_turns(conn, "d-many", claude)
            })
            .await
            .unwrap();

        assert_eq!(i64::from(owed.total), OPEN_ADDRESSED_LIMIT + 2);
        let ids: Vec<String> = owed.items.into_iter().map(|i| i.message_id).collect();
        let newest: Vec<String> = (3..=OPEN_ADDRESSED_LIMIT + 2)
            .map(|n| format!("m-{n}"))
            .collect();
        assert_eq!(ids, newest, "the newest, oldest first");
    }

    #[test]
    fn an_explicit_target_elsewhere_wins_over_the_replied_author() {
        let elsewhere = [MessageTarget::cli(crate::models::AgentType::ClaudeCode, 1)];
        assert!(!addressed_to_session(
            &elsewhere,
            None,
            "Agent",
            None,
            Some(2),
            2
        ));
        assert!(addressed_to_session(&[], None, "Agent", None, Some(2), 2));
        assert!(!addressed_to_session(
            &[],
            Some("Codex"),
            "Agent",
            None,
            Some(2),
            2
        ));
        assert!(!addressed_to_session(&[], None, "User", None, Some(2), 2));
        assert!(!addressed_to_session(
            &[],
            None,
            "System",
            Some("message_revised"),
            Some(2),
            2
        ));
        assert!(!addressed_to_session(&[], None, "Agent", None, Some(1), 2));
    }

    #[tokio::test]
    async fn withheld_by_routing_is_reported_with_the_cursor_advance_and_only_once() {
        // KT-330 DoD-3/DoD-4(e) — a turn withheld by routing (addressed to
        // ANOTHER identity) must be COUNTED and REPORTED to the caller in the
        // very response that also advances its cursor, then never re-counted:
        // reset-au-report, never a silent drop on an internal poll nor on a
        // blind cursor advance.
        let state = make_state_with_disc("d-withheld-once").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-withheld-once",
                    "ClaudeCode",
                    Some("cli-observer"),
                    "peer",
                )?;
                let other = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-withheld-once",
                    "Codex",
                    Some("cli-other"),
                    "peer",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                // A peer turn addressed to `other` only — never to the observer.
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, agent_type,
                         timestamp, sort_order, target_agent
                     ) VALUES (
                         'msg-for-other', 'd-withheld-once', 'Agent',
                         'private to the other CLI', 'ClaudeCode', ?1, 2, 'Codex'
                     )",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES ('msg-for-other', 'cli', 'Codex', ?1, 0)",
                    [other],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // Armed wait for the observer, since=0: nothing addresses it, so it times
        // out — but the withheld turn is reported in the SAME response that moved
        // the cursor to 2.
        let first = wait_for_peer(
            State(state.clone()),
            Path("d-withheld-once".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-observer".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(first.timed_out);
        assert!(first.messages.is_empty());
        assert_eq!(
            first.latest_sort_order, 2,
            "the cursor advances past the hidden turn"
        );
        assert_eq!(
            first.withheld_by_routing, 1,
            "the SAME response that moved the cursor says one turn was withheld — never a silent 0"
        );

        // The caller advances its cursor to what it just received. The withheld
        // turn was reported exactly once: a fresh wait does not re-count it.
        let second = wait_for_peer(
            State(state),
            Path("d-withheld-once".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(first.latest_sort_order),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-observer".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await
        .0
        .data
        .unwrap();
        assert!(second.timed_out);
        assert_eq!(
            second.withheld_by_routing, 0,
            "reported once, tied to the response that advanced the cursor — not re-counted, not lost"
        );
    }

    #[tokio::test]
    async fn wait_for_peer_times_out_with_no_messages() {
        let state = make_state_with_disc("d-wait-3").await;
        let resp = wait_for_peer(
            State(state),
            Path("d-wait-3".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(2),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.unwrap();
        assert!(data.timed_out);
        assert_eq!(data.messages.len(), 0);
        assert_eq!(data.latest_sort_order, 0);
    }

    // ─── KT-198 DoD 1 — a silent room produces zero LLM turns ────────────

    /// The release gate's headline property, asserted field by field.
    ///
    /// "Zero LLM turns" is not about the wait itself — it is about what the wait
    /// HANDS BACK. Anything in that response reaches a CLI as something it has to
    /// answer, and answering is the turn. So a silent room must return a response
    /// with nothing actionable in it, and the check has to be exhaustive: a single
    /// field that filled itself on an idle poll would put every waiting agent back
    /// in the loop, which is exactly the leak KT-189 closed.
    #[tokio::test]
    async fn a_silent_room_hands_an_agent_nothing_to_answer() {
        let state = make_state_with_disc("d-silent").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-silent",
                    "ClaudeCode",
                    Some("cli-silent"),
                    "peer",
                )?;
                // Telemetry present and HEALTHY. Without it `assess_session`
                // returns nothing at all, and the assertion below would hold for
                // the wrong reason — verified by a control that removed the
                // actionability filter and left the test green.
                crate::db::cli_telemetry::upsert(
                    conn,
                    &crate::db::cli_telemetry::CliSessionTelemetry {
                        cli_session_pk: pk,
                        vendor: "claude-code".into(),
                        provenance: "test".into(),
                        input_tokens: Some(1_000),
                        cache_creation_tokens: Some(0),
                        cache_read_tokens: Some(0),
                        output_tokens: Some(500),
                        measured_responses: Some(2),
                        models_json: None,
                        window_start: None,
                        window_end: None,
                        vendor_cost_usd: None,
                        read_offset: 0,
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    },
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state),
            Path("d-silent".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(2),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-silent".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.expect("no response");

        assert!(data.timed_out, "a silent room did not time out");
        assert!(data.messages.is_empty(), "a silent room produced messages");
        // Awareness: nothing offered, nothing omitted, no cursor moved. An offer
        // here is a prompt.
        assert_eq!(data.awareness_omitted, 0);
        assert_eq!(data.awareness_delivered_upto, None);
        assert_eq!(data.awareness_stalled_offers, 0);
        // The quiet-timeout return hard-codes this to None: a status block on
        // every empty poll would wake the model for context alone. Verified from
        // the other side by `an_unhealthy_session_is_told_when_a_turn_is_happening_anyway`,
        // which shows the field is not simply never populated.
        assert!(
            data.session_budget.is_none(),
            "a budget assessment was attached to an idle poll: {:?}",
            data.session_budget
        );
        assert_eq!(data.latest_sort_order, 0);
    }

    /// The positive half of the budget rule: an unhealthy session IS told — on the
    /// delivery path, where a turn is happening anyway.
    ///
    /// I first wrote this test asserting the budget arrives on an IDLE poll, and it
    /// failed. The handler hard-codes `session_budget: None` on the quiet-timeout
    /// return, with a comment saying why: a status block on every empty poll would
    /// wake the model for context alone, which is the leak this release closes. So
    /// the design is the opposite of what I assumed, and the test is what was
    /// wrong. Recorded here because the silent-room assertion above holds because
    /// of THAT hard-coded None, not because of the actionability filter.
    #[tokio::test]
    async fn an_unhealthy_session_is_told_when_a_turn_is_happening_anyway() {
        let state = make_state_with_disc("d-hot").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-hot",
                    "ClaudeCode",
                    Some("cli-hot"),
                    "peer",
                )?;
                make_execution_room(conn, "d-hot", pk)?;
                crate::db::cli_telemetry::upsert(
                    conn,
                    &crate::db::cli_telemetry::CliSessionTelemetry {
                        cli_session_pk: pk,
                        vendor: "claude-code".into(),
                        provenance: "test".into(),
                        // Far past any sane budget: this session needs rotating.
                        input_tokens: Some(4_000_000_000),
                        cache_creation_tokens: Some(0),
                        cache_read_tokens: Some(0),
                        output_tokens: Some(0),
                        measured_responses: Some(9_000),
                        models_json: None,
                        window_start: None,
                        window_end: None,
                        vendor_cost_usd: None,
                        read_offset: 0,
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    },
                )?;
                // A turn TARGETED at this CLI, so the wait returns on the delivery
                // path. An untargeted user turn is awareness, not a wake — it would
                // leave this test on the quiet-timeout path and prove nothing.
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, timestamp, sort_order,
                         target_agent
                     ) VALUES ('m-hot', 'd-hot', 'User', 'hello', ?1, 1, 'ClaudeCode')",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES ('m-hot', 'cli', 'ClaudeCode', ?1, 0)",
                    [pk],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state),
            Path("d-hot".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(2),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-hot".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.expect("no response");
        assert!(!data.timed_out, "expected the delivery path");
        assert!(
            data.session_budget.is_some(),
            "a session far past its budget was not told, on a turn it was already taking"
        );
    }

    /// And a HEALTHY session gets no field, on that same delivery path.
    ///
    /// This is what makes the field mean something: attached always, it becomes a
    /// block every wake carries and nobody reads.
    #[tokio::test]
    async fn a_healthy_session_gets_no_budget_block_even_on_a_delivery() {
        let state = make_state_with_disc("d-cool").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-cool",
                    "ClaudeCode",
                    Some("cli-cool"),
                    "peer",
                )?;
                crate::db::cli_telemetry::upsert(
                    conn,
                    &crate::db::cli_telemetry::CliSessionTelemetry {
                        cli_session_pk: pk,
                        vendor: "claude-code".into(),
                        provenance: "test".into(),
                        input_tokens: Some(1_000),
                        cache_creation_tokens: Some(0),
                        cache_read_tokens: Some(0),
                        output_tokens: Some(500),
                        measured_responses: Some(2),
                        models_json: None,
                        window_start: None,
                        window_end: None,
                        vendor_cost_usd: None,
                        read_offset: 0,
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    },
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, content, timestamp, sort_order,
                         target_agent
                     ) VALUES ('m-cool', 'd-cool', 'User', 'hello', ?1, 1, 'ClaudeCode')",
                    rusqlite::params![now],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES ('m-cool', 'cli', 'ClaudeCode', ?1, 0)",
                    [pk],
                )?;
                Ok(pk)
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state),
            Path("d-cool".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(2),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("cli-cool".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.expect("no response");
        assert!(!data.timed_out, "expected the delivery path");
        assert!(
            data.session_budget.is_none(),
            "a healthy session was handed a budget block: {:?}",
            data.session_budget
        );
    }

    /// The negative half: the same wait DOES deliver when there is something to
    /// deliver. Without this, the test above would pass on a wait that never
    /// returns anything at all.
    #[tokio::test]
    async fn the_same_wait_still_delivers_when_the_room_is_not_silent() {
        let state = make_state_with_disc("d-not-silent").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp,
                         sort_order, tokens_used)
                     VALUES ('m-1', 'd-not-silent', 'User', 'hello', ?1, 1, 0)",
                    rusqlite::params![now],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state),
            Path("d-not-silent".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(2),
                exclude_agent_type: None,
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.expect("no response");
        assert!(!data.timed_out);
        assert_eq!(data.messages.len(), 1, "the wait delivered nothing at all");
    }

    // ─── KT-114 — late capture of the native resume id on the idle wait ──

    #[tokio::test]
    async fn wait_for_peer_persists_a_late_conversation_id_on_the_live_session() {
        let state = make_state_with_disc("d-wait-late-cid").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-wait-late-cid",
                    "Codex",
                    Some("codex-late"),
                    "peer",
                )
            })
            .await
            .unwrap();

        let wait = |cid: Option<&str>| {
            let state = state.clone();
            let cid = cid.map(str::to_string);
            async move {
                wait_for_peer(
                    State(state),
                    Path("d-wait-late-cid".to_string()),
                    Query(WaitForPeerQuery {
                        since_sort_order: Some(0),
                        timeout_secs: Some(1),
                        exclude_agent_type: Some("Codex".to_string()),
                        session_id: Some("codex-late".to_string()),
                        conversation_id: cid,
                        ack_awareness_upto: None,
                    }),
                )
                .await
            }
        };
        let stored = |state: &AppState| {
            let state = state.clone();
            async move {
                state
                    .db
                    .with_conn(|conn| {
                        crate::db::discussion_sessions::list_sessions(
                            conn,
                            "d-wait-late-cid",
                            false,
                        )
                    })
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|s| s.session_id.as_deref() == Some("codex-late"))
                    .and_then(|s| s.conversation_id)
            }
        };

        // A fresh session joins with nothing to declare.
        let _ = wait(None).await;
        assert_eq!(stored(&state).await, None);

        // The bridge resolves the id later and piggybacks it on the idle poll.
        let _ = wait(Some("019fad80-1c9a-7333-96b1-c06804f91641")).await;
        assert_eq!(
            stored(&state).await.as_deref(),
            Some("019fad80-1c9a-7333-96b1-c06804f91641"),
            "the Resume button depends on this row being filled late"
        );

        // A malformed value is dropped, never stored: Kronn does not invent
        // a resumable identity out of a corrupted parameter.
        let _ = wait(Some("not-a-uuid")).await;
        assert_eq!(
            stored(&state).await.as_deref(),
            Some("019fad80-1c9a-7333-96b1-c06804f91641"),
        );
    }

    // ─── 0.8.12 PR B — presence phase 1 (server-derived activity) ────

    async fn activity_of(state: &AppState, disc_id: &str, agent: &str) -> Option<String> {
        let did = disc_id.to_string();
        let ag = agent.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::discussion_sessions::list_sessions(conn, &did, false))
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.agent_type == ag)
            .and_then(|s| s.activity)
    }

    #[tokio::test]
    async fn wait_entry_sets_listening_and_empty_timeout_never_sets_reading() {
        let state = make_state_with_disc("d-act-1").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-act-1",
                    "ClaudeCode",
                    "s-act",
                )
                .map(|_| ())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state.clone()),
            Path("d-act-1".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("s-act".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.unwrap();
        assert!(data.timed_out);
        // Presence-gap fix: an EMPTY timeout now transitions listening →
        // `waiting` (dormant during the pacing pause), never a fake
        // `reading`.
        assert_eq!(
            activity_of(&state, "d-act-1", "ClaudeCode")
                .await
                .as_deref(),
            Some("waiting"),
            "empty timeout sets waiting (dormant), never a fake 'reading'",
        );
        // `next_poll_at` must be a parseable RFC3339 instant, in the future,
        // and bounded by the pacing delay (not an arbitrary far-off time).
        let npa = data.next_poll_at.expect("timeout hands back next_poll_at");
        let npa = chrono::DateTime::parse_from_rfc3339(&npa)
            .expect("next_poll_at is valid RFC3339")
            .with_timezone(&chrono::Utc);
        let ahead = (npa - chrono::Utc::now()).num_seconds();
        let max_delay = data.pacing.next_delay_seconds as i64;
        assert!(
            ahead > 0 && ahead <= max_delay + 2,
            "next_poll_at must be ~now + pacing delay ({max_delay}s), got {ahead}s ahead",
        );
    }

    // ─── KT-374 — the peek: look once, answer now, promise nothing ───

    #[tokio::test]
    async fn a_peek_answers_immediately_instead_of_paying_the_one_second_floor() {
        // The whole point of the peek is that the bridge can afford to run it
        // on the return of tools that have nothing to do with the room. A
        // floor of one second per quiet call would tax exactly the common
        // case, so the cost is asserted here rather than assumed.
        let state = make_state_with_disc("d-peek-fast").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-peek-fast",
                    "ClaudeCode",
                    "s-peek",
                )
                .map(|_| ())
            })
            .await
            .unwrap();

        let started = std::time::Instant::now();
        let resp = wait_for_peer(
            State(state.clone()),
            Path("d-peek-fast".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(0),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("s-peek".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let elapsed = started.elapsed();

        let data = resp.0.data.unwrap();
        assert!(data.timed_out, "a quiet peek returns quiet, not an error");
        assert!(
            data.messages.is_empty(),
            "nothing was posted, so nothing is delivered",
        );
        assert!(
            elapsed < std::time::Duration::from_millis(WAIT_POLL_INTERVAL_MS),
            "a peek must not sleep a poll interval; took {elapsed:?}",
        );
    }

    #[tokio::test]
    async fn a_peek_leaves_presence_exactly_as_it_found_it() {
        // A peek proves the process is alive; it does NOT mean the agent is
        // blocked waiting for you, nor that it will poll again at some
        // instant. Writing either would make the participants surface more
        // flattering than the truth for an agent that merely called an
        // unrelated tool.
        let state = make_state_with_disc("d-peek-presence").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-peek-presence",
                    "ClaudeCode",
                    "s-peek-p",
                )
                .map(|_| ())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state.clone()),
            Path("d-peek-presence".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(0),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("s-peek-p".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.unwrap();

        assert!(
            activity_of(&state, "d-peek-presence", "ClaudeCode")
                .await
                .is_none(),
            "a peek claims neither 'listening' nor 'waiting'",
        );
        assert!(
            data.next_poll_at.is_none(),
            "a peek announces no next poll, because it promises no return",
        );

        // A real wait, on the same session, still does its job: the peek
        // narrowed nothing beyond itself.
        let resp = wait_for_peer(
            State(state.clone()),
            Path("d-peek-presence".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("s-peek-p".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        assert!(resp.0.data.unwrap().timed_out);
        assert_eq!(
            activity_of(&state, "d-peek-presence", "ClaudeCode")
                .await
                .as_deref(),
            Some("waiting"),
            "a genuine wait still records presence the way it always did",
        );
    }

    #[tokio::test]
    async fn a_peek_still_delivers_what_is_actually_waiting() {
        // Cheap must not mean blind: the peek is the mechanism KT-374 relies
        // on to show an absorbed agent that a peer spoke, so it has to return
        // the message, not merely a count.
        //
        // The peer turn is ADDRESSED to this session, which is the scenario
        // the ticket is about — a peer announcing a scope at someone. An
        // untargeted turn is awareness by design and deliberately does not
        // wake anyone, so using one here would have tested the wrong thing.
        let state = make_state_with_disc("d-peek-sees").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-peek-sees",
                    "ClaudeCode",
                    "s-peek-s",
                )?;
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp,
                         sort_order, target_agent)
                     VALUES ('m-peek', 'd-peek-sees', 'Agent', 'je reprends KT-320',
                             'Codex', datetime('now'), 1, 'ClaudeCode')",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO message_targets (
                         message_id, target_kind, agent_type, cli_session_id, position
                     ) VALUES ('m-peek', 'cli', 'ClaudeCode', ?1, 0)",
                    [pk],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state.clone()),
            Path("d-peek-sees".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(0),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("s-peek-s".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.unwrap();
        assert!(!data.timed_out, "a peek that finds a message is not quiet");
        assert_eq!(data.messages.len(), 1);
        assert_eq!(data.messages[0].content, "je reprends KT-320");
        assert!(
            data.messages[0].addressed_to_caller,
            "the bridge marks this louder than ambient traffic, so the flag must survive",
        );
    }

    #[tokio::test]
    async fn waiting_activity_expires_on_its_own() {
        // Honest expiry: a `waiting` placeholder past its TTL reads back as
        // None (read-side expiry, no reaper) — a dead process does not stay
        // "dormant" forever.
        let state = make_state_with_disc("d-wait-exp").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-wait-exp",
                    "ClaudeCode",
                    "s-we",
                )?;
                // TTL already elapsed (negative) → immediately expired.
                crate::db::discussion_sessions::set_session_activity(
                    conn,
                    "d-wait-exp",
                    "ClaudeCode",
                    Some("s-we"),
                    "waiting",
                    -1,
                )
            })
            .await
            .unwrap();
        assert!(
            activity_of(&state, "d-wait-exp", "ClaudeCode")
                .await
                .is_none(),
            "an expired waiting placeholder must read back as None",
        );
    }

    #[tokio::test]
    async fn wait_without_session_id_cannot_refresh_presence() {
        let state = make_state_with_disc("d-no-session").await;
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-no-session",
                    "ClaudeCode",
                    "s-current",
                )?;
                conn.execute(
                    "UPDATE discussion_sessions SET last_seen = '2000-01-01T00:00:00Z'\
                     WHERE disc_id = 'd-no-session'",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES ('m-no-session', 'd-no-session', 'Agent', 'peer msg',
                             'Codex', datetime('now'), 1)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = wait_for_peer(
            State(state.clone()),
            Path("d-no-session".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(1),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: None,
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        assert!(!response.0.data.unwrap().timed_out);

        let session = state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::list_sessions(conn, "d-no-session", false)
            })
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(session.last_seen.as_deref(), Some("2000-01-01T00:00:00Z"));
        assert!(session.activity.is_none());
    }

    // The real disc_append→clear path is regression-tested in
    // disc_source.rs (`append_clears_the_activity_placeholder`); here we
    // only assert the DB-level clear this handler module relies on.
    #[tokio::test]
    async fn wait_delivery_flips_to_reading_and_clear_removes_it() {
        let state = make_state_with_disc("d-act-2").await;
        state
            .db
            .with_conn(|conn| {
                let pk = crate::db::discussion_sessions::join_disc_session(
                    conn,
                    "d-act-2",
                    "ClaudeCode",
                    "s-act2",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages
                        (id, discussion_id, role, content, agent_type, timestamp, sort_order)
                     VALUES ('m-peer', 'd-act-2', 'Agent', 'peer msg', 'Codex', ?1, 5)",
                    rusqlite::params![now],
                )?;
                // KT-189: only a turn addressed to this exact CLI wakes it.
                crate::db::discussions::replace_message_targets(
                    conn,
                    "m-peer",
                    &[crate::models::MessageTarget::cli(
                        crate::models::AgentType::ClaudeCode,
                        pk,
                    )],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let resp = wait_for_peer(
            State(state.clone()),
            Path("d-act-2".to_string()),
            Query(WaitForPeerQuery {
                since_sort_order: Some(0),
                timeout_secs: Some(5),
                exclude_agent_type: Some("ClaudeCode".to_string()),
                session_id: Some("s-act2".to_string()),
                conversation_id: None,
                ack_awareness_upto: None,
            }),
        )
        .await;
        let data = resp.0.data.unwrap();
        assert!(!data.timed_out && data.messages.len() == 1);
        assert!(
            data.next_poll_at.is_none(),
            "a delivery replies now, not after a pause — no next_poll_at",
        );
        let wire = serde_json::to_value(&data).expect("wait response serializes");
        assert!(
            wire.get("next_poll_at").is_some() && wire["next_poll_at"].is_null(),
            "the non-optional TypeScript field must be serialized as null, never omitted",
        );
        assert_eq!(
            activity_of(&state, "d-act-2", "ClaudeCode")
                .await
                .as_deref(),
            Some("reading"),
            "a delivering wait flips the placeholder to reading",
        );

        // The agent replies → placeholder vanishes with the message.
        state
            .db
            .with_conn(|conn| {
                crate::db::discussion_sessions::clear_session_activity(
                    conn,
                    "d-act-2",
                    "ClaudeCode",
                    Some("s-act2"),
                )
            })
            .await
            .unwrap();
        assert!(activity_of(&state, "d-act-2", "ClaudeCode").await.is_none());
    }

    #[test]
    fn wait_for_peer_timeout_clamp_constants() {
        // We can't realistically exercise the clamp end-to-end in a unit test
        // without fake time (tokio test-util isn't on). This locks the
        // constants instead — the test fails fast if someone changes them in a
        // way that violates the contract.
        assert_eq!(WAIT_TIMEOUT_DEFAULT_SECS, 60);
        // KT-43 — raised from 90 s: each returned wait is a window where the
        // agent has its turn back and may not loop again. Must stay under the
        // MCP bridge's 180 s HTTP client timeout, or a normal long wait would
        // surface as a transport error instead of `timed_out`.
        assert_eq!(WAIT_TIMEOUT_MAX_SECS, 170);
        assert_eq!(WAIT_POLL_INTERVAL_MS, 1000);
        // Default is within the [1, MAX] clamp range.
        const {
            assert!(
                WAIT_TIMEOUT_MAX_SECS < 180,
                "the bridge reads this response with a 180 s client timeout"
            );
            assert!(
                WAIT_TIMEOUT_DEFAULT_SECS >= 1
                    && WAIT_TIMEOUT_DEFAULT_SECS <= WAIT_TIMEOUT_MAX_SECS
            )
        };
    }

    // ─── list_participants — header rendering source ────────────

    #[tokio::test]
    async fn list_participants_returns_empty_for_disc_with_no_sessions() {
        // A disc created via the disc-first flow (no agent launched)
        // has zero `discussion_sessions` rows. The header must render
        // an empty list, not error out.
        let state = make_state_with_disc("d-empty").await;
        let resp = list_participants(State(state), Path("d-empty".to_string())).await;
        assert!(resp.0.success);
        assert_eq!(resp.0.data.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn list_participants_includes_active_peers_after_join() {
        // After a peer joins via token, they appear in the participants
        // list with role='peer' + status='active'. End-to-end through
        // invite → join → list.
        let state = make_state_with_disc("d-active").await;
        let invite = invite_peer(State(state.clone()), Path("d-active".to_string())).await;
        let token = invite.0.data.unwrap().token;
        let _ = peer_join(
            State(state.clone()),
            Json(PeerJoinRequest {
                token,
                agent_type: "Codex".into(),
                session_id: "sess-X".into(),
                model: None,
                conversation_id: None,
            }),
        )
        .await;

        let resp = list_participants(State(state), Path("d-active".to_string())).await;
        let participants = resp.0.data.unwrap();
        assert_eq!(participants.len(), 1);
        assert_eq!(participants[0].agent_type, "Codex");
        assert_eq!(participants[0].role, "peer");
        assert_eq!(participants[0].status, "active");
    }

    #[tokio::test]
    async fn invite_peer_each_call_yields_distinct_token() {
        // Two invites = two tokens, both valid until consumed/expired.
        // Lets the user invite N peers without juggling a shared code.
        let state = make_state_with_disc("d-multi").await;
        let r1 = invite_peer(State(state.clone()), Path("d-multi".to_string())).await;
        let r2 = invite_peer(State(state), Path("d-multi".to_string())).await;
        let t1 = r1.0.data.unwrap().token;
        let t2 = r2.0.data.unwrap().token;
        assert_ne!(t1, t2, "every invite must generate a fresh token");
    }

    /// The two failure modes reported live: an agent that joins without reading
    /// the shared plan (and asks the human to re-explain the state), and one that
    /// joins, posts once, then goes quiet — which the human reads as "it left".
    /// The join protocol must spell both out, so assert on it rather than trust
    /// that a future edit keeps them.
    #[test]
    fn join_protocol_demands_reading_the_plan_and_staying() {
        let steps = join_next_steps("d-1", "Room", 2, Some("@claude-cli-2"));
        // KT-247 — the agent must be told its own room identity up front.
        assert!(
            steps.contains("@claude-cli-2") && steps.contains("YOUR ROOM IDENTITY"),
            "join protocol must state the agent's own durable alias"
        );

        // Read the plan, and know the tasks are writable.
        assert!(steps.contains("plan_get"), "must point at the shared plan");
        assert!(steps.contains("task_list"), "must point at the backlog");
        for tool in [
            "task_create",
            "task_update",
            "task_update_dod",
            "task_add_blocker",
            "task_remove_blocker",
        ] {
            assert!(steps.contains(tool), "must state that {tool} is allowed");
        }
        assert!(
            steps.contains("kronn-internal"),
            "must say the whole MCP surface is available, not only disc_* tools",
        );
        for contract in [
            "`mermaid`",
            "`kronn-doc-preview`",
            "`kronn-doc-data`",
            "CSV/XLSX/PPTX",
            "plain `html` fence is only code",
        ] {
            assert!(
                steps.contains(contract),
                "joined CLI must know the room rendering contract {contract}",
            );
        }
        assert!(
            steps.contains("materially changes") && steps.contains("unchanged tasks"),
            "plan maintenance must be event-driven, never a noisy no-op rewrite",
        );
        assert!(
            steps.contains("clear, actionable")
                && steps.contains("no matching planned task")
                && steps.contains("equivalent task")
                && steps.contains("task_create"),
            "clear unplanned user requests must be duplicate-checked before task creation",
        );
        assert!(
            steps.contains("kronn-plan-action")
                && steps.contains("ambiguous")
                && steps.contains("do not create or delegate"),
            "ambiguous requests must remain human-gated",
        );
        for contract in [
            "PARALLEL LANES",
            "CAN and MUST be launched simultaneously",
            "one readable `disc_append` allocation",
            "every lane's task, worker, scope",
            "files, dependencies, or unresolved decisions",
            "Refuse parallelism",
            "Respect the available worker capacity",
            "do not wait for one ready lane to finish before launching another ready lane",
            "two independent ready tasks use two separate prepare/launch pairs",
            "agent_list",
            "task_exec_prepare",
            "task_exec_launch",
            "selected worker is available",
            "preflight is launchable",
            "task_exec_review",
            "Never invent a child room",
            "duplicate execution",
            "task_exec_status",
        ] {
            assert!(
                steps.contains(contract),
                "join protocol must state the delegated dogfood contract {contract}",
            );
        }
        assert!(
            steps.contains("plan_snapshot") && steps.contains("reconnect the Kronn MCP"),
            "a stale MCP tool catalogue needs an explicit read-only fallback",
        );
        // KT-76 — an agent that asks the human for a fresh token after every
        // reload is the symptom this protocol has to kill.
        assert!(
            steps.contains("disc_find_by_session")
                && steps.contains("session_bound")
                && steps.contains("DO NOT ASK FOR A NEW TOKEN"),
            "reconnection must be described as already handled by the session link",
        );
        assert!(
            steps.contains("BEFORE THE FIRST SUBSTANTIVE ACTION")
                && steps.contains("task / scope / next action")
                && steps.contains("disc_append"),
            "the room must see the agent's intent before implementation starts",
        );

        // Stay and follow: the loop, the "a timeout is not the end" rule, and the
        // explicit ban on going quiet after a summary.
        assert!(steps.contains("disc_wait_for_peer"));
        assert!(steps.contains("timed_out"));
        assert!(
            steps.contains("JOINING IS NOT THE TASK"),
            "joining must not read as the job being done",
        );
        assert!(
            steps.contains("indistinguishable from having left"),
            "must state why silence is not acceptable",
        );
    }

    /// KT-1329 — a joined CLI that never learns the card asks the human in
    /// prose, which the room cannot track or resume.
    #[test]
    fn join_protocol_teaches_the_human_decision_card() {
        let steps = join_next_steps("d-1", "Room", 2, None);
        for needle in [
            "HUMAN DECISION",
            "`kronn-question` fence",
            "\"version\":1",
            "\"key\":\"stable-key\"",
            "disc_question_list({key})",
            "only the human answers",
        ] {
            assert!(steps.contains(needle), "join protocol must carry {needle}");
        }
    }

    #[test]
    fn join_protocol_requires_two_independent_lanes_to_launch_in_parallel() {
        let steps = join_next_steps("d-1", "Room", 2, None);

        assert!(
            steps.contains("no overlapping files, dependencies, or unresolved decisions")
                && steps.contains("MUST be launched simultaneously"),
            "only independent lanes may launch in parallel",
        );
        assert!(
            steps.contains("two independent ready tasks use two separate prepare/launch pairs")
                && steps.contains(
                    "do not wait for one ready lane to finish before launching another ready lane"
                ),
            "two ready lanes must launch independently rather than sequentially",
        );
        assert!(
            steps.contains("each keeps its own `task_exec_status` and `task_exec_review`"),
            "each parallel lane must retain its own durable execution lifecycle",
        );
    }

    #[test]
    fn join_protocol_reads_plan_before_substantive_first_reply() {
        let steps = join_next_steps("d-1", "Room", 2, None);
        let plan = steps.find("Call `plan_get`").unwrap_or(usize::MAX);
        let first_reply = steps.find("substantive first reply").unwrap();
        assert!(
            plan < first_reply,
            "load existing work before choosing the first reply"
        );
    }

    #[test]
    fn join_protocol_does_not_put_unbounded_wait_before_ready_work() {
        let steps = join_next_steps("d-1", "Room", 2, None);
        let work_loop = steps.split("STEP 5").nth(1).unwrap();
        let bounded_check = work_loop.find("disc_wait_for_peer({max_total_secs: 20})");
        let idle_wait = work_loop.find("disc_wait_for_peer()").unwrap();
        assert!(bounded_check.is_some_and(|index| index < idle_wait));
        assert!(work_loop.contains("no actionable work or execution to follow"));
        assert!(work_loop.contains("task_exec_status"));
    }

    #[test]
    fn join_protocol_reports_each_step_and_preserves_wait_ownership() {
        let steps = join_next_steps("d-1", "Room", 2, None);
        let work_loop = steps.split("STEP 5").nth(1).unwrap();
        for contract in [
            "Before each bounded step",
            "parent room",
            "attention_required",
            "not a read",
            "open_addressed",
            "awareness",
            "reply_to_message_id",
            "background",
            "do NOT start another",
            "interruption",
            "not an instruction to leave",
            "durable read cursor",
        ] {
            assert!(
                work_loop.contains(contract),
                "missing room work contract: {contract}"
            );
        }
    }

    #[test]
    fn join_protocol_reports_the_room_it_joined() {
        let steps = join_next_steps("disc-42", "Kronn 0.9.2", 3, None);
        // Unknown/absent alias must simply omit the identity line, not guess one.
        assert!(!steps.contains("YOUR ROOM IDENTITY"));
        assert!(steps.contains("disc-42"));
        assert!(steps.contains("Kronn 0.9.2"));
        assert!(steps.contains("3 active participant(s)"));
    }
}
