//! KT-2177. Only the host of the sandboxed document calls this route.
use std::time::Duration;

use axum::{
    body::Body,
    extract::{Path, State},
    http::{header::CONTENT_TYPE, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{de::IgnoredAny, Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::core::asset_store;
use crate::db::page_state::{self, Change, Changed, Saved};
use crate::models::{ApiErrorCode, ApiResponse, AssetLimits};
use crate::AppState;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    Load {
        project_id: String,
    },
    Save {
        project_id: String,
        json: String,
        if_version: Option<String>,
    },
    Clear {
        project_id: String,
        if_version: Option<String>,
    },
}

fn validate(text: &str, limits: AssetLimits) -> Result<(), Refusal> {
    if text.len() as u64 > limits.page_state_bytes() {
        return Err(too_large(limits));
    }
    // Kept as text: what a browser writes is accepted, half an emoji or a deep tree included.
    serde_json::from_str::<IgnoredAny>(text).map_err(|_| {
        (
            ApiErrorCode::Validation,
            "The save must be JSON".to_string(),
        )
    })?;
    Ok(())
}

/// Saves held in memory at once. The others wait before their body is read.
static IN_HAND: Semaphore = Semaphore::const_new(2);
/// A browser that stops sending gives its place back.
const READ_WITHIN: Duration = Duration::from_secs(20);

#[derive(Serialize)]
struct Answer {
    json: Option<String>,
    /// Names the save that is there now.
    version: String,
    /// In bytes: every value of a burst is held against it.
    limit: u64,
}

type Refusal = (ApiErrorCode, String);

fn too_large(limits: AssetLimits) -> Refusal {
    let limit = limits.page_state_bytes() / AssetLimits::MB;
    (
        ApiErrorCode::AssetTooLarge,
        format!("The save exceeds {limit} MB, the limit set in Settings › System › Disk"),
    )
}

/// The request, read only as far as the limit allows: its envelope escapes at most every byte.
async fn read(headers: &HeaderMap, body: Body, limits: AssetLimits) -> Result<Request, Refusal> {
    let json = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    let invalid = || (ApiErrorCode::Validation, "Invalid request".to_string());
    if !json {
        return Err(invalid());
    }
    let most = limits.page_state_bytes() as usize * 2 + 4096;
    let bytes = tokio::time::timeout(READ_WITHIN, axum::body::to_bytes(body, most))
        .await
        .map_err(|_| invalid())?
        .map_err(|error| match error.to_string().contains("length limit") {
            true => too_large(limits),
            false => invalid(),
        })?;
    tokio::task::spawn_blocking(move || {
        let request = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if let Request::Save { json, .. } = &request {
            validate(json, limits)?;
        }
        Ok(request)
    })
    .await
    .map_err(|_| invalid())?
}

/// POST /api/pages/{id}/state. The host supplies the id and the project it opened
/// (empty for General). The JSON travels as text so the cap counts its actual bytes.
pub async fn access(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let _place = IN_HAND.acquire().await;
    let limits = crate::api::assets::limits(&state).await;
    let answer = match read(&headers, body, limits).await {
        Ok(request) => run(&state, id, request, limits).await,
        Err((code, message)) => {
            let limit = ("limit".to_string(), limits.page_state_mb.to_string());
            ApiResponse::err_coded(code, message).with_error_params([limit].into())
        }
    };
    // A large save is written out away from the async threads.
    let bytes = tokio::task::spawn_blocking(move || serde_json::to_vec(&answer)).await;
    match bytes {
        Ok(Ok(bytes)) => ([(CONTENT_TYPE, "application/json")], bytes).into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn run(
    state: &AppState,
    id: String,
    request: Request,
    limits: AssetLimits,
) -> ApiResponse<Answer> {
    fn scope(project: &str) -> Option<&str> {
        (!project.is_empty()).then_some(project)
    }
    fn written(changed: Changed) -> Result<Saved, Changed> {
        match changed {
            Changed::Done(version) => Ok(Saved {
                json: None,
                version,
            }),
            refused => Err(refused),
        }
    }
    let done = match request {
        Request::Load { project_id } => {
            let read = move |conn: &_| page_state::load(conn, &id, scope(&project_id));
            let read = state.db.with_read_conn(read).await;
            read.map(|saved| saved.ok_or(Changed::NotHere))
        }
        Request::Save {
            project_id,
            json,
            if_version,
        } => {
            let database = state.db.path().clone();
            let save = move |conn: &_| {
                if let Some(folder) = database.parent() {
                    // Once in the journal, once in the database.
                    asset_store::check_space(folder, json.len() as u64 * 2, limits)?;
                }
                let save = Change::Save(&json);
                page_state::change(conn, &id, scope(&project_id), save, if_version.as_deref())
            };
            state.db.with_conn(save).await.map(written)
        }
        Request::Clear {
            project_id,
            if_version,
        } => {
            let clear = move |conn: &_| {
                let version = if_version.as_deref();
                page_state::change(conn, &id, scope(&project_id), Change::Clear, version)
            };
            state.db.with_conn(clear).await.map(written)
        }
    };
    match done {
        Ok(Ok(Saved { json, version })) => ApiResponse::ok(Answer {
            json,
            version,
            limit: limits.page_state_bytes(),
        }),
        Ok(Err(Changed::Conflict)) => ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            "The save changed since the page read it",
        ),
        Ok(Err(_)) => ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "This Artifact is no longer in this project",
        ),
        Err(error) if error.is::<asset_store::AssetRefusal>() => {
            crate::api::assets::refusal(&error)
        }
        Err(_) => {
            ApiResponse::err_coded(ApiErrorCode::Internal, "Could not access the Artifact save")
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use crate::models::{ApiErrorCode, AssetLimits};

    #[test]
    fn only_a_complete_json_value_within_the_byte_budget() {
        let limits = AssetLimits::default();
        let validate = |text: &str| super::validate(text, limits);
        let edge = format!("\"{}\"", "é".repeat(499_999));
        assert!(validate(&edge).is_ok());
        let over = format!("{edge} ");
        assert_eq!(validate(&over).unwrap_err().0, ApiErrorCode::AssetTooLarge);
        let raised = AssetLimits {
            page_state_mb: 2,
            ..limits
        };
        assert!(super::validate(&over, raised).is_ok());
        assert!(validate(r#""\ud83c""#).is_ok());
        assert!(validate(&format!("{}{}", "[".repeat(500), "]".repeat(500))).is_ok());
        for bad in ["", "false true", "{", "undefined", "NaN"] {
            assert!(validate(bad).is_err());
        }
    }
}
