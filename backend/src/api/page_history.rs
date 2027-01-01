//! KT-2772. How many revisions the Artifacts keep. An agent reads the numbers; only a person
//! sets a limit or removes revisions.
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;

use axum::Extension;

use crate::api::assets::person_only;
use crate::core::asset_store;
use crate::core::bridge_token::{AgentMark, BridgeCaller};
use crate::db::page_history::{self, Limit, Outcome};
use crate::models::{
    ApiErrorCode, ApiResponse, KeepRevisionsRequest, LivePageHistory, LivePagesHistory,
    RemoveRevisionsRequest,
};
use crate::AppState;

type Bridge = Option<Extension<BridgeCaller>>;

const PERSON: &str = "chooses how many revisions an Artifact keeps";

#[derive(Debug, Default, Deserialize)]
pub struct Asked {
    /// Say what keeping this many would remove.
    pub keep: Option<u32>,
    /// Say what following the setting would remove.
    #[serde(default)]
    pub follow: bool,
}

fn failed<T: serde::Serialize>(error: anyhow::Error) -> ApiResponse<T> {
    tracing::error!("The history of Artifacts failed: {error:#}");
    ApiResponse::err_coded(
        ApiErrorCode::Internal,
        "The history of the Artifacts could not be read or changed",
    )
}

fn missing<T: serde::Serialize>() -> ApiResponse<T> {
    ApiResponse::err_coded(ApiErrorCode::NotFound, "Artifact not found")
}

fn changed<T: serde::Serialize>() -> ApiResponse<T> {
    ApiResponse::err_coded(
        ApiErrorCode::RevisionsChanged,
        "The revisions that would go are no longer those shown: nothing was removed. Look again",
    )
}

async fn default_kept(state: &AppState) -> u32 {
    state.config.read().await.server.page_revisions_kept
}

/// GET /api/pages/{id}/history
pub async fn of_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(asked): Query<Asked>,
) -> Json<ApiResponse<LivePageHistory>> {
    let default = default_kept(&state).await;
    let limit = match asked.keep {
        _ if asked.follow => Limit::Follow,
        Some(kept) => Limit::Keep(kept),
        None => Limit::InForce,
    };
    let read = move |conn: &_| page_history::of(conn, &id, default, limit);
    Json(match state.db.with_read_conn(read).await {
        Ok(Some(history)) => ApiResponse::ok(history),
        Ok(None) => missing(),
        Err(error) => failed(error),
    })
}

/// PUT /api/pages/{id}/history — the limit of one Artifact, applied at once.
pub async fn keep_on_page(
    State(state): State<AppState>,
    bridge: Bridge,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(request): Json<KeepRevisionsRequest>,
) -> Json<ApiResponse<LivePageHistory>> {
    if bridge.is_some() || marker.is_some() {
        return Json(person_only(PERSON));
    }
    let default = default_kept(&state).await;
    let change = move |conn: &_| {
        let root = asset_store::root()?;
        let done = page_history::set_limit(conn, &root, &id, request.kept, default, &request.seen)?;
        answer(conn, &id, default, done)
    };
    Json(state.db.with_conn(change).await.unwrap_or_else(failed))
}

fn answer(
    conn: &rusqlite::Connection,
    id: &str,
    default: u32,
    done: Outcome,
) -> anyhow::Result<ApiResponse<LivePageHistory>> {
    Ok(match done {
        Outcome::Changed => changed(),
        Outcome::Missing => missing(),
        Outcome::Done => page_history::of(conn, id, default, Limit::InForce)?
            .map_or_else(missing, ApiResponse::ok),
    })
}

/// POST /api/pages/{id}/history/remove — once, what the person was shown: anything else is
/// refused.
pub async fn remove(
    State(state): State<AppState>,
    bridge: Bridge,
    marker: AgentMark,
    Path(id): Path<String>,
    Json(request): Json<RemoveRevisionsRequest>,
) -> Json<ApiResponse<LivePageHistory>> {
    if bridge.is_some() || marker.is_some() {
        return Json(person_only(PERSON));
    }
    let default = default_kept(&state).await;
    let change = move |conn: &_| {
        let root = asset_store::root()?;
        let done = page_history::remove_before(conn, &root, &id, request.before, &request.seen)?;
        answer(conn, &id, default, done)
    };
    Json(state.db.with_conn(change).await.unwrap_or_else(failed))
}

/// Every Artifact together. What goes is only counted for those without a limit of their own.
async fn total(state: &AppState, keep: Option<u32>) -> anyhow::Result<LivePagesHistory> {
    let kept = default_kept(state).await;
    let read = move |conn: &_| {
        let going = page_history::inherited(conn, keep.unwrap_or(kept))?;
        let (revisions, bytes) = page_history::whole(conn)?;
        Ok(LivePagesHistory {
            pages: page_history::own_limits(conn)?.len() as u32,
            revisions,
            bytes,
            kept,
            removable_pages: going.len() as u32,
            removable: page_history::weigh(conn, &going)?,
        })
    };
    state.db.with_dedicated_read_conn(read).await
}

/// GET /api/page-history
pub async fn of_all(
    State(state): State<AppState>,
    Query(asked): Query<Asked>,
) -> Json<ApiResponse<LivePagesHistory>> {
    Json(match total(&state, asked.keep).await {
        Ok(all) => ApiResponse::ok(all),
        Err(error) => failed(error),
    })
}

/// PUT /api/page-history — the limit of every Artifact without one of its own, applied at once.
pub async fn keep_on_all(
    State(state): State<AppState>,
    bridge: Bridge,
    marker: AgentMark,
    Json(request): Json<KeepRevisionsRequest>,
) -> Json<ApiResponse<LivePagesHistory>> {
    if bridge.is_some() || marker.is_some() {
        return Json(person_only(PERSON));
    }
    let kept = request.kept.unwrap_or(0);
    let plan = move |conn: &_| page_history::inherited(conn, kept);
    let going = match state.db.with_dedicated_read_conn(plan).await {
        Ok(going) => going,
        Err(error) => return Json(failed(error)),
    };
    if page_history::seen(&going) != request.seen {
        return Json(changed());
    }
    {
        let mut config = state.config.write().await;
        let mut next = config.clone();
        next.server.page_revisions_kept = kept;
        if let Err(error) = crate::core::config::save(&next).await {
            return Json(failed(error));
        }
        *config = next;
    }
    // Only what was agreed to, one Artifact at a time so that the others go on working.
    for page in going {
        // Another choice was made meanwhile: this one is over.
        if default_kept(&state).await != kept {
            break;
        }
        let clean =
            move |conn: &_| page_history::remove_inherited(conn, &asset_store::root()?, &page);
        if let Err(error) = state.db.with_conn(clean).await {
            return Json(failed(error));
        }
    }
    Json(match total(&state, None).await {
        Ok(all) => ApiResponse::ok(all),
        Err(error) => failed(error),
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "page_history_tests.rs"]
mod tests;
