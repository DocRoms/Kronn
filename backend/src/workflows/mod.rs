//! Workflow engine: background service that manages workflow execution.
//!
//! Ticks every 30s, checks triggers, enforces concurrency limits,
//! and spawns runs.

pub use kronn_l1::workflows::*;
pub use kronn_pinned_config::workflows::{quick_api_hydrate, quick_prompt_hydrate, run_pins};
pub use kronn_workflow_steps::workflows::{
    batch_apicall_step, cancellation, connection_pairs, decide_step, exec_step, gate_step,
    json_data_step, notify_step, publish_page_step, shadow, shadow_artifact, shadow_merge,
    shadow_summary, step_agents, transform_data_step, workspace,
};
pub mod agent_fallback_step;
pub mod autocode_issue_template;
pub mod batch_step;
pub mod big_ticket_template;
pub mod collect_api_data_step;
pub mod concurrency;
pub mod delegate_subtasks_step;
pub mod failed_resume;
pub mod quota_wait;
pub mod readiness;
pub mod run_checkout_release;
pub mod run_effect;
pub mod run_preflight;
pub mod run_relaunch;
pub mod runner;
pub mod schedule_pause;
pub mod sub_workflow_step;
pub mod task_board_step;
pub mod trigger_workflow_step;
pub mod watch_trigger;

use chrono::Utc;
use std::sync::Arc;
use tokio::time::{interval, Duration};
use uuid::Uuid;

use crate::db::Database;
use crate::models::*;
use crate::AppState;

/// What a run's admission records atomically with its insert.
pub enum AdmissionMark {
    TrackerIssue(String),
    WatchOccurrence(crate::db::workflow_watch_state::WatchOccurrence),
}

/// One citation re-verification tick, called by the engine loop.
async fn citation_drift_tick(state: &crate::AppState) {
    let cron = state.config.read().await.audit_reverify_cron.clone();
    if !crate::core::citation_drift::tick_is_due(cron.as_deref()) {
        return;
    }
    let projects = match state
        .db
        .with_read_conn(crate::db::projects::list_projects)
        .await
    {
        Ok(projects) => projects,
        Err(e) => {
            tracing::warn!("Citation re-verification skipped: {e}");
            return;
        }
    };
    let paths: Vec<std::path::PathBuf> = projects
        .iter()
        .map(|p| crate::core::scanner::resolve_host_path(&p.path))
        .collect();
    let _ =
        tokio::task::spawn_blocking(move || crate::core::citation_drift::reverify_projects(&paths))
            .await;
}

/// The workflow engine — runs in the background, checks triggers, spawns runs.
pub struct WorkflowEngine {
    state: AppState,
    /// End of the previous trigger-evaluation window. Each tick evaluates
    /// `(last_trigger_check, now]` so a cron occurrence fires exactly once —
    /// no double-fire on the 30s window seam, no skip when a slow tracker
    /// poll delays the tick. Swapped at the START of the tick (at-most-once:
    /// a tick that errors mid-way drops its window rather than re-firing
    /// already-spawned runs on the retry).
    last_trigger_check: tokio::sync::Mutex<chrono::DateTime<Utc>>,
    /// Outbound policy of Watch polls; tests point it at a local server.
    api_policy: api_call_executor::SecurityPolicy,
    /// Asks the providers of quota-paused runs whether they answer again.
    quota_rechecker: quota_wait::QuotaRechecker,
}

