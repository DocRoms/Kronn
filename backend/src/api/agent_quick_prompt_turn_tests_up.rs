use super::*;

#[path = "agent_quick_prompt_fixture.rs"]
mod fixture;
use fixture::{assert_discussion_dir_is_scratch, call, state_with_prompts};

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder must land in a scratch home
async fn quick_prompt_saved_http_settings_reach_each_provider_turn_after_template_edit() {
    use axum::response::IntoResponse;
    use http_body_util::BodyExt;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let home = crate::agents::runner::ScratchHome::enter();

    let provider = MockServer::start().await;
    Mock::given(method("POST")).and(path("/v1/chat/completions"))
        .respond_with(|request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let has_result = body["messages"].as_array().unwrap().iter().any(|m| m["role"] == "tool");
            let frame = if has_result {
                json!({"choices":[{"index":0,"delta":{"content":"Saved settings applied."},"finish_reason":"stop"}]})
            } else {
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"read-schema","type":"function","function":{"name":"workflow_step_schema","arguments":"{\"step_type\":\"JsonData\"}"}}]},"finish_reason":"tool_calls"}]})
            };
            ResponseTemplate::new(200).set_body_string(format!("data: {frame}\n\ndata: [DONE]\n\n"))
        }).expect(2).mount(&provider).await;
    let state = state_with_prompts().await;
    let endpoint = provider.uri();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE external_api_connections SET endpoint=?1 WHERE id='saved-provider'",
                [endpoint],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let executor = KronnToolExecutor::new(state.clone(), Some("general".into()));
    let run = call(
        &executor,
        "qp_run",
        json!({"qp_id":"global","vars":{"topic":"fixture"}}),
    )
    .await;
    assert!(run.ok, "{}", run.content);
    let child = run.content["disc_id"].as_str().unwrap().to_string();
    state
        .db
        .with_conn(|conn| {
            let mut qp = crate::db::quick_prompts::get_quick_prompt(conn, "global")?
                .context("saved Quick Prompt")?;
            let settings = qp.agent_settings.as_mut().context("saved agent settings")?;
            settings.reasoning_effort = Some("low".into());
            settings.max_tokens = Some(7);
            // Exercise a real stored-template edit after the run was queued.
            crate::db::quick_prompts::update_quick_prompt(conn, &qp)?;
            Ok(())
        })
        .await
        .unwrap();
    let stream =
        crate::api::discussions::streaming::make_agent_stream(state, child.clone(), None).await;
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        stream.into_response().into_body().collect(),
    )
    .await
    .expect("bounded fixture completion")
    .unwrap()
    .to_bytes();
    let events = String::from_utf8_lossy(&body);
    assert!(events.contains("Saved settings applied."), "{events}");
    assert_discussion_dir_is_scratch(&home, &child);
    let requests = provider.received_requests().await.unwrap();
    let chats: Vec<Value> = requests
        .iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect();
    assert_eq!(chats.len(), 2);
    for body in chats {
        assert_eq!(body["model"], "saved-model");
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["max_tokens"], 3210);
    }
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder must land in a scratch home
#[serial_test::serial(model_catalog_reasoning_modes)]
async fn quick_prompt_native_run_names_a_mistyped_case_override_at_launch() {
    use axum::response::IntoResponse;
    use http_body_util::BodyExt;

    let home = crate::agents::runner::ScratchHome::enter();

    let state = state_with_prompts().await;
    // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
    state.declare_installed(&[AgentType::ClaudeCode]);
    let target = crate::db::model_catalog::agent_runtime_target_id(&AgentType::ClaudeCode);
    state
        .db
        .with_conn({
            let target = target.clone();
            move |conn| {
                crate::db::model_catalog::create_manual(
                    conn,
                    &crate::models::UpsertManualModelRequest {
                        runtime_target_id: target.clone(),
                        agent_type: AgentType::ClaudeCode,
                        model_id: "saved-model".into(),
                        display_name: "Saved model".into(),
                        capabilities: vec!["chat".into()],
                        reasoning_modes: vec!["high".into()],
                        default_reasoning_mode: Some("high".into()),
                        tier_assignment: None,
                        cost_hint: None,
                        privacy_note: None,
                    },
                )?;
                // A fresh, non-blocking refresh log so the launch preflight
                // reuses this fixture instead of spawning a real CLI discovery.
                crate::db::model_catalog::record_refresh_failure(
                    conn,
                    &target,
                    &AgentType::ClaudeCode,
                    crate::models::ModelUnavailableReason::Unsupported,
                    "test fixture",
                )?;
                let mut qp = crate::db::quick_prompts::get_quick_prompt(conn, "global")?
                    .context("saved Quick Prompt")?;
                qp.agent = AgentType::ClaudeCode;
                qp.connection_id = None;
                let settings = qp.agent_settings.as_mut().context("saved agent settings")?;
                settings.reasoning_effort = Some("High".into());
                settings.max_tokens = None;
                crate::db::quick_prompts::update_quick_prompt(conn, &qp)
            }
        })
        .await
        .unwrap();
    crate::core::model_catalog::refresh_runtime_cache(&state.db)
        .await
        .unwrap();

    let executor = KronnToolExecutor::new(state.clone(), Some("general".into()));
    let run = call(
        &executor,
        "qp_run",
        json!({"qp_id":"global","vars":{"topic":"fixture"}}),
    )
    .await;
    assert!(run.ok, "{}", run.content);
    let child = run.content["disc_id"].as_str().unwrap().to_string();

    let stream =
        crate::api::discussions::streaming::make_agent_stream(state, child.clone(), None).await;
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        stream.into_response().into_body().collect(),
    )
    .await
    .expect("bounded fixture completion")
    .unwrap()
    .to_bytes();
    let events = String::from_utf8_lossy(&body);
    assert!(
        events.contains("the catalogue lists 'high', not 'High'"),
        "the refusal must name the actual mismatch, not the generic catalogue-absence reason: {events}"
    );
    assert_discussion_dir_is_scratch(&home, &child);
}
