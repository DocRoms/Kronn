//! KT-811 — an Agent step refused for a provider quota or session limit waits
//! for the announced reset instead of failing the run.
//!
//! The step and the run go to `WaitingQuota`; the workflow engine tick wakes
//! the run once its `wake_at` is due and continues it at that same step through
//! the ordinary resume path. Without a trustworthy reset the run is parked
//! until a human resumes it. The state lives on the run row, so it survives a
//! backend restart.
//!
//! A sub-workflow child (foreach item or single, at any depth) waits the same
//! way, but its parent mirrors the wait and owns the wake-up: resuming the
//! parent reclaims the child at its step. A batch whose children were all
//! refused makes its own step wait, like an Agent step.

use chrono::{DateTime, Duration, Utc};

use crate::models::{QuotaParkReason, QuotaWait, Workflow, WorkflowRun};
use crate::AppState;

/// Consecutive quota refusals of one step, persisted across wake-ups.
pub const QUOTA_ATTEMPTS_STATE_KEY: &str = "__kronn.quota_attempts";

/// A reset announced to the minute can still be refused for a few seconds.
const RESET_MARGIN: Duration = Duration::minutes(2);
/// Wake-ups the engine attempts on its own before handing the run to a human.
pub const MAX_AUTOMATIC_WAKES: u32 = 4;
/// Set by a parent on a child it can resume after a quota wait.
pub const PARENT_RESUMES_KEY: &str = "__subwf_quota_resumable__";

/// Whether a quota refusal in `run` may wait instead of failing: a top-level
/// linear run, or a child whose parent marked it as resumable.
pub fn can_wait(run: &WorkflowRun) -> bool {
    match run.parent_run_id {
        None => run.run_type == "linear",
        Some(_) => {
            run.run_type == "subworkflow"
                && run
                    .trigger_context
                    .as_ref()
                    .and_then(|ctx| ctx.get(PARENT_RESUMES_KEY))
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
        }
    }
}

/// The parent's copy of a child's planned wait, under its own identity: the
/// child decided when to wake, the parent's claim names the parent's wait.
pub fn mirror_child_wait(child: QuotaWait) -> QuotaWait {
    QuotaWait {
        id: Some(uuid::Uuid::new_v4().to_string()),
        ..child
    }
}

fn mirrored_child_key(step_name: &str) -> String {
    format!("__kronn.quota_mirrored_child.{step_name}")
}

/// Records which child, and which of its waits, a sub-workflow step mirrored,
/// again each time the child parks. A foreach resume only trusts the wait it
/// mirrored; a single step follows the child run whichever wait it is on.
pub fn remember_mirrored_child(
    run_state: &mut std::collections::HashMap<String, String>,
    step_name: &str,
    child_run_id: Option<&str>,
    child_wait_id: Option<&str>,
) {
    run_state.insert(
        mirrored_child_key(step_name),
        serde_json::json!({ "v": 1, "child_run_id": child_run_id, "wait_id": child_wait_id })
            .to_string(),
    );
}

pub fn forget_mirrored_child(
    run_state: &mut std::collections::HashMap<String, String>,
    step_name: &str,
) {
    run_state.remove(&mirrored_child_key(step_name));
}

/// The child run and wait id a foreach step mirrored, if it is resuming one.
pub fn mirrored_child(
    run_state: &std::collections::HashMap<String, String>,
    step_name: &str,
) -> Option<(String, Option<String>)> {
    let doc: serde_json::Value =
        serde_json::from_str(run_state.get(&mirrored_child_key(step_name))?).ok()?;
    let child = doc.get("child_run_id")?.as_str()?.to_string();
    let wait = doc
        .get("wait_id")
        .and_then(serde_json::Value::as_str)
        .map(String::from);
    Some((child, wait))
}

pub use crate::core::quota_text::{announced_reset, classify, is_quota_refusal};

