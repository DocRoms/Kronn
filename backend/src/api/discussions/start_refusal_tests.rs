use super::*;
use crate::api::discussions::streaming::AgentExecutionOutcome;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn failure(reason: ModelUnavailableReason, action: &str) -> CatalogPreflightFailure {
    CatalogPreflightFailure {
        runtime_target_id: "http:external-api-litellm".into(),
        agent_type: AgentType::LiteLlm,
        model_id: Some("vertex_ai/claude-fable-5@default".into()),
        reason,
        detail: "Access denied (HTTP 401): the proxy lists this model but refuses it".into(),
        detail_code: None,
        last_checked_at: "2026-10-06T08:15:00Z".parse().unwrap(),
        recommended_action: action.into(),
        replacement: None,
    }
}

fn payload(content: &str) -> serde_json::Value {
    serde_json::from_str(
        content
            .strip_prefix("[kronn:agent-error]\n")
            .expect(content),
    )
    .unwrap()
}

#[test]
fn a_stored_access_denial_names_the_model_the_reason_and_its_date() {
    let refusal = failure(ModelUnavailableReason::AccessDenied, "choose_another_model");
    let summary = preflight_refusal_summary(&AgentType::LiteLlm, "fr", &refusal);
    assert!(
        summary.contains("vertex_ai/claude-fable-5@default"),
        "{summary}"
    );
    assert!(summary.contains("accès refusé"), "{summary}");
    assert!(summary.contains("2026-10-06 08:15 UTC"), "{summary}");
    assert!(
        summary.contains("Réglages › Agents et modèles › LiteLLM"),
        "{summary}"
    );
    // The old sentence merged two causes into one guess.
    assert!(
        !summary.contains("introuvable ou accès refusé"),
        "{summary}"
    );

    let card = payload(&preflight_refusal_card(
        &summary,
        ModelTier::Default,
        &refusal,
        Some("job-1"),
    ));
    assert_eq!(card["kind"], "model_error");
    assert_eq!(card["status"], 401);
    assert_eq!(card["tier"], "default");
    assert_eq!(card["retry_dispatch_id"], "job-1");
    assert_eq!(card["summary"], summary);
    assert!(card["detail"].as_str().unwrap().contains("(access_denied)"));
}

#[test]
fn a_catalogue_probe_failure_does_not_claim_a_model_was_rejected() {
    use ModelUnavailableReason as R;
    for (reason, action) in [
        (R::ProviderError, "recheck_catalog"),
        (R::Timeout, "recheck_catalog"),
        (R::CliMissing, "install_cli"),
        (R::AuthRequired, "authenticate"),
        (R::InvalidCatalog, "configure_manual_model"),
    ] {
        let mut refusal = failure(reason, action);
        refusal.agent_type = AgentType::Codex;
        refusal.detail = "Failed to synchronize managed preferences".into();
        for (locale, expected) in [
            ("fr", "vérification du modèle"),
            ("en", "could not verify"),
            ("es", "no pudo verificar"),
            ("zh", "无法验证"),
        ] {
            let text = preflight_refusal_summary(&AgentType::Codex, locale, &refusal);
            assert!(text.contains(expected), "{text}");
            assert!(
                text.contains("Codex") && text.contains("2026-10-06 08:15 UTC"),
                "{text}"
            );
            assert!(!text.contains("managed preferences"), "{text}");
            if locale == "fr" {
                assert!(text.contains("Réglages › Agents et modèles"), "{text}");
            }
        }
    }
}

