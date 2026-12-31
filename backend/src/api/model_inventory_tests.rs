use super::*;

fn entry(target: &str, model: &str, capabilities: &[&str]) -> CatalogModelEntry {
    let now = Utc::now();
    CatalogModelEntry {
        id: format!("{target}|{model}"),
        runtime_target_id: target.into(),
        agent_type: AgentType::Custom,
        model_id: model.into(),
        display_name: model.into(),
        resolved_model: None,
        description: None,
        display_alias: None,
        provenance: crate::models::ModelProvenance::Live,
        availability: ModelAvailability::Available,
        unavailable_reason: None,
        unavailable_detail: None,
        unavailable_code: None,
        capabilities: capabilities.iter().map(|word| word.to_string()).collect(),
        reasoning_modes: vec![],
        default_reasoning_mode: None,
        tier_assignment: None,
        cost_hint: None,
        listed_cost: None,
        privacy_note: None,
        manual_origin: false,
        first_seen_at: now,
        last_seen_at: Some(now),
        last_checked_at: now,
        created_at: now,
        updated_at: now,
        last_answered_at: None,
        listing: crate::models::CatalogListing::Unknown,
    }
}

fn source(
    location: ModelLocation,
    answered: &HashMap<(String, String), DateTime<Utc>>,
) -> Source<'_> {
    Source {
        label: "Source".into(),
        location,
        runs_tools: false,
        declares_types: true,
        blocked: None,
        pauses: vec![],
        roles: vec![],
        answered,
        answers_as: Some("Ollama".into()),
    }
}

#[test]
fn a_price_is_the_owners_then_the_listings_then_the_places() {
    let none = HashMap::new();
    let here = source(ModelLocation::Local, &none);
    let away = source(ModelLocation::Remote, &none);
    let mut model = entry("agent:ollama", "qwen", &["chat"]);
    assert_eq!(row(&here, &model).cost, ModelCostHint::Free);
    assert_eq!(row(&away, &model).cost, ModelCostHint::Unknown);
    model.listed_cost = Some(ModelCostHint::Paid);
    assert_eq!(row(&away, &model).cost, ModelCostHint::Paid);
    model.cost_hint = Some(ModelCostHint::Free);
    assert_eq!(row(&away, &model).cost, ModelCostHint::Free);
}

#[test]
fn an_ollama_cloud_model_is_neither_local_nor_free() {
    let none = HashMap::new();
    for name in ["kimi:cloud", "gpt-oss:120b-cloud"] {
        let cloud = row(
            &source(ModelLocation::Local, &none),
            &entry("agent:ollama", name, &["chat"]),
        );
        assert_eq!(cloud.location, ModelLocation::Remote, "{name}");
        assert_eq!(cloud.cost, ModelCostHint::Unknown, "{name}");
    }
}

#[test]
fn a_type_is_what_the_source_declares() {
    let none = HashMap::new();
    let mut from = source(ModelLocation::Remote, &none);
    let types = |from: &Source<'_>, words: &[&str]| row(from, &entry("http:a", "m", words)).types;
    assert_eq!(types(&from, &["chat", "tools"]), ["chat", "agentic"]);
    assert_eq!(types(&from, &["chat", "vision"]), ["chat", "vision"]);
    assert_eq!(types(&from, &["image"]), ["image"]);
    assert_eq!(types(&from, &[]), [UNKNOWN]);
    assert_eq!(types(&from, &["embedding"]), [UNKNOWN]);
    assert!(!row(&from, &entry("http:a", "m", &["chat"])).types_assumed);
    from.declares_types = false;
    assert!(row(&from, &entry("http:a", "m", &["chat"])).types_assumed);
    from.runs_tools = true;
    assert_eq!(types(&from, &[]), ["chat", "agentic"]);
}

