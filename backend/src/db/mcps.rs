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
    write_server(conn, server, true)
}

/// Adds a server under a fresh id: an id already taken fails, never replaces
/// the server another config runs (KT-2333).
pub fn insert_new_server(conn: &Connection, server: &McpServer) -> Result<()> {
    write_server(conn, server, false)
}

fn write_server(conn: &Connection, server: &McpServer, replace: bool) -> Result<()> {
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

    let on_conflict = if replace {
        " ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           description = excluded.description,
           transport = excluded.transport,
           command = excluded.command,
           args_json = excluded.args_json,
           url = excluded.url,
           source = excluded.source,
           api_spec_json = excluded.api_spec_json"
    } else {
        ""
    };
    // A new row records what this binary ships for it; only a sync moves it.
    let shipped = crate::core::plugin_launch::shipped(&server.id)
        .map(serde_json::to_string)
        .transpose()?;
    conn.execute(
        &format!(
            "INSERT INTO mcp_servers (id, name, description, transport, command, args_json, url, source, api_spec_json, shipped_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10){on_conflict}"
        ),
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
            shipped,
        ],
    )?;
    Ok(())
}

/// The catalogue entry a sync last recorded for each server row (KT-2355).
fn recorded_shipped(
    conn: &Connection,
) -> Result<HashMap<String, crate::core::plugin_launch::Shipped>> {
    let rows: Vec<(String, String)> = conn
        .prepare("SELECT id, shipped_json FROM mcp_servers WHERE shipped_json IS NOT NULL")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, json)| Some((id, serde_json::from_str(&json).ok()?)))
        .collect())
}

#[allow(dead_code)]
pub(crate) fn delete_server(conn: &Connection, id: &str) -> Result<bool> {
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
///
/// KT-2355: a row whose launch moves, or whose declared keys change, keeps
/// each approval of it, under `secret`, as a key rotation does: Kronn changed
/// the launch, not a caller ([`carried_launch_ids`]). Each row then records
/// the catalogue entry it was synced to. Without a key the launch and that
/// record stay as stored until one is back. One savepoint.
pub fn sync_registry_servers_to_db(
    conn: &Connection,
    registry: &[crate::models::McpDefinition],
    secret: Option<&str>,
    enrolled: bool,
) -> Result<usize> {
    conn.execute_batch("SAVEPOINT registry_sync")?;
    match sync_registry_rows(conn, registry, secret, enrolled) {
        Ok(updated) => {
            conn.execute_batch("RELEASE registry_sync")?;
            Ok(updated)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK TO registry_sync; RELEASE registry_sync");
            Err(error)
        }
    }
}

fn sync_registry_rows(
    conn: &Connection,
    registry: &[crate::models::McpDefinition],
    secret: Option<&str>,
    enrolled: bool,
) -> Result<usize> {
    let mut updated = 0;
    let existing: HashMap<String, McpServer> = list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let recorded = recorded_shipped(conn)?;

    for def in registry {
        let Some(stored) = existing.get(&def.id) else {
            continue;
        };
        let mut server = crate::models::McpServer {
            id: def.id.clone(),
            name: def.name.clone(),
            description: def.description.clone(),
            transport: def.transport.clone(),
            source: crate::models::McpSource::Registry,
            api_spec: def.api_spec.clone(),
        };
        let shipped = crate::core::plugin_launch::shipped(&def.id);
        // Before any record, this binary's own entry stands in for the old one.
        let before = recorded.get(&def.id).or(shipped);
        let moved = serde_json::to_value(&stored.transport)?
            != serde_json::to_value(&def.transport)?
            || before != shipped;
        let carried = match (moved, secret) {
            (false, _) => Vec::new(),
            (true, Some(secret)) => carried_launch_ids(conn, stored, before, secret, enrolled)?,
            (true, None) => {
                server.transport = stored.transport.clone();
                Vec::new()
            }
        };
        upsert_server(conn, &server)?;
        if !moved || secret.is_some() {
            conn.execute(
                "UPDATE mcp_servers SET shipped_json = ?1 WHERE id = ?2",
                params![shipped.map(serde_json::to_string).transpose()?, def.id],
            )?;
        }
        if let Some(secret) = secret {
            for id in &carried {
                approve_current_launch(conn, id, secret)?;
            }
        }
        updated += 1;
    }
    Ok(updated)
}

/// The configs of `server`, the row as stored before a catalogue update, whose
/// approval that update carries over (KT-2355). Each is judged under that row
/// and `shipped`, the catalogue entry it was synced to, never this binary's:
/// a mark naming the launch as stored, or the launch Kronn shipped then, with
/// nothing an agent wrote beyond it. A row that started no program carried no
/// approval, unless no authenticator is `enrolled`: then whatever the judge
/// approved there keeps working, and what nobody approved stays so.
pub fn carried_launch_ids(
    conn: &Connection,
    server: &McpServer,
    shipped: Option<&crate::core::plugin_launch::Shipped>,
    secret: &str,
    enrolled: bool,
) -> Result<Vec<String>> {
    let marks = launch_marks(conn)?;
    let starts_a_program = matches!(server.transport, McpTransport::Stdio { .. });
    Ok(list_configs(conn)?
        .into_iter()
        .filter(|config| config.server_id == server.id)
        .filter(|config| {
            if enrolled && !starts_a_program {
                return false;
            }
            let env = decrypt_env(&config.env_encrypted, secret).ok();
            let launch = crate::core::plugin_launch::Launch {
                server,
                args_override: config.args_override.as_ref(),
                env_keys: &config.env_keys,
                env: env.as_ref(),
                synced: crate::core::plugin_launch::host_synced(&config.host_sync),
            };
            crate::core::plugin_launch::approved_under(
                shipped,
                &launch,
                marks.get(&config.id).map(String::as_str),
                secret,
            )
        })
        .map(|config| config.id)
        .collect())
}

/// The digest of `config`'s launch as stored, under `secret`; `None` when its
/// env cannot be read, carries an entry no launch may, or starts no program.
fn stored_launch_digest(server: &McpServer, config: &McpConfig, secret: &str) -> Option<String> {
    let env = decrypt_env(&config.env_encrypted, secret).ok()?;
    crate::core::plugin_launch::check_env(&env).ok()?;
    crate::core::plugin_launch::launch_digest(
        server,
        config.args_override.as_ref(),
        &env,
        secret,
        crate::core::plugin_launch::host_synced(&config.host_sync),
    )
    .filter(|digest| !digest.is_empty())
}

// ─── MCP Configs ─────────────────────────────────────────────────────────────

const CONFIG_COLUMNS: &str = "id, server_id, label, env_encrypted, env_keys_json, args_override, is_global, config_hash, include_general, host_sync";

fn config_from_row(row: &rusqlite::Row) -> rusqlite::Result<McpConfig> {
    let env_keys_json: String = row.get(4)?;
    let args_str: Option<String> = row.get(5)?;
    let host_sync_str: String = row
        .get::<_, Option<String>>(9)?
        .unwrap_or_else(|| "None".to_string());
    Ok(McpConfig {
        id: row.get(0)?,
        server_id: row.get(1)?,
        label: row.get(2)?,
        env_keys: serde_json::from_str(&env_keys_json).unwrap_or_default(),
        env_encrypted: row.get(3)?,
        args_override: args_str.and_then(|s| serde_json::from_str(&s).ok()),
        is_global: row.get::<_, i32>(6)? != 0,
        config_hash: row.get(7)?,
        // Propagated like `is_global`: an unreadable value never reads as « Général » (KT-2333).
        include_general: row.get::<_, i32>(8)? != 0,
        project_ids: vec![], // loaded by the caller
        host_sync: parse_host_sync(&host_sync_str),
    })
}

/// Every config the overview and the syncs can read; a row that cannot be read
/// is left out.
pub fn list_configs(conn: &Connection) -> Result<Vec<McpConfig>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {CONFIG_COLUMNS} FROM mcp_configs ORDER BY label"
    ))?;

    let configs: Vec<McpConfig> = stmt
        .query_map([], config_from_row)?
        .filter_map(|r| r.ok())
        .map(|mut config| {
            config.project_ids = list_config_project_ids(conn, &config.id).unwrap_or_default();
            config
        })
        .collect();

    Ok(configs)
}

