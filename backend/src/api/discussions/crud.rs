// CRUD endpoints for the `Discussion` resource: list / get / create
// (with optional Isolated worktree spin-up) / update (title, archive,
// pin, skill/profile/directive bindings, project move, tier change,
// agent switch with system message) / delete (with worktree cleanup) /
// share (with peer broadcast) / delete-last / edit-last.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use uuid::Uuid;

use crate::db::discussion_questions::{with_pending_counts, DiscussionListItem};
use crate::models::*;
use crate::AppState;

use super::MAX_TITLE_LEN;

fn model_refusal<T: serde::Serialize>(detail: String) -> ApiResponse<T> {
    ApiResponse::err_coded(ApiErrorCode::QuickModelInvalid, detail).with_error_params(
        [(
            "max".into(),
            crate::models::setup::MAX_MODEL_ID_CHARS.to_string(),
        )]
        .into(),
    )
}

fn directive_refusal<T: serde::Serialize>(pairs: String) -> ApiResponse<T> {
    ApiResponse::err_coded(
        ApiErrorCode::DiscussionDirectives,
        format!("Conflicting directives: {pairs}"),
    )
    .with_error_params([("pairs".into(), pairs)].into())
}

pub async fn list(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Query(pq): Query<PaginationQuery>,
) -> Json<ApiResponse<Vec<DiscussionListItem>>> {
    // A Kronn-launched agent lists its project's and its own discussions,
    // filtered in the query so its pages are full.
    if let Some(axum::Extension(caller)) = bridge {
        let (limit, offset) = if pq.page > 0 {
            let per_page = pq.per_page.min(200);
            (Some(per_page), Some((pq.page - 1) * per_page))
        } else {
            (None, None)
        };
        return match state
            .db
            .with_read_conn(move |conn| {
                let discussions = crate::db::discussions::list_discussions_for_bridge(
                    conn,
                    caller.project.as_deref(),
                    &caller.own_discussions,
                    limit,
                    offset,
                )?;
                with_pending_counts(conn, discussions)
            })
            .await
        {
            Ok(discussions) => Json(ApiResponse::ok(discussions)),
            Err(e) => Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            )),
        };
    }
    // page > 0 → paginated response; page == 0 (default) → return all
    // (backward compat for frontend polling). See PaginationQuery doc.
    if pq.page > 0 {
        let page = pq.page;
        let per_page = pq.per_page.min(200);
        let offset = (page - 1) * per_page;
        // ADR-001 O2 — dashboard/sidebar polling read, off the write path.
        return match state
            .db
            .with_read_conn(move |conn| {
                let discussions = crate::db::discussions::list_discussions_paginated(
                    conn,
                    Some(per_page),
                    Some(offset),
                )?;
                with_pending_counts(conn, discussions)
            })
            .await
        {
            Ok(discussions) => Json(ApiResponse::ok(discussions)),
            Err(e) => Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            )),
        };
    }
    match state
        .db
        .with_read_conn(|conn| {
            let discussions = crate::db::discussions::list_discussions(conn)?;
            with_pending_counts(conn, discussions)
        })
        .await
    {
        Ok(discussions) => Json(ApiResponse::ok(discussions)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// The detail the transcript renders: discussion, dispatches, targets and the
/// in-flight checkpoint.
fn load_detail(
    conn: &rusqlite::Connection,
    id: &str,
    rooms: &crate::workflows::step_room::WorkflowStepRooms,
) -> anyhow::Result<Option<crate::models::DiscussionDetail>> {
    let id = id.to_string();
    let Some(discussion) = crate::db::discussions::get_discussion(conn, &id)? else {
        return Ok(None);
    };
    let active_agent_dispatches =
        crate::db::agent_dispatch::list_active_for_discussion(conn, &id, &discussion.agent)?;
    // KT-1252 — the persisted steps, with their live-progress run and the
    // runs that will enter this room once their preparation is done.
    let active_workflow_steps = rooms.project(
        conn,
        &id,
        crate::db::workflow_step_rooms::list_active_for_discussion(conn, &id)?,
    );
    let workflow_step_authors = crate::db::workflow_step_rooms::message_authors(conn, &id)?;
    let partial_response =
        crate::db::discussions::get_in_flight_agent_response(conn, &id, &discussion.agent)?;
    let message_targets = crate::db::discussions::list_discussion_message_targets(conn, &id)?;
    // Same rule as `canonical_targets`: the native agent owns an
    // ordinary turn unless it is switched off, and then the joined
    // sessions do. Resolved here so the transcript can name the real
    // destination instead of guessing from `agent`.
    let default_targets = if crate::db::discussions::disc_is_no_agent(conn, &id)? {
        crate::db::discussion_sessions::list_sessions(conn, &id, false)?
            .iter()
            .filter_map(|session| {
                crate::db::discussions::session_cli_target(&session.agent_type, session.id)
            })
            .collect()
    } else {
        let mut target = crate::models::MessageTarget::discussion_agent(discussion.agent.clone());
        target.connection_id = discussion.connection_id.clone();
        vec![target]
    };
    let peer_messages = crate::db::discussions::list_peer_message_authors(conn, &id)?;
    let relayed_by = crate::db::discussions::list_relayed_messages(conn, &id)?;
    let undelivered = crate::db::discussions::list_undelivered(conn, &id)?;
    let refused = |reason| crate::db::discussions::list_refused_for(conn, &id, reason);
    let not_stored = refused(crate::models::DeliveryRefusal::NotStored)?;
    let unknown_refusal = refused(crate::models::DeliveryRefusal::Unknown)?;
    let received_from = crate::db::discussions::shared_host(conn, &id)?;
    let unknown_origin = crate::db::discussions::list_unknown_origin_messages(conn, &id)?;
    let share_pending = crate::db::discussions::share_pending(conn, &id)?;
    let host_unknown = received_from.as_deref() == Some(crate::db::discussions::HOST_UNKNOWN);
    Ok(Some(crate::models::DiscussionDetail {
        discussion,
        active_agent_dispatches,
        active_workflow_steps,
        workflow_step_authors,
        message_targets,
        partial_response,
        default_targets,
        peer_messages,
        relayed_by,
        undelivered,
        not_stored,
        unknown_refusal,
        received_from,
        unknown_origin,
        share_pending,
        host_unknown,
    }))
}

/// GET /api/discussions/:id
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<crate::models::DiscussionDetail>> {
    let rooms = state.workflow_step_rooms.clone();
    match state
        .db
        .with_conn(move |conn| load_detail(conn, &id, &rooms))
        .await
    {
        Ok(Some(d)) => Json(ApiResponse::ok(d)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionMissing,
            "Discussion not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct DiscussionPollQuery {
    pub revision: Option<String>,
}

/// Hash of the detail with object keys sorted, so map iteration order never
/// changes the revision of identical content.
fn canonical_revision(value: &serde_json::Value) -> String {
    use std::hash::{Hash, Hasher};
    fn feed(value: &serde_json::Value, hasher: &mut std::collections::hash_map::DefaultHasher) {
        match value {
            serde_json::Value::Null => 0u8.hash(hasher),
            serde_json::Value::Bool(b) => (1u8, b).hash(hasher),
            serde_json::Value::Number(n) => (2u8, n.to_string()).hash(hasher),
            serde_json::Value::String(s) => (3u8, s).hash(hasher),
            serde_json::Value::Array(items) => {
                (4u8, items.len()).hash(hasher);
                for item in items {
                    feed(item, hasher);
                }
            }
            serde_json::Value::Object(map) => {
                (5u8, map.len()).hash(hasher);
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for key in keys {
                    key.hash(hasher);
                    feed(&map[key], hasher);
                }
            }
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    feed(value, &mut hasher);
    format!("{:016x}", hasher.finish())
}

/// GET /api/discussions/{id}/poll?revision=… — the same detail as `get`, but
/// omitted when it still matches the revision the client already holds, so an
/// idle open discussion no longer re-downloads its whole transcript.
pub async fn poll(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DiscussionPollQuery>,
) -> Json<ApiResponse<DiscussionPoll>> {
    let rooms = state.workflow_step_rooms.clone();
    let loaded = state
        .db
        .with_conn(move |conn| {
            let Some(detail) = load_detail(conn, &id, &rooms)? else {
                return Ok(None);
            };
            let value = serde_json::to_value(&detail)?;
            Ok(Some((canonical_revision(&value), detail)))
        })
        .await;
    match loaded {
        Ok(Some((revision, detail))) => {
            let unchanged = query.revision.as_deref() == Some(revision.as_str());
            Json(ApiResponse::ok(DiscussionPoll {
                revision,
                detail: (!unchanged).then_some(detail),
            }))
        }
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionMissing,
            "Discussion not found",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionReadFailed,
            format!("DB error: {}", e),
        )),
    }
}

/// GET /api/discussions/{id}/run-progress
///
/// KT-1108 — the discussion's runs in progress, in the shape of their live
/// frames, for a page that opens or reconnects mid-run. Read only: it moves
/// neither a run's silence nor its frame numbers. Not on the bridge-token list.
pub async fn run_progress(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<WsMessage>>> {
    Json(ApiResponse::ok(state.live_runs.snapshot(&id)))
}

/// GET /api/discussions/{id}/native-agent
pub async fn native_agent_mode(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<DiscussionNativeAgentMode>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::discussions::get_disc_no_agent(conn, &id))
        .await
    {
        Ok(Some(disabled)) => Json(ApiResponse::ok(DiscussionNativeAgentMode { disabled })),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionMissing,
            "Discussion not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionReadFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// GET /api/discussions/{id}/agent-handoffs
pub async fn agent_handoff_mode(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<DiscussionAgentHandoffMode>> {
    let (global_enabled, global_paid_limit) = {
        let config = state.config.read().await;
        (
            config.server.agent_handoffs_enabled,
            (!config.server.agent_handoff_paid_unlimited)
                .then_some(config.server.agent_handoff_paid_limit.min(5)),
        )
    };
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::discussions::get_disc_agent_handoff_policy(conn, &id)
        })
        .await
    {
        Ok(Some((disabled, unlimited_override))) => {
            Json(ApiResponse::ok(DiscussionAgentHandoffMode {
                global_enabled,
                disabled,
                unlimited_override,
                effective_enabled: global_enabled && !disabled,
                paid_limit: if unlimited_override {
                    None
                } else {
                    global_paid_limit
                },
            }))
        }
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionMissing,
            "Discussion not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionReadFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// GET /api/discussions/{id}/execution-variable-retention
pub async fn execution_variable_retention(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<DiscussionExecutionVariableRetention>> {
    let global_days = state
        .config
        .read()
        .await
        .server
        .execution_variable_retention_days;
    match state
        .db
        .with_read_conn(move |conn| {
            crate::db::discussions::get_execution_variable_retention_days(conn, &id)
        })
        .await
    {
        Ok(Some(override_days)) => Json(ApiResponse::ok(DiscussionExecutionVariableRetention {
            effective_days: override_days.unwrap_or(global_days),
            global_days,
            override_days,
        })),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionMissing,
            "Discussion not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionReadFailed,
            format!("DB error: {error}"),
        )),
    }
}

/// POST /api/discussions
pub async fn create(
    State(state): State<AppState>,
    Json(req): Json<CreateDiscussionRequest>,
) -> Json<ApiResponse<Discussion>> {
    create_discussion(state, req, true).await
}

/// [`create`]; `check_agents` false for a discussion a workflow step opens for
/// later, which starts no agent (KT-2323: only a launch is refused).
async fn create_discussion(
    state: AppState,
    mut req: CreateDiscussionRequest,
    check_agents: bool,
) -> Json<ApiResponse<Discussion>> {
    if let Err(error) = crate::core::skill_versions::validate_pins(&req.skill_ids) {
        return Json(ApiResponse::err_coded(ApiErrorCode::DiscussionSkill, error));
    }
    // KT-1529 — the hard ceiling first (cheap, before any DB work); the
    // model-derived limit follows once the Quick Prompt and targets are known.
    let ceiling = super::prompt_limit::hard_ceiling(&state).await;
    if let Err(detail) =
        super::prompt_limit::check_hard_ceiling(req.initial_prompt.len(), ceiling, "Prompt")
    {
        return Json(super::text_limit_refusal(detail, ceiling));
    }
    let discussion_id = Uuid::new_v4().to_string();
    let mut launch_qp = None;
    if let Some(qp_id) = req.originating_qp_id.clone() {
        let lookup = qp_id.clone();
        let (qp, qp_version) = match state
            .db
            .with_conn(move |conn| {
                crate::db::quick_prompts::get_quick_prompt(conn, &lookup)?
                    .map(|qp| {
                        crate::db::quick_prompts::current_version_index(conn, &lookup)
                            .map(|version| (qp, version))
                    })
                    .transpose()
            })
            .await
        {
            Ok(Some(qp)) => qp,
            Ok(None) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickMissing,
                    "Quick prompt not found",
                ))
            }
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionReadFailed,
                    format!("DB error: {error}"),
                ))
            }
        };
        let approval_prompt = qp.clone();
        if let Err(error) = state
            .db
            .with_read_conn(move |conn| {
                crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                    conn,
                    &approval_prompt,
                )
                .map_err(anyhow::Error::msg)
            })
            .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickLaunchApproval,
                format!("preflight_failed:{error}"),
            ));
        }
        // KT-2323 — a Quick Prompt whose agent cannot start here creates nothing.
        if !req.no_agent {
            if let Some(refusal) = crate::workflows::run_preflight::quick_prompt_launch_refusal(
                &state,
                &qp.name,
                &[(req.agent.clone(), req.connection_id.as_deref())],
            )
            .await
            {
                return Json(refusal);
            }
        }
        let (secret, retention_days) = {
            let config = state.config.read().await;
            let Some(secret) = config.encryption_secret.clone() else {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickLaunchKey,
                    "Variable preflight unavailable: encryption key missing",
                ));
            };
            (secret, config.server.execution_variable_retention_days)
        };
        let declarations = crate::models::declarations_with_template_environment_variables(
            &qp.prompt_template,
            &qp.variables,
        );
        let supplied = req.launch_variables.clone();
        let project_id = req.project_id.clone().or(qp.project_id.clone());
        let run_id = discussion_id.clone();
        let prepared = state
            .db
            .with_conn(move |conn| {
                crate::core::execution_variables::prepare(
                    conn,
                    crate::core::execution_variables::PrepareRequest {
                        declarations: &declarations,
                        supplied: &supplied,
                        context: &std::collections::HashMap::new(),
                        project_id: project_id.as_deref(),
                        discussion_id: None,
                        environment_ref: "project_mcp_configs",
                        run_kind: "quick_prompt",
                        run_id: &run_id,
                        encryption_secret: &secret,
                        retention_days,
                    },
                )
            })
            .await;
        match prepared {
            Ok(Ok(_)) => {}
            Ok(Err(failures)) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::QuickLaunchVariables,
                    format!(
                        "preflight_failed:{}",
                        serde_json::to_string(&failures).unwrap_or_default()
                    ),
                ))
            }
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionVariablesUnavailable,
                    format!("Variable preflight failed: {error}"),
                ))
            }
        }
        // Persist only the canonical template. The encrypted snapshot is
        // hydrated into a temporary discussion copy immediately before agent
        // dispatch; API responses and message storage never receive values.
        req.initial_prompt = qp.prompt_template.clone();
        req.project_id = req.project_id.or(qp.project_id.clone());
        launch_qp = Some((qp, qp_version));
    }
    // KT-1111 — an assistant conversation is masked before anything is
    // stored, and linked in the same transaction as its discussion.
    let assistant_link = match req.assistant.take() {
        Some(context) => match crate::api::assistant_conversations::prepare_creation(
            &state,
            context,
            &mut req.title,
            &mut req.initial_prompt,
        )
        .await
        {
            Ok(link) => Some(link),
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionAssistant,
                    error,
                ))
            }
        },
        None => None,
    };
    // KT-1993 — an exact model pinned at creation, checked by `normalize_exact_model`.
    let explicit_model = match req
        .model
        .as_deref()
        .map(crate::models::setup::normalize_exact_model)
        .transpose()
    {
        Ok(model) => model,
        Err(error) => return Json(model_refusal(error)),
    };
    // Input validation
    let chars = req.title.chars().count();
    if chars > MAX_TITLE_LEN {
        return Json(
            ApiResponse::err_coded(
                ApiErrorCode::DiscussionTitle,
                format!("Title too long ({chars} chars, max {MAX_TITLE_LEN})"),
            )
            .with_error_params([("max".into(), MAX_TITLE_LEN.to_string())].into()),
        );
    }

    // KT-1529 — the limit follows the target model's context window, with the
    // configured hard ceiling as the safety net.
    // The model a Quick Prompt pins is stamped on the discussion at insert
    // (same agent + connection rule as below), so size the first prompt against
    // it exactly as `send_message` will size the next ones.
    let pinned_model = explicit_model.clone().or_else(|| {
        launch_qp.as_ref().and_then(|(qp, _)| {
            (qp.agent == req.agent && qp.connection_id == req.connection_id)
                .then(|| {
                    qp.agent_settings
                        .as_ref()
                        .and_then(|settings| settings.model.clone())
                })
                .flatten()
        })
    });
    // KT-2023 — the discussion's own target carries the creation mode, which
    // is not a mode chosen for the first message: kept, it would drop the
    // exact model the discussion was created with on its first turn.
    drop_creation_mode_of_own_target(
        &mut req.initial_targets,
        &req.agent,
        req.connection_id.as_deref(),
        req.tier,
        pinned_model.as_deref(),
    );
    let prompt_limit = super::prompt_limit::resolve_for_targets(
        &state,
        &req.initial_targets,
        &req.agent,
        req.tier,
        pinned_model.as_deref(),
    )
    .await;
    // A human-only discussion has no model to protect: only the ceiling applies.
    if req.no_agent {
        let ceiling = super::prompt_limit::hard_ceiling(&state).await;
        if let Err(detail) =
            super::prompt_limit::check_hard_ceiling(req.initial_prompt.len(), ceiling, "Prompt")
        {
            return Json(super::text_limit_refusal(detail, ceiling));
        }
    } else if let Err(detail) =
        super::prompt_limit::check(req.initial_prompt.len(), &prompt_limit, "Prompt")
    {
        return Json(super::text_limit_refusal(detail, prompt_limit.bytes));
    }

    // Reject conflicting directives (eco: avoids injecting contradictory instructions that waste tokens)
    if !req.directive_ids.is_empty() {
        let conflicts = crate::core::directives::validate_no_conflicts(&req.directive_ids);
        if !conflicts.is_empty() {
            let pairs: Vec<String> = conflicts
                .iter()
                .map(|(a, b)| format!("{} <> {}", a, b))
                .collect();
            return Json(directive_refusal(pairs.join(", ")));
        }
    }

    // KT-545 — validate the sticky connection before it is persisted, so a
    // discussion is never created pointing at a mismatched/missing connection.
    if let Err(error) = crate::http_transport::validate_connection_target(
        &state,
        &req.agent,
        req.connection_id.as_deref(),
    )
    .await
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::QuickConnectionInvalid,
            error,
        ));
    }

    // Validate project exists (if specified)
    if let Some(ref pid) = req.project_id {
        let pid = pid.clone();
        let project_exists = state
            .db
            .with_conn({
                move |conn| {
                    let p = crate::db::projects::get_project(conn, &pid)?;
                    Ok(p.is_some())
                }
            })
            .await
            .unwrap_or(false);

        if !project_exists {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::ProjectMissing,
                "Project not found",
            ));
        }
    }

    // KT-2209 — the workspace is checked as a Quick Prompt batch's is: exactly
    // `Direct` or `Isolated` (an unknown or padded mode used to be stored as
    // is, and then ran in the main checkout), Isolated needs a project, and
    // `base_branch` only means something with Isolated. A review sets its own.
    if req.review_head.is_none() && req.review_base.is_none() {
        match crate::api::quick_prompts::batch_workspace(
            req.workspace_mode.as_deref(),
            req.base_branch.as_deref(),
            req.project_id.as_deref(),
        ) {
            Ok((mode, base_branch)) => {
                req.workspace_mode = Some(mode);
                req.base_branch = base_branch;
            }
            Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
        }
    }

    // KT-2323 — a discussion whose agents cannot start here is refused before
    // anything is made; a joined CLI session and a connection have their own checks.
    if check_agents && !req.no_agent {
        let mut targets = vec![(req.agent.clone(), req.connection_id.as_deref())];
        targets.extend(
            req.initial_targets
                .iter()
                .filter(|target| target.kind != MessageTargetKind::Cli)
                .map(|target| {
                    let own = target.kind == MessageTargetKind::DiscussionAgent;
                    let connection = target.connection_id.as_deref().or(if own {
                        req.connection_id.as_deref()
                    } else {
                        None
                    });
                    (target.agent_type.clone(), connection)
                }),
        );
        if let Some(refusal) =
            crate::workflows::run_preflight::discussion_launch_refusal(&state, &targets).await
        {
            return Json(refusal);
        }
    }

    // KT-1645 — a review (any discussion naming a commit) gets its own detached
    // worktree before anything is stored; a refusal fails the creation, it never
    // degrades to the project's main checkout.
    let review_workspace = if req.review_head.is_some() || req.review_base.is_some() {
        match provision_review_workspace(&state, &req, &discussion_id).await {
            Ok(workspace) => Some(workspace),
            Err(error) => {
                return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error));
            }
        }
    } else {
        None
    };

    // KT-2209 — an Isolated discussion of a project gets its worktree before
    // anything is stored. A worktree that cannot be made fails the creation:
    // the person sees why, and no agent starts in the project's main checkout
    // (it used to be logged and the discussion kept without one).
    let isolated_workspace = if review_workspace.is_none()
        && req.workspace_mode.as_deref() == Some("Isolated")
        && req.project_id.is_some()
    {
        match provision_isolated_workspace(&state, &req, &discussion_id).await {
            Ok(workspace) => Some(workspace),
            Err(error) => {
                return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error));
            }
        }
    } else {
        None
    };

    let language = if req.language.is_empty() {
        let config = state.config.read().await;
        config.language.clone()
    } else {
        req.language
    };

    // Read user identity for first message attribution
    let (author_pseudo, author_avatar_email, default_summary_strategy) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
            // 0.8.6 phase 4 — apply the user's saved default summary
            // strategy on every new disc. Defaults to `Off` (auto-summary
            // disabled out of the box) ; user opts back to `Auto` from
            // Settings when running small-context agents without MCP.
            config.server.default_summary_strategy,
        )
    };

    let now = Utc::now();
    let initial_message = DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: Uuid::new_v4().to_string(),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: req.initial_prompt,
        agent_type: None,
        timestamp: now,
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo,
        author_avatar_email,
        source_msg_id: None,
        duration_ms: None,
        target_agent: None,
        reply_to_message_id: None,
    };

    let workspace_mode = if review_workspace.is_some() {
        crate::core::worktree::REVIEW_WORKSPACE_MODE.to_string()
    } else {
        req.workspace_mode.unwrap_or_else(|| "Direct".into())
    };

    let mut initial_participants = vec![req.agent.clone()];
    for target in &req.initial_targets {
        if matches!(
            target.kind,
            MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent
        ) && !initial_participants.contains(&target.agent_type)
        {
            initial_participants.push(target.agent_type.clone());
        }
    }

    // An empty room has no authored turn. Keep a launch message when it
    // carries explicit routing or a Quick Prompt snapshot.
    let initial_messages = if initial_message.content.trim().is_empty()
        && (req.no_agent || (req.initial_targets.is_empty() && req.originating_qp_id.is_none()))
    {
        Vec::new()
    } else {
        vec![initial_message.clone()]
    };
    let discussion = Discussion {
        awaiting_agent: false,
        agent_running: false,
        // The preflight snapshot is allocated against this durable execution
        // identity before any discussion side effect. Reuse it as the actual
        // discussion id so inspection/reveal cannot become orphaned.
        id: discussion_id.clone(),
        project_id: req.project_id,
        title: req.title,
        agent: req.agent.clone(),
        connection_id: req.connection_id.clone(),
        language,
        participants: initial_participants,
        message_count: initial_messages.len() as u32,
        non_system_message_count: initial_messages.len() as u32,
        messages: initial_messages,
        skill_ids: req.skill_ids,
        profile_ids: req.profile_ids,
        directive_ids: req.directive_ids,
        tier: req.tier,
        model: None,
        pin_first_message: false,
        archived: false,
        pinned: false,
        workspace_mode: workspace_mode.clone(),
        workspace_path: review_workspace
            .as_ref()
            .map(|w| w.path.clone())
            .or_else(|| isolated_workspace.as_ref().map(|w| w.path.clone())),
        worktree_branch: isolated_workspace.as_ref().map(|w| w.branch.clone()),
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: default_summary_strategy,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };

    let mut disc = discussion.clone();
    let msg = initial_message;
    // 0.8.5 — when this create is part of a QP launch, capture the QP
    // id so we can stamp the lineage in the same transaction. The
    // version_index is resolved server-side from the snapshot table
    // (the client only knows the QP id; treating the server as the
    // source of truth avoids races against concurrent QP updates).
    let originating_qp_id = req.originating_qp_id.clone();
    let want_no_agent = req.no_agent;
    let initial_targets = req.initial_targets;
    let launch_model_tiers = state.config.read().await.agents.model_tiers.clone();
    match state
        .db
        .with_conn(move |conn| {
            // KT-1993 — an explicit model from the request wins over the one a
            // Quick Prompt would hand down.
            if let Some(model) = explicit_model {
                disc.model = Some(model);
            } else if let Some((qp, _)) = &launch_qp {
                // 0.8.10 — a QP-launched discussion inherits the QP's explicit model
                // (agent_settings.model), so a standalone launch runs on the same
                // model the QP is pinned to. Set it before insert; None → tier resolve.
                if qp.agent == disc.agent && qp.connection_id == disc.connection_id {
                    disc.model = qp
                        .agent_settings
                        .as_ref()
                        .and_then(|settings| settings.model.clone());
                }
            }
            let tx = conn.unchecked_transaction()?;
            let conn = &tx;
            crate::db::discussions::insert_discussion(conn, &disc)?;
            if let Some((qp, _)) = &launch_qp {
                crate::db::discussion_launch_settings::capture(
                    conn,
                    &disc,
                    qp,
                    &launch_model_tiers,
                )?;
            }
            if !disc.messages.is_empty() {
                crate::db::discussions::insert_message(conn, &disc.id, &msg)?;
            }
            // The card has a foreign key to the discussion through the messages
            // table. Insert the durable owner first, then add the immutable,
            // value-free context record in the same transaction.
            if originating_qp_id.is_some() {
                crate::db::execution_variable_snapshots::insert_execution_context_message(
                    conn,
                    &disc.id,
                    "quick_prompt",
                    &disc.id,
                )?;
            }
            if !initial_targets.is_empty() && !disc.messages.is_empty() {
                crate::db::discussions::replace_message_targets(conn, &msg.id, &initial_targets)?;
            }
            if let Some((qp, Some(version))) = &launch_qp {
                crate::db::discussions::set_originating_qp(conn, &disc.id, &qp.id, *version)?;
            }
            // F9 — mark the disc human-only so the runner never spawns.
            if want_no_agent {
                crate::db::discussions::set_disc_no_agent_within_tx(&tx, &disc.id, true)?;
            }
            if let Some(mut link) = assistant_link {
                link.discussion_id = disc.id.clone();
                if !crate::db::assistant_conversations::link(conn, &link)? {
                    anyhow::bail!("assistant conversation could not be linked");
                }
            }
            tx.commit()?;
            Ok(disc)
        })
        .await
    {
        Ok(discussion) => Json(ApiResponse::ok(discussion)),
        Err(e) => {
            // An Isolated worktree made for this creation has no discussion to
            // belong to either. One that existed before is not this
            // creation's to remove. git runs off the async runtime (KT-2084).
            if let Some(workspace) = isolated_workspace.filter(|w| w.fresh) {
                let removed = tokio::task::spawn_blocking(move || {
                    crate::core::worktree::remove_discussion_worktree(
                        std::path::Path::new(&workspace.repo_path),
                        &workspace.path,
                        workspace.new_branch.then_some(workspace.branch.as_str()),
                    )
                })
                .await
                .unwrap_or_else(|error| Err(format!("the removal task failed: {error}")));
                if let Err(cleanup) = removed {
                    tracing::warn!(
                        "Failed to remove the worktree of discussion {}: {}",
                        discussion_id,
                        cleanup
                    );
                }
            }
            // The review's worktree has no discussion to belong to: remove it.
            if let Some(workspace) = &review_workspace {
                if let Err(cleanup) = crate::core::worktree::remove_discussion_worktree(
                    std::path::Path::new(&workspace.repo_path),
                    &workspace.path,
                    None,
                ) {
                    tracing::warn!(
                        "Failed to remove the review worktree of discussion {}: {}",
                        discussion_id,
                        cleanup
                    );
                }
            }
            if e.is::<crate::db::discussion_effort::UnresolvedQuickPromptEffort>()
                || e.is::<crate::db::discussion_launch_settings::InvalidLaunchSettings>()
            {
                Json(ApiResponse::err_coded(
                    ApiErrorCode::Validation,
                    e.to_string(),
                ))
            } else {
                Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionCreation,
                    format!("DB error: {}", e),
                ))
            }
        }
    }
}