#[test]
fn a_pause_covers_its_model_or_its_account_and_nothing_else() {
    use crate::core::agent_fallback::Cooldown;
    let until = Utc::now() + chrono::Duration::hours(1);
    let cooldown = |agent, model: &str| Cooldown {
        agent,
        model: model.into(),
        until,
        reason: "quota_exhausted".into(),
    };
    let none = HashMap::new();
    let state_of = |pauses, model: &str| {
        let mut from = source(ModelLocation::Remote, &none);
        from.pauses = pauses;
        let seen = row(&from, &entry("agent:codex", model, &["chat"]));
        (seen.state, seen.blocked_until)
    };
    let blocked = (ModelState::Blocked, Some(until));
    let free = (ModelState::Untried, None);
    let codex = Some(&AgentType::Codex);

    let one_model = [cooldown(AgentType::Codex, "big")];
    assert_eq!(state_of(pauses(&one_model, codex, None), "big"), blocked);
    assert_eq!(state_of(pauses(&one_model, codex, None), "small"), free);
    let account = [cooldown(AgentType::Codex, "")];
    assert_eq!(state_of(pauses(&account, codex, None), "small"), blocked);
    let other = Some(&AgentType::ClaudeCode);
    assert_eq!(state_of(pauses(&account, other, None), "small"), free);
    let connection = [cooldown(AgentType::Custom, "connection:a")];
    assert_eq!(state_of(pauses(&connection, None, Some("a")), "x"), blocked);
    assert_eq!(state_of(pauses(&connection, None, Some("b")), "x"), free);
}

#[test]
fn a_model_that_answered_and_is_now_refused_is_blocked() {
    let at = Utc::now();
    let answered = HashMap::from([(("Ollama".to_string(), "qwen".to_string()), at)]);
    let mut from = source(ModelLocation::Local, &answered);
    let mut model = entry("agent:ollama", "qwen", &["chat"]);
    let seen = row(&from, &model);
    assert_eq!(
        (seen.state, seen.last_answered_at),
        (ModelState::Answered, Some(at))
    );
    model.availability = ModelAvailability::Unavailable;
    model.unavailable_reason = Some(crate::models::ModelUnavailableReason::AccessDenied);
    let refused = row(&from, &model);
    assert_eq!(refused.state, ModelState::Blocked);
    assert_eq!(refused.reason.as_deref(), Some("access_denied"));
    assert_eq!(
        refused.last_answered_at,
        Some(at),
        "the past answer stays visible"
    );
    model.availability = ModelAvailability::Available;
    from.blocked = Some("agent_turned_off");
    assert_eq!(
        row(&from, &model).reason.as_deref(),
        Some("agent_turned_off")
    );
}

#[test]
fn only_a_fresh_transport_failure_blocks_an_answer_and_preserves_a_quota() {
    use crate::core::endpoint_reachability::{
        EndpointObservation, ProbeOutcome, UnreachableReason,
    };
    let now = Utc::now();
    let none = HashMap::new();
    let from = source(ModelLocation::Remote, &none);
    let mut model = entry("http:one", "shared", &["chat"]);
    model.last_answered_at = Some(now - chrono::Duration::days(1));
    let answered = row(&from, &model);
    let dns = EndpointObservation {
        outcome: ProbeOutcome::Unreachable {
            reason: UnreachableReason::Dns,
            http_status: None,
        },
        checked_at: now,
    };
    let mut paused = answered.clone();
    paused.state = ModelState::Blocked;
    paused.reason = Some("quota_exhausted".into());
    paused.blocked_until = Some(now + chrono::Duration::hours(1));
    let mut rows = [answered.clone(), paused.clone()];
    let failures = apply_connectivity(&mut rows, &[("one".into(), dns)], now);
    assert_eq!(
        failures["http:one"].unreachable_reason.as_deref(),
        Some("dns")
    );
    assert_eq!(failures["http:one"].checked_at, Some(now.to_rfc3339()));
    assert_eq!(rows[0].reason.as_deref(), Some("connection_unreachable"));
    assert_eq!(rows[0].last_answered_at, model.last_answered_at);
    assert_eq!(rows[1], paused);
    // Slow is not down: the problem is told with its date, nothing is blocked.
    let late = EndpointObservation {
        outcome: ProbeOutcome::Unreachable {
            reason: UnreachableReason::Timeout,
            http_status: None,
        },
        ..dns
    };
    let mut rows = [answered.clone(), paused.clone()];
    let problems = apply_connectivity(&mut rows, &[("one".into(), late)], now);
    assert_eq!(
        problems["http:one"].state,
        WorkerConnectivityState::Unverified
    );
    assert_eq!(
        problems["http:one"].unreachable_reason.as_deref(),
        Some("timeout")
    );
    assert_eq!(rows, [answered.clone(), paused.clone()]);
    for probes in [
        vec![],
        vec![(
            "one".into(),
            EndpointObservation {
                checked_at: now - chrono::Duration::days(1),
                ..dns
            },
        )],
        vec![(
            "one".into(),
            EndpointObservation {
                outcome: ProbeOutcome::Reachable { http_status: 401 },
                ..dns
            },
        )],
    ] {
        let mut rows = [answered.clone()];
        assert!(apply_connectivity(&mut rows, &probes, now).is_empty());
        assert_eq!(rows[0], answered);
    }
}