/// Floor between two wake-ups of the same step: a provider that refuses again
/// right after its announced reset must not drive an immediate retry loop.
fn backoff_floor(attempt: u32) -> Duration {
    Duration::minutes(5 * (1_i64 << attempt.saturating_sub(1).min(6)))
}

/// Decides how the quota-refused step waits and records the attempt on the run.
/// The provider wait is paused time, so it does not consume the workflow's
/// active-execution timeout.
pub fn plan_wait(
    run_state: &mut std::collections::HashMap<String, String>,
    step_name: &str,
    classified: QuotaWait,
    now: DateTime<Utc>,
) -> QuotaWait {
    let attempt = previous_attempts(run_state, step_name) + 1;
    run_state.insert(
        QUOTA_ATTEMPTS_STATE_KEY.to_string(),
        serde_json::json!({ "v": 1, "step": step_name, "attempts": attempt }).to_string(),
    );
    let mut wait = QuotaWait {
        id: Some(uuid::Uuid::new_v4().to_string()),
        attempt,
        ..classified
    };
    let Some(reset_at) = wait.reset_at else {
        wait.parked = Some(QuotaParkReason::NoResetTime);
        return wait;
    };
    if attempt > MAX_AUTOMATIC_WAKES {
        wait.parked = Some(QuotaParkReason::TooManyAttempts);
        return wait;
    }
    let wake_at = (reset_at + RESET_MARGIN).max(now + backoff_floor(attempt));
    wait.wake_at = Some(wake_at);
    wait
}

fn previous_attempts(run_state: &std::collections::HashMap<String, String>, step: &str) -> u32 {
    run_state
        .get(QUOTA_ATTEMPTS_STATE_KEY)
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .filter(|doc| doc.get("step").and_then(serde_json::Value::as_str) == Some(step))
        .and_then(|doc| doc.get("attempts").and_then(serde_json::Value::as_u64))
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0)
}

pub use crate::db::workflows::pending_wait;

/// Parks the wait `run` was read with, so it stops being polled and shows why.
/// Compare-and-set on that same wait: a run resumed, cancelled or waiting
/// again since the read is left untouched. Returns whether it parked.
pub async fn park(
    state: &AppState,
    run: &WorkflowRun,
    reason: QuotaParkReason,
    detail: String,
) -> bool {
    let Some(step_index) = run.step_results.len().checked_sub(1) else {
        return false;
    };
    let wait_id = pending_wait(run).and_then(|wait| wait.id.clone());
    let run_id = run.id.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::park_quota_wait(
                conn,
                &run_id,
                step_index,
                wait_id.as_deref(),
                reason,
                &detail,
            )
        })
        .await
    {
        Ok(parked) => parked,
        Err(error) => {
            tracing::warn!(run_id = %run.id, "could not park a quota-waiting run: {error}");
            false
        }
    }
}

/// One engine pass: resume every `WaitingQuota` run whose wake-up is due.
/// Returns the ids it resumed.
pub async fn wake_due_runs(state: &AppState, now: DateTime<Utc>) -> Vec<String> {
    let runs = match state
        .db
        .with_conn(crate::db::workflows::list_quota_waiting_runs)
        .await
    {
        Ok(runs) => runs,
        Err(error) => {
            tracing::warn!("quota-waiting run scan failed: {error}");
            return Vec::new();
        }
    };
    let mut resumed = Vec::new();
    for mut run in runs {
        // A child is resumed by its parent; alone, it can only be orphaned.
        if run.parent_run_id.is_some() {
            fail_if_orphaned(state, &run).await;
            continue;
        }
        reschedule_after_deadline(state, &mut run, now).await;
        let due = pending_wait(&run)
            .and_then(|wait| wait.wake_at)
            .is_some_and(|wake_at| wake_at <= now);
        if !due {
            continue;
        }
        let workflow_id = run.workflow_id.clone();
        let workflow = match state
            .db
            .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &workflow_id))
            .await
        {
            Ok(Some(workflow)) => workflow,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(run_id = %run.id, "quota wake-up skipped: {error}");
                continue;
            }
        };
        if let Some(id) = wake_one(state, workflow, run).await {
            resumed.push(id);
        }
    }
    resumed
}