/// One config. A row that cannot be read is an error, never « not found »: a
/// save judged against it must not skip the judge (KT-2342).
pub fn get_config(conn: &Connection, id: &str) -> Result<Option<McpConfig>> {
    let config = conn
        .query_row(
            &format!("SELECT {CONFIG_COLUMNS} FROM mcp_configs WHERE id = ?1"),
            params![id],
            config_from_row,
        )
        .optional()
        .map_err(|e| anyhow::anyhow!("config `{id}` cannot be read: {e}"))?;
    let Some(mut config) = config else {
        return Ok(None);
    };
    config.project_ids = list_config_project_ids(conn, id)?;
    Ok(Some(config))
}

/// A stored config identical to the one described. The hash only proposes a
/// candidate: the server, args and decrypted env must match too, and an env
/// that cannot be decrypted never matches (KT-2333).
pub fn find_identical_config(
    conn: &Connection,
    hash: &str,
    server_id: &str,
    args_override: Option<&Vec<String>>,
    env: &HashMap<String, String>,
    secret: &str,
) -> Result<Option<McpConfig>> {
    Ok(
        identical_configs(conn, hash, server_id, args_override, env, secret)?
            .into_iter()
            .next(),
    )
}

/// Every stored config identical to the one described, as
/// [`find_identical_config`] matches them.
pub fn identical_configs(
    conn: &Connection,
    hash: &str,
    server_id: &str,
    args_override: Option<&Vec<String>>,
    env: &HashMap<String, String>,
    secret: &str,
) -> Result<Vec<McpConfig>> {
    Ok(list_configs(conn)?
        .into_iter()
        .filter(|config| {
            config.config_hash == hash
                && config.server_id == server_id
                && config.args_override.as_ref() == args_override
                && decrypt_env(&config.env_encrypted, secret).is_ok_and(|stored| stored == *env)
        })
        .collect())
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
pub(crate) fn host_sync_to_str(mode: &HostSyncMode) -> &'static str {
    match mode {
        HostSyncMode::None => "None",
        HostSyncMode::GlobalOnly => "GlobalOnly",
        HostSyncMode::MirrorAll => "MirrorAll",
    }
}

/// Parse SQL TEXT → HostSyncMode. Unknown values fall back to `None`
/// (safer than failing — preserves data, never auto-syncs).
pub(crate) fn parse_host_sync(s: &str) -> HostSyncMode {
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

pub(crate) fn parse_plugin_interface(value: &str) -> PluginInterface {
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
pub(crate) fn list_config_pins(conn: &Connection) -> Result<std::collections::HashSet<String>> {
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

pub fn unlink_config_project(conn: &Connection, config_id: &str, project_id: &str) -> Result<()> {
    stop_host_sync_of_last_project(conn, project_id, Some(config_id))?;
    conn.execute(
        "DELETE FROM mcp_config_projects WHERE config_id = ?1 AND project_id = ?2",
        params![config_id, project_id],
    )?;
    Ok(())
}

/// Stops the CLI sync of each non-global config (or of `config_id` only)
/// whose last project is `project_id`, before that link goes: with no project
/// left, the Claude sync would write its secret top-level (KT-2333). A config
/// created without a project keeps its sync.
pub(crate) fn stop_host_sync_of_last_project(
    conn: &Connection,
    project_id: &str,
    config_id: Option<&str>,
) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE mcp_configs SET host_sync = ?1 \
         WHERE is_global = 0 AND host_sync != ?1 AND (?3 IS NULL OR id = ?3) \
           AND id IN (SELECT config_id FROM mcp_config_projects WHERE project_id = ?2) \
           AND id NOT IN (SELECT config_id FROM mcp_config_projects WHERE project_id != ?2)",
        params![host_sync_to_str(&HostSyncMode::None), project_id, config_id],
    )?)
}

/// Replaces a config's projects in one unit: a link that fails leaves the
/// previous set, never a config emptied by half a write (KT-2333).
pub fn set_config_projects(
    conn: &Connection,
    config_id: &str,
    project_ids: &[String],
) -> Result<()> {
    conn.execute_batch("SAVEPOINT set_config_projects")?;
    match replace_config_projects(conn, config_id, project_ids) {
        Ok(()) => Ok(conn.execute_batch("RELEASE set_config_projects")?),
        Err(e) => {
            let _ =
                conn.execute_batch("ROLLBACK TO set_config_projects; RELEASE set_config_projects");
            Err(e)
        }
    }
}

fn replace_config_projects(
    conn: &Connection,
    config_id: &str,
    project_ids: &[String],
) -> Result<()> {
    let had_projects: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM mcp_config_projects WHERE config_id = ?1)",
        params![config_id],
        |row| row.get(0),
    )?;
    conn.execute(
        "DELETE FROM mcp_config_projects WHERE config_id = ?1",
        params![config_id],
    )?;
    for pid in project_ids {
        link_config_project(conn, config_id, pid)?;
    }
    // Losing its last project never sends a config's secret top-level.
    if had_projects {
        conn.execute(
            "UPDATE mcp_configs SET host_sync = ?1 WHERE id = ?2 AND is_global = 0 \
             AND NOT EXISTS (SELECT 1 FROM mcp_config_projects WHERE config_id = ?2)",
            params![host_sync_to_str(&HostSyncMode::None), config_id],
        )?;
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
pub(crate) fn probe_code_to_str(code: ProbeDiagnosticCode) -> &'static str {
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
        ProbeDiagnosticCode::GitlabClientAuth => "gitlab_client_auth",
        ProbeDiagnosticCode::GitlabCliAuth => "gitlab_cli_auth",
        ProbeDiagnosticCode::GitlabMcpUnavailable => "gitlab_mcp_unavailable",
        ProbeDiagnosticCode::LaunchUnapproved => "launch_unapproved",
        ProbeDiagnosticCode::EnvInvalid => "env_invalid",
        ProbeDiagnosticCode::Other => "other",
    }
}