#[test]
fn a_filter_counts_what_it_removes_without_knowing() {
    let none = HashMap::new();
    let from = source(ModelLocation::Remote, &none);
    let mut free = entry("http:a", "free", &["chat"]);
    free.listed_cost = Some(ModelCostHint::Free);
    let mut paid = entry("http:a", "paid", &["chat"]);
    paid.listed_cost = Some(ModelCostHint::Paid);
    let rows: Vec<ModelRow> = [free, paid, entry("http:a", "silent", &[])]
        .iter()
        .map(|model| row(&from, model))
        .collect();
    let ask = |query: serde_json::Value| {
        select(rows.clone(), &serde_json::from_value(query).unwrap()).unwrap()
    };
    let names = |found: &ModelInventory| -> Vec<String> {
        found.models.iter().map(|row| row.model.clone()).collect()
    };
    let found = ask(serde_json::json!({"free": true}));
    assert_eq!(names(&found), ["free"]);
    assert_eq!(found.left_out_unknown, BTreeMap::from([("free", 1)]));
    assert_eq!(names(&ask(serde_json::json!({"free": false}))), ["paid"]);
    let usable = ask(serde_json::json!({"usable": true}));
    assert_eq!((usable.total, usable.left_out_unknown["usable"]), (0, 3));
    let short = ask(serde_json::json!({"limit": 1}));
    assert_eq!((short.total, short.shown), (3, 1));
    assert!(select(
        rows.clone(),
        &serde_json::from_value(serde_json::json!({"type": "audio"})).unwrap()
    )
    .unwrap_err()
    .contains("audio"));
    assert!(serde_json::from_value::<ModelQuery>(serde_json::json!({"typ": "chat"})).is_err());
}

#[test]
fn an_unfiltered_list_is_short_and_counts_each_source() {
    let none = HashMap::new();
    let from = source(ModelLocation::Remote, &none);
    let rows: Vec<ModelRow> = (0..12)
        .map(|n| row(&from, &entry("http:a", &format!("m{n:02}"), &["chat"])))
        .chain([row(&from, &entry("http:b", "other", &["chat"]))])
        .collect();
    let ask = |query: serde_json::Value| {
        select(rows.clone(), &serde_json::from_value(query).unwrap()).unwrap()
    };
    for plain in [serde_json::json!({}), serde_json::json!({"refresh": true})] {
        let list = ask(plain);
        assert_eq!((list.total, list.shown), (13, 10));
        let counts: Vec<_> = list
            .sources
            .iter()
            .map(|(target, line)| (target.as_str(), line.models, line.answered, line.blocked))
            .collect();
        assert_eq!(counts, [("http:a", 12, 0, 0), ("http:b", 1, 0, 0)]);
    }
    for asked in [
        serde_json::json!({"type": "chat"}),
        serde_json::json!({"offset": 10}),
        serde_json::json!({"limit": 200}),
    ] {
        assert!(ask(asked).sources.is_empty());
    }
    // A key of `sources` filters on that source alone.
    assert_eq!(ask(serde_json::json!({"query": "http:b"})).total, 1);
}

