use crate::core::config::default_config;
use crate::db::external_api_connections::*;
use crate::models::{AgentType, ExternalApiConnection, ExternalApiConnectionPreset, MessageTarget};
use chrono::Utc;
use rusqlite::{params, Connection};

fn connection(id: &str, alias: &str, preset: ExternalApiConnectionPreset) -> ExternalApiConnection {
    let now = Utc::now();
    ExternalApiConnection {
        id: id.into(),
        display_name: id.into(),
        mention_alias: alias.into(),
        endpoint: Some("https://api.example.test".into()),
        credential_slug: format!("credential-{id}"),
        origin_preset: preset,
        economy_model: None,
        default_model: Some("model".into()),
        reasoning_model: None,
        created_at: now,
        updated_at: now,
        image_model: None,
        video_model: None,
        decision_model: None,
        tools_enabled: None,
        media_endpoint: None,
    }
}

#[test]
fn a_legacy_agent_runs_on_its_canonical_connection_only() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    assert!(legacy_connection_for_agent(&conn, &AgentType::LiteLlm)
        .unwrap()
        .is_none());

    backfill_legacy_config(&conn, &default_config()).unwrap();
    assert_eq!(
        legacy_connection_for_agent(&conn, &AgentType::LiteLlm)
            .unwrap()
            .map(|connection| connection.id),
        Some(LEGACY_LITELLM_ID.to_string())
    );
    assert_eq!(
        legacy_connection_for_agent(&conn, &AgentType::Nvidia)
            .unwrap()
            .map(|connection| connection.id),
        Some(LEGACY_NVIDIA_ID.to_string())
    );
    // A named connection is never a legacy agent's fallback.
    insert(
        &conn,
        &connection("named", "named", ExternalApiConnectionPreset::LiteLlm),
    )
    .unwrap();
    for agent in [AgentType::Ollama, AgentType::Custom, AgentType::ClaudeCode] {
        assert!(legacy_connection_for_agent(&conn, &agent)
            .unwrap()
            .is_none());
    }
}

#[test]
fn an_agent_level_tools_off_is_carried_onto_the_default_connection() {
    // KT-1687 — the slot switch is gone: its `off` moves onto the default
    // connection, the slot then follows the connection, and a restart
    // changes nothing more.
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let mut config = default_config();
    config.agents.lite_llm.tools_enabled = Some(false);
    backfill_legacy_config(&conn, &config).unwrap();

    for _ in 0..2 {
        carry_agent_tools_off(&conn, &config).unwrap();
        for connection in runtime_connections(&conn).unwrap() {
            sync_runtime_config(&connection, &mut config);
        }
    }
    let tools = |agent: &AgentType| {
        legacy_connection_for_agent(&conn, agent)
            .unwrap()
            .unwrap()
            .tools_enabled
    };
    assert_eq!(tools(&AgentType::LiteLlm), Some(false));
    assert_eq!(
        tools(&AgentType::Nvidia),
        None,
        "only the provider that was off"
    );
    assert_eq!(config.agents.lite_llm.tools_enabled, Some(false));
    assert_eq!(config.agents.nvidia.tools_enabled, None);

    // Switching the connection back on reaches the agent slot, and the
    // old agent value never resurrects.
    let mut connection = legacy_connection_for_agent(&conn, &AgentType::LiteLlm)
        .unwrap()
        .unwrap();
    connection.tools_enabled = Some(true);
    update(&conn, &connection).unwrap();
    carry_agent_tools_off(&conn, &config).unwrap();
    assert!(sync_runtime_config(&connection, &mut config));
    assert_eq!(config.agents.lite_llm.tools_enabled, Some(true));
    assert_eq!(tools(&AgentType::LiteLlm), Some(true));
}

#[test]
fn a_connection_switch_already_set_wins_over_the_agent_level_off() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let mut config = default_config();
    backfill_legacy_config(&conn, &config).unwrap();
    let mut connection = legacy_connection_for_agent(&conn, &AgentType::Nvidia)
        .unwrap()
        .unwrap();
    connection.tools_enabled = Some(true);
    update(&conn, &connection).unwrap();
    config.agents.nvidia.tools_enabled = Some(false);

    carry_agent_tools_off(&conn, &config).unwrap();
    sync_runtime_config(&connection, &mut config);

    assert_eq!(config.agents.nvidia.tools_enabled, Some(true));
}

#[test]
fn backfill_legacy_config_is_idempotent_across_restarts() {
    // KT-545 DoD #5 — a backend restart re-runs bootstrap on every boot;
    // it must never duplicate the canonical LiteLLM/NVIDIA rows or error
    // on the second pass.
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let config = default_config();

    backfill_legacy_config(&conn, &config).unwrap();
    backfill_legacy_config(&conn, &config).unwrap();
    backfill_legacy_config(&conn, &config).unwrap();

    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM external_api_connections WHERE id IN (?1, ?2)",
            params![LEGACY_LITELLM_ID, LEGACY_NVIDIA_ID],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        count, 2,
        "exactly one row per legacy preset, however many restarts"
    );
}

