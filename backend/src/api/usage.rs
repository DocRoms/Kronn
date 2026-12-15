//! 0.8.7 — `GET /api/usage` : agent CLI usage / cost report via `ccusage`.
//!
//! Thin HTTP wrapper around `core::usage::fetch_usage`. Returns the global
//! daily / weekly / monthly spend across the detected CLIs (Claude / Codex /
//! Gemini …), read from their local logs. See `core::usage` for the scope
//! discipline (global, not per-Kronn-project in 0.8.7).

use axum::{extract::Query, Json};
use serde::Deserialize;

use crate::core::usage::{self, UsageReport};
use crate::models::{ApiErrorCode, ApiResponse};

#[derive(Debug, Deserialize)]
pub struct UsageQuery {
    /// `daily` (default) | `weekly` | `monthly`. Validated server-side.
    #[serde(default)]
    pub period: Option<String>,
}

/// GET /api/usage?period=daily
pub async fn get_usage(Query(q): Query<UsageQuery>) -> Json<ApiResponse<UsageReport>> {
    let period = q.period.as_deref().unwrap_or("daily");
    match usage::fetch_usage(period).await {
        Ok(report) => Json(ApiResponse::ok(report)),
        Err(e) => Json(ApiResponse::err(e)),
    }
}

/// A day's HTTP costs captured by Kronn. A known zero and no price are distinct.
/// Recorded prices can be reported by the provider or calculated by price_reply.
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct HttpUsageDay {
    pub day: String,
    pub provider: String,
    pub cost_usd: Option<f64>,
    pub unpriced: u32,
}