#[test]
fn a_comfyui_file_says_what_it_makes_and_how() {
    let mut file = crate::models::ComfyUiModel {
        folder: "diffusion_models".into(),
        file: "klein.safetensors".into(),
        family: Some(crate::core::comfyui::ComfyFamily::Flux2Klein4b),
        modality: Some(MediaModality::Image),
        chosen: false,
    };
    let roles = [("image", "klein.safetensors".to_string())];
    let known = comfy_row(&file, ModelLocation::Local, &roles);
    assert_eq!(
        (known.types, known.roles),
        (vec!["image".to_string()], vec!["image".to_string()])
    );
    assert_eq!(
        (known.cost, known.state),
        (ModelCostHint::Free, ModelState::Untried)
    );
    assert!(known.workflow.is_some());
    file.family = None;
    file.modality = None;
    let unknown = comfy_row(&file, ModelLocation::Local, &roles);
    assert_eq!(unknown.state, ModelState::Blocked);
    assert_eq!(unknown.reason.as_deref(), Some("workflow_not_chosen"));
    assert_eq!(unknown.types, [UNKNOWN]);
}

fn connection(id: &str) -> ExternalApiConnection {
    ExternalApiConnection {
        id: id.into(),
        display_name: id.to_uppercase(),
        mention_alias: id.into(),
        endpoint: Some("https://models.example.test/v1".into()),
        credential_slug: id.into(),
        origin_preset: crate::models::ExternalApiConnectionPreset::OpenRouter,
        economy_model: Some("shared".into()),
        default_model: None,
        reasoning_model: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        image_model: None,
        video_model: None,
        decision_model: None,
        tools_enabled: None,
        media_endpoint: None,
    }
}

/// `agent_list` settled a late probe with the provider's own check, and
/// `model_list` still called the same connection late.
#[tokio::test]
async fn a_late_probe_settled_by_its_provider_reads_the_same_in_both_lists() {
    use crate::db::external_api_connections::LEGACY_LITELLM_ID;
    let server = wiremock::MockServer::start().await;
    let list = serde_json::json!({"data": [{"id": "shared"}]});
    // Only the provider's own check carries the key: the plain probe is late.
    wiremock::Mock::given(wiremock::matchers::header(
        "authorization",
        "Bearer sk-test",
    ))
    .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(&list))
    .with_priority(1)
    .mount(&server)
    .await;
    wiremock::Mock::given(wiremock::matchers::any())
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(20)),
        )
        .with_priority(2)
        .mount(&server)
        .await;
    let mut row = connection(LEGACY_LITELLM_ID);
    row.origin_preset = crate::models::ExternalApiConnectionPreset::LiteLlm;
    row.endpoint = Some(server.uri());
    let mut other = connection("other");
    other.endpoint = Some(format!("{}/other", server.uri()));
    let connections = [row, other];
    let mut config = crate::core::config::default_config();
    config.agents.lite_llm.base_url = Some(server.uri());
    config.tokens.keys.push(crate::models::ApiKey {
        id: "k".into(),
        name: "k".into(),
        provider: "litellm".into(),
        value: "sk-test".into(),
        active: true,
    });
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config)),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    use crate::api::orchestration::{bounded_connection_reachability, connection_verdicts};
    let seen = bounded_connection_reachability(&connections).await;
    let late = seen.clone();
    assert!(late
        .iter()
        .all(|(_, seen)| crate::core::endpoint_reachability::is_late(seen.outcome)));
    // What `agent_list` already knows, then what `model_list` asks for itself.
    let silent = [(AgentType::LiteLlm, false)];
    let kept = connection_verdicts(&state, &connections, seen.clone(), Some(&silent)).await;
    assert_eq!(kept, late);
    let models = connection_verdicts(&state, &connections, seen, None).await;
    let problems = apply_connectivity(&mut [], &models, Utc::now());
    assert_eq!(problems.keys().collect::<Vec<_>>(), ["http:other"]);
    // The next reading of either list gets that same dated answer.
    assert_eq!(
        bounded_connection_reachability(&connections[..1]).await[0],
        models[0]
    );
}

