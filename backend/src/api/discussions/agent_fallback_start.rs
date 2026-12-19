//! KT-1518 — a NEW turn of a room whose agent is on cooldown.
//!
//! The provider of that agent refused a turn a moment ago, so a launch on it
//! would only be refused again: the turn starts on the agent's fallback. Once
//! the cooldown has passed the room's own agent is used again with nothing to
//! undo — an expired cooldown is simply not read. KT-2506 — a cooldown lasts
//! until the announced reset, days away at times: before the turn leaves, the
//! provider is asked, as for a workflow step.

use chrono::Utc;
use rusqlite::params;

use super::agent_fallback::system_notice;
use crate::core::agent_fallback::{self as fallback, Pin, Trigger, TurnNeeds};
use crate::db::agent_dispatch::AgentDispatchJob;
use crate::models::{AgentType, FallbackMode, ModelTier};
use crate::workflows::quota_wait::{AgentQuotaProbe, QuotaProbe};
use crate::AppState;

/// KT-2048 — the model a room turn of `agent` runs on, `""` for the CLI default.
/// The room's own model belongs to the room's own agent only: a turn moved to
/// another agent runs on that agent's tier model.
pub(super) fn room_turn_model(
    agent: &AgentType,
    room_agent: &AgentType,
    room_model: Option<&str>,
    tier: ModelTier,
    tiers: &crate::models::ModelTiersConfig,
) -> String {
    let model = (agent == room_agent).then_some(room_model).flatten();
    crate::agents::runner::effective_model_flag(model, agent, tier, Some(tiers)).unwrap_or_default()
}

/// The job to run: `job` itself, or — its agent overridden and pinned — the
/// same turn moved to the fallback. Task workers are not moved here: their
/// launch already refuses a provider with an open quota escalation.
pub async fn start_on_fallback(state: &AppState, job: AgentDispatchJob) -> AgentDispatchJob {
    start_on_fallback_among(state, &AgentQuotaProbe, job, None).await
}