/// How old a legacy `AfterDeadline` park's reset may be and still wake on its own.
const LEGACY_PARK_MAX_AGE: chrono::Duration = chrono::Duration::hours(24);

/// A wait parked `AfterDeadline` by an engine that counted the pause against
/// the timeout has no wake; its reset now schedules one like any other.
/// A park whose reset is older than [`LEGACY_PARK_MAX_AGE`] stays for a human:
/// the run was left alone long enough that its repository may have moved on.
async fn reschedule_after_deadline(state: &AppState, run: &mut WorkflowRun, now: DateTime<Utc>) {
    let Some(wait) = pending_wait(run) else {
        return;
    };
    if wait.parked != Some(QuotaParkReason::AfterDeadline) || wait.wake_at.is_some() {
        return;
    }
    let Some(reset_at) = wait.reset_at else {
        return;
    };
    if now - reset_at > LEGACY_PARK_MAX_AGE {
        return;
    }
    let wake_at = reset_at + RESET_MARGIN;
    let wait_id = wait.id.clone();
    let run_id = run.id.clone();
    let step_index = run.step_results.len() - 1;
    let rescheduled = state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::reschedule_after_deadline_wait(
                conn,
                &run_id,
                step_index,
                wait_id.as_deref(),
                wake_at,
            )
        })
        .await;
    match rescheduled {
        Ok(true) => {
            if let Some(wait) = run
                .step_results
                .last_mut()
                .and_then(|step| step.quota_wait.as_mut())
            {
                wait.wake_at = Some(wake_at);
                wait.parked = None;
                wait.detail = None;
            }
        }
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(run_id = %run.id, "could not reschedule a parked quota wait: {error}");
        }
    }
}

/// Fails a waiting child whose parent can no longer resume it, so the child
/// does not hold its workflow's concurrency slot forever.
async fn fail_if_orphaned(state: &AppState, run: &WorkflowRun) {
    let Some(step_index) = run.step_results.len().checked_sub(1) else {
        return;
    };
    let wait_id = pending_wait(run).and_then(|wait| wait.id.clone());
    let run_id = run.id.clone();
    match state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::fail_orphaned_quota_wait(
                conn,
                &run_id,
                step_index,
                wait_id.as_deref(),
            )
        })
        .await
    {
        Ok(true) => {
            tracing::info!(run_id = %run.id, "quota-waiting child failed: its parent run ended")
        }
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(run_id = %run.id, "orphan check of a quota-waiting child failed: {error}")
        }
    }
}

async fn wake_one(state: &AppState, workflow: Workflow, mut run: WorkflowRun) -> Option<String> {
    // A disabled workflow resumes only at a human's request (KT-1037).
    if !workflow.enabled {
        park(
            state,
            &run,
            QuotaParkReason::NotResumable,
            "the workflow is disabled".into(),
        )
        .await;
        return None;
    }
    if let Err(error) = super::runner::check_resume_preconditions(&mut run, false) {
        park(
            state,
            &run,
            QuotaParkReason::NotResumable,
            error.to_string(),
        )
        .await;
        return None;
    }
    match super::runner::try_claim_interrupted_run_row(state, &mut run, None).await {
        Ok(Ok(())) => {}
        // The concurrency limit refused it: the next tick tries again.
        Ok(Err(reason)) => {
            tracing::info!(run_id = %run.id, "quota wake-up deferred: {reason}");
            return None;
        }
        // Cancelled or claimed by a manual resume meanwhile.
        Err(error) => {
            tracing::info!(run_id = %run.id, "quota wake-up skipped: {error}");
            return None;
        }
    }
    tracing::info!(run_id = %run.id, "resuming a run after its provider quota reset");
    let id = run.id.clone();
    super::runner::spawn_claimed_resume(state.clone(), workflow, run);
    Some(id)
}

