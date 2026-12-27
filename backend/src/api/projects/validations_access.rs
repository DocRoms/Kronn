//! KT-1433 — how far a project's integration validations reach beyond the lane
//! sandbox.
//!
//! A Docker socket is the host's root and `full` drops the sandbox entirely, so
//! only a human widens it: the change is a destructive request
//! (`is_destructive`), and no bridge token has the route. The same holds for
//! KT-2295's `trust_docker`, which lets a trust level open Docker to them.
//!
//! KT-2332: with an authenticator enrolled a widening asks for its code; a
//! strict lowering, or a save that moves nothing, does not, judged against the
//! stored values in the very transaction that writes it.

use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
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
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::ProjectReadFailed,
            error.to_string(),
        )),
    }
}

/// How a save moves a project's validations, against what is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReachChange {
    /// A field narrows and none widens.
    Lowering,
    /// A field widens, whatever the other does.
    Widening,
    /// Nothing moves.
    Unchanged,
}

fn rank(access: ValidationsAccess) -> u8 {
    match access {
        ValidationsAccess::Sandbox => 0,
        ValidationsAccess::Docker => 1,
        ValidationsAccess::Full => 2,
    }
}

/// KT-2332 — sandbox < docker < full, and `trust_docker` off < on. A request
/// that lowers one field and widens the other is a widening.
pub(crate) fn reach_change(
    stored: (ValidationsAccess, bool),
    access: Option<ValidationsAccess>,
    trust_docker: Option<bool>,
) -> ReachChange {
    let (mut widens, mut lowers) = (false, false);
    if let Some(access) = access {
        widens |= rank(access) > rank(stored.0);
        lowers |= rank(access) < rank(stored.0);
    }
    if let Some(on) = trust_docker {
        widens |= on && !stored.1;
        lowers |= !on && stored.1;
    }
    match (widens, lowers) {
        (true, _) => ReachChange::Widening,
        (false, true) => ReachChange::Lowering,
        (false, false) => ReachChange::Unchanged,
    }
}

/// The stored access and `trust_docker`; `None` for an unknown project.
fn stored(
    conn: &rusqlite::Connection,
    id: &str,
) -> anyhow::Result<Option<(ValidationsAccess, bool)>> {
    if crate::db::projects::get_project(conn, id)?.is_none() {
        return Ok(None);
    }
    Ok(Some((
        crate::db::projects::validations_access(conn, id)?,
        crate::db::projects::validations_trust_docker(conn, id)?,
    )))
}

fn write(
    conn: &rusqlite::Connection,
    id: &str,
    access: Option<ValidationsAccess>,
    trust_docker: Option<bool>,
) -> anyhow::Result<()> {
    if let Some(access) = access {
        crate::db::projects::set_validations_access(conn, id, access)?;
    }
    if let Some(on) = trust_docker {
        crate::db::projects::set_validations_trust_docker(conn, id, on)?;
    }
    Ok(())
}

enum Lowered {
    Missing,
    Saved((ValidationsAccess, bool)),
    Asks,
}

/// Writes the request and reads the result back in one `IMMEDIATE`
/// transaction: a reader never sees one field moved without the other.
fn write_all(
    conn: &rusqlite::Connection,
    id: &str,
    access: Option<ValidationsAccess>,
    trust_docker: Option<bool>,
) -> anyhow::Result<Option<(ValidationsAccess, bool)>> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if stored(&tx, id)?.is_none() {
        return Ok(None);
    }
    write(&tx, id, access, trust_docker)?;
    let after = stored(&tx, id)?;
    tx.commit()?;
    Ok(after)
}

async fn answer(saved: anyhow::Result<Option<(ValidationsAccess, bool)>>) -> Response {
    match saved {
        Ok(Some((access, trust_docker))) => {
            Json(ApiResponse::ok(view(access, trust_docker).await)).into_response()
        }
        Ok(None) => Json(ApiResponse::<()>::err_coded(
            ApiErrorCode::NotFound,
            "Project not found",
        ))
        .into_response(),
        Err(error) => Json(ApiResponse::<()>::err_coded(
            ApiErrorCode::ValidationAccessSave,
            error.to_string(),
        ))
        .into_response(),
    }
}