/// A shared name does not share prices, answers or transport failures.
#[tokio::test]
async fn one_model_name_on_distinct_connections_keeps_independent_states() {
    let up = wiremock::MockServer::start().await;
    let down = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .respond_with(wiremock::ResponseTemplate::new(503))
        .expect(1)
        .mount(&down)
        .await;
    let (online, unavailable) = (up.uri(), down.uri());
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(move |conn| {
        for (id, endpoint) in [
            ("one", online.clone()),
            ("two", online),
            ("down", unavailable),
        ] {
            let mut connection = connection(id);
            connection.endpoint = Some(endpoint);
            external_api_connections::insert(conn, &connection)?;
            let target = store::http_runtime_target_id(id);
            let model = store::DiscoveredModel {
                model_id: "shared".into(),
                display_name: "Shared".into(),
                resolved_model: None,
                description: None,
                capabilities: vec!["chat".into()],
                reasoning_modes: vec![],
                default_reasoning_mode: None,
            };
            store::reconcile_live(conn, &target, &AgentType::Custom, &[model])?;
        }
        let one = store::http_runtime_target_id("one");
        store::record_listed_costs(conn, &one, &[("shared".into(), Some(ModelCostHint::Free))])?;
        store::clear_model_failure(conn, &one, "shared")?;
        store::record_refresh_failure(
            conn,
            &one,
            &AgentType::Custom,
            crate::models::ModelUnavailableReason::AccessDenied,
            "listing refused",
        )?;
        store::clear_model_failure(conn, &store::http_runtime_target_id("down"), "shared")?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = crate::core::config::default_config();
    // Closed on purpose: a ComfyUI running on this machine must not be read.
    config.comfyui.endpoint = Some("http://127.0.0.1:1".into());
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let query = ModelQuery {
        query: Some("shared".into()),
        ..Default::default()
    };
    let found = read(&state, &query).await.unwrap().unwrap();
    assert!(found.old_model_lists.iter().any(|label| label == "ONE"));
    assert!(found
        .old_model_lists_note
        .unwrap()
        .contains("nothing about the connection"));
    let facts: Vec<_> = found
        .models
        .iter()
        .map(|row| (row.source.as_str(), row.cost, row.state, row.roles.clone()))
        .collect();
    let economy = vec!["economy".to_string()];
    assert_eq!(
        facts,
        [
            (
                "ONE",
                ModelCostHint::Free,
                ModelState::Answered,
                economy.clone()
            ),
            (
                "TWO",
                ModelCostHint::Unknown,
                ModelState::Untried,
                economy.clone()
            ),
            ("DOWN", ModelCostHint::Unknown, ModelState::Blocked, economy),
        ]
    );
    assert!(found.models[2].last_answered_at.is_some());
    let query = ModelQuery {
        usable: Some(true),
        ..query
    };
    let response = list(State(state), Query(query)).await.0.data.unwrap();
    assert_eq!(response.total, 1);
    assert_eq!(response.models[0].source, "ONE");
    let json = serde_json::to_value(response).unwrap();
    let failure = &json["connection_problems"]["http:down"];
    assert_eq!(failure["unreachable_reason"], "http_status");
    assert_eq!(failure["http_status"], 503);
    assert!(failure["checked_at"].is_string());
}

#[tokio::test]
async fn pages_follow_each_other_and_a_refresh_reads_an_old_list_once() {
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let tags = serde_json::json!({"models": [
        {"name": "page-a:1b", "model": "page-a:1b", "size": 1, "digest": "a"},
        {"name": "page-b:1b", "model": "page-b:1b", "size": 1, "digest": "b"},
    ]});
    Mock::given(path("/api/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tags))
        .expect(1)
        .mount(&server)
        .await;
    let mut config = crate::core::config::default_config();
    config.comfyui.endpoint = Some("http://127.0.0.1:1".into());
    // No CLI of this machine is asked for its models.
    config.disabled_agents = cli_agents().to_vec();
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config)),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
    .with_ollama_base_url(server.uri());
    let ask = |refresh, offset| ModelQuery {
        query: Some("page-".into()),
        limit: Some(1),
        offset: Some(offset),
        refresh: Some(refresh),
        ..Default::default()
    };
    let before = read(&state, &ask(false, 0)).await.unwrap().unwrap();
    assert_eq!(before.total, 0, "a plain read asks nobody");
    let wrong = ModelQuery {
        kind: Some("poem".into()),
        ..ask(true, 0)
    };
    let refusal = read(&state, &wrong).await.unwrap().unwrap_err();
    assert!(refusal.contains("poem"), "refused before any list is read");
    let mut seen = Vec::new();
    for offset in 0..3 {
        // Each page asks for a refresh: the list just read is not read again.
        let page = read(&state, &ask(true, offset)).await.unwrap().unwrap();
        assert_eq!((page.total, page.refresh_incomplete), (2, false));
        seen.extend(page.models.into_iter().map(|row| row.model));
    }
    assert_eq!(seen, ["page-a:1b", "page-b:1b"]);
}

#[tokio::test]
async fn a_refresh_that_runs_out_of_time_says_so() {
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let late = ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(20));
    Mock::given(wiremock::matchers::any())
        .respond_with(late)
        .mount(&server)
        .await;
    let mut config = crate::core::config::default_config();
    config.disabled_agents = cli_agents().to_vec();
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config)),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
    .with_ollama_base_url(server.uri());
    let budget = std::time::Duration::from_millis(50);
    assert!(!refresh_lists(&state, budget).await.unwrap());
}

