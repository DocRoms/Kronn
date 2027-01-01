use super::*;

use crate::models::{
    ExternalApiConnection, ExternalApiConnectionPreset, HostSyncMode, McpConfig, McpServer,
    McpSource, McpTransport,
};

fn server(id: &str, name: &str) -> McpServer {
    McpServer {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        transport: McpTransport::ApiOnly,
        source: McpSource::Manual,
        api_spec: None,
    }
}

fn config(id: &str, server: &str, label: &str) -> McpConfig {
    McpConfig {
        id: id.into(),
        server_id: server.into(),
        label: label.into(),
        env_keys: Vec::new(),
        env_encrypted: String::new(),
        args_override: None,
        is_global: true,
        include_general: true,
        config_hash: format!("hash-{id}"),
        project_ids: Vec::new(),
        host_sync: HostSyncMode::None,
    }
}

fn model_connection(id: &str, name: &str) -> ExternalApiConnection {
    let now = chrono::Utc::now();
    ExternalApiConnection {
        id: id.into(),
        display_name: name.into(),
        mention_alias: id.into(),
        endpoint: Some("https://api.example.test".into()),
        credential_slug: format!("credential-{id}"),
        origin_preset: ExternalApiConnectionPreset::Other,
        economy_model: None,
        default_model: Some("model".into()),
        reasoning_model: None,
        created_at: now,
        updated_at: now,
        image_model: None,
        video_model: None,
        media_endpoint: None,
        decision_model: None,
        tools_enabled: None,
    }
}

fn step(value: serde_json::Value) -> WorkflowStep {
    serde_json::from_value(value).unwrap()
}

/// An ApiCall step and an Agent step on the same foreign GitHub config, the
/// Agent step on a foreign model connection too.
fn workflow() -> Workflow {
    let mut workflow: Workflow = serde_json::from_value(serde_json::json!({
        "id": "wf-src", "name": "Reviews", "trigger": {"type": "Manual"},
        "steps": [], "enabled": false, "actions": [],
        "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    workflow.steps = vec![
        step(serde_json::json!({
            "name": "fetch", "step_type": {"type": "ApiCall"},
            "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
            "api_endpoint_path": "/user"
        })),
        step(serde_json::json!({
            "name": "review", "step_type": {"type": "Agent"}, "prompt_template": "Review",
            "agent": "Custom", "mcp_config_ids": ["src-gh", "src-jira"],
            "agent_settings": {"connection_id": "src-model"}
        })),
        step(serde_json::json!({
            "name": "comment", "step_type": {"type": "ApiCall"},
            "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
            "api_endpoint_path": "/comment"
        })),
    ];
    workflow
}

async fn database(
    setup: impl FnOnce(&Connection) -> Result<()> + Send + 'static,
) -> crate::db::Database {
    let db = crate::db::Database::open_in_memory().unwrap();
    db.with_conn(setup).await.unwrap();
    db
}

async fn needs_of(
    db: &crate::db::Database,
    workflow: Workflow,
    plugins: BTreeMap<String, String>,
) -> Vec<ConnectionImportNeed> {
    db.with_conn(move |conn| {
        needs(
            conn,
            &Imported {
                workflows: vec![&workflow],
                quick_prompts: Vec::new(),
                quick_apis: Vec::new(),
                plugins: &plugins,
                kept: &NONE_KEPT,
            },
            None,
        )
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_missing_plugin_connection_names_its_plugin_its_steps_and_the_one_local_config() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-github", "GitHub"))?;
        crate::db::mcps::upsert_server(conn, &server("mcp-atlassian", "Atlassian"))?;
        crate::db::mcps::insert_config(conn, &config("dst-gh", "mcp-github", "Team GitHub"))?;
        crate::db::mcps::insert_config(conn, &config("dst-jira", "mcp-atlassian", "Jira"))?;
        crate::db::mcps::insert_config(conn, &config("dst-jira-2", "mcp-atlassian", ""))?;
        crate::db::external_api_connections::insert(
            conn,
            &model_connection("dst-model", "LiteLLM"),
        )?;
        Ok(())
    })
    .await;
    let plugins = BTreeMap::from([("src-jira".to_owned(), "mcp-atlassian".to_owned())]);
    let needs = needs_of(&db, workflow(), plugins).await;
    assert_eq!(needs.len(), 3, "{needs:?}");

    let github = &needs[0];
    assert_eq!(
        (github.kind.as_str(), github.id.as_str()),
        (PLUGIN, "src-gh")
    );
    assert_eq!(github.plugin.as_deref(), Some("mcp-github"));
    assert_eq!(github.plugin_name.as_deref(), Some("GitHub"));
    assert_eq!(
        github.usages,
        vec![ConnectionImportUsage {
            owner_kind: "workflow".into(),
            owner_id: "wf-src".into(),
            owner: "Reviews".into(),
            steps: vec!["fetch".into(), "review".into(), "comment".into()],
            trigger: false,
            prompt_agent: None,
        }]
    );
    assert_eq!(
        github.candidates,
        vec![ConnectionImportCandidate {
            id: "dst-gh".into(),
            label: "Team GitHub".into()
        }]
    );
    assert_eq!(
        github.preselected.as_deref(),
        Some("dst-gh"),
        "the only one"
    );

    // The Agent step's config is known through the file's map only.
    let jira = &needs[1];
    assert_eq!(jira.id, "src-jira");
    assert_eq!(jira.plugin_name.as_deref(), Some("Atlassian"));
    assert_eq!(jira.usages[0].steps, vec!["review".to_owned()]);
    let labels: BTreeSet<_> = jira.candidates.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        BTreeSet::from(["Atlassian", "Jira"]),
        "an unlabelled config shows its plugin"
    );
    assert_eq!(jira.preselected, None, "two candidates: the user chooses");

    let model = &needs[2];
    assert_eq!(
        (model.kind.as_str(), model.id.as_str()),
        (MODEL, "src-model")
    );
    assert_eq!(model.plugin, None);
    assert_eq!(model.candidates[0].label, "LiteLLM");
    assert_eq!(model.preselected.as_deref(), Some("dst-model"));
}

#[tokio::test]
async fn a_connection_this_kronn_has_is_not_listed_and_none_configured_offers_nothing() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-github", "mcp-github"))?;
        crate::db::mcps::insert_config(conn, &config("src-gh", "mcp-github", "Same instance"))?;
        Ok(())
    })
    .await;
    let needs = needs_of(&db, workflow(), BTreeMap::new()).await;
    let ids: Vec<_> = needs.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, vec!["src-jira", "src-model"], "src-gh exists here");
    // Without the file's map the Agent step's plugin is unknown: every
    // config is offered, labelled with its plugin, none preselected.
    assert_eq!(needs[0].plugin, None);
    assert_eq!(needs[0].candidates[0].label, "mcp-github · Same instance");
    assert_eq!(needs[0].preselected, None);
    assert!(needs[1].candidates.is_empty(), "no model connection here");
    assert_eq!(needs[1].preselected, None);
}