#[test]
fn every_catalogue_refusal_reads_as_its_own_cause() {
    use ModelUnavailableReason as R;
    let reasons = [
        (R::AccessDenied, "choose_another_model"),
        (R::NotFound, "choose_another_model"),
        (R::Disappeared, "choose_replacement"),
        (R::AuthRequired, "authenticate"),
        (R::Timeout, "recheck_catalog"),
        (R::CliMissing, "install_cli"),
        (R::InvalidCatalog, "configure_manual_model"),
        (R::ProviderError, "recheck_catalog"),
        (R::Unsupported, "configure_manual_model"),
    ];
    for language in ["fr", "en", "es", "zh"] {
        let summaries: std::collections::HashSet<String> = reasons
            .iter()
            .map(|(reason, action)| {
                preflight_refusal_summary(&AgentType::Ollama, language, &failure(*reason, action))
            })
            .collect();
        assert_eq!(summaries.len(), reasons.len(), "{language}: {summaries:?}");
        for summary in &summaries {
            assert!(summary.contains("2026-10-06 08:15 UTC"), "{summary}");
            assert!(!summary.contains("LiteLLM"), "{summary}");
        }
    }
    // Only a refused model sends the user to pick another one.
    let auth = preflight_refusal_summary(
        &AgentType::ClaudeCode,
        "en",
        &failure(R::AuthRequired, "authenticate"),
    );
    assert!(!auth.contains("Choose another model"), "{auth}");
    assert!(auth.contains("Sign the agent in again"), "{auth}");
}

#[test]
fn the_vpn_card_is_typed_and_never_carries_the_address() {
    let refusal = StartRefusal {
        reason: UnreachableReason::Dns,
        checked_at: Utc::now(),
    };
    let card = payload(&unreachable_card(
        "LiteLlm",
        "fr",
        ModelTier::Economy,
        &refusal,
        Some("job-2"),
    ));
    assert_eq!(card["kind"], "agent_error");
    assert_eq!(card["status"], serde_json::Value::Null);
    let summary = card["summary"].as_str().unwrap();
    assert!(summary.contains("VPN"), "{summary}");
    assert!(summary.contains("DNS"), "{summary}");
    assert!(card["detail"].as_str().unwrap().contains("dns"));
    assert!(!card.to_string().contains("http"), "{card}");
}

#[test]
fn the_probed_address_is_the_one_the_runner_calls() {
    let endpoints = HttpEndpoints {
        tools: Default::default(),
        lite_llm: Some("http://litellm.example.test".into()),
        nvidia: None,
    };
    assert_eq!(
        launch_endpoint(&AgentType::LiteLlm, None, &endpoints).as_deref(),
        Some("http://litellm.example.test")
    );
    assert_eq!(
        launch_endpoint(&AgentType::Custom, Some(" http://named "), &endpoints).as_deref(),
        Some("http://named")
    );
    // NVIDIA's hosted service and connection-less customs are not probed.
    assert_eq!(launch_endpoint(&AgentType::Nvidia, None, &endpoints), None);
    assert_eq!(launch_endpoint(&AgentType::Custom, None, &endpoints), None);
}

