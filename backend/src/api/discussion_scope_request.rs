//! KT-1270 — what an agent of a room may do about its reach: read it, and ask for
//! more. Changing it is `discussion_scope`'s, which can stop a running turn.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};

use crate::db::discussion_scope::{self, Filed, ScopeError};
use crate::models::discussion_scope::{
    DiscussionScope, DiscussionScopeRequest, FileScopeRequest, ScopeAccess,
};
use crate::models::{ApiErrorCode, ApiResponse};
use crate::AppState;

pub type Reply<T> = (StatusCode, Json<ApiResponse<T>>);

pub fn failure<T: serde::Serialize>(error: anyhow::Error) -> Reply<T> {
    let (status, code) = match error.downcast_ref::<ScopeError>() {
        Some(ScopeError::Invalid(_)) => (StatusCode::BAD_REQUEST, ApiErrorCode::Validation),
        Some(ScopeError::NotFound(_)) => (StatusCode::NOT_FOUND, ApiErrorCode::NotFound),
        Some(ScopeError::Conflict(_)) => (StatusCode::CONFLICT, ApiErrorCode::Conflict),
        None => (StatusCode::INTERNAL_SERVER_ERROR, ApiErrorCode::Internal),
    };
    (
        status,
        Json(ApiResponse::err_coded(code, error.to_string())),
    )
}

/// KT-2451 — what the room's HTTP turns read to attach Kronn's file tools.
pub async fn file_tool_settings(state: &AppState) -> discussion_scope::FileToolSettings {
    discussion_scope::FileToolSettings::of(&state.config.read().await.agents)
}

/// GET /api/discussions/{id}/scope
pub async fn get_scope(
    State(state): State<AppState>,
    Path(discussion_id): Path<String>,
    caller: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
) -> Reply<DiscussionScope> {
    let allow_full = caller.is_none_or(|caller| caller.full_access);
    let settings = file_tool_settings(&state).await;
    match state
        .db
        .with_read_conn(move |conn| {
            let withheld =
                discussion_scope::agents_without_file_tools(conn, &discussion_id, &settings);
            discussion_scope::scope_for_caller(conn, &discussion_id, allow_full, &withheld)
        })
        .await
    {
        Ok(Some(scope)) => (StatusCode::OK, Json(ApiResponse::ok(scope))),
        Ok(None) => failure(ScopeError::NotFound("discussion not found".into()).into()),
        Err(error) => failure(error),
    }
}

/// What an agent gets back from a request: never a grant, only where it
/// stands, and nothing about whether the named project exists.
#[derive(Debug, serde::Serialize)]
pub struct FiledScopeRequest {
    /// `pending`, `already_pending` or `already_granted`.
    pub status: &'static str,
    pub request_ref: Option<String>,
    pub access: Option<ScopeAccess>,
    pub next: &'static str,
}

fn filed(
    status: &'static str,
    request: Option<DiscussionScopeRequest>,
    next: &'static str,
) -> FiledScopeRequest {
    FiledScopeRequest {
        status,
        request_ref: request.as_ref().map(|request| request.id.clone()),
        access: request.map(|request| request.granted_access.unwrap_or(request.access)),
        next,
    }
}

/// POST /api/discussions/{id}/scope/requests — the one bridge route: an agent
/// of the room files a request; nothing is granted until a human decides.
pub async fn file_request(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Path(discussion_id): Path<String>,
    Json(request): Json<FileScopeRequest>,
) -> Reply<FiledScopeRequest> {
    let requested_by = bridge
        .as_ref()
        .and_then(|axum::Extension(caller)| caller.agent.as_ref())
        .map(|agent| format!("@{:?}", agent.agent_type))
        .unwrap_or_else(|| "@agent".into());
    let asker = bridge
        .as_ref()
        .map(|axum::Extension(caller)| caller.trust_origin());
    let settings = file_tool_settings(&state).await;
    match state
        .db
        .with_conn(move |conn| {
            let withheld =
                discussion_scope::agents_without_file_tools(conn, &discussion_id, &settings);
            // An unknown name is filed like a known one: the reply never says
            // whether a project the token cannot read exists.
            let project_id = discussion_scope::resolve_project(conn, &request.project)?;
            let (outcome, level) = discussion_scope::file_request_as(
                conn,
                asker.as_ref(),
                &discussion_id,
                project_id.as_deref(),
                &request.project,
                request.access,
                &request.reason,
                &requested_by,
                &withheld,
            )?;
            // KT-1492: the room's trust level granted it; what the asker does next.
            let next = match (&outcome, level) {
                (Filed::New(request) | Filed::AlreadyPending(request), Some(_)) => {
                    Some(discussion_scope::trust_grant_next(
                        conn,
                        &discussion_id,
                        request.granted_access.unwrap_or(request.access),
                        &requested_by,
                        &withheld,
                    ))
                }
                _ => None,
            };
            Ok((outcome, next))
        })
        .await
    {
        Ok((Filed::New(request) | Filed::AlreadyPending(request), Some(next))) => {
            let reply = filed("granted_by_trust", Some(request), next);
            (StatusCode::OK, Json(ApiResponse::ok(reply)))
        }
        Ok((outcome, _)) => {
            let reply = match outcome {
                Filed::New(request) => filed(
                    "pending",
                    Some(request),
                    "Kronn already shows an approval card in the room. Do not send a kronn-question or retry. Continue only with actions you already have permission for.",
                ),
                Filed::AlreadyPending(request) => filed(
                    "already_pending",
                    Some(request),
                    "This request already waits for a human. Do not file it again or send a kronn-question.",
                ),
                Filed::AlreadyGranted(access) => FiledScopeRequest {
                    status: "already_granted",
                    request_ref: None,
                    access: Some(access),
                    next: "The room already reaches this project. The current agent still uses its own file permissions.",
                },
            };
            (StatusCode::OK, Json(ApiResponse::ok(reply)))
        }
        Err(error) => failure(error),
    }
}