/// KT-2023 — a target's tier is a per-message mode, which drops the
/// discussion's exact model for that turn (KT-1993). The tier a creation
/// writes on the discussion's own target (its agent and connection) is the
/// discussion's mode, not one chosen for the first message: when the
/// discussion holds an exact model (`model`), that tier is removed so the first
/// turn runs the model like every later one. A different tier on that target,
/// a mention and a second participant keep theirs.
pub(crate) fn drop_creation_mode_of_own_target(
    targets: &mut [MessageTarget],
    agent: &AgentType,
    connection_id: Option<&str>,
    tier: ModelTier,
    model: Option<&str>,
) {
    if model.is_none() {
        return;
    }
    for target in targets.iter_mut().filter(|target| {
        target.kind == MessageTargetKind::DiscussionAgent
            && &target.agent_type == agent
            && target.connection_id.as_deref() == connection_id
            && target.tier == Some(tier)
    }) {
        target.tier = None;
    }
}

/// The detached worktree a review discussion runs in, and the repository it
/// hangs off (needed to remove it again).
struct ReviewWorkspace {
    path: String,
    repo_path: String,
}

/// KT-1645 — pin a review to its commit in a worktree of its own.
async fn provision_review_workspace(
    state: &AppState,
    req: &CreateDiscussionRequest,
    discussion_id: &str,
) -> Result<ReviewWorkspace, String> {
    let Some(head) = req.review_head.as_deref() else {
        return Err("review_base needs review_head".to_string());
    };
    let Some(project_id) = req.project_id.clone() else {
        return Err("A review discussion needs a project: there is no repository to pin".into());
    };
    let project = state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
        .await
        .map_err(|e| format!("DB error: {e}"))?
        .ok_or_else(|| "Project not found".to_string())?;
    let resolved = crate::core::scanner::resolve_host_path(&project.path);
    let repo_path = std::path::Path::new(&resolved);
    let worktree = crate::core::worktree::create_review_worktree(
        repo_path,
        &project.name,
        discussion_id,
        head,
        req.review_base.as_deref(),
    )
    .map_err(|e| format!("Cannot prepare the review worktree: {e}"))?;
    Ok(ReviewWorkspace {
        path: worktree.path,
        repo_path: resolved.to_string_lossy().into_owned(),
    })
}

/// The worktree and branch an Isolated discussion runs in.
struct IsolatedWorkspace {
    path: String,
    branch: String,
    repo_path: String,
    /// Made by this creation, not handed back from an earlier one.
    fresh: bool,
    /// Its branch too: only then does a rollback delete the branch.
    new_branch: bool,
}

/// KT-2209 — make an Isolated discussion's worktree and branch, from
/// `base_branch` or else the project's default branch. Any refusal is an
/// `Err` the creation returns: the discussion is never kept without its
/// worktree, which would leave its agent the project's main checkout.
async fn provision_isolated_workspace(
    state: &AppState,
    req: &CreateDiscussionRequest,
    discussion_id: &str,
) -> Result<IsolatedWorkspace, String> {
    let Some(project_id) = req.project_id.clone() else {
        return Err("An Isolated discussion needs a project".into());
    };
    let project = state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
        .await
        .map_err(|e| format!("DB error: {e}"))?
        .ok_or_else(|| "Project not found".to_string())?;
    let named_base = match req
        .base_branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        Some(base) => {
            // A branch, tag or `origin/<branch>`: a revision like `HEAD~1` is
            // no branch name, and is refused (KT-2209).
            crate::core::lane_git::check_branch_name(base)
                .map_err(|e| format!("Invalid base_branch: {e}"))?;
            Some(base.to_string())
        }
        None => None,
    };
    // Two discussions may share a title: the id keeps their worktrees and
    // branches apart, and a title with no letter still names a branch.
    let slug = crate::core::worktree::dispatch_worktree_slug(&req.title, discussion_id);
    // git runs on a blocking thread, never on the async runtime (KT-2084).
    tokio::task::spawn_blocking(move || {
        let resolved = crate::core::scanner::resolve_host_path(&project.path);
        let repo_path = std::path::Path::new(&resolved);
        let named = named_base.is_some();
        let base =
            named_base.unwrap_or_else(|| crate::core::worktree::default_worktree_base(repo_path));
        // What the create itself did (KT-2209): a rollback removes only a
        // checkout it added, never one it found.
        let made = crate::core::worktree::create_discussion_worktree_made(
            repo_path,
            &project.name,
            &slug,
            &base,
        )
        .map_err(|e| {
            format!(
                "Cannot create the worktree of this Isolated discussion from `{base}`: {e}. \
                 Kronn does not run it in the project's main checkout."
            )
        })?;
        let (info, fresh, new_branch) = (made.info, made.added, made.branch_created);
        // A worktree handed back from before started from whatever it started
        // from: never passed off as one made from the base asked for.
        if named && !fresh {
            return Err(format!(
                "A worktree already exists at {} for this discussion: it was not made from \
                 `{base}`. Remove it, then retry.",
                info.path
            ));
        }
        Ok(IsolatedWorkspace {
            path: info.path,
            branch: info.branch,
            repo_path: resolved.to_string_lossy().into_owned(),
            fresh,
            new_branch: fresh && new_branch,
        })
    })
    .await
    .unwrap_or_else(|error| Err(format!("the worktree task failed: {error}")))
}

pub use crate::api::disc_git::{release_review_worktree, sweep_archived_review_worktrees};

