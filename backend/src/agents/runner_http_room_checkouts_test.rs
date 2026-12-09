//! KT-2297 — a room switched to an HTTP agent (Claude out of tokens, LiteLLM
//! next) must still launch when it opens another project below Accès complet.

use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn repository(parent: &std::path::Path, name: &str) -> std::path::PathBuf {
    let path = parent.join(name);
    std::fs::create_dir(&path).unwrap();
    let output = crate::core::cmd::git_cmd()
        .arg("init")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    path.canonicalize().unwrap()
}

#[tokio::test]
async fn an_http_agent_turn_launches_in_a_room_that_opens_another_project() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"bonjour\"}}]}\n\n",
            "data: [DONE]\n\n"
        )))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let own = repository(dir.path(), "own");
    let other = repository(dir.path(), "other");
    // What `room_reach::http_room_access` opens at Standard: a verified checkout.
    let checkouts = vec![crate::agents::read_only_repos::VerifiedCheckout::verify(
        &AgentType::LiteLlm,
        &own,
        &other.display().to_string(),
    )
    .expect("the other project is a checkout an HTTP agent's tools may open")];

    let tokens = crate::models::TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    };
    let mut tiers = crate::models::ModelTiersConfig::default();
    tiers.lite_llm.default = Some("corp-default".into());
    let endpoints = crate::models::setup::HttpEndpoints {
        tools: Default::default(),
        lite_llm: Some(server.uri()),
        nvidia: None,
    };
    let own_path = own.display().to_string();
    let mut process = start_agent_with_config(AgentStartConfig {
        tier: crate::models::ModelTier::Default,
        model_tiers: Some(&tiers),
        http_endpoints: Some(&endpoints),
        room_checkouts: &checkouts,
        ..AgentStartConfig::new(
            &AgentType::LiteLlm,
            &own_path,
            "hello",
            &tokens,
            RegisteredProjects::Known(Vec::new()),
        )
    })
    .await
    .expect("an HTTP agent's turn launches in a room that opens another project");

    let mut output = String::new();
    while let Some(chunk) = process.next_line().await {
        output.push_str(&chunk);
    }
    assert_eq!(output, "bonjour");
}
