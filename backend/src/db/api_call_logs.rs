//! Persistent log for ALL Kronn-mediated API calls (0.8.6 #24).
//!
//! Sources: `workflow` (ApiCall step), `agent_broker` (agent via the
//! kronn-internal MCP `api_call` tool), `manual_test` (SetupWizard).
//! Inserts go through `record(...)`, whose excerpts are masked and cut
//! beforehand ([`Excerpts::mask`]); reads mask again ([`Unmasked::mask`]).

use crate::core::stored_redaction::{redact_memoized, redact_once, Masked};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

const EXCERPT_BYTES_CAP: usize = 2048;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ApiCallSource {
    #[serde(rename = "workflow")]
    Workflow,
    #[serde(rename = "agent_broker")]
    AgentBroker,
    #[serde(rename = "manual_test")]
    ManualTest,
}

impl ApiCallSource {
    pub fn as_db_str(&self) -> &'static str {
        match self {
            ApiCallSource::Workflow => "workflow",
            ApiCallSource::AgentBroker => "agent_broker",
            ApiCallSource::ManualTest => "manual_test",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
pub enum ApiCallStatus {
    #[serde(rename = "OK")]
    Ok,
    #[serde(rename = "ERROR")]
    Error,
    #[serde(rename = "RateLimited")]
    RateLimited,
    #[serde(rename = "TimedOut")]
    TimedOut,
}

impl ApiCallStatus {
    pub fn as_db_str(&self) -> &'static str {
        match self {
            ApiCallStatus::Ok => "OK",
            ApiCallStatus::Error => "ERROR",
            ApiCallStatus::RateLimited => "RateLimited",
            ApiCallStatus::TimedOut => "TimedOut",
        }
    }

    fn from_db_str(s: &str) -> Self {
        match s {
            "OK" => ApiCallStatus::Ok,
            "RateLimited" => ApiCallStatus::RateLimited,
            "TimedOut" => ApiCallStatus::TimedOut,
            _ => ApiCallStatus::Error,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewApiCallLog<'a> {
    pub source: ApiCallSource,
    pub project_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub disc_id: Option<&'a str>,
    pub agent: Option<&'a str>,
    pub plugin_slug: &'a str,
    pub config_id: Option<&'a str>,
    pub endpoint_path: &'a str,
    pub method: &'a str,
    pub http_status: Option<u16>,
    pub status: ApiCallStatus,
    pub duration_ms: u64,
    pub excerpts: Excerpts,
}

/// The texts of a row, masked and cut. Built before the database closure: a
/// response can be megabytes, and no redaction runs while the connection is
/// held (KT-2285).
#[derive(Debug, Clone, Default)]
pub struct Excerpts {
    request: Option<String>,
    response: Option<String>,
    error: Option<String>,
}

impl Excerpts {
    pub fn mask(request: Option<&str>, response: Option<&str>, error: Option<&str>) -> Self {
        // Masked whole, then cut: a credential split by the cut would escape the patterns.
        let mask =
            |text: Option<&str>| text.and_then(|text| truncate_excerpt(Some(&redact_once(text))));
        let masked_response = mask(response);
        // A failed call logs its output as both: masked once.
        let error = match error {
            Some(_) if error == response => masked_response.clone(),
            _ => mask(error),
        };
        Self {
            request: mask(request),
            response: masked_response,
            error,
        }
    }

    /// The excerpts of a call's body and output (its error too when it failed),
    /// masked on a blocking thread: neither the runtime nor the database waits.
    pub async fn of_call(body: Option<String>, output: String, failed: bool) -> Self {
        tokio::task::spawn_blocking(move || {
            Self::mask(
                body.as_deref(),
                Some(&output),
                failed.then_some(output.as_str()),
            )
        })
        .await
        // A panicked mask stores the row without its texts, never unmasked.
        .unwrap_or_else(|error| {
            tracing::error!("masking an API call's excerpts failed: {error}");
            Self::default()
        })
    }
}

/// Rows as stored; [`Unmasked::mask`] masks their texts once the database
/// closure that read them has returned (KT-2285).
#[must_use]
pub struct Unmasked<T>(T);

impl Unmasked<Vec<ApiCallLog>> {
    pub fn mask(self) -> Vec<ApiCallLog> {
        self.0.into_iter().map(ApiCallLog::masked).collect()
    }
}

impl Unmasked<Option<ApiCallLog>> {
    pub fn mask(self) -> Option<ApiCallLog> {
        self.0.map(ApiCallLog::masked)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ApiCallLog {
    pub id: String,
    pub source: String,
    pub project_id: Option<String>,
    pub run_id: Option<String>,
    pub disc_id: Option<String>,
    pub agent: Option<String>,
    pub plugin_slug: String,
    pub config_id: Option<String>,
    pub endpoint_path: String,
    pub method: String,
    pub http_status: Option<i64>,
    pub status: String,
    pub duration_ms: i64,
    pub request_excerpt: Option<String>,
    pub response_excerpt: Option<String>,
    pub error_message: Option<String>,
    pub called_at: String,
}

/// Truncate a payload to <= EXCERPT_BYTES_CAP bytes on a char boundary.
/// Returns `None` for empty inputs to avoid storing meaningless rows.
pub(crate) fn truncate_excerpt(s: Option<&str>) -> Option<String> {
    let s = s?.trim();
    if s.is_empty() {
        return None;
    }
    if s.len() <= EXCERPT_BYTES_CAP {
        return Some(s.to_string());
    }
    // Walk back to the nearest char boundary so we never slice mid-UTF-8.
    let mut end = EXCERPT_BYTES_CAP;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 1);
    out.push_str(&s[..end]);
    out.push('…');
    Some(out)
}

/// Re-export of `core::redact::redact_secrets` for backwards compat
/// inside this module. 0.8.6 (#57) promoted the regex set to a shared
/// module so `learning_candidates` (0.10.0) can reuse it.
pub use crate::core::redact::redact_secrets;

impl ApiCallLog {
    /// Text served from the log: URL query strings and userinfo dropped, then
    /// the name and vendor heuristics. Value-based scrubbing happened at the
    /// source; rows older than it only get this.
    fn masked(mut self) -> Self {
        let texts = [
            &mut self.request_excerpt,
            &mut self.response_excerpt,
            &mut self.error_message,
        ];
        for text in texts.into_iter().flatten() {
            if let Masked::Changed(masked) = redact_memoized(text) {
                *text = masked.to_string();
            }
        }
        self
    }
}

/// Insert one row, its excerpts masked beforehand ([`Excerpts::mask`]).
pub fn record(conn: &Connection, log: NewApiCallLog<'_>) -> rusqlite::Result<String> {
    let id = Uuid::new_v4().to_string();
    let Excerpts {
        request: request_excerpt,
        response: response_excerpt,
        error: error_message,
    } = log.excerpts;
    conn.execute(
        "INSERT INTO api_call_logs (
            id, source, project_id, run_id, disc_id, agent,
            plugin_slug, config_id, endpoint_path, method,
            http_status, status, duration_ms,
            request_excerpt, response_excerpt, error_message
         ) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            id,
            log.source.as_db_str(),
            log.project_id,
            log.run_id,
            log.disc_id,
            log.agent,
            log.plugin_slug,
            log.config_id,
            log.endpoint_path,
            log.method,
            log.http_status.map(|v| v as i64),
            log.status.as_db_str(),
            log.duration_ms as i64,
            request_excerpt,
            response_excerpt,
            error_message,
        ],
    )?;
    Ok(id)
}

#[derive(Debug, Clone, Default)]
pub struct ListFilter<'a> {
    pub source: Option<ApiCallSource>,
    pub project_id: Option<&'a str>,
    pub plugin_slug: Option<&'a str>,
    pub status: Option<ApiCallStatus>,
    pub limit: Option<u32>,
}

/// List logs ordered by most recent first, capped at limit (default 100).
pub fn list(
    conn: &Connection,
    filter: ListFilter<'_>,
) -> rusqlite::Result<Unmasked<Vec<ApiCallLog>>> {
    let mut sql = String::from(
        "SELECT id, source, project_id, run_id, disc_id, agent,
                plugin_slug, config_id, endpoint_path, method,
                http_status, status, duration_ms,
                request_excerpt, response_excerpt, error_message, called_at
         FROM api_call_logs WHERE 1=1",
    );
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(s) = filter.source {
        sql.push_str(" AND source = ?");
        params_vec.push(s.as_db_str().to_string().into());
    }
    if let Some(p) = filter.project_id {
        sql.push_str(" AND project_id = ?");
        params_vec.push(p.to_string().into());
    }
    if let Some(p) = filter.plugin_slug {
        sql.push_str(" AND plugin_slug = ?");
        params_vec.push(p.to_string().into());
    }
    if let Some(s) = filter.status {
        sql.push_str(" AND status = ?");
        params_vec.push(s.as_db_str().to_string().into());
    }
    sql.push_str(" ORDER BY called_at DESC LIMIT ?");
    let limit = filter.limit.unwrap_or(100).clamp(1, 1000);
    params_vec.push((limit as i64).into());

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params_vec.iter()), |row| {
            Ok(ApiCallLog {
                id: row.get(0)?,
                source: row.get(1)?,
                project_id: row.get(2)?,
                run_id: row.get(3)?,
                disc_id: row.get(4)?,
                agent: row.get(5)?,
                plugin_slug: row.get(6)?,
                config_id: row.get(7)?,
                endpoint_path: row.get(8)?,
                method: row.get(9)?,
                http_status: row.get(10)?,
                status: ApiCallStatus::from_db_str(&row.get::<_, String>(11)?)
                    .as_db_str()
                    .to_string(),
                duration_ms: row.get(12)?,
                request_excerpt: row.get(13)?,
                response_excerpt: row.get(14)?,
                error_message: row.get(15)?,
                called_at: row.get(16)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Unmasked(rows))
}

/// One endpoint that keeps failing the same way, for the plugin's spec health.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EndpointDrift {
    pub plugin_slug: String,
    pub endpoint_path: String,
    /// The HTTP status it keeps returning — 404 reads as "declared but gone",
    /// 422 as "the parameters in the spec are not the ones it wants".
    pub http_status: u16,
    pub failures: u32,
    /// Successes on the same endpoint over the window. Zero means the spec has
    /// never been right about it; non-zero means it works SOMETIMES, so the
    /// fault is in how it is being called rather than in its existence.
    pub successes: u32,
    pub last_seen: String,
}

/// Endpoints whose calls fail consistently, newest-heaviest first.
///
/// A plugin spec is written once — from documentation, or from a model's guess
/// — and then never checked against the API again. When the API moves, or the
/// spec was wrong from the start, nothing says so: the calls just keep failing
/// and every agent using that plugin pays for it. This is the signal that was
/// already being recorded and never read.
///
/// Templated paths (`/issue/{{key}}`) are counted as written: they identify the
/// declared endpoint, which is what a spec warning is about.
pub fn endpoint_drift(
    conn: &Connection,
    days: u32,
    min_failures: u32,
) -> rusqlite::Result<Vec<EndpointDrift>> {
    let mut statement = conn.prepare(
        "SELECT failing.plugin_slug,
                failing.endpoint_path,
                failing.http_status,
                COUNT(*) AS failures,
                (SELECT COUNT(*) FROM api_call_logs ok
                  WHERE ok.plugin_slug = failing.plugin_slug
                    AND ok.endpoint_path = failing.endpoint_path
                    AND ok.http_status < 400
                    AND ok.called_at >= datetime('now', ?1)) AS successes,
                MAX(failing.called_at) AS last_seen
           FROM api_call_logs failing
          WHERE failing.http_status >= 400
            AND failing.called_at >= datetime('now', ?1)
            AND failing.plugin_slug IS NOT NULL
            AND failing.plugin_slug != ''
            AND failing.plugin_slug != 'unknown'
            AND failing.endpoint_path IS NOT NULL
            AND failing.endpoint_path != ''
          GROUP BY failing.plugin_slug, failing.endpoint_path, failing.http_status
         HAVING failures >= ?2
          ORDER BY failures DESC, last_seen DESC",
    )?;
    let rows = statement.query_map(params![format!("-{} days", days), min_failures], |row| {
        Ok(EndpointDrift {
            plugin_slug: row.get(0)?,
            endpoint_path: row.get(1)?,
            http_status: row.get::<_, i64>(2)? as u16,
            failures: row.get::<_, i64>(3)? as u32,
            successes: row.get::<_, i64>(4)? as u32,
            last_seen: row.get(5)?,
        })
    })?;
    rows.collect()
}

/// Delete rows older than N days. Returns the count deleted.
pub fn purge_older_than(conn: &Connection, days: u32) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM api_call_logs WHERE called_at < datetime('now', ?)",
        params![format!("-{} days", days)],
    )
}

