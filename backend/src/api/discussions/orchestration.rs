// `POST /api/discussions/:id/orchestrate` — multi-agent debate handler.
// Runs N agents in turn over `max_rounds`, with a synthesis pass
// between rounds, then a final "agreement" message. Each agent reads
// the entire transcript so far (the protocol prompt is pinned, older
// messages get summary-cached when the budget tightens). Plus
// `maybe_generate_summary` (the eco helper that runs after every
// agent reply when message_count crosses the threshold) and
// `detect_agent_error_hint` (UX helper, inspects raw subprocess
// output to surface MCP/auth/rate-limit/network failures).

use std::convert::Infallible;

use axum::{
    extract::{Path, State},
    response::sse::{Event, Sse},
    Json,
};
use chrono::Utc;
use uuid::Uuid;

use crate::agents::runner;
use crate::models::*;
use crate::AppState;

use super::start_refusal::LevelRefusal;
use super::streaming::{run_agent_collect, run_agent_streaming, AgentStreamMeta};
use super::{configured_agent_global_timeout, AgentStreamEvent, SseStream};
use crate::api::disc_helpers::{agent_display_name, auth_mode_for};
use crate::api::disc_prompts::{
    build_orchestration_prompt, build_synthesis_prompt, OrchestrationContext,
};

/// `connection_id` disambiguates between named HTTP connections that share
/// `AgentType::Custom` — matching by `agent_type` alone would pick whichever
/// Custom target happens to be first when a discussion carries more than one
/// (KT-545 DoD #4).
fn target_tier(
    agent: &AgentType,
    connection_id: Option<&str>,
    targets: &[MessageTarget],
    fallback: ModelTier,
) -> ModelTier {
    targets
        .iter()
        .find(|target| {
            target.kind != MessageTargetKind::Cli
                && target.agent_type == *agent
                && target.connection_id.as_deref() == connection_id
        })
        .and_then(|target| target.tier)
        .unwrap_or(fallback)
}

fn primary_connection_id(
    discussion_connection_id: Option<&str>,
    requested_participants: &[OrchestrationParticipant],
    primary_agent_type: &AgentType,
) -> Option<String> {
    discussion_connection_id.map(str::to_string).or_else(|| {
        requested_participants
            .iter()
            .find(|participant| participant.agent_type == *primary_agent_type)
            .and_then(|participant| participant.connection_id.clone())
    })
}

use crate::api::disc_introspection::checked_launch_connection;

async fn unavailable_local_participants_with<Detect, DetectFuture>(
    participants: &[OrchestrationParticipant],
    detect: Detect,
) -> Vec<String>
where
    Detect: FnOnce() -> DetectFuture,
    DetectFuture: std::future::Future<Output = Vec<crate::models::AgentDetection>>,
{
    if participants
        .iter()
        .all(|participant| participant.connection_id.is_some())
    {
        return Vec::new();
    }
    let detections = detect().await;
    let usable: Vec<AgentType> = detections
        .iter()
        .filter(|d| (d.installed || d.runtime_available) && d.enabled)
        .map(|d| d.agent_type.clone())
        .collect();
    participants
        .iter()
        // A validated named HTTP connection is itself the runtime. Only
        // participants without one need a locally runnable agent binary.
        .filter(|participant| participant.connection_id.is_none())
        .map(|participant| &participant.agent_type)
        .filter(|agent| {
            !usable
                .iter()
                .any(|usable| std::mem::discriminant(usable) == std::mem::discriminant(*agent))
        })
        .map(|agent| format!("{:?}", agent))
        .collect()
}

