use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use rusqlite::{params, Connection};
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::Semaphore,
    time::{timeout, Duration},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::security_scan::ToolsListing;
use crate::core::{cli_access_probe, mcp_scanner, registry};
use crate::db;
use crate::models::*;
use crate::AppState;

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
}

/// KT-829 — `?dry_run=true` on `POST /api/mcps/refresh` previews the scan's
/// effect (counts only) without writing to the database or the filesystem.
#[derive(Deserialize)]
pub struct RescanQuery {
    #[serde(default)]
    pub dry_run: bool,
}

/// GET /api/mcps/registry?q=search
pub async fn list_registry(
    Query(params): Query<SearchQuery>,
) -> Json<ApiResponse<Vec<McpDefinition>>> {
    let results = match params.q {
        Some(q) if !q.is_empty() => registry::search(&q),
        _ => registry::builtin_registry(),
    };
    Json(ApiResponse::ok(results))
}

/// GET /api/mcps — full overview: servers + configs (masked)
pub async fn overview(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<McpOverview>> {
    // At Accès complet every project's configs, still as an agent reads them (KT-2286).
    let bound: Option<Option<String>> = bridge
        .as_ref()
        .filter(|caller| !caller.0.full_access)
        .map(|caller| caller.0.project.clone());
    // A host-launched CLI has no bridge token but carries the marker: it is still an agent.
    let reader = if crate::core::bridge_token::agent_authored(&bridge, &marker) {
        ScanReader::Agent
    } else {
        ScanReader::Person
    };
    match overview_for(&state, bound, reader).await {
        Ok(data) => Json(ApiResponse::ok(data)),
        Err(e) => Json(ApiResponse::err(format!("DB error: {}", e))),
    }
}

/// The overview as one caller may read it. `bound` is the project an agent
/// is held to (`Some(None)`: no project); `for_agent` leaves the decoded
/// payloads out of the security findings.
/// Who reads the overview's security statuses, if anyone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanReader {
    Person,
    /// Findings without payloads, drift with tool names only.
    Agent,
    /// The caller needs the lists only: no decrypting, no scan.
    Nobody,
}

pub async fn overview_for(
    state: &AppState,
    bound: Option<Option<String>>,
    reader: ScanReader,
) -> anyhow::Result<McpOverview> {
    let secret = state.config.read().await.encryption_secret.clone();
    let scope = bound.clone();
    let (mut data, servers, in_reach, stored) = state
        .db
        .with_read_conn(move |conn| {
            let servers = db::mcps::list_servers(conn)?;
            let configs = db::mcps::list_configs_display(conn, secret.as_deref())?;
            let projects = db::projects::list_projects(conn)?;
            let customized_contexts = build_customized_contexts(&configs, &projects);
            let incompatibilities = mcp_scanner::get_incompatibilities(&servers);

            // Compute incomplete configs (env_keys declared but values missing
            // or cipher unreadable). We do this against the FULL configs list
            // — `list_configs_display` returns masked configs which won't
            // decrypt; pull the raw configs separately.
            let raw_configs = db::mcps::list_configs(conn)?;
            let server_map: std::collections::HashMap<String, &crate::models::McpServer> =
                servers.iter().map(|s| (s.id.clone(), s)).collect();
            let incomplete_configs = if let Some(ref s) = secret {
                mcp_scanner::find_incomplete_configs(&raw_configs, &server_map, s)
            } else {
                Vec::new()
            };

            let access_policies = db::api_access_policies::list(conn)?;
            // A bound caller's statuses are computed over the configs it may
            // use only, so that no finding names a server of another project.
            let in_reach: Vec<McpConfig> = raw_configs
                .into_iter()
                .filter(|config| match &scope {
                    None => true,
                    Some(_) if config.is_global => true,
                    Some(Some(project)) => config.project_ids.iter().any(|id| id == project),
                    Some(None) => config.include_general,
                })
                .collect();
            let stored = db::mcp_tools_pins::list(conn)?;
            let overview = McpOverview {
                servers: servers.clone(),
                configs,
                customized_contexts,
                incompatibilities,
                incomplete_configs,
                access_policies,
                security: Vec::new(),
            };
            Ok((overview, servers, in_reach, stored))
        })
        .await?;
    if reader == ScanReader::Nobody {
        if let Some(project) = bound {
            scope_overview(&mut data, project.as_deref());
        }
        return Ok(data);
    }
    let secret = state.config.read().await.encryption_secret.clone();
    // Decrypting and scanning launch settings is slow: never under a connection.
    let mut security = tokio::task::spawn_blocking(move || {
        super::security_scan::statuses_from(&stored, &servers, &in_reach, secret.as_deref())
    })
    .await?;
    if reader == ScanReader::Agent {
        for status in &mut security {
            super::security_scan::withhold_for_agent(status);
        }
    }
    data.security = security;
    if let Some(project) = bound {
        scope_overview(&mut data, project.as_deref());
    }
    Ok(data)
}

/// `PUT /api/mcps/servers/{server_id}/access-policy` — set or remove a
/// plugin's agent access policy (KT-1026). Never a bridge route: only a person
/// grants or widens access.
pub async fn set_access_policy(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
    Json(req): Json<crate::models::SetApiAccessPolicyRequest>,
) -> Json<ApiResponse<Option<crate::models::ApiAccessPolicy>>> {
    let policy = match req.policy.map(crate::core::api_access::normalize_policy) {
        Some(Err(error)) => return Json(ApiResponse::err(error)),
        Some(Ok(policy)) => Some(policy),
        None => None,
    };
    let stored = policy.clone();
    let result = state
        .db
        .with_conn(move |conn| {
            let servers = db::mcps::list_servers(conn)?;
            let Some(server) = servers.iter().find(|s| s.id == server_id) else {
                anyhow::bail!("plugin `{server_id}` not found");
            };
            if server.api_spec.is_none() {
                anyhow::bail!("plugin `{server_id}` has no API to restrict");
            }
            match &stored {
                Some(policy) => db::api_access_policies::set(conn, &server_id, policy),
                None => db::api_access_policies::delete(conn, &server_id),
            }
        })
        .await;
    match result {
        Ok(()) => Json(ApiResponse::ok(policy)),
        Err(e) => Json(ApiResponse::err(e.to_string())),
    }
}

/// A bridge token's view of the overview: the configs its project may use
/// (same rule as `agent_api::config_visible_to`), only its own project named
/// on them, its own customised contexts, and the servers those configs or the
/// catalogue provide (never one detected in another project).
fn scope_overview(overview: &mut McpOverview, bound: Option<&str>) {
    overview.configs.retain(|config| {
        config.is_global
            || match bound {
                Some(project) => config.project_ids.iter().any(|id| id == project),
                None => config.include_general,
            }
    });
    for config in &mut overview.configs {
        let kept: Vec<(String, String)> = config
            .project_ids
            .iter()
            .zip(config.project_names.iter())
            .filter(|(id, _)| Some(id.as_str()) == bound)
            .map(|(id, name)| (id.clone(), name.clone()))
            .collect();
        config.project_ids = kept.iter().map(|(id, _)| id.clone()).collect();
        config.project_names = kept.into_iter().map(|(_, name)| name).collect();
    }
    let suffix = bound.map(|project| format!(":{project}"));
    overview.customized_contexts.retain(|context| {
        suffix
            .as_deref()
            .is_some_and(|suffix| context.ends_with(suffix))
    });
    let used: std::collections::HashSet<String> = overview
        .configs
        .iter()
        .map(|config| config.server_id.clone())
        .collect();
    overview.servers.retain(|server| {
        used.contains(&server.id) || !matches!(server.source, McpSource::Detected)
    });
    let servers: std::collections::HashSet<String> = overview
        .servers
        .iter()
        .map(|server| server.id.clone())
        .collect();
    overview
        .incompatibilities
        .retain(|incompatibility| servers.contains(&incompatibility.server_id));
    let configs: std::collections::HashSet<String> = overview
        .configs
        .iter()
        .map(|config| config.id.clone())
        .collect();
    overview
        .incomplete_configs
        .retain(|incomplete| configs.contains(&incomplete.config_id));
    overview
        .security
        .retain(|status| configs.contains(&status.config_id));
}