/// KT-2710 — the limits are those `media_generate` checks, a silent source stays
/// unknown, and a question about something else reads no media catalogue.
#[tokio::test]
async fn an_image_question_says_what_each_model_accepts_and_what_it_cost() {
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};
    let full = MockServer::builder().start().await;
    let silent = MockServer::builder().start().await;
    crate::api::media::clear_capability_cache();
    Mock::given(path("/v1/images/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                {"id": "painter", "supported_parameters": {
                    "aspect_ratio": {"type": "enum", "values": ["1:1", "16:9"]},
                    "resolution": {"type": "enum", "values": ["1K", "2K"]},
                    "background": {"type": "enum", "values": ["auto", "transparent"]},
                    "input_references": {"type": "range", "max": 3}}},
                {"id": "sketcher"}
            ]})),
        )
        .expect(1)
        .mount(&full)
        .await;
    let endpoints = [("full", full.uri()), ("silent", silent.uri())];
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(move |conn| {
        for (id, endpoint) in endpoints {
            let mut connection = connection(id);
            connection.endpoint = Some(endpoint);
            connection.origin_preset = crate::models::ExternalApiConnectionPreset::OpenRouter;
            external_api_connections::insert(conn, &connection)?;
            let models: Vec<_> = ["painter", "sketcher", "stranger", "writer"]
                .map(|name| store::DiscoveredModel {
                    model_id: name.into(),
                    display_name: name.into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec![if name == "writer" { "chat" } else { "image" }.into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                })
                .into();
            let target = store::http_runtime_target_id(id);
            store::reconcile_live(conn, &target, &AgentType::Custom, &models)?;
        }
        conn.execute(
            "INSERT INTO media_jobs (id, modality, status, connection_id, model, prompt, cost_usd,
                scheduled_at, deadline_at, completed_at, created_at, updated_at)
             VALUES ('j', 'image', 'completed', 'full', 'painter', 'a cat', 0.25, ?1, ?1, ?1, ?1, ?1)",
            [Utc::now().to_rfc3339()],
        )?;
        store::record_refresh_failure(
            conn,
            "http:full",
            &AgentType::Custom,
            crate::models::ModelUnavailableReason::AccessDenied,
            "a list was read once, so none is read again",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = crate::core::config::default_config();
    config.comfyui.endpoint = Some("http://127.0.0.1:1".into());
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let ask = |query: serde_json::Value| {
        let state = state.clone();
        async move {
            let query = serde_json::from_value(query).unwrap();
            read(&state, &query).await.unwrap().unwrap()
        }
    };

    // No type asked: no catalogue read (`expect(1)` counts the one below).
    let all = ask(serde_json::json!({"query": "er"})).await;
    assert!(all.models.iter().all(|row| row.media.is_none()));
    assert!(full
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|request| request.url.path() != "/v1/images/models"));

    let found = ask(serde_json::json!({"type": "image", "query": "er"})).await;
    let row = |source: &str, model: &str| {
        found
            .models
            .iter()
            .find(|row| row.source == source && row.model == model)
            .unwrap()
    };
    assert_eq!(found.total, 6);
    // Not in the catalogue: unknown, and not one more read (`expect(1)`).
    let stranger = row("FULL", "stranger").media.as_ref().unwrap();
    assert!(!stranger.limits_known);
    let painter = row("FULL", "painter");
    assert_eq!(painter.state, ModelState::Answered);
    assert!(painter.last_answered_at.is_some());
    assert_eq!(
        serde_json::to_value(&painter.media).unwrap(),
        serde_json::json!({
            "limits_known": true,
            "resolutions": ["1K", "2K"],
            "aspect_ratios": ["1:1", "16:9"],
            "transparent_background": true,
            "source_images": ["reference"],
            "max_input_references": 3,
            "seed": false,
            "negative_prompt": false, "seamless": false,
            "usable": false,
            "observed_cost": {"usd": 0.25, "per": "image", "samples": 1}
        })
    );
    // Listed without a word about pictures: unknown, as `media_generate` says.
    let sketcher = row("FULL", "sketcher");
    assert_eq!(sketcher.state, ModelState::Untried);
    assert_eq!(
        serde_json::to_value(&sketcher.media).unwrap(),
        serde_json::json!({"limits_known": true, "transparent_background": false,
            "negative_prompt": false, "seamless": false, "usable": false})
    );
    // The same name elsewhere, with no catalogue: unknown, and no borrowed cost.
    let elsewhere = row("SILENT", "painter");
    assert_eq!(elsewhere.state, ModelState::Untried);
    assert_eq!(
        serde_json::to_value(&elsewhere.media).unwrap(),
        serde_json::json!({"limits_known": false, "negative_prompt": false, "seamless": false, "usable": false})
    );

    // KT-2764: « usable » is what can start, not what once answered.
    state.config.write().await.media_allowed_models = vec![crate::models::MediaAllowedModel {
        connection_id: "full".into(),
        modality: crate::models::MediaModality::Image,
        model: "sketcher".into(),
    }];
    let names = |found: ModelInventory| -> Vec<String> {
        found.models.into_iter().map(|row| row.model).collect()
    };
    let can = ask(serde_json::json!({"type": "image", "usable": true})).await;
    assert_eq!(names(can), ["sketcher"]);
    let cannot = ask(serde_json::json!({"type": "image", "usable": false, "query": "full"})).await;
    assert!(names(cannot).contains(&"painter".to_string()));
}

/// KT-2710 — "none" only when `media_generate` would refuse, never when nobody says.
#[test]
fn a_source_image_is_refused_only_when_a_generation_would_refuse_it() {
    use crate::models::{ExternalApiConnectionPreset as Preset, MediaReferenceLimit};
    let told =
        |preset: Preset, modality, catalogue: Option<serde_json::Value>, limit: Option<u32>| {
            let mut connection = connection("one");
            connection.origin_preset = preset;
            let advertised = catalogue.map(|entry| {
                let body = serde_json::json!({"data": [entry]});
                crate::agents::media_capabilities::catalogue_capabilities(&body, modality)
                    .unwrap()
                    .remove(0)
            });
            let known = advertised.is_some();
            let limits: Vec<_> = limit
                .map(|max_input_references| MediaReferenceLimit {
                    connection_id: "one".into(),
                    endpoint: crate::api::media_reference_settings::endpoint(&connection),
                    workflow: None,
                    model: "m".into(),
                    modality,
                    max_input_references,
                })
                .into_iter()
                .collect();
            let resolved = crate::api::media_reference_settings::resolve(
                &connection,
                "m",
                modality,
                advertised,
                &limits,
            );
            let facts = media_facts::facts(&connection, resolved, known, None, true);
            (facts.source_images, facts.source_images_blocker.is_some())
        };
    let (image, video) = (MediaModality::Image, MediaModality::Video);
    let bare = || Some(serde_json::json!({"id": "m"}));
    let frames = Some(serde_json::json!({"id": "m", "supported_frame_images": ["first_frame"]}));
    let none = Some(serde_json::json!({"id": "m", "supported_parameters": {
        "input_references": {"type": "range", "max": 0}}}));
    let router = Preset::OpenRouter;
    assert_eq!(told(router, video, None, None), (None, false));
    assert_eq!(
        told(router, video, frames, None),
        (Some(vec!["first_frame"]), false)
    );
    assert_eq!(told(router, video, bare(), None), (Some(vec![]), false));
    assert_eq!(told(router, image, None, None), (None, false));
    assert_eq!(told(router, image, bare(), None), (None, false));
    assert_eq!(told(router, image, none, None), (Some(vec![]), false));
    assert_eq!(told(router, image, None, Some(0)), (Some(vec![]), false));
    assert_eq!(
        told(router, image, None, Some(2)),
        (Some(vec!["reference"]), false)
    );
    for modality in [image, video] {
        assert_eq!(
            told(Preset::Nvidia, modality, None, None),
            (Some(vec![]), true)
        );
    }
}

/// KT-2710 — an installed file is described before any model is chosen.
#[tokio::test]
async fn a_comfyui_file_is_described_before_the_first_choice() {
    let mut config = crate::core::config::default_config();
    config.comfyui.endpoint = Some("http://127.0.0.1:1".into());
    assert!(crate::api::comfyui::local_connection(&config.comfyui).is_none());
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config.clone())),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let file = crate::models::ComfyUiModel {
        folder: "diffusion_models".into(),
        file: "klein.safetensors".into(),
        family: Some(crate::core::comfyui::ComfyFamily::Flux2Klein4b),
        modality: Some(MediaModality::Image),
        chosen: false,
    };
    let mut rows = vec![comfy_row(&file, ModelLocation::Local, &[])];
    media_facts::describe(&state, &config, &mut rows, Some("image"), &[], &[]).await;
    let media = rows[0].media.as_ref().expect("the file is described");
    assert!(!media.aspect_ratios.is_empty(), "{media:?}");
    assert_eq!(media.transparent_background, Some(false));
}

