use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

fn step() -> WorkflowStep {
    WorkflowStep {
        name: "provenance".into(),
        step_type: StepType::Agent,
        agent: AgentType::LiteLlm,
        prompt_template: "Return a result".into(),
        agent_settings: Some(AgentSettings {
            fallback: None,
            tools: None,
            model: Some("proxy-alias".into()),
            tier: None,
            connection_id: None,
            reasoning_effort: None,
            max_tokens: None,
            owner_browser: None,
            edit_files: None,
        }),
        ..WorkflowStep::default()
    }
}

fn reply(text: &str, model: &str) -> (u16, serde_json::Value) {
    (
        200,
        json!({"model":model,"choices":[{"message":{"content":text},"finish_reason":"stop"}]}),
    )
}

fn typed(step: &mut WorkflowStep, policy: OnInvalid) {
    step.output_format = StepOutputFormat::TypedSchema {
        schema: json!({"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"]}),
        on_invalid: policy,
    };
}

async fn run(step: &WorkflowStep, replies: Vec<(u16, serde_json::Value)>) -> StepResult {
    run_delayed(step, replies, std::time::Duration::ZERO).await
}

/// [`run`] with every provider reply held back by `delay`.
async fn run_delayed(
    step: &WorkflowStep,
    replies: Vec<(u16, serde_json::Value)>,
    delay: std::time::Duration,
) -> StepResult {
    let server = MockServer::start().await;
    let count = replies.len();
    let next = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |_: &wiremock::Request| {
            let index = next.fetch_add(1, Ordering::SeqCst);
            let (status, body) = replies.get(index).expect("unexpected provider request");
            ResponseTemplate::new(*status)
                .set_body_json(body)
                .set_delay(delay)
        })
        .expect(count as u64)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy();
    let tokens = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    };
    let mut tiers = crate::models::setup::ModelTiersConfig::default();
    tiers.lite_llm.default = Some("default-tier-model".into());
    tiers.lite_llm.reasoning = Some("reasoning-tier-model".into());
    let mut result = execute_step(
        step,
        &project,
        None,
        &project,
        &tokens,
        false,
        &TemplateContext::new(),
        None,
        None,
        Some(&tiers),
        Some(&crate::models::setup::HttpEndpoints {
            tools: Default::default(),
            lite_llm: Some(server.uri()),
            nvidia: None,
        }),
        None,
        None,
        None,
        None,
        Some("test-run"),
    )
    .await
    .result;
    // A later config change must not overwrite what these attempts captured.
    tiers.lite_llm.default = Some("changed-after-run".into());
    crate::workflows::runner::apply_step_snapshot(step, &mut result, Some(&tiers));
    let persisted = serde_json::to_string(&result).unwrap();
    assert!(
        !persisted.contains(&server.uri()),
        "endpoint is not provenance"
    );
    serde_json::from_str(&persisted).unwrap()
}

#[tokio::test]
async fn provenance_distinguishes_override_inherited_tier_and_observed_model() {
    for (explicit, tier, expected) in [
        (Some("proxy-alias"), ModelTier::Reasoning, "proxy-alias"),
        (None, ModelTier::Reasoning, "reasoning-tier-model"),
        (None, ModelTier::Default, "default-tier-model"),
    ] {
        let mut step = step();
        let settings = step.agent_settings.as_mut().unwrap();
        settings.model = explicit.map(str::to_owned);
        settings.tier = Some(tier);
        let result = run(&step, vec![reply("answer", "served-model")]).await;
        let provenance = result.agent_provenance.as_ref().unwrap();
        assert_eq!(provenance.selected_attempt, Some(1));
        let attempt = &provenance.attempts[0];
        assert_eq!(attempt.requested_model.as_deref(), Some(expected));
        assert_eq!(attempt.resolved_model.as_deref(), Some(expected));
        assert_eq!(attempt.observed_models, ["served-model"]);
        assert_eq!(attempt.model_applied, Some(true));
        assert!(attempt.succeeded);
        assert!(result
            .step_model
            .as_deref()
            .unwrap()
            .starts_with("served-model"));
    }
}