/// A plugin this Kronn never installed is still named, by the registry.
#[tokio::test]
async fn a_plugin_this_kronn_never_installed_is_named_by_the_registry() {
    let db = database(|_| Ok(())).await;
    let plugins = BTreeMap::from([("src-jira".to_owned(), "mcp-atlassian".to_owned())]);
    let needs = needs_of(&db, workflow(), plugins).await;
    let jira = needs.iter().find(|n| n.id == "src-jira").expect("src-jira");
    let registry_name = crate::core::registry::builtin_registry()
        .into_iter()
        .find(|definition| definition.id == "mcp-atlassian")
        .expect("mcp-atlassian is a built-in plugin")
        .name;
    assert_eq!(jira.plugin.as_deref(), Some("mcp-atlassian"));
    assert_eq!(jira.plugin_name.as_deref(), Some(registry_name.as_str()));
    assert!(jira.candidates.is_empty());
}

fn need(kind: &str, id: &str, candidates: &[&str]) -> ConnectionImportNeed {
    ConnectionImportNeed {
        kind: kind.into(),
        id: id.into(),
        plugin: None,
        plugin_name: None,
        usages: Vec::new(),
        candidates: candidates
            .iter()
            .map(|id| ConnectionImportCandidate {
                id: (*id).into(),
                label: (*id).into(),
            })
            .collect(),
        preselected: None,
        kept: false,
        changed: None,
        local_label: None,
        local_misfit: Vec::new(),
        for_agents: Vec::new(),
        for_decision_models: Vec::new(),
    }
}

/// [`ConnectionRemap::new`] on `db`, its refusal as a string.
async fn remap_on(
    db: &crate::db::Database,
    needs: &[ConnectionImportNeed],
    choices: &[ConnectionImportChoice],
) -> Result<ConnectionRemap, String> {
    let (needs, choices) = (needs.to_vec(), choices.to_vec());
    db.with_conn(move |conn| {
        Ok(ConnectionRemap::new(conn, &needs, &choices).map_err(|error| error.to_string()))
    })
    .await
    .unwrap()
}

fn choice(kind: &str, source: &str, target: Option<&str>) -> ConnectionImportChoice {
    ConnectionImportChoice {
        kind: kind.into(),
        source_id: source.into(),
        target_id: target.map(str::to_owned),
    }
}