/// PUT /api/projects/{id}/validations-access
pub async fn set(
    State(state): State<AppState>,
    Path(id): Path<String>,
    strong: crate::api::strong_confirm::Strong,
    Json(request): Json<SetProjectValidationsAccess>,
) -> Response {
    let (access, trust_docker) = (request.access, request.trust_docker);
    // The comparison and the write share one immediate transaction on the write
    // connection: no other save can widen in between and be "lowered" from.
    let lowered = {
        let id = id.clone();
        state
            .db
            .with_conn(move |conn| {
                let tx = rusqlite::Transaction::new_unchecked(
                    conn,
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                let Some(before) = stored(&tx, &id)? else {
                    return Ok(Lowered::Missing);
                };
                match reach_change(before, access, trust_docker) {
                    ReachChange::Widening => Ok(Lowered::Asks),
                    // Nothing to write: the stored view, without a code.
                    ReachChange::Unchanged => Ok(Lowered::Saved(before)),
                    ReachChange::Lowering => {
                        write(&tx, &id, access, trust_docker)?;
                        let after = stored(&tx, &id)?.unwrap_or(before);
                        tx.commit()?;
                        Ok(Lowered::Saved(after))
                    }
                }
            })
            .await
    };
    match lowered {
        Ok(Lowered::Missing) => return answer(Ok(None)).await,
        Ok(Lowered::Saved(after)) => return answer(Ok(Some(after))).await,
        Ok(Lowered::Asks) => {}
        Err(error) => return answer(Err(error)).await,
    }
    // A widening, mixed requests included: the code when one is enrolled.
    if let Err(refused) = strong.require(&state).await {
        return refused;
    }
    let saved = state
        .db
        .with_conn(move |conn| write_all(conn, &id, access, trust_docker))
        .await;
    answer(saved).await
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

    /// A proof the gate already spent: `Strong::require` asks nothing, and no
    /// enrolment record is read.
    async fn proven() -> crate::api::strong_confirm::Strong {
        use axum::extract::FromRequestParts;
        let (mut parts, ()) = axum::http::Request::builder()
            .method("PUT")
            .uri("/api/projects/p/validations-access")
            .body(())
            .unwrap()
            .into_parts();
        parts
            .extensions
            .insert(crate::api::strong_confirm::StrongProven);
        crate::api::strong_confirm::Strong::from_request_parts(&mut parts, &())
            .await
            .unwrap()
    }

    async fn send(state: &AppState, id: &str, body: serde_json::Value) -> serde_json::Value {
        let request = serde_json::from_value(body).unwrap();
        let response = set(
            State(state.clone()),
            Path(id.into()),
            proven().await,
            Json(request),
        )
        .await;
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn put(state: &AppState, body: serde_json::Value) -> ProjectValidationsAccess {
        let answer = send(state, "p", body).await;
        let data = &answer["data"];
        ProjectValidationsAccess {
            access: serde_json::from_value(data["access"].clone()).expect("stored"),
            trust_docker: data["trust_docker"].as_bool().expect("stored"),
            docker_socket: None,
            docker_error: None,
        }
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

        let missing = send(&state, "nope", serde_json::json!({ "trust_docker": true })).await;
        assert!(missing["data"].is_null(), "an unknown project is refused");
        assert_eq!(missing["error_code"], "not_found");
    }

    /// KT-2332 review — a proven save writes both fields or neither: when the
    /// second UPDATE fails, the first is rolled back with it.
    #[tokio::test]
    async fn a_proven_save_that_fails_halfway_leaves_the_stored_pair_as_it_was() {
        let state = state_with_project().await;
        state
            .db
            .with_conn(|conn| {
                conn.execute_batch(
                    "CREATE TRIGGER refuse_trust_docker BEFORE UPDATE OF validations_trust_docker \
                     ON projects BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let refused = send(
            &state,
            "p",
            serde_json::json!({ "access": "full", "trust_docker": true }),
        )
        .await;
        assert!(refused["data"].is_null(), "the save failed: {refused}");
        let Json(read) = get(State(state.clone()), Path("p".into())).await;
        let read = read.data.expect("the project");
        assert_eq!(
            read.access,
            ValidationsAccess::Sandbox,
            "access rolled back"
        );
        assert!(!read.trust_docker);
    }

    /// KT-2332 — the order the judge uses: sandbox < docker < full, and
    /// `trust_docker` off < on; a request that lowers one and widens the other
    /// is a widening, and one that moves nothing is not a lowering.
    #[test]
    fn a_save_is_a_lowering_only_when_nothing_widens() {
        use ValidationsAccess::*;
        let judge = reach_change;
        assert_eq!(
            judge((Docker, false), Some(Sandbox), None),
            ReachChange::Lowering
        );
        assert_eq!(
            judge((Full, false), Some(Docker), None),
            ReachChange::Lowering
        );
        assert_eq!(
            judge((Sandbox, true), None, Some(false)),
            ReachChange::Lowering
        );
        assert_eq!(
            judge((Full, true), Some(Sandbox), Some(false)),
            ReachChange::Lowering
        );
        assert_eq!(
            judge((Sandbox, false), Some(Docker), None),
            ReachChange::Widening
        );
        assert_eq!(
            judge((Docker, false), Some(Full), None),
            ReachChange::Widening
        );
        assert_eq!(
            judge((Sandbox, false), None, Some(true)),
            ReachChange::Widening
        );
        // Mixed: one field narrows while the other opens.
        assert_eq!(
            judge((Full, false), Some(Sandbox), Some(true)),
            ReachChange::Widening
        );
        assert_eq!(
            judge((Sandbox, true), Some(Full), Some(false)),
            ReachChange::Widening
        );
        assert_eq!(
            judge((Docker, true), Some(Docker), Some(true)),
            ReachChange::Unchanged
        );
        assert_eq!(judge((Docker, false), None, None), ReachChange::Unchanged);
    }
}
