//! Persistence and one-time legacy-config backfill for named external API connections.

use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};

use super::parse_dt;
use crate::models::{
    AgentType, AppConfig, ExternalApiConnection, ExternalApiConnectionPreset, MessageTarget,
    ModelTierConfig,
};

// New columns are appended so every existing positional index keeps its
// meaning; a mid-list insertion would silently shift created_at/updated_at.
const COLUMNS: &str = "id, display_name, mention_alias, endpoint, credential_slug, origin_preset, \
    economy_model, default_model, reasoning_model, created_at, updated_at, \
    image_model, video_model, media_endpoint, decision_model, tools_enabled";

pub const LEGACY_LITELLM_ID: &str = "external-api-litellm";
pub const LEGACY_NVIDIA_ID: &str = "external-api-nvidia";

/// `TokensConfig` slots of the two legacy providers. The canonical rows above
/// are backfilled with these slugs, and a run that names no connection falls
/// back to the same slot: [`legacy_credential_for_agent`].
pub const LITELLM_CREDENTIAL_SLUG: &str = "litellm";
pub const NVIDIA_CREDENTIAL_SLUG: &str = "nvidia";

/// The credential slot a legacy HTTP agent's run reads its key from, and the
/// preset that says whether the provider refuses a call without one
/// ([`ExternalApiConnectionPreset::requires_credential`]). `None` for an agent
/// that is not one of these providers.
pub fn legacy_credential_for_agent(
    agent_type: &AgentType,
) -> Option<(&'static str, ExternalApiConnectionPreset)> {
    match agent_type {
        AgentType::LiteLlm => Some((
            LITELLM_CREDENTIAL_SLUG,
            ExternalApiConnectionPreset::LiteLlm,
        )),
        AgentType::Nvidia => Some((NVIDIA_CREDENTIAL_SLUG, ExternalApiConnectionPreset::Nvidia)),
        _ => None,
    }
}

/// Apply the canonical named connection to the legacy runtime slots still
/// consumed by agent selectors and the runner. Named connections are the UI
/// source of truth; these fields remain as a compatibility projection until
/// every execution path is connection-aware.
pub fn sync_runtime_config(connection: &ExternalApiConnection, config: &mut AppConfig) -> bool {
    let (agent, tiers) = match (connection.id.as_str(), connection.origin_preset) {
        (LEGACY_LITELLM_ID, ExternalApiConnectionPreset::LiteLlm) => (
            &mut config.agents.lite_llm,
            &mut config.agents.model_tiers.lite_llm,
        ),
        (LEGACY_NVIDIA_ID, ExternalApiConnectionPreset::Nvidia) => (
            &mut config.agents.nvidia,
            &mut config.agents.model_tiers.nvidia,
        ),
        _ => return false,
    };
    let changed = agent.base_url != connection.endpoint
        || tiers.economy != connection.economy_model
        || tiers.default != connection.default_model
        || tiers.reasoning != connection.reasoning_model
        || agent.tools_enabled != connection.tools_enabled;
    agent.base_url.clone_from(&connection.endpoint);
    // The agent slot has no switch of its own (KT-1687): a run naming no
    // connection follows the Kronn-tools switch of the provider's default one.
    agent.tools_enabled = connection.tools_enabled;
    tiers.economy.clone_from(&connection.economy_model);
    tiers.default.clone_from(&connection.default_model);
    tiers.reasoning.clone_from(&connection.reasoning_model);
    changed
}

/// Carry an agent-level Kronn-tools `off` (the KT-1600 slot switch, gone in
/// KT-1687) onto the provider's default connection, so no owner choice is lost
/// when the switch moves into the connection card. Only an unset connection
/// takes it: a switch the owner already set on the connection wins. Idempotent
/// — once carried, the connection says `off` and nothing is left to move.
pub fn carry_agent_tools_off(conn: &Connection, config: &AppConfig) -> Result<()> {
    for (id, agent) in [
        (LEGACY_LITELLM_ID, &config.agents.lite_llm),
        (LEGACY_NVIDIA_ID, &config.agents.nvidia),
    ] {
        if agent.tools_enabled == Some(false) {
            conn.execute(
                "UPDATE external_api_connections SET tools_enabled = 0
                 WHERE id = ?1 AND tools_enabled IS NULL",
                params![id],
            )?;
        }
    }
    Ok(())
}