/// PATCH /api/discussions/:id
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateDiscussionRequest>,
) -> Json<ApiResponse<()>> {
    let title = req.title;
    let archived = req.archived;
    let pinned = req.pinned;
    let skill_ids = req.skill_ids;
    if let Some(ids) = &skill_ids {
        if let Err(error) = crate::core::skill_versions::validate_pins(ids) {
            return Json(ApiResponse::err_coded(ApiErrorCode::DiscussionSkill, error));
        }
    }
    let profile_ids = req.profile_ids;
    let directive_ids = req.directive_ids;
    let project_id = req.project_id;
    let tier = req.tier;
    let new_agent = req.agent;
    let new_connection_id = req.connection_id;
    let summary_strategy = req.summary_strategy;
    let no_agent = req.no_agent;
    let agent_handoffs_disabled = req.agent_handoffs_disabled;
    let agent_handoffs_unlimited = req.agent_handoffs_unlimited;
    let attach_agents = req.attach_agents;
    let execution_variable_retention_days = req.execution_variable_retention_days;
    // KT-1993 — `Some(Some(id))` is checked by `normalize_exact_model`; `Some(None)`
    // clears; absent leaves the stored model alone.
    let new_model = match req.model {
        Some(Some(model)) => match crate::models::setup::normalize_exact_model(&model) {
            Ok(model) => Some(Some(model)),
            Err(error) => return Json(model_refusal(error)),
        },
        other => other,
    };

    // Reject conflicting directives on update
    if let Some(ref ids) = directive_ids {
        if !ids.is_empty() {
            let conflicts = crate::core::directives::validate_no_conflicts(ids);
            if !conflicts.is_empty() {
                let pairs: Vec<String> = conflicts
                    .iter()
                    .map(|(a, b)| format!("{} <> {}", a, b))
                    .collect();
                return Json(directive_refusal(pairs.join(", ")));
            }
        }
    }

    // Validate an explicitly set or cleared connection against the effective agent
    // (the request's own `agent` when switching both together, otherwise the
    // discussion's current agent) before anything is persisted.
    if let Some(ref requested_connection_id) = new_connection_id {
        let effective_agent = match new_agent.clone() {
            Some(agent) => Some(agent),
            None => {
                let lookup_id = id.clone();
                state
                    .db
                    .with_read_conn(move |conn| {
                        crate::db::discussions::get_discussion_agent(conn, &lookup_id)
                    })
                    .await
                    .ok()
                    .flatten()
            }
        };
        let Some(effective_agent) = effective_agent else {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ));
        };
        if let Err(error) = crate::http_transport::validate_connection_target(
            &state,
            &effective_agent,
            requested_connection_id.as_deref(),
        )
        .await
        {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::QuickConnectionInvalid,
                error,
            ));
        }
    }

    let review_id = id.clone();
    let archiving = archived == Some(true);
    let moves_project = project_id.is_some();
    let updated = state
        .db
        .with_conn(move |conn| {
            // project_id: None = don't change, Some(None)/Some(Some("")) = unset, Some(Some("id")) = set
            // Note: serde can't distinguish JSON null from absent for Option<Option<T>>,
            // so the frontend sends "" instead of null to mean "unset".
            let pid_update = project_id.as_ref().map(|p| {
                match p.as_deref() {
                    Some("") | None => None, // "" or null = unset project
                    Some(id) => Some(id),    // real id = set project
                }
            });
            let mut updated = crate::db::discussions::update_discussion(
                conn,
                &id,
                title.as_deref(),
                archived,
                pinned,
                pid_update,
            )?;
            // KT-2354 — a room moved off a project keeps no campaign there
            // without a code grant on it.
            if pid_update.is_some() {
                crate::db::orchestration::end_campaigns_the_room_lost(conn, &id)?;
            }
            if let Some(ref ids) = skill_ids {
                updated =
                    crate::db::discussions::update_discussion_skill_ids(conn, &id, ids)? || updated;
            }
            if let Some(ref ids) = profile_ids {
                updated = crate::db::discussions::update_discussion_profile_ids(conn, &id, ids)?
                    || updated;
            }
            if let Some(ref ids) = directive_ids {
                updated = crate::db::discussions::update_discussion_directive_ids(conn, &id, ids)?
                    || updated;
            }
            if let Some(ref t) = tier {
                updated = crate::db::discussions::update_discussion_tier(conn, &id, t)? || updated;
            }
            if let Some(strategy) = summary_strategy {
                updated = crate::db::discussions::update_discussion_summary_strategy(
                    conn, &id, strategy,
                )? || updated;
            }
            if let Some(ref agent) = new_agent {
                let changed = crate::db::discussions::get_discussion_agent(conn, &id)?
                    .is_some_and(|current| current != *agent);
                updated =
                    crate::db::discussions::update_discussion_agent(conn, &id, agent)? || updated;
                // Invalidate summary — new agent has different budget/context
                if changed {
                    crate::db::discussions::invalidate_summary_cache(conn, &id)?;
                }
                // KT-545 — an agent switch away from Custom with no explicit
                // connection_id in the same request must not leave a stale
                // connection pointing at the previous agent.
                if changed && new_connection_id.is_none() && *agent != AgentType::Custom {
                    updated =
                        crate::db::discussions::update_discussion_connection(conn, &id, None)?
                            || updated;
                }
            }
            if let Some(ref connection_id) = new_connection_id {
                updated = crate::db::discussions::update_discussion_connection(
                    conn,
                    &id,
                    connection_id.as_deref(),
                )? || updated;
            }
            if let Some(disabled) = no_agent {
                updated =
                    crate::db::discussions::set_disc_no_agent(conn, &id, disabled)? || updated;
            }
            if agent_handoffs_disabled.is_some() || agent_handoffs_unlimited.is_some() {
                updated = crate::db::discussions::set_disc_agent_handoff_policy(
                    conn,
                    &id,
                    agent_handoffs_disabled,
                    agent_handoffs_unlimited,
                )? || updated;
            }
            if let Some(ref agents) = attach_agents {
                updated =
                    crate::db::discussions::attach_discussion_participants(conn, &id, agents)?
                        || updated;
            }
            if let Some(days) = execution_variable_retention_days {
                updated = crate::db::discussions::update_execution_variable_retention_days(
                    conn, &id, days,
                )? || updated;
            }
            // KT-1993 — applied last, so an explicit model wins over the clears the
            // agent, connection and tier updates above just made. A tier sent
            // without a model drops the exact model: choosing a mode is choosing
            // the tier, not the model.
            match (&new_model, tier.is_some()) {
                (Some(model), _) => {
                    updated = crate::db::discussions::update_discussion_model(
                        conn,
                        &id,
                        model.as_deref(),
                    )? || updated;
                }
                (None, true) => {
                    updated = crate::db::discussions::update_discussion_model(conn, &id, None)?
                        || updated;
                }
                (None, false) => {}
            }
            Ok(updated)
        })
        .await;
    match updated {
        Ok(true) => {
            // KT-1645 — a review that is archived is over: give its worktree back.
            if archiving {
                release_review_worktree(&state.db, &review_id).await;
            }
            // KT-2354 — its workers on a project it no longer reaches stop.
            if moves_project {
                crate::api::orchestration::stop_workers_the_room_lost(&state, &review_id).await;
            }
            Json(ApiResponse::ok(()))
        }
        Ok(false) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionNoChange,
            "Discussion not found or no fields to update",
        )),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionUpdate,
            format!("DB error: {}", e),
        )),
    }
}

/// DELETE /api/discussions/:id. The data names the worktree kept on disk, when
/// the discussion is gone but its worktree could not go with it.
pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Option<String>>> {
    // KT-2084 — judged before anything is cancelled or removed: a running task
    // worker's room or checkout, or uncommitted work, is never deleted from under it.
    let own = match state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| {
                let own = own_worktree_of(conn, &did)?;
                let run = match &own {
                    Some(own) => active_run_refusal(conn, own)?,
                    None => None,
                };
                Ok((unshared(conn, &did, own)?, run))
            }
        })
        .await
    {
        Ok((_, Some(refusal))) => {
            return Json(ApiResponse::err_coded(ApiErrorCode::Conflict, refusal))
        }
        Ok((own, None)) => own,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("the worktree of this discussion cannot be read: {error}"),
            ))
        }
    };
    if let Some(refusal) = unsaved_work_off_the_lock(own).await {
        return Json(ApiResponse::err_coded(ApiErrorCode::Conflict, refusal));
    }
    let live_tokens: std::collections::HashSet<String> = state
        .cancel_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .keys()
        .cloned()
        .collect();
    let notes = match crate::api::orchestration::settle_discussion_executions_for_delete(
        &state.db,
        &id,
        &live_tokens,
    )
    .await
    {
        Ok(Ok(notes)) => notes,
        Ok(Err(refusal)) => return Json(ApiResponse::err_coded(ApiErrorCode::Conflict, refusal)),
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("the task executions of this discussion cannot be read: {error}"),
            ))
        }
    };
    cancel_and_delete(&state, &id, notes).await
}

/// [`cancel_and_delete`], for the tests that race a launch against the handler.
#[cfg(any(test, feature = "test-support"))]
pub async fn cancel_and_delete_for_tests(
    state: &AppState,
    id: &str,
) -> Json<ApiResponse<Option<String>>> {
    cancel_and_delete(state, id, Vec::new()).await
}

/// The handler once its checks and releases are done: judge everything once
/// more, cancel the discussion's agents, then delete it. `notes` say what the
/// releases kept (a branch), for the response.
async fn cancel_and_delete(
    state: &AppState,
    id: &str,
    mut notes: Vec<String>,
) -> Json<ApiResponse<Option<String>>> {
    let id = id.to_string();
    // Every refusal knowable now comes before any cancel. A later launch or write is caught by
    // the deleting transaction or by git; a refusal there leaves the cancels below in place.
    let recheck = state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| {
                if let Some(reason) = delete_blocker(conn, &did)? {
                    return Ok(Err(reason));
                }
                let own = own_worktree_of(conn, &did)?;
                Ok(Ok(unshared(conn, &did, own)?))
            }
        })
        .await;
    let own = match recheck {
        Ok(Ok(own)) => own,
        Ok(Err(refusal)) => return Json(ApiResponse::err_coded(ApiErrorCode::Conflict, refusal)),
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("this discussion cannot be checked before its delete: {error}"),
            ))
        }
    };
    if let Some(refusal) = unsaved_work_off_the_lock(own).await {
        return Json(ApiResponse::err_coded(ApiErrorCode::Conflict, refusal));
    }
    let resume_job_ids = state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| crate::db::agent_jobs::cancel_for_discussion(conn, &did)
        })
        .await
        .unwrap_or_else(|error| {
            tracing::warn!("delete discussion {id}: could not cancel resume jobs: {error}");
            Vec::new()
        });
    let dispatch_id = state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| crate::db::agent_dispatch::find_active_for_discussion(conn, &did)
        })
        .await
        .ok()
        .flatten()
        .map(|job| job.id);
    // Cancel a live agent on this disc BEFORE deleting it, or
    // the running agent finishes writing into a row that no longer exists
    // (FOREIGN KEY constraint failed) and keeps its semaphore permit. The
    // Durable tokens are dispatch-keyed; legacy streams remain disc-keyed.
    // The agent-task finally path saves the partial + releases the permit.
    if let Ok(mut map) = state.cancel_registry.lock() {
        if let Some(token) = map.remove(&id) {
            token.cancel();
            tracing::info!(
                "delete discussion {}: cancelled live agent before delete",
                id
            );
        }
        if let Some(dispatch_id) = dispatch_id {
            if let Some(token) = map.remove(&dispatch_id) {
                token.cancel();
                tracing::info!(
                    "delete discussion {}: cancelled durable dispatch {} before delete",
                    id,
                    dispatch_id,
                );
            }
        }
        for job_id in &resume_job_ids {
            if let Some(token) = map.remove(&format!("agent-job:{job_id}")) {
                token.cancel();
                tracing::info!(
                    "delete discussion {}: cancelled backend-owned job {} before delete",
                    id,
                    job_id,
                );
            }
        }
    } else {
        tracing::warn!(
            "delete discussion {}: cancel registry poisoned — deleting without cancel",
            id
        );
    }

    match delete_discussion_and_worktree(&state.db, &id).await {
        Ok(DiscussionDelete::Deleted { kept_worktree }) => {
            notes.extend(kept_worktree);
            Json(ApiResponse::ok(
                (!notes.is_empty()).then(|| notes.join("; ")),
            ))
        }
        Ok(DiscussionDelete::NotFound) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Discussion not found",
        )),
        Ok(DiscussionDelete::Refused(reason)) => {
            Json(ApiResponse::err_coded(ApiErrorCode::Conflict, reason))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionDelete,
            format!("DB error: {}", e),
        )),
    }
}

/// What [`delete_discussion_and_worktree`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscussionDelete {
    /// The row is gone; `kept_worktree` says where and why its worktree stays.
    Deleted {
        kept_worktree: Option<String>,
    },
    NotFound,
    /// An execution of it appeared or kept its checkout since the handler's check.
    Refused(String),
}

/// [`delete_discussion_and_worktree`], for the tests that race an execution launch against it.
#[cfg(any(test, feature = "test-support"))]
pub async fn delete_discussion_and_worktree_for_tests(
    db: &crate::db::Database,
    id: &str,
) -> anyhow::Result<DiscussionDelete> {
    delete_discussion_and_worktree(db, id).await
}

/// Why `id` cannot be deleted, from the database and the disk alone (KT-2084): an
/// execution, an orphaned checkout only its row leads to, a workflow run in its worktree.
fn delete_blocker(conn: &rusqlite::Connection, id: &str) -> anyhow::Result<Option<String>> {
    if let Some(reason) = crate::db::orchestration::discussion_delete_blocker(conn, id)? {
        return Ok(Some(reason));
    }
    for orphan in crate::db::discussion_workspaces::orphaned_checkouts_of_discussion(conn, id)? {
        let path = orphan.canonical_path.unwrap_or_default();
        if crate::core::scanner::resolve_host_path(&path).exists() {
            return Ok(Some(format!(
                "an orphaned worker checkout still holds work at {path}: retry once it is saved or released"
            )));
        }
    }
    match own_worktree_of(conn, id)? {
        Some(own) => active_run_refusal(conn, &own),
        None => Ok(None),
    }
}

/// Delete a discussion's row, then its own worktree (KT-2084), unless another
/// discussion also names it (same-slug discussions share one, KT-1811).
async fn delete_discussion_and_worktree(
    db: &crate::db::Database,
    id: &str,
) -> anyhow::Result<DiscussionDelete> {
    let did = id.to_string();
    let (outcome, own) = db
        .with_conn(move |conn| {
            if crate::db::discussions::get_discussion(conn, &did)?.is_none() {
                return Ok((DiscussionDelete::NotFound, None));
            }
            // On the deleting connection: nothing launched since the handler's
            // check is cascaded away.
            if let Some(reason) = delete_blocker(conn, &did)? {
                return Ok((DiscussionDelete::Refused(reason), None));
            }
            let own = own_worktree_of(conn, &did)?;
            let sharers = match &own {
                Some(own) => sharers_of(conn, &did, own)?,
                None => Vec::new(),
            };
            let branch_users = branches_named_elsewhere(conn, &did)?;
            if !crate::db::discussions::delete_discussion(conn, &did)? {
                return Ok((DiscussionDelete::NotFound, None));
            }
            let kept_worktree = own
                .as_ref()
                .filter(|_| !sharers.is_empty())
                .map(|own| BatchDeleteKept::shared_worktree_detail(&own.path, &sharers));
            let own = own
                .filter(|_| sharers.is_empty())
                .map(|own| (own, branch_users));
            Ok((DiscussionDelete::Deleted { kept_worktree }, own))
        })
        .await?;
    if let Some((own, branch_users)) = own {
        if let Some(kept) = remove_own_worktree(id, own, branch_users).await {
            return Ok(DiscussionDelete::Deleted {
                kept_worktree: Some(kept),
            });
        }
    }
    Ok(outcome)
}

/// DELETE /api/workflow-runs/:run_id — KT-2209: a batch's delete
/// (`workflows::delete_batch_run`) also removes each child's own worktree and
/// branch, as the delete of one discussion does. An Isolated child has one
/// since its first dispatch; without this, a batch of 50 left 50 checkouts
/// and 50 `kronn/*` branches behind.
///
/// Every refusal comes before anything changes: a run that is no batch, a
/// child whose agent or command runs, a worktree a workflow run uses or that
/// holds unsaved work, an unfinished task execution. Only then are finished
/// task checkouts released (a refusal past that point says which were), and
/// the rows deleted in one transaction that judges everything once more.
pub async fn delete_batch_run_and_worktrees(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<crate::api::workflows::DeletedBatchResponse>> {
    let internal = |error: String| Json(ApiResponse::err_coded(ApiErrorCode::Internal, error));
    if let Some((code, refusal)) = crate::api::workflows::batch_run_refusal(
        &state,
        &run_id,
        "This run is not a batch: delete it from its workflow.",
    )
    .await
    {
        return Json(ApiResponse::err_coded(code, refusal));
    }
    // A first look, from the rows alone: a child whose work runs refuses at once.
    let facts = match BatchDeleteFacts::read_from(&state.db, &run_id).await {
        Ok(facts) => facts,
        Err(error) => {
            return internal(format!(
                "this batch cannot be checked before its delete: {error}"
            ))
        }
    };
    if let Some(refusal) = facts.live_agent(&state) {
        return refusal.response(&[], &KeptAfterDelete::default());
    }
    #[cfg(test)]
    run_batch_delete_hook(&run_id, BatchDeletePhase::BeforeStartLocks).await;
    // Under every child's start lock (the one a dispatch takes to make its
    // worktree and for its last check before its agent starts), everything is
    // read and judged again: an agent that passed its check is refused here,
    // one that checks later finds its row gone, and no worktree is made or
    // re-attached meanwhile.
    let mut ids: Vec<String> = facts
        .children
        .iter()
        .map(|child| child.id.clone())
        .collect();
    ids.sort();
    let mut start_locks = Vec::with_capacity(ids.len());
    for id in &ids {
        start_locks.push(super::streaming::ProvisioningLock::acquire(id).await);
    }
    let facts = match BatchDeleteFacts::read_from(&state.db, &run_id).await {
        Ok(facts) => facts,
        Err(error) => {
            return internal(format!(
                "this batch cannot be checked before its delete: {error}"
            ))
        }
    };
    if facts.children.iter().map(|child| &child.id).ne(ids.iter()) {
        return BatchRefusal::changed().response(&[], &KeptAfterDelete::default());
    }
    if let Some(refusal) = facts.live_agent(&state) {
        return refusal.response(&[], &KeptAfterDelete::default());
    }
    let children: Vec<(String, String)> = facts
        .children
        .iter()
        .map(|child| (child.id.clone(), child.title.clone()))
        .collect();
    // The disk is judged off the connection and off the runtime, once.
    let judged = match tokio::task::spawn_blocking(move || facts.judge()).await {
        Ok(Ok(judged)) => judged,
        Ok(Err(refusal)) => return refusal.response(&[], &KeptAfterDelete::default()),
        Err(error) => return internal(format!("the worktree check failed: {error}")),
    };
    #[cfg(test)]
    run_batch_delete_hook(&run_id, BatchDeletePhase::UnderStartLocks).await;
    // An unfinished task execution refuses before any checkout is released.
    let mut releasing = Vec::new();
    for (id, title) in &children {
        match crate::api::orchestration::delete_release_preview(&state.db, id).await {
            Ok(preview) => {
                if let Some(refusal) = preview.refusal {
                    return BatchRefusal::child(
                        ApiErrorCode::BatchChildTaskExecution,
                        id,
                        title,
                        &refusal,
                    )
                    .with("executions", preview.unfinished)
                    .response(&[], &KeptAfterDelete::default());
                }
                if preview.releases {
                    releasing.push((id.clone(), title.clone()));
                }
            }
            Err(error) => {
                return internal(format!(
                    "the task executions of «{title}» cannot be read: {error}"
                ))
            }
        }
    }
    // A child's finished, clean execution checkouts are released, as the
    // delete of one discussion does; what they keep (a branch) is said. From
    // here on, a refusal names the children whose checkouts were released.
    let live_tokens: std::collections::HashSet<String> = state
        .cancel_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .keys()
        .cloned()
        .collect();
    let mut kept = KeptAfterDelete::default();
    // Each checkout actually released, named with its child.
    let mut released: Vec<String> = Vec::new();
    for (id, title) in &releasing {
        match crate::api::orchestration::settle_discussion_executions_for_delete_notes(
            &state.db,
            id,
            &live_tokens,
        )
        .await
        {
            Ok(report) => {
                let short: String = title.chars().take(60).collect();
                released.extend(
                    report
                        .released
                        .iter()
                        .map(|checkout| format!("{checkout} («{short}»)")),
                );
                for note in report.notes {
                    match note.kept_branch {
                        Some(branch) => kept.keep(BatchDeleteKept::branch(
                            Some(branch.branch),
                            BatchDeleteKeptReason::UnmergedCommit {
                                commit: branch.commit,
                            },
                            note.text,
                        )),
                        None => kept.notes.push(note.text),
                    }
                }
                if let Some(refusal) = report.refusal {
                    let code = settle_refusal_code(&refusal);
                    let mut refused = BatchRefusal::child(code, id, title, &refusal);
                    if code == ApiErrorCode::BatchChildTaskExecution {
                        refused = refused.with("executions", report.unfinished);
                    }
                    if let Some(at) = crate::api::orchestration::retry_after(&refusal) {
                        refused = refused.with("retry_after", at);
                    }
                    return refused.response(&released, &kept);
                }
            }
            Err(error) => {
                return internal(after_releases(
                    format!("the task executions of «{title}» cannot be read: {error}"),
                    &released,
                    &kept,
                ))
            }
        }
    }
    // An orphaned checkout the release left behind still holds work.
    let judged = match judged
        .with_orphans_after_release(&state.db, &children)
        .await
    {
        Ok(Ok(judged)) => judged,
        Ok(Err(refusal)) => return refusal.response(&released, &kept),
        Err(error) => {
            return internal(after_releases(
                format!("this batch cannot be checked before its delete: {error}"),
                &released,
                &kept,
            ))
        }
    };
    #[cfg(test)]
    run_batch_delete_hook(&run_id, BatchDeletePhase::BeforeTransaction).await;
    let deleted =
        crate::api::workflows::delete_batch_run_reading(&state, run_id, move |conn, ids| {
            WorktreesOfDeleted::read(conn, ids, &judged)
        })
        .await;
    drop(start_locks);
    match deleted {
        Ok((summary, worktrees)) => {
            for removed in worktrees.remove(&state.db).await.items {
                kept.keep(removed);
            }
            crate::api::workflows::deleted_batch_response(Ok(crate::api::workflows::DeletedBatch {
                summary,
                kept_worktrees: kept.worktrees,
                kept_branches: kept.branches,
                notes: kept.notes,
                kept: kept.items,
            }))
        }
        Err(error) => match error.downcast::<BatchDeleteRefused>() {
            Ok(BatchDeleteRefused(refusal)) => refusal.response(&released, &kept),
            Err(error) => Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionBatchDelete,
                after_releases(format!("Failed to delete batch: {error}"), &released, &kept),
            )),
        },
    }
}