#[tokio::test]
async fn the_chosen_connection_replaces_the_foreign_id_in_every_step() {
    let db = database(|_| Ok(())).await;
    let needs = [
        need(PLUGIN, "src-gh", &["dst-gh"]),
        need(PLUGIN, "src-jira", &["dst-jira"]),
        need(MODEL, "src-model", &["dst-model"]),
    ];
    let remap = remap_on(
        &db,
        &needs,
        &[
            choice(PLUGIN, "src-gh", Some("dst-gh")),
            choice(PLUGIN, "src-jira", None),
            choice(MODEL, "src-model", Some("dst-model")),
        ],
    )
    .await
    .unwrap();
    let mut workflow = workflow();
    remap.apply_to_workflow(&mut workflow, &BTreeMap::new());
    assert_eq!(workflow.steps[0].api_config_id.as_deref(), Some("dst-gh"));
    assert_eq!(workflow.steps[2].api_config_id.as_deref(), Some("dst-gh"));
    assert_eq!(workflow.steps[1].mcp_config_ids, vec!["dst-gh", "src-jira"]);
    assert_eq!(
        workflow.steps[1]
            .agent_settings
            .as_ref()
            .and_then(|s| s.connection_id.as_deref()),
        Some("dst-model")
    );
    assert!(remap.is_deferred("src-jira"));
    assert!(!remap.is_deferred("src-gh"));
}

#[tokio::test]
async fn two_foreign_configs_bound_to_one_local_config_name_it_once() {
    let db = database(|_| Ok(())).await;
    let needs = [
        need(PLUGIN, "src-gh", &["dst-gh"]),
        need(PLUGIN, "src-jira", &["dst-gh"]),
    ];
    let remap = remap_on(
        &db,
        &needs,
        &[
            choice(PLUGIN, "src-gh", Some("dst-gh")),
            choice(PLUGIN, "src-jira", Some("dst-gh")),
        ],
    )
    .await
    .unwrap();
    let mut workflow = workflow();
    remap.apply_to_workflow(&mut workflow, &BTreeMap::new());
    assert_eq!(workflow.steps[1].mcp_config_ids, vec!["dst-gh"]);
}

#[tokio::test]
async fn a_choice_must_name_a_needed_connection_once_and_one_of_its_candidates() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-atlassian", "Atlassian"))?;
        crate::db::mcps::insert_config(conn, &config("dst-jira", "mcp-atlassian", "Jira"))?;
        Ok(())
    })
    .await;
    let needs = [need(PLUGIN, "src-gh", &["dst-gh"])];
    for (choices, error) in [
        (
            vec![choice(PLUGIN, "other", Some("dst-gh"))],
            "Unknown connection choice",
        ),
        (
            vec![choice(MODEL, "src-gh", None)],
            "Unknown connection choice",
        ),
        (
            vec![
                choice(PLUGIN, "src-gh", None),
                choice(PLUGIN, "src-gh", None),
            ],
            "Duplicate connection choice",
        ),
        (
            vec![choice(PLUGIN, "src-gh", Some("dst-gone"))],
            "dst-gone chosen for src-gh is not on this Kronn",
        ),
        (
            vec![choice(PLUGIN, "src-gh", Some("dst-jira"))],
            "dst-jira chosen for src-gh is a config of another plugin",
        ),
    ] {
        let refused = remap_on(&db, &needs, &choices).await.unwrap_err();
        assert!(refused.contains(error), "{refused}");
    }
    assert!(remap_on(&db, &needs, &[]).await.is_ok());
}

#[tokio::test]
async fn the_export_map_names_the_plugin_of_each_config_this_kronn_has() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-github", "GitHub"))?;
        crate::db::mcps::insert_config(conn, &config("src-gh", "mcp-github", "GitHub"))?;
        Ok(())
    })
    .await;
    let workflow = workflow();
    let plugins = db
        .with_conn(move |conn| connection_plugins(conn, [&workflow], []))
        .await
        .unwrap();
    assert_eq!(
        plugins,
        BTreeMap::from([("src-gh".to_owned(), "mcp-github".to_owned())]),
        "src-jira is not on this Kronn: nothing to say about it"
    );
}

fn preset_connection(
    id: &str,
    preset: ExternalApiConnectionPreset,
    decision_model: Option<&str>,
) -> ExternalApiConnection {
    ExternalApiConnection {
        origin_preset: preset,
        decision_model: decision_model.map(str::to_owned),
        ..model_connection(id, id)
    }
}

fn bare_workflow(id: &str, name: &str, steps: Vec<serde_json::Value>) -> Workflow {
    let mut workflow = workflow();
    workflow.id = id.into();
    workflow.name = name.into();
    workflow.steps = steps.into_iter().map(step).collect();
    workflow
}

fn quick_prompt(value: serde_json::Value) -> QuickPrompt {
    let mut base = serde_json::json!({
        "id": "qp-src", "name": "Summarise", "icon": "⚡", "prompt_template": "Summarise",
        "variables": [], "agent": "Custom",
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    });
    base.as_object_mut()
        .unwrap()
        .extend(value.as_object().unwrap().clone());
    serde_json::from_value(base).unwrap()
}