/// The connection a legacy agent really runs on when no connection was chosen:
/// its endpoint and tiers are this row, projected by [`sync_runtime_config`].
pub fn legacy_connection_for_agent(
    conn: &Connection,
    agent_type: &AgentType,
) -> Result<Option<ExternalApiConnection>> {
    let (id, preset) = match agent_type {
        AgentType::LiteLlm => (LEGACY_LITELLM_ID, ExternalApiConnectionPreset::LiteLlm),
        AgentType::Nvidia => (LEGACY_NVIDIA_ID, ExternalApiConnectionPreset::Nvidia),
        _ => return Ok(None),
    };
    Ok(get(conn, id)?.filter(|connection| connection.origin_preset == preset))
}

/// Whether `connection` is the row LiteLLM or NVIDIA runs on: the same endpoint
/// and account, not another connection.
pub fn is_legacy_row_of(connection: &ExternalApiConnection, agent: &AgentType) -> bool {
    let (id, preset) = match agent {
        AgentType::LiteLlm => (LEGACY_LITELLM_ID, ExternalApiConnectionPreset::LiteLlm),
        AgentType::Nvidia => (LEGACY_NVIDIA_ID, ExternalApiConnectionPreset::Nvidia),
        _ => return false,
    };
    connection.id == id && connection.origin_preset == preset
}

/// Canonical provider rows which project into the global agent configuration.
pub fn runtime_connections(conn: &Connection) -> Result<Vec<ExternalApiConnection>> {
    let mut connections = Vec::with_capacity(2);
    for id in [LEGACY_LITELLM_ID, LEGACY_NVIDIA_ID] {
        if let Some(connection) = get(conn, id)? {
            connections.push(connection);
        }
    }
    Ok(connections)
}

fn preset_name(preset: ExternalApiConnectionPreset) -> &'static str {
    match preset {
        ExternalApiConnectionPreset::LiteLlm => "litellm",
        ExternalApiConnectionPreset::Nvidia => "nvidia",
        ExternalApiConnectionPreset::OpenRouter => "open_router",
        ExternalApiConnectionPreset::Other => "other",
    }
}

fn parse_preset(value: &str) -> rusqlite::Result<ExternalApiConnectionPreset> {
    Ok(match value {
        "litellm" => ExternalApiConnectionPreset::LiteLlm,
        "nvidia" => ExternalApiConnectionPreset::Nvidia,
        "open_router" => ExternalApiConnectionPreset::OpenRouter,
        "other" => ExternalApiConnectionPreset::Other,
        _ => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                "unknown persisted external connection preset".into(),
            ));
        }
    })
}