/// [`after_releases`], for the tests that check what a refused batch delete names.
#[cfg(any(test, feature = "test-support"))]
pub fn after_releases_for_tests(
    refusal: String,
    released: &[String],
    kept: &KeptAfterDelete,
) -> String {
    after_releases(refusal, released, kept)
}

/// A refusal given once some children's task checkouts were released: it
/// names each checkout that went (and only those), then what their release
/// kept or said. Releasing them is all the delete changed before refusing.
fn after_releases(refusal: String, released: &[String], kept: &KeptAfterDelete) -> String {
    if released.is_empty() && kept.branches.is_empty() && kept.notes.is_empty() {
        return refusal;
    }
    let mut text = refusal;
    if !released.is_empty() {
        text.push_str(&format!(
            "\nBefore this refusal, these checkouts were released: {}.",
            released.join("; ")
        ));
    }
    for note in kept.branches.iter().chain(&kept.notes) {
        text.push('\n');
        text.push_str(note);
    }
    text.push_str("\nNo discussion was deleted and no work was stopped.");
    text
}

/// The refusal a batch delete gives while one of its children's agents or
/// commands runs, with the code `batch_child_running`: the frontend names the
/// batch menu's « Stop the batch » in the person's language.
pub const CHILD_AGENT_RUNNING: &str = "its agent or one of its commands is still running.";

/// A child came or went between the delete's first look and its checks.
const BATCH_CHANGED: &str =
    "This batch changed while its delete was being checked: nothing was deleted. Retry.";

pub use crate::core::discussion_cancel::discussion_cancel_keys;

/// The first child (name, its cancel keys) whose work is live: a token
/// registered under one of its keys, or an agent runtime registered under one.
fn live_agent_refusal(
    state: &AppState,
    children: &[(String, Vec<String>)],
) -> Option<BatchRefusal> {
    let tokens = state
        .cancel_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let runtimes = state
        .agent_runtime_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    children
        .iter()
        .find(|(_, keys)| {
            keys.iter()
                .any(|key| tokens.contains_key(key) || runtimes.contains_key(key))
        })
        .map(|(name, _)| {
            BatchRefusal::named(ApiErrorCode::BatchChildRunning, name, CHILD_AGENT_RUNNING)
        })
}

/// KT-2209 — where a test hook runs in a batch delete.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BatchDeletePhase {
    /// After the first look, before the start locks.
    BeforeStartLocks,
    /// Under the start locks, after the last live and disk checks, before
    /// anything is released, cancelled or deleted.
    UnderStartLocks,
    /// Once the checkouts are released, before the deleting transaction.
    BeforeTransaction,
}

#[cfg(test)]
pub(crate) static BATCH_DELETE_HOOKS: std::sync::LazyLock<
    std::sync::Mutex<
        std::collections::HashMap<(String, BatchDeletePhase), super::streaming::AfterWorktreeMade>,
    >,
> = std::sync::LazyLock::new(Default::default);

#[cfg(test)]
async fn run_batch_delete_hook(run_id: &str, phase: BatchDeletePhase) {
    let hook = BATCH_DELETE_HOOKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(run_id.to_string(), phase));
    if let Some(hook) = hook {
        hook().await;
    }
}

/// KT-2209 — the deleting transaction refused: something changed in a child
/// since the handler's checks. Nothing was deleted.
#[derive(Debug)]
struct BatchDeleteRefused(BatchRefusal);

impl std::fmt::Display for BatchDeleteRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.text)
    }
}

impl std::error::Error for BatchDeleteRefused {}

/// KT-2209 — a refusal about one child, named by its title: short enough for
/// the person to read it whole.
fn child_refusal(title: &str, reason: &str) -> String {
    let title: String = title.chars().take(60).collect();
    format!("«{title}» cannot be deleted: {reason}")
}

/// KT-2270 — how a refusal names a child: its title, or the start of its id
/// when it has none.
fn child_name(id: &str, title: &str) -> String {
    match title.trim() {
        "" => id.chars().take(8).collect(),
        title => title.chars().take(60).collect(),
    }
}

/// KT-2270 — a batch delete's refusal: a code the interface words, with the
/// child it names, and the English sentence for agents.
#[derive(Debug)]
struct BatchRefusal {
    code: ApiErrorCode,
    child: Option<String>,
    text: String,
    /// The other values its sentence shows: a time to retry after, a count.
    params: std::collections::BTreeMap<String, String>,
}

impl BatchRefusal {
    fn named(code: ApiErrorCode, name: &str, reason: &str) -> Self {
        Self {
            code,
            text: child_refusal(name, reason),
            child: Some(name.to_string()),
            params: Default::default(),
        }
    }

    fn with(mut self, name: &str, value: impl ToString) -> Self {
        self.params.insert(name.to_string(), value.to_string());
        self
    }

    fn child(code: ApiErrorCode, id: &str, title: &str, reason: &str) -> Self {
        Self::named(code, &child_name(id, title), reason)
    }

    fn changed() -> Self {
        Self {
            code: ApiErrorCode::BatchChanged,
            child: None,
            text: BATCH_CHANGED.to_string(),
            params: Default::default(),
        }
    }

    /// The response, with how many task checkouts went before it.
    fn response<T: serde::Serialize>(
        self,
        released: &[String],
        kept: &KeptAfterDelete,
    ) -> Json<ApiResponse<T>> {
        let mut params = self.params;
        if let Some(child) = self.child {
            params.insert("child".to_string(), child);
        }
        if !released.is_empty() {
            params.insert("released".to_string(), released.len().to_string());
        }
        let text = after_releases(self.text, released, kept);
        Json(ApiResponse::err_coded(self.code, text).with_error_params(params))
    }
}

/// The code of a refusal the release of a child's task checkouts gave.
fn settle_refusal_code(refusal: &str) -> ApiErrorCode {
    use crate::api::orchestration::{ORPHAN_HOLDS_WORK, UNFINISHED_EXECUTIONS};
    if refusal.starts_with(UNFINISHED_EXECUTIONS) {
        ApiErrorCode::BatchChildTaskExecution
    } else if refusal.starts_with(ORPHAN_HOLDS_WORK) {
        ApiErrorCode::BatchChildOrphanCheckout
    } else {
        ApiErrorCode::BatchChildCheckoutHeld
    }
}

/// KT-2209 — one child of a batch about to be deleted, as read from its row.
struct BatchChild {
    id: String,
    title: String,
    /// Its own worktree, if it has one that is no task execution's checkout.
    own: Option<OwnWorktree>,
    /// Its worktree when it is a task checkout instead.
    task_checkout: Option<String>,
    /// The keys its live work would be registered under: an agent or a
    /// command found under one may write in `own`.
    cancel_keys: Vec<String>,
}

/// KT-2209 — what a batch delete is judged on, read on the connection so that
/// no disk is touched while it is held.
struct BatchDeleteFacts {
    children: Vec<BatchChild>,
    /// Active workflow runs and the worktree each works in.
    active_runs: Vec<(String, String)>,
    /// Every discussion's worktree (id, path).
    worktree_rows: Vec<(String, String)>,
}

impl BatchDeleteFacts {
    async fn read_from(db: &crate::db::Database, run_id: &str) -> anyhow::Result<Self> {
        let run_id = run_id.to_string();
        db.with_conn(move |conn| Self::read(conn, &run_id)).await
    }