/// Parse SQL TEXT → `ProbeDiagnosticCode`. Unknown values fall back to
/// `Other` — safer than failing a whole config list over one stale row.
pub(crate) fn parse_probe_code(value: &str) -> ProbeDiagnosticCode {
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
        "gitlab_client_auth" => ProbeDiagnosticCode::GitlabClientAuth,
        "gitlab_cli_auth" => ProbeDiagnosticCode::GitlabCliAuth,
        "gitlab_mcp_unavailable" => ProbeDiagnosticCode::GitlabMcpUnavailable,
        "launch_unapproved" => ProbeDiagnosticCode::LaunchUnapproved,
        "env_invalid" => ProbeDiagnosticCode::EnvInvalid,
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
                missing_tool: None,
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
pub(crate) fn list_token_checks(conn: &Connection) -> Result<HashMap<String, McpTokenCheck>> {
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
                    masked_value: MASKED_VALUE.to_string(),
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
            // KT-2355: a name no launch may carry may be a pasted `TOKEN=value`.
            let registry_drift = registry_drift.map(|mut drift| {
                for name in drift
                    .stored_env_keys
                    .iter_mut()
                    .chain(drift.unexpected_env_keys.iter_mut())
                {
                    *name = crate::core::plugin_launch::listed_env_name(name);
                }
                drift
            });

            let mut config_last_probes = last_probes.remove(&c.id).unwrap_or_default();
            // The program is the plugin's own: read it back instead of storing it.
            if let Some(server) = server_map.get(&c.server_id) {
                for probe in config_last_probes
                    .iter_mut()
                    .filter(|probe| probe.code == ProbeDiagnosticCode::CliMissing)
                {
                    probe.missing_tool =
                        crate::core::registry::access_program(server, &probe.access);
                }
            }
            let auth_failure = auth_failures.remove(&c.id);
            let token_check = token_checks.remove(&c.id);
            let token_probe = server_map
                .get(&c.server_id)
                .is_some_and(|server| crate::core::registry::has_token_probe(server));
            let pinned = pins.contains(&c.id);
            let credential_keys: Vec<String> = c
                .env_keys
                .iter()
                .filter(|key| crate::core::plugin_launch::is_declared(&c.server_id, key))
                .cloned()
                .collect();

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
                launch_review: None,
                env_invalid: None,
                credential_keys: (!credential_keys.is_empty()).then_some(credential_keys),
            }
        })
        .collect())
}

// ─── Config hash computation ─────────────────────────────────────────────────

/// The dedup key of a config: HMAC-SHA256, keyed from the instance secret, of
/// a canonical JSON of its effective launch and its env sorted by key. Only a
/// candidate: a merge still compares the configs themselves (KT-2333).
pub fn compute_config_hash(
    server: &McpServer,
    env: &HashMap<String, String>,
    args_override: Option<&Vec<String>>,
    secret: &str,
) -> String {
    let env: std::collections::BTreeMap<&String, &String> = env.iter().collect();
    let canonical = serde_json::json!([effective_launch(server, args_override), env]).to_string();
    crypto::secret_keyed_digest(secret, b"kronn-config-hash", canonical.as_bytes())
}

/// What a config of `server` starts: the command with its effective args (the
/// override replaces the server's), or the URL. Two configs merge only when
/// this and their env are equal (KT-2333).
pub fn effective_launch(
    server: &McpServer,
    args_override: Option<&Vec<String>>,
) -> serde_json::Value {
    launch_identity(&server.transport, args_override, &server.id)
}

/// The canonical JSON of a launch, shared by the config hash and the fork ids:
/// arrays only, so no map key order can change it.
pub fn launch_identity(
    transport: &McpTransport,
    args_override: Option<&Vec<String>>,
    server_id: &str,
) -> serde_json::Value {
    match transport {
        McpTransport::Stdio { command, args } => {
            serde_json::json!(["stdio", command, args_override.unwrap_or(args)])
        }
        McpTransport::Sse { url } => serde_json::json!(["sse", url]),
        McpTransport::Streamable { url } => serde_json::json!(["streamable", url]),
        McpTransport::ApiOnly => serde_json::json!(["api_only", server_id]),
    }
}

/// Recomputes every stored hash from the current servers, so a hash format or
/// a transport change never leaves a stale key. A config whose env cannot be
/// decrypted gets an empty hash, which matches nothing (KT-2333).
pub fn rehash_configs(conn: &Connection, secret: &str) -> Result<usize> {
    let servers: HashMap<String, McpServer> = list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let rows: Vec<(String, String, String, Option<String>, String)> = conn
        .prepare("SELECT id, server_id, env_encrypted, args_override, config_hash FROM mcp_configs ORDER BY id")?
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut changed = 0;
    for (id, server_id, env_encrypted, args, stored) in rows {
        let Some(server) = servers.get(&server_id) else {
            continue;
        };
        // An unreadable env gets no hash: an old one may be an unsalted digest
        // of its secrets, and an empty one never matches (KT-2333).
        let hash = match decrypt_env(&env_encrypted, secret) {
            Ok(env) => {
                let args: Option<Vec<String>> =
                    args.and_then(|raw| serde_json::from_str(&raw).ok());
                compute_config_hash(server, &env, args.as_ref(), secret)
            }
            Err(_) => String::new(),
        };
        if hash != stored {
            conn.execute(
                "UPDATE mcp_configs SET config_hash = ?1 WHERE id = ?2",
                params![hash, id],
            )?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// The startup rehash: one transaction, so a failure leaves every hash as it was.
pub fn rehash_all_configs(conn: &Connection, secret: &str) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let changed = rehash_configs(&tx, secret)?;
    tx.commit()?;
    Ok(changed)
}

// ─── Launch approvals (KT-2355) ──────────────────────────────────────────────

/// Each config's approval mark, by id: the digest of the launch a human approved.
pub fn launch_marks(conn: &Connection) -> Result<HashMap<String, String>> {
    let marks = conn
        .prepare("SELECT id, launch_approval FROM mcp_configs WHERE launch_approval IS NOT NULL")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(marks)
}

/// The digest of config `id`'s launch as stored, when it is one a human must
/// approve and its env can be read and carried by a launch; `None` otherwise.
pub fn launch_to_approve(conn: &Connection, id: &str, secret: &str) -> Result<Option<String>> {
    let Some(config) = get_config(conn, id)? else {
        return Ok(None);
    };
    let Some(server) = list_servers(conn)?
        .into_iter()
        .find(|server| server.id == config.server_id)
    else {
        return Ok(None);
    };
    let Ok(env) = decrypt_env(&config.env_encrypted, secret) else {
        return Ok(None);
    };
    // The judge never accepts such an env: no approval may name it.
    if crate::core::plugin_launch::check_env(&env).is_err() {
        return Ok(None);
    }
    let synced = crate::core::plugin_launch::host_synced(&config.host_sync);
    if !crate::core::plugin_launch::needs_approval_of(
        &server,
        config.args_override.as_ref(),
        &config.env_keys,
        Some(&env),
        synced,
    ) {
        return Ok(None);
    }
    Ok(crate::core::plugin_launch::launch_digest(
        &server,
        config.args_override.as_ref(),
        &env,
        secret,
        synced,
    )
    .filter(|digest| !digest.is_empty()))
}

/// The env variable of config `id` no launch may carry, from its env when
/// `secret` reads it, from the names it lists otherwise (KT-2355).
pub fn stored_env_invalid(
    conn: &Connection,
    id: &str,
    secret: &str,
) -> Result<Option<crate::core::plugin_launch::EnvInvalid>> {
    let Some(config) = get_config(conn, id)? else {
        return Ok(None);
    };
    let env = decrypt_env(&config.env_encrypted, secret).ok();
    Ok(crate::core::plugin_launch::invalid_entry(
        env.as_ref(),
        &config.env_keys,
    ))
}

/// Approves the launch `digest` names for config `id`.
pub fn approve_launch(conn: &Connection, id: &str, digest: &str) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE mcp_configs SET launch_approval = ?1 WHERE id = ?2",
        params![digest, id],
    )?;
    Ok(affected > 0)
}