/// Answers every prompt at once and records it.
struct Recording(Arc<Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl crate::acp::AcpTransport for Recording {
    async fn initialize(
        &self,
        _: crate::acp::AcpInitialize,
    ) -> Result<crate::acp::AcpNegotiatedCapabilities, crate::acp::AcpError> {
        Ok(crate::acp::AcpNegotiatedCapabilities {
            protocol_version: 1,
            capabilities: std::collections::BTreeSet::from([
                crate::acp::AcpCapability::Sessions,
                crate::acp::AcpCapability::Streaming,
                crate::acp::AcpCapability::Cancellation,
                crate::acp::AcpCapability::McpInjection,
            ]),
        })
    }
    async fn create_session(&self) -> Result<crate::acp::AcpSessionTarget, crate::acp::AcpError> {
        crate::acp::AcpSessionTarget::new(crate::acp::AcpAgent::ClaudeCode, "kt1154")
    }
    async fn config_options(&self) -> Vec<crate::acp::AcpConfigOption> {
        Vec::new()
    }
    async fn set_config_option(
        &self,
        _: &crate::acp::AcpSessionTarget,
        _: &str,
        _: &str,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn resume_session(
        &self,
        _: &crate::acp::AcpSessionTarget,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn prompt(
        &self,
        _: &crate::acp::AcpSessionTarget,
        prompt: &str,
        events: tokio::sync::mpsc::Sender<crate::acp::AcpSessionEvent>,
    ) -> Result<(), crate::acp::AcpError> {
        self.0.lock().unwrap().push(prompt.to_string());
        let _ = events
            .send(crate::acp::AcpSessionEvent::TextDelta("done".into()))
            .await;
        let _ = events.send(crate::acp::AcpSessionEvent::Completed).await;
        Ok(())
    }
    async fn cancel(&self, _: &crate::acp::AcpSessionTarget) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
}

struct Room {
    db: Arc<crate::db::Database>,
    _project: tempfile::TempDir,
    _route: crate::agents::runner::test_acp_routes::RouteGuard,
    prompts: Arc<Mutex<Vec<String>>>,
}

async fn room() -> Room {
    let project = tempfile::tempdir().unwrap();
    let project_path = project.path().to_str().unwrap().to_owned();
    let work_dir =
        crate::agents::runner::resolve_agent_work_dir(Some(&project_path), &project_path).unwrap();
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        Arc::new(Recording(prompts.clone())),
    );
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let project_row: crate::models::Project = serde_json::from_value(serde_json::json!({
        "id": "proj-kt1154", "name": "proj-kt1154", "path": project_path,
        "repo_url": null, "token_override": null, "ai_config": {"detected": false, "configs": []},
        "created_at": Utc::now().to_rfc3339(), "updated_at": Utc::now().to_rfc3339()
    }))
    .unwrap();
    db.with_conn(move |conn| crate::db::projects::insert_project(conn, &project_row))
        .await
        .unwrap();
    Room {
        db,
        _project: project,
        _route: route,
        prompts,
    }
}

async fn discussion(
    db: &crate::db::Database,
    id: &str,
    agent: &str,
    tier: &str,
    model: Option<&str>,
) {
    let (id, agent, tier, model) = (
        id.to_string(),
        agent.to_string(),
        tier.to_string(),
        model.map(str::to_string),
    );
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO discussions (id, title, agent, language, project_id, created_at, updated_at,
                                      awaiting_agent, model_tier, model)
             VALUES (?1, ?1, ?2, 'fr', 'proj-kt1154', datetime('now'), datetime('now'), 1, ?3, ?4)",
            rusqlite::params![id, agent, tier, model],
        )?;
        let user = DiscussionMessage {
            id: format!("{id}-u"),
            role: MessageRole::User,
            channel: MessageChannel::Main,
            content: "go".into(),
            agent_type: None,
            timestamp: Utc::now(),
            tokens_used: 0,
            session_tokens_at_message: None,
            recovered_partial: false,
            auth_mode: None,
            model_tier: None,
            model: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            source_msg_id: None,
            duration_ms: None,
            lint_report: None,
            target_agent: None,
            reply_to_message_id: None,
        };
        crate::db::discussions::insert_message(conn, &id, &user)?;
        Ok(())
    })
    .await
    .unwrap();
}

fn state_on(db: Arc<crate::db::Database>, lite_llm: &str) -> crate::AppState {
    let mut config = crate::core::config::default_config();
    config.agents.claude_code.full_access = true;
    config.agents.lite_llm.base_url = Some(lite_llm.to_string());
    crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn start(state: crate::AppState, id: &str) -> (AgentExecutionOutcome, Duration) {
    use axum::response::IntoResponse;
    let started = Instant::now();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let response = crate::api::discussions::streaming::make_agent_stream_inner(
        state,
        id.into(),
        None,
        None,
        None,
        None,
        Some(tx),
    )
    .await
    .into_response();
    let _ = axum::body::to_bytes(response.into_body(), 1024 * 1024).await;
    let outcome = rx.await.unwrap();
    (outcome, started.elapsed())
}

async fn system_cards(db: &crate::db::Database, id: &str) -> Vec<serde_json::Value> {
    let id = id.to_string();
    db.with_read_conn(move |conn| crate::db::discussions::list_messages(conn, &id))
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == MessageRole::System)
        .filter_map(|message| {
            message
                .content
                .strip_prefix("[kronn:agent-error]\n")
                .map(|json| serde_json::from_str(json).unwrap())
        })
        .collect()
}

