use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

use crate::core::crypto;
use crate::models::*;

// ─── MCP Servers ─────────────────────────────────────────────────────────────

pub fn list_servers(conn: &Connection) -> Result<Vec<McpServer>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, description, transport, command, args_json, url, source, api_spec_json
         FROM mcp_servers ORDER BY name",
    )?;

    let servers = stmt
        .query_map([], |row| {
            let transport_type: String = row.get(3)?;
            let command: Option<String> = row.get(4)?;
            let args_json: String = row.get(5)?;
            let url: Option<String> = row.get(6)?;
            let source_str: String = row.get(7)?;
            let api_spec_json: Option<String> = row.get(8)?;

            let transport = match transport_type.as_str() {
                "stdio" => McpTransport::Stdio {
                    command: command.unwrap_or_default(),
                    args: serde_json::from_str(&args_json).unwrap_or_default(),
                },
                "sse" => McpTransport::Sse {
                    url: url.unwrap_or_default(),
                },
                "streamable" => McpTransport::Streamable {
                    url: url.unwrap_or_default(),
                },
                "api_only" => McpTransport::ApiOnly,
                _ => McpTransport::Stdio {
                    command: command.unwrap_or_default(),
                    args: serde_json::from_str(&args_json).unwrap_or_default(),
                },
            };

            let source = match source_str.as_str() {
                "registry" => McpSource::Registry,
                "manual" => McpSource::Manual,
                "host_imported" => McpSource::HostImported,
                _ => McpSource::Detected,
            };

            // Parse api_spec_json — silent fallback to None on malformed JSON so
            // one corrupt row doesn't break the whole plugin list load.
            let api_spec = api_spec_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<crate::models::ApiSpec>(raw).ok());

            Ok(McpServer {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                transport,
                source,
                api_spec,
            })
        })?
        .filter_map(|r| r.ok())
        .collect();

    Ok(servers)
}

pub fn upsert_server(conn: &Connection, server: &McpServer) -> Result<()> {
    let (transport_type, command, args_json, url) = match &server.transport {
        McpTransport::Stdio { command, args } => (
            "stdio",
            Some(command.clone()),
            serde_json::to_string(args)?,
            None,
        ),
        McpTransport::Sse { url } => ("sse", None, "[]".to_string(), Some(url.clone())),
        McpTransport::Streamable { url } => {
            ("streamable", None, "[]".to_string(), Some(url.clone()))
        }
        McpTransport::ApiOnly => ("api_only", None, "[]".to_string(), None),
    };

    let source_str = match server.source {
        McpSource::Registry => "registry",
        McpSource::Detected => "detected",
        McpSource::Manual => "manual",
        McpSource::HostImported => "host_imported",
    };

    let api_spec_json = server
        .api_spec
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;

    conn.execute(
        "INSERT INTO mcp_servers (id, name, description, transport, command, args_json, url, source, api_spec_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           description = excluded.description,
           transport = excluded.transport,
           command = excluded.command,
           args_json = excluded.args_json,
           url = excluded.url,
           source = excluded.source,
           api_spec_json = excluded.api_spec_json",
        params![
            server.id,
            server.name,
            server.description,
            transport_type,
            command,
            args_json,
            url,
            source_str,
            api_spec_json,
        ],
    )?;
    Ok(())
}

#[allow(dead_code)]
pub fn delete_server(conn: &Connection, id: &str) -> Result<bool> {
    let affected = conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])?;
    Ok(affected > 0)
}

/// Re-sync registry-derived fields (`api_spec`, `description`, `transport`)
/// onto every existing DB row whose id matches a builtin definition.
///
/// **Why this exists**: when the registry gains a new field on a definition
/// (e.g. we added `api_spec` to `mcp-github` so it could power ApiCall
/// steps), users who configured GitHub *before* the registry change still
/// had the old DB row with `api_spec: None` — so the workflow wizard
/// silently filtered GitHub out of the API plugin picker. This function,
/// called on backend startup, makes the registry the source of truth for
/// system-managed fields without touching anything user-managed (env
/// secrets, labels, project links).
///
/// Only updates EXISTING rows. New registry entries the user hasn't yet
/// added stay registry-only — they appear in `mcps/registry` but not in
/// `mcps` until the user explicitly creates a config.
pub fn sync_registry_servers_to_db(
    conn: &Connection,
    registry: &[crate::models::McpDefinition],
) -> Result<usize> {
    let mut updated = 0;
    let existing = list_servers(conn)?;
    let existing_ids: std::collections::HashSet<String> =
        existing.iter().map(|s| s.id.clone()).collect();

    for def in registry {
        if !existing_ids.contains(&def.id) {
            continue;
        }
        let server = crate::models::McpServer {
            id: def.id.clone(),
            name: def.name.clone(),
            description: def.description.clone(),
            transport: def.transport.clone(),
            source: crate::models::McpSource::Registry,
            api_spec: def.api_spec.clone(),
        };
        upsert_server(conn, &server)?;
        updated += 1;
    }
    Ok(updated)
}

// ─── MCP Configs ─────────────────────────────────────────────────────────────

pub fn list_configs(conn: &Connection) -> Result<Vec<McpConfig>> {
    let mut stmt = conn.prepare(
        "SELECT id, server_id, label, env_encrypted, env_keys_json, args_override, is_global, config_hash, include_general, host_sync
         FROM mcp_configs ORDER BY label"
    )?;

    let configs: Vec<McpConfig> = stmt
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let env_keys_json: String = row.get(4)?;
            let args_str: Option<String> = row.get(5)?;
            let host_sync_str: String = row
                .get::<_, Option<String>>(9)?
                .unwrap_or_else(|| "None".to_string());

            Ok((
                id.clone(),
                McpConfig {
                    id,
                    server_id: row.get(1)?,
                    label: row.get(2)?,
                    env_keys: serde_json::from_str(&env_keys_json).unwrap_or_default(),
                    env_encrypted: row.get(3)?,
                    args_override: args_str.and_then(|s| serde_json::from_str(&s).ok()),
                    is_global: row.get::<_, i32>(6)? != 0,
                    config_hash: row.get(7)?,
                    include_general: row.get::<_, i32>(8).unwrap_or(1) != 0,
                    project_ids: vec![], // loaded below
                    host_sync: parse_host_sync(&host_sync_str),
                },
            ))
        })?
        .filter_map(|r| r.ok())
        .map(|(id, mut config)| {
            config.project_ids = list_config_project_ids(conn, &id).unwrap_or_default();
            config
        })
        .collect();

    Ok(configs)
}