/// Fetch one log by id. Used by the detail drawer in the UI.
pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Unmasked<Option<ApiCallLog>>> {
    conn.query_row(
        "SELECT id, source, project_id, run_id, disc_id, agent,
                plugin_slug, config_id, endpoint_path, method,
                http_status, status, duration_ms,
                request_excerpt, response_excerpt, error_message, called_at
         FROM api_call_logs WHERE id = ?",
        params![id],
        |row| {
            Ok(ApiCallLog {
                id: row.get(0)?,
                source: row.get(1)?,
                project_id: row.get(2)?,
                run_id: row.get(3)?,
                disc_id: row.get(4)?,
                agent: row.get(5)?,
                plugin_slug: row.get(6)?,
                config_id: row.get(7)?,
                endpoint_path: row.get(8)?,
                method: row.get(9)?,
                http_status: row.get(10)?,
                status: row.get(11)?,
                duration_ms: row.get(12)?,
                request_excerpt: row.get(13)?,
                response_excerpt: row.get(14)?,
                error_message: row.get(15)?,
                called_at: row.get(16)?,
            })
        },
    )
    .optional()
    .map(Unmasked)
}

// A quarter of audit trail is kept; older rows are purged at boot.
fn boot_purge(conn: &Connection, _: &mut super::BootReport) -> anyhow::Result<()> {
    match purge_older_than(conn, 90) {
        Ok(0) => {}
        Ok(n) => tracing::info!("Purged {} api_call_logs rows older than 90 days", n),
        Err(e) => tracing::warn!("Failed to auto-purge api_call_logs: {}", e),
    }
    Ok(())
}
inventory::submit! { super::BootStep { order: 100, run: boot_purge } }

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::migrations;

    fn mkconn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    fn sample(plugin: &str) -> NewApiCallLog<'_> {
        NewApiCallLog {
            source: ApiCallSource::Workflow,
            project_id: Some("proj-1"),
            run_id: Some("run-1"),
            disc_id: None,
            agent: None,
            plugin_slug: plugin,
            config_id: Some("cfg-1"),
            endpoint_path: "/v1/widgets",
            method: "GET",
            http_status: Some(200),
            status: ApiCallStatus::Ok,
            duration_ms: 124,
            excerpts: Excerpts::mask(Some("body=1"), Some(r#"{"ok": true}"#), None),
        }
    }

    #[test]
    fn drift_separates_a_dead_endpoint_from_a_badly_called_one() {
        // The two findings need different words in the UI: an endpoint that has
        // NEVER answered is a spec that was wrong from the start, while one that
        // also succeeds is a spec whose parameters are wrong — the SpeedCurve
        // case, where `/v1/tests` returned 422 sixteen times because the spec
        // named `since` where the API wants `start_timestamp`.
        let conn = mkconn();
        let failing = |plugin: &str, path: &str, status: u16| {
            let mut row = sample(plugin);
            row.endpoint_path = path;
            row.http_status = Some(status);
            row.status = ApiCallStatus::Error;
            record(&conn, row).unwrap();
        };
        for _ in 0..4 {
            failing("api-x", "/v1/gone", 404);
            failing("api-x", "/v1/tests", 422);
        }
        let mut ok_row = sample("api-x");
        ok_row.endpoint_path = "/v1/tests";
        record(&conn, ok_row).unwrap();

        let rows = endpoint_drift(&conn, 30, 3).unwrap();
        let gone = rows.iter().find(|r| r.endpoint_path == "/v1/gone").unwrap();
        let miscalled = rows
            .iter()
            .find(|r| r.endpoint_path == "/v1/tests")
            .unwrap();

        assert_eq!(gone.failures, 4);
        assert_eq!(
            gone.successes, 0,
            "never answered: the endpoint itself is wrong"
        );
        assert_eq!(miscalled.failures, 4);
        assert_eq!(
            miscalled.successes, 1,
            "answers sometimes: the endpoint exists, the call is malformed"
        );
    }

    #[test]
    fn drift_ignores_noise_below_the_threshold() {
        // A single outage must not be reported as a broken spec.
        let conn = mkconn();
        let mut row = sample("api-x");
        row.endpoint_path = "/v1/blip";
        row.http_status = Some(503);
        row.status = ApiCallStatus::Error;
        record(&conn, row).unwrap();

        assert!(endpoint_drift(&conn, 30, 3).unwrap().is_empty());
    }

    #[test]
    fn record_then_list_returns_row() {
        let conn = mkconn();
        let id = record(&conn, sample("api-test")).unwrap();
        let rows = list(&conn, ListFilter::default()).unwrap().mask();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].plugin_slug, "api-test");
        assert_eq!(rows[0].status, "OK");
    }

    #[test]
    fn list_filters_by_plugin_slug() {
        let conn = mkconn();
        record(&conn, sample("api-alpha")).unwrap();
        record(&conn, sample("api-bravo")).unwrap();
        let rows = list(
            &conn,
            ListFilter {
                plugin_slug: Some("api-alpha"),
                ..Default::default()
            },
        )
        .unwrap()
        .mask();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].plugin_slug, "api-alpha");
    }

    #[test]
    fn list_filters_by_status() {
        let conn = mkconn();
        record(&conn, sample("api-alpha")).unwrap();
        let mut bad = sample("api-alpha");
        bad.status = ApiCallStatus::Error;
        bad.excerpts = Excerpts::mask(None, None, Some("boom"));
        record(&conn, bad).unwrap();
        let rows = list(
            &conn,
            ListFilter {
                status: Some(ApiCallStatus::Error),
                ..Default::default()
            },
        )
        .unwrap()
        .mask();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].error_message.as_deref(), Some("boom"));
    }

    #[test]
    fn list_limit_caps_returned_rows() {
        let conn = mkconn();
        for _ in 0..5 {
            record(&conn, sample("api-x")).unwrap();
        }
        let rows = list(
            &conn,
            ListFilter {
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap()
        .mask();
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn truncate_excerpt_caps_long_input() {
        let huge = "x".repeat(EXCERPT_BYTES_CAP * 3);
        let out = truncate_excerpt(Some(&huge)).unwrap();
        // Ellipsis byte length is 3, so cap + 3.
        assert!(out.len() <= EXCERPT_BYTES_CAP + 4);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn truncate_excerpt_handles_empty_and_utf8_boundary() {
        assert_eq!(truncate_excerpt(Some("")), None);
        assert_eq!(truncate_excerpt(None), None);
        // Non-ASCII at the boundary must not panic.
        let s = "é".repeat(EXCERPT_BYTES_CAP); // each 'é' is 2 bytes
        let out = truncate_excerpt(Some(&s)).unwrap();
        assert!(out.ends_with('…'));
    }

    #[test]
    fn redact_secrets_hides_bearer_tokens() {
        let raw = "Authorization: Bearer sk-live-1234567890abcdefghijklmn";
        let out = redact_secrets(raw);
        assert!(out.contains("REDACTED"));
        assert!(!out.contains("1234567890abcdefghij"));
    }

    #[test]
    fn redact_secrets_hides_vendor_prefixes() {
        let raw = "p8e-abcdefghijklmnopqrst plus AIzaSyAbcdEfGhIjKlMnOpQrStUvWxYz123";
        let out = redact_secrets(raw);
        assert!(out.contains("***REDACTED***"));
        assert!(!out.contains("p8e-abcdefghij"));
        assert!(!out.contains("AIzaSyAbcd"));
    }

    #[test]
    fn record_redacts_excerpts_before_insert() {
        let conn = mkconn();
        let leak = NewApiCallLog {
            source: ApiCallSource::AgentBroker,
            project_id: None,
            run_id: None,
            disc_id: Some("disc-1"),
            agent: Some("ClaudeCode"),
            plugin_slug: "api-test",
            config_id: None,
            endpoint_path: "/test",
            method: "POST",
            http_status: Some(200),
            status: ApiCallStatus::Ok,
            duration_ms: 50,
            excerpts: Excerpts::mask(
                Some("Authorization: Bearer sk-real-1234567890abcdefghijklmnopqrstuvw"),
                Some("ok"),
                None,
            ),
        };
        record(&conn, leak).unwrap();
        let rows = list(&conn, ListFilter::default()).unwrap().mask();
        let stored = rows[0].request_excerpt.as_deref().unwrap();
        assert!(stored.contains("REDACTED"));
        assert!(!stored.contains("1234567890abcdef"));
    }

    #[test]
    fn record_redacts_error_message_and_strips_url_secrets() {
        let conn = mkconn();
        let mut bad = sample("api-test");
        bad.status = ApiCallStatus::Error;
        bad.excerpts = Excerpts::mask(
            None,
            None,
            Some(
                "HTTP request failed: error sending request for url \
                 (https://user:pw@api.example.com/v1/items?apikey=Qk7SecretValue9&lang=fr) — \
                 {\"access_token\":\"tok-abcdefghijklmnop\"} token=rawTokenValue42",
            ),
        );
        record(&conn, bad).unwrap();
        let rows = list(&conn, ListFilter::default()).unwrap().mask();
        let stored = rows[0].error_message.as_deref().unwrap();
        for secret in [
            "Qk7SecretValue9",
            "tok-abcdefghijklmnop",
            "rawTokenValue42",
            "user:pw",
        ] {
            assert!(!stored.contains(secret), "{secret} leaked: {stored}");
        }
        assert!(
            stored.contains("https://api.example.com/v1/items"),
            "{stored}"
        );
        let by_id = get(&conn, &rows[0].id).unwrap().mask().unwrap();
        assert_eq!(by_id.error_message.as_deref(), Some(stored));
    }

    #[test]
    fn a_json_excerpt_loses_the_url_secrets_of_its_strings_on_write_and_on_read() {
        // KT-1673: the URL strip counts inside a valid JSON document.
        let body = r#"{"next":"https://api.example.com/v1/items?api_key=Qk7SecretValue9","webhook":"https://user:s3cr3t@hooks.example.com/cb"}"#;
        let conn = mkconn();
        let mut log = sample("api-test");
        log.excerpts = Excerpts::mask(None, Some(body), None);
        let id = record(&conn, log).unwrap();
        let check = |stored: &str| {
            let parsed: serde_json::Value = serde_json::from_str(stored).expect(stored);
            assert_eq!(parsed["next"], "https://api.example.com/v1/items");
            assert_eq!(parsed["webhook"], "https://hooks.example.com/cb");
            assert!(!stored.contains("Qk7SecretValue9"), "{stored}");
            assert!(!stored.contains("s3cr3t"), "{stored}");
        };
        check(
            &get(&conn, &id)
                .unwrap()
                .mask()
                .unwrap()
                .response_excerpt
                .unwrap(),
        );
        conn.execute(
            "UPDATE api_call_logs SET response_excerpt = ?1 WHERE id = ?2",
            params![body, id],
        )
        .unwrap();
        check(
            &list(&conn, ListFilter::default()).unwrap().mask()[0]
                .response_excerpt
                .clone()
                .unwrap(),
        );
    }

    #[test]
    fn a_json_excerpt_stays_valid_json_once_redacted_on_write_and_on_read() {
        // KT-1526: a header example inside a JSON string, escaped quotes around it.
        let body = r#"{"issues":[{"description":"curl -H \"X-Api-Token: Qk7SecretValue9\" https://x.example"}],"total":1}"#;
        let conn = mkconn();
        let mut log = sample("api-test");
        log.excerpts = Excerpts::mask(None, Some(body), None);
        let id = record(&conn, log).unwrap();
        let written = get(&conn, &id).unwrap().mask().unwrap();
        let stored = written.response_excerpt.unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&stored).expect(&stored);
        assert_eq!(parsed["total"], 1);
        assert!(!stored.contains("Qk7SecretValue9"), "{stored}");
        assert!(stored.contains("REDACTED"), "{stored}");

        // A row stored raw before the fix is redacted the same way on read.
        conn.execute(
            "UPDATE api_call_logs SET response_excerpt = ?1 WHERE id = ?2",
            params![body, id],
        )
        .unwrap();
        let read = list(&conn, ListFilter::default()).unwrap().mask()[0]
            .response_excerpt
            .clone()
            .unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&read).is_ok(),
            "{read}"
        );
        assert!(!read.contains("Qk7SecretValue9"), "{read}");
    }

    #[test]
    fn rows_written_raw_before_the_fix_are_redacted_on_read() {
        let conn = mkconn();
        let id = record(&conn, sample("api-test")).unwrap();
        conn.execute(
            "UPDATE api_call_logs SET error_message = ?1, response_excerpt = ?1 WHERE id = ?2",
            params![
                "HTTP 401 on GET https://u:pw0rdValue@api.example.com/x?credential=Qk7SecretValue9 — token=rawTokenValue42",
                id
            ],
        )
        .unwrap();
        let listed = list(&conn, ListFilter::default()).unwrap().mask();
        let fetched = get(&conn, &id).unwrap().mask().unwrap();
        for row in [&listed[0], &fetched] {
            for field in [
                row.error_message.as_deref(),
                row.response_excerpt.as_deref(),
            ] {
                let text = field.unwrap();
                assert!(!text.contains("Qk7SecretValue9"), "{text}");
                assert!(!text.contains("rawTokenValue42"), "{text}");
                assert!(!text.contains("pw0rdValue"), "{text}");
            }
        }
    }

    #[test]
    fn purge_older_than_clears_old_rows() {
        let conn = mkconn();
        record(&conn, sample("api-test")).unwrap();
        // Backdate the row beyond the purge window.
        conn.execute(
            "UPDATE api_call_logs SET called_at = datetime('now', '-31 days')",
            [],
        )
        .unwrap();
        let deleted = purge_older_than(&conn, 30).unwrap();
        assert_eq!(deleted, 1);
        let rows = list(&conn, ListFilter::default()).unwrap().mask();
        assert!(rows.is_empty());
    }

    #[test]
    fn get_returns_inserted_row() {
        let conn = mkconn();
        let id = record(&conn, sample("api-test")).unwrap();
        let row = get(&conn, &id).unwrap().mask().unwrap();
        assert_eq!(row.id, id);
        assert_eq!(row.plugin_slug, "api-test");
    }

    #[test]
    fn get_returns_none_for_missing_id() {
        let conn = mkconn();
        assert!(get(&conn, "does-not-exist").unwrap().mask().is_none());
    }
}