/// Port 1 is closed on any developer machine or CI runner, and dialing it
/// needs no bind.
const CLOSED_ENDPOINT: &str = "http://127.0.0.1:1";

#[tokio::test]
#[serial_test::serial]
async fn an_unreachable_endpoint_fails_its_agent_fast_and_the_others_still_start() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let room = room().await;
    discussion(&room.db, "d-lite", "LiteLlm", "default", None).await;
    discussion(&room.db, "d-claude", "ClaudeCode", "default", None).await;
    let endpoint = "http://127.0.0.1:1/start-refusal";
    if cfg!(windows) {
        // Windows retries a refused TCP connection past the start budget.
        // Only a confirmed transport failure should stop this launch.
        use crate::core::endpoint_reachability::{ProbeBudget, SHARED};
        SHARED
            .observe(
                endpoint,
                ProbeBudget {
                    connect: Duration::from_secs(8),
                    total: Duration::from_secs(10),
                },
            )
            .await;
    }
    let state = state_on(room.db.clone(), endpoint);

    let ((lite, _), (claude, _)) = tokio::join!(
        start(state.clone(), "d-lite"),
        start(state.clone(), "d-claude")
    );

    let AgentExecutionOutcome::PreflightFailed { diagnostic, .. } = lite else {
        panic!("an unreachable endpoint refuses the start: {lite:?}");
    };
    // Behaviour first: this wording and card detail exist only on the
    // reachability-probe path. The runner's retried path (about 7 s over 3
    // attempts) fails the agent with a different outcome and card.
    assert!(
        diagnostic.contains("endpoint unreachable before start"),
        "{diagnostic}"
    );
    assert!(diagnostic.contains("(refused)"), "{diagnostic}");
    // No wall-clock bound: under load 35 the probe path alone measured 4 to
    // 12 s, past the old 7 s retried path, so time cannot tell them apart.
    let cards = system_cards(&room.db, "d-lite").await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0]["kind"], "agent_error");
    let summary = cards[0]["summary"].as_str().unwrap();
    assert!(
        summary.contains("injoignable") && summary.contains("VPN"),
        "{summary}"
    );
    let detail = cards[0]["detail"].as_str().unwrap();
    assert!(detail.contains("endpoint probe before start"), "{detail}");

    assert!(
        !matches!(claude, AgentExecutionOutcome::PreflightFailed { .. }),
        "the sibling agent did not start: {claude:?}"
    );
    assert_eq!(room.prompts.lock().unwrap().len(), 1);
    assert!(system_cards(&room.db, "d-claude").await.is_empty());
}

#[tokio::test]
#[serial_test::serial]
async fn a_catalogue_refusal_leaves_a_dated_system_card() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let room = room().await;
    room.db
        .with_conn(|conn| {
            let target = crate::db::model_catalog::agent_runtime_target_id(&AgentType::ClaudeCode);
            let listed = |id: &str| crate::db::model_catalog::DiscoveredModel {
                model_id: id.into(),
                display_name: id.into(),
                resolved_model: None,
                description: None,
                capabilities: vec!["chat".into()],
                reasoning_modes: vec![],
                default_reasoning_mode: None,
            };
            crate::db::model_catalog::reconcile_live(
                conn,
                &target,
                &AgentType::ClaudeCode,
                &[listed("claude-fable-5[1m]"), listed("sonnet")],
            )?;
            crate::db::model_catalog::reconcile_live(
                conn,
                &target,
                &AgentType::ClaudeCode,
                &[listed("sonnet")],
            )
        })
        .await
        .unwrap();
    discussion(
        &room.db,
        "d-refused",
        "ClaudeCode",
        "reasoning",
        Some("claude-fable-5[1m]"),
    )
    .await;
    let state = state_on(room.db.clone(), CLOSED_ENDPOINT);

    let (outcome, _) = start(state, "d-refused").await;

    assert!(
        matches!(outcome, AgentExecutionOutcome::PreflightFailed { .. }),
        "{outcome:?}"
    );
    let cards = system_cards(&room.db, "d-refused").await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0]["kind"], "model_error");
    assert_eq!(cards[0]["tier"], "reasoning");
    let summary = cards[0]["summary"].as_str().unwrap();
    assert!(summary.contains("claude-fable-5[1m]"), "{summary}");
    assert!(summary.contains("constaté le 20"), "{summary}");
    assert!(room.prompts.lock().unwrap().is_empty());
}

