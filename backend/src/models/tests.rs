use crate::models::*;

// ─── TokensConfig ────────────────────────────────────────────────────────

#[test]
fn active_key_for_finds_active() {
    let config = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![
            ApiKey {
                id: "1".into(),
                name: "k1".into(),
                provider: "anthropic".into(),
                value: "sk-ant-123".into(),
                active: true,
            },
            ApiKey {
                id: "2".into(),
                name: "k2".into(),
                provider: "openai".into(),
                value: "sk-oai-456".into(),
                active: false,
            },
        ],
        disabled_overrides: vec![],
    };
    assert_eq!(config.active_key_for("anthropic"), Some("sk-ant-123"));
    assert_eq!(config.active_key_for("openai"), None); // not active
    assert_eq!(config.active_key_for("google"), None); // no key
    assert!(config.has_active_key_for("anthropic"));
    assert!(!config.has_active_key_for("openai"));
}

#[test]
fn active_key_for_empty_keys() {
    let config = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    };
    assert_eq!(config.active_key_for("anthropic"), None);
}

#[test]
fn active_key_for_multiple_same_provider() {
    let config = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![
            ApiKey {
                id: "1".into(),
                name: "old".into(),
                provider: "anthropic".into(),
                value: "old-key".into(),
                active: false,
            },
            ApiKey {
                id: "2".into(),
                name: "new".into(),
                provider: "anthropic".into(),
                value: "new-key".into(),
                active: true,
            },
        ],
        disabled_overrides: vec![],
    };
    assert_eq!(config.active_key_for("anthropic"), Some("new-key"));
}

// ─── AgentType serialization ─────────────────────────────────────────────

#[test]
fn agent_type_roundtrip() {
    let types = vec![
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::OpenCode,
        AgentType::Vibe,
        AgentType::GeminiCli,
        AgentType::Kiro,
        AgentType::Custom,
    ];
    for t in &types {
        let json = serde_json::to_string(t).unwrap();
        let parsed: AgentType = serde_json::from_str(&json).unwrap();
        assert_eq!(&parsed, t);
    }
}

#[test]
fn agent_type_json_format() {
    assert_eq!(
        serde_json::to_string(&AgentType::ClaudeCode).unwrap(),
        "\"ClaudeCode\""
    );
    assert_eq!(
        serde_json::to_string(&AgentType::GeminiCli).unwrap(),
        "\"GeminiCli\""
    );
}

// ─── WorkflowTrigger serialization ───────────────────────────────────────

#[test]
fn workflow_trigger_manual_roundtrip() {
    let trigger = WorkflowTrigger::Manual;
    let json = serde_json::to_string(&trigger).unwrap();
    let parsed: WorkflowTrigger = serde_json::from_str(&json).unwrap();
    assert!(matches!(parsed, WorkflowTrigger::Manual));
}

#[test]
fn workflow_trigger_cron_roundtrip() {
    let trigger = WorkflowTrigger::Cron {
        schedule: "0 * * * *".into(),
        timezone: None,
    };
    let json = serde_json::to_string(&trigger).unwrap();
    let parsed: WorkflowTrigger = serde_json::from_str(&json).unwrap();
    match parsed {
        WorkflowTrigger::Cron { schedule, .. } => assert_eq!(schedule, "0 * * * *"),
        _ => panic!("Expected Cron trigger"),
    }
}

// ─── StepMode serialization ──────────────────────────────────────────────

#[test]
fn step_mode_normal_roundtrip() {
    let mode = StepMode::Normal;
    let json = serde_json::to_string(&mode).unwrap();
    let parsed: StepMode = serde_json::from_str(&json).unwrap();
    assert!(matches!(parsed, StepMode::Normal));
}

// ─── StepType serialization ──────────────────────────────────────────────

#[test]
fn step_type_default_is_agent() {
    assert_eq!(StepType::default(), StepType::Agent);
}

#[test]
fn step_type_agent_roundtrip() {
    let st = StepType::Agent;
    let json = serde_json::to_string(&st).unwrap();
    assert!(json.contains("Agent"));
    let parsed: StepType = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, StepType::Agent);
}

#[test]
fn step_type_api_call_roundtrip() {
    let st = StepType::ApiCall;
    let json = serde_json::to_string(&st).unwrap();
    assert!(json.contains("ApiCall"));
    let parsed: StepType = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, StepType::ApiCall);
}

#[test]
fn workflow_step_without_step_type_defaults_to_agent() {
    // Simulates existing JSON from DB that doesn't have step_type
    let json = r#"{"name":"test","agent":"ClaudeCode","prompt_template":"do stuff","mode":{"type":"Normal"}}"#;
    let step: WorkflowStep = serde_json::from_str(json).unwrap();
    assert_eq!(step.step_type, StepType::Agent);
    assert!(step.description.is_none());
}

// ─── ConditionAction serialization ───────────────────────────────────────

#[test]
fn condition_action_goto_roundtrip() {
    let action = ConditionAction::Goto {
        step_name: "step2".into(),
        max_iterations: None,
    };
    let json = serde_json::to_string(&action).unwrap();
    assert!(json.contains("Goto"));
    let parsed: ConditionAction = serde_json::from_str(&json).unwrap();
    match parsed {
        ConditionAction::Goto {
            step_name,
            max_iterations,
        } => {
            assert_eq!(step_name, "step2");
            assert_eq!(max_iterations, None);
        }
        _ => panic!("Expected Goto"),
    }
}