fn quick_api() -> QuickApi {
    serde_json::from_value(serde_json::json!({
        "id": "qa-src", "name": "Open PRs", "icon": "⚡",
        "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
        "api_endpoint_path": "/pulls", "project_id": null, "variables": [],
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap()
}

/// A LiteLLM step's connection is offered only LiteLLM connections, and a
/// Decide step's only an OpenRouter one with its decision model: an
/// incompatible connection is neither offered nor preselected.
#[tokio::test]
async fn a_model_connection_offers_only_what_its_use_can_run_on() {
    let db = database(|conn| {
        for connection in [
            preset_connection(
                "dst-or",
                ExternalApiConnectionPreset::OpenRouter,
                Some("m-decide"),
            ),
            preset_connection(
                "dst-or-other",
                ExternalApiConnectionPreset::OpenRouter,
                Some("m-x"),
            ),
            preset_connection(
                "dst-custom",
                ExternalApiConnectionPreset::Other,
                Some("m-decide"),
            ),
        ] {
            crate::db::external_api_connections::insert(conn, &connection)?;
        }
        Ok(())
    })
    .await;
    let workflow = bare_workflow(
        "wf-src",
        "Triage",
        vec![
            serde_json::json!({
                "name": "draft", "step_type": {"type": "Agent"}, "prompt_template": "Draft",
                "agent": "LiteLlm", "agent_settings": {"connection_id": "src-litellm"}
            }),
            serde_json::json!({
                "name": "route", "step_type": {"type": "Decide"},
                "decide": {"state": "x", "questions": [], "model": "m-decide", "connection_id": "src-decide"}
            }),
        ],
    );
    let needs = needs_of(&db, workflow, BTreeMap::new()).await;
    let litellm = needs.iter().find(|n| n.id == "src-litellm").unwrap();
    assert!(
        litellm.candidates.is_empty(),
        "no LiteLLM connection here: {litellm:?}"
    );
    assert_eq!(
        litellm.preselected, None,
        "an OpenRouter one is never chosen for it"
    );
    let decide = needs.iter().find(|n| n.id == "src-decide").unwrap();
    let ids: Vec<_> = decide.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["dst-or"],
        "OpenRouter with the step's decision model"
    );
    assert_eq!(decide.preselected.as_deref(), Some("dst-or"));
}

/// The shadow merge's agent and a Watch trigger name connections too: both
/// are listed, the export map knows the trigger's plugin, and the remap
/// replaces both.
#[tokio::test]
async fn the_shadow_merge_agent_and_the_watch_trigger_are_listed_and_remapped() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-github", "GitHub"))?;
        crate::db::mcps::insert_config(conn, &config("dst-gh", "mcp-github", "GitHub"))?;
        crate::db::external_api_connections::insert(
            conn,
            &model_connection("dst-model", "Custom"),
        )?;
        Ok(())
    })
    .await;
    let mut workflow = bare_workflow(
        "wf-src",
        "Watch PRs",
        vec![serde_json::json!({
            "name": "review", "step_type": {"type": "Agent"}, "prompt_template": "Review",
            "shadow_merge": {"agent": {"agent": "Custom", "connection_id": "src-merge"}}
        })],
    );
    workflow.trigger = serde_json::from_value(serde_json::json!({
        "type": "Watch", "api_plugin_slug": "mcp-github", "api_config_id": "src-watch",
        "api_endpoint_path": "/pulls", "interval": "*/5 * * * *"
    }))
    .unwrap();

    let ids = plugin_config_ids([&workflow], []);
    assert!(
        ids.contains("src-watch"),
        "the export maps the trigger's config: {ids:?}"
    );

    let needs = needs_of(&db, workflow.clone(), BTreeMap::new()).await;
    let watch = needs.iter().find(|n| n.id == "src-watch").expect("trigger");
    assert_eq!(watch.plugin.as_deref(), Some("mcp-github"));
    assert!(watch.usages[0].trigger, "{watch:?}");
    assert!(watch.usages[0].steps.is_empty());
    assert_eq!(watch.preselected.as_deref(), Some("dst-gh"));
    let merge = needs
        .iter()
        .find(|n| n.id == "src-merge")
        .expect("merge agent");
    assert_eq!(merge.kind, MODEL);
    assert_eq!(merge.usages[0].steps, vec!["review".to_owned()]);
    assert_eq!(merge.preselected.as_deref(), Some("dst-model"));

    let remap = remap_on(
        &db,
        &needs,
        &[
            choice(PLUGIN, "src-watch", Some("dst-gh")),
            choice(MODEL, "src-merge", Some("dst-model")),
        ],
    )
    .await
    .unwrap();
    remap.apply_to_workflow(&mut workflow, &BTreeMap::new());
    let WorkflowTrigger::Watch(watch) = &workflow.trigger else {
        panic!("a Watch trigger")
    };
    assert_eq!(watch.api_config_id.as_deref(), Some("dst-gh"));
    let merge = workflow.steps[0].shadow_merge.as_ref().unwrap();
    assert_eq!(
        merge.agent.as_ref().unwrap().connection_id.as_deref(),
        Some("dst-model")
    );
}

