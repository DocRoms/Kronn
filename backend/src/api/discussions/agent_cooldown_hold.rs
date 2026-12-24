//! KT-2056 — a room's agent whose provider refused a turn, with no fallback to
//! take over: no call is made to that provider before the announced reset (or
//! the re-try window), and the room is told once instead of at every message.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};

use super::start_refusal::{agent_on_hold_card, record_refusal_card, RefusedStart};
use crate::core::agent_fallback::{self as fallback, Trigger};
use crate::db::agent_dispatch::AgentDispatchJob;
use crate::models::{AgentType, Discussion, ModelTier};
use crate::AppState;

/// A refusal that lasts longer than the turn. An outage has its own retries.
fn holds(trigger: Trigger) -> bool {
    matches!(
        trigger,
        Trigger::RateLimit | Trigger::QuotaExhausted | Trigger::NotAuthenticated
    )
}

/// Who a room turn runs on. `None`: a task worker, a batch child or a turn
/// already moved to a fallback, which have their own rules.
struct RoomTurn {
    agent: AgentType,
    name: String,
    model: Option<String>,
    tier: ModelTier,
    language: String,
    from_human: bool,
    scopes: Vec<String>,
}

fn room_turn(
    conn: &Connection,
    job: &AgentDispatchJob,
    tiers: &crate::models::ModelTiersConfig,
) -> anyhow::Result<Option<RoomTurn>> {
    if job.group_id.is_some()
        || crate::db::orchestration::get_execution_for_dispatch(conn, &job.id)?.is_some()
        || fallback::get_pin(conn, &job.id)?.is_some()
    {
        return Ok(None);
    }
    let Some(discussion) = crate::db::discussions::get_discussion(conn, &job.discussion_id)? else {
        return Ok(None);
    };
    let targets = crate::db::discussions::list_message_targets(conn, &job.trigger_message_id)?;
    let (agent, model, tier) = super::runtime::refused_turn(&discussion, job, &targets, None);
    let (name, scopes) = match job_connection(&discussion, job, &agent) {
        Some(id) => {
            let name: Option<String> = conn
                .query_row(
                    "SELECT display_name FROM external_api_connections WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            (
                name,
                vec![crate::db::external_api_connections::cooldown_scope(id)],
            )
        }
        // With no connection to name, a `Custom` agent has no account to hold.
        None if agent == AgentType::Custom => return Ok(None),
        None => {
            let turn_model = super::agent_fallback_start::room_turn_model(
                &agent,
                &discussion.agent,
                model.as_deref(),
                tier,
                tiers,
            );
            (None, vec![String::new(), turn_model])
        }
    };
    let from_human: bool = conn
        .query_row(
            "SELECT role = 'User' FROM messages WHERE id = ?1",
            [&job.trigger_message_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    Ok(Some(RoomTurn {
        name: name.unwrap_or_else(|| fallback::display_name(&agent).to_string()),
        agent,
        model,
        tier,
        language: discussion.language,
        from_human,
        scopes,
    }))
}

fn job_connection<'a>(
    discussion: &'a Discussion,
    job: &'a AgentDispatchJob,
    agent: &AgentType,
) -> Option<&'a str> {
    job.connection_id.as_deref().or_else(|| {
        (*agent == discussion.agent)
            .then_some(discussion.connection_id.as_deref())
            .flatten()
    })
}

/// The refusal in force for this turn: until when, why, and since when.
type Refusal = (DateTime<Utc>, Trigger, DateTime<Utc>);

fn refusal_in_force(
    conn: &Connection,
    turn: &RoomTurn,
    now: DateTime<Utc>,
) -> anyhow::Result<Option<Refusal>> {
    let mut longest: Option<Refusal> = None;
    for scope in &turn.scopes {
        let refusal = fallback::cooldown_row(conn, &turn.agent, scope)?
            .filter(|(until, trigger, _)| *until > now && holds(*trigger));
        if refusal.map(|row| row.0) > longest.map(|row| row.0) {
            longest = refusal;
        }
    }
    Ok(longest)
}

/// Records the refusal of a turn nothing takes over. A turn with a fallback
/// chain had it recorded by its plan, with the same scopes and window.
pub(super) async fn record_refusal(
    state: &AppState,
    job: &AgentDispatchJob,
    trigger: Trigger,
    response: &str,
) {
    if !holds(trigger) {
        return;
    }
    let tiers = state.config.read().await.agents.model_tiers.clone();
    let one_model = fallback::is_model_refusal(response);
    let now = Utc::now();
    let announced = fallback::announced_reset(response, now);
    let job = job.clone();
    let recorded = state
        .db
        .with_conn(move |conn| {
            let Some(turn) = room_turn(conn, &job, &tiers)? else {
                return Ok(());
            };
            // Agent-wide, unless the provider refused this model only.
            let scope = match turn.scopes.as_slice() {
                [_, model] if one_model => model,
                [first, ..] => first,
                [] => return Ok(()),
            };
            fallback::set_scoped_cooldown(conn, &turn.agent, scope, trigger, announced, now)?;
            Ok(())
        })
        .await;
    if let Err(error) = recorded {
        tracing::warn!("the provider's refusal could not be recorded: {error}");
    }
}

