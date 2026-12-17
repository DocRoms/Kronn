//! Executor for `StepType::BatchQuickPrompt` (Phase 2 batch workflows).
//!
//! Fan out a Quick Prompt over a list of items rendered from a previous
//! step's output. Each item becomes one child discussion linked to a batch
//! `workflow_runs` row (`parent_run_id = current_linear_run.id`), then agents
//! are spawned on each child in parallel. If `wait_for_completion` is true
//! (default), the step blocks until a `BatchRunFinished` WS event matches the
//! child batch's id — no polling, reusing the broadcast machinery from Phase 1b.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::models::*;
use crate::AppState;
use rusqlite::OptionalExtension;
use uuid::Uuid;

use super::steps::StepOutcome;
use super::template::TemplateContext;

/// Operational latency objectives for a BatchQuickPrompt. The first two are
/// surfaced as SLO context; the hard budget is enforced on monotonic active
/// time so laptop suspension does not falsely consume it.
const BATCH_TARGET_ACTIVE: Duration = Duration::from_secs(10 * 60);
const BATCH_MAX_ACTIVE: Duration = Duration::from_secs(15 * 60);
const BATCH_HARD_ACTIVE_BUDGET: Duration = Duration::from_secs(20 * 60);

/// The hard budget an actual run gets: the operator's "maximum agent execution
/// duration". A batch item is one agent run, so the ceiling the user set for a
/// run is the ceiling it should get here too — a local model that legitimately
/// needs 40 minutes of tool rounds was being cut at a fixed twenty.
///
/// Still a guard, not a knob: `clamp_agent_global_timeout_min` bounds the
/// setting to 1..=120 minutes, so a malformed value cannot disable it, and the
/// constant above remains the fallback when no config is readable.
fn hard_active_budget(minutes: u32) -> Duration {
    let minutes = crate::models::clamp_agent_global_timeout_min(u64::from(minutes));
    Duration::from_secs(u64::from(minutes) * 60)
}

/// Default cap on number of items when `batch_max_items` is unset. Matches
/// the same 50-item hard cap enforced by `create_batch_run` for manual batches.
const DEFAULT_MAX_ITEMS: u32 = 50;

/// Default per-batch concurrent agent cap when `batch_concurrent_limit` is
/// unset. The provider-aware admission policy already throttles local agents,
/// but on a single big batch (17+ Jira tickets) one family can otherwise keep
/// its share saturated for the whole run — that creates auth file
/// contention (multiple `claude` processes writing `~/.claude/state.json`),
/// network pool pressure, and amplifies the silent-CLI-crash failure mode.
/// 5 in flight at once is a sweet spot: the agents finish the batch in
/// ~⌈N/5⌉ waves and errors stay isolated. The local aggregate/family caps may
/// lower actual parallelism; remote HTTP providers remain outside that pool.
/// Operators can override this per-step fan-out ceiling.
const DEFAULT_BATCH_CONCURRENT_LIMIT: u32 = 5;
/// Hard ceiling regardless of operator override. Matches the `batch_apicall`
/// hard cap and keeps a single batch from owning every agent slot.
const MAX_BATCH_CONCURRENT_LIMIT: u32 = 20;

#[derive(Debug, Clone, Copy)]
struct BatchTiming {
    active_ms: u64,
    wall_ms: u64,
    estimated_suspension_ms: u64,
    target_active_ms: u64,
    max_active_ms: u64,
    hard_active_budget_ms: u64,
}