fn model_limit() -> PromptLimit {
    PromptLimit {
        bytes: 3_000_000,
        model: "gemini-4-argon".into(),
        window_tokens: 1_000_000,
        ceiling_bound: false,
        local_window: None,
    }
}

#[test]
fn a_prompt_the_provider_refused_names_its_size_the_limit_and_the_way_out() {
    let raw = "LiteLlm error 400: Provider response: maximum context length is 131072 tokens";
    for (language, expect) in [
        ("en", "prompt too long"),
        ("fr", "prompt trop long"),
        ("es", "prompt demasiado largo"),
        ("zh", "提示过长"),
    ] {
        let card = payload(&prompt_too_large_card(
            language,
            Some(400),
            196_608,
            &model_limit(),
            raw,
            ModelTier::Reasoning,
            Some("job-big"),
        ));
        let summary = card["summary"].as_str().unwrap();
        assert!(summary.contains(expect), "{language}: {summary}");
        assert!(summary.contains("196608"), "{language}: {summary}");
        assert!(summary.contains("3000000"), "{language}: {summary}");
        assert!(summary.contains("gemini-4-argon"), "{language}: {summary}");
        assert_eq!(card["kind"], "agent_error", "not a model verdict");
        assert_eq!(card["status"], 400);
        assert_eq!(card["detail"], raw);
        assert_eq!(card["retry_dispatch_id"], "job-big");
        assert_eq!(card["tier"], "reasoning");
    }
}

fn ollama_limit(origin: CtxCapOrigin) -> PromptLimit {
    PromptLimit {
        bytes: 36_864,
        model: "qwen3.8:27b-mlx".into(),
        window_tokens: 12_272,
        ceiling_bound: false,
        local_window: Some(origin),
    }
}

#[test]
fn an_ollama_refusal_the_override_can_fix_carries_the_raisable_context() {
    for (origin, expect_origin) in [
        (
            CtxCapOrigin::ModelEstimate {
                model_limit: 1_048_576,
            },
            "model_estimate",
        ),
        (
            CtxCapOrigin::MachineCeiling {
                model_limit: 262_144,
            },
            "machine_ceiling",
        ),
        (CtxCapOrigin::ModelOverride, "model_override"),
    ] {
        let card = payload(&prompt_too_large_card(
            "fr",
            None,
            60_000,
            &ollama_limit(origin),
            "prompt is about 20093 tokens but the context window is 12272",
            ModelTier::Default,
            Some("job-ctx"),
        ));
        let context = &card["context"];
        assert_eq!(context["model"], "qwen3.8:27b-mlx", "{expect_origin}");
        assert_eq!(context["window_tokens"], 12_272, "{expect_origin}");
        assert_eq!(context["origin"], expect_origin, "{expect_origin}");
        let expected_limit: serde_json::Value = match expect_origin {
            "model_estimate" => serde_json::json!(1_048_576),
            "machine_ceiling" => serde_json::json!(262_144),
            _ => serde_json::Value::Null,
        };
        assert_eq!(context["model_limit"], expected_limit, "{expect_origin}");
    }
}