// Count each HTTP execution at its source. Jobs, worker summaries and imported
// contacts can mirror the same reply. Carried audit steps belong to the original
// run. Never infer the provider from a model name shared by a CLI and a proxy.
fn recorded_http_costs(conn: &rusqlite::Connection) -> anyhow::Result<Vec<HttpUsageDay>> {
    let mut statement = conn.prepare(
        r#"WITH calls(at,agent,connection_id,usd) AS (
    SELECT m.timestamp, m.agent_type, j.connection_id, m.cost_usd
      FROM messages m LEFT JOIN agent_dispatch_jobs j ON j.id = m.agent_dispatch_job_id
     WHERE m.role = 'Agent' AND m.origin_contact_id IS NULL
       AND m.agent_type IN ('LiteLlm','Custom','Nvidia','Ollama')
       AND (m.cost_usd IS NOT NULL OR m.tokens_used > 0 OR m.agent_run_succeeded IS NOT NULL)
    UNION ALL
    SELECT json_extract(a.value,'$.started_at'), json_extract(a.value,'$.agent'),
           json_extract(a.value,'$.connection_id'), json_extract(a.value,'$.cost_usd')
      FROM workflow_runs r,
           json_each(CASE WHEN json_valid(r.step_results_json) THEN r.step_results_json ELSE '[]' END) s,
           json_each(s.value,'$.agent_provenance.attempts') a
     WHERE instr(r.step_results_json, '"agent_provenance"') > 0
       AND json_extract(a.value,'$.agent') IN ('LiteLlm','Custom','Nvidia','Ollama')
    UNION ALL
    SELECT started_at, json_extract(identity_json,'$.agent'),
           json_extract(identity_json,'$.connection_id'), cost_usd
      FROM step_shadow_runs
     WHERE json_valid(identity_json) AND status <> 'running'
       AND json_extract(identity_json,'$.agent') IN ('LiteLlm','Custom','Nvidia','Ollama')
    UNION ALL
    SELECT s.started_at, r.agent_type, r.connection_id, s.cost_usd_micros / 1000000.0
      FROM audit_run_steps s JOIN audit_runs r ON r.id = s.audit_run_id
     WHERE s.carried_from_run_id IS NULL AND s.ended_at IS NOT NULL
       AND r.agent_type IN ('LiteLlm','Custom','Nvidia','Ollama')
), priced AS (
    SELECT date(at, 'localtime') AS day,
           CASE WHEN c.origin_preset = 'open_router' THEN 'OpenRouter'
                WHEN c.origin_preset = 'litellm' OR agent = 'LiteLlm' THEN 'LiteLLM'
                WHEN c.origin_preset = 'nvidia' OR agent = 'Nvidia' THEN 'NVIDIA'
                WHEN agent = 'Ollama' THEN 'Ollama'
                ELSE 'other' END AS provider,
           CASE WHEN typeof(usd) IN ('integer','real') AND usd >= 0 THEN usd END AS cost
      FROM calls LEFT JOIN external_api_connections c ON c.id = calls.connection_id
)
SELECT day, provider, SUM(cost), COUNT(*) - COUNT(cost)
  FROM priced WHERE day IS NOT NULL
 GROUP BY day, provider ORDER BY day, provider"#,
    )?;
    let rows = statement.query_map([], |row| {
        Ok(HttpUsageDay {
            day: row.get(0)?,
            provider: row.get(1)?,
            cost_usd: row.get(2)?,
            unpriced: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// GET /api/usage/http — independent of ccusage. Read workflow history once
/// when opening or explicitly refreshing the report, never on a tab switch.
pub async fn get_http_usage(
    axum::extract::State(state): axum::extract::State<crate::AppState>,
) -> Json<ApiResponse<Vec<HttpUsageDay>>> {
    let result = state.db.with_dedicated_read_conn(recorded_http_costs).await;
    Json(http_usage_response(result))
}

fn http_usage_response(
    result: anyhow::Result<Vec<HttpUsageDay>>,
) -> ApiResponse<Vec<HttpUsageDay>> {
    match result {
        Ok(rows) => ApiResponse::ok(rows),
        Err(error) => {
            tracing::warn!(%error, "could not aggregate HTTP agent costs");
            ApiResponse::err_coded(ApiErrorCode::Internal, "HTTP usage unavailable")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_http_usage_is_coded_and_never_looks_like_zero_spend() {
        let missing_schema = rusqlite::Connection::open_in_memory().unwrap();
        let reply = http_usage_response(recorded_http_costs(&missing_schema));
        assert!(!reply.success);
        assert!(reply.data.is_none());
        assert_eq!(reply.error_code.as_deref(), Some("internal"));
        assert_eq!(reply.error.as_deref(), Some("HTTP usage unavailable"));

        let empty = http_usage_response(Ok(Vec::new()));
        assert!(empty.success);
        assert!(empty.data.unwrap().is_empty());
        assert!(empty.error_code.is_none());
    }

    #[test]
    fn http_costs_exclude_cli_and_copies_and_preserve_missing_prices() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            r#"CREATE TABLE messages (timestamp, agent_type, cost_usd, role, agent_dispatch_job_id, origin_contact_id, tokens_used, agent_run_succeeded);
            CREATE TABLE agent_dispatch_jobs (id, connection_id);
            CREATE TABLE external_api_connections (id, origin_preset);
            CREATE TABLE workflow_runs (step_results_json);
            CREATE TABLE step_shadow_runs (started_at, identity_json, cost_usd, status);
            CREATE TABLE audit_run_steps (started_at, audit_run_id, cost_usd_micros, carried_from_run_id, ended_at);
            CREATE TABLE audit_runs (id, agent_type, connection_id);
            INSERT INTO external_api_connections VALUES ('or','open_router');
            INSERT INTO agent_dispatch_jobs VALUES ('job','or');
            INSERT INTO messages VALUES
              ('2026-12-15','Codex',99,'Agent',NULL,NULL,10,1),
              ('2026-12-15','Custom',8,'Agent','job','peer',10,1),
              ('2026-12-15','Custom',0.25,'Agent','job',NULL,10,1),
              ('2026-12-15','Custom',NULL,'Agent','job',NULL,10,1),
              ('2026-12-15','Custom',NULL,'Agent',NULL,NULL,1,1),
              ('2026-12-15','LiteLlm',0,'Agent',NULL,NULL,2,1),
              ('2026-12-15','LiteLlm',NULL,'Agent',NULL,NULL,0,NULL);
            INSERT INTO workflow_runs VALUES ('invalid'), ('[{"agent_provenance":{"attempts":[
              {"started_at":"2026-12-15","agent":"Custom","connection_id":"or","cost_usd":0.5},
              {"started_at":"2026-12-15","agent":"ClaudeCode","cost_usd":4}]}}]');
            INSERT INTO step_shadow_runs VALUES ('2026-12-15','{"agent":"Custom","connection_id":"or"}',1,'success');
            INSERT INTO audit_runs VALUES ('a','Custom','or');
            INSERT INTO audit_run_steps VALUES
              ('2026-12-15','a',250000,NULL,'done'),
              ('2026-12-15','a',250000,'other','done');"#,
        )
        .unwrap();
        let rows = recorded_http_costs(&conn).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].provider, "LiteLLM");
        assert_eq!(rows[0].cost_usd, Some(0.0));
        assert_eq!(rows[0].unpriced, 0);
        assert_eq!(rows[1].provider, "OpenRouter");
        assert_eq!(rows[1].cost_usd, Some(2.0));
        assert_eq!(rows[1].unpriced, 1);
        assert_eq!(rows[2].provider, "other");
        assert_eq!(rows[2].cost_usd, None);
        assert_eq!(rows[2].unpriced, 1);
    }
}