impl BatchTiming {
    fn measure(active_start: Instant, wall_started_at: chrono::DateTime<chrono::Utc>) -> Self {
        let active_ms = active_start.elapsed().as_millis() as u64;
        let wall_ms = (chrono::Utc::now() - wall_started_at)
            .num_milliseconds()
            .max(0) as u64;
        Self {
            active_ms,
            wall_ms,
            estimated_suspension_ms: wall_ms.saturating_sub(active_ms),
            target_active_ms: BATCH_TARGET_ACTIVE.as_millis() as u64,
            max_active_ms: BATCH_MAX_ACTIVE.as_millis() as u64,
            hard_active_budget_ms: BATCH_HARD_ACTIVE_BUDGET.as_millis() as u64,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn zero() -> Self {
        Self {
            active_ms: 0,
            wall_ms: 0,
            estimated_suspension_ms: 0,
            target_active_ms: BATCH_TARGET_ACTIVE.as_millis() as u64,
            max_active_ms: BATCH_MAX_ACTIVE.as_millis() as u64,
            hard_active_budget_ms: BATCH_HARD_ACTIVE_BUDGET.as_millis() as u64,
        }
    }
}

#[derive(Debug)]
struct CollectedBatchResults {
    results: Vec<serde_json::Value>,
    measured_tokens: u64,
    tokens_status: &'static str,
    dispatch_attempts: u64,
    redispatches: u64,
}

/// Collect the durable output of every child discussion after the batch has
/// reached a terminal state. `discussion_ids` and `items` share the ordering
/// established by `create_batch_run`, so the returned `results[]` is directly
/// pipeable by a deterministic downstream step.
///
/// A zero message token count is not presented as a measured zero: agent
/// replies cannot be free, and several CLI hosts do not currently report
/// usage. Those entries expose `tokens_used: null` plus an explicit status.
fn collect_batch_results(
    conn: &rusqlite::Connection,
    discussion_ids: &[String],
    items: &[serde_json::Value],
) -> anyhow::Result<CollectedBatchResults> {
    let mut results = Vec::with_capacity(discussion_ids.len());
    let mut measured_tokens = 0u64;
    let mut measured_children = 0usize;
    let mut dispatch_attempts = 0u64;
    let mut redispatches = 0u64;

    for (index, discussion_id) in discussion_ids.iter().enumerate() {
        let messages = crate::db::discussions::list_messages(conn, discussion_id)?;
        let agent_messages: Vec<&DiscussionMessage> = messages
            .iter()
            .filter(|message| {
                message.role == MessageRole::Agent && message.channel == MessageChannel::Main
            })
            .collect();
        let output = agent_messages.last().map(|message| message.content.clone());
        let child_tokens = agent_messages.iter().fold(0u64, |total, message| {
            total.saturating_add(message.tokens_used)
        });
        let tokens_measured = !agent_messages.is_empty() && child_tokens > 0;
        if tokens_measured {
            measured_children += 1;
            measured_tokens = measured_tokens.saturating_add(child_tokens);
        }

        let dispatch = conn
            .query_row(
                "SELECT created_at, claimed_at, agent_started_at, completed_at,
                        status, attempts, turn_attempts, last_error, failure_kind
                 FROM agent_dispatch_jobs
                 WHERE discussion_id = ?1
                 ORDER BY created_at DESC LIMIT 1",
                [discussion_id],
                |row| {
                    let attempts = row.get::<_, i64>(5)?.max(0) as u64;
                    let turn_attempts = row.get::<_, i64>(6)?.max(0) as u64;
                    Ok((
                        serde_json::json!({
                            "queued_at": row.get::<_, String>(0)?,
                            "claimed_at": row.get::<_, Option<String>>(1)?,
                            "agent_started_at": row.get::<_, Option<String>>(2)?,
                            "settled_at": row.get::<_, Option<String>>(3)?,
                            "status": row.get::<_, String>(4)?,
                            "attempts": attempts,
                            "turn_attempts": turn_attempts,
                            "redispatches": attempts.saturating_sub(1),
                            "last_error": row.get::<_, Option<String>>(7)?,
                            "failure_kind": row.get::<_, Option<String>>(8)?,
                        }),
                        attempts,
                    ))
                },
            )
            .optional()?;
        let (dispatch, attempts) = match dispatch {
            Some((dispatch, attempts)) => (Some(dispatch), attempts),
            None => (None, 0),
        };
        dispatch_attempts = dispatch_attempts.saturating_add(attempts);
        redispatches = redispatches.saturating_add(attempts.saturating_sub(1));

        results.push(serde_json::json!({
            "index": index,
            "discussion_id": discussion_id,
            "item": items.get(index).cloned().unwrap_or(serde_json::Value::Null),
            "output": output,
            "tokens_used": tokens_measured.then_some(child_tokens),
            // "not_measured", not "unavailable": the count is missing, the
            // feature is not down. The aggregate below is explicit for the same
            // reason — a consumer must never read this as a service outage.
            "tokens_status": if tokens_measured { "measured" } else { "not_measured" },
            "dispatch": dispatch,
        }));
    }

    let tokens_status = if measured_children == discussion_ids.len() && !discussion_ids.is_empty() {
        "measured"
    } else if measured_children > 0 {
        "partial"
    } else {
        "unavailable_children_not_measured"
    };

    Ok(CollectedBatchResults {
        results,
        measured_tokens,
        tokens_status,
        dispatch_attempts,
        redispatches,
    })
}

/// KT-1119 — the wait a batch owes its parent when EVERY child was refused for
/// a provider quota: nothing succeeded, so the parent resumes at this step and
/// runs the batch again without replaying any success. One child that
/// succeeded, or failed for another reason, keeps the step's usual verdict.
/// The wake follows the latest reset the children announced, so it is not
/// spent on a child whose limit is still closed.
fn quota_wait_of_batch(
    results: &[serde_json::Value],
    now: chrono::DateTime<chrono::Utc>,
) -> Option<QuotaWait> {
    if results.is_empty() {
        return None;
    }
    let mut reset_at: Option<chrono::DateTime<chrono::Utc>> = None;
    for result in results {
        let dispatch = result.get("dispatch")?;
        if dispatch.get("status").and_then(serde_json::Value::as_str) != Some("Failed") {
            return None;
        }
        let error = dispatch
            .get("last_error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let flagged = dispatch
            .get("failure_kind")
            .and_then(serde_json::Value::as_str)
            == Some("quota_exhausted");
        if !flagged && !super::quota_wait::is_quota_refusal(error) {
            return None;
        }
        reset_at = reset_at.max(super::quota_wait::announced_reset(error, now));
    }
    Some(QuotaWait {
        id: None,
        reset_at,
        wake_at: None,
        attempt: 0,
        parked: None,
        detail: None,
    })
}

fn required_repo_path(item: &serde_json::Value) -> Option<&str> {
    item.as_object()?
        .get("repo_path")?
        .as_str()
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

fn validate_item_repo_paths(items: &[serde_json::Value]) -> Result<(), String> {
    for (index, item) in items.iter().enumerate() {
        let Some(path) = required_repo_path(item) else {
            continue;
        };
        let resolved = crate::core::scanner::resolve_host_path(path);
        if !resolved.is_dir() {
            return Err(format!(
                "PACK PRECONDITION FAIL: item {index} repo_path `{path}` is absent or not a directory; no child discussion was created"
            ));
        }
        let is_git_worktree = crate::core::cmd::git_cmd()
            .args(["rev-parse", "--is-inside-work-tree"])
            .current_dir(&resolved)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !is_git_worktree {
            return Err(format!(
                "PACK PRECONDITION FAIL: item {index} repo_path `{path}` is not a Git worktree; no child discussion was created"
            ));
        }
    }
    Ok(())
}

/// The Quick Prompt a batch step runs: its run's pinned revision, approved
/// for execution. The error is the step's failure, word for word.
pub(crate) async fn load_batch_quick_prompt(
    state: &AppState,
    qp_id: &str,
    run_id: &str,
) -> Result<QuickPrompt, String> {
    let qp_lookup = qp_id.to_string();
    let pinned_run = run_id.to_string();
    let qp = match state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::quick_prompt_for(conn, Some(&pinned_run), &qp_lookup)
        })
        .await
    {
        Ok(Err(reason)) => return Err(reason),
        Ok(Ok(Some(q))) => q,
        Ok(Ok(None)) => return Err(format!("Quick prompt '{}' not found", qp_id)),
        Err(e) => return Err(format!("DB error loading QP: {}", e)),
    };
    let approval_prompt = qp.clone();
    state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                conn,
                &approval_prompt,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
        .map_err(|error| format!("QuickPrompt preflight failed: {error}"))?;
    Ok(qp)
}

/// KT-2057 — the step one item of `step`'s batch runs, as the run preflight
/// and the pre-spawn check judge it: the QP's agent, on the QP's connection
/// and model (a workflow batch keeps the QP's agent, `connection_for_batch_item`).
pub(crate) fn batch_item_step(step: &WorkflowStep, qp: &QuickPrompt) -> WorkflowStep {
    let settings = qp.agent_settings.as_ref();
    let mut item = step.clone();
    item.step_type = StepType::Agent;
    item.agent = qp.agent.clone();
    item.quick_prompt_id = None;
    item.multi_agent_review = None;
    item.agent_settings = Some(AgentSettings {
        fallback: None,
        tools: None,
        model: settings.and_then(|s| s.model.clone()),
        tier: Some(qp.tier),
        reasoning_effort: settings.and_then(|s| s.reasoning_effort.clone()),
        max_tokens: None,
        connection_id: crate::db::workflows::connection_for_batch_item(
            &qp.agent,
            qp.connection_id.as_deref(),
            None,
        ),
        owner_browser: None,
    });
    item
}

/// Broadcast a batch state that was already persisted by the caller.
///
/// Durable dispatch settlement updates the dispatch job and its parent batch
/// counters in one transaction. Keeping the broadcast separate lets that path
/// notify the UI after commit without incrementing the counters a second time.
pub fn broadcast_batch_progress(state: &AppState, disc_id: &str, updated_run: &WorkflowRun) {
    let is_final = matches!(
        updated_run.status,
        RunStatus::Success | RunStatus::Partial | RunStatus::Failed
    );
    let event = if is_final {
        WsMessage::BatchRunFinished {
            run_id: updated_run.id.clone(),
            discussion_id: disc_id.to_string(),
            batch_name: updated_run.batch_name.clone(),
            batch_total: updated_run.batch_total,
            batch_completed: updated_run.batch_completed,
            batch_failed: updated_run.batch_failed,
        }
    } else {
        WsMessage::BatchRunProgress {
            run_id: updated_run.id.clone(),
            discussion_id: disc_id.to_string(),
            batch_total: updated_run.batch_total,
            batch_completed: updated_run.batch_completed,
            batch_failed: updated_run.batch_failed,
        }
    };
    let _ = state.ws_broadcast.send(event);
    if is_final {
        tracing::info!(
            "Batch run {} finished: {}/{} ok, {} failed",
            updated_run.id,
            updated_run.batch_completed,
            updated_run.batch_total,
            updated_run.batch_failed
        );
    }
}

pub async fn execute_batch_quick_prompt_step(
    step: &WorkflowStep,
    parent_run_id: &str,
    state: AppState,
    ctx: &TemplateContext,
) -> StepOutcome {
    let budget = {
        let config = state.config.read().await;
        hard_active_budget(config.server.agent_global_timeout_min)
    };
    execute_batch_quick_prompt_step_with_budget(step, parent_run_id, state, ctx, budget).await
}

/// Internal seam kept explicit so the production budget remains fixed at
/// twenty active minutes while the cancellation contract can be exercised in
/// milliseconds. This is deliberately not a workflow/user setting: the hard
/// guard must not be accidentally disabled by malformed persisted input.
async fn execute_batch_quick_prompt_step_with_budget(
    step: &WorkflowStep,
    parent_run_id: &str,
    state: AppState,
    ctx: &TemplateContext,
    hard_active_budget: Duration,
) -> StepOutcome {
    let start = Instant::now();
    let wall_started_at = chrono::Utc::now();

    // ── Validate required fields ────────────────────────────────────────
    let qp_id = match step.batch_quick_prompt_id.as_ref() {
        Some(id) if !id.is_empty() => id.clone(),
        _ => {
            return fail(
                step,
                start,
                "BatchQuickPrompt step missing `batch_quick_prompt_id`",
            )
        }
    };
    let items_from = match step.batch_items_from.as_ref() {
        Some(s) if !s.is_empty() => s.clone(),
        _ => {
            return fail(
                step,
                start,
                "BatchQuickPrompt step missing `batch_items_from`",
            )
        }
    };
    let wait_for_completion = step.batch_wait_for_completion.unwrap_or(true);
    let max_items = step.batch_max_items.unwrap_or(DEFAULT_MAX_ITEMS);
    let workspace_mode = step
        .batch_workspace_mode
        .clone()
        .unwrap_or_else(|| "Direct".to_string());

    // ── Render the items expression via the template engine ─────────────
    // The expression can produce either a JSON array (preferred — from a
    // `StepOutputFormat::Structured` upstream step) or plain text with one
    // item per line. Both are accepted.
    let rendered = match ctx.render_strict(&items_from) {
        Ok(s) => s,
        Err(e) => {
            return fail(
                step,
                start,
                format!("Template render error on items_from: {}", e),
            )
        }
    };

    let items = parse_items_rich(&rendered);
    if items.is_empty() {
        return fail(
            step,
            start,
            "BatchQuickPrompt: `batch_items_from` resolved to an empty list",
        );
    }
    if items.len() > max_items as usize {
        return fail(
            step,
            start,
            format!(
            "BatchQuickPrompt: {} items exceeds max {} (use `batch_max_items` to raise the cap)",
            items.len(), max_items
        ),
        );
    }
    if let Err(error) = validate_item_repo_paths(&items) {
        return fail(step, start, error);
    }

    // ── Load the Quick Prompt ───────────────────────────────────────────
    let qp = match load_batch_quick_prompt(&state, &qp_id, parent_run_id).await {
        Ok(qp) => qp,
        Err(reason) => return fail(step, start, reason),
    };
    // KT-2057 — refused before any item starts, in the words a step on the
    // items' connection is refused with.
    let tokens = state.config.read().await.tokens.clone();
    if let Some(refusal) =
        super::steps::step_connection_refusal(&batch_item_step(step, &qp), Some(&state.db), &tokens)
            .await
    {
        return fail(step, start, format!("preflight_failed:{refusal}"));
    }

    // ── Safety: Isolated mode requires a project_id (git repo to worktree) ──
    // The check is done AFTER loading the QP so we can fall back to the QP's
    // own project_id if the workflow step doesn't have one. If neither has it,
    // fail early with a clear message — better than letting each child disc
    // crash at run time when make_agent_stream tries to locate the repo.
    if workspace_mode == "Isolated" && qp.project_id.is_none() {
        return fail(
            step,
            start,
            "Isolated workspace mode requires a project-linked Quick Prompt — \
             no git repo available to create per-discussion worktrees. \
             Either attach the QP to a project, or switch back to Direct mode.",
        );
    }
    // KT-2209 — the project is a git repository whose default branch exists:
    // checked before any child is stored, as the HTTP and MCP launches do.
    if let (true, Some(project)) = (workspace_mode == "Isolated", qp.project_id.as_deref()) {
        if let Err(error) =
            crate::api::quick_prompts::isolated_base_resolves(&state, project, None).await
        {
            return fail(step, start, error);
        }
    }

    // Render the QP template for each item. Two item shapes are supported:
    //   • JSON object — its fields map onto the QP's `{{var}}` placeholders by
    //     NAME (multi-variable, mirroring the MCP `qp_batch_run` path), and the
    //     disc title comes from a dedicated field (`_title` / `id` / `key` /
    //     `number`) so the sidebar stays readable instead of showing the whole
    //     payload.
    //   • Scalar string — fills the QP's FIRST variable and doubles as the disc
    //     title (back-compat with `["EW-1","EW-2"]`-style item lists).
    // `item_titles` mirrors `batch_items` by index: it carries the clean
    // identifier (the disc title — `id` for objects, the string itself for
    // scalars) that is later handed to each child as its chain-QP first
    // variable (`batch_item`), so a chained apply-framing QP receives the
    // ticket id rather than the whole payload.
    let first_var_name = qp.variables.first().map(|v| v.name.clone());
    let mut batch_items: Vec<crate::db::workflows::BatchItemInput> =
        Vec::with_capacity(items.len());
    let mut item_titles: Vec<String> = Vec::with_capacity(items.len());
    let mut item_variables: Vec<HashMap<String, String>> = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let (vars, title) = item_to_vars_and_title(item, first_var_name.as_deref(), &qp.name, idx);
        item_titles.push(title.clone());
        item_variables.push(vars);
        batch_items.push(crate::db::workflows::BatchItemInput {
            title,
            // Keep the canonical template in SQLite. Project-environment
            // values belong only to the parent Workflow snapshot and are
            // hydrated into the dispatch copy below the persistence boundary.
            // Item variables are ordinary workflow inputs and are already
            // available from the parent run context.
            prompt: qp.prompt_template.clone(),
            agent_override: None, // workflow-step batch keeps the QP's default agent
        });
    }

    // ── Pseudo/avatar for message attribution ───────────────────────────
    let (author_pseudo, author_avatar_email) = {
        let cfg = state.config.read().await;
        (cfg.server.pseudo.clone(), cfg.server.avatar_email.clone())
    };

    // ── Resolve parent workflow name + run sequence for a richer batch_name ─
    // Goal: when the sidebar shows multiple batches of the same QP triggered by
    // the same workflow (e.g. an hourly cron), the user can tell them apart at
    // a glance. Format: "{workflow} · run #{N} · {qp} · DD MMM HH:MM:SS".
    //
    // All three lookups (parent run → workflow → runs count) run inside the
    // same `with_conn` closure to avoid acquiring the DB lock 3 times.
    let parent_id = parent_run_id.to_string();
    let parent_meta = {
        let parent_id_for_lookup = parent_id.clone();
        state
            .db
            .with_conn(move |conn| {
                let parent_run = crate::db::workflows::get_run(conn, &parent_id_for_lookup)?;
                let Some(parent_run) = parent_run else {
                    return Ok::<_, anyhow::Error>(None);
                };
                let workflow = crate::db::workflows::get_workflow(conn, &parent_run.workflow_id)?;
                let run_count = crate::db::workflows::count_runs(conn, &parent_run.workflow_id)?;
                // `count_runs` includes the current linear run itself, so its index
                // is the count (1-based). This is stable even if the user deletes
                // older runs later — the number printed at batch-creation time
                // reflects reality at that moment.
                Ok(Some((
                    workflow.map(|w| w.name),
                    run_count,
                    parent_run.workspace_path,
                )))
            })
            .await
            .ok()
            .flatten()
    };

    if !wait_for_completion
        && parent_meta
            .as_ref()
            .and_then(|(_, _, workspace_path)| workspace_path.as_deref())
            .is_some()
    {
        // Deliberately broad: a parent-owned worktree may disappear as soon as
        // the parent returns, regardless of whether children use Direct or
        // Isolated mode. KT-343 keeps this fail-closed rule and fixes the
        // regression at its source: read-only parents no longer acquire a
        // worktree unless their workflow explicitly requests one.
        return fail(
            step,
            start,
            "BatchQuickPrompt: fire-and-forget is unsafe from an isolated parent workspace; enable wait_for_completion so child ownership ends before cleanup",
        );
    }

    let now_stamp = chrono::Utc::now().format("%d %b %H:%M:%S");
    let batch_name = Some(match parent_meta.as_ref() {
        Some((Some(wf_name), run_seq, _)) => format!(
            "{} · run #{} · {} · {}",
            wf_name, run_seq, qp.name, now_stamp
        ),
        // Parent run exists but workflow was deleted or placeholder → fall back
        // to run sequence only. Still useful to disambiguate from sibling batches.
        Some((None, run_seq, _)) => format!("run #{} · {} · {}", run_seq, qp.name, now_stamp),
        // Parent run not found (shouldn't happen in practice since we just
        // created it upstream). Keep the old format so we never crash.
        None => format!("{} · {}", qp.name, now_stamp),
    });
    let qp_for_tx = qp.clone();
    let workspace_mode_for_tx = workspace_mode.clone();
    let chain_prompt_ids_for_tx = step.batch_chain_prompt_ids.clone();
    let chain_batch_items_for_tx = item_titles.iter().cloned().map(Some).collect();
    let group_concurrency_limit_for_tx = step
        .batch_concurrent_limit
        .unwrap_or(DEFAULT_BATCH_CONCURRENT_LIMIT)
        .clamp(1, MAX_BATCH_CONCURRENT_LIMIT);
    let assigned_discussion_ids: Vec<String> = item_variables
        .iter()
        .map(|_| Uuid::new_v4().to_string())
        .collect();
    let assigned_ids_for_tx = assigned_discussion_ids.clone();
    let (snapshot_secret, snapshot_retention) = {
        let config = state.config.read().await;
        (
            config.encryption_secret.clone(),
            config.server.execution_variable_retention_days,
        )
    };
    let parent_snapshot_id = parent_run_id.to_string();
    let pin_parent = parent_run_id.to_string();
    let item_variables_for_tx = item_variables;
    let outcome = match state
        .db
        .with_conn(move |conn| {
            let secret = snapshot_secret.as_deref().ok_or_else(|| {
                anyhow::anyhow!("BatchQuickPrompt variable snapshot key unavailable")
            })?;
            let key = crate::core::crypto::parse_secret(secret).map_err(anyhow::Error::msg)?;
            let parent_values = crate::db::execution_variable_snapshots::load_values(
                conn,
                "workflow",
                &parent_snapshot_id,
                &key,
                chrono::Utc::now(),
            )?
            .ok_or_else(|| {
                anyhow::anyhow!("BatchQuickPrompt parent variable snapshot unavailable")
            })?;
            let parent_metadata = crate::db::execution_variable_snapshots::metadata(
                conn,
                "workflow",
                &parent_snapshot_id,
            )?
            .ok_or_else(|| {
                anyhow::anyhow!("BatchQuickPrompt parent variable metadata unavailable")
            })?;
            for (discussion_id, item_values) in
                assigned_ids_for_tx.iter().zip(item_variables_for_tx.iter())
            {
                let mut values = parent_values.clone();
                values.extend(item_values.clone());
                crate::db::execution_variable_snapshots::insert(
                    conn,
                    crate::db::execution_variable_snapshots::NewSnapshot {
                        run_kind: "quick_prompt_batch_item",
                        run_id: discussion_id,
                        project_id: qp_for_tx.project_id.as_deref(),
                        environment_ref: "workflow_snapshot",
                        resolved_at: parent_metadata.resolved_at,
                        retention_days: snapshot_retention,
                        expires_at: crate::core::execution_variables::expiry(
                            parent_metadata.resolved_at,
                            snapshot_retention,
                        ),
                        values: &values,
                        provenance: &parent_metadata.provenance,
                    },
                    &key,
                )?;
            }
            let outcome = crate::db::workflows::create_batch_run_with_identities(
                conn,
                crate::db::workflows::CreateBatchRunInput {
                    quick_prompt: &qp_for_tx,
                    items: batch_items,
                    batch_name,
                    project_id: qp_for_tx.project_id.clone(),
                    parent_run_id: Some(parent_id),
                    author_pseudo,
                    author_avatar_email,
                    language: "fr".into(),
                    workspace_mode: workspace_mode_for_tx,
                    chain_prompt_ids: chain_prompt_ids_for_tx,
                    base_branch: None,
                    chain_batch_items: chain_batch_items_for_tx,
                    group_concurrency_limit: Some(group_concurrency_limit_for_tx),
                },
                None,
                &assigned_ids_for_tx,
            )?;
            // Chain prompts load later, from the batch run's own pin.
            crate::workflows::run_pins::inherit_for_batch(conn, &pin_parent, &outcome.run_id)?;
            Ok(outcome)
        })
        .await
    {
        Ok(o) => o,
        Err(e) => return fail(step, start, format!("Failed to create batch run: {}", e)),
    };

    tracing::info!(
        "BatchQuickPrompt step '{}' created child batch run {} with {} discussions (parent: {})",
        step.name,
        outcome.run_id,
        outcome.batch_total,
        parent_run_id
    );

    // ── Queued state for EVERY child, up front ─────────────────────
    // The semaphore below throttles agents, so most children sit QUEUED
    // (created but not yet streaming) for a while. Broadcast a QUEUED signal
    // for all children NOW so none looks crashed — but a distinct one from
    // "started", so the sidebar can show "en file (n/N)" vs "en cours"
    // instead of N identical spinners. Each child's real
    // `BatchRunChildStarted` (streaming.rs, when its agent actually begins)
    // flips it to running; `BatchRunProgress`/`Finished` clear it.
    for disc_id in &outcome.discussion_ids {
        let _ = state.ws_broadcast.send(WsMessage::BatchRunChildQueued {
            run_id: outcome.run_id.clone(),
            discussion_id: disc_id.clone(),
        });
    }

    // ── Subscribe to ws_broadcast BEFORE firing the agents ──────────────
    // Ordering matters: if we subscribed after spawning, a fast disc could
    // finish before we're listening and we'd miss its BatchRunFinished event.
    // `broadcast::Receiver::subscribe` captures messages from this point on.
    let mut ws_rx = state.ws_broadcast.subscribe();

    // Creation already persisted one dispatch obligation per child, including
    // the batch group/concurrency cap and optional QP chain. Wake the durable
    // dispatcher instead of creating detached wrapper tasks here. This makes
    // cancellation and restart recovery operate on a single source of truth.
    state.agent_dispatch_notify.notify_waiters();

    // ── Wait for completion (optional) ──────────────────────────────────
    if !wait_for_completion {
        // Fire-and-forget mode: emit a best-effort structured envelope now
        // and return. Downstream steps won't know the actual counters.
        let output = build_structured_output(BatchStructuredOutput {
            run_id: &outcome.run_id,
            total: outcome.batch_total,
            ok: 0,
            failed: 0, // not yet known
            discussion_ids: &outcome.discussion_ids,
            completed: false,
            results: &[],
            tokens_used: None,
            tokens_status: "pending",
            dispatch_attempts: 0,
            redispatches: 0,
            timing: BatchTiming::measure(start, wall_started_at),
        });
        return StepOutcome {
            result: StepResult {
                step_name: step.name.clone(),
                status: RunStatus::Success,
                output,
                tokens_used: None,
                duration_ms: start.elapsed().as_millis() as u64,
                started_at: None,
                condition_result: None,
                // build_structured_output always emits a data/status/summary
                // payload that `set_step_output` can extract via Strategy 2
                // — the contract is met even without `---STEP_OUTPUT---`.
                envelope_detected: Some(true),
                step_kind: None,
                step_agent: None,
                step_model: None,
                step_api_plugin_slug: None,
                step_api_endpoint_path: None,
                is_rollback: false,
                child_run_id: None,
                agent_provenance: None,
                native_tool_calls: Box::default(),
                cached_prompt_tokens: None,
                cache_write_prompt_tokens: None,
                last_activity: None,
                quota_wait: None,
                terminal_stop: None,
                output_bytes: None,
                output_truncated: None,
                output_preview: None,
            },
            condition_action: None,
        };
    }

    let child_run_id = outcome.run_id.clone();
    let wait_deadline = tokio::time::Instant::now() + hard_active_budget;
    let final_total: u32;
    let final_ok: u32;
    let final_failed: u32;

    tracing::info!(
        "BatchQuickPrompt step '{}' waiting on BatchRunFinished for child batch {}",
        step.name,
        child_run_id
    );

    loop {
        let recv = tokio::time::timeout_at(wait_deadline, ws_rx.recv()).await;
        match recv {
            Ok(Ok(WsMessage::BatchRunFinished {
                run_id,
                batch_total,
                batch_completed,
                batch_failed,
                ..
            })) if run_id == child_run_id => {
                final_total = batch_total;
                final_ok = batch_completed;
                final_failed = batch_failed;
                tracing::info!(
                    "BatchQuickPrompt step '{}' completed: {}/{} ok, {} failed",
                    step.name,
                    final_ok,
                    final_total,
                    final_failed
                );
                break;
            }
            Ok(Ok(_other_msg)) => {
                // Unrelated broadcast — keep listening.
                continue;
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(n))) => {
                tracing::warn!(
                    "BatchQuickPrompt step '{}' lagged {} WS messages — re-checking child run in DB",
                    step.name, n
                );
                // The dropped window may have held the SINGLE terminal
                // BatchRunFinished (emitted exactly once) — without this
                // re-read the step would wait the full 2h timeout and be
                // marked Failed while the child batch is actually Success.
                let cid = child_run_id.clone();
                match state
                    .db
                    .with_conn(move |conn| crate::db::workflows::get_run(conn, &cid))
                    .await
                {
                    Ok(Some(child))
                        if matches!(
                            child.status,
                            crate::models::RunStatus::Success
                                | crate::models::RunStatus::Partial
                                | crate::models::RunStatus::Failed
                                | crate::models::RunStatus::Cancelled
                                | crate::models::RunStatus::StoppedByGuard
                                | crate::models::RunStatus::Interrupted
                        ) =>
                    {
                        final_total = child.batch_total;
                        final_ok = child.batch_completed;
                        final_failed = child.batch_failed;
                        tracing::info!(
                            "BatchQuickPrompt step '{}' recovered terminal state from DB after lag: {}/{} ok, {} failed",
                            step.name, final_ok, final_total, final_failed
                        );
                        break;
                    }
                    _ => continue, // still running (or transient DB miss) — keep listening
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                return fail(
                    step,
                    start,
                    "WS broadcast channel closed while waiting for batch completion",
                );
            }
            Err(_elapsed) => {
                let timing = BatchTiming::measure(start, wall_started_at);
                let cancellation = super::cancellation::cancel_run_tree(
                    &state,
                    &child_run_id,
                    super::cancellation::CancellationScope::RunTree,
                    "LATENCY_BUDGET_EXCEEDED",
                )
                .await;
                if let Err(error) = cancellation {
                    tracing::error!(
                        child_run_id = %child_run_id,
                        "Batch latency cancellation failed: {error}"
                    );
                }
                return fail(
                    step,
                    start,
                    format!(
                        "LATENCY_BUDGET_EXCEEDED: child batch {} exceeded {} ms active \
                         (wall={} ms, estimated_suspension={} ms); all child dispatches were cancelled",
                        child_run_id,
                        timing.active_ms,
                        timing.wall_ms,
                        timing.estimated_suspension_ms,
                    ),
                );
            }
        }
    }

    // ── Collect child payloads + build the structured output envelope ───
    // BatchRunFinished is emitted only after durable dispatch settlement,
    // so every child message committed by the agent is readable here.
    let result_discussion_ids = outcome.discussion_ids.clone();
    let result_items = items.clone();
    let collected = match state
        .db
        .with_conn(move |conn| collect_batch_results(conn, &result_discussion_ids, &result_items))
        .await
    {
        Ok(collected) => collected,
        Err(error) => {
            return fail(
                step,
                start,
                format!("BatchQuickPrompt: failed to collect child outputs: {error}"),
            )
        }
    };

    let settled_at = chrono::Utc::now();
    let tokens_used = (collected.tokens_status != "unavailable_children_not_measured")
        .then_some(collected.measured_tokens);
    let output = build_structured_output(BatchStructuredOutput {
        run_id: &outcome.run_id,
        total: final_total,
        ok: final_ok,
        failed: final_failed,
        discussion_ids: &outcome.discussion_ids,
        completed: true,
        results: &collected.results,
        tokens_used,
        tokens_status: collected.tokens_status,
        dispatch_attempts: collected.dispatch_attempts,
        redispatches: collected.redispatches,
        timing: BatchTiming::measure(start, wall_started_at),
    });

    // The step succeeds if AT LEAST one child succeeded — matches the
    // semantics used by `increment_batch_progress` for the child batch run
    // itself. A 0/N batch propagates failure to the linear run.
    let step_status = if final_ok > 0 {
        RunStatus::Success
    } else {
        RunStatus::Failed
    };

    // 2026-06-10 audit P1 — honour declared `on_result` rules (the runner
    // only acts on `outcome.condition_action`; None = rules silently dead).
    let quota_wait = if step_status == RunStatus::Failed {
        // Read when the batch settled, not when it started: a relative reset
        // ("in 5 hours") counts from the refusal, which came after the start.
        quota_wait_of_batch(&collected.results, settled_at)
    } else {
        None
    };
    // A waiting step has no verdict for `on_result` to branch on yet.
    let condition_action = if quota_wait.is_some() {
        None
    } else {
        super::steps::evaluate_conditions(&step.on_result, &output)
    };
    let condition_result = condition_action.as_ref().map(condition_label);
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: step_status,
            output,
            tokens_used,
            duration_ms: start.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
            envelope_detected: Some(true),
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: None,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait,
            terminal_stop: None,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        condition_action,
    }
}