pub fn get_config(conn: &Connection, id: &str) -> Result<Option<McpConfig>> {
    let configs = list_configs(conn)?;
    Ok(configs.into_iter().find(|c| c.id == id))
}

pub fn find_config_by_hash(conn: &Connection, hash: &str) -> Result<Option<McpConfig>> {
    let configs = list_configs(conn)?;
    Ok(configs.into_iter().find(|c| c.config_hash == hash))
}

pub fn insert_config(conn: &Connection, config: &McpConfig) -> Result<()> {
    let env_keys_json = serde_json::to_string(&config.env_keys)?;
    let args_json = config
        .args_override
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;

    let preferred_interface = default_plugin_interface(conn, &config.server_id)?;
    conn.execute(
        "INSERT INTO mcp_configs (id, server_id, label, env_encrypted, env_keys_json, args_override, is_global, config_hash, include_general, host_sync, preferred_interface)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            config.id,
            config.server_id,
            config.label,
            config.env_encrypted,
            env_keys_json,
            args_json,
            config.is_global as i32,
            config.config_hash,
            config.include_general as i32,
            host_sync_to_str(&config.host_sync),
            plugin_interface_to_str(preferred_interface),
        ],
    )?;

    // Insert project linkages
    for pid in &config.project_ids {
        link_config_project(conn, &config.id, pid)?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn update_config(
    conn: &Connection,
    id: &str,
    label: Option<&str>,
    env_encrypted: Option<&str>,
    env_keys: Option<&[String]>,
    args_override: Option<&Vec<String>>,
    is_global: Option<bool>,
    config_hash: Option<&str>,
    include_general: Option<bool>,
    host_sync: Option<HostSyncMode>,
    preferred_interface: Option<PluginInterface>,
) -> Result<bool> {
    // Load existing, apply changes, write back
    let existing = match get_config(conn, id)? {
        Some(c) => c,
        None => return Ok(false),
    };

    let new_label = label.unwrap_or(&existing.label);
    let new_enc = env_encrypted.unwrap_or(&existing.env_encrypted);
    let new_keys = env_keys
        .map(|k| k.to_vec())
        .unwrap_or(existing.env_keys.clone());
    let new_args = args_override.cloned().or(existing.args_override.clone());
    let new_global = is_global.unwrap_or(existing.is_global);
    let new_include_general = include_general.unwrap_or(existing.include_general);
    let new_hash = config_hash.unwrap_or(&existing.config_hash);
    let new_host_sync = host_sync.unwrap_or(existing.host_sync.clone());
    let new_preferred_interface = preferred_interface.unwrap_or(get_config_preference(conn, id)?);

    let env_keys_json = serde_json::to_string(&new_keys)?;
    let args_json = new_args.as_ref().map(serde_json::to_string).transpose()?;

    let affected = conn.execute(
        "UPDATE mcp_configs SET label = ?1, env_encrypted = ?2, env_keys_json = ?3, args_override = ?4, is_global = ?5, config_hash = ?6, include_general = ?7, host_sync = ?8, preferred_interface = ?9 WHERE id = ?10",
        params![new_label, new_enc, env_keys_json, args_json, new_global as i32, new_hash, new_include_general as i32, host_sync_to_str(&new_host_sync), plugin_interface_to_str(new_preferred_interface), id],
    )?;
    Ok(affected > 0)
}

// ─── HostSyncMode <-> string helpers ─────────────────────────────────────────

/// Serialize HostSyncMode → SQL TEXT. Stable wire format independent of
/// serde so a future enum rename doesn't break the migration.
pub fn host_sync_to_str(mode: &HostSyncMode) -> &'static str {
    match mode {
        HostSyncMode::None => "None",
        HostSyncMode::GlobalOnly => "GlobalOnly",
        HostSyncMode::MirrorAll => "MirrorAll",
    }
}

/// Parse SQL TEXT → HostSyncMode. Unknown values fall back to `None`
/// (safer than failing — preserves data, never auto-syncs).
pub fn parse_host_sync(s: &str) -> HostSyncMode {
    match s {
        "GlobalOnly" => HostSyncMode::GlobalOnly,
        "MirrorAll" => HostSyncMode::MirrorAll,
        _ => HostSyncMode::None,
    }
}

pub fn plugin_interface_to_str(interface: PluginInterface) -> &'static str {
    match interface {
        PluginInterface::Api => "api",
        PluginInterface::Mcp => "mcp",
        PluginInterface::Cli => "cli",
    }
}

pub fn parse_plugin_interface(value: &str) -> PluginInterface {
    match value {
        "api" => PluginInterface::Api,
        "cli" => PluginInterface::Cli,
        _ => PluginInterface::Mcp,
    }
}

pub fn get_config_preference(conn: &Connection, config_id: &str) -> Result<PluginInterface> {
    let value: String = conn.query_row(
        "SELECT preferred_interface FROM mcp_configs WHERE id = ?1",
        params![config_id],
        |row| row.get(0),
    )?;
    Ok(parse_plugin_interface(&value))
}

fn default_plugin_interface(conn: &Connection, server_id: &str) -> Result<PluginInterface> {
    let has_api: bool = conn.query_row(
        "SELECT api_spec_json IS NOT NULL FROM mcp_servers WHERE id = ?1",
        params![server_id],
        |row| row.get(0),
    )?;
    Ok(if has_api {
        PluginInterface::Api
    } else {
        PluginInterface::Mcp
    })
}

pub fn list_config_preferences(conn: &Connection) -> Result<HashMap<String, PluginInterface>> {
    let mut statement =
        conn.prepare("SELECT id, preferred_interface FROM mcp_configs ORDER BY id")?;
    let preferences = statement
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let value: String = row.get(1)?;
            Ok((id, parse_plugin_interface(&value)))
        })?
        .collect::<std::result::Result<HashMap<_, _>, _>>()?;
    Ok(preferences)
}

/// KT-1896 — the favourite configs. Read apart from `list_configs`, like the
/// preferred interface: an internal `McpConfig` has no use for it.
pub fn list_config_pins(conn: &Connection) -> Result<std::collections::HashSet<String>> {
    let mut statement = conn.prepare("SELECT id FROM mcp_configs WHERE pinned = 1")?;
    let pins = statement
        .query_map([], |row| row.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(pins)
}

/// Pin or unpin as favourite: nothing else about the config changes.
pub fn set_config_pinned(conn: &Connection, id: &str, pinned: bool) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE mcp_configs SET pinned = ?1 WHERE id = ?2",
        params![pinned, id],
    )?;
    Ok(affected > 0)
}