    fn read(conn: &rusqlite::Connection, run_id: &str) -> anyhow::Result<Self> {
        let rows = conn
            .prepare("SELECT id, title FROM discussions WHERE workflow_run_id = ?1 ORDER BY id")?
            .query_map([run_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut children = Vec::new();
        for (id, title) in rows {
            children.push(BatchChild {
                own: own_worktree_of(conn, &id)?,
                task_checkout: task_checkout_of(conn, &id)?,
                cancel_keys: discussion_cancel_keys(conn, &id)?,
                id,
                title,
            });
        }
        let pairs = |query: &str| -> anyhow::Result<Vec<(String, String)>> {
            Ok(conn
                .prepare(query)?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        };
        Ok(Self {
            children,
            active_runs: pairs(ACTIVE_RUN_WORKTREES)?,
            worktree_rows: pairs(DISCUSSION_WORKTREES)?,
        })
    }

    /// A child whose agent or command still runs: its worktree is never
    /// judged, nor removed, while a process may be writing in it. The person
    /// stops the batch, then deletes it.
    fn live_agent(&self, state: &AppState) -> Option<BatchRefusal> {
        let children: Vec<(String, Vec<String>)> = self
            .children
            .iter()
            .map(|child| {
                (
                    child_name(&child.id, &child.title),
                    child.cancel_keys.clone(),
                )
            })
            .collect();
        live_agent_refusal(state, &children)
    }

    /// What the delete of each child alone would refuse for its worktree: a
    /// workflow run still works in it, or it holds unsaved work. One worktree
    /// another discussion shares is kept whatever it holds; one two children
    /// share is judged and removed once. Runs git: blocking.
    fn judge(self) -> Result<JudgedBatch, BatchRefusal> {
        let batch: std::collections::HashSet<String> =
            self.children.iter().map(|child| child.id.clone()).collect();
        let mut judged = JudgedBatch {
            children: Vec::new(),
            active_run_ids: self.active_runs.iter().map(|(id, _)| id.clone()).collect(),
        };
        let mut removed: Vec<String> = Vec::new();
        for child in self.children {
            let mut verdict = JudgedChild {
                id: child.id.clone(),
                own: None,
                own_path: child.own.as_ref().map(|own| own.path.clone()),
                task_checkout: child.task_checkout.clone(),
                orphans: Vec::new(),
            };
            if let Some(own) = child.own {
                if let Some((run, _)) = self
                    .active_runs
                    .iter()
                    .find(|(_, path)| same_worktree(path, &own.path))
                {
                    return Err(BatchRefusal::child(
                        ApiErrorCode::BatchChildWorktreeInUse,
                        &child.id,
                        &child.title,
                        &format!(
                            "workflow run {run} is still working in its worktree. Retry once it has finished."
                        ),
                    ));
                }
                let shared = self.worktree_rows.iter().any(|(id, path)| {
                    id != &child.id
                        && !batch.contains(id.as_str())
                        && same_worktree(path, &own.path)
                });
                let twin = removed.iter().any(|path| same_worktree(path, &own.path));
                if !twin {
                    // Shared, it is kept whatever it holds, unless its sharers go before
                    // the removal looks again (KT-2270).
                    if !shared {
                        if let Some(verdict) = unsaved_work_verdict(&own) {
                            let code = match verdict {
                                UnsavedVerdict::Work(_) => ApiErrorCode::BatchChildUnsavedWork,
                                UnsavedVerdict::Unreadable(_) => {
                                    ApiErrorCode::BatchChildWorktreeUnreadable
                                }
                            };
                            return Err(BatchRefusal::child(
                                code,
                                &child.id,
                                &child.title,
                                verdict.text(),
                            ));
                        }
                    }
                    removed.push(own.path.clone());
                    verdict.own = Some(own);
                }
            }
            judged.children.push(verdict);
        }
        Ok(judged)
    }
}

const ACTIVE_RUN_WORKTREES: &str =
    "SELECT id, workspace_path FROM workflow_runs WHERE workspace_path IS NOT NULL
        AND status IN ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota')
      ORDER BY id";

const DISCUSSION_WORKTREES: &str = "SELECT id, workspace_path FROM discussions
      WHERE workspace_path IS NOT NULL AND workspace_path != '' ORDER BY id";

/// KT-2209 — one child as the batch delete judged it under the locks.
struct JudgedChild {
    id: String,
    /// Its worktree, removed once its row is gone unless a discussion still names
    /// it; `None` without one, or when an earlier child removes the same one.
    own: Option<OwnWorktree>,
    /// The worktree its row named when judged.
    own_path: Option<String>,
    /// Its task checkout when judged: once released, its row still names it.
    task_checkout: Option<String>,
    /// Its orphaned checkouts' paths once the release ran: none holds work.
    orphans: Vec<String>,
}

/// KT-2209 — a batch as its delete judged it, for the deleting transaction to
/// check against with no disk look: anything changed since refuses.
struct JudgedBatch {
    children: Vec<JudgedChild>,
    active_run_ids: std::collections::HashSet<String>,
}

impl JudgedBatch {
    /// Read the children's orphaned checkouts once the release ran, then look
    /// at the disk off the connection: one still there holds work, and
    /// refuses, as the delete of one discussion does.
    async fn with_orphans_after_release(
        mut self,
        db: &crate::db::Database,
        children: &[(String, String)],
    ) -> anyhow::Result<Result<Self, BatchRefusal>> {
        let lookup = children.to_vec();
        let orphans = db
            .with_conn(move |conn| {
                lookup
                    .into_iter()
                    .map(|(id, title)| {
                        let paths: Vec<String> =
                            crate::db::discussion_workspaces::orphaned_checkouts_of_discussion(
                                conn, &id,
                            )?
                            .into_iter()
                            .map(|orphan| orphan.canonical_path.unwrap_or_default())
                            .collect();
                        Ok((id, title, paths))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()
            })
            .await?;
        let held = tokio::task::spawn_blocking({
            let orphans = orphans.clone();
            move || {
                orphans.iter().find_map(|(id, title, paths)| {
                    paths
                        .iter()
                        .find(|path| crate::core::scanner::resolve_host_path(path).exists())
                        .map(|path| {
                            BatchRefusal::child(
                                ApiErrorCode::BatchChildOrphanCheckout,
                                id,
                                title,
                                &format!(
                                    "an orphaned worker checkout still holds work at {path}: retry once it is saved or released"
                                ),
                            )
                        })
                })
            }
        })
        .await
        .unwrap_or_else(|error| {
            Some(BatchRefusal {
                code: ApiErrorCode::Internal,
                child: None,
                text: format!("the orphaned checkout check failed: {error}"),
                params: Default::default(),
            })
        });
        if let Some(refusal) = held {
            return Ok(Err(refusal));
        }
        for (id, _, paths) in orphans {
            if let Some(child) = self.children.iter_mut().find(|child| child.id == id) {
                child.orphans = paths;
            }
        }
        Ok(Ok(self))
    }
}

/// The name a worktree's folder has: two paths naming one folder end in it.
fn folder_name(path: &str) -> Option<std::ffi::OsString> {
    std::path::Path::new(path)
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
}

/// KT-2209 — the own worktrees of discussions about to be deleted together (a
/// batch's children), read from their rows before they go.
#[derive(Debug, Default)]
pub struct WorktreesOfDeleted(Vec<(String, OwnWorktree)>);

impl WorktreesOfDeleted {
    /// Read in the deleting transaction, before the rows are deleted, with no
    /// disk look (KT-2209): anything that changed in a child since `judged`
    /// (an execution, an orphaned checkout, its worktree, a workflow run in a
    /// worktree of the batch) refuses the whole delete, before any row goes.
    fn read(
        conn: &rusqlite::Connection,
        ids: &[String],
        judged: &JudgedBatch,
    ) -> anyhow::Result<Self> {
        let refusal = |code: ApiErrorCode, id: &str, reason: &str| -> BatchRefusal {
            let title: String = conn
                .query_row("SELECT title FROM discussions WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .unwrap_or_default();
            BatchRefusal::child(code, id, &title, reason)
        };
        let refuse = |code: ApiErrorCode, id: &str, reason: &str| -> anyhow::Error {
            BatchDeleteRefused(refusal(code, id, reason)).into()
        };
        if judged.children.iter().map(|child| &child.id).ne(ids.iter()) {
            return Err(BatchDeleteRefused(BatchRefusal::changed()).into());
        }
        // The folders of the batch's worktrees: a row naming one of them is
        // the same worktree, however it spells the path.
        let mut folders: Vec<(std::ffi::OsString, usize)> = Vec::new();
        for (index, child) in judged.children.iter().enumerate() {
            if let Some(name) = child.own_path.as_deref().and_then(folder_name) {
                folders.push((name, index));
            }
        }
        for child in &judged.children {
            if let Some((reason, unfinished)) =
                crate::db::orchestration::discussion_delete_blockers(conn, &child.id)?
            {
                // Finished executions that only hold a checkout leave nothing to cancel.
                let refused = match unfinished {
                    0 => refusal(ApiErrorCode::BatchChildCheckoutHeld, &child.id, &reason),
                    count => refusal(ApiErrorCode::BatchChildTaskExecution, &child.id, &reason)
                        .with("executions", count),
                };
                return Err(BatchDeleteRefused(refused).into());
            }
            for orphan in
                crate::db::discussion_workspaces::orphaned_checkouts_of_discussion(conn, &child.id)?
            {
                let path = orphan.canonical_path.unwrap_or_default();
                if !child.orphans.contains(&path) {
                    return Err(refuse(
                        ApiErrorCode::BatchChildOrphanCheckout,
                        &child.id,
                        &format!(
                            "an orphaned worker checkout appeared at {path} since the delete's check: retry"
                        ),
                    ));
                }
            }
            // The release removed the rows that made its task checkout one.
            let own = own_worktree_of(conn, &child.id)?
                .map(|own| own.path)
                .filter(|path| child.task_checkout.as_ref() != Some(path));
            if own != child.own_path {
                return Err(refuse(
                    ApiErrorCode::BatchChildWorktreeChanged,
                    &child.id,
                    "its worktree changed since the delete's check: retry",
                ));
            }
        }
        let pairs = |query: &str| -> anyhow::Result<Vec<(String, String)>> {
            Ok(conn
                .prepare(query)?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let in_folder = |path: &str| {
            folder_name(path).and_then(|name| {
                folders
                    .iter()
                    .find(|(folder, _)| *folder == name)
                    .map(|(_, index)| *index)
            })
        };
        for (run, path) in pairs(ACTIVE_RUN_WORKTREES)? {
            if judged.active_run_ids.contains(&run) {
                continue;
            }
            if let Some(index) = in_folder(&path) {
                return Err(refuse(
                    ApiErrorCode::BatchChildWorktreeInUse,
                    &judged.children[index].id,
                    &format!(
                        "workflow run {run} started in its worktree since the delete's check. Retry once it has finished."
                    ),
                ));
            }
        }
        // A worktree a discussion outside the batch names is kept: the removal
        // reads the rows again once the batch's are gone (KT-2270).
        Ok(Self(
            judged
                .children
                .iter()
                .filter_map(|child| child.own.clone().map(|own| (child.id.clone(), own)))
                .collect(),
        ))
    }

    /// Once the rows are gone, remove each worktree and its branch as the
    /// delete of one discussion does: one another discussion still names
    /// stays, and so does one written to since the delete's check. Returns
    /// what stays, and why. The rows are read once, the paths compared and
    /// the disk looked at off the connection and off the runtime.
    pub async fn remove(self, db: &crate::db::Database) -> KeptAfterDelete {
        let mut kept = KeptAfterDelete::default();
        if self.0.is_empty() {
            return kept;
        }
        let ids: Vec<String> = self.0.iter().map(|(id, _)| id.clone()).collect();
        let named = db
            .with_conn(move |conn| {
                let rows = conn
                    .prepare(DISCUSSION_WORKTREES)?
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let branch_users = ids
                    .iter()
                    .map(|id| branches_named_elsewhere(conn, id))
                    .collect::<anyhow::Result<Vec<_>>>()?;
                Ok((rows, branch_users))
            })
            .await;
        let kept_all =
            |kept: &mut KeptAfterDelete, owned: Vec<(String, OwnWorktree)>, why: &str| {
                for (_, own) in owned {
                    let detail = format!("worktree kept at {}: {why}", own.path);
                    kept.keep(BatchDeleteKept::worktree(
                        own.path,
                        BatchDeleteKeptReason::Other,
                        detail,
                    ));
                }
            };
        let (rows, branch_users) = match named {
            Ok(named) => named,
            Err(error) => {
                kept_all(&mut kept, self.0, &error.to_string());
                return kept;
            }
        };
        let owned = self.0;
        let sharers = tokio::task::spawn_blocking({
            let owned = owned.clone();
            move || {
                owned
                    .iter()
                    .map(|(id, own)| {
                        rows.iter()
                            .filter(|(other, path)| other != id && same_worktree(path, &own.path))
                            .map(|(other, _)| other.clone())
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>()
            }
        })
        .await;
        let sharers = match sharers {
            Ok(sharers) => sharers,
            Err(error) => {
                kept_all(
                    &mut kept,
                    owned,
                    &format!("the check of the discussions sharing it failed: {error}"),
                );
                return kept;
            }
        };
        for (((id, own), sharers), branch_users) in owned.into_iter().zip(sharers).zip(branch_users)
        {
            if !sharers.is_empty() {
                kept.keep(BatchDeleteKept::shared_worktree(own.path, sharers));
                continue;
            }
            if let Some(item) = remove_own_worktree_kept(&id, own, branch_users).await {
                kept.keep(item);
            }
        }
        kept
    }
}

/// KT-2209 — what a batch delete left on disk, and why.
#[derive(Debug, Default)]
pub struct KeptAfterDelete {
    /// Worktrees: shared with another discussion, or written to since the
    /// delete's check.
    pub worktrees: Vec<String>,
    /// Branches whose worktree went: a commit on them is reachable from no
    /// other ref, or another discussion names them.
    pub branches: Vec<String>,
    /// What the release of a child's finished task checkouts says that keeps
    /// no branch.
    pub notes: Vec<String>,
    /// KT-2270 — each worktree and branch above, its reason as a code.
    pub items: Vec<BatchDeleteKept>,
}

impl KeptAfterDelete {
    /// Keep `item`, its English sentence in `worktrees` or `branches`.
    fn keep(&mut self, item: BatchDeleteKept) {
        match item.kind {
            BatchDeleteKeptKind::Worktree => self.worktrees.push(item.detail.clone()),
            BatchDeleteKeptKind::Branch => self.branches.push(item.detail.clone()),
        }
        self.items.push(item);
    }
}

/// How [`remove_own_worktree`] says a branch, not a worktree, stayed.
const BRANCH_KEPT: &str = "branch kept: ";

/// A discussion's own worktree, as its delete handles it.
#[derive(Debug, Clone)]
struct OwnWorktree {
    path: String,
    /// The project's folder as stored: resolved only where the disk is used
    /// (under Docker, resolving stats `/host-home…`), never on the connection.
    project_path: String,
    /// A review's detached checkout is disposable (KT-1645).
    review: bool,
    /// The discussion's own branch: the only one its delete may remove.
    branch: Option<String>,
}

impl OwnWorktree {
    /// The project's repository on this host.
    fn repo(&self) -> std::path::PathBuf {
        crate::core::scanner::resolve_host_path(&self.project_path)
    }
}

/// The worktree of `id` when it is a task execution's checkout (KT-2270).
fn task_checkout_of(conn: &rusqlite::Connection, id: &str) -> anyhow::Result<Option<String>> {
    let path =
        crate::db::discussions::get_discussion(conn, id)?.and_then(|disc| disc.workspace_path);
    match path {
        Some(path) if crate::db::orchestration::is_task_checkout(conn, id, &path)? => {
            Ok(Some(path))
        }
        _ => Ok(None),
    }
}

/// The worktree of `id`, unless it has none or it is a task execution's checkout.
fn own_worktree_of(conn: &rusqlite::Connection, id: &str) -> anyhow::Result<Option<OwnWorktree>> {
    let Some(disc) = crate::db::discussions::get_discussion(conn, id)? else {
        return Ok(None);
    };
    let (Some(path), Some(project_id)) = (disc.workspace_path, disc.project_id) else {
        return Ok(None);
    };
    if crate::db::orchestration::is_task_checkout(conn, id, &path)? {
        return Ok(None);
    }
    let project_path = crate::db::projects::get_project(conn, &project_id)?
        .map(|project| project.path)
        .unwrap_or_default();
    if project_path.is_empty() {
        return Ok(None);
    }
    Ok(Some(OwnWorktree {
        path,
        project_path,
        review: disc.workspace_mode == crate::db::discussions::REVIEW_WORKSPACE_MODE,
        branch: disc.worktree_branch.filter(|branch| !branch.is_empty()),
    }))
}

/// Whether `a` and `b` name one directory: same spelling, or same canonical path.
/// Only paths ending in the same name are canonicalised (a filesystem look each).
fn same_worktree(a: &str, b: &str) -> bool {
    let (a, b) = (std::path::Path::new(a), std::path::Path::new(b));
    a == b
        || (a.file_name().is_some()
            && a.file_name() == b.file_name()
            && crate::core::worktree::same_path(
                &crate::core::scanner::resolve_host_path(&a.to_string_lossy()),
                &crate::core::scanner::resolve_host_path(&b.to_string_lossy()),
            ))
}

/// The other discussions whose worktree is `own`, however they spell it: a same-slug
/// reuse (KT-1811) stores git's canonical path, the first discussion Kronn's.
fn sharers_of(
    conn: &rusqlite::Connection,
    id: &str,
    own: &OwnWorktree,
) -> anyhow::Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT id, workspace_path FROM discussions
          WHERE workspace_path IS NOT NULL AND workspace_path != '' AND id != ?1 ORDER BY id",
    )?;
    let rows = statement
        .query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, path)| same_worktree(path, &own.path))
        .map(|(other, _)| other)
        .collect())
}

/// `own`, unless another discussion shares it: that worktree is kept whatever it
/// holds, so its files are no reason to refuse.
fn unshared(
    conn: &rusqlite::Connection,
    id: &str,
    own: Option<OwnWorktree>,
) -> anyhow::Result<Option<OwnWorktree>> {
    match own {
        Some(own) if sharers_of(conn, id, &own)?.is_empty() => Ok(Some(own)),
        _ => Ok(None),
    }
}

/// A workflow run still working in `own`, which the delete would take from it.
fn active_run_refusal(
    conn: &rusqlite::Connection,
    own: &OwnWorktree,
) -> anyhow::Result<Option<String>> {
    let mut statement = conn.prepare(
        "SELECT id, workspace_path FROM workflow_runs WHERE workspace_path IS NOT NULL
            AND status IN ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota')
          ORDER BY id",
    )?;
    let runs = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(runs
        .into_iter()
        .find(|(_, path)| same_worktree(path, &own.path))
        .map(|(run, _)| {
            format!(
                "workflow run {run} is still working in {}: retry once it has finished",
                own.path
            )
        }))
}

/// The branches another discussion's worktree row or an active orchestration run names,
/// with who names each (KT-2084): never deleted, whether or not their paths still exist.
fn branches_named_elsewhere(
    conn: &rusqlite::Connection,
    id: &str,
) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
    let rows =
        |query: &str, params: &[&dyn rusqlite::ToSql]| -> rusqlite::Result<Vec<(String, String)>> {
            conn.prepare(query)?
                .query_map(params, |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        };
    let named_by = [
        (
            rows(
                "SELECT id, worktree_branch FROM discussions
                  WHERE id != ?1 AND worktree_branch IS NOT NULL AND worktree_branch != ''",
                &[&id],
            )?,
            "the worktree of discussion",
        ),
        (
            rows(
                "SELECT disc_id, branch FROM discussion_workspaces
                  WHERE disc_id != ?1 AND branch != ''",
                &[&id],
            )?,
            "a worktree row of discussion",
        ),
        (
            rows(
                "SELECT id, target_branch FROM orchestration_runs
                  WHERE status = 'active' AND target_branch IS NOT NULL AND target_branch != ''",
                &[],
            )?,
            "active orchestration run",
        ),
    ];
    let mut named = std::collections::BTreeMap::new();
    for (found, who) in named_by {
        for (owner, branch) in found {
            named
                .entry(branch)
                .or_insert_with(|| format!("{who} {owner} names it"));
        }
    }
    Ok(named)
}

/// [`unsaved_work_refusal`] on a blocking thread, outside the database lock (KT-1646).
async fn unsaved_work_off_the_lock(own: Option<OwnWorktree>) -> Option<String> {
    let own = own?;
    tokio::task::spawn_blocking(move || unsaved_work_refusal(&own))
        .await
        .unwrap_or_else(|error| Some(format!("the worktree check failed: {error}")))
}

/// Why `own` cannot go: uncommitted or ignored work in it or in its submodules,
/// commits on its detached HEAD, or a state that cannot be read. Runs git: blocking.
fn unsaved_work_refusal(own: &OwnWorktree) -> Option<String> {
    unsaved_work_verdict(own).map(|verdict| verdict.text().to_string())
}

/// KT-2270 — what [`unsaved_work_refusal`] found: work a removal would lose,
/// or a worktree whose state cannot be read.
enum UnsavedVerdict {
    Work(String),
    Unreadable(String),
}

impl UnsavedVerdict {
    fn text(&self) -> &str {
        match self {
            Self::Work(text) | Self::Unreadable(text) => text,
        }
    }
}

/// [`unsaved_work_refusal`], told apart.
fn unsaved_work_verdict(own: &OwnWorktree) -> Option<UnsavedVerdict> {
    if own.review {
        return None;
    }
    let checkout = crate::core::scanner::resolve_host_path(&own.path);
    if !checkout.exists() {
        return None;
    }
    // A worktree Kronn does not manage, or one git no longer lists, stays on disk whatever it
    // holds: nothing to judge.
    if crate::core::worktree::is_unregistered_managed_worktree(&own.repo(), &checkout) {
        return None;
    }
    if matches!(
        crate::core::worktree::is_managed_discussion_worktree(&own.repo(), &checkout),
        Ok(false)
    ) {
        return None;
    }
    let path = &own.path;
    match crate::core::worktree::unsaved_work(&own.repo(), &checkout, path) {
        Ok(work) => work.map(UnsavedVerdict::Work),
        // A reftable repository: retrying changes nothing, the reason says what to do.
        Err(error) if error.contains(crate::core::lane_git::snapshot::REFTABLE_FORMAT) => {
            Some(UnsavedVerdict::Unreadable(error))
        }
        Err(error) => Some(UnsavedVerdict::Unreadable(format!(
            "the state of the worktree {path} cannot be read ({error}): check it, then retry"
        ))),
    }
}

/// Remove `own` once its discussion is deleted; `Some` says where and why it, or its
/// branch, stays.
async fn remove_own_worktree(
    disc_id: &str,
    own: OwnWorktree,
    branch_users: std::collections::BTreeMap<String, String>,
) -> Option<String> {
    remove_own_worktree_kept(disc_id, own, branch_users)
        .await
        .map(|kept| kept.detail)
}

/// [`remove_own_worktree`], with what stays and its reason as a code (KT-2270).
async fn remove_own_worktree_kept(
    disc_id: &str,
    own: OwnWorktree,
    branch_users: std::collections::BTreeMap<String, String>,
) -> Option<BatchDeleteKept> {
    use crate::core::worktree::{UNMANAGED_WORKTREE, UNREGISTERED_WORKTREE};
    use BatchDeleteKeptReason as Reason;
    let path = own.path.clone();
    let users = branch_users.clone();
    let removed = tokio::task::spawn_blocking(move || {
        // Written to since the handler's check: the row is gone, the work stays.
        match unsaved_work_verdict(&own) {
            Some(UnsavedVerdict::Work(reason)) => return Err((Reason::UnsavedWork, reason)),
            Some(UnsavedVerdict::Unreadable(reason)) => {
                return Err((Reason::UnreadableWorktree, reason))
            }
            None => {}
        }
        let checkout = crate::core::scanner::resolve_host_path(&own.path);
        if checkout.exists()
            && crate::core::worktree::is_unregistered_managed_worktree(&own.repo(), &checkout)
        {
            return Err((
                Reason::UnregisteredWorktree,
                UNREGISTERED_WORKTREE.to_string(),
            ));
        }
        if checkout.exists()
            && !crate::core::worktree::is_managed_discussion_worktree(&own.repo(), &checkout)
                .map_err(|reason| (Reason::Other, reason))?
        {
            return Err((Reason::UnmanagedWorktree, UNMANAGED_WORKTREE.to_string()));
        }
        let removed = if own.review {
            crate::core::worktree::remove_discussion_worktree(&own.repo(), &own.path, None)
                .map(|()| crate::core::worktree::DeletedDiscussionBranch::NoBranch)
        } else {
            crate::core::worktree::remove_deleted_discussion_worktree(
                &own.repo(),
                &own.path,
                own.branch.as_deref(),
                &branch_users,
            )
        };
        removed.map_err(|reason| {
            let code = if reason == UNMANAGED_WORKTREE {
                Reason::UnmanagedWorktree
            } else if crate::core::worktree::holds_nested_repository(&reason) {
                Reason::NestedRepository
            } else {
                Reason::Other
            };
            (code, reason)
        })
    })
    .await
    .unwrap_or_else(|error| Err((Reason::Other, format!("the removal task failed: {error}"))));
    match removed {
        Ok(crate::core::worktree::DeletedDiscussionBranch::Kept { branch, reason }) => {
            tracing::warn!("discussion {disc_id} deleted, its branch {branch} kept: {reason}");
            use crate::core::worktree::{
                not_the_discussion_branch, unmerged_commit, NO_OWN_BRANCH,
            };
            let code = if let Some(commit) = unmerged_commit(&reason) {
                Reason::UnmergedCommit {
                    commit: commit.to_string(),
                }
            } else if let Some(expected) = not_the_discussion_branch(&reason) {
                Reason::NotTheDiscussionBranch {
                    expected: expected.to_string(),
                }
            } else if reason == NO_OWN_BRANCH {
                Reason::NoOwnBranch
            } else if users.get(&branch) == Some(&reason) {
                Reason::BranchInUse
            } else {
                Reason::Other
            };
            let detail = format!("{BRANCH_KEPT}{branch} ({reason})");
            Some(BatchDeleteKept::branch(Some(branch), code, detail))
        }
        Ok(_) => None,
        // Stopped midway: the reason says what of the worktree is left.
        Err((_, reason)) if reason.starts_with(crate::core::worktree::PARTLY_REMOVED) => {
            tracing::warn!("discussion {disc_id} deleted, its worktree {path} {reason}");
            let detail = format!("worktree {path} {reason}");
            Some(BatchDeleteKept::worktree(
                path,
                Reason::PartlyRemoved,
                detail,
            ))
        }
        Err((code, reason)) => {
            tracing::warn!("discussion {disc_id} deleted, its worktree {path} kept: {reason}");
            let detail = format!("worktree kept at {path}: {reason}");
            Some(BatchDeleteKept::worktree(path, code, detail))
        }
    }
}

/// What a grant to contacts found once its request was read: it gives a
/// contact access it did not have (the code is asked first), or it only
/// announces again what is already shared.
enum Share {
    Widens,
    Done(String, String),
}

/// The members `contact_ids` may join: contacts this side can reach, never a
/// refused or unknown one.
fn shareable_members(conn: &rusqlite::Connection, contact_ids: &[String]) -> anyhow::Result<()> {
    if contact_ids.is_empty() {
        anyhow::bail!("No contact to share with");
    }
    for id in contact_ids {
        match crate::db::contacts::get_contact(conn, id)? {
            Some(contact) if crate::db::contacts::dials_outbound(&contact.status) => {}
            Some(contact) => anyhow::bail!(
                "{} cannot be given access: pair this contact again first",
                contact.pseudo
            ),
            None => anyhow::bail!("Contact not found"),
        }
    }
    Ok(())
}

/// POST /api/discussions/:id/share — share a discussion with contacts.
///
/// KT-2369 (D19) — giving a contact access asks for the strong confirmation.
/// Everything is checked first, so a code is never spent on a refused share
/// (KT-2342's validate-then-require); a share that adds nobody only announces
/// the discussion again and asks nothing.
#[allow(clippy::result_large_err)] // the refusal is the response
pub async fn share(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    strong: crate::api::strong_confirm::Strong,
    Path(id): Path<String>,
    Json(req): Json<ShareDiscussionRequest>,
) -> Result<Json<ApiResponse<String>>, Response> {
    // KT-2342 PERSON_ONLY_ROUTES — granting another Kronn access is a person's
    // act: an agent's bridge token is refused, code or not (the bridge gate
    // refuses it before any code is checked).
    if bridge.is_some() {
        return Err(crate::api::strong_confirm::person_only());
    }
    let share = |proven: bool| {
        let (database, disc_id, contact_ids) =
            (state.db.clone(), id.clone(), req.contact_ids.clone());
        async move {
            database
                .with_conn(move |conn| {
                    // The members are read, checked and written in one write
                    // transaction: no other change lands between the check
                    // and the write.
                    let tx = rusqlite::Transaction::new_unchecked(
                        conn,
                        rusqlite::TransactionBehavior::Immediate,
                    )?;
                    let conn: &rusqlite::Connection = &tx;
                    let disc = crate::db::discussions::get_discussion(conn, &disc_id)?
                        .ok_or_else(|| anyhow::anyhow!("Discussion not found"))?;
                    if crate::db::discussions::shared_host(conn, &disc.id)?.is_some() {
                        anyhow::bail!(
                            "This discussion was shared with you: only its host shares it"
                        );
                    }
                    shareable_members(conn, &contact_ids)?;
                    let widens = contact_ids
                        .iter()
                        .any(|cid| !disc.shared_with.contains(cid));
                    if widens && !proven {
                        return Ok(Share::Widens);
                    }
                    let shared_id = disc.shared_id.unwrap_or_else(|| Uuid::new_v4().to_string());
                    let mut all_shared = disc.shared_with;
                    let mut added = Vec::new();
                    for cid in &contact_ids {
                        if !all_shared.contains(cid) {
                            all_shared.push(cid.clone());
                            added.push(cid.clone());
                        }
                    }
                    crate::db::discussions::update_discussion_sharing(
                        conn,
                        &disc.id,
                        &shared_id,
                        &all_shared,
                    )?;
                    // KT-2401 — sent when each new member's link is up: now
                    // for one online, as soon as it comes up for one offline.
                    crate::db::discussions::update_share_pending(conn, &disc.id, &added, &[])?;
                    tx.commit()?;
                    Ok(Share::Done(shared_id, disc.title))
                })
                .await
        }
    };
    let result = match share(false).await {
        Ok(Share::Widens) => {
            strong.require(&state).await?;
            share(true).await
        }
        judged => judged,
    };
    match result {
        Ok(Share::Done(shared_id, title)) => {
            crate::api::federation::announce_share(&state, shared_id.clone(), title).await;
            Ok(Json(ApiResponse::ok(shared_id)))
        }
        Ok(Share::Widens) => Err(crate::api::strong_confirm::proof_required()),
        Err(e) => Ok(Json(ApiResponse::err_coded(
            ApiErrorCode::DiscussionShare,
            format!("{}", e),
        ))),
    }
}

/// KT-2371 — `DELETE /api/discussions/{id}/share/{contact_id}`: the contact
/// leaves the members, so nothing more reaches it and what it still sends is
/// refused; the copy on its side stays. Taking access back asks for no code.
pub async fn unshare(
    State(state): State<AppState>,
    Path((id, contact_id)): Path<(String, String)>,
) -> Json<ApiResponse<Vec<String>>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let Some(disc) = crate::db::discussions::get_discussion(conn, &id)? else {
                return Ok(Err("Discussion not found"));
            };
            let Some(shared_id) = disc.shared_id else {
                return Ok(Err("This discussion is not shared"));
            };
            if crate::db::discussions::shared_host(conn, &disc.id)?.is_some() {
                return Ok(Err(
                    "This discussion was shared with you: only its host changes its members",
                ));
            }
            let members: Vec<String> = disc
                .shared_with
                .iter()
                .filter(|member| **member != contact_id)
                .cloned()
                .collect();
            if members.len() == disc.shared_with.len() {
                return Ok(Err("This contact is not a member of this discussion"));
            }
            crate::db::discussions::update_discussion_sharing(
                conn, &disc.id, &shared_id, &members,
            )?;
            // KT-2401 — a share taken back before it reached the contact is
            // never sent.
            crate::db::discussions::update_share_pending(
                conn,
                &disc.id,
                &[],
                std::slice::from_ref(&contact_id),
            )?;
            Ok(Ok((members, shared_id, contact_id)))
        })
        .await;
    match result {
        Ok(Ok((members, shared_discussion_id, target))) => {
            let _ = state.ws_broadcast.send(WsMessage::ShareWithdrawn {
                shared_discussion_id,
                target_contact: Some(target),
            });
            Json(ApiResponse::ok(members))
        }
        Ok(Err(reason)) => Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Validation,
            reason,
        )),
        Err(e) => Json(ApiResponse::err_coded(
            crate::models::ApiErrorCode::Internal,
            format!("DB error: {e}"),
        )),
    }
}