/// GET /api/mcps/project-environment-names/{project_id}
///
/// Returns only the names of environment variables available to a project.
/// This deliberately reads the stored declarations without decrypting or
/// serializing the corresponding values, so authoring interfaces can offer
/// safe template completions.
pub async fn project_environment_names(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Json<ApiResponse<Vec<String>>> {
    match state
        .db
        .with_conn(move |conn| {
            let configs = db::mcps::configs_for_project(conn, &project_id)?;
            Ok::<_, anyhow::Error>(project_environment_names_from_configs(&configs))
        })
        .await
    {
        Ok(names) => Json(ApiResponse::ok(names)),
        Err(error) => Json(ApiResponse::err(format!("DB error: {error}"))),
    }
}

fn project_environment_names_from_configs(configs: &[McpConfig]) -> Vec<String> {
    configs
        .iter()
        .flat_map(|config| config.env_keys.iter().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// POST /api/mcps/configs/{id}/probe — prove that a configured plugin can
/// actually authenticate and speak its declared protocol.
pub async fn probe_config(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<McpProbeResponse>> {
    let secret = match state.config.read().await.encryption_secret.clone() {
        Some(secret) => secret,
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    let target = state
        .db
        .with_conn(move |conn| {
            let config = db::mcps::get_config(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("Config not found"))?;
            let server = db::mcps::list_servers(conn)?
                .into_iter()
                .find(|server| server.id == config.server_id)
                .ok_or_else(|| anyhow::anyhow!("Plugin server not found"))?;
            let env = db::mcps::decrypt_env(&config.env_encrypted, &secret)
                .map_err(|error| anyhow::anyhow!("Cannot decrypt plugin configuration: {error}"))?;
            let preference = db::mcps::get_config_preference(conn, &id)?;
            let roots = cli_probe_roots(conn)?;
            Ok((server, config, env, preference, roots))
        })
        .await;

    let (server, config, env, preference, roots) = match target {
        Ok(target) => target,
        Err(error) => return Json(ApiResponse::err(error.to_string())),
    };

    let result = probe_plugin(&state, &server, &config, &env, preference, &roots).await;
    persist_probe_checks(&state, &config.id, &result.checks).await;
    Json(ApiResponse::ok(result))
}

/// Any project directory Quick Exec can declare as a root for the CLI access
/// probe — `fastly`/`glab` report on their own login state, not on a
/// project's code, so which one is picked doesn't matter, only that one
/// exists (mirrors `api::rtk_state`'s rule for the same reason).
fn cli_probe_roots(conn: &Connection) -> anyhow::Result<Vec<PathBuf>> {
    Ok(db::projects::list_projects(conn)?
        .into_iter()
        .map(|project| PathBuf::from(project.path))
        .collect())
}

/// Write every check from a probe run to `mcp_probe_results`, keyed by
/// (config, access) — KT-829. Best-effort: a persistence failure must not
/// turn a successful probe response into an error for the caller.
async fn persist_probe_checks(state: &AppState, config_id: &str, checks: &[McpProbeCheck]) {
    let config_id = config_id.to_string();
    let checks = checks.to_vec();
    let result = state
        .db
        .with_conn(move |conn| {
            for check in &checks {
                db::mcps::upsert_probe_result(
                    conn,
                    &config_id,
                    &check.id,
                    check.ok,
                    check.code,
                    &check.detail,
                )?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await;
    if let Err(error) = result {
        tracing::warn!("Failed to persist MCP probe results: {error}");
    }
}

async fn probe_plugin(
    state: &AppState,
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    preference: PluginInterface,
    cli_roots: &[PathBuf],
) -> McpProbeResponse {
    let available = registry::available_plugin_interfaces(server);
    let only_interface = available.len() == 1;
    let mut checks = Vec::with_capacity(3);

    if server.api_spec.is_some() {
        checks.push(
            probe_api(
                state,
                server,
                config,
                env,
                preference == PluginInterface::Api || only_interface,
            )
            .await,
        );
    }
    if !matches!(server.transport, McpTransport::ApiOnly) {
        let (check, listing) = probe_mcp(
            server,
            config,
            env,
            preference == PluginInterface::Mcp || only_interface,
        )
        .await;
        checks.push(check);
        // KT-2257: every connection that got through the handshake has its
        // tools/list answer hashed, scanned and compared with the pinned one.
        if let Some(listing) = listing {
            super::security_scan::record_listing(state, &config.id, listing).await;
        }
    }
    if available.contains(&PluginInterface::Cli) {
        // CLI-wrapper authentication remains a runtime prerequisite when its
        // tools are surfaced through MCP (`glab mcp serve`, `fastly-mcp`).
        checks.push(probe_cli(server, cli_roots, true).await);
    }

    build_probe_response(&server.id, checks)
}

pub async fn probe_api(
    state: &AppState,
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    required: bool,
) -> McpProbeCheck {
    probe_api_with_policy(
        state,
        server,
        config,
        env,
        required,
        crate::workflows::api_call_executor::SecurityPolicy::production(),
    )
    .await
}

pub async fn probe_api_with_policy(
    state: &AppState,
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    required: bool,
    policy: crate::workflows::api_call_executor::SecurityPolicy,
) -> McpProbeCheck {
    let declared = registry::api_readiness_probe(&server.id);
    let custom_path = server
        .id
        .starts_with("custom-")
        .then(|| server.api_spec.as_ref().and_then(ApiSpec::probe_endpoint))
        .flatten();
    let (probe_path, query_from_config) = match (&declared, custom_path) {
        (Some(definition), _) => (definition.path.to_string(), definition.query_from_config),
        (None, Some(path)) => (path.to_string(), &[][..]),
        (None, None) => {
            return failed_probe(
                "api",
                "Authenticated API",
                required,
                ProbeDiagnosticCode::Other,
                "No test endpoint: declare a GET endpoint without path parameters and select it as the test endpoint",
            );
        }
    };
    let mut query = std::collections::HashMap::new();
    for (parameter, env_key) in query_from_config {
        let Some(value) = env.get(*env_key).filter(|value| !value.trim().is_empty()) else {
            return failed_probe(
                "api",
                "Authenticated API",
                required,
                ProbeDiagnosticCode::Other,
                &format!("Missing required probe parameter `{env_key}`"),
            );
        };
        query.insert((*parameter).to_string(), value.clone());
    }

    let step = WorkflowStep {
        name: "plugin-readiness-probe".into(),
        step_type: StepType::ApiCall,
        api_plugin_slug: Some(server.id.clone()),
        api_config_id: Some(config.id.clone()),
        api_endpoint_path: Some(probe_path.clone()),
        api_method: Some("GET".into()),
        api_query: (!query.is_empty()).then_some(query),
        ..WorkflowStep::default()
    };
    let context = crate::workflows::template::TemplateContext::new();
    let execution = crate::workflows::api_call_executor::execute_api_call_probe(
        &step, server, &config.id, env, state, &context, policy,
    );
    match timeout(Duration::from_secs(15), execution).await {
        Ok(outcome) if outcome.result.status == RunStatus::Success => passed_probe(
            "api",
            "Authenticated API",
            required,
            &format!("GET {probe_path} authenticated successfully"),
        ),
        Ok(outcome) => {
            let code = classify_probe_failure(&outcome.result.output);
            let detail = api_probe_failure_detail(&outcome.result.output, code);
            failed_probe("api", "Authenticated API", required, code, &detail)
        }
        Err(_) => failed_probe(
            "api",
            "Authenticated API",
            required,
            ProbeDiagnosticCode::Network,
            "The safe authentication request timed out after 15 seconds",
        ),
    }
}

fn api_probe_failure_detail(output: &str, code: ProbeDiagnosticCode) -> String {
    if output.contains("Azure CLI `az`") {
        return output.to_string();
    }
    match code {
        ProbeDiagnosticCode::Unauthorized => {
            "The safe authentication request was rejected (401) — credentials are invalid or expired".into()
        }
        ProbeDiagnosticCode::Forbidden => {
            "The safe authentication request was refused (403) — credentials are valid but lack the required scope".into()
        }
        ProbeDiagnosticCode::NotFound => {
            "The safe authentication request hit a 404 — the declared endpoint may no longer exist".into()
        }
        ProbeDiagnosticCode::InvalidHeader => {
            "A header built from this config's values could not be sent as-is".into()
        }
        ProbeDiagnosticCode::UnexpectedOutput => {
            "A local CLI credential could not be resolved into a usable token".into()
        }
        ProbeDiagnosticCode::Network => {
            "The safe authentication request could not reach the server".into()
        }
        _ => "The safe authentication request failed; check credentials and plugin scope".into(),
    }
}

/// KT-829 — classify a probe failure's free-text detail into a stable code
/// shared by every access (API, MCP, CLI-wrapper). Order matters: the
/// specific patterns below are checked before the generic fallback.
fn classify_probe_failure(detail: &str) -> ProbeDiagnosticCode {
    if let Some(status) = extract_http_status(detail) {
        return match status {
            401 => ProbeDiagnosticCode::Unauthorized,
            403 => ProbeDiagnosticCode::Forbidden,
            404 => ProbeDiagnosticCode::NotFound,
            _ => ProbeDiagnosticCode::Other,
        };
    }
    if detail.contains("Invalid auth header")
        || detail.contains("Invalid value resolved for auth header")
        || detail.contains("Invalid value for request header")
        || detail.contains("Invalid request header name")
    {
        return ProbeDiagnosticCode::InvalidHeader;
    }
    if detail.contains("CLI token unavailable")
        || detail.contains("non-UTF-8 output")
        || detail.contains("returned an empty token")
    {
        return ProbeDiagnosticCode::UnexpectedOutput;
    }
    // A stdio MCP transport that fails to spawn (`` `command` is unavailable ``)
    // IS a missing CLI in the Fastly/GitLab-wrapper sense, so it reuses the
    // same stable code rather than a fourth "binary missing" bucket.
    if detail.contains("is unavailable") {
        return ProbeDiagnosticCode::CliMissing;
    }
    if detail.contains("HTTP request failed after")
        || detail.contains("Could not connect")
        || detail.contains("timed out")
    {
        return ProbeDiagnosticCode::Network;
    }
    ProbeDiagnosticCode::Other
}

/// Extract an HTTP status from either shape a probe failure message uses:
/// `"HTTP 404 on GET https://…"` (api_call_executor) or `"… (HTTP 404)"`
/// (the MCP SSE/streamable probes below).
fn extract_http_status(text: &str) -> Option<u16> {
    if let Some(rest) = text.strip_prefix("HTTP ") {
        if let Some(token) = rest.split_whitespace().next() {
            if let Ok(code) = token.parse::<u16>() {
                return Some(code);
            }
        }
    }
    let regex = regex_lite::Regex::new(r"\(HTTP (\d{3})\)").ok()?;
    let captures = regex.captures(text)?;
    captures.get(1)?.as_str().parse().ok()
}

async fn probe_mcp(
    server: &McpServer,
    config: &McpConfig,
    env: &std::collections::HashMap<String, String>,
    required: bool,
) -> (McpProbeCheck, Option<ToolsListing>) {
    let (result, listing) = match &server.transport {
        McpTransport::Stdio { command, args } => {
            let effective_args = config.args_override.as_ref().unwrap_or(args);
            probe_mcp_stdio_listing(command, effective_args, env, Duration::from_secs(15)).await
        }
        McpTransport::Sse { url } => {
            let result = probe_mcp_sse(url).await;
            let listing = result.is_ok().then(|| {
                ToolsListing::failed("Kronn does not read the tools of an SSE server yet")
            });
            (result, listing)
        }
        McpTransport::Streamable { url } => probe_mcp_streamable(url).await,
        McpTransport::ApiOnly => {
            let check = failed_probe(
                "mcp",
                "MCP handshake",
                required,
                ProbeDiagnosticCode::Other,
                "This plugin has no MCP transport",
            );
            return (check, None);
        }
    };
    let check = match result {
        Ok(()) => passed_probe(
            "mcp",
            "MCP handshake",
            required,
            "MCP initialize handshake succeeded",
        ),
        Err(detail) => {
            let code = classify_probe_failure(&detail);
            failed_probe("mcp", "MCP handshake", required, code, &detail)
        }
    };
    (check, listing)
}

async fn probe_cli(server: &McpServer, roots: &[PathBuf], required: bool) -> McpProbeCheck {
    let Some(declared) = registry::cli_access_probe(&server.id) else {
        return failed_probe(
            "cli",
            "Authenticated CLI",
            required,
            ProbeDiagnosticCode::Other,
            "No CLI access probe is declared for this plugin",
        );
    };
    let result = cli_access_probe::probe(&declared, roots, &CancellationToken::new()).await;
    if result.code == ProbeDiagnosticCode::Ok {
        passed_probe("cli", "Authenticated CLI", required, &result.detail)
    } else {
        failed_probe(
            "cli",
            "Authenticated CLI",
            required,
            result.code,
            &result.detail,
        )
    }
}

fn passed_probe(id: &str, label: &str, required: bool, detail: &str) -> McpProbeCheck {
    McpProbeCheck {
        id: id.into(),
        label: label.into(),
        ok: true,
        required,
        detail: detail.into(),
        code: ProbeDiagnosticCode::Ok,
    }
}

fn failed_probe(
    id: &str,
    label: &str,
    required: bool,
    code: ProbeDiagnosticCode,
    detail: &str,
) -> McpProbeCheck {
    McpProbeCheck {
        id: id.into(),
        label: label.into(),
        ok: false,
        required,
        detail: detail.into(),
        code,
    }
}

fn build_probe_response(server_id: &str, checks: Vec<McpProbeCheck>) -> McpProbeResponse {
    McpProbeResponse {
        server_id: server_id.into(),
        ready: !checks.is_empty()
            && checks
                .iter()
                .filter(|check| check.required)
                .all(|check| check.ok),
        checks,
    }
}

async fn probe_mcp_stdio(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    probe_mcp_stdio_with_timeout(command, args, env, Duration::from_secs(15)).await
}

/// The MCP server a probe starts. Its command may come from a repository's
/// `.mcp.json`, so it gets a built environment (KT-1006): the base allow-list
/// and the server's own configured values, nothing else of the backend's.
fn mcp_probe_command(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
) -> tokio::process::Command {
    use crate::core::child_env::{self, AgentFamily, ChildRoute};
    let route = ChildRoute::Agent(AgentFamily::Other);
    let mut process = crate::core::cmd::async_cmd(command, route);
    process
        .args(args)
        .envs(env)
        .current_dir(std::env::temp_dir());
    let granted: Vec<&str> = env.keys().map(String::as_str).collect();
    child_env::seal(process.as_std_mut(), route, &granted);
    process
}

pub async fn probe_mcp_stdio_with_timeout(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
    deadline: Duration,
) -> Result<(), String> {
    probe_mcp_stdio_listing(command, args, env, deadline)
        .await
        .0
}

/// The stdio handshake, then, on the same connection, the server's
/// `tools/list` answer (KT-2257). The handshake result does not depend on
/// the listing: a server that never lists its tools still passed.
pub async fn probe_mcp_stdio_listing(
    command: &str,
    args: &[String],
    env: &std::collections::HashMap<String, String>,
    deadline: Duration,
) -> (Result<(), String>, Option<ToolsListing>) {
    let mut process = mcp_probe_command(command, args, env);
    process
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let Ok(mut child) = process.spawn() else {
        return (Err(format!("`{command}` is unavailable")), None);
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill().await;
        return (Err("MCP process did not expose its pipes".into()), None);
    };
    let mut stdout = BufReader::new(stdout);
    let handshake = timeout(deadline, mcp_stdio_initialize(&mut stdin, &mut stdout))
        .await
        .unwrap_or_else(|_| Err("MCP initialize handshake timed out".to_string()));
    let listing = match handshake {
        Ok(()) => Some(
            super::security_scan::list_tools_stdio(
                &mut stdin,
                &mut stdout,
                super::security_scan::TOOLS_LIST_DEADLINE.min(deadline),
            )
            .await,
        ),
        Err(_) => None,
    };
    let _ = child.kill().await;
    (handshake, listing)
}

async fn mcp_stdio_initialize(
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut BufReader<tokio::process::ChildStdout>,
) -> Result<(), String> {
    {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "kronn-readiness-probe",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| "Could not write the MCP initialize request".to_string())?;
        stdin
            .flush()
            .await
            .map_err(|_| "Could not flush the MCP initialize request".to_string())?;

        let mut lines = stdout.lines();
        for _ in 0..64 {
            let Some(line) = lines
                .next_line()
                .await
                .map_err(|_| "Could not read the MCP initialize response".to_string())?
            else {
                break;
            };
            let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(serde_json::Value::as_i64) != Some(1) {
                continue;
            }
            let accepted = message.get("result").is_some() && message.get("error").is_none();
            return if accepted {
                Ok(())
            } else {
                Err("MCP server rejected the initialize handshake".into())
            };
        }
        Err("MCP server closed without an initialize response".into())
    }
}

/// The configured MCP URL may be a local server on purpose, so any address is
/// allowed; a redirect may never leave that origin.
fn mcp_probe_client(
    url: &str,
    policy: crate::core::safe_http::SafeHttpPolicy,
) -> Result<(crate::core::safe_http::SafeClient, reqwest::Url), String> {
    use crate::core::safe_http::{self, ClientOptions, Redirects};
    let url = reqwest::Url::parse(url).map_err(|_| "The remote MCP URL is invalid".to_string())?;
    let client = safe_http::client(
        policy,
        ClientOptions::new(Redirects::SameOrigin).timeout(Duration::from_secs(10)),
    )
    .map_err(|_| "Could not initialize the MCP probe client".to_string())?;
    Ok((client, url))
}

fn mcp_probe_send_error(error: crate::core::safe_http::SendError, what: &str) -> String {
    if error.is_blocked() {
        error.to_string()
    } else {
        format!("Could not connect to the remote MCP {what}")
    }
}

async fn probe_mcp_sse(url: &str) -> Result<(), String> {
    probe_mcp_sse_with(url, crate::core::safe_http::SafeHttpPolicy::Configured).await
}

async fn probe_mcp_sse_with(
    url: &str,
    policy: crate::core::safe_http::SafeHttpPolicy,
) -> Result<(), String> {
    let (client, url) = mcp_probe_client(url, policy)?;
    let response = client
        .get(url)
        .header("accept", "text/event-stream")
        .send()
        .await
        .map_err(|e| mcp_probe_send_error(e, "SSE endpoint"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Remote MCP SSE endpoint rejected the connection (HTTP {})",
            response.status().as_u16()
        ));
    }
    let is_event_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    if !is_event_stream {
        return Err("Remote endpoint did not negotiate an MCP event stream".into());
    }
    Ok(())
}

async fn probe_mcp_streamable(url: &str) -> (Result<(), String>, Option<ToolsListing>) {
    probe_mcp_streamable_with(url, crate::core::safe_http::SafeHttpPolicy::Configured).await
}

/// The streamable handshake, then the server's `tools/list` answer in the
/// session the handshake opened (KT-2257).
async fn probe_mcp_streamable_with(
    url: &str,
    policy: crate::core::safe_http::SafeHttpPolicy,
) -> (Result<(), String>, Option<ToolsListing>) {
    let (client, url) = match mcp_probe_client(url, policy) {
        Ok(client) => client,
        Err(error) => return (Err(error), None),
    };
    let session = match mcp_streamable_initialize(&client, url.clone()).await {
        Ok(session) => session,
        Err(error) => return (Err(error), None),
    };
    let listing =
        super::security_scan::list_tools_streamable(&client, &url, session.as_deref()).await;
    (Ok(()), Some(listing))
}

/// Returns the session id the server opened, when it opened one.
async fn mcp_streamable_initialize(
    client: &crate::core::safe_http::SafeClient,
    url: reqwest::Url,
) -> Result<Option<String>, String> {
    let response = client
        .post(url)
        .header("accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "kronn-readiness-probe",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }))
        .send()
        .await
        .map_err(|e| mcp_probe_send_error(e, "endpoint"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Remote MCP initialize was rejected (HTTP {})",
            response.status().as_u16()
        ));
    }
    Ok(response
        .headers()
        .get("mcp-session-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= 512)
        .map(str::to_string))
}

/// POST /api/mcps/configs — create a new MCP config
/// server_id can be an existing DB server ID or a registry ID (auto-creates server)
pub async fn create_config(
    State(state): State<AppState>,
    Json(mut req): Json<CreateMcpConfigRequest>,
) -> Json<ApiResponse<McpConfigDisplay>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    let reg = registry::builtin_registry();

    // Custom API: materialize a fresh McpServer from the user-provided
    // payload, then rewrite the request so the normal config-creation path
    // sees a regular per-instance server id. The sentinel `"api-custom"`
    // id is never persisted; each Custom plugin gets a unique
    // `custom-{slug}-{nano}` server id so two instances of e.g. "Salesforce"
    // can coexist with different credentials.
    let custom_server = if req.server_id == registry::CUSTOM_API_SERVER_ID {
        let payload = match req.custom_spec.take() {
            Some(p) => p,
            None => {
                return Json(ApiResponse::err(
                    "custom_spec is required when server_id is 'api-custom'",
                ))
            }
        };
        if payload.name.trim().is_empty() {
            return Json(ApiResponse::err("Custom API requires a name"));
        }
        if payload.base_url.trim().is_empty() {
            return Json(ApiResponse::err("Custom API requires a base URL"));
        }
        if let Err(error) = validate_custom_payload(&payload) {
            return Json(ApiResponse::err(error));
        }
        let server = materialize_custom_server(&payload);
        // Merge derived env (from form fields) on top of any existing env
        // entries in the request — form fields win.
        for f in &payload.fields {
            if f.label.trim().is_empty() {
                continue;
            }
            let key = slug_env_key(&f.label);
            req.env.insert(key, f.value.clone());
        }
        req.server_id = server.id.clone();
        Some(server)
    } else {
        None
    };

    let result = state
        .db
        .with_conn(move |conn| {
            // Find server in DB, or create from registry, or materialize Custom
            let servers = db::mcps::list_servers(conn)?;
            let server = if let Some(custom) = custom_server.as_ref() {
                db::mcps::upsert_server(conn, custom)?;
                custom.clone()
            } else if let Some(s) = servers.iter().find(|s| s.id == req.server_id) {
                s.clone()
            } else if let Some(def) = reg.iter().find(|d| d.id == req.server_id) {
                // Auto-create server from registry
                let s = McpServer {
                    id: def.id.clone(),
                    name: def.name.clone(),
                    description: def.description.clone(),
                    transport: def.transport.clone(),
                    source: McpSource::Registry,
                    api_spec: def.api_spec.clone(),
                };
                db::mcps::upsert_server(conn, &s)?;
                s
            } else {
                return Err(anyhow::anyhow!(
                    "Server '{}' not found in DB or registry",
                    req.server_id
                ));
            };

            // Compute config hash for dedup
            let hash = db::mcps::compute_config_hash(&server, &req.env, req.args_override.as_ref());

            // Check if identical config exists
            if let Some(existing) = db::mcps::find_config_by_hash(conn, &hash)? {
                // Merge project_ids
                let mut all_pids: Vec<String> = existing.project_ids.clone();
                for pid in &req.project_ids {
                    if !all_pids.contains(pid) {
                        all_pids.push(pid.clone());
                    }
                }
                db::mcps::set_config_projects(conn, &existing.id, &all_pids)?;

                // Return updated display, flagged as a merge: the caller's
                // label, scope and CLI-exposure choice for this request were
                // NOT applied to the pre-existing config — only project
                // scope was merged above. Silently returning `existing` here
                // used to look identical to a fresh creation.
                let configs = db::mcps::list_configs_display(conn, None)?;
                let mut display = configs
                    .into_iter()
                    .find(|c| c.id == existing.id)
                    .ok_or_else(|| anyhow::anyhow!("Config disappeared"))?;
                display.merged_into_existing = Some(existing.id.clone());
                return Ok(display);
            }

            // Encrypt env
            let env_encrypted = db::mcps::encrypt_env(&req.env, &secret)
                .map_err(|e| anyhow::anyhow!("Encryption error: {}", e))?;

            let env_keys: Vec<String> = req.env.keys().cloned().collect();

            let config = McpConfig {
                id: Uuid::new_v4().to_string(),
                server_id: req.server_id,
                label: req.label,
                env_keys,
                env_encrypted,
                args_override: req.args_override,
                is_global: req.is_global,
                include_general: true,
                config_hash: hash,
                project_ids: req.project_ids,
                host_sync: req.host_sync,
            };

            db::mcps::insert_config(conn, &config)?;

            // Sync .mcp.json to disk for affected projects
            let mut sync_pids = config.project_ids.clone();
            if config.is_global {
                // Global config affects all projects
                if let Ok(projects) = db::projects::list_projects(conn) {
                    sync_pids = projects.iter().map(|p| p.id.clone()).collect();
                }
            }
            mcp_scanner::sync_affected_projects(conn, &sync_pids, &secret);

            let configs = db::mcps::list_configs_display(conn, None)?;
            let display = configs
                .into_iter()
                .find(|c| c.id == config.id)
                .ok_or_else(|| anyhow::anyhow!("Config disappeared after insert"))?;
            Ok(display)
        })
        .await;

    match result {
        Ok(display) => {
            // Trigger drift detection for affected audited projects
            let pids = if display.is_global {
                projects_for_global(&state).await
            } else {
                display.project_ids.clone()
            };
            trigger_mcp_drift(&state, pids);
            Json(ApiResponse::ok(display))
        }
        Err(e) => Json(ApiResponse::err(format!("{}", e))),
    }
}

/// Slugify a user-typed label into an `UPPER_SNAKE_CASE` env key.
/// Examples: "Bearer Token" → "BEARER_TOKEN", "Org ID" → "ORG_ID",
/// "x-api-key (header)" → "X_API_KEY_HEADER".
pub fn slug_env_key(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut prev_underscore = true; // skip leading underscores
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("FIELD");
    }
    out
}

/// Build an `McpServer` from the freeform `CustomApiPayload`. The id is a
/// unique `custom-{slug}-{nano}` so two instances of the same vendor with
/// different credentials don't collide. `source = Manual` to distinguish
/// from registry-sourced entries in the UI and analytics.
pub fn materialize_custom_server(payload: &CustomApiPayload) -> McpServer {
    let slug = name_slug(&payload.name);
    let nano: String = Uuid::new_v4().simple().to_string()[..8].to_string();
    let id = format!("custom-{}-{}", slug, nano);

    let config_keys: Vec<ApiConfigKey> = payload
        .fields
        .iter()
        .filter(|f| !f.label.trim().is_empty())
        .map(|f| ApiConfigKey {
            public: false,
            env_key: slug_env_key(&f.label),
            label: f.label.clone(),
            placeholder: String::new(),
            description: String::new(),
        })
        .collect();

    // 0.8.6 — endpoints land in ApiSpec.endpoints if the payload
    // declared any. Path is the only required field for a useful
    // entry; blank-path rows (likely a UI-form trailing-empty-row) are
    // silently dropped so the spec stays clean. Method defaults to GET
    // when blank — same forgiving stance as the form. Method casing is
    // normalized to UPPER for consistency in the registry view.
    let endpoints: Vec<ApiEndpoint> = payload
        .endpoints
        .iter()
        .filter(|e| !e.path.trim().is_empty())
        .map(|e| ApiEndpoint {
            path: e.path.trim().to_string(),
            method: {
                let m = e.method.trim();
                if m.is_empty() {
                    "GET".to_string()
                } else {
                    m.to_uppercase()
                }
            },
            description: e.description.trim().to_string(),
        })
        .collect();

    let api_spec = ApiSpec {
        base_url: payload.base_url.clone(),
        // 0.8.6 — propagate the user-declared auth scheme. Default
        // (ApiAuthKind::None) preserves pre-0.8.6 behaviour for any
        // back-compat payload that omits the field.
        auth: payload.auth.clone(),
        endpoints,
        docs_url: payload
            .docs_url
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        config_keys,
        default_headers: payload
            .default_headers
            .iter()
            .filter(|h| !h.name.trim().is_empty())
            .map(|h| ApiDefaultHeader {
                name: h.name.trim().to_string(),
                value: h.value.trim().to_string(),
            })
            .collect(),
        test_endpoint: payload
            .test_endpoint
            .as_ref()
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty()),
    };

    McpServer {
        id,
        name: payload.name.clone(),
        description: payload.description.clone(),
        transport: McpTransport::ApiOnly,
        source: McpSource::Manual,
        api_spec: Some(api_spec),
    }
}

/// CLI-backed credential providers execute a registry-declared local command
/// and are therefore never accepted from user-authored/imported plugin JSON.
fn validate_custom_auth(auth: &ApiAuthKind) -> Result<(), String> {
    if matches!(auth, ApiAuthKind::CliToken { .. }) {
        return Err("CLI token authentication is reserved for trusted built-in plugins".into());
    }
    Ok(())
}

/// Every check a user-authored or imported Custom API spec must pass.
pub fn validate_custom_payload(payload: &CustomApiPayload) -> Result<(), String> {
    validate_custom_auth(&payload.auth)?;
    validate_default_headers(payload)?;
    validate_test_endpoint(payload)
}

/// The test endpoint must be one of the plugin's declared `GET`s without
/// path parameters, so the "Test" button never changes anything remotely.
fn validate_test_endpoint(payload: &CustomApiPayload) -> Result<(), String> {
    let Some(path) = payload
        .test_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        return Ok(());
    };
    // An export placeholder (KT-1040) is checked once the import fills it.
    if crate::api::plugin_portability::is_export_placeholder(path) {
        return Ok(());
    }
    let declared: Vec<_> = payload
        .endpoints
        .iter()
        .filter(|e| e.path.trim() == path)
        .collect();
    if declared.is_empty() {
        return Err(format!(
            "Test endpoint `{path}` is not one of the declared endpoints"
        ));
    }
    if !declared.iter().any(|e| {
        ApiEndpoint {
            path: e.path.trim().to_string(),
            method: e.method.clone(),
            description: String::new(),
        }
        .is_testable()
    }) {
        return Err(format!(
            "Test endpoint `{path}` must be a GET without path parameters"
        ));
    }
    Ok(())
}

const MAX_DEFAULT_HEADERS: usize = 20;

/// Headers the broker owns: credentials come from the auth section, the
/// others are set by the HTTP client itself.
const RESERVED_DEFAULT_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
];

/// Header name the auth scheme itself injects, if any.
fn auth_header_name(auth: &ApiAuthKind) -> Option<String> {
    match auth {
        ApiAuthKind::ApiKeyHeader { header_name, .. } => Some(header_name.to_ascii_lowercase()),
        ApiAuthKind::TokenExchange {
            inject: TokenInjection::CustomHeader { name },
            ..
        }
        | ApiAuthKind::CliToken {
            inject: TokenInjection::CustomHeader { name },
            ..
        } => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

/// `${ENV.KEY}` references in a header value, keys upper-cased like the
/// runtime substitution does.
fn env_references(value: &str) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.to_ascii_lowercase().find("${env.") {
        let after = &rest[start + 6..];
        let end = after
            .find('}')
            .ok_or_else(|| format!("unclosed `${{ENV.…}}` reference in `{value}`"))?;
        let key = after[..end].trim();
        if key.is_empty() {
            return Err(format!("empty `${{ENV.}}` reference in `{value}`"));
        }
        keys.push(key.to_ascii_uppercase());
        rest = &after[end + 1..];
    }
    Ok(keys)
}

fn validate_default_headers(payload: &CustomApiPayload) -> Result<(), String> {
    let headers: Vec<_> = payload
        .default_headers
        .iter()
        .filter(|h| !(h.name.trim().is_empty() && h.value.trim().is_empty()))
        .collect();
    if headers.len() > MAX_DEFAULT_HEADERS {
        return Err(format!(
            "At most {MAX_DEFAULT_HEADERS} default headers can be declared"
        ));
    }
    let declared: std::collections::HashSet<String> = payload
        .fields
        .iter()
        .filter(|f| !f.label.trim().is_empty())
        .map(|f| slug_env_key(&f.label))
        .collect();
    let auth_header = auth_header_name(&payload.auth);
    let mut seen = std::collections::HashSet::new();
    for header in headers {
        let name = header.name.trim();
        let value = header.value.trim();
        if name.is_empty() {
            return Err(format!("Default header with value `{value}` has no name"));
        }
        // A name an export withheld (KT-1040) is checked once the import fills it.
        let withheld = crate::api::plugin_portability::is_export_placeholder(name);
        if !withheld && axum::http::HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(format!("`{name}` is not a valid HTTP header name"));
        }
        let lower = name.to_ascii_lowercase();
        if RESERVED_DEFAULT_HEADERS.contains(&lower.as_str()) {
            return Err(format!(
                "Header `{name}` is managed by Kronn: declare credentials in the authentication section"
            ));
        }
        if auth_header.as_deref() == Some(lower.as_str()) {
            return Err(format!(
                "Header `{name}` is already sent by the authentication scheme"
            ));
        }
        if !seen.insert(lower) {
            return Err(format!("Default header `{name}` is declared twice"));
        }
        if value.is_empty() {
            return Err(format!("Default header `{name}` has no value"));
        }
        let references = env_references(value).map_err(|e| format!("Header `{name}`: {e}"))?;
        // An export placeholder (KT-1040) is filled at import, not declared.
        if let Some(missing) = references.iter().find(|key| {
            !declared.contains(*key) && !crate::api::plugin_portability::placeholder_key(key)
        }) {
            return Err(format!(
                "Header `{name}` references `${{ENV.{missing}}}` but no field declares `{missing}`"
            ));
        }
        if axum::http::HeaderValue::from_str(value).is_err() {
            return Err(format!(
                "Header `{name}` contains characters not allowed in an HTTP header"
            ));
        }
        if references.is_empty() && crate::workflows::api_call_security::looks_like_secret_key(name)
        {
            return Err(format!(
                "Header `{name}` looks like a credential: store it in a field and use `${{ENV.KEY}}` as the value"
            ));
        }
    }
    Ok(())
}

/// Lower-snake-case slug for server-id construction. Mirrors the env-key
/// slugifier but keeps lowercase: "Salesforce Sales API" → "salesforce-sales-api".
pub fn name_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_dash = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("api");
    }
    out
}

