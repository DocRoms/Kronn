//! The adapted route reads the personal-settings value saved for the launch's
//! project: a discussion through `project_id`, an audit through
//! `user_config_project_id` (it has no `project_id`).

use super::*;
use crate::core::agent_user_config::{global_reads, set_global, set_project};

fn no_tokens() -> TokensConfig {
    TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: Vec::new(),
        disabled_overrides: Vec::new(),
    }
}

fn start<'a>(agent: &'a AgentType, tokens: &'a TokensConfig) -> AgentStartConfig<'a> {
    AgentStartConfig::new(
        agent,
        "/repo",
        "prompt",
        tokens,
        RegisteredProjects::Known(Vec::new()),
    )
}

#[test]
#[serial_test::serial]
#[serial_test::serial(agent_user_config)]
fn a_project_saved_to_ignore_reaches_the_launch_options_of_claude_and_codex() {
    // A snapshot rebuild replaces every project value: stay out of its way.
    let _shared = crate::core::task_worker_lane_settings::test_guard::shared();
    let tokens = no_tokens();
    let before = global_reads();
    set_global(true);
    set_project("p-adapter-off", Some(false));
    for agent in [AgentType::ClaudeCode, AgentType::Codex] {
        let discussion = AgentStartConfig {
            project_id: Some("p-adapter-off"),
            ..start(&agent, &tokens)
        };
        assert!(adapter_ignores_user_config(&discussion, false), "{agent:?}");
        // A task worker reads no source of its own: nothing to add.
        assert!(!adapter_ignores_user_config(&discussion, true), "{agent:?}");
        // An audit has no project_id, yet follows its project's own value.
        let audit = AgentStartConfig {
            user_config_project_id: Some("p-adapter-off"),
            ..start(&agent, &tokens)
        };
        assert!(adapter_ignores_user_config(&audit, false), "{agent:?}");
        // Another project and a launch without one follow the global value (on).
        let other = AgentStartConfig {
            project_id: Some("p-adapter-other"),
            ..start(&agent, &tokens)
        };
        assert!(!adapter_ignores_user_config(&other, false), "{agent:?}");
        assert!(!adapter_ignores_user_config(&start(&agent, &tokens), false));
    }
    // An agent without a switch is never asked to ignore anything.
    let gemini = AgentType::GeminiCli;
    let config = AgentStartConfig {
        project_id: Some("p-adapter-off"),
        ..start(&gemini, &tokens)
    };
    assert!(!adapter_ignores_user_config(&config, false));
    set_project("p-adapter-off", None);
    set_global(before);
}

#[test]
#[serial_test::serial]
#[serial_test::serial(agent_user_config)]
fn the_global_value_reaches_a_launch_that_has_no_project_value() {
    // A snapshot rebuild replaces every project value: stay out of its way.
    let _shared = crate::core::task_worker_lane_settings::test_guard::shared();
    let tokens = no_tokens();
    let before = global_reads();
    set_global(false);
    let config = start(&AgentType::ClaudeCode, &tokens);
    assert!(adapter_ignores_user_config(&config, false));
    // The project's own "read" wins over the global "ignore".
    set_project("p-adapter-reads", Some(true));
    let own = AgentStartConfig {
        project_id: Some("p-adapter-reads"),
        ..start(&AgentType::ClaudeCode, &tokens)
    };
    assert!(!adapter_ignores_user_config(&own, false));
    set_project("p-adapter-reads", None);
    set_global(before);
}

/// The default (adapted) Codex route carries the switch; only the direct route
/// (`KRONN_ACP_ADAPTER_CODEX=0`) leaves it out, to keep the project's MCP servers.
#[test]
#[serial_test::serial]
#[serial_test::serial(agent_user_config)]
fn only_the_direct_codex_route_skips_the_switch() {
    let _shared = crate::core::task_worker_lane_settings::test_guard::shared();
    let tokens = no_tokens();
    let before = global_reads();
    set_global(true);
    set_project("p-codex-routes", Some(false));
    let agent = AgentType::Codex;
    let config = AgentStartConfig {
        project_id: Some("p-codex-routes"),
        ..start(&agent, &tokens)
    };
    // Adapted route: `ignore_user_config` reaches the adapter, which adds the flag.
    assert!(adapter_ignores_user_config(&config, false));
    // Direct route: argv untouched.
    let mut args = vec!["exec".to_string(), "-".to_string()];
    crate::core::agent_user_config::apply_to_launch(
        &agent,
        config.user_config_project(),
        false,
        &mut args,
    );
    assert_eq!(args, ["exec", "-"]);
    set_project("p-codex-routes", None);
    set_global(before);
}