/// The Agent step a `WaitingQuota` run is really parked on (KT-1657). A
/// sub-workflow step mirrors its child's wait, so the step that holds the
/// provider refusal sits in a run further down.
pub struct WaitingLeaf {
    /// The run owning the Agent step.
    pub run: WorkflowRun,
    /// The revision it executes (its pin, else the saved workflow), without
    /// the run's own agent choices.
    pub workflow: Workflow,
    /// The refused step, with the run's agent choices applied.
    pub step: crate::models::WorkflowStep,
}

/// Deepest chain of mirrored waits followed; the engine nests no deeper.
const MAX_LEAF_DEPTH: usize = 8;

pub fn waiting_leaf(
    conn: &rusqlite::Connection,
    mut run: WorkflowRun,
) -> anyhow::Result<WaitingLeaf> {
    for _ in 0..MAX_LEAF_DEPTH {
        if pending_wait(&run).is_none() {
            anyhow::bail!("run {} is not waiting on a provider quota", run.id);
        }
        // A resume runs the pinned revision (KT-2517): its agents, not the ones saved since.
        let workflow = match super::run_pins::pinned_workflow(conn, &run.id)? {
            Some(pinned) => pinned,
            None => match crate::db::workflows::get_workflow(conn, &run.workflow_id)? {
                Some(saved) => saved,
                None => anyhow::bail!("workflow {} no longer exists", run.workflow_id),
            },
        };
        let waiting = run
            .step_results
            .last()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("run {} has no waiting step", run.id))?;
        let Some(step) = workflow
            .steps
            .iter()
            .find(|step| step.name == waiting.step_name)
            .cloned()
        else {
            anyhow::bail!("step `{}` is no longer in the workflow", waiting.step_name);
        };
        if matches!(step.step_type, crate::models::StepType::Agent) {
            let mut applied = workflow.clone();
            super::step_agents::apply_from_run(&mut applied, &run);
            let step = applied
                .steps
                .into_iter()
                .find(|candidate| candidate.name == step.name)
                .unwrap_or(step);
            return Ok(WaitingLeaf {
                run,
                workflow,
                step,
            });
        }
        let child_id = waiting
            .child_run_id
            .clone()
            .or_else(|| mirrored_child(&run.state, &waiting.step_name).map(|(id, _)| id))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "step `{}` waits on a provider quota but is not an Agent step and has no waiting sub-workflow run",
                    waiting.step_name
                )
            })?;
        run = crate::db::workflows::get_run(conn, &child_id)?
            .ok_or_else(|| anyhow::anyhow!("sub-workflow run {child_id} no longer exists"))?;
    }
    anyhow::bail!("the quota wait is nested deeper than {MAX_LEAF_DEPTH} sub-workflows")
}

/// How often a quota-paused run asks its provider whether the quota is back,
/// instead of waiting blindly for the announced reset (KT-1657).
pub const RECHECK_INTERVAL: Duration = Duration::minutes(20);
/// Bound of one provider re-check.
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
/// The whole request of a re-check: as small as an agent call gets.
const PROBE_PROMPT: &str = "Reply with the single word: ok";

/// A cheap, bounded question to a provider: can this agent answer again?
#[async_trait::async_trait]
pub trait QuotaProbe: Send + Sync {
    /// `Some(true)`: the provider answered a minimal request. `Some(false)`:
    /// it still refuses for a quota. `None`: inconclusive (the agent could not
    /// start, timed out…), so the announced reset stays the only trigger.
    /// `model` is the model the waiting step runs (KT-2048): a provider may
    /// refuse one model while it serves another. `None` = the CLI default.
    async fn quota_is_back(
        &self,
        agent: &crate::models::AgentType,
        project_path: &str,
        tokens: &crate::models::TokensConfig,
        full_access: bool,
        model: Option<&str>,
        registered: crate::agents::runner::RegisteredProjects,
    ) -> Option<bool>;
}