/// DELETE /api/discussions/:id/messages/:message_id
#[derive(Debug, serde::Deserialize, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ReviseNoteRequest {
    pub content: String,
}

/// KT-580 — `PATCH /api/discussions/{id}/notes/{message_id}`
///
/// Rewrites a note where it sits. Separate from the turn revision on purpose:
/// that one refuses anything but the last User message and wakes the agent
/// again, neither of which makes sense for a note.
pub async fn revise_note(
    State(state): State<AppState>,
    Path((discussion_id, message_id)): Path<(String, String)>,
    Json(request): Json<ReviseNoteRequest>,
) -> Response {
    let content = request.content.trim().to_string();
    if content.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::DiscussionEmptyNote,
                "An empty note says nothing",
            )),
        )
            .into_response();
    }
    let result = state
        .db
        .with_conn(move |connection| {
            Ok(crate::db::discussions::revise_note_message(
                connection,
                &discussion_id,
                &message_id,
                &content,
            ))
        })
        .await;
    match result {
        Ok(Ok(revision)) => (StatusCode::OK, Json(ApiResponse::ok(revision))).into_response(),
        Ok(Err(error)) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::DiscussionNoteMissing,
                error.to_string(),
            )),
        )
            .into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::DiscussionNoteSave,
                format!("DB error: {error}"),
            )),
        )
            .into_response(),
    }
}