/// Human label for a fired condition (same convention as ApiCall/Notify).
fn condition_label(a: &crate::models::ConditionAction) -> String {
    use crate::models::ConditionAction;
    match a {
        ConditionAction::Stop => "Stop".to_string(),
        ConditionAction::Skip => "Skip".to_string(),
        ConditionAction::Goto { step_name, .. } => format!("Goto:{step_name}"),
    }
}

/// Produce a `StepOutcome` in the failed state with the given error text.
fn fail(step: &WorkflowStep, start: Instant, msg: impl Into<String>) -> StepOutcome {
    let output: String = msg.into();
    // Failures honour `on_result` recovery rules too (audit P1).
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action.as_ref().map(condition_label);
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: RunStatus::Failed,
            output,
            tokens_used: Some(0),
            duration_ms: start.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
            envelope_detected: None,
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: None,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait: None,
            terminal_stop: None,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        condition_action,
    }
}

/// Public re-export for the dry-run preview endpoint
/// (`POST /api/workflows/test-batch-step`). Same logic as the runtime path
/// but exposed so we can preview without touching the DB.
pub fn parse_items_for_test(rendered: &str) -> Vec<String> {
    parse_items(rendered)
}

/// Public re-export for the dry-run preview endpoint — see `parse_items_for_test`.
pub fn render_qp_prompt_for_test(
    template: &str,
    first_var_name: Option<&str>,
    value: &str,
) -> String {
    render_qp_prompt(template, first_var_name, value)
}