pub fn delete_config(conn: &Connection, id: &str) -> Result<bool> {
    let affected = conn.execute("DELETE FROM mcp_configs WHERE id = ?1", params![id])?;
    Ok(affected > 0)
}

// ─── Config ↔ Project linkage ────────────────────────────────────────────────

fn list_config_project_ids(conn: &Connection, config_id: &str) -> Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT project_id FROM mcp_config_projects WHERE config_id = ?1")?;
    let ids = stmt
        .query_map(params![config_id], |row| row.get(0))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(ids)
}

pub fn link_config_project(conn: &Connection, config_id: &str, project_id: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO mcp_config_projects (config_id, project_id) VALUES (?1, ?2)",
        params![config_id, project_id],
    )?;
    Ok(())
}

#[allow(dead_code)]
pub fn unlink_config_project(conn: &Connection, config_id: &str, project_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM mcp_config_projects WHERE config_id = ?1 AND project_id = ?2",
        params![config_id, project_id],
    )?;
    Ok(())
}

pub fn set_config_projects(
    conn: &Connection,
    config_id: &str,
    project_ids: &[String],
) -> Result<()> {
    conn.execute(
        "DELETE FROM mcp_config_projects WHERE config_id = ?1",
        params![config_id],
    )?;
    for pid in project_ids {
        link_config_project(conn, config_id, pid)?;
    }
    Ok(())
}

/// Get all configs linked to a specific project (including global ones)
pub fn configs_for_project(conn: &Connection, project_id: &str) -> Result<Vec<McpConfig>> {
    let all = list_configs(conn)?;
    Ok(all
        .into_iter()
        .filter(|c| c.is_global || c.project_ids.contains(&project_id.to_string()))
        .collect())
}

/// Pick THIS instance's config id for a given plugin/server, used when a
/// workflow is imported/cloned and its ApiCall steps carry the source
/// instance's `api_config_id` (a UUID meaningless here). Preference order:
/// a config scoped to `project_id`, then a global one, then any config for
/// that server. `None` when this instance has no config for the plugin (the
/// caller leaves the step's id as-is so the user picks one). Server ids
/// (`api_plugin_slug`) are stable across instances; config ids are not.
pub fn find_config_for_server(
    conn: &Connection,
    server_id: &str,
    project_id: Option<&str>,
) -> Result<Option<String>> {
    let all = list_configs(conn)?;
    if let Some(pid) = project_id {
        if let Some(c) = all
            .iter()
            .find(|c| c.server_id == server_id && c.project_ids.iter().any(|p| p == pid))
        {
            return Ok(Some(c.id.clone()));
        }
    }
    if let Some(c) = all.iter().find(|c| c.server_id == server_id && c.is_global) {
        return Ok(Some(c.id.clone()));
    }
    Ok(all
        .into_iter()
        .find(|c| c.server_id == server_id)
        .map(|c| c.id))
}

// ─── Probe results (KT-829) ──────────────────────────────────────────────────

/// Serialize `ProbeDiagnosticCode` → SQL TEXT. Stable wire format independent
/// of serde so a future enum rename doesn't break stored rows.
pub fn probe_code_to_str(code: ProbeDiagnosticCode) -> &'static str {
    match code {
        ProbeDiagnosticCode::Ok => "ok",
        ProbeDiagnosticCode::Unauthorized => "unauthorized",
        ProbeDiagnosticCode::Forbidden => "forbidden",
        ProbeDiagnosticCode::NotFound => "not_found",
        ProbeDiagnosticCode::InvalidHeader => "invalid_header",
        ProbeDiagnosticCode::UnexpectedOutput => "unexpected_output",
        ProbeDiagnosticCode::Network => "network",
        ProbeDiagnosticCode::CliMissing => "cli_missing",
        ProbeDiagnosticCode::CliVersionTooOld => "cli_version_too_old",
        ProbeDiagnosticCode::CliNotAuthenticated => "cli_not_authenticated",
        ProbeDiagnosticCode::Other => "other",
    }
}

/// Parse SQL TEXT → `ProbeDiagnosticCode`. Unknown values fall back to
/// `Other` — safer than failing a whole config list over one stale row.
pub fn parse_probe_code(value: &str) -> ProbeDiagnosticCode {
    match value {
        "ok" => ProbeDiagnosticCode::Ok,
        "unauthorized" => ProbeDiagnosticCode::Unauthorized,
        "forbidden" => ProbeDiagnosticCode::Forbidden,
        "not_found" => ProbeDiagnosticCode::NotFound,
        "invalid_header" => ProbeDiagnosticCode::InvalidHeader,
        "unexpected_output" => ProbeDiagnosticCode::UnexpectedOutput,
        "network" => ProbeDiagnosticCode::Network,
        "cli_missing" => ProbeDiagnosticCode::CliMissing,
        "cli_version_too_old" => ProbeDiagnosticCode::CliVersionTooOld,
        "cli_not_authenticated" => ProbeDiagnosticCode::CliNotAuthenticated,
        _ => ProbeDiagnosticCode::Other,
    }
}

