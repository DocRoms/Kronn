//! Launch and retry of a batch: the run, its child discussions and their
//! dispatch jobs, in one transaction.
use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;

use super::workflows::{
    batch_base_branch, ensure_batch_placeholder_workflow, get_run, insert_run,
    BATCH_WORKFLOW_PREFIX,
};
use crate::models::*;

/// Resolve the connection from the comparison target. Inherit the Quick Prompt
/// connection only when running its own agent without an explicit override.
pub fn connection_for_batch_item(
    qp_agent: &crate::models::AgentType,
    qp_connection_id: Option<&str>,
    target: Option<&BatchAgentOverride>,
) -> Option<String> {
    match target {
        Some(target) => target.connection_id.clone().or_else(|| {
            (&target.agent == qp_agent)
                .then(|| qp_connection_id.map(str::to_string))
                .flatten()
        }),
        None => qp_connection_id.map(str::to_string),
    }
}

/// Per-item execution target used by Compare mode. Keeping the tier next to
/// the agent is important: two rows may intentionally run the same agent at
/// different model tiers.
pub struct BatchAgentOverride {
    pub agent: crate::models::AgentType,
    pub tier: crate::models::ModelTier,
    pub connection_id: Option<String>,
    /// Concrete model resolved from a named HTTP connection at launch time.
    /// This remains visible even before a reply arrives or when the call fails.
    pub model: Option<String>,
}

/// One row of the batch input — title, fully-rendered prompt, and an
/// optional per-item agent+tier override. The override lets the caller fan
/// out the SAME prompt across MULTIPLE execution targets (Compare mode) —
/// when `None`, the QP's default agent and tier are used.
pub struct BatchItemInput {
    pub title: String,
    pub prompt: String,
    pub agent_override: Option<BatchAgentOverride>,
}

/// Input for [`create_batch_run`]. Everything needed to build a batch
/// workflow run plus its N child discussions in a single transaction.
pub struct CreateBatchRunInput<'a> {
    pub quick_prompt: &'a QuickPrompt,
    /// One entry per child discussion. Title + rendered prompt +
    /// optional per-item agent override (Compare-agents mode). The
    /// caller is responsible for template substitution on the prompt.
    pub items: Vec<BatchItemInput>,
    /// Display name of the batch group, e.g. "Cadrage to-Frame — 10 avr 14:00".
    pub batch_name: Option<String>,
    /// Optional project to attach all child discussions to. Overrides the QP's
    /// default project when set; otherwise falls back to `quick_prompt.project_id`.
    pub project_id: Option<String>,
    /// Parent linear workflow run id when this batch is spawned from a
    /// `BatchQuickPrompt` step. `None` for top-level batches triggered from the UI.
    pub parent_run_id: Option<String>,
    /// Pseudo + avatar for message attribution on the initial user message.
    pub author_pseudo: Option<String>,
    pub author_avatar_email: Option<String>,
    /// Discussion language, e.g. "fr". Falls back to "fr" if empty.
    pub language: String,
    /// Workspace mode for each child discussion. `"Direct"` (default) runs
    /// all children in the project's main working tree — fine for read-only
    /// analysis batches. `"Isolated"` gives each child its own git worktree
    /// and branch, made when its agent is first dispatched (KT-2209,
    /// `api/discussions/streaming.rs`), named after the title and the
    /// discussion id. Essential when the agents write code in parallel,
    /// otherwise they clobber each other in the main tree.
    pub workspace_mode: String,
    /// KT-2209 — the commit an Isolated child's worktree starts from. `None`:
    /// the project's default branch. Kept in the run's `trigger_context`
    /// (`base_branch`), where the dispatch reads it back.
    pub base_branch: Option<String>,
    pub chain_prompt_ids: Vec<String>,
    pub chain_batch_items: Vec<Option<String>>,
    pub group_concurrency_limit: Option<u32>,
}

/// Result of [`create_batch_run`] — the ids the caller needs to fan out or
/// broadcast.
pub struct CreateBatchRunOutput {
    pub run_id: String,
    pub discussion_ids: Vec<String>,
    pub batch_total: u32,
}