#[test]
fn a_refusal_the_override_cannot_fix_carries_no_context() {
    for origin in [
        CtxCapOrigin::ModelWindow,
        CtxCapOrigin::OperatorOverride,
        CtxCapOrigin::PortableFallback,
    ] {
        let card = payload(&prompt_too_large_card(
            "en",
            None,
            60_000,
            &ollama_limit(origin),
            "refused",
            ModelTier::Default,
            None,
        ));
        assert!(card.get("context").is_none(), "{card}");
    }
    let mut maxed = ollama_limit(CtxCapOrigin::ModelOverride);
    maxed.window_tokens = crate::agents::runner::OLLAMA_NUM_CTX_OVERRIDE_MAX;
    assert!(raisable_context(&maxed).is_none());
    // A hosted model has no local window at all.
    let hosted = payload(&prompt_too_large_card(
        "en",
        Some(400),
        196_608,
        &model_limit(),
        "refused",
        ModelTier::Default,
        None,
    ));
    assert!(hosted.get("context").is_none(), "{hosted}");
    // The server-wide byte ceiling binds, not the model window.
    let mut ceiling = ollama_limit(CtxCapOrigin::ModelEstimate {
        model_limit: 1_048_576,
    });
    ceiling.ceiling_bound = true;
    let capped = payload(&prompt_too_large_card(
        "en",
        None,
        60_000,
        &ceiling,
        "refused",
        ModelTier::Default,
        None,
    ));
    assert!(capped.get("context").is_none(), "{capped}");
}

#[test]
fn a_run_that_ended_without_a_reply_says_so_and_stays_retryable() {
    let card = payload(&unexplained_end_card(
        "en",
        "agent finished without a durable reply",
        ModelTier::Default,
        Some("job-silent"),
    ));
    assert_eq!(card["kind"], "agent_error");
    let summary = card["summary"].as_str().unwrap();
    assert!(
        summary.contains("agent finished without a durable reply"),
        "{summary}"
    );
    assert_eq!(card["retry_dispatch_id"], "job-silent");
}

/// KT-1607 end to end: a LiteLLM proxy that refuses an over-large prompt with a
/// 400 leaves a System card with the size and the limit, never the "model not
/// found" a bare 400 used to read as.
#[tokio::test]
async fn a_litellm_run_refused_as_too_large_leaves_a_card_with_the_size_and_the_limit() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let proxy = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": {"message": "This model's maximum context length is 131072 tokens. However, your messages resulted in 150000 tokens."}
        })))
        .mount(&proxy)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": []})))
        .mount(&proxy)
        .await;
    let room = room().await;
    discussion(
        &room.db,
        "d-big",
        "LiteLlm",
        "reasoning",
        Some("gemini-4-argon"),
    )
    .await;
    room.db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE messages SET content = ?1 WHERE discussion_id = 'd-big'",
                [&"diff ".repeat(40_000)],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let state = state_on(room.db.clone(), &proxy.uri());

    let (outcome, _) = start(state, "d-big").await;

    assert!(
        matches!(outcome, AgentExecutionOutcome::PreflightFailed { .. }),
        "{outcome:?}"
    );
    let cards = system_cards(&room.db, "d-big").await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    let summary = cards[0]["summary"].as_str().unwrap();
    assert!(summary.contains("prompt trop long"), "{summary}");
    assert!(summary.contains("gemini-4-argon"), "{summary}");
    assert!(summary.contains("3000000"), "the limit: {summary}");
    assert!(!summary.contains("introuvable"), "{summary}");
    assert_eq!(cards[0]["status"], 400);
}