/// A Quick Prompt's own connection (the one hydrated onto the steps that run
/// it) is listed and replaced with its settings' one; a Quick API's config
/// is replaced too.
#[tokio::test]
async fn a_quick_prompt_and_a_quick_api_are_remapped() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-github", "GitHub"))?;
        crate::db::mcps::insert_config(conn, &config("dst-gh", "mcp-github", "GitHub"))?;
        crate::db::external_api_connections::insert(
            conn,
            &preset_connection("dst-or", ExternalApiConnectionPreset::OpenRouter, None),
        )?;
        crate::db::external_api_connections::insert(
            conn,
            &preset_connection("dst-litellm", ExternalApiConnectionPreset::LiteLlm, None),
        )?;
        Ok(())
    })
    .await;
    let mut prompt = quick_prompt(serde_json::json!({"connection_id": "src-or"}));
    let mut with_settings = quick_prompt(serde_json::json!({
        "id": "qp-2", "name": "Translate", "connection_id": "src-or",
        "agent_settings": {"connection_id": "src-or", "model": "gpt"}
    }));
    let mut api = quick_api();
    let imported = (prompt.clone(), with_settings.clone(), api.clone());
    let needs = db
        .with_conn(move |conn| {
            let plugins = BTreeMap::new();
            needs(
                conn,
                &Imported {
                    workflows: Vec::new(),
                    quick_prompts: vec![&imported.0, &imported.1],
                    quick_apis: vec![&imported.2],
                    plugins: &plugins,
                    kept: &NONE_KEPT,
                },
                None,
            )
        })
        .await
        .unwrap();
    let model = needs
        .iter()
        .find(|n| n.id == "src-or")
        .expect("the prompt's connection");
    assert_eq!(model.kind, MODEL);
    let owners: Vec<_> = model.usages.iter().map(|u| u.owner_id.as_str()).collect();
    assert_eq!(owners, vec!["qp-src", "qp-2"]);
    assert_eq!(
        model
            .candidates
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        vec!["dst-or"],
        "a Custom prompt runs on an OpenRouter connection, not a LiteLLM one"
    );
    assert_eq!(model.preselected.as_deref(), Some("dst-or"));
    let plugin = needs
        .iter()
        .find(|n| n.id == "src-gh")
        .expect("the Quick API's config");
    assert_eq!(plugin.usages[0].owner_kind, "quick_api");

    let remap = remap_on(
        &db,
        &needs,
        &[
            choice(MODEL, "src-or", Some("dst-or")),
            choice(PLUGIN, "src-gh", Some("dst-gh")),
        ],
    )
    .await
    .unwrap();
    remap.apply_to_quick_prompt(&mut prompt);
    remap.apply_to_quick_prompt(&mut with_settings);
    remap.apply_to_quick_api(&mut api);
    assert_eq!(prompt.connection_id.as_deref(), Some("dst-or"));
    assert_eq!(with_settings.connection_id.as_deref(), Some("dst-or"));
    assert_eq!(
        with_settings
            .agent_settings
            .as_ref()
            .and_then(|s| s.connection_id.as_deref()),
        Some("dst-or")
    );
    assert_eq!(api.api_config_id, "dst-gh");
    let refused = remap_on(&db, &needs, &[choice(MODEL, "src-or", Some("dst-litellm"))])
        .await
        .unwrap_err();
    assert!(
        refused.contains(
            "dst-litellm chosen for src-or cannot run where the file uses it (agent Custom)"
        ),
        "an existing connection of another agent is told apart from a missing one: {refused}"
    );
}

#[tokio::test]
async fn two_workflows_of_the_same_name_keep_their_usages_apart() {
    let db = database(|_| Ok(())).await;
    let step = || {
        serde_json::json!({
            "name": "fetch", "step_type": {"type": "ApiCall"},
            "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
            "api_endpoint_path": "/user"
        })
    };
    let first = bare_workflow("wf-1", "Reviews", vec![step()]);
    let second = bare_workflow("wf-2", "Reviews", vec![step()]);
    let needs = db
        .with_conn(move |conn| {
            let plugins = BTreeMap::new();
            needs(
                conn,
                &Imported {
                    workflows: vec![&first, &second],
                    quick_prompts: Vec::new(),
                    quick_apis: Vec::new(),
                    plugins: &plugins,
                    kept: &NONE_KEPT,
                },
                None,
            )
        })
        .await
        .unwrap();
    let owners: Vec<_> = needs[0]
        .usages
        .iter()
        .map(|u| u.owner_id.as_str())
        .collect();
    assert_eq!(owners, vec!["wf-1", "wf-2"]);
}