#[test]
fn condition_action_goto_with_max_iterations_roundtrip() {
    let action = ConditionAction::Goto {
        step_name: "implement".into(),
        max_iterations: Some(5),
    };
    let json = serde_json::to_string(&action).unwrap();
    assert!(json.contains("max_iterations"));
    assert!(json.contains("5"));
    let parsed: ConditionAction = serde_json::from_str(&json).unwrap();
    match parsed {
        ConditionAction::Goto {
            step_name,
            max_iterations,
        } => {
            assert_eq!(step_name, "implement");
            assert_eq!(max_iterations, Some(5));
        }
        _ => panic!("Expected Goto"),
    }
}

#[test]
fn condition_action_goto_back_compat_no_max() {
    // Existing workflows pre-Phase-6 serialised Goto without
    // `max_iterations`. They must still parse cleanly with the new
    // field absent → None.
    let json = r#"{"type":"Goto","step_name":"implement"}"#;
    let parsed: ConditionAction = serde_json::from_str(json).unwrap();
    match parsed {
        ConditionAction::Goto {
            step_name,
            max_iterations,
        } => {
            assert_eq!(step_name, "implement");
            assert_eq!(max_iterations, None);
        }
        _ => panic!("Expected Goto"),
    }
}

// ─── ApiResponse ─────────────────────────────────────────────────────────

#[test]
fn api_response_ok() {
    let resp = ApiResponse::ok("hello");
    assert!(resp.success);
    assert_eq!(resp.data, Some("hello"));
    assert!(resp.error.is_none());
}

#[test]
fn api_response_err() {
    let resp = ApiResponse::<String>::err("something went wrong");
    assert!(!resp.success);
    assert!(resp.data.is_none());
    assert_eq!(resp.error, Some("something went wrong".into()));
}

// ─── RunStatus ───────────────────────────────────────────────────────────

#[test]
fn run_status_roundtrip() {
    let statuses = vec![
        RunStatus::Pending,
        RunStatus::Running,
        RunStatus::Success,
        RunStatus::Failed,
        RunStatus::Cancelled,
        RunStatus::WaitingApproval,
    ];
    for s in &statuses {
        let json = serde_json::to_string(s).unwrap();
        let parsed: RunStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(&parsed, s);
    }
}

// ─── AiAuditStatus ──────────────────────────────────────────────────────

#[test]
fn ai_audit_status_default() {
    assert_eq!(AiAuditStatus::default(), AiAuditStatus::NoTemplate);
}

// ─── Config TOML serialization ──────────────────────────────────────────

#[test]
fn tokens_config_legacy_fields_not_serialized() {
    let config = TokensConfig {
        anthropic: Some("sk-old".into()),
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    };
    let toml_str = toml::to_string(&config).unwrap();
    // Legacy fields have skip_serializing, should NOT appear in output
    assert!(
        !toml_str.contains("anthropic"),
        "Legacy field 'anthropic' should not be serialized: {}",
        toml_str
    );
}

#[test]
fn tokens_config_legacy_fields_deserialized() {
    let toml_str = r#"
anthropic = "sk-old-key"
"#;
    let config: TokensConfig = toml::from_str(toml_str).unwrap();
    assert_eq!(config.anthropic, Some("sk-old-key".into()));
    assert!(config.keys.is_empty());
}

#[test]
fn tokens_config_keys_toml_roundtrip() {
    let config = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![ApiKey {
            id: "1".into(),
            name: "My Key".into(),
            provider: "openai".into(),
            value: "sk-test-123".into(),
            active: true,
        }],
        disabled_overrides: vec!["google".into()],
    };
    let toml_str = toml::to_string_pretty(&config).unwrap();
    eprintln!("TOML output:\n{}", toml_str);
    let parsed: TokensConfig = toml::from_str(&toml_str).unwrap();
    assert_eq!(parsed.keys.len(), 1);
    assert_eq!(parsed.keys[0].value, "sk-test-123");
    assert_eq!(parsed.keys[0].provider, "openai");
    assert!(parsed.keys[0].active);
    assert_eq!(parsed.disabled_overrides, vec!["google".to_string()]);
}

// ─── McpTransport serialization ──────────────────────────────────────────

#[test]
fn mcp_transport_stdio_roundtrip() {
    let t = McpTransport::Stdio {
        command: "npx".into(),
        args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
    };
    let json = serde_json::to_string(&t).unwrap();
    let parsed: McpTransport = serde_json::from_str(&json).unwrap();
    match parsed {
        McpTransport::Stdio { command, args } => {
            assert_eq!(command, "npx");
            assert_eq!(args.len(), 2);
        }
        _ => panic!("Expected Stdio"),
    }
}

#[test]
fn mcp_transport_sse_roundtrip() {
    let t = McpTransport::Sse {
        url: "https://mcp.linear.app/sse".into(),
    };
    let json = serde_json::to_string(&t).unwrap();
    let parsed: McpTransport = serde_json::from_str(&json).unwrap();
    match parsed {
        McpTransport::Sse { url } => assert_eq!(url, "https://mcp.linear.app/sse"),
        _ => panic!("Expected Sse"),
    }
}