/// The real probe: one minimal prompt through the agent's own launch path.
pub struct AgentQuotaProbe;

#[async_trait::async_trait]
impl QuotaProbe for AgentQuotaProbe {
    async fn quota_is_back(
        &self,
        agent: &crate::models::AgentType,
        project_path: &str,
        tokens: &crate::models::TokensConfig,
        full_access: bool,
        model: Option<&str>,
        registered: crate::agents::runner::RegisteredProjects,
    ) -> Option<bool> {
        let attempt = async {
            // A native runtime is held as its step is (KT-2451: OpenCode only at Full).
            let access = crate::core::access_launch::native_step_access(agent, full_access);
            let process = crate::agents::runner::start_agent_with_config(
                crate::agents::runner::AgentStartConfig {
                    full_access,
                    access: access.as_ref(),
                    model_override: model,
                    ..crate::agents::runner::AgentStartConfig::new(
                        agent,
                        project_path,
                        PROBE_PROMPT,
                        tokens,
                        registered,
                    )
                },
            )
            .await?;
            super::steps::drive_agent_to_output(
                process,
                None,
                None,
                PROBE_TIMEOUT,
                agent,
                "quota-recheck",
            )
            .await
            .map_err(|error| error.to_string())
        };
        match tokio::time::timeout(PROBE_TIMEOUT, attempt).await {
            Ok(Ok(_)) => Some(true),
            Ok(Err(error)) => is_quota_refusal(&error).then_some(false),
            Err(_) => None,
        }
    }
}

/// Bumped when an agent's account may have changed (login, key, toggle): the
/// next engine pass re-checks every quota-paused run at once.
static RECHECK_REQUESTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Asks the engine to re-check quota-paused runs on its next pass.
pub fn request_recheck() {
    RECHECK_REQUESTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

#[derive(Default)]
struct RecheckBook {
    /// When each wait was last asked about, by `run:wait`.
    last: std::collections::HashMap<String, DateTime<Utc>>,
    seen_requests: u64,
}

/// What one [`QuotaRechecker::recheck_pass`] resumed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RecheckOutcome {
    /// Quota-paused workflow runs.
    pub runs: Vec<String>,
    /// Task executions escalated on a quota (KT-1664).
    pub executions: Vec<String>,
}

/// Re-asks the provider of every quota-paused run and quota-escalated task
/// execution, bounded by an interval.
pub struct QuotaRechecker {
    probe: std::sync::Arc<dyn QuotaProbe>,
    interval: Duration,
    book: std::sync::Mutex<RecheckBook>,
    /// KT-1518 — the agents a fallback may be handed to. `None`: the ones the
    /// host has installed and enabled; a test gives its own.
    usable: Option<Vec<crate::models::AgentType>>,
}

impl QuotaRechecker {
    pub fn new(probe: std::sync::Arc<dyn QuotaProbe>, interval: Duration) -> Self {
        let seen_requests = RECHECK_REQUESTS.load(std::sync::atomic::Ordering::Relaxed);
        Self {
            probe,
            interval,
            book: std::sync::Mutex::new(RecheckBook {
                seen_requests,
                ..Default::default()
            }),
            usable: None,
        }
    }

    /// The agents a fallback may be handed to, instead of the host's own.
    pub fn with_usable_agents(mut self, usable: Vec<crate::models::AgentType>) -> Self {
        self.usable = Some(usable);
        self
    }

    /// The agents a fallback may be handed to: the test's own, or `None` to let
    /// the chain lookup detect the host's (only once a chain exists).
    fn usable_agents(&self) -> Option<Vec<crate::models::AgentType>> {
        self.usable.clone()
    }

    pub fn production() -> Self {
        Self::new(std::sync::Arc::new(AgentQuotaProbe), RECHECK_INTERVAL)
    }

