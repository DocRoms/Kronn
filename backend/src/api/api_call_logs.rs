//! HTTP surface for the unified API-call logs (0.8.6 #24).
//!
//! `GET /api/api-call-logs?source=…&project_id=…&plugin_slug=…&status=…&limit=N`
//! returns the most recent rows (newest first), capped at `limit` (default 100,
//! max 1000). `GET /api/api-call-logs/:id` returns a single row for the
//! detail drawer. `POST /api/api-call-logs/purge` deletes rows older than
//! `days` (default 30).

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;

use crate::db::api_call_logs::{self, ApiCallLog, ApiCallSource, ApiCallStatus, ListFilter};
use crate::models::{ApiErrorCode, ApiResponse};
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub source: Option<String>,
    pub project_id: Option<String>,
    pub plugin_slug: Option<String>,
    pub status: Option<String>,
    pub limit: Option<u32>,
}

fn parse_source(s: &str) -> Option<ApiCallSource> {
    match s {
        "workflow" => Some(ApiCallSource::Workflow),
        "agent_broker" => Some(ApiCallSource::AgentBroker),
        "manual_test" => Some(ApiCallSource::ManualTest),
        _ => None,
    }
}

fn parse_status(s: &str) -> Option<ApiCallStatus> {
    match s {
        "OK" => Some(ApiCallStatus::Ok),
        "ERROR" => Some(ApiCallStatus::Error),
        "RateLimited" => Some(ApiCallStatus::RateLimited),
        "TimedOut" => Some(ApiCallStatus::TimedOut),
        _ => None,
    }
}

/// GET /api/api-call-logs/drift
///
/// Endpoints whose calls keep failing the same way. A plugin spec is written
/// once and never re-checked against the API, so when it is wrong — or the API
/// moves — nothing says so and every agent using it pays. The call log already
/// held that answer; this reads it.
pub(crate) async fn api_call_drift(
    State(state): State<AppState>,
    Query(q): Query<DriftQuery>,
) -> Json<ApiResponse<Vec<api_call_logs::EndpointDrift>>> {
    // Three failures over a month is enough to rule out a one-off outage while
    // still catching an endpoint only used occasionally.
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let min_failures = q.min_failures.unwrap_or(3).max(1);
    match state
        .db
        .with_conn(move |conn| {
            api_call_logs::endpoint_drift(conn, days, min_failures)
                .map_err(|e| anyhow::anyhow!("endpoint_drift: {e}"))
        })
        .await
    {
        Ok(rows) => Json(ApiResponse::ok(rows)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::ApiLogRead,
            format!("{error}"),
        )),
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct DriftQuery {
    pub days: Option<u32>,
    pub min_failures: Option<u32>,
}

/// A panicked mask serves an error, never the rows as stored.
fn masking_failed<T: serde::Serialize>(error: tokio::task::JoinError) -> Json<ApiResponse<T>> {
    tracing::error!("masking API call log rows failed: {error}");
    Json(ApiResponse::err_coded(
        ApiErrorCode::ApiLogMask,
        "Failed to mask the API call log",
    ))
}

pub(crate) async fn list_api_call_logs(
    State(state): State<AppState>,
    Query(q): Query<ListQuery>,
) -> Json<ApiResponse<Vec<ApiCallLog>>> {
    let source = q.source.as_deref().and_then(parse_source);
    let status = q.status.as_deref().and_then(parse_status);
    let project_id = q.project_id.clone();
    let plugin_slug = q.plugin_slug.clone();
    let limit = q.limit;
    match state
        .db
        .with_conn(move |conn| {
            api_call_logs::list(
                conn,
                ListFilter {
                    source,
                    project_id: project_id.as_deref(),
                    plugin_slug: plugin_slug.as_deref(),
                    status,
                    limit,
                },
            )
            .map_err(|e| anyhow::anyhow!("list api_call_logs: {e}"))
        })
        .await
    {
        Ok(rows) => {
            // Masked once the closure has returned: the database stays free (KT-2285).
            match tokio::task::spawn_blocking(move || rows.mask()).await {
                Ok(rows) => Json(ApiResponse::ok(rows)),
                Err(error) => masking_failed(error),
            }
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::ApiLogRead,
            format!("{e}"),
        )),
    }
}