// ─── AgentsConfig::set_full_access ─────────────────────────────────────

#[test]
fn set_full_access_covers_every_cli_agent_and_refuses_the_rest() {
    let off = || AgentConfig {
        full_access: false,
        ..Default::default()
    };
    let mut config = AgentsConfig {
        claude_code: off(),
        codex: off(),
        open_code: off(),
        gemini_cli: off(),
        kiro: off(),
        vibe: off(),
        copilot_cli: off(),
        ollama: off(),
        lite_llm: off(),
        nvidia: off(),
        model_tiers: Default::default(),
        connection_fallbacks: Vec::new(),
    };
    for agent in [
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::OpenCode,
        AgentType::GeminiCli,
        AgentType::CopilotCli,
        AgentType::Kiro,
        AgentType::Vibe,
    ] {
        assert!(!config.full_access_for(&agent), "{agent:?} defaults to off");
        config
            .set_full_access(&agent, true)
            .expect("supported agent");
        assert!(config.full_access_for(&agent), "{agent:?} stored");
        config.set_full_access(&agent, false).unwrap();
        assert!(!config.full_access_for(&agent));
    }
    for agent in [AgentType::Ollama, AgentType::Custom] {
        assert!(config.set_full_access(&agent, true).is_err(), "{agent:?}");
        assert!(!config.full_access_for(&agent), "{agent:?} stays off");
    }
}

#[test]
fn effective_full_access_forces_codex_in_a_container_only() {
    let off = || AgentConfig {
        full_access: false,
        ..Default::default()
    };
    let mut config = AgentsConfig {
        claude_code: off(),
        codex: off(),
        open_code: off(),
        gemini_cli: off(),
        kiro: off(),
        vibe: off(),
        copilot_cli: off(),
        ollama: off(),
        lite_llm: off(),
        nvidia: off(),
        model_tiers: Default::default(),
        connection_fallbacks: Vec::new(),
    };
    let agents = [
        AgentType::ClaudeCode,
        AgentType::GeminiCli,
        AgentType::CopilotCli,
        AgentType::OpenCode,
        AgentType::Kiro,
        AgentType::Vibe,
    ];
    for agent in &agents {
        assert_eq!(config.effective_full_access(agent, false), (false, None));
        assert_eq!(
            config.effective_full_access(agent, true),
            (false, None),
            "{agent:?}"
        );
    }
    assert_eq!(
        config.effective_full_access(&AgentType::Codex, false),
        (false, None)
    );
    assert_eq!(
        config.effective_full_access(&AgentType::Codex, true),
        (true, Some("forced_in_container"))
    );
    config.codex.full_access = true;
    assert_eq!(
        config.effective_full_access(&AgentType::Codex, true),
        (true, None)
    );
    config.claude_code.full_access = true;
    assert_eq!(
        config.effective_full_access(&AgentType::ClaudeCode, true),
        (true, None)
    );
}

// ─── AgentsConfig::full_access_for ─────────────────────────────────────

#[test]
fn full_access_for_returns_per_agent_setting() {
    let config = AgentsConfig {
        claude_code: AgentConfig {
            full_access: true,
            ..Default::default()
        },
        codex: AgentConfig {
            full_access: false,
            ..Default::default()
        },
        open_code: AgentConfig {
            full_access: true,
            ..Default::default()
        },
        gemini_cli: AgentConfig {
            full_access: true,
            ..Default::default()
        },
        kiro: AgentConfig {
            full_access: false,
            ..Default::default()
        },
        vibe: AgentConfig {
            full_access: true,
            ..Default::default()
        },
        copilot_cli: AgentConfig {
            full_access: false,
            ..Default::default()
        },
        ollama: AgentConfig {
            full_access: true,
            ..Default::default()
        },
        lite_llm: AgentConfig {
            full_access: false,
            ..Default::default()
        },
        // KT-337 — set here so the assertion below is differential: before the
        // `full_access_for` arm existed, the `_ => false` catch-all answered
        // false for a granted NVIDIA config and nothing failed.
        nvidia: AgentConfig {
            full_access: true,
            ..Default::default()
        },
        model_tiers: Default::default(),
        connection_fallbacks: Vec::new(),
    };
    assert!(config.full_access_for(&AgentType::ClaudeCode));
    assert!(!config.full_access_for(&AgentType::Codex));
    assert!(config.full_access_for(&AgentType::OpenCode));
    assert!(config.full_access_for(&AgentType::GeminiCli));
    assert!(config.full_access_for(&AgentType::Vibe));
    assert!(config.full_access_for(&AgentType::Ollama));
    assert!(!config.full_access_for(&AgentType::LiteLlm));
    assert!(config.full_access_for(&AgentType::Nvidia));
    assert!(!config.full_access_for(&AgentType::CopilotCli));
    assert!(!config.full_access_for(&AgentType::Custom));
}

// ─── WsMessage ──────────────────────────────────────────────────────────