fn row_to_connection(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExternalApiConnection> {
    Ok(ExternalApiConnection {
        id: row.get(0)?,
        display_name: row.get(1)?,
        mention_alias: row.get(2)?,
        endpoint: row.get(3)?,
        credential_slug: row.get(4)?,
        origin_preset: parse_preset(&row.get::<_, String>(5)?)?,
        economy_model: row.get(6)?,
        default_model: row.get(7)?,
        reasoning_model: row.get(8)?,
        created_at: parse_dt(row.get(9)?),
        updated_at: parse_dt(row.get(10)?),
        image_model: row.get(11)?,
        video_model: row.get(12)?,
        media_endpoint: row.get(13)?,
        decision_model: row.get(14)?,
        tools_enabled: row.get(15)?,
    })
}

pub fn list(conn: &Connection) -> Result<Vec<ExternalApiConnection>> {
    let sql = format!("SELECT {COLUMNS} FROM external_api_connections ORDER BY display_name");
    Ok(conn
        .prepare(&sql)?
        .query_map([], row_to_connection)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<ExternalApiConnection>> {
    let sql = format!("SELECT {COLUMNS} FROM external_api_connections WHERE id = ?1");
    Ok(conn
        .query_row(&sql, params![id], row_to_connection)
        .optional()?)
}

/// What an agent called a connection, resolved.
pub enum ConnectionReference {
    Found(Box<ExternalApiConnection>),
    /// A name several connections answer to: never guess between them.
    Ambiguous(Vec<ExternalApiConnection>),
    Missing,
}

/// Resolve a connection by its id, its mention alias (with or without `@`)
/// or its display name, in that order. The id is opaque and an agent only
/// learns it from `agent_list`; the alias and the name are what a human
/// types, and what an agent reads in the UI copy it is given.
pub fn resolve(conn: &Connection, reference: &str) -> Result<ConnectionReference> {
    let reference = reference.trim();
    if let Some(found) = get(conn, reference)? {
        return Ok(ConnectionReference::Found(Box::new(found)));
    }
    let wanted = reference.trim_start_matches('@').to_lowercase();
    let mut matches: Vec<ExternalApiConnection> = list(conn)?
        .into_iter()
        .filter(|connection| {
            connection.mention_alias.trim().to_lowercase() == wanted
                || connection.display_name.trim().to_lowercase() == wanted
        })
        .collect();
    Ok(match matches.len() {
        0 => ConnectionReference::Missing,
        1 => ConnectionReference::Found(Box::new(matches.remove(0))),
        _ => ConnectionReference::Ambiguous(matches),
    })
}

/// The cooldown row of a named connection: its account is its own, whatever
/// agent type carries the turn (KT-2056).
pub fn cooldown_scope(connection_id: &str) -> String {
    format!("connection:{connection_id}")
}

fn clear_cooldowns(conn: &Connection, connection_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM agent_fallback_cooldowns WHERE model = ?1",
        [cooldown_scope(connection_id)],
    )?;
    Ok(())
}

/// Remove a connection row. The caller is responsible for clearing the linked
/// credential from the token store; the row only references it by slug.
pub fn delete(conn: &Connection, id: &str) -> Result<bool> {
    let affected = conn.execute(
        "DELETE FROM external_api_connections WHERE id = ?1",
        params![id],
    )?;
    clear_cooldowns(conn, id)?;
    Ok(affected > 0)
}

pub fn connection_mention_alias(connection: &ExternalApiConnection) -> String {
    format!("@{}", connection.mention_alias.trim().to_lowercase())
}

fn ensure_mention_alias_available(
    conn: &Connection,
    mention_alias: &str,
    excluding_id: Option<&str>,
) -> Result<()> {
    let conflicting_id = conn
        .query_row(
            "SELECT id FROM external_api_connections
             WHERE mention_alias = ?1 COLLATE NOCASE
               AND (?2 IS NULL OR id <> ?2)",
            params![mention_alias.trim(), excluding_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if let Some(id) = conflicting_id {
        bail!(
            "mention alias @{} is already claimed by connection {id}",
            mention_alias.trim().to_lowercase()
        );
    }
    Ok(())
}

pub fn target_for_connection(connection: &ExternalApiConnection) -> MessageTarget {
    let agent_type = match connection.origin_preset {
        ExternalApiConnectionPreset::LiteLlm => AgentType::LiteLlm,
        ExternalApiConnectionPreset::Nvidia => AgentType::Nvidia,
        ExternalApiConnectionPreset::OpenRouter | ExternalApiConnectionPreset::Other => {
            AgentType::Custom
        }
    };
    let mut target = MessageTarget::agent(agent_type);
    target.connection_id = Some(connection.id.clone());
    target
}

/// The agent `connection` goes with when it is not `agent`: a step (or shadow)
/// pairing them is refused, by the run and by the save alike (KT-2032).
pub fn agent_mismatch(connection: &ExternalApiConnection, agent: &AgentType) -> Option<AgentType> {
    let serves = target_for_connection(connection).agent_type;
    (serves != *agent).then_some(serves)
}

pub fn resolve_connection_mentions(
    content: &str,
    connections: &[ExternalApiConnection],
) -> Vec<MessageTarget> {
    let lower = content.to_lowercase();
    let mut found = Vec::new();
    for connection in connections {
        let alias = connection_mention_alias(connection);
        for (index, _) in lower.match_indices(&alias) {
            let before = lower[..index].chars().next_back();
            let after = lower[index + alias.len()..].chars().next();
            let valid_before = before.is_none_or(|ch| !ch.is_alphanumeric());
            let valid_after = after.is_none_or(|ch| !(ch.is_alphanumeric() || ch == '-'));
            if valid_before && valid_after {
                found.push((index, target_for_connection(connection)));
                break;
            }
        }
    }
    found.sort_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, target)| target).collect()
}

/// Add dynamically resolved connection targets without retaining the generic
/// static target for the same provider. The scoped connection wins because it
/// carries the runtime identity; a tier selected on the static target remains
/// attached to the replacement.
pub fn merge_connection_mention_targets(
    targets: &mut Vec<MessageTarget>,
    connection_targets: Vec<MessageTarget>,
) {
    for mut connection_target in connection_targets {
        let generic_position = targets.iter().position(|target| {
            target.kind == crate::models::MessageTargetKind::Agent
                && target.agent_type == connection_target.agent_type
                && target.connection_id.is_none()
                && target.cli_session_id.is_none()
        });
        let existing_position = targets.iter().position(|target| {
            target.kind == connection_target.kind
                && target.agent_type == connection_target.agent_type
                && target.connection_id == connection_target.connection_id
                && target.cli_session_id == connection_target.cli_session_id
        });

        match (generic_position, existing_position) {
            (Some(generic), Some(existing)) => {
                if targets[existing].tier.is_none() {
                    targets[existing].tier = targets[generic].tier;
                }
                targets.remove(generic);
            }
            (Some(generic), None) => {
                connection_target.tier = targets[generic].tier;
                targets[generic] = connection_target;
            }
            (None, Some(_)) => {}
            (None, None) => targets.push(connection_target),
        }
    }
}

pub fn insert(conn: &Connection, connection: &ExternalApiConnection) -> Result<()> {
    ensure_mention_alias_available(conn, &connection.mention_alias, None)?;
    conn.execute(
        "INSERT INTO external_api_connections (
             id, display_name, mention_alias, endpoint, credential_slug, origin_preset,
             economy_model, default_model, reasoning_model, created_at, updated_at,
             image_model, video_model, media_endpoint, decision_model, tools_enabled
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            connection.id,
            connection.display_name,
            connection.mention_alias.trim().to_lowercase(),
            connection.endpoint,
            connection.credential_slug,
            preset_name(connection.origin_preset),
            connection.economy_model,
            connection.default_model,
            connection.reasoning_model,
            connection.created_at.to_rfc3339(),
            connection.updated_at.to_rfc3339(),
            connection.image_model,
            connection.video_model,
            connection.media_endpoint,
            connection.decision_model,
            connection.tools_enabled,
        ],
    )?;
    Ok(())
}

pub fn update(conn: &Connection, connection: &ExternalApiConnection) -> Result<()> {
    ensure_mention_alias_available(conn, &connection.mention_alias, Some(&connection.id))?;
    conn.execute(
        "UPDATE external_api_connections SET
             display_name = ?2, mention_alias = ?3, endpoint = ?4, credential_slug = ?5,
             origin_preset = ?6, economy_model = ?7, default_model = ?8,
             reasoning_model = ?9, updated_at = ?10, image_model = ?11,
             video_model = ?12, media_endpoint = ?13, decision_model = ?14,
             tools_enabled = ?15
         WHERE id = ?1",
        params![
            connection.id,
            connection.display_name,
            connection.mention_alias.trim().to_lowercase(),
            connection.endpoint,
            connection.credential_slug,
            preset_name(connection.origin_preset),
            connection.economy_model,
            connection.default_model,
            connection.reasoning_model,
            connection.updated_at.to_rfc3339(),
            connection.image_model,
            connection.video_model,
            connection.media_endpoint,
            connection.decision_model,
            connection.tools_enabled,
        ],
    )?;
    // KT-2056 — the refusal of an old key or endpoint holds nothing.
    clear_cooldowns(conn, &connection.id)
}

/// The hosted OpenAI-compatible endpoint. Deliberately without the `/v1` suffix:
/// the shared codec appends `/v1/chat/completions` and the probes append
/// `/v1/models`, exactly as they do for a LiteLLM proxy.
pub const NVIDIA_DEFAULT_BASE_URL: &str = "https://integrate.api.nvidia.com";

/// Public accessor for the runner, which holds the saved endpoint (if any) but
/// not the fallback chain.
pub fn nvidia_resolve_base_url_pub(stored: Option<&str>) -> String {
    nvidia_resolve_base_url(stored)
}

/// Saved endpoint → `NVIDIA_BASE_URL` → the hosted default. A trailing slash is
/// dropped and a bare host gains a scheme, so a pasted value behaves.
pub fn nvidia_resolve_base_url(stored: Option<&str>) -> String {
    let raw = stored
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            crate::core::child_env::var("NVIDIA_BASE_URL")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| NVIDIA_DEFAULT_BASE_URL.to_string());
    normalize_url(&raw)
}

