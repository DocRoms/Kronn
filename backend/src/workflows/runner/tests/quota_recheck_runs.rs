//! KT-1657 — a run paused on a provider quota does not wait blindly for the
//! announced reset: a bounded re-check of its provider resumes it as soon as
//! the quota is back, and its refused step can be moved to another agent.

use super::quota_wait_runs::{
    fixture, restarted, run_until_paused, session_limit, stored, Fixture,
};
use super::*;
use crate::models::{AgentType, QuotaParkReason, StepAgentOverride};
use crate::workflows::quota_wait::{QuotaProbe, QuotaRechecker};
use chrono::Duration;
use std::sync::{Arc, Mutex};

/// A provider that answers with a fixed verdict and remembers who it was asked about.
struct StubProbe {
    verdict: Option<bool>,
    asked: Mutex<Vec<AgentType>>,
    models: Mutex<Vec<Option<String>>>,
    unconfined: Mutex<Vec<bool>>,
}

impl StubProbe {
    fn new(verdict: Option<bool>) -> Arc<Self> {
        Arc::new(Self {
            verdict,
            asked: Mutex::new(Vec::new()),
            models: Mutex::new(Vec::new()),
            unconfined: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<AgentType> {
        self.asked.lock().unwrap().clone()
    }

    fn models(&self) -> Vec<Option<String>> {
        self.models.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl QuotaProbe for StubProbe {
    async fn quota_is_back(
        &self,
        agent: &AgentType,
        _project_path: &str,
        _tokens: &crate::models::TokensConfig,
        full_access: bool,
        model: Option<&str>,
        _registered: crate::agents::runner::RegisteredProjects,
    ) -> Option<bool> {
        self.unconfined.lock().unwrap().push(full_access);
        self.asked.lock().unwrap().push(agent.clone());
        self.models.lock().unwrap().push(model.map(str::to_string));
        self.verdict
    }
}

const THREE_DAYS: u64 = 3 * 24 * 3600;

/// `RECHECK_REQUESTS` is process-wide: a test that reads it runs alone in a
/// copy of this binary, out of reach of another test's `request_recheck()` (KT-2395).
fn alone<F: std::future::Future<Output = ()>>(test: &str, body: impl FnOnce() -> F) {
    crate::core::test_mode::in_own_process_async(module_path!(), test, body);
}

fn wake_of(run: &WorkflowRun) -> chrono::DateTime<Utc> {
    run.step_results[1]
        .quota_wait
        .as_ref()
        .and_then(|wait| wait.wake_at)
        .expect("a scheduled wake-up")
}

#[test]
fn a_paused_run_resumes_as_soon_as_its_provider_answers_before_the_announced_reset() {
    alone(
        "a_paused_run_resumes_as_soon_as_its_provider_answers_before_the_announced_reset",
        || async {
            let fx = fixture("recheck-back", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-back").await;
            assert_eq!(paused.status, RunStatus::WaitingQuota);
            // Virtual clock, well before the announced reset.
            let t0 = wake_of(&paused) - Duration::hours(3);

            let probe = StubProbe::new(Some(true));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            let state = restarted(&fx.state);

            // Just refused: the provider is not asked about a wait it has just made.
            assert!(rechecker.recheck_due(&state, t0).await.is_empty());
            // Bounded: no new question inside the interval.
            assert!(rechecker
                .recheck_due(&state, t0 + Duration::minutes(10))
                .await
                .is_empty());
            assert!(probe.asked().is_empty());

            let resumed = rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;
            assert_eq!(resumed, vec!["run-recheck-back".to_string()]);
            assert_eq!(probe.asked(), vec![AgentType::ClaudeCode]);

            let done = wait_until_settled(&state, "run-recheck-back").await;
            assert_eq!(done.status, RunStatus::Success);
            assert_eq!(done.step_results[1].status, RunStatus::Success);
            assert_eq!(fx.prompt_markers(), vec!["prepare", "analyse", "analyse"]);
        },
    );
}

#[test]
fn the_probe_of_a_run_is_launched_at_its_workflows_level() {
    alone(
        "the_probe_of_a_run_is_launched_at_its_workflows_level",
        || async {
            let fx = fixture("recheck-level", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-level").await;
            let t0 = wake_of(&paused) - Duration::hours(3);
            let state = restarted(&fx.state);
            let workflow_id = paused.workflow_id.clone();
            state
                .db
                .with_conn(move |conn| {
                    crate::db::trust::set_agent_level(
                        conn,
                        crate::models::TrustScope::Workflow,
                        Some(&workflow_id),
                        &crate::db::trust::agent_key(&AgentType::ClaudeCode),
                        crate::models::TrustLevel::Full,
                        crate::db::trust::AgentLevelOrigin::Human,
                        "t",
                    )
                })
                .await
                .unwrap();
            let probe = StubProbe::new(Some(false));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;
            // The switch is off; the workflow's own level for the agent frees the probe.
            assert_eq!(probe.unconfined.lock().unwrap().as_slice(), &[true]);
        },
    );
}

#[test]
fn a_provider_still_refusing_or_silent_keeps_the_run_paused_and_is_asked_at_most_once_per_interval()
{
    alone("a_provider_still_refusing_or_silent_keeps_the_run_paused_and_is_asked_at_most_once_per_interval", || async {
        let fx = fixture("recheck-still", &session_limit(), 1, THREE_DAYS).await;
        let paused = run_until_paused(&fx, "run-recheck-still").await;
        let t0 = wake_of(&paused) - Duration::hours(3);
        let state = restarted(&fx.state);

        for verdict in [Some(false), None] {
            let probe = StubProbe::new(verdict);
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            assert!(rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await
                .is_empty());
            assert!(rechecker
                .recheck_due(&state, t0 + Duration::minutes(30))
                .await
                .is_empty());
            assert_eq!(probe.asked().len(), 1, "{verdict:?}: asked once in 30 min");
            rechecker
                .recheck_due(&state, t0 + Duration::minutes(42))
                .await;
            assert_eq!(
                probe.asked().len(),
                2,
                "{verdict:?}: asked again after 20 min"
            );
        }
        let still = stored(&state, "run-recheck-still").await;
        assert_eq!(still.status, RunStatus::WaitingQuota);
        assert_eq!(fx.prompt_markers(), vec!["prepare", "analyse"]);
    });
}

#[test]
fn a_login_or_account_change_asks_the_provider_at_once() {
    alone(
        "a_login_or_account_change_asks_the_provider_at_once",
        || async {
            let fx = fixture("recheck-login", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-login").await;
            let t0 = wake_of(&paused) - Duration::hours(3);
            let state = restarted(&fx.state);

            let probe = StubProbe::new(Some(true));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            assert!(rechecker.recheck_due(&state, t0).await.is_empty());
            assert!(probe.asked().is_empty());

            crate::workflows::quota_wait::request_recheck();
            let resumed = rechecker
                .recheck_due(&state, t0 + Duration::minutes(1))
                .await;
            assert_eq!(resumed, vec!["run-recheck-login".to_string()]);
            assert_eq!(probe.asked().len(), 1);
            wait_until_settled(&state, "run-recheck-login").await;
        },
    );
}

#[test]
fn a_run_parked_for_a_human_is_never_probed() {
    alone("a_run_parked_for_a_human_is_never_probed", || async {
        let refusal = "HTTP 429 Too Many Requests: rate_limit_exceeded";
        let fx = fixture("recheck-park", refusal, 1, THREE_DAYS).await;
        run_until_paused(&fx, "run-recheck-park").await;
        let state = restarted(&fx.state);
        let t0 = Utc::now();

        let probe = StubProbe::new(Some(true));
        let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
        rechecker.recheck_due(&state, t0).await;

        // Parked for a human on purpose (too many attempts): never probed.
        let loaded = stored(&state, "run-recheck-park").await;
        assert!(
            crate::workflows::quota_wait::park(
                &state,
                &loaded,
                QuotaParkReason::TooManyAttempts,
                String::new()
            )
            .await
        );
        assert!(rechecker
            .recheck_due(&state, t0 + Duration::minutes(25))
            .await
            .is_empty());
        assert!(probe.asked().is_empty());
    });
}

#[test]
fn a_parked_run_without_a_reset_resumes_when_its_provider_answers() {
    alone(
        "a_parked_run_without_a_reset_resumes_when_its_provider_answers",
        || async {
            let refusal = "HTTP 429 Too Many Requests: rate_limit_exceeded";
            let fx = fixture("recheck-noreset", refusal, 1, THREE_DAYS).await;
            let parked = run_until_paused(&fx, "run-recheck-noreset").await;
            let wait = parked.step_results[1].quota_wait.clone().unwrap();
            assert_eq!(wait.parked, Some(QuotaParkReason::NoResetTime));
            assert_eq!(wait.wake_at, None);
            let state = restarted(&fx.state);
            let t0 = Utc::now();

            let probe = StubProbe::new(Some(true));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            let resumed = rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;
            assert_eq!(resumed, vec!["run-recheck-noreset".to_string()]);
            let done = wait_until_settled(&state, "run-recheck-noreset").await;
            assert_eq!(done.status, RunStatus::Success);
        },
    );
}

#[test]
fn the_refused_step_can_be_moved_to_another_agent_and_the_recheck_asks_that_agent() {
    alone(
        "the_refused_step_can_be_moved_to_another_agent_and_the_recheck_asks_that_agent",
        || async {
            let fx = fixture("recheck-switch", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-switch").await;
            let t0 = wake_of(&paused) - Duration::hours(3);
            let state = restarted(&fx.state);

            // What `POST /api/workflow-runs/:id/quota-agent` stores once the agent is admitted.
            let choice = StepAgentOverride {
                agent: AgentType::Codex,
                model: None,
                reasoning_effort: None,
            };
            let context = crate::workflows::step_agents::context_with_choice(
                &paused,
                "analyse",
                Some(&choice),
            )
            .unwrap();
            let id = paused.id.clone();
            assert!(state
                .db
                .with_conn(move |conn| {
                    crate::db::workflows::set_quota_waiting_trigger_context(conn, &id, &context)
                })
                .await
                .unwrap());

            let switched = stored(&state, "run-recheck-switch").await;
            assert_eq!(switched.status, RunStatus::WaitingQuota);
            let leaf = state
                .db
                .with_conn(move |conn| crate::workflows::quota_wait::waiting_leaf(conn, switched))
                .await
                .unwrap();
            assert_eq!(leaf.step.name, "analyse");
            assert_eq!(leaf.step.agent, AgentType::Codex);
            // The run's revision is untouched: the choice belongs to the run.
            assert_eq!(leaf.workflow.steps[1].agent, AgentType::ClaudeCode);

            let probe = StubProbe::new(Some(false));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;
            assert_eq!(probe.asked(), vec![AgentType::Codex]);

            // Back on its own agent: the stored choice goes away.
            let back = stored(&state, "run-recheck-switch").await;
            let context =
                crate::workflows::step_agents::context_with_choice(&back, "analyse", None).unwrap();
            assert!(context
                .get(crate::workflows::step_agents::TRIGGER_CONTEXT_KEY)
                .is_none());
        },
    );
}

/// KT-2517 — the owner saves `analyse` on another agent while its run waits.
async fn save_analyse_on(fx: &Fixture, agent: AgentType, model: Option<&str>) {
    let mut saved = fx.workflow.clone();
    saved.steps[1].agent = agent;
    saved.steps[1].agent_settings = model.map(|model| crate::models::AgentSettings {
        model: Some(model.into()),
        ..Default::default()
    });
    assert!(fx
        .state
        .db
        .with_conn(move |conn| crate::db::workflows::update_workflow(conn, &saved))
        .await
        .unwrap());
}

/// KT-2517 — the run executes its pinned revision, so its wait is re-checked on
/// that revision's agent and model, whatever the step was saved on since.
#[test]
fn a_recheck_asks_the_agent_of_the_revision_the_run_executes_not_the_saved_one() {
    alone(
        "a_recheck_asks_the_agent_of_the_revision_the_run_executes_not_the_saved_one",
        || async {
            let fx = fixture("recheck-pinned", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-pinned").await;
            let t0 = wake_of(&paused) - Duration::hours(3);
            save_analyse_on(&fx, AgentType::Codex, Some("saved-model")).await;
            let state = restarted(&fx.state);

            let probe = StubProbe::new(Some(false));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            let resumed = rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;

            assert_eq!(probe.asked(), vec![AgentType::ClaudeCode]);
            assert_eq!(probe.models(), vec![None]);
            assert!(resumed.is_empty(), "the pinned agent still refuses");
            let still = stored(&state, "run-recheck-pinned").await;
            assert_eq!(still.status, RunStatus::WaitingQuota);
            assert_eq!(fx.prompt_markers(), vec!["prepare", "analyse"]);
        },
    );
}

/// KT-2517 — the agent the saved workflow names is a real switch for a run
/// still pinned on another one: the choice is stored and re-checked.
#[test]
fn switching_to_the_agent_the_saved_workflow_names_moves_the_pinned_step() {
    alone(
        "switching_to_the_agent_the_saved_workflow_names_moves_the_pinned_step",
        || async {
            let fx = fixture("recheck-pinned-switch", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-pinned-switch").await;
            let t0 = wake_of(&paused) - Duration::hours(3);
            save_analyse_on(&fx, AgentType::LiteLlm, Some("m-1")).await;
            let state = restarted(&fx.state);
            // A declared LiteLLM proxy needs no local binary: launchable anywhere.
            state.config.write().await.agents.lite_llm.base_url = Some("http://127.0.0.1:9".into());

            let choice = StepAgentOverride {
                agent: AgentType::LiteLlm,
                model: Some("m-1".into()),
                reasoning_effort: None,
            };
            let switched = crate::api::workflows::switch_quota_agent_inner(
                &state,
                paused.id.clone(),
                choice.clone(),
            )
            .await
            .unwrap();
            assert_eq!(switched.step_name, "analyse");
            let run = stored(&state, "run-recheck-pinned-switch").await;
            let stored_choice = crate::workflows::step_agents::from_run(&run)
                .and_then(|choices| choices.get("analyse").cloned());
            assert_eq!(stored_choice, Some(choice));

            let probe = StubProbe::new(Some(false));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;
            assert_eq!(probe.asked(), vec![AgentType::LiteLlm]);
            assert_eq!(probe.models(), vec![Some("m-1".to_string())]);
        },
    );
}

/// A run started before pinning has no revision of its own: it runs, and is
/// re-checked on, the workflow as saved.
#[test]
fn a_run_without_a_pin_is_rechecked_on_the_saved_workflow() {
    alone(
        "a_run_without_a_pin_is_rechecked_on_the_saved_workflow",
        || async {
            let fx = fixture("recheck-unpinned", &session_limit(), 1, THREE_DAYS).await;
            let paused = run_until_paused(&fx, "run-recheck-unpinned").await;
            let t0 = wake_of(&paused) - Duration::hours(3);
            let purged = fx
                .state
                .db
                .with_conn(|conn| crate::db::workflow_run_pins::purge(conn, "run-recheck-unpinned"))
                .await
                .unwrap();
            assert!(purged > 0, "the run had a pin");
            save_analyse_on(&fx, AgentType::Codex, None).await;
            let state = restarted(&fx.state);

            let probe = StubProbe::new(Some(false));
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            rechecker.recheck_due(&state, t0).await;
            rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;
            assert_eq!(probe.asked(), vec![AgentType::Codex]);
        },
    );
}

/// KT-2048 — answers the CLI default (no model) and refuses every named model,
/// as the provider did for Fable while the default model still answered.
struct CliDefaultOnlyProbe {
    asked: Mutex<Vec<Option<String>>>,
}

#[async_trait::async_trait]
impl QuotaProbe for CliDefaultOnlyProbe {
    async fn quota_is_back(
        &self,
        _agent: &AgentType,
        _project_path: &str,
        _tokens: &crate::models::TokensConfig,
        _full_access: bool,
        model: Option<&str>,
        _registered: crate::agents::runner::RegisteredProjects,
    ) -> Option<bool> {
        self.asked.lock().unwrap().push(model.map(str::to_string));
        Some(model.is_none())
    }
}

/// KT-2048 DoD 4 — the CLI default answers, the waiting step's own model
/// refuses: the run stays WaitingQuota and its step is not relaunched.
#[test]
fn a_run_waiting_on_a_refused_model_is_not_released_by_the_cli_default() {
    alone(
        "a_run_waiting_on_a_refused_model_is_not_released_by_the_cli_default",
        || async {
            const FABLE: &str = "claude-fable-5-2[1m]";
            const FABLE_LIMIT: &str = "[Agent provider error] You've hit your Fable limit · resets Nov 28 at 8pm (Europe/Paris). Switch to another model, or manage usage credits at https://claude.ai/admin-settings/usage, to continue. (HTTP 429; terminal_reason=api_error)";
            let mut fx = fixture("recheck-fable", FABLE_LIMIT, 1, THREE_DAYS).await;
            fx.workflow.steps[1].agent_settings = Some(crate::models::AgentSettings {
                model: Some(FABLE.into()),
                ..Default::default()
            });
            let parked = run_until_paused(&fx, "run-recheck-fable").await;
            assert_eq!(parked.status, RunStatus::WaitingQuota);
            let state = restarted(&fx.state);

            let probe = Arc::new(CliDefaultOnlyProbe {
                asked: Mutex::new(Vec::new()),
            });
            let rechecker = QuotaRechecker::new(probe.clone(), Duration::minutes(20));
            let t0 = Utc::now();
            rechecker.recheck_due(&state, t0).await;
            let resumed = rechecker
                .recheck_due(&state, t0 + Duration::minutes(21))
                .await;

            assert!(
                resumed.is_empty(),
                "the refused model keeps the run waiting"
            );
            assert_eq!(
                *probe.asked.lock().unwrap(),
                vec![Some(FABLE.to_string())],
                "asked on the step's model, never on the CLI default"
            );
            let still = stored(&state, "run-recheck-fable").await;
            assert_eq!(still.status, RunStatus::WaitingQuota);
            assert_eq!(
                fx.prompt_markers(),
                vec!["prepare", "analyse"],
                "no relaunch"
            );
        },
    );
}

#[tokio::test]
async fn quota_agent_switch_preserves_a_waiting_run_when_the_step_requires_a_room() {
    let fx = fixture("recheck-room", &session_limit(), 1, THREE_DAYS).await;
    let id = "run-recheck-room";
    run_until_paused(&fx, id).await;
    let state = restarted(&fx.state);
    let mut saved = fx.workflow.clone();
    saved.steps[1].room_id = Some("room".into());
    let saved_agent = saved.steps[1].agent.clone();
    state
        .db
        .with_conn(move |conn| {
            crate::db::workflow_run_pins::purge(conn, id)?;
            crate::db::workflows::update_workflow(conn, &saved)
        })
        .await
        .unwrap();
    let requirements = crate::api::workflows::quota_agent_requirements(
        axum::extract::State(state.clone()),
        axum::extract::Path(id.into()),
    )
    .await
    .0
    .data
    .unwrap();
    assert!(requirements.requires_room);
    assert_eq!(requirements.current, saved_agent);
    let before = stored(&state, id).await;
    let error = crate::api::workflows::switch_quota_agent_inner(
        &state,
        id.into(),
        StepAgentOverride {
            agent: AgentType::OpenCode,
            model: None,
            reasoning_effort: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("room_id") && error.contains("OpenCode"),
        "{error}"
    );
    let after = stored(&state, id).await;
    assert_eq!(
        serde_json::to_value(after).unwrap(),
        serde_json::to_value(before).unwrap()
    );
    assert_eq!(fx.prompt_markers(), vec!["prepare", "analyse"]);
}

#[tokio::test]
async fn switching_the_agent_is_refused_unless_the_run_is_paused_on_a_quota_and_the_agent_is_valid()
{
    let fx = fixture("recheck-refuse", &session_limit(), 1, THREE_DAYS).await;
    let paused = run_until_paused(&fx, "run-recheck-refuse").await;
    let state = restarted(&fx.state);

    // A named HTTP connection is chosen in the workflow, never by this switch.
    let custom = StepAgentOverride {
        agent: AgentType::Custom,
        model: None,
        reasoning_effort: None,
    };
    let refused =
        crate::api::workflows::switch_quota_agent_inner(&state, paused.id.clone(), custom)
            .await
            .unwrap_err();
    assert!(refused.contains("named HTTP connection"), "{refused}");

    let missing = crate::api::workflows::switch_quota_agent_inner(
        &state,
        "nope".into(),
        StepAgentOverride {
            agent: AgentType::Codex,
            model: None,
            reasoning_effort: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(missing, "Run not found");

    // A run that is not waiting on a quota cannot switch.
    let id = paused.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE workflow_runs SET status = 'Success' WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let not_waiting = crate::api::workflows::switch_quota_agent_inner(
        &state,
        paused.id.clone(),
        StepAgentOverride {
            agent: AgentType::Codex,
            model: None,
            reasoning_effort: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        not_waiting.contains("paused on a provider quota"),
        "{not_waiting}"
    );
}
