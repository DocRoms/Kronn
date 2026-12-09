//! KT-1433 — how far a project's integration validations reach beyond the lane
//! sandbox.
//!
//! A Docker socket is the host's root and `full` drops the sandbox entirely, so
//! only a human widens it: the change is a destructive request
//! (`is_destructive`), and no bridge token has the route. The same holds for
//! KT-2295's `trust_docker`, which lets a trust level open Docker to them.

use axum::{
    extract::{Path, State},
    Json,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::models::{ApiErrorCode, ApiResponse, ValidationsAccess};
use crate::AppState;

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct ProjectValidationsAccess {
    pub access: ValidationsAccess,
    /// KT-2295: a trust level may open Docker to these validations. Off by
    /// default: the daemon runs outside the sandbox and can mount Kronn's data.
    pub trust_docker: bool,
    /// The Docker socket a validation would reach on this host.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub docker_socket: Option<String>,
    /// Why no Docker socket is usable on this host.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub docker_error: Option<String>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct SetProjectValidationsAccess {
    /// Left as it is when absent.
    #[serde(default)]
    #[ts(optional)]
    pub access: Option<ValidationsAccess>,
    /// Left as it is when absent.
    #[serde(default)]
    #[ts(optional)]
    pub trust_docker: Option<bool>,
}

async fn view(access: ValidationsAccess, trust_docker: bool) -> ProjectValidationsAccess {
    let socket = tokio::task::spawn_blocking(crate::core::task_worker_sandbox::host_docker_socket)
        .await
        .unwrap_or_else(|error| Err(error.to_string()));
    let (docker_socket, docker_error) = match socket {
        Ok(path) => (Some(path.to_string_lossy().into_owned()), None),
        Err(error) => (None, Some(error)),
    };
    ProjectValidationsAccess {
        access,
        trust_docker,
        docker_socket,
        docker_error,
    }
}

/// GET /api/projects/{id}/validations-access
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<ProjectValidationsAccess>> {
    let found = state
        .db
        .with_read_conn(move |conn| {
            let exists = crate::db::projects::get_project(conn, &id)?.is_some();
            let access = crate::db::projects::validations_access(conn, &id)?;
            let trust_docker = crate::db::projects::validations_trust_docker(conn, &id)?;
            Ok(exists.then_some((access, trust_docker)))
        })
        .await;
    match found {
        Ok(Some((access, trust_docker))) => Json(ApiResponse::ok(view(access, trust_docker).await)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Project not found",
        )),
        Err(error) => Json(ApiResponse::err(error.to_string())),
    }
}

/// PUT /api/projects/{id}/validations-access
pub async fn set(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<SetProjectValidationsAccess>,
) -> Json<ApiResponse<ProjectValidationsAccess>> {
    let changed = state
        .db
        .with_conn(move |conn| {
            if crate::db::projects::get_project(conn, &id)?.is_none() {
                return Ok(None);
            }
            if let Some(access) = request.access {
                crate::db::projects::set_validations_access(conn, &id, access)?;
            }
            if let Some(on) = request.trust_docker {
                crate::db::projects::set_validations_trust_docker(conn, &id, on)?;
            }
            Ok(Some((
                crate::db::projects::validations_access(conn, &id)?,
                crate::db::projects::validations_trust_docker(conn, &id)?,
            )))
        })
        .await;
    match changed {
        Ok(Some((access, trust_docker))) => Json(ApiResponse::ok(view(access, trust_docker).await)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Project not found",
        )),
        Err(error) => Json(ApiResponse::err(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn state_with_project() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO projects(id, name, path, created_at, updated_at) \
                 VALUES ('p', 'p', 'p', datetime('now'), datetime('now'))",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    async fn put(state: &AppState, body: serde_json::Value) -> ProjectValidationsAccess {
        let request = serde_json::from_value(body).unwrap();
        let Json(response) = set(State(state.clone()), Path("p".into()), Json(request)).await;
        response.data.expect("stored")
    }

    /// KT-2295 — off until a human turns it on, and each field of a PUT leaves
    /// the other as it is.
    #[tokio::test]
    async fn docker_for_a_trust_level_is_off_by_default_and_set_on_its_own() {
        let state = state_with_project().await;
        let Json(read) = get(State(state.clone()), Path("p".into())).await;
        let read = read.data.expect("the project");
        assert_eq!(read.access, ValidationsAccess::Sandbox);
        assert!(!read.trust_docker, "off by default");

        let on = put(&state, serde_json::json!({ "trust_docker": true })).await;
        assert!(on.trust_docker);
        assert_eq!(on.access, ValidationsAccess::Sandbox, "access untouched");

        let full = put(&state, serde_json::json!({ "access": "full" })).await;
        assert_eq!(full.access, ValidationsAccess::Full);
        assert!(full.trust_docker, "the setting untouched");

        let off = put(&state, serde_json::json!({ "trust_docker": false })).await;
        assert!(!off.trust_docker);
        let Json(read) = get(State(state.clone()), Path("p".into())).await;
        assert!(!read.data.unwrap().trust_docker, "stored");

        let Json(missing) = set(
            State(state),
            Path("nope".into()),
            Json(serde_json::from_value(serde_json::json!({ "trust_docker": true })).unwrap()),
        )
        .await;
        assert!(missing.data.is_none(), "an unknown project is refused");
    }
}