fn tier_label(tier: ModelTier) -> &'static str {
    match tier {
        ModelTier::Economy => "economy",
        ModelTier::Default => "default",
        ModelTier::Reasoning => "reasoning",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpawnToolPolicy {
    AgentWork,
    ToolFreeSummary,
}

fn spawn_uses_native_tools(policy: SpawnToolPolicy, agent: &AgentType) -> bool {
    policy == SpawnToolPolicy::AgentWork && runner::is_http_chat_agent(agent)
}

pub async fn orchestrate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<OrchestrationRequest>,
) -> Sse<SseStream> {
    let requested_participants = req.agents;
    let max_rounds = req.max_rounds.unwrap_or(3).min(3);
    let req_skill_ids = req.skill_ids;
    let req_directive_ids = req.directive_ids;
    let req_profile_ids = req.profile_ids;

    if requested_participants.len() < 2 {
        let stream: SseStream = Box::pin(futures::stream::once(async {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data("{\"error\":\"At least 2 agents required\"}"),
            )
        }));
        return Sse::new(stream);
    }

    // Extract discussion info from DB
    let disc = state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| crate::db::discussions::get_discussion(conn, &did)
        })
        .await
        .ok()
        .flatten();

    if disc.is_none() {
        let stream: SseStream = Box::pin(futures::stream::once(async {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data("{\"error\":\"Discussion not found\"}"),
            )
        }));
        return Sse::new(stream);
    }

    let disc = match disc {
        Some(d) => d,
        None => {
            let stream: SseStream = Box::pin(futures::stream::once(async {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("error")
                        .data(serde_json::json!({ "error": "Discussion not found" }).to_string()),
                )
            }));
            return Sse::new(stream);
        }
    };
    let orch_workspace_path = disc.workspace_path.clone();
    // KT-398 — a worker running in its own execution room gets a narrowed tool
    // catalogue. Resolved once here because the catalogue is built synchronously
    // and only the durable lineage can answer. Unreadable lineage keeps the full
    // catalogue: losing a tool is worse than offering one too many.
    let is_worker_room = {
        let room = id.clone();
        state
            .db
            .with_conn(move |conn| {
                crate::db::orchestration::discussion_is_execution_room(conn, &room)
            })
            .await
            .unwrap_or(false)
    };
    let original_question = disc
        .messages
        .iter()
        .rev()
        .find(|m| matches!(m.role, MessageRole::User))
        .map(|m| m.content.clone())
        .unwrap_or_default();
    // Build raw conversation context (all messages except the last user message being debated)
    // This will be summarized by the primary agent before injection into the debate.
    let prior_msgs_for_context: Vec<_> = {
        let msgs = &disc.messages;
        let last_user_idx = msgs
            .iter()
            .rposition(|m| matches!(m.role, MessageRole::User));
        match last_user_idx {
            Some(idx) => msgs[..idx].to_vec(),
            None => vec![],
        }
    };
    let raw_conv_context = build_debate_context(&prior_msgs_for_context);
    let disc_language = disc.language.clone();
    let disc_tier = disc.tier;
    let primary_agent_type = disc.agent.clone();
    let initial_message_id = disc
        .messages
        .iter()
        .rev()
        .find(|message| matches!(message.role, MessageRole::User))
        .map(|message| message.id.clone());
    let initial_targets = match initial_message_id.as_ref() {
        Some(message_id) => state
            .db
            .with_conn({
                let message_id = message_id.clone();
                move |conn| crate::db::discussions::list_message_targets(conn, &message_id)
            })
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };
    // Use skills from the orchestration request if provided, otherwise fall back to discussion skills
    let orch_skill_ids = if req_skill_ids.is_empty() {
        disc.skill_ids.clone()
    } else {
        req_skill_ids
    };
    // KT-923 — the skills only the project's repository holds, read from it now
    // (see `make_agent_stream`); what cannot be loaded is said in the debate's
    // opening system message.
    let orch_repository_skills = crate::core::repository_skills::repository_skills_for_discussion(
        &state.db,
        disc.project_id.as_deref(),
        &orch_skill_ids,
    )
    .await;
    let orch_repository_skills_notice = orch_repository_skills.notice();
    let orch_directive_ids = if req_directive_ids.is_empty() {
        disc.directive_ids.clone()
    } else {
        req_directive_ids
    };
    let orch_profile_ids = if req_profile_ids.is_empty() {
        disc.profile_ids.clone()
    } else {
        req_profile_ids
    };

    // Reorder participants: non-primary first, primary last. The primary's
    // own connection (if the discussion's primary agent is itself a named
    // Custom connection) is preserved rather than dropped by the re-append.
    let participants = {
        // The discussion's sticky connection is the primary agent's durable
        // target. A debate request cannot be allowed to replace it with a
        // same-type connection, because that would send summary/synthesis to
        // a different provider than ordinary discussion replies.
        let primary_connection_id = primary_connection_id(
            disc.connection_id.as_deref(),
            &requested_participants,
            &primary_agent_type,
        );
        let mut others: Vec<_> = requested_participants
            .into_iter()
            .filter(|p| p.agent_type != primary_agent_type)
            .collect();
        others.push(OrchestrationParticipant {
            agent_type: primary_agent_type.clone(),
            connection_id: primary_connection_id,
        });
        others
    };
    let agents: Vec<AgentType> = participants.iter().map(|p| p.agent_type.clone()).collect();
    let primary_connection_id = participants
        .last()
        .and_then(|participant| participant.connection_id.clone());
    let primary_tier = target_tier(
        &primary_agent_type,
        primary_connection_id.as_deref(),
        &initial_targets,
        disc_tier,
    );

    // KT-545 DoD #3/#4: refuse a Custom participant with no (or mismatched)
    // connection up front, before spawning any round — the same guard
    // Compare's judge/improve launch applies, so a debate never silently
    // dispatches to the wrong provider.
    for participant in &participants {
        if let Err(error) = crate::http_transport::validate_connection_target(
            &state,
            &participant.agent_type,
            participant.connection_id.as_deref(),
        )
        .await
        {
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("error")
                        .data(serde_json::json!({ "error": error }).to_string()),
                )
            }));
            return Sse::new(stream);
        }
    }

    let (
        tokens,
        model_tiers_config,
        http_endpoints,
        global_timeout,
        local_global_timeout,
        ollama_context_overrides,
    ) = {
        let config = state.config.read().await;
        (
            config.tokens.clone(),
            config.agents.model_tiers.clone(),
            crate::models::setup::HttpEndpoints::from_agents(&config.agents),
            configured_agent_global_timeout(config.server.agent_global_timeout_min),
            configured_agent_global_timeout(config.server.local_agent_global_timeout_min),
            config.server.ollama_context_overrides.clone(),
        )
    };

    // A native participant that is not enabled is refused before anything
    // is written or spawned (the runner refuses it too).
    if let Some(agent) = agents.iter().find(|agent| {
        runner::requires_explicit_full_access(agent)
            && !crate::core::config::saved_native_enabled(agent)
    }) {
        let error = runner::native_full_access_refusal_in(agent, &disc_language);
        let stream: SseStream = Box::pin(futures::stream::once(async move {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data(serde_json::json!({ "error": error }).to_string()),
            )
        }));
        return Sse::new(stream);
    }

    // Resolve the exact connection-backed model for every participant before
    // any orchestration state is written or a process is spawned. The regular
    // discussion path performs this catalog gate in `make_agent_stream`; this
    // direct multi-agent path must do the same so a known non-chat or
    // unavailable HTTP model never reaches an endpoint.
    for participant in &participants {
        let participant_tier = target_tier(
            &participant.agent_type,
            participant.connection_id.as_deref(),
            &initial_targets,
            disc_tier,
        );
        let connection = match participant.connection_id.as_deref() {
            Some(connection_id) => {
                let connection_id = connection_id.to_string();
                let lookup_id = connection_id.clone();
                match state
                    .db
                    .with_read_conn(move |conn| {
                        crate::db::external_api_connections::get(conn, &lookup_id)
                    })
                    .await
                {
                    Ok(Some(connection)) => Some(connection),
                    Ok(None) => {
                        let error =
                            format!("External API connection {connection_id} was not found");
                        let stream: SseStream = Box::pin(futures::stream::once(async move {
                            Ok::<_, Infallible>(
                                Event::default()
                                    .event("error")
                                    .data(serde_json::json!({ "error": error }).to_string()),
                            )
                        }));
                        return Sse::new(stream);
                    }
                    Err(error) => {
                        let error = error.to_string();
                        let stream: SseStream = Box::pin(futures::stream::once(async move {
                            Ok::<_, Infallible>(
                                Event::default()
                                    .event("error")
                                    .data(serde_json::json!({ "error": error }).to_string()),
                            )
                        }));
                        return Sse::new(stream);
                    }
                }
            }
            None => None,
        };
        let runtime_target_id = crate::core::model_catalog::launch_runtime_target_id(
            &state.db,
            connection.as_ref().map(|connection| connection.id.as_str()),
            &participant.agent_type,
        )
        .await;
        crate::core::uplink_state::refresh_stale_http_catalog(&state, &runtime_target_id).await;
        let model_override = connection.as_ref().and_then(|connection| {
            crate::http_transport::connection_tier_model(connection, participant_tier)
        });
        if let Err(failure) = crate::core::model_catalog::preflight_resolve(
            &state.db,
            Some(&runtime_target_id),
            participant.agent_type.clone(),
            participant_tier,
            model_override.as_deref(),
            Some(&model_tiers_config),
        )
        .await
        {
            let payload = serde_json::json!({
                "error": "model_catalog_preflight_failed",
                "preflight_failure": failure,
            });
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(Event::default().event("error").data(payload.to_string()))
            }));
            return Sse::new(stream);
        }
    }

    // Validate that every agent in the final list (including the
    // re-injected primary) is actually runnable. The frontend already
    // filters debate participants via `installedAgentsList`, but the
    // discussion's primary is pulled from the DB — if the user uninstalls
    // that agent between picking and launching, the orchestrate would fail
    // mid-debate with a confusing subprocess error instead of a clear
    // up-front message.
    {
        let missing = unavailable_local_participants_with(&participants, || async {
            crate::agents::detect_configured(&state.config).await
        })
        .await;
        if !missing.is_empty() {
            let msg = format!(
                "Agent(s) not installed or disabled: {}. Install or enable them in Settings › Agents and models before starting a debate.",
                missing.join(", ")
            );
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("error")
                        .data(serde_json::json!({ "error": msg }).to_string()),
                )
            }));
            return Sse::new(stream);
        }
    }

    let orch_project_id = disc.project_id.clone();
    let project_path = if let Some(ref pid) = disc.project_id {
        let pid = pid.clone();
        state
            .db
            .with_conn(move |conn| {
                let p = crate::db::projects::get_project(conn, &pid)?;
                Ok(p.map(|p| p.path).unwrap_or_default())
            })
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };

    // KT-2103 — a debate participant runs at the level its room turn would, read
    // again before each spawn (F7); the debate stops with the room's turn.
    let has_project = disc.project_id.is_some();
    let own_dir = has_project
        .then(|| {
            runner::resolve_agent_work_dir(orch_workspace_path.as_deref(), &project_path)
                .ok()
                .and_then(|dir| dir.canonicalize().ok())
        })
        .flatten();
    let own_overlaps = has_project
        && own_dir
            .as_deref()
            .is_none_or(crate::agents::read_only_repos::overlaps_protected_dir);
    // A work dir that does not resolve opens nothing: the runner refuses it.
    let over_kronn_data = own_overlaps && own_dir.is_some();
    // For general discussions (no project), write .mcp.json + build MCP context
    let global_mcp_context = if project_path.is_empty() {
        crate::api::disc_git::prepare_general_mcp(&state, &orch_workspace_path).await
    } else {
        None
    };

    let timeout_for_agent = move |agent: &AgentType| {
        if *agent == AgentType::Ollama {
            local_global_timeout
        } else {
            global_timeout
        }
    };

    // Update participants
    {
        let did = id.clone();
        let all_agents = agents.clone();
        let mut participants = disc.participants.clone();
        for a in &all_agents {
            if !participants.contains(a) {
                participants.push(a.clone());
            }
        }
        if let Err(e) = state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::update_discussion_participants(conn, &did, &participants)
            })
            .await
        {
            tracing::error!("Failed to update discussion participants: {e}");
        }
    }

    let disc_id = id.clone();

    let (tx, rx) = tokio::sync::mpsc::channel::<AgentStreamEvent>(128);

    // Spawn background task — always saves to DB even if client disconnects
    let semaphore = state.agent_semaphore.clone();
    tokio::spawn(async move {
        // Acquire semaphore permit — limits concurrent agent processes
        let _permit = match semaphore.acquire_owned().await {
            Ok(p) => p,
            Err(_) => {
                let _ = tx
                    .send(AgentStreamEvent::Error {
                        data: serde_json::json!({ "error": "Server shutting down" }),
                    })
                    .await;
                return;
            }
        };

        // KT-2103 (F7) — a stop of the room's turn (a lowered level, a switch
        // turned off) reaches the debate: its process is dropped, so killed.
        let debate_cancel = debate_cancel_guard(&state, &disc_id);
        let _debating = crate::AgentRuntimeGuard::insert(
            &state.agent_runtime_registry,
            super::messaging::debate_cancel_key(&disc_id),
        );

        // Helper macro to send events — silently drops if client disconnected
        macro_rules! emit {
            ($evt:expr) => {
                if !tx.is_closed() {
                    let _ = tx.send($evt).await;
                }
            };
        }

        let agent_names: Vec<String> = agents.iter().map(agent_display_name).collect();
        let mut sys_text = format!(
            "Mode orchestration active avec {}. Les agents vont debattre sur {} rounds maximum.",
            agent_names.join(", "),
            max_rounds
        );
        if let Some(notice) = orch_repository_skills_notice.as_ref() {
            sys_text = format!("{sys_text}\n\n{notice}");
        }
        emit!(AgentStreamEvent::System {
            data: serde_json::json!({ "text": sys_text, "agents": agent_names })
        });

        // Save system message
        {
            let msg = DiscussionMessage {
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
                content: sys_text.clone(),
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
            let did = disc_id.clone();
            if let Err(e) = state
                .db
                .with_conn(move |conn| crate::db::discussions::insert_message(conn, &did, &msg))
                .await
            {
                tracing::error!("Failed to save orchestration system message: {e}");
            }
        }

        // ── Summarize prior conversation via primary agent (if any) ──────────
        // A summary pass refused (KT-2451) starts on the last messages, as one
        // that fails to start.
        let summary_turn = if raw_conv_context.is_empty() {
            Ok((false, None))
        } else {
            debate_turn_access(
                &state,
                &id,
                &primary_agent_type,
                has_project,
                own_overlaps,
                over_kronn_data,
            )
            .await
        };
        let conv_context = if raw_conv_context.is_empty() {
            String::new()
        } else if summary_turn.is_err() {
            recent_context(&raw_conv_context)
        } else {
            let summary_prompt = match disc_language.as_str() {
                "fr" => format!(
                    "Resumez cette conversation en 3-5 phrases courtes, en conservant uniquement les decisions cles, \
                    les contraintes et le contexte necessaire pour repondre a la derniere question.\n\
                    Ne donnez PAS votre avis. Fournissez UNIQUEMENT le resume factuel.\n\
                    Repondez en francais.\n\n\
                    Conversation :\n{}",
                    raw_conv_context
                ),
                "es" => format!(
                    "Resume esta conversacion en 3-5 frases cortas, conservando solo las decisiones clave, \
                    las restricciones y el contexto necesario para responder a la ultima pregunta.\n\
                    NO des tu opinion. Proporciona UNICAMENTE el resumen factual.\n\
                    Responde en espanol.\n\n\
                    Conversacion:\n{}",
                    raw_conv_context
                ),
                _ => format!(
                    "Summarize this conversation in 3-5 short sentences, keeping only the key decisions, \
                    constraints and context needed to answer the latest question.\n\
                    Do NOT give your opinion. Provide ONLY the factual summary.\n\
                    Respond in English.\n\n\
                    Conversation:\n{}",
                    raw_conv_context
                ),
            };

            emit!(AgentStreamEvent::System {
                data: serde_json::json!({ "text": match disc_language.as_str() {
                    "fr" => "Resume de la conversation en cours...",
                    "es" => "Resumiendo la conversacion...",
                    _ => "Summarizing conversation...",
                }})
            });

            let (fa, summary_access) = summary_turn.unwrap_or_default();
            if debate_cancel.token.is_cancelled() {
                return;
            }
            debug_assert!(!spawn_uses_native_tools(
                SpawnToolPolicy::ToolFreeSummary,
                &primary_agent_type
            ));
            let (summary_connection, summary_model_override) = match checked_launch_connection(
                &state,
                &primary_agent_type,
                primary_connection_id.as_deref(),
                primary_tier,
                &model_tiers_config,
            )
            .await
            {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    emit!(AgentStreamEvent::Error {
                        data: serde_json::json!({
                            "agent": primary_agent_type, "round": "summary", "error": error,
                        })
                    });
                    return;
                }
            };
            let summary_external_http = summary_connection.as_ref().and_then(|connection| {
                crate::http_transport::external_http_runtime(connection, &tokens)
            });
            match runner::start_agent_with_config(runner::AgentStartConfig {
                project_id: orch_project_id.as_deref(),
                work_dir: orch_workspace_path.as_deref(),
                full_access: fa,
                access: summary_access.as_ref(),
                mcp_context_override: global_mcp_context.as_deref(),
                tier: primary_tier,
                model_tiers: Some(&model_tiers_config),
                ollama_context_overrides: Some(&ollama_context_overrides),
                http_request_timeout: Some(timeout_for_agent(&primary_agent_type)),
                http_endpoints: Some(&http_endpoints),
                external_http: summary_external_http.as_ref(),
                model_override: summary_model_override.as_deref(),
                // This pass only compresses already-loaded transcript text.
                // Giving it room tools would permit mutation and recursive
                // summarisation with no relevance to its bounded job.
                tools: None,
                // Internal summarisation pass — keep disc_id off to avoid
                // recursion (agent shouldn't call disc_summarize on itself
                // while running this very prompt).
                ..runner::AgentStartConfig::new(
                    &primary_agent_type,
                    &project_path,
                    &summary_prompt,
                    &tokens,
                    runner::RegisteredProjects::read(&state.db).await,
                )
            })
            .await
            {
                Ok(process) => {
                    let summary = tokio::select! {
                        summary = run_agent_collect(process, timeout_for_agent(&primary_agent_type)) => summary,
                        () = debate_cancel.token.cancelled() => return,
                    };
                    runner::settle_http_answer(&primary_agent_type, summary)
                }
                Err(e) => {
                    tracing::warn!(
                        "Failed to summarize conversation: {}. Using last messages as fallback.",
                        e
                    );
                    recent_context(&raw_conv_context)
                }
            }
        };

        let mut round_responses: Vec<Vec<(String, String)>> = Vec::new();
        let mut refusals_shown = Vec::new();

        for round in 1..=max_rounds {
            emit!(AgentStreamEvent::Round {
                data: serde_json::json!({ "round": round, "total": max_rounds })
            });

            let mut this_round: Vec<(String, String)> = Vec::new();

            for participant in &participants {
                let agent_type = &participant.agent_type;
                let connection_id = participant.connection_id.as_deref();
                let agent_name = agent_display_name(agent_type);
                let agent_tier =
                    target_tier(agent_type, connection_id, &initial_targets, disc_tier);

                // Named connection resolved fresh each round — mirrors how
                // discussion dispatch resolves it (KT-545 DoD #4), so a
                // debate participant on a Custom connection gets the exact
                // same endpoint/credential/model as every other surface.
                let (connection, round_model_override) = match checked_launch_connection(
                    &state,
                    agent_type,
                    connection_id,
                    agent_tier,
                    &model_tiers_config,
                )
                .await
                {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        emit!(AgentStreamEvent::Error {
                            data: serde_json::json!({
                                "agent": agent_name, "agent_type": agent_type,
                                "round": round, "error": error,
                            })
                        });
                        return;
                    }
                };
                let external_http = connection
                    .as_ref()
                    .and_then(|c| crate::http_transport::external_http_runtime(c, &tokens));

                emit!(AgentStreamEvent::AgentStart {
                    data: serde_json::json!({ "agent": agent_name, "agent_type": agent_type, "round": round })
                });

                let prompt = build_orchestration_prompt(&OrchestrationContext {
                    question: &original_question,
                    current_agent: agent_type,
                    all_agents: &agent_names,
                    previous_rounds: &round_responses,
                    round,
                    max_rounds,
                    lang: &disc_language,
                    conversation_context: &conv_context,
                });

                let (fa, round_access) = match debate_turn_access(
                    &state,
                    &id,
                    agent_type,
                    has_project,
                    own_overlaps,
                    over_kronn_data,
                )
                .await
                {
                    Ok(access) => access,
                    // Refused like a start that failed: the others go on.
                    Err(refusal) => {
                        show_debate_refusal(
                            &state,
                            &id,
                            (agent_type, agent_tier),
                            refusal,
                            &disc_language,
                            &mut refusals_shown,
                        )
                        .await;
                        let e = refusal.summary(&disc_language);
                        this_round.push((agent_name.clone(), format!("[Erreur: {e}]")));
                        emit!(AgentStreamEvent::AgentDone {
                            data: serde_json::json!({
                                "agent": agent_name, "agent_type": agent_type,
                                "round": round, "error": e,
                            })
                        });
                        continue;
                    }
                };
                if debate_cancel.token.is_cancelled() {
                    return;
                }
                let launched_model = runner::effective_model_flag(
                    round_model_override.as_deref(),
                    agent_type,
                    agent_tier,
                    Some(&model_tiers_config),
                );
                match runner::start_agent_with_config(runner::AgentStartConfig {
                    project_id: orch_project_id.as_deref(),
                    work_dir: orch_workspace_path.as_deref(),
                    full_access: fa,
                    access: round_access.as_ref(),
                    skill_ids: &orch_skill_ids,
                    repository_skills: &orch_repository_skills.resolved,
                    directive_ids: &orch_directive_ids,
                    profile_ids: &orch_profile_ids,
                    mcp_context_override: global_mcp_context.as_deref(),
                    tier: agent_tier,
                    model_tiers: Some(&model_tiers_config),
                    ollama_context_overrides: Some(&ollama_context_overrides),
                    http_request_timeout: Some(timeout_for_agent(agent_type)),
                    http_endpoints: Some(&http_endpoints),
                    external_http: external_http.as_ref(),
                    model_override: round_model_override.as_deref(),
                    discussion_id: Some(&id),
                    acp_session_store: Some(runner::AcpSessionStore::new(
                        state.db.clone(),
                        id.clone(),
                    )),
                    tools: spawn_uses_native_tools(SpawnToolPolicy::AgentWork, agent_type).then(
                        || {
                            if is_worker_room {
                                crate::api::agent_tools::KronnToolExecutor::arc_for_worker_room(
                                    state.clone(),
                                    Some(id.clone()),
                                    agent_type.clone(),
                                    initial_message_id.clone(),
                                    None,
                                    None,
                                )
                            } else {
                                crate::api::agent_tools::KronnToolExecutor::arc(
                                    state.clone(),
                                    Some(id.clone()),
                                    agent_type.clone(),
                                    initial_message_id.clone(),
                                    None,
                                )
                            }
                        },
                    ),
                    ..runner::AgentStartConfig::new(
                        agent_type,
                        &project_path,
                        &prompt,
                        &tokens,
                        runner::RegisteredProjects::read(&state.db).await,
                    )
                })
                .await
                {
                    Ok(process) => {
                        let refused_turn = process.http_failure.clone();
                        let meta = AgentStreamMeta {
                            agent_name: agent_name.clone(),
                            agent_type: agent_type.clone(),
                            round_label: serde_json::json!(round),
                        };
                        let result = tokio::select! {
                            result = run_agent_streaming(
                                process,
                                &tx,
                                &meta,
                                agent_type,
                                timeout_for_agent(agent_type),
                            ) => result,
                            () = debate_cancel.token.cancelled() => return,
                        };

                        // Empty-response detection — when a CLI exits cleanly but
                        // produces no output, `run_agent_streaming` substitutes
                        // either `[No response]` (clean exit) or `[Agent exited
                        // with error] ...` (non-zero exit). Both end up saved
                        // verbatim in the DB and the user sees a near-empty
                        // bubble in the debate UI. Detect both forms so the
                        // daemon log carries an actionable trace AND the
                        // client gets a System event flagging the round.
                        let trimmed = result.response.trim();
                        let is_empty_response = trimmed.is_empty()
                            || trimmed == "[No response]"
                            || trimmed.starts_with("[Agent exited with error]");
                        if let Some(failure) = refused_turn.get() {
                            crate::api::lite_llm::note_refused_turn(
                                &state.db,
                                agent_type,
                                connection.as_ref().map(|c| c.id.as_str()),
                                launched_model.as_deref(),
                                failure,
                            )
                            .await;
                        }
                        if result.success && !is_empty_response {
                            crate::api::lite_llm::note_answered_launch(
                                &state.db,
                                agent_type,
                                connection.as_ref().map(|c| c.id.as_str()),
                                launched_model.as_deref(),
                            )
                            .await;
                        }
                        if is_empty_response {
                            tracing::warn!(
                                target: "kronn::orchestration",
                                discussion = %disc_id,
                                round,
                                agent = %agent_name,
                                tokens_used = result.tokens_used,
                                response_excerpt = %trimmed.chars().take(200).collect::<String>(),
                                "Agent finished orchestration round with no usable output — likely rate-limit, silent CLI crash, or auth failure (other agents in the same debate may still succeed; orchestration continues)."
                            );
                            emit!(AgentStreamEvent::System {
                                data: serde_json::json!({
                                    "kind": "agent_empty_output",
                                    "agent": agent_name,
                                    "round": round,
                                    "message": format!("⚠️ {} produced no content this round ({}). Other agents in this debate may still succeed; the orchestration continues. Re-launch the debate to retry this agent.", agent_name, trimmed.chars().take(80).collect::<String>()),
                                })
                            });
                        }

                        // Save to DB — always runs even if client is gone
                        {
                            // KT-37 — stamp the concrete model this round ran on.
                            // Mirror exactly what the round's config resolved to:
                            // `round_model_override` (a named connection's tier
                            // model) when set, else the tier alone (never
                            // disc.model: it belongs to the primary agent, not to
                            // every debate participant).
                            let round_model = launched_model.clone();
                            let msg = DiscussionMessage {
                                recovered_partial: false,
                                session_tokens_at_message: None,
                                author_cli_ordinal: None,
                                session_continuity: None,
                                access: None,
                                kind: Default::default(),
                                model: round_model,
                                lint_report: None,
                                id: Uuid::new_v4().to_string(),
                                role: MessageRole::Agent,
                                channel: MessageChannel::Main,
                                content: result.response.clone(),
                                agent_type: Some(agent_type.clone()),
                                timestamp: Utc::now(),
                                tokens_used: result.tokens_used,
                                auth_mode: Some(auth_mode_for(agent_type, &tokens)),
                                model_tier: Some(tier_label(agent_tier).to_string()),
                                cost_usd: None,
                                author_pseudo: None,
                                author_avatar_email: None,
                                source_msg_id: None,
                                duration_ms: None,
                                target_agent: None,
                                reply_to_message_id: None,
                            };
                            let did = disc_id.clone();
                            if let Err(e) = state
                                .db
                                .with_conn(move |conn| {
                                    crate::db::discussions::insert_message(conn, &did, &msg)
                                })
                                .await
                            {
                                tracing::error!("Failed to save orchestration agent message: {e}");
                            }
                        }

                        emit!(AgentStreamEvent::AgentDone {
                            data: serde_json::json!({
                                "agent": agent_name, "agent_type": agent_type, "round": round,
                            })
                        });

                        this_round.push((agent_name.clone(), result.response));
                    }
                    Err(e) => {
                        tracing::error!("Orchestration: agent {} failed: {}", agent_name, e);
                        crate::api::lite_llm::note_refused_launch(
                            &state.db,
                            agent_type,
                            connection.as_ref().map(|c| c.id.as_str()),
                            launched_model.as_deref(),
                            &e,
                        )
                        .await;
                        let e = native_start_error(e, agent_type, &disc_language);
                        let err_text = format!("[Erreur: {}]", e);
                        this_round.push((agent_name.clone(), err_text));

                        emit!(AgentStreamEvent::AgentDone {
                            data: serde_json::json!({
                                "agent": agent_name, "agent_type": agent_type,
                                "round": round, "error": e,
                            })
                        });
                    }
                }
            }

            round_responses.push(this_round);

            if round >= 2 {
                emit!(AgentStreamEvent::System {
                    data: serde_json::json!({ "text": format!("Round {} termine. Analyse de la convergence...", round) })
                });
            }
        }

        // Final synthesis
        'synthesis: {
            let primary_name = agent_display_name(&primary_agent_type);

            emit!(AgentStreamEvent::System {
                data: serde_json::json!({ "text": format!("{} synthetise le debat...", primary_name) })
            });

            emit!(AgentStreamEvent::AgentStart {
                data: serde_json::json!({ "agent": primary_name, "agent_type": primary_agent_type, "round": "synthesis" })
            });

            let synth_prompt =
                build_synthesis_prompt(&original_question, &round_responses, &disc_language);
            let (synth_fa, synthesis_access) = match debate_turn_access(
                &state,
                &id,
                &primary_agent_type,
                has_project,
                own_overlaps,
                over_kronn_data,
            )
            .await
            {
                Ok(access) => access,
                Err(refusal) => {
                    show_debate_refusal(
                        &state,
                        &id,
                        (&primary_agent_type, primary_tier),
                        refusal,
                        &disc_language,
                        &mut refusals_shown,
                    )
                    .await;
                    let e = refusal.summary(&disc_language);
                    emit!(AgentStreamEvent::Error {
                        data: serde_json::json!({ "error": format!("Synthesis failed: {e}") })
                    });
                    break 'synthesis;
                }
            };
            if debate_cancel.token.is_cancelled() {
                return;
            }
            let (synthesis_connection, synthesis_model_override) = match checked_launch_connection(
                &state,
                &primary_agent_type,
                primary_connection_id.as_deref(),
                primary_tier,
                &model_tiers_config,
            )
            .await
            {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    emit!(AgentStreamEvent::Error {
                        data: serde_json::json!({
                            "agent": primary_agent_type, "round": "synthesis", "error": error,
                        })
                    });
                    return;
                }
            };
            let synthesis_external_http = synthesis_connection.as_ref().and_then(|connection| {
                crate::http_transport::external_http_runtime(connection, &tokens)
            });
            match runner::start_agent_with_config(runner::AgentStartConfig {
                project_id: orch_project_id.as_deref(),
                work_dir: orch_workspace_path.as_deref(),
                full_access: synth_fa,
                access: synthesis_access.as_ref(),
                skill_ids: &orch_skill_ids,
                repository_skills: &orch_repository_skills.resolved,
                directive_ids: &orch_directive_ids,
                profile_ids: &orch_profile_ids,
                mcp_context_override: global_mcp_context.as_deref(),
                tier: primary_tier,
                model_tiers: Some(&model_tiers_config),
                ollama_context_overrides: Some(&ollama_context_overrides),
                http_request_timeout: Some(timeout_for_agent(&primary_agent_type)),
                http_endpoints: Some(&http_endpoints),
                external_http: synthesis_external_http.as_ref(),
                model_override: synthesis_model_override.as_deref(),
                discussion_id: Some(&id),
                acp_session_store: Some(runner::AcpSessionStore::new(state.db.clone(), id.clone())),
                tools: spawn_uses_native_tools(SpawnToolPolicy::AgentWork, &primary_agent_type)
                    .then(|| {
                        if is_worker_room {
                            crate::api::agent_tools::KronnToolExecutor::arc_for_worker_room(
                                state.clone(),
                                Some(id.clone()),
                                primary_agent_type.clone(),
                                initial_message_id.clone(),
                                None,
                                None,
                            )
                        } else {
                            crate::api::agent_tools::KronnToolExecutor::arc(
                                state.clone(),
                                Some(id.clone()),
                                primary_agent_type.clone(),
                                initial_message_id.clone(),
                                None,
                            )
                        }
                    }),
                ..runner::AgentStartConfig::new(
                    &primary_agent_type,
                    &project_path,
                    &synth_prompt,
                    &tokens,
                    runner::RegisteredProjects::read(&state.db).await,
                )
            })
            .await
            {
                Ok(process) => {
                    let meta = AgentStreamMeta {
                        agent_name: primary_name.clone(),
                        agent_type: primary_agent_type.clone(),
                        round_label: serde_json::json!("synthesis"),
                    };
                    let result = tokio::select! {
                        result = run_agent_streaming(
                            process,
                            &tx,
                            &meta,
                            &primary_agent_type,
                            timeout_for_agent(&primary_agent_type),
                        ) => result,
                        () = debate_cancel.token.cancelled() => return,
                    };

                    // Save synthesis to DB — always runs even if client is gone
                    {
                        // KT-37 — stamp the concrete model the synthesis ran on.
                        let synthesis_model = runner::effective_model_flag(
                            synthesis_model_override.as_deref(),
                            &primary_agent_type,
                            primary_tier,
                            Some(&model_tiers_config),
                        );
                        let msg = DiscussionMessage {
                            recovered_partial: false,
                            session_tokens_at_message: None,
                            author_cli_ordinal: None,
                            session_continuity: None,
                            access: None,
                            kind: Default::default(),
                            model: synthesis_model,
                            lint_report: None,
                            id: Uuid::new_v4().to_string(),
                            role: MessageRole::Agent,
                            channel: MessageChannel::Main,
                            content: format!("[Synthesis]\n\n{}", result.response),
                            agent_type: Some(primary_agent_type.clone()),
                            timestamp: Utc::now(),
                            tokens_used: result.tokens_used,
                            auth_mode: Some(auth_mode_for(&primary_agent_type, &tokens)),
                            model_tier: Some(tier_label(primary_tier).to_string()),
                            cost_usd: None,
                            author_pseudo: None,
                            author_avatar_email: None,
                            source_msg_id: None,
                            duration_ms: None,
                            target_agent: None,
                            reply_to_message_id: None,
                        };
                        let did = disc_id.clone();
                        if let Err(e) = state
                            .db
                            .with_conn(move |conn| {
                                crate::db::discussions::insert_message(conn, &did, &msg)
                            })
                            .await
                        {
                            tracing::error!("Failed to save synthesis message: {e}");
                        }
                    }

                    emit!(AgentStreamEvent::AgentDone {
                        data: serde_json::json!({ "agent": primary_name, "round": "synthesis" })
                    });
                }
                Err(e) => {
                    tracing::error!("Synthesis failed: {}", e);
                    let e = native_start_error(e, &primary_agent_type, &disc_language);
                    emit!(AgentStreamEvent::Error {
                        data: serde_json::json!({ "error": format!("Synthesis failed: {}", e) })
                    });
                }
            }
        }

        emit!(AgentStreamEvent::Done {
            data: serde_json::json!({ "status": "complete" })
        });
    });

    orchestration_event_sse(rx)
}