impl WorkflowEngine {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            last_trigger_check: tokio::sync::Mutex::new(Utc::now()),
            api_policy: api_call_executor::SecurityPolicy::production(),
            quota_rechecker: quota_wait::QuotaRechecker::production(),
        }
    }

    /// Convenience accessors so existing code using `self.db` / `self.config`
    /// keeps working without threading `.state.` everywhere.
    fn db(&self) -> &Arc<Database> {
        &self.state.db
    }
    fn config(&self) -> &Arc<tokio::sync::RwLock<AppConfig>> {
        &self.state.config
    }

    /// Start the engine tick loop (runs forever).
    pub async fn start(self: Arc<Self>) {
        let mut tick = interval(Duration::from_secs(30));
        tracing::info!("Workflow engine started");

        // One-shot healing pass: rescue workflows saved before the
        // Structured-by-default contract existed. Idempotent — a second
        // boot finds nothing to heal.
        if let Err(e) = self.heal_workflows().await {
            tracing::warn!("Workflow healing pass failed: {}", e);
        }

        loop {
            tick.tick().await;
            if let Err(e) = self.check_triggers().await {
                tracing::error!("Workflow engine tick error: {}", e);
            }
            quota_wait::wake_due_runs(&self.state, Utc::now()).await;
            self.quota_rechecker
                .recheck_pass(&self.state, Utc::now())
                .await;
            citation_drift_tick(&self.state).await;
        }
    }

    /// Scan all workflows and auto-upgrade FreeText producers that are
    /// referenced via `{{steps.X.data|summary|status|data_json}}` by a
    /// downstream step. Non-healable violations (forward-refs, unknown
    /// names) are left alone — save-time validation will flag them the
    /// next time the user edits.
    async fn heal_workflows(&self) -> anyhow::Result<()> {
        let db = self.db().clone();
        let workflows = db.with_conn(crate::db::workflows::list_workflows).await?;

        let mut healed_count = 0usize;
        for mut wf in workflows {
            let names = heal_steps_in_place(&mut wf.steps);
            if names.is_empty() {
                continue;
            }
            wf.updated_at = Utc::now();
            let wf_clone = wf.clone();
            let db2 = self.db().clone();
            match db2
                .with_conn(move |conn| {
                    crate::db::workflows::update_workflow_by(
                        conn,
                        &wf_clone,
                        &crate::models::WorkflowAuthor::system("repair"),
                    )
                })
                .await
            {
                Ok(false) => {
                    tracing::warn!("Heal skipped: workflow '{}' vanished mid-pass", wf.name)
                }
                Ok(true) => {
                    healed_count += 1;
                    tracing::info!(
                        "Healed workflow '{}' (id={}): upgraded steps {:?} to Structured",
                        wf.name,
                        wf.id,
                        names
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        "Failed to persist heal for workflow '{}' (id={}): {}",
                        wf.name,
                        wf.id,
                        e
                    );
                }
            }
        }
        if healed_count > 0 {
            tracing::info!(
                "Workflow healing pass complete — {} workflow(s) upgraded",
                healed_count
            );
        }
        Ok(())
    }

    /// One scheduler tick over `(since, now]`, for tests outside this module.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn check_triggers_since(
        &self,
        since: chrono::DateTime<Utc>,
    ) -> anyhow::Result<()> {
        *self.last_trigger_check.lock().await = since;
        self.check_triggers().await
    }

    /// Check all enabled workflows and fire triggers.
    async fn check_triggers(&self) -> anyhow::Result<()> {
        // Claim this tick's evaluation window (see `last_trigger_check`).
        let now = Utc::now();
        let since = {
            let mut last = self.last_trigger_check.lock().await;
            std::mem::replace(&mut *last, now)
        };

        let db = self.db().clone();
        let workflows = db.with_conn(crate::db::workflows::list_workflows).await?;
        let default_tz = crate::core::timezone::current();

        for wf in workflows {
            if !wf.enabled {
                continue;
            }

            if !trigger::should_fire(&wf.trigger, default_tz, since, now) {
                continue;
            }

            // The window is already claimed: one workflow's error must not
            // drop the occurrences of the workflows after it.
            if let Err(error) = self.fire_trigger(&wf).await {
                tracing::error!(
                    workflow_id = %wf.id,
                    "Workflow '{}' trigger failed: {error:#}",
                    wf.name
                );
            }
        }

        Ok(())
    }

    /// Fires one due workflow: a cron run, a tracker poll or a watch poll.
    async fn fire_trigger(&self, wf: &Workflow) -> anyhow::Result<()> {
        // KT-2339 — a run that could only fail is not started: the schedule pauses.
        if let Some(cause) = schedule_pause::static_cause_now(&self.state, wf).await? {
            let summary = schedule_pause::summary_before_run(cause);
            schedule_pause::pause(&self.state, wf, cause, summary).await;
            return Ok(());
        }
        // Advisory per-workflow check; a keyed limit is only known once the
        // run's variables are resolved, so spawn_run enforces it.
        // A multi-project workflow counts per project: spawn_run decides.
        if let Some(limit) = wf
            .concurrency_limit
            .filter(|_| wf.concurrency_key.is_none() && wf.project_scope.is_none())
        {
            let wf_id = wf.id.clone();
            let active = self
                .db()
                .with_conn(move |conn| crate::db::workflows::count_active_runs(conn, &wf_id))
                .await?;
            if active >= limit {
                tracing::debug!(
                    "Workflow '{}' skipped — concurrency limit ({}/{})",
                    wf.name,
                    active,
                    limit
                );
                return Ok(());
            }
        }

        match &wf.trigger {
            WorkflowTrigger::Cron { .. } => {
                let scoped = wf.clone();
                let projects = self
                    .db()
                    .with_read_conn(move |conn| project_scope::scheduled_projects(conn, &scoped))
                    .await?;
                // One run per served project; one refusal never skips the others.
                for project_id in projects {
                    let trigger_ctx = serde_json::json!({
                        "type": "cron",
                        "triggered_at": Utc::now().to_rfc3339(),
                    });
                    if let Err(error) = self
                        .spawn_run(wf, trigger_ctx, None, project_id.clone())
                        .await
                    {
                        tracing::warn!(
                            workflow_id = %wf.id,
                            project_id = ?project_id,
                            "scheduled run not admitted: {error:#}"
                        );
                    }
                }
            }
            WorkflowTrigger::Tracker {
                source,
                query,
                labels,
                ..
            } => {
                self.handle_tracker_trigger(wf, source, query, labels)
                    .await?;
            }
            WorkflowTrigger::Manual => {}
            WorkflowTrigger::Watch(watch) => self.handle_watch_trigger(wf, watch).await?,
        }
        Ok(())
    }

    /// Handle a tracker trigger: poll for new issues, spawn a run for each.
    async fn handle_tracker_trigger(
        &self,
        wf: &Workflow,
        source: &TrackerSourceConfig,
        query: &str,
        labels: &[String],
    ) -> anyhow::Result<()> {
        let tracker: Box<dyn tracker::TrackerSource> = match source {
            TrackerSourceConfig::GitHub { owner, repo } => {
                let token =
                    crate::core::child_env::parent_var_string("GITHUB_TOKEN").unwrap_or_default();
                if token.is_empty() {
                    tracing::warn!(
                        "Workflow '{}' tracker trigger skipped: no GITHUB_TOKEN",
                        wf.name
                    );
                    return Ok(());
                }
                Box::new(tracker::github::GitHubTracker::new(
                    owner.clone(),
                    repo.clone(),
                    token,
                )?)
            }
        };

        let scoped = wf.clone();
        let source = source.clone();
        let project = self
            .db()
            .with_read_conn(move |conn| project_scope::tracker_project(conn, &scoped, &source))
            .await?;
        let project_id = match project {
            Ok(project_id) => project_id,
            Err(reason) => {
                tracing::warn!(workflow_id = %wf.id, "tracker trigger skipped: {reason}");
                return Ok(());
            }
        };
        let issues = tracker.poll_new_items(query, labels).await?;
        self.admit_tracker_issues(wf, issues, project_id).await
    }

    /// One run per issue not processed yet. An issue is marked processed in
    /// the same transaction as its run's admission, so an issue refused by
    /// the concurrency limit or the preflight is polled again next tick.
    async fn admit_tracker_issues(
        &self,
        wf: &Workflow,
        issues: Vec<tracker::TrackedIssue>,
        project_id: Option<String>,
    ) -> anyhow::Result<()> {
        for issue in issues {
            // Check reconciliation — skip already-processed issues
            let wf_id = wf.id.clone();
            let issue_id = issue.id.clone();
            let db = self.db().clone();
            let already = db
                .with_conn(move |conn| {
                    crate::db::workflows::is_issue_processed(conn, &wf_id, &issue_id)
                })
                .await?;

            if already {
                continue;
            }

            // Spawn a run with issue context
            let trigger_ctx = serde_json::json!({
                "type": "tracker",
                "issue_title": issue.title,
                "issue_body": issue.body,
                "issue_number": issue.number,
                "issue_url": issue.url,
                "issue_labels": issue.labels,
            });

            if let Err(error) = self
                .spawn_run(
                    wf,
                    trigger_ctx,
                    Some(AdmissionMark::TrackerIssue(issue.id.clone())),
                    project_id.clone(),
                )
                .await
            {
                tracing::warn!(
                    workflow_id = %wf.id,
                    issue_id = %issue.id,
                    "Tracker issue not admitted, retried next poll: {error:#}"
                );
            }
        }

        Ok(())
    }

    /// Create and execute a workflow run in a background task. `mark` (a
    /// tracker issue, a watch change) is recorded in the transaction that
    /// admits the run, and an already-recorded one admits nothing. Returns
    /// whether the run was admitted.
    async fn spawn_run(
        &self,
        wf: &Workflow,
        mut trigger_ctx: serde_json::Value,
        mark: Option<AdmissionMark>,
        run_project_id: Option<String>,
    ) -> anyhow::Result<bool> {
        let now = Utc::now();
        let config = self.config().read().await;
        let tokens = config.tokens.clone();
        let agents = config.agents.clone();
        let encryption_secret = config.encryption_secret.clone().ok_or_else(|| {
            anyhow::anyhow!("Variable preflight unavailable: encryption key missing")
        })?;
        let variable_retention_days = config.server.execution_variable_retention_days;
        drop(config);
        crate::workflows::template::refuse_reserved_names(
            wf.variables.iter().map(|variable| variable.name.as_str()),
        )
        .map_err(anyhow::Error::msg)?;
        let run_id = Uuid::new_v4().to_string();
        let declarations = wf.variables.clone();
        let project_id = run_project_id.clone();
        let context = crate::core::execution_variables::scalar_context(&trigger_ctx);
        let snapshot_run_id = run_id.clone();
        let secret_for_prepare = encryption_secret.clone();
        let prepared = self
            .db()
            .with_conn(move |conn| {
                crate::core::execution_variables::prepare(
                    conn,
                    crate::core::execution_variables::PrepareRequest {
                        declarations: &declarations,
                        supplied: &std::collections::HashMap::new(),
                        context: &context,
                        project_id: project_id.as_deref(),
                        discussion_id: None,
                        environment_ref: "project_mcp_configs",
                        run_kind: "workflow",
                        run_id: &snapshot_run_id,
                        encryption_secret: &secret_for_prepare,
                        retention_days: variable_retention_days,
                    },
                )
            })
            .await?;
        let prepared = prepared.map_err(|failures| {
            anyhow::anyhow!(
                "preflight_failed:{}",
                serde_json::to_string(&failures).unwrap_or_default()
            )
        })?;
        let concurrency_key = match wf.concurrency_key.as_deref() {
            Some(template) => {
                concurrency::render_key(template, &wf.variables, &prepared.resolved.values)
                    .map_err(anyhow::Error::msg)?
            }
            None => None,
        };
        if let Some(object) = trigger_ctx.as_object_mut() {
            object.insert("execution_snapshot_id".into(), prepared.snapshot_id.into());
            object.insert(
                "variables_resolved_at".into(),
                prepared.resolved.resolved_at.to_rfc3339().into(),
            );
        }
        let mut run = WorkflowRun {
            workflow_revision: None,
            outcome: None,
            id: run_id,
            workflow_id: wf.id.clone(),
            status: RunStatus::Pending,
            trigger_context: Some(trigger_ctx),
            step_results: vec![],
            tokens_used: 0,
            shadow_tokens_used: 0,
            workspace_path: None,
            started_at: now,
            finished_at: None,
            // Scheduled/tracker-triggered runs are linear by construction.
            run_type: "linear".into(),
            batch_total: 0,
            batch_completed: 0,
            batch_failed: 0,
            batch_no_response: 0,
            batch_name: None,
            parent_run_id: None,
            state: ::std::collections::HashMap::new(),
            produced_branches: vec![],
            concurrency_key,
            triggered_by_run_id: None,
            relaunched_from_run_id: None,
            relaunched_as_run_id: None,
            project_id: run_project_id,
            parent_workflow_id: None,
            parent_workflow_name: None,
            parent_run_started_at: None,
        };

        // Persist the run — concurrency check + insert in ONE closure (the
        // single shared connection makes the closure atomic). The advisory
        // check in check_triggers releases the lock before this insert; a
        // manual HTTP trigger (which is atomic, api/workflows.rs) could land
        // in that gap and put a limit=1 workflow at 2 concurrent runs.
        let r = run.clone();
        let admission = wf.clone();
        let db = self.db().clone();
        let inserted = db
            .with_conn(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if let Some(AdmissionMark::WatchOccurrence(occurrence)) = &mark {
                    if crate::db::workflow_watch_state::is_admitted(&tx, &admission.id, occurrence)?
                    {
                        return Ok(Err("this change already has its run".to_string()));
                    }
                }
                let admitted = concurrency::insert_run_within_limit(&tx, &admission, &r)?;
                match (&admitted, &mark) {
                    (Ok(()), Some(AdmissionMark::TrackerIssue(issue_id))) => {
                        crate::db::workflows::mark_issue_processed(&tx, &admission.id, issue_id)?;
                    }
                    (Ok(()), Some(AdmissionMark::WatchOccurrence(occurrence))) => {
                        crate::db::workflow_watch_state::mark_admitted(
                            &tx,
                            &admission.id,
                            occurrence,
                            &r.id,
                        )?;
                    }
                    _ => {}
                }
                tx.commit()?;
                Ok::<_, anyhow::Error>(admitted)
            })
            .await?;
        if let Err(reason) = inserted {
            tracing::info!(
                "Workflow '{}' trigger skipped at insert — {}",
                wf.name,
                reason
            );
            return Ok(false);
        }

        tracing::info!("Spawning workflow run {} for '{}'", run.id, wf.name);

        let state = self.state.clone();
        let workflow = wf.clone();

        // Execute in background
        tokio::spawn(async move {
            if let Err(e) = runner::execute_run(
                state.clone(),
                &workflow,
                &mut run,
                &tokens,
                &agents,
                None,
                None,
                None,
            )
            .await
            {
                runner::settle_errored_run(&state, &workflow, &mut run, &e).await;
            }
            // B6 — surface a silently-failing scheduled/auto run via webhook.
            // Best-effort: never affects the run. `run.status` is final here.
            crate::core::run_notify::notify_if_failed(&state, &workflow, &run).await;
            schedule_pause::after_scheduled_run(&state, &workflow, &run).await;
        });

        Ok(true)
    }
}