    /// One engine pass: resume every waiting run whose provider answers again
    /// before the announced reset. Returns the ids it resumed. The same pass
    /// also serves task executions ([`Self::recheck_pass`]).
    pub async fn recheck_due(&self, state: &AppState, now: DateTime<Utc>) -> Vec<String> {
        self.recheck_pass(state, now).await.runs
    }

    /// One engine pass over everything parked on a provider quota that
    /// announced no way out: the quota-paused workflow runs, then the task
    /// executions escalated on `quota_exhausted` (KT-1664). Each agent is asked
    /// at most once per pass, and its verdict serves both.
    pub async fn recheck_pass(&self, state: &AppState, now: DateTime<Utc>) -> RecheckOutcome {
        let runs = state
            .db
            .with_conn(crate::db::workflows::list_quota_waiting_runs)
            .await;
        let escalations = state
            .db
            .with_read_conn(crate::db::orchestration::executions_escalated_on_unannounced_quota)
            .await;
        if let Err(error) = &runs {
            tracing::warn!("quota re-check scan failed: {error}");
        }
        if let Err(error) = &escalations {
            tracing::warn!("quota re-check scan of task executions failed: {error}");
        }
        let scanned = runs.is_ok() && escalations.is_ok();
        let runs = runs.unwrap_or_default();
        let escalations = escalations.unwrap_or_default();
        let requested = RECHECK_REQUESTS.load(std::sync::atomic::Ordering::Relaxed);
        let forced = {
            let mut book = self.book.lock().unwrap_or_else(|e| e.into_inner());
            if scanned {
                let live: std::collections::HashSet<String> = runs
                    .iter()
                    .map(recheck_key)
                    .chain(escalations.iter().map(|e| escalation_key(&e.provider)))
                    .collect();
                book.last.retain(|key, _| live.contains(key));
            }
            let forced = book.seen_requests != requested;
            book.seen_requests = requested;
            forced
        };
        let mut verdicts: std::collections::HashMap<String, Option<bool>> = Default::default();
        let mut outcome = RecheckOutcome::default();
        for run in runs {
            // A child is resumed through its parent, which holds the same wait.
            if run.parent_run_id.is_some() {
                continue;
            }
            let Some(wait) = pending_wait(&run) else {
                continue;
            };
            // Scheduled waits and waits with no trustworthy reset only: the
            // other parks wait for a human on purpose.
            if !matches!(wait.parked, None | Some(QuotaParkReason::NoResetTime)) {
                continue;
            }
            // Due by the engine's own clock: the wake sweep resumes it.
            if wait.wake_at.is_some_and(|wake_at| wake_at <= now) {
                continue;
            }
            if !self.due(&recheck_key(&run), now, forced) {
                continue;
            }
            let probe_run = run.clone();
            let leaf = match state
                .db
                .with_conn(move |conn| waiting_leaf(conn, probe_run))
                .await
            {
                Ok(leaf) => leaf,
                Err(error) => {
                    tracing::info!(run_id = %run.id, "quota re-check skipped: {error}");
                    continue;
                }
            };
            let agent = leaf.step.agent.clone();
            let project_path = project_path_of(state, &run).await;
            // KT-2048 — the provider is asked on the model the waiting step runs.
            let model = {
                let config = state.config.read().await;
                crate::workflows::agent_fallback_step::scope_model(&leaf.step, &config.agents)
            };
            let verdict = self
                .verdict(
                    state,
                    &mut verdicts,
                    &agent,
                    &project_path,
                    &model,
                    Some(&run.id),
                )
                .await;
            if verdict != Some(true) {
                // KT-1518 — the provider still refuses: the step's fallback chain
                // is the alternative to waiting. The step moves to the next link
                // like an owner's "switch agent" would, and the next pass asks
                // that provider instead.
                if verdict == Some(false) {
                    offer_fallback(state, &run, &leaf.step, self.usable_agents()).await;
                }
                continue;
            }
            let workflow_id = run.workflow_id.clone();
            let workflow = match state
                .db
                .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &workflow_id))
                .await
            {
                Ok(Some(workflow)) => workflow,
                _ => continue,
            };
            tracing::info!(run_id = %run.id, ?agent, "provider quota is back before its announced reset");
            if let Some(id) = wake_one(state, workflow, run).await {
                outcome.runs.push(id);
            }
        }
        self.recheck_escalations(state, now, forced, escalations, &mut verdicts, &mut outcome)
            .await;
        outcome
    }

    /// Task executions escalated on a quota that announced no reset (KT-1664):
    /// one provider question per agent and interval, and when the provider
    /// answers, every execution escalated on it goes back to its own worker.
    /// A provider that still refuses, or stays silent, changes nothing.
    async fn recheck_escalations(
        &self,
        state: &AppState,
        now: DateTime<Utc>,
        forced: bool,
        escalations: Vec<crate::db::orchestration::UnannouncedQuotaEscalation>,
        verdicts: &mut std::collections::HashMap<String, Option<bool>>,
        outcome: &mut RecheckOutcome,
    ) {
        type Group = Vec<crate::db::orchestration::UnannouncedQuotaEscalation>;
        let mut by_provider: Vec<(String, Group)> = Vec::new();
        for escalation in escalations {
            match by_provider
                .iter_mut()
                .find(|(provider, _)| *provider == escalation.provider)
            {
                Some((_, group)) => group.push(escalation),
                None => by_provider.push((escalation.provider.clone(), vec![escalation])),
            }
        }
        for (provider, group) in by_provider {
            if !self.due(&escalation_key(&provider), now, forced) {
                continue;
            }
            let Ok(agent) = crate::db::orchestration::agent_type_from_db(&provider) else {
                tracing::info!(provider, "quota re-check skipped: unknown provider");
                continue;
            };
            let project_path = group
                .iter()
                .find_map(|escalation| escalation.project_path.clone())
                .unwrap_or_default();
            let verdict = self
                .verdict(state, verdicts, &agent, &project_path, "", None)
                .await;
            if verdict != Some(true) {
                // KT-1518 — still refused: the agent's chain is the alternative
                // to waiting, through the same selection as a failing turn.
                if verdict == Some(false) {
                    let usable = self.usable_agents();
                    for escalation in group {
                        let Some(offer) = crate::core::uplink::linked::<
                            crate::core::uplink_state::EscalatedFallback,
                        >() else {
                            continue;
                        };
                        match (offer.0)(state, &escalation.execution_id, usable.clone()).await {
                            Ok(true) => tracing::info!(
                                execution_id = %escalation.execution_id,
                                provider,
                                "provider still refuses: escalated execution continued on its fallback"
                            ),
                            Ok(false) => {}
                            Err(error) => tracing::info!(
                                execution_id = %escalation.execution_id,
                                "agent fallback of an escalated execution skipped: {error}"
                            ),
                        }
                    }
                }
                continue;
            }
            for escalation in group {
                match crate::api::orchestration::resume_quota_escalation_after_probe(
                    state,
                    &escalation.execution_id,
                )
                .await
                {
                    Ok(()) => {
                        tracing::info!(
                            execution_id = %escalation.execution_id,
                            provider,
                            "provider quota is back: escalated execution resumed on its worker"
                        );
                        outcome.executions.push(escalation.execution_id);
                    }
                    Err(error) => {
                        tracing::info!(
                            execution_id = %escalation.execution_id,
                            "quota resume of an escalated execution skipped: {error}"
                        );
                    }
                }
            }
        }
    }

    /// The provider's answer for `agent` on `model` (`""`: the CLI default),
    /// asked once per pass.
    async fn verdict(
        &self,
        state: &AppState,
        verdicts: &mut std::collections::HashMap<String, Option<bool>>,
        agent: &crate::models::AgentType,
        project_path: &str,
        model: &str,
        run_id: Option<&str>,
    ) -> Option<bool> {
        // The level is the run's workflow's, so the answer is kept per run and model.
        let key = format!("{agent:?}|{model}@{}", run_id.unwrap_or(""));
        if let Some(known) = verdicts.get(&key) {
            return *known;
        }
        let (tokens, switch_on) = {
            let config = state.config.read().await;
            (config.tokens.clone(), config.agents.full_access_for(agent))
        };
        let model_arg = (!model.is_empty()).then_some(model);
        // The workflow's level when the probe belongs to a run, else the instance's.
        let full_access = crate::core::access_launch::step_full_access(
            Some(&state.db),
            None,
            run_id,
            agent,
            switch_on,
        )
        .await;
        let registered = crate::agents::runner::RegisteredProjects::read(&state.db).await;
        let verdict = self
            .probe
            .quota_is_back(
                agent,
                project_path,
                &tokens,
                full_access,
                model_arg,
                registered,
            )
            .await;
        // KT-1518 — the provider answers again: its agent is back in play now,
        // not when the cooldown would have run out.
        if verdict == Some(true) {
            let back = agent.clone();
            if let Err(error) = state
                .db
                .with_conn(move |conn| crate::core::agent_fallback::clear_cooldown(conn, &back))
                .await
            {
                tracing::warn!("agent cooldown could not be cleared: {error}");
            }
        }
        verdicts.insert(key, verdict);
        verdict
    }

    /// Whether `key` is asked now. A wait seen for the first time starts its
    /// interval: the provider has just refused it.
    fn due(&self, key: &str, now: DateTime<Utc>, forced: bool) -> bool {
        let mut book = self.book.lock().unwrap_or_else(|e| e.into_inner());
        match book.last.get(key) {
            Some(at) if !forced && now - *at < self.interval => false,
            Some(_) => {
                book.last.insert(key.to_string(), now);
                true
            }
            None => {
                book.last.insert(key.to_string(), now);
                forced
            }
        }
    }
}