/// An OpenRouter connection (Custom) and a LiteLLM one.
async fn or_and_litellm() -> crate::db::Database {
    database(|conn| {
        crate::db::external_api_connections::insert(
            conn,
            &preset_connection("dst-or", ExternalApiConnectionPreset::OpenRouter, None),
        )?;
        crate::db::external_api_connections::insert(
            conn,
            &preset_connection("dst-litellm", ExternalApiConnectionPreset::LiteLlm, None),
        )?;
        Ok(())
    })
    .await
}

async fn prompt_needs(db: &crate::db::Database, prompt: QuickPrompt) -> Vec<ConnectionImportNeed> {
    db.with_conn(move |conn| {
        let plugins = BTreeMap::new();
        needs(
            conn,
            &Imported {
                workflows: Vec::new(),
                quick_prompts: vec![&prompt],
                quick_apis: Vec::new(),
                plugins: &plugins,
                kept: &NONE_KEPT,
            },
            None,
        )
    })
    .await
    .unwrap()
}

/// A connection this Kronn has, paired with another agent (a workflow saved
/// before KT-2032), is a row: its candidates are the connections that fit,
/// and it names the local one and what the use needs. Where it fits, it is
/// kept without a row.
#[tokio::test]
async fn an_existing_connection_of_another_agent_is_a_row_offering_the_ones_that_fit() {
    let db = or_and_litellm().await;
    let agent_step = |agent: &str| {
        serde_json::json!({
            "name": "draft", "step_type": {"type": "Agent"}, "prompt_template": "Draft",
            "agent": agent, "agent_settings": {"connection_id": "dst-or"}
        })
    };
    let needs = needs_of(
        &db,
        bare_workflow("wf-1", "Drafts", vec![agent_step("LiteLlm")]),
        BTreeMap::new(),
    )
    .await;
    assert_eq!(needs.len(), 1, "{needs:?}");
    let mismatch = &needs[0];
    assert_eq!(
        (mismatch.kind.as_str(), mismatch.id.as_str()),
        (MODEL, "dst-or")
    );
    assert_eq!(mismatch.local_label.as_deref(), Some("dst-or"));
    assert_eq!(mismatch.local_misfit, vec!["agent".to_owned()]);
    assert_eq!(mismatch.for_agents, vec![AgentType::LiteLlm]);
    let ids: Vec<_> = mismatch.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["dst-litellm"]);
    assert_eq!(mismatch.preselected.as_deref(), Some("dst-litellm"));

    let fits = needs_of(
        &db,
        bare_workflow("wf-2", "Drafts", vec![agent_step("Custom")]),
        BTreeMap::new(),
    )
    .await;
    assert!(fits.is_empty(), "a connection that fits is kept: {fits:?}");

    let remap = remap_on(&db, &needs, &[choice(MODEL, "dst-or", Some("dst-litellm"))])
        .await
        .unwrap();
    let mut workflow = bare_workflow("wf-1", "Drafts", vec![agent_step("LiteLlm")]);
    remap.apply_to_workflow(&mut workflow, &BTreeMap::new());
    assert_eq!(
        workflow.steps[0]
            .agent_settings
            .as_ref()
            .and_then(|s| s.connection_id.as_deref()),
        Some("dst-litellm")
    );
}

/// A Quick Prompt's settings connection is read by neither the save nor a
/// run: no agent rule narrows it, and it is not the prompt's own.
#[tokio::test]
async fn a_quick_prompts_settings_connection_has_no_agent_rule() {
    let db = or_and_litellm().await;
    let prompt = quick_prompt(serde_json::json!({
        "agent": "Nvidia", "agent_settings": {"connection_id": "src-settings"}
    }));
    let needs = prompt_needs(&db, prompt).await;
    assert_eq!(needs.len(), 1);
    assert!(needs[0].for_agents.is_empty(), "{needs:?}");
    assert_eq!(needs[0].candidates.len(), 2);
    assert_eq!(needs[0].preselected, None);
    assert_eq!(needs[0].usages[0].prompt_agent, None);
}