/// `max_duration_secs` is one budget for the whole step: the envelope repair
/// spends what the first answer left (a fresh limit would let this 2.4 s step
/// pass a 2 s cap), and its cut routes through `on_timeout`.
#[tokio::test]
async fn a_repair_spends_the_steps_remaining_duration_and_routes_its_cut() {
    let mut step = step();
    typed(&mut step, OnInvalid::Continue);
    step.max_duration_secs = Some(2);
    step.on_timeout = Some(crate::models::ConditionAction::Goto {
        step_name: "recover".into(),
        max_iterations: None,
    });
    let result = run_delayed(
        &step,
        vec![
            reply("initial invalid", "initial-model"),
            reply(r#"{"data":{"ok":true},"status":"OK"}"#, "repair-model"),
        ],
        std::time::Duration::from_millis(1_200),
    )
    .await;
    assert_eq!(result.status, RunStatus::Failed, "{}", result.output);
    assert!(
        result.output.contains("Maximum duration exceeded (2s)"),
        "{}",
        result.output
    );
    assert_eq!(result.condition_result.as_deref(), Some("on_timeout"));
}

/// A debate cut at the step's maximum duration keeps the last complete answer
/// of the step (the validated pre-debate output), not only the empty partial
/// of the cut reviewer turn.
#[tokio::test]
async fn a_debate_cut_at_the_max_duration_keeps_the_last_complete_answer() {
    let mut step = step();
    typed(&mut step, OnInvalid::Fail);
    step.max_duration_secs = Some(2);
    step.multi_agent_review = Some(MultiAgentReviewConfig {
        reviewer_agent: AgentType::LiteLlm,
        reviewer_tier: None,
        debate_prompt: "Review it".into(),
        max_rounds: Some(1),
    });
    let result = run_delayed(
        &step,
        vec![
            reply(r#"{"data":{"ok":true},"status":"OK"}"#, "initial-model"),
            reply("Please revise", "review-model"),
        ],
        std::time::Duration::from_millis(1_200),
    )
    .await;
    assert_eq!(result.status, RunStatus::Failed, "{}", result.output);
    assert!(
        result.output.contains("Maximum duration exceeded (2s)"),
        "{}",
        result.output
    );
    assert!(
        result.output.contains("last complete answer") && result.output.contains(r#""ok":true"#),
        "{}",
        result.output
    );
}

#[tokio::test]
async fn provenance_selects_repair_only_when_its_output_is_retained() {
    for policy in [OnInvalid::Continue, OnInvalid::Fail] {
        for valid_repair in [false, true] {
            let mut step = step();
            typed(&mut step, policy);
            let text = if valid_repair {
                r#"{"data":{"ok":true},"status":"OK"}"#
            } else {
                "still invalid"
            };
            let result = run(
                &step,
                vec![
                    reply("initial invalid", "initial-model"),
                    reply(text, "repair-model"),
                ],
            )
            .await;
            let provenance = result.agent_provenance.as_ref().unwrap();
            assert_eq!(
                provenance
                    .attempts
                    .iter()
                    .map(|a| a.role)
                    .collect::<Vec<_>>(),
                [
                    WorkflowAgentAttemptRole::Initial,
                    WorkflowAgentAttemptRole::Repair
                ]
            );
            assert_eq!(
                provenance.selected_attempt,
                Some(if valid_repair { 2 } else { 1 })
            );
            assert_eq!(
                result.step_model.as_deref(),
                Some(if valid_repair {
                    "repair-model"
                } else {
                    "initial-model"
                })
            );
            assert_eq!(
                result.status,
                if !valid_repair && policy == OnInvalid::Fail {
                    RunStatus::Failed
                } else {
                    RunStatus::Success
                }
            );
        }
    }
}

#[tokio::test]
async fn provenance_keeps_failed_launch_and_format_negotiation_in_one_attempt() {
    let rejected = (400, json!({"error":{"message":"fixture request refused"}}));
    let result = run(&step(), vec![rejected.clone()]).await;
    let provenance = result.agent_provenance.as_ref().unwrap();
    assert_eq!(result.status, RunStatus::Failed);
    assert_eq!(provenance.selected_attempt, None);
    assert_eq!(provenance.attempts.len(), 1);
    assert!(!provenance.attempts[0].succeeded);
    assert_eq!(
        provenance.attempts[0].resolved_model.as_deref(),
        Some("proxy-alias")
    );
    assert_eq!(result.step_agent, Some(AgentType::LiteLlm));
    assert_eq!(result.step_model.as_deref(), Some("proxy-alias"));
    for fallback_succeeds in [false, true] {
        let mut step = step();
        typed(&mut step, OnInvalid::Fail);
        let fallback = if fallback_succeeds {
            reply(r#"{"data":{"ok":true},"status":"OK"}"#, "served-model")
        } else {
            rejected.clone()
        };
        let result = run(
            &step,
            vec![
                (
                    501,
                    json!({"error":{"message":"structured output is unavailable"}}),
                ),
                fallback,
            ],
        )
        .await;
        let provenance = result.agent_provenance.as_ref().unwrap();
        assert_eq!(provenance.attempts.len(), 1);
        assert!(provenance.attempts[0].format_fallback);
        assert_eq!(provenance.attempts[0].succeeded, fallback_succeeds);
        assert_eq!(provenance.selected_attempt, fallback_succeeds.then_some(1));
        assert_eq!(result.step_agent, Some(AgentType::LiteLlm));
        assert_eq!(
            result.step_model.as_deref(),
            Some(if fallback_succeeds {
                "served-model"
            } else {
                "proxy-alias"
            })
        );
    }
}

#[tokio::test]
async fn provenance_debate_never_attributes_a_reviewer_to_the_retained_output() {
    for accepted in [false, true] {
        let mut step = step();
        typed(&mut step, OnInvalid::Fail);
        step.multi_agent_review = Some(MultiAgentReviewConfig {
            reviewer_agent: AgentType::LiteLlm,
            reviewer_tier: None,
            debate_prompt: "Review it".into(),
            max_rounds: Some(1),
        });
        let author = if accepted {
            r#"{"data":{"ok":false},"status":"OK"}"#
        } else {
            "invalid author output"
        };
        let result = run(
            &step,
            vec![
                reply(r#"{"data":{"ok":true},"status":"OK"}"#, "initial-model"),
                reply("Please revise", "review-model"),
                reply(author, "author-model"),
            ],
        )
        .await;
        let provenance = result.agent_provenance.as_ref().unwrap();
        assert_eq!(
            provenance
                .attempts
                .iter()
                .map(|a| a.role)
                .collect::<Vec<_>>(),
            [
                WorkflowAgentAttemptRole::Initial,
                WorkflowAgentAttemptRole::Review,
                WorkflowAgentAttemptRole::Author
            ]
        );
        assert_eq!(
            provenance.selected_attempt,
            Some(if accepted { 3 } else { 1 })
        );
        assert_eq!(
            result.step_model.as_deref(),
            Some(if accepted {
                "author-model"
            } else {
                "initial-model"
            })
        );
        assert_eq!(
            provenance.attempts[1].resolved_model.as_deref(),
            Some("default-tier-model")
        );
    }
}

#[test]
fn provenance_is_absent_in_a_legacy_row() {
    let result: StepResult = serde_json::from_value(json!({"step_name":"old", "status":"Success",
        "output":"old answer", "duration_ms":0, "tokens_used":0, "step_agent":"Ollama", "step_model":"historic-model"})).unwrap();
    assert!(result.agent_provenance.is_none());
    assert_eq!(result.step_model.as_deref(), Some("historic-model"));
    assert!(serde_json::to_value(result)
        .unwrap()
        .get("agent_provenance")
        .is_none());
}

#[test]
fn provenance_snapshot_keeps_escalation_after_config_changes_and_unknown_acp_defaults() {
    let mut result: StepResult =
        serde_json::from_value(json!({"step_name":"provenance", "status":"Success",
        "output":"retained escalation", "duration_ms":0, "tokens_used":0}))
        .unwrap();
    result.agent_provenance = Some(Box::new(WorkflowAgentProvenance {
        selected_attempt: Some(3),
        fallbacks: Vec::new(),
        output_notices: None,
        attempts: vec![WorkflowAgentAttempt {
            id: 3,
            role: WorkflowAgentAttemptRole::Escalation,
            retry: 1,
            agent: AgentType::ClaudeCode,
            tier: ModelTier::Reasoning,
            connection_id: None,
            requested_model: None,
            resolved_model: Some("launch-alias".into()),
            preflight_warning: None,
            model_applied: Some(true),
            observed_models: vec!["served-claude".into()],
            format_fallback: false,
            npx_fallback_command: None,
            npx_fallback_version: None,
            started_at: chrono::Utc::now(),
            duration_ms: 20,
            succeeded: true,
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            session_id: None,
            cost_usd: None,
            cost_unknown_reason: None,
            tokens_used: None,
        }],
    }));
    let mut step = step();
    step.agent = AgentType::Ollama;
    step.agent_settings.as_mut().unwrap().model = Some("new-config-local-model".into());
    let mut ctx = TemplateContext::new();
    crate::workflows::runner::record_step_completion(&step, &mut result, &mut ctx, None);
    assert_eq!(result.step_agent, Some(AgentType::ClaudeCode));
    assert_eq!(
        result.step_model.as_deref(),
        Some("served-claude · reasoning")
    );
    assert_eq!(
        ctx.render("{{steps.provenance.agent}}").unwrap(),
        "ClaudeCode"
    );
    let attempt = &mut result.agent_provenance.as_mut().unwrap().attempts[0];
    attempt.agent = AgentType::OpenCode;
    attempt.observed_models.clear();
    attempt.model_applied = Some(false);
    crate::workflows::runner::apply_step_snapshot(&step, &mut result, None);
    assert_eq!(result.step_agent, Some(AgentType::OpenCode));
    assert!(
        result.step_model.is_none(),
        "unapplied request is not an observed native ACP default"
    );
    let provenance = result.agent_provenance.as_mut().unwrap();
    provenance.selected_attempt = None;
    provenance.attempts.clear();
    crate::workflows::runner::apply_step_snapshot(&step, &mut result, None);
    assert!(result.step_agent.is_none());
    assert!(
        result.step_model.is_none(),
        "no launch means no tried model"
    );
}

#[tokio::test]
async fn provenance_retains_a_failed_repair_without_selecting_it() {
    let mut step = step();
    typed(&mut step, OnInvalid::Continue);
    let result = run(
        &step,
        vec![
            reply("initial invalid", "initial-model"),
            (400, json!({"error":{"message":"repair refused"}})),
        ],
    )
    .await;
    let provenance = result.agent_provenance.unwrap();
    assert_eq!(provenance.selected_attempt, Some(1));
    assert_eq!(provenance.attempts.len(), 2);
    assert_eq!(
        provenance.attempts[1].role,
        WorkflowAgentAttemptRole::Repair
    );
    assert!(!provenance.attempts[1].succeeded);
    assert!(provenance.attempts[1].observed_models.is_empty());
    assert_eq!(result.output, "initial invalid");
}

#[tokio::test]
async fn provenance_retains_failed_retry_before_the_successful_launch() {
    let mut step = step();
    step.retry = Some(RetryConfig {
        max_retries: 1,
        backoff: "exponential".into(),
    });
    let result = run(
        &step,
        vec![
            (400, json!({"error":{"message":"first attempt refused"}})),
            reply("retry answer", "served-model"),
        ],
    )
    .await;
    let provenance = result.agent_provenance.unwrap();
    assert_eq!(provenance.selected_attempt, Some(2));
    assert_eq!(
        provenance
            .attempts
            .iter()
            .map(|a| (a.retry, a.succeeded))
            .collect::<Vec<_>>(),
        [(1, false), (2, true)]
    );
}

/// KT-795 — a Claude Code step on the production adapter route reports cache
/// reads and writes beside `tokens_used`.
#[tokio::test]
async fn a_claude_code_step_reports_its_cache_reads_and_writes() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy().into_owned();
    let fixture = crate::acp::test_support::write_fixture_script(
        dir.path(),
        crate::acp::test_support::CLAUDE_TURN_WITH_CACHE,
    );
    let work_dir = crate::agents::runner::resolve_agent_work_dir(Some(&project), &project).unwrap();
    let _route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        std::sync::Arc::new(crate::acp::ClaudeAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
        )),
    );
    let step = WorkflowStep {
        name: "orchestrateur".into(),
        step_type: StepType::Agent,
        agent: AgentType::ClaudeCode,
        prompt_template: "Orchestrate".into(),
        ..WorkflowStep::default()
    };
    let tokens = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    };
    let (activity, activity_rx) = tokio::sync::watch::channel(None);
    let mut result = execute_step(
        &step,
        &project,
        None,
        &project,
        &tokens,
        false,
        &TemplateContext::new(),
        None,
        Some(&activity),
        None,
        None,
        None,
        None,
        None,
        None,
        Some("test-run"),
    )
    .await
    .result;
    crate::workflows::runner::apply_step_snapshot(&step, &mut result, None);

    assert_eq!(result.status, RunStatus::Success, "{}", result.output);
    assert_eq!(
        result.tokens_used,
        Some(48 + 21_545),
        "the total keeps its meaning"
    );
    assert_eq!(result.cached_prompt_tokens, Some(1_554_330));
    assert_eq!(result.cache_write_prompt_tokens, Some(80_271));
    let attempt = &result.agent_provenance.as_ref().unwrap().attempts[0];
    assert_eq!(
        (
            attempt.cached_prompt_tokens,
            attempt.cache_write_prompt_tokens
        ),
        (Some(1_554_330), Some(80_271))
    );
    assert_eq!(
        result.step_model.as_deref(),
        Some("claude-opus-5-5-20260915")
    );
    let latest = activity_rx.borrow().clone().expect("tool call recorded");
    assert_eq!(latest.category, crate::models::ActivityCategory::Read);

    let persisted: serde_json::Value = serde_json::to_value(&result).unwrap();
    assert_eq!(persisted["cached_prompt_tokens"], 1_554_330);
    assert_eq!(persisted["cache_write_prompt_tokens"], 80_271);
    assert!(
        persisted.get("last_activity").is_none(),
        "a finished step has none"
    );
}

#[test]
fn step_cache_totals_sum_reporting_attempts_and_stay_unknown_otherwise() {
    let attempt = |read: Option<u64>, write: Option<u64>| WorkflowAgentAttempt {
        id: 1,
        role: WorkflowAgentAttemptRole::Initial,
        retry: 1,
        agent: AgentType::ClaudeCode,
        tier: ModelTier::Default,
        connection_id: None,
        requested_model: None,
        resolved_model: None,
        preflight_warning: None,
        model_applied: None,
        observed_models: vec![],
        format_fallback: false,
        npx_fallback_command: None,
        npx_fallback_version: None,
        started_at: chrono::Utc::now(),
        duration_ms: 1,
        succeeded: true,
        cached_prompt_tokens: read,
        cache_write_prompt_tokens: write,
        session_id: None,
        cost_usd: None,
        cost_unknown_reason: None,
        tokens_used: None,
    };
    let mut provenance = WorkflowAgentProvenance::default();
    assert_eq!(provenance.prompt_cache_totals(), (None, None));
    provenance.attempts = vec![attempt(None, None)];
    assert_eq!(
        provenance.prompt_cache_totals(),
        (None, None),
        "unreported is not zero"
    );
    provenance.attempts = vec![
        attempt(Some(10), None),
        attempt(Some(0), Some(4)),
        attempt(None, None),
    ];
    assert_eq!(provenance.prompt_cache_totals(), (Some(10), Some(4)));
}

/// A reviewer runs with its own agent's access: an OpenCode reviewer whose
/// full-access setting is off is refused, though its LiteLLM author ran with
/// full access, and OpenCode is never started; with the setting on, below
/// Accès complet (no level read here), it is refused too (KT-2451).
#[cfg(unix)]
// puts a python3-shebang fake opencode on PATH (test_support::write_fake_opencode), which Windows cannot exec
#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle)]
async fn a_native_reviewer_never_inherits_its_author_s_full_access() {
    struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            for (name, value) in &self.0 {
                match value {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
        }
    }
    let bin = tempfile::tempdir().unwrap();
    crate::acp::test_support::write_fake_opencode(bin.path());
    let _restore = Restore(
        ["PATH", "OPENCODE_FIXTURE_OUT", "OPENCODE_CONFIG_CONTENT"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect(),
    );
    let search_path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    crate::core::child_env::set_var("PATH", search_path);
    crate::core::child_env::remove_var("OPENCODE_CONFIG_CONTENT");

    for saved in [false, true] {
        let out = tempfile::tempdir().unwrap();
        crate::core::child_env::set_var("OPENCODE_FIXTURE_OUT", out.path());
        let _reviewer = crate::core::config::test_saved_access::set(&AgentType::OpenCode, saved);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(move |_: &wiremock::Request| {
                let (status, body) = reply("The plan", "author-model");
                ResponseTemplate::new(status).set_body_json(body)
            })
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().to_string_lossy().into_owned();
        let mut step = step();
        step.multi_agent_review = Some(MultiAgentReviewConfig {
            reviewer_agent: AgentType::OpenCode,
            reviewer_tier: None,
            debate_prompt: "Review it".into(),
            max_rounds: Some(1),
        });
        let tokens = TokensConfig {
            anthropic: None,
            openai: None,
            google: None,
            keys: vec![],
            disabled_overrides: vec![],
        };
        let mut tiers = crate::models::setup::ModelTiersConfig::default();
        tiers.lite_llm.default = Some("default-tier-model".into());
        let result = execute_step(
            &step,
            &project,
            None,
            &project,
            &tokens,
            true,
            &TemplateContext::new(),
            None,
            None,
            Some(&tiers),
            Some(&crate::models::setup::HttpEndpoints {
                tools: Default::default(),
                lite_llm: Some(server.uri()),
                nvidia: None,
            }),
            None,
            None,
            None,
            None,
            Some("test-run"),
        )
        .await
        .result;
        let attempts = &result.agent_provenance.as_ref().unwrap().attempts;
        // Refused before the author spends a turn (KT-1150).
        assert_eq!(result.status, RunStatus::Failed);
        let why = if saved {
            "native_full_level_required"
        } else {
            "native_not_enabled"
        };
        assert!(
            result.output.starts_with("native_full_access_required:")
                && result.output.contains(why),
            "{}",
            result.output
        );
        assert!(attempts.is_empty(), "never launched: {attempts:?}");
        assert!(!out.path().join("config.json").exists(), "saved {saved}");
    }
}

/// KT-2451 (Claude 6) — a native author given repositories to keep read-only is
/// refused at Accès complet too, before any turn, with that reason rather than
/// a level it already has.
#[tokio::test]
#[serial_test::serial]
async fn a_native_step_reading_only_is_refused_at_full_access_with_its_reason() {
    let _on = crate::core::config::test_native_enabled::set(&AgentType::GeminiCli, true);
    let dir = tempfile::tempdir().unwrap();
    let read = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy().into_owned();
    let mut step = step();
    step.agent = AgentType::GeminiCli;
    step.agent_settings = None;
    step.read_only_repos = vec![read.path().to_string_lossy().into_owned()];
    let tokens = TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    };
    let capture = crate::acp::test_native_spawn::capture();
    let result = execute_step(
        &step,
        &project,
        None,
        &project,
        &tokens,
        true,
        &TemplateContext::new(),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some("test-run"),
    )
    .await
    .result;
    let spawns = crate::acp::test_native_spawn::spawns();
    drop(capture);
    assert_eq!(result.status, RunStatus::Failed);
    assert!(
        result.output.starts_with("native_full_access_required:")
            && result.output.contains("native_read_only_unsupported")
            && result
                .output
                .contains("Gemini CLI cannot keep a project read-only"),
        "{}",
        result.output
    );
    assert!(spawns.is_empty(), "never started: {spawns:?}");
}

/// KT-2289 — a reply stopped at its output budget keeps what it generated and
/// what it spent, and is not retried: the same budget would cut it again.
#[tokio::test]
async fn an_answer_cut_at_its_output_budget_keeps_its_text_and_tokens_without_a_retry() {
    let cut = (
        200,
        json!({
            "model": "proxy-alias",
            "choices": [{"message": {"content": "<html><body><canvas id=\"map\">"}, "finish_reason": "length"}],
            "usage": {"prompt_tokens": 4375, "completion_tokens": 8192, "total_tokens": 12567},
        }),
    );
    let result = run(&step(), vec![cut]).await;
    assert_eq!(result.status, RunStatus::Failed, "{}", result.output);
    assert!(
        result.output.starts_with("<html><body><canvas id=\"map\">"),
        "{}",
        result.output
    );
    assert!(result.output.contains(ANSWER_CUT_NOTE), "{}", result.output);
    assert!(
        result.output.contains("finish_reason: length"),
        "{}",
        result.output
    );
    assert_eq!(result.tokens_used, Some(12_567));
}