/// Helper: get all project IDs (for global MCP changes)
async fn projects_for_global(state: &AppState) -> Vec<String> {
    state
        .db
        .with_conn(|conn| {
            Ok(crate::db::projects::list_projects(conn)?
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>())
        })
        .await
        .unwrap_or_default()
}

/// `PUT /api/mcps/custom/:server_id` — 0.8.6 — update a Custom API
/// plugin's spec (name, base_url, description, docs_url, fields,
/// endpoints) WITHOUT re-creating the plugin. Closes the UX gap where
/// users had to delete-and-recreate to fix a typo or add endpoints
/// surfaced after a doc fetch.
///
/// Critical invariants:
/// - `server_id` is preserved across the update. The slug is baked
///   into the id at creation (`custom-{slug}-{nano}`); renaming the
///   plugin must NOT mutate it, otherwise every `McpConfig.server_id`
///   referencing it and every workflow `ApiCall` step's
///   `api_plugin_slug` referencing it would break silently.
/// - `source` + `transport` are preserved from the existing row (no
///   weird "Manual → Registry" flips through the back door).
/// - Encrypted env stored per-config in `mcp_configs` is NOT touched
///   here. Effects:
///     * Add a field via this endpoint → existing configs are still
///       OK; the user opens "edit env" to fill the new key.
///     * Remove a field → orphan env entries persist in the
///       `mcp_configs` row but stop being surfaced (since the spec
///       no longer declares the key). Harmless; can be GC'd later.
/// - Endpoint deletion = endpoint disappears from `ApiSpec.endpoints`
///   → any existing workflow `ApiCall` step referencing it will fail
///   at run-time with the existing "endpoint not in allowlist"
///   diagnostic. Loud-and-clear failure, not silent corruption.
///
/// 0.8.6 (#60) — response wrapper that surfaces orphan env keys (slugs
/// that vanished from `api_spec.config_keys` but still exist in at
/// least one linked config's encrypted env). The frontend reads this
/// and offers a one-click cleanup so the user doesn't ship orphan
/// secrets to disk via the next host_sync pass.
#[derive(Debug, Clone, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct UpdateCustomSpecResponse {
    pub server: McpServer,
    /// Keys that were removed from the spec (or renamed) but still
    /// exist in at least one linked config's stored env. Sorted alpha
    /// for deterministic UI rendering. Empty when no rename / removal
    /// happened (most common case).
    pub orphan_env_keys: Vec<String>,
}

/// 0.8.6 (#60) — pure orphan diff: given the previous server spec, the
/// new payload, the list of configs to inspect, and the target server_id,
/// returns the sorted list of env keys that:
///   1. Existed in `prev.api_spec.config_keys` but no longer appear in
///      `payload.fields` (after slug normalisation), AND
///   2. Are still present in at least one of `configs[i].env_keys`
///      where `configs[i].server_id == server_id`.
///
/// Secret-safe by construction: only key NAMES are read; values stay
/// encrypted at the DB layer. Pure fn = unit-testable without a DB.
pub fn compute_orphan_env_keys(
    prev: &McpServer,
    payload: &CustomApiPayload,
    configs: &[McpConfigDisplay],
    server_id: &str,
) -> Vec<String> {
    let prev_slugs: std::collections::HashSet<String> = prev
        .api_spec
        .as_ref()
        .map(|s| s.config_keys.iter().map(|k| k.env_key.clone()).collect())
        .unwrap_or_default();
    let new_slugs: std::collections::HashSet<String> = payload
        .fields
        .iter()
        .filter(|f| !f.label.trim().is_empty())
        .map(|f| slug_env_key(&f.label))
        .collect();
    let removed: std::collections::HashSet<String> =
        prev_slugs.difference(&new_slugs).cloned().collect();
    if removed.is_empty() {
        return Vec::new();
    }
    let mut orphans: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for cfg in configs {
        if cfg.server_id != server_id {
            continue;
        }
        for key in &cfg.env_keys {
            if removed.contains(key) {
                orphans.insert(key.clone());
            }
        }
    }
    orphans.into_iter().collect()
}

pub async fn update_custom_spec(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
    strong: crate::api::strong_confirm::Strong,
    Json(payload): Json<CustomApiPayload>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    // KT-1496: a new base URL receives the stored credentials of this plugin.
    let lookup = server_id.clone();
    let stored_url = state
        .db
        .with_read_conn(move |conn| {
            Ok(db::mcps::list_servers(conn)?
                .into_iter()
                .find(|server| server.id == lookup)
                .and_then(|server| server.api_spec.map(|spec| spec.base_url)))
        })
        .await
        .unwrap_or(None);
    if stored_url
        .as_deref()
        .is_some_and(|url| !same_base_url(url, &payload.base_url))
    {
        if let Err(refused) = strong.require(&state).await {
            return refused;
        }
    }
    update_custom_spec_inner(state, server_id, payload)
        .await
        .into_response()
}

/// Whether two base URLs are the same destination for a credential.
fn same_base_url(a: &str, b: &str) -> bool {
    let canonical = |url: &str| url.trim().trim_end_matches('/').to_ascii_lowercase();
    canonical(a) == canonical(b)
}

async fn update_custom_spec_inner(
    state: AppState,
    server_id: String,
    payload: CustomApiPayload,
) -> Json<ApiResponse<UpdateCustomSpecResponse>> {
    // Hard prefix gate: only custom plugins are editable through this
    // route. Registry plugins (`api-*`, `mcp-*`) are immutable by
    // design — their spec is hard-coded in `core::registry`.
    if !server_id.starts_with("custom-") {
        return Json(ApiResponse::err(format!(
            "Server `{}` is not a Custom API plugin (id must start with `custom-`).",
            server_id
        )));
    }
    // Same field validation as the create path. Surfaces the error
    // before the DB round-trip.
    if payload.name.trim().is_empty() {
        return Json(ApiResponse::err("Custom API requires a name"));
    }
    if payload.base_url.trim().is_empty() {
        return Json(ApiResponse::err("Custom API requires a base URL"));
    }
    if let Err(error) = validate_custom_payload(&payload) {
        return Json(ApiResponse::err(error));
    }

    let result = state
        .db
        .with_conn(move |conn| -> anyhow::Result<UpdateCustomSpecResponse> {
            // Verify the server exists. We rely on `list_servers` since
            // there's no `get_server_by_id` helper today — N=registry+manual
            // count, ~20 max in practice, perfectly fine.
            let existing = db::mcps::list_servers(conn)?;
            let prev = existing
                .iter()
                .find(|s| s.id == server_id)
                .ok_or_else(|| anyhow::anyhow!("Custom plugin `{}` not found", server_id))?;

            // 0.8.6 (#60) — compute orphan env keys BEFORE upsert so we can
            // diff old vs new slugs. The mcp_configs rows for this server
            // may still carry encrypted values keyed by slugs that just got
            // renamed / removed from the spec.
            let configs_for_diff = db::mcps::list_configs_display(conn, None)?;
            let orphan_env_keys =
                compute_orphan_env_keys(prev, &payload, &configs_for_diff, &server_id);

            // Re-materialize the spec from the new payload, then force the
            // pre-existing id + source + transport so referential integrity
            // (configs, workflow steps) is preserved.
            let mut updated = materialize_custom_server(&payload);
            updated.id = server_id.clone();
            updated.source = prev.source.clone();
            updated.transport = prev.transport.clone();

            db::mcps::upsert_server(conn, &updated)?;

            Ok(UpdateCustomSpecResponse {
                server: updated,
                orphan_env_keys,
            })
        })
        .await;

    match result {
        Ok(resp) => Json(ApiResponse::ok(resp)),
        Err(e) => Json(ApiResponse::err(e.to_string())),
    }
}

/// 0.8.6 (#60) — `POST /api/mcps/custom/:server_id/cleanup-orphan-env`.
/// Removes the orphan env keys (those returned by the previous
/// `update_custom_spec` call) from every config of this server. Re-
/// encrypts the trimmed env and persists. Surfaces a count of removed
/// keys per config for the UI to confirm.
pub async fn cleanup_orphan_env(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
    Json(req): Json<CleanupOrphanEnvRequest>,
) -> Json<ApiResponse<CleanupOrphanEnvResponse>> {
    if !server_id.starts_with("custom-") {
        return Json(ApiResponse::err(format!(
            "Server `{}` is not a Custom API plugin.",
            server_id
        )));
    }
    if req.keys.is_empty() {
        return Json(ApiResponse::ok(CleanupOrphanEnvResponse {
            configs_updated: 0,
            total_keys_removed: 0,
        }));
    }
    let secret_opt = { state.config.read().await.encryption_secret.clone() };
    let Some(secret) = secret_opt else {
        return Json(ApiResponse::err("No encryption secret configured"));
    };
    let keys_to_remove: std::collections::HashSet<String> = req.keys.into_iter().collect();
    let keys_for_logging = keys_to_remove.clone();
    let server_id_for_closure = server_id.clone();

    let result = state
        .db
        .with_conn(move |conn| -> anyhow::Result<CleanupOrphanEnvResponse> {
            let configs = db::mcps::list_configs(conn)?;
            let mut configs_updated = 0usize;
            let mut total_keys_removed = 0usize;
            for cfg in configs {
                if cfg.server_id != server_id_for_closure {
                    continue;
                }
                let env = match db::mcps::decrypt_env(&cfg.env_encrypted, &secret) {
                    Ok(e) => e,
                    Err(e) => {
                        tracing::warn!("decrypt_env failed for config {}: {}", cfg.id, e);
                        continue;
                    }
                };
                let removed_here: Vec<String> = env
                    .keys()
                    .filter(|k| keys_to_remove.contains(k.as_str()))
                    .cloned()
                    .collect();
                if removed_here.is_empty() {
                    continue;
                }
                let trimmed: std::collections::HashMap<String, String> = env
                    .into_iter()
                    .filter(|(k, _)| !keys_to_remove.contains(k))
                    .collect();
                let new_encrypted = db::mcps::encrypt_env(&trimmed, &secret)
                    .map_err(|e| anyhow::anyhow!("encrypt_env: {e}"))?;
                let new_keys: Vec<String> = trimmed.keys().cloned().collect();
                db::mcps::update_config(
                    conn,
                    &cfg.id,
                    None,
                    Some(&new_encrypted),
                    Some(&new_keys),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                )?;
                total_keys_removed += removed_here.len();
                configs_updated += 1;
            }
            Ok(CleanupOrphanEnvResponse {
                configs_updated,
                total_keys_removed,
            })
        })
        .await;

    match result {
        Ok(resp) => {
            tracing::info!(
                "cleanup_orphan_env on server {}: removed {} keys from {} configs (keys: {:?})",
                server_id,
                resp.total_keys_removed,
                resp.configs_updated,
                keys_for_logging,
            );
            Json(ApiResponse::ok(resp))
        }
        Err(e) => Json(ApiResponse::err(e.to_string())),
    }
}

#[derive(Debug, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanupOrphanEnvRequest {
    pub keys: Vec<String>,
}

#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CleanupOrphanEnvResponse {
    pub configs_updated: usize,
    pub total_keys_removed: usize,
}

/// PUT /api/mcps/configs/:id — update config
pub async fn update_config(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
    Json(req): Json<UpdateMcpConfigRequest>,
) -> Json<ApiResponse<McpConfigDisplay>> {
    if let Some(pinned) = pin_only(&req) {
        // KT-1896 — a favourite changes nothing an agent or a project reads:
        // no host sync, no secret needed.
        let result = state
            .db
            .with_conn(move |conn| {
                if !db::mcps::set_config_pinned(conn, &config_id, pinned)? {
                    return Ok(None);
                }
                Ok(db::mcps::list_configs_display(conn, None)?
                    .into_iter()
                    .find(|config| config.id == config_id))
            })
            .await;
        return match result {
            Ok(Some(display)) => Json(ApiResponse::ok(display)),
            Ok(None) => Json(ApiResponse::err("Config not found")),
            Err(e) => Json(ApiResponse::err(format!("{}", e))),
        };
    }
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    let result = state
        .db
        .with_conn(move |conn| {
            // Get config before update to know old state
            let old_config = db::mcps::get_config(conn, &config_id)?
                .ok_or_else(|| anyhow::anyhow!("Config not found"))?;
            if let Some(preferred_interface) = req.preferred_interface {
                let server = db::mcps::list_servers(conn)?
                    .into_iter()
                    .find(|server| server.id == old_config.server_id)
                    .ok_or_else(|| anyhow::anyhow!("Server not found"))?;
                let available = registry::available_plugin_interfaces(&server);
                if !available.contains(&preferred_interface) {
                    return Err(anyhow::anyhow!(
                        "Interface '{}' is unavailable for this plugin",
                        db::mcps::plugin_interface_to_str(preferred_interface)
                    ));
                }
            }

            let (env_encrypted, env_keys, new_hash) = if let Some(ref env) = req.env {
                let encrypted = db::mcps::encrypt_env(env, &secret)
                    .map_err(|e| anyhow::anyhow!("Encryption error: {}", e))?;
                let keys: Vec<String> = env.keys().cloned().collect();

                // Recompute hash
                let servers = db::mcps::list_servers(conn)?;
                let server = servers
                    .iter()
                    .find(|s| s.id == old_config.server_id)
                    .ok_or_else(|| anyhow::anyhow!("Server not found"))?;
                let hash = db::mcps::compute_config_hash(
                    server,
                    env,
                    req.args_override
                        .as_ref()
                        .or(old_config.args_override.as_ref()),
                );

                (Some(encrypted), Some(keys), Some(hash))
            } else {
                (None, None, None)
            };

            if let Some(pinned) = req.pinned {
                db::mcps::set_config_pinned(conn, &config_id, pinned)?;
            }
            db::mcps::update_config(
                conn,
                &config_id,
                req.label.as_deref(),
                env_encrypted.as_deref(),
                env_keys.as_deref(),
                req.args_override.as_ref(),
                req.is_global,
                new_hash.as_deref(),
                req.include_general,
                req.host_sync.clone(),
                req.preferred_interface,
            )?;

            // Sync .mcp.json to disk — always sync all when secrets change
            let secrets_changed = req.env.is_some();
            let global_changed = req
                .is_global
                .map(|g| g != old_config.is_global)
                .unwrap_or(false);
            let new_global = req.is_global.unwrap_or(old_config.is_global);
            if secrets_changed || global_changed || new_global {
                // Secrets changed, global flag changed, or is global → sync all projects
                mcp_scanner::sync_all_projects(conn, &secret);
            } else {
                mcp_scanner::sync_affected_projects(conn, &old_config.project_ids, &secret);
            }

            let configs = db::mcps::list_configs_display(conn, None)?;
            configs
                .into_iter()
                .find(|c| c.id == config_id)
                .ok_or_else(|| anyhow::anyhow!("Config not found after update"))
        })
        .await;

    match result {
        Ok(display) => Json(ApiResponse::ok(display)),
        Err(e) => Json(ApiResponse::err(format!("{}", e))),
    }
}

/// The pin of a request that changes nothing else.
fn pin_only(req: &UpdateMcpConfigRequest) -> Option<bool> {
    let UpdateMcpConfigRequest {
        label,
        env,
        args_override,
        is_global,
        include_general,
        host_sync,
        preferred_interface,
        pinned,
    } = req;
    let nothing_else = label.is_none()
        && env.is_none()
        && args_override.is_none()
        && is_global.is_none()
        && include_general.is_none()
        && host_sync.is_none()
        && preferred_interface.is_none();
    pinned.filter(|_| nothing_else)
}

/// DELETE /api/mcps/configs/:id
pub async fn delete_config(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
) -> Json<ApiResponse<()>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    // Get affected project IDs before deleting
    let affected_pids = state
        .db
        .with_conn({
            let cid = config_id.clone();
            move |conn| {
                Ok(db::mcps::get_config(conn, &cid)?
                    .map(|c| {
                        if c.is_global {
                            crate::db::projects::list_projects(conn)
                                .ok()
                                .map(|ps| ps.into_iter().map(|p| p.id).collect::<Vec<_>>())
                                .unwrap_or_default()
                        } else {
                            c.project_ids
                        }
                    })
                    .unwrap_or_default())
            }
        })
        .await
        .unwrap_or_default();

    match state
        .db
        .with_conn(move |conn| {
            let config = db::mcps::get_config(conn, &config_id)?;
            let result = db::mcps::delete_config(conn, &config_id)?;

            if let Some(cfg) = config {
                if cfg.is_global {
                    mcp_scanner::sync_all_projects(conn, &secret);
                } else {
                    mcp_scanner::sync_affected_projects(conn, &cfg.project_ids, &secret);
                }
            }

            Ok(result)
        })
        .await
    {
        Ok(true) => {
            trigger_mcp_drift(&state, affected_pids);
            Json(ApiResponse::ok(()))
        }
        Ok(false) => Json(ApiResponse::err("Config not found")),
        Err(e) => Json(ApiResponse::err(format!("DB error: {}", e))),
    }
}

/// PUT /api/mcps/configs/:id/projects — set project linkages
pub async fn set_config_projects(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
    Json(req): Json<LinkMcpConfigRequest>,
) -> Json<ApiResponse<()>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    match state
        .db
        .with_conn(move |conn| {
            let old_config = db::mcps::get_config(conn, &config_id)?;
            let old_pids = old_config.map(|c| c.project_ids).unwrap_or_default();

            db::mcps::set_config_projects(conn, &config_id, &req.project_ids)?;

            let mut all_pids: Vec<String> = old_pids;
            for pid in &req.project_ids {
                if !all_pids.contains(pid) {
                    all_pids.push(pid.clone());
                }
            }
            mcp_scanner::sync_affected_projects(conn, &all_pids, &secret);

            Ok(all_pids)
        })
        .await
    {
        Ok(all_pids) => {
            trigger_mcp_drift(&state, all_pids);
            Json(ApiResponse::ok(()))
        }
        Err(e) => Json(ApiResponse::err(format!("DB error: {}", e))),
    }
}

/// POST /api/mcps/configs/:id/reveal — decrypt and reveal env secrets
pub async fn reveal_secrets(
    State(state): State<AppState>,
    Path(config_id): Path<String>,
) -> Json<ApiResponse<Vec<McpEnvEntry>>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    let result = state
        .db
        .with_conn(move |conn| {
            let config = db::mcps::get_config(conn, &config_id)?
                .ok_or_else(|| anyhow::anyhow!("Config not found"))?;

            let env = db::mcps::decrypt_env(&config.env_encrypted, &secret)
                .map_err(|e| anyhow::anyhow!("Decryption error: {}", e))?;

            let entries: Vec<McpEnvEntry> = env
                .into_iter()
                .map(|(k, v)| McpEnvEntry {
                    key: k,
                    masked_value: v,
                })
                .collect();
            Ok(entries)
        })
        .await;

    match result {
        Ok(entries) => Json(ApiResponse::ok(entries)),
        Err(e) => Json(ApiResponse::err(format!("{}", e))),
    }
}