#[test]
fn mention_alias_is_unique_for_insert_and_update_case_insensitively() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    insert(
        &conn,
        &connection("groq-primary", "Groq", ExternalApiConnectionPreset::Other),
    )
    .unwrap();

    let insert_error = insert(
        &conn,
        &connection("groq-secondary", "groq", ExternalApiConnectionPreset::Other),
    )
    .unwrap_err()
    .to_string();
    assert!(insert_error.contains("already claimed"));

    let mut other = connection("other", "other", ExternalApiConnectionPreset::Other);
    insert(&conn, &other).unwrap();
    other.mention_alias = "GROQ".into();
    let update_error = update(&conn, &other).unwrap_err().to_string();
    assert!(update_error.contains("already claimed"));
}

#[test]
fn dynamic_alias_resolves_by_exact_match_to_typed_connection_target() {
    let connections = vec![
        connection("groq-primary", "groq", ExternalApiConnectionPreset::Other),
        connection(
            "nvidia-primary",
            "nvidia",
            ExternalApiConnectionPreset::Nvidia,
        ),
    ];

    let targets = resolve_connection_mentions("Ask @GROQ, then @nvidia.", &connections);
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].agent_type, AgentType::Custom);
    assert_eq!(targets[0].connection_id.as_deref(), Some("groq-primary"));
    assert_eq!(targets[1].agent_type, AgentType::Nvidia);
    assert_eq!(targets[1].connection_id.as_deref(), Some("nvidia-primary"));
    assert!(
        resolve_connection_mentions("mail@groq.example or @groq-fast", &connections).is_empty()
    );
}

#[test]
fn openrouter_roundtrips_and_routes_through_its_named_custom_connection() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let openrouter = connection(
        "openrouter-primary",
        "openrouter",
        ExternalApiConnectionPreset::OpenRouter,
    );
    insert(&conn, &openrouter).unwrap();

    let persisted = get(&conn, "openrouter-primary").unwrap().unwrap();
    assert_eq!(
        persisted.origin_preset,
        ExternalApiConnectionPreset::OpenRouter
    );
    let target = target_for_connection(&persisted);
    assert_eq!(target.agent_type, AgentType::Custom);
    assert_eq!(target.connection_id.as_deref(), Some("openrouter-primary"));
    assert_eq!(
        resolve_connection_mentions("Ask @openrouter.", &[persisted]),
        vec![target]
    );
}

#[test]
fn persisted_unknown_preset_is_rejected_without_exposing_its_value() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn.execute_batch("PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    conn.execute(
        "INSERT INTO external_api_connections \
         (id, display_name, mention_alias, credential_slug, origin_preset) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            "unknown-preset",
            "Unknown preset",
            "unknown-preset",
            "unknown-preset-key",
            "sensitive-unknown-preset"
        ],
    )
    .unwrap();

    let error = get(&conn, "unknown-preset").unwrap_err().to_string();
    assert!(error.contains("unknown persisted external connection preset"));
    assert!(!error.contains("sensitive-unknown-preset"));
}

#[test]
fn persisted_other_preset_remains_valid_and_routes_as_custom() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let other = connection("other-primary", "other", ExternalApiConnectionPreset::Other);
    insert(&conn, &other).unwrap();

    let persisted = get(&conn, "other-primary").unwrap().unwrap();
    assert_eq!(persisted.origin_preset, ExternalApiConnectionPreset::Other);
    assert_eq!(
        target_for_connection(&persisted).agent_type,
        AgentType::Custom
    );
}

#[test]
fn dynamic_connection_target_replaces_static_provider_target_without_losing_tier() {
    let connections = vec![connection(
        "nvidia-primary",
        "nvidia",
        ExternalApiConnectionPreset::Nvidia,
    )];
    let mut targets = vec![
        MessageTarget::agent(AgentType::Nvidia).with_tier(crate::models::ModelTier::Reasoning)
    ];

    merge_connection_mention_targets(
        &mut targets,
        resolve_connection_mentions("Ask @nvidia.", &connections),
    );

    assert_eq!(
        targets,
        vec![MessageTarget::agent(AgentType::Nvidia)
            .with_connection("nvidia-primary")
            .with_tier(crate::models::ModelTier::Reasoning)]
    );
}

#[test]
fn connections_keep_endpoints_and_credential_slugs_isolated() {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let now = Utc::now();
    for (id, alias, endpoint, credential_slug) in [
        (
            "connection-one",
            "one",
            "https://one.example.test",
            "credential-one",
        ),
        (
            "connection-two",
            "two",
            "https://two.example.test",
            "credential-two",
        ),
    ] {
        insert(
            &conn,
            &ExternalApiConnection {
                id: id.into(),
                display_name: alias.into(),
                mention_alias: alias.into(),
                endpoint: Some(endpoint.into()),
                credential_slug: credential_slug.into(),
                origin_preset: ExternalApiConnectionPreset::Other,
                economy_model: Some(format!("{alias}-economy")),
                default_model: Some(format!("{alias}-default")),
                reasoning_model: Some(format!("{alias}-reasoning")),
                created_at: now,
                updated_at: now,
                image_model: None,
                video_model: None,
                decision_model: None,
                tools_enabled: None,
                media_endpoint: None,
            },
        )
        .unwrap();
    }
    let connections = list(&conn).unwrap();
    assert_eq!(connections.len(), 2);
    assert_ne!(connections[0].endpoint, connections[1].endpoint);
    assert_ne!(
        connections[0].credential_slug,
        connections[1].credential_slug
    );
    assert_ne!(connections[0].economy_model, connections[1].economy_model);
    assert_ne!(connections[0].default_model, connections[1].default_model);
    assert_ne!(
        connections[0].reasoning_model,
        connections[1].reasoning_model
    );
}
