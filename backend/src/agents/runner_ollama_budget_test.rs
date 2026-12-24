//! KT-2289 — what a tool-free Ollama step really sends: the asked answer
//! budget sizes both `num_predict` and `num_ctx`, and reasoning is turned off
//! from the model's declared `thinking` capability, not from its name.

use super::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ANSWER: &str = concat!(
    r#"{"message":{"role":"assistant","content":"<html></html>"},"done":false}"#,
    "\n",
    r#"{"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":12,"eval_count":4}"#,
    "\n"
);

/// A stand-in Ollama whose `/api/show` lists `capabilities`; returns the
/// `/api/chat` body the runner sent.
async fn sent_chat_body(
    model: &str,
    capabilities: &[&str],
    max_tokens: Option<u64>,
) -> serde_json::Value {
    capture_ollama_chat(model, capabilities, max_tokens, None, None).await
}

struct FileTool(crate::agents::tools::ToolRunMode);

#[async_trait::async_trait]
impl crate::agents::tools::ToolExecutor for FileTool {
    fn catalogue(&self) -> Vec<serde_json::Value> {
        vec![serde_json::json!({"type":"function", "function":{
            "name":"read_file", "description":"Read one project file",
            "parameters":{"type":"object","properties":{"path":{"type":"string"}}}
        }})]
    }

    fn run_mode(&self) -> crate::agents::tools::ToolRunMode {
        self.0
    }

    async fn execute(
        &self,
        _: &crate::agents::tools::ToolCall,
    ) -> crate::agents::tools::ToolOutcome {
        panic!("this fixture returns a final answer")
    }
}

async fn capture_ollama_chat(
    model: &str,
    capabilities: &[&str],
    max_tokens: Option<u64>,
    discussion_tier: Option<ModelTier>,
    tools: Option<crate::agents::tools::ToolRunMode>,
) -> serde_json::Value {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/show"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "capabilities": capabilities,
            "details": {"format": "gguf"},
            "model_info": {"general.architecture": "qwen4", "qwen4.context_length": 262_144},
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/chat"))
        .respond_with(ResponseTemplate::new(200).set_body_string(ANSWER))
        .mount(&server)
        .await;
    // The machine's memory must not decide the window under test.
    let overrides = std::collections::HashMap::from([(model.to_string(), 65_536u64)]);
    let mut process = start_ollama_http_with_idle(
        &AgentType::Ollama,
        discussion_tier,
        "Write the whole tower defense as one HTML document.",
        "",
        model,
        None,
        Some(&server.uri()),
        None,
        tools.map(|mode| {
            std::sync::Arc::new(FileTool(mode))
                as std::sync::Arc<dyn crate::agents::tools::ToolExecutor>
        }),
        Some(&overrides),
        None,
        false,
        None,
        None,
        max_tokens,
        None,
        None,
        None,
        None,
        None,
    )
    .await
    .expect("the run starts");
    while process.next_line().await.is_some() {}
    let requests = server.received_requests().await.unwrap();
    let chat = requests
        .iter()
        .find(|request| request.url.path() == "/api/chat")
        .expect("the runner called /api/chat");
    serde_json::from_slice(&chat.body).unwrap()
}

#[tokio::test]
async fn a_max_tokens_above_8192_reaches_ollama_and_the_window_holds_it() {
    let body = sent_chat_body("kt2289-budget:27b", &["completion"], Some(20_000)).await;
    let options = &body["options"];
    assert_eq!(options["num_predict"], 20_000, "{options}");
    assert!(
        options["num_ctx"].as_u64().unwrap() >= 20_000 + 50,
        "the window holds the prompt and the asked answer: {options}"
    );
}

#[tokio::test]
async fn without_max_tokens_a_tool_free_answer_gets_more_than_8192_tokens() {
    let body = sent_chat_body("kt2289-default:27b", &["completion"], None).await;
    let options = &body["options"];
    let num_predict = options["num_predict"].as_u64().unwrap();
    assert!(num_predict > 8_192, "{options}");
    assert!(
        options["num_ctx"].as_u64().unwrap() > num_predict,
        "the answer fits beside the prompt: {options}"
    );
}