/// KT-1517 — the quota card quotes the provider, names the way out, and says when
/// the limit resets only if the provider announced it.
#[test]
fn a_quota_card_quotes_the_provider_and_names_the_way_out() {
    let message = "You've hit your usage limit. Upgrade to Pro or try again at 3:05 PM.";
    let reset: DateTime<Utc> = "2026-11-10T15:05:00Z".parse().unwrap();
    for (language, other_agent, retry) in [
        ("en", "another agent", "retry"),
        ("fr", "Changez l'agent", "relancez"),
        ("es", "Cambia el agente", "reintenta"),
        ("zh", "更换", "重试"),
    ] {
        let card = payload(&quota_exhausted_card(
            language,
            "Codex",
            message,
            Some(reset),
            ModelTier::Default,
            Some("job-1"),
        ));
        let summary = card["summary"].as_str().unwrap();
        assert!(summary.contains("Codex"), "{language}: {summary}");
        assert!(summary.contains(message), "{language}: {summary}");
        assert!(summary.contains(other_agent), "{language}: {summary}");
        assert!(summary.contains(retry), "{language}: {summary}");
        assert!(
            summary.contains("2026-11-10 15:05 UTC"),
            "{language}: {summary}"
        );
        assert_eq!(card["kind"], "agent_error");
        assert_eq!(card["detail"], message);
        assert_eq!(card["retry_dispatch_id"], "job-1");
    }
    let unannounced = payload(&quota_exhausted_card(
        "en",
        "Codex",
        message,
        None,
        ModelTier::Default,
        None,
    ));
    let summary = unannounced["summary"].as_str().unwrap();
    assert!(!summary.contains("UTC"), "{summary}");
    assert!(unannounced["retry_dispatch_id"].is_null());
}

/// A start no model would make offers no model change; a card about the model
/// still does, and an older card without the field keeps it.
#[test]
fn only_a_card_a_model_change_could_fix_offers_one() {
    use crate::models::CatalogReasonCode as C;
    let refused = |code| {
        let mut failure = failure(ModelUnavailableReason::ProviderError, "check_runtime");
        failure.detail_code = Some(code);
        payload(&preflight_refusal_card(
            "s",
            ModelTier::Default,
            &failure,
            None,
        ))
    };
    let agent = || "OpenCode".to_string();
    let unreachable = StartRefusal {
        reason: UnreachableReason::Dns,
        checked_at: Utc::now(),
    };
    for (what, card) in [
        (
            "native",
            refused(C::NativeFullAccessRequired { agent: agent() }),
        ),
        ("off", refused(C::AgentTurnedOff { agent: agent() })),
        ("missing", refused(C::AgentCliMissing { agent: agent() })),
        (
            "vpn",
            payload(&unreachable_card(
                "LiteLlm",
                "en",
                ModelTier::Default,
                &unreachable,
                None,
            )),
        ),
        (
            "level",
            payload(&level_refusal_card(
                LevelRefusal::OverKronnData,
                "fr",
                ModelTier::Default,
                None,
            )),
        ),
        (
            "unread",
            payload(&level_refusal_card(
                LevelRefusal::Unread,
                "en",
                ModelTier::Default,
                Some("job-1"),
            )),
        ),
    ] {
        assert_eq!(card["model_change"], false, "{what}: {card}");
        assert_eq!(
            card["retry_dispatch_id"].is_string(),
            what == "unread",
            "{what}"
        );
    }
    let denied = failure(ModelUnavailableReason::AccessDenied, "choose_another_model");
    let model = payload(&preflight_refusal_card(
        "s",
        ModelTier::Default,
        &denied,
        None,
    ));
    assert_eq!(model["model_change"], true, "{model}");
    let silent = payload(&unexplained_end_card(
        "en",
        "no reply",
        ModelTier::Default,
        Some("job-2"),
    ));
    assert_eq!(silent["model_change"], true, "{silent}");
}

/// The summary names the agent as Settings does, never its wire name.
#[test]
fn a_catalogue_refusal_names_the_agent_by_its_label() {
    let failure = failure(ModelUnavailableReason::CliMissing, "install_cli");
    let summary = preflight_refusal_summary(&AgentType::ClaudeCode, "fr", &failure);
    assert!(summary.contains("pour Claude Code"), "{summary}");
}