/// Apply the healing pass to a single workflow's steps, returning the
/// names of steps that were upgraded. Pure function so heal_workflows can
/// be unit-tested without spinning up the DB.
fn heal_steps_in_place(steps: &mut [WorkflowStep]) -> Vec<String> {
    let names = template::healable_producer_names(steps);
    for step in steps.iter_mut() {
        if names.iter().any(|n| n == &step.name) {
            step.output_format = StepOutputFormat::Structured;
        }
    }
    names
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    // ─── C9 (0.8.11) — cross-language step-type guard ─────────────────────
    //
    // The Rust runner dispatches on `StepType` at exhaustive `match` sites (no
    // `_` arm), so the COMPILER already forces every variant to be handled at
    // every site — adding a StepType can't silently skip the rollback/validation
    // paths (the class of the 0.8.6 #59 incident). The one place with NO compile
    // link to the enum is the Python MCP sidecar, which hand-lists the step types
    // in `step_types_closed_set` (agents read it to author workflows). This test
    // fails if that list drifts from the Rust enum — the enum side is exhaustive,
    // so a new variant forces updating this test, which then fails until the
    // sidecar is updated too.
    #[test]
    fn shared_authoring_schema_step_types_match_rust_enum() {
        // Exhaustive by construction: a new StepType variant is a compile error
        // here until named.
        fn variant_name(t: &StepType) -> &'static str {
            match t {
                StepType::Agent => "Agent",
                StepType::ApiCall => "ApiCall",
                StepType::BatchQuickPrompt => "BatchQuickPrompt",
                StepType::Notify => "Notify",
                StepType::Gate => "Gate",
                StepType::Exec => "Exec",
                StepType::BatchApiCall => "BatchApiCall",
                StepType::JsonData => "JsonData",
                StepType::CollectApiData => "CollectApiData",
                StepType::TransformData => "TransformData",
                StepType::PublishPageData => "PublishPageData",
                StepType::SubWorkflow => "SubWorkflow",
                StepType::TriggerWorkflow => "TriggerWorkflow",
                StepType::DelegateSubtasks => "DelegateSubtasks",
                StepType::TaskBoard => "TaskBoard",
                StepType::Decide => "Decide",
            }
        }
        let rust: std::collections::BTreeSet<&str> = [
            StepType::Agent,
            StepType::ApiCall,
            StepType::BatchQuickPrompt,
            StepType::Notify,
            StepType::Gate,
            StepType::Exec,
            StepType::BatchApiCall,
            StepType::JsonData,
            StepType::CollectApiData,
            StepType::TransformData,
            StepType::PublishPageData,
            StepType::SubWorkflow,
            StepType::TriggerWorkflow,
            StepType::DelegateSubtasks,
            StepType::TaskBoard,
            StepType::Decide,
        ]
        .iter()
        .map(variant_name)
        .collect();
        // KT-1216: `StepType::ALL` is the list every authoring surface renders;
        // a variant missing from it fails here.
        assert_eq!(
            rust,
            StepType::ALL.iter().map(StepType::name).collect(),
            "StepType::ALL lags the enum"
        );

        let schema = crate::api::workflows::canonical_step_schema();
        let schema_types: std::collections::BTreeSet<&str> = schema["step_types_closed_set"]
            .as_array()
            .expect("canonical closed set")
            .iter()
            .map(|name| name.as_str().expect("step type name"))
            .collect();

        assert_eq!(
            rust, schema_types,
            "StepType enum and the shared authoring schema's step_types_closed_set have drifted — \
             the schema renders `StepType::ALL`, so list the new variant there."
        );
    }

    // ─── KT-1016 — scheduler tick isolation and tracker admission ────────

    fn engine_for_tests() -> WorkflowEngine {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let config = Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        WorkflowEngine::new(AppState::new_defaults(
            config,
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        ))
    }

    fn scheduled_workflow(id: &str, trigger: WorkflowTrigger, age_minutes: i64) -> Workflow {
        let at = Utc::now() - chrono::Duration::minutes(age_minutes);
        Workflow {
            refs: Default::default(),
            retention: None,
            project_scope: None,
            id: id.into(),
            name: id.into(),
            project_id: None,
            trigger,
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
            guards: None,
            artifacts: std::collections::HashMap::new(),
            on_failure: vec![],
            exec_allowlist: vec![],
            variables: vec![],
            enabled: true,
            pinned: false,
            created_at: at,
            updated_at: at,
        }
    }

    fn required_input(name: &str) -> PromptVariable {
        PromptVariable {
            name: name.into(),
            label: name.into(),
            placeholder: String::new(),
            description: None,
            required: true,
            pattern: None,
            source: None,
            source_ref: None,
            allow_manual_override: false,
            control: None,
        }
    }

    fn issue(id: &str) -> tracker::TrackedIssue {
        tracker::TrackedIssue {
            id: id.into(),
            number: 7,
            title: "Crash on « été »".into(),
            body: String::new(),
            url: "https://example.invalid/7".into(),
            labels: vec![],
            state: "open".into(),
        }
    }

    // ─── KT-2339 — a schedule that can only fail is paused ───────────────

    fn foreach_cron(id: &str) -> Workflow {
        let mut wf = scheduled_workflow(
            id,
            WorkflowTrigger::Cron {
                schedule: "* * * * *".into(),
                timezone: None,
            },
            0,
        );
        wf.project_id = Some("p1".into());
        wf.steps = vec![serde_json::from_value(serde_json::json!({
            "name": "review_each", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "child", "sub_workflow_foreach_file": ".kronn/tasks.json",
        }))
        .unwrap()];
        wf
    }

    fn isolated() -> Option<WorkspaceConfig> {
        Some(WorkspaceConfig {
            hooks: Default::default(),
            require_isolation: true,
            main_tree_read_only: false,
            base_ref: None,
        })
    }

    async fn stored(engine: &WorkflowEngine, id: &str) -> (Workflow, Vec<AutoDisabledWorkflow>) {
        let id = id.to_string();
        engine
            .db()
            .with_conn(move |conn| {
                let wf = crate::db::workflows::get_workflow(conn, &id)?.unwrap();
                Ok((wf, crate::db::workflows::list_auto_disabled(conn)?))
            })
            .await
            .unwrap()
    }

    fn failed_run(id: &str, workflow_id: &str, output: &str, minutes_ago: i64) -> WorkflowRun {
        let mut run = WorkflowRun {
            workflow_revision: None,
            outcome: None,
            id: id.into(),
            workflow_id: workflow_id.into(),
            status: RunStatus::Failed,
            trigger_context: None,
            step_results: vec![],
            tokens_used: 0,
            shadow_tokens_used: 0,
            workspace_path: None,
            started_at: Utc::now() - chrono::Duration::minutes(minutes_ago),
            finished_at: Some(Utc::now()),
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
            relaunched_from_run_id: None,
            relaunched_as_run_id: None,
            project_id: None,
            parent_workflow_id: None,
            parent_workflow_name: None,
            parent_run_started_at: None,
        };
        run.step_results.push(StepResult {
            step_name: "review_each".into(),
            status: RunStatus::Failed,
            output: output.into(),
            tokens_used: Some(0),
            duration_ms: 0,
            started_at: None,
            condition_result: None,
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
        });
        run
    }

    /// The configuration is known before the run: none starts, the schedule
    /// pauses once, and enabling it again waits for the fix.
    #[tokio::test]
    async fn a_schedule_that_can_only_fail_is_paused_before_its_run() {
        let engine = engine_for_tests();
        insert_project(&engine, "p1", None).await;
        let wf = foreach_cron("wf-foreach");
        let wf_db = wf.clone();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &wf_db))
            .await
            .unwrap();

        engine.fire_trigger(&wf).await.unwrap();

        assert_eq!(run_count(&engine, &wf.id).await, 0, "no run is started");
        let (stored_wf, paused) = stored(&engine, &wf.id).await;
        assert!(!stored_wf.enabled);
        assert_eq!(paused[0].reason, AutoDisableReason::RepeatedFailure);
        assert_eq!(
            paused[0].summary,
            "paused before its scheduled run: sub_workflow_foreach_needs_worktree"
        );
        // Already paused: no second notice.
        let cause = schedule_pause::static_cause(&wf, &|_| None).unwrap();
        assert!(!schedule_pause::pause(&engine.state, &wf, cause, "again".into()).await);

        // Enabling it unchanged is refused with the cause; the fix re-enables it.
        let refused =
            crate::api::workflows::reenable_as_human(engine.state.clone(), vec![wf.id.clone()])
                .await
                .0;
        assert_eq!(
            refused.error_code.as_deref(),
            Some("sub_workflow_foreach_needs_worktree")
        );
        let fix: UpdateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "workspace_config": isolated(),
        }))
        .unwrap();
        let fixed = crate::api::workflows::update_as(
            engine.state.clone(),
            wf.id.clone(),
            fix,
            crate::api::workflows::WorkflowWriter::Human,
        )
        .await
        .0;
        assert!(fixed.success, "{:?}", fixed.error);
        let resumed =
            crate::api::workflows::reenable_as_human(engine.state.clone(), vec![wf.id.clone()])
                .await
                .0;
        assert!(resumed.success, "{:?}", resumed.error);
        let (stored_wf, paused) = stored(&engine, &wf.id).await;
        assert!(stored_wf.enabled);
        assert!(paused.is_empty());
    }

    /// A cause only the run sees: the third failure in a row on it pauses.
    #[tokio::test]
    async fn three_scheduled_runs_failed_on_the_same_cause_pause_the_schedule() {
        let engine = engine_for_tests();
        insert_project(&engine, "p1", None).await;
        let mut wf = foreach_cron("wf-isolated");
        wf.workspace_config = isolated();
        let wf_db = wf.clone();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &wf_db))
            .await
            .unwrap();
        let foreach = crate::workflows::sub_workflow_step::FOREACH_NEEDS_WORKTREE;
        let insert = |run: WorkflowRun| {
            let db = engine.db().clone();
            async move {
                db.with_conn(move |conn| crate::db::workflows::insert_run(conn, &run))
                    .await
                    .unwrap();
            }
        };
        insert(failed_run("r1", &wf.id, "an agent timed out", 30)).await;
        let second = failed_run("r2", &wf.id, foreach, 20);
        insert(second.clone()).await;
        let third = failed_run("r3", &wf.id, foreach, 10);
        insert(third.clone()).await;
        assert!(
            !schedule_pause::after_scheduled_run(&engine.state, &wf, &third).await,
            "two on the cause, one on another: not yet"
        );
        let fourth = failed_run("r4", &wf.id, foreach, 0);
        insert(fourth.clone()).await;
        assert!(schedule_pause::after_scheduled_run(&engine.state, &wf, &fourth).await);
        let (stored_wf, paused) = stored(&engine, &wf.id).await;
        assert!(!stored_wf.enabled);
        assert_eq!(
            paused[0].summary,
            format!(
                "paused after {} scheduled runs failed: sub_workflow_foreach_needs_worktree",
                schedule_pause::PAUSE_AFTER_FAILED_RUNS
            )
        );
        assert!(
            !schedule_pause::after_scheduled_run(&engine.state, &wf, &fourth).await,
            "told once"
        );
        assert_eq!(
            schedule_pause::run_cause(&second),
            Some(schedule_pause::ConfigCause::SubWorkflowForeachNeedsWorktree)
        );
    }

    /// S5 — with no project, the schedule is paused for its project.
    #[tokio::test]
    async fn a_project_less_schedule_is_paused_for_its_project() {
        let engine = engine_for_tests();
        let mut wf = foreach_cron("wf-project-less");
        wf.project_id = None;
        wf.workspace_config = isolated();
        let wf_db = wf.clone();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &wf_db))
            .await
            .unwrap();
        engine.fire_trigger(&wf).await.unwrap();
        assert_eq!(run_count(&engine, &wf.id).await, 0);
        let (_, paused) = stored(&engine, &wf.id).await;
        assert_eq!(
            paused[0].summary,
            "paused before its scheduled run: sub_workflow_foreach_needs_project"
        );
    }

    /// S2 — a schedule whose sub-workflow is disabled stops at its tick, and
    /// the review names that sub-workflow.
    #[tokio::test]
    async fn a_schedule_whose_sub_workflow_is_disabled_is_paused_at_its_tick() {
        let engine = engine_for_tests();
        insert_project(&engine, "p1", None).await;
        let mut child = scheduled_workflow("child", WorkflowTrigger::Manual, 0);
        child.name = "Revue".into();
        child.enabled = false;
        let mut wf = foreach_cron("wf-calls-disabled");
        wf.steps[0].sub_workflow_foreach_file = None;
        let (child_db, wf_db) = (child.clone(), wf.clone());
        engine
            .db()
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &child_db)?;
                crate::db::workflows::insert_workflow(conn, &wf_db)
            })
            .await
            .unwrap();

        engine.fire_trigger(&wf).await.unwrap();

        assert_eq!(run_count(&engine, &wf.id).await, 0, "no run is started");
        let (stored_wf, paused) = stored(&engine, &wf.id).await;
        assert!(!stored_wf.enabled);
        assert_eq!(
            paused[0].summary,
            "paused before its scheduled run: sub_workflow_child_disabled"
        );
        let review = engine
            .db()
            .with_read_conn(crate::api::workflows::approval_review)
            .await
            .unwrap();
        let item = review.iter().find(|item| item.id == wf.id).unwrap();
        assert_eq!(
            item.disabled_sub_workflow,
            Some(crate::models::DisabledSubWorkflow {
                id: "child".into(),
                name: "Revue".into(),
                step: "review_each".into(),
            })
        );
    }

    async fn run_count(engine: &WorkflowEngine, workflow_id: &str) -> usize {
        let id = workflow_id.to_string();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::list_runs(conn, &id))
            .await
            .unwrap()
            .len()
    }

    async fn processed(engine: &WorkflowEngine, workflow_id: &str, issue_id: &str) -> bool {
        let (wf, issue) = (workflow_id.to_string(), issue_id.to_string());
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::is_issue_processed(conn, &wf, &issue))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_failing_workflow_does_not_cancel_the_rest_of_the_tick() {
        let engine = engine_for_tests();
        let every_minute = || WorkflowTrigger::Cron {
            schedule: "* * * * *".into(),
            timezone: None,
        };
        // Listed first (most recently updated) and refused by its preflight.
        let mut failing = scheduled_workflow("wf-cron-failing", every_minute(), 0);
        failing.variables = vec![required_input("ticket")];
        let healthy = scheduled_workflow("wf-cron-healthy", every_minute(), 60);
        engine
            .db()
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &failing)?;
                crate::db::workflows::insert_workflow(conn, &healthy)
            })
            .await
            .unwrap();
        *engine.last_trigger_check.lock().await = Utc::now() - chrono::Duration::minutes(3);

        engine
            .check_triggers()
            .await
            .expect("the tick itself succeeds");

        assert_eq!(run_count(&engine, "wf-cron-failing").await, 0);
        assert_eq!(
            run_count(&engine, "wf-cron-healthy").await,
            1,
            "the later workflow still gets its occurrence"
        );
    }

    #[tokio::test]
    async fn a_tracker_issue_refused_by_the_limit_is_admitted_on_a_later_poll() {
        let engine = engine_for_tests();
        let mut wf = scheduled_workflow("wf-tracker-limit", WorkflowTrigger::Manual, 0);
        wf.concurrency_limit = Some(1);
        let mut active = crate::models::WorkflowRun {
            workflow_revision: None,
            outcome: None,
            id: "run-active".into(),
            workflow_id: wf.id.clone(),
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
            state: Default::default(),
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
        let (wf_db, run_db) = (wf.clone(), active.clone());
        engine
            .db()
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &wf_db)?;
                crate::db::workflows::insert_run(conn, &run_db)
            })
            .await
            .unwrap();

        engine
            .admit_tracker_issues(&wf, vec![issue("gh-7")], wf.project_id.clone())
            .await
            .unwrap();
        assert!(!processed(&engine, &wf.id, "gh-7").await);
        assert_eq!(run_count(&engine, &wf.id).await, 1, "no run admitted");

        active.status = RunStatus::Success;
        active.finished_at = Some(Utc::now());
        let snap = crate::db::workflows::RunProgressSnapshot::from_run(&active);
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::update_run_progress(conn, snap))
            .await
            .unwrap();

        engine
            .admit_tracker_issues(&wf, vec![issue("gh-7")], wf.project_id.clone())
            .await
            .unwrap();
        assert!(processed(&engine, &wf.id, "gh-7").await);
        assert_eq!(run_count(&engine, &wf.id).await, 2);
    }

    #[tokio::test]
    async fn a_tracker_issue_refused_by_the_preflight_stays_unprocessed() {
        let engine = engine_for_tests();
        let mut wf = scheduled_workflow("wf-tracker-preflight", WorkflowTrigger::Manual, 0);
        wf.variables = vec![required_input("ticket")];
        let wf_db = wf.clone();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &wf_db))
            .await
            .unwrap();

        engine
            .admit_tracker_issues(
                &wf,
                vec![issue("gh-8"), issue("gh-9")],
                wf.project_id.clone(),
            )
            .await
            .expect("one refused issue does not stop the poll");

        assert!(!processed(&engine, &wf.id, "gh-8").await);
        assert!(!processed(&engine, &wf.id, "gh-9").await);
        assert_eq!(run_count(&engine, &wf.id).await, 0);
    }

    // ─── KT-851 — the project of a scheduled or tracker run ──────────────

    async fn insert_project(engine: &WorkflowEngine, id: &str, repo_url: Option<&str>) {
        let project: Project = serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "path": format!("/nonexistent/{id}"),
            "repo_url": repo_url, "token_override": null,
            "ai_config": {"detected": false, "configs": []},
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        engine
            .db()
            .with_conn(move |conn| crate::db::projects::insert_project(conn, &project))
            .await
            .unwrap();
    }

    async fn run_projects(engine: &WorkflowEngine, workflow_id: &str) -> Vec<Option<String>> {
        let id = workflow_id.to_string();
        let mut projects: Vec<Option<String>> = engine
            .db()
            .with_conn(move |conn| crate::db::workflows::list_runs(conn, &id))
            .await
            .unwrap()
            .into_iter()
            .map(|run| run.project_id)
            .collect();
        projects.sort();
        projects
    }

    #[tokio::test]
    async fn a_multi_project_cron_runs_once_for_each_served_project() {
        let engine = engine_for_tests();
        for id in ["proj-a", "proj-b", "proj-unserved"] {
            insert_project(&engine, id, None).await;
        }
        let mut wf = scheduled_workflow(
            "wf-cron-multi",
            WorkflowTrigger::Cron {
                schedule: "* * * * *".into(),
                timezone: None,
            },
            0,
        );
        wf.project_scope = Some(WorkflowProjectScope::Projects {
            project_ids: vec!["proj-b".into(), "proj-a".into()],
        });
        wf.concurrency_limit = Some(1);
        let wf_db = wf.clone();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &wf_db))
            .await
            .unwrap();

        engine.fire_trigger(&wf).await.unwrap();

        assert_eq!(
            run_projects(&engine, &wf.id).await,
            vec![Some("proj-a".into()), Some("proj-b".into())],
            "a limit of one is counted per project"
        );
    }

    #[tokio::test]
    async fn a_tracker_issue_runs_for_the_served_project_linked_to_its_repository() {
        let engine = engine_for_tests();
        insert_project(
            &engine,
            "proj-front",
            Some("https://github.com/Acme/Front.git"),
        )
        .await;
        insert_project(&engine, "proj-api", Some("git@github.com:acme/api")).await;
        let source = TrackerSourceConfig::GitHub {
            owner: "acme".into(),
            repo: "api".into(),
        };
        let mut wf = scheduled_workflow("wf-tracker-multi", WorkflowTrigger::Manual, 0);
        wf.project_id = Some("proj-front".into());
        wf.project_scope = Some(WorkflowProjectScope::All);
        let wf_db = wf.clone();
        engine
            .db()
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &wf_db))
            .await
            .unwrap();
        let (scoped, tracked) = (wf.clone(), source.clone());
        let project = engine
            .db()
            .with_conn(move |conn| project_scope::tracker_project(conn, &scoped, &tracked))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(project.as_deref(), Some("proj-api"));

        engine
            .admit_tracker_issues(&wf, vec![issue("gh-11")], project)
            .await
            .unwrap();
        assert_eq!(
            run_projects(&engine, &wf.id).await,
            vec![Some("proj-api".into())]
        );

        // A repository no served project is linked to is not guessed.
        wf.project_scope = Some(WorkflowProjectScope::Projects {
            project_ids: vec!["proj-front".into()],
        });
        let unlinked = engine
            .db()
            .with_conn(move |conn| project_scope::tracker_project(conn, &wf, &source))
            .await
            .unwrap();
        assert!(unlinked.unwrap_err().contains("github.com/acme/api"));
    }

    // ─── Healing pass (heal_steps_in_place) ──────────────────────────────
    //
    // End-to-end behavior of the boot healing pass, without the DB round-
    // trip. Together with healable_producer_names (in template.rs) this
    // pins the full rescue path for workflows saved pre-validation.

    fn bare_step(name: &str, prompt: &str, fmt: StepOutputFormat) -> WorkflowStep {
        WorkflowStep {
            exec_approved_by_trust: None,
            id: None,
            name: name.into(),
            step_type: StepType::default(),
            description: None,
            agent: AgentType::ClaudeCode,
            prompt_template: prompt.into(),
            mode: StepMode::Normal,
            output_format: fmt,
            mcp_config_ids: vec![],
            agent_settings: None,
            on_result: vec![],
            on_timeout: None,
            stall_timeout_secs: None,
            max_duration_secs: None,
            retry: None,
            skill_ids: vec![],
            external_effect: false,
            shadows: Vec::new(),
            shadow_merge: None,
            directive_ids: vec![],
            profile_ids: vec![],
            delay_after_secs: None,
            batch_quick_prompt_id: None,
            batch_items_from: None,
            batch_wait_for_completion: None,
            batch_max_items: None,
            batch_workspace_mode: None,
            batch_chain_prompt_ids: vec![],
            batch_concurrent_limit: None,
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
        }
    }

    #[test]
    fn heal_upgrades_referenced_freetext_producer() {
        // Exact shape of Workflow B before the fix: producer is FreeText,
        // consumer references .data. The pass flips the producer.
        let mut steps = vec![
            bare_step("main", "Fetch tickets", StepOutputFormat::FreeText),
            bare_step(
                "analyze",
                "Analyse {{steps.main.data}}",
                StepOutputFormat::FreeText,
            ),
        ];
        let upgraded = heal_steps_in_place(&mut steps);
        assert_eq!(upgraded, vec!["main".to_string()]);
        assert_eq!(steps[0].output_format, StepOutputFormat::Structured);
        assert_eq!(
            steps[1].output_format,
            StepOutputFormat::FreeText,
            "Consumer stays as-is — only producers get upgraded"
        );
    }

    #[test]
    fn heal_is_idempotent() {
        // Second pass must find nothing to do — healing is a one-shot fix.
        let mut steps = vec![
            bare_step("main", "Fetch", StepOutputFormat::FreeText),
            bare_step("use", "{{steps.main.data}}", StepOutputFormat::FreeText),
        ];
        assert!(
            !heal_steps_in_place(&mut steps).is_empty(),
            "First pass should heal"
        );
        assert!(
            heal_steps_in_place(&mut steps).is_empty(),
            "Second pass should no-op"
        );
    }

    #[test]
    fn heal_leaves_clean_workflows_alone() {
        let mut steps = vec![
            bare_step("main", "Fetch", StepOutputFormat::Structured),
            bare_step("use", "{{steps.main.data}}", StepOutputFormat::FreeText),
        ];
        let before = steps.clone();
        let upgraded = heal_steps_in_place(&mut steps);
        assert!(upgraded.is_empty());
        // No mutation at all
        for (a, b) in steps.iter().zip(before.iter()) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.output_format, b.output_format);
        }
    }

    #[test]
    fn heal_ignores_non_healable_violations() {
        // Forward-ref is a structural bug, not something the healer fixes.
        let mut steps = vec![
            bare_step("a", "Use {{steps.b.data}}", StepOutputFormat::FreeText),
            bare_step("b", "Produce", StepOutputFormat::FreeText),
        ];
        let upgraded = heal_steps_in_place(&mut steps);
        assert!(
            upgraded.is_empty(),
            "Forward-ref must stay for save-time validation to catch"
        );
        assert_eq!(
            steps[1].output_format,
            StepOutputFormat::FreeText,
            "Producer is referenced illegally (forward) — not upgraded"
        );
    }

    #[test]
    fn heal_upgrades_previous_step_predecessor() {
        let mut steps = vec![
            bare_step("a", "Do a thing", StepOutputFormat::FreeText),
            bare_step(
                "b",
                "Summary: {{previous_step.summary}}",
                StepOutputFormat::FreeText,
            ),
        ];
        let upgraded = heal_steps_in_place(&mut steps);
        assert_eq!(upgraded, vec!["a".to_string()]);
        assert_eq!(steps[0].output_format, StepOutputFormat::Structured);
    }

    #[test]
    fn heal_upgrades_only_once_per_producer() {
        // Multiple consumers reference the same producer — still a single
        // upgrade.
        let mut steps = vec![
            bare_step("main", "Fetch", StepOutputFormat::FreeText),
            bare_step("a", "{{steps.main.data}}", StepOutputFormat::FreeText),
            bare_step("b", "{{steps.main.summary}}", StepOutputFormat::FreeText),
            bare_step("c", "{{steps.main.data_json}}", StepOutputFormat::FreeText),
        ];
        let upgraded = heal_steps_in_place(&mut steps);
        assert_eq!(upgraded, vec!["main".to_string()]);
        assert_eq!(steps[0].output_format, StepOutputFormat::Structured);
    }

    // ─── WorkflowRun construction (mirrors spawn_run logic) ──────────────

    #[test]
    fn workflow_run_initial_state() {
        let now = Utc::now();
        let run = WorkflowRun {
            workflow_revision: None,
            outcome: None,
            id: Uuid::new_v4().to_string(),
            workflow_id: "wf-123".into(),
            status: RunStatus::Pending,
            trigger_context: Some(serde_json::json!({"type": "cron"})),
            step_results: vec![],
            tokens_used: 0,
            shadow_tokens_used: 0,
            workspace_path: None,
            started_at: now,
            finished_at: None,
            run_type: "linear".into(),
            batch_total: 0,
            batch_completed: 0,
            batch_failed: 0,
            batch_no_response: 0,
            batch_name: None,
            parent_run_id: None,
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

        assert_eq!(run.status, RunStatus::Pending);
        assert!(run.step_results.is_empty());
        assert_eq!(run.tokens_used, 0);
        assert!(run.workspace_path.is_none());
        assert!(run.finished_at.is_none());
        assert!(!run.id.is_empty());
    }

    #[test]
    fn workflow_run_id_is_uuid_format() {
        let id = Uuid::new_v4().to_string();
        assert_eq!(id.len(), 36); // UUID v4 = 8-4-4-4-12 = 36 chars
        assert_eq!(id.chars().filter(|c| *c == '-').count(), 4);
    }

    #[test]
    fn workflow_run_trigger_context_serialization() {
        let ctx = serde_json::json!({
            "type": "tracker",
            "issue_title": "Bug report",
            "issue_number": 42,
        });
        let run = WorkflowRun {
            workflow_revision: None,
            outcome: None,
            id: "test-id".into(),
            workflow_id: "wf-1".into(),
            status: RunStatus::Pending,
            trigger_context: Some(ctx.clone()),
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
        let tc = run.trigger_context.unwrap();
        assert_eq!(tc["type"], "tracker");
        assert_eq!(tc["issue_title"], "Bug report");
        assert_eq!(tc["issue_number"], 42);
    }

    #[test]
    fn workflow_run_manual_trigger_context() {
        let ctx = serde_json::json!({
            "type": "manual",
            "triggered_by": "user@example.com",
        });
        let serialized = serde_json::to_string(&ctx).unwrap();
        assert!(serialized.contains("manual"));
    }

    // ─── RunStatus equality ──────────────────────────────────────────────

    #[test]
    fn run_status_equality() {
        assert_eq!(RunStatus::Pending, RunStatus::Pending);
        assert_eq!(RunStatus::Running, RunStatus::Running);
        assert_eq!(RunStatus::Success, RunStatus::Success);
        assert_eq!(RunStatus::Failed, RunStatus::Failed);
        assert_ne!(RunStatus::Success, RunStatus::Failed);
    }

    // ─── Concurrency limit logic ─────────────────────────────────────────

    #[test]
    fn concurrency_limit_check_logic() {
        // Mirrors the check in check_triggers
        let limit: Option<u32> = Some(2);
        let active: u32 = 2;
        if let Some(l) = limit {
            assert!(active >= l, "Should skip when active >= limit");
        }
    }

    #[test]
    fn concurrency_no_limit_always_allows() {
        let limit: Option<u32> = None;
        assert!(limit.is_none(), "No limit should allow any number of runs");
    }
}