/// Parse the rendered `items_from` expression into a list of item strings.
///
/// Accepts five shapes (in order of precedence):
/// 1. JSON array of strings: `["EW-1", "EW-2", "EW-3"]`
/// 2. JSON array of objects with an `id`/`key`/`number` field (tracker shape)
/// 3. JSON object containing a single array field — `{"tickets":[...]}` —
///    we unwrap it and parse the inner array. Common when the upstream step
///    has `output_format: Structured` and renders to `{{steps.X.data}}`
///    which evaluates to the data envelope object, not the array directly.
/// 4. JSON object that IS itself the data envelope `{data, status, summary}` —
///    we look inside `data` for an array (handles `{{steps.X}}` style render
///    that captures the full envelope).
/// 5. Plain text, one item per line OR comma/semicolon-separated.
///
/// Empty lines and whitespace are trimmed. Duplicates are deduped in order.
fn parse_items(rendered: &str) -> Vec<String> {
    let trimmed = rendered.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Helper: extract items from a JSON array (shape 1 or 2)
    fn from_array(arr: &[serde_json::Value]) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for v in arr {
            let item = match v {
                serde_json::Value::String(s) => s.trim().to_string(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Object(m) => m
                    .get("id")
                    .or_else(|| m.get("key"))
                    .or_else(|| m.get("number"))
                    .and_then(|v| match v {
                        serde_json::Value::String(s) => Some(s.trim().to_string()),
                        serde_json::Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            };
            if !item.is_empty() && seen.insert(item.clone()) {
                out.push(item);
            }
        }
        out
    }

    // Helper: scan a JSON object's values for the first array field — used
    // for shapes 3 and 4. Returns None if no array field exists.
    fn first_array_in_object(
        m: &serde_json::Map<String, serde_json::Value>,
    ) -> Option<&Vec<serde_json::Value>> {
        m.values().find_map(|v| v.as_array())
    }

    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
        match &json {
            // Shape 1 + 2: JSON array directly
            serde_json::Value::Array(arr) => return from_array(arr),
            // Shape 3 + 4: JSON object — look for inner array
            serde_json::Value::Object(m) => {
                // Shape 4: full envelope `{data, status, summary}` with array inside data
                if let Some(serde_json::Value::Object(data_obj)) = m.get("data") {
                    if let Some(arr) = first_array_in_object(data_obj) {
                        return from_array(arr);
                    }
                }
                if let Some(serde_json::Value::Array(arr)) = m.get("data") {
                    return from_array(arr);
                }
                // Shape 3: bare object with one array field, e.g. `{"tickets":[...]}`
                if let Some(arr) = first_array_in_object(m) {
                    return from_array(arr);
                }
            }
            _ => {}
        }
    }

    // Shape 5: text split on newline / comma / semicolon — same parser as
    // the manual batch input box in WorkflowsPage.tsx (Phase 1b).
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for chunk in trimmed.split(['\n', ',', ';']) {
        let item = chunk.trim().to_string();
        if !item.is_empty() && seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

/// Like [`parse_items`] but PRESERVES each item's structure: a JSON array of
/// objects stays a list of objects (so the batch step can map their fields onto
/// the QP's variables and pick a clean title), a JSON array of strings stays
/// strings, and plain text degrades to one string per line/comma/semicolon.
/// Envelope/object-wrapping shapes (`{data:[...]}`, `{tickets:[...]}`) are
/// unwrapped exactly like [`parse_items`]. Duplicates are removed in order
/// (objects keyed by `_title`/`id`/`key`/`number`, scalars by their string).
fn parse_items_rich(rendered: &str) -> Vec<serde_json::Value> {
    use serde_json::Value;
    let trimmed = rendered.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    fn dedup_key(v: &Value) -> String {
        match v {
            Value::Object(m) => ["_title", "id", "key", "number"]
                .iter()
                .find_map(|k| m.get(*k).map(json_scalar_to_string))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| serde_json::to_string(v).unwrap_or_default()),
            Value::String(s) => s.trim().to_string(),
            other => other.to_string(),
        }
    }

    fn collect(arr: &[Value]) -> Vec<Value> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for v in arr {
            let empty =
                matches!(v, Value::String(s) if s.trim().is_empty()) || matches!(v, Value::Null);
            if empty {
                continue;
            }
            if seen.insert(dedup_key(v)) {
                match v {
                    Value::String(s) => out.push(Value::String(s.trim().to_string())),
                    _ => out.push(v.clone()),
                }
            }
        }
        out
    }

    fn first_array_in_object(m: &serde_json::Map<String, Value>) -> Option<&Vec<Value>> {
        m.values().find_map(|v| v.as_array())
    }

    if let Ok(json) = serde_json::from_str::<Value>(trimmed) {
        match &json {
            Value::Array(arr) => return collect(arr),
            Value::Object(m) => {
                // Shape 4: full envelope `{data:{...array...}}`.
                if let Some(Value::Object(data_obj)) = m.get("data") {
                    if let Some(arr) = first_array_in_object(data_obj) {
                        return collect(arr);
                    }
                }
                // `{data:[...]}`.
                if let Some(Value::Array(arr)) = m.get("data") {
                    return collect(arr);
                }
                // Shape 3: bare object with one array field, e.g. `{"tickets":[...]}`.
                if let Some(arr) = first_array_in_object(m) {
                    return collect(arr);
                }
            }
            _ => {}
        }
    }

    // Plain-text fallback — one scalar string per line / comma / semicolon.
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for chunk in trimmed.split(['\n', ',', ';']) {
        let item = chunk.trim();
        if !item.is_empty() && seen.insert(item.to_string()) {
            out.push(Value::String(item.to_string()));
        }
    }
    out
}

/// Above this many chars, a substituted value is treated as **injected
/// context** (a ticket payload, a file dump, a big JSON) and wrapped in a
/// `kronn:context` marker so the UI renders it as a collapsible card, visually
/// distinct from the QP's static instructions. Below → inline as before (a
/// date / key / id doesn't deserve a card). 2026-06-24.
const CONTEXT_MARKER_MIN_CHARS: usize = 400;

/// Wrap a large substituted value in the `kronn:context` marker that
/// `MessageBubble` renders as a collapsible "injected context" card. The
/// marker is an HTML-comment pair — inert markdown, invisible to the agent —
/// and the inner content stays raw so the front renders it as markdown inside
/// the card. Small values pass through unchanged. `title` labels the card
/// (the variable name). Idempotent-ish: a value already wrapped isn't
/// double-wrapped.
fn wrap_injected_context(value: &str, title: &str) -> String {
    if value.len() < CONTEXT_MARKER_MIN_CHARS || value.contains("<!-- kronn:context") {
        return value.to_string();
    }
    let safe_title = title.replace('"', "'").replace(['<', '>'], "");
    format!("<!-- kronn:context title=\"{safe_title}\" -->\n{value}\n<!-- /kronn:context -->")
}

/// Render a Quick Prompt template by filling its first variable with `value`.
/// Uses the same `{{var_name}}` pattern as the frontend `renderTemplate`.
fn render_qp_prompt(template: &str, first_var_name: Option<&str>, value: &str) -> String {
    let mut out = template.to_string();
    if let Some(name) = first_var_name {
        let placeholder = format!("{{{{{}}}}}", name);
        out = out.replace(&placeholder, &wrap_injected_context(value, name));
    }
    out
}

/// Fill EVERY `{{var}}` placeholder in `template` from the `vars` map. Mirrors
/// the MCP `qp_batch_run` renderer (`render_qp_template`) so the workflow batch
/// step and the MCP batch path produce identical prompts from the same vars.
#[cfg(any(test, feature = "test-support"))]
fn render_qp_template_vars(template: &str, vars: &HashMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{}}}}}", k), &wrap_injected_context(v, k));
    }
    out
}

/// Stringify a JSON value for use as a template substitution / title: strings
/// verbatim, numbers/bools via their literal form, null → empty, nested
/// arrays/objects compact-JSON.
fn json_scalar_to_string(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(_) | Value::Number(_) => v.to_string(),
        _ => serde_json::to_string(v).unwrap_or_default(),
    }
}

/// Turn one parsed batch item into `(vars, disc_title)`.
///
/// * Object → every field becomes a `{{field}}` substitution (the reserved
///   `_title` key excepted); the title is the first present & non-empty of
///   `_title` / `id` / `key` / `number`, else `"<qp> #<n>"`.
/// * String / scalar → fills the QP's first variable and is also the title
///   (legacy `["EW-1", ...]` behaviour).
fn item_to_vars_and_title(
    item: &serde_json::Value,
    first_var_name: Option<&str>,
    qp_name: &str,
    idx: usize,
) -> (HashMap<String, String>, String) {
    use serde_json::Value;
    let mut vars = HashMap::new();
    match item {
        Value::Object(map) => {
            for (k, v) in map {
                if k == "_title" {
                    continue;
                }
                vars.insert(k.clone(), json_scalar_to_string(v));
            }
            let title = ["_title", "id", "key", "number"]
                .iter()
                .find_map(|k| map.get(*k).map(json_scalar_to_string))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{} #{}", qp_name, idx + 1));
            (vars, title)
        }
        other => {
            let s = json_scalar_to_string(other);
            if let Some(name) = first_var_name {
                vars.insert(name.to_string(), s.clone());
            }
            (vars, s)
        }
    }
}