/// KT-2710 — SDXL told only by its header takes a source image, as a generation says.
#[tokio::test]
async fn a_comfyui_file_known_by_its_header_keeps_its_workflow() {
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};
    let server = MockServer::builder().start().await;
    for node in ["LoadImage", "VAEEncode"] {
        Mock::given(path(format!("/object_info/{node}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({node: {}})))
            .mount(&server)
            .await;
    }
    Mock::given(path("/models/checkpoints"))
        .respond_with(ResponseTemplate::new(200).set_body_json(["my-own-name.safetensors"]))
        .mount(&server)
        .await;
    let mut config = crate::core::config::default_config();
    config.comfyui.endpoint = Some(server.uri());
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config.clone())),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let file = crate::models::ComfyUiModel {
        folder: "checkpoints".into(),
        file: "my-own-name.safetensors".into(),
        family: Some(crate::core::comfyui::ComfyFamily::Sdxl),
        modality: Some(MediaModality::Image),
        chosen: false,
    };
    let mut rows = vec![comfy_row(&file, ModelLocation::Local, &[])];
    media_facts::describe(&state, &config, &mut rows, Some("image"), &[], &[]).await;
    let media = rows[0].media.as_ref().unwrap();
    assert_eq!(media.source_images, Some(vec!["reference"]), "{media:?}");
    assert_eq!(media.max_input_references, Some(1));
}