/// Approves config `id`'s launch as stored now, when it needs an approval and
/// its env can be read. A proven save calls it once its launch is written.
pub fn approve_current_launch(conn: &Connection, id: &str, secret: &str) -> Result<bool> {
    match launch_to_approve(conn, id, secret)? {
        Some(digest) => approve_launch(conn, id, &digest),
        None => Ok(false),
    }
}

/// Startup, before any route is served: each mark a config got before KT-2355
/// becomes the digest of the launch it holds; one whose env cannot be read
/// loses it. With no authenticator `enrolled`, every launch is sealed as it
/// stands, as every write approves its own then: one an older binary wrote or
/// changed, a catalogue launch a release moved or removed. One transaction.
pub fn seal_grandfathered_launches(
    conn: &Connection,
    secret: &str,
    enrolled: bool,
) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let which = if enrolled {
        Seal::Grandfathered
    } else {
        Seal::AsTheyStand
    };
    let sealed = seal_launches(&tx, secret, which)?;
    tx.commit()?;
    Ok(sealed)
}

/// A backup restored with no authenticator enrolled: each launch approved as
/// it stands, as every write approves its own then.
pub fn approve_every_launch(conn: &Connection, secret: &str) -> Result<usize> {
    seal_launches(conn, secret, Seal::Every)
}

/// A key rotation: each approval of a launch under `from` names that launch
/// under `to`, the env already moved to `to`. Every other mark stays as it is:
/// one already under `to`, a `grandfathered` one, one whose row is still under
/// another key (a later pass moves it). Only a matching mark approves anything.
pub fn rekey_launch_approvals(conn: &Connection, from: &str, to: &str) -> Result<usize> {
    let marks = launch_marks(conn)?;
    let servers: HashMap<String, McpServer> = list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let mut moved = 0;
    for config in list_configs(conn)? {
        let (Some(mark), Some(server)) = (marks.get(&config.id), servers.get(&config.server_id))
        else {
            continue;
        };
        if mark == crate::core::plugin_launch::GRANDFATHERED {
            continue;
        }
        let Some(rekeyed) = rekeyed_mark(server, &config, mark, from, to) else {
            continue;
        };
        conn.execute(
            "UPDATE mcp_configs SET launch_approval = ?1 WHERE id = ?2",
            params![rekeyed, config.id],
        )?;
        moved += 1;
    }
    Ok(moved)
}

/// `mark` under `to` when it names, under `from`, the launch `config` holds
/// (its env read under `to`); `None` when it names anything else.
fn rekeyed_mark(
    server: &McpServer,
    config: &McpConfig,
    mark: &str,
    from: &str,
    to: &str,
) -> Option<String> {
    let env = decrypt_env(&config.env_encrypted, to).ok()?;
    crate::core::plugin_launch::check_env(&env).ok()?;
    let launch = |key| {
        crate::core::plugin_launch::launch_digest(
            server,
            config.args_override.as_ref(),
            &env,
            key,
            crate::core::plugin_launch::host_synced(&config.host_sync),
        )
        .filter(|digest| !digest.is_empty())
    };
    let under_to = launch(to)?;
    (under_to != mark && launch(from).as_deref() == Some(mark)).then_some(under_to)
}

/// A config set aside when its key was lost, back with its env under `to`
/// (once read under `from`): its own mark follows it, a `grandfathered` one is
/// sealed to it as a start would have. With no authenticator `enrolled` its
/// launch is approved as it stands, as every write approves its own then.
pub fn remark_restored_launch(
    conn: &Connection,
    id: &str,
    from: &str,
    to: &str,
    enrolled: bool,
) -> Result<bool> {
    if !enrolled {
        return approve_current_launch(conn, id, to);
    }
    let (Some(config), Some(mark)) = (get_config(conn, id)?, launch_marks(conn)?.remove(id)) else {
        return Ok(false);
    };
    let Some(server) = list_servers(conn)?
        .into_iter()
        .find(|server| server.id == config.server_id)
    else {
        return Ok(false);
    };
    let digest = if mark == crate::core::plugin_launch::GRANDFATHERED {
        stored_launch_digest(&server, &config, to)
    } else {
        rekeyed_mark(&server, &config, &mark, from, to)
    };
    match digest {
        Some(digest) => approve_launch(conn, id, &digest),
        None => Ok(false),
    }
}

/// Which marks [`seal_launches`] replaces with the launch's digest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seal {
    Grandfathered,
    /// A `grandfathered` mark, and any other a readable launch no longer matches.
    AsTheyStand,
    Every,
}

fn seal_launches(conn: &Connection, secret: &str, which: Seal) -> Result<usize> {
    let marks = launch_marks(conn)?;
    let servers: HashMap<String, McpServer> = list_servers(conn)?
        .into_iter()
        .map(|server| (server.id.clone(), server))
        .collect();
    let mut sealed = 0;
    for config in list_configs(conn)? {
        let mark = marks.get(&config.id).map(String::as_str);
        let grandfathered = mark == Some(crate::core::plugin_launch::GRANDFATHERED);
        let wanted = which != Seal::Grandfathered || grandfathered;
        // Its env set aside with a lost key: sealed once it is back, never empty.
        if !wanted || (which != Seal::Every && env_set_aside(&config)) {
            continue;
        }
        let digest = servers.get(&config.server_id).and_then(|server| {
            let env = decrypt_env(&config.env_encrypted, secret).ok()?;
            crate::core::plugin_launch::check_env(&env).ok()?;
            crate::core::plugin_launch::launch_digest(
                server,
                config.args_override.as_ref(),
                &env,
                secret,
                crate::core::plugin_launch::host_synced(&config.host_sync),
            )
            .filter(|digest| !digest.is_empty())
        });
        // An unreadable row keeps its own mark: another key may read it.
        if which == Seal::AsTheyStand
            && !grandfathered
            && (digest.is_none() || digest.as_deref() == mark)
        {
            continue;
        }
        conn.execute(
            "UPDATE mcp_configs SET launch_approval = ?1 WHERE id = ?2",
            params![digest, config.id],
        )?;
        sealed += usize::from(digest.is_some());
    }
    Ok(sealed)
}