/// Build the structured JSON envelope used as the step's `output` field so
/// downstream steps can chain on `{{steps.<name>.data.ok}}` etc. Matches the
/// schema enforced by `workflows::template::extract_step_envelope`.
struct BatchStructuredOutput<'a> {
    run_id: &'a str,
    total: u32,
    ok: u32,
    failed: u32,
    discussion_ids: &'a [String],
    completed: bool,
    results: &'a [serde_json::Value],
    tokens_used: Option<u64>,
    tokens_status: &'a str,
    dispatch_attempts: u64,
    redispatches: u64,
    timing: BatchTiming,
}

fn build_structured_output(input: BatchStructuredOutput<'_>) -> String {
    let BatchStructuredOutput {
        run_id,
        total,
        ok,
        failed,
        discussion_ids,
        completed,
        results,
        tokens_used,
        tokens_status,
        dispatch_attempts,
        redispatches,
        timing,
    } = input;
    let status = if completed {
        if ok == total {
            "OK"
        } else if ok > 0 {
            "PARTIAL"
        } else {
            "ERROR"
        }
    } else {
        "PENDING"
    };

    let summary = if completed {
        format!("{}/{} réussies ({} échecs)", ok, total, failed)
    } else {
        format!("{} discussions lancées (fire-and-forget)", total)
    };

    // Use an indexmap-like construction via HashMap since serde_json::Map
    // preserves insertion order as a feature flag we don't rely on.
    let mut data = HashMap::new();
    data.insert(
        "batch_run_id",
        serde_json::Value::String(run_id.to_string()),
    );
    data.insert("total", serde_json::Value::Number(total.into()));
    data.insert("ok", serde_json::Value::Number(ok.into()));
    data.insert("failed", serde_json::Value::Number(failed.into()));
    data.insert(
        "discussion_ids",
        serde_json::Value::Array(
            discussion_ids
                .iter()
                .map(|s| serde_json::Value::String(s.clone()))
                .collect(),
        ),
    );
    data.insert("results", serde_json::Value::Array(results.to_vec()));
    data.insert(
        "tokens_used",
        tokens_used
            .map(serde_json::Value::from)
            .unwrap_or(serde_json::Value::Null),
    );
    data.insert(
        "tokens_status",
        serde_json::Value::String(tokens_status.to_string()),
    );
    data.insert(
        "dispatch_attempts",
        serde_json::Value::Number(dispatch_attempts.into()),
    );
    data.insert(
        "redispatches",
        serde_json::Value::Number(redispatches.into()),
    );
    data.insert(
        "timing",
        serde_json::json!({
            "active_ms": timing.active_ms,
            "wall_ms": timing.wall_ms,
            "estimated_suspension_ms": timing.estimated_suspension_ms,
            "target_active_ms": timing.target_active_ms,
            "max_active_ms": timing.max_active_ms,
            "hard_active_budget_ms": timing.hard_active_budget_ms,
        }),
    );

    // 0.8.5 — canonical Kronn envelope (markers + signal) via the
    // shared formatter. The signal matches the status so consumers can
    // branch via `on_result: [{ contains: "PARTIAL", action: Skip }]`
    // or similar without re-parsing the JSON. Cf.
    // [[project_step_output_homogenisation_0_9_0]].
    super::step_output_format::format_step_output(
        serde_json::to_value(&data).unwrap_or(serde_json::Value::Null),
        status,
        &summary,
        None,
        &[status],
    )
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn hard_budget_follows_the_configured_agent_timeout() {
        // A batch item IS an agent run, so the ceiling the operator set for a
        // run applies here. A local model doing many tool rounds legitimately
        // outlives the old fixed twenty minutes.
        assert_eq!(hard_active_budget(120), Duration::from_secs(120 * 60));
        assert_eq!(hard_active_budget(45), Duration::from_secs(45 * 60));

        // Still a guard: the clamp bounds it to 1..=240 minutes (raised with
        // KT-403 for hard local-model tasks), so neither a zero nor an absurd
        // value can disable the cut-off.
        assert_eq!(hard_active_budget(0), Duration::from_secs(60));
        assert_eq!(hard_active_budget(9_999), Duration::from_secs(240 * 60));
    }

    #[test]
    fn parse_items_json_string_array() {
        let out = parse_items(r#"["EW-1", "EW-2", "EW-3"]"#);
        assert_eq!(out, vec!["EW-1", "EW-2", "EW-3"]);
    }

    #[test]
    fn parse_items_json_object_array_with_id() {
        let out = parse_items(r#"[{"id":"EW-1","title":"foo"},{"id":"EW-2"}]"#);
        assert_eq!(out, vec!["EW-1", "EW-2"]);
    }

    #[test]
    fn parse_items_json_object_array_with_key() {
        let out = parse_items(r#"[{"key":"EW-1"},{"key":"EW-2"}]"#);
        assert_eq!(out, vec!["EW-1", "EW-2"]);
    }

    #[test]
    fn parse_items_plain_newline() {
        let out = parse_items("EW-1\nEW-2\nEW-3");
        assert_eq!(out, vec!["EW-1", "EW-2", "EW-3"]);
    }

    #[test]
    fn parse_items_plain_comma() {
        let out = parse_items("EW-1, EW-2, EW-3");
        assert_eq!(out, vec!["EW-1", "EW-2", "EW-3"]);
    }

    #[test]
    fn parse_items_object_with_inner_array_field() {
        // Shape 3: `{"tickets":[...]}` — the common output of an Agent step
        // with Structured output_format that puts the list inside `data`.
        let out = parse_items(r#"{"tickets":["EW-1","EW-2","EW-3"]}"#);
        assert_eq!(out, vec!["EW-1", "EW-2", "EW-3"]);
    }

    #[test]
    fn parse_items_full_envelope_with_array_in_data() {
        // Shape 4: full `{data:{tickets:[...]},status,summary}` envelope.
        // Happens when items_from is `{{steps.X}}` rather than `{{steps.X.data}}`.
        let out =
            parse_items(r#"{"data":{"tickets":["EW-1","EW-2"]},"status":"OK","summary":"2"}"#);
        assert_eq!(out, vec!["EW-1", "EW-2"]);
    }

    #[test]
    fn parse_items_envelope_with_data_as_direct_array() {
        // Shape 4 variant: data IS the array directly.
        let out = parse_items(r#"{"data":["EW-1","EW-2","EW-3"],"status":"OK","summary":"3"}"#);
        assert_eq!(out, vec!["EW-1", "EW-2", "EW-3"]);
    }

    #[test]
    fn parse_items_dedupe_preserves_order() {
        let out = parse_items("EW-1\nEW-2\nEW-1\nEW-3");
        assert_eq!(out, vec!["EW-1", "EW-2", "EW-3"]);
    }

    #[test]
    fn parse_items_empty() {
        assert!(parse_items("").is_empty());
        assert!(parse_items("   \n\n  ").is_empty());
        assert!(parse_items("[]").is_empty());
    }

    #[test]
    fn render_qp_prompt_substitutes_first_var() {
        let out = render_qp_prompt(
            "Analyse {{ticket}} en profondeur",
            Some("ticket"),
            "EW-1234",
        );
        assert_eq!(out, "Analyse EW-1234 en profondeur");
    }

    #[test]
    fn render_qp_prompt_no_var_returns_template_as_is() {
        let out = render_qp_prompt("Static template", None, "EW-1234");
        assert_eq!(out, "Static template");
    }

    // ── 2026-06-24 — injected-context marker (UI collapsible card) ──

    #[test]
    fn small_value_is_not_wrapped() {
        // A short id/key stays inline — no card for trivia.
        assert_eq!(wrap_injected_context("EW-1234", "ticket"), "EW-1234");
        let out = render_qp_prompt("Analyse {{ticket}}", Some("ticket"), "EW-1234");
        assert!(
            !out.contains("kronn:context"),
            "small value must not be wrapped: {out}"
        );
    }

    #[test]
    fn large_value_is_wrapped_with_title() {
        let big = "Description du ticket : ".to_string() + &"bla ".repeat(200); // >400 chars
        let wrapped = wrap_injected_context(&big, "ticket");
        assert!(
            wrapped.starts_with("<!-- kronn:context title=\"ticket\" -->"),
            "{}",
            &wrapped[..80]
        );
        assert!(wrapped.ends_with("<!-- /kronn:context -->"));
        assert!(wrapped.contains(&big), "inner content preserved verbatim");
    }

    #[test]
    fn large_value_wrapped_through_render() {
        let big = "x".repeat(500);
        let out = render_qp_prompt("## Le ticket\n{{ticket}}\n## Méthode", Some("ticket"), &big);
        assert!(
            out.contains("<!-- kronn:context title=\"ticket\" -->"),
            "render must wrap the big injected value"
        );
        // surrounding instructions stay outside the marker
        assert!(out.starts_with("## Le ticket"));
        assert!(out.trim_end().ends_with("## Méthode"));
    }

    #[test]
    fn wrap_is_not_doubled_and_title_sanitized() {
        let big = "y".repeat(500);
        let once = wrap_injected_context(&big, "a\"b<c>");
        // title quotes/angle-brackets neutralised
        assert!(once.contains("title=\"a'bc\""), "{}", &once[..60]);
        // already-wrapped → not wrapped again
        assert_eq!(wrap_injected_context(&once, "ticket"), once);
    }

    #[test]
    fn render_template_vars_wraps_only_large_values() {
        let mut vars = HashMap::new();
        vars.insert("key".to_string(), "EW-9".to_string()); // small → inline
        vars.insert("body".to_string(), "z".repeat(500)); // large → carded
        let out = render_qp_template_vars("{{key}} :: {{body}}", &vars);
        assert!(out.contains("EW-9"), "small value inline");
        assert!(!out.contains("title=\"key\""), "small value not carded");
        assert!(out.contains("title=\"body\""), "large value carded");
    }

    // ── Multi-variable batch items (object shape) ───────────────────────

    #[test]
    fn parse_items_rich_preserves_objects() {
        let items =
            parse_items_rich(r#"[{"id":"EW-1","summary":"S1"},{"id":"EW-2","summary":"S2"}]"#);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "EW-1");
        assert_eq!(items[0]["summary"], "S1");
        assert_eq!(items[1]["id"], "EW-2");
    }

    #[test]
    fn parse_items_rich_unwraps_envelope_of_objects() {
        let items = parse_items_rich(r#"{"data":{"items":[{"id":"EW-9","x":1}]},"status":"OK"}"#);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "EW-9");
    }

    #[test]
    fn parse_items_rich_string_array_back_compat() {
        let items = parse_items_rich(r#"["EW-1","EW-2"]"#);
        assert_eq!(
            items,
            vec![serde_json::json!("EW-1"), serde_json::json!("EW-2")]
        );
    }

    #[test]
    fn item_object_maps_fields_to_vars_and_picks_id_title() {
        let item = serde_json::json!({"id":"EW-1234","descriptionWiki":"h2. Hi","summary":"Sum"});
        let (vars, title) = item_to_vars_and_title(&item, Some("ticketId"), "Triage", 0);
        assert_eq!(title, "EW-1234"); // clean title from `id`, not the whole payload
        assert_eq!(vars.get("descriptionWiki").unwrap(), "h2. Hi");
        assert_eq!(vars.get("summary").unwrap(), "Sum");
        let prompt = render_qp_template_vars("## {{id}}\n{{descriptionWiki}} — {{summary}}", &vars);
        assert_eq!(prompt, "## EW-1234\nh2. Hi — Sum");
    }

    #[test]
    fn item_object_explicit_title_overrides_id() {
        let item = serde_json::json!({"_title":"Joli titre","id":"EW-1","v":"x"});
        let (vars, title) = item_to_vars_and_title(&item, Some("first"), "Triage", 2);
        assert_eq!(title, "Joli titre");
        assert!(!vars.contains_key("_title")); // reserved, not injected as a var
        assert_eq!(vars.get("id").unwrap(), "EW-1");
    }

    #[test]
    fn item_object_without_id_falls_back_to_indexed_title() {
        let item = serde_json::json!({"foo":"bar"});
        let (_vars, title) = item_to_vars_and_title(&item, None, "Triage", 4);
        assert_eq!(title, "Triage #5");
    }

    #[test]
    fn item_string_fills_first_var_and_is_title() {
        let item = serde_json::json!("EW-777");
        let (vars, title) = item_to_vars_and_title(&item, Some("ticketId"), "Triage", 0);
        assert_eq!(title, "EW-777");
        assert_eq!(vars.get("ticketId").unwrap(), "EW-777");
    }

    #[test]
    fn json_scalar_to_string_handles_kinds() {
        assert_eq!(json_scalar_to_string(&serde_json::json!("s")), "s");
        assert_eq!(json_scalar_to_string(&serde_json::json!(42)), "42");
        assert_eq!(json_scalar_to_string(&serde_json::json!(true)), "true");
        assert_eq!(json_scalar_to_string(&serde_json::Value::Null), "");
        assert_eq!(
            json_scalar_to_string(&serde_json::json!(["a", "b"])),
            r#"["a","b"]"#
        );
    }

    // 0.8.5 — outputs go through the canonical Kronn envelope
    // (markers + signal). These tests parse via `parse_envelope_for_test`
    // so a future format tweak only changes the helper, not 20 tests.
    use super::super::step_output_format::parse_envelope_for_test;

    #[test]
    fn pack_repo_path_precondition_fails_closed_before_child_creation() {
        let missing = std::env::temp_dir().join(format!(
            "kronn-missing-pack-worktree-{}",
            uuid::Uuid::new_v4()
        ));
        let items = vec![serde_json::json!({
            "pack": "p1",
            "repo_path": missing,
            "context_digest": "model-controlled-and-insufficient"
        })];

        let error = validate_item_repo_paths(&items).unwrap_err();

        assert!(error.starts_with("PACK PRECONDITION FAIL:"));
        assert!(error.contains("no child discussion was created"));
    }

    #[test]
    fn pack_repo_path_precondition_accepts_a_real_git_worktree_and_ignores_unrelated_items() {
        let fixture = tempfile::tempdir().unwrap();
        let output = crate::core::cmd::git_cmd()
            .args(["init"])
            .current_dir(fixture.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let items = vec![
            serde_json::json!({"repo_path": fixture.path()}),
            serde_json::json!({"ordinary": "batch item"}),
        ];

        validate_item_repo_paths(&items).unwrap();
    }

    #[test]
    fn build_structured_output_ok() {
        let discussion_ids = ["d1".into(), "d2".into(), "d3".into()];
        let out = build_structured_output(BatchStructuredOutput {
            run_id: "run-1",
            total: 3,
            ok: 3,
            failed: 0,
            discussion_ids: &discussion_ids,
            completed: true,
            results: &[],
            tokens_used: Some(42),
            tokens_status: "measured",
            dispatch_attempts: 3,
            redispatches: 0,
            timing: BatchTiming::zero(),
        });
        let v = parse_envelope_for_test(&out);
        assert_eq!(v["status"], "OK");
        assert_eq!(v["data"]["total"], 3);
        assert_eq!(v["data"]["ok"], 3);
        assert_eq!(v["data"]["failed"], 0);
        assert_eq!(v["data"]["batch_run_id"], "run-1");
        assert_eq!(v["data"]["discussion_ids"].as_array().unwrap().len(), 3);
        assert_eq!(v["data"]["tokens_used"], 42);
        assert_eq!(v["data"]["tokens_status"], "measured");
        assert_eq!(v["data"]["dispatch_attempts"], 3);
        assert_eq!(v["data"]["redispatches"], 0);
        // Canonical envelope must also carry the matching SIGNAL line so
        // `on_result.contains` rules can branch on status.
        assert!(out.contains("[SIGNAL: OK]"));
    }

    #[test]
    fn build_structured_output_partial() {
        let out = build_structured_output(BatchStructuredOutput {
            run_id: "run-1",
            total: 5,
            ok: 3,
            failed: 2,
            discussion_ids: &[],
            completed: true,
            results: &[],
            tokens_used: None,
            tokens_status: "unavailable_children_not_measured",
            dispatch_attempts: 7,
            redispatches: 2,
            timing: BatchTiming::zero(),
        });
        let v = parse_envelope_for_test(&out);
        assert_eq!(v["status"], "PARTIAL");
        assert!(out.contains("[SIGNAL: PARTIAL]"));
    }

    #[test]
    fn build_structured_output_error() {
        let out = build_structured_output(BatchStructuredOutput {
            run_id: "run-1",
            total: 5,
            ok: 0,
            failed: 5,
            discussion_ids: &[],
            completed: true,
            results: &[],
            tokens_used: None,
            tokens_status: "unavailable_children_not_measured",
            dispatch_attempts: 5,
            redispatches: 0,
            timing: BatchTiming::zero(),
        });
        let v = parse_envelope_for_test(&out);
        assert_eq!(v["status"], "ERROR");
        assert!(out.contains("[SIGNAL: ERROR]"));
    }

    #[test]
    fn build_structured_output_pending_fire_and_forget() {
        let out = build_structured_output(BatchStructuredOutput {
            run_id: "run-1",
            total: 5,
            ok: 0,
            failed: 0,
            discussion_ids: &[],
            completed: false,
            results: &[],
            tokens_used: None,
            tokens_status: "pending",
            dispatch_attempts: 0,
            redispatches: 0,
            timing: BatchTiming::zero(),
        });
        let v = parse_envelope_for_test(&out);
        assert_eq!(v["status"], "PENDING");
        assert!(v["data"]["tokens_used"].is_null());
        assert_eq!(v["data"]["tokens_status"], "pending");
        assert!(out.contains("[SIGNAL: PENDING]"));
    }

    #[tokio::test]
    async fn collect_batch_results_preserves_eight_large_payloads_and_order() {
        let db = Database::open_in_memory().expect("in-memory DB");
        let discussion_ids: Vec<String> = (0..8).map(|index| format!("disc-{index}")).collect();
        let items: Vec<serde_json::Value> = (0..8)
            .map(|index| serde_json::json!({"pack": index}))
            .collect();
        let ids_for_insert = discussion_ids.clone();
        let items_for_collect = items.clone();
        let collected = db
            .with_conn(move |conn| -> anyhow::Result<_> {
                let now = chrono::Utc::now().to_rfc3339();
                for (index, discussion_id) in ids_for_insert.iter().enumerate() {
                    conn.execute(
                        "INSERT INTO discussions (id, title, agent, language, created_at, updated_at) VALUES (?1, ?2, 'ClaudeCode', 'fr', ?3, ?3)",
                        rusqlite::params![discussion_id, format!("Pack {index}"), now],
                    )?;
                    let payload = format!("pack-{index}:{}", "x".repeat(105 * 1024));
                    conn.execute(
                        "INSERT INTO messages (id, discussion_id, role, channel, content, agent_type, timestamp, sort_order, tokens_used) VALUES (?1, ?2, 'Agent', 'main', ?3, 'ClaudeCode', ?4, 1, ?5)",
                        rusqlite::params![format!("msg-{index}"), discussion_id, payload, now, ((index + 1) * 10) as i64],
                    )?;
                }
                collect_batch_results(conn, &ids_for_insert, &items_for_collect)
            })
            .await
            .expect("collect batch results");

        assert_eq!(collected.results.len(), 8);
        assert_eq!(collected.measured_tokens, 360);
        assert_eq!(collected.tokens_status, "measured");
        let output = build_structured_output(BatchStructuredOutput {
            run_id: "run-large",
            total: 8,
            ok: 8,
            failed: 0,
            discussion_ids: &discussion_ids,
            completed: true,
            results: &collected.results,
            tokens_used: Some(collected.measured_tokens),
            tokens_status: collected.tokens_status,
            dispatch_attempts: collected.dispatch_attempts,
            redispatches: collected.redispatches,
            timing: BatchTiming::zero(),
        });
        let envelope = parse_envelope_for_test(&output);
        let detail_sum: u64 = envelope["data"]["results"]
            .as_array()
            .expect("results array")
            .iter()
            .filter_map(|result| result["tokens_used"].as_u64())
            .sum();
        assert_eq!(envelope["data"]["tokens_used"], detail_sum);
        let mut downstream = TemplateContext::new();
        downstream.set_step_output("reviewers", &output);
        let rendered = downstream
            .render("{{steps.reviewers.data.results}}")
            .expect("downstream deterministic template");
        let parsed: Vec<serde_json::Value> =
            serde_json::from_str(&rendered).expect("Exec-compatible JSON array");
        assert_eq!(parsed.len(), 8);
        for (index, result) in collected.results.iter().enumerate() {
            assert_eq!(result["index"], index);
            assert_eq!(result["discussion_id"], discussion_ids[index]);
            assert_eq!(result["item"], items[index]);
            let output = result["output"].as_str().expect("full output string");
            assert!(output.len() > 100 * 1024);
            assert!(output.starts_with(&format!("pack-{index}:")));
            assert_eq!(result["tokens_used"], ((index + 1) * 10) as u64);
        }
    }

    #[test]
    fn collection_exposes_every_paid_dispatch_attempt_and_redispatch() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO discussions (id, title, created_at, updated_at)
             VALUES ('d-cost', 'Cost', 'now', 'now');
             INSERT INTO messages (
                 id, discussion_id, role, content, timestamp, sort_order, tokens_used
             ) VALUES
                 ('u-cost', 'd-cost', 'User', 'go', 'now', 0, 0),
                 ('a-cost', 'd-cost', 'Agent', 'done', 'now', 1, 42);
             INSERT INTO agent_dispatch_jobs (
                 id, discussion_id, trigger_message_id, trigger_sort_order,
                 dedupe_key, status, attempts, turn_attempts, available_at,
                 created_at, updated_at, completed_at
             ) VALUES (
                 'job-cost', 'd-cost', 'u-cost', 0, 'cost', 'Completed', 3, 2,
                 'now', 'now', 'now', 'now'
             );",
        )
        .unwrap();

        let collected =
            collect_batch_results(&conn, &["d-cost".into()], &[serde_json::json!({"pack": 1})])
                .unwrap();

        assert_eq!(collected.dispatch_attempts, 3);
        assert_eq!(collected.redispatches, 2);
        assert_eq!(collected.results[0]["dispatch"]["attempts"], 3);
        assert_eq!(collected.results[0]["dispatch"]["turn_attempts"], 2);
        assert_eq!(collected.results[0]["dispatch"]["redispatches"], 2);
    }

    // ─── E2E tests for `execute_batch_quick_prompt_step` ─────────────────────
    //
    // These exercise the full pipeline (template render → QP load → durable
    // dispatch fan-out → optional WS wait → structured output) against an
    // in-memory DB. The test state intentionally does not start the durable
    // dispatcher: jobs remain queued unless the test synthesizes the terminal
    // BatchRunFinished event, which makes cancellation assertions deterministic.
    //
    // The original TD-20260510 (memory `project_batch_workflows`) called for
    // "an E2E test on `execute_batch_quick_prompt_step` full flow with mocked
    // WS" — this is that test, paired with the fire-and-forget variant that
    // exercises everything except the WS wait.

    use crate::core::config::default_config;
    use crate::db::Database;
    use crate::{AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
    use std::sync::Arc;
    use tokio::sync::RwLock;

    fn e2e_state() -> AppState {
        let db = Arc::new(Database::open_in_memory().expect("in-memory DB"));
        let config_arc = Arc::new(RwLock::new(default_config()));
        AppState::new_defaults(config_arc, db, DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    /// Insert a minimal QP with a single variable named `ticket`. The batch
    /// items get substituted into `{{ticket}}` at render time.
    async fn seed_qp(state: &AppState) -> QuickPrompt {
        use chrono::Utc;
        let qp = QuickPrompt {
            id: "qp-e2e".into(),
            pinned: false,
            name: "Analyse ticket".into(),
            icon: "🎯".into(),
            prompt_template: "Analyse le ticket {{ticket}} en profondeur.".into(),
            variables: vec![PromptVariable {
                name: "ticket".into(),
                label: "Ticket".into(),
                placeholder: "EW-1234".into(),
                description: Some("Ticket ID".into()),
                required: true,
                pattern: None,
                source: Default::default(),
                source_ref: None,
                allow_manual_override: false,
                control: None,
            }],
            agent: AgentType::ClaudeCode,
            connection_id: None,
            project_id: None,
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
            tier: ModelTier::Default,
            agent_settings: None,
            description: "E2E test QP".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let qp_for_insert = qp.clone();
        state
            .db
            .with_conn(move |conn| {
                crate::db::quick_prompts::insert_quick_prompt(conn, &qp_for_insert)
            })
            .await
            .expect("insert QP");
        qp
    }

    /// Insert a placeholder Workflow + a parent linear WorkflowRun so the
    /// step has something to attach its child batch run to. Returns the run id.
    async fn seed_parent_run(state: &AppState) -> String {
        use chrono::Utc;
        let wf_id = "wf-e2e".to_string();
        let workflow = Workflow {
            refs: Default::default(),
            retention: None,
            project_scope: None,
            pinned: false,
            id: wf_id.clone(),
            name: "E2E parent workflow".into(),
            project_id: None,
            trigger: WorkflowTrigger::Manual,
            steps: vec![],
            actions: vec![],
            safety: WorkflowSafety {
                sandbox: false,
                max_files: None,
                max_lines: None,
                require_approval: false,
            },
            workspace_config: None,
            concurrency_limit: None,
            concurrency_key: None,
            enabled: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            guards: None,
            artifacts: std::collections::HashMap::new(),
            on_failure: vec![],
            exec_allowlist: vec![],
            variables: vec![],
        };
        let run_id = "run-parent-e2e".to_string();
        let parent_run = WorkflowRun {
            outcome: None,
            id: run_id.clone(),
            workflow_id: wf_id.clone(),
            status: RunStatus::Running,
            trigger_context: None,
            step_results: vec![],
            tokens_used: 0,
            shadow_tokens_used: 0,
            workspace_path: None,
            started_at: Utc::now(),
            finished_at: None,
            run_type: "linear".into(),
            batch_total: 0,
            batch_completed: 0,
            batch_failed: 0,
            batch_no_response: 0,
            batch_name: None,
            parent_run_id: None,
            state: std::collections::HashMap::new(),
            produced_branches: vec![],
            concurrency_key: None,
            triggered_by_run_id: None,
            project_id: None,
            parent_workflow_id: None,
            parent_workflow_name: None,
            parent_run_started_at: None,
        };
        let snapshot_run_id = run_id.clone();
        let snapshot_secret = state
            .config
            .read()
            .await
            .encryption_secret
            .clone()
            .expect("test encryption secret");
        state
            .db
            .with_conn(move |conn| -> anyhow::Result<()> {
                crate::db::workflows::insert_workflow(conn, &workflow)?;
                crate::db::workflows::insert_run(conn, &parent_run)?;
                let key = crate::core::crypto::parse_secret(&snapshot_secret)
                    .map_err(anyhow::Error::msg)?;
                let values = std::collections::HashMap::new();
                let provenance = Vec::new();
                crate::db::execution_variable_snapshots::insert(
                    conn,
                    crate::db::execution_variable_snapshots::NewSnapshot {
                        run_kind: "workflow",
                        run_id: &snapshot_run_id,
                        project_id: None,
                        environment_ref: "project_mcp_configs",
                        resolved_at: Utc::now(),
                        retention_days: 30,
                        expires_at: Some(Utc::now() + chrono::Duration::days(30)),
                        values: &values,
                        provenance: &provenance,
                    },
                    &key,
                )?;
                Ok(())
            })
            .await
            .expect("insert workflow + parent run");
        run_id
    }

    async fn seed_parent_workspace(state: &AppState, run_id: &str, path: &str) {
        let run_id = run_id.to_string();
        let path = path.to_string();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE workflow_runs SET workspace_path = ?2 WHERE id = ?1",
                    rusqlite::params![run_id, path],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    /// Build a minimal `BatchQuickPrompt` step pointing at the seeded QP.
    fn batch_step(qp_id: &str, wait_for_completion: bool) -> WorkflowStep {
        WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            step_type: StepType::BatchQuickPrompt,
            output_format: StepOutputFormat::default(),
            description: None,
            name: "batch_e2e".into(),
            agent: AgentType::ClaudeCode,
            prompt_template: String::new(),
            mode: StepMode::Normal,
            mcp_config_ids: vec![],
            agent_settings: None,
            on_result: vec![],
            on_timeout: None,
            stall_timeout_secs: None,
            retry: None,
            delay_after_secs: None,
            skill_ids: vec![],
            external_effect: false,
            shadows: Vec::new(),
            shadow_merge: None,
            profile_ids: vec![],
            directive_ids: vec![],
            batch_quick_prompt_id: Some(qp_id.into()),
            batch_items_from: Some(r#"["EW-1","EW-2","EW-3"]"#.into()),
            batch_wait_for_completion: Some(wait_for_completion),
            batch_max_items: Some(10),
            batch_workspace_mode: Some("Direct".into()),
            batch_chain_prompt_ids: vec![],
            batch_concurrent_limit: Some(2),
            quick_api_id: None,
            notify_config: None,
            api_plugin_slug: None,
            api_config_id: None,
            api_endpoint_path: None,
            api_method: None,
            api_path_params: None,
            api_query: None,
            api_headers: None,
            api_body: None,
            api_extract: None,
            api_pagination: None,
            api_timeout_ms: None,
            api_max_retries: None,
            api_output_var: None,
            api_response: None,
            gate_message: None,
            gate_request_changes_target: None,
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
        }
    }

    /// KT-2209 — an Isolated step on a project that is not a git repository
    /// fails before any child is stored, as the HTTP and MCP launches refuse.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_isolated_batch_step_on_a_non_git_project_stores_no_child() {
        let state = e2e_state();
        let plain = tempfile::tempdir().unwrap();
        // git searches upward for a repository: a temp dir inside a checkout
        // (as on the integration host) would make this folder look like one. A
        // `.git` file pointing at nothing stops that search.
        std::fs::write(plain.path().join(".git"), "gitdir: missing-repository\n").unwrap();
        let path = plain.path().to_string_lossy().into_owned();
        let qp = seed_qp(&state).await;
        let qp_id = qp.id.clone();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('p-plain', 'Plain', ?1, 'now', 'now')",
                    [&path],
                )?;
                conn.execute(
                    "UPDATE quick_prompts SET project_id = 'p-plain' WHERE id = ?1",
                    [&qp_id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let parent_run_id = seed_parent_run(&state).await;
        let mut step = batch_step(&qp.id, false);
        step.batch_workspace_mode = Some("Isolated".into());

        let outcome = execute_batch_quick_prompt_step(
            &step,
            &parent_run_id,
            state.clone(),
            &TemplateContext::new(),
        )
        .await;

        assert_eq!(
            outcome.result.status,
            RunStatus::Failed,
            "{}",
            outcome.result.output
        );
        assert!(
            outcome.result.output.contains("Isolated needs a commit"),
            "{}",
            outcome.result.output
        );
        let children = state
            .db
            .with_conn(|conn| {
                Ok(
                    conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                )
            })
            .await
            .unwrap();
        assert_eq!(children, 0, "no child was stored");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn execute_batch_quick_prompt_step_fire_and_forget_full_pipeline() {
        // Tests the full happy path EXCEPT the WS wait loop:
        //   template render → QP load → create_batch_run → fan-out spawn →
        //   structured output with status=PENDING.
        let state = e2e_state();
        let qp = seed_qp(&state).await;
        let parent_run_id = seed_parent_run(&state).await;
        let step = batch_step(&qp.id, /* wait */ false);
        let ctx = TemplateContext::new();

        let outcome =
            execute_batch_quick_prompt_step(&step, &parent_run_id, state.clone(), &ctx).await;

        // ─ Step-level assertions
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "fire-and-forget should always return Success once the spawn loop fires: {}",
            outcome.result.output
        );
        let envelope = parse_envelope_for_test(&outcome.result.output);
        assert_eq!(
            envelope["status"], "PENDING",
            "wait_for_completion=false must produce PENDING (caller knows it's racing)"
        );
        let data = &envelope["data"];
        assert_eq!(data["total"], 3, "3 items in batch_items_from → 3 children");
        assert_eq!(data["ok"], 0, "no completion info yet in fire-and-forget");
        assert_eq!(data["failed"], 0);
        assert!(data["batch_run_id"].is_string());
        assert_eq!(data["discussion_ids"].as_array().unwrap().len(), 3);

        // ─ DB-level assertions: the child batch run + 3 child discussions exist
        let parent_id_for_query = parent_run_id.clone();
        let (child_run, disc_count) = state
            .db
            .with_conn(move |conn| -> anyhow::Result<_> {
                let children = conn
                    .prepare("SELECT id, batch_total FROM workflow_runs WHERE parent_run_id = ?1")?
                    .query_map(rusqlite::params![parent_id_for_query], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                assert_eq!(children.len(), 1, "exactly one child batch run");
                let (child_id, batch_total) = children.into_iter().next().unwrap();
                let disc_count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM discussions WHERE workflow_run_id = ?1",
                    rusqlite::params![child_id],
                    |row| row.get(0),
                )?;
                Ok(((child_id, batch_total), disc_count))
            })
            .await
            .expect("DB readback");
        assert_eq!(child_run.1, 3, "child batch_total = number of items");
        assert_eq!(disc_count, 3, "one discussion row per batch item");
    }

    #[tokio::test]
    async fn fire_and_forget_from_isolated_parent_fails_before_creating_children() {
        let state = e2e_state();
        let qp = seed_qp(&state).await;
        let parent_run_id = seed_parent_run(&state).await;
        seed_parent_workspace(
            &state,
            &parent_run_id,
            "/repo/.kronn/worktrees/parent-owned",
        )
        .await;
        let step = batch_step(&qp.id, false);

        let outcome = execute_batch_quick_prompt_step(
            &step,
            &parent_run_id,
            state.clone(),
            &TemplateContext::new(),
        )
        .await;

        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(outcome.result.output.contains("fire-and-forget is unsafe"));
        let parent = parent_run_id.clone();
        let child_count: i64 = state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM workflow_runs WHERE parent_run_id = ?1",
                    [parent],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(child_count, 0);
    }

    // KT-2057 — a resumed run has no preflight: the step itself refuses a
    // batch whose items would run on a keyless connection, before any item.
    #[tokio::test]
    async fn a_batch_on_a_keyless_connection_fails_before_creating_children() {
        let state = e2e_state();
        let now = chrono::Utc::now();
        let connection = crate::models::ExternalApiConnection {
            id: "conn-batch-or".into(),
            display_name: "Batch OpenRouter".into(),
            mention_alias: "batch-or".into(),
            endpoint: Some("https://openrouter.invalid/api/v1".into()),
            credential_slug: "credential-conn-batch-or".into(),
            origin_preset: crate::models::ExternalApiConnectionPreset::OpenRouter,
            economy_model: None,
            default_model: Some("vendor/model".into()),
            reasoning_model: None,
            created_at: now,
            updated_at: now,
            image_model: None,
            video_model: None,
            decision_model: None,
            tools_enabled: None,
            media_endpoint: None,
        };
        state
            .db
            .with_conn(move |conn| crate::db::external_api_connections::insert(conn, &connection))
            .await
            .unwrap();
        let mut qp = seed_qp(&state).await;
        qp.agent = AgentType::Custom;
        qp.connection_id = Some("conn-batch-or".into());
        let updated = qp.clone();
        state
            .db
            .with_conn(move |conn| crate::db::quick_prompts::update_quick_prompt(conn, &updated))
            .await
            .unwrap();
        let parent_run_id = seed_parent_run(&state).await;
        let step = batch_step(&qp.id, true);

        let outcome = execute_batch_quick_prompt_step(
            &step,
            &parent_run_id,
            state.clone(),
            &TemplateContext::new(),
        )
        .await;

        assert_eq!(outcome.result.status, RunStatus::Failed);
        let output = &outcome.result.output;
        assert!(
            output.starts_with("preflight_failed:")
                && output.contains("Batch OpenRouter")
                && output.contains("no API key"),
            "{output}"
        );
        let parent = parent_run_id.clone();
        let child_count: i64 = state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM workflow_runs WHERE parent_run_id = ?1",
                    [parent],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(child_count, 0);
    }

    #[tokio::test]
    async fn active_budget_expiry_cancels_and_settles_all_eight_children() {
        let state = e2e_state();
        let qp = seed_qp(&state).await;
        let parent_run_id = seed_parent_run(&state).await;
        let mut step = batch_step(&qp.id, /* wait */ true);
        step.batch_items_from = Some(
            serde_json::to_string(
                &(1..=8)
                    .map(|index| format!("EW-{index}"))
                    .collect::<Vec<_>>(),
            )
            .unwrap(),
        );
        step.batch_max_items = Some(8);
        step.batch_concurrent_limit = Some(8);

        let outcome = execute_batch_quick_prompt_step_with_budget(
            &step,
            &parent_run_id,
            state.clone(),
            &TemplateContext::new(),
            Duration::from_millis(20),
        )
        .await;

        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.output.contains("LATENCY_BUDGET_EXCEEDED"),
            "unexpected failure: {}",
            outcome.result.output
        );

        let parent = parent_run_id.clone();
        state
            .db
            .with_conn(move |conn| -> anyhow::Result<()> {
                let child_run_id: String = conn.query_row(
                    "SELECT id FROM workflow_runs WHERE parent_run_id = ?1",
                    [parent],
                    |row| row.get(0),
                )?;
                let counts: (i64, i64, i64) = conn.query_row(
                    "SELECT
                       COUNT(*),
                       SUM(CASE WHEN status = 'Cancelled'
                                      AND completed_at IS NOT NULL
                                      AND last_error = 'LATENCY_BUDGET_EXCEEDED'
                                THEN 1 ELSE 0 END),
                       SUM(CASE WHEN status IN ('Pending', 'Running') THEN 1 ELSE 0 END)
                     FROM agent_dispatch_jobs WHERE group_id = ?1",
                    [&child_run_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
                let awaiting: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM discussions
                     WHERE workflow_run_id = ?1 AND awaiting_agent = 1",
                    [&child_run_id],
                    |row| row.get(0),
                )?;
                let child_status: String = conn.query_row(
                    "SELECT status FROM workflow_runs WHERE id = ?1",
                    [&child_run_id],
                    |row| row.get(0),
                )?;

                assert_eq!(
                    counts.0, 8,
                    "the integration fixture must fan out eight jobs"
                );
                assert_eq!(counts.1, 8, "all eight jobs must be durably cancelled");
                assert_eq!(counts.2, 0, "no child may remain able to consume tokens");
                assert_eq!(awaiting, 0, "no discussion may retain a false spinner");
                assert_eq!(child_status, "Cancelled");
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn execute_batch_quick_prompt_step_wait_for_completion_with_mocked_ws() {
        // Tests the WAIT path: a watchdog task synthesizes the
        // `BatchRunFinished` WS event (which would normally come from the last
        // agent's `make_agent_stream` completion in production) so the step
        // can return without waiting on real agents.
        let state = e2e_state();
        let qp = seed_qp(&state).await;
        let parent_run_id = seed_parent_run(&state).await;
        let step = batch_step(&qp.id, /* wait */ true);
        let ctx = TemplateContext::new();

        // Watchdog: polls the DB for the child batch run id, then emits a
        // BatchRunFinished with that id. This stands in for the real
        // `increment_batch_progress` → WS broadcast path.
        let watch_state = state.clone();
        let watch_parent_id = parent_run_id.clone();
        let watchdog = tokio::spawn(async move {
            // Up to ~2s to find the child — `create_batch_run` runs inside a
            // single `with_conn` transaction so it lands very fast.
            for _ in 0..40 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                let parent = watch_parent_id.clone();
                let child = watch_state
                    .db
                    .with_conn(move |conn| -> anyhow::Result<Option<String>> {
                        let id: Option<String> = conn
                            .query_row(
                                "SELECT id FROM workflow_runs WHERE parent_run_id = ?1 LIMIT 1",
                                rusqlite::params![parent],
                                |row| row.get(0),
                            )
                            .ok();
                        Ok(id)
                    })
                    .await
                    .ok()
                    .flatten();
                if let Some(child_id) = child {
                    // Tiny extra delay so the step's ws_broadcast.subscribe()
                    // is definitely listening — without this the message can
                    // land *before* the subscribe() call returns.
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    let _ = watch_state.ws_broadcast.send(WsMessage::BatchRunFinished {
                        run_id: child_id,
                        discussion_id: "any".into(),
                        batch_name: Some("e2e".into()),
                        batch_total: 3,
                        batch_completed: 3,
                        batch_failed: 0,
                    });
                    return;
                }
            }
            panic!("Watchdog never saw a child batch run materialise within 2s");
        });

        let outcome =
            execute_batch_quick_prompt_step(&step, &parent_run_id, state.clone(), &ctx).await;
        watchdog.await.expect("watchdog finished cleanly");

        // ─ The wait completed and propagated the counters from our synthesized event.
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "all 3 children OK → step Success (success = at-least-one OK)"
        );
        let envelope = parse_envelope_for_test(&outcome.result.output);
        assert_eq!(envelope["status"], "OK", "3 ok / 0 failed → OK envelope");
        assert_eq!(envelope["data"]["total"], 3);
        assert_eq!(envelope["data"]["ok"], 3);
        assert_eq!(envelope["data"]["failed"], 0);
    }

    const SESSION_LIMIT: &str = "[Agent provider error] You've hit your session limit · resets 9:40pm (Europe/Paris) (HTTP 429; terminal_reason=api_error)";

    fn child_result(status: &str, error: Option<&str>, kind: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "output": null,
            "dispatch": { "status": status, "last_error": error, "failure_kind": kind },
        })
    }

    #[test]
    fn a_batch_refused_for_quota_everywhere_owes_its_parent_a_wait() {
        let now = chrono::Utc::now();
        let wait = quota_wait_of_batch(
            &[
                child_result("Failed", Some(SESSION_LIMIT), Some("quota_exhausted")),
                child_result("Failed", Some(SESSION_LIMIT), None),
                child_result("Failed", None, Some("quota_exhausted")),
            ],
            now,
        )
        .expect("every child was refused for quota");
        assert_eq!(wait.id, None);
        assert!(wait.reset_at.is_some(), "the announced reset is carried");
        assert_eq!(wait.wake_at, None, "the runner plans the wake");
    }

    #[test]
    fn one_child_that_did_not_fail_for_quota_keeps_the_batch_verdict() {
        let now = chrono::Utc::now();
        let refused = child_result("Failed", Some(SESSION_LIMIT), Some("quota_exhausted"));
        for other in [
            child_result("Completed", None, None),
            child_result("Cancelled", None, None),
            child_result("Failed", Some("Agent exited with code 1: panic"), None),
            serde_json::json!({ "output": null, "dispatch": null }),
        ] {
            assert!(quota_wait_of_batch(&[refused.clone(), other], now).is_none());
        }
        assert!(quota_wait_of_batch(&[], now).is_none());
    }

    /// Stands in for the dispatcher: every child's job ends refused for quota
    /// (`one_other_failure`: all but one), then the batch settles 0 ok / 3 failed.
    fn refusing_dispatcher(
        state: &AppState,
        parent_run_id: &str,
        one_other_failure: bool,
    ) -> tokio::task::JoinHandle<()> {
        let watch_state = state.clone();
        let watch_parent_id = parent_run_id.to_string();
        tokio::spawn(async move {
            for _ in 0..40 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                let parent = watch_parent_id.clone();
                let child = watch_state
                    .db
                    .with_conn(move |conn| -> anyhow::Result<Option<String>> {
                        Ok(conn
                            .query_row(
                                "SELECT id FROM workflow_runs WHERE parent_run_id = ?1 LIMIT 1",
                                rusqlite::params![parent],
                                |row| row.get(0),
                            )
                            .ok())
                    })
                    .await
                    .ok()
                    .flatten();
                let Some(child_id) = child else { continue };
                let batch = child_id.clone();
                watch_state
                    .db
                    .with_conn(move |conn| {
                        conn.execute(
                            "UPDATE agent_dispatch_jobs
                             SET status = 'Failed', last_error = ?2, failure_kind = 'quota_exhausted'
                             WHERE discussion_id IN
                                   (SELECT id FROM discussions WHERE workflow_run_id = ?1)",
                            rusqlite::params![batch, SESSION_LIMIT],
                        )?;
                        if one_other_failure {
                            conn.execute(
                                "UPDATE agent_dispatch_jobs
                                 SET last_error = 'Agent exited with code 1: panic', failure_kind = NULL
                                 WHERE id = (SELECT id FROM agent_dispatch_jobs
                                             WHERE discussion_id IN
                                                   (SELECT id FROM discussions WHERE workflow_run_id = ?1)
                                             ORDER BY id LIMIT 1)",
                                rusqlite::params![batch],
                            )?;
                        }
                        Ok(())
                    })
                    .await
                    .unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                let _ = watch_state.ws_broadcast.send(WsMessage::BatchRunFinished {
                    run_id: child_id,
                    discussion_id: "any".into(),
                    batch_name: Some("e2e".into()),
                    batch_total: 3,
                    batch_completed: 0,
                    batch_failed: 3,
                });
                return;
            }
            panic!("Watchdog never saw a child batch run materialise within 2s");
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_batch_whose_children_were_all_refused_for_quota_reports_a_quota_wait() {
        let state = e2e_state();
        let qp = seed_qp(&state).await;
        let parent_run_id = seed_parent_run(&state).await;
        let step = batch_step(&qp.id, /* wait */ true);
        let ctx = TemplateContext::new();

        let watchdog = refusing_dispatcher(&state, &parent_run_id, false);
        let outcome =
            execute_batch_quick_prompt_step(&step, &parent_run_id, state.clone(), &ctx).await;
        watchdog.await.expect("watchdog finished cleanly");

        assert_eq!(outcome.result.status, RunStatus::Failed);
        let wait = outcome.result.quota_wait.expect("the step reads as quota");
        assert!(wait.reset_at.is_some());
        assert!(outcome.condition_action.is_none());
    }

    /// Two children refused for quota, one failed for another reason: the batch
    /// keeps its failed verdict and nothing waits.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_batch_with_one_failure_that_is_not_quota_does_not_wait() {
        let state = e2e_state();
        let qp = seed_qp(&state).await;
        let parent_run_id = seed_parent_run(&state).await;
        let step = batch_step(&qp.id, /* wait */ true);
        let ctx = TemplateContext::new();

        let watchdog = refusing_dispatcher(&state, &parent_run_id, true);
        let outcome =
            execute_batch_quick_prompt_step(&step, &parent_run_id, state.clone(), &ctx).await;
        watchdog.await.expect("watchdog finished cleanly");

        assert_eq!(outcome.result.status, RunStatus::Failed);
        assert!(
            outcome.result.quota_wait.is_none(),
            "one failure is not quota"
        );
        let envelope = parse_envelope_for_test(&outcome.result.output);
        assert_eq!(envelope["data"]["failed"], 3);
        assert_eq!(envelope["data"]["ok"], 0);
    }
}