/// Create a batch workflow run + N child discussions atomically.
///
/// Callable from both:
/// - the HTTP handler `POST /api/quick-prompts/:id/batch` (top-level batch,
///   `parent_run_id = None`)
/// - the workflow step executor for `StepType::BatchQuickPrompt` (chained
///   batch, where `parent_run_id = Some(linear_run.id)` links back to the
///   linear parent run)
///
/// The whole creation runs in a single transaction: placeholder workflow row,
/// the batch run, and all child discussions + their initial messages. On any
/// error the transaction is rolled back and nothing is persisted.
pub fn create_batch_run(
    conn: &Connection,
    input: CreateBatchRunInput,
) -> Result<CreateBatchRunOutput> {
    create_batch_run_with_identities(conn, input, None, &[])
}

/// Variant used by secret-bearing launches: identities are allocated before
/// the transaction so encrypted snapshots can be durably bound before agent
/// dispatch rows become visible.
pub fn create_batch_run_with_identities(
    conn: &Connection,
    input: CreateBatchRunInput,
    assigned_run_id: Option<String>,
    assigned_discussion_ids: &[String],
) -> Result<CreateBatchRunOutput> {
    create_batch_run_with_launch_settings(
        conn,
        input,
        assigned_run_id,
        assigned_discussion_ids,
        None,
        None,
    )
}