#[tokio::test]
async fn reasoning_is_turned_off_from_the_declared_capability_not_the_name() {
    // A qwen4 model reasons at `high` by default; its name says nothing.
    let qwen4 = sent_chat_body("qwen4:35b-a3b-nvfp4", &["completion", "thinking"], None).await;
    assert_eq!(qwen4["think"], false, "{qwen4}");
    // A qwen3 name that declares no reasoning is not sent `think`.
    let coder = sent_chat_body("qwen3-coder:30b", &["completion", "tools"], None).await;
    assert!(coder.get("think").is_none(), "{coder}");
    assert!(
        !coder["messages"].to_string().contains("/no_think"),
        "{coder}"
    );
}

/// KT-2514 — a native Qwen reply to a file request became a planning card
/// with think:false. Only a reasoning discussion with tools opts back in.
#[tokio::test]
async fn reasoning_rooms_with_tools_keep_the_models_default_thinking() {
    use crate::agents::tools::ToolRunMode::{General, Worker};
    use ModelTier::{Default, Economy, Reasoning};
    for (tier, tools, keep_default) in [
        (Some(Reasoning), Some(General), true),
        (Some(Default), Some(General), false),
        (Some(Economy), Some(General), false),
        (Some(Reasoning), None, false),
        (Some(Reasoning), Some(Worker), false),
        (None, Some(General), false),
    ] {
        let body = capture_ollama_chat(
            "qwen4:35b-a3b-nvfp4",
            &["completion", "tools", "thinking"],
            None,
            tier,
            tools,
        )
        .await;
        assert_eq!(body.get("tools").is_some(), tools.is_some());
        if keep_default {
            assert!(body.get("think").is_none());
            assert!(!body["messages"].to_string().contains("/no_think"));
        } else {
            assert_eq!(body["think"], false, "{tier:?} {tools:?}");
        }
    }
}

#[test]
fn the_name_rule_applies_only_when_the_server_lists_no_capabilities() {
    let thinking = vec!["completion".to_string(), "thinking".to_string()];
    let plain = vec!["completion".to_string()];
    assert!(ollama_disables_thinking_for("qwen4:35b", Some(&thinking)));
    assert!(!ollama_disables_thinking_for("qwen3:8b", Some(&plain)));
    assert!(ollama_disables_thinking_for("qwen3:8b", None));
    assert!(!ollama_disables_thinking_for("qwen4:35b", None));
}

// KT-2289: captured tool-free shadow requests. The sizes are the serialized
// messages in bytes and the prompt_eval_count reported by each local model.
#[test]
fn the_window_holds_the_measured_shadow_prompts_beside_the_answer() {
    for (bytes, measured) in [(2_427, 618), (2_435, 635)] {
        for (cap, requested) in [(65_536, None), (65_536, Some(20_000)), (2_048, None)] {
            let mut body = serde_json::json!({
                "messages": [{"role":"system","content":""},{"role":"user","content":""}],
                "options": {}
            });
            let overhead = body["messages"].to_string().len();
            body["messages"][0]["content"] = serde_json::json!("x".repeat(bytes - overhead));
            fit_ollama_num_ctx_for(&mut body, cap, requested);
            let options = &body["options"];
            let window = options["num_ctx"].as_u64().unwrap();
            let reply = options["num_predict"].as_u64().unwrap();
            assert!(window <= cap && window >= measured + reply, "{options}");
            if cap == 65_536 {
                assert_eq!(reply, requested.unwrap_or(32_768));
            }
        }
    }
}

#[test]
fn a_small_window_never_reserves_more_reply_tokens_than_it_has_left() {
    // When the prompt leaves less than the usual 1024-token floor, asking
    // for the floor would crowd the user message out of the window.
    assert_eq!(ollama_reply_predict(2048, 448), Some(448));
}