/// POST /api/mcps/refresh — scan all projects for MCP configs, upsert to new system
pub async fn refresh(
    State(state): State<AppState>,
    Query(query): Query<RescanQuery>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    marker: crate::core::bridge_token::AgentMark,
) -> Json<ApiResponse<McpRescanReport>> {
    let for_agent = crate::core::bridge_token::agent_authored(&bridge, &marker);
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    let reg = registry::builtin_registry();
    let dry_run = query.dry_run;
    let scan_secret = secret.clone();

    let result = state
        .db
        .with_conn(move |conn| {
            // KT-829 — the whole scan runs inside one transaction so a
            // `dry_run` can compute every count below for real, then roll
            // back instead of committing. `unchecked_transaction` because
            // this closure is the sole owner of `conn` for its duration.
            let tx = conn.unchecked_transaction()?;

            // Migrate old detected:* servers to registry IDs where possible
            migrate_detected_to_registry(&tx, &reg)?;

            // Update registry servers' transport/description from current registry
            // (handles package renames, description changes, etc.)
            for def in &reg {
                let server = McpServer {
                    id: def.id.clone(),
                    name: def.name.clone(),
                    description: def.description.clone(),
                    transport: def.transport.clone(),
                    source: McpSource::Registry,
                    api_spec: def.api_spec.clone(),
                };
                // Only upsert if server already exists in DB
                let exists = db::mcps::list_servers(&tx)?.iter().any(|s| s.id == def.id);
                if exists {
                    db::mcps::upsert_server(&tx, &server)?;
                }
            }

            // Rehash existing configs to match updated server transports
            // (prevents duplicates when registry transport changes slightly)
            rehash_configs(&tx, &secret)?;

            let projects = db::projects::list_projects(&tx)?;

            // KT-829 — counts for the typed report. `configs_created`: a
            // brand-new row for a `.mcp.json` entry that matched nothing.
            // `configs_merged`: an existing config found by hash below and
            // linked to the newly-scanned project instead of being
            // duplicated. `configs_deleted` (further down) is dedup's own
            // count of literal duplicate rows it removed — a distinct event
            // from a merge, which never removes a row.
            let mut configs_created = 0usize;
            let mut configs_merged = 0usize;
            let mut projects_affected: std::collections::HashSet<String> =
                std::collections::HashSet::new();

            for project in &projects {
                let parsed = match mcp_scanner::read_mcp_json(&project.path) {
                    Some(p) => p,
                    None => continue,
                };

                for (name, entry) in &parsed.mcp_servers {
                    // Determine transport
                    let transport = if let Some(cmd) = &entry.command {
                        // SECURITY: a `.mcp.json` from an imported repo can declare ANY
                        // command (e.g. `bash -c '…'`). Kronn syncs this verbatim into
                        // every agent's MCP config and the agent will execute it. We
                        // can't safely block here without breaking custom in-house
                        // MCP servers, but we MUST surface untrusted commands so the
                        // user notices supply-chain risk in their logs.
                        if !is_well_known_mcp_command(cmd) {
                            tracing::warn!(
                                "MCP '{}' in project '{}' uses non-standard command '{}' — \
                             ensure this binary is trusted; .mcp.json from imported repos \
                             can introduce arbitrary code execution.",
                                name,
                                project.name,
                                cmd
                            );
                        }
                        McpTransport::Stdio {
                            command: cmd.clone(),
                            args: entry.args.clone().unwrap_or_default(),
                        }
                    } else if let Some(url) = &entry.url {
                        McpTransport::Sse { url: url.clone() }
                    } else {
                        continue;
                    };

                    // Try to match against registry by command+args
                    let registry_match = match_registry_entry(entry, &reg);

                    let (server_id, server_name, description, source, server_transport, api_spec) =
                        if let Some(def) = registry_match {
                            (
                                def.id.clone(),
                                def.name.clone(),
                                def.description.clone(),
                                McpSource::Registry,
                                def.transport.clone(),
                                def.api_spec.clone(),
                            )
                        } else {
                            let desc = if let Some(cmd) = &entry.command {
                                let args = entry.args.as_deref().unwrap_or(&[]);
                                let pkg = args
                                    .iter()
                                    .find(|a| !a.starts_with('-'))
                                    .map(|s| s.as_str())
                                    .unwrap_or("");
                                format!("{} {}", cmd, pkg).trim().to_string()
                            } else if let Some(url) = &entry.url {
                                url.clone()
                            } else {
                                name.to_string()
                            };
                            (
                                format!("detected:{}", name),
                                name.clone(),
                                desc,
                                McpSource::Detected,
                                transport.clone(),
                                None,
                            )
                        };

                    // A registry match keeps its spec: a hybrid plugin (GitHub,
                    // Atlassian) is in `.mcp.json` AND has a REST API. Only a
                    // `detected:*` server has none.
                    let server = McpServer {
                        id: server_id.clone(),
                        name: server_name,
                        description,
                        transport: server_transport,
                        source,
                        api_spec,
                    };
                    db::mcps::upsert_server(&tx, &server)?;

                    // Compute config hash
                    let hash = db::mcps::compute_config_hash(&server, &entry.env, None);

                    // Check if config with this hash already exists
                    if let Some(existing) = db::mcps::find_config_by_hash(&tx, &hash)? {
                        // Just link project if not already linked
                        if !existing.project_ids.contains(&project.id) {
                            db::mcps::link_config_project(&tx, &existing.id, &project.id)?;
                            configs_merged += 1;
                            projects_affected.insert(project.id.clone());
                        }
                    } else {
                        // Create new config
                        let env_encrypted = db::mcps::encrypt_env(&entry.env, &secret)
                            .map_err(|e| anyhow::anyhow!("Encrypt error: {}", e))?;
                        let env_keys: Vec<String> = entry.env.keys().cloned().collect();

                        let config = McpConfig {
                            id: Uuid::new_v4().to_string(),
                            server_id: server_id.clone(),
                            label: name.clone(),
                            env_keys,
                            env_encrypted,
                            args_override: None,
                            is_global: false,
                            include_general: true,
                            config_hash: hash,
                            project_ids: vec![project.id.clone()],
                            // Detected from this project's own `.mcp.json` —
                            // it is already scoped there. Writing it back out
                            // to a host CLI's global config file would be an
                            // exposure escalation the operator never asked
                            // for, so rescan never opts a config into sync.
                            host_sync: HostSyncMode::None,
                        };
                        db::mcps::insert_config(&tx, &config)?;
                        configs_created += 1;
                        projects_affected.insert(project.id.clone());
                    }
                }
            }

            // Deduplicate configs with the same hash (merge project linkages, keep oldest)
            let configs_deleted = dedup_configs(&tx)?;

            // Clean up orphan servers (no configs pointing to them)
            tx.execute_batch(
            "DELETE FROM mcp_servers WHERE id NOT IN (SELECT DISTINCT server_id FROM mcp_configs)"
        )?;

            // A dry run never touches the filesystem: writing `.mcp.json`
            // (or a host CLI's config file) is exactly the side effect the
            // preview exists to let the operator confirm before it happens.
            let projects_rewritten = if dry_run {
                None
            } else {
                mcp_scanner::sync_all_projects(&tx, &secret);
                let rewritten = db::projects::list_projects(&tx)?
                    .into_iter()
                    .filter(|project| {
                        matches!(
                            project
                                .mcp_sync_report
                                .as_ref()
                                .map(|report| &report.status),
                            Some(ProjectMcpSyncStatus::Written)
                        )
                    })
                    .count();
                Some(rewritten)
            };

            // Return updated overview
            let servers = db::mcps::list_servers(&tx)?;
            let configs = db::mcps::list_configs_display(&tx, None)?;
            let projects = db::projects::list_projects(&tx)?;
            let customized_contexts = build_customized_contexts(&configs, &projects);
            let incompatibilities = mcp_scanner::get_incompatibilities(&servers);

            let raw_configs = db::mcps::list_configs(&tx)?;
            let server_map: std::collections::HashMap<String, &crate::models::McpServer> =
                servers.iter().map(|s| (s.id.clone(), s)).collect();
            let incomplete_configs =
                mcp_scanner::find_incomplete_configs(&raw_configs, &server_map, &secret);

            let access_policies = db::api_access_policies::list(&tx)?;
            // The scan itself runs once the transaction is closed (below).
            let stored_tools = db::mcp_tools_pins::list(&tx)?;
            let overview = McpOverview {
                servers,
                configs,
                customized_contexts,
                incompatibilities,
                incomplete_configs,
                access_policies,
                security: Vec::new(),
            };

            if dry_run {
                // Explicit rollback rather than relying on drop: makes the
                // "nothing was written" guarantee visible at the call site.
                tx.rollback()?;
            } else {
                tx.commit()?;
            }

            Ok((
                McpRescanReport {
                    dry_run,
                    configs_created,
                    configs_merged,
                    configs_deleted,
                    projects_affected: projects_affected.len(),
                    projects_rewritten,
                    overview,
                },
                stored_tools,
                raw_configs,
            ))
        })
        .await;

    let (mut data, stored_tools, raw_configs) = match result {
        Ok(parts) => parts,
        Err(e) => return Json(ApiResponse::err(format!("{}", e))),
    };
    // Decrypting and scanning launch settings is slow: never under the write connection.
    let servers = data.overview.servers.clone();
    match tokio::task::spawn_blocking(move || {
        super::security_scan::statuses_from(
            &stored_tools,
            &servers,
            &raw_configs,
            Some(&scan_secret),
        )
    })
    .await
    {
        Ok(mut security) => {
            if for_agent {
                for status in &mut security {
                    super::security_scan::withhold_for_agent(status);
                }
            }
            data.overview.security = security
        }
        Err(_) => return Json(ApiResponse::err("the security scan did not finish")),
    }
    Json(ApiResponse::ok(data))
}

/// KT-829 — bounded concurrency for `POST /api/mcps/test-all`. Each probe
/// itself already spawns processes / makes an HTTP call with its own
/// timeout; this just caps how many run at once so testing a large plugin
/// list doesn't fork dozens of CLIs simultaneously.
const TEST_ALL_CONCURRENCY: usize = 4;

/// POST /api/mcps/configs/{id}/check-token — probe one connection's token now
/// (KT-1692), unless it was probed a moment ago (`rate_limited`).
pub async fn check_token(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<McpTokenCheckResult>> {
    match crate::core::token_checks::check_connection(&state, &id).await {
        Ok(result) => Json(ApiResponse::ok(result)),
        Err(error) => Json(ApiResponse::err(error.to_string())),
    }
}

/// POST /api/mcps/check-tokens — "Check all" (KT-1692): probe every connection
/// that has a test endpoint.
pub async fn check_all_tokens(
    State(state): State<AppState>,
) -> Json<ApiResponse<McpTokenCheckAllResponse>> {
    match crate::core::token_checks::check_all(&state).await {
        Ok(results) => Json(ApiResponse::ok(McpTokenCheckAllResponse { results })),
        Err(error) => Json(ApiResponse::err(error.to_string())),
    }
}

/// POST /api/mcps/test-all — probe every visible config, per access, with a
/// bounded concurrency. Persists the same way a single `probe_config` call
/// does, so the list view reflects this run immediately afterwards.
pub async fn test_all_configs(
    State(state): State<AppState>,
) -> Json<ApiResponse<McpTestAllResponse>> {
    let secret = match state.config.read().await.encryption_secret.clone() {
        Some(secret) => secret,
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };

    let targets = state
        .db
        .with_conn(move |conn| {
            let configs = db::mcps::list_configs(conn)?;
            let servers = db::mcps::list_servers(conn)?;
            let server_map: std::collections::HashMap<String, McpServer> =
                servers.into_iter().map(|s| (s.id.clone(), s)).collect();
            let roots = cli_probe_roots(conn)?;

            let mut targets = Vec::with_capacity(configs.len());
            for config in configs {
                let Some(server) = server_map.get(&config.server_id).cloned() else {
                    continue; // orphaned config — no server row to probe against
                };
                let env = db::mcps::decrypt_env(&config.env_encrypted, &secret).unwrap_or_default();
                let preference = db::mcps::get_config_preference(conn, &config.id)?;
                targets.push((server, config, env, preference));
            }
            Ok::<_, anyhow::Error>((targets, roots))
        })
        .await;

    let (targets, roots) = match targets {
        Ok(t) => t,
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };

    let semaphore = Arc::new(Semaphore::new(TEST_ALL_CONCURRENCY));
    let mut handles = Vec::with_capacity(targets.len());
    for (server, config, env, preference) in targets {
        let state = state.clone();
        let roots = roots.clone();
        let semaphore = semaphore.clone();
        handles.push(tokio::spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let probe = probe_plugin(&state, &server, &config, &env, preference, &roots).await;
            persist_probe_checks(&state, &config.id, &probe.checks).await;
            McpConfigProbeResult {
                config_id: config.id,
                probe,
            }
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(result) = handle.await {
            results.push(result);
        }
    }
    Json(ApiResponse::ok(McpTestAllResponse { results }))
}

// ─── MCP Context Files ──────────────────────────────────────────────────────

/// GET /api/mcps/context/:project_id — list MCP context files for a project
pub async fn list_contexts(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Json<ApiResponse<Vec<McpContextEntry>>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let project = db::projects::get_project(conn, &project_id)?
                .ok_or_else(|| anyhow::anyhow!("Project not found"))?;
            let files = mcp_scanner::list_mcp_context_files(&project.path);
            let entries: Vec<McpContextEntry> = files
                .into_iter()
                .map(|(slug, label)| {
                    let content =
                        mcp_scanner::read_mcp_context(&project.path, &slug).unwrap_or_default();
                    McpContextEntry {
                        slug,
                        label,
                        content,
                    }
                })
                .collect();
            Ok(entries)
        })
        .await;

    match result {
        Ok(entries) => Json(ApiResponse::ok(entries)),
        Err(e) => Json(ApiResponse::err(format!("{}", e))),
    }
}

/// GET /api/mcps/context/:project_id/:slug — read a single MCP context file
pub async fn get_context(
    State(state): State<AppState>,
    Path((project_id, slug)): Path<(String, String)>,
) -> Json<ApiResponse<McpContextEntry>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let project = db::projects::get_project(conn, &project_id)?
                .ok_or_else(|| anyhow::anyhow!("Project not found"))?;
            let content = mcp_scanner::read_mcp_context(&project.path, &slug)
                .ok_or_else(|| anyhow::anyhow!("Context file not found"))?;
            Ok(McpContextEntry {
                slug: slug.clone(),
                label: slug.replace('-', " "),
                content,
            })
        })
        .await;

    match result {
        Ok(entry) => Json(ApiResponse::ok(entry)),
        Err(e) => Json(ApiResponse::err(format!("{}", e))),
    }
}

/// GET /api/mcps/host-discovery — scan host config files for MCPs declared
/// outside Kronn. Read-only: no DB writes, no file mutations.
///
/// Returns entries from `~/.claude.json`, `~/.gemini/settings.json`,
/// `~/.codex/config.toml`, `~/.copilot/mcp-config.json` with ownership
/// classification (`NotManaged` / `ManagedByMarker` / `ManagedByHash`).
pub async fn host_discovery(
    State(state): State<AppState>,
) -> Json<ApiResponse<Vec<crate::core::host_mcp_discovery::DiscoveredHostMcp>>> {
    let result = state
        .db
        .with_conn(move |conn| Ok(crate::core::host_mcp_discovery::scan_all_host_mcps(conn)))
        .await;

    match result {
        Ok(entries) => Json(ApiResponse::ok(entries)),
        Err(e) => Json(ApiResponse::err(format!("Host discovery failed: {}", e))),
    }
}

#[derive(Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct AdoptHostMcpRequest {
    /// Source file as reported by host_discovery (e.g. "/home/user/.claude.json").
    pub source_file: String,
    /// Scope from host_discovery so we can disambiguate the same MCP name
    /// living in multiple Claude scopes (user vs local-per-project).
    pub scope: crate::core::host_mcp_discovery::HostScope,
    /// Entry name as it appears in the host file.
    pub name: String,
}

/// POST /api/mcps/host-discovery/adopt — register a host-declared MCP into
/// the Kronn registry. Read+write on DB, **never touches the host file**.
///
/// Behaviour:
/// - Re-scans the host file to find the entry (avoids stale-cache issues
///   if the user edited their file between `GET host-discovery` and clicking
///   "Adopt").
/// - Matches against the builtin registry by command+args; falls back to
///   `McpSource::HostImported` with a synthetic `host_imported:<name>` id.
/// - Creates an `McpConfig` with `host_sync = GlobalOnly` (since the entry
///   came from a global host file, the user clearly wants it to remain so)
///   and `is_global = false` + `project_ids = []` (user opts in per-project
///   later via the existing UI).
/// - Idempotent: if a config with the same hash already exists, returns it
///   instead of duplicating.
pub async fn adopt_host_mcp(
    State(state): State<AppState>,
    Json(req): Json<AdoptHostMcpRequest>,
) -> Json<ApiResponse<McpConfigDisplay>> {
    let config_read = state.config.read().await;
    let secret = match &config_read.encryption_secret {
        Some(s) => s.clone(),
        None => return Json(ApiResponse::err("No encryption secret configured")),
    };
    drop(config_read);

    let result = state
        .db
        .with_conn(move |conn| {
            // Re-scan host to find the entry — never trust the request's
            // payload to declare the env, hash, etc. (defence in depth: a
            // malicious request could otherwise inject arbitrary env values).
            let discovered = crate::core::host_mcp_discovery::scan_all_host_mcps(conn);
            let entry = discovered
                .iter()
                .find(|d| {
                    d.source_file == req.source_file && d.scope == req.scope && d.name == req.name
                })
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Entry '{}' not found in {} — re-scan and retry",
                        req.name,
                        req.source_file
                    )
                })?;

            // Re-read the env values from the host file. The discovery struct
            // intentionally does not expose env values, so we re-parse here.
            let env_values = read_host_entry_env(&req.source_file, &req.scope, &req.name)?;

            // Match against builtin registry. The matching rule is the same as
            // the existing `.mcp.json` detection path (`refresh` endpoint):
            // command+args identity for stdio, url for SSE/Streamable.
            let reg = registry::builtin_registry();
            let registry_match = match_registry_by_transport(&entry.transport, &reg);

            // Build the McpServer (registry hit reuses existing id; miss creates
            // a new "host_imported:<name>" id).
            let server = match registry_match {
                Some(def) => McpServer {
                    id: def.id.clone(),
                    name: def.name.clone(),
                    description: def.description.clone(),
                    transport: def.transport.clone(),
                    source: McpSource::Registry,
                    api_spec: def.api_spec.clone(),
                },
                None => McpServer {
                    id: format!("host_imported:{}", req.name),
                    name: req.name.clone(),
                    description: format!("Adopted from {}", req.source_file),
                    transport: entry.transport.clone(),
                    source: McpSource::HostImported,
                    api_spec: None,
                },
            };
            db::mcps::upsert_server(conn, &server)?;

            // Compute hash + dedup
            let hash = db::mcps::compute_config_hash(&server, &env_values, None);
            if let Some(existing) = db::mcps::find_config_by_hash(conn, &hash)? {
                // Already adopted — return the existing display row idempotently.
                let configs = db::mcps::list_configs_display(conn, None)?;
                return configs
                    .into_iter()
                    .find(|c| c.id == existing.id)
                    .ok_or_else(|| anyhow::anyhow!("Existing config disappeared"));
            }

            // Encrypt env + insert
            let env_encrypted = db::mcps::encrypt_env(&env_values, &secret)
                .map_err(|e| anyhow::anyhow!("Encrypt: {}", e))?;
            let env_keys: Vec<String> = env_values.keys().cloned().collect();

            let new_config = McpConfig {
                id: Uuid::new_v4().to_string(),
                server_id: server.id.clone(),
                label: req.name.clone(),
                env_keys,
                env_encrypted,
                args_override: None,
                is_global: false,
                include_general: true,
                config_hash: hash,
                project_ids: vec![],
                host_sync: HostSyncMode::GlobalOnly,
            };
            db::mcps::insert_config(conn, &new_config)?;

            let configs = db::mcps::list_configs_display(conn, None)?;
            configs
                .into_iter()
                .find(|c| c.id == new_config.id)
                .ok_or_else(|| anyhow::anyhow!("Inserted config not found in display list"))
        })
        .await;

    match result {
        Ok(display) => Json(ApiResponse::ok(display)),
        Err(e) => Json(ApiResponse::err(format!("Adopt failed: {}", e))),
    }
}