/// [`start_on_fallback`] with the provider probe and the usable agents given.
pub async fn start_on_fallback_among(
    state: &AppState,
    probe: &dyn QuotaProbe,
    job: AgentDispatchJob,
    usable: Option<Vec<AgentType>>,
) -> AgentDispatchJob {
    // Cheap exit first: a start with no cooldown anywhere, agent-wide or on a
    // model, costs one read.
    let now = Utc::now();
    let any_cooldown = state
        .db
        .with_read_conn(move |conn| fallback::any_cooldown_running(conn, now))
        .await
        .unwrap_or(false);
    if !any_cooldown || job.connection_id.is_some() {
        return job;
    }
    let agents = state.config.read().await.agents.clone();
    let lookup = job.clone();
    let read = state
        .db
        .with_read_conn(move |conn| {
            if crate::db::orchestration::get_execution_for_dispatch(conn, &lookup.id)?.is_some()
                || fallback::get_pin(conn, &lookup.id)?.is_some()
            {
                return Ok(None);
            }
            let Some(discussion) =
                crate::db::discussions::get_discussion(conn, &lookup.discussion_id)?
            else {
                return Ok(None);
            };
            let targets =
                crate::db::discussions::list_message_targets(conn, &lookup.trigger_message_id)?;
            let chars: usize = discussion
                .messages
                .iter()
                .map(|message| message.content.chars().count())
                .sum();
            let chain_override = fallback::get_discussion_override(conn, &lookup.discussion_id)?;
            // Where a provider probe runs: the room's project, if any.
            let project_path = match discussion.project_id.as_deref() {
                Some(project_id) => crate::db::projects::get_project(conn, project_id)?
                    .map(|project| project.path)
                    .unwrap_or_default(),
                None => String::new(),
            };
            Ok(Some((
                discussion,
                targets,
                chars,
                chain_override,
                project_path,
            )))
        })
        .await
        .ok()
        .flatten();
    let Some((discussion, targets, chars, chain_override, project_path)) = read else {
        return job;
    };
    let agent = job
        .agent_override
        .clone()
        .unwrap_or_else(|| discussion.agent.clone());
    let tier = super::runtime::dispatch_target_tier(&targets, job.agent_override.as_ref(), None)
        .unwrap_or(discussion.tier);
    // KT-2012 — the model this agent was asked to run: the discussion's exact
    // model only for its own agent, never for a mention or a participant.
    let from_model =
        super::agent_fallback::failing_turn_model(&discussion, &agent, &job, &targets, None);
    // KT-2048 — the cooldown read is the one of the model this turn runs on.
    let turn_model = room_turn_model(
        &agent,
        &discussion.agent,
        from_model.as_deref(),
        tier,
        &agents.model_tiers,
    );
    let mode = FallbackMode::from_tier(tier);
    let chain = fallback::effective_chain(
        &agents,
        &agent,
        mode,
        fallback::override_for(chain_override.as_deref(), mode),
    );
    if agent == AgentType::Custom || chain.is_empty() {
        return job;
    }
    // Another agent's or model's cooldown does not hold this turn: no costly
    // detection of the usable agents for it.
    let cooling = {
        let (agent, model) = (agent.clone(), turn_model.clone());
        state
            .db
            .with_read_conn(move |conn| fallback::active_cooldown_for(conn, &agent, &model, now))
            .await
            .ok()
            .flatten()
            .is_some()
    };
    if !cooling {
        return job;
    }
    let needs = TurnNeeds {
        long_context: chars > fallback::LONG_CONTEXT_CHARS,
        ..Default::default()
    };
    let from = agent.clone();
    let usable = match usable {
        Some(usable) => usable,
        None => crate::api::orchestration::available_agent_types_for_state(state).await,
    };
    let (config, scoped) = (agents.clone(), turn_model.clone());
    let preferred = state
        .db
        .with_read_conn(move |conn| {
            fallback::preferred_start_for(
                conn, &config, &chain, &from, &scoped, &usable, &needs, now,
            )
        })
        .await
        .ok()
        .flatten();
    let Some((link, cooldown)) = preferred else {
        return job;
    };
    // KT-2506 — the turn would leave its agent: the provider is asked first, on
    // the model the turn runs, with the workflow steps' probe (KT-2048). An
    // answer clears the cooldown and the turn runs on its own agent.
    if crate::workflows::agent_fallback_step::probe_cooled_agent(
        state,
        probe,
        &agents,
        &agent,
        &turn_model,
        &project_path,
        crate::db::trust::TrustOrigin::room(&job.discussion_id),
        now,
    )
    .await
    {
        tracing::info!(dispatch_job_id = %job.id, "the provider answers again: the turn stays on its agent");
        return job;
    }
    let trigger = Trigger::from_code(&cooldown.reason).unwrap_or(Trigger::QuotaExhausted);
    let notice = fallback::notice(
        &agent,
        from_model.as_deref(),
        trigger,
        Some(cooldown.until),
        &link,
        tier,
    );
    let message = system_notice(notice.clone(), &link.agent, tier, &job.trigger_message_id);
    let pin = Pin {
        from_agent: agent,
        to_agent: link.agent.clone(),
        model: link.model.clone(),
        tier,
        hops: 1,
    };
    let Ok(agent_json) = serde_json::to_string(&link.agent) else {
        return job;
    };
    let id = job.id.clone();
    let discussion_id = job.discussion_id.clone();
    let moved = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let changed = transaction.execute(
                "UPDATE agent_dispatch_jobs SET agent_override_json = ?2
                 WHERE id = ?1 AND status = 'Running'",
                params![id, agent_json],
            )?;
            anyhow::ensure!(changed > 0, "dispatch is no longer running");
            fallback::set_pin(&transaction, &id, &pin, trigger)?;
            crate::db::discussions::insert_message(&transaction, &discussion_id, &message)?;
            transaction.commit()?;
            Ok(())
        })
        .await;
    match moved {
        Ok(()) => {
            tracing::info!(dispatch_job_id = %job.id, "{notice}");
            AgentDispatchJob {
                agent_override: Some(link.agent),
                ..job
            }
        }
        Err(error) => {
            tracing::warn!(dispatch_job_id = %job.id, "agent fallback could not move a new turn: {error}");
            job
        }
    }
}