/// KT-2764 — the row and both filters agree about a model that is allowed and blocked.
#[tokio::test]
async fn a_blocked_media_model_is_not_usable_in_its_row_nor_in_the_filter() {
    let mut config = crate::core::config::default_config();
    config.media_allowed_models = vec![crate::models::MediaAllowedModel {
        connection_id: "one".into(),
        modality: crate::models::MediaModality::Image,
        model: "painter".into(),
    }];
    let mut connection = connection("one");
    connection.endpoint = Some("http://127.0.0.1:1".into());
    let connections = [connection];
    let none = HashMap::new();
    let open = row(
        &source(ModelLocation::Remote, &none),
        &entry("http:one", "painter", &["image"]),
    );
    let mut blocked = open.clone();
    blocked.state = ModelState::Blocked;
    let state = AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(config.clone())),
        std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap()),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    for (row, usable) in [(open, true), (blocked, false)] {
        for asked in [true, false] {
            let query = ModelQuery {
                kind: Some("image".into()),
                usable: Some(asked),
                ..Default::default()
            };
            let mut rows = vec![row.clone()];
            assert!(media_facts::keep_usable(
                &config,
                &mut rows,
                &query,
                &connections
            ));
            assert_eq!(rows.len() == 1, asked == usable, "{usable} {asked}");
        }
        let mut rows = [row];
        media_facts::describe(&state, &config, &mut rows, Some("image"), &connections, &[]).await;
        assert_eq!(rows[0].media.as_ref().unwrap().usable, usable);
    }
}