/// Read env values for a single entry from the host file. Phase 2 only —
/// once Phase 3's outbound sync ships, we'll factor this through the trait.
fn read_host_entry_env(
    source_file: &str,
    scope: &crate::core::host_mcp_discovery::HostScope,
    name: &str,
) -> anyhow::Result<std::collections::HashMap<String, String>> {
    use crate::core::host_mcp_discovery::HostScope;
    let raw = std::fs::read_to_string(source_file)
        .map_err(|e| anyhow::anyhow!("Read {}: {}", source_file, e))?;

    match scope {
        HostScope::ClaudeUser | HostScope::Gemini | HostScope::Copilot => {
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            let entry = v
                .get("mcpServers")
                .and_then(|o| o.get(name))
                .ok_or_else(|| anyhow::anyhow!("Entry '{}' not found", name))?;
            extract_env_from_json(entry)
        }
        HostScope::ClaudeLocal { project_path } => {
            let v: serde_json::Value = serde_json::from_str(&raw)?;
            let entry = v
                .get("projects")
                .and_then(|p| p.get(project_path))
                .and_then(|o| o.get("mcpServers"))
                .and_then(|o| o.get(name))
                .ok_or_else(|| {
                    anyhow::anyhow!("Entry '{}' not found in projects[{}]", name, project_path)
                })?;
            extract_env_from_json(entry)
        }
        HostScope::Codex => {
            // toml 1.x: parse Document into Table directly.
            // Not `?`: a toml error's Display prints the offending source line
            // (an env token), and this error reaches the API response.
            let v: toml::Table = raw.parse().map_err(|e: toml::de::Error| {
                anyhow::anyhow!(
                    "Cannot parse {}: {}",
                    source_file,
                    crate::core::redact::toml_error_summary(&raw, &e)
                )
            })?;
            let entry = v
                .get("mcp_servers")
                .and_then(|o| o.get(name))
                .and_then(|v| v.as_table())
                .ok_or_else(|| anyhow::anyhow!("Entry '{}' not found", name))?;
            let mut env = std::collections::HashMap::new();
            if let Some(t) = entry.get("env").and_then(|v| v.as_table()) {
                for (k, v) in t {
                    if let Some(s) = v.as_str() {
                        env.insert(k.clone(), s.to_string());
                    }
                }
            }
            Ok(env)
        }
    }
}

fn extract_env_from_json(
    entry: &serde_json::Value,
) -> anyhow::Result<std::collections::HashMap<String, String>> {
    let mut env = std::collections::HashMap::new();
    if let Some(obj) = entry.get("env").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                env.insert(k.clone(), s.to_string());
            }
        }
    }
    Ok(env)
}

/// Match a discovered transport against the builtin registry by structural
/// equality (command+args for stdio, url for remote). Pulled out so both
/// the existing `refresh` flow and the new `adopt` flow share a single
/// matching policy.
fn match_registry_by_transport<'a>(
    transport: &McpTransport,
    reg: &'a [McpDefinition],
) -> Option<&'a McpDefinition> {
    reg.iter().find(|def| match (&def.transport, transport) {
        (
            McpTransport::Stdio {
                command: c1,
                args: a1,
            },
            McpTransport::Stdio {
                command: c2,
                args: a2,
            },
        ) => c1 == c2 && a1 == a2,
        (McpTransport::Sse { url: u1 }, McpTransport::Sse { url: u2 }) => u1 == u2,
        (McpTransport::Streamable { url: u1 }, McpTransport::Streamable { url: u2 }) => u1 == u2,
        _ => false,
    })
}

/// PUT /api/mcps/context/:project_id/:slug — update a MCP context file
pub async fn update_context(
    State(state): State<AppState>,
    Path((project_id, slug)): Path<(String, String)>,
    Json(req): Json<UpdateMcpContextRequest>,
) -> Json<ApiResponse<()>> {
    let result = state
        .db
        .with_conn(move |conn| {
            let project = db::projects::get_project(conn, &project_id)?
                .ok_or_else(|| anyhow::anyhow!("Project not found"))?;
            mcp_scanner::write_mcp_context(&project.path, &slug, &req.content)
                .map_err(|e| anyhow::anyhow!(e))?;
            Ok(())
        })
        .await;

    match result {
        Ok(()) => Json(ApiResponse::ok(())),
        Err(e) => Json(ApiResponse::err(format!("{}", e))),
    }
}

/// Build the `customized_contexts` list: "slug:projectId" pairs where the context
/// file has been customized (not the default template).
fn build_customized_contexts(
    configs: &[McpConfigDisplay],
    projects: &[crate::models::Project],
) -> Vec<String> {
    let mut result = Vec::new();
    for cfg in configs {
        let slug = mcp_scanner::slugify_label(&cfg.label);
        let project_ids: Vec<&str> = if cfg.is_global {
            projects.iter().map(|p| p.id.as_str()).collect()
        } else {
            cfg.project_ids.iter().map(|s| s.as_str()).collect()
        };
        for pid in project_ids {
            if let Some(project) = projects.iter().find(|p| p.id == pid) {
                if let Some(content) = mcp_scanner::read_mcp_context(&project.path, &slug) {
                    if !mcp_scanner::is_default_mcp_context(&content) {
                        result.push(format!("{}:{}", slug, pid));
                    }
                }
            }
        }
    }
    result
}

/// Merge duplicate configs — deduplicates by config_hash AND by label+server_id
/// (catches detected:X vs mcp-X pointing to the same MCP).
/// Keeps the first (or the registry-backed one), merges project linkages, deletes the rest.
/// Returns how many duplicate rows were removed — the rescan report's
/// `configs_deleted` count.
fn dedup_configs(conn: &Connection) -> anyhow::Result<usize> {
    let configs = db::mcps::list_configs(conn)?;
    let mut to_delete: Vec<(String, String)> = vec![]; // (dup_id, keeper_id)

    // Pass 1: same config_hash → exact duplicates
    {
        let mut seen: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for config in &configs {
            if let Some(keeper_id) = seen.get(&config.config_hash) {
                to_delete.push((config.id.clone(), keeper_id.clone()));
            } else {
                seen.insert(config.config_hash.clone(), config.id.clone());
            }
        }
    }

    // Pass 2: same label (case-insensitive) + same server_id → duplicates.
    // Covers: detected:X vs mcp-X (prefer registry), both detected (keep first),
    // and both registry with same server_id (keep first — happens after migration).
    {
        // Key: (lowercase_label, server_id) → keeper config_id
        let mut seen: std::collections::HashMap<(String, String), String> =
            std::collections::HashMap::new();
        let already_deleted: std::collections::HashSet<String> =
            to_delete.iter().map(|(d, _)| d.clone()).collect();

        for config in &configs {
            if already_deleted.contains(&config.id) {
                continue;
            }
            let key = (config.label.to_lowercase(), config.server_id.clone());
            if let Some(keeper_id) = seen.get(&key) {
                to_delete.push((config.id.clone(), keeper_id.clone()));
            } else {
                seen.insert(key, config.id.clone());
            }
        }

        // Also merge detected:X into registry when label matches
        let already_deleted: std::collections::HashSet<String> =
            to_delete.iter().map(|(d, _)| d.clone()).collect();
        let mut label_to_registry: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();

        for config in &configs {
            if already_deleted.contains(&config.id) {
                continue;
            }
            if !config.server_id.starts_with("detected:") {
                label_to_registry
                    .entry(config.label.to_lowercase())
                    .or_insert_with(|| config.id.clone());
            }
        }
        for config in &configs {
            if already_deleted.contains(&config.id) {
                continue;
            }
            if config.server_id.starts_with("detected:") {
                if let Some(keeper_id) = label_to_registry.get(&config.label.to_lowercase()) {
                    to_delete.push((config.id.clone(), keeper_id.clone()));
                }
            }
        }
    }

    for (dup_id, keeper_id) in &to_delete {
        let dup = match configs.iter().find(|c| c.id == *dup_id) {
            Some(d) => d,
            None => continue, // already processed
        };
        for pid in &dup.project_ids {
            db::mcps::link_config_project(conn, keeper_id, pid)?;
        }
        if dup.is_global {
            conn.execute(
                "UPDATE mcp_configs SET is_global = 1 WHERE id = ?1",
                params![keeper_id],
            )?;
        }
        if dup.include_general {
            conn.execute(
                "UPDATE mcp_configs SET include_general = 1 WHERE id = ?1",
                params![keeper_id],
            )?;
        }
        db::mcps::delete_config(conn, dup_id)?;
        tracing::info!("Deduped MCP config {} (merged into {})", dup_id, keeper_id);
    }

    Ok(to_delete.len())
}

/// Recalculate config hashes using current server transports.
/// This prevents hash drift when registry transports are updated.
fn rehash_configs(conn: &Connection, secret: &str) -> anyhow::Result<()> {
    let servers = db::mcps::list_servers(conn)?;
    let configs = db::mcps::list_configs(conn)?;

    let server_map: std::collections::HashMap<String, &McpServer> =
        servers.iter().map(|s| (s.id.clone(), s)).collect();

    for config in &configs {
        let server = match server_map.get(&config.server_id) {
            Some(s) => s,
            None => continue,
        };

        let env = db::mcps::decrypt_env(&config.env_encrypted, secret).unwrap_or_default();
        let new_hash = db::mcps::compute_config_hash(server, &env, config.args_override.as_ref());

        if new_hash != config.config_hash {
            conn.execute(
                "UPDATE mcp_configs SET config_hash = ?1 WHERE id = ?2",
                params![new_hash, config.id],
            )?;
        }
    }

    Ok(())
}

/// Match a detected .mcp.json entry against the built-in registry.
/// Compares command + package name (first non-flag arg) to find the registry entry.
/// Also checks `alt_packages` so that entries using a different runtime
/// (e.g. npm `fastly-mcp-server` vs Go binary `fastly-mcp`) still match.
fn match_registry_entry<'a>(
    entry: &mcp_scanner::McpServerEntry,
    reg: &'a [McpDefinition],
) -> Option<&'a McpDefinition> {
    let cmd = entry.command.as_deref()?;
    let args = entry.args.as_deref().unwrap_or(&[]);
    // First non-flag arg is typically the package name
    let pkg = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| s.as_str());

    reg.iter().find(|def| {
        // 1. Check alt_packages: if the detected package matches any alt name,
        //    this is the same MCP regardless of runtime (npx vs binary vs uvx).
        if let Some(detected_pkg) = pkg {
            let stripped = strip_version(detected_pkg);
            if def
                .alt_packages
                .iter()
                .any(|alt| stripped == alt.as_str() || strip_version(alt) == stripped)
            {
                return true;
            }
        }

        // 2. Standard match: same command + matching package name
        if let McpTransport::Stdio {
            command: ref reg_cmd,
            args: ref reg_args,
        } = def.transport
        {
            if reg_cmd != cmd {
                return false;
            }
            let detected_pkg = match pkg {
                Some(p) => p,
                None => return reg_args.is_empty(), // both have no args
            };
            let reg_pkg = reg_args
                .iter()
                .find(|a| !a.starts_with('-'))
                .map(|s| s.as_str())
                .unwrap_or("");
            !reg_pkg.is_empty()
                && (detected_pkg == reg_pkg
                    || detected_pkg.starts_with(&format!("{}@", reg_pkg))
                    || reg_pkg.starts_with(&format!("{}@", detected_pkg))
                    || strip_version(detected_pkg) == strip_version(reg_pkg))
        } else if let McpTransport::Sse { url: ref reg_url } = def.transport {
            entry.url.as_deref() == Some(reg_url.as_str())
        } else {
            false
        }
    })
}

/// Strip @version suffix from a package name for comparison
fn strip_version(pkg: &str) -> &str {
    // Handle scoped packages like @upstash/context7-mcp@latest
    if let Some(at_pos) = pkg.rfind('@') {
        // Don't strip the scope @ (e.g. @upstash/...)
        if at_pos > 0 {
            return &pkg[..at_pos];
        }
    }
    pkg
}

/// Returns true if `command` is a well-known MCP launcher (npx, uvx, python, …).
/// Anything else is allowed but logged as a supply-chain warning so the user
/// notices when an imported `.mcp.json` declares an unusual binary.
///
/// Strips a directory path so absolute commands like `/usr/bin/python3` still
/// match `python3`. Handles both Unix (`/`) and Windows (`\`) separators
/// because the .mcp.json may have been authored on the other platform.
fn is_well_known_mcp_command(cmd: &str) -> bool {
    // Manually find the last path separator — `Path::file_name` only knows
    // about the host OS separator, so on Linux it can't extract the basename
    // from "C:\\Program Files\\nodejs\\node.exe".
    let basename_start = cmd.rfind(['/', '\\']).map(|i| i + 1).unwrap_or(0);
    let basename = &cmd[basename_start..];
    let basename = basename
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .trim_end_matches(".bat")
        .trim_end_matches(".ps1");

    matches!(
        basename,
        "npx"
            | "node"
            | "uvx"
            | "uv"
            | "python"
            | "python3"
            | "python3.10"
            | "python3.11"
            | "python3.12"
            | "python3.13"
            | "pipx"
            | "deno"
            | "bun"
            | "bunx"
            | "docker"
            | "podman"
    )
}

#[cfg(all(test, feature = "full-tests"))]
mod adopt_tests {
    use super::*;
    use crate::core::host_mcp_discovery::HostScope;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn read_env_from_claude_user_scope() {
        let tmp = TempDir::new().unwrap();
        let claude = tmp.path().join(".claude.json");
        fs::write(
            &claude,
            r#"{
            "mcpServers": {
                "linear": {
                    "command": "npx",
                    "env": { "LINEAR_API_KEY": "secret-value", "LINEAR_TEAM": "kronn" }
                }
            }
        }"#,
        )
        .unwrap();

        let env = read_host_entry_env(claude.to_str().unwrap(), &HostScope::ClaudeUser, "linear")
            .unwrap();
        assert_eq!(env.get("LINEAR_API_KEY"), Some(&"secret-value".to_string()));
        assert_eq!(env.get("LINEAR_TEAM"), Some(&"kronn".to_string()));
    }

    #[test]
    fn read_env_from_claude_local_scope() {
        let tmp = TempDir::new().unwrap();
        let claude = tmp.path().join(".claude.json");
        fs::write(
            &claude,
            r#"{
            "projects": {
                "/my/repo": {
                    "mcpServers": {
                        "github": {
                            "command": "uvx",
                            "env": { "GITHUB_TOKEN": "ghp_xxx" }
                        }
                    }
                }
            }
        }"#,
        )
        .unwrap();

        let env = read_host_entry_env(
            claude.to_str().unwrap(),
            &HostScope::ClaudeLocal {
                project_path: "/my/repo".into(),
            },
            "github",
        )
        .unwrap();
        assert_eq!(env.get("GITHUB_TOKEN"), Some(&"ghp_xxx".to_string()));
    }

    #[test]
    fn read_env_from_codex_toml() {
        let tmp = TempDir::new().unwrap();
        let codex = tmp.path().join("config.toml");
        fs::write(
            &codex,
            r#"
[mcp_servers.atlassian]
command = "uvx"
[mcp_servers.atlassian.env]
ATL_TOKEN = "tok-1"
ATL_USER = "alice"
"#,
        )
        .unwrap();

        let env =
            read_host_entry_env(codex.to_str().unwrap(), &HostScope::Codex, "atlassian").unwrap();
        assert_eq!(env.get("ATL_TOKEN"), Some(&"tok-1".to_string()));
        assert_eq!(env.get("ATL_USER"), Some(&"alice".to_string()));
    }

    /// KT-1528 — a half-written ~/.codex/config.toml: the adopt error reaches the
    /// API response, so it must say where the file is broken, not print the
    /// offending line (an env token).
    #[test]
    fn an_unreadable_codex_toml_error_never_echoes_its_env_tokens() {
        let tmp = TempDir::new().unwrap();
        let codex = tmp.path().join("config.toml");
        for broken in [
            "[mcp_servers.gh.env]\nGITHUB_TOKEN = \"ghp_secret\n",
            "[mcp_servers.gh.env]\nGITHUB_TOKEN = \"ghp_secret\" x\n",
        ] {
            fs::write(&codex, broken).unwrap();
            let error =
                read_host_entry_env(codex.to_str().unwrap(), &HostScope::Codex, "gh").unwrap_err();
            let shown = format!("Adopt failed: {error}");
            let chain = format!("{error:?}");
            for text in [&shown, &chain] {
                assert!(text.contains("line 2"), "{text}");
                assert!(!text.contains("ghp_secret"), "{text}");
                assert!(!text.contains("GITHUB_TOKEN"), "{text}");
            }
        }
    }

    #[test]
    fn read_env_missing_entry_returns_error() {
        let tmp = TempDir::new().unwrap();
        let claude = tmp.path().join(".claude.json");
        fs::write(&claude, r#"{"mcpServers":{}}"#).unwrap();

        let result = read_host_entry_env(claude.to_str().unwrap(), &HostScope::ClaudeUser, "ghost");
        assert!(result.is_err());
    }

    #[test]
    fn registry_match_by_transport() {
        let reg = vec![McpDefinition {
            id: "linear".into(),
            name: "Linear".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@linear/mcp".into()],
            },
            env_keys: vec![],
            tags: vec![],
            token_url: None,
            token_help: None,
            publisher: "Test".into(),
            official: false,
            alt_packages: vec![],
            default_context: None,
            api_spec: None,
        }];

        let probe = McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "@linear/mcp".into()],
        };
        assert!(match_registry_by_transport(&probe, &reg).is_some());

        let no_match = McpTransport::Stdio {
            command: "node".into(),
            args: vec!["other.js".into()],
        };
        assert!(match_registry_by_transport(&no_match, &reg).is_none());
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod command_safety_tests {
    use super::is_well_known_mcp_command;

    #[test]
    fn well_known_launchers_are_accepted() {
        for cmd in ["npx", "uvx", "python3", "node", "deno", "bun"] {
            assert!(
                is_well_known_mcp_command(cmd),
                "{} should be well-known",
                cmd
            );
        }
    }

    #[test]
    fn absolute_paths_match_basename() {
        assert!(is_well_known_mcp_command("/usr/local/bin/uvx"));
        assert!(is_well_known_mcp_command("/opt/homebrew/bin/python3"));
    }

    #[test]
    fn windows_extensions_are_stripped() {
        assert!(is_well_known_mcp_command("npx.cmd"));
        assert!(is_well_known_mcp_command(
            "C:\\Program Files\\nodejs\\node.exe"
        ));
    }

    #[test]
    fn arbitrary_commands_are_flagged() {
        assert!(!is_well_known_mcp_command("bash"));
        assert!(!is_well_known_mcp_command("sh"));
        assert!(!is_well_known_mcp_command("curl"));
        assert!(!is_well_known_mcp_command("/tmp/evil-binary"));
    }
}