/// Holds a turn whose provider refused the last one and is not due yet: `true`
/// when it was settled without a call. The room's Retry always goes through,
/// and so does a person after a login Kronn cannot see.
pub(super) async fn hold_refused_turn(state: &AppState, job: &AgentDispatchJob) -> bool {
    if job.dedupe_key.starts_with("retry:") {
        return false;
    }
    let now = Utc::now();
    let tiers = state.config.read().await.agents.model_tiers.clone();
    let lookup = job.clone();
    let held = state
        .db
        .with_read_conn(move |conn| {
            if !fallback::any_cooldown_running(conn, now)? {
                return Ok(None);
            }
            let Some(turn) = room_turn(conn, &lookup, &tiers)? else {
                return Ok(None);
            };
            let Some((until, trigger, since)) = refusal_in_force(conn, &turn, now)? else {
                return Ok(None);
            };
            if turn.from_human && trigger == Trigger::NotAuthenticated {
                return Ok(None);
            }
            let told = !turn.from_human && already_told(conn, &lookup, &turn.agent, since)?;
            Ok(Some((turn, until, trigger, told)))
        })
        .await;
    let (turn, until, trigger, told) = match held {
        Ok(Some(held)) => held,
        Ok(None) => return false,
        Err(error) => {
            tracing::warn!(dispatch_job_id = %job.id, "agent cooldown could not be read: {error}");
            return false;
        }
    };
    let error = format!(
        "{}: {} is held until {}",
        trigger.code(),
        turn.name,
        until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    );
    if !super::runtime::settle_held_dispatch(state, job, &error, trigger.code()).await {
        return false;
    }
    tracing::info!(dispatch_job_id = %job.id, "{error}: no call was made");
    if !told {
        let content = agent_on_hold_card(
            &turn.language,
            &turn.name,
            trigger,
            until,
            &error,
            turn.tier,
            &job.id,
        );
        record_refusal_card(
            state,
            RefusedStart {
                discussion_id: &job.discussion_id,
                agent_type: &turn.agent,
                model: turn.model,
                tier: turn.tier,
                dispatch_id: Some(&job.id),
                tracked_dispatch: true,
                reply_to: Some(job.trigger_message_id.clone()),
            },
            content,
        )
        .await;
    }
    state.agent_dispatch_notify.notify_waiters();
    true
}

/// Whether the room already shows a card of this agent for this refusal.
fn already_told(
    conn: &Connection,
    job: &AgentDispatchJob,
    agent: &AgentType,
    since: DateTime<Utc>,
) -> anyhow::Result<bool> {
    let stamps = conn
        .prepare(
            "SELECT timestamp FROM messages
             WHERE discussion_id = ?1 AND role = 'System' AND agent_type = ?2
               AND content LIKE '[kronn:agent-error]%'
             ORDER BY sort_order DESC LIMIT 1",
        )?
        .query_map(
            rusqlite::params![job.discussion_id, format!("{agent:?}")],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(stamps.iter().any(|stamp| {
        DateTime::parse_from_rfc3339(stamp).is_ok_and(|at| at.with_timezone(&Utc) >= since)
    }))
}

/// The provider answered a turn started after its refusal: nothing is held on
/// the strength of that refusal any more.
pub(super) async fn forget_refusal_after_success(state: &AppState, job: &AgentDispatchJob) {
    let now = Utc::now();
    let any = state
        .db
        .with_read_conn(move |conn| fallback::any_cooldown_running(conn, now))
        .await
        .unwrap_or(false);
    if !any {
        return;
    }
    let tiers = state.config.read().await.agents.model_tiers.clone();
    let job = job.clone();
    let cleared = state
        .db
        .with_conn(move |conn| {
            let Some(turn) = room_turn(conn, &job, &tiers)? else {
                return Ok(());
            };
            for scope in &turn.scopes {
                let older = fallback::cooldown_row(conn, &turn.agent, scope)?
                    .is_some_and(|(_, _, since)| since < job.created_at);
                if older {
                    fallback::clear_model_cooldown(conn, &turn.agent, scope)?;
                }
            }
            Ok(())
        })
        .await;
    if let Err(error) = cleared {
        tracing::warn!("agent cooldown could not be cleared: {error}");
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_cooldown_hold_tests.rs"]
mod tests;