#[test]
fn ws_message_presence_round_trip() {
    let msg = WsMessage::Presence {
        from_pseudo: "PeerAlpha".into(),
        from_invite_code: "kronn:PeerAlpha@100.64.1.5:3456".into(),
        from_secret: Default::default(),
        online: true,
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains(r#""type":"presence""#));
    assert!(json.contains("PeerAlpha"));
    let parsed: WsMessage = serde_json::from_str(&json).unwrap();
    match parsed {
        WsMessage::Presence {
            from_pseudo,
            online,
            ..
        } => {
            assert_eq!(from_pseudo, "PeerAlpha");
            assert!(online);
        }
        _ => panic!("Expected Presence variant"),
    }
}

#[test]
fn ws_message_ping_pong_round_trip() {
    let ping = WsMessage::Ping {
        timestamp: 1711000000,
    };
    let json = serde_json::to_string(&ping).unwrap();
    assert!(json.contains(r#""type":"ping""#));
    let parsed: WsMessage = serde_json::from_str(&json).unwrap();
    match parsed {
        WsMessage::Ping { timestamp } => assert_eq!(timestamp, 1711000000),
        _ => panic!("Expected Ping variant"),
    }

    let pong = WsMessage::Pong {
        timestamp: 1711000001,
    };
    let json = serde_json::to_string(&pong).unwrap();
    assert!(json.contains(r#""type":"pong""#));
    let parsed: WsMessage = serde_json::from_str(&json).unwrap();
    match parsed {
        WsMessage::Pong { timestamp } => assert_eq!(timestamp, 1711000001),
        _ => panic!("Expected Pong variant"),
    }
}

#[test]
fn ws_message_presence_offline() {
    let msg = WsMessage::Presence {
        from_pseudo: "PeerBeta".into(),
        from_invite_code: "kronn:PeerBeta@10.0.0.2:3456".into(),
        from_secret: Default::default(),
        online: false,
    };
    let json = serde_json::to_string(&msg).unwrap();
    let parsed: WsMessage = serde_json::from_str(&json).unwrap();
    match parsed {
        WsMessage::Presence {
            from_pseudo,
            online,
            ..
        } => {
            assert_eq!(from_pseudo, "PeerBeta");
            assert!(!online);
        }
        _ => panic!("Expected Presence variant"),
    }
}

#[test]
fn ws_message_workflow_run_updated_round_trip() {
    // 0.8.2 — TD #247 — guard the wire shape so the frontend WS handler
    // in WorkflowsPage stays in sync with the backend broadcast.
    let msg = WsMessage::WorkflowRunUpdated {
        run_id: "run_test_001".into(),
        workflow_id: "wf_test_001".into(),
        status: "WaitingApproval".into(),
        step_index: 2,
        total_steps: 5,
        current_step: Some("gate_review".into()),
    };
    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains(r#""type":"workflow_run_updated""#));
    assert!(json.contains(r#""status":"WaitingApproval""#));
    assert!(json.contains(r#""step_index":2"#));
    let parsed: WsMessage = serde_json::from_str(&json).unwrap();
    match parsed {
        WsMessage::WorkflowRunUpdated {
            run_id,
            workflow_id,
            status,
            step_index,
            total_steps,
            current_step,
        } => {
            assert_eq!(run_id, "run_test_001");
            assert_eq!(workflow_id, "wf_test_001");
            assert_eq!(status, "WaitingApproval");
            assert_eq!(step_index, 2);
            assert_eq!(total_steps, 5);
            assert_eq!(current_step.as_deref(), Some("gate_review"));
        }
        _ => panic!("Expected WorkflowRunUpdated variant"),
    }
}

#[test]
fn ws_message_workflow_run_updated_between_steps() {
    // current_step=None mirrors the "between steps" StepDone broadcast.
    let msg = WsMessage::WorkflowRunUpdated {
        run_id: "run_test_002".into(),
        workflow_id: "wf_test_002".into(),
        status: "Running".into(),
        step_index: 0,
        total_steps: 3,
        current_step: None,
    };
    let json = serde_json::to_string(&msg).unwrap();
    let parsed: WsMessage = serde_json::from_str(&json).unwrap();
    match parsed {
        WsMessage::WorkflowRunUpdated { current_step, .. } => assert!(current_step.is_none()),
        _ => panic!("Expected WorkflowRunUpdated variant"),
    }
}

// ─── ApiCall step models (désagentification) ─────────────────────────────
//
// Guards the serde contract — a drift here cascades into every workflow
// stored in the DB and into the TypeScript bindings consumed by the React
// wizard. Every new field on `ExtractSpec` / `PaginationSpec` should add
// a matching case here.

#[test]
fn extract_spec_roundtrip_full() {
    let spec = ExtractSpec {
        path: "$.issues[*].key".into(),
        fallback: Some(serde_json::json!([])),
        fail_on_empty: true,
    };
    let json = serde_json::to_string(&spec).unwrap();
    let parsed: ExtractSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, spec);
}

#[test]
fn extract_spec_roundtrip_minimal_omits_fallback() {
    // `fallback: None` should serialize as absent (skip_serializing_if),
    // not as explicit `null`. Keeps the wire format clean for users.
    let spec = ExtractSpec {
        path: "$.total".into(),
        fallback: None,
        fail_on_empty: false,
    };
    let json = serde_json::to_string(&spec).unwrap();
    assert!(
        !json.contains("fallback"),
        "expected fallback absent from output, got {json}"
    );
    let parsed: ExtractSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, spec);
}

#[test]
fn extract_spec_deserializes_when_fail_on_empty_absent() {
    // 2026-06-11 — the default flipped to `true`: a spec that OMITS the
    // field now opts INTO the `NO_RESULTS` signal on empty extraction
    // (safer — a silent empty result was a footgun). Rows that serialized
    // `false` explicitly are unaffected (verified below). Status stays
    // Success either way; this only changes the emitted signal.
    let parsed: ExtractSpec = serde_json::from_str(r#"{"path":"$.items"}"#).unwrap();
    assert_eq!(parsed.path, "$.items");
    assert!(parsed.fail_on_empty, "absent field now defaults to true");
    assert!(parsed.fallback.is_none());
    // Explicit `false` is still honoured (no behaviour change for old rows).
    let explicit: ExtractSpec =
        serde_json::from_str(r#"{"path":"$.items","fail_on_empty":false}"#).unwrap();
    assert!(!explicit.fail_on_empty, "explicit false must be preserved");
}

#[test]
fn pagination_spec_none_and_auto_roundtrip() {
    for (spec, expected_substring) in [
        (PaginationSpec::None, r#""type":"None""#),
        (
            PaginationSpec::Auto {
                max_pages: Some(25),
            },
            r#""type":"Auto""#,
        ),
        (PaginationSpec::Auto { max_pages: None }, r#""type":"Auto""#),
    ] {
        let json = serde_json::to_string(&spec).unwrap();
        assert!(
            json.contains(expected_substring),
            "serialized {spec:?} as {json}"
        );
        let parsed: PaginationSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, spec);
    }
}

#[test]
fn pagination_spec_offset_cursor_page_roundtrip() {
    let variants = vec![
        PaginationSpec::Offset {
            start_param: "startAt".into(),
            limit_param: "maxResults".into(),
            limit: 50,
            total_path: "$.total".into(),
            max_pages: Some(20),
        },
        PaginationSpec::Cursor {
            cursor_param: "after".into(),
            next_path: "$.pageInfo.endCursor".into(),
            max_pages: None,
        },
        PaginationSpec::Page {
            page_param: "page".into(),
            page_size_param: "per_page".into(),
            page_size: 100,
            has_more_path: "$.has_more".into(),
            max_pages: Some(10),
        },
    ];
    for spec in variants {
        let json = serde_json::to_string(&spec).unwrap();
        let parsed: PaginationSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, spec, "roundtrip mismatch for json={json}");
    }
}

#[test]
fn workflow_step_deserializes_without_api_fields_backcompat() {
    // Regression guard: a workflow JSON row written before the ApiCall
    // fields existed must deserialize cleanly, with every `api_*` field
    // defaulting to `None`. Losing this means every stored workflow in
    // every user's DB becomes unreadable at upgrade. `#[serde(default)]`
    // on each Option enforces it.
    let legacy = r#"{
      "name": "Old agent step",
      "step_type": {"type": "Agent"},
      "agent": "ClaudeCode",
      "prompt_template": "hello",
      "mode": {"type": "Normal"}
    }"#;
    let step: WorkflowStep = serde_json::from_str(legacy).unwrap();
    assert_eq!(step.name, "Old agent step");
    assert!(step.api_plugin_slug.is_none());
    assert!(step.api_config_id.is_none());
    assert!(step.api_extract.is_none());
    assert!(step.api_pagination.is_none());
    assert!(step.api_timeout_ms.is_none());
    assert!(step.api_max_retries.is_none());
    assert!(step.api_output_var.is_none());
}

#[test]
fn workflow_step_api_call_roundtrip() {
    let mut query = std::collections::HashMap::new();
    query.insert("jql".into(), "project = KRONN".into());

    let step = WorkflowStep {
        exec_approved_by_trust: None,
        id: None,
        name: "fetch_issues".into(),
        step_type: StepType::ApiCall,
        description: Some("Pull open bugs".into()),
        agent: AgentType::ClaudeCode,
        prompt_template: String::new(),
        mode: StepMode::Normal,
        output_format: StepOutputFormat::Structured,
        mcp_config_ids: vec![],
        agent_settings: None,
        on_result: vec![],
        on_timeout: None,
        stall_timeout_secs: None,
        max_duration_secs: None,
        retry: None,
        delay_after_secs: None,
        skill_ids: vec![],
        external_effect: false,
        shadows: Vec::new(),
        shadow_merge: None,
        profile_ids: vec![],
        directive_ids: vec![],
        batch_quick_prompt_id: None,
        batch_items_from: None,
        batch_wait_for_completion: None,
        batch_max_items: None,
        batch_workspace_mode: None,
        batch_chain_prompt_ids: vec![],
        batch_concurrent_limit: None,
        quick_api_id: None,
        notify_config: None,
        api_plugin_slug: Some("jira".into()),
        api_config_id: Some("cfg-123".into()),
        api_endpoint_path: Some("/rest/api/3/search".into()),
        api_method: Some("GET".into()),
        api_path_params: None,
        api_query: Some(query),
        api_headers: None,
        api_body: None,
        api_extract: Some(ExtractSpec {
            path: "$.issues[*].key".into(),
            fallback: Some(serde_json::json!([])),
            fail_on_empty: false,
        }),
        api_pagination: Some(PaginationSpec::Auto { max_pages: Some(5) }),
        api_timeout_ms: Some(15_000),
        api_max_retries: Some(3),
        api_output_var: Some("issues".into()),
        api_response: None,
        gate_message: None,
        gate_request_changes_target: None,
        gate_request_changes_targets: Vec::new(),
        gate_notify_url: None,
        gate_checkpoint_before: None,
        gate_auto_approve_after_secs: None,
        exec_command: None,
        exec_args: vec![],
        exec_timeout_secs: None,
        exec_setup_command: None,
        exec_setup_args: vec![],
        exec_stdin: None,
        quick_prompt_id: None,
        quick_prompt_version: None,
        quick_prompt_variables: std::collections::HashMap::new(),
        json_data_payload: None,
        collect_api_data: None,
        transform_data: None,
        page_publish: None,
        task_board: None,
        decide: None,
        sub_workflow_id: None,
        sub_workflow_foreach_file: None,
        multi_agent_review: None,
        room_id: None,
        read_only_repos: vec![],
        delegate_subtasks: None,
        exec_script_files: vec![],
        exec_unmodelled_args_approved: None,
        exec_agent_written: None,
        exec_agent_lines: vec![],
        sub_workflow_variables: std::collections::HashMap::new(),
    };
    let json = serde_json::to_string(&step).unwrap();
    let parsed: WorkflowStep = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.api_plugin_slug.as_deref(), Some("jira"));
    assert_eq!(
        parsed.api_endpoint_path.as_deref(),
        Some("/rest/api/3/search")
    );
    assert_eq!(parsed.api_output_var.as_deref(), Some("issues"));
    let extract = parsed.api_extract.unwrap();
    assert_eq!(extract.path, "$.issues[*].key");
    match parsed.api_pagination.unwrap() {
        PaginationSpec::Auto { max_pages } => assert_eq!(max_pages, Some(5)),
        other => panic!("expected Auto, got {other:?}"),
    }
}

// ─── 0.8.3 — TypedSchema.on_invalid (Feasibility-Gated triage) ──────────

#[test]
fn typed_schema_defaults_on_invalid_to_continue() {
    // Pre-0.8.3 workflows in DB don't carry `on_invalid`. They MUST
    // parse with `Continue` (the 0.7.0 behavior) — any other default
    // would silently fail every existing TypedSchema workflow on
    // upgrade.
    let json = serde_json::json!({
        "type": "TypedSchema",
        "schema": { "type": "object" }
    });
    let parsed: StepOutputFormat = serde_json::from_value(json).unwrap();
    match parsed {
        StepOutputFormat::TypedSchema { on_invalid, .. } => {
            assert_eq!(on_invalid, OnInvalid::Continue);
        }
        other => panic!("expected TypedSchema, got {other:?}"),
    }
}

#[test]
fn typed_schema_round_trips_on_invalid_fail() {
    let original = StepOutputFormat::TypedSchema {
        schema: serde_json::json!({ "type": "object" }),
        on_invalid: OnInvalid::Fail,
    };
    let json = serde_json::to_string(&original).unwrap();
    assert!(
        json.contains("\"on_invalid\":\"Fail\""),
        "expected on_invalid=Fail in serialized output, got: {json}"
    );
    let parsed: StepOutputFormat = serde_json::from_str(&json).unwrap();
    match parsed {
        StepOutputFormat::TypedSchema { on_invalid, .. } => {
            assert_eq!(on_invalid, OnInvalid::Fail);
        }
        other => panic!("expected TypedSchema, got {other:?}"),
    }
}

#[test]
fn typed_schema_round_trips_explicit_continue() {
    // Explicit `Continue` should round-trip too — frontend may emit it
    // for clarity even though it's the default.
    let original = StepOutputFormat::TypedSchema {
        schema: serde_json::json!({ "type": "string" }),
        on_invalid: OnInvalid::Continue,
    };
    let json = serde_json::to_string(&original).unwrap();
    let parsed: StepOutputFormat = serde_json::from_str(&json).unwrap();
    match parsed {
        StepOutputFormat::TypedSchema { on_invalid, .. } => {
            assert_eq!(on_invalid, OnInvalid::Continue);
        }
        other => panic!("expected TypedSchema, got {other:?}"),
    }
}

// ─── D11 (0.8.11) — typed API error codes ─────────────────────────────
#[test]
fn api_error_code_strings_are_stable_snake_case() {
    use super::ApiErrorCode::*;
    assert_eq!(NotFound.as_str(), "not_found");
    assert_eq!(Validation.as_str(), "validation");
    assert_eq!(Conflict.as_str(), "conflict");
    assert_eq!(Internal.as_str(), "internal");
}

/// KT-2328 — the server names a step kind as the wizard does: each term is the
/// kind's label in the corresponding wizard locale.
#[test]
fn every_step_kind_reads_as_the_wizard_names_it() {
    let fr = include_str!("../../../frontend/src/lib/i18n/locales/fr.ts");
    let en = include_str!("../../../frontend/src/lib/i18n/locales/en.ts");
    for kind in StepType::ALL {
        let key = match kind {
            StepType::Agent => "wiz.stepTypeAgent",
            StepType::ApiCall => "wiz.stepTypeApiCall",
            StepType::BatchQuickPrompt => "wiz.stepTypeBatchQP",
            StepType::Notify => "wiz.stepTypeNotify",
            StepType::Gate => "wiz.stepTypeGate",
            StepType::Exec => "wiz.stepTypeExec",
            StepType::BatchApiCall => "wiz.stepTypeBatchApi",
            StepType::JsonData => "wiz.stepTypeJsonData",
            StepType::CollectApiData => "wiz.stepTypeCollectApiData",
            StepType::TransformData => "wiz.stepTypeTransformData",
            StepType::PublishPageData => "wiz.stepTypePublishPage",
            StepType::SubWorkflow => "wiz.stepTypeSubWorkflow",
            StepType::TriggerWorkflow => "wiz.stepTypeTriggerWorkflow",
            StepType::DelegateSubtasks => "wiz.stepTypeDelegateSubtasks",
            StepType::TaskBoard => "wiz.stepTypeTaskBoard",
            StepType::Decide => "wiz.stepTypeDecide",
        };
        let entry = format!("'{key}': '{}',", kind.interface_term());
        assert!(fr.contains(&entry), "fr.ts has no {entry}");
        let entry = format!("'{key}': '{}',", kind.interface_term_en());
        assert!(en.contains(&entry), "en.ts has no {entry}");
    }
}

/// KT-2270 — every batch refusal code has its sentence in the interface's table
/// (`CODED_REFUSALS`): the code union is not exported to TypeScript. So do the
/// install, enrolment and local-or-token refusals of KT-2332/2334, and the commit
/// identity and AI doc folder refusals of KT-2335, and the project create
/// refusals of KT-2340 and the contact add refusals of KT-2370, a run value
/// not revealed and a block lifted already, and the export `keep` refusals of
/// KT-2329.
#[test]
fn every_batch_refusal_code_has_a_sentence_in_the_interface() {
    // The table alone: a code named only in a comment has no sentence.
    let table = include_str!("../../../frontend/src/lib/userError.ts")
        .split_once("const CODED_REFUSALS")
        .and_then(|(_, rest)| rest.split_once("\n};"))
        .map(|(table, _)| table)
        .expect("the CODED_REFUSALS table");
    let codes: Vec<&str> = include_str!("mod.rs")
        .split("=> \"")
        .skip(1)
        .filter_map(|arm| arm.split('"').next())
        .filter(|code| {
            code.starts_with("batch_")
                || code.starts_with("quick_")
                || code.starts_with("instruction_")
                || code.starts_with("workflow_save_")
                || code.starts_with("contact_")
                || code.starts_with("commit_")
                || code.starts_with("docs_dir_")
                || code.starts_with("project_")
                || code.starts_with("bootstrap_agent_")
                || code.starts_with("export_keep_")
                || [
                    "agent_prerequisite_missing",
                    "agent_install_failed",
                    "admin_secret_missing",
                    "admin_secret_wrong",
                    "local_or_token_required",
                    "sub_workflow_foreach_needs_worktree",
                    "sub_workflow_foreach_needs_project",
                    "sub_workflow_child_disabled",
                    "snapshot_key_unavailable",
                    "variable_unavailable",
                    "variable_reveal_failed",
                    "changed_meanwhile",
                ]
                .contains(code)
        })
        .collect();
    assert!(codes.len() >= 39, "{codes:?}");
    for code in codes {
        assert!(
            table.contains(&format!("\n  {code}: ")),
            "{code} has no entry in CODED_REFUSALS"
        );
    }
}

#[test]
fn api_response_err_coded_serializes_error_code_and_plain_err_omits_it() {
    use super::{ApiErrorCode, ApiResponse};
    let coded = ApiResponse::<()>::err_coded(ApiErrorCode::NotFound, "Workflow not found");
    let j = serde_json::to_value(&coded).unwrap();
    assert_eq!(j["success"], false);
    assert_eq!(j["error"], "Workflow not found");
    assert_eq!(j["error_code"], "not_found");

    // Legacy plain err() must NOT emit error_code (back-compatible wire).
    let plain = ApiResponse::<()>::err("boom");
    let jp = serde_json::to_value(&plain).unwrap();
    assert!(
        jp.get("error_code").is_none(),
        "plain err omits error_code, got: {jp}"
    );

    // ok() likewise has no error_code.
    let ok = ApiResponse::ok(42);
    let jo = serde_json::to_value(&ok).unwrap();
    assert!(jo.get("error_code").is_none());
}

// ─── ApiSpec::probe_endpoint ─────────────────────────────────────────────

fn spec_with(endpoints: &[(&str, &str)], test_endpoint: Option<&str>) -> ApiSpec {
    ApiSpec {
        base_url: "https://api.example.com".into(),
        auth: ApiAuthKind::None,
        endpoints: endpoints
            .iter()
            .map(|(method, path)| ApiEndpoint {
                method: (*method).into(),
                path: (*path).into(),
                description: String::new(),
            })
            .collect(),
        docs_url: None,
        config_keys: vec![],
        default_headers: vec![],
        test_endpoint: test_endpoint.map(String::from),
    }
}

#[test]
fn probe_endpoint_prefers_an_identity_get_over_earlier_ones() {
    let spec = spec_with(
        &[
            ("POST", "/search"),
            ("GET", "/users"),
            ("GET", "/users/me/"),
        ],
        None,
    );
    assert_eq!(spec.probe_endpoint(), Some("/users/me/"));
    let spec = spec_with(&[("GET", "/pages"), ("get", "/v2/WhoAmI")], None);
    assert_eq!(spec.probe_endpoint(), Some("/v2/WhoAmI"));
}

#[test]
fn probe_endpoint_falls_back_to_the_first_testable_get() {
    let spec = spec_with(
        &[
            ("POST", "/me"),
            ("GET", "/items/{id}"),
            ("GET", "/items"),
            ("GET", "/tags"),
        ],
        None,
    );
    assert_eq!(spec.probe_endpoint(), Some("/items"));
}

#[test]
fn probe_endpoint_honours_a_valid_selection_and_ignores_a_stale_one() {
    let endpoints = [
        ("GET", "/users"),
        ("GET", "/users/me"),
        ("DELETE", "/cache"),
    ];
    assert_eq!(
        spec_with(&endpoints, Some("/users")).probe_endpoint(),
        Some("/users")
    );
    assert_eq!(
        spec_with(&endpoints, Some("/cache")).probe_endpoint(),
        Some("/users/me")
    );
    assert_eq!(
        spec_with(&endpoints, Some("/gone")).probe_endpoint(),
        Some("/users/me")
    );
}

#[test]
fn probe_endpoint_is_none_without_a_testable_get() {
    assert_eq!(spec_with(&[], None).probe_endpoint(), None);
    assert_eq!(
        spec_with(
            &[("POST", "/me"), ("GET", "/users/{id}")],
            Some("/users/{id}")
        )
        .probe_endpoint(),
        None
    );
}

/// Documented "who am I" / token-check paths of common APIs; mirrored in
/// `frontend/src/components/plugins/__tests__/testEndpoint.test.ts`.
#[test]
fn probe_endpoint_recognises_documented_identity_paths() {
    for path in [
        "/user",                         // GitHub, GitLab, Bitbucket
        "/v1/users/me",                  // Notion, Asana, Box, Calendly, Okta, Zoom
        "/1/members/me",                 // Trello
        "/v1.0/me",                      // Microsoft Graph
        "/rest/api/3/myself",            // Jira
        "/v0/meta/whoami",               // Airtable
        "/api/v10/users/@me",            // Discord
        "/api/v2/users/me.json",         // Zendesk
        "/oauth2/v3/userinfo",           // OpenID Connect UserInfo (Google)
        "/client/v4/user/tokens/verify", // Cloudflare
        "/api/v1/validate",              // Datadog
        "/v2/account",                   // DigitalOcean, Heroku
        "/scim/v2/Me",                   // SCIM (RFC 7644 §3.11)
    ] {
        let spec = spec_with(&[("GET", "/list"), ("GET", path)], None);
        assert_eq!(spec.probe_endpoint(), Some(path), "{path}");
    }
    for path in ["/3.0/ping", "/health", "/v1/models"] {
        let spec = spec_with(&[("GET", "/list"), ("GET", path)], None);
        assert_eq!(spec.probe_endpoint(), Some("/list"), "{path} must not win");
    }
}

/// KT-2142 — the cap keeps the head and the tail on character boundaries and
/// says what it left out; `0` turns it off.
#[test]
fn a_step_output_is_capped_to_its_head_and_tail() {
    let output = format!("{}{}", "é".repeat(3_000), "🚀".repeat(2_000));
    assert_eq!(cap_step_output(&output, 0), None, "0 = no cap");
    assert_eq!(cap_step_output(&output, output.len()), None, "fits");
    let capped = cap_step_output(&output, 4_097).unwrap();
    let (head, rest) = capped.split_once("\n\n[... ").unwrap();
    let (note, tail) = rest.split_once(" ...]\n\n").unwrap();
    assert!(
        head.len() <= 2_048 && head.chars().all(|c| c == 'é'),
        "{}",
        head.len()
    );
    assert!(
        tail.len() <= 2_048 && tail.chars().all(|c| c == '🚀'),
        "{}",
        tail.len()
    );
    let left_out = output.len() - head.len() - tail.len();
    assert!(
        note.starts_with(&format!("{left_out} of {} bytes left out", output.len())),
        "{note}"
    );

    let mut results = vec![StepResult {
        output: output.clone(),
        output_bytes: None,
        output_truncated: None,
        output_preview: None,
        ..serde_json::from_value(serde_json::json!({
            "step_name": "s", "status": "Success", "output": "", "duration_ms": 1
        }))
        .unwrap()
    }];
    assert_eq!(cap_step_outputs(&mut results, 4_097), 1);
    assert_eq!(results[0].output_bytes, Some(output.len() as u64));
    assert_eq!(cap_step_outputs(&mut results, 4_097), 0, "capped once");
}