/// Migrate old `detected:*` servers to registry IDs.
/// Re-points mcp_configs.server_id from the old ID to the registry ID.
fn migrate_detected_to_registry(conn: &Connection, reg: &[McpDefinition]) -> anyhow::Result<()> {
    let servers = db::mcps::list_servers(conn)?;

    for server in &servers {
        if !server.id.starts_with("detected:") {
            continue;
        }

        // Try to match this server's transport against registry.
        // Also checks alt_packages for cross-runtime matches (npx pkg vs Go binary).
        let matched = reg.iter().find(|def| {
            // First check alt_packages (handles cross-runtime: npx vs binary)
            if let McpTransport::Stdio { args: ref sa, .. } = server.transport {
                let s_pkg = sa
                    .iter()
                    .find(|a| !a.starts_with('-'))
                    .map(|s| s.as_str())
                    .unwrap_or("");
                if !s_pkg.is_empty() {
                    let stripped = strip_version(s_pkg);
                    if def
                        .alt_packages
                        .iter()
                        .any(|alt| stripped == alt.as_str() || strip_version(alt) == stripped)
                    {
                        return true;
                    }
                }
            }
            // Standard transport match
            match (&server.transport, &def.transport) {
                (
                    McpTransport::Stdio {
                        command: ref sc,
                        args: ref sa,
                    },
                    McpTransport::Stdio {
                        command: ref rc,
                        args: ref ra,
                    },
                ) => {
                    if sc != rc {
                        return false;
                    }
                    let s_pkg = sa
                        .iter()
                        .find(|a| !a.starts_with('-'))
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    let r_pkg = ra
                        .iter()
                        .find(|a| !a.starts_with('-'))
                        .map(|s| s.as_str())
                        .unwrap_or("");
                    !r_pkg.is_empty()
                        && (s_pkg == r_pkg || strip_version(s_pkg) == strip_version(r_pkg))
                }
                (McpTransport::Sse { url: ref su }, McpTransport::Sse { url: ref ru }) => su == ru,
                _ => false,
            }
        });

        if let Some(def) = matched {
            if def.id == server.id {
                continue; // already correct
            }

            tracing::info!("Migrating MCP server {} -> {}", server.id, def.id);

            // Upsert the registry server
            let new_server = McpServer {
                id: def.id.clone(),
                name: def.name.clone(),
                description: def.description.clone(),
                transport: def.transport.clone(),
                source: McpSource::Registry,
                api_spec: def.api_spec.clone(),
            };
            db::mcps::upsert_server(conn, &new_server)?;

            // Re-point configs from old server_id to new
            conn.execute(
                "UPDATE mcp_configs SET server_id = ?1 WHERE server_id = ?2",
                params![def.id, server.id],
            )?;

            // Delete the old detected server
            conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![server.id])?;
        }
    }

    Ok(())
}

// ── MCP change → auto-reaudit ──────────────────────────────────────────────

/// When an MCP config changes on an audited project, invalidate the .mcp.json
/// checksum so drift detection triggers a step 8 reaudit.
/// Fire-and-forget: spawns a background task, does not block the caller.
fn trigger_mcp_drift(state: &AppState, project_ids: Vec<String>) {
    if project_ids.is_empty() {
        return;
    }
    let db = state.db.clone();
    tokio::spawn(async move {
        let audited = match db
            .with_conn({
                let pids = project_ids;
                move |conn| {
                    let mut result = Vec::new();
                    for pid in &pids {
                        if let Ok(Some(p)) = crate::db::projects::get_project(conn, pid) {
                            if p.audit_status == crate::models::AiAuditStatus::Audited
                                || p.audit_status == crate::models::AiAuditStatus::Validated
                            {
                                result.push(p);
                            }
                        }
                    }
                    Ok(result)
                }
            })
            .await
        {
            Ok(ps) => ps,
            Err(e) => {
                tracing::warn!("MCP drift: failed to query projects: {}", e);
                return;
            }
        };

        for project in audited {
            let project_path = crate::core::scanner::resolve_host_path(&project.path);
            // Path-agnostic — picks docs/ (post-pivot) or ai/ (legacy).
            let checksums_path =
                crate::core::scanner::detect_docs_dir(&project_path).join("checksums.json");
            if !checksums_path.exists() {
                continue;
            }
            if let Ok(content) = std::fs::read_to_string(&checksums_path) {
                if let Ok(mut checksums) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(obj) = checksums.as_object_mut() {
                        obj.insert(
                            ".mcp.json".to_string(),
                            serde_json::Value::String("invalidated-by-mcp-change".to_string()),
                        );
                        if let Ok(updated) = serde_json::to_string_pretty(&checksums) {
                            let _ = std::fs::write(&checksums_path, updated);
                            tracing::info!(
                                "MCP change → drift flagged for '{}' (step 8 will re-run on next check)",
                                project.name
                            );
                        }
                    }
                }
            }
        }
    });
}

// ── 0.8.6 (#63) Path B — file-based Custom plugin import/export ──────

/// Shape of the JSON file written by `export_custom_plugin_file` and
/// accepted by `import_custom_plugin_file`. Strict superset of
/// `CustomApiPayload` so the import path can reuse `materialize_custom_server`
/// — we keep the file format flat (no nesting under a `payload` key) so a
/// human eyeballing the .json sees plain plugin shape. Secrets are NEVER
/// written here (the export strips `fields[].value` to ""); the import
/// path defensively re-strips in case someone hand-crafted a file with
/// values inside.
pub fn build_custom_plugin_export(server: &McpServer) -> Option<CustomApiPayload> {
    let spec = server.api_spec.as_ref()?;
    Some(CustomApiPayload {
        name: server.name.clone(),
        base_url: spec.base_url.clone(),
        description: server.description.clone(),
        docs_url: spec.docs_url.clone(),
        // CRITICAL : `value: ""`. The export NEVER carries credentials,
        // even if the user's currently-stored env has them.
        fields: spec
            .config_keys
            .iter()
            .map(|k| CustomApiField {
                label: k.label.clone(),
                value: String::new(),
            })
            .collect(),
        endpoints: spec.endpoints.clone(),
        auth: spec.auth.clone(),
        // Safe to export: validation forces credential-like headers to
        // reference a field instead of carrying a literal value.
        default_headers: spec.default_headers.clone(),
        test_endpoint: spec.test_endpoint.clone(),
    })
}

/// A file from a configuration-only export may hold placeholders (KT-1040):
/// the file route has no review to ask for them, so its answer names them.
pub fn unfilled_placeholder_notice(server: &McpServer) -> Option<String> {
    let unfilled = crate::api::plugin_portability::placeholders_in(server);
    (!unfilled.is_empty()).then(|| {
        format!(
            "Imported with values still to fill in the plugin settings: {}",
            unfilled.into_iter().collect::<Vec<_>>().join(", ")
        )
    })
}

/// Normalise any payload (from JSON body or multipart upload) into a
/// safe-to-create `CustomApiPayload`: strips `fields[].value` defensively,
/// validates required fields. Returns Err message on invalid input.
pub fn sanitize_imported_payload(
    mut payload: CustomApiPayload,
) -> Result<CustomApiPayload, String> {
    if payload.name.trim().is_empty() {
        return Err("Imported plugin: `name` is required".into());
    }
    if payload.base_url.trim().is_empty() {
        return Err("Imported plugin: `base_url` is required".into());
    }
    validate_custom_payload(&payload)?;
    // Defensive: an imported file MIGHT carry credentials if someone
    // hand-crafted it. Always strip — the user fills env via the
    // "Edit secrets" drawer afterwards.
    for f in &mut payload.fields {
        f.value.clear();
    }
    Ok(payload)
}

/// `GET /api/mcps/custom/:server_id/export-file`
///
/// Streams a `<plugin-slug>.kronn-plugin.json` download with
/// `Content-Disposition: attachment`. Spec-only — no credentials.
pub async fn export_custom_plugin_file(
    State(state): State<AppState>,
    Path(server_id): Path<String>,
) -> Response {
    if !server_id.starts_with("custom-") {
        return (
            StatusCode::BAD_REQUEST,
            format!("Server `{}` is not a Custom API plugin.", server_id),
        )
            .into_response();
    }
    let result = state
        .db
        .with_conn(
            move |conn| -> anyhow::Result<(McpServer, CustomApiPayload)> {
                let servers = db::mcps::list_servers(conn)?;
                let server = servers
                    .into_iter()
                    .find(|s| s.id == server_id)
                    .ok_or_else(|| anyhow::anyhow!("Custom plugin `{}` not found", server_id))?;
                // Same masking as the configuration-only bundle (KT-1040).
                let (redacted, _) =
                    crate::api::plugin_portability::redact_server_for_clear_export(&server);
                let payload = build_custom_plugin_export(&redacted)
                    .ok_or_else(|| anyhow::anyhow!("Plugin has no exportable spec"))?;
                Ok((server, payload))
            },
        )
        .await;
    let (server, payload) = match result {
        Ok(v) => v,
        Err(e) => return (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    };
    let json = match serde_json::to_string_pretty(&payload) {
        Ok(s) => s,
        Err(e) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, format!("serialize: {e}")).into_response()
        }
    };
    let filename = format!("{}.kronn-plugin.json", sanitize_filename(&server.name));
    let mut response = (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                "application/json; charset=utf-8".to_string(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", filename),
            ),
        ],
        json,
    )
        .into_response();
    response
        .headers_mut()
        .insert("X-Kronn-Export-Kind", "custom-plugin".parse().unwrap());
    response
}