/// A Quick Prompt's own connection left for later is stored empty, whether it
/// is missing here or goes with another agent, and the import says what the
/// prompt then runs on: its agent's default endpoint, or nothing for Custom.
/// A connection that fits is kept (a Custom prompt on an OpenRouter one); a
/// blank id is no connection, cleared without a note.
#[tokio::test]
async fn a_quick_prompt_left_without_its_connection_says_what_it_runs_on() {
    let db = or_and_litellm().await;
    let preview =
        quick_prompt(serde_json::json!({"agent": "LiteLlm", "connection_id": "src-gone"}));
    let needs = prompt_needs(&db, preview).await;
    assert_eq!(needs[0].usages[0].prompt_agent, Some(AgentType::LiteLlm));
    assert_eq!(needs[0].for_agents, vec![AgentType::LiteLlm]);
    let blank = quick_prompt(serde_json::json!({"agent": "LiteLlm", "connection_id": "  "}));
    assert!(
        prompt_needs(&db, blank).await.is_empty(),
        "a blank id is no connection"
    );

    let notes = db
        .with_conn(|conn| {
            let mut notes = Vec::new();
            for (agent, connection) in [
                ("LiteLlm", "src-gone"),
                ("LiteLlm", "dst-or"),
                ("Custom", "src-gone"),
                ("LiteLlm", "dst-litellm"),
                ("Custom", "dst-or"),
                ("LiteLlm", ""),
            ] {
                let mut prompt =
                    quick_prompt(serde_json::json!({"agent": agent, "connection_id": connection}));
                let note = clear_unusable_prompt_connection(conn, &mut prompt)?;
                notes.push((prompt.connection_id, note));
            }
            Ok(notes)
        })
        .await
        .unwrap();
    let default_endpoint = "Quick Prompt « Summarise » is stored without a connection: it, and the steps that run it on the same agent, use this Kronn's default LiteLlm endpoint until one is chosen.";
    for (index, label) in [(0, "missing"), (1, "another agent's")] {
        let (kept, note) = &notes[index];
        assert_eq!(*kept, None, "{label}");
        let note = note.as_ref().expect(label);
        assert_eq!(note.reason, "prompt_default_endpoint", "{label}");
        assert_eq!(
            (note.owner_kind.as_str(), note.owner.as_str()),
            ("quick_prompt", "Summarise")
        );
        assert_eq!(note.agent, Some(AgentType::LiteLlm));
        assert_eq!(note.message, default_endpoint, "{label}");
    }
    assert_eq!(notes[0].1.as_ref().unwrap().connection_id, "src-gone");
    assert_eq!(
        notes[1].1.as_ref().unwrap().connection_label.as_deref(),
        Some("dst-or"),
        "the local connection is named"
    );
    let custom = notes[2].1.as_ref().unwrap();
    assert_eq!(
        (notes[2].0.clone(), custom.reason.as_str()),
        (None, "prompt_custom")
    );
    assert!(
        custom
            .message
            .contains("a Custom prompt cannot run until one is chosen"),
        "{custom:?}"
    );
    assert_eq!(
        notes[3],
        (Some("dst-litellm".into()), None),
        "a fitting one is kept"
    );
    assert_eq!(
        notes[4],
        (Some("dst-or".into()), None),
        "a Custom prompt on an OpenRouter connection is kept"
    );
    assert_eq!(notes[5], (None, None), "a blank id: cleared, no note");
}

/// A Decide step on a connection this Kronn has without its decision model is
/// a row too, and says so: `decision`, not `agent`. A blank shadow connection
/// is no connection, as the run reads it.
#[tokio::test]
async fn a_decide_connection_without_its_decision_model_is_a_decision_misfit() {
    let db = database(|conn| {
        crate::db::external_api_connections::insert(
            conn,
            &preset_connection(
                "dst-or",
                ExternalApiConnectionPreset::OpenRouter,
                Some("m-x"),
            ),
        )?;
        Ok(())
    })
    .await;
    let workflow = bare_workflow(
        "wf-1",
        "Route",
        vec![
            serde_json::json!({
                "name": "route", "step_type": {"type": "Decide"},
                "decide": {"state": "x", "questions": [], "model": "m-decide", "connection_id": "dst-or"}
            }),
            serde_json::json!({
                "name": "draft", "step_type": {"type": "Agent"}, "prompt_template": "Draft",
                "agent": "Custom", "agent_settings": {"connection_id": "   "}
            }),
        ],
    );
    let needs = needs_of(&db, workflow, BTreeMap::new()).await;
    assert_eq!(needs.len(), 1, "{needs:?}");
    assert_eq!(needs[0].local_label.as_deref(), Some("dst-or"));
    assert_eq!(needs[0].local_misfit, vec!["decision".to_owned()]);
    assert_eq!(needs[0].for_decision_models, vec!["m-decide".to_owned()]);
    assert!(needs[0].candidates.is_empty());
}