/// The single-QP launch captures provider controls in the same transaction as
/// its child discussion and dispatch job. Legacy/compare batch callers retain
/// their own target resolution instead of inheriting the QP's controls.
pub fn create_batch_run_with_launch_settings(
    conn: &Connection,
    input: CreateBatchRunInput,
    assigned_run_id: Option<String>,
    assigned_discussion_ids: &[String],
    model_tiers: Option<&crate::models::ModelTiersConfig>,
    credential: Option<&crate::db::discussion_sessions::SessionCredential>,
) -> Result<CreateBatchRunOutput> {
    let batch_total = input.items.len() as u32;
    let run_id = assigned_run_id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let now = Utc::now();
    let qp = input.quick_prompt;
    // A comparison score is only meaningful for the exact prompt revision it
    // graded. Stamp the current immutable QP version into trigger_context so
    // later edits cannot make historical ratings float against an unknown body.
    let originating_version = crate::db::quick_prompts::current_version_index(conn, &qp.id)
        .ok()
        .flatten();

    let run = WorkflowRun {
        workflow_revision: None,
        outcome: None,
        id: run_id.clone(),
        // Batch runs are not tied to a saved Workflow — reuse the QP id as the
        // virtual workflow id so the existing list_runs(workflow_id) query still
        // works and users can view all runs for a QP in one place.
        workflow_id: format!("{}{}", BATCH_WORKFLOW_PREFIX, qp.id),
        status: RunStatus::Running,
        trigger_context: Some(serde_json::json!({
            "type": "batch",
            "quick_prompt_id": qp.id,
            "quick_prompt_name": qp.name,
            "quick_prompt_version": originating_version,
            "batch_size": batch_total,
            "parent_run_id": input.parent_run_id,
            "base_branch": input.base_branch,
        })),
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        workspace_path: None,
        started_at: now,
        finished_at: None,
        run_type: "batch".into(),
        batch_total,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: input.batch_name.clone(),
        parent_run_id: input.parent_run_id.clone(),
        state: ::std::collections::HashMap::new(),
        produced_branches: vec![],
        concurrency_key: None,
        triggered_by_run_id: None,
        relaunched_from_run_id: None,
        relaunched_as_run_id: None,
        project_id: None,
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    };

    let lang = if input.language.is_empty() {
        "fr".to_string()
    } else {
        input.language
    };
    // Request's project_id overrides QP's default when set.
    let effective_project_id = input.project_id.clone().or_else(|| qp.project_id.clone());
    let workspace_mode = if input.workspace_mode.is_empty() {
        "Direct".to_string()
    } else {
        input.workspace_mode
    };

    let discussions: Vec<(Discussion, DiscussionMessage, Option<String>)> = input
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let disc_id = assigned_discussion_ids
                .get(index)
                .cloned()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let initial_message = DiscussionMessage {
                recovered_partial: false,
                session_tokens_at_message: None,
                author_cli_ordinal: None,
                session_continuity: None,
                access: None,
                kind: Default::default(),
                model: None,
                lint_report: None,
                id: Uuid::new_v4().to_string(),
                role: MessageRole::User,
                channel: crate::models::MessageChannel::Main,
                content: item.prompt.clone(),
                agent_type: None,
                timestamp: now,
                tokens_used: 0,
                auth_mode: None,
                model_tier: None,
                cost_usd: None,
                author_pseudo: input.author_pseudo.clone(),
                author_avatar_email: input.author_avatar_email.clone(),
                source_msg_id: None,
                duration_ms: None,
                target_agent: None,
                reply_to_message_id: None,
            };
            // Per-item execution target (Compare mode) falls back to the
            // QP's default agent+tier for classic vary-the-input batches.
            let effective_agent = item
                .agent_override
                .as_ref()
                .map(|target| target.agent.clone())
                .unwrap_or_else(|| qp.agent.clone());
            let effective_tier = item
                .agent_override
                .as_ref()
                .map(|target| target.tier)
                .unwrap_or(qp.tier);
            // the target decides which connection the
            // child discussion runs through.
            let effective_connection_id = connection_for_batch_item(
                &qp.agent,
                qp.connection_id.as_deref(),
                item.agent_override.as_ref(),
            );
            let discussion = Discussion {
                connection_id: effective_connection_id,
                awaiting_agent: false,
                agent_running: false,
                id: disc_id,
                project_id: effective_project_id.clone(),
                title: item.title.clone(),
                agent: effective_agent.clone(),
                language: lang.clone(),
                participants: vec![effective_agent],
                messages: vec![initial_message.clone()],
                message_count: 1,
                non_system_message_count: 1,
                skill_ids: qp.skill_ids.clone(),
                // 0.8.5 — QP bindings now flow into the child discussion so
                // a "compare agents", "batch run", or QP-chain spawn inherits
                // the persona + directives picked at the QP level. Pre-0.8.5
                // these were always empty.
                profile_ids: qp.profile_ids.clone(),
                directive_ids: qp.directive_ids.clone(),
                archived: false,
                pinned: false,
                workspace_mode: workspace_mode.clone(),
                workspace_path: None,
                worktree_branch: None,
                tier: effective_tier,
                // Classic batches inherit the QP's provider-specific model.
                // Compare targets must resolve from their own agent+tier pair:
                // copying e.g. a Claude model override onto Codex is invalid.
                model: item
                    .agent_override
                    .as_ref()
                    .and_then(|target| target.model.clone())
                    .or_else(|| {
                        item.agent_override
                            .is_none()
                            .then(|| qp.agent_settings.as_ref().and_then(|s| s.model.clone()))
                            .flatten()
                    }),
                pin_first_message: false,
                summary_cache: None,
                summary_up_to_msg_idx: None,
                summary_strategy: crate::models::SummaryStrategy::OnDemand,
                introspection_call_count: 0,
                shared_id: None,
                shared_with: vec![],
                workflow_run_id: Some(run_id.clone()),
                test_mode_restore_branch: None,
                test_mode_stash_ref: None,
                created_at: now,
                updated_at: now,
            };
            (
                discussion,
                initial_message,
                input.chain_batch_items.get(index).cloned().flatten(),
            )
        })
        .collect();

    let discussion_ids: Vec<String> = discussions.iter().map(|(d, _, _)| d.id.clone()).collect();

    // 0.8.5 — resolve the CURRENT QP version once outside the loop. The
    // version_index is stamped on every spawned discussion so the metrics
    // aggregator can group "what was the QP body that produced this run".
    // `None` means the QP has no snapshot (legacy QP pre-0.8.5 without a
    // backfill); the discussion-level columns stay NULL in that case.
    // Single transaction: placeholder workflow + run + all discussions/messages.
    conn.execute_batch("BEGIN")?;
    let tx_result: Result<()> = (|| {
        ensure_batch_placeholder_workflow(conn, &qp.id, &qp.name, qp.project_id.as_deref())?;
        insert_run(conn, &run)?;
        if let Some(pk) = crate::db::discussion_sessions::launch_owner(conn, credential, None)? {
            conn.execute(
                "UPDATE workflow_runs SET launch_cli_session_id = ?1 WHERE id = ?2",
                rusqlite::params![pk, run_id],
            )?;
        }
        for (index, (disc, msg, batch_item)) in discussions.iter().enumerate() {
            crate::db::discussions::insert_discussion(conn, disc)?;
            if let Some(tiers) = model_tiers.filter(|_| input.items[index].agent_override.is_none())
            {
                crate::db::discussion_launch_settings::capture(conn, disc, qp, tiers)?;
            }
            let trigger_sort_order = crate::db::discussions::insert_message(conn, &disc.id, msg)?;
            let context_link = if let Some(parent_id) = input.parent_run_id.as_deref() {
                ("workflow", parent_id)
            } else if crate::db::execution_variable_snapshots::snapshot_id_for_run(
                conn,
                "quick_prompt_batch_item",
                &disc.id,
            )?
            .is_some()
            {
                ("quick_prompt_batch_item", disc.id.as_str())
            } else {
                ("quick_prompt_compare", run_id.as_str())
            };
            crate::db::execution_variable_snapshots::insert_execution_context_message(
                conn,
                &disc.id,
                context_link.0,
                context_link.1,
            )?;
            if let Some(target) = input.items[index].agent_override.as_ref() {
                let mut message_target = crate::models::MessageTarget::agent(target.agent.clone())
                    .with_tier(target.tier);
                if let Some(connection_id) = target.connection_id.as_deref() {
                    message_target = message_target.with_connection(connection_id);
                }
                crate::db::discussions::replace_message_targets(conn, &msg.id, &[message_target])?;
            }
            let job_id = Uuid::new_v4().to_string();
            let dedupe_key = format!("message:{}", msg.id);
            crate::db::agent_dispatch::enqueue_with_connection(
                conn,
                crate::db::agent_dispatch::NewAgentDispatchJob {
                    id: &job_id,
                    discussion_id: &disc.id,
                    trigger_message_id: &msg.id,
                    trigger_sort_order,
                    dedupe_key: &dedupe_key,
                    agent_override: None,
                    chain_prompt_ids: &input.chain_prompt_ids,
                    batch_item: batch_item.as_deref(),
                    group_id: Some(&run_id),
                    group_concurrency_limit: input.group_concurrency_limit,
                },
                connection_for_batch_item(
                    &qp.agent,
                    qp.connection_id.as_deref(),
                    input.items[index].agent_override.as_ref(),
                )
                .as_deref(),
            )?;
            // Every batch child is owed an agent run. Mark it so a
            // restart before the agent starts (queued, or the HTTP path's
            // front-driven /run) is caught by the boot reconcile instead of
            // leaving a dead discussion. Cleared when the agent delivers.
            crate::db::discussions::set_awaiting_agent(conn, &disc.id, true)?;
            // Stamp the QP lineage. Skipped when the QP has no version
            // snapshot — the column simply stays NULL and the metrics
            // aggregator excludes the row.
            if let Some(v) = originating_version {
                crate::db::discussions::set_originating_qp(conn, &disc.id, &qp.id, v)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = tx_result {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(e);
    }
    conn.execute_batch("COMMIT")?;

    Ok(CreateBatchRunOutput {
        run_id,
        discussion_ids,
        batch_total,
    })
}

/// Recreate a batch from its durable execution intent.
///
/// Agent type, tier and named HTTP connection are preserved. The concrete
/// model is deliberately resolved again from the current connection settings:
/// a retry should follow today's `economy/default/reasoning` mapping instead
/// of pinning a model that may have been replaced or removed since the run.
pub fn retry_batch_run(
    conn: &Connection,
    old_run_id: &str,
    author_pseudo: Option<String>,
    author_avatar_email: Option<String>,
) -> Result<CreateBatchRunOutput> {
    let old_run =
        get_run(conn, old_run_id)?.ok_or_else(|| anyhow::anyhow!("Batch run not found"))?;
    if old_run.run_type != "batch" {
        anyhow::bail!("Only batch runs can be retried");
    }
    let qp_id = old_run
        .workflow_id
        .strip_prefix(BATCH_WORKFLOW_PREFIX)
        .ok_or_else(|| anyhow::anyhow!("Batch run is not linked to a Quick Prompt"))?;
    let qp = crate::db::quick_prompts::get_quick_prompt(conn, qp_id)?
        .ok_or_else(|| anyhow::anyhow!("Quick Prompt not found"))?;
    crate::core::repository_resources::ensure_quick_prompt_execution_approved(conn, &qp)
        .map_err(anyhow::Error::msg)?;
    let child_summaries = crate::db::discussions::list_discussions_by_run(conn, old_run_id)?;
    if child_summaries.is_empty() {
        anyhow::bail!("Batch run has no child discussions to retry");
    }

    let project_id = child_summaries[0].project_id.clone();
    let workspace_mode = child_summaries[0].workspace_mode.clone();
    let language = child_summaries[0].language.clone();
    let mut items = Vec::with_capacity(child_summaries.len());
    for summary in child_summaries {
        let discussion = crate::db::discussions::get_discussion(conn, &summary.id)?
            .ok_or_else(|| anyhow::anyhow!("Batch child {} was deleted", summary.id))?;
        let initial = discussion
            .messages
            .iter()
            .find(|message| message.role == MessageRole::User)
            .ok_or_else(|| anyhow::anyhow!("Batch child {} has no user prompt", discussion.id))?;
        let stored_target = crate::db::discussions::list_message_targets(conn, &initial.id)?
            .into_iter()
            .find(|target| {
                matches!(
                    target.kind,
                    MessageTargetKind::Agent | MessageTargetKind::DiscussionAgent
                )
            });
        let agent = stored_target
            .as_ref()
            .map(|target| target.agent_type.clone())
            .unwrap_or_else(|| discussion.agent.clone());
        let tier = stored_target
            .as_ref()
            .and_then(|target| target.tier)
            .unwrap_or(discussion.tier);
        // New compare runs persist MessageTarget rows. Completed historical
        // runs still retain the same connection on their dispatch job, so the
        // fallback keeps those retries ISO too.
        let connection_id = stored_target
            .and_then(|target| target.connection_id)
            .or_else(|| {
                conn.query_row(
                    "SELECT connection_id FROM agent_dispatch_jobs
                     WHERE discussion_id = ?1 AND connection_id IS NOT NULL
                     ORDER BY created_at ASC LIMIT 1",
                    [&discussion.id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .ok()
                .flatten()
                .flatten()
            });
        if agent == AgentType::Custom && connection_id.is_none() {
            anyhow::bail!(
                "Batch child {} uses a custom provider but its connection is unavailable",
                discussion.id
            );
        }
        let model = if let Some(connection_id) = connection_id.as_deref() {
            let connection = crate::db::external_api_connections::get(conn, connection_id)?
                .ok_or_else(|| {
                    anyhow::anyhow!("External API connection {connection_id} no longer exists")
                })?;
            let expected = crate::db::external_api_connections::target_for_connection(&connection);
            if expected.agent_type != agent {
                anyhow::bail!(
                    "External API connection {connection_id} no longer matches its agent type"
                );
            }
            let model = crate::http_transport::connection_tier_model(&connection, tier);
            Some(model.ok_or_else(|| {
                anyhow::anyhow!(
                    "External API connection {} has no model configured for {:?}",
                    connection.display_name,
                    tier
                )
            })?)
        } else {
            None
        };
        items.push(BatchItemInput {
            title: discussion.title,
            prompt: initial.content.clone(),
            agent_override: Some(BatchAgentOverride {
                agent,
                tier,
                connection_id,
                model,
            }),
        });
    }

    let previous_name = old_run.batch_name.unwrap_or_else(|| qp.name.clone());
    let batch_name = if previous_name.trim_start().starts_with('🤝') {
        format!(
            "🤝 Retry · {}",
            previous_name.trim_start().trim_start_matches('🤝').trim()
        )
    } else {
        format!("Retry · {previous_name}")
    };
    create_batch_run(
        conn,
        CreateBatchRunInput {
            quick_prompt: &qp,
            items,
            batch_name: Some(batch_name),
            project_id,
            parent_run_id: None,
            author_pseudo,
            author_avatar_email,
            language,
            workspace_mode,
            chain_prompt_ids: Vec::new(),
            // KT-2209 — the retried children start from the same commit.
            base_branch: batch_base_branch(conn, old_run_id)?,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
}