/// Strip any character that would break a `Content-Disposition` filename
/// or the host filesystem. Keep ASCII letters / digits / `-` / `_`.
fn sanitize_filename(input: &str) -> String {
    let mut out: String = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "plugin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// `POST /api/mcps/custom/import-file`
///
/// Accepts an `application/json` body with the same shape as the
/// export file (`CustomApiPayload`). Frontend reads the user's `.json`
/// file via `FileReader`, then POSTs the text as JSON — keeps the
/// server side dependency-light (no multipart parser needed). Strips
/// secrets defensively even if the file was hand-crafted with values.
pub async fn import_custom_plugin_file(
    State(state): State<AppState>,
    Json(payload): Json<CustomApiPayload>,
) -> Json<ApiResponse<McpConfigDisplay>> {
    let payload = match sanitize_imported_payload(payload) {
        Ok(p) => p,
        Err(e) => return Json(ApiResponse::err(e)),
    };

    // Create the config via the standard path so referential integrity
    // matches the existing /api/mcps/configs creation flow.
    let label = payload.name.clone();
    let server = materialize_custom_server(&payload);
    let notice = unfilled_placeholder_notice(&server);
    let server_id = server.id.clone();
    let server_id_for_log = server_id.clone();
    let result = state
        .db
        .with_conn(move |conn| -> anyhow::Result<McpConfigDisplay> {
            db::mcps::upsert_server(conn, &server)?;
            let config_id = Uuid::new_v4().to_string();
            let env_keys: Vec<String> = server
                .api_spec
                .as_ref()
                .map(|s| s.config_keys.iter().map(|k| k.env_key.clone()).collect())
                .unwrap_or_default();
            let config_hash =
                db::mcps::compute_config_hash(&server, &std::collections::HashMap::new(), None);
            let config = McpConfig {
                id: config_id.clone(),
                server_id: server_id.clone(),
                label: label.clone(),
                env_encrypted: String::new(),
                env_keys,
                args_override: None,
                is_global: false,
                config_hash,
                include_general: false,
                // Documented default, not an omission: `materialize_custom_server`
                // always produces an API-only server (no MCP transport), and
                // `CustomApiPayload` carries no host_sync override — CLI
                // sync has nothing to opt into here.
                host_sync: HostSyncMode::None,
                project_ids: vec![],
            };
            db::mcps::insert_config(conn, &config)?;
            let configs = db::mcps::list_configs_display(conn, None)?;
            configs
                .into_iter()
                .find(|c| c.id == config_id)
                .ok_or_else(|| anyhow::anyhow!("Config not found after import"))
        })
        .await;

    match result {
        Ok(cfg) => {
            tracing::info!(
                "Imported custom plugin via file: server={}, config={}",
                server_id_for_log,
                cfg.id
            );
            Json(ApiResponse::ok(cfg).with_notice(notice))
        }
        Err(e) => Json(ApiResponse::err(e.to_string())),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_remote_mcp_probe_does_not_follow_a_redirect_to_an_internal_address() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(path("/sse"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "http://169.254.169.254/latest/meta-data/"),
            )
            .mount(&server)
            .await;
        let err = probe_mcp_sse_with(
            &format!("{}/sse", server.uri()),
            crate::core::safe_http::SafeHttpPolicy::Configured,
        )
        .await
        .unwrap_err();
        assert!(err.contains("Security"), "{err}");
    }
    use crate::core::mcp_scanner::McpServerEntry;

    fn environment_config(
        id: &str,
        keys: &[&str],
        is_global: bool,
        project_ids: &[&str],
    ) -> McpConfig {
        McpConfig {
            id: id.into(),
            server_id: "server".into(),
            label: id.into(),
            env_keys: keys.iter().map(|key| (*key).into()).collect(),
            env_encrypted: "must-not-be-read".into(),
            args_override: None,
            is_global,
            include_general: false,
            config_hash: id.into(),
            project_ids: project_ids
                .iter()
                .map(|project_id| (*project_id).into())
                .collect(),
            host_sync: HostSyncMode::None,
        }
    }

    /// KT-829 — `dedup_configs` reports how many duplicate rows it removed;
    /// the rescan report's `configs_deleted` count is that value verbatim.
    #[tokio::test]
    async fn dedup_configs_removes_hash_duplicates_and_reports_the_count() {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let server = McpServer {
            id: "dedup-srv".into(),
            name: "Dedup fixture".into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: McpSource::Manual,
            api_spec: None,
        };
        database
            .with_conn(move |conn| db::mcps::upsert_server(conn, &server))
            .await
            .expect("seed server");

        for id in ["dup-a", "dup-b", "dup-c"] {
            let config = McpConfig {
                id: id.into(),
                server_id: "dedup-srv".into(),
                label: format!("Label {id}"),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: false,
                // Same hash on purpose: pass-1 (exact hash duplicate) keeps
                // the first-seen row and marks the rest for removal.
                config_hash: "same-hash".into(),
                project_ids: vec![],
                host_sync: HostSyncMode::None,
                include_general: true,
            };
            database
                .with_conn(move |conn| db::mcps::insert_config(conn, &config))
                .await
                .expect("seed config");
        }

        let deleted = database.with_conn(dedup_configs).await.expect("dedup");
        assert_eq!(deleted, 2, "two of the three identical configs must go");

        let remaining = database
            .with_conn(db::mcps::list_configs)
            .await
            .expect("list configs");
        assert_eq!(remaining.len(), 1, "exactly one survivor per hash");
    }

    #[test]
    fn project_environment_names_are_sorted_unique_and_do_not_read_values() {
        let names = project_environment_names_from_configs(&[
            environment_config("project", &["Z_TOKEN", "API_TOKEN"], false, &["project-1"]),
            environment_config("global", &["API_TOKEN", "GLOBAL_TOKEN"], true, &[]),
        ]);

        assert_eq!(names, ["API_TOKEN", "GLOBAL_TOKEN", "Z_TOKEN"]);
    }

    #[test]
    fn probe_response_is_ready_when_every_required_check_passes() {
        let ready = build_probe_response(
            "mcp-fastly",
            vec![
                McpProbeCheck {
                    id: "cli".into(),
                    label: "CLI".into(),
                    ok: true,
                    required: true,
                    detail: "ok".into(),
                    code: ProbeDiagnosticCode::Ok,
                },
                McpProbeCheck {
                    id: "api".into(),
                    label: "API".into(),
                    ok: true,
                    required: true,
                    detail: "ok".into(),
                    code: ProbeDiagnosticCode::Ok,
                },
                McpProbeCheck {
                    id: "mcp".into(),
                    label: "MCP".into(),
                    ok: false,
                    required: false,
                    detail: "optional capability missing".into(),
                    code: ProbeDiagnosticCode::Other,
                },
            ],
        );
        assert!(ready.ready);

        let unavailable = build_probe_response(
            "mcp-fastly",
            vec![McpProbeCheck {
                id: "mcp".into(),
                label: "MCP".into(),
                ok: false,
                required: true,
                detail: "missing".into(),
                code: ProbeDiagnosticCode::Other,
            }],
        );
        assert!(!unavailable.ready);
    }

    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn stdio_probe_requires_a_real_initialize_response() {
        let args = vec![
            "-c".into(),
            "IFS= read -r request; printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"serverInfo\":{\"name\":\"fixture\",\"version\":\"1\"}}}'".into(),
        ];
        probe_mcp_stdio("sh", &args, &std::collections::HashMap::new())
            .await
            .expect("valid MCP initialize response");
    }

    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn stdio_probe_never_surfaces_server_output_or_secrets() {
        let secret = "never-return-this-secret";
        let args = vec![
            "-c".into(),
            format!(
                "IFS= read -r request; printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{{\"message\":\"{secret}\"}}}}'"
            ),
        ];
        let error = probe_mcp_stdio("sh", &args, &std::collections::HashMap::new())
            .await
            .expect_err("server rejected initialize");
        assert!(!error.contains(secret));
        assert_eq!(error, "MCP server rejected the initialize handshake");
    }

    #[cfg(unix)] // runs a POSIX shell script fixture
    #[tokio::test]
    async fn stdio_probe_is_bounded_by_a_timeout() {
        let args = vec!["-c".into(), "sleep 2".into()];
        let error = probe_mcp_stdio_with_timeout(
            "sh",
            &args,
            &std::collections::HashMap::new(),
            Duration::from_millis(25),
        )
        .await
        .expect_err("silent process must time out");
        assert_eq!(error, "MCP initialize handshake timed out");
    }

    #[tokio::test]
    async fn remote_mcp_probes_negotiate_the_real_transports() {
        use wiremock::{
            matchers::{body_partial_json, header, method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/sse"))
            .and(header("accept", "text/event-stream"))
            .respond_with(
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream"),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/mcp"))
            .and(body_partial_json(serde_json::json!({
                "method": "initialize",
                "id": 1
            })))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        probe_mcp_sse(&format!("{}/sse", server.uri()))
            .await
            .expect("SSE negotiation");
        probe_mcp_streamable(&format!("{}/mcp", server.uri()))
            .await
            .0
            .expect("Streamable HTTP initialize");
    }

    #[tokio::test]
    async fn remote_mcp_auth_failure_is_not_ready() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let error = probe_mcp_streamable(&server.uri())
            .await
            .0
            .expect_err("401 must fail readiness");
        assert!(error.contains("HTTP 401"));
    }

    async fn api_probe_fixture(
        base_url: &str,
        token: &str,
    ) -> (
        AppState,
        McpServer,
        McpConfig,
        std::collections::HashMap<String, String>,
    ) {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let secret = crate::core::crypto::generate_secret();
        let mut app_config = crate::core::config::default_config();
        app_config.encryption_secret = Some(secret.clone());
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(app_config)),
            database.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let server = McpServer {
            id: "mcp-github".into(),
            name: "GitHub probe fixture".into(),
            description: String::new(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Registry,
            api_spec: Some(ApiSpec {
                base_url: base_url.into(),
                auth: ApiAuthKind::Bearer {
                    env_key: "TOKEN".into(),
                },
                endpoints: vec![ApiEndpoint {
                    path: "/user".into(),
                    method: "GET".into(),
                    description: "Safe authenticated identity".into(),
                }],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let env = std::collections::HashMap::from([("TOKEN".into(), token.into())]);
        let config = McpConfig {
            id: format!("cfg-{token}"),
            server_id: server.id.clone(),
            label: "Probe fixture".into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted: crate::db::mcps::encrypt_env(&env, &secret).expect("encrypt env"),
            args_override: None,
            is_global: true,
            include_general: false,
            config_hash: format!("hash-{token}"),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        };
        let server_for_db = server.clone();
        let config_for_db = config.clone();
        database
            .with_conn(move |connection| {
                crate::db::mcps::upsert_server(connection, &server_for_db)?;
                crate::db::mcps::insert_config(connection, &config_for_db)
            })
            .await
            .expect("seed probe config");
        (state, server, config, env)
    }

    #[tokio::test]
    async fn api_probe_performs_authenticated_safe_get_without_returning_body() {
        use wiremock::{
            matchers::{header, method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .and(header("authorization", "Bearer good-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "private_account_data": "must stay in memory"
            })))
            .mount(&remote)
            .await;
        let (state, server, config, env) = api_probe_fixture(&remote.uri(), "good-token").await;
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(check.ok, "{check:?}");
        assert!(!check.detail.contains("private_account_data"));
    }

    #[tokio::test]
    async fn api_probe_marks_invalid_auth_as_not_ready_without_leaking_token() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad secret-token"))
            .mount(&remote)
            .await;
        let (state, server, config, env) = api_probe_fixture(&remote.uri(), "secret-token").await;
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(!check.ok);
        assert!(!check.detail.contains("secret-token"));
        assert!(check.detail.contains("credentials"));
    }

    fn notion_like_endpoints() -> Vec<ApiEndpoint> {
        vec![
            ApiEndpoint {
                path: "/search".into(),
                method: "POST".into(),
                description: String::new(),
            },
            ApiEndpoint {
                path: "/users/{user_id}".into(),
                method: "GET".into(),
                description: String::new(),
            },
            ApiEndpoint {
                path: "/users".into(),
                method: "GET".into(),
                description: String::new(),
            },
            ApiEndpoint {
                path: "/users/me".into(),
                method: "get".into(),
                description: String::new(),
            },
        ]
    }

    #[tokio::test]
    async fn api_probe_without_a_testable_endpoint_never_claims_ready() {
        let (state, mut server, config, env) =
            api_probe_fixture("https://example.test", "token").await;
        server.id = "custom-no-probe".into();
        server.api_spec.as_mut().unwrap().endpoints = vec![ApiEndpoint {
            path: "/items/{id}".into(),
            method: "GET".into(),
            description: String::new(),
        }];
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::production(),
        )
        .await;
        assert!(!check.ok);
        assert!(check.detail.contains("No test endpoint"), "{check:?}");
    }

    #[tokio::test]
    async fn api_probe_of_a_registry_plugin_never_guesses_an_endpoint() {
        let (state, mut server, config, env) =
            api_probe_fixture("https://example.test", "token").await;
        server.id = "api-without-declared-probe".into();
        server.api_spec.as_mut().unwrap().endpoints = notion_like_endpoints();
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::production(),
        )
        .await;
        assert!(!check.ok);
        assert!(check.detail.contains("No test endpoint"), "{check:?}");
    }

    #[tokio::test]
    async fn api_probe_of_a_custom_plugin_calls_its_identity_endpoint_with_default_headers() {
        use wiremock::{
            matchers::{header, method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me"))
            .and(header("authorization", "Bearer good-token"))
            .and(header("Notion-Version", "2025-09-03"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"object": "user"})),
            )
            .mount(&remote)
            .await;
        let (state, mut server, config, env) = api_probe_fixture(&remote.uri(), "good-token").await;
        server.id = "custom-notion-abc".into();
        let spec = server.api_spec.as_mut().unwrap();
        spec.endpoints = notion_like_endpoints();
        spec.default_headers = vec![ApiDefaultHeader {
            name: "Notion-Version".into(),
            value: "2025-09-03".into(),
        }];
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(check.ok, "{check:?}");
        assert!(check.detail.contains("GET /users/me"), "{check:?}");
    }

    #[tokio::test]
    async fn api_probe_of_a_custom_plugin_honours_the_selected_test_endpoint() {
        use wiremock::{
            matchers::{method, path},
            Mock, MockServer, ResponseTemplate,
        };

        let remote = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": []})),
            )
            .mount(&remote)
            .await;
        let (state, mut server, config, env) = api_probe_fixture(&remote.uri(), "good-token").await;
        server.id = "custom-notion-abc".into();
        let spec = server.api_spec.as_mut().unwrap();
        spec.endpoints = notion_like_endpoints();
        spec.test_endpoint = Some("/users".into());
        let check = probe_api_with_policy(
            &state,
            &server,
            &config,
            &env,
            true,
            crate::workflows::api_call_executor::SecurityPolicy::allow_loopback_for_tests(),
        )
        .await;
        assert!(check.ok, "{check:?}");
        let requests = remote.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url.path(), "/users");
    }

    #[test]
    fn test_endpoint_must_be_a_declared_get_without_path_parameters() {
        let mut payload = notion_payload(vec![]);
        payload.endpoints = notion_like_endpoints();
        for (chosen, expected) in [
            ("/users/me", None),
            (" /users ", None),
            ("", None),
            ("/search", Some("must be a GET")),
            ("/users/{user_id}", Some("must be a GET")),
            ("/nope", Some("not one of the declared endpoints")),
        ] {
            payload.test_endpoint = Some(chosen.into());
            match (validate_custom_payload(&payload), expected) {
                (Ok(()), None) => {}
                (Err(error), Some(fragment)) => {
                    assert!(error.contains(fragment), "{chosen}: {error}")
                }
                (result, _) => panic!("{chosen}: unexpected {result:?}"),
            }
        }
    }

    #[test]
    fn test_endpoint_is_trimmed_stored_and_exported() {
        let mut payload = notion_payload(vec![]);
        payload.endpoints = notion_like_endpoints();
        payload.test_endpoint = Some(" /users ".into());
        let server = materialize_custom_server(&payload);
        assert_eq!(
            server.api_spec.as_ref().unwrap().test_endpoint.as_deref(),
            Some("/users")
        );
        let exported = build_custom_plugin_export(&server).unwrap();
        assert_eq!(exported.test_endpoint.as_deref(), Some("/users"));

        payload.test_endpoint = Some("   ".into());
        let blank = materialize_custom_server(&payload);
        assert_eq!(blank.api_spec.unwrap().test_endpoint, None);
    }

    /// KT-829 — `/mcps/test-all` probes every visible config, one result
    /// each, without exceeding `TEST_ALL_CONCURRENCY` at once. Uses a stdio
    /// MCP transport spawning `sleep` (no allowlist, no network, no real
    /// plugin CLI needed) so the wall-clock proof is deterministic on any
    /// machine: `TEST_ALL_CONCURRENCY` batches of ~1s each must add up to at
    /// least two batches — an unbounded fan-out of independent sleeps would
    /// instead finish in ~1s regardless of how many there are.
    #[tokio::test]
    async fn test_all_probes_every_config_with_bounded_concurrency() {
        let database =
            std::sync::Arc::new(crate::db::Database::open_in_memory().expect("test database"));
        let secret = crate::core::crypto::generate_secret();
        let mut app_config = crate::core::config::default_config();
        app_config.encryption_secret = Some(secret.clone());
        let state = AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(app_config)),
            database.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );

        const COUNT: usize = TEST_ALL_CONCURRENCY * 2;
        for i in 0..COUNT {
            let server = McpServer {
                id: format!("test-all-slow-{i}"),
                name: format!("Slow probe {i}"),
                description: String::new(),
                transport: McpTransport::Stdio {
                    command: "sleep".into(),
                    args: vec!["1".into()],
                },
                source: McpSource::Manual,
                api_spec: None,
            };
            let config = McpConfig {
                id: format!("cfg-test-all-{i}"),
                server_id: server.id.clone(),
                label: format!("Config {i}"),
                env_keys: vec![],
                env_encrypted: String::new(),
                args_override: None,
                is_global: true,
                include_general: false,
                config_hash: format!("hash-test-all-{i}"),
                project_ids: vec![],
                host_sync: HostSyncMode::None,
            };
            database
                .with_conn(move |conn| {
                    db::mcps::upsert_server(conn, &server)?;
                    db::mcps::insert_config(conn, &config)
                })
                .await
                .expect("seed test-all config");
        }

        let started = std::time::Instant::now();
        let response = test_all_configs(State(state)).await.0;
        let elapsed = started.elapsed();

        assert!(response.success, "{:?}", response.error);
        let results = response.data.expect("results").results;
        assert_eq!(
            results.len(),
            COUNT,
            "every visible config must get exactly one result"
        );
        for result in &results {
            assert_eq!(result.probe.checks.len(), 1, "one check — the mcp access");
        }

        assert!(
            elapsed >= std::time::Duration::from_millis(1_800),
            "expected at least two ~1s batches under a concurrency bound of {TEST_ALL_CONCURRENCY}, took {elapsed:?}"
        );
    }

    #[test]
    fn api_probe_preserves_actionable_azure_cli_diagnostic_but_not_remote_body() {
        let azure = "Azure CLI `az` could not resolve a Microsoft Graph credential (exit 1). Run `az login` on the host; Conditional Access may require SSO/broker";
        assert_eq!(
            api_probe_failure_detail(azure, ProbeDiagnosticCode::Network),
            azure
        );
        assert_eq!(
            api_probe_failure_detail(
                "HTTP 500 — upstream body with private details",
                ProbeDiagnosticCode::Other
            ),
            "The safe authentication request failed; check credentials and plugin scope"
        );
    }

    // ── KT-829: stable diagnostic classification, one case each ─────────

    #[test]
    fn classify_probe_failure_distinguishes_401_403_404() {
        assert_eq!(
            classify_probe_failure("HTTP 401 on GET https://example.test/me — {}"),
            ProbeDiagnosticCode::Unauthorized
        );
        assert_eq!(
            classify_probe_failure("HTTP 403 on GET https://example.test/me — {}"),
            ProbeDiagnosticCode::Forbidden
        );
        assert_eq!(
            classify_probe_failure("HTTP 404 on GET https://example.test/me — {}"),
            ProbeDiagnosticCode::NotFound
        );
        assert_eq!(
            classify_probe_failure("Remote MCP initialize was rejected (HTTP 401)"),
            ProbeDiagnosticCode::Unauthorized
        );
    }

    #[test]
    fn classify_probe_failure_recognizes_invalid_header() {
        for detail in [
            "Invalid value resolved for auth header `Authorization`",
            "Invalid auth header name `x api key`",
            "Invalid value for request header `X-Extra`",
            "Invalid request header name `bad name`",
        ] {
            assert_eq!(
                classify_probe_failure(detail),
                ProbeDiagnosticCode::InvalidHeader,
                "{detail}"
            );
        }
    }

    #[test]
    fn classify_probe_failure_recognizes_unexpected_cli_output() {
        assert_eq!(
            classify_probe_failure("CLI token unavailable: credential CLI was not resolved"),
            ProbeDiagnosticCode::UnexpectedOutput
        );
        assert_eq!(
            classify_probe_failure("Credential CLI `fastly` returned non-UTF-8 output"),
            ProbeDiagnosticCode::UnexpectedOutput
        );
    }

    #[test]
    fn classify_probe_failure_recognizes_network_and_missing_binary() {
        assert_eq!(
            classify_probe_failure("HTTP request failed after 2 retries: connection reset"),
            ProbeDiagnosticCode::Network
        );
        assert_eq!(
            classify_probe_failure("Could not connect to the remote MCP endpoint"),
            ProbeDiagnosticCode::Network
        );
        assert_eq!(
            classify_probe_failure("MCP initialize handshake timed out"),
            ProbeDiagnosticCode::Network
        );
        assert_eq!(
            classify_probe_failure("`glab` is unavailable"),
            ProbeDiagnosticCode::CliMissing
        );
    }

    #[test]
    fn classify_probe_failure_falls_back_to_other() {
        assert_eq!(
            classify_probe_failure("MCP server rejected the initialize handshake"),
            ProbeDiagnosticCode::Other
        );
        assert_eq!(
            classify_probe_failure("HTTP 500 on GET https://example.test — internal error"),
            ProbeDiagnosticCode::Other
        );
    }

    #[test]
    fn probe_without_any_executable_interface_is_not_ready() {
        let response = build_probe_response("invalid-empty-plugin", vec![]);
        assert!(!response.ready);
        assert!(response.checks.is_empty());
    }

    #[test]
    fn custom_plugins_cannot_declare_cli_token_commands() {
        let auth = ApiAuthKind::CliToken {
            command: "arbitrary-command".into(),
            args: vec!["--dangerous".into()],
            inject: TokenInjection::BearerHeader,
            fallback_env_key: Some("ARBITRARY_TOKEN".into()),
        };
        let error = validate_custom_auth(&auth).unwrap_err();
        assert!(error.contains("trusted built-in"));
    }

    fn make_entry(cmd: &str, args: &[&str]) -> McpServerEntry {
        McpServerEntry {
            command: Some(cmd.into()),
            args: Some(args.iter().map(|s| s.to_string()).collect()),
            url: None,
            env: Default::default(),
        }
    }

    fn make_def(id: &str, cmd: &str, args: &[&str], alt: &[&str]) -> McpDefinition {
        McpDefinition {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            transport: McpTransport::Stdio {
                command: cmd.into(),
                args: args.iter().map(|s| s.to_string()).collect(),
            },
            env_keys: vec![],
            tags: vec![],
            token_url: None,
            token_help: None,
            publisher: String::new(),
            official: false,
            alt_packages: alt.iter().map(|s| s.to_string()).collect(),
            default_context: None,
            api_spec: None,
        }
    }

    #[test]
    fn match_registry_exact_command_and_package() {
        let reg = vec![make_def(
            "mcp-github",
            "npx",
            &["-y", "@modelcontextprotocol/server-github"],
            &[],
        )];
        let entry = make_entry("npx", &["-y", "@modelcontextprotocol/server-github"]);
        assert_eq!(match_registry_entry(&entry, &reg).unwrap().id, "mcp-github");
    }

    #[test]
    fn match_registry_versioned_package() {
        let reg = vec![make_def(
            "mcp-github",
            "npx",
            &["-y", "@modelcontextprotocol/server-github"],
            &[],
        )];
        let entry = make_entry("npx", &["-y", "@modelcontextprotocol/server-github@latest"]);
        assert_eq!(match_registry_entry(&entry, &reg).unwrap().id, "mcp-github");
    }

    #[test]
    fn match_registry_alt_package_cross_runtime() {
        // Registry uses Go binary, .mcp.json uses npm package
        let reg = vec![make_def(
            "mcp-fastly",
            "fastly-mcp",
            &[],
            &["fastly-mcp-server"],
        )];
        let entry = make_entry("npx", &["-y", "fastly-mcp-server@1.0.4"]);
        assert_eq!(match_registry_entry(&entry, &reg).unwrap().id, "mcp-fastly");
    }

    #[test]
    fn match_registry_alt_package_gitlab() {
        // Registry uses glab CLI, .mcp.json uses npm package
        let reg = vec![make_def(
            "mcp-gitlab",
            "glab",
            &["mcp", "serve"],
            &["@modelcontextprotocol/server-gitlab"],
        )];
        let entry = make_entry("npx", &["-y", "@modelcontextprotocol/server-gitlab"]);
        assert_eq!(match_registry_entry(&entry, &reg).unwrap().id, "mcp-gitlab");
    }

    #[test]
    fn match_registry_no_match_different_package() {
        let reg = vec![make_def(
            "mcp-github",
            "npx",
            &["-y", "@modelcontextprotocol/server-github"],
            &[],
        )];
        let entry = make_entry("npx", &["-y", "some-other-server"]);
        assert!(match_registry_entry(&entry, &reg).is_none());
    }

    #[test]
    fn match_registry_uvx_exact() {
        let reg = vec![make_def("mcp-docker", "uvx", &["mcp-server-docker"], &[])];
        let entry = make_entry("uvx", &["mcp-server-docker"]);
        assert_eq!(match_registry_entry(&entry, &reg).unwrap().id, "mcp-docker");
    }

    #[test]
    fn strip_version_scoped_package() {
        assert_eq!(
            strip_version("@upstash/context7-mcp@latest"),
            "@upstash/context7-mcp"
        );
        assert_eq!(
            strip_version("fastly-mcp-server@1.0.4"),
            "fastly-mcp-server"
        );
        assert_eq!(
            strip_version("@modelcontextprotocol/server-gitlab"),
            "@modelcontextprotocol/server-gitlab"
        );
    }

    // ── Custom API plugin slugifier + materializer ───────────────────────

    #[test]
    fn slug_env_key_handles_common_cases() {
        assert_eq!(slug_env_key("Bearer Token"), "BEARER_TOKEN");
        assert_eq!(slug_env_key("Org ID"), "ORG_ID");
        assert_eq!(slug_env_key("x-api-key"), "X_API_KEY");
        assert_eq!(slug_env_key("My__Custom Field 2"), "MY_CUSTOM_FIELD_2");
        // Leading non-alphanumeric: trimmed
        assert_eq!(slug_env_key("  trim me  "), "TRIM_ME");
        // Empty / pure-punctuation: fallback
        assert_eq!(slug_env_key(""), "FIELD");
        assert_eq!(slug_env_key("---"), "FIELD");
    }

    #[test]
    fn materialize_custom_server_builds_unique_id_and_api_spec() {
        let payload = CustomApiPayload {
            name: "Salesforce Sales API".into(),
            base_url: "https://my-org.salesforce.com".into(),
            description: "Sales org REST API".into(),
            docs_url: Some("https://developer.salesforce.com".into()),
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "Bearer Token".into(),
                    value: "secret".into(),
                },
                CustomApiField {
                    label: "Org ID".into(),
                    value: "00D5g".into(),
                },
            ],
            endpoints: vec![],
            default_headers: vec![],
            test_endpoint: None,
        };

        let server = materialize_custom_server(&payload);
        // id starts with "custom-{slug}-" and ends with a hex suffix
        assert!(server.id.starts_with("custom-salesforce-sales-api-"));
        assert_eq!(server.name, "Salesforce Sales API");
        assert_eq!(server.description, "Sales org REST API");
        assert_eq!(server.source, McpSource::Manual);
        assert!(matches!(server.transport, McpTransport::ApiOnly));

        let spec = server.api_spec.expect("api_spec set");
        assert_eq!(spec.base_url, "https://my-org.salesforce.com");
        assert!(matches!(spec.auth, ApiAuthKind::None));
        assert_eq!(
            spec.docs_url.as_deref(),
            Some("https://developer.salesforce.com")
        );
        assert!(spec.endpoints.is_empty());
        // Empty-label fields are filtered, two real fields → two config keys.
        assert_eq!(spec.config_keys.len(), 2);
        assert_eq!(spec.config_keys[0].env_key, "BEARER_TOKEN");
        assert_eq!(spec.config_keys[0].label, "Bearer Token");
        assert_eq!(spec.config_keys[1].env_key, "ORG_ID");
    }

    fn notion_payload(headers: Vec<(&str, &str)>) -> CustomApiPayload {
        CustomApiPayload {
            name: "Notion".into(),
            base_url: "https://api.notion.com/v1".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::Bearer {
                env_key: "BEARER_TOKEN".into(),
            },
            fields: vec![
                CustomApiField {
                    label: "Bearer Token".into(),
                    value: String::new(),
                },
                CustomApiField {
                    label: "Notion-Version".into(),
                    value: String::new(),
                },
            ],
            endpoints: vec![],
            default_headers: headers
                .into_iter()
                .map(|(name, value)| ApiDefaultHeader {
                    name: name.into(),
                    value: value.into(),
                })
                .collect(),
            test_endpoint: None,
        }
    }

    #[test]
    fn materialize_custom_server_keeps_trimmed_default_headers() {
        let payload = notion_payload(vec![
            (" Notion-Version ", " ${ENV.NOTION_VERSION} "),
            ("", ""),
            ("Accept", "application/json"),
        ]);
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert_eq!(
            spec.default_headers,
            vec![
                ApiDefaultHeader {
                    name: "Notion-Version".into(),
                    value: "${ENV.NOTION_VERSION}".into(),
                },
                ApiDefaultHeader {
                    name: "Accept".into(),
                    value: "application/json".into(),
                },
            ]
        );
    }

    #[test]
    fn default_headers_accept_literals_and_declared_field_references() {
        let payload = notion_payload(vec![
            ("Notion-Version", "${ENV.NOTION_VERSION}"),
            ("X-Static", "2025-09-03"),
            ("X-Api-Key", "${env.bearer_token}"),
            ("", ""),
        ]);
        assert_eq!(validate_custom_payload(&payload), Ok(()));
    }

    #[test]
    fn default_headers_reject_invalid_declarations() {
        let cases: Vec<(Vec<(&str, &str)>, &str)> = vec![
            (
                vec![("Authorization", "${ENV.BEARER_TOKEN}")],
                "managed by Kronn",
            ),
            (vec![("host", "evil.example")], "managed by Kronn"),
            (vec![("Bad Name", "x")], "not a valid HTTP header name"),
            (vec![("", "orphan")], "has no name"),
            (vec![("Notion-Version", "")], "has no value"),
            (
                vec![("Notion-Version", "a"), ("notion-version", "b")],
                "declared twice",
            ),
            (
                vec![("X-Org", "${ENV.ORG_ID}")],
                "no field declares `ORG_ID`",
            ),
            (vec![("X-Org", "${ENV.ORG_ID")], "unclosed"),
            (vec![("X-Api-Key", "sk-literal")], "looks like a credential"),
            (vec![("X-Trace", "a\r\nInjected: 1")], "not allowed"),
        ];
        for (headers, expected) in cases {
            let error = validate_custom_payload(&notion_payload(headers.clone())).unwrap_err();
            assert!(
                error.contains(expected),
                "{headers:?}: expected `{expected}` in `{error}`"
            );
        }
    }

    #[test]
    fn default_headers_reject_the_header_used_by_the_auth_scheme() {
        let mut payload = notion_payload(vec![("x-api-key", "${ENV.BEARER_TOKEN}")]);
        payload.auth = ApiAuthKind::ApiKeyHeader {
            header_name: "X-API-Key".into(),
            env_key: "BEARER_TOKEN".into(),
        };
        let error = validate_custom_payload(&payload).unwrap_err();
        assert!(
            error.contains("already sent by the authentication"),
            "{error}"
        );
    }

    #[test]
    fn default_headers_are_capped() {
        let names: Vec<String> = (0..=MAX_DEFAULT_HEADERS)
            .map(|i| format!("X-H{i}"))
            .collect();
        let payload = notion_payload(names.iter().map(|n| (n.as_str(), "v")).collect());
        let error = validate_custom_payload(&payload).unwrap_err();
        assert!(error.contains("At most"), "{error}");
    }

    #[test]
    fn custom_plugin_export_round_trips_default_headers() {
        let payload = notion_payload(vec![("Notion-Version", "${ENV.NOTION_VERSION}")]);
        let server = materialize_custom_server(&payload);
        let exported = build_custom_plugin_export(&server).unwrap();
        assert_eq!(exported.default_headers, payload.default_headers);
        let reimported = sanitize_imported_payload(exported).unwrap();
        assert_eq!(reimported.default_headers.len(), 1);
    }

    #[test]
    fn imported_payload_with_invalid_default_header_is_rejected() {
        let payload = notion_payload(vec![("Authorization", "Bearer leaked")]);
        assert!(sanitize_imported_payload(payload).is_err());
    }

    #[test]
    fn materialize_custom_server_filters_blank_fields() {
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "Real".into(),
                    value: "v".into(),
                },
                CustomApiField {
                    label: "   ".into(),
                    value: "ignored".into(),
                },
                CustomApiField {
                    label: "".into(),
                    value: "".into(),
                },
            ],
            endpoints: vec![],
            default_headers: vec![],
            test_endpoint: None,
        };
        let server = materialize_custom_server(&payload);
        let spec = server.api_spec.unwrap();
        assert_eq!(spec.config_keys.len(), 1);
        assert_eq!(spec.config_keys[0].env_key, "REAL");
        assert!(spec.docs_url.is_none());
    }

    #[test]
    fn materialize_custom_server_normalizes_blank_docs_url() {
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: Some("   ".into()),
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![],
            default_headers: vec![],
            test_endpoint: None,
        };
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert!(
            spec.docs_url.is_none(),
            "blank docs_url should be None, got {:?}",
            spec.docs_url
        );
    }

    // ─── 0.8.6 — endpoints declared at creation time ───────────────────
    //
    // The user creates a Custom API plugin AND provides endpoints (often
    // via `CustomApiAiHelper` which fetches the docs and emits them in the
    // KRONN:APPLY block). Without endpoints declared, the executor's
    // allowlist refuses every agent-driven ApiCall — so this is the
    // forward-fix that unblocks `api_call` MCP tool usage on custom
    // plugins. Cf. [[project_endpoints_autodiscovery_0_8_6]].

    #[test]
    fn materialize_custom_server_persists_declared_endpoints() {
        let payload = CustomApiPayload {
            name: "Didomi".into(),
            base_url: "https://api.didomi.io/v1".into(),
            description: "Consent management".into(),
            docs_url: Some("https://developers.didomi.io/api".into()),
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "API Key".into(),
                    value: "k".into(),
                },
                CustomApiField {
                    label: "API Secret".into(),
                    value: "s".into(),
                },
            ],
            endpoints: vec![
                ApiEndpoint {
                    path: "/sessions".into(),
                    method: "POST".into(),
                    description: "Exchange api-key for bearer token".into(),
                },
                ApiEndpoint {
                    path: "/widgets/notices".into(),
                    method: "GET".into(),
                    description: "List consent notices".into(),
                },
                ApiEndpoint {
                    path: "/consents/events".into(),
                    method: "GET".into(),
                    description: "List consent events for a user".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let server = materialize_custom_server(&payload);
        let spec = server.api_spec.expect("api_spec set");
        assert_eq!(spec.endpoints.len(), 3);
        assert_eq!(spec.endpoints[0].path, "/sessions");
        assert_eq!(spec.endpoints[0].method, "POST");
        assert_eq!(
            spec.endpoints[0].description,
            "Exchange api-key for bearer token"
        );
        assert_eq!(spec.endpoints[1].path, "/widgets/notices");
        assert_eq!(spec.endpoints[1].method, "GET");
        assert_eq!(spec.endpoints[2].path, "/consents/events");
    }

    #[test]
    fn materialize_custom_server_drops_blank_path_endpoints() {
        // The form's "Add row" button can leave a trailing empty row on
        // submit. Dropping silently keeps the spec clean and doesn't
        // confuse the agent (an empty path would crash the executor's
        // allowlist match anyway).
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![
                ApiEndpoint {
                    path: "/real".into(),
                    method: "GET".into(),
                    description: "ok".into(),
                },
                ApiEndpoint {
                    path: "   ".into(),
                    method: "GET".into(),
                    description: "blank".into(),
                },
                ApiEndpoint {
                    path: "".into(),
                    method: "POST".into(),
                    description: "also blank".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert_eq!(spec.endpoints.len(), 1, "blank-path rows must be dropped");
        assert_eq!(spec.endpoints[0].path, "/real");
    }

    #[test]
    fn materialize_custom_server_normalizes_method_case_and_blank() {
        // Defensive normalization: agents emit lowercase methods,
        // hand-edits emit upper, blank-method-but-path-set should
        // default to GET (most common). Keep behaviour predictable so
        // the allowlist match in `api_call_executor` is case-stable.
        let payload = CustomApiPayload {
            name: "X".into(),
            base_url: "http://x".into(),
            description: String::new(),
            docs_url: None,
            auth: ApiAuthKind::None,
            fields: vec![],
            endpoints: vec![
                ApiEndpoint {
                    path: "/a".into(),
                    method: "post".into(),
                    description: "".into(),
                },
                ApiEndpoint {
                    path: "/b".into(),
                    method: "  ".into(),
                    description: "blank → GET".into(),
                },
                ApiEndpoint {
                    path: "/c".into(),
                    method: "DELETE".into(),
                    description: "".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let spec = materialize_custom_server(&payload).api_spec.unwrap();
        assert_eq!(
            spec.endpoints[0].method, "POST",
            "lowercase normalised to upper"
        );
        assert_eq!(spec.endpoints[1].method, "GET", "blank defaults to GET");
        assert_eq!(spec.endpoints[2].method, "DELETE", "upper preserved");
    }

    // ─── 0.8.6 — Custom API plugin spec edit (PUT) ──────────────────────
    //
    // The actual HTTP handler `update_custom_spec` runs through the full
    // `with_conn` async path, which is awkward to unit-test without a
    // real `AppState`. The handler's invariants we DO want pinned in
    // unit tests are:
    //   1. `materialize_custom_server` builds a fresh server with a
    //      fresh id every call — so when we update, we must force the
    //      old id back onto the result. This test exercises that
    //      stitching directly.
    //   2. `source` + `transport` must be re-imposed from the prev row
    //      so the edit path can't sneak Manual → Registry transitions.

    #[test]
    fn update_custom_spec_stitches_old_id_onto_freshly_materialized_server() {
        // Simulate what the handler does post-`materialize_custom_server`.
        // The materialize call generates a new `custom-{slug}-{nano}`
        // suffix, but the edit MUST keep the original id frozen.
        let new_payload = CustomApiPayload {
            name: "Didomi Renamed".into(),
            base_url: "https://api.didomi.io/v2".into(),
            description: "Updated description".into(),
            docs_url: Some("https://developers.didomi.io/api".into()),
            auth: ApiAuthKind::None,
            fields: vec![CustomApiField {
                label: "API Key".into(),
                value: "".into(),
            }],
            endpoints: vec![ApiEndpoint {
                path: "/widgets/notices".into(),
                method: "GET".into(),
                description: "List".into(),
            }],
            default_headers: vec![],
            test_endpoint: None,
        };
        let old_id = "custom-didomi-27c67bd7".to_string();
        let old_source = McpSource::Manual;

        let mut updated = materialize_custom_server(&new_payload);
        assert!(
            updated.id.starts_with("custom-didomi-renamed-"),
            "materialize alone generates a NEW id (different slug + nano)"
        );

        // Apply the handler's stitching.
        updated.id = old_id.clone();
        updated.source = old_source.clone();

        assert_eq!(
            updated.id, "custom-didomi-27c67bd7",
            "edit MUST preserve the original id to keep refs valid"
        );
        assert_eq!(updated.name, "Didomi Renamed", "name field is mutable");
        assert!(matches!(updated.source, McpSource::Manual));
        let spec = updated.api_spec.expect("api_spec set");
        assert_eq!(spec.base_url, "https://api.didomi.io/v2");
        assert_eq!(spec.endpoints.len(), 1);
        assert_eq!(spec.endpoints[0].path, "/widgets/notices");
        assert_eq!(spec.config_keys.len(), 1);
        assert_eq!(spec.config_keys[0].env_key, "API_KEY");
    }

    #[test]
    fn update_custom_spec_preserves_endpoints_added_via_ai_helper() {
        // Real-world flow: user creates Didomi plugin with empty
        // endpoints, runs the AI helper post-creation, the helper
        // proposes 8 endpoints, user accepts. The PUT must persist all
        // 8 into the ApiSpec so `mcp_list`'s hint flips
        // `NEEDS_RESEARCH → READY`.
        let payload = CustomApiPayload {
            name: "Didomi".into(),
            base_url: "https://api.didomi.io/v1".into(),
            description: "".into(),
            docs_url: Some("https://developers.didomi.io/api".into()),
            auth: ApiAuthKind::None,
            fields: vec![
                CustomApiField {
                    label: "API Key".into(),
                    value: "".into(),
                },
                CustomApiField {
                    label: "API Secret".into(),
                    value: "".into(),
                },
            ],
            endpoints: vec![
                ApiEndpoint {
                    path: "/sessions".into(),
                    method: "POST".into(),
                    description: "Auth".into(),
                },
                ApiEndpoint {
                    path: "/organizations".into(),
                    method: "GET".into(),
                    description: "Orgs".into(),
                },
                ApiEndpoint {
                    path: "/widgets/notices".into(),
                    method: "GET".into(),
                    description: "Notices".into(),
                },
                ApiEndpoint {
                    path: "/widgets/notices/configs".into(),
                    method: "GET".into(),
                    description: "Notice configs".into(),
                },
                ApiEndpoint {
                    path: "/vendors".into(),
                    method: "GET".into(),
                    description: "Vendors".into(),
                },
                ApiEndpoint {
                    path: "/cookies".into(),
                    method: "GET".into(),
                    description: "Cookies".into(),
                },
                ApiEndpoint {
                    path: "/consents/users".into(),
                    method: "GET".into(),
                    description: "User lookup".into(),
                },
                ApiEndpoint {
                    path: "/consents/events".into(),
                    method: "GET".into(),
                    description: "Consent events".into(),
                },
            ],
            default_headers: vec![],
            test_endpoint: None,
        };
        let mut updated = materialize_custom_server(&payload);
        updated.id = "custom-didomi-27c67bd7".into(); // stitched from prev
        let spec = updated.api_spec.expect("api_spec set");
        assert_eq!(
            spec.endpoints.len(),
            8,
            "the 8 endpoints proposed by the AI helper must round-trip"
        );
        assert_eq!(spec.endpoints[0].path, "/sessions");
        assert_eq!(spec.endpoints[0].method, "POST");
        assert_eq!(spec.endpoints[7].path, "/consents/events");
    }

    #[test]
    fn custom_api_payload_deserialises_without_endpoints_field_for_backcompat() {
        // Crucially: the frontend running BEFORE the 0.8.6 deploy still
        // POSTs payloads without `endpoints`. The serde default MUST
        // accept those silently so we don't 422 mid-deploy.
        let json = r#"{
            "name": "Legacy",
            "base_url": "http://legacy",
            "description": "",
            "docs_url": null,
            "fields": []
        }"#;
        let payload: CustomApiPayload =
            serde_json::from_str(json).expect("backward-compat payload must deserialise");
        assert!(payload.endpoints.is_empty());
    }

    #[test]
    fn name_slug_lowercase_alphanumeric_only() {
        assert_eq!(name_slug("Salesforce Sales API"), "salesforce-sales-api");
        assert_eq!(name_slug("3rd-party CRM!!"), "3rd-party-crm");
        assert_eq!(name_slug(""), "api");
    }

    // ── 0.8.6 (#60) orphan env diff ─────────────────────────────────

    fn mk_prev_server(server_id: &str, env_keys: &[&str]) -> McpServer {
        McpServer {
            id: server_id.into(),
            name: "Prev".into(),
            description: "".into(),
            transport: McpTransport::ApiOnly,
            source: McpSource::Manual,
            api_spec: Some(ApiSpec {
                base_url: "https://api.example.com".into(),
                auth: ApiAuthKind::None,
                docs_url: None,
                endpoints: vec![],
                config_keys: env_keys
                    .iter()
                    .map(|k| ApiConfigKey {
                        public: false,
                        env_key: k.to_string(),
                        label: k.to_string(),
                        placeholder: String::new(),
                        description: String::new(),
                    })
                    .collect(),
                default_headers: vec![],
                test_endpoint: None,
            }),
        }
    }

    fn mk_payload(labels: &[&str]) -> CustomApiPayload {
        CustomApiPayload {
            name: "MyAPI".into(),
            base_url: "https://api.example.com".into(),
            description: "".into(),
            docs_url: None,
            fields: labels
                .iter()
                .map(|l| CustomApiField {
                    label: l.to_string(),
                    value: String::new(),
                })
                .collect(),
            endpoints: vec![],
            auth: ApiAuthKind::None,
            default_headers: vec![],
            test_endpoint: None,
        }
    }

    fn mk_cfg_display(id: &str, server_id: &str, env_keys: &[&str]) -> McpConfigDisplay {
        McpConfigDisplay {
            pinned: false,
            id: id.into(),
            server_id: server_id.into(),
            server_name: "Prev".into(),
            label: id.into(),
            env_keys: env_keys.iter().map(|s| s.to_string()).collect(),
            env_masked: vec![],
            args_override: None,
            is_global: false,
            include_general: false,
            config_hash: "h".into(),
            project_ids: vec![],
            project_names: vec![],
            secrets_broken: false,
            host_sync: HostSyncMode::None,
            preferred_interface: PluginInterface::Mcp,
            registry_drift: None,
            interfaces: vec![PluginInterface::Mcp],
            effective_kind: PluginKind::Mcp,
            effective_preferred_interface: PluginInterface::Mcp,
            credential_source: CredentialSource::Stored,
            merged_into_existing: None,
            last_probes: vec![],
            auth_failure: None,
            token_probe: false,
            token_check: None,
        }
    }

    #[test]
    fn orphan_diff_returns_empty_when_no_rename() {
        // Same labels (different cases that slugify to the same key)
        // → no orphan.
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["API_KEY"]);
        let configs = vec![mk_cfg_display("cfg-1", "custom-x-abc", &["API_KEY"])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert!(orphans.is_empty(), "got: {orphans:?}");
    }

    #[test]
    fn orphan_diff_flags_renamed_field_still_in_env() {
        // Field renamed from "API_KEY" → "TOKEN" : old key still in env.
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["TOKEN"]);
        let configs = vec![mk_cfg_display("cfg-1", "custom-x-abc", &["API_KEY"])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert_eq!(orphans, vec!["API_KEY".to_string()]);
    }

    #[test]
    fn orphan_diff_flags_multiple_removed_keys_sorted_alpha() {
        let prev = mk_prev_server("custom-x-abc", &["BETA_KEY", "ALPHA_KEY", "GAMMA_KEY"]);
        let payload = mk_payload(&["NEW_NAME"]);
        let configs = vec![mk_cfg_display(
            "cfg-1",
            "custom-x-abc",
            &["BETA_KEY", "ALPHA_KEY", "GAMMA_KEY"],
        )];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        // Sorted alpha (BTreeSet ordering).
        assert_eq!(
            orphans,
            vec![
                "ALPHA_KEY".to_string(),
                "BETA_KEY".to_string(),
                "GAMMA_KEY".to_string(),
            ]
        );
    }

    #[test]
    fn orphan_diff_ignores_configs_of_other_servers() {
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["RENAMED"]);
        // Two configs: one for our server, one for a different server.
        // The other-server config has the same orphan key name — must
        // be ignored (not our problem).
        let configs = vec![mk_cfg_display("cfg-other", "custom-y-other", &["API_KEY"])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert!(orphans.is_empty(), "got: {orphans:?}");
    }

    #[test]
    fn orphan_diff_skips_removed_keys_absent_from_all_configs() {
        // Field removed at spec level but never had a stored value in
        // env → no orphan to report.
        let prev = mk_prev_server("custom-x-abc", &["UNUSED_KEY"]);
        let payload = mk_payload(&["NEW_NAME"]);
        // Config exists for our server but env_keys is empty (user
        // never filled in the field).
        let configs = vec![mk_cfg_display("cfg-1", "custom-x-abc", &[])];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert!(orphans.is_empty(), "got: {orphans:?}");
    }

    #[test]
    fn export_strips_field_values_even_when_payload_carries_them() {
        // Build a server with a spec that already has fields. The export
        // helper MUST emit fields with empty `value` regardless of any
        // stored env state — credentials never travel inside the file.
        let server = mk_prev_server("custom-test-aaa11111", &["API_KEY"]);
        let exported = build_custom_plugin_export(&server).expect("custom plugin must export");
        assert_eq!(exported.fields.len(), 1);
        assert_eq!(exported.fields[0].label, "API_KEY");
        assert_eq!(
            exported.fields[0].value, "",
            "value MUST be empty in export"
        );
    }

    #[test]
    fn export_returns_none_for_server_without_api_spec() {
        let mut server = mk_prev_server("custom-no-spec-bbb22222", &[]);
        server.api_spec = None;
        assert!(build_custom_plugin_export(&server).is_none());
    }

    #[test]
    fn sanitize_strips_values_defensively_on_import() {
        // Imported file carries values (someone hand-crafted it) →
        // sanitize_imported_payload MUST wipe.
        let payload = mk_payload(&["API_KEY", "WEBHOOK_SECRET"]);
        let mut tainted = payload.clone();
        for f in &mut tainted.fields {
            f.value = "sk-leaked-credential-123".to_string();
        }
        let sanitized = sanitize_imported_payload(tainted).unwrap();
        assert!(
            sanitized.fields.iter().all(|f| f.value.is_empty()),
            "sanitize must strip all values",
        );
    }

    #[test]
    fn sanitize_rejects_empty_name() {
        let mut payload = mk_payload(&[]);
        payload.name = "  ".into();
        let err = sanitize_imported_payload(payload).unwrap_err();
        assert!(err.contains("name"));
    }

    #[test]
    fn sanitize_rejects_empty_base_url() {
        let mut payload = mk_payload(&[]);
        payload.base_url = "".into();
        let err = sanitize_imported_payload(payload).unwrap_err();
        assert!(err.contains("base_url"));
    }

    #[test]
    fn sanitize_filename_strips_dangerous_chars() {
        assert_eq!(sanitize_filename("My API / v2.1"), "My-API-v2-1");
        assert_eq!(sanitize_filename("../../etc/passwd"), "etc-passwd");
        assert_eq!(sanitize_filename(""), "plugin");
        assert_eq!(sanitize_filename("simple-name_42"), "simple-name_42");
    }

    #[test]
    fn orphan_diff_dedup_across_multiple_configs() {
        // Same orphan key across 2 configs of the same server → return
        // once (deduplicated by the BTreeSet).
        let prev = mk_prev_server("custom-x-abc", &["API_KEY"]);
        let payload = mk_payload(&["RENAMED"]);
        let configs = vec![
            mk_cfg_display("cfg-1", "custom-x-abc", &["API_KEY"]),
            mk_cfg_display("cfg-2", "custom-x-abc", &["API_KEY"]),
        ];
        let orphans = compute_orphan_env_keys(&prev, &payload, &configs, "custom-x-abc");
        assert_eq!(orphans, vec!["API_KEY".to_string()]);
    }
}