/// KT-1518 — switches the Agent step a quota-paused run waits on to the next
/// usable link of its agent's fallback chain. Nothing happens without a chain,
/// or when nothing in it can take the step.
async fn offer_fallback(
    state: &AppState,
    run: &WorkflowRun,
    step: &crate::models::WorkflowStep,
    usable: Option<Vec<crate::models::AgentType>>,
) {
    let agents = state.config.read().await.agents.clone();
    let Some(link) = super::agent_fallback_step::link_for_waiting_step_in(
        state,
        &agents,
        step,
        usable,
        Some(&run.id),
    )
    .await
    else {
        return;
    };
    let choice = crate::models::StepAgentOverride {
        agent: link.agent.clone(),
        model: link.model.clone(),
        reasoning_effort: None,
    };
    match crate::api::workflows::switch_quota_agent_inner(state, run.id.clone(), choice).await {
        Ok(switched) => tracing::info!(
            run_id = %run.id,
            step = %switched.step_name,
            from = %crate::core::agent_fallback::display_name(&step.agent),
            to = %crate::core::agent_fallback::display_name(&link.agent),
            "provider still refuses: the paused step continues on its fallback"
        ),
        Err(error) => {
            tracing::info!(run_id = %run.id, "agent fallback of a paused run skipped: {error}")
        }
    }
}

/// One interval per provider for the task executions it escalated: they share
/// the one question the provider is asked.
fn escalation_key(provider: &str) -> String {
    format!("task-escalation:{provider}")
}

fn recheck_key(run: &WorkflowRun) -> String {
    let wait = pending_wait(run).and_then(|wait| wait.id.clone());
    format!("{}:{}", run.id, wait.unwrap_or_default())
}

async fn project_path_of(state: &AppState, run: &WorkflowRun) -> String {
    let Some(project_id) = run.project_id.clone() else {
        return String::new();
    };
    state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
        .await
        .ok()
        .flatten()
        .map(|project| project.path)
        .unwrap_or_default()
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "quota_wait_tests.rs"]
mod tests;