/// Persist (overwrite) the last probe result for one config's access
/// (`"api"` / `"mcp"` / `"cli"`).
pub fn upsert_probe_result(
    conn: &Connection,
    config_id: &str,
    access: &str,
    ok: bool,
    code: ProbeDiagnosticCode,
    summary: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO mcp_probe_results (config_id, access, ok, code, summary, tested_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(config_id, access) DO UPDATE SET
           ok = excluded.ok,
           code = excluded.code,
           summary = excluded.summary,
           tested_at = excluded.tested_at",
        params![
            config_id,
            access,
            ok as i32,
            probe_code_to_str(code),
            summary,
            chrono::Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Every config's last probe results, keyed by `config_id`. Loaded once and
/// reused across every row in `list_configs_display` to avoid a query per
/// config.
fn list_last_probes(conn: &Connection) -> Result<HashMap<String, Vec<McpLastProbe>>> {
    let mut stmt = conn
        .prepare("SELECT config_id, access, ok, code, summary, tested_at FROM mcp_probe_results")?;
    let rows = stmt.query_map([], |row| {
        let config_id: String = row.get(0)?;
        let access: String = row.get(1)?;
        let ok: i32 = row.get(2)?;
        let code: String = row.get(3)?;
        let summary: String = row.get(4)?;
        let tested_at: String = row.get(5)?;
        Ok((
            config_id,
            McpLastProbe {
                access,
                ok: ok != 0,
                code: parse_probe_code(&code),
                summary,
                tested_at,
            },
        ))
    })?;
    let mut by_config: HashMap<String, Vec<McpLastProbe>> = HashMap::new();
    for row in rows {
        let (config_id, probe) = row?;
        by_config.entry(config_id).or_default().push(probe);
    }
    Ok(by_config)
}

// ─── Auth failures (KT-1524) ─────────────────────────────────────────────────

fn auth_failure_kind_to_str(kind: McpAuthFailureKind) -> &'static str {
    match kind {
        McpAuthFailureKind::Refused => "refused",
        McpAuthFailureKind::Forbidden => "forbidden",
        McpAuthFailureKind::RefreshFailed => "refresh_failed",
    }
}

fn parse_auth_failure_kind(value: &str) -> McpAuthFailureKind {
    match value {
        "forbidden" => McpAuthFailureKind::Forbidden,
        "refresh_failed" => McpAuthFailureKind::RefreshFailed,
        _ => McpAuthFailureKind::Refused,
    }
}

/// Record (overwrite) the credential refusal of one config. A config deleted
/// meanwhile is not an error: there is nothing left to flag.
pub fn record_auth_failure(
    conn: &Connection,
    config_id: &str,
    kind: McpAuthFailureKind,
    http_status: Option<u16>,
    message: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO mcp_auth_failures (config_id, kind, http_status, message, failed_at)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM mcp_configs WHERE id = ?1)
         ON CONFLICT(config_id) DO UPDATE SET
           kind = excluded.kind,
           http_status = excluded.http_status,
           message = excluded.message,
           failed_at = excluded.failed_at",
        params![
            config_id,
            auth_failure_kind_to_str(kind),
            http_status.map(i64::from),
            message,
            chrono::Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Forget the refusal of one config: its credentials just worked.
pub fn clear_auth_failure(conn: &Connection, config_id: &str) -> Result<bool> {
    let removed = conn.execute(
        "DELETE FROM mcp_auth_failures WHERE config_id = ?1",
        params![config_id],
    )?;
    Ok(removed > 0)
}

/// The last refusal of one config, `None` while its credentials are not refused.
pub fn get_auth_failure(conn: &Connection, config_id: &str) -> Result<Option<McpAuthFailure>> {
    Ok(list_auth_failures(conn)?.remove(config_id))
}

/// Every refused config's last refusal, keyed by `config_id`.
pub fn list_auth_failures(conn: &Connection) -> Result<HashMap<String, McpAuthFailure>> {
    let mut stmt = conn.prepare(
        "SELECT config_id, kind, http_status, message, failed_at FROM mcp_auth_failures",
    )?;
    let rows = stmt.query_map([], |row| {
        let config_id: String = row.get(0)?;
        let kind: String = row.get(1)?;
        let http_status: Option<i64> = row.get(2)?;
        Ok((
            config_id,
            McpAuthFailure {
                kind: parse_auth_failure_kind(&kind),
                http_status: http_status.and_then(|status| u16::try_from(status).ok()),
                message: row.get(3)?,
                failed_at: row.get(4)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
}

// ─── Token checks (KT-1692) ──────────────────────────────────────────────────

fn token_outcome_to_str(outcome: McpTokenCheckOutcome) -> &'static str {
    match outcome {
        McpTokenCheckOutcome::Ok => "ok",
        McpTokenCheckOutcome::Refused => "refused",
        McpTokenCheckOutcome::Inconclusive => "inconclusive",
    }
}

fn parse_token_outcome(value: &str) -> Option<McpTokenCheckOutcome> {
    match value {
        "ok" => Some(McpTokenCheckOutcome::Ok),
        "refused" => Some(McpTokenCheckOutcome::Refused),
        "inconclusive" => Some(McpTokenCheckOutcome::Inconclusive),
        _ => None,
    }
}

/// Store the answer of one proactive probe at `at`. A good answer also moves
/// `last_good_at`; any other keeps the date of the last good one. A config
/// deleted meanwhile is not an error: there is nothing left to record.
pub fn record_token_check(
    conn: &Connection,
    config_id: &str,
    outcome: McpTokenCheckOutcome,
    detail: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let at = at.to_rfc3339();
    let good = (outcome == McpTokenCheckOutcome::Ok).then(|| at.clone());
    conn.execute(
        "INSERT INTO mcp_token_checks (config_id, checked_at, outcome, detail, last_good_at)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM mcp_configs WHERE id = ?1)
         ON CONFLICT(config_id) DO UPDATE SET
           checked_at = excluded.checked_at,
           outcome = excluded.outcome,
           detail = excluded.detail,
           last_good_at = COALESCE(excluded.last_good_at, mcp_token_checks.last_good_at)",
        params![config_id, at, token_outcome_to_str(outcome), detail, good],
    )?;
    Ok(())
}

/// A real call just worked: the connection's token was good at `at`. Keeps the
/// "last good call" of a connection that has no probe.
pub fn mark_good_call(
    conn: &Connection,
    config_id: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO mcp_token_checks (config_id, last_good_at)
         SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM mcp_configs WHERE id = ?1)
         ON CONFLICT(config_id) DO UPDATE SET last_good_at = excluded.last_good_at",
        params![config_id, at.to_rfc3339()],
    )?;
    Ok(())
}

fn token_check_from_row(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<McpTokenCheck> {
    let outcome: Option<String> = row.get(offset)?;
    Ok(McpTokenCheck {
        outcome: outcome.as_deref().and_then(parse_token_outcome),
        detail: row.get(offset + 1)?,
        checked_at: row.get(offset + 2)?,
        last_good_at: row.get(offset + 3)?,
    })
}

/// The stored check of one config, `None` when it was never probed nor called.
pub fn get_token_check(conn: &Connection, config_id: &str) -> Result<Option<McpTokenCheck>> {
    Ok(conn
        .query_row(
            "SELECT outcome, detail, checked_at, last_good_at FROM mcp_token_checks
             WHERE config_id = ?1",
            params![config_id],
            |row| token_check_from_row(row, 0),
        )
        .optional()?)
}

/// Every config's stored check, keyed by `config_id`.
pub fn list_token_checks(conn: &Connection) -> Result<HashMap<String, McpTokenCheck>> {
    let mut stmt = conn.prepare(
        "SELECT config_id, outcome, detail, checked_at, last_good_at FROM mcp_token_checks",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, token_check_from_row(row, 1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
}

// ─── Display helpers ─────────────────────────────────────────────────────────

/// Build McpConfigDisplay list with masked secrets and server names.
/// Pass `secret` to detect broken encryption (secrets_broken flag).
pub fn list_configs_display(
    conn: &Connection,
    secret: Option<&str>,
) -> Result<Vec<McpConfigDisplay>> {
    let configs = list_configs(conn)?;
    let mut last_probes = list_last_probes(conn)?;
    let mut auth_failures = list_auth_failures(conn)?;
    let mut token_checks = list_token_checks(conn)?;
    let preferences = list_config_preferences(conn)?;
    let pins = list_config_pins(conn)?;
    let servers = list_servers(conn)?;
    let registry = crate::core::registry::builtin_registry();

    let projects = crate::db::projects::list_projects(conn)?;
    let project_map: HashMap<String, String> = projects
        .into_iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();

    let server_map: HashMap<String, &McpServer> =
        servers.iter().map(|s| (s.id.clone(), s)).collect();
    let registry_map: HashMap<String, &McpDefinition> = registry
        .iter()
        .map(|definition| (definition.id.clone(), definition))
        .collect();

    Ok(configs
        .into_iter()
        .map(|c| {
            let preferred_interface = preferences.get(&c.id).copied().unwrap_or_default();
            let env_masked: Vec<McpEnvEntry> = c
                .env_keys
                .iter()
                .map(|k| McpEnvEntry {
                    key: k.clone(),
                    masked_value: "••••••".to_string(),
                })
                .collect();

            let project_names: Vec<String> = c
                .project_ids
                .iter()
                .filter_map(|pid| project_map.get(pid).cloned())
                .collect();

            // Detect broken encryption: env_keys exist but decryption fails
            let secrets_broken = if !c.env_keys.is_empty() && !c.env_encrypted.is_empty() {
                if let Some(s) = secret {
                    decrypt_env(&c.env_encrypted, s).is_err()
                } else {
                    false
                }
            } else {
                false
            };

            let (interfaces, effective_kind, credential_source) = match server_map.get(&c.server_id)
            {
                Some(server) => (
                    crate::core::registry::available_plugin_interfaces(server),
                    crate::core::registry::effective_plugin_kind(server),
                    crate::core::registry::credential_source(server),
                ),
                // Orphaned config (server row missing): no capability to
                // offer, badge falls back to the same default the frontend
                // used when it couldn't resolve a registry descriptor.
                None => (
                    Vec::new(),
                    PluginKind::default(),
                    CredentialSource::default(),
                ),
            };
            let effective_preferred_interface = if interfaces.contains(&preferred_interface) {
                preferred_interface
            } else {
                interfaces.first().copied().unwrap_or_default()
            };

            let registry_drift = server_map.get(&c.server_id).and_then(|server| {
                if server.source != McpSource::Registry {
                    return None;
                }
                let mut stored_env_keys = c.env_keys.clone();
                stored_env_keys.sort();
                stored_env_keys.dedup();
                match registry_map.get(&c.server_id) {
                    Some(definition) => {
                        let mut expected_env_keys = definition.env_keys.clone();
                        if let Some(ApiSpec {
                            auth:
                                ApiAuthKind::CliToken {
                                    fallback_env_key: Some(fallback),
                                    ..
                                },
                            ..
                        }) = definition.api_spec.as_ref()
                        {
                            expected_env_keys.push(fallback.clone());
                        }
                        expected_env_keys.sort();
                        expected_env_keys.dedup();
                        let unexpected_env_keys = stored_env_keys
                            .iter()
                            .filter(|key| !expected_env_keys.contains(key))
                            .cloned()
                            .collect::<Vec<_>>();
                        let missing_env_keys = expected_env_keys
                            .iter()
                            .filter(|key| !stored_env_keys.contains(key))
                            .cloned()
                            .collect::<Vec<_>>();
                        if unexpected_env_keys.is_empty() && missing_env_keys.is_empty() {
                            None
                        } else {
                            Some(McpConfigRegistryDrift {
                                orphaned: false,
                                stored_env_keys,
                                expected_env_keys,
                                unexpected_env_keys,
                                missing_env_keys,
                                replacement_server_id: None,
                            })
                        }
                    }
                    None => Some(McpConfigRegistryDrift {
                        orphaned: true,
                        stored_env_keys,
                        expected_env_keys: vec![],
                        unexpected_env_keys: c.env_keys.clone(),
                        missing_env_keys: vec![],
                        replacement_server_id: crate::core::registry::legacy_registry_replacement(
                            &c.server_id,
                        )
                        .map(str::to_owned),
                    }),
                }
            });

            let config_last_probes = last_probes.remove(&c.id).unwrap_or_default();
            let auth_failure = auth_failures.remove(&c.id);
            let token_check = token_checks.remove(&c.id);
            let token_probe = server_map
                .get(&c.server_id)
                .is_some_and(|server| crate::core::registry::has_token_probe(server));
            let pinned = pins.contains(&c.id);

            McpConfigDisplay {
                id: c.id,
                server_id: c.server_id.clone(),
                server_name: server_map
                    .get(&c.server_id)
                    .map(|server| server.name.clone())
                    .unwrap_or_else(|| c.server_id.clone()),
                label: c.label,
                env_keys: c.env_keys,
                env_masked,
                args_override: c.args_override,
                is_global: c.is_global,
                include_general: c.include_general,
                config_hash: c.config_hash,
                project_ids: c.project_ids,
                project_names,
                secrets_broken,
                host_sync: c.host_sync,
                pinned,
                preferred_interface,
                registry_drift,
                interfaces,
                effective_kind,
                effective_preferred_interface,
                credential_source,
                merged_into_existing: None,
                last_probes: config_last_probes,
                auth_failure,
                token_probe,
                token_check,
            }
        })
        .collect())
}

// ─── Config hash computation ─────────────────────────────────────────────────

/// Compute a deduplication hash from the server command+args+env values.
/// Two configs with the same hash are functionally identical.
pub fn compute_config_hash(
    server: &McpServer,
    env: &HashMap<String, String>,
    args_override: Option<&Vec<String>>,
) -> String {
    use std::collections::BTreeMap;
    let mut parts = vec![];

    // Transport identity
    match &server.transport {
        McpTransport::Stdio { command, args } => {
            parts.push(format!("stdio:{}:{}", command, args.join(",")));
        }
        McpTransport::Sse { url } => parts.push(format!("sse:{}", url)),
        McpTransport::Streamable { url } => parts.push(format!("streamable:{}", url)),
        // API-only plugins use the server id as identity — they can't
        // collide with MCP-transport configs because the env keys differ.
        McpTransport::ApiOnly => parts.push(format!("api_only:{}", server.id)),
    }

    // Args override
    if let Some(args) = args_override {
        parts.push(format!("args:{}", args.join(",")));
    }

    // Env values sorted by key for determinism
    let sorted: BTreeMap<_, _> = env.iter().collect();
    for (k, v) in sorted {
        parts.push(format!("{}={}", k, v));
    }

    // Simple hash: use first 16 chars of hex-encoded digest
    let input = parts.join("|");
    simple_hash(&input)
}

/// Simple string hash (not cryptographic, just for dedup grouping)
fn simple_hash(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325; // FNV-1a offset basis
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3); // FNV-1a prime
    }
    format!("{:016x}", hash)
}

// ─── Encrypt/decrypt env helpers ─────────────────────────────────────────────

pub fn encrypt_env(env: &HashMap<String, String>, secret: &str) -> Result<String, String> {
    if env.is_empty() {
        return Ok(String::new());
    }
    let json = serde_json::to_string(env).map_err(|e| e.to_string())?;
    let key = crypto::parse_secret(secret)?;
    crypto::encrypt(&json, &key)
}

pub fn decrypt_env(encrypted: &str, secret: &str) -> Result<HashMap<String, String>, String> {
    if encrypted.is_empty() {
        return Ok(HashMap::new());
    }
    let key = crypto::parse_secret(secret)?;
    let json = crypto::decrypt(encrypted, &key)?;
    serde_json::from_str(&json).map_err(|e| format!("Invalid env JSON: {}", e))
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::models::{HostSyncMode, McpServer, McpSource, McpTransport};

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn
    }

    fn mk_server(id: &str) -> McpServer {
        McpServer {
            id: id.into(),
            name: format!("Server-{id}"),
            description: "Test".into(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: vec![],
            },
            source: McpSource::Registry,
            api_spec: None,
        }
    }

    #[test]
    fn every_probe_code_reads_back_from_its_stored_text() {
        use ProbeDiagnosticCode::*;
        for code in [
            Ok,
            Unauthorized,
            Forbidden,
            NotFound,
            InvalidHeader,
            UnexpectedOutput,
            Network,
            CliMissing,
            CliVersionTooOld,
            CliNotAuthenticated,
            Other,
        ] {
            assert_eq!(parse_probe_code(probe_code_to_str(code)), code);
        }
        assert_eq!(parse_probe_code("a value of a later version"), Other);
    }

    #[test]
    fn every_auth_failure_kind_reads_back_from_its_stored_text() {
        use McpAuthFailureKind::*;
        for kind in [Refused, Forbidden, RefreshFailed] {
            assert_eq!(
                parse_auth_failure_kind(auth_failure_kind_to_str(kind)),
                kind
            );
        }
        assert_eq!(
            parse_auth_failure_kind("a value of a later version"),
            Refused
        );
    }

    #[test]
    fn list_servers_empty_returns_empty_vec() {
        let conn = test_conn();
        assert!(list_servers(&conn).unwrap().is_empty());
    }

    #[test]
    fn upsert_then_list_returns_one_row() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("s-1")).unwrap();
        let list = list_servers(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "s-1");
    }

    #[test]
    fn upsert_is_idempotent_on_same_id() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("s-x")).unwrap();
        let mut server = mk_server("s-x");
        server.description = "Updated".into();
        upsert_server(&conn, &server).unwrap();
        let list = list_servers(&conn).unwrap();
        assert_eq!(list.len(), 1, "idempotent upsert must not duplicate");
        assert_eq!(list[0].description, "Updated");
    }

    #[test]
    fn delete_server_unknown_returns_false() {
        let conn = test_conn();
        let removed = delete_server(&conn, "nope").unwrap();
        assert!(!removed);
    }

    #[test]
    fn delete_server_existing_returns_true_and_removes_row() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("s-del")).unwrap();
        let removed = delete_server(&conn, "s-del").unwrap();
        assert!(removed);
        assert!(list_servers(&conn).unwrap().is_empty());
    }

    #[test]
    fn list_configs_empty_returns_empty_vec() {
        let conn = test_conn();
        assert!(list_configs(&conn).unwrap().is_empty());
    }

    #[test]
    fn get_config_unknown_returns_none() {
        let conn = test_conn();
        assert!(get_config(&conn, "nope").unwrap().is_none());
    }

    #[test]
    fn find_config_by_hash_unknown_returns_none() {
        let conn = test_conn();
        assert!(find_config_by_hash(&conn, "deadbeef").unwrap().is_none());
    }

    #[test]
    fn insert_config_then_find_by_hash() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("s-cfg")).unwrap();
        let cfg = crate::models::McpConfig {
            id: "cfg-1".into(),
            server_id: "s-cfg".into(),
            label: "Prod".into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted: "x".into(),
            args_override: None,
            is_global: false,
            config_hash: "abcdef".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        insert_config(&conn, &cfg).unwrap();

        let found = find_config_by_hash(&conn, "abcdef").unwrap();
        assert!(found.is_some());
        assert_eq!(found.unwrap().label, "Prod");
    }

    #[test]
    fn find_config_for_server_prefers_project_then_global_then_any() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("gh")).unwrap();
        upsert_server(&conn, &mk_server("jira")).unwrap();
        let mk = |id: &str, server: &str, global: bool| crate::models::McpConfig {
            id: id.into(),
            server_id: server.into(),
            label: "L".into(),
            env_keys: vec![],
            env_encrypted: "x".into(),
            args_override: None,
            is_global: global,
            config_hash: id.into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        conn.execute("INSERT INTO projects (id, name, path, created_at, updated_at) VALUES ('proj-1','Test','/tmp/proj1','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')", []).unwrap();
        insert_config(&conn, &mk("gh-global", "gh", true)).unwrap();
        insert_config(&conn, &mk("gh-proj", "gh", false)).unwrap();
        link_config_project(&conn, "gh-proj", "proj-1").unwrap();
        insert_config(&conn, &mk("jira-1", "jira", true)).unwrap();

        // Project-scoped config wins for that project.
        assert_eq!(
            find_config_for_server(&conn, "gh", Some("proj-1"))
                .unwrap()
                .as_deref(),
            Some("gh-proj")
        );
        // No project → prefer the global config for the server.
        assert_eq!(
            find_config_for_server(&conn, "gh", None)
                .unwrap()
                .as_deref(),
            Some("gh-global")
        );
        // Unknown project → falls back to the global config.
        assert_eq!(
            find_config_for_server(&conn, "gh", Some("other"))
                .unwrap()
                .as_deref(),
            Some("gh-global")
        );
        // A different server resolves to its own config.
        assert_eq!(
            find_config_for_server(&conn, "jira", None)
                .unwrap()
                .as_deref(),
            Some("jira-1")
        );
        // No config for the plugin → None (caller leaves the step id untouched).
        assert!(find_config_for_server(&conn, "slack", None)
            .unwrap()
            .is_none());
    }

    #[test]
    fn update_config_unknown_id_returns_false() {
        let conn = test_conn();
        let changed = update_config(
            &conn,
            "nope",
            Some("X"),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(!changed);
    }

    #[test]
    fn delete_config_unknown_returns_false() {
        let conn = test_conn();
        assert!(!delete_config(&conn, "nope").unwrap());
    }

    /// Helper: seed a server + one config whose env is encrypted under `secret`.
    fn seed_encrypted_config(conn: &Connection, secret: &str, id: &str) {
        upsert_server(conn, &mk_server("srv")).ok();
        let mut env = HashMap::new();
        env.insert("TOKEN".to_string(), "s3cr3t".to_string());
        let enc = encrypt_env(&env, secret).unwrap();
        let cfg = crate::models::McpConfig {
            id: id.into(),
            server_id: "srv".into(),
            label: "L".into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted: enc,
            args_override: None,
            is_global: false,
            config_hash: id.into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        insert_config(conn, &cfg).unwrap();
    }

    #[test]
    fn encrypt_env_empty_map_returns_empty_string() {
        // Empty env → "" so the reconciler/locked-state treat it as "no secret".
        let secret = crypto::generate_secret();
        assert_eq!(encrypt_env(&HashMap::new(), &secret).unwrap(), "");
    }

    #[test]
    fn encrypt_then_decrypt_env_roundtrips() {
        let secret = crypto::generate_secret();
        let mut env = HashMap::new();
        env.insert("A".to_string(), "1".to_string());
        env.insert("B".to_string(), "two".to_string());
        let enc = encrypt_env(&env, &secret).unwrap();
        assert_eq!(decrypt_env(&enc, &secret).unwrap(), env);
    }

    /// The locked-state AUTHORITY: `secrets_broken` must be TRUE exactly when the
    /// active key cannot decrypt a config that has secrets — this is what the UI
    /// renders as "🔒 needs re-key" and what proves nothing was silently lost.
    #[test]
    fn list_display_flags_broken_only_for_undecryptable_rows() {
        let conn = test_conn();
        let good = crypto::generate_secret();
        let wrong = crypto::generate_secret();
        seed_encrypted_config(&conn, &good, "cfg-good");

        // Right key → not broken.
        let disp = list_configs_display(&conn, Some(&good)).unwrap();
        assert_eq!(disp.len(), 1);
        assert!(!disp[0].secrets_broken, "correct key must NOT flag broken");

        // Wrong key → broken (locked): the row is present, ciphertext intact,
        // just not decryptable — exactly the recoverable-by-re-key state.
        let disp_wrong = list_configs_display(&conn, Some(&wrong)).unwrap();
        assert!(
            disp_wrong[0].secrets_broken,
            "wrong key MUST flag broken/locked"
        );
    }

    #[test]
    fn list_display_not_broken_when_no_secrets_present() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("srv")).unwrap();
        // A config with NO env_keys / empty ciphertext is never "broken".
        let cfg = crate::models::McpConfig {
            id: "cfg-empty".into(),
            server_id: "srv".into(),
            label: "L".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "h".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        insert_config(&conn, &cfg).unwrap();
        let disp = list_configs_display(&conn, Some(&crypto::generate_secret())).unwrap();
        assert!(!disp[0].secrets_broken, "a keyless config is never broken");
    }

    #[test]
    fn list_display_no_active_key_does_not_false_flag_broken() {
        // When no key is available (None), we can't prove a row is broken, so we
        // must NOT mark it broken (avoids a scary false "locked" with no key).
        let conn = test_conn();
        let good = crypto::generate_secret();
        seed_encrypted_config(&conn, &good, "cfg-x");
        let disp = list_configs_display(&conn, None).unwrap();
        assert!(
            !disp[0].secrets_broken,
            "no active key → do not false-flag broken"
        );
    }

    // ── KT-829: last probe result, persisted per (config, access) ────────

    #[test]
    fn upsert_probe_result_is_read_back_by_list_configs_display() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("srv-probe")).unwrap();
        let cfg = crate::models::McpConfig {
            id: "cfg-probe".into(),
            server_id: "srv-probe".into(),
            label: "L".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "h-probe".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        insert_config(&conn, &cfg).unwrap();

        upsert_probe_result(
            &conn,
            "cfg-probe",
            "api",
            true,
            ProbeDiagnosticCode::Ok,
            "GET /me authenticated successfully",
        )
        .unwrap();
        upsert_probe_result(
            &conn,
            "cfg-probe",
            "cli",
            false,
            ProbeDiagnosticCode::CliNotAuthenticated,
            "`glab auth status` did not confirm an active session",
        )
        .unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        let mut probes = display[0].last_probes.clone();
        probes.sort_by(|a, b| a.access.cmp(&b.access));
        assert_eq!(probes.len(), 2);
        assert_eq!(probes[0].access, "api");
        assert!(probes[0].ok);
        assert_eq!(probes[0].code, ProbeDiagnosticCode::Ok);
        assert_eq!(probes[1].access, "cli");
        assert!(!probes[1].ok);
        assert_eq!(probes[1].code, ProbeDiagnosticCode::CliNotAuthenticated);
    }

    #[test]
    fn upsert_probe_result_overwrites_the_previous_result_for_the_same_access() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("srv-probe-2")).unwrap();
        let cfg = crate::models::McpConfig {
            id: "cfg-probe-2".into(),
            server_id: "srv-probe-2".into(),
            label: "L".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "h-probe-2".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        insert_config(&conn, &cfg).unwrap();

        upsert_probe_result(
            &conn,
            "cfg-probe-2",
            "api",
            false,
            ProbeDiagnosticCode::Unauthorized,
            "first attempt",
        )
        .unwrap();
        upsert_probe_result(
            &conn,
            "cfg-probe-2",
            "api",
            true,
            ProbeDiagnosticCode::Ok,
            "second attempt",
        )
        .unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        assert_eq!(
            display[0].last_probes.len(),
            1,
            "a re-test overwrites the row, it does not accumulate history"
        );
        assert!(display[0].last_probes[0].ok);
        assert_eq!(display[0].last_probes[0].summary, "second attempt");
    }

    #[test]
    fn list_configs_display_has_no_probes_for_a_never_tested_config() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("srv-untested")).unwrap();
        let cfg = crate::models::McpConfig {
            id: "cfg-untested".into(),
            server_id: "srv-untested".into(),
            label: "L".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "h-untested".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::GlobalOnly,
            include_general: true,
        };
        insert_config(&conn, &cfg).unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        assert!(display[0].last_probes.is_empty());
    }

    #[test]
    fn list_display_reports_decryptable_registry_env_key_drift_without_rewriting_it() {
        let conn = test_conn();
        let secret = crypto::generate_secret();
        let definition = crate::core::registry::builtin_registry()
            .into_iter()
            .find(|definition| definition.id == "api-chartbeat")
            .unwrap();
        upsert_server(
            &conn,
            &McpServer {
                id: definition.id.clone(),
                name: definition.name,
                description: definition.description,
                transport: definition.transport,
                source: McpSource::Registry,
                api_spec: definition.api_spec,
            },
        )
        .unwrap();
        let mut env = HashMap::new();
        env.insert("CHARTBEAT_API_KEY".into(), "still-decryptable".into());
        env.insert("LEGACY_HOST".into(), "example.test".into());
        let config = McpConfig {
            id: "drifted-chartbeat".into(),
            server_id: "api-chartbeat".into(),
            label: "Chartbeat legacy".into(),
            env_keys: vec!["CHARTBEAT_API_KEY".into(), "LEGACY_HOST".into()],
            env_encrypted: encrypt_env(&env, &secret).unwrap(),
            args_override: None,
            is_global: false,
            config_hash: "drifted-chartbeat".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: true,
        };
        insert_config(&conn, &config).unwrap();

        let display = list_configs_display(&conn, Some(&secret)).unwrap();
        assert!(!display[0].secrets_broken, "the ciphertext remains valid");
        let drift = display[0].registry_drift.as_ref().unwrap();
        assert!(!drift.orphaned);
        assert_eq!(
            drift.stored_env_keys,
            vec!["CHARTBEAT_API_KEY", "LEGACY_HOST"]
        );
        assert_eq!(
            drift.expected_env_keys,
            vec!["CHARTBEAT_API_KEY", "CHARTBEAT_HOST"]
        );
        assert_eq!(drift.unexpected_env_keys, vec!["LEGACY_HOST"]);
        assert_eq!(drift.missing_env_keys, vec!["CHARTBEAT_HOST"]);
        assert_eq!(
            get_config(&conn, "drifted-chartbeat")
                .unwrap()
                .unwrap()
                .env_keys,
            config.env_keys,
            "display diagnostics must never remap stored keys"
        );
    }

    #[test]
    fn list_display_signals_known_orphaned_registry_id_and_replacement() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("mcp-microsoft-365")).unwrap();
        let config = McpConfig {
            id: "legacy-m365".into(),
            server_id: "mcp-microsoft-365".into(),
            label: "Microsoft 365 legacy".into(),
            env_keys: vec!["MICROSOFT_CLIENT_ID".into()],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "legacy-m365".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: true,
        };
        insert_config(&conn, &config).unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        let drift = display[0].registry_drift.as_ref().unwrap();
        assert!(drift.orphaned);
        assert_eq!(
            drift.replacement_server_id.as_deref(),
            Some("api-microsoft-365")
        );
        assert_eq!(drift.stored_env_keys, vec!["MICROSOFT_CLIENT_ID"]);
    }

    #[test]
    fn list_display_does_not_apply_registry_contract_to_manual_servers() {
        let conn = test_conn();
        let mut server = mk_server("manual-plugin");
        server.source = McpSource::Manual;
        upsert_server(&conn, &server).unwrap();
        let config = McpConfig {
            id: "manual-config".into(),
            server_id: server.id,
            label: "Manual".into(),
            env_keys: vec!["ANY_CUSTOM_KEY".into()],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "manual-config".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: true,
        };
        insert_config(&conn, &config).unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        assert!(display[0].registry_drift.is_none());
    }

    #[test]
    fn list_display_accepts_optional_cli_fallback_declared_by_registry_auth() {
        let conn = test_conn();
        let definition = crate::core::registry::builtin_registry()
            .into_iter()
            .find(|definition| definition.id == "mcp-fastly")
            .unwrap();
        upsert_server(
            &conn,
            &McpServer {
                id: definition.id.clone(),
                name: definition.name,
                description: definition.description,
                transport: definition.transport,
                source: McpSource::Registry,
                api_spec: definition.api_spec,
            },
        )
        .unwrap();
        let config = McpConfig {
            id: "fastly-fallback".into(),
            server_id: "mcp-fastly".into(),
            label: "Fastly".into(),
            env_keys: vec!["FASTLY_API_TOKEN".into()],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "fastly-fallback".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: true,
        };
        insert_config(&conn, &config).unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        assert!(display[0].registry_drift.is_none());
    }

    #[test]
    fn decrypt_env_empty_returns_empty_hashmap() {
        let secret = crypto::generate_secret();
        let result = decrypt_env("", &secret).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn decrypt_env_garbage_ciphertext_returns_err() {
        let secret = crypto::generate_secret();
        let result = decrypt_env("not-base64-and-not-ciphertext", &secret);
        assert!(result.is_err());
    }

    #[test]
    fn decrypt_env_with_bogus_secret_returns_err() {
        let result = decrypt_env("some-ciphertext", "not-a-hex-secret");
        assert!(result.is_err());
    }

    #[test]
    fn encrypt_decrypt_env_roundtrip() {
        let secret = crypto::generate_secret();
        let key = crypto::parse_secret(&secret).unwrap();

        let mut env = HashMap::new();
        env.insert("TOKEN".to_string(), "secret-value-42".to_string());
        env.insert("API_KEY".to_string(), "another-secret".to_string());

        let json = serde_json::to_string(&env).unwrap();
        let encrypted = crypto::encrypt(&json, &key).unwrap();

        let decrypted = decrypt_env(&encrypted, &secret).unwrap();
        assert_eq!(decrypted, env);
    }
}