pub(crate) async fn get_api_call_log(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Option<ApiCallLog>>> {
    match state
        .db
        .with_conn(move |conn| {
            api_call_logs::get(conn, &id).map_err(|e| anyhow::anyhow!("get api_call_log: {e}"))
        })
        .await
    {
        Ok(row) => match tokio::task::spawn_blocking(move || row.mask()).await {
            Ok(row) => Json(ApiResponse::ok(row)),
            Err(error) => masking_failed(error),
        },
        Err(e) => Json(ApiResponse::err(format!("{e}"))),
    }
}

#[derive(Debug, Deserialize)]
pub struct PurgeRequest {
    pub days: Option<u32>,
}

pub(crate) async fn purge_api_call_logs(
    State(state): State<AppState>,
    Json(req): Json<PurgeRequest>,
) -> Json<ApiResponse<usize>> {
    let days = req.days.unwrap_or(30).clamp(1, 365);
    match state
        .db
        .with_conn(move |conn| {
            api_call_logs::purge_older_than(conn, days)
                .map_err(|e| anyhow::anyhow!("purge api_call_logs: {e}"))
        })
        .await
    {
        Ok(n) => Json(ApiResponse::ok(n)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::ApiLogPurge,
            format!("{e}"),
        )),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    /// KT-2285 — the log's list and detail mask a row once the database
    /// closure that read it has returned, never while it holds the connection.
    #[tokio::test]
    async fn the_log_pages_mask_a_row_outside_the_database_closure() {
        use crate::core::stored_redaction::redactions_of;
        use crate::db::api_call_logs::{Excerpts, NewApiCallLog};
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let marker = uuid::Uuid::new_v4().to_string();
        let raw = format!("HTTP 401 for {marker}: token=rawTokenValue42");
        // A row written raw, as before the write-time masking.
        let id = state
            .db
            .with_conn(move |conn| {
                let id = api_call_logs::record(
                    conn,
                    NewApiCallLog {
                        source: ApiCallSource::Workflow,
                        project_id: None,
                        run_id: None,
                        disc_id: None,
                        agent: None,
                        plugin_slug: "api-test",
                        config_id: None,
                        endpoint_path: "/items",
                        method: "GET",
                        http_status: Some(401),
                        status: ApiCallStatus::Error,
                        duration_ms: 1,
                        excerpts: Excerpts::default(),
                    },
                )?;
                conn.execute(
                    "UPDATE api_call_logs SET error_message = ?1 WHERE id = ?2",
                    rusqlite::params![raw, id],
                )?;
                Ok(id)
            })
            .await
            .unwrap();

        redactions_of(&marker);
        let query = ListQuery {
            source: None,
            project_id: None,
            plugin_slug: None,
            status: None,
            limit: None,
        };
        let Json(listed) = list_api_call_logs(State(state.clone()), Query(query)).await;
        let Json(fetched) = get_api_call_log(State(state.clone()), Path(id)).await;
        let seen = redactions_of(&marker);
        assert_eq!(
            seen.inside_a_closure, 0,
            "masked while a connection was held"
        );
        assert!(seen.total > 0, "{seen:?}");
        let listed = listed.data.unwrap().remove(0).error_message.unwrap();
        let fetched = fetched.data.unwrap().unwrap().error_message.unwrap();
        for text in [listed, fetched] {
            assert!(text.contains(&marker), "{text}");
            assert!(!text.contains("rawTokenValue42"), "{text}");
        }
    }

    #[test]
    fn parse_source_recognises_all_known_kinds() {
        assert!(matches!(
            parse_source("workflow"),
            Some(ApiCallSource::Workflow)
        ));
        assert!(matches!(
            parse_source("agent_broker"),
            Some(ApiCallSource::AgentBroker)
        ));
        assert!(matches!(
            parse_source("manual_test"),
            Some(ApiCallSource::ManualTest)
        ));
    }

    #[test]
    fn parse_source_rejects_unknown_variants() {
        assert!(parse_source("").is_none());
        assert!(parse_source("Workflow").is_none(), "case-sensitive match");
        assert!(
            parse_source("agent-broker").is_none(),
            "hyphen ≠ underscore"
        );
        assert!(parse_source("garbage").is_none());
    }

    #[test]
    fn parse_status_recognises_all_known_variants() {
        assert!(matches!(parse_status("OK"), Some(ApiCallStatus::Ok)));
        assert!(matches!(parse_status("ERROR"), Some(ApiCallStatus::Error)));
        assert!(matches!(
            parse_status("RateLimited"),
            Some(ApiCallStatus::RateLimited)
        ));
        assert!(matches!(
            parse_status("TimedOut"),
            Some(ApiCallStatus::TimedOut)
        ));
    }

    #[test]
    fn parse_status_rejects_unknown_variants() {
        assert!(parse_status("").is_none());
        assert!(parse_status("ok").is_none(), "case-sensitive match");
        assert!(parse_status("error").is_none());
        assert!(
            parse_status("Pending").is_none(),
            "no Pending variant — must be skipped"
        );
    }

    #[test]
    fn purge_days_clamps_to_range() {
        // Mirror the clamp(1, 365) the handler applies to req.days.unwrap_or(30).
        // 0 / negative / way-too-large values must converge into [1, 365].
        assert_eq!(0u32.clamp(1, 365), 1);
        assert_eq!(1u32.clamp(1, 365), 1);
        assert_eq!(30u32.clamp(1, 365), 30);
        assert_eq!(365u32.clamp(1, 365), 365);
        assert_eq!(366u32.clamp(1, 365), 365);
        assert_eq!(u32::MAX.clamp(1, 365), 365);
    }

    #[test]
    fn purge_days_default_is_30() {
        let req = PurgeRequest { days: None };
        let effective = req.days.unwrap_or(30).clamp(1, 365);
        assert_eq!(effective, 30);
    }
}