/// What a stored workflow and Quick API name that is not here: one note per
/// step or trigger, with the plugin's name; a config this Kronn has says
/// nothing.
#[tokio::test]
async fn the_plugin_configs_left_to_configure_are_noted_per_step_and_trigger() {
    let db = database(|conn| {
        crate::db::mcps::upsert_server(conn, &server("mcp-github", "GitHub"))?;
        crate::db::mcps::insert_config(conn, &config("dst-gh", "mcp-github", "Work"))?;
        Ok(())
    })
    .await;
    let mut workflow = bare_workflow(
        "wf-1",
        "Release",
        vec![
            serde_json::json!({
                "name": "fetch", "step_type": {"type": "ApiCall"},
                "api_plugin_slug": "mcp-github", "api_config_id": "src-gh"
            }),
            serde_json::json!({
                "name": "kept", "step_type": {"type": "ApiCall"},
                "api_plugin_slug": "mcp-github", "api_config_id": "dst-gh"
            }),
        ],
    );
    workflow.trigger = serde_json::from_value(serde_json::json!({
        "type": "Watch", "api_plugin_slug": "mcp-github", "api_config_id": "src-gh",
        "api_endpoint_path": "/pulls", "interval": "*/5 * * * *"
    }))
    .unwrap();
    let mut api = quick_api();
    api.id = "qa-local".into();
    let (notes, api_note) = db
        .with_conn(move |conn| {
            Ok((
                workflow_plugin_notes(conn, &workflow, &BTreeMap::new())?,
                quick_api_note(conn, &api)?,
            ))
        })
        .await
        .unwrap();
    let places: Vec<_> = notes
        .iter()
        .map(|n| {
            (
                n.step.as_deref(),
                n.part.as_deref(),
                n.connection_id.as_str(),
            )
        })
        .collect();
    assert_eq!(
        places,
        vec![
            (Some("fetch"), None, "src-gh"),
            (None, Some("trigger"), "src-gh")
        ]
    );
    assert!(notes.iter().all(|n| n.reason == "missing"
        && n.kind == PLUGIN
        && n.owner_id == "wf-1"
        && n.plugin_name.as_deref() == Some("GitHub")));
    assert_eq!(
        notes[0].message,
        "Workflow « Release », step `fetch`: plugin connection src-gh (GitHub) is not on this Kronn: it fails until a connection is chosen there."
    );
    let api_note = api_note.expect("the Quick API's config is not here");
    assert_eq!(
        (api_note.owner_kind.as_str(), api_note.owner_id.as_str()),
        ("quick_api", "qa-local")
    );
    assert_eq!(api_note.plugin_name.as_deref(), Some("GitHub"));
}

/// A blank plugin config id is no connection: neither a row nor a note, as
/// `quick_api_note` reads it.
#[tokio::test]
async fn a_blank_plugin_config_id_is_neither_a_row_nor_a_note() {
    let db = database(|_| Ok(())).await;
    let mut workflow = bare_workflow(
        "wf-1",
        "Release",
        vec![serde_json::json!({
            "name": "fetch", "step_type": {"type": "ApiCall"},
            "api_plugin_slug": "mcp-github", "api_config_id": "  ",
            "mcp_config_ids": [" "]
        })],
    );
    workflow.trigger = serde_json::from_value(serde_json::json!({
        "type": "Watch", "api_plugin_slug": "mcp-github", "api_config_id": " ",
        "api_endpoint_path": "/pulls", "interval": "*/5 * * * *"
    }))
    .unwrap();
    let mut api = quick_api();
    api.api_config_id = "   ".into();
    let (rows, notes, api_note) = db
        .with_conn(move |conn| {
            let plugins = BTreeMap::new();
            let rows = needs(
                conn,
                &Imported {
                    workflows: vec![&workflow],
                    quick_prompts: Vec::new(),
                    quick_apis: vec![&api],
                    plugins: &plugins,
                    kept: &NONE_KEPT,
                },
                None,
            )?;
            Ok((
                rows,
                workflow_plugin_notes(conn, &workflow, &plugins)?,
                quick_api_note(conn, &api)?,
            ))
        })
        .await
        .unwrap();
    assert!(rows.is_empty(), "{rows:?}");
    assert!(notes.is_empty(), "{notes:?}");
    assert!(api_note.is_none());
}

/// A Decide step that names no model of its own: no connection serves it,
/// and the sentence says so rather than naming a model « - ».
#[test]
fn a_decision_note_without_the_steps_model_says_the_step_names_none() {
    let owner = NoteOwner {
        kind: "workflow",
        id: "wf-1",
        name: "Triage",
    };
    let mut bare = note("decision_model", MODEL, &owner, "or-1");
    bare.step = Some("route".into());
    bare.part = Some("decision".into());
    bare.connection_label = Some("OpenRouter".into());
    let mut named = bare.clone();
    named.decision_model = Some("m-small".into());
    assert_eq!(
        finish(bare).message,
        "Workflow « Triage », step `route`, decision: the step names no decision model of its own, so connection « OpenRouter » (or-1) cannot serve it: the run refuses it until the step names one."
    );
    assert!(finish(named)
        .message
        .contains("not an OpenRouter connection with decision model m-small"));
}