fn normalize_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        // A hosted endpoint is never plain HTTP; assume TLS rather than
        // downgrading a pasted host silently.
        format!("https://{trimmed}")
    }
}

/// Backfill the two legacy provider settings exactly once. `DO NOTHING` keeps
/// a connection created or later edited by the named-connection workflow intact.
pub fn backfill_legacy_config(conn: &Connection, config: &AppConfig) -> Result<()> {
    insert_legacy(
        conn,
        LEGACY_LITELLM_ID,
        "LiteLLM",
        LITELLM_CREDENTIAL_SLUG,
        config.agents.lite_llm.base_url.as_deref(),
        ExternalApiConnectionPreset::LiteLlm,
        &config.agents.model_tiers.lite_llm,
    )?;
    let nvidia_endpoint = nvidia_resolve_base_url_pub(config.agents.nvidia.base_url.as_deref());
    insert_legacy(
        conn,
        LEGACY_NVIDIA_ID,
        "NVIDIA",
        NVIDIA_CREDENTIAL_SLUG,
        Some(&nvidia_endpoint),
        ExternalApiConnectionPreset::Nvidia,
        &config.agents.model_tiers.nvidia,
    )?;
    // Early versions of the named-connection migration persisted NVIDIA's
    // optional config value verbatim. With no explicit override that produced
    // a NULL endpoint, even though the provider has a real hosted default.
    // Repair only the canonical legacy row and never overwrite a user edit.
    conn.execute(
        "UPDATE external_api_connections
         SET endpoint = ?2
         WHERE id = ?1 AND (endpoint IS NULL OR trim(endpoint) = '')",
        params![LEGACY_NVIDIA_ID, nvidia_endpoint],
    )?;
    Ok(())
}

pub fn insert_legacy(
    conn: &Connection,
    id: &str,
    display_name: &str,
    credential_slug: &str,
    endpoint: Option<&str>,
    origin_preset: ExternalApiConnectionPreset,
    tiers: &ModelTierConfig,
) -> Result<()> {
    conn.execute(
        "INSERT INTO external_api_connections (
             id, display_name, mention_alias, endpoint, credential_slug, origin_preset,
             economy_model, default_model, reasoning_model
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(credential_slug) DO NOTHING",
        params![
            id,
            display_name,
            credential_slug,
            endpoint.map(str::trim).filter(|value| !value.is_empty()),
            credential_slug,
            preset_name(origin_preset),
            tiers.economy,
            tiers.default,
            tiers.reasoning,
        ],
    )?;
    Ok(())
}