pub async fn delete_message(
    State(state): State<AppState>,
    Path((discussion_id, message_id)): Path<(String, String)>,
) -> Response {
    let result = state
        .db
        .with_conn(move |connection| {
            Ok(crate::db::discussions::tombstone_message(
                connection,
                &discussion_id,
                &message_id,
            ))
        })
        .await;

    match result {
        Ok(Ok(disk_paths)) => {
            for path in disk_paths {
                crate::core::context_files::delete_image_from_disk(&path);
            }
            (StatusCode::OK, Json(ApiResponse::ok(()))).into_response()
        }
        Ok(Err(crate::db::discussions::TombstoneMessageError::NotFound)) => (
            StatusCode::NOT_FOUND,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::NotFound,
                "Message not found",
            )),
        )
            .into_response(),
        Ok(Err(crate::db::discussions::TombstoneMessageError::DispatchInProgress)) => (
            StatusCode::CONFLICT,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::Conflict,
                "The message is still being processed by an agent",
            )),
        )
            .into_response(),
        Ok(Err(crate::db::discussions::TombstoneMessageError::Immutable)) => (
            StatusCode::CONFLICT,
            Json(ApiResponse::<()>::err_coded(
                ApiErrorCode::Conflict,
                "Execution context cards are immutable and cannot be deleted",
            )),
        )
            .into_response(),
        Ok(Err(error)) => {
            tracing::error!("Failed to tombstone discussion message: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::Internal,
                    "Failed to delete message",
                )),
            )
                .into_response()
        }
        Err(error) => {
            tracing::error!("Failed to run discussion message deletion: {error}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiResponse::<()>::err_coded(
                    ApiErrorCode::Internal,
                    "Failed to delete message",
                )),
            )
                .into_response()
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "crud_exact_model_first_turn_tests.rs"]
mod exact_model_first_turn_tests;

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    async fn state_with_disc(disc_id: &str) -> AppState {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let disc_id = disc_id.to_string();
        db.with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at, message_count, workspace_mode)
                 VALUES (?1, 'T2 disc', ?2, ?2, 0, 'Direct')",
                rusqlite::params![disc_id, now],
            )?;
            Ok(())
        }).await.unwrap();
        let cfg = Arc::new(RwLock::new(crate::core::config::default_config()));
        AppState::new_defaults(cfg, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    #[tokio::test]
    async fn a_room_with_an_unidentified_peer_still_opens() {
        // One `Unknown` session used to fail the whole detail with "unknown
        // persisted agent type", so the room never rendered.
        let state = state_with_disc("d-unknown").await;
        let (claude, detail) = state
            .db
            .with_conn(|conn| {
                crate::db::discussions::set_disc_no_agent(conn, "d-unknown", true)?;
                crate::db::discussion_sessions::create_session(
                    conn,
                    "d-unknown",
                    "Unknown",
                    Some("sess-unknown"),
                    "peer",
                )?;
                let claude = crate::db::discussion_sessions::create_session(
                    conn,
                    "d-unknown",
                    "ClaudeCode",
                    Some("sess-claude"),
                    "peer",
                )?;
                Ok((
                    claude,
                    load_detail(
                        conn,
                        "d-unknown",
                        &crate::workflows::step_room::WorkflowStepRooms::default(),
                    )?,
                ))
            })
            .await
            .unwrap();
        let detail = detail.expect("the room exists");
        assert_eq!(
            detail.default_targets,
            vec![crate::models::MessageTarget::cli(
                crate::models::AgentType::ClaudeCode,
                claude
            )]
        );
    }

    #[tokio::test]
    async fn delete_discussion_cancels_a_live_agent_before_deleting() {
        // Deleting a disc with a running agent must fire its
        // disc-keyed token first, or the agent writes into a deleted row.
        let state = state_with_disc("d-live").await;
        let token = tokio_util::sync::CancellationToken::new();
        state
            .cancel_registry
            .lock()
            .unwrap()
            .insert("d-live".into(), token.clone());

        let resp = delete(State(state.clone()), Path("d-live".to_string())).await;
        assert!(resp.0.success, "delete must succeed: {:?}", resp.0.error);
        assert!(
            token.is_cancelled(),
            "the disc's agent token must be cancelled"
        );
        assert!(
            state.cancel_registry.lock().unwrap().is_empty(),
            "the cancelled token must be removed from the registry",
        );
    }

    #[tokio::test]
    async fn delete_discussion_cancels_a_dispatch_keyed_agent() {
        let state = state_with_disc("d-dispatch-live").await;
        state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, channel, content, timestamp, sort_order)
                     VALUES ('u-dispatch-live', 'd-dispatch-live', 'User', 'main', 'run', 'now', 1)",
                    [],
                )?;
                crate::db::agent_dispatch::enqueue(
                    conn,
                    crate::db::agent_dispatch::NewAgentDispatchJob {
                        id: "j-dispatch-live",
                        discussion_id: "d-dispatch-live",
                        trigger_message_id: "u-dispatch-live",
                        trigger_sort_order: 1,
                        dedupe_key: "j-dispatch-live",
                        agent_override: Some(&crate::models::AgentType::ClaudeCode),
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                crate::db::agent_dispatch::claim(conn, "j-dispatch-live")?;
                Ok(())
            })
            .await
            .unwrap();
        let token = tokio_util::sync::CancellationToken::new();
        state
            .cancel_registry
            .lock()
            .unwrap()
            .insert("j-dispatch-live".into(), token.clone());

        let response = delete(State(state.clone()), Path("d-dispatch-live".to_string())).await;
        assert!(response.0.success);
        assert!(token.is_cancelled());
        assert!(state.cancel_registry.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn delete_discussion_without_a_live_agent_succeeds() {
        let state = state_with_disc("d-idle").await;
        let resp = delete(State(state), Path("d-idle".to_string())).await;
        assert!(resp.0.success);
    }

    #[tokio::test]
    async fn an_empty_agent_room_has_no_blank_user_turn() {
        let state = state_with_disc("existing").await;
        state.declare_installed(&[AgentType::Ollama]);
        let request: CreateDiscussionRequest = serde_json::from_value(serde_json::json!({
            "project_id": null,
            "title": "Empty",
            "agent": "Ollama",
            "language": "fr",
            "initial_prompt": "  \n"
        }))
        .unwrap();
        let Json(response) = create(State(state.clone()), Json(request)).await;
        let disc = response.data.expect("room created");
        assert!(disc.messages.is_empty());
        assert_eq!((disc.message_count, disc.non_system_message_count), (0, 0));
        let stored = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_messages(conn, &disc.id))
            .await
            .unwrap();
        assert!(stored.is_empty());
    }

    #[tokio::test]
    async fn create_persists_initial_message_targets_and_their_tiers() {
        let state = state_with_disc("existing").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let request: CreateDiscussionRequest = serde_json::from_value(serde_json::json!({
            "project_id": null,
            "title": "Tiered launch",
            "agent": "Codex",
            "language": "fr",
            "initial_prompt": "@codex et @ollama",
            "initial_targets": [
                {
                    "kind": "discussion_agent",
                    "agent_type": "Codex",
                    "tier": "reasoning"
                },
                {
                    "kind": "agent",
                    "agent_type": "Ollama",
                    "tier": "economy"
                }
            ]
        }))
        .expect("valid create payload");

        let response = create(State(state.clone()), Json(request)).await;
        let discussion = response.0.data.expect("discussion created");
        assert_eq!(
            discussion.participants,
            vec![AgentType::Codex, AgentType::Ollama],
            "every initial native target must remain visible in the room",
        );
        let message_id = discussion.messages[0].id.clone();
        let targets = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_message_targets(conn, &message_id))
            .await
            .expect("targets loaded");

        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].agent_type, AgentType::Codex);
        assert_eq!(targets[0].tier, Some(ModelTier::Reasoning));
        assert_eq!(targets[1].agent_type, AgentType::Ollama);
        assert_eq!(targets[1].tier, Some(ModelTier::Economy));
    }

    /// Self-contained fixture for the Quick Prompt and connection cases (not the
    /// `full-tests` one): a `general` discussion, two Custom connections, and the
    /// `global` Quick Prompt, agent Custom with the saved model `saved-model`.
    async fn exact_model_prompt_state() -> AppState {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        db.with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at, message_count, workspace_mode)
                 VALUES ('general', 'General', ?1, ?1, 0, 'Direct')",
                rusqlite::params![now],
            )?;
            for (id, alias) in [("saved-provider", "saved"), ("saved-provider-2", "saved2")] {
                let connection = serde_json::from_value(serde_json::json!({
                    "id": id, "display_name": id, "mention_alias": alias,
                    "endpoint": "http://127.0.0.1:1", "credential_slug": alias,
                    "origin_preset": "other",
                    "created_at": "2026-09-22T00:00:00Z", "updated_at": "2026-09-22T00:00:00Z"
                }))?;
                crate::db::external_api_connections::insert(conn, &connection)?;
            }
            let prompt = serde_json::from_value(serde_json::json!({
                "id": "global", "name": "Résumé", "icon": "Q", "description": "Summarize a topic",
                "prompt_template": "Summarize {{topic}}", "project_id": null,
                "variables": [{"name": "topic", "label": "Topic", "placeholder": "Kronn", "required": true}],
                "agent": "Custom", "connection_id": "saved-provider", "tier": "reasoning",
                "agent_settings": {"model": "saved-model", "reasoning_effort": "high", "max_tokens": 3210},
                "skill_ids": [], "profile_ids": [], "directive_ids": [],
                "created_at": "2026-09-22T00:00:00Z", "updated_at": "2026-09-22T00:00:00Z"
            }))?;
            crate::db::quick_prompts::insert_quick_prompt(conn, &prompt)?;
            Ok(())
        })
        .await
        .expect("prompt fixture seeded");
        let mut config = crate::core::config::default_config();
        config.encryption_secret = Some(crate::core::crypto::generate_secret());
        AppState::new_defaults(
            Arc::new(RwLock::new(config)),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    async fn exact_model_stored(state: &AppState, id: &str) -> Option<String> {
        let id = id.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &id))
            .await
            .expect("discussion loaded")
            .and_then(|discussion| discussion.model)
    }

    async fn exact_model_seed(state: &AppState, id: &str, model: &str) {
        let (id, model) = (id.to_string(), model.to_string());
        state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::update_discussion_model(conn, &id, Some(&model))
            })
            .await
            .expect("model seeded");
    }

    async fn exact_model_update(state: &AppState, id: &str, body: serde_json::Value) -> String {
        let request: UpdateDiscussionRequest =
            serde_json::from_value(body).expect("valid update payload");
        let response = update(State(state.clone()), Path(id.to_string()), Json(request)).await;
        response.0.error.unwrap_or_default()
    }

    fn exact_model_create_request(model: Option<&str>) -> CreateDiscussionRequest {
        serde_json::from_value(serde_json::json!({
            "project_id": null,
            "title": "Exact model",
            "agent": "ClaudeCode",
            "language": "en",
            "initial_prompt": "hello",
            "tier": "reasoning",
            "model": model,
        }))
        .expect("valid create payload")
    }

    #[tokio::test]
    async fn exact_model_create_pins_the_requested_model_over_the_tier() {
        let state = state_with_disc("exact-create").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let response = create(
            State(state.clone()),
            Json(exact_model_create_request(Some("  claude-exact-7  "))),
        )
        .await;
        let discussion = response.0.data.expect("discussion created");
        assert_eq!(discussion.model.as_deref(), Some("claude-exact-7"));
        assert_eq!(
            exact_model_stored(&state, &discussion.id).await.as_deref(),
            Some("claude-exact-7"),
            "the trimmed exact model is persisted"
        );
    }

    #[tokio::test]
    async fn exact_model_create_without_a_model_keeps_the_tier_only() {
        let state = state_with_disc("exact-create-none").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let response = create(State(state.clone()), Json(exact_model_create_request(None))).await;
        let discussion = response.0.data.expect("discussion created");
        assert_eq!(discussion.model, None);
        assert_eq!(exact_model_stored(&state, &discussion.id).await, None);
    }

    fn exact_model_qp_launch_request(model: Option<&str>) -> CreateDiscussionRequest {
        let mut body = serde_json::json!({
            "project_id": null,
            "title": "Quick Prompt launch",
            "agent": "Custom",
            "connection_id": "saved-provider",
            "language": "en",
            "initial_prompt": "",
            "tier": "reasoning",
            "originating_qp_id": "global",
            "launch_variables": { "topic": "Kronn" },
        });
        if let Some(model) = model {
            body["model"] = serde_json::json!(model);
        }
        serde_json::from_value(body).expect("valid quick prompt launch payload")
    }

    // KT-2323 — the interface's Quick Prompt launch is refused on the server
    // too, before the discussion or its variable snapshot exists.
    #[tokio::test]
    async fn a_quick_prompt_launch_on_a_turned_off_agent_creates_no_discussion() {
        let state = exact_model_prompt_state().await;
        state.config.write().await.disabled_agents = vec![AgentType::Kiro];
        let request: CreateDiscussionRequest = serde_json::from_value(serde_json::json!({
            "project_id": null, "title": "Quick Prompt launch", "agent": "Kiro",
            "language": "en", "initial_prompt": "", "originating_qp_id": "global",
            "launch_variables": { "topic": "Kronn" },
        }))
        .expect("valid quick prompt launch payload");
        let Json(refused) = create(State(state.clone()), Json(request)).await;
        assert_eq!(refused.error_code.as_deref(), Some("agents_unavailable"));
        assert_eq!(
            refused.error_params.get("agents").map(String::as_str),
            Some("Kiro")
        );
        assert!(
            refused
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Kiro is turned off")),
            "{:?}",
            refused.error
        );
        let counts = state
            .db
            .with_conn(|conn| {
                let discussions: i64 =
                    conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| row.get(0))?;
                let snapshots: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM execution_variable_snapshots",
                    [],
                    |row| row.get(0),
                )?;
                Ok((discussions, snapshots))
            })
            .await
            .unwrap();
        assert_eq!(counts, (1, 0), "only the fixture's own discussion");
    }

    #[tokio::test]
    async fn a_native_discussion_needs_both_switches_and_accepts_unknown_login() {
        let state = exact_model_prompt_state().await;
        state.declare_installed(&[AgentType::CopilotCli]);
        let request = || {
            serde_json::from_value(serde_json::json!({
                "project_id": null, "title": "Local", "agent": "CopilotCli", "language": "en",
                "initial_prompt": ""
            }))
            .unwrap()
        };
        let Json(refused) = create(State(state.clone()), Json(request())).await;
        assert_eq!(
            refused
                .error_params
                .get("native_not_enabled")
                .map(String::as_str),
            Some("CopilotCli")
        );
        assert!(!refused.error_params.contains_key("not_installed"));
        assert!(!refused.error_params.contains_key("turned_off"));
        state.config.write().await.agents.copilot_cli.native_enabled = true;
        let Json(accepted) = create(State(state.clone()), Json(request())).await;
        assert!(accepted.success, "{:?}", accepted.error);
        state
            .config
            .write()
            .await
            .disabled_agents
            .push(AgentType::CopilotCli);
        let Json(paused) = create(State(state), Json(request())).await;
        assert_eq!(
            paused.error_params.get("turned_off").map(String::as_str),
            Some("CopilotCli")
        );
        assert!(!paused.error_params.contains_key("native_not_enabled"));
    }

    #[tokio::test]
    async fn a_gemini_discussion_lists_missing_login_and_native_permission_together() {
        // Not the sign-in of the machine that runs the test.
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join(".gemini")).unwrap();
        std::fs::write(
            home.path().join(".gemini/settings.json"),
            r#"{"security":{"auth":{"selectedType":"oauth-personal"}}}"#,
        )
        .unwrap();
        crate::core::child_env::set_var("KRONN_HOST_HOME", home.path());
        let state = exact_model_prompt_state().await;
        state.declare_installed(&[AgentType::GeminiCli]);
        let targets = [(AgentType::GeminiCli, None)];
        let refused =
            crate::workflows::run_preflight::discussion_launch_refusal::<()>(&state, &targets)
                .await
                .expect("both steps missing");
        for key in ["native_not_enabled", "auth_required"] {
            assert_eq!(
                refused.error_params.get(key).map(String::as_str),
                Some("GeminiCli")
            );
        }
        let message = refused.error.unwrap();
        assert!(
            message.contains("not allowed to start in Kronn"),
            "{message}"
        );
        assert!(message.contains("not signed in"), "{message}");
    }

    // KT-2323 — a plain discussion whose agent, or an agent it addresses first,
    // is turned off is refused before it exists; a human-only room is not.
    #[tokio::test]
    async fn a_discussion_on_a_turned_off_agent_is_refused_before_it_exists() {
        let state = exact_model_prompt_state().await;
        state.config.write().await.disabled_agents = vec![AgentType::Kiro, AgentType::Vibe];
        let request = |no_agent: bool| -> CreateDiscussionRequest {
            serde_json::from_value(serde_json::json!({
                "project_id": null, "title": "Plain", "agent": "Kiro", "language": "en",
                "initial_prompt": "hello", "no_agent": no_agent,
                "initial_targets": [
                    {"kind": "discussion_agent", "agent_type": "Kiro"},
                    {"kind": "agent", "agent_type": "Vibe"},
                ],
            }))
            .expect("valid create payload")
        };
        let Json(refused) = create(State(state.clone()), Json(request(false))).await;
        assert_eq!(refused.error_code.as_deref(), Some("agents_unavailable"));
        assert_eq!(
            refused.error_params.get("agents").map(String::as_str),
            Some("Kiro,Vibe")
        );
        assert_eq!(
            refused.error_params.get("launch").map(String::as_str),
            Some("discussion")
        );
        let message = refused.error.as_deref().unwrap();
        assert!(message.contains("Kiro is turned off"), "{message}");
        assert!(message.contains("Vibe is turned off"), "{message}");
        assert!(
            message.contains("not allowed to start in Kronn"),
            "{message}"
        );
        assert!(
            message.contains("Settings › Agents and models"),
            "{message}"
        );
        for code in ["turned_off", "native_not_enabled"] {
            assert_eq!(
                refused.error_params.get(code).map(String::as_str),
                Some("Kiro,Vibe")
            );
        }
        let count = || async {
            state
                .db
                .with_conn(|conn| {
                    Ok(
                        conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| {
                            row.get::<_, i64>(0)
                        })?,
                    )
                })
                .await
                .unwrap()
        };
        assert_eq!(count().await, 1, "only the fixture's own discussion");

        let Json(room) = create(State(state.clone()), Json(request(true))).await;
        assert!(room.success, "{:?}", room.error);
        assert_eq!(count().await, 2);
    }

    #[tokio::test]
    async fn exact_model_quick_prompt_launch_keeps_an_explicit_model_over_the_prompts() {
        let state = exact_model_prompt_state().await;
        let response = create(
            State(state.clone()),
            Json(exact_model_qp_launch_request(Some("request-model"))),
        )
        .await;
        assert!(response.0.success, "launch refused: {:?}", response.0.error);
        let id = response.0.data.expect("discussion created").id;
        assert_eq!(
            exact_model_stored(&state, &id).await.as_deref(),
            Some("request-model"),
            "the request's model wins over the Quick Prompt's saved model"
        );
    }

    #[tokio::test]
    async fn exact_model_quick_prompt_launch_inherits_the_prompt_model_without_one() {
        let state = exact_model_prompt_state().await;
        let response = create(
            State(state.clone()),
            Json(exact_model_qp_launch_request(None)),
        )
        .await;
        assert!(response.0.success, "launch refused: {:?}", response.0.error);
        let id = response.0.data.expect("discussion created").id;
        assert_eq!(
            exact_model_stored(&state, &id).await.as_deref(),
            Some("saved-model"),
            "without a request model, the Quick Prompt's model is inherited"
        );
    }

    #[tokio::test]
    async fn discussion_title_limit_counts_characters_and_names_the_maximum() {
        let state = state_with_disc("title-limit").await;
        state.declare_installed(&[AgentType::ClaudeCode]);
        let mut request = exact_model_create_request(None);
        let title = format!("{}🔎", "é".repeat(MAX_TITLE_LEN - 1));
        request.title = title.clone();
        let Json(created) = create(State(state.clone()), Json(request)).await;
        assert_eq!(created.data.expect("title fits").title, title);

        let mut request = exact_model_create_request(None);
        request.title = format!("{title}界");
        let Json(refused) = create(State(state), Json(request)).await;
        assert_eq!(refused.error_code.as_deref(), Some("discussion_title"));
        assert_eq!(refused.error_params["max"], MAX_TITLE_LEN.to_string());
        assert!(refused.error.is_some_and(|s| s.contains("501 chars")));
    }

    #[tokio::test]
    async fn exact_model_create_refuses_an_invalid_id_and_creates_nothing() {
        let state = state_with_disc("exact-refuse-create").await;
        let too_long = "m".repeat(crate::models::setup::MAX_MODEL_ID_CHARS + 1);
        for bad in [
            "   ",
            "bad\nmodel",
            too_long.as_str(),
            "--dangerously-skip-permissions",
            " -c ",
        ] {
            let response = create(
                State(state.clone()),
                Json(exact_model_create_request(Some(bad))),
            )
            .await;
            assert!(!response.0.success, "{bad:?} must be refused");
            assert_eq!(
                response.0.error_code.as_deref(),
                Some("quick_model_invalid")
            );
            assert_eq!(
                response.0.error_params["max"],
                crate::models::setup::MAX_MODEL_ID_CHARS.to_string()
            );
            let error = response.0.error.unwrap_or_default();
            assert!(error.contains("model"), "clear error: {error}");
        }
        let count: i64 = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM discussions WHERE title = 'Exact model'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .expect("count");
        assert_eq!(count, 0, "a refused create persists no discussion");
    }

    #[tokio::test]
    async fn exact_model_update_set_keep_and_clear_follow_the_three_states() {
        let state = state_with_disc("exact-update").await;
        let error = exact_model_update(
            &state,
            "exact-update",
            serde_json::json!({ "model": "claude-set-1" }),
        )
        .await;
        assert!(error.is_empty(), "set refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-update").await.as_deref(),
            Some("claude-set-1")
        );

        // Absent field: the stored model is unchanged.
        let error = exact_model_update(
            &state,
            "exact-update",
            serde_json::json!({ "title": "Renamed" }),
        )
        .await;
        assert!(error.is_empty(), "unrelated update refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-update").await.as_deref(),
            Some("claude-set-1"),
            "an update without the field leaves the model"
        );

        // Explicit null: cleared, the tier applies again.
        let error =
            exact_model_update(&state, "exact-update", serde_json::json!({ "model": null })).await;
        assert!(error.is_empty(), "clear refused: {error}");
        assert_eq!(exact_model_stored(&state, "exact-update").await, None);
    }

    #[tokio::test]
    async fn exact_model_update_refuses_an_invalid_id_and_keeps_the_stored_one() {
        let state = state_with_disc("exact-refuse-update").await;
        exact_model_seed(&state, "exact-refuse-update", "claude-kept").await;
        for bad in ["bad\u{7}model", "--dangerously-skip-permissions", " -c "] {
            let error = exact_model_update(
                &state,
                "exact-refuse-update",
                serde_json::json!({ "model": bad }),
            )
            .await;
            assert!(error.contains("model"), "clear error for {bad:?}: {error}");
        }
        assert_eq!(
            exact_model_stored(&state, "exact-refuse-update")
                .await
                .as_deref(),
            Some("claude-kept"),
            "a refused update changes nothing"
        );
    }

    #[tokio::test]
    async fn exact_model_update_clears_it_when_the_agent_changes() {
        let state = state_with_disc("exact-agent").await;
        exact_model_seed(&state, "exact-agent", "claude-old").await;
        let error = exact_model_update(
            &state,
            "exact-agent",
            serde_json::json!({ "agent": "Codex" }),
        )
        .await;
        assert!(error.is_empty(), "agent change refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-agent").await,
            None,
            "an agent change without a model clears the exact model"
        );

        // An explicit `model: null` sent with an agent change leaves no model either.
        exact_model_seed(&state, "exact-agent", "claude-again").await;
        let error = exact_model_update(
            &state,
            "exact-agent",
            serde_json::json!({ "agent": "ClaudeCode", "model": null }),
        )
        .await;
        assert!(error.is_empty(), "agent change with null refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-agent").await,
            None,
            "an explicit null with the agent change leaves no model"
        );
    }

    #[tokio::test]
    async fn exact_model_update_keeps_a_model_sent_with_an_agent_change() {
        let state = state_with_disc("exact-agent-model").await;
        exact_model_seed(&state, "exact-agent-model", "claude-old").await;
        let error = exact_model_update(
            &state,
            "exact-agent-model",
            serde_json::json!({ "agent": "Codex", "model": "codex-new" }),
        )
        .await;
        assert!(error.is_empty(), "agent and model refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-agent-model")
                .await
                .as_deref(),
            Some("codex-new"),
            "the model sent with the change is the one that stays"
        );
    }

    #[tokio::test]
    async fn exact_model_update_clears_it_when_the_connection_changes() {
        let state = state_with_disc("exact-connection").await;
        state
            .db
            .with_conn(|conn| {
                // The row this id names is not needed to test the clear: the
                // seeded id only has to be a sticky connection to change from.
                conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
                crate::db::discussions::update_discussion_connection(
                    conn,
                    "exact-connection",
                    Some("conn-a"),
                )?;
                Ok(())
            })
            .await
            .expect("connection seeded");
        exact_model_seed(&state, "exact-connection", "claude-behind-a").await;
        let error = exact_model_update(
            &state,
            "exact-connection",
            serde_json::json!({ "connection_id": null }),
        )
        .await;
        assert!(error.is_empty(), "connection change refused: {error}");
        assert_eq!(exact_model_stored(&state, "exact-connection").await, None);
    }

    #[tokio::test]
    async fn exact_model_update_clears_it_when_a_tier_is_chosen_without_a_model() {
        let state = state_with_disc("exact-tier").await;
        exact_model_seed(&state, "exact-tier", "claude-pinned").await;
        let error = exact_model_update(
            &state,
            "exact-tier",
            serde_json::json!({ "tier": "economy" }),
        )
        .await;
        assert!(error.is_empty(), "tier refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-tier").await,
            None,
            "choosing a tier means leaving the exact model"
        );

        exact_model_seed(&state, "exact-tier", "claude-again").await;
        let error = exact_model_update(
            &state,
            "exact-tier",
            serde_json::json!({ "tier": "reasoning", "model": "claude-explicit" }),
        )
        .await;
        assert!(error.is_empty(), "tier and model refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-tier").await.as_deref(),
            Some("claude-explicit"),
            "a model sent with the tier wins"
        );
    }

    #[tokio::test]
    async fn exact_model_update_clears_it_when_the_stored_tier_is_chosen_again() {
        let state = state_with_disc("exact-same-tier").await;
        exact_model_seed(&state, "exact-same-tier", "claude-picked").await;
        // Read the tier the row holds now rather than assuming one.
        let held = exact_model_loaded(&state, "exact-same-tier").await.tier;
        let error = exact_model_update(
            &state,
            "exact-same-tier",
            serde_json::json!({ "tier": serde_json::to_value(held).expect("tier serialises") }),
        )
        .await;
        assert!(error.is_empty(), "same tier refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "exact-same-tier").await,
            None,
            "choosing the tier the discussion already has still leaves the exact model"
        );
    }

    #[tokio::test]
    async fn exact_model_update_keeps_a_model_sent_with_a_connection_change_and_a_repeat() {
        // The fixture holds two Custom connections, so switching between them is
        // a real change and not a repeat.
        let state = exact_model_prompt_state().await;
        let error = exact_model_update(
            &state,
            "general",
            serde_json::json!({ "agent": "Custom", "connection_id": "saved-provider" }),
        )
        .await;
        assert!(error.is_empty(), "custom connection refused: {error}");
        exact_model_seed(&state, "general", "custom-old").await;

        // (a) A new connection sent together with a model keeps that model.
        let error = exact_model_update(
            &state,
            "general",
            serde_json::json!({ "connection_id": "saved-provider-2", "model": "custom-new" }),
        )
        .await;
        assert!(error.is_empty(), "connection and model refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "general").await.as_deref(),
            Some("custom-new"),
            "the model sent with a connection change is the one that stays"
        );

        // (b) The same agent and the same connection, without a model, keep it.
        let error = exact_model_update(
            &state,
            "general",
            serde_json::json!({ "agent": "Custom", "connection_id": "saved-provider-2" }),
        )
        .await;
        assert!(error.is_empty(), "repeat refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "general").await.as_deref(),
            Some("custom-new"),
            "re-sending the same agent and connection leaves the model"
        );
    }

    async fn exact_model_loaded(state: &AppState, id: &str) -> crate::models::Discussion {
        let id = id.to_string();
        state
            .db
            .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &id))
            .await
            .expect("loaded")
            .expect("discussion exists")
    }

    #[tokio::test]
    async fn exact_model_run_resolves_the_exact_model_and_not_the_tier() {
        use crate::api::discussions::streaming::turn_exact_model;
        let state = state_with_disc("exact-run").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let response = create(
            State(state.clone()),
            Json(exact_model_create_request(Some("claude-exact-run"))),
        )
        .await;
        let discussion_id = response.0.data.expect("discussion created").id;
        let discussion = exact_model_loaded(&state, &discussion_id).await;
        assert_eq!(discussion.tier, ModelTier::Reasoning);
        // The dispatch's choice (streaming.rs): the discussion's exact model wins over its tier.
        let resolved = turn_exact_model(discussion.model.as_deref(), true, None, None);
        assert_eq!(resolved.as_deref(), Some("claude-exact-run"));
        let tier_only = crate::agents::runner::effective_model_flag(
            None,
            &AgentType::ClaudeCode,
            discussion.tier,
            None,
        );
        let flag = crate::agents::runner::effective_model_flag(
            resolved.as_deref(),
            &AgentType::ClaudeCode,
            discussion.tier,
            None,
        );
        assert_eq!(flag.as_deref(), Some("claude-exact-run"));
        assert_ne!(flag, tier_only, "the tier alone would run another model");
    }

    #[tokio::test]
    async fn exact_model_run_a_per_message_tier_override_ignores_it() {
        use crate::api::discussions::streaming::turn_exact_model;
        let state = state_with_disc("exact-run-override").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let response = create(
            State(state.clone()),
            Json(exact_model_create_request(Some("claude-exact-override"))),
        )
        .await;
        let discussion_id = response.0.data.expect("discussion created").id;
        let discussion = exact_model_loaded(&state, &discussion_id).await;
        let resolved = turn_exact_model(
            discussion.model.as_deref(),
            true,
            Some(ModelTier::Economy),
            None,
        );
        assert_eq!(
            resolved, None,
            "a one-off tier drops the exact model for this turn"
        );
    }

    #[tokio::test]
    async fn exact_model_run_a_fallback_pin_wins_over_the_exact_model() {
        use crate::api::discussions::streaming::turn_exact_model;
        use crate::core::agent_fallback::Pin;
        let state = state_with_disc("exact-run-pin").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let response = create(
            State(state.clone()),
            Json(exact_model_create_request(Some("claude-exact-discussion"))),
        )
        .await;
        let discussion_id = response.0.data.expect("discussion created").id;
        let discussion = exact_model_loaded(&state, &discussion_id).await;
        let pin = Pin {
            from_agent: AgentType::Vibe,
            to_agent: AgentType::ClaudeCode,
            model: Some("claude-fallback-link".into()),
            tier: ModelTier::Default,
            hops: 1,
        };
        assert_eq!(
            turn_exact_model(discussion.model.as_deref(), true, None, Some(&pin)).as_deref(),
            Some("claude-fallback-link"),
            "a continued turn runs on the link's own model"
        );
        assert_eq!(
            turn_exact_model(
                discussion.model.as_deref(),
                true,
                Some(ModelTier::Economy),
                Some(&pin)
            )
            .as_deref(),
            Some("claude-fallback-link"),
            "the fallback pin outranks a tier override too"
        );
    }

    #[tokio::test]
    async fn exact_model_run_a_tier_only_pin_never_hands_the_discussion_model_on() {
        use crate::api::discussions::streaming::turn_exact_model;
        use crate::core::agent_fallback::Pin;
        let state = state_with_disc("exact-run-tier-pin").await;
        state.declare_installed(&[AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama]);
        let response = create(
            State(state.clone()),
            Json(exact_model_create_request(Some("claude-exact-tier-pin"))),
        )
        .await;
        let discussion_id = response.0.data.expect("discussion created").id;
        let discussion = exact_model_loaded(&state, &discussion_id).await;
        // A link that carries no model: the fallback agent must not receive
        // the refused agent's exact model id.
        let pin = Pin {
            from_agent: AgentType::Vibe,
            to_agent: AgentType::ClaudeCode,
            model: None,
            tier: ModelTier::Default,
            hops: 1,
        };
        assert_eq!(
            turn_exact_model(discussion.model.as_deref(), true, None, Some(&pin)),
            None,
            "a tier-only pin leaves the model to the tier"
        );
        assert_eq!(
            turn_exact_model(
                discussion.model.as_deref(),
                true,
                Some(ModelTier::Economy),
                Some(&pin)
            ),
            None,
            "a tier-only pin with a tier override is still model-free"
        );
    }

    /// KT-2012 — an OpenCode discussion holding the exact model
    /// `opencode-go/beam-free`, in reasoning mode, with Claude Code as a second
    /// participant.
    async fn exact_model_opencode_room() -> crate::models::Discussion {
        let state = state_with_disc("exact-turn-owner").await;
        let mut discussion = exact_model_loaded(&state, "exact-turn-owner").await;
        discussion.agent = AgentType::OpenCode;
        discussion.connection_id = None;
        discussion.tier = ModelTier::Reasoning;
        discussion.model = Some("opencode-go/beam-free".into());
        discussion.participants = vec![AgentType::OpenCode, AgentType::ClaudeCode];
        discussion
    }

    fn exact_model_http_connection(id: &str, preset: &str) -> ExternalApiConnection {
        serde_json::from_value(serde_json::json!({
            "id": id, "display_name": id, "mention_alias": id,
            "endpoint": "http://127.0.0.1:1", "credential_slug": id,
            "origin_preset": preset,
            "economy_model": format!("{id}-eco"),
            "default_model": format!("{id}-default"),
            "reasoning_model": format!("{id}-reasoning"),
            "created_at": "2026-11-22T00:00:00Z", "updated_at": "2026-11-22T00:00:00Z"
        }))
        .expect("valid connection")
    }

    #[tokio::test]
    async fn exact_model_turn_a_mentioned_cli_agent_runs_its_own_mode() {
        use crate::api::discussions::streaming::resolve_turn_model;
        let discussion = exact_model_opencode_room().await;
        // `@claude`, no per-message mode: Claude Code's own reasoning model.
        let resolved =
            resolve_turn_model(&discussion, &AgentType::ClaudeCode, None, None, None, None);
        assert_eq!(resolved, None, "the OpenCode model is never handed on");
        let flag = crate::agents::runner::effective_model_flag(
            resolved.as_deref(),
            &AgentType::ClaudeCode,
            discussion.tier,
            None,
        );
        assert_eq!(
            flag,
            crate::agents::runner::effective_model_flag(
                None,
                &AgentType::ClaudeCode,
                ModelTier::Reasoning,
                None
            ),
            "Claude Code starts on its own model for the discussion's mode"
        );
        assert_ne!(flag.as_deref(), Some("opencode-go/beam-free"));

        // `@claude` with a per-message mode: still its own model, for that mode.
        assert_eq!(
            resolve_turn_model(
                &discussion,
                &AgentType::ClaudeCode,
                None,
                None,
                Some(ModelTier::Economy),
                None
            ),
            None
        );
    }

    #[tokio::test]
    async fn exact_model_turn_a_second_participant_runs_its_own_mode() {
        use crate::api::discussions::streaming::{
            resolve_turn_model, turn_exact_model, turn_runs_on_discussion_target,
        };
        let discussion = exact_model_opencode_room().await;
        let participant = discussion.participants[1].clone();
        assert_ne!(participant, discussion.agent);
        assert!(!turn_runs_on_discussion_target(
            &discussion.agent,
            None,
            &participant,
            None
        ));
        for tier_override in [None, Some(ModelTier::Default)] {
            assert_eq!(
                resolve_turn_model(&discussion, &participant, None, None, tier_override, None),
                None,
                "a second participant never receives the room's exact model ({tier_override:?})"
            );
            assert_eq!(
                turn_exact_model(discussion.model.as_deref(), false, tier_override, None),
                None
            );
        }
    }

    #[tokio::test]
    async fn exact_model_turn_a_mentioned_connection_gets_its_own_model_for_the_mode() {
        use crate::api::discussions::streaming::resolve_turn_model;
        // A CLI discussion: `@litellm` runs on its connection, never on OpenCode's model.
        let discussion = exact_model_opencode_room().await;
        let litellm = exact_model_http_connection("lite", "lite_llm");
        assert_eq!(
            resolve_turn_model(
                &discussion,
                &AgentType::LiteLlm,
                Some("lite"),
                Some(&litellm),
                None,
                None
            )
            .as_deref(),
            Some("lite-reasoning"),
            "the discussion's mode on the connection's own map"
        );
        assert_eq!(
            resolve_turn_model(
                &discussion,
                &AgentType::LiteLlm,
                Some("lite"),
                Some(&litellm),
                Some(ModelTier::Economy),
                None
            )
            .as_deref(),
            Some("lite-eco"),
            "the per-message mode on the connection's own map"
        );

        // A room on connection A with an exact model: `@b` is the same agent
        // type on another connection, and gets B's own model.
        let mut room = discussion.clone();
        room.agent = AgentType::Custom;
        room.connection_id = Some("conn-a".into());
        room.model = Some("conn-a-exact".into());
        let other = exact_model_http_connection("conn-b", "other");
        assert_eq!(
            resolve_turn_model(
                &room,
                &AgentType::Custom,
                Some("conn-b"),
                Some(&other),
                None,
                None
            )
            .as_deref(),
            Some("conn-b-reasoning")
        );
        assert_eq!(
            resolve_turn_model(
                &room,
                &AgentType::Custom,
                Some("conn-b"),
                Some(&other),
                Some(ModelTier::Economy),
                None
            )
            .as_deref(),
            Some("conn-b-eco")
        );

        // The room's own connection, inherited or named by the dispatch, keeps it.
        let own = exact_model_http_connection("conn-a", "other");
        for dispatch_connection in [None, Some("conn-a")] {
            assert_eq!(
                resolve_turn_model(
                    &room,
                    &AgentType::Custom,
                    dispatch_connection,
                    Some(&own),
                    None,
                    None
                )
                .as_deref(),
                Some("conn-a-exact"),
                "{dispatch_connection:?}"
            );
        }
        // …and a per-message mode drops it for the connection's own map.
        assert_eq!(
            resolve_turn_model(
                &room,
                &AgentType::Custom,
                None,
                Some(&own),
                Some(ModelTier::Economy),
                None
            )
            .as_deref(),
            Some("conn-a-eco")
        );
    }

    #[tokio::test]
    async fn exact_model_turn_of_the_discussions_own_agent_keeps_it() {
        use crate::api::discussions::streaming::resolve_turn_model;
        use crate::core::agent_fallback::Pin;
        let discussion = exact_model_opencode_room().await;
        assert_eq!(
            resolve_turn_model(&discussion, &AgentType::OpenCode, None, None, None, None)
                .as_deref(),
            Some("opencode-go/beam-free")
        );
        assert_eq!(
            resolve_turn_model(
                &discussion,
                &AgentType::OpenCode,
                None,
                None,
                Some(ModelTier::Economy),
                None
            ),
            None,
            "a per-message mode still drops it"
        );
        // A fallback pin still wins, whoever runs the continued turn.
        let pin = Pin {
            from_agent: AgentType::OpenCode,
            to_agent: AgentType::ClaudeCode,
            model: Some("claude-link".into()),
            tier: ModelTier::Reasoning,
            hops: 1,
        };
        for agent in [AgentType::OpenCode, AgentType::ClaudeCode] {
            assert_eq!(
                resolve_turn_model(&discussion, &agent, None, None, None, Some(&pin)).as_deref(),
                Some("claude-link")
            );
        }
    }

    #[tokio::test]
    async fn exact_model_update_clears_it_when_switching_between_two_connections() {
        let state = exact_model_prompt_state().await;
        let error = exact_model_update(
            &state,
            "general",
            serde_json::json!({ "agent": "Custom", "connection_id": "saved-provider" }),
        )
        .await;
        assert!(error.is_empty(), "custom connection refused: {error}");
        exact_model_seed(&state, "general", "custom-of-a").await;
        let error = exact_model_update(
            &state,
            "general",
            serde_json::json!({ "connection_id": "saved-provider-2" }),
        )
        .await;
        assert!(error.is_empty(), "connection switch refused: {error}");
        assert_eq!(
            exact_model_stored(&state, "general").await,
            None,
            "the previous connection's model does not follow onto the new one"
        );
    }

    #[test]
    fn exact_model_normalize_refuses_a_leading_dash_and_keeps_inner_spaces() {
        use crate::models::setup::normalize_exact_model;
        for bad in ["-c", "--dangerously-skip-permissions", "  -c  "] {
            let error = normalize_exact_model(bad).expect_err("a dash-led id is refused");
            assert!(error.contains("'-'"), "clear error: {error}");
        }
        assert_eq!(
            normalize_exact_model("  model with space  ").as_deref(),
            Ok("model with space"),
            "inner spaces are one argv token, kept"
        );
    }

    #[tokio::test]
    async fn get_discussion_exposes_restart_checkpoint_and_each_active_dispatch() {
        let state = state_with_disc("d-overlap").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO messages (
                         id, discussion_id, role, channel, content, timestamp,
                         sort_order, received_at
                     ) VALUES ('u-overlap', 'd-overlap', 'User', 'main', 'go', ?1, 0, ?1)",
                    [&now],
                )?;
                crate::db::discussions::replace_message_targets(
                    conn,
                    "u-overlap",
                    &[
                        crate::models::MessageTarget::agent(crate::models::AgentType::Ollama)
                            .with_tier(crate::models::ModelTier::Economy),
                    ],
                )?;
                crate::db::agent_dispatch::enqueue(
                    conn,
                    crate::db::agent_dispatch::NewAgentDispatchJob {
                        id: "job-overlap",
                        discussion_id: "d-overlap",
                        trigger_message_id: "u-overlap",
                        trigger_sort_order: 0,
                        dedupe_key: "get-overlap",
                        agent_override: Some(&crate::models::AgentType::Ollama),
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                conn.execute(
                    "UPDATE agent_dispatch_jobs
                        SET attempts = 2, last_error = 'backend_restarted'
                      WHERE id = 'job-overlap'",
                    [],
                )?;
                crate::db::discussions::set_partial_response_for_dispatch(
                    conn,
                    "d-overlap",
                    "Analyse déjà produite avant le redémarrage.",
                    (&crate::models::AgentType::Ollama, Some("qwen:test")),
                    "job-overlap",
                    "u-overlap",
                    None,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = get(State(state), Path("d-overlap".to_string())).await;
        let detail = response.0.data.expect("discussion detail");
        assert_eq!(detail.active_agent_dispatches.len(), 1);
        assert_eq!(
            detail.active_agent_dispatches[0].trigger_message_id,
            "u-overlap"
        );
        assert_eq!(
            detail.active_agent_dispatches[0].agent_type,
            crate::models::AgentType::Ollama
        );
        assert_eq!(detail.active_agent_dispatches[0].attempts, Some(2));
        assert_eq!(
            detail.active_agent_dispatches[0].last_error.as_deref(),
            Some("backend_restarted")
        );
        let partial = detail
            .partial_response
            .expect("checkpointed response must be exposed while the dispatch resumes");
        assert_eq!(
            partial.content,
            "Analyse déjà produite avant le redémarrage."
        );
        assert_eq!(partial.agent_type, Some(crate::models::AgentType::Ollama));
        assert_eq!(partial.model.as_deref(), Some("qwen:test"));
        assert!(!partial.message_id.is_empty());
        let partial_dispatch = partial.dispatch.expect("active dispatch projection");
        assert_eq!(partial_dispatch.id, "job-overlap");
        assert_eq!(partial_dispatch.trigger_message_id, "u-overlap");
        assert_eq!(partial_dispatch.attempts, Some(2));
        assert_eq!(
            partial_dispatch.last_error.as_deref(),
            Some("backend_restarted")
        );
        assert_eq!(
            detail.message_targets.get("u-overlap"),
            Some(&vec![crate::models::MessageTarget::agent(
                crate::models::AgentType::Ollama
            )
            .with_tier(crate::models::ModelTier::Economy)]),
        );
    }

    #[tokio::test]
    async fn native_agent_mode_can_be_disabled_restored_and_reloaded() {
        let state = state_with_disc("d-peer-only").await;

        let initial =
            native_agent_mode(State(state.clone()), Path("d-peer-only".to_string())).await;
        assert!(!initial.0.data.expect("mode").disabled);

        for disabled in [true, false] {
            let request: UpdateDiscussionRequest =
                serde_json::from_value(serde_json::json!({ "no_agent": disabled })).unwrap();
            let updated = update(
                State(state.clone()),
                Path("d-peer-only".to_string()),
                Json(request),
            )
            .await;
            assert!(updated.0.success);

            let persisted =
                native_agent_mode(State(state.clone()), Path("d-peer-only".to_string())).await;
            assert_eq!(persisted.0.data.expect("mode").disabled, disabled);
        }
    }

    #[tokio::test]
    async fn native_agent_mode_rejects_an_unknown_discussion() {
        let state = state_with_disc("d-existing").await;
        let response = native_agent_mode(State(state), Path("d-missing".to_string())).await;
        assert!(!response.0.success);
        assert_eq!(response.0.error.as_deref(), Some("Discussion not found"));
    }

    fn turn_message(
        id: &str,
        role: crate::models::MessageRole,
        agent: Option<crate::models::AgentType>,
        content: &str,
        reply_to: Option<&str>,
    ) -> DiscussionMessage {
        DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: id.into(),
            role,
            channel: crate::models::MessageChannel::Main,
            content: content.into(),
            agent_type: agent,
            timestamp: chrono::Utc::now(),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: None,
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: reply_to.map(str::to_string),
        }
    }

    /// One orchestrated turn: the user message reaches only @opencode, whose
    /// reply hands off to the agents it was asked to orchestrate.
    fn orchestrated_turn(
        conn: &rusqlite::Connection,
        disc: &str,
    ) -> anyhow::Result<(usize, Vec<crate::models::AgentType>)> {
        use crate::models::{AgentType, MessageRole, MessageTarget};
        let user_id = format!("u-{disc}");
        let job_id = format!("job-{disc}");
        let user = turn_message(
            &user_id,
            MessageRole::User,
            None,
            "@opencode vous pouvez lancer @codex et @claude et juger la meilleure blague",
            None,
        );
        crate::db::discussions::insert_user_message_with_dispatches(
            conn,
            disc,
            &user,
            &[MessageTarget::agent(AgentType::OpenCode)],
            &[crate::db::discussions::UserDispatchSpec {
                job_id: &job_id,
                agent_override: Some(&AgentType::OpenCode),
                dedupe_key: None,
                connection_id: None,
            }],
            false,
        )?;
        let user_jobs: i64 = conn.query_row(
            "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE trigger_message_id = ?1",
            [&user_id],
            |row| row.get(0),
        )?;
        let (content, marked) = crate::api::disc_helpers::extract_agent_handoff_markers(
            "@codex, @claude : une blague chacun.\n\
             <!-- kronn:handoff @codex -->\n<!-- kronn:handoff @claude -->",
        );
        assert_eq!(marked, vec![AgentType::Codex, AgentType::ClaudeCode]);
        let reply = turn_message(
            &format!("a-{disc}"),
            MessageRole::Agent,
            Some(AgentType::OpenCode),
            &content,
            Some(&user_id),
        );
        let outcome = crate::db::discussions::insert_native_agent_message_with_handoffs(
            conn,
            disc,
            &reply,
            true,
            Some(&job_id),
            &AgentType::OpenCode,
            &marked,
            true,
            None,
        )?;
        Ok((user_jobs as usize, outcome.dispatched_agents))
    }

    #[tokio::test]
    async fn orchestrate_sends_to_the_first_agent_only_and_its_handoff_reaches_the_others() {
        use crate::models::AgentType;
        let state = state_with_disc("d-orchestrate").await;
        state
            .db
            .with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at, message_count, workspace_mode)
                     VALUES ('d-parallel-only', 'control', ?1, ?1, 0, 'Direct')",
                    [now],
                )?;
                conn.execute(
                    "UPDATE discussions SET agent = 'ClaudeCode'
                     WHERE id IN ('d-orchestrate', 'd-parallel-only')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let request: UpdateDiscussionRequest =
            serde_json::from_value(serde_json::json!({ "attach_agents": ["Codex", "ClaudeCode"] }))
                .unwrap();
        let attached = update(
            State(state.clone()),
            Path("d-orchestrate".to_string()),
            Json(request),
        )
        .await;
        assert!(attached.0.success, "{:?}", attached.0.error);

        let (participants, orchestrated, control) = state
            .db
            .with_conn(|conn| {
                let participants = crate::db::discussions::get_discussion(conn, "d-orchestrate")?
                    .expect("discussion")
                    .participants;
                let orchestrated = orchestrated_turn(conn, "d-orchestrate")?;
                let control = orchestrated_turn(conn, "d-parallel-only")?;
                Ok((participants, orchestrated, control))
            })
            .await
            .unwrap();

        // The principal is attached already, so only the punctual agent is added.
        assert_eq!(participants, vec![AgentType::Codex]);
        assert_eq!(
            orchestrated.0, 1,
            "the user turn dispatches @opencode alone"
        );
        assert_eq!(
            orchestrated.1,
            vec![AgentType::Codex, AgentType::ClaudeCode],
            "the orchestrator's handoff must launch both delegated agents"
        );
        // Without the attachment the unattached agent is refused by the handoff guard.
        assert_eq!(control.1, vec![AgentType::ClaudeCode]);
    }

    #[tokio::test]
    async fn attaching_agents_to_an_unknown_discussion_fails() {
        let state = state_with_disc("d-existing").await;
        let request: UpdateDiscussionRequest =
            serde_json::from_value(serde_json::json!({ "attach_agents": ["Codex"] })).unwrap();
        let response = update(State(state), Path("d-missing".to_string()), Json(request)).await;
        assert!(!response.0.success);
    }
}

fn create_for_uplink(
    state: AppState,
    request: CreateDiscussionRequest,
) -> crate::core::uplink_state::Async<'static, ApiResponse<Discussion>> {
    Box::pin(async move { create_discussion(state, request, false).await.0 })
}
inventory::submit! { crate::core::uplink_state::DiscussionCreate(create_for_uplink) }