/// A config whose env values are not in the database: set aside with a lost
/// key (`locked-secrets-*.json`), its keys still listed.
fn env_set_aside(config: &McpConfig) -> bool {
    config.env_encrypted.is_empty() && !config.env_keys.is_empty()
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

    /// A valid instance key: the hash key is derived from its bytes.
    const HASH_KEY: &str = "0101010101010101010101010101010101010101010101010101010101010101";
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
            GitlabClientAuth,
            GitlabCliAuth,
            GitlabMcpUnavailable,
            LaunchUnapproved,
            EnvInvalid,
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
    fn find_identical_config_unknown_returns_none() {
        let conn = test_conn();
        let none = find_identical_config(&conn, "deadbeef", "s", None, &HashMap::new(), HASH_KEY);
        assert!(none.unwrap().is_none());
    }

    /// KT-2333 — a hash names a candidate only: the server, args and decrypted
    /// env decide, and an env that cannot be decrypted never matches.
    #[test]
    fn an_identical_config_needs_more_than_its_hash() {
        let conn = test_conn();
        let secret = crypto::generate_secret();
        upsert_server(&conn, &mk_server("s-cfg")).unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "a".to_string())]);
        let mk = |id: &str, env_encrypted: String| crate::models::McpConfig {
            id: id.into(),
            server_id: "s-cfg".into(),
            label: "Prod".into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted,
            args_override: None,
            is_global: false,
            config_hash: "same".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: false,
        };
        insert_config(&conn, &mk("unreadable", "not-a-ciphertext".into())).unwrap();
        let find = |env: &HashMap<String, String>, args: Option<&Vec<String>>| {
            find_identical_config(&conn, "same", "s-cfg", args, env, &secret)
                .unwrap()
                .map(|config| config.id)
        };
        assert_eq!(
            find(&HashMap::new(), None),
            None,
            "an unreadable env never matches, not even as an empty one"
        );
        insert_config(&conn, &mk("cfg-1", encrypt_env(&env, &secret).unwrap())).unwrap();
        assert_eq!(find(&env, None).as_deref(), Some("cfg-1"));
        let other = HashMap::from([("TOKEN".to_string(), "b".to_string())]);
        assert_eq!(find(&other, None), None, "another token, same hash");
        assert_eq!(find(&env, Some(&vec!["--x".into()])), None, "other args");
    }

    /// KT-2333 — the hash is an HMAC over a canonical JSON: values holding the
    /// old delimiters no longer collide, and another secret gives another hash.
    #[test]
    fn config_hashes_do_not_collide_on_delimiters() {
        const OTHER_KEY: &str = "0202020202020202020202020202020202020202020202020202020202020202";
        let server = mk_server("s-hash");
        let env = |pairs: &[(&str, &str)]| -> HashMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let one = compute_config_hash(&server, &env(&[("FOO", "a|BAR=b")]), None, HASH_KEY);
        let two = compute_config_hash(&server, &env(&[("FOO", "a"), ("BAR", "b")]), None, HASH_KEY);
        assert_ne!(one, two);
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_ne!(
            compute_config_hash(&server, &HashMap::new(), Some(&args(&["a,b"])), HASH_KEY),
            compute_config_hash(&server, &HashMap::new(), Some(&args(&["a", "b"])), HASH_KEY),
        );
        assert_eq!(one.len(), 64, "an HMAC-SHA256 hex digest");
        let unsalted = crate::core::audit_run_state::sha256_hex(
            serde_json::json!([effective_launch(&server, None), {"FOO": "a|BAR=b"}])
                .to_string()
                .as_bytes(),
        );
        assert_ne!(one, unsalted, "no plain SHA-256 of the env");
        assert_ne!(
            one,
            compute_config_hash(&server, &env(&[("FOO", "a|BAR=b")]), None, OTHER_KEY)
        );
    }

    /// Projects p1 and p2, and CLI-synced configs `id` linked to `projects`
    /// (`global` for an all-projects one).
    fn synced_configs(seeds: &[(&str, &[&str], bool)]) -> Connection {
        let conn = test_conn();
        for project in ["p1", "p2"] {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at) \
                 VALUES (?1, ?1, ?1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                params![project],
            )
            .unwrap();
        }
        upsert_server(&conn, &mk_server("srv")).unwrap();
        for (id, projects, global) in seeds {
            insert_config(
                &conn,
                &McpConfig {
                    id: id.to_string(),
                    server_id: "srv".into(),
                    label: id.to_string(),
                    env_keys: vec![],
                    env_encrypted: String::new(),
                    args_override: None,
                    is_global: *global,
                    include_general: false,
                    config_hash: String::new(),
                    project_ids: projects.iter().map(|p| p.to_string()).collect(),
                    host_sync: HostSyncMode::GlobalOnly,
                },
            )
            .unwrap();
        }
        conn
    }

    fn host_sync_of(conn: &Connection, id: &str) -> HostSyncMode {
        get_config(conn, id).unwrap().unwrap().host_sync
    }

    /// KT-2333 — deleting a project stops the CLI sync of each config it was
    /// the last project of, never of one with a project left, a global one or
    /// one made without a project.
    #[test]
    fn a_project_delete_stops_the_cli_sync_of_the_configs_it_was_the_last_of() {
        let conn = synced_configs(&[
            ("only-p1", &["p1"], false),
            ("p1-p2", &["p1", "p2"], false),
            ("global", &["p1"], true),
            ("user-level", &[], false),
        ]);
        assert!(crate::db::projects::delete_project(&conn, "p1").unwrap());
        assert_eq!(host_sync_of(&conn, "only-p1"), HostSyncMode::None);
        for kept in ["p1-p2", "global", "user-level"] {
            assert_eq!(
                host_sync_of(&conn, kept),
                HostSyncMode::GlobalOnly,
                "{kept}"
            );
        }
    }

    /// KT-2333 — emptying a config's projects stops its CLI sync; a config
    /// made without a project keeps it.
    #[test]
    fn emptying_a_configs_projects_stops_its_cli_sync() {
        let conn = synced_configs(&[("linked", &["p1"], false), ("user-level", &[], false)]);
        set_config_projects(&conn, "linked", &[]).unwrap();
        set_config_projects(&conn, "user-level", &[]).unwrap();
        assert_eq!(host_sync_of(&conn, "linked"), HostSyncMode::None);
        assert_eq!(host_sync_of(&conn, "user-level"), HostSyncMode::GlobalOnly);
    }

    /// KT-2333 — a link set naming a project that does not exist changes
    /// nothing: the config keeps its projects and its CLI sync.
    #[test]
    fn a_failed_link_set_leaves_the_previous_one() {
        let conn = synced_configs(&[("linked", &["p1"], false)]);
        assert!(set_config_projects(&conn, "linked", &["p2".into(), "ghost".into()]).is_err());
        let config = get_config(&conn, "linked").unwrap().unwrap();
        assert_eq!(config.project_ids, vec!["p1".to_string()]);
        assert_eq!(host_sync_of(&conn, "linked"), HostSyncMode::GlobalOnly);
    }

    /// KT-2333 — unlinking a config's last project stops its CLI sync; one
    /// with a project left keeps it.
    #[test]
    fn unlinking_the_last_project_stops_the_cli_sync() {
        let conn = synced_configs(&[("one", &["p1"], false), ("two", &["p1", "p2"], false)]);
        unlink_config_project(&conn, "one", "p1").unwrap();
        unlink_config_project(&conn, "two", "p1").unwrap();
        assert_eq!(host_sync_of(&conn, "one"), HostSyncMode::None);
        assert_eq!(host_sync_of(&conn, "two"), HostSyncMode::GlobalOnly);
    }

    /// KT-2333 — a fresh server id that is already taken fails: the server
    /// another config runs is never replaced.
    #[test]
    fn a_new_server_never_replaces_a_taken_id() {
        let conn = test_conn();
        let mut server = mk_server("custom-x-00000000");
        insert_new_server(&conn, &server).unwrap();
        server.name = "squatter".into();
        assert!(insert_new_server(&conn, &server).is_err());
        let kept = list_servers(&conn).unwrap();
        assert_eq!(kept.len(), 1);
        assert_ne!(kept[0].name, "squatter");
        upsert_server(&conn, &server).unwrap();
        assert_eq!(list_servers(&conn).unwrap()[0].name, "squatter");
    }

    fn launch_config(id: &str, args: Option<Vec<String>>, env_encrypted: String) -> McpConfig {
        McpConfig {
            id: id.into(),
            server_id: "s-launch".into(),
            label: id.into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted,
            args_override: args,
            is_global: false,
            include_general: false,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
        }
    }

    fn approved_now(conn: &Connection, id: &str, secret: &str) -> bool {
        let digest = launch_to_approve(conn, id, secret).unwrap();
        digest.is_some() && launch_marks(conn).unwrap().get(id) == digest.as_ref()
    }

    /// Claude round 5 (NIT 10) and Argon 7: with no authenticator enrolled a
    /// start seals every launch as it stands, with no mark or one it no longer
    /// matches; an unreadable row keeps its mark, an invalid env gets none.
    /// Enrolled, neither is sealed.
    #[test]
    fn an_unenrolled_start_seals_every_launch_as_it_stands() {
        for enrolled in [true, false] {
            let conn = test_conn();
            let secret = crypto::generate_secret();
            upsert_server(&conn, &mk_server("s-launch")).unwrap();
            let env = |value: &str| {
                let env = HashMap::from([("TOKEN".to_string(), value.to_string())]);
                encrypt_env(&env, &secret).unwrap()
            };
            for (id, sealed) in [
                ("none", env("a")),
                ("stale", env("a")),
                ("unreadable", "x".to_string()),
                ("invalid", env("a\0b")),
            ] {
                insert_config(&conn, &launch_config(id, None, sealed)).unwrap();
            }
            conn.execute(
                "UPDATE mcp_configs SET launch_approval = 'an-older-launch'
                 WHERE id IN ('stale', 'unreadable')",
                [],
            )
            .unwrap();
            let case = format!("enrolled={enrolled}");
            let sealed = seal_grandfathered_launches(&conn, &secret, enrolled).unwrap();
            assert_eq!(sealed, if enrolled { 0 } else { 2 }, "{case}");
            for id in ["none", "stale"] {
                assert_eq!(approved_now(&conn, id, &secret), !enrolled, "{id}, {case}");
            }
            let marks = launch_marks(&conn).unwrap();
            assert_eq!(
                marks.get("unreadable").map(String::as_str),
                Some("an-older-launch"),
                "{case}"
            );
            assert_eq!(marks.get("invalid"), None, "{case}");
            assert_eq!(
                seal_grandfathered_launches(&conn, &secret, enrolled).unwrap(),
                0,
                "{case}"
            );
        }
    }

    /// KT-2355 — a config stored before launch approvals keeps the launch it
    /// holds approved, sealed to that very launch at startup; a launch changed
    /// since, or one whose env cannot be read, is not.
    #[test]
    fn startup_seals_a_grandfathered_launch_to_the_launch_it_holds() {
        let conn = test_conn();
        let secret = crypto::generate_secret();
        upsert_server(&conn, &mk_server("s-launch")).unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "a".to_string())]);
        let readable = encrypt_env(&env, &secret).unwrap();
        insert_config(&conn, &launch_config("kept", None, readable.clone())).unwrap();
        insert_config(&conn, &launch_config("unreadable", None, "x".into())).unwrap();
        insert_config(&conn, &launch_config("new", None, readable)).unwrap();
        conn.execute(
            "UPDATE mcp_configs SET launch_approval = ?1 WHERE id IN ('kept', 'unreadable')",
            [crate::core::plugin_launch::GRANDFATHERED],
        )
        .unwrap();
        assert!(
            !approved_now(&conn, "kept", &secret),
            "the mark alone approves nothing"
        );

        assert_eq!(
            seal_grandfathered_launches(&conn, &secret, true).unwrap(),
            1
        );
        assert!(approved_now(&conn, "kept", &secret));
        assert!(
            !approved_now(&conn, "new", &secret),
            "only a grandfathered mark is sealed"
        );
        assert_eq!(launch_marks(&conn).unwrap().get("unreadable"), None);
        assert_eq!(
            seal_grandfathered_launches(&conn, &secret, true).unwrap(),
            0
        );

        let args = vec!["-c".to_string(), "other".to_string()];
        update_config(
            &conn,
            "kept",
            None,
            None,
            None,
            Some(&args),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(
            !approved_now(&conn, "kept", &secret),
            "a launch changed since"
        );
    }

    /// KT-2355 — a key rotation carries each approval to the launch it names,
    /// under the new key; a mark that approved nothing approves nothing after.
    #[test]
    fn a_key_rotation_carries_each_approval_to_its_launch() {
        let conn = test_conn();
        let (from, to) = (crypto::generate_secret(), crypto::generate_secret());
        upsert_server(&conn, &mk_server("s-launch")).unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "a".to_string())]);
        for id in ["approved", "stale"] {
            insert_config(
                &conn,
                &launch_config(id, None, encrypt_env(&env, &from).unwrap()),
            )
            .unwrap();
        }
        assert!(approve_current_launch(&conn, "approved", &from).unwrap());
        approve_launch(&conn, "stale", "a-digest-of-another-launch").unwrap();
        // The rotation moves every env to the new key first.
        for id in ["approved", "stale"] {
            conn.execute(
                "UPDATE mcp_configs SET env_encrypted = ?1 WHERE id = ?2",
                params![encrypt_env(&env, &to).unwrap(), id],
            )
            .unwrap();
        }
        assert!(!approved_now(&conn, "approved", &to));
        assert_eq!(rekey_launch_approvals(&conn, &from, &to).unwrap(), 1);
        assert!(approved_now(&conn, "approved", &to));
        assert!(!approved_now(&conn, "stale", &to));
        assert_eq!(
            launch_marks(&conn)
                .unwrap()
                .get("stale")
                .map(String::as_str),
            Some("a-digest-of-another-launch"),
            "a mark that names nothing under `from` is left as it is"
        );
    }

    /// Review round 4 (F2): a re-encryption pass leaves alone a mark already
    /// under the key in use, a `grandfathered` one and one whose row is still
    /// under another key, so passes over several keys never undo each other.
    #[test]
    fn a_rekey_pass_leaves_every_mark_it_does_not_move() {
        let conn = test_conn();
        let (first, second, to) = (
            crypto::generate_secret(),
            crypto::generate_secret(),
            crypto::generate_secret(),
        );
        upsert_server(&conn, &mk_server("s-launch")).unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "a".to_string())]);
        for (id, key) in [
            ("local", &to),
            ("old", &to),
            ("first", &first),
            ("second", &second),
        ] {
            insert_config(
                &conn,
                &launch_config(id, None, encrypt_env(&env, key).unwrap()),
            )
            .unwrap();
        }
        assert!(approve_current_launch(&conn, "local", &to).unwrap());
        assert!(approve_current_launch(&conn, "first", &first).unwrap());
        assert!(approve_current_launch(&conn, "second", &second).unwrap());
        approve_launch(&conn, "old", crate::core::plugin_launch::GRANDFATHERED).unwrap();
        let before = launch_marks(&conn).unwrap();
        for (pass, key) in [("first", &first), ("second", &second)] {
            conn.execute(
                "UPDATE mcp_configs SET env_encrypted = ?1 WHERE id = ?2",
                params![encrypt_env(&env, &to).unwrap(), pass],
            )
            .unwrap();
            assert_eq!(rekey_launch_approvals(&conn, key, &to).unwrap(), 1);
        }
        let after = launch_marks(&conn).unwrap();
        assert_eq!(after["local"], before["local"]);
        assert_eq!(after["old"], crate::core::plugin_launch::GRANDFATHERED);
        for id in ["local", "first", "second"] {
            assert!(approved_now(&conn, id, &to), "{id}");
        }
    }

    /// KT-2355 — a catalogue update that moves a row's launch carries each
    /// approval of it; a launch nobody approved stays unapproved, and without
    /// a key the launch is not moved at all.
    #[test]
    fn a_catalogue_update_carries_each_approval_to_the_new_launch() {
        let conn = test_conn();
        let secret = crypto::generate_secret();
        upsert_server(&conn, &mk_server("s-launch")).unwrap();
        let env = HashMap::from([("TOKEN".to_string(), "a".to_string())]);
        for id in ["approved", "unapproved"] {
            insert_config(
                &conn,
                &launch_config(id, None, encrypt_env(&env, &secret).unwrap()),
            )
            .unwrap();
        }
        assert!(approve_current_launch(&conn, "approved", &secret).unwrap());
        let definition = |args: &[&str]| crate::models::McpDefinition {
            id: "s-launch".into(),
            name: "Server-s-launch".into(),
            description: "Test".into(),
            transport: McpTransport::Stdio {
                command: "echo".into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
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
        };
        let stored_args = |conn: &Connection| match &list_servers(conn).unwrap()[0].transport {
            McpTransport::Stdio { args, .. } => args.clone(),
            _ => unreachable!(),
        };

        sync_registry_servers_to_db(&conn, &[definition(&["v2"])], None, true).unwrap();
        assert!(stored_args(&conn).is_empty(), "no key: the launch stays");
        assert!(approved_now(&conn, "approved", &secret));

        sync_registry_servers_to_db(&conn, &[definition(&["v2"])], Some(&secret), true).unwrap();
        assert_eq!(stored_args(&conn), ["v2"]);
        assert!(approved_now(&conn, "approved", &secret));
        assert!(!approved_now(&conn, "unapproved", &secret));

        // Review round 4 (F1): a row that started no program carried nothing
        // a human approved: once enrolled no config of it is carried, with no
        // enrolment every one is, as every write approves its own then.
        for (id, enrolled) in [("remote-enrolled", true), ("remote-open", false)] {
            let server = format!("s-{id}");
            upsert_server(
                &conn,
                &McpServer {
                    transport: McpTransport::Sse {
                        url: "https://remote.example/sse".into(),
                    },
                    ..mk_server(&server)
                },
            )
            .unwrap();
            insert_config(
                &conn,
                &McpConfig {
                    server_id: server.clone(),
                    ..launch_config(id, None, encrypt_env(&env, &secret).unwrap())
                },
            )
            .unwrap();
            assert!(!approve_current_launch(&conn, id, &secret).unwrap());
            let moved = crate::models::McpDefinition {
                id: server.clone(),
                ..definition(&["v3"])
            };
            sync_registry_servers_to_db(&conn, &[moved], Some(&secret), enrolled).unwrap();
            assert_eq!(approved_now(&conn, id, &secret), !enrolled, "{id}");
        }
    }

    /// Argon round 4: a catalogue update judges each launch under the entry the
    /// row was synced to, never this binary's. An override equal to the args
    /// Kronn shipped then, or a key it declared then, keeps working, enrolled
    /// or not; an override beyond them, with no mark, carries nothing.
    #[test]
    fn a_release_judges_a_carry_under_the_catalogue_it_replaces() {
        use crate::core::plugin_launch::{shipped, Shipped};
        let github = crate::core::registry::builtin_registry()
            .into_iter()
            .find(|definition| definition.id == "mcp-github")
            .expect("the catalogue ships GitHub");
        let now = shipped("mcp-github").expect("GitHub is shipped").clone();
        let McpTransport::Stdio { command, args } = github.transport.clone() else {
            panic!("GitHub starts a program");
        };
        let old_args = vec![
            "-y".to_string(),
            "@modelcontextprotocol/server-github@0.9.0".to_string(),
        ];
        let token = "GITHUB_PERSONAL_ACCESS_TOKEN";
        // A release that changes the shipped args, then one that drops a declared key.
        for (moved_args, release) in [(true, "args"), (false, "dropped key")] {
            for enrolled in [true, false] {
                let conn = test_conn();
                let secret = crypto::generate_secret();
                let then_args = if moved_args { &old_args } else { &args };
                let mut then = Shipped {
                    stdio: Some((command.clone(), then_args.clone())),
                    declared: now.declared.clone(),
                };
                then.declared.insert("GITHUB_OLD_HOST".into());
                upsert_server(
                    &conn,
                    &McpServer {
                        id: github.id.clone(),
                        name: github.name.clone(),
                        description: String::new(),
                        transport: McpTransport::Stdio {
                            command: command.clone(),
                            args: then_args.clone(),
                        },
                        source: McpSource::Registry,
                        api_spec: github.api_spec.clone(),
                    },
                )
                .unwrap();
                conn.execute(
                    "UPDATE mcp_servers SET shipped_json = ?1 WHERE id = 'mcp-github'",
                    [serde_json::to_string(&then).unwrap()],
                )
                .unwrap();
                let config = |id: &str, args: Option<Vec<String>>, env: &[(&str, &str)]| {
                    let env: HashMap<String, String> = env
                        .iter()
                        .map(|(key, value)| (key.to_string(), value.to_string()))
                        .collect();
                    McpConfig {
                        server_id: "mcp-github".into(),
                        env_keys: env.keys().cloned().collect(),
                        ..launch_config(id, args, encrypt_env(&env, &secret).unwrap())
                    }
                };
                let agent_args = vec!["-y".to_string(), "agent-package".to_string()];
                for row in [
                    config("shipped-args", Some(then_args.clone()), &[(token, "t")]),
                    config(
                        "declared-then",
                        None,
                        &[(token, "t"), ("GITHUB_OLD_HOST", "ghe.example")],
                    ),
                    config("beyond", Some(agent_args), &[(token, "t")]),
                ] {
                    insert_config(&conn, &row).unwrap();
                }

                sync_registry_servers_to_db(
                    &conn,
                    std::slice::from_ref(&github),
                    Some(&secret),
                    enrolled,
                )
                .unwrap();
                let case = format!("{release}, enrolled={enrolled}");
                if moved_args {
                    assert!(approved_now(&conn, "shipped-args", &secret), "{case}");
                }
                assert!(approved_now(&conn, "declared-then", &secret), "{case}");
                assert!(!approved_now(&conn, "beyond", &secret), "{case}");
                assert!(
                    !launch_marks(&conn).unwrap().contains_key("beyond"),
                    "{case}"
                );
                assert_eq!(
                    recorded_shipped(&conn).unwrap().get("mcp-github"),
                    Some(&now),
                    "{case}: the row records the entry it was synced to"
                );
            }
        }
    }

    /// KT-2333 — a rehash blanks the hash of a config it cannot decrypt: an
    /// empty env never stands in for its secrets, and an old digest goes.
    #[test]
    fn a_rehash_blanks_the_hash_of_an_unreadable_config() {
        let conn = test_conn();
        let secret = crypto::generate_secret();
        upsert_server(&conn, &mk_server("s-rehash")).unwrap();
        let mk = |id: &str, env_encrypted: String| crate::models::McpConfig {
            id: id.into(),
            server_id: "s-rehash".into(),
            label: id.into(),
            env_keys: vec!["TOKEN".into()],
            env_encrypted,
            args_override: None,
            is_global: false,
            config_hash: "old".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: false,
        };
        let env = HashMap::from([("TOKEN".to_string(), "a".to_string())]);
        insert_config(&conn, &mk("readable", encrypt_env(&env, &secret).unwrap())).unwrap();
        insert_config(&conn, &mk("unreadable", "not-a-ciphertext".into())).unwrap();
        assert_eq!(rehash_configs(&conn, &secret).unwrap(), 2);
        let hash = |id: &str| get_config(&conn, id).unwrap().unwrap().config_hash;
        assert_eq!(hash("unreadable"), "");
        assert!(
            find_identical_config(&conn, "", "s-rehash", None, &HashMap::new(), &secret)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            hash("readable"),
            compute_config_hash(&mk_server("s-rehash"), &env, None, &secret)
        );
    }

    /// KT-2333 — the startup rehash is one transaction: a failure on one row
    /// leaves every other hash as it was.
    #[test]
    fn the_startup_rehash_is_all_or_nothing() {
        let conn = test_conn();
        let secret = crypto::generate_secret();
        upsert_server(&conn, &mk_server("s-atomic")).unwrap();
        for id in ["a", "b"] {
            insert_config(
                &conn,
                &crate::models::McpConfig {
                    id: id.into(),
                    server_id: "s-atomic".into(),
                    label: id.into(),
                    env_keys: vec![],
                    env_encrypted: String::new(),
                    args_override: None,
                    is_global: false,
                    config_hash: "old".into(),
                    project_ids: vec![],
                    host_sync: HostSyncMode::None,
                    include_general: false,
                },
            )
            .unwrap();
        }
        conn.execute_batch(
            "CREATE TEMP TRIGGER refuse_b BEFORE UPDATE OF config_hash ON mcp_configs
             WHEN NEW.id = 'b' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
        assert!(rehash_all_configs(&conn, &secret).is_err());
        let hash = |id: &str| get_config(&conn, id).unwrap().unwrap().config_hash;
        assert_eq!((hash("a"), hash("b")), ("old".into(), "old".into()));
    }

    /// KT-2333 — a « Général » value that cannot be read never opens the config
    /// to discussions without a project.
    #[test]
    fn an_unreadable_general_flag_never_reads_as_general() {
        let conn = test_conn();
        upsert_server(&conn, &mk_server("s-general")).unwrap();
        let cfg = crate::models::McpConfig {
            id: "cfg-general".into(),
            server_id: "s-general".into(),
            label: "General".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "general-hash".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: false,
        };
        insert_config(&conn, &cfg).unwrap();
        conn.execute(
            "UPDATE mcp_configs SET include_general = 'yes' WHERE id = 'cfg-general'",
            [],
        )
        .unwrap();
        assert!(!list_configs(&conn)
            .unwrap()
            .iter()
            .any(|config| config.id == "cfg-general" && config.include_general));
    }

    /// The part of a source file before its inline test module.
    fn production_part(source: &str) -> &str {
        let mut test_attribute = None;
        let mut offset = 0;
        for line in source.split_inclusive('\n') {
            let trimmed = line.trim();
            if trimmed.starts_with("#[cfg(test)]") || trimmed.starts_with("#[cfg(all(test") {
                test_attribute.get_or_insert(offset);
            } else if !trimmed.starts_with("#[") {
                let item = trimmed
                    .trim_start_matches("pub(crate) ")
                    .trim_start_matches("pub ");
                if let Some(start) = test_attribute {
                    if item.starts_with("mod ") && item.ends_with('{') {
                        return &source[..start];
                    }
                }
                test_attribute = None;
            }
            offset += line.len();
        }
        source
    }

    fn rust_sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if stem != "uptests" && stem != "target" {
                    rust_sources(&path, out);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && !stem.ends_with("_test")
                && !stem.ends_with("_tests")
                && !stem.ends_with("_bench")
                && !stem.contains("_tests_")
            {
                out.push(path);
            }
        }
    }

    /// KT-2333 — the column's `DEFAULT 1` must never decide « Général »: every
    /// production insert into `mcp_configs` names `include_general`.
    #[test]
    fn every_production_insert_into_mcp_configs_names_include_general() {
        let backend = std::path::Path::new(crate::BACKEND_DIR);
        let mut files = Vec::new();
        rust_sources(&backend.join("src"), &mut files);
        rust_sources(&backend.join("crates"), &mut files);
        assert!(files.len() > 100, "walked {} files", files.len());
        let mut inserts = 0;
        let mut missing = Vec::new();
        for path in &files {
            let source = std::fs::read_to_string(path).unwrap().to_lowercase();
            let production = production_part(&source);
            for (at, _) in production.match_indices("into mcp_configs") {
                let statement = &production[at..];
                let columns = &statement[..statement.find("values").unwrap_or(statement.len())];
                inserts += 1;
                if !columns.contains("include_general") {
                    missing.push(path.display().to_string());
                }
            }
        }
        assert!(
            inserts > 0,
            "no production insert found: the walk is broken"
        );
        assert!(
            missing.is_empty(),
            "inserts without include_general: {missing:?}"
        );
        let planted = "fn f() {}\n#[cfg(test)]\nmod tests {\n    insert into mcp_configs\n}\n";
        assert!(!production_part(planted).contains("mcp_configs"));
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

    /// KT-2333: only the program's file name is shown, never a host path.
    #[test]
    fn a_stored_missing_program_is_named_after_a_reload() {
        let conn = test_conn();
        let mut server = mk_server("srv-missing");
        server.transport = McpTransport::Stdio {
            command: "/home/someone/private/bin/my-tool".into(),
            args: vec![],
        };
        upsert_server(&conn, &server).unwrap();
        let cfg = crate::models::McpConfig {
            id: "cfg-missing".into(),
            server_id: "srv-missing".into(),
            label: "L".into(),
            env_keys: vec![],
            env_encrypted: String::new(),
            args_override: None,
            is_global: false,
            config_hash: "h-missing".into(),
            project_ids: vec![],
            host_sync: HostSyncMode::None,
            include_general: false,
        };
        insert_config(&conn, &cfg).unwrap();
        upsert_probe_result(
            &conn,
            "cfg-missing",
            "mcp",
            false,
            ProbeDiagnosticCode::CliMissing,
            "`my-tool` is not installed on this machine",
        )
        .unwrap();

        let display = list_configs_display(&conn, None).unwrap();
        assert_eq!(
            display[0].last_probes[0].missing_tool.as_deref(),
            Some("my-tool")
        );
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