/// The SSE response of an orchestration: a thin reader mapping channel events
/// to SSE, in the [`agent_run`](crate::core::sse_limits::agent_run) envelope.
/// #234 — a cold local model is silent for minutes; the agent's own stall and
/// global deadlines decide when it is dead, not the transport.
fn orchestration_event_sse(
    mut rx: tokio::sync::mpsc::Receiver<AgentStreamEvent>,
) -> Sse<SseStream> {
    let stream: SseStream = Box::pin(async_stream::try_stream! {
        let mut ended = false;
        while let Some(evt) = rx.recv().await {
            match evt {
                AgentStreamEvent::Start => {
                    yield Event::default().event("start").data("{}");
                }
                AgentStreamEvent::Meta { auth_mode } => {
                    yield Event::default().event("meta").data(
                        serde_json::json!({ "auth_mode": auth_mode }).to_string()
                    );
                }
                AgentStreamEvent::Chunk { data } => {
                    yield Event::default().event("chunk").data(data.to_string());
                }
                AgentStreamEvent::Done { data } => {
                    ended = true;
                    yield Event::default().event("done").data(data.to_string());
                }
                AgentStreamEvent::Error { data } => {
                    ended = true;
                    yield Event::default().event("error").data(data.to_string());
                }
                AgentStreamEvent::System { data } => {
                    yield Event::default().event("system").data(data.to_string());
                }
                AgentStreamEvent::Round { data } => {
                    yield Event::default().event("round").data(data.to_string());
                }
                AgentStreamEvent::AgentStart { data } => {
                    yield Event::default().event("agent_start").data(data.to_string());
                }
                AgentStreamEvent::AgentDone { data } => {
                    yield Event::default().event("agent_done").data(data.to_string());
                }
                AgentStreamEvent::Log { text } => {
                    yield Event::default().event("log").data(
                        serde_json::json!({ "text": text }).to_string()
                    );
                }
            }
        }
        // KT-2386 — the debate stopped without its last word (a room stop):
        // the interface reads an end without one as a lost connection.
        if !ended {
            yield Event::default().event("done").data(
                serde_json::json!({ "status": "stopped" }).to_string()
            );
        }
    });

    Sse::new(crate::core::sse_limits::agent_run(stream))
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    /// Regression for #234 at the orchestration stream itself: an agent
    /// silent longer than the transport idle limit still reaches the client.
    #[tokio::test(start_paused = true)]
    async fn an_agent_reply_after_a_long_silence_reaches_the_client() {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            let start = serde_json::json!({ "agent": "local" });
            tx.send(AgentStreamEvent::AgentStart { data: start })
                .await
                .unwrap();
            tokio::time::sleep(crate::core::sse_limits::IDLE_TIMEOUT * 2).await;
            let data = serde_json::json!({ "text": "late answer" });
            tx.send(AgentStreamEvent::Chunk { data }).await.unwrap();
        });
        let text = crate::core::sse_limits::sse_text(orchestration_event_sse(rx)).await;
        assert!(text.contains("late answer"), "{text}");
        assert!(!text.contains("event: error"), "{text}");
        assert!(text.contains(": keepalive"), "{text}");
    }

    /// KT-2386 — a debate that stops before its last word (a room stop) still
    /// ends its stream: the interface reads an end without one as a lost
    /// connection to a debate that goes on.
    #[tokio::test]
    async fn a_debate_that_stops_early_still_ends_its_stream() {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let text = serde_json::json!({ "text": "round 1" });
        tx.send(AgentStreamEvent::System { data: text })
            .await
            .unwrap();
        drop(tx);
        let stopped = crate::core::sse_limits::sse_text(orchestration_event_sse(rx)).await;
        assert!(stopped.contains("event: done"), "{stopped}");
        assert!(stopped.contains(r#""status":"stopped""#), "{stopped}");

        // A debate that said its last word ends once.
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let done = serde_json::json!({ "status": "complete" });
        tx.send(AgentStreamEvent::Done { data: done })
            .await
            .unwrap();
        drop(tx);
        let complete = crate::core::sse_limits::sse_text(orchestration_event_sse(rx)).await;
        assert_eq!(complete.matches("event: done").count(), 1, "{complete}");
        assert!(!complete.contains("stopped"), "{complete}");
    }

    #[test]
    fn orchestration_spawn_policy_equips_every_http_worker_but_not_summaries() {
        for agent in [AgentType::Ollama, AgentType::LiteLlm, AgentType::Nvidia] {
            assert!(spawn_uses_native_tools(SpawnToolPolicy::AgentWork, &agent));
            assert!(!spawn_uses_native_tools(
                SpawnToolPolicy::ToolFreeSummary,
                &agent
            ));
        }
        assert!(!spawn_uses_native_tools(
            SpawnToolPolicy::AgentWork,
            &AgentType::ClaudeCode
        ));
    }
}

pub use crate::api::disc_introspection::generate_summary_on_demand;

/// Provider status page URL for the given agent. Used to point users at
/// the right "is the API down right now?" dashboard when an error hint
/// fires — pre-fix, every error pointed at `status.anthropic.com`
/// regardless of which agent failed, which was confusing for Gemini /
/// Codex / Copilot users hitting a real Google / OpenAI / GitHub outage.
fn provider_status_line(agent_type: &crate::models::AgentType) -> String {
    use crate::models::AgentType;
    let url = match agent_type {
        AgentType::ClaudeCode => "https://status.anthropic.com",
        AgentType::Codex => "https://status.openai.com",
        AgentType::GeminiCli => "https://status.cloud.google.com/products/google-ai-studio",
        AgentType::CopilotCli => "https://www.githubstatus.com",
        AgentType::Vibe => "https://status.mistral.ai",
        AgentType::Kiro => "https://kiro.dev",
        AgentType::Ollama => {
            return "Local Ollama server — check `ollama serve` is running.".to_string()
        }
        // A hosted endpoint has a real status page; falling through to the generic
        // "custom agent" line described NVIDIA as an unknown configuration in its own
        // saturation notice, which is where the user most needs a place to look.
        AgentType::Nvidia => "https://status.nvidia.com",
        // LiteLLM is a proxy the operator runs: the upstream that matters is
        // whatever it fronts, so point at the thing they can actually check.
        AgentType::LiteLlm => {
            return "LiteLLM proxy — check the proxy is running and its upstream provider's status."
                .to_string()
        }
        // Custom agents have no canonical status page — punt to a generic
        // hint. Better than guessing a URL the operator can't act on.
        _ => {
            return "Check the provider status page (custom agent — varies by configuration)."
                .to_string()
        }
    };
    format!("Provider status: {url}")
}

pub use crate::core::quota_text::{
    announced_quota_reset, is_hard_quota_exhausted, is_transient_provider_overload,
    is_transient_upstream_auth_error,
};

/// Detect common agent error patterns and return a user-friendly hint.
/// `agent_type` is used to point error messages at the right provider
/// status page (Anthropic / OpenAI / Google / GitHub / …) — see
/// [`provider_status_line`].
pub fn detect_agent_error_hint(
    output: &str,
    agent_type: &crate::models::AgentType,
) -> Option<String> {
    // KT-2338 — the agent's own words, not a failure to explain.
    if output.contains(crate::agents::runner::AGENT_STOPPED_EARLY) {
        return None;
    }
    // A provider that answered with 504 was reached. Its status takes
    // precedence over words like "timeout" anywhere in its response.
    if crate::agents::runner::is_http_chat_agent(agent_type) {
        if let Some(status) = output
            .lines()
            .filter_map(crate::api::lite_llm::agent_http_status)
            .find(|n| (400..600).contains(n))
        {
            return Some(format!("⚠️ **HTTP provider returned {status}.**"));
        }
    }
    let lower = output.to_lowercase();

    // MCP configuration errors
    if lower.contains("invalid mcp configuration")
        || lower.contains("mcp config file not found")
        || lower.contains("mcp server") && lower.contains("failed to start")
    {
        return Some(
            "⚠️ **MCP configuration error.**\n\
             An MCP server failed to start. Possible causes:\n\
             - MCP command not installed (npx/uvx not found)\n\
             - Invalid project path (Docker mount)\n\
             - Corrupted `.mcp.json` → re-sync from MCPs > Refresh"
                .to_string(),
        );
    }

    // Authentication / session errors
    if lower.contains("authentication_error")
        || lower.contains("invalid authentication")
        || lower.contains("api error: 401")
        || lower.contains("unauthorized")
        || lower.contains("invalid x-api-key")
        || lower.contains("not authenticated")
    {
        return Some(
            "⚠️ **Expired session or invalid API key.**\n\
             Re-authenticate by running `/login` in the agent's CLI.\n\
             Also check your API keys in Settings › Agents and models."
                .to_string(),
        );
    }

    // Credit / billing / usage-limit must win over the generic HTTP 429
    // classification below. Claude/Fable reports an exhausted monthly spend
    // allowance as `api_error_status: 429`; treating that as a transient rate
    // limit causes pointless retries that can never succeed before a reset.
    if is_hard_quota_exhausted(output) || lower.contains("billing limit") {
        let retry_at = output
            .lines()
            .find(|l| l.to_lowercase().contains("try again at"))
            .and_then(|l| {
                l.split_once("try again at")
                    .or_else(|| l.split_once("réessaie"))
                    .map(|(_, t)| t.trim().trim_end_matches('.').to_string())
            })
            .filter(|s| !s.is_empty() && s.len() < 40);
        let when = retry_at
            .map(|t| format!(" Réessayez après **{t}**."))
            .unwrap_or_default();
        return Some(format!(
            "⛔ **Limite du plan atteinte.** Le quota/les crédits de cet agent sont épuisés.{when}\n\
             Rechargez des crédits ou attendez le reset, puis relancez.",
        ));
    }

    // Rate limiting / overloaded
    if lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("429")
        || lower.contains("too many requests")
    {
        return Some(format!(
            "⚠️ **Rate limit reached.**\n\
             Wait a few minutes before retrying.\n\
             {}",
            provider_status_line(agent_type)
        ));
    }

    // Server overloaded. `resourceexhausted` and "request limit reached" are how a
    // hosted NIM worker refuses concurrency (observed on NVIDIA: "ResourceExhausted:
    // Worker local total request limit reached (16/16)"). It reads like a quota
    // problem but is not one — the pod serving that model is momentarily full,
    // often for other tenants — so it must not be classified as "buy more credits",
    // and retrying really does work: the same model answered on the next attempt.
    if lower.contains("overloaded")
        || lower.contains("529")
        || lower.contains("capacity")
        || lower.contains("server_busy")
        || lower.contains("resourceexhausted")
        || lower.contains("request limit reached")
    {
        return Some(format!(
            "⚠️ **Servers overloaded.**\n\
             The provider is at capacity for this model. This is usually brief and \
             shared with other tenants, not a limit on your account: measured on \
             NVIDIA, the same request failed once and succeeded on the next two \
             attempts seconds later. Send it again; if it fails repeatedly, switch \
             the tier to another model.\n\
             {}",
            provider_status_line(agent_type)
        ));
    }

    // Server errors (500, 502, 503)
    if lower.contains("internal server error")
        || lower.contains("502 bad gateway")
        || lower.contains("503 service unavailable")
        || lower.contains("api error: 500")
    {
        return Some(format!(
            "⚠️ **API server error.**\n\
             The service is temporarily unavailable. Retry in a few minutes.\n\
             {}",
            provider_status_line(agent_type)
        ));
    }

    // Network errors
    if lower.contains("econnrefused")
        || lower.contains("enotfound")
        || lower.contains("network error")
        || lower.contains("dns resolution")
        || lower.contains("timeout")
        || lower.contains("timed out")
    {
        return Some(
            "⚠️ **Network error.**\n\
             Unable to reach the API. Check your internet connection."
                .to_string(),
        );
    }

    // Permission denied (sandbox / file access)
    if lower.contains("permission denied") || lower.contains("sandbox permission") {
        return Some(
            "⚠️ **Permission denied on project directory.**\n\
             Possible causes:\n\
             - Project is not in the rw directory (`KRONN_REPOS_DIR`)\n\
             - Container UID differs from file owner → `make stop && make start` to rebuild\n\
             - On macOS: check that Docker Desktop has access to the directory in Settings > Resources > File sharing".to_string()
        );
    }

    None
}

/// KT-193 DoD 5 — the conversation history handed to the debate summariser,
/// BOUNDED.
///
/// This string is sent to a model, so its size is a bill and not just memory.
/// Unbounded it reached 1 320 210 bytes on the real database: one discussion's
/// entire history, paid for on every debate.
///
/// Built from the END backwards, because the debate answers the LAST question
/// and the messages next to it are the ones that bear on it. When something is
/// cut, the string SAYS so — a summariser told its history is partial can
/// qualify its answer; one told nothing presents a fragment as the whole
/// conversation.
pub(crate) fn build_debate_context(prior_msgs: &[crate::models::DiscussionMessage]) -> String {
    if prior_msgs.is_empty() {
        return String::new();
    }
    let mut kept: Vec<String> = Vec::new();
    let mut used = 0_usize;
    let mut dropped = 0_usize;
    let eligible = prior_msgs
        .iter()
        .filter(|m| !matches!(m.role, MessageRole::System))
        .count();
    for msg in prior_msgs.iter().rev() {
        let line = match msg.role {
            MessageRole::User => format!("User: {}\n\n", msg.content),
            MessageRole::Agent => {
                let label = msg
                    .agent_type
                    .as_ref()
                    .map(agent_display_name)
                    .unwrap_or_else(|| "Agent".into());
                format!("{}: {}\n\n", label, msg.content)
            }
            MessageRole::System => continue,
        };
        if used + line.len() > DEBATE_CONTEXT_MAX_BYTES {
            dropped = eligible - kept.len();
            break;
        }
        used += line.len();
        kept.push(line);
    }
    kept.reverse();
    let mut ctx = String::new();
    if dropped > 0 {
        ctx.push_str(&format!(
            "[{dropped} older message(s) omitted — this is the END of the \
             conversation, not all of it]\n\n"
        ));
    }
    for line in kept {
        ctx.push_str(&line);
    }
    ctx
}

/// Ceiling on the history handed to the debate summariser. ~8 000 tokens at
/// 3.7 B/token: enough for the recent thread, far from the 1 320 210 bytes one
/// real discussion had reached.
const DEBATE_CONTEXT_MAX_BYTES: usize = 30_000;
// Raising it must break the build, not slip through review.
const _: () = assert!(
    DEBATE_CONTEXT_MAX_BYTES <= 40_000,
    "debate context ceiling raised: this string is billed to a model"
);

#[cfg(all(test, feature = "full-tests"))]
mod orchestrate_validation_tests {
    // The validation logic itself (matching usable agent types against the
    // requested list) is small and self-contained — we mirror it here as a
    // pure function so we can unit-test the discriminant-based comparison
    // without spinning up `detect_all` (which hits the filesystem and
    // depends on the host having `claude` / `codex` binaries).
    use super::{
        checked_launch_connection, generate_summary_on_demand, primary_connection_id, target_tier,
        unavailable_local_participants_with,
    };
    use crate::models::{
        AgentDetection, AgentType, Discussion, DiscussionMessage, ExternalApiConnection,
        ExternalApiConnectionPreset, MessageChannel, MessageRole, MessageTarget, ModelTier,
        OrchestrationParticipant, SummaryStrategy, TokensConfig, TrustLevel,
    };
    use axum::response::IntoResponse;
    use http_body_util::BodyExt;
    use std::sync::Arc;
    use tokio::sync::RwLock;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn connection(id: &str, model: &str) -> ExternalApiConnection {
        let now = chrono::Utc::now();
        ExternalApiConnection {
            id: id.into(),
            display_name: id.into(),
            mention_alias: id.into(),
            endpoint: Some(format!("http://{id}.test")),
            credential_slug: format!("credential-{id}"),
            origin_preset: ExternalApiConnectionPreset::Other,
            economy_model: None,
            default_model: Some(model.into()),
            reasoning_model: None,
            created_at: now,
            updated_at: now,
            image_model: None,
            video_model: None,
            decision_model: None,
            tools_enabled: None,
            media_endpoint: None,
        }
    }

    async fn state_with_connections(connections: Vec<ExternalApiConnection>) -> crate::AppState {
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        for connection in connections {
            db.with_conn(move |conn| {
                crate::db::external_api_connections::insert(conn, &connection)
            })
            .await
            .unwrap();
        }
        crate::AppState::new_defaults(
            Arc::new(RwLock::new(crate::core::config::default_config())),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    fn discussion(connection_id: &str) -> Discussion {
        let now = chrono::Utc::now();
        Discussion {
            id: "orchestration-summary-test".into(),
            project_id: None,
            title: "Summary target".into(),
            agent: AgentType::Custom,
            connection_id: Some(connection_id.into()),
            language: "en".into(),
            participants: vec![AgentType::Custom],
            messages: vec![DiscussionMessage {
                id: "message-1".into(),
                role: MessageRole::User,
                channel: MessageChannel::Main,
                content: "Summarize this".into(),
                agent_type: None,
                timestamp: now,
                tokens_used: 0,
                session_tokens_at_message: None,
                recovered_partial: false,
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
            }],
            message_count: 1,
            non_system_message_count: 1,
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            archived: false,
            pinned: false,
            workspace_mode: "Direct".into(),
            workspace_path: None,
            worktree_branch: None,
            tier: ModelTier::Default,
            model: None,
            pin_first_message: false,
            summary_cache: None,
            summary_up_to_msg_idx: None,
            summary_strategy: SummaryStrategy::OnDemand,
            introspection_call_count: 0,
            shared_id: None,
            shared_with: vec![],
            workflow_run_id: None,
            awaiting_agent: false,
            agent_running: false,
            test_mode_restore_branch: None,
            test_mode_stash_ref: None,
            created_at: now,
            updated_at: now,
        }
    }

    async fn set_catalog(
        state: &crate::AppState,
        connection_id: &str,
        model: &str,
        capabilities: &[&str],
    ) {
        let target = crate::db::model_catalog::http_runtime_target_id(connection_id);
        let model = model.to_string();
        let capabilities = capabilities
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>();
        state
            .db
            .with_conn(move |conn| {
                crate::db::model_catalog::reconcile_live(
                    conn,
                    &target,
                    &AgentType::Custom,
                    &[crate::db::model_catalog::DiscoveredModel {
                        model_id: model.clone(),
                        display_name: model,
                        resolved_model: None,
                        description: None,
                        capabilities,
                        reasoning_modes: Vec::new(),
                        default_reasoning_mode: None,
                    }],
                )
            })
            .await
            .unwrap();
    }

    async fn set_catalog_for(
        state: &crate::AppState,
        connection_id: &str,
        agent: AgentType,
        model: &str,
        capabilities: &[&str],
    ) {
        let target = crate::db::model_catalog::http_runtime_target_id(connection_id);
        let model = model.to_string();
        let capabilities = capabilities
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>();
        state
            .db
            .with_conn(move |conn| {
                crate::db::model_catalog::reconcile_live(
                    conn,
                    &target,
                    &agent,
                    &[crate::db::model_catalog::DiscoveredModel {
                        model_id: model.clone(),
                        display_name: model,
                        resolved_model: None,
                        description: None,
                        capabilities,
                        reasoning_modes: Vec::new(),
                        default_reasoning_mode: None,
                    }],
                )
            })
            .await
            .unwrap();
    }

    fn no_tokens() -> TokensConfig {
        TokensConfig {
            anthropic: None,
            openai: None,
            google: None,
            keys: Vec::new(),
            disabled_overrides: Vec::new(),
        }
    }

    fn summary_sse(content: &str) -> String {
        format!(
            "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{}}}}}]}}\n\ndata: [DONE]\n\n",
            serde_json::to_string(content).unwrap()
        )
    }

    fn detection(agent_type: AgentType, installed: bool, enabled: bool) -> AgentDetection {
        AgentDetection {
            name: format!("{agent_type:?}"),
            agent_type,
            installed,
            enabled,
            path: None,
            version: None,
            latest_version: None,
            version_checked_at: None,
            version_check_error: None,
            version_source_url: None,
            origin: "test".into(),
            install_command: None,
            host_managed: false,
            host_label: None,
            runtime_available: false,
            native_enabled: None,
            auth_ready: None,
            auth_setup_command: None,
            auth_reason: None,
            rtk_available: false,
            rtk_hook_configured: false,
            runtime_warning: None,
            shadowed_installs: None,
            fallback_command: None,
        }
    }

    #[tokio::test]
    async fn all_named_http_participants_skip_local_detection_sweep() {
        let participants = vec![
            OrchestrationParticipant {
                agent_type: AgentType::Custom,
                connection_id: Some("connection-a".into()),
            },
            OrchestrationParticipant {
                agent_type: AgentType::Nvidia,
                connection_id: Some("connection-b".into()),
            },
        ];

        let missing = unavailable_local_participants_with(&participants, || async {
            panic!("all-HTTP orchestration must not start a local detection sweep")
        })
        .await;

        assert!(missing.is_empty());
    }

    #[tokio::test]
    async fn mixed_group_detects_and_refuses_absent_local_participant() {
        let participants = vec![
            OrchestrationParticipant {
                agent_type: AgentType::Custom,
                connection_id: Some("connection-a".into()),
            },
            OrchestrationParticipant {
                agent_type: AgentType::Codex,
                connection_id: None,
            },
        ];
        let called = std::sync::atomic::AtomicBool::new(false);

        let missing = unavailable_local_participants_with(&participants, || async {
            called.store(true, std::sync::atomic::Ordering::SeqCst);
            Vec::new()
        })
        .await;

        assert!(called.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(missing, vec!["Codex"]);
    }

    #[tokio::test]
    async fn local_group_detects_and_refuses_disabled_participant() {
        let participants = vec![OrchestrationParticipant {
            agent_type: AgentType::ClaudeCode,
            connection_id: None,
        }];
        let called = std::sync::atomic::AtomicBool::new(false);

        let missing = unavailable_local_participants_with(&participants, || async {
            called.store(true, std::sync::atomic::Ordering::SeqCst);
            vec![detection(AgentType::ClaudeCode, true, false)]
        })
        .await;

        assert!(called.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(missing, vec!["ClaudeCode"]);
    }

    #[tokio::test]
    async fn on_demand_summary_uses_named_b_endpoint_and_model_never_a() {
        let provider_a = MockServer::start().await;
        let provider_b = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(body_string_contains("\"model\":\"model-b\""))
            .respond_with(ResponseTemplate::new(200).set_body_string(summary_sse("summary B")))
            .mount(&provider_b)
            .await;
        let mut a = connection("connection-a", "model-a");
        a.endpoint = Some(provider_a.uri());
        let mut b = connection("connection-b", "model-b");
        b.endpoint = Some(provider_b.uri());
        b.economy_model = Some("model-b".into());
        let state = state_with_connections(vec![a, b]).await;
        set_catalog(&state, "connection-b", "model-b", &["chat"]).await;

        let result = generate_summary_on_demand(
            &state,
            &discussion("connection-b"),
            0,
            1,
            &no_tokens(),
            false,
        )
        .await
        .unwrap();

        assert_eq!(result.0, "summary B");
        assert!(provider_a.received_requests().await.unwrap().is_empty());
        assert_eq!(provider_b.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn orchestrate_surfaces_initial_catalog_refusal_without_provider_requests() {
        let provider_a = MockServer::start().await;
        let provider_b = MockServer::start().await;
        let mut secondary = connection("connection-a", "model-a");
        secondary.endpoint = Some(provider_a.uri());
        secondary.origin_preset = ExternalApiConnectionPreset::Nvidia;
        let mut primary = connection("connection-b", "model-b");
        primary.endpoint = Some(provider_b.uri());
        let state = state_with_connections(vec![secondary, primary]).await;
        set_catalog(&state, "connection-a", "model-a", &["chat"]).await;
        set_catalog(&state, "connection-b", "model-b", &["video"]).await;
        let disc = discussion("connection-b");
        let disc_id = disc.id.clone();
        state
            .db
            .with_conn(move |conn| crate::db::discussions::insert_discussion(conn, &disc))
            .await
            .unwrap();

        let response = super::orchestrate(
            axum::extract::State(state),
            axum::extract::Path(disc_id),
            axum::Json(crate::models::OrchestrationRequest {
                agents: vec![
                    OrchestrationParticipant {
                        agent_type: AgentType::Custom,
                        connection_id: Some("connection-b".into()),
                    },
                    OrchestrationParticipant {
                        agent_type: AgentType::Nvidia,
                        connection_id: Some("connection-a".into()),
                    },
                ],
                max_rounds: Some(2),
                skill_ids: vec![],
                profile_ids: vec![],
                directive_ids: vec![],
            }),
        )
        .await
        .into_response();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let body = String::from_utf8_lossy(&body);

        assert!(body.contains("event: error"), "{body}");
        assert!(body.contains("model_catalog_preflight_failed"), "{body}");
        assert!(body.contains("unsupported"), "{body}");
        assert!(provider_a.received_requests().await.unwrap().is_empty());
        assert!(provider_b.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn orchestrate_rechecks_changed_catalog_before_the_next_round() {
        // Waits on the events themselves; the ceiling only bounds a hang and
        // stays generous for a loaded full-suite run.
        const SYNC_CEILING: std::time::Duration = std::time::Duration::from_secs(60);
        let provider_a = MockServer::start().await;
        let provider_b = MockServer::start().await;
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let started_tx = Arc::new(std::sync::Mutex::new(Some(started_tx)));
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with({
                let started_tx = started_tx.clone();
                let release_rx = release_rx.clone();
                move |_: &wiremock::Request| {
                    if let Some(sender) = started_tx.lock().unwrap().take() {
                        sender.send(()).unwrap();
                        release_rx
                            .lock()
                            .unwrap()
                            .recv_timeout(SYNC_CEILING)
                            .expect("catalog mutation should release the first provider request");
                    }
                    ResponseTemplate::new(200).set_body_string(summary_sse("round A"))
                }
            })
            .mount(&provider_a)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(summary_sse("round B")))
            .mount(&provider_b)
            .await;

        let mut primary = connection("connection-a", "model-a");
        primary.endpoint = Some(provider_a.uri());
        primary.origin_preset = ExternalApiConnectionPreset::Nvidia;
        let mut secondary = connection("connection-b", "model-b");
        secondary.endpoint = Some(provider_b.uri());
        let state = state_with_connections(vec![primary, secondary]).await;
        set_catalog_for(
            &state,
            "connection-a",
            AgentType::Nvidia,
            "model-a",
            &["chat"],
        )
        .await;
        set_catalog(&state, "connection-b", "model-b", &["chat"]).await;
        let mut disc = discussion("connection-a");
        disc.agent = AgentType::Nvidia;
        let disc_id = disc.id.clone();
        state
            .db
            .with_conn(move |conn| crate::db::discussions::insert_discussion(conn, &disc))
            .await
            .unwrap();

        let run_state = state.clone();
        let run = tokio::spawn(async move {
            let response = super::orchestrate(
                axum::extract::State(run_state),
                axum::extract::Path(disc_id),
                axum::Json(crate::models::OrchestrationRequest {
                    agents: vec![
                        OrchestrationParticipant {
                            agent_type: AgentType::Custom,
                            connection_id: Some("connection-b".into()),
                        },
                        OrchestrationParticipant {
                            agent_type: AgentType::Nvidia,
                            connection_id: Some("connection-a".into()),
                        },
                    ],
                    max_rounds: Some(2),
                    skill_ids: vec![],
                    profile_ids: vec![],
                    directive_ids: vec![],
                }),
            )
            .await
            .into_response();
            response.into_body().collect().await.unwrap().to_bytes()
        });

        tokio::task::spawn_blocking(move || {
            started_rx
                .recv_timeout(SYNC_CEILING)
                .expect("first provider request should start before catalog mutation")
        })
        .await
        .expect("first-provider synchronization task should complete");
        set_catalog(&state, "connection-b", "model-b", &["video"]).await;
        release_tx.send(()).unwrap();
        let body = tokio::time::timeout(SYNC_CEILING * 2, run)
            .await
            .expect("orchestration should terminate after the later-round refusal")
            .expect("orchestration task should complete without panicking");
        let body = String::from_utf8_lossy(&body);

        assert!(body.contains("event: error"), "{body}");
        assert!(body.contains("unsupported"), "{body}");
        assert_eq!(provider_b.received_requests().await.unwrap().len(), 1);
        assert_eq!(provider_a.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn later_summary_snapshot_refuses_catalog_mutation_before_second_request() {
        let provider = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(summary_sse("first")))
            .mount(&provider)
            .await;
        let mut selected = connection("connection-b", "model-b");
        selected.endpoint = Some(provider.uri());
        selected.economy_model = Some("model-b".into());
        let state = state_with_connections(vec![selected]).await;
        set_catalog(&state, "connection-b", "model-b", &["chat"]).await;
        let disc = discussion("connection-b");

        generate_summary_on_demand(&state, &disc, 0, 1, &no_tokens(), false)
            .await
            .unwrap();
        set_catalog(&state, "connection-b", "model-b", &["video"]).await;
        let error = generate_summary_on_demand(&state, &disc, 0, 1, &no_tokens(), false)
            .await
            .unwrap_err();

        assert!(error.contains("unsupported"), "{error}");
        assert_eq!(provider.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn on_demand_summary_surfaces_mismatched_named_target_without_fallback() {
        let provider = MockServer::start().await;
        let mut selected = connection("connection-b", "model-b");
        selected.endpoint = Some(provider.uri());
        selected.economy_model = Some("model-b".into());
        selected.origin_preset = ExternalApiConnectionPreset::LiteLlm;
        let state = state_with_connections(vec![selected]).await;

        let error = generate_summary_on_demand(
            &state,
            &discussion("connection-b"),
            0,
            1,
            &no_tokens(),
            false,
        )
        .await
        .unwrap_err();

        assert_eq!(
            error,
            "External API connection connection-b does not match the selected agent"
        );
        assert!(provider.received_requests().await.unwrap().is_empty());
    }

    // KT-2451 (Claude 4) — an on-demand summary of a native agent's discussion
    // reads the room's level like a turn, whatever the switch: refused below
    // Full, in the discussion's language, and started at Full.
    #[tokio::test]
    #[serial_test::serial]
    async fn an_on_demand_summary_of_a_native_discussion_starts_only_at_full_access() {
        let state = state_with_connections(Vec::new()).await;
        let mut disc = discussion("unused");
        disc.agent = AgentType::OpenCode;
        disc.connection_id = None;
        disc.language = "fr".into();
        disc.participants = vec![AgentType::OpenCode];
        let _enabled = crate::core::config::test_native_enabled::set(&AgentType::OpenCode, true);
        let levels = [TrustLevel::Standard, TrustLevel::Full].into_iter();
        for (level, switch) in levels.flat_map(|level| [(level, false), (level, true)]) {
            let spawned = level == TrustLevel::Full;
            let id = disc.id.clone();
            state
                .db
                .with_conn(move |conn| {
                    crate::db::trust::set_level_for_tests(
                        conn,
                        crate::models::TrustScope::Room,
                        Some(&id),
                        level,
                        "t",
                    )
                })
                .await
                .unwrap();
            let capture = crate::acp::test_native_spawn::capture();
            let error = generate_summary_on_demand(&state, &disc, 0, 1, &no_tokens(), switch)
                .await
                .unwrap_err();
            let spawns = crate::acp::test_native_spawn::spawns();
            drop(capture);
            let case = format!("{level:?}, switch {switch}: {error}");
            assert_eq!(spawns.len(), usize::from(spawned), "{case}");
            if spawned {
                assert!(spawns[0].full_access, "{spawns:?}");
            } else {
                assert!(
                    error.contains("Accès complet") && error.contains("OpenCode"),
                    "{error}"
                );
            }
        }
    }

    // KT-2451 — Claude Code's summary of a project-less discussion runs
    // unconfined only at the room's Accès complet, never at a switch left on
    // after its level was lowered (the Access page never rewrites config.toml).
    #[cfg(unix)] // the stand-in claude is a /bin/sh script made executable
    #[tokio::test]
    #[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
    async fn an_on_demand_summary_by_claude_follows_the_room_level_not_the_switch() {
        if crate::core::env::is_docker() {
            return;
        }
        struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(value) => crate::core::child_env::set_var(name, value),
                        None => crate::core::child_env::remove_var(name),
                    }
                }
            }
        }
        let state = state_with_connections(Vec::new()).await;
        state.config.write().await.agents.claude_code.full_access = true;
        state
            .db
            .with_conn(|conn| {
                crate::db::trust::migrate_agent_switches_for_tests(
                    conn,
                    &[("ClaudeCode".into(), false)],
                )
            })
            .await
            .unwrap();
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("argv.log");
        let script = bin.path().join("claude");
        crate::core::test_mode::write_executable(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}'\n",
                log.display()
            ),
        );
        let _restore = Restore(
            ["PATH", "KRONN_ACP_ADAPTER_CLAUDE", "KRONN_TEMPLATES_DIR"]
                .into_iter()
                .map(|name| (name, crate::core::child_env::var_os(name)))
                .collect(),
        );
        let search_path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
            std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        crate::core::child_env::set_var("PATH", search_path);
        crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
        crate::core::child_env::set_var(
            "KRONN_TEMPLATES_DIR",
            std::path::Path::new(crate::BACKEND_DIR).join("../templates"),
        );
        let mut disc = discussion("unused");
        disc.agent = AgentType::ClaudeCode;
        disc.connection_id = None;
        disc.participants = vec![AgentType::ClaudeCode];
        for (level, unconfined) in [(TrustLevel::Standard, false), (TrustLevel::Full, true)] {
            let id = disc.id.clone();
            state
                .db
                .with_conn(move |conn| {
                    crate::db::trust::set_level_for_tests(
                        conn,
                        crate::models::TrustScope::Room,
                        Some(&id),
                        level,
                        "t",
                    )
                })
                .await
                .unwrap();
            let _ = std::fs::remove_file(&log);
            let summary =
                generate_summary_on_demand(&state, &disc, 0, 1, &no_tokens(), false).await;
            let started = std::fs::read_to_string(&log).unwrap_or_default();
            assert!(!started.trim().is_empty(), "{level:?}: {summary:?}");
            assert_eq!(
                started.contains("--dangerously-skip-permissions"),
                unconfined,
                "{level:?}: {started}"
            );
        }
    }

    // KT-2451 (NEON NIT9) — Codex's summary of a project-less discussion
    // follows the room's level too, its switch left on.
    #[cfg(unix)] // the stand-in codex is a /bin/sh script made executable
    #[tokio::test]
    #[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
    async fn an_on_demand_summary_by_codex_follows_the_room_level_not_the_switch() {
        if crate::core::env::is_docker() {
            return;
        }
        struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                for (name, value) in &self.0 {
                    match value {
                        Some(value) => crate::core::child_env::set_var(name, value),
                        None => crate::core::child_env::remove_var(name),
                    }
                }
            }
        }
        let state = state_with_connections(Vec::new()).await;
        state.config.write().await.agents.codex.full_access = true;
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("argv.log");
        let script = bin.path().join("codex");
        crate::core::test_mode::write_executable(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\necho done\n",
                log.display()
            ),
        );
        let _restore = Restore(
            ["PATH", "KRONN_ACP_ADAPTER_CODEX"]
                .into_iter()
                .map(|name| (name, crate::core::child_env::var_os(name)))
                .collect(),
        );
        let search_path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
            std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        crate::core::child_env::set_var("PATH", search_path);
        crate::core::child_env::set_var("KRONN_ACP_ADAPTER_CODEX", "0");
        let mut disc = discussion("unused");
        disc.agent = AgentType::Codex;
        disc.connection_id = None;
        disc.participants = vec![AgentType::Codex];
        for (level, unconfined) in [(TrustLevel::Standard, false), (TrustLevel::Full, true)] {
            let id = disc.id.clone();
            state
                .db
                .with_conn(move |conn| {
                    crate::db::trust::set_level_for_tests(
                        conn,
                        crate::models::TrustScope::Room,
                        Some(&id),
                        level,
                        "t",
                    )
                })
                .await
                .unwrap();
            let _ = std::fs::remove_file(&log);
            let summary =
                generate_summary_on_demand(&state, &disc, 0, 1, &no_tokens(), false).await;
            let started = std::fs::read_to_string(&log).unwrap_or_default();
            assert!(!started.trim().is_empty(), "{level:?}: {summary:?}");
            assert_eq!(
                started.contains("danger-full-access"),
                unconfined,
                "{level:?}: {started}"
            );
        }
    }

    #[tokio::test]
    async fn launch_snapshot_selects_named_b_not_same_agent_a() {
        let state = state_with_connections(vec![
            connection("connection-a", "model-a"),
            connection("connection-b", "model-b"),
        ])
        .await;
        let tiers = state.config.read().await.agents.model_tiers.clone();

        let (selected, model) = checked_launch_connection(
            &state,
            &AgentType::Custom,
            Some("connection-b"),
            ModelTier::Default,
            &tiers,
        )
        .await
        .unwrap();

        assert_eq!(selected.unwrap().id, "connection-b");
        assert_eq!(model.as_deref(), Some("model-b"));
    }

    #[tokio::test]
    async fn launch_snapshot_refuses_deleted_named_connection() {
        let state = state_with_connections(vec![]).await;
        let tiers = state.config.read().await.agents.model_tiers.clone();
        let error = checked_launch_connection(
            &state,
            &AgentType::Custom,
            Some("deleted-connection"),
            ModelTier::Default,
            &tiers,
        )
        .await
        .unwrap_err();

        assert!(error.contains("deleted-connection"), "{error}");
    }

    fn missing_agents(requested: &[AgentType], usable: &[AgentType]) -> Vec<AgentType> {
        requested
            .iter()
            .filter(|a| {
                !usable
                    .iter()
                    .any(|u| std::mem::discriminant(u) == std::mem::discriminant(*a))
            })
            .cloned()
            .collect()
    }

    #[test]
    fn empty_requested_yields_empty_missing() {
        let usable = vec![AgentType::ClaudeCode, AgentType::Vibe];
        assert!(missing_agents(&[], &usable).is_empty());
    }

    #[test]
    fn all_usable_yields_empty_missing() {
        let usable = vec![AgentType::ClaudeCode, AgentType::Codex];
        let req = vec![AgentType::ClaudeCode, AgentType::Codex];
        assert!(missing_agents(&req, &usable).is_empty());
    }

    #[test]
    fn one_uninstalled_principal_is_flagged() {
        // Discussion's primary agent (Vibe) was uninstalled after the user
        // picked debate participants. The orchestration handler appends the
        // primary at the end — without this validation it would crash
        // mid-debate trying to spawn a non-existent binary.
        let usable = vec![AgentType::ClaudeCode, AgentType::Codex];
        let req = vec![AgentType::ClaudeCode, AgentType::Codex, AgentType::Vibe];
        let missing = missing_agents(&req, &usable);
        assert_eq!(missing.len(), 1);
        assert!(matches!(missing[0], AgentType::Vibe));
    }

    #[test]
    fn empty_usable_flags_everything() {
        let req = vec![AgentType::ClaudeCode, AgentType::Codex, AgentType::Vibe];
        let missing = missing_agents(&req, &[]);
        assert_eq!(missing.len(), 3);
    }

    #[test]
    fn orchestration_uses_each_initial_target_tier_with_discussion_fallback() {
        let targets = vec![
            MessageTarget::agent(AgentType::Codex).with_tier(ModelTier::Reasoning),
            MessageTarget::agent(AgentType::Ollama).with_tier(ModelTier::Economy),
        ];

        assert_eq!(
            target_tier(&AgentType::Codex, None, &targets, ModelTier::Default),
            ModelTier::Reasoning,
        );
        assert_eq!(
            target_tier(&AgentType::Ollama, None, &targets, ModelTier::Default),
            ModelTier::Economy,
        );
        assert_eq!(
            target_tier(&AgentType::ClaudeCode, None, &targets, ModelTier::Default),
            ModelTier::Default,
        );
    }

    #[test]
    fn target_tier_disambiguates_custom_connections() {
        // KT-545 DoD #4: two different named connections both project to
        // `AgentType::Custom` — matching by agent type alone would pick
        // whichever came first, silently applying the wrong tier.
        let targets = vec![
            MessageTarget::agent(AgentType::Custom)
                .with_connection("conn-groq")
                .with_tier(ModelTier::Reasoning),
            MessageTarget::agent(AgentType::Custom)
                .with_connection("conn-together")
                .with_tier(ModelTier::Economy),
        ];

        assert_eq!(
            target_tier(
                &AgentType::Custom,
                Some("conn-groq"),
                &targets,
                ModelTier::Default
            ),
            ModelTier::Reasoning,
        );
        assert_eq!(
            target_tier(
                &AgentType::Custom,
                Some("conn-together"),
                &targets,
                ModelTier::Default
            ),
            ModelTier::Economy,
        );
        assert_eq!(
            target_tier(&AgentType::Custom, Some("conn-unknown"), &targets, ModelTier::Default),
            ModelTier::Default,
            "a connection absent from the initial targets must fall back, never borrow another connection's tier"
        );
    }

    #[test]
    fn orchestration_keeps_the_discussions_sticky_primary_connection() {
        let requested = vec![
            OrchestrationParticipant {
                agent_type: AgentType::Codex,
                connection_id: None,
            },
            OrchestrationParticipant {
                agent_type: AgentType::Custom,
                connection_id: Some("request-connection".into()),
            },
        ];

        assert_eq!(
            primary_connection_id(
                Some("discussion-connection"),
                &requested,
                &AgentType::Custom
            ),
            Some("discussion-connection".into()),
            "a request cannot redirect the primary Custom agent to another endpoint"
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod error_hint_tests {
    use super::{
        announced_quota_reset, detect_agent_error_hint, is_hard_quota_exhausted,
        is_transient_provider_overload,
    };
    use crate::models::AgentType;

    fn utc(stamp: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(stamp)
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    #[test]
    fn a_claude_refusal_announces_its_reset_in_the_zone_it_names() {
        // KT-838: the refusal seen on 26-27/09. Paris is UTC+2 in September.
        let refusal = "You've hit your limit · resets 4:20pm (Europe/Paris)";
        assert!(is_hard_quota_exhausted(refusal));
        assert_eq!(
            announced_quota_reset(refusal, utc("2026-09-27T10:00:00Z")),
            Some(utc("2026-09-27T14:20:00Z"))
        );
        // Already past today in that zone: the next occurrence.
        assert_eq!(
            announced_quota_reset(refusal, utc("2026-09-27T15:00:00Z")),
            Some(utc("2026-09-28T14:20:00Z"))
        );
        // The hour alone, and the 12-hour clock's two midpoints.
        assert_eq!(
            announced_quota_reset("resets 4pm (Europe/Paris)", utc("2026-09-27T10:00:00Z")),
            Some(utc("2026-09-27T14:00:00Z"))
        );
        assert_eq!(
            announced_quota_reset("resets 12am (UTC)", utc("2026-09-27T10:00:00Z")),
            Some(utc("2026-09-28T00:00:00Z"))
        );
        assert_eq!(
            announced_quota_reset("resets 12:30pm (UTC)", utc("2026-09-27T10:00:00Z")),
            Some(utc("2026-09-27T12:30:00Z"))
        );
    }

    #[test]
    fn a_dated_reset_resolves_to_that_day_and_rolls_over_the_new_year() {
        assert_eq!(
            announced_quota_reset(
                "You've hit your limit · resets Oct 3, 4pm (Europe/Paris)",
                utc("2026-09-27T10:00:00Z")
            ),
            Some(utc("2026-10-03T14:00:00Z"))
        );
        assert_eq!(
            announced_quota_reset("resets Jan 2 at 9am (UTC)", utc("2026-12-30T10:00:00Z")),
            Some(utc("2027-01-02T09:00:00Z"))
        );
    }

    #[test]
    fn a_reset_that_cannot_be_trusted_is_not_announced() {
        let now = utc("2026-09-27T10:00:00Z");
        // No zone: the backend's own zone says nothing about the user's.
        assert_eq!(announced_quota_reset("resets 4:20pm", now), None);
        assert_eq!(
            announced_quota_reset("resets 4:20pm (Nowhere/Land)", now),
            None
        );
        // Not a wall-clock time, or not a reset at all.
        assert_eq!(announced_quota_reset("resets in 3 hours (UTC)", now), None);
        assert_eq!(announced_quota_reset("You've hit your limit", now), None);
        assert_eq!(announced_quota_reset("resets 13pm (UTC)", now), None);
        assert_eq!(announced_quota_reset("resets 4:75pm (UTC)", now), None);
        // A date so far out it is a misparse rather than a quota window.
        assert_eq!(announced_quota_reset("resets Dec 30, 4pm (UTC)", now), None);
    }

    #[test]
    fn a_529_from_claude_code_is_worth_retrying() {
        // The exact wording seen in the transcripts of issue 202.
        assert!(is_transient_provider_overload("API Error: 529 Overloaded"));
        // And the shape Kronn itself persists.
        assert!(is_transient_provider_overload(
            "[Agent provider error]\n\nOverloaded\n\n(HTTP 529; terminal_reason=api_error)"
        ));
    }

    #[test]
    fn every_native_agent_credit_wording_is_a_hard_quota() {
        // KT-1517 — the shapes a Codex or Claude Code turn ends on when the
        // account is out of credits: none may read as silence or as a transient
        // failure worth retrying.
        for out in [
            "ERROR: You've hit your usage limit. Upgrade to Pro or try again in 2 hours 13 minutes.",
            "You exceeded your current quota, please check your plan and billing details.",
            "{\"error\":{\"type\":\"insufficient_quota\",\"code\":\"insufficient_quota\"}}",
            "Your credit balance is too low to access the Anthropic API.",
            "You're out of extra usage · resets 4pm (Europe/Paris)",
            "5-hour limit reached ∙ resets 3pm",
            "Weekly limit reached ∙ resets Oct 3, 4pm",
            "billing_hard_limit_reached",
        ] {
            assert!(is_hard_quota_exhausted(out), "{out}");
            assert!(!is_transient_provider_overload(out), "{out}");
            assert!(
                detect_agent_error_hint(out, &AgentType::Codex)
                    .is_some_and(|hint| hint.contains("Limite du plan atteinte")),
                "{out}"
            );
        }
        // Shared-capacity saturation and plain rate limits stay out.
        assert!(!is_hard_quota_exhausted("request limit reached"));
        assert!(!is_hard_quota_exhausted("Rate limit reached for requests"));
    }

    #[test]
    fn a_plan_limit_is_never_retried_as_an_overload() {
        // Retrying a spend limit only burns another call for the same refusal.
        let out = "You've hit your org's monthly spend limit · run /usage-credits";
        assert!(is_hard_quota_exhausted(out));
        assert!(!is_transient_provider_overload(out));
    }

    #[test]
    fn shared_capacity_saturation_counts_as_transient() {
        // The wordings is_hard_quota_exhausted deliberately excludes.
        assert!(is_transient_provider_overload("ResourceExhausted"));
        assert!(is_transient_provider_overload(
            "worker local total request limit"
        ));
    }

    #[test]
    fn bare_digits_never_trigger_a_retry() {
        // 529 turns up in ids, token counts and durations; matching it alone
        // would spend an API call on a run that simply failed.
        assert!(!is_transient_provider_overload(
            "run 3f529abc finished with 1529 tokens in 529 ms"
        ));
        assert!(!is_transient_provider_overload(
            "[Agent exited with error] no such file"
        ));
    }

    #[test]
    fn fable_monthly_spend_429_is_hard_quota_not_transient_rate_limit() {
        let out = "[Agent provider error]\n\nYou've hit your org's monthly spend limit · run /usage-credits to manage your plan.\n\n(HTTP 429; terminal_reason=api_error)";
        assert!(is_hard_quota_exhausted(out));
        let hint = detect_agent_error_hint(out, &AgentType::ClaudeCode)
            .expect("monthly spend limit must be actionable");
        assert!(hint.contains("Limite du plan atteinte"), "got: {hint}");
        assert!(
            !hint.contains("Wait a few minutes"),
            "must not advise a futile retry: {hint}"
        );
    }

    #[test]
    fn rate_limit_for_gemini_points_at_google_status() {
        // Pin user-reported bug 2026-05-10: every error hint pointed at
        // `status.anthropic.com` regardless of which agent failed, which
        // confused Gemini / Codex / Copilot users hitting a real
        // upstream outage on the wrong provider.
        let stderr = "API error: 429 too many requests";
        let hint = detect_agent_error_hint(stderr, &AgentType::GeminiCli)
            .expect("rate-limit pattern should match");
        assert!(
            hint.contains("Rate limit reached"),
            "hint header missing: {hint}"
        );
        assert!(
            hint.contains("status.cloud.google.com"),
            "Gemini hint must point at Google status, got: {hint}"
        );
        assert!(
            !hint.contains("status.anthropic.com"),
            "Gemini hint must NOT mention Anthropic status: {hint}"
        );
    }

    #[test]
    fn rate_limit_for_codex_points_at_openai_status() {
        let hint = detect_agent_error_hint("rate_limit_exceeded", &AgentType::Codex)
            .expect("rate-limit pattern should match");
        assert!(hint.contains("status.openai.com"), "got: {hint}");
    }

    #[test]
    fn rate_limit_for_claude_keeps_anthropic_status() {
        let hint = detect_agent_error_hint("rate limit reached", &AgentType::ClaudeCode)
            .expect("rate-limit pattern should match");
        assert!(hint.contains("status.anthropic.com"), "got: {hint}");
    }

    #[test]
    fn server_overloaded_for_copilot_points_at_github_status() {
        let hint = detect_agent_error_hint("server overloaded 529", &AgentType::CopilotCli)
            .expect("overloaded pattern should match");
        assert!(hint.contains("githubstatus.com"), "got: {hint}");
    }

    #[test]
    fn ollama_provider_line_mentions_local_server() {
        // Ollama is local — pointing users at a "provider status URL"
        // would be misleading. We surface a "check the local server"
        // hint instead.
        let hint = detect_agent_error_hint("rate limit", &AgentType::Ollama)
            .expect("rate-limit pattern should match");
        assert!(hint.contains("Local Ollama server"), "got: {hint}");
    }

    // ── Coverage on other error patterns ────────────────────────────

    #[test]
    fn mcp_config_error_surfaces_actionable_hint() {
        let hint =
            detect_agent_error_hint("Invalid MCP configuration: foo", &AgentType::ClaudeCode)
                .expect("MCP config pattern should match");
        assert!(hint.contains("MCP"), "hint should mention MCP: {hint}");
        assert!(
            hint.contains("Refresh") || hint.contains("re-sync"),
            "hint should suggest re-sync: {hint}"
        );
    }

    #[test]
    fn mcp_server_failed_to_start_pattern_matches() {
        let hint = detect_agent_error_hint(
            "MCP server github failed to start: command not found",
            &AgentType::ClaudeCode,
        )
        .expect("MCP server pattern should match");
        assert!(hint.contains("MCP"));
    }

    #[test]
    fn auth_error_401_returns_session_hint() {
        let hint = detect_agent_error_hint("API error: 401 Unauthorized", &AgentType::ClaudeCode)
            .expect("401 should match");
        assert!(
            hint.contains("session") || hint.contains("API key"),
            "auth error should mention session/key: {hint}"
        );
        assert!(hint.contains("/login"), "should suggest /login command");
    }

    #[test]
    fn auth_error_authentication_error_keyword() {
        // Common Anthropic SDK error string.
        let hint = detect_agent_error_hint(
            "authentication_error: invalid token",
            &AgentType::ClaudeCode,
        )
        .expect("authentication_error should match");
        assert!(hint.contains("session") || hint.contains("API key"));
    }

    #[test]
    fn auth_error_invalid_x_api_key_pattern() {
        let hint = detect_agent_error_hint("Invalid x-api-key header", &AgentType::Codex)
            .expect("x-api-key should match");
        assert!(hint.contains("session") || hint.contains("API key"));
    }

    #[test]
    fn server_overloaded_pattern_covers_capacity_keyword() {
        let hint = detect_agent_error_hint("server at capacity", &AgentType::ClaudeCode)
            .expect("capacity should match overloaded");
        assert!(
            hint.contains("overloaded") || hint.contains("at capacity"),
            "got: {hint}"
        );
    }

    #[test]
    fn server_overloaded_server_busy_keyword() {
        let hint = detect_agent_error_hint("server_busy: try again", &AgentType::ClaudeCode)
            .expect("server_busy should match");
        assert!(hint.contains("overloaded") || hint.contains("Retry"));
    }

    #[test]
    fn server_error_500_pattern_matches() {
        let hint = detect_agent_error_hint(
            "API error: 500 Internal Server Error",
            &AgentType::ClaudeCode,
        )
        .expect("500 should match");
        assert!(hint.contains("server error") || hint.contains("unavailable"));
    }

    #[test]
    fn server_error_502_pattern_matches() {
        let hint = detect_agent_error_hint("502 Bad Gateway", &AgentType::Codex)
            .expect("502 should match");
        assert!(hint.contains("server error") || hint.contains("unavailable"));
    }

    #[test]
    fn server_error_503_pattern_matches() {
        let hint = detect_agent_error_hint("503 Service Unavailable", &AgentType::ClaudeCode)
            .expect("503 should match");
        assert!(hint.contains("server error") || hint.contains("unavailable"));
    }

    #[test]
    fn quota_exhausted_insufficient_quota_matches() {
        let hint =
            detect_agent_error_hint("insufficient_quota: free tier exhausted", &AgentType::Codex)
                .expect("quota should match");
        assert!(
            hint.contains("Limite du plan") || hint.to_lowercase().contains("quota"),
            "got: {hint}"
        );
    }

    #[test]
    fn quota_codex_usage_limit_wording_matches() {
        // The EXACT Codex (ChatGPT plan) wording that slipped through before.
        let out = "ERROR: You've hit your usage limit. Upgrade to Pro \
                   (https://chatgpt.com/explore/pro), visit … to purchase more credits \
                   or try again at 5:04 PM.";
        let hint = detect_agent_error_hint(out, &AgentType::Codex).expect("usage limit must match");
        assert!(
            hint.contains("Limite du plan atteinte"),
            "clean headline, got: {hint}"
        );
        // The "try again at <time>" is surfaced so the user knows when.
        assert!(hint.contains("5:04 PM"), "retry time surfaced, got: {hint}");
        assert!(is_hard_quota_exhausted(out));
    }

    #[test]
    fn nvidia_worker_saturation_is_overload_not_a_quota_problem() {
        // Observed in a room: "NVIDIA error: ResourceExhausted: Worker local total
        // request limit reached (16/16)". It reads like a billing problem and is
        // not one — the pod serving that model was momentarily full (a retry a
        // minute later succeeded on the same model). Classifying it as a quota
        // issue would send the user to buy credits they already have.
        let out = "[Agent exited with error] (exit code: Some(1))\n\nNVIDIA error: \
                   ResourceExhausted: Worker local total request limit reached (16/16)";
        let hint = detect_agent_error_hint(out, &AgentType::Nvidia)
            .expect("worker saturation must be recognised");
        assert!(
            hint.contains("Servers overloaded") || hint.contains("capacity"),
            "must read as transient saturation: {hint}"
        );
        assert!(
            !hint.to_lowercase().contains("credit") && !hint.to_lowercase().contains("quota"),
            "must NOT be presented as a billing problem: {hint}"
        );
        assert!(
            !is_hard_quota_exhausted(out),
            "shared NVIDIA worker saturation must remain retryable"
        );
    }

    #[test]
    fn quota_payment_required_402_matches() {
        let hint = detect_agent_error_hint("Payment required: 402", &AgentType::ClaudeCode)
            .expect("402 should match");
        assert!(hint.contains("Limite du plan") || hint.to_lowercase().contains("crédit"));
    }

    #[test]
    fn network_econnrefused_pattern_matches() {
        let hint =
            detect_agent_error_hint("Error: ECONNREFUSED 127.0.0.1:443", &AgentType::ClaudeCode)
                .expect("ECONNREFUSED should match");
        assert!(hint.contains("Network"));
    }

    #[test]
    fn network_dns_resolution_matches() {
        let hint = detect_agent_error_hint(
            "DNS resolution failed for api.anthropic.com",
            &AgentType::ClaudeCode,
        )
        .expect("DNS pattern should match");
        assert!(hint.contains("Network"));
    }

    #[test]
    fn network_timeout_pattern_matches() {
        let hint = detect_agent_error_hint("Request timed out after 30s", &AgentType::ClaudeCode)
            .expect("timeout should match");
        assert!(hint.contains("Network"));
    }

    #[test]
    fn permission_denied_pattern_matches() {
        let hint = detect_agent_error_hint(
            "Error: permission denied on /workspace/repos",
            &AgentType::ClaudeCode,
        )
        .expect("permission denied should match");
        assert!(hint.contains("Permission denied"), "got: {hint}");
        assert!(
            hint.contains("KRONN_REPOS_DIR") || hint.contains("Docker"),
            "should give actionable Docker/repos guidance: {hint}"
        );
    }

    #[test]
    fn a_gateway_timeout_is_an_http_response() {
        let hint = detect_agent_error_hint(
            "LiteLLM error 504 Gateway Timeout after 3 attempts: service unavailable",
            &AgentType::LiteLlm,
        )
        .unwrap();
        assert!(
            hint.contains("504") && !hint.contains("Network error"),
            "{hint}"
        );
    }

    #[test]
    fn no_match_returns_none() {
        // A generic error that doesn't match any pattern should yield
        // None so the caller can fall back to the raw stderr.
        let result = detect_agent_error_hint("something unspecific", &AgentType::ClaudeCode);
        assert!(result.is_none());
    }

    #[test]
    fn empty_output_returns_none() {
        assert!(detect_agent_error_hint("", &AgentType::ClaudeCode).is_none());
    }

    #[test]
    fn case_insensitive_match() {
        // Production errors come in mixed case (HTTP server messages,
        // stderr, JSON error objects). All matchers must be case-insensitive.
        let hint = detect_agent_error_hint("RATE LIMIT REACHED", &AgentType::ClaudeCode);
        assert!(hint.is_some(), "uppercase rate limit should still match");
    }

    // ── provider_status_line — per-agent URL contract ─────────────────

    #[test]
    fn provider_status_returns_anthropic_for_claude_code_via_rate_limit_hint() {
        let hint = detect_agent_error_hint("rate limit", &AgentType::ClaudeCode).unwrap();
        assert!(hint.contains("status.anthropic.com"));
    }

    #[test]
    fn provider_status_returns_openai_for_codex_via_rate_limit_hint() {
        let hint = detect_agent_error_hint("rate limit", &AgentType::Codex).unwrap();
        assert!(hint.contains("status.openai.com"));
    }

    #[test]
    fn provider_status_returns_gemini_status_url() {
        let hint = detect_agent_error_hint("rate limit", &AgentType::GeminiCli).unwrap();
        assert!(hint.contains("status.cloud.google.com"));
    }

    #[test]
    fn provider_status_returns_github_for_copilot() {
        let hint = detect_agent_error_hint("rate limit", &AgentType::CopilotCli).unwrap();
        assert!(hint.contains("githubstatus.com"));
    }

    #[test]
    fn provider_status_vibe_points_at_mistral_status() {
        let hint = detect_agent_error_hint("rate limit", &AgentType::Vibe).unwrap();
        assert!(hint.contains("status.mistral.ai"));
    }

    #[test]
    fn provider_status_kiro_points_at_kiro_dev() {
        let hint = detect_agent_error_hint("rate limit", &AgentType::Kiro).unwrap();
        assert!(hint.contains("kiro.dev"));
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod debate_context_tests {
    use super::*;
    use crate::models::{DiscussionMessage, MessageChannel, MessageRole};

    fn msg(role: MessageRole, content: &str) -> DiscussionMessage {
        DiscussionMessage {
            recovered_partial: false,
            id: "m".into(),
            role,
            channel: MessageChannel::Main,
            content: content.to_string(),
            agent_type: None,
            timestamp: chrono::Utc::now(),
            tokens_used: 0,
            session_tokens_at_message: None,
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
        }
    }

    #[test]
    fn a_short_conversation_is_passed_whole() {
        let msgs = vec![
            msg(MessageRole::User, "question"),
            msg(MessageRole::Agent, "answer"),
        ];
        let ctx = build_debate_context(&msgs);
        assert!(ctx.contains("question"));
        assert!(ctx.contains("answer"));
        assert!(!ctx.contains("omitted"));
    }

    #[test]
    fn a_long_conversation_is_bounded() {
        // The defect this fixes: unbounded, this string reached 1 320 210 bytes
        // on the real database — a whole history, billed to a model on every
        // debate.
        let big = "x".repeat(5_000);
        let msgs: Vec<_> = (0..500).map(|_| msg(MessageRole::Agent, &big)).collect();
        let ctx = build_debate_context(&msgs);
        assert!(
            ctx.len() <= 32_000,
            "{} B — the ceiling is not holding",
            ctx.len()
        );
    }

    #[test]
    fn the_end_of_the_conversation_is_what_survives() {
        // The debate answers the LAST question, so the messages next to it are
        // the ones that bear on it. Keeping the oldest would drop exactly the
        // context that matters.
        let big = "y".repeat(20_000);
        let msgs = vec![
            msg(MessageRole::Agent, &format!("OLDEST {big}")),
            msg(MessageRole::Agent, &format!("NEWEST {big}")),
        ];
        let ctx = build_debate_context(&msgs);
        assert!(ctx.contains("NEWEST"), "the newest message was dropped");
        assert!(
            !ctx.contains("OLDEST"),
            "the oldest survived over the newest"
        );
    }

    #[test]
    fn a_truncated_history_says_so() {
        // A summariser told its history is partial can qualify its answer. One
        // told nothing presents a fragment as the whole conversation.
        let big = "z".repeat(20_000);
        let msgs: Vec<_> = (0..5).map(|_| msg(MessageRole::Agent, &big)).collect();
        let ctx = build_debate_context(&msgs);
        assert!(
            ctx.contains("omitted"),
            "a silent truncation: {}",
            &ctx[..80]
        );
        assert!(ctx.contains("not all of it"));
    }

    #[test]
    fn system_messages_are_left_out_and_not_counted_as_dropped() {
        // They carry tool-call noise, not conversation — and counting them as
        // "omitted" would overstate what was lost.
        let msgs = vec![
            msg(MessageRole::System, "[tool call]"),
            msg(MessageRole::User, "question"),
        ];
        let ctx = build_debate_context(&msgs);
        assert!(!ctx.contains("[tool call]"));
        assert!(!ctx.contains("omitted"));
    }

    #[test]
    fn an_empty_history_is_an_empty_string() {
        assert_eq!(build_debate_context(&[]), "");
    }

    #[test]
    fn one_oversized_message_does_not_produce_an_empty_context() {
        // Everything is dropped, so the caller must at least learn that rather
        // than receive a blank string that reads as "no prior conversation".
        let huge = "w".repeat(100_000);
        let ctx = build_debate_context(&[msg(MessageRole::Agent, &huge)]);
        assert!(ctx.contains("omitted"), "a total drop went unannounced");
    }
}
/// [`debate_access`]'s verdict alone, for the tests that read only that.
#[cfg(all(test, feature = "full-tests"))]
pub(crate) fn debate_full_access(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    agent: &AgentType,
    has_project: bool,
    own_overlaps: bool,
    switch_on: bool,
) -> anyhow::Result<bool> {
    debate_access(
        conn,
        discussion_id,
        agent,
        has_project,
        own_overlaps,
        switch_on,
    )
    .map(|(full, _)| full)
}

/// KT-2103 — whether a debate participant runs unconfined: the decision of a room
/// turn (level of (room, agent), the switch lifting only where no human set one).
/// A native agent's switch is its enable, and an HTTP agent keeps its switch.
/// For a confined Claude Code or Codex turn, also the room decision the runner
/// confines it with, its registered projects read (Argon N1): a debate turn is
/// held like a room turn on its own repository.
pub(crate) fn debate_access(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    agent: &AgentType,
    has_project: bool,
    own_overlaps: bool,
    switch_on: bool,
) -> anyhow::Result<(bool, Option<crate::core::access::EffectiveAccess>)> {
    let native = runner::requires_explicit_full_access(agent);
    if !native && !matches!(agent, AgentType::ClaudeCode | AgentType::Codex) {
        return Ok((switch_on, None));
    }
    if has_project {
        if own_overlaps {
            return Ok((false, None));
        }
        let level = crate::core::access_launch::room_level(
            conn,
            discussion_id,
            agent,
            switch_on && !native,
        )?;
        let own = crate::core::access::ProjectInput {
            project_id: None,
            kind: crate::core::access::ProjectKind::Own,
            checkout: crate::models::discussion_scope::CheckoutState::Openable,
            overlaps_kronn_data: false,
        };
        let mut access = crate::core::access_launch::discussion_access(
            agent,
            level,
            crate::core::config::saved_native_enabled(agent),
            &[own],
        );
        let full = access.confinement == crate::core::access::Confinement::None;
        // KT-2451 — a native launch reads its decision: it starts only at Full.
        if native {
            return Ok((full, Some(access)));
        }
        if full {
            return Ok((full, None));
        }
        if matches!(
            access.confinement,
            crate::core::access::Confinement::ClaudeSandbox
                | crate::core::access::Confinement::KronnCodexProfile
        ) {
            match crate::db::projects::list_projects(conn) {
                Ok(projects) => {
                    access.registered = projects
                        .into_iter()
                        .filter(|project| !project.path.trim().is_empty())
                        .map(|project| crate::core::scanner::resolve_host_path(&project.path))
                        .collect();
                }
                Err(error) => access.registered_unread = Some(error.to_string()),
            }
        }
        return Ok((false, Some(access)));
    }
    if native {
        let level = crate::core::access_launch::room_level(conn, discussion_id, agent, false)?;
        let enabled = crate::core::config::saved_native_enabled(agent);
        let access = crate::core::access_launch::discussion_access(agent, level, enabled, &[]);
        return Ok((
            access.confinement == crate::core::access::Confinement::None,
            Some(access),
        ));
    }
    let level = crate::core::access_launch::room_level(conn, discussion_id, agent, switch_on)?;
    Ok((level.0 == TrustLevel::Full, None))
}

/// KT-2451 — a native launch refused by the runner, in the discussion's
/// language; any other start error unchanged.
fn native_start_error(error: String, agent: &AgentType, language: &str) -> String {
    if error.starts_with(runner::NATIVE_FULL_ACCESS_REQUIRED) {
        runner::native_refusal_in(&error, agent, language)
    } else {
        error
    }
}

/// The debate's stop, under a key of its own: the bare discussion id belongs to
/// a native peer's run (`try_insert`), which a shared key would overwrite and
/// whose drop would remove the debate's. `stop_running_turn` cancels both.
pub(crate) fn debate_cancel_guard(state: &AppState, discussion_id: &str) -> crate::CancelGuard {
    crate::CancelGuard::insert(
        &state.cancel_registry,
        super::messaging::debate_cancel_key(discussion_id),
    )
}

/// [`debate_access`] read now, before one spawn: the switch from the config in
/// memory, the level from the database. KT-2451 — a turn that reads its level
/// never runs at one nobody decided: an unread level, or a work dir over
/// Kronn's data, refuses it.
async fn debate_turn_access(
    state: &AppState,
    discussion_id: &str,
    agent: &AgentType,
    has_project: bool,
    own_overlaps: bool,
    over_kronn_data: bool,
) -> Result<(bool, Option<crate::core::access::EffectiveAccess>), LevelRefusal> {
    let reads_level = runner::requires_explicit_full_access(agent)
        || matches!(agent, AgentType::ClaudeCode | AgentType::Codex);
    if reads_level && over_kronn_data {
        return Err(LevelRefusal::OverKronnData);
    }
    let switch_on = state.config.read().await.agents.full_access_for(agent);
    let (did, agent) = (discussion_id.to_owned(), agent.clone());
    match state
        .db
        .with_read_conn(move |conn| {
            debate_access(conn, &did, &agent, has_project, own_overlaps, switch_on)
        })
        .await
    {
        Ok(access) => Ok(access),
        Err(error) if reads_level => {
            tracing::warn!("Unable to read the access level; the debate turn is refused: {error}");
            Err(LevelRefusal::Unread)
        }
        Err(error) => {
            tracing::warn!(
                "Unable to read the debate turn's settings; it runs without Accès complet: {error}"
            );
            Ok((false, None))
        }
    }
}

/// A refused debate turn leaves the card a refused room turn leaves, once per
/// agent and cause; the debate goes on without it.
async fn show_debate_refusal(
    state: &AppState,
    discussion_id: &str,
    (agent, tier): (&AgentType, ModelTier),
    refusal: LevelRefusal,
    language: &str,
    shown: &mut Vec<(AgentType, LevelRefusal)>,
) {
    if shown.contains(&(agent.clone(), refusal)) {
        return;
    }
    shown.push((agent.clone(), refusal));
    let start = super::start_refusal::RefusedStart {
        discussion_id,
        agent_type: agent,
        model: None,
        tier,
        dispatch_id: None,
        tracked_dispatch: false,
        reply_to: None,
    };
    let content = super::start_refusal::level_refusal_card(refusal, language, tier, None);
    let message = super::start_refusal::refusal_message(&start, content);
    let did = discussion_id.to_owned();
    if let Err(error) = state
        .db
        .with_conn(move |conn| crate::db::discussions::insert_message(conn, &did, &message))
        .await
    {
        tracing::error!("Failed to save the refused debate turn's card: {error}");
    }
}

/// The last messages of `raw` that fit in 800 bytes: the debate's context when
/// no summary is made.
fn recent_context(raw: &str) -> String {
    let lines: Vec<&str> = raw.split("\n\n").filter(|s| !s.is_empty()).collect();
    let mut fallback = String::new();
    for line in lines.iter().rev() {
        if fallback.len() + line.len() + 2 > 800 {
            break;
        }
        fallback = if fallback.is_empty() {
            line.to_string()
        } else {
            format!("{}\n\n{}", line, fallback)
        };
    }
    fallback
}

#[cfg(all(test, feature = "full-tests", unix))] // a #!/bin/sh stand-in agent, chmod +x
#[path = "orchestration_level_refusal_tests.rs"]
mod level_refusal_tests;
