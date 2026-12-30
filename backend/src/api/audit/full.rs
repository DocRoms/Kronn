// `POST /api/projects/:id/full-audit` — the unified end-to-end pipeline:
// install template if needed → run the assembled audit chain → create the
// validation discussion. Plus `POST /api/projects/:id/cancel-audit`
// which kills the running agent process and cleans the docs/ tree
// + redirector files so the project is back to a clean slate.

use std::convert::Infallible;

use axum::{
    extract::{Path, State},
    response::sse::{Event, Sse},
    Json,
};
use chrono::Utc;
use uuid::Uuid;

use crate::agents::runner;
use crate::core::scanner;
use crate::models::*;
use crate::AppState;

use super::helpers::{
    all_tds_decided_block, build_sub_audit_validation_prompt, build_validation_prompt,
    check_ai_dir_permissions, compute_audit_info_sync, detect_issue_tracker_mcp,
    detect_project_skills, partial_run_block, prior_partial_validation_block,
    remove_bootstrap_block, unchanged_steps_block,
};
use super::{detach_sse_stream, SseStream};

/// POST /api/projects/:id/full-audit
/// Unified endpoint: install template + run the assembled audit chain + create validation discussion.
/// Settles durable state and releases shared resources if the pipeline exits abnormally.
/// Subscriber disconnects cannot trigger it because audit streams run detached.
///
/// Also holds the shared power assertion (`core::power_guard`): default
/// `pmset` puts the machine to sleep mid-audit (a 1h27 freeze was measured
/// when the operator moved with the laptop), cf.
/// TD-20260717-run-power-assertion-sleep. The lease is refcounted, so a
/// concurrent workflow/agent run keeps the machine awake past this audit.
pub(super) struct AuditDropGuard {
    armed: bool,
    db: std::sync::Arc<crate::db::Database>,
    tracker: std::sync::Arc<std::sync::Mutex<crate::AuditTracker>>,
    /// Attached after the durable run row is created.
    run_id: Option<String>,
    project_id: String,
    power: Option<crate::core::power_guard::PowerLease>,
    /// Whether this guard owns the project's audit lease. When true, Drop
    /// releases it on EVERY exit path (normal, cancel, abandonment) — so no
    /// early `return` in the pipeline can leak a lease and wedge the project.
    leased: bool,
}

impl AuditDropGuard {
    pub(super) fn new(
        db: std::sync::Arc<crate::db::Database>,
        tracker: std::sync::Arc<std::sync::Mutex<crate::AuditTracker>>,
        run_id: Option<String>,
        project_id: String,
    ) -> Self {
        Self {
            armed: true,
            db,
            tracker,
            run_id,
            project_id,
            power: Some(crate::core::power_guard::acquire()),
            leased: false,
        }
    }

    /// Declare that this guard owns the project's audit lease — Drop will
    /// release it. Called right after `try_acquire_lease` succeeds.
    pub(super) fn hold_lease(&mut self) {
        self.leased = true;
    }

    /// Attach the `audit_runs` row id once it exists (the lease + guard are
    /// created BEFORE the insert so no await can leak the lease in between).
    pub(super) fn set_run_id(&mut self, run_id: String) {
        self.run_id = Some(run_id);
    }

    /// Normal ending reached — the pipeline finalized the run itself. The
    /// lease is still released on Drop (this only stops the interrupt path).
    pub(super) fn disarm(&mut self) {
        self.armed = false;
        self.release_power_assertion();
    }

    fn release_power_assertion(&mut self) {
        // Dropping the lease decrements the shared refcount; the OS assertion
        // is released only once the last active run lets go.
        self.power = None;
    }
}

impl Drop for AuditDropGuard {
    fn drop(&mut self) {
        // Internal failures leave only the short finalization path below.
        // Distinct from the AUDIT lease just below, which is different.
        self.release_power_assertion();
        // Order matters for the AUDIT (project) lease: it is released LAST,
        // only once this run's terminal state is settled — otherwise a
        // successor could start while the old run still reads as Running (two
        // Running rows) or have its fresh progress wiped by a late clear.
        if self.armed {
            tracing::warn!(
                "Audit for {} dropped mid-flight; cleaning up (run: {:?})",
                self.project_id,
                self.run_id
            );
            if let Ok(mut t) = self.tracker.lock() {
                t.clear_progress(&self.project_id);
            }
            if let Some(run_id) = self.run_id.clone() {
                let db = self.db.clone();
                // Either way the lease is no longer this scope's to release:
                // the abandonment task takes ownership (runtime case), or the
                // process is dying and the lease dies with it (no-runtime
                // case — never a sync release, the row is still Running and
                // the boot reconcile settles it).
                let leased = std::mem::take(&mut self.leased);
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    // Release ONLY after the Interrupted status is persisted:
                    // on a DB failure the lease stays held (fail-closed — the
                    // project refuses new runs rather than allowing a second
                    // Running row next to an unsettled one).
                    let tracker = self.tracker.clone();
                    let project_id = self.project_id.clone();
                    handle.spawn(async move {
                        let mut last_error = None;
                        for delay_ms in DROP_GUARD_RETRY_DELAYS_MS {
                            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                            let run_id = run_id.clone();
                            match db.with_conn(move |conn| {
                                crate::db::audit_runs::mark_interrupted(
                                    conn, &run_id, "audit pipeline dropped before completion",
                                )
                            }).await {
                                Ok(()) => {
                                    last_error = None;
                                    break;
                                }
                                Err(e) => last_error = Some(e),
                            }
                        }
                        match last_error {
                            None => {
                                if leased {
                                    if let Ok(mut t) = tracker.lock() {
                                        t.release_lease(&project_id);
                                    }
                                }
                            }
                            Some(e) => {
                                tracing::error!(
                                    "Drop-guard failed to finalize audit run: {e} — lease kept (fail-closed), offered to the cleanup action"
                                );
                                if leased {
                                    if let Ok(mut t) = tracker.lock() {
                                        t.orphaned_leases.insert(project_id.clone());
                                    }
                                }
                            }
                        }
                    });
                } else {
                    tracing::warn!("Drop-guard: no runtime (shutdown) — boot reconcile will settle run {run_id}");
                }
            }
        }
        // Release synchronously after normal completion or before row creation.
        if self.leased {
            if let Ok(mut t) = self.tracker.lock() {
                t.release_lease(&self.project_id);
            }
        }
    }
}

/// Delays before each attempt to settle a dropped run: one immediate try, then
/// two retries before its lease is reported orphaned (KT-1134).
const DROP_GUARD_RETRY_DELAYS_MS: [u64; 3] = [0, 500, 2_000];

/// Wait (bounded) for the owning audit worker to acknowledge a cancel.
///
/// The cancel handler only *requests* cancellation (sets the flag + kills
/// the agent PID); the worker that owns the run is the one that finalizes
/// it and stops touching `docs/`. It signals completion by removing the
/// project from `cancelled`. This wait lets the handler hold off its file
/// cleanup until the worker has actually stopped — otherwise the cleanup
/// races an in-flight Phase 1 (template install), and a cancel that
/// "succeeded" could leave the audit still running (Codex #10).
///
/// Returns `true` if the worker acknowledged within `timeout`, `false` on
/// timeout — meaning no live worker (audit already finished, or the
/// generator died); the caller then cleans the flag up itself.
async fn wait_for_cancel_ack(
    tracker: &std::sync::Arc<std::sync::Mutex<crate::AuditTracker>>,
    project_id: &str,
    timeout: std::time::Duration,
) -> bool {
    let start = std::time::Instant::now();
    loop {
        // A poisoned mutex is NOT an ack — assuming "not pending" there would
        // fabricate a false acknowledgment; treat it as still-pending and let
        // the timeout policy decide.
        let still_pending = tracker
            .lock()
            .map(|t| t.cancelled.contains(project_id))
            .unwrap_or(true);
        if !still_pending {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

pub use crate::api::discussions::stop_validation_agents;

/// One-shot SSE error response, used for every pre-launch refusal (bad
/// project, non-resumable run, already-running, unwired kind). Keeps the
/// refusal shape identical everywhere so clients parse one `error` event.
pub(super) fn sse_error(msg: impl Into<String>) -> Sse<SseStream> {
    sse_refusal(serde_json::json!({ "error": msg.into() }))
}

pub(super) fn sse_refusal(payload: serde_json::Value) -> Sse<SseStream> {
    let stream: SseStream = Box::pin(futures::stream::once(async move {
        Ok::<_, Infallible>(Event::default().event("error").data(payload.to_string()))
    }));
    Sse::new(stream)
}

pub async fn full_audit(
    state: State<AppState>,
    id: Path<String>,
    req: Json<LaunchAuditRequest>,
) -> Sse<SseStream> {
    full_audit_opened(state, id, req, None).await
}

/// [`full_audit`] launched by an agent: each step, and the validation room it
/// opens, are held to `opener`'s level (its room's or run's, else Standard).
pub async fn full_audit_opened(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<LaunchAuditRequest>,
    opener: Option<crate::db::trust::TrustOrigin>,
) -> Sse<SseStream> {
    // Look up project
    let project = state
        .db
        .with_conn({
            let id = id.clone();
            move |conn| crate::db::projects::get_project(conn, &id)
        })
        .await
        .ok()
        .flatten();

    if project.is_none() {
        return sse_error("Project not found");
    }

    // Safety: early return above guarantees project is Some
    let project = project.expect("project is Some after early return");
    let project_id = project.id.clone();
    let project_path_str = project.path.clone();
    let project_path = scanner::resolve_host_path(&project.path);
    if let Some(error) = crate::api::projects::template_merge::audit_launch_refusal(&project_path) {
        return sse_refusal(error);
    }
    // KT-1318 — a full audit writes a lot; below the configured free space Kronn
    // sweeps its orphaned lane build dirs first, then refuses with the reason.
    if let Err(pressure) =
        crate::api::disk::ensure_launch_headroom(&state.db, &project_id, &project_path).await
    {
        return sse_error(pressure.reason("start a full audit"));
    }
    // Every artefact derives from this one root (KT-1192); a configured
    // folder failing containment refuses the run.
    let docs_root = match crate::core::docs_location::DocsRoot::for_project(&project_path) {
        Ok(docs_root) => docs_root,
        Err(reason) => return sse_error(reason),
    };
    if let Some(refusal) = super::legacy_layout_refusal(&project_path) {
        return sse_refusal(refusal);
    }
    let project_default_skill_ids = project.default_skill_ids.clone();
    let briefing_notes =
        crate::api::projects::resolve_briefing_notes(&project_path, &project.briefing_notes);
    // KT-999 — the briefing's existing documentation reaches only the steps that
    // use it, and only when the setting (or the bench switch) is on.
    let briefing_docs_on =
        super::briefing_docs::prompt_enabled(state.config.read().await.audit_briefing_docs);
    let td_tasks_option = super::td_tasks::briefing_option_set(briefing_notes.as_deref(), None);
    // KT-1193 — the team's rules and bans: prompt block, detector, coding-rules doc.
    let project_rules = briefing_notes
        .as_deref()
        .and_then(super::briefing_rules::parse);
    // KT-1183 — experimental cross-agent audit; `None` keeps every step single-agent.
    let cross_agents = super::cross_audit::briefing_cross_agents(briefing_notes.as_deref(), None);
    // KT-1320 — a resume or a step retry runs on the footing of the run it
    // continues, unless the request names another tier or connection.
    let resumed_run = match req.resume_run_id.clone() {
        Some(run_id) => state
            .db
            .with_read_conn(move |conn| crate::db::audit_runs::get_by_id(conn, &run_id))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let (audit_tier, mut requested_connection_id, connection_from_run) =
        launch_footing(&req, resumed_run.as_ref());
    // The run's connection may have been deleted since: the agent's default
    // takes over, and the human is told, rather than the retry being refused.
    let mut connection_note = None;
    if let Some(id) = requested_connection_id
        .clone()
        .filter(|_| connection_from_run)
    {
        let lookup = id.clone();
        let still_there = matches!(
            state
                .db
                .with_read_conn(move |conn| {
                    crate::db::external_api_connections::get(conn, &lookup)
                })
                .await,
            Ok(Some(_))
        );
        if !still_there {
            requested_connection_id = None;
            connection_note = Some(format!(
                "The external API connection {id} of the run you continue no longer exists: \
                 this run uses the agent's default connection."
            ));
        }
    }
    // An exact model belongs to the connection it was chosen on.
    let audit_model = match launch_model(&req, resumed_run.as_ref()) {
        Ok(model) => model.filter(|_| connection_note.is_none()),
        Err(error) => return sse_error(error),
    };
    let agent_type = req.agent;
    if !super::agent_can_audit(&agent_type) {
        return sse_error(super::audit_refusal_message(&agent_type));
    }
    let agent_label = format!("{:?}", agent_type);
    // Snapshot the HTTP provider settings once for the whole run (a no-op for a
    // CLI agent): every step resolves the same models and endpoints.
    let agent_launcher = match super::agent_launch::AuditAgentLauncher::for_request(
        &state,
        &agent_type,
        requested_connection_id.as_deref(),
        opener.as_ref(),
    )
    .await
    {
        Ok(launcher) => launcher.with_model(audit_model.clone()),
        Err(error) => return sse_error(error),
    };
    let audit_connection_id = agent_launcher.connection_id();

    let tokens = {
        let config = state.config.read().await;
        config.tokens.clone()
    };

    let language = {
        let config = state.config.read().await;
        config.language.clone()
    };

    let resume_run_id_req = req.resume_run_id.clone();
    // A human's docs are never moved or written over without the briefing's
    // explicit choice; refused before the run takes the project's lease. A
    // resume continues a run that already started on this folder.
    // Read before this run records itself: only an earlier run is a proof.
    let recorded_run = super::has_recorded_full_run(&state, &project_id).await;
    if resume_run_id_req.is_none()
        && matches!(req.kind.unwrap_or_default(), crate::models::AuditKind::Full)
    {
        if let Some(refusal) =
            super::docs_folder_choice_refusal(&project_path, &docs_root, recorded_run)
        {
            return sse_refusal(refusal);
        }
    }
    let retry_steps_req = req.retry_steps.clone();
    let redo_steps_req = req.redo_steps.clone();
    let fresh_req = req.fresh.unwrap_or(false);
    let accept_unverified_agents_req = req.accept_unverified_agents.unwrap_or(false);
    let requested_kind = req.kind;
    let db = state.db.clone();
    let audit_tracker = state.audit_tracker.clone();
    let ws_broadcast = state.ws_broadcast.clone();
    let state_for_validation = state.clone();

    let drop_guard_db = db.clone();
    let drop_guard_tracker = audit_tracker.clone();
    let stream: SseStream = Box::pin(async_stream::try_stream! {
        // Atomic single-project lease — the ONE gate all three launch paths
        // share (Full, specialized, partial), replacing the old
        // check-tracker-then-check-db-then-insert race where two concurrent
        // launches could both see the project idle and both insert a Running
        // row. Taken under the tracker mutex so check-and-take can't
        // interleave. Refusing via an SSE `error` event is, from the client's
        // side, identical to the pre-stream `sse_error` used elsewhere.
        if !audit_tracker.lock().map(|mut t| t.try_acquire_lease(&project_id)).unwrap_or(false) {
            yield Event::default().event("error").data(
                serde_json::json!({
                    "error": "Audit already running for this project; wait for it to finish or use the cleanup action before launching another audit."
                }).to_string(),
            );
            return;
        }
        // Lease held. Build the guard IMMEDIATELY (no await in between) so it
        // owns the lease before any suspension point that could drop us — it
        // releases the lease on every exit path (normal, cancel, abandon).
        let mut drop_guard = AuditDropGuard::new(
            drop_guard_db,
            drop_guard_tracker,
            None, // run id attached just below, after the insert
            project_id.clone(),
        );
        drop_guard.hold_lease();
        if let Some(error) = crate::api::projects::template_merge::audit_launch_refusal(&project_path) {
            drop_guard.disarm();
            yield Event::default().event("error").data(error.to_string());
            return;
        }
        crate::api::projects::template_merge::clean_integrated_merge(&project_path);

        // Clear any stale cancellation flag for this project.
        if let Ok(mut tracker) = audit_tracker.lock() {
            tracker.cancelled.remove(&project_id);
        }

        // Resolve kind + resume checkpoint UNDER the lease. When
        // `resume_run_id` is set the persisted row is authoritative for BOTH
        // kind and checkpoint, and it must be THE MOST RECENT run of the
        // project, any status: an Interrupted run with a newer successor
        // (Completed OR a later Interrupted attempt) describes docs that
        // successor has since rewritten — "finishing" it would clobber
        // fresher output. Resolving after the lease closes the TOCTOU where
        // another run could finish between validation and insert. Every
        // rejection is a hard error, never a silent fresh run.
        // KT-841 — steps the interrupted predecessor already completed
        // CLEANLY (no CLI failure, no validation warning), keyed by
        // 1-based step index. Populated below only on resume. Drives the
        // per-step skip decision so a warned step past a chain of later
        // successes still gets retried WITHOUT replaying those successes
        // (the old `step <= resume_from` contiguous check replayed them).
        let mut already_succeeded_steps: std::collections::HashSet<u32> =
            std::collections::HashSet::new();
        // KT-1130 — the carried steps the predecessor recorded `unchanged`.
        let mut already_unchanged_steps: std::collections::HashSet<u32> =
            std::collections::HashSet::new();
        // KT-1131 — carried steps a human accepted, with who and why.
        let mut accepted_rows: Vec<AcceptedStep> = Vec::new();
        // KT-1389 — the documentary notes the run being resumed had recorded.
        let mut resumed_notes: Option<String> = None;
        if retry_steps_req.is_some() && resume_run_id_req.is_none() {
            yield Event::default().event("error").data(
                serde_json::json!({ "error": "retry_steps needs resume_run_id: only a step of an interrupted run can be retried alone" }).to_string(),
            );
            return;
        }
        let (kind, resume_from) = if let Some(run_id) = resume_run_id_req.clone() {
            // KT-1199 — an audit a colleague committed and left unfinished:
            // rebuilt here from the committed state (matching steps trusted,
            // the others replayed), then resumed like any interrupted run.
            let adopted = db.with_conn({
                let run_id = run_id.clone();
                let pid = project_id.clone();
                let pp = project_path.clone();
                move |conn| Ok(super::run_state::adopt_repo_run(conn, &pid, &pp, &run_id))
            }).await;
            let adoption_error = match adopted {
                Ok(Ok(inherited)) => {
                    if inherited > 0 {
                        tracing::info!("Audit run {run_id} rebuilt from the repository: {inherited} step(s) inherited");
                    }
                    None
                }
                Ok(Err(msg)) => Some(msg),
                Err(e) => Some(format!("resume_run_id lookup failed: {e}")),
            };
            if let Some(msg) = adoption_error {
                yield Event::default().event("error").data(
                    serde_json::json!({ "error": msg }).to_string(),
                );
                return;
            }
            let fetched = db.with_conn({
                let run_id = run_id.clone();
                let pid = project_id.clone();
                move |conn| {
                    let row = crate::db::audit_runs::get_by_id(conn, &run_id)?;
                    let latest = crate::db::audit_runs::list_recent(conn, &pid, 1)?
                        .into_iter().next();
                    let steps = crate::db::audit_runs::list_audit_steps(conn, &run_id)?;
                    Ok((row, latest, steps))
                }
            }).await;
            let resolved = match fetched {
                Ok((row, latest, steps)) => {
                    if latest.as_ref().map(|l| l.id != run_id).unwrap_or(true) {
                        Err(format!(
                            "resume_run_id {run_id} is not the project's most recent run — \
                             a newer attempt supersedes it; launch a fresh audit instead"
                        ))
                    } else {
                        resumed_notes = row.as_ref().and_then(|run| run.documentary_notes.clone());
                        resolve_resume_row(&run_id, row.as_ref(), &project_id).map(|plan| (plan, steps))
                    }
                }
                Err(e) => Err(format!("resume_run_id lookup failed: {e}")),
            };
            match resolved {
                Ok((plan, steps)) => {
                    already_succeeded_steps = already_succeeded_step_indices(&steps);
                    already_unchanged_steps = already_unchanged_step_indices(&steps);
                    accepted_rows = accepted_steps(&steps);
                    plan
                }
                Err(msg) => {
                    yield Event::default().event("error").data(
                        serde_json::json!({ "error": msg }).to_string(),
                    );
                    return;
                }
            }
        } else {
            // KT-1169 — a launch never ignores an audit it could resume.
            let latest = db.with_conn({
                let pid = project_id.clone();
                move |conn| crate::db::audit_runs::latest_resumable(conn, &pid)
            }).await;
            let refusal = match latest {
                Ok(latest) => fresh_launch_refusal(latest.as_ref(), fresh_req),
                Err(e) => Some(format!("Could not read the project's latest audit run (db): {e} — launch refused.")),
            };
            if let Some(msg) = refusal {
                yield Event::default().event("error").data(
                    serde_json::json!({ "error": msg }).to_string(),
                );
                return;
            }
            (requested_kind.unwrap_or_default(), 0u32)
        };
        let kind_label = kind.as_label();

        // `Custom` requires a body that S2.D3-D5 still need to design — for
        // now surface a clean error rather than silently running an empty loop.
        if matches!(kind, crate::models::AuditKind::Custom) {
            yield Event::default().event("error").data(
                serde_json::json!({ "error": "AuditKind::Custom is not yet wired (S2.D3-D5)" }).to_string(),
            );
            return;
        }

        // 0.9.0 — chained audit ("un seul audit qui envoie du pâté"): a Full
        // run appends every focused sub-audit after the 9 foundation steps, so
        // ONE launch covers docs + security + docker + perf + a11y + database +
        // API design + code quality, and the single validation discussion at
        // the end confirms the WHOLE TD set. Each chained step carries a
        // relevance gate (see CHAINED_STEP_GATE) so a dimension that doesn't
        // apply to the project writes a one-liner and moves on. RGAA stays
        // on-demand (French legal norm, superset of the chained a11y pass).
        // Sub-audits remain individually launchable via `kind` for surgical
        // re-scans (the recommendations engine keeps suggesting those).
        let steps: Vec<super::AnalysisStep> = super::steps_for(kind, &docs_root);
        // Index of the first chained sub-audit step (1-based), used to inject
        // the relevance gate into the prompt at build time.
        let first_chained_step = super::ANALYSIS_STEPS.len() + 1;
        let total_steps = steps.len();
        // Recompute from the actual documents, including predecessors created
        // before documentary failures were persisted on their owning steps.
        // KT-1308 — the pages the run's agents fetched, held against the `url:`
        // citations of what a step writes. A resume starts from what the run it
        // continues had read (KT-1328).
        let mut fetch_tracker = match resume_run_id_req.clone() {
            Some(previous) => {
                let saved = db.with_conn(move |conn| crate::db::audit_runs::run_fetches(conn, &previous)).await;
                crate::core::run_provenance::FetchTracker::resumed(saved.ok().flatten().as_deref())
            }
            None => crate::core::run_provenance::FetchTracker::default(),
        }
        .with_services(plugin_services());
        let mut documentary_recovery = if resume_run_id_req.is_some() && should_optimize_documents(kind) {
            let previous_reads = crate::core::run_provenance::RunProvenance::of(&None, &fetch_tracker);
            let run = previous_reads.fetched.is_some().then_some(&previous_reads);
            match crate::core::document_optimization::analyze_with(&project_path, run) {
                Ok(report) => super::document_repair::recovery_plan(
                    &report.diagnostics,
                    &steps,
                    &super::document_repair::Blame::load(&project_path),
                ),
                Err(error) => {
                    yield Event::default().event("error").data(serde_json::json!({
                        "error": format!("Cannot inspect documentary recovery targets: {error}")
                    }).to_string());
                    return;
                }
            }
        } else { Default::default() };
        // KT-1312 — a step a human accepted is not queued again by a blocker its
        // document still holds: only `redo_steps` runs it again.
        documentary_recovery.retain(|step, _| !accepted_rows.iter().any(|row| row.step == *step));
        for step in documentary_recovery.keys() { already_succeeded_steps.remove(step); }
        // KT-1211 (M6) — steps the run inherited as done that the human asked
        // to redo because the sources moved since they ran.
        if let Some(redo) = redo_steps_req.as_deref().filter(|redo| !redo.is_empty()) {
            let not_done: Vec<u32> = redo
                .iter()
                .filter(|step| !already_succeeded_steps.contains(step))
                .copied()
                .collect();
            if resume_run_id_req.is_none() || !not_done.is_empty() {
                yield Event::default().event("error").data(
                    serde_json::json!({
                        "error": format!(
                            "redo_steps names step(s) {not_done:?} that are not done steps of the run being resumed: only an inherited, done step can be redone (a failed step is retried, not redone)"
                        )
                    }).to_string(),
                );
                return;
            }
            for step in redo {
                already_succeeded_steps.remove(step);
                already_unchanged_steps.remove(step);
            }
        }
        accepted_rows.retain(|row| already_succeeded_steps.contains(&row.step));
        let retry_only: Option<std::collections::BTreeSet<u32>> = match retry_steps_req.as_deref() {
            None => None,
            Some(requested) => match retry_selection(requested, total_steps as u32, &already_succeeded_steps) {
                Ok(only) => Some(only),
                Err(msg) => {
                    yield Event::default().event("error").data(
                        serde_json::json!({ "error": msg }).to_string(),
                    );
                    return;
                }
            },
        };
        // A checkpoint beyond the pipeline is a corrupt/mismatched row, not a
        // request to skip everything — REFUSE it rather than clamp (a clamp
        // to total_steps would silently jump to validation-only on a run
        // nothing vouches for). == total_steps stays legal (validation only).
        if resume_from > total_steps as u32 {
            yield Event::default().event("error").data(
                serde_json::json!({
                    "error": format!("resume checkpoint {resume_from} exceeds the {total_steps}-step {kind_label} pipeline — corrupt run row, launch a fresh audit")
                }).to_string(),
            );
            return;
        }

        // 0.8.2 — record this audit in `audit_runs` (status='Running',
        // finalized at pipeline end / abnormal exit). Powers the health-badge
        // sparkline + audit-history doc. The insert is MANDATORY: `accepted`
        // below announces "the run is real", and every downstream contract
        // (drop-guard finalization, resume, cancel persistence) needs the
        // row — a failed insert refuses the launch instead of running
        // unaccounted. The guard releases the lease on the early return.
        // KT-1211 — a step killed with its backend never ended: its target is
        // half-written and nothing in memory remembers what it was. Put it
        // back from the snapshot taken before that step, before this run
        // takes its own snapshots of the targets.
        {
            // Boot settles these already; this is the net for a backend that
            // did not go through boot (a run recorded since), or for a run boot
            // left open because an agent of it could not be stopped. Every open
            // run of the project has its agents stopped again first: a survivor
            // is still writing the very file being settled.
            if let Err(error) = super::step_guard::settle_open_runs_before_launch(
                &db, &project_id, &project_path, accept_unverified_agents_req,
            ).await {
                yield Event::default().event("error").data(error.event_data());
                return;
            }
        }
        let audit_run_id = Uuid::new_v4().to_string();
        let audit_started_at = Utc::now();
        let inserted = {
            let run_id = audit_run_id.clone();
            let pid = project_id.clone();
            let agent_name = agent_label.clone();
            let connection = audit_connection_id.clone();
            let requested_model = audit_model.clone();
            let opener = opener.clone();
            let inherited_reads = fetch_tracker.saved();
            db.with_conn(move |conn| {
                let tx = conn.unchecked_transaction()?;
                crate::db::audit_runs::insert_running(
                    &tx, &run_id, &pid, kind_label, &agent_name, audit_started_at,
                )?;
                // With the row: a run stopped before its first step is resumable too.
                crate::db::audit_runs::set_run_fetches(&tx, &run_id, &inherited_reads)?;
                crate::db::audit_runs::set_run_launch(&tx, &run_id, audit_tier, connection.as_deref(), requested_model.as_deref())?;
                if let Some(opener) = &opener {
                    crate::db::trust::record_opener(
                        &tx, crate::db::trust::Opened::Audit(&run_id), opener,
                    )?;
                }
                tx.commit()?;
                Ok(())
            }).await
        };
        if let Err(e) = inserted {
            yield Event::default().event("error").data(
                serde_json::json!({
                    "error": format!("Could not record the audit run (db): {e} — launch refused.")
                }).to_string(),
            );
            return;
        }
        drop_guard.set_run_id(audit_run_id.clone());
        agent_launcher.bind_run(&audit_run_id);
        agent_launcher.bind_project(&project_id);

        // KT-931 — a resumed run INHERITS the steps its predecessor completed
        // cleanly, recorded on its own row before anything else can interrupt
        // it: the next resume of THIS run (which skips them) must still find
        // them succeeded and re-run only what failed again.
        if !already_succeeded_steps.is_empty() {
            let carried: Vec<(u32, String)> = steps
                .iter()
                .enumerate()
                .map(|(index, step)| (index as u32 + 1, step_file_label(step).to_string()))
                .filter(|(step, _)| already_succeeded_steps.contains(step))
                .collect();
            let run_id = audit_run_id.clone();
            let from_run_id = resume_run_id_req.clone().unwrap_or_default();
            if let Err(e) = db.with_conn(move |conn| {
                crate::db::audit_runs::carry_over_steps(conn, &run_id, &from_run_id, &carried, Utc::now())
            }).await {
                // Unrecorded, the next resume would replay the whole chain.
                yield Event::default().event("error").data(
                    serde_json::json!({
                        "error": format!("Could not record the steps this resume inherits (db): {e} — launch refused.")
                    }).to_string(),
                );
                return;
            }
        }

        // KT-1131 — a single-step retry keeps the run's other failures on record.
        if let Some(only) = retry_only.as_ref() {
            let unretried: Vec<u32> = (1..=total_steps as u32)
                .filter(|step| !already_succeeded_steps.contains(step) && !only.contains(step))
                .collect();
            let run_id = audit_run_id.clone();
            let from_run_id = resume_run_id_req.clone().unwrap_or_default();
            if let Err(e) = db.with_conn(move |conn| {
                crate::db::audit_runs::carry_over_failed_steps(conn, &run_id, &from_run_id, &unretried)
            }).await {
                yield Event::default().event("error").data(
                    serde_json::json!({
                        "error": format!("Could not record the steps this retry leaves failed (db): {e} — launch refused.")
                    }).to_string(),
                );
                return;
            }
        }

        // KT-1134 — a validation agent of an earlier run writes docs/ too: it
        // stops before this run touches them.
        stop_validation_agents(&state_for_validation, &project_id).await;
        // KT-1174 — decisions.md and the TD record lines as the run found
        // them: only those settle a TD at the end. A resume keeps its
        // predecessor's.
        let adr_baseline = {
            let (root, docs) = (project_path.clone(), docs_root.dir(&project_path));
            let found = tokio::task::spawn_blocking(move || crate::core::adr::StartOfRun::capture(&root, &docs))
                .await.unwrap_or_default();
            let (run_id, previous_id, fallback) = (audit_run_id.clone(), resume_run_id_req.clone(), found.clone());
            match db.with_conn(move |conn| {
                crate::db::audit_runs::record_adr_baseline(conn, &run_id, previous_id.as_deref(), found)
            }).await {
                Ok(baseline) => baseline,
                Err(e) => {
                    tracing::warn!("Could not record the run's ADR baseline: {e}");
                    fallback
                }
            }
        };

        // KT-1199 — the run, portable by the repository: its state file is
        // rewritten from the run's rows at each step and at the end. The DB
        // and these digests stay authoritative; the file is never read back.
        let run_state_writer = std::sync::Arc::new(super::run_state::RunStateWriter::new(
            project_path.clone(),
            audit_run_id.clone(),
            super::run_state::RunStateMeta::capture(
                &project_path,
                super::validate::operator_pseudo(&state_for_validation).await,
                resume_run_id_req.clone(),
            ),
            steps
                .iter()
                .enumerate()
                .map(|(index, step)| (index as u32 + 1, step_file_label(step).to_string()))
                .collect(),
        ));
        {
            let writer = run_state_writer.clone();
            let _ = db.with_conn(move |conn| { writer.sync(conn, false); Ok(()) }).await;
        }

        // CONTRACTUAL revocation (Codex A5): this run is about to mutate
        // docs/, so any prior "Validated" state is stale the moment we
        // start. A failed revocation refuses the run (the armed guard
        // settles the row as Interrupted) — never warn-and-continue, or a
        // project could stay Validated on the faith of pre-mutation state.
        {
            let pp = project_path.clone();
            let revoked = tokio::task::spawn_blocking(move || {
                crate::core::kronn_state::revoke_validated(&pp)
            }).await;
            match revoked {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    yield Event::default().event("error").data(
                        serde_json::json!({
                            "error": format!("Could not revoke the prior validation state: {e} — launch refused (the Validated badge must never outlive a new mutation).")
                        }).to_string(),
                    );
                    return;
                }
                Err(e) => {
                    yield Event::default().event("error").data(
                        serde_json::json!({ "error": format!("revocation task failed: {e}") }).to_string(),
                    );
                    return;
                }
            }
        }

        // Launch confirmation, emitted BEFORE Phase 1. `start` only fires
        // after template install + legacy migration + ownership fixup, which
        // on a fresh project can exceed the MCP bridge's start-wait — the
        // bridge would then close the stream and interrupt a perfectly
        // healthy audit (Codex #7). `accepted` says "the run is real and
        // owns the lease"; `start` still follows with the step count.
        yield Event::default().event("accepted").data(
            serde_json::json!({
                "audit_run_id": audit_run_id,
                "kind": kind_label,
            }).to_string()
        );

        // Seed live progress so GET /audit-status can report where we are
        // even when the SSE client (browser tab) went away.
        if let Ok(mut t) = audit_tracker.lock() {
            t.start_progress(&project_id, total_steps as u32, "full_audit");
            t.set_auditor(&project_id, agent_type.clone(), audit_tier, audit_connection_id.clone(), audit_model.clone());
            // Phase 1 starts here; advance_step will update to "auditing"
            // once the assembled step chain begins. The intermediate installing
            // phase is visible by checking step_index == 0.
            if let Some(entry) = t.progress.get_mut(&project_id) {
                entry.phase = "installing".into();
            }
        }

        let run_docs_snapshot = match crate::core::doc_provenance::snapshot_tracked(&project_path) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                yield Event::default().event("error").data(serde_json::json!({"error": error, "fatal": true}).to_string());
                return;
            }
        };

        // ── Phase 1: Install template if needed ──
        // 0.8.2 — Specialized audit kinds (non-Full) skip template
        // installation. They are focused re-scans that assume Full has
        // already laid down `docs/` for the project. Running them on a
        // bare project would produce findings against a non-existent
        // baseline, which is rarely what the user wants.
        let is_full = matches!(kind, crate::models::AuditKind::Full);
        use crate::core::docs_folder::DocsFolderState;
        // Decided from the folder's content, not the scanner status: a human
        // `docs/` or `AGENTS.md` reads TemplateInstalled without any template.
        let folder = crate::core::docs_folder::folder_state_with_runs(
            &project_path,
            docs_root.rel(),
            recorded_run,
        );
        let template_installed = is_full && matches!(folder, DocsFolderState::Missing);
        // Kronn's own docs get the template files they lack, never over existing ones.
        let install_template =
            template_installed || (is_full && matches!(folder, DocsFolderState::KronnManaged));
        let configured_adapter =
            crate::core::root_agent_files::adapter_for_agent_type(&agent_type);

        if install_template {
            let pp = project_path_str.clone();
            let install_root = docs_root.clone();
            let install_briefing = briefing_notes.clone();
            let fresh_install = template_installed;
            let install_result = tokio::task::spawn_blocking(move || -> Result<(crate::core::legacy_docs::LegacyMigrationReport,), String> {
                let project_path = scanner::resolve_host_path(&pp);
                if !project_path.exists() {
                    return Err(format!("Project path not found: {}", project_path.display()));
                }

                let mut detected_adapters =
                    crate::core::root_agent_files::detect_agent_adapters(&project_path);
                if let Some(adapter) = configured_adapter {
                    detected_adapters.insert(adapter);
                }

                // The run's root: the steps, checks and state files read the same folder.
                let docs_target = install_root.dir(&project_path);
                if docs_target.exists() {
                    if let Err(e) = check_ai_dir_permissions(&docs_target) {
                        return Err(format!("{}/ permission error: {}",
                            docs_target.file_name().and_then(|n| n.to_str()).unwrap_or("docs"), e));
                    }
                }

                // KT-1192 — hand-curated docs move to `legacy/` only on the
                // briefing's explicit choice, never silently here.
                let legacy_report = crate::core::legacy_docs::LegacyMigrationReport::skipped("not-chosen");

                let template_dir = crate::api::projects::resolve_templates_dir();
                if !template_dir.exists() {
                    return Err(format!("Templates directory not found: {}", template_dir.display()));
                }

                let docs_template = template_dir.join("docs");
                crate::core::template_manifest::apply_renames(&project_path, &docs_template)?;
                if docs_template.is_dir() {
                    crate::api::projects::copy_dir_nondestructive_in(&project_path, &docs_template, &docs_target, &install_root)?;
                }
                super::briefing::sync_briefing_file(&project_path, install_briefing.as_deref())?;
                // Ownership first: a run stopped before its end leaves a folder
                // a fresh relaunch still reads as Kronn's.
                crate::core::kronn_state::mark_template_installed(&project_path)?;
                crate::core::template_manifest::record_install(&project_path, &docs_template)?;
                crate::api::projects::ensure_agent_writable_subfolders(&project_path, &docs_target);

                // 0.8.4 (#295) — auto-write `docs/linked-repos.md` from
                // the project's linked_repos list. Catch-up for projects
                // created before the push→pull migration: the disc/WF
                // prompts no longer inject the block inline, so the
                // file on disk IS the source of truth. Idempotent +
                // no-op on empty list (file is removed if present).
                if let Err(e) = crate::api::projects::sync_linked_repos_doc_in(&project_path, &docs_target, &project.linked_repos) {
                    tracing::warn!(
                        "Failed to seed {} during audit Phase 1 (project {}): {}",
                        install_root.path("linked-repos.md"), project.name, e
                    );
                }

                // Install only the shared entry plus adapters present in the
                // target repository or explicitly selected for this audit.
                // Every emitted template is rendered before publication, so a
                // crashed audit cannot leave raw placeholders.
                // A top-up leaves the root agent files as the last audit left them.
                if !fresh_install {
                    runner::fix_file_ownership(&project_path);
                    return Ok((legacy_report,));
                }
                let adapter_report =
                    crate::core::root_agent_files::install_detected_agent_files(
                        &project_path,
                        &template_dir,
                        &detected_adapters,
                    );
                for failure in adapter_report.failed {
                    tracing::warn!("Agent instruction install failed: {failure}");
                }

                // 0.8.3 (#278) — inject the Kronn-managed block into
                // every detected root agent file. Replaces the pre-0.8.3
                // `copy if !exists` loop that silently skipped user-
                // curated files → the agent never learned that Kronn
                // had put `docs/AGENTS.md` in place. The new helper:
                //   - Creates the file with Kronn block + Kronn template
                //     when the file is missing.
                //   - Prepends just the Kronn block above the user's
                //     existing content when the file exists, byte-
                //     preserving everything the user already wrote.
                //   - Re-renders ONLY the marker zone on a re-audit,
                //     so the user's content never piles up duplicates.
                // Failures on one file don't abort the audit — we log
                // and move on so a single locked / permission-denied
                // file doesn't break the whole install path.
                for filename in crate::core::root_agent_files::desired_agent_template_paths(
                    &project_path,
                    &detected_adapters,
                )
                .into_iter()
                .filter(|path| {
                    crate::core::root_agent_files::KRONN_ROOT_AGENT_FILES.contains(path)
                }) {
                    let src = template_dir.join(filename);
                    let template_body = std::fs::read_to_string(&src).ok();
                    match crate::core::root_agent_files::inject_or_update_if_entry_exists(
                        &project_path,
                        filename,
                        template_body.as_deref(),
                        &install_root,
                    ) {
                        Ok(outcome) => {
                            tracing::debug!(
                                "Kronn block in {}: {:?}",
                                filename, outcome
                            );
                        }
                        Err(e) => {
                            tracing::warn!(
                                "Failed to inject Kronn block in {}: {}",
                                filename, e
                            );
                        }
                    }
                }

                runner::fix_file_ownership(&project_path);
                Ok((legacy_report,))
            }).await.unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

            let legacy_migration = match install_result {
                Err(e) => {
                    // Install failed — drop progress so the UI stops polling with
                    // a stale "installing" state.
                    if let Ok(mut t) = audit_tracker.lock() { t.clear_progress(&project_id); }
                    let err = serde_json::json!({ "error": e });
                    yield Event::default().event("error").data(err.to_string());
                    return;
                }
                Ok((report,)) => report,
            };

            crate::core::mcp_scanner::ensure_local_exclude(&project_path_str, &docs_root.path("var/"));

            // 0.8.3 (#272) — surface the legacy-docs migration so the
            // frontend can show a toast + list of moved entries. The
            // report carries `migrated=false` + a skip_reason when
            // nothing was done (no docs/, already-Kronn-managed,
            // empty docs/). Frontend renders only when migrated=true.
            if legacy_migration.migrated {
                yield Event::default().event("legacy_docs_migrated").data(
                    serde_json::to_string(&legacy_migration).unwrap_or_else(|_| "{}".into())
                );
            }
        }

        let tmpl_event = serde_json::json!({ "installed": template_installed });
        yield Event::default().event("template_installed").data(tmpl_event.to_string());

        // KT-1173 — `docs/project.md` from the briefing's closed answers,
        // checked read-only against the project's tracking connections.
        if is_full {
            let report = super::project_doc::fill_project_doc_for_audit(
                &state, &project_id, &project_path, project.repo_url.as_deref(), briefing_notes.as_deref(),
            ).await;
            if !report.mismatches.is_empty() || report.error.is_some() {
                tracing::warn!("{} for project {project_id}: {report:?}", docs_root.path("project.md"));
            }
            yield Event::default().event("project_doc").data(
                serde_json::to_string(&report).unwrap_or_else(|_| "{}".into())
            );
        }
        super::briefing_rules::sync_from_notes(&project_path, briefing_notes.as_deref());

        // KT-1021, KT-1324 — what this run audits; a resume says whether the sources
        // moved since the run it continues. Read once Kronn's own install is done:
        // a fresh install writes the root `AGENTS.md` pointer, which counts as
        // source, so a print taken before it never matched the next run's. Before
        // the `.mcp.json` swap below, which rewrites a source file for the run.
        {
            let pp = project_path.clone();
            let (head, branch, fingerprint) = tokio::task::spawn_blocking(move || {
                let (head, branch) = crate::core::checksums::git_head_and_branch(&pp);
                let fingerprint = crate::core::checksums::stable_source_tree_fingerprint(&pp)
                    .ok()
                    .flatten();
                (head, branch, fingerprint)
            }).await.unwrap_or_default();
            let run_id = audit_run_id.clone();
            let previous_id = resume_run_id_req.clone();
            let (h, b, f) = (head.clone(), branch.clone(), fingerprint.clone());
            let previous = db.with_conn(move |conn| {
                crate::db::audit_runs::set_run_provenance(
                    conn, &run_id, h.as_deref(), b.as_deref(), f.as_deref(), None,
                )?;
                match previous_id {
                    Some(id) => crate::db::audit_runs::get_by_id(conn, &id),
                    None => Ok(None),
                }
            }).await;
            match previous {
                Ok(Some(previous)) => {
                    if let Some(message) = resume_drift_message(&previous, head.as_deref(), fingerprint.as_deref()) {
                        tracing::warn!("{message}");
                        // KT-1211 (M6) — saved on the run: the timeline and the
                        // validation prompt say it after the toast is gone.
                        let (run_id, saved) = (audit_run_id.clone(), message.clone());
                        if let Err(e) = db.with_conn(move |conn| {
                            crate::db::audit_runs::set_resume_drift(conn, &run_id, &saved)
                        }).await {
                            tracing::warn!("Could not record the resume's source drift: {e}");
                        }
                        yield Event::default().event("warning").data(
                            serde_json::json!({ "message": message }).to_string(),
                        );
                    }
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("Could not record the audit run's provenance: {e}"),
            }
        }

        // 0.8.3 (#280) — MCP allowlist for the audit. On projects
        // with 10+ MCP servers wired (Fastly, Docker, GitLab, M365,
        // Playwright, …), the agent's system prompt balloons to 12-
        // 15K tokens of tool descriptions BEFORE it starts thinking.
        // The audit doesn't need any of those — it reads local files
        // and fills templates. We swap `.mcp.json` for a filtered
        // version covering only the introspection / reasoning /
        // lookup tools, then restore via RAII Drop when this handler
        // returns (success OR panic). Discussions / workflows that
        // would spawn during this window see the filtered set + a
        // banner explains; trade-off documented in the swap module.
        // The ACP broker applies the same exclusions to Kronn's own bridge.
        let _audit_session = crate::core::audit_mcp_filter::AuditSessionGuard::enter(&project_path);
        let _audit_mcp_swap = crate::core::audit_mcp_filter::AuditMcpSwap::install(&project_path)
            .ok()
            .flatten();
        if let Some(ref swap) = _audit_mcp_swap {
            let r = swap.report();
            yield Event::default().event("audit_mcp_filtered").data(
                serde_json::json!({
                    "kept": r.kept,
                    "dropped": r.dropped,
                    "kept_count": r.kept.len(),
                    "dropped_count": r.dropped.len(),
                }).to_string()
            );
        }

        // KT-1000 — read after the MCP swap: the source cascade depends on
        // the servers the agent will actually be handed.
        let version_ctx = super::version_context::VersionContext::load(
            &db, &project_id, &project_path, &project_path_str, &agent_launcher, &agent_type,
        ).await;
        tracing::info!("audit {}: version source {:?}", project_id, version_ctx.source);
        fetch_tracker.injected(&version_ctx.snapshot);
        save_fetches(&db, &audit_run_id, &fetch_tracker).await;

        if let Err(error) = crate::core::doc_provenance::note_snapshot_writes(
            &project_path, &run_docs_snapshot, crate::core::doc_provenance::DocWriter::FullAudit,
        ) {
            yield Event::default().event("step_warning").data(serde_json::json!({"step": 0, "reason": error}).to_string());
        }

        // ── Phase 2: Run the assembled audit chain ──
        // Remove bootstrap prompt
        let index_file = docs_root.file(&project_path, "AGENTS.md");
        if index_file.exists() {
            remove_bootstrap_block(&project_path, &index_file);
        }
        agent_launcher.bind_docs(&project_path, &docs_root);

        // 0.9.0 security blocker — PRE-AGENT redaction boundary. The audit
        // agent runs with the project root as cwd + full fs access, so it can
        // `Read` a prior `docs/tech-debt/TD-*.md` directly; a leaked secret
        // literal there would enter its context (which leaves the machine)
        // before we ever rewrite the file. Sanitize the Kronn-managed priors in
        // place NOW — before the snapshot/digest below and before the step loop
        // spawns any agent — so the snapshot hashes, the injected dedup digest,
        // and anything the agent reads are all already clean.
        // The audit's own artifacts (chain target files + docs/tech-debt/*.md).
        let redact_targets: Vec<String> = steps.iter().map(|s| s.target_file.to_string()).collect();
        match super::redact_artifacts::sanitize_all(&project_path, &redact_targets, "pre-agent") {
            Ok(r) => {
                if !r.is_empty() {
                    tracing::warn!(
                        target: "kronn::invariant", files = r.len(),
                        "audit: redacted secret literal(s) from existing priors before agent read (pre-agent)"
                    );
                }
            }
            // FAIL-CLOSED: if we cannot guarantee the priors are clean, abort
            // before any agent spawns — a literal must never reach the model.
            Err(e) => {
                tracing::error!(
                    target: "kronn::invariant", error = %e,
                    "audit: PRE-AGENT redaction failed — aborting run, publishing nothing"
                );
                let run_id = audit_run_id.clone();
                match db.with_conn(move |conn| crate::db::audit_runs::mark_failed(conn, &run_id, "secret-redaction failed — run aborted fail-closed")).await {
                    Ok(()) => drop_guard.disarm(),
                    Err(e2) => tracing::error!("mark_failed failed for {audit_run_id}: {e2} — drop-guard left armed"),
                }
                if let Ok(mut t) = audit_tracker.lock() {
                    t.clear_progress(&project_id);
                }
                let ev = serde_json::json!({
                    "result": "error", "fatal": true,
                    "error": format!("secret-redaction failed before agent read (pre-agent): {e}"),
                });
                yield Event::default().event("error").data(ev.to_string());
                return;
            }
        }

        // 0.8.2 — Snapshot the existing `docs/tech-debt/` directory BEFORE
        // Step 8 has a chance to touch it. Used by the reconciliation
        // pass (after the loop) to classify TDs that the agent did NOT
        // re-emit (Fixed / Stale / Missed / Uncertain). Cheap operation
        // — content-hashes a handful of small markdown files. Survives
        // a fresh project (empty Vec). Runs AFTER the pre-agent redaction
        // above so a one-time sanitization doesn't read as spurious drift.
        let pre_audit_td_snapshot = super::reconciliation::snapshot_tech_debt_dir(
            &docs_root.dir(&project_path),
        );
        // KT-1208 — human TD decisions, restored after the run if it undid one.
        let td_decisions_before = crate::core::td_decisions::snapshot(&docs_root.dir(&project_path));

        // chantier 4 (2026-06-04) — Option C re-audit dedup list. When the
        // project already has tech-debt entries, an in-place re-audit tends
        // to recopy the priors (the agent SEES them in the target file →
        // Carried + anti-repetition → finds nothing new). We inject the
        // priors as an explicit dedup list into Step 8 and force a fresh
        // full pass (see `render_known_debt_block`). Empty on a first audit
        // → block is never injected → unchanged from-scratch behaviour.
        let prior_td_digests = super::reconciliation::digest_prior_tech_debt(
            &docs_root.dir(&project_path),
        );

        // 0.8.3 (#274) — cumulative token counter surfaced on each
        // `step_done`. Without this, the frontend had to estimate
        // audit cost after-the-fact from the validation discussion
        // (which only exists post-Phase 3) and couldn't show "you've
        // spent X tokens after Y steps, optimise step Z now".
        //
        // The `started_at` we surface in the `start` SSE event is the
        // SAME wallclock taken at the very top of this handler (line
        // ~119, before Phase 1 — template install + legacy migration
        // + bootstrap inject). Re-declaring it here would shift the
        // anchor forward by the Phase 1 duration (~10-30 s on first
        // audits) and the frontend's live-elapsed counter would jump
        // BACK in time once the SSE event lands, leaving the user
        // staring at a counter that re-starts from 0 mid-run.
        // KT-927 — unknown (`None`) until a step's agent reports something, so a
        // run whose runtime reports nothing never shows "0 tokens".
        let mut run_tokens = super::agent_launch::RunTokens::default();
        // The model last written on the run row, so a step writes it only when it changes.
        let mut recorded_model: Option<String> = None;
        // 0.8.3 (#311) — track resume + completion status. On every
        // successful `step_done` the run's `progress` records it AND
        // persists the exact count via `update_last_completed_step`. At
        // end-of-stream `progress.outcome()` decides between:
        //   - `complete()`         (the whole assembled chain succeeded)
        //   - `mark_interrupted()` (some step failed or never ran —
        //                          resumable later, only those steps)
        //   - `mark_failed()`      (catastrophic failure, e.g. start_agent
        //                          returned Err for every step)
        // KT-931 — a run some of whose steps failed still gets a
        // validation discussion for the steps that succeeded (it just
        // stays Interrupted and names the steps to redo); only a run
        // where nothing succeeded has nothing to validate.
        // When resuming, `progress` is primed with the steps the
        // predecessor completed cleanly, so the completion check at
        // end-of-stream considers them. The resume checkpoint was
        // validated against total_steps at launch (out-of-range = refused).
        let mut progress = RunProgress::new(
            total_steps as u32,
            already_succeeded_steps.iter().copied(),
        )
        .with_founding_step(founding_step_index(&steps))
        .with_carried_unchanged(already_unchanged_steps.iter().copied())
        .with_carried_accepted(accepted_rows.iter().map(|row| row.step));
        // The documentary-optimization gate (an invented path) blocks the
        // validation of the whole run — it is a run-level verdict, not a step's.
        let mut docs_blocked: bool = false;
        // Findings indices actually (re)written this run — successful steps
        // plus resume-skipped ones (written by the interrupted predecessor of
        // the same logical audit). Reconciliation unions TD ids from THESE,
        // never from an index a failed/warned step left stale on disk.
        let mut freshly_written_indices: Vec<String> = Vec::new();
        // Docs a step of this launch proved it rewrote: only they get fresh
        // citation fingerprints with the baseline.
        let mut rewritten_docs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let start = serde_json::json!({
            "total_steps": total_steps,
            "started_at": audit_started_at.to_rfc3339(),
        });
        yield Event::default().event("start").data(start.to_string());
        if let Some(note) = &connection_note {
            yield Event::default().event("warning").data(
                serde_json::json!({ "message": note }).to_string(),
            );
        }

        // 0.8.7 STEP 0 — anti-hallu canonical section maintenance.
        // Runs once at the start of every audit BEFORE the numbered
        // steps. Deterministic Rust function (no LLM call, no token
        // cost). Writes/refreshes the `<!-- kronn:section name=
        // "anti-hallu" -->` block at the top of `docs/AGENTS.md`. The
        // doctrine then lives in the file every subsequent step + every
        // future agent reading the project sees. Idempotent — silently
        // no-op when the file already carries the section at today's
        // date. Cross-cuts resume : even if `resume_from > 0`, we still
        // run STEP 0 because it's cheap and may correct a section that
        // drifted since the interrupted run.
        match super::anti_hallu_step::apply(&project_path) {
            Ok(super::anti_hallu_step::AntiHalluApplyResult::Inserted) => {
                let ev = serde_json::json!({
                    "step": "anti-hallu",
                    "result": "inserted",
                    "file": docs_root.path("AGENTS.md"),
                });
                yield Event::default().event("anti_hallu_step").data(ev.to_string());
            }
            Ok(super::anti_hallu_step::AntiHalluApplyResult::Refreshed) => {
                let ev = serde_json::json!({
                    "step": "anti-hallu",
                    "result": "refreshed",
                    "file": docs_root.path("AGENTS.md"),
                });
                yield Event::default().event("anti_hallu_step").data(ev.to_string());
            }
            Ok(super::anti_hallu_step::AntiHalluApplyResult::NoOp)
            | Ok(super::anti_hallu_step::AntiHalluApplyResult::FileMissing) => {
                // FileMissing happens on a fresh-bootstrap audit where the
                // template hasn't been copied yet at this call site —
                // unusual but not fatal. Step 1 will create AGENTS.md
                // from the template (which already contains the section).
            }
            Err(e) => {
                // STEP 0 failures are non-fatal — log a warning event and
                // let the audit continue. The subsequent steps still run,
                // they just don't get a fresh section.
                tracing::warn!("STEP 0 anti-hallu apply failed: {e}");
                let ev = serde_json::json!({
                    "step": "anti-hallu",
                    "result": "error",
                    "error": e.to_string(),
                });
                yield Event::default().event("anti_hallu_step").data(ev.to_string());
            }
        }

        // ── Deterministic detectors (chantier 1, 2026-06-03) ──
        // Run cheap mechanical source scans ONCE up front; the rendered
        // block is injected into the Step 8 (tech-debt) prompt as
        // ground-truth anchors the agent must account for. Off the async
        // executor (filesystem walk) via spawn_blocking.
        let (detector_signals, ecosystems) = {
            let p = project_path.clone();
            let rules = project_rules.clone().unwrap_or_default().rules;
            match tokio::task::spawn_blocking(move || {
                crate::core::audit_detectors::scan_project_with_rules(&p, &rules)
            })
            .await
            {
                Ok(scan) => (scan.signals, scan.ecosystems),
                Err(e) => {
                    // Detector panic must not abort the audit, but it must not
                    // be silent either (consistency with chantier 3 logging).
                    tracing::error!("audit detectors panicked, Step 8 gets no signals: {e}");
                    (Vec::new(), Vec::new())
                }
            }
        };

        // 0.8.8 PR-A — read the anti-hallucination mode once for the whole run.
        // In `enforce`, each step that writes a doc is gated on mechanical
        // `[src:]` citation verification, with a bounded corrective retry; in
        // `off`/`warn` the gate is inert and each step runs exactly once.
        let enforce_mode = crate::core::anti_halluc::current_mode()
            == crate::core::anti_halluc::AntiHallucMode::Enforce;

        // KT-1306 — which step introduced each documentary blocker: the final
        // gate charges (and a resume redoes) that step, not the target's owner.
        let mut doc_blame = if resume_run_id_req.is_some() {
            super::document_repair::Blame::load(&project_path)
        } else {
            let mut blame = super::document_repair::Blame::reset(&project_path);
            // KT-1353 — what the committed documents already got wrong is not
            // the founding step's doing: it is recorded as pre-existing.
            if should_optimize_documents(kind) {
                // KT-1308 — against the run's provenance, as the step baseline is.
                let run_provenance = crate::core::run_provenance::RunProvenance::of(&version_ctx.snapshot, &fetch_tracker);
                match crate::core::document_optimization::analyze_with(&project_path, Some(&run_provenance)) {
                    Ok(report) => {
                        let held: Vec<_> = report.blocking_diagnostics().cloned().collect();
                        blame.seed_preexisting(&project_path, &held);
                    }
                    Err(e) => tracing::warn!("Pre-run documentary blockers not recorded: {e}"),
                }
            }
            blame
        };

        // KT-1353 — the exact gate replacements Kronn applied during this run,
        // and the problems it let through, kept to be said to the human.
        let mut documentary_autofixes: Vec<(u32, crate::core::document_optimization::AppliedFix)> = Vec::new();
        let mut documentary_preexisting: Vec<crate::core::document_optimization::Diagnostic> = Vec::new();
        // KT-1389 — a resume inherits what the steps it carries over as done had
        // left in the notes (the references and commands below), recorded on its
        // own row right away so the next interruption does not lose them either.
        let carried = super::document_repair::carried_notes(
            resumed_notes.as_deref(),
            |step| already_succeeded_steps.contains(&step),
        );
        // KT-1387 — the commands the documents still cite once a step's
        // attempts are spent: told to the step, never a blocker.
        let mut documentary_unverified_commands: Vec<(u32, crate::core::document_optimization::Diagnostic)> = carried.unverified_commands;
        // KT-1388 — stack conflicts and unproven closures the documents still
        // hold at the end: advice recorded for the human, never a blocker.
        let mut documentary_advisories: Vec<crate::core::document_optimization::Diagnostic> = Vec::new();
        // KT-1370 — the markers Kronn demoted to flagged backticked paths once a
        // step's attempts were spent, with the step that left each one.
        let mut unverified_references: Vec<(u32, crate::core::document_optimization::DemotedReference)> = carried.unverified;
        if let Some(notes) = super::document_repair::notes_json(&documentary_preexisting, &documentary_advisories, &documentary_autofixes, &unverified_references, &documentary_unverified_commands) {
            let run_id = audit_run_id.clone();
            if let Err(error) = db.with_conn(move |conn|
                crate::db::audit_runs::set_documentary_notes(conn, &run_id, &notes)
            ).await {
                tracing::warn!("Documentary notes of {audit_run_id} not carried over: {error}");
            }
        }

        for (step_num, analysis_step) in steps.iter().enumerate() {
            // KT-1199 — what the previous step left, before anything else runs.
            {
                let writer = run_state_writer.clone();
                let _ = db.with_conn(move |conn| { writer.sync(conn, false); Ok(()) }).await;
            }
            // Check for cancellation before each step
            if audit_tracker.lock().map(|t| t.cancelled.contains(&project_id)).unwrap_or(false) {
                // Persist the terminal status BEFORE acknowledging: the ack
                // releases the waiting cancel handler into its file cleanup,
                // and a fire-and-forget write could lose a DB failure and
                // leave the row Running with no safety net. On failure the
                // guard stays ARMED so its Drop stamps Interrupted (boot
                // reconcile is the last resort).
                // KT-1211 — a cancel between two steps wrote nothing: the step
                // about to start is where it stopped (0 = before step 1). A run
                // that completed a step settles Interrupted and stays resumable.
                let run_id = audit_run_id.clone();
                let stopped_at = if step_num == 0 { 0 } else { step_num as u32 + 1 };
                let persisted = db.with_conn(move |conn| {
                    crate::db::audit_runs::mark_cancelled_at_step(conn, &run_id, stopped_at)
                }).await;
                match persisted {
                    Ok(_) => drop_guard.disarm(),
                    Err(e) => tracing::error!(
                        "mark_cancelled failed for {audit_run_id}: {e} — leaving the drop-guard armed"
                    ),
                }
                {
                    let writer = run_state_writer.clone();
                    let _ = db.with_conn(move |conn| { writer.sync(conn, false); Ok(()) }).await;
                }
                // Acknowledge the cancel: clear progress AND remove the flag
                // so the waiting handler knows the worker has stopped and it's
                // safe to clean up docs/ without racing us.
                if let Ok(mut t) = audit_tracker.lock() {
                    t.clear_progress(&project_id);
                    t.cancelled.remove(&project_id);
                }
                let cancelled = serde_json::json!({ "status": "cancelled" });
                yield Event::default().event("cancelled").data(cancelled.to_string());
                return;
            }

            let step = step_num + 1;
            let file_label = step_file_label(analysis_step);

            // 0.8.3 (#311) — resume support. Skip steps the previous
            // interrupted run already completed CLEANLY (KT-841: per-step,
            // from `already_succeeded_steps` — NOT a `step <= resume_from`
            // contiguous check, which used to replay every step past a
            // warning that itself froze the checkpoint). We still advance
            // the tracker's `step_index` so the UI bar shows correct
            // progress, but we don't spawn an agent for these.
            if already_succeeded_steps.contains(&(step as u32)) {
                if let Ok(mut t) = audit_tracker.lock() {
                    t.advance_step(&project_id, step as u32, Some(file_label.to_string()));
                }
                // Written by the interrupted predecessor of this same logical
                // audit — counts as freshly emitted for reconciliation.
                if analysis_step.target_file.contains("inconsistencies-") {
                    freshly_written_indices.push(analysis_step.target_file.to_string());
                }
                // Surface to the frontend so it can render a "(skipped — already done)"
                // marker on the step instead of pretending we re-did the work.
                yield Event::default().event("step_skipped").data(
                    serde_json::json!({
                        "step": step, "total": total_steps, "file": file_label, "reason": "resume",
                    }).to_string()
                );
                continue;
            }
            // KT-1131 — a failed step the user did not ask to retry stays failed.
            if retry_only.as_ref().is_some_and(|only| !only.contains(&(step as u32))) {
                if let Ok(mut t) = audit_tracker.lock() {
                    t.advance_step(&project_id, step as u32, Some(file_label.to_string()));
                }
                yield Event::default().event("step_skipped").data(
                    serde_json::json!({
                        "step": step, "total": total_steps, "file": file_label, "reason": "not_retried",
                    }).to_string()
                );
                continue;
            }

            if let Ok(mut t) = audit_tracker.lock() {
                t.advance_step(&project_id, step as u32, Some(file_label.to_string()));
                // 0.8.3 — clear per-step ephemeral chips so a stale
                // "🔧 Read" or per-step token count from step N-1
                // doesn't leak into the poll snapshot for step N.
                // run_tokens stays intact (cumulative).
                t.clear_step_chips(&project_id);
            }

            let step_start = serde_json::json!({
                "step": step, "total": total_steps, "file": file_label
            });
            yield Event::default().event("step_start").data(step_start.to_string());

            // 0.8.4 (#298) — persist per-step metrics for the recap panel.
            // Idempotent on (audit_run_id, step_index) so resuming an
            // interrupted run (#311) that re-fires step_start for the
            // first replayed step doesn't crash on UNIQUE.
            {
                let run_id = audit_run_id.clone();
                let log_run_id = run_id.clone();
                let label = file_label.to_string();
                let started = Utc::now();
                if let Err(e) = db.with_conn(move |conn| {
                    crate::db::audit_runs::insert_audit_step_start(
                        conn, &run_id, step as u32, &label, started,
                    )
                }).await {
                    tracing::error!("Failed to persist audit step start for run {log_run_id}: {e}");
                }
            }

            let today = Utc::now().format("%Y-%m-%d").to_string();
            // Chained sub-audit steps get the relevance gate FIRST — a
            // dimension foreign to the project must cost one line, not a
            // full agent pass.
            let gate = super::gate_for_step(step, first_chained_step);
            let reverify = super::reverifies_target(&project_path, step, analysis_step);
            let mut full_prompt = super::dated_step_prompt(gate, &super::step_prompt_body(analysis_step, reverify), Utc::now(), &docs_root);

            if let Some(ref notes) = briefing_notes {
                full_prompt.push_str(&super::briefing::briefing_prompt_section_for(
                    notes,
                    &docs_root,
                    analysis_step.target_file,
                    briefing_docs_on,
                ));
            }
            // chantier 1 (2026-06-03) — inject deterministic detector signals
            // ONLY into the tech-debt step (Step 8). They anchor the dimension
            // coverage with verifiable file:line signals the LLM single-pass
            // commonly misses.
            if analysis_step.target_file.ends_with("inconsistencies-tech-debt.md") {
                // Shared with the partial pipeline (Codex lot-3 #4): the
                // detector signals and the known-debt digests travel together.
                full_prompt.push_str(&super::step8_context_block(&detector_signals, &ecosystems, &prior_td_digests, &docs_root));
            }
            if let Some(block) = version_ctx.block_for(analysis_step.target_file) {
                full_prompt.push_str(&block);
            }
            if let Some(block) = super::commit_context::block_for(&project_path, analysis_step.target_file, &docs_root) {
                full_prompt.push_str(&block);
            }
            full_prompt.push_str(&super::decisions_context_block(&project_path, analysis_step, &adr_baseline.decisions, &docs_root));
            full_prompt.push_str(&super::briefing_rules::prompt_block(analysis_step.target_file, project_rules.as_ref()));
            // 0.8.3 (#272) — pre-existing user docs are migrated to
            // docs/legacy/ before the audit runs. Tell the agent to
            // READ them FIRST as the primary source of truth when
            // filling fresh Kronn templates. Only inject the block
            // when docs/legacy/ actually exists (a fresh project or
            // a re-audit on already-Kronn-managed docs has no
            // legacy/ subdir).
            let legacy_dir_exists = docs_root.file(&project_path, "legacy").is_dir();
            if legacy_dir_exists {
                full_prompt.push_str(&docs_root.relocate(include_str!("prompts/legacy-docs.md")));
            }

            // 0.8.3 (#274) — per-step instrumentation. The audit UI
            // shows a static "Step N/M — file.md" today; users have
            // no signal for how long things take or what tokens are
            // burning. We track:
            //   - step_started_at: wall-clock start (Instant)
            //   - step_usage:     max(input+output) seen via
            //     `parse_claude_stream_line` — Claude reports
            //     cumulative usage per call, so the largest reading is
            //     correct (NOT a sum, which would double-count). An
            //     agent that does not speak stream-json (ACP — OpenCode,
            //     the adapters —, HTTP) reports through the process's
            //     own usage counters instead (KT-927: they used to read
            //     0 here). `None` = the runtime reported nothing.
            //   - run_tokens: running counter across all
            //     finished steps + the current one's last reading.
            // Surfaced via the enriched `step_done` event below; the
            // frontend then displays per-step + total tokens + a
            // live elapsed counter (computed client-side from the
            // step_started_at wallclock).
            let step_started_at = std::time::Instant::now();

            // KT-841 — rewrite-proof snapshot BEFORE the agent runs (parity
            // with `drift.rs`'s partial pipeline). Taken ONCE per step,
            // outside the retry loop below, so a retry is still compared
            // against the state before the FIRST attempt, not a partially
            // rewritten intermediate. Compared as the LAST gate, after
            // CLI/validator/enforce, so equality only means `unchanged` when
            // every other gate was already green.
            let pre_snapshot = match super::validation::target_snapshot(&project_path, analysis_step.target_file) {
                Ok(snap) => snap,
                Err(reason) => {
                    // Unreadable pre-state (≠ absent): fail before burning tokens.
                    yield Event::default().event("step_warning").data(
                        serde_json::json!({
                            "step": step, "file": file_label,
                            "reason": reason, "repaired_from_template": false,
                        }).to_string()
                    );
                    yield Event::default().event("step_done").data(
                        serde_json::json!({
                            "step": step, "success": false, "file": file_label,
                            "tokens": 0, "duration_ms": 0,
                            "total_tokens": run_tokens.total(),
                        }).to_string()
                    );
                    progress.record_failure(step as u32);
                    continue;
                }
            };
            // Snapshot the full human-owned surface, not just target_file:
            // Step 9 and future review prompts may legitimately edit several
            // docs during one attempt.
            let validated_docs_snapshot =
                match super::helpers::capture_validated_docs(&project_path) {
                    Ok(snapshot) => snapshot,
                    Err(reason) => {
                        yield Event::default().event("step_warning").data(
                            serde_json::json!({
                                "step": step, "file": file_label,
                                "reason": reason, "repaired_from_template": false,
                            }).to_string()
                        );
                        yield Event::default().event("step_done").data(
                            serde_json::json!({
                                "step": step, "success": false, "file": file_label,
                                "tokens": 0, "duration_ms": 0,
                                "total_tokens": run_tokens.total(),
                            }).to_string()
                        );
                        progress.record_failure(step as u32);
                        continue;
                    }
                };

            // KT-1211 — the target as it is before the agent runs, kept durably
            // while the step is not done: a cancel (or a crash, found at the
            // next launch) puts the doc back from it instead of leaving it
            // half-written. Unreadable targets already failed above.
            let pre_content: Option<String> = if analysis_step.target_file == "REVIEW" {
                None
            } else {
                let content = super::step_guard::read_target(&project_path, analysis_step.target_file)
                    .ok()
                    .flatten();
                let (run_id, target, saved) = (
                    audit_run_id.clone(), analysis_step.target_file.to_string(), content.clone(),
                );
                if let Err(e) = db.with_conn(move |conn| {
                    crate::db::audit_runs::save_step_snapshot(conn, &run_id, step as u32, &target, saved.as_deref())
                }).await {
                    tracing::warn!("Could not keep the pre-step snapshot of step {step}: {e}");
                }
                content
            };
            // What the agent is seen writing is kept durably: a crash settles
            // the target only from content it can vouch for.
            let mut target_watch = super::step_guard::TargetWatch::new(
                &project_path, analysis_step.target_file, pre_content.as_deref(),
            );
            // KT-1360 — where HEAD and the files outside the docs root stand
            // before the agent runs; settled after every attempt.
            let step_remit = super::step_remit::StepRemit::capture(&project_path, &docs_root).await;
            let mut remit_notes: Vec<String> = Vec::new();
            // KT-1370 — what this step's documentary gate demoted after its last attempt.
            let mut step_demotions: Vec<crate::core::document_optimization::DemotedReference> = Vec::new();

            // Correct blockers before final validation, at most twice per
            // step. Full's documentary gate also applies in off/warn mode;
            // the global provenance setting still controls the enforce gate.
            let mut recovery_targets = documentary_recovery.get(&(step as u32)).cloned().unwrap_or_default();
            if reverify && should_optimize_documents(kind) {
                match super::document_repair::with_stale_target(&project_path, analysis_step.target_file, recovery_targets.clone()) {
                    Ok(targets) => recovery_targets = targets,
                    // The end-of-run documentary gate still checks this document.
                    Err(e) => tracing::warn!("Audit step {} ({}): stale citation check skipped: {}", step, file_label, e),
                }
                tracing::info!(
                    "Audit step {} ({}) re-verifies a filled target: {} stale reference(s) before the agent",
                    step, file_label, recovery_targets.iter().filter(|d| d.path == analysis_step.target_file).count()
                );
            }
            // KT-1388 — the final review reads the documents side by side: a
            // stack version the manifests or another document contradict is
            // handed to it, whichever step wrote it, with both places named.
            if should_optimize_documents(kind)
                && super::ANALYSIS_STEPS.last().is_some_and(|last| last.prompt == analysis_step.prompt)
            {
                match super::document_repair::with_stack_conflicts(&project_path, recovery_targets.clone()) {
                    Ok(targets) => recovery_targets = targets,
                    // The end-of-run documentary gate still checks the stack versions.
                    Err(e) => tracing::warn!("Audit step {} ({}): cross-document stack check skipped: {}", step, file_label, e),
                }
            }
            // Taken before ANY write of the step, the cross-agent path's
            // included: what that path writes is the step's own doing.
            let documentary_snapshot = if should_optimize_documents(kind) {
                match super::document_repair::snapshot_for_recovery(&project_path, &recovery_targets) {
                    Ok(snapshot) => Some(snapshot),
                    Err(reason) => {
                        yield Event::default().event("error").data(serde_json::json!({
                            "step":step,"file":file_label,"error":reason,"fatal":true
                        }).to_string());
                        return;
                    }
                }
            } else { None };
            // KT-1306 — the blockers already there before this step ran are not
            // its doing: reported, never blocking it unless handed to it.
            let documentary_baseline: Vec<crate::core::document_optimization::Diagnostic> = if documentary_snapshot.is_some() {
                // KT-1308 — held against what the run read so far, so an
                // unbacked `deps:` / `url:` citation already there is in it.
                let run_provenance = crate::core::run_provenance::RunProvenance::of(&version_ctx.snapshot, &fetch_tracker);
                match crate::core::document_optimization::analyze_with(&project_path, Some(&run_provenance)) {
                    Ok(report) => report.blocking_diagnostics().cloned().collect(),
                    Err(e) => {
                        tracing::warn!("Audit step {} ({}): pre-step documentary baseline unavailable: {}", step, file_label, e);
                        Vec::new()
                    }
                }
            } else { Vec::new() };

            // KT-1183 — a finding step under the cross-agent option: Kronn
            // runs the agents, arbitrates and writes the step's documents.
            let cross_handled = match cross_agents.as_deref() {
                Some(agents) if crate::core::cross_audit::is_cross_checked_target(analysis_step.target_file, &docs_root) => {
                    yield Event::default().event("cross_audit_start").data(serde_json::json!({
                        "step": step, "file": file_label, "experimental": true,
                        "agents": agents.iter().map(crate::core::cross_audit::agent_label).collect::<Vec<_>>(),
                    }).to_string());
                    let runner = super::cross_audit::LauncherRunner {
                        state: state_for_validation.clone(),
                        tier: audit_tier,
                        project_path: project_path.clone(),
                        project_path_str: project_path_str.clone(),
                        project_id: project_id.clone(),
                        tokens: tokens.clone(),
                        step_target: analysis_step.target_file.to_string(),
                        opener: opener.clone(),
                        fetches: std::sync::Arc::new(std::sync::Mutex::new(
                            crate::core::run_provenance::FetchTracker::default().with_services(plugin_services()),
                        )),
                    };
                    let outcome = super::cross_audit::run_cross_step(
                        &runner, &project_path, agents,
                        // No step directive: it says "write the file", the opposite
                        // of detection mode, which closes the prompt itself (KT-1278).
                        &full_prompt,
                    ).await;
                    if let Ok(read) = runner.fetches.lock() {
                        fetch_tracker.absorb(&read);
                    }
                    save_fetches(&db, &audit_run_id, &fetch_tracker).await;
                    if let Some(remit) = &step_remit {
                        let report = remit.settle().await;
                        for event in super::step_remit::warning_events(step, file_label, &report) {
                            yield event;
                        }
                        remit_notes.extend(report.messages());
                    }
                    let outcome = outcome.map(|mut report| {
                        let run = crate::core::run_provenance::RunProvenance::of(&version_ctx.snapshot, &fetch_tracker);
                        let corrected = report.settle_provenance(&run);
                        if corrected > 0 {
                            tracing::warn!("Audit step {step} ({file_label}): {corrected} finding(s) cited a source the run never read, marked not verified");
                        }
                        report
                    });
                    let briefing_warning = super::helpers::restore_step_briefing(&project_path, &validated_docs_snapshot).err();
                    let mut cross_unchanged = false;
                    let (mut success, mut warning, report) = match outcome {
                        Ok(mut report) => match super::cross_audit::write_outputs(&project_path, analysis_step.target_file, agents, &audit_run_id, &mut report) {
                            Ok(changed) => {
                                cross_unchanged = !changed;
                                // KT-1079: the writes stay; validated docs are marked, a failed record only warns.
                                let unmarked = super::helpers::mark_validated_doc_writes(
                                    &project_path,
                                    &validated_docs_snapshot,
                                    crate::core::doc_provenance::DocWriter::FullAudit,
                                )
                                .err()
                                .map(|e| format!("documentation protection notice for {file_label}: {e}"));
                                let (ok, w) = super::validation::validate_step_output(true, &project_path, analysis_step.target_file);
                                (ok, unmarked.or(w.map(|w| w.reason)), Some(report))
                            }
                            Err(e) => (false, Some(format!("cross-agent audit could not write its documents: {e}")), Some(report)),
                        },
                        Err(e) => (false, Some(format!("cross-agent audit: {e}")), None),
                    };
                    warning = briefing_warning.or(warning);
                    if let Some(report) = report.as_ref() {
                        let disputes = super::cross_audit::dispute_discussion(&project_id, &agent_type, &language, audit_tier, report);
                        let mut dispute_id = disputes.as_ref().map(|(d, _)| d.id.clone());
                        let (run_id, label, agents_owned) = (audit_run_id.clone(), file_label.to_string(), agents.to_vec());
                        let snapshot = report.clone();
                        let persisted = db.with_conn(move |conn| {
                            super::cross_audit::persist(conn, &run_id, step as u32, &label, &agents_owned, &snapshot, disputes.as_ref())
                        }).await;
                        if let Err(e) = persisted {
                            success = false;
                            warning = Some(format!("cross-agent audit provenance could not be recorded (db): {e}"));
                            dispute_id = None;
                        }
                        yield Event::default().event("cross_audit").data(
                            super::cross_audit::summary_json(report, step, dispute_id.as_deref()).to_string(),
                        );
                    }
                    if let Some(reason) = warning.as_ref() {
                        yield Event::default().event("step_warning").data(serde_json::json!({
                            "step": step, "file": file_label,
                            "reason": reason, "repaired_from_template": false,
                        }).to_string());
                    }
                    let usage = report.as_ref().map(|r| r.usage()).unwrap_or(crate::db::audit_runs::StepTokens::UNKNOWN);
                    let cost = report.as_ref().and_then(|r| r.cost_usd_micros());
                    let duration_ms = step_started_at.elapsed().as_millis() as u64;
                    run_tokens.add(usage.total());
                    if success && cross_unchanged {
                        yield Event::default().event("step_unchanged").data(
                            serde_json::json!({ "step": step, "file": file_label }).to_string(),
                        );
                    }
                    yield Event::default().event("step_done").data(serde_json::json!({
                        "step": step,
                        "success": success,
                        "outcome": step_outcome_label(success, cross_unchanged),
                        "file": file_label,
                        "tokens": usage.total(),
                        "duration_ms": duration_ms,
                        "total_tokens": run_tokens.total(),
                        "cost_usd_micros": cost,
                        "cross_audit": true,
                    }).to_string());
                    {
                        let (run_id, warn_reason, recorded_total) = (audit_run_id.clone(), warning.clone(), run_tokens.total());
                        if let Err(e) = db.with_conn(move |conn| {
                            crate::db::audit_runs::finalize_audit_step_with_outcome(
                                conn, &run_id, step as u32, Utc::now(), duration_ms, &usage,
                                recorded_total, success, warn_reason.as_deref(), false, success && cross_unchanged,
                            )?;
                            if let Some(cost) = cost {
                                crate::db::audit_runs::set_step_cost(conn, &run_id, step as u32, cost)?;
                            }
                            Ok(())
                        }).await {
                            tracing::error!("Failed to finalize cross-agent audit step {step}: {e}");
                        }
                    }
                    if success {
                        if analysis_step.target_file.contains("inconsistencies-") {
                            freshly_written_indices.push(analysis_step.target_file.to_string());
                        }
                        let succeeded = progress.record_success(step as u32);
                        let run_id = audit_run_id.clone();
                        if let Err(e) = db.with_conn(move |conn| {
                            crate::db::audit_runs::update_last_completed_step(conn, &run_id, succeeded)
                        }).await {
                            tracing::error!("Failed to persist last_completed_step after cross-agent step {step}: {e}");
                        }
                    } else {
                        progress.record_failure(step as u32);
                    }
                    true
                }
                _ => false,
            };

            // The detector disposition gate retries too (KT-1323): the TD
            // index step gets the bounded budget whenever signals fired.
            let detector_gated = analysis_step.target_file.ends_with("inconsistencies-tech-debt.md")
                && !detector_signals.is_empty();
            let max_attempts = if enforce_mode || documentary_snapshot.is_some() || detector_gated {
                super::anti_hallu_enforce::MAX_ATTEMPTS
            } else {
                1
            };
            let mut attempt: usize = 0;
            let mut citation_feedback = (!recovery_targets.is_empty())
                .then(|| super::document_repair::feedback(&recovery_targets));
            if resume_run_id_req.is_some() && documentary_snapshot.is_some() {
                if let Some(feedback) = super::validation::coverage_repair_feedback(&project_path, analysis_step.target_file) {
                    citation_feedback.get_or_insert_with(String::new).push_str(&feedback);
                }
            }
            let mut previous_attempt_usage: Option<crate::db::audit_runs::StepTokens> = None;
            let mut step_cost = super::agent_launch::StepCost::default();
            let rewritten_before = rewritten_docs.clone();
            'attempts: loop {
            if cross_handled {
                break 'attempts;
            }
            attempt += 1;
            let mut step_usage = crate::db::audit_runs::StepTokens::UNKNOWN;
            let mut stream_turns = super::agent_launch::StreamTurns::default();
            let attempt_prompt = super::finish_step_prompt(
                &full_prompt, citation_feedback.as_deref(), step, analysis_step, &docs_root,
            );

            // An HTTP agent's loop is a task and an ACP agent's work a session
            // in a process the ACP host owns: Stop reaches either through this
            // token, the counterpart of the PID a direct CLI agent is killed
            // by. Registered BEFORE the start, which for an HTTP agent awaits
            // the provider's first response (minutes, on a cold local model)
            // and for an ACP agent the handshake: a Stop in that window must
            // still find it.
            let attempt_cancel = agent_launcher.stops_with_token().then(tokio_util::sync::CancellationToken::new);
            if let Some(cancel) = &attempt_cancel {
                if let Ok(mut tracker) = audit_tracker.lock() {
                    tracker.agent_cancels.insert(project_id.clone(), cancel.clone());
                }
            }
            // An ACP agent reports its tool calls here, an HTTP agent on its run.
            let (activity_sink, activity_rx) = tokio::sync::watch::channel(None);
            match agent_launcher.start(
                &agent_type,
                audit_tier,
                &project_path,
                &project_path_str,
                &attempt_prompt,
                &tokens,
                attempt_cancel.clone(),
                analysis_step.target_file,
                Some(activity_sink),
            ).await {
                Ok(mut process) => {
                    // Register the child PID for cancellation — of a direct CLI
                    // agent only. The child of an HTTP or ACP run is a lifeline
                    // that does no work: killing it made the pipeline believe
                    // the step was over while the agent kept going, and it
                    // would end the wait before the agent's process was
                    // reaped. Those are stopped through `attempt_cancel`.
                    if attempt_cancel.is_none() {
                        if let Some(pid) = process.child.id() {
                            if let Ok(mut tracker) = audit_tracker.lock() {
                                tracker.running_pids.insert(project_id.clone(), pid);
                            }
                            // KT-1211 (M5) — the group and the leader's start
                            // stamp, so a boot after a crash kills an agent the
                            // dead backend left writing the docs.
                            let stamp = tokio::task::spawn_blocking(move || {
                                crate::core::agent_orphans::start_stamp(pid)
                            }).await.ok().flatten();
                            let run_id = audit_run_id.clone();
                            if let Err(e) = db.with_conn(move |conn| {
                                crate::db::audit_runs::set_agent_process(conn, &run_id, pid as i64, stamp.as_deref())
                            }).await {
                                tracing::warn!("Could not record the agent's process group: {e}");
                            }
                        }
                    }

                    let is_stream_json = process.output_mode == runner::OutputMode::StreamJson;
                    if !is_stream_json && !agent_launcher.reports_tool_inputs() {
                        fetch_tracker.mark_unobservable();
                    }
                    // An agent without stream-json (HTTP, ACP) reports its tokens and
                    // tools on the run, not in its lines: looked at on every line and
                    // on every tick, so a tool chain without prose still shows progress.
                    let mut activity = (!is_stream_json).then(|| {
                        super::agent_launch::StepActivityWatch::new(
                            super::agent_launch::AuditActivityProbe::new(
                                process.tool_activity_probe(),
                                Some(activity_rx.clone()),
                            ),
                            agent_type.clone(),
                        )
                    });
                    let mut recent = super::agent_launch::StepRecentFeed::new(
                        (!is_stream_json).then(|| process.tool_activity_probe()),
                    );
                    let mut activity_tick = tokio::time::interval(super::agent_launch::ACTIVITY_TICK);
                    activity_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    // The cost Claude's stream-json states on its `result` line.
                    let mut stream_cost: Option<u64> = None;
                    // 0.8.3 (#309) — Zombie audit detection.
                    //
                    // The naive `while let Some(line) = process.next_line().await`
                    // blocks indefinitely when the child claude exits but its
                    // stdout pipe is still held open by descendant processes
                    // (npx-launched MCP servers — `sequential-thinking`,
                    // `memory`, `context7` — inherit the stdout fd and don't
                    // release it on parent exit). Result: the audit stays
                    // "auditing step N/total" forever in the tracker, the user
                    // can't proceed, and 100+k tokens are wasted on a run
                    // that's actually dead.
                    //
                    // Fix: `tokio::select!` with a 60s idle deadline. Every
                    // 60s without a new line, we check `try_wait()` on the
                    // child. If the child exited cleanly OR was reaped by
                    // an external SIGKILL, we treat the stream as ended
                    // and break out so the loop can emit `step_done` and
                    // move on. 60s is generous enough to absorb long
                    // thinking-only LLM phases without false positives.
                    // The activity tick does not push the deadline back.
                    let idle_after = std::time::Duration::from_secs(60);
                    let mut idle_deadline = tokio::time::Instant::now() + idle_after;
                    let mut stream_ended = false;
                    while !stream_ended {
                        let wake = tokio::select! {
                            maybe_line = process.next_line() => super::agent_launch::StepWake::Line(maybe_line),
                            _ = tokio::time::sleep_until(idle_deadline) => super::agent_launch::StepWake::Idle,
                            _ = activity_tick.tick() => super::agent_launch::StepWake::Tick,
                        };
                        let next = match wake {
                            super::agent_launch::StepWake::Line(line) => {
                                idle_deadline = tokio::time::Instant::now() + idle_after;
                                line
                            }
                            super::agent_launch::StepWake::Idle => {
                                idle_deadline = tokio::time::Instant::now() + idle_after;
                                // 60s idle → probe the child. If it's gone,
                                // the open stdout pipe is held by a
                                // descendant; we break with a warning.
                                match process.child.try_wait() {
                                    Ok(Some(status)) => {
                                        tracing::warn!(
                                            "Audit step {} ({}): child claude exited (status: {:?}) but stdout pipe still open after 60s idle — zombie audit detected, breaking SSE loop. Likely cause: descendant MCP processes holding the stdout fd.",
                                            step, file_label, status
                                        );
                                        None
                                    }
                                    Ok(None) => continue,  // child still alive, keep waiting
                                    Err(e) => {
                                        tracing::warn!(
                                            "Audit step {} ({}): try_wait failed ({}); treating as zombie",
                                            step, file_label, e
                                        );
                                        None
                                    }
                                }
                            }
                            super::agent_launch::StepWake::Tick => {
                                // Once a second at most: prose moves on every token.
                                if let Some(snapshot) = recent.moved() {
                                    let payload = serde_json::json!({ "step": step, "recent": &snapshot });
                                    if let Ok(mut t) = audit_tracker.lock() {
                                        t.set_recent_activity(&project_id, snapshot);
                                    }
                                    yield Event::default().event("activity").data(payload.to_string());
                                }
                                if let Some(seen) = target_watch.as_mut().and_then(|w| w.moved()) {
                                    let (run_id, step_n) = (audit_run_id.clone(), step as u32);
                                    if let Err(e) = db.with_conn(move |conn| {
                                        crate::db::audit_runs::record_observed_output(conn, &run_id, step_n, &seen)
                                    }).await {
                                        tracing::warn!("Could not record what step {step} wrote: {e}");
                                    }
                                }
                                let Some(watch) = activity.as_mut() else { continue };
                                if let Some((tool, calls)) = watch.tool_moved() {
                                    if let Ok(mut t) = audit_tracker.lock() {
                                        t.set_tool_activity(&project_id, tool.clone(), calls);
                                    }
                                    yield Event::default().event("tool_call").data(
                                        serde_json::json!({ "step": step, "tool": tool, "calls": calls }).to_string()
                                    );
                                }
                                if let Some(reading) = watch.tokens_moved() {
                                    step_usage = reading;
                                    if let Some(step_tokens) = step_usage.total() {
                                        let cumulative = run_tokens.with(step_tokens);
                                        if let Ok(mut t) = audit_tracker.lock() {
                                            t.update_chips(&project_id, Some(step_tokens), Some(cumulative), None);
                                            t.set_step_breakdown(&project_id, step_usage.breakdown());
                                        }
                                        yield Event::default().event("step_progress").data(
                                            serde_json::json!({
                                                "step": step,
                                                "step_tokens": step_tokens,
                                                "total_tokens_so_far": cumulative,
                                                "breakdown": step_usage.breakdown(),
                                            }).to_string()
                                        );
                                    }
                                }
                                continue;
                            }
                        };
                        let Some(line) = next else {
                            stream_ended = true;
                            continue;
                        };
                        // Forward the raw line verbatim — frontend
                        // expects the legacy chunk shape for the
                        // streaming text preview.
                        let chunk = serde_json::json!({ "text": line, "step": step });
                        yield Event::default().event("chunk").data(chunk.to_string());

                        // 0.8.3 (#281) — typed-event surfacing for the
                        // live UX. The raw `chunk` above is for the
                        // legacy log preview / fallback; the typed
                        // events below feed the new dedicated chips
                        // (live tokens, current tool name, partial
                        // text). Non-stream-json agents (Vibe direct,
                        // Ollama) skip this branch — their chips stay
                        // empty rather than show stale 0 values.
                        let mut usage_moved = false;
                        if is_stream_json {
                            let event = runner::parse_claude_stream_line(&line);
                            let _ = recent.on_stream_event(&event);
                            fetch_tracker.ingest_line(&line);
                            match event {
                                // A reading that counts nothing is no reading.
                                runner::StreamJsonEvent::Usage { input_tokens, output_tokens, prompt_cache, cost_usd }
                                    if input_tokens + output_tokens > 0 =>
                                {
                                    if let Some(cost) = cost_usd.and_then(crate::agents::chat_codec::usd_to_micros) {
                                        stream_cost = Some(cost);
                                    }
                                    // KT-1313 — a turn adds to the step; only the final
                                    // line states the whole run, so a stopped step keeps
                                    // every turn it consumed.
                                    let reading = crate::db::audit_runs::StepTokens {
                                        input: Some(input_tokens),
                                        output: Some(output_tokens),
                                        cache_read: prompt_cache.cached_prompt_tokens,
                                        cache_write: prompt_cache.cache_write_prompt_tokens,
                                        accounting: Default::default(),
                                    }.inclusive_for(&agent_type);
                                    let folded = stream_turns.fold(step_usage, reading, runner::is_claude_result_line(&line));
                                    if folded != step_usage {
                                        step_usage = folded;
                                        usage_moved = true;
                                    }
                                }
                                runner::StreamJsonEvent::ToolStart(raw_name) => {
                                    // Its category only, never the name.
                                    let name = crate::agents::activity::category_of(&raw_name).as_str().to_owned();
                                    // 0.8.3 — also persist the tool in
                                    // the tracker so the poll re-seeds
                                    // it after a buffer / re-mount.
                                    if let Ok(mut t) = audit_tracker.lock() {
                                        t.update_chips(&project_id, None, None, Some(name.clone()));
                                    }
                                    // The agent is about to call a
                                    // tool (Read, Glob, Bash, MCP,
                                    // …). Surface the name so the UI
                                    // shows "🔧 Reading docs/AGENTS.md"
                                    // — way more informative than a
                                    // spinning loader.
                                    yield Event::default().event("tool_call").data(
                                        serde_json::json!({
                                            "step": step,
                                            "tool": name,
                                        }).to_string()
                                    );
                                }
                                runner::StreamJsonEvent::TerminalError(failure) => {
                                    if let Some(cost) = failure.cost_usd.and_then(crate::agents::chat_codec::usd_to_micros) {
                                        stream_cost = Some(cost);
                                    }
                                }
                                // An audit is a one-shot run: nothing to resume.
                                runner::StreamJsonEvent::Usage { .. }
                                | runner::StreamJsonEvent::Text(_)
                                | runner::StreamJsonEvent::ToolInputDelta(_)
                                | runner::StreamJsonEvent::ToolEnd
                                | runner::StreamJsonEvent::SessionId(_)
                                | runner::StreamJsonEvent::Skip => {}
                            }
                        } else if let Some(reading) = activity.as_mut().and_then(|watch| watch.tokens_moved()) {
                            // KT-927 — an agent that streams text (ACP:
                            // OpenCode, the adapters; HTTP) has no usage in
                            // its lines: the session reports it on the
                            // process. It used to be read nowhere, so every
                            // such step was recorded at 0.
                            step_usage = reading;
                            usage_moved = true;
                        }
                        if usage_moved {
                            if let Some(step_tokens) = step_usage.total() {
                                let cumulative = run_tokens.with(step_tokens);
                                // 0.8.3 — mirror the live value into
                                // the AuditTracker so the poll
                                // endpoint can re-seed the chips
                                // when SSE buffers / stalls (nginx
                                // buffering, agent thinking-only
                                // output, page re-mount).
                                if let Ok(mut t) = audit_tracker.lock() {
                                    t.update_chips(&project_id, Some(step_tokens), Some(cumulative), None);
                                    t.set_step_breakdown(&project_id, step_usage.breakdown());
                                }
                                // Surface tokens-so-far LIVE so the
                                // frontend chip ticks during the
                                // step (was previously emitted only
                                // at `step_done`, leaving the user
                                // staring at a static counter).
                                yield Event::default().event("step_progress").data(
                                    serde_json::json!({
                                        "step": step,
                                        "step_tokens": step_tokens,
                                        "total_tokens_so_far": cumulative,
                                        "breakdown": step_usage.breakdown(),
                                    }).to_string()
                                );
                            }
                        }
                    }
                    // The session's usage can land after the last line of text
                    // (ACP reports it with the end of the turn): read it once
                    // the stream is over.
                    if !is_stream_json {
                        let reading = crate::db::audit_runs::StepTokens::from_reported(
                            process.reported_usage_counters(),
                        ).inclusive_for(&agent_type);
                        if reading.total().is_some() {
                            step_usage = reading;
                        }
                    }
                    drop(activity);
                    // KT-997 — this attempt's cost, summed with the step's earlier ones.
                    step_cost = step_cost.with_attempt(process.reported_cost_usd_micros().or(stream_cost));
                    let status = process.child.wait().await;
                    process.fix_ownership();
                    if !is_stream_json {
                        // An ACP-hosted agent's calls are in its process's traces.
                        fetch_tracker.ingest_traces(&process.captured_stderr_flushed().await);
                    }
                    save_fetches(&db, &audit_run_id, &fetch_tracker).await;

                    // Unregister PID
                    if let Ok(mut tracker) = audit_tracker.lock() {
                        tracker.running_pids.remove(&project_id);
                        tracker.agent_cancels.remove(&project_id);
                    }
                    {
                        // KT-1211 (M5) — the agent is reaped: nothing to kill at boot.
                        let run_id = audit_run_id.clone();
                        if let Err(e) = db.with_conn(move |conn| {
                            crate::db::audit_runs::clear_agent_process(conn, &run_id)
                        }).await {
                            tracing::warn!("Could not clear the agent's process group: {e}");
                        }
                    }

                    // PER-ATTEMPT boundary: enforce mode can retry the same
                    // step immediately. Sweep the complete managed surface
                    // before cancellation handling, semantic validation, or a
                    // Retry decision can lead to another agent spawn.
                    match super::redact_artifacts::sanitize_all(
                        &project_path,
                        &redact_targets,
                        "per-attempt",
                    ) {
                        Ok(r) => {
                            if !r.is_empty() {
                                tracing::warn!(
                                    target: "kronn::invariant", step, attempt, files = r.len(),
                                    "audit: redacted secret literal(s) before validation/retry"
                                );
                            }
                        }
                        Err(e) => {
                            tracing::error!(
                                target: "kronn::invariant", step, attempt, error = %e,
                                "audit: PER-ATTEMPT redaction failed — aborting before validation/retry"
                            );
                            let run_id = audit_run_id.clone();
                            match db.with_conn(move |conn| crate::db::audit_runs::mark_failed(conn, &run_id, "secret-redaction failed — run aborted fail-closed")).await {
                                Ok(()) => drop_guard.disarm(),
                                Err(e2) => tracing::error!("mark_failed failed for {audit_run_id}: {e2} — drop-guard left armed"),
                            }
                            if let Ok(mut t) = audit_tracker.lock() {
                                t.clear_progress(&project_id);
                                t.cancelled.remove(&project_id);
                            }
                            let ev = serde_json::json!({
                                "result": "error", "fatal": true,
                                "error": format!("secret-redaction failed after step {step} attempt {attempt}: {e}"),
                            });
                            yield Event::default().event("error").data(ev.to_string());
                            return;
                        }
                    }

                    // KT-1360 — the agent's commits are undone and its edits outside
                    // the docs root put back, before any gate reads the tree.
                    if let Some(remit) = &step_remit {
                        let report = remit.settle().await;
                        for event in super::step_remit::warning_events(step, file_label, &report) {
                            yield event;
                        }
                        remit_notes.extend(report.messages());
                    }
                    // The rules section belongs to Kronn: an agent rewrite never keeps it.
                    super::briefing_rules::sync_from_notes(&project_path, briefing_notes.as_deref());
                    // Every write of the attempt stays; the docs a human
                    // validated are marked to reconfirm (KT-1079). A failed
                    // record is a warning, never a failed step.
                    if let Err(reason) = super::helpers::mark_validated_doc_writes(
                        &project_path,
                        &validated_docs_snapshot,
                        crate::core::doc_provenance::DocWriter::FullAudit,
                    ) {
                        let reason = format!(
                            "documentation protection notice for {file_label}: {reason}"
                        );
                        tracing::warn!("Audit step {} ({}): {}", step, file_label, reason);
                        yield Event::default().event("step_warning").data(
                            serde_json::json!({
                                "step": step,
                                "file": file_label,
                                "reason": reason,
                                "repaired_from_template": false,
                            }).to_string()
                        );
                    }

                    // Check if cancelled during this step. Must finalize
                    // exactly like the pre-step branch: persist `Cancelled`
                    // and disarm the drop-guard. Without this the guard's Drop
                    // would stamp `Interrupted`, making a deliberate user
                    // cancel look like a resumable crash.
                    if audit_tracker.lock().map(|t| t.cancelled.contains(&project_id)).unwrap_or(false) {
                        // Same contract as the pre-step branch: persist first
                        // (failure leaves the guard armed → Interrupted net),
                        // then acknowledge so the handler can clean up.
                        //
                        // KT-1211 — the agent was killed mid-write: its target
                        // goes back as it was before the step, the step is
                        // recorded as stopped (it is redone on resume), and the
                        // run is settled resumable when it completed a step.
                        let step_n = step as u32;
                        // KT-1313 — what the stopped attempt consumed is the run's:
                        // its tokens join the tally and its cost is recorded.
                        run_tokens.add(step_usage.total());
                        let killed_cost = step_cost.usd_micros();
                        // An error is told apart from "wrote nothing": a target
                        // that could be neither restored nor marked stays an
                        // unsound step (no `restored` state), never a clean one.
                        let outcome = super::step_guard::settle_killed(
                            &project_path,
                            analysis_step.target_file,
                            pre_content.as_deref(),
                            target_watch.as_ref().map(|w| w.last_seen()),
                            super::step_guard::StopKind::Cancelled,
                            step_n,
                        );
                        {
                            let run_id = audit_run_id.clone();
                            let reason = super::step_guard::killed_reason(step_n, &outcome);
                            let killed_state = outcome.target_state();
                            let usage = crate::db::audit_runs::StepTokens::after_attempt(
                                previous_attempt_usage,
                                step_usage,
                            );
                            let recorded_total = run_tokens.total();
                            let duration_ms = step_started_at.elapsed().as_millis() as u64;
                            let keep_snapshot = outcome.keeps_snapshot();
                            if let Err(e) = db.with_conn(move |conn| {
                                crate::db::audit_runs::finalize_audit_step(
                                    conn, &run_id, step_n, Utc::now(), duration_ms, &usage,
                                    recorded_total, false, Some(&reason), false,
                                )?;
                                if let Some(cost) = killed_cost {
                                    crate::db::audit_runs::set_step_cost(conn, &run_id, step_n, cost)?;
                                }
                                crate::db::audit_runs::set_step_target_state(conn, &run_id, step_n, killed_state)?;
                                if !keep_snapshot {
                                    crate::db::audit_runs::delete_step_snapshot(conn, &run_id, step_n)?;
                                }
                                Ok(())
                            }).await {
                                tracing::error!("Failed to record the cancelled step {step} for run {audit_run_id}: {e}");
                            }
                        }
                        let run_id = audit_run_id.clone();
                        let persisted = db.with_conn(move |conn| {
                            crate::db::audit_runs::mark_cancelled_at_step(conn, &run_id, step_n)
                        }).await;
                        match persisted {
                            Ok(_) => drop_guard.disarm(),
                            Err(e) => tracing::error!(
                                "mark_cancelled failed for {audit_run_id}: {e} — leaving the drop-guard armed"
                            ),
                        }
                        if let Ok(mut t) = audit_tracker.lock() {
                            t.clear_progress(&project_id);
                            t.cancelled.remove(&project_id);
                        }
                        let cancelled = serde_json::json!({ "status": "cancelled" });
                        yield Event::default().event("cancelled").data(cancelled.to_string());
                        return;
                    }

                    let cli_success = status.map(|s| s.success()).unwrap_or(false);
                    let duration_ms = step_started_at.elapsed().as_millis() as u64;
                    run_tokens.add(step_usage.total());
                    let combined_step_usage = crate::db::audit_runs::StepTokens::after_attempt(
                        previous_attempt_usage,
                        step_usage,
                    );
                    previous_attempt_usage = Some(combined_step_usage);

                    // 0.8.3 — Root-cause guard for the empty-tech-debt
                    // bug on DOCROMS_WEB. The CLI exited 0 (cli_success)
                    // but on a step that targets a real file we ALSO
                    // need to confirm the file was actually written and
                    // looks plausible. Without this, an agent that
                    // crashes mid-Write (or that writes the empty
                    // string in a parse-error fallback) produces a
                    // 0-byte file silently — users only discover the
                    // hole later when validating findings, or never.
                    //
                    // If suspicious: emit `step_warning` (frontend
                    // surfaces a banner) and report `success: false` in
                    // step_done so the overall audit summary is honest.
                    // The file is NEVER overwritten — re-running the
                    // step is the only repair path.
                    if cli_success {
                        crate::api::audit::validation::fill_step_owned_placeholders(
                            &project_path,
                            analysis_step.target_file,
                            &chrono::Utc::now().format("%Y-%m-%d").to_string(),
                        );
                        // KT-1364 — an outcome and its evidence merged in one cell
                        // is split here, not sent back for a retry per row.
                        if crate::api::audit::validation::repair_coverage_rows(
                            &project_path,
                            analysis_step.target_file,
                        ) {
                            tracing::info!("Audit step {} ({}): split merged coverage matrix rows", step, file_label);
                        }
                    }
                    let (mut success, mut warning) = crate::api::audit::validation::validate_step_output(
                        cli_success,
                        &project_path,
                        analysis_step.target_file,
                    );

                    // A model can finish normally with an incomplete coverage
                    // table. Give that exact failure back within the existing
                    // Full-audit attempt budget, never after a provider failure
                    // and never by accepting bad data.
                    if cli_success && !success
                        && documentary_snapshot.is_some() && attempt < max_attempts
                    {
                        let repair = super::validation::coverage_repair_feedback(&project_path, analysis_step.target_file)
                            .map(|feedback| ("dimension_coverage", feedback))
                            .or_else(|| super::validation::companion_repair_feedback(&project_path, analysis_step.target_file)
                                .map(|feedback| ("unfilled_companion", feedback)));
                        if let Some((reason, feedback)) = repair {
                            yield Event::default().event("step_retry").data(serde_json::json!({
                                "step":step,"file":file_label,"attempt":attempt,"max_attempts":max_attempts,
                                "reason":reason,"diagnostic":warning.as_ref().map(|w| &w.reason),
                            }).to_string());
                            citation_feedback = Some(feedback);
                            continue 'attempts;
                        }
                    }

                    warning = super::validation::with_http_diagnostics(
                        success, warning, &process.captured_stderr(),
                        agent_launcher.step_model(&agent_type, audit_tier).as_deref(),
                    );

                    if let Some(w) = &warning {
                        tracing::warn!(
                            "Audit step {} ({}) produced suspicious output: {}",
                            step, file_label, w.reason
                        );
                        yield Event::default().event("step_warning").data(
                            serde_json::json!({
                                "step": step,
                                "file": file_label,
                                "reason": w.reason,
                                "repaired_from_template": w.repaired,
                            }).to_string()
                        );
                    }

                    // chantier 1b (2026-06-03) — detector disposition gate.
                    // After Step 8, every injected detector signal must be
                    // addressed somewhere in the tech-debt output (TD / baseline
                    // / matrix). An undisposed signal = silently-ignored ground
                    // truth → Step 8 incomplete (blocking, re-run on resume).
                    // Only runs when the prior checks passed (no point gating a
                    // step that's already failing).
                    if success && analysis_step.target_file.ends_with("inconsistencies-tech-debt.md") {
                        if let Some(gap) = crate::api::audit::validation::detector_disposition_gap(
                            &project_path,
                            &detector_signals,
                        ) {
                            let w = gap.warning;
                            if attempt < max_attempts {
                                tracing::warn!(
                                    "Audit step {} ({}) detector disposition gate: {} undisposed signal(s), retry {}/{}",
                                    step, file_label, gap.count, attempt + 1, max_attempts
                                );
                                yield Event::default().event("step_retry").data(
                                    serde_json::json!({
                                        "step": step, "file": file_label,
                                        "attempt": attempt, "max_attempts": max_attempts,
                                        "undisposed_count": gap.count,
                                        "reason": "detector_disposition",
                                    }).to_string()
                                );
                                citation_feedback = Some(gap.feedback);
                                continue 'attempts;
                            }
                            // KT-1357 — the attempts are spent: Kronn lists what is
                            // left for a human to triage instead of failing the run.
                            if let Some(listed) = crate::api::audit::validation::settle_unaddressed_signals(
                                &project_path,
                                &detector_signals,
                            ) {
                                tracing::warn!(
                                    "Audit step {} ({}): {} detector signal(s) listed for triage: {}",
                                    step, file_label, listed, w.reason
                                );
                                yield Event::default().event("warning").data(
                                    serde_json::json!({
                                        "message": format!(
                                            "Step {step} ({file_label}): {listed} detector signal(s) were left unaddressed by the agent; Kronn listed them under \"Unaddressed detector signals\" for triage"
                                        ),
                                    }).to_string()
                                );
                            } else {
                            success = false;
                            tracing::warn!(
                                "Audit step {} ({}) detector disposition gate failed: {}",
                                step, file_label, w.reason
                            );
                            yield Event::default().event("step_warning").data(
                                serde_json::json!({
                                    "step": step,
                                    "file": file_label,
                                    "reason": w.reason.clone(),
                                    "repaired_from_template": false,
                                }).to_string()
                            );
                            // Persist the disposition warning into `warning` so
                            // finalize_audit_step records WHY the step failed
                            // (Codex 1b #2) — otherwise the recap shows a failed
                            // step with no reason. Safe to overwrite: this gate
                            // only runs when `success` was still true, i.e. the
                            // validation pass produced no warning.
                            warning = Some(w);
                            }
                        }
                    }

                    // The final documentary gate is independent of the global
                    // anti-hallucination mode. Correct its blockers now, while
                    // the responsible step can still receive bounded feedback.
                    let mut documentary_repair_proven = false;
                    if success {
                        if let Some(before) = &documentary_snapshot {
                            // Whatever the anti-hallucination mode: a `deps:` row the
                            // watch does not hold, or a `url:` page never fetched, blocks.
                            let run_provenance = crate::core::run_provenance::RunProvenance::of(&version_ctx.snapshot, &fetch_tracker);
                            let gate = super::document_repair::check_attempt(&project_path, before, &recovery_targets, &documentary_baseline, Some(&run_provenance));
                            if let Ok(check) = &gate {
                                if !check.repaired.is_empty() {
                                    documentary_autofixes.extend(check.repaired.iter().cloned().map(|fix| (step as u32, fix)));
                                    yield Event::default().event("documentary_autofix").data(serde_json::json!({
                                        "step":step,"file":file_label,"attempt":attempt,"fixes":check.repaired,
                                    }).to_string());
                                }
                                if !check.preexisting.is_empty() && (check.blocking.is_empty() || attempt >= max_attempts) {
                                    tracing::info!(
                                        "Audit step {} ({}): {} documentary blocker(s) pre-date the step, reported without blocking it",
                                        step, file_label, check.preexisting.len()
                                    );
                                    yield Event::default().event("documentary_preexisting").data(serde_json::json!({
                                        "step":step,"file":file_label,"diagnostics":check.preexisting,
                                    }).to_string());
                                }
                            }
                            // KT-1388 — advice, not a blocker: handed back while the
                            // step can still correct, recorded when it cannot.
                            let advisory = gate.as_ref().map(|check| check.advisory.clone()).unwrap_or_default();
                            // KT-1387 — commands the repository does not define: the
                            // same treatment, kept in their own list of the run's notes.
                            let unverified_commands = gate
                                .as_ref()
                                .map(|check| check.unverified_commands.clone())
                                .unwrap_or_default();
                            let reason = match gate.map(|check| check.blocking) {
                                Ok(blocking) if blocking.is_empty() && (!advisory.is_empty() || !unverified_commands.is_empty()) && attempt < max_attempts => {
                                    let (retry_reason, flagged) = if advisory.is_empty() {
                                        citation_feedback = Some(super::document_repair::feedback(&unverified_commands));
                                        ("documentary_unverified_commands", unverified_commands.clone())
                                    } else {
                                        let mut flagged = advisory.clone();
                                        flagged.extend(unverified_commands.iter().cloned());
                                        citation_feedback = Some(super::document_repair::advice(&flagged));
                                        ("documentary_advisories", flagged)
                                    };
                                    yield Event::default().event("step_retry").data(serde_json::json!({
                                        "step":step,"file":file_label,"attempt":attempt,"max_attempts":max_attempts,
                                        "reason":retry_reason,"advisory_count":advisory.len(),
                                        "fabricated_count":unverified_commands.len(),
                                        "diagnostics":flagged,
                                    }).to_string());
                                    continue 'attempts;
                                }
                                Ok(blocking) if blocking.is_empty() => {
                                    documentary_repair_proven = super::document_repair::recovery_changed(
                                        &project_path, before, &recovery_targets,
                                    );
                                    if !advisory.is_empty() {
                                        // The last attempt leaves them: a step warning, the step stays done.
                                        let notes: Vec<String> = advisory
                                            .iter()
                                            .map(|d| format!("Unverified: `{}` — {}", d.path, d.message))
                                            .collect();
                                        yield Event::default().event("documentary_advisory").data(serde_json::json!({
                                            "step":step,"file":file_label,"diagnostics":advisory,
                                        }).to_string());
                                        remit_notes.extend(notes);
                                    }
                                    // The attempts are spent: the step stays done, the
                                    // doubt is recorded and said to the human.
                                    if !unverified_commands.is_empty() {
                                        tracing::warn!(
                                            "Audit step {} ({}): {} cited command(s) not defined by the repository, kept as a warning",
                                            step, file_label, unverified_commands.len()
                                        );
                                        for diagnostic in &unverified_commands {
                                            let entry = (step as u32, diagnostic.clone());
                                            if !documentary_unverified_commands.contains(&entry) {
                                                documentary_unverified_commands.push(entry);
                                            }
                                        }
                                        yield Event::default().event("warning").data(serde_json::json!({
                                            "message": format!(
                                                "Step {step} ({file_label}): {} cited command(s) are not defined by the repository's Makefile or manifests; kept as a warning, listed in the run's documentary notes",
                                                unverified_commands.len()
                                            ),
                                            "step":step,"file":file_label,
                                            "diagnostics":unverified_commands,
                                        }).to_string());
                                    }
                                    None
                                }
                                Ok(blocking) if attempt < max_attempts => {
                                    // What is flagged beyond the blockers rides along.
                                    let mut flagged = blocking.clone();
                                    flagged.extend(unverified_commands.iter().cloned());
                                    citation_feedback = Some(super::document_repair::feedback(&flagged));
                                    yield Event::default().event("step_retry").data(serde_json::json!({
                                        "step":step,"file":file_label,"attempt":attempt,"max_attempts":max_attempts,
                                        "reason":"documentary_blockers","fabricated_count":blocking.len(),
                                        "diagnostics":blocking,
                                    }).to_string());
                                    continue 'attempts;
                                }
                                // KT-1370 — the last attempt is spent: what is left is
                                // only citation markers neither the agent nor the exact
                                // fixes could repair. They stop being citations (a flagged
                                // backticked path) and the run goes on, instead of
                                // ending Interrupted with every later step refused.
                                Ok(blocking) => {
                                    let target_holds = || matches!(
                                        super::anti_hallu_enforce::evaluate_enforce_gate(
                                            enforce_mode, true, analysis_step.target_file,
                                            &project_path, attempt, max_attempts, version_ctx.snapshot.as_ref(),
                                        ),
                                        super::anti_hallu_enforce::EnforceGateOutcome::NotApplicable
                                            | super::anti_hallu_enforce::EnforceGateOutcome::Pass { .. }
                                    );
                                    match super::document_repair::demote_last_attempt(
                                        &project_path, &blocking, Some(&run_provenance), &target_holds,
                                    ) {
                                        Ok(demoted) if !demoted.is_empty() => {
                                            tracing::warn!(
                                                "Audit step {} ({}): {} citation marker(s) demoted to unverified references after the last attempt",
                                                step, file_label, demoted.len()
                                            );
                                            documentary_repair_proven = super::document_repair::recovery_changed(
                                                &project_path, before, &recovery_targets,
                                            );
                                            yield Event::default().event("documentary_demoted").data(serde_json::json!({
                                                "step":step,"file":file_label,"attempt":attempt,"references":demoted,
                                            }).to_string());
                                            unverified_references.extend(demoted.iter().cloned().map(|r| (step as u32, r)));
                                            step_demotions = demoted;
                                            None
                                        }
                                        Ok(_) => Some(super::document_repair::feedback(&blocking)),
                                        Err(error) => {
                                            tracing::warn!("Audit step {step} ({file_label}): demotion failed: {error}");
                                            Some(super::document_repair::feedback(&blocking))
                                        }
                                    }
                                }
                                Err(error) => Some(format!("Documentary correction failed: {error}")),
                            };
                            if let Some(reason) = reason {
                                success = false;
                                yield Event::default().event("step_warning").data(serde_json::json!({
                                    "step":step,"file":file_label,"reason":reason,"repaired_from_template":false,
                                }).to_string());
                                warning = Some(super::validation::StepValidationWarning { reason, repaired:false });
                            }
                        }
                    }

                    // 0.8.8 PR-A — enforce-mode citation gate. Runs only when
                    // the step is otherwise successful and wrote a real file
                    // (the "REVIEW" pseudo-step writes nothing). Re-lints the
                    // written file's `[src:]` markers against the real tree.
                    {
                        use super::anti_hallu_enforce::EnforceGateOutcome;
                        // Shared decision with the partial pipeline (Codex
                        // lot-3 #8) — only the SSE mapping lives here.
                        match super::anti_hallu_enforce::evaluate_enforce_gate(
                            enforce_mode, success, analysis_step.target_file,
                            &project_path, attempt, max_attempts, version_ctx.snapshot.as_ref(),
                        ) {
                            EnforceGateOutcome::NotApplicable => {}
                            EnforceGateOutcome::Unreadable(reason) => {
                                success = false;
                                yield Event::default().event("step_warning").data(
                                    serde_json::json!({
                                        "step": step, "file": file_label,
                                        "reason": reason.clone(), "repaired_from_template": false,
                                    }).to_string()
                                );
                                warning = Some(crate::api::audit::validation::StepValidationWarning {
                                    reason, repaired: false,
                                });
                            }
                            EnforceGateOutcome::Retry { feedback, fabricated } => {
                                tracing::warn!(
                                    "Audit step {} ({}) enforce gate: {} fabricated citation(s), retry {}/{}",
                                    step, file_label, fabricated, attempt + 1, max_attempts
                                );
                                yield Event::default().event("step_retry").data(
                                    serde_json::json!({
                                        "step": step, "file": file_label,
                                        "attempt": attempt, "max_attempts": max_attempts,
                                        "fabricated_count": fabricated,
                                        "reason": "anti_hallu_fabricated_citations",
                                    }).to_string()
                                );
                                citation_feedback = Some(feedback);
                                continue 'attempts;
                            }
                            EnforceGateOutcome::Fail { reason } => {
                                success = false;
                                tracing::warn!("Audit step {} ({}) enforce gate failed: {}", step, file_label, reason);
                                yield Event::default().event("step_warning").data(
                                    serde_json::json!({
                                        "step": step, "file": file_label,
                                        "reason": reason.clone(), "repaired_from_template": false,
                                    }).to_string()
                                );
                                warning = Some(crate::api::audit::validation::StepValidationWarning {
                                    reason, repaired: false,
                                });
                            }
                            EnforceGateOutcome::Pass { .. } => {
                                // No mutation here (mirrors the partial
                                // pipeline, Codex msg 150): the audit-date
                                // stamp only applies once the rewrite-proof
                                // gate below has PROVEN a substantial
                                // rewrite — stamping an unchanged file would
                                // mask the very thing that gate exists to
                                // catch.
                            }
                        }
                    }

                    // KT-841 — rewrite-proof gate (parity with the partial
                    // pipeline's `drift.rs`). Runs LAST, only when every
                    // earlier gate is green. KT-1130 — a target left
                    // BYTE-IDENTICAL (post-normalization) was already up to
                    // date: on a re-audit a correct agent has nothing to
                    // change, so the step ends `unchanged`, never failed. An
                    // unreadable or still-missing target fails. The decision
                    // is a pure function (`rewrite_proof_verdict`, unit tested
                    // below); this block only maps it to SSE events.
                    let mut step_unchanged = false;
                    let mut target_rewritten = false;
                    if success && !documentary_repair_proven {
                        match rewrite_proof_verdict(
                            analysis_step.target_file,
                            &pre_snapshot,
                            super::validation::target_snapshot(&project_path, analysis_step.target_file),
                        ) {
                            RewriteProofVerdict::Skipped => {}
                            RewriteProofVerdict::Unreadable(reason) => {
                                success = false;
                                tracing::warn!(
                                    "Audit step {} ({}) rewrite-proof gate failed: {}",
                                    step, file_label, reason
                                );
                                yield Event::default().event("step_warning").data(
                                    serde_json::json!({
                                        "step": step, "file": file_label,
                                        "reason": reason.clone(), "repaired_from_template": false,
                                    }).to_string()
                                );
                                warning = Some(crate::api::audit::validation::StepValidationWarning {
                                    reason, repaired: false,
                                });
                            }
                            RewriteProofVerdict::Unchanged => {
                                step_unchanged = true;
                                tracing::info!(
                                    "Audit step {} ({}) unchanged: target already up to date",
                                    step, file_label
                                );
                                yield Event::default().event("step_unchanged").data(
                                    serde_json::json!({ "step": step, "file": file_label }).to_string(),
                                );
                            }
                            RewriteProofVerdict::Proven => {
                                target_rewritten = true;
                                let target_path = project_path.join(analysis_step.target_file);
                                // Substantial rewrite PROVEN — only now may we
                                // stamp the curated audit dates (mirrors
                                // drift.rs: stamping an unproven rewrite would
                                // mask a no-op step as freshly audited).
                                if enforce_mode {
                                    // KT-1595: read + replace through the
                                    // rooted primitive, a link is refused.
                                    if let Err(e) = super::anti_hallu_enforce::stamp_target_audit_dates(
                                        &project_path, &target_path, &today,
                                    ) {
                                        tracing::warn!(
                                            "Audit step {} ({}): failed to stamp audit dates: {}",
                                            step, file_label, e
                                        );
                                    }
                                }
                            }
                        }
                    }

                    if success && documentary_repair_proven {
                        if let Some(before) = &documentary_snapshot {
                            rewritten_docs.extend(super::document_repair::changed_recovery_paths(
                                &project_path, before, &recovery_targets,
                            ));
                        }
                    }
                    if success && target_rewritten {
                        rewritten_docs.insert(analysis_step.target_file.to_string());
                    }

                    // KT-1211 — a step that did not succeed never leaves an
                    // unmarked half-written doc: what the agent wrote stays (a
                    // human may accept it) under a visible partial marker. A
                    // step that succeeded drops any marker an earlier failure
                    // of the same target left.
                    let mut target_state: Option<&'static str> = None;
                    if success {
                        if let Err(e) = super::step_guard::clear_partial_marker(&project_path, analysis_step.target_file) {
                            tracing::warn!("Audit step {step} ({file_label}): {e}");
                        }
                    } else {
                        let reason = warning.as_ref().map(|w| w.reason.as_str())
                            .unwrap_or("the agent did not complete the step");
                        match super::step_guard::settle_failed_target(
                            &project_path, analysis_step.target_file, &pre_snapshot, step as u32, reason,
                        ) {
                            Ok(state) => target_state = state,
                            Err(e) => tracing::warn!("Audit step {step} ({file_label}): {e}"),
                        }
                    }

                    let step_done = serde_json::json!({
                        "step": step,
                        "success": success,
                        "outcome": step_outcome_label(success, step_unchanged),
                        "file": file_label,
                        "tokens": combined_step_usage.total(),
                        "duration_ms": duration_ms,
                        "total_tokens": run_tokens.total(),
                        // `null` — not 0 — when an attempt's agent reported no cost.
                        "cost_usd_micros": step_cost.usd_micros(),
                        "remit": remit_notes,
                        "unverified_references": step_demotions.len(),
                    });
                    yield Event::default().event("step_done").data(step_done.to_string());

                    // KT-1389 — the notes are recorded as each step ends, not only
                    // at the final gate: an interrupted run keeps what its done
                    // steps left, and a resume inherits it.
                    if let Some(notes) = super::document_repair::notes_json(&documentary_preexisting, &documentary_advisories, &documentary_autofixes, &unverified_references, &documentary_unverified_commands) {
                        let run_id = audit_run_id.clone();
                        if let Err(error) = db.with_conn(move |conn|
                            crate::db::audit_runs::set_documentary_notes(conn, &run_id, &notes)
                        ).await {
                            tracing::warn!("Documentary notes of {audit_run_id} not recorded: {error}");
                        }
                    }

                    // 0.8.4 (#298) — finalize the per-step row. `success`
                    // captures both CLI exit code AND the validation
                    // (#292) result, so a step that wrote a placeholder
                    // file shows up in the recap with cli_success=false
                    // even though the CLI exited 0.
                    {
                        let run_id = audit_run_id.clone();
                        let log_run_id = run_id.clone();
                        let warn_reason = {
                            let mut reasons: Vec<String> = warning.as_ref().map(|w| w.reason.clone()).into_iter().collect();
                            reasons.extend(remit_notes.iter().cloned());
                            reasons.extend(super::document_repair::demotion_notes(&step_demotions));
                            (!reasons.is_empty()).then(|| reasons.join("\n"))
                        };
                        let repaired = warning.as_ref().map(|w| w.repaired).unwrap_or(false);
                        let ended = Utc::now();
                        let recorded_usage = combined_step_usage;
                        let recorded_total = run_tokens.total();
                        if let Err(e) = db.with_conn(move |conn| {
                            crate::db::audit_runs::finalize_audit_step_with_outcome(
                                conn,
                                &run_id,
                                step as u32,
                                ended,
                                duration_ms,
                                &recorded_usage,
                                recorded_total,
                                success,
                                warn_reason.as_deref(),
                                repaired,
                                step_unchanged,
                            )?;
                            // KT-1211 — a done step has nothing left to restore;
                            // a failed one keeps its snapshot (acceptance diff).
                            if success {
                                crate::db::audit_runs::delete_step_snapshot(conn, &run_id, step as u32)?;
                            }
                            crate::db::audit_runs::set_step_target_state(conn, &run_id, step as u32, target_state)
                        }).await {
                            tracing::error!("Failed to finalize audit step {step} for run {log_run_id}: {e}");
                        }
                    }

                    // 0.8.3 (#311) — track per-step progress in audit_runs
                    // so an interrupted run reports how far it got and a
                    // resume re-runs only what is left instead of restarting
                    // from step 1. We only count `success=true` (no warning,
                    // no cli_failure) so a half-baked step doesn't get
                    // treated as done on resume.
                    if success {
                        // This index was (re)written — or verified unchanged —
                        // by THIS run: eligible for the reconciliation union.
                        // A warned/failed step must NOT contribute: its
                        // on-disk index is a leftover from a previous audit
                        // and treating it as freshly-emitted would
                        // misclassify its TDs.
                        if analysis_step.target_file.contains("inconsistencies-") {
                            freshly_written_indices.push(analysis_step.target_file.to_string());
                        }
                        // KT-841 — resume decides skip/replay per step from the
                        // persisted `audit_run_steps` outcomes (see the
                        // `already_succeeded_steps` set above), so a warned
                        // step is retried on its own merits.
                        // KT-931 — the persisted scalar is the EXACT number of
                        // steps that succeeded, those after an earlier
                        // failure included: it neither freezes at the first
                        // warning (it read 4 on a 15/16 run) nor jumps to the
                        // last step's index (it read 16/16 with one failed).
                        let step_n = step as u32;
                        let succeeded = if step_unchanged {
                            progress.record_unchanged(step_n)
                        } else {
                            progress.record_success(step_n)
                        };
                        let run_id = audit_run_id.clone();
                        let log_run_id = run_id.clone();
                        if let Err(e) = db.with_conn(move |conn| {
                            crate::db::audit_runs::update_last_completed_step(conn, &run_id, succeeded)
                        }).await {
                            tracing::error!("Failed to persist last_completed_step={succeeded} (step {step_n}) for run {log_run_id}: {e}");
                        }
                    } else {
                        // Track that this step must be redone: the run ends
                        // Interrupted (resumable on exactly the steps that
                        // did not succeed) and its validation discussion,
                        // when there is one, names them.
                        progress.record_failure(step as u32);
                    }
                }
                Err(e) => {
                    tracing::error!("Audit step {} failed to start: {}", step, e);
                    if let Ok(mut tracker) = audit_tracker.lock() {
                        tracker.agent_cancels.remove(&project_id);
                    }
                    progress.record_failure(step as u32);
                    let reason = format!("Step {} ({}): {}", step, file_label, e);
                    let duration_ms = step_started_at.elapsed().as_millis() as u64;
                    let run_id = audit_run_id.clone();
                    let warning = reason.clone();
                    let recorded_total = run_tokens.total();
                    // KT-1211 — a first attempt may already have written the
                    // target before this corrective launch failed.
                    let target_state = super::step_guard::settle_failed_target(
                        &project_path, analysis_step.target_file, &pre_snapshot, step as u32, &warning,
                    ).unwrap_or_else(|e| {
                        tracing::warn!("Audit step {step} ({file_label}): {e}");
                        None
                    });
                    // A failed corrective launch must retain the completed
                    // attempts' usage and a durable cause after SSE disconnects.
                    if let Err(error) = db.with_conn(move |conn| {
                        crate::db::audit_runs::finalize_audit_step(
                            conn, &run_id, step as u32, Utc::now(), duration_ms,
                            &previous_attempt_usage.unwrap_or(crate::db::audit_runs::StepTokens::UNKNOWN), recorded_total, false,
                            Some(&warning), false,
                        )?;
                        crate::db::audit_runs::set_step_target_state(conn, &run_id, step as u32, target_state)
                    }).await {
                        tracing::error!("Failed to finalize launch error for audit step {step}: {error}");
                    }
                    let err = serde_json::json!({
                        "error": reason,
                        "step": step
                    });
                    yield Event::default().event("step_error").data(err.to_string());
                    // Same closure invariant as the partial pipeline: every
                    // step ends with exactly one step_done — step_error is
                    // non-terminal and the loop continues.
                    yield Event::default().event("step_done").data(
                        serde_json::json!({
                            "step": step, "success": false, "file": file_label,
                            "tokens": previous_attempt_usage.and_then(|usage| usage.total()), "duration_ms": duration_ms,
                            "total_tokens": run_tokens.total(),
                            "cost_usd_micros": step_cost.usd_micros(),
                        }).to_string()
                    );
                }
            }
            // KT-997 — what the step's attempts cost and the model the run served,
            // once the step row is finalized. An unreported cost stays NULL.
            if let Some(cost) = step_cost.usd_micros() {
                let run_id = audit_run_id.clone();
                if let Err(e) = db.with_conn(move |conn| {
                    crate::db::audit_runs::set_step_cost(conn, &run_id, step as u32, cost)
                }).await {
                    tracing::error!("Failed to record the cost of audit step {step}: {e}");
                }
            }
            if let Some(model) = agent_launcher.run_model(&agent_type, audit_tier) {
                if recorded_model.as_deref() != Some(model.as_str()) {
                    let (run_id, value) = (audit_run_id.clone(), model.clone());
                    match db.with_conn(move |conn| crate::db::audit_runs::set_run_model(conn, &run_id, &value)).await {
                        Ok(()) => recorded_model = Some(model),
                        Err(e) => tracing::warn!("Could not record the audit run's model: {e}"),
                    }
                }
            }
            // Terminal attempt (success, exhausted retries, or start failure).
            // The retry path `continue`s before reaching here.
            break 'attempts;
            } // 'attempts: per-step enforce retry loop

            // 0.9.0 security blocker — PER-STEP redaction boundary. The step
            // just wrote its target (Step 8 also writes docs/tech-debt/*.md
            // details). Sanitize NOW, before the NEXT step spawns — otherwise a
            // secret this step emitted would be readable by steps N+1..16
            // (their agent has full fs access). `sanitize_all` here sweeps this
            // step's target file + the TD detail dir. FAIL-CLOSED: on any
            // failure, abort before the next spawn.
            match super::redact_artifacts::sanitize_all(
                &project_path,
                &redact_targets,
                "per-step",
            ) {
                Ok(r) => {
                    if !r.is_empty() {
                        tracing::warn!(
                            target: "kronn::invariant", step, files = r.len(),
                            "audit: redacted secret literal(s) written by step, before next spawn (per-step)"
                        );
                    }
                }
                Err(e) => {
                    tracing::error!(
                        target: "kronn::invariant", step, error = %e,
                        "audit: PER-STEP redaction failed — aborting before next spawn"
                    );
                    let run_id = audit_run_id.clone();
                    match db.with_conn(move |conn| crate::db::audit_runs::mark_failed(conn, &run_id, "secret-redaction failed — run aborted fail-closed")).await {
                        Ok(()) => drop_guard.disarm(),
                        Err(e2) => tracing::error!("mark_failed failed for {audit_run_id}: {e2} — drop-guard left armed"),
                    }
                    if let Ok(mut t) = audit_tracker.lock() {
                        t.clear_progress(&project_id);
                    }
                    let ev = serde_json::json!({
                        "result": "error", "fatal": true,
                        "error": format!("secret-redaction failed after step {step} (per-step): {e}"),
                    });
                    yield Event::default().event("error").data(ev.to_string());
                    return;
                }
            }
            if let Err(reason) = super::helpers::mark_validated_doc_writes(
                &project_path, &validated_docs_snapshot, crate::core::doc_provenance::DocWriter::FullAudit,
            ) {
                yield Event::default().event("step_warning").data(serde_json::json!({
                    "step": step, "file": file_label, "reason": reason, "repaired_from_template": false,
                }).to_string());
            }
            // KT-1306 — charge what this step brought, now that its files are final.
            if documentary_snapshot.is_some() {
                // KT-1308 — the same provenance-aware analysis as the baseline,
                // so an unbacked citation this step wrote is charged to it.
                let run_provenance = crate::core::run_provenance::RunProvenance::of(&version_ctx.snapshot, &fetch_tracker);
                match crate::core::document_optimization::analyze_with(&project_path, Some(&run_provenance)) {
                    Ok(report) => {
                        let after: Vec<_> = report.blocking_diagnostics().cloned().collect();
                        doc_blame.record_step(&project_path, step as u32, &documentary_baseline, &after);
                        doc_blame.release(&project_path, step as u32, &recovery_targets);
                    }
                    Err(e) => tracing::warn!("Audit step {step} ({file_label}): documentary blame not recorded: {e}"),
                }
            }
            // KT-1312 — the docs this step rewrote are fingerprinted now: a run
            // interrupted later, or a resume that finds nothing left to run, must
            // not leave them with the fingerprints of an earlier audit.
            let step_rewritten: Vec<String> = rewritten_docs.difference(&rewritten_before).cloned().collect();
            if !step_rewritten.is_empty() {
                let pp = project_path.clone();
                match tokio::task::spawn_blocking(move || crate::core::citation_drift::record_after_audit(&pp, &step_rewritten)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!("Audit step {step} ({file_label}): citation fingerprints not refreshed: {e}"),
                    Err(e) => tracing::warn!("Audit step {step} ({file_label}): citation fingerprint task failed: {e}"),
                }
            }
        }

        // ── Auto-detect project skills ──
        let detected_skill_ids = {
            let p = project_path.clone();
            tokio::task::spawn_blocking(move || detect_project_skills(&p))
                .await.unwrap_or_default()
        };
        let skill_ids_for_disc = if detected_skill_ids.is_empty() {
            project_default_skill_ids.clone()
        } else {
            // Save detected skills to DB
            let pid = project_id.clone();
            let sids = detected_skill_ids.clone();
            let _ = db.with_conn(move |conn| {
                crate::db::projects::update_project_default_skills(conn, &pid, &sids)
            }).await;
            detected_skill_ids
        };

        // 0.9.0 security blocker — POST-LOOP redaction backstop. The step loop
        // sanitized each step's target as it finished (per-step, inside the
        // loop); this final sweep is the belt-and-braces before EVERY
        // downstream publication — reconciliation report, F27 baseline, and the
        // validation discussion all read produced artifacts after this point.
        match super::redact_artifacts::sanitize_all(&project_path, &redact_targets, "post-loop") {
            Ok(r) => {
                if !r.is_empty() {
                    tracing::warn!(
                        target: "kronn::invariant", files = r.len(),
                        "audit: redacted secret literal(s) from produced artifacts before publication (post-loop backstop)"
                    );
                }
            }
            // FAIL-CLOSED: never publish (reconciliation/baseline/validation) if
            // we cannot guarantee the produced artifacts are clean.
            Err(e) => {
                tracing::error!(
                    target: "kronn::invariant", error = %e,
                    "audit: POST-LOOP redaction failed — aborting before publication"
                );
                let run_id = audit_run_id.clone();
                match db.with_conn(move |conn| crate::db::audit_runs::mark_failed(conn, &run_id, "secret-redaction failed — run aborted fail-closed")).await {
                    Ok(()) => drop_guard.disarm(),
                    Err(e2) => tracing::error!("mark_failed failed for {audit_run_id}: {e2} — drop-guard left armed"),
                }
                if let Ok(mut t) = audit_tracker.lock() {
                    t.clear_progress(&project_id);
                }
                let ev = serde_json::json!({
                    "result": "error", "fatal": true,
                    "error": format!("secret-redaction failed before publication (post-loop): {e}"),
                });
                yield Event::default().event("error").data(ev.to_string());
                return;
            }
        }

        // Before reconciliation, which must not read a restored decision as a fix.
        if let Some(event) = super::td_tasks::guard_decisions(&project_path, td_decisions_before).await {
            yield event;
        }

        // ── Phase 2.5: Reconciliation pass (0.8.2) ──
        // Only runs for Full audits — specialized kinds emit findings
        // into their own `inconsistencies-<kind>.md` file and would
        // produce a misleading "all TDs missed" report against the
        // canonical Full TD snapshot.
        // Compute the delta between the pre-audit TD snapshot and the
        // current on-disk state. Classify the TDs that weren't re-emitted
        // (Fixed / Stale / Missed / Uncertain) and write
        // `docs/tech-debt/_reconciliation-<date>.md`. The report keeps
        // the user informed across audits — without this, dropped TDs
        // would vanish silently and the user couldn't tell "fixed" from
        // "missed" between audit runs.
        // Reconciliation needs a COHERENT view of the whole TD set: on a run
        // with a gap (warned/failed step) even the successfully-rewritten
        // indices don't cover every dimension, so classifying priors against
        // them would fabricate Missed/Stale verdicts. Complete runs only.
        let outcome = progress.outcome();
        let run_is_complete = outcome == RunOutcome::Complete;
        if is_full && run_is_complete && !pre_audit_td_snapshot.is_empty() {
            let project_path_for_recon = project_path.clone();
            let snapshot = pre_audit_td_snapshot.clone();
            // Union the TD ids from every index the chain ACTUALLY wrote this
            // run (Codex #11): a chained Full lists Security/Docker/...
            // findings in their own `inconsistencies-<dim>.md` files, so a
            // still-valid sub-audit prior re-listed there would otherwise
            // look Missed/Stale. Tracked per-step (success + resume-skipped)
            // rather than derived from the plan, so an index a warned/failed
            // step left stale on disk never masquerades as freshly emitted.
            let recon_index_files: Vec<String> = freshly_written_indices.clone();
            let recon_outcome = tokio::task::spawn_blocking(move || {
                build_reconciliation(&project_path_for_recon, &recon_index_files, snapshot)
            })
            .await
            .map_err(|e| format!("panicked: {e}"))
            .and_then(|built| built);
            if let Err(e) = &recon_outcome {
                tracing::warn!("Reconciliation skipped: {e} — audit continues");
            }

            if let Ok((report_path, report, candidates, updated)) = recon_outcome {
                // Through the rooted primitive (KT-1595): the report lands in a
                // folder an agent's leftover process may have swapped for a link.
                match write_reconciliation_report(&project_path, &report_path, &report) {
                    Ok(()) => {
                        tracing::info!(
                            "Reconciliation report: {} candidates, {} updated. Written to {}",
                            candidates, updated, report_path.display()
                        );
                        let ev = serde_json::json!({
                            "candidates": candidates,
                            "updated": updated,
                            "report_path": docs_root.path(&format!("tech-debt/{}",
                                report_path.file_name().and_then(|n| n.to_str()).unwrap_or(""))),
                        });
                        yield Event::default().event("reconciliation").data(ev.to_string());
                    }
                    Err(e) => {
                        tracing::warn!("Failed to write reconciliation report: {} — audit continues", e);
                    }
                }
            }
        }

        // ── Phase 2.55: Tech-debt index resync (KT-949) ──
        // Lists every TD sheet, sub-audits included, in the central index.
        if outcome != RunOutcome::Nothing && should_optimize_documents(kind) {
            let docs = docs_root.dir(&project_path);
            let (root, baseline) = (project_path.clone(), adr_baseline.clone());
            match tokio::task::spawn_blocking(move || crate::core::td_index::resync(&root, &docs, baseline.trust())).await {
                Ok(Ok(td)) => {
                    yield Event::default().event("td_index").data(serde_json::json!({
                        "changed": td.changed, "listed": td.listed, "settled": td.settled,
                        "kept_without_sheet": td.kept_without_sheet,
                        "reconciled_dimensions": td.reconciled_dimensions, "skipped": td.skipped,
                        "adr_settled": td.adr_settled, "adr_not_in_force": td.adr_not_in_force,
                        "adr_problems": td.adr_problems, "adr_downgraded": td.adr_downgraded,
                    }).to_string());
                }
                Ok(Err(e)) => tracing::warn!("Tech-debt index resync failed: {e} — audit continues"),
                Err(e) => tracing::warn!("Tech-debt index resync panicked: {e} — audit continues"),
            }
        } else if outcome != RunOutcome::Nothing {
            // A standalone sub-audit rebuilds no index, but an accepted ADR still settles its sheets.
            let (root, docs, baseline) = (project_path.clone(), docs_root.dir(&project_path), adr_baseline.clone());
            if let Ok(Err(e)) = tokio::task::spawn_blocking(move || crate::core::adr::settle_covered_sheets(&root, &docs, baseline.trust())).await {
                tracing::warn!("ADR check after the sub-audit failed: {e} — audit continues");
            }
        }

        // ── Phase 2.6: Documentary optimization ──
        // Deterministic and token-free. It runs after generation/reconciliation
        // and before validation. Broken links and invalid file citations
        // (grammar, path or range) block validation; volume and orphan
        // diagnostics remain warnings.
        // KT-931 — a run with failed steps is validated too (for the steps that
        // succeeded), so the invented-path guard covers it as well: only a run
        // where nothing succeeded has no document to check.
        let mut human_references = Vec::new();
        if outcome != RunOutcome::Nothing && should_optimize_documents(kind) {
            let pp = project_path.clone();
            let run_provenance = crate::core::run_provenance::RunProvenance::of(&version_ctx.snapshot, &fetch_tracker);
            let optimization = tokio::task::spawn_blocking(move || {
                crate::core::document_optimization::analyze_and_write(&pp, Some(&run_provenance))
            }).await;
            match optimization {
                Ok(Ok(report)) => {
                    human_references = report.diagnostics.iter()
                        .filter(|d| d.code == crate::core::document_optimization::HUMAN_SECTION_REFERENCE)
                        .cloned().collect();
                    let all_blocking: Vec<_> = report.blocking_diagnostics().cloned().collect();
                    // The gate's own deterministic write above is the run's: the
                    // exemption is sealed on the documents as they stand now.
                    doc_blame.seal(&project_path);
                    // KT-1353 — what the committed documents held before the run
                    // and the run left as it was is reported, never failing it.
                    let (preexisting, blocking) = doc_blame.split_preexisting(&all_blocking);
                    yield Event::default().event("documentary_optimization").data(
                        serde_json::json!({
                            "phase": report.phase,
                            "agents": report.agents,
                            "diagnostics": report.diagnostics,
                            "blocking_count": blocking.len(),
                            "preexisting_count": preexisting.len(),
                        }).to_string()
                    );
                    if !preexisting.is_empty() {
                        tracing::info!(
                            "Audit final gate: {} documentary blocker(s) pre-date the run, reported without failing it",
                            preexisting.len()
                        );
                        yield Event::default().event("documentary_preexisting").data(serde_json::json!({
                            "step":0,"file":"","phase":"final_gate","diagnostics":preexisting,
                        }).to_string());
                    }
                    // KT-1388 - what the documents still hold as advice: noted, never counted.
                    documentary_advisories = report.advisory_diagnostics().cloned().collect();
                    if let Some(notes) = super::document_repair::notes_json(&preexisting, &documentary_advisories, &documentary_autofixes, &unverified_references, &documentary_unverified_commands) {
                        let run_id = audit_run_id.clone();
                        if let Err(error) = db.with_conn(move |conn|
                            crate::db::audit_runs::set_documentary_notes(conn, &run_id, &notes)
                        ).await {
                            tracing::warn!("Documentary notes of {audit_run_id} not recorded: {error}");
                        }
                    }
                    documentary_preexisting = preexisting.clone();
                    if !blocking.is_empty() {
                        docs_blocked = true;
                        let recovery = super::document_repair::recovery_plan(&blocking, &steps, &doc_blame);
                        let mut warnings = Vec::new();
                        for (step, diagnostics) in recovery {
                            progress.invalidate_success(step);
                            let reason = super::document_repair::feedback(&diagnostics);
                            yield Event::default().event("step_warning").data(serde_json::json!({
                                "step":step,"file":steps[step as usize - 1].target_file,
                                "reason":reason,"repaired_from_template":false,
                            }).to_string());
                            warnings.push((step, reason));
                        }
                        let run_id = audit_run_id.clone();
                        if let Err(error) = db.with_conn(move |conn|
                            crate::db::audit_runs::invalidate_documentary_steps(conn, &run_id, &warnings)
                        ).await {
                            tracing::error!("Could not persist documentary recovery for {audit_run_id}: {error}");
                        }
                        tracing::warn!(
                            target: "kronn::invariant",
                            diagnostics = blocking.len(),
                            "documentary optimization blocked audit validation"
                        );
                    }
                }
                Ok(Err(e)) => {
                    docs_blocked = true;
                    yield Event::default().event("documentary_optimization").data(
                        serde_json::json!({"phase": "documentary_optimization", "error": e, "blocking_count": 1}).to_string()
                    );
                }
                Err(e) => {
                    docs_blocked = true;
                    yield Event::default().event("documentary_optimization").data(
                        serde_json::json!({"phase": "documentary_optimization", "error": format!("task panicked: {e}"), "blocking_count": 1}).to_string()
                    );
                }
            }
        }

        // ── Phase 3: Create validation discussion ──
        // 0.8.2 — Specialized kinds (non-Full) skip the validation
        // discussion: they emit findings into their own index file and
        // the user reviews them directly. The 4-phase validation flow
        // only makes sense after a complete docs/ regeneration.
        //
        // 0.8.3 (#312 F8c) — additional gate: a run only counts as complete
        // (Completed, drift baseline, full validation) when EVERY step of the
        // chain succeeded. Pre-fix, a rate-limit at step 5 produced a
        // validation disc anyway and the ProjectCard said "Validation en
        // cours" on an audit that hadn't produced anything past step 5.
        //
        // KT-931 — but one failed step (often an environmental one: the Mac
        // went to sleep, a rate limit) must not void the others: a run where
        // SOME steps succeeded still gets a validation discussion for those,
        // naming the steps to redo. It is not Completed — it stays
        // Interrupted, and a resume re-runs only the steps in
        // `steps_to_redo`. Only a run where nothing succeeded has nothing to
        // validate, and an invented path found by the documentary
        // optimization still blocks every kind of validation.
        let steps_to_redo = progress.steps_to_redo();
        // KT-931 — a partial run is only validatable if its founding step
        // (the one producing `docs/AGENTS.md`) succeeded: without the entry
        // point the documentation has nowhere to start from, so the run
        // stays Interrupted with no validation and `steps_to_redo` names the
        // founding step along with the rest.
        let validation_wanted = progress.is_validatable() && !docs_blocked;
        let audit_fully_succeeded = run_is_complete && !docs_blocked;
        if !audit_fully_succeeded {
            tracing::info!(
                "Audit run {} on project {} interrupted: {}/{} steps succeeded, to redo: {:?} (docs_blocked={}). {}",
                audit_run_id, project_id, progress.succeeded_count(), total_steps,
                steps_to_redo, docs_blocked,
                if validation_wanted {
                    "Validating the steps that succeeded."
                } else {
                    "Skipping validation discussion creation."
                }
            );
            // Surface the interrupted state to the frontend so it can
            // show the dynamic resume step instead of "Validation en cours".
            yield Event::default().event("audit_interrupted").data(
                serde_json::json!({
                    "last_completed_step": progress.succeeded_count(),
                    "total_steps": total_steps as u32,
                    "had_warnings": !progress.failed_steps().is_empty() || docs_blocked,
                    "warned_steps": progress.failed_steps(),
                    "steps_to_redo": steps_to_redo,
                }).to_string()
            );
        }
        // The drift baseline is written BEFORE the validation discussion is
        // created: spawning the validation agent is the point of no return
        // (it runs detached), so every contractual artifact must exist first.
        // A baseline failure blocks validation entirely — the run stays
        // Interrupted and a validation-only resume redoes baseline + disc.
        let mut baseline_ok = true;
        if should_write_full_baseline(kind) && audit_fully_succeeded {
            let pp = project_path.clone();
            // Baseline the WHOLE executed chain, not just the 9 foundation
            // steps (Codex #8): each chained sub-audit index (steps 10..16)
            // gets its own mapping with a stable audit_step id, so drift can
            // flag a stale sub-audit section and the partial path can refresh
            // exactly that step.
            let baseline_steps: Vec<super::AnalysisStep> = steps.clone();
            let rewritten: Vec<String> = rewritten_docs.iter().cloned().collect();
            let baseline_written = tokio::task::spawn_blocking(move || -> Result<usize, String> {
                // Freeze one quiesced source-tree snapshot and reuse it in
                // every sentinel mapping. Recomputing the whole repository
                // once per step can capture mutually inconsistent states.
                let stable_source_tree =
                    crate::core::checksums::stable_source_tree_fingerprint(&pp)?;
                let mappings: Vec<crate::core::checksums::ChecksumMapping> = baseline_steps.iter()
                    .enumerate()
                    .filter(|(_, s)| !s.sources.is_empty())
                    .map(|(i, s)| {
                        let checksums = crate::core::checksums::compute_step_checksums_from_snapshot(
                            &pp,
                            s.sources,
                            stable_source_tree.as_deref(),
                        );
                        crate::core::checksums::ChecksumMapping {
                            ai_file: s.target_file.to_string(),
                            audit_step: i + 1,
                            sources: s.sources.iter().map(|p| p.to_string()).collect(),
                            checksums,
                        }
                    })
                    .collect();
                crate::core::checksums::write_checksums_file_fail_closed(
                    &pp,
                    &mappings,
                    stable_source_tree.as_deref(),
                    &rewritten,
                )?;
                // Best-effort state marker — informational, not contractual.
                if let Err(e) = crate::core::template_manifest::record_audit(&pp, "full") {
                    tracing::warn!("Failed to record audit in .kronn.json: {}", e);
                }
                Ok(mappings.len())
            }).await;
            let baseline_outcome: Result<usize, String> = match baseline_written {
                Ok(r) => r,
                Err(join_err) => Err(format!("baseline task panicked: {join_err}")),
            };
            match baseline_outcome {
                Ok(n) => {
                    tracing::info!("Wrote {} with {n} mappings", docs_root.path("checksums.json"));
                    // KT-920 — the draft stays with the run; the checkout is not touched.
                    if let Err(e) = crate::core::project_profile::record_audit_draft(
                        &db, &audit_run_id, project_path.clone(),
                    ).await {
                        tracing::warn!("Repository profile draft not recorded: {e}");
                    }
                }
                Err(msg) => {
                    // Drift detection is contractual for a Full audit: a run
                    // without a baseline must not read as a clean success —
                    // `baseline_ok = false` downgrades the terminal to
                    // Interrupted, so this event is a NON-terminal warning
                    // (the coherent `done interrupted` still follows).
                    baseline_ok = false;
                    tracing::error!("Failed to write checksums baseline: {msg}");
                    yield Event::default().event("warning").data(
                        serde_json::json!({
                            "message": format!("Drift baseline write failed: {msg} — validation is not started and the run stays resumable.")
                        }).to_string(),
                    );
                }
            }
        }

        // 0.8.4 (#287) — both Full and sub-audits get a validation
        // discussion now. Pre-fix only Full was wired; sub-audits
        // would dump TDs to disk with no human-validation flow.
        // BUILT here, INSERTED in the terminal transaction below: the
        // invariant "a validation discussion exists iff the run is
        // Completed" is structural (same commit), not compensated. A partial
        // run (KT-931) is the one other holder of a validation discussion: it
        // is linked in the same commit as its Interrupted status, and no
        // Completed run exists without its own.
        let pending_validation: Option<(Discussion, DiscussionMessage)> =
            if kind.is_validatable() && validation_wanted && baseline_ok {
        if let Ok(mut t) = audit_tracker.lock() { t.mark_validating(&project_id); }

        let pp = project_path_str.clone();
        let audit_info = tokio::task::spawn_blocking(move || {
            compute_audit_info_sync(&pp)
        }).await.unwrap_or_else(|_| AuditInfo { template_update: None, files: vec![], todos: vec![], tech_debt_items: vec![] });

        // Detect if project has an issue tracker MCP (GitHub, GitLab, Jira, Linear, etc.)
        let has_issue_tracker_mcp = detect_issue_tracker_mcp(&project_path);

        // TD ids this run actually created/re-emitted — parsed from the
        // indices the run wrote. Injected into the validation prompt so
        // Phase 3 reviews THIS run's findings only, never re-opening TDs
        // settled by previous validation discussions.
        // A TD already decided by an earlier validation (a partial one before a
        // resume included) is not asked again: its sheet records the decision.
        let td_scope = {
            let pp = project_path.clone();
            let idx_files = freshly_written_indices.clone();
            tokio::task::spawn_blocking(move || {
                super::reconciliation::td_validation_scope(&pp, &idx_files)
            }).await.unwrap_or_default()
        };
        let run_td_ids: Vec<String> = td_scope.undecided.clone();
        // KT-938 — the resumed run's partial validation, named in the prompt.
        let partial_validation_id: Option<String> = match resume_run_id_req.clone() {
            Some(run_id) => db
                .with_conn(move |conn| crate::db::audit_runs::get_by_id(conn, &run_id))
                .await
                .ok()
                .flatten()
                .and_then(|run| run.validation_discussion_id),
            None => None,
        };

        // 0.8.4 (#287) — Full keeps the 4-phase protocol; sub-audits
        // get the shorter version scoped to the kind-specific index
        // file + (for RGAA) the explicit manual-audit + Access42 /
        // Opquast reminder.
        let validation_prompt = if kind.is_sub_audit() {
            build_sub_audit_validation_prompt(kind, &language, has_issue_tracker_mcp, &run_td_ids)
        } else {
            build_validation_prompt(&language, &audit_info, has_issue_tracker_mcp, &run_td_ids)
        };
        // Kronn's protocol text names the project's docs root (KT-1192).
        let validation_prompt = docs_root.relocate(&validation_prompt).into_owned();
        // KT-931 — a partial run says which steps are NOT being validated.
        let validation_prompt = if td_scope.all_decided() {
            format!("{}{validation_prompt}", all_tds_decided_block(&language))
        } else {
            validation_prompt
        };
        let validation_prompt = match partial_validation_id.as_deref() {
            Some(id) => format!(
                "{}{validation_prompt}",
                prior_partial_validation_block(id, &language)
            ),
            None => validation_prompt,
        };
        // KT-1211 (M6) — what moved in the sources during this resume, saved on
        // the run, is said to the validation agent.
        let validation_prompt = {
            let run_id = audit_run_id.clone();
            let drift = db
                .with_conn(move |conn| crate::db::audit_runs::get_by_id(conn, &run_id))
                .await
                .ok()
                .flatten()
                .and_then(|run| run.resume_drift);
            match drift {
                Some(drift) => format!(
                    "{}{validation_prompt}",
                    super::helpers::resume_drift_block(&drift, &language)
                ),
                None => validation_prompt,
            }
        };
        let validation_prompt = if outcome == RunOutcome::Partial {
            let to_redo: Vec<(u32, String)> = steps_to_redo
                .iter()
                .map(|&step| {
                    let file = steps
                        .get(step as usize - 1)
                        .map(|s| step_file_label(s).to_string())
                        .unwrap_or_default();
                    (step, file)
                })
                .collect();
            format!(
                "{}{validation_prompt}",
                partial_run_block(&to_redo, total_steps as u32, run_td_ids.is_empty(), &language)
            )
        } else {
            validation_prompt
        };
        let unchanged_listed: Vec<(u32, String)> = progress
            .unchanged_steps()
            .into_iter()
            .map(|step| {
                let file = steps
                    .get(step as usize - 1)
                    .map(|s| step_file_label(s).to_string())
                    .unwrap_or_default();
                (step, file)
            })
            .collect();
        let validation_prompt = format!(
            "{}{}{validation_prompt}",
            unchanged_steps_block(&unchanged_listed, total_steps as u32, &language),
            super::helpers::human_references_block(&human_references, &language),
        );
        let validation_prompt = format!(
            "{}{validation_prompt}",
            super::helpers::documentary_notes_block(&documentary_preexisting, &documentary_advisories, &documentary_autofixes, &unverified_references, &documentary_unverified_commands, &language)
        );
        let accepted_listed: Vec<super::helpers::AcceptedStepLine> = accepted_rows
            .iter()
            .filter(|row| progress.accepted_steps().contains(&row.step))
            .map(|row| super::helpers::AcceptedStepLine {
                step: row.step,
                file: steps
                    .get(row.step as usize - 1)
                    .map(|s| step_file_label(s).to_string())
                    .unwrap_or_default(),
                by: row.by.clone(),
                reason: row.reason.clone(),
                failure: row.failure.clone(),
            })
            .collect();
        let validation_prompt = format!(
            "{}{validation_prompt}",
            super::helpers::accepted_steps_block(&accepted_listed, total_steps as u32, &language)
        );

        let now = Utc::now();
        let discussion_id = Uuid::new_v4().to_string();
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
            channel: MessageChannel::Main,
            content: validation_prompt,
            agent_type: None,
            timestamp: now,
            tokens_used: 0,
            auth_mode: None,
            model_tier: None, cost_usd: None, author_pseudo: None, author_avatar_email: None, source_msg_id: None, duration_ms: None,
            target_agent: None,
        reply_to_message_id: None,
        };

        // 0.8.4 (#287 + #322 / F2) — title carries the audit kind
        // via `display_name()` so the user sees "Validation audit RGAA 4.1"
        // not "Validation audit Rgaa AI" (the TitleCase enum label
        // leaks otherwise). Disc titles are the user-facing surface;
        // wire-level labels stay in `as_label()` for serde stability.
        let disc_title = if kind.is_sub_audit() {
            format!("Validation audit {}", kind.display_name())
        } else {
            "Validation audit AI".to_string()
        };
        let discussion = Discussion {
            connection_id: audit_connection_id.clone(),
            awaiting_agent: false,
            agent_running: false,
            id: discussion_id.clone(),
            project_id: Some(project_id.clone()),
            title: disc_title,
            agent: agent_type.clone(),
            language: language.clone(),
            participants: vec![agent_type.clone()],
            messages: vec![initial_message.clone()],
            message_count: 1, non_system_message_count: 1,
            skill_ids: skill_ids_for_disc.clone(),
            profile_ids: vec![
                "architect".into(),
                "tech-lead".into(),
                "qa-engineer".into(),
                "devils-advocate".into(),
            ],
            directive_ids: vec![],
            tier: audit_tier,
            model: audit_model.clone(),
            pin_first_message: true,
            archived: false,
            pinned: false,
            workspace_mode: "Direct".into(),
            workspace_path: None,
            worktree_branch: None,
            summary_cache: None,
            summary_up_to_msg_idx: None,
            summary_strategy: crate::models::SummaryStrategy::OnDemand,
            introspection_call_count: 0,
            shared_id: None,
            shared_with: vec![],
            workflow_run_id: None,
            test_mode_restore_branch: None,
            test_mode_stash_ref: None,
            created_at: now,
            updated_at: now,
        };

        Some((discussion, initial_message))
        } else {
            None
        };

        // A Full run whose drift baseline could not be written did NOT
        // satisfy its success contract — it stays resumable so the missing
        // piece can be retried. The validation-discussion half of the
        // contract is enforced structurally below (same transaction as the
        // Completed write).
        let audit_fully_succeeded = audit_fully_succeeded && baseline_ok;

        // 0.8.2 — record the audit completion in `audit_runs`. The
        // severity distribution is counted by scanning the freshly-
        // produced TD detail files (cheap: 18-25 small markdown files
        // for a typical project). The reconciliation counts come from
        // the pre-audit snapshot we took earlier.
        let project_path_for_count = project_path.clone();
        let run_id_for_complete = audit_run_id.clone();
        let snapshot_for_count = pre_audit_td_snapshot.clone();
        let db_for_complete = db.clone();
        let ended_at = Utc::now();
        let completion_counts = tokio::task::spawn_blocking(move || {
            let td_dir = crate::core::docs_location::DocsRoot::of(&project_path_for_count)
                .file(&project_path_for_count, "tech-debt");
            let counts = count_td_severities(&td_dir);
            let (resolved, new, carried) = compute_reconciliation_counts(
                &snapshot_for_count, &td_dir,
            );
            let score = crate::models::compute_health_score(
                counts.critical, counts.high, counts.medium, counts.low,
            );
            // 0.8.2 — completion-time cluster detector. Surfaces "you have 4
            // docker findings, consider a focused Docker audit" cards
            // on the dashboard. Empty Vec is fine — UI hides the card.
            let recs = compute_cluster_recommendations(&td_dir);
            let recs_json = if recs.is_empty() {
                None
            } else {
                serde_json::to_string(&recs).ok()
            };
            let documents = if audit_fully_succeeded {
                Some(crate::core::audit_documents::capture_json(&project_path_for_count)?)
            } else { None };
            Ok::<_, String>((counts, resolved, new, carried, score, recs_json, documents))
        })
        .await;
        // The terminal write is AUTHORITATIVE and ATOMIC. Happy path: ONE
        // transaction inserts the validation discussion + its prompt AND
        // stamps the run Completed — "a validation discussion exists iff the
        // run is Completed" holds structurally, no compensation. Interrupted
        // path: terminal write alone — plus, for a partial run (KT-931), the
        // validation discussion of its successful steps in the same
        // transaction. If the write (or the metrics feeding it) fails, the
        // run does NOT present as finished: terminal `error` + return, never
        // a `done`, no disarm — the guard's Drop retries mark_interrupted and
        // keeps the lease fail-closed on failure.
        let finalize_result: Result<(), String> = match completion_counts {
            Ok(Ok((counts, resolved, new, carried, score, recs_json, documents))) => {
                let write = TerminalWrite {
                    run_id: run_id_for_complete.clone(),
                    ended_at,
                    fully_succeeded: audit_fully_succeeded,
                    counts,
                    resolved,
                    new,
                    carried,
                    score,
                    recs_json,
                    documents,
                    validation: pending_validation.clone(),
                    interruption_reason: interruption_reason(
                        progress.succeeded_count(),
                        total_steps as u32,
                        progress.failed_steps(),
                        &steps_to_redo,
                    ),
                    step_outcomes_json: progress.outcomes_json(),
                };
                db_for_complete.with_conn(move |conn| write_terminal_state(conn, &write))
                    .await
                    .map_err(|e| format!("terminal write failed: {e}"))
            }
            Ok(Err(e)) => Err(e),
            Err(e) => Err(format!("completion metrics task failed: {e}")),
        };

        if let Err(msg) = finalize_result {
            // NOT finished: the row still says Running, so no terminal event
            // may claim otherwise. The armed guard settles it (retry of
            // mark_interrupted; on failure the lease stays held fail-closed
            // and the boot reconcile is the last resort).
            tracing::error!("Failed to finalize audit run {run_id_for_complete}: {msg}");
            // Terminal failure ⇒ terminal event (`error`, not `step_error`):
            // the stream ends here and the client must clean up exactly once.
            yield Event::default().event("error").data(
                serde_json::json!({
                    "error": format!("Could not persist the run's final status: {msg} — the run is NOT finished; it will be reconciled and stays resumable.")
                }).to_string(),
            );
            return;
        }

        // KT-1199 — the terminal state, with the documents as they now stand.
        {
            let writer = run_state_writer.clone();
            let _ = db.with_conn(move |conn| { writer.sync(conn, true); Ok(()) }).await;
        }

        // KT-1122 — who opened this validation: the operator whose audit
        // just created and linked it. Best-effort, never fails the run.
        if pending_validation.is_some() {
            let by = super::validate::operator_pseudo(&state_for_validation).await;
            let run_for_by = run_id_for_complete.clone();
            if let Err(e) = db
                .with_conn(move |conn| {
                    crate::db::audit_validation::set_started_by(conn, &run_for_by, &by)
                })
                .await
            {
                tracing::warn!("Validation starter not recorded: {e}");
            }
        }
        // ── Terminal status durably persisted — side effects may fire. ──
        // Progress goes first: the validation agent below is held back while an
        // audit of the project shows progress (KT-1134).
        if let Ok(mut t) = audit_tracker.lock() { t.clear_progress(&project_id); }
        let disc_id: Option<String> = pending_validation.as_ref().map(|(d, _)| d.id.clone());
        if let Some(vdisc) = disc_id.clone() {
            yield Event::default().event("validation_created").data(
                serde_json::json!({ "discussion_id": vdisc }).to_string(),
            );
            // Spawned ONLY now: the agent runs detached (point of no return)
            // and must never outlive a run whose finalization failed.
            // Fire-and-forget with the batch-grade silent retry — the run
            // outlives this SSE stream by design.
            let vstate = state_for_validation.clone();
            tokio::spawn(async move {
                crate::api::discussions::spawn_agent_run_with_chain(
                    vstate, vdisc, Vec::new(), None,
                ).await;
            });
        }

        // The row reached its terminal status — the guard has nothing left
        // to settle.
        drop_guard.disarm();

        // Completion notification for every connected client — the audit may
        // have been launched from another page or another surface entirely
        // (MCP bridge): without this the UI just goes quiet and the user
        // can't tell "finished clean" from "finished, needs attention".
        let _ = ws_broadcast.send(crate::models::WsMessage::AuditFinished {
            project_id: project_id.clone(),
            status: if audit_fully_succeeded { "complete".into() } else { "interrupted".into() },
            last_completed_step: progress.succeeded_count(),
            total_steps: total_steps as u32,
            warned_steps: progress.failed_steps().to_vec(),
            discussion_id: disc_id.clone(),
        });

        super::td_tasks::close_after_audit(&db, &project_id, &project_path, &audit_run_id).await;

        // KT-1167 — the briefing asked for the tech debt as Kronn tasks. A
        // failure only warns: the audit itself is finished.
        match super::td_tasks::convert_after_audit(
            &db, kind, audit_fully_succeeded, td_tasks_option,
            &project_id, &project_path, &audit_run_id,
        ).await {
            Some(Ok(outcome)) => {
                yield Event::default().event("td_tasks").data(
                    serde_json::to_string(&outcome).unwrap_or_default(),
                );
            }
            Some(Err(e)) => {
                tracing::warn!("Tech-debt tasks after audit {audit_run_id} failed: {e}");
                yield Event::default().event("warning").data(serde_json::json!({
                    "message": format!("The tech debt could not be turned into Kronn tasks: {e}"),
                }).to_string());
            }
            None => {}
        }

        // The done event mirrors what was DURABLY persisted. An interrupted
        // run may carry a `discussion_id` (KT-931: the validation of its
        // successful steps) — `steps_to_redo` is what a resume will re-run.
        let done = serde_json::json!({
            "status": if audit_fully_succeeded { "complete" } else { "interrupted" },
            "total_steps": total_steps,
            "last_completed_step": progress.succeeded_count(),
            "warned_steps": progress.failed_steps(),
            "steps_to_redo": steps_to_redo,
            "discussion_id": disc_id,
            "template_was_installed": template_installed,
            "audit_run_id": audit_run_id,
            "unverified_references": unverified_references.len(),
        });
        yield Event::default().event("done").data(done.to_string());
    });

    // The response only subscribes; the producer owns the run lifecycle.
    Sse::new(detach_sse_stream(stream))
}

/// The `outcome` of a Full step's `step_done`, as the partial pipeline names it.
pub(crate) fn step_outcome_label(success: bool, unchanged: bool) -> &'static str {
    match (success, unchanged) {
        (false, _) => "failed",
        (true, true) => "unchanged",
        (true, false) => "succeeded",
    }
}

/// What the user sees a step as: its target file, or "Final review" for the
/// synthetic review step.
pub fn step_file_label(step: &super::AnalysisStep) -> &'static str {
    if step.target_file == "REVIEW" {
        "Final review"
    } else {
        step.target_file
    }
}

/// KT-931 — what a finished Full run is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// Every step of the chain succeeded.
    Complete,
    /// Some steps succeeded, the others failed or never ran: the successful
    /// ones are validated, the rest is named for a targeted resume.
    Partial,
    /// Nothing succeeded: there is nothing to validate.
    Nothing,
}

/// KT-931 — the target file of the founding step of a Full chain: the entry
/// point every other document hangs off. Relocated with the chain (KT-1192),
/// so it is matched by file name under whatever root the chain uses.
pub const FOUNDING_STEP_TARGET: &str = "docs/AGENTS.md";

/// KT-931 — the 1-based position in `steps` of the founding step, found by its
/// target file and never by a hard-coded index (the chain is assembled, its
/// order is not this function's to know). `None` when no step of the chain
/// writes the entry point.
pub fn founding_step_index(steps: &[super::AnalysisStep]) -> Option<u32> {
    steps
        .iter()
        .position(|step| {
            step.target_file == FOUNDING_STEP_TARGET
                || step.target_file.rsplit('/').next() == FOUNDING_STEP_TARGET.rsplit('/').next()
        })
        .map(|position| position as u32 + 1)
}

/// KT-931 — the exact progress of one run: which steps succeeded (the ones a
/// resumed predecessor completed included) and which failed. A run no longer
/// reduces to "the last step that succeeded" or "did anything warn": a failed
/// step in the middle of the chain says nothing about the ones after it.
#[derive(Debug)]
pub struct RunProgress {
    total_steps: u32,
    /// Every step that is done: written, or verified `unchanged`.
    succeeded: std::collections::BTreeSet<u32>,
    /// The subset of `succeeded` whose target was already up to date (KT-1130).
    unchanged: std::collections::BTreeSet<u32>,
    /// The subset of `succeeded` a human accepted as it stands (KT-1131).
    accepted: std::collections::BTreeSet<u32>,
    /// Steps that ran THIS run and did not succeed, in execution order.
    failed: Vec<u32>,
    /// The step producing the entry point (`founding_step_index`), when the
    /// chain has one.
    founding_step: Option<u32>,
}

impl RunProgress {
    /// `carried` is the set of steps a predecessor completed cleanly (empty on
    /// a fresh run); indices outside `1..=total_steps` are ignored.
    pub fn new(total_steps: u32, carried: impl IntoIterator<Item = u32>) -> Self {
        Self {
            total_steps,
            succeeded: carried
                .into_iter()
                .filter(|step| (1..=total_steps).contains(step))
                .collect(),
            unchanged: std::collections::BTreeSet::new(),
            accepted: std::collections::BTreeSet::new(),
            failed: Vec::new(),
            founding_step: None,
        }
    }

    /// Carried steps that the predecessor recorded `unchanged`.
    pub(crate) fn with_carried_unchanged(mut self, carried: impl IntoIterator<Item = u32>) -> Self {
        let carried: Vec<u32> = carried
            .into_iter()
            .filter(|step| self.succeeded.contains(step))
            .collect();
        self.unchanged.extend(carried);
        self
    }

    /// Carried steps a human accepted.
    pub(crate) fn with_carried_accepted(mut self, carried: impl IntoIterator<Item = u32>) -> Self {
        let carried: Vec<u32> = carried
            .into_iter()
            .filter(|step| self.succeeded.contains(step))
            .collect();
        self.accepted.extend(carried);
        self
    }

    /// Name the step producing the entry point (`founding_step_index`).
    pub(crate) fn with_founding_step(mut self, step: Option<u32>) -> Self {
        self.founding_step = step;
        self
    }

    /// Record a success and return the exact number of steps that succeeded so
    /// far — the figure the run row persists.
    pub(crate) fn record_success(&mut self, step: u32) -> u32 {
        self.failed.retain(|failed| *failed != step);
        self.unchanged.remove(&step);
        self.accepted.remove(&step);
        self.succeeded.insert(step);
        self.succeeded_count()
    }

    /// Record a step whose target was already up to date, every gate green: it
    /// is done like a success and listed apart. Returns the same count.
    pub(crate) fn record_unchanged(&mut self, step: u32) -> u32 {
        let count = self.record_success(step);
        self.unchanged.insert(step);
        count
    }

    pub fn record_failure(&mut self, step: u32) {
        if !self.succeeded.contains(&step) && !self.failed.contains(&step) {
            self.failed.push(step);
        }
    }

    /// A post-generation gate found a blocker in an earlier successful step.
    pub(crate) fn invalidate_success(&mut self, step: u32) {
        self.succeeded.remove(&step);
        self.unchanged.remove(&step);
        self.accepted.remove(&step);
        self.record_failure(step);
    }

    /// Steps a human accepted, in step order.
    pub(crate) fn accepted_steps(&self) -> Vec<u32> {
        self.accepted.iter().copied().collect()
    }

    /// Steps that ended `unchanged`, in step order.
    pub fn unchanged_steps(&self) -> Vec<u32> {
        self.unchanged.iter().copied().collect()
    }

    /// The run's per-step outcomes as stored in `audit_runs.step_outcomes_json`:
    /// requested = succeeded + unchanged + accepted + failed (failed counts
    /// every step not done, the ones that never ran included).
    pub fn outcomes_json(&self) -> String {
        let succeeded: Vec<u32> = self
            .succeeded
            .iter()
            .filter(|step| !self.unchanged.contains(step) && !self.accepted.contains(step))
            .copied()
            .collect();
        serde_json::json!({
            "requested": (1..=self.total_steps).collect::<Vec<u32>>(),
            "succeeded": succeeded,
            "unchanged": self.unchanged_steps(),
            "accepted": self.accepted_steps(),
            "failed": self.steps_to_redo(),
        })
        .to_string()
    }

    pub(crate) fn succeeded_count(&self) -> u32 {
        self.succeeded.len() as u32
    }

    /// Steps that ran this run and failed.
    pub fn failed_steps(&self) -> &[u32] {
        &self.failed
    }

    /// Every step a resume has to run: the failed ones AND the ones that never
    /// ran (a stream that ended early).
    pub fn steps_to_redo(&self) -> Vec<u32> {
        (1..=self.total_steps)
            .filter(|step| !self.succeeded.contains(step))
            .collect()
    }

    pub fn outcome(&self) -> RunOutcome {
        if self.succeeded.is_empty() {
            RunOutcome::Nothing
        } else if self.succeeded_count() == self.total_steps {
            RunOutcome::Complete
        } else {
            RunOutcome::Partial
        }
    }

    /// The founding step succeeded, in this run or in a predecessor this one
    /// carries over. A chain with no founding step (every sub-audit: each is
    /// one step, so it is never `Partial` anyway) has none to gate on, so
    /// this holds vacuously.
    pub(crate) fn founding_step_succeeded(&self) -> bool {
        match self.founding_step {
            Some(step) => self.succeeded.contains(&step),
            None => true,
        }
    }

    /// Whether the run has something to validate. A complete run always does.
    /// A partial one does only if its founding step succeeded: without the
    /// entry point the documentation has nowhere to start from, so the run
    /// stays Interrupted with no validation and a resume names what is left.
    pub fn is_validatable(&self) -> bool {
        match self.outcome() {
            RunOutcome::Complete => true,
            RunOutcome::Partial => self.founding_step_succeeded(),
            RunOutcome::Nothing => false,
        }
    }
}

/// Why a run ended Interrupted, as stored on its row (`report_path`).
pub fn interruption_reason(
    succeeded: u32,
    total_steps: u32,
    failed: &[u32],
    steps_to_redo: &[u32],
) -> String {
    if failed.is_empty() && steps_to_redo.is_empty() {
        // Every step succeeded: something after the chain blocked the run
        // (the drift baseline, the documentary optimization).
        format!("interrupted after the last step ({succeeded}/{total_steps} steps succeeded)")
    } else if failed.is_empty() {
        format!("interrupted: {succeeded}/{total_steps} steps succeeded (stream-end), to redo: {steps_to_redo:?}")
    } else {
        format!("interrupted: {succeeded}/{total_steps} steps succeeded (warned steps: {failed:?}), to redo: {steps_to_redo:?}")
    }
}

/// Everything the run's terminal transaction writes.
pub struct TerminalWrite {
    pub run_id: String,
    pub ended_at: chrono::DateTime<Utc>,
    /// The run ends `Completed` (else `Interrupted`).
    pub fully_succeeded: bool,
    pub counts: SeverityCounts,
    pub resolved: u32,
    pub new: u32,
    pub carried: u32,
    pub score: u8,
    pub recs_json: Option<String>,
    pub documents: Option<String>,
    /// The validation discussion and its prompt, inserted with the status in
    /// the SAME transaction. Present for a `Completed` run and — KT-931 — for
    /// an `Interrupted` partial run (the validation of its successful steps).
    pub validation: Option<(Discussion, DiscussionMessage)>,
    pub interruption_reason: String,
    /// `audit_runs.step_outcomes_json` (`RunProgress::outcomes_json`).
    pub step_outcomes_json: String,
}

/// The run's terminal transaction: status, TD counters, and the validation
/// discussion with its durable link — all or nothing, so a validation
/// discussion never exists without the status that goes with it.
pub(crate) fn write_terminal_state(
    conn: &rusqlite::Connection,
    write: &TerminalWrite,
) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let counts = &write.counts;
    if write.fully_succeeded {
        if let Some((disc, msg)) = write.validation.as_ref() {
            crate::db::discussions::insert_discussion(&tx, disc)?;
            crate::db::discussions::insert_message(&tx, &disc.id, msg)?;
        }
        crate::db::audit_runs::complete(
            &tx,
            &write.run_id,
            write.ended_at,
            "Completed",
            counts.critical,
            counts.high,
            counts.medium,
            counts.low,
            write.resolved,
            write.new,
            write.carried,
            write.score,
            None,
            write.recs_json.as_deref(),
        )?;
        // 076 — durable run→validation link, same commit:
        // the validate endpoint trusts only this.
        if let Some((disc, _)) = write.validation.as_ref() {
            crate::db::audit_runs::set_validation_discussion(&tx, &write.run_id, &disc.id)?;
        }
        crate::db::audit_documents::record(
            &tx,
            &write.run_id,
            write
                .documents
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Missing final document fingerprints"))?,
        )?;
    } else {
        // 0.8.3 (#311) — mark as Interrupted (not Completed, not Failed):
        // the resume mechanism will pick this row up via `latest_resumable`
        // and the frontend shows the steps still to redo.
        crate::db::audit_runs::mark_interrupted(&tx, &write.run_id, &write.interruption_reason)?;
        // The TD files ARE on disk even when the run ends Interrupted — keep
        // the counters honest (they read 0 while 14 TD files existed).
        crate::db::audit_runs::update_td_counts(
            &tx,
            &write.run_id,
            counts.critical,
            counts.high,
            counts.medium,
            counts.low,
            write.resolved,
            write.new,
            write.carried,
        )?;
        // KT-931 — a partial run validates what succeeded: the discussion and
        // its link land in this same commit. The run stays Interrupted, so the
        // validate endpoint (Completed only) still refuses to stamp the
        // project Validated on a run with steps left to redo.
        if let Some((disc, msg)) = write.validation.as_ref() {
            crate::db::discussions::insert_discussion(&tx, disc)?;
            crate::db::discussions::insert_message(&tx, &disc.id, msg)?;
            crate::db::audit_runs::set_validation_discussion(&tx, &write.run_id, &disc.id)?;
        }
    }
    crate::db::audit_runs::set_step_outcomes(&tx, &write.run_id, &write.step_outcomes_json)?;
    tx.commit()?;
    Ok(())
}

/// KT-841 — the set of 1-based step indices the interrupted predecessor
/// already completed CLEANLY (`cli_success = true` on a FINISHED row,
/// `finalize_audit_step` only sets it when there was neither a CLI failure nor
/// a validation warning). Resume uses this to skip PRECISELY those steps, so a
/// step that warned is always retried on its own merits regardless of what
/// later steps did — unlike the old `step <= last_completed_step` contiguous
/// check, which froze at the first warning and therefore replayed every later
/// step that had already succeeded once the run was resumed.
///
/// KT-931 — a row without `ended_at` never finished (its agent was killed, or
/// the step stopped before reaching its gates): `insert_audit_step_start`
/// defaults `cli_success` to 1, so the flag alone would skip a step that never
/// completed.
pub fn already_succeeded_step_indices(
    steps: &[crate::models::AuditRunStep],
) -> std::collections::HashSet<u32> {
    steps
        .iter()
        .filter(|s| (s.cli_success && s.ended_at.is_some()) || s.accepted_at.is_some())
        .map(|s| s.step_index)
        .collect()
}

/// KT-1131 — a carried step a human accepted as it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedStep {
    pub step: u32,
    pub by: String,
    pub reason: Option<String>,
    /// Why the step had failed, kept on its row.
    pub failure: Option<String>,
}

/// KT-1131 — the predecessor's steps a human accepted.
pub(crate) fn accepted_steps(steps: &[crate::models::AuditRunStep]) -> Vec<AcceptedStep> {
    steps
        .iter()
        .filter(|s| s.accepted_at.is_some())
        .map(|s| AcceptedStep {
            step: s.step_index,
            by: s.accepted_by.clone().unwrap_or_default(),
            reason: s.accepted_reason.clone(),
            failure: s.step_warning.clone(),
        })
        .collect()
}

/// KT-1169 — why a launch without `resume_run_id` is refused: the project's
/// latest run can still be resumed, and only an explicit `fresh` replays it all.
pub(crate) fn fresh_launch_refusal(
    latest_resumable: Option<&crate::models::AuditRun>,
    fresh: bool,
) -> Option<String> {
    let run = latest_resumable?;
    if fresh || crate::models::AuditKind::from_label(&run.kind).is_none() {
        return None;
    }
    Some(format!(
        "An interrupted audit can be resumed (run {}): resume it with resume_run_id, \
         or run the whole audit again with fresh: true.",
        run.id
    ))
}

/// KT-1312 — whether a resume of `run` would still run a step. A run whose
/// failed steps are all accepted has none: it blocks no refresh or
/// revalidation, though a resume could still finalize it.
pub(crate) fn resume_has_steps_left(
    run: &crate::models::AuditRun,
    steps: &[crate::models::AuditRunStep],
) -> bool {
    let Some(kind) = crate::models::AuditKind::from_label(&run.kind) else {
        return true;
    };
    let done = already_succeeded_step_indices(steps);
    let total = super::assemble_chained_steps(kind).len() as u32;
    (1..=total).any(|step| !done.contains(&step))
}

/// KT-1131 — the steps a single-step retry runs: each one must exist and must
/// not be done already (succeeded, unchanged or accepted).
pub(crate) fn retry_selection(
    requested: &[u32],
    total_steps: u32,
    done: &std::collections::HashSet<u32>,
) -> Result<std::collections::BTreeSet<u32>, String> {
    if requested.is_empty() {
        return Err("retry_steps is empty: name the failed step to retry".into());
    }
    let mut only = std::collections::BTreeSet::new();
    for step in requested {
        if !(1..=total_steps).contains(step) {
            return Err(format!(
                "step {step} is not part of this {total_steps}-step audit"
            ));
        }
        if done.contains(step) {
            return Err(format!(
                "step {step} is already done: only a failed step can be retried"
            ));
        }
        only.insert(*step);
    }
    Ok(only)
}

/// KT-1130 — the subset of `already_succeeded_step_indices` that ended
/// `unchanged`: a resume skips them like any done step and still lists them.
pub fn already_unchanged_step_indices(
    steps: &[crate::models::AuditRunStep],
) -> std::collections::HashSet<u32> {
    steps
        .iter()
        .filter(|s| s.cli_success && s.ended_at.is_some() && s.unchanged)
        .map(|s| s.step_index)
        .collect()
}

/// KT-841 — outcome of the Full pipeline's rewrite-proof gate.
#[derive(Debug, PartialEq)]
pub enum RewriteProofVerdict {
    /// The synthetic "REVIEW" pseudo-step (or an empty target) writes no
    /// file — same exemption as `validate_step_output`.
    Skipped,
    /// A real rewrite was confirmed — the step's success stands.
    Proven,
    /// The post-agent snapshot could not be read (≠ absent), or the target
    /// is still absent: a failure either way.
    Unreadable(String),
    /// The target exists and is BYTE-IDENTICAL (post-normalization) to before
    /// the agent ran. With every other gate green it was already up to date:
    /// the step ends `unchanged`, neither written nor failed (KT-1130).
    Unchanged,
}

/// Pure decision for the rewrite-proof gate (parity with `drift.rs`'s
/// partial pipeline): given the step's pre-agent snapshot and the freshly
/// read post-agent snapshot, decide whether the step actually rewrote its
/// target. Isolated from the SSE stream so it's unit-testable without a
/// mocked agent process.
pub fn rewrite_proof_verdict(
    target_file: &str,
    pre: &super::validation::TargetSnapshot,
    post: Result<super::validation::TargetSnapshot, String>,
) -> RewriteProofVerdict {
    if target_file == "REVIEW" || target_file.is_empty() {
        return RewriteProofVerdict::Skipped;
    }
    match post {
        Err(reason) => RewriteProofVerdict::Unreadable(reason),
        Ok(super::validation::TargetSnapshot::Missing) => RewriteProofVerdict::Unreadable(format!(
            "step produced no output: `{target_file}` is still missing after the agent ran"
        )),
        Ok(post) if &post == pre => RewriteProofVerdict::Unchanged,
        Ok(_) => RewriteProofVerdict::Proven,
    }
}

/// Resolve a resume-by-run-id request against the persisted row. The row is
/// authoritative: it dictates both the kind AND the checkpoint, so a client
/// can never oversize a step count nor graft a Full checkpoint onto a
/// Security selector (Codex #1/#3). Every rejection is a hard error — a
/// missing / cross-project / non-Interrupted / unknown-kind row must never
/// silently degrade to a fresh run (that would discard the work the user
/// asked to resume). Returns `(kind, resume_from)` on success.
/// The model tier and named connection a launch runs on: the request's own
/// choice, else the run it resumes (KT-1320), else the historical audit default
/// (Reasoning, no connection). A resume that names nothing keeps what the run
/// had, so a retry of an economy audit never drifts to the costliest tier. The
/// third value says the connection is the run's own (inherited, or echoed back
/// by the client), so a deleted one may fall back to the agent's default.
pub(crate) fn launch_footing(
    req: &crate::models::LaunchAuditRequest,
    resumed: Option<&crate::models::AuditRun>,
) -> (crate::models::ModelTier, Option<String>, bool) {
    let recorded_tier = resumed
        .and_then(|run| run.tier.as_deref())
        .and_then(crate::models::ModelTier::parse);
    let tier = req
        .tier
        .or(recorded_tier)
        .unwrap_or(crate::models::ModelTier::Reasoning);
    // A connection belongs to its agent: another agent does not inherit it.
    let inherited = resumed
        .filter(|run| run.agent_type == format!("{:?}", req.agent))
        .and_then(|run| run.connection_id.clone());
    if let Some(connection) = req.connection_id.clone() {
        // A client echoing the run's own connection back (the UI does when its
        // picker is untouched) is still the run's choice: if it was deleted
        // since, the fallback applies instead of a refusal.
        let echoes_run = inherited.as_deref() == Some(connection.as_str());
        return (tier, Some(connection), echoes_run);
    }
    let from_run = inherited.is_some();
    (tier, inherited, from_run)
}

/// The exact model a launch runs on: the request's own, else the one of the run
/// it resumes. A request naming a tier, an agent or a connection of its own has
/// made its choice: it never inherits a model picked for another one.
pub(crate) fn launch_model(
    req: &crate::models::LaunchAuditRequest,
    resumed: Option<&crate::models::AuditRun>,
) -> Result<Option<String>, String> {
    if let Some(model) = req.model.as_deref() {
        return crate::models::setup::normalize_exact_model(model).map(Some);
    }
    Ok(resumed
        .filter(|run| req.tier.is_none() && run.agent_type == format!("{:?}", req.agent))
        .filter(|run| req.connection_id.is_none() || req.connection_id == run.connection_id)
        .and_then(|run| run.requested_model.clone()))
}

pub(crate) fn resolve_resume_row(
    run_id: &str,
    row: Option<&crate::models::AuditRun>,
    project_id: &str,
) -> Result<(crate::models::AuditKind, u32), String> {
    match row {
        None => Err(format!("resume_run_id {run_id} not found")),
        Some(r) if r.project_id != project_id => {
            Err(format!("resume_run_id {run_id} belongs to another project"))
        }
        Some(r) if r.status != "Interrupted" => Err(format!(
            "resume_run_id {run_id} is not resumable (status: {})",
            r.status
        )),
        Some(r) => crate::models::AuditKind::from_label(&r.kind)
            .map(|k| (k, r.last_completed_step))
            .ok_or_else(|| format!("resume_run_id {run_id}: unknown kind {:?}", r.kind)),
    }
}

/// Whether this kind regenerates the `docs/checksums.json` drift baseline
/// on success. Only **Full** owns the baseline: a standalone specialized
/// audit runs a single step and must never rewrite the 9 foundation-doc
/// checksums, which would mark stale foundation docs "fresh" without ever
/// re-auditing them against current source.
pub(crate) fn should_write_full_baseline(kind: crate::models::AuditKind) -> bool {
    matches!(kind, crate::models::AuditKind::Full)
}

/// Keeps what the run read on its row, for the run that resumes it.
/// The address of every built-in API plugin that has a fixed one.
fn plugin_services() -> std::collections::BTreeMap<String, String> {
    crate::core::registry::builtin_registry()
        .into_iter()
        .filter_map(|plugin| Some((plugin.id, plugin.api_spec?.base_url)))
        .filter(|(_, base)| !base.contains('{'))
        .collect()
}

async fn save_fetches(
    db: &crate::db::Database,
    run_id: &str,
    fetches: &crate::core::run_provenance::FetchTracker,
) {
    let (run_id, saved) = (run_id.to_string(), fetches.saved());
    if let Err(e) = db
        .with_conn(move |conn| crate::db::audit_runs::set_run_fetches(conn, &run_id, &saved))
        .await
    {
        tracing::warn!("Could not record what the audit run read: {e}");
    }
}

pub(crate) fn should_optimize_documents(kind: crate::models::AuditKind) -> bool {
    matches!(kind, crate::models::AuditKind::Full)
}

/// Decision returned by [`classify_docs_dir_for_cancel`] — does the
/// cancel handler wipe the docs/ directory or preserve it ?
///
/// Introduced in 0.8.6 phase 4 hotfix to fix the data-loss bug where
/// `cancel_audit` did a blind `remove_dir_all(docs/)` regardless of
/// what content was there. Centralised here so the unit tests pin
/// the exact rule set the cancel handler relies on.
#[derive(Debug, PartialEq, Eq)]
pub enum DocsCancelAction {
    /// Keep the directory intact. `reason` is logged so the operator
    /// can audit the decision after the fact.
    Preserve { reason: &'static str },
    /// Safe to remove — empty directory with no audit history.
    Wipe,
}

/// Decide whether `dir` (one of `docs/`, `doc/`, `ai/` under the
/// project root) should be wiped on audit cancel.
///
/// Conservative by design : any signal of pre-existing content
/// (prior `.kronn.json.audits`, user-written file, sub-directory)
/// flips the decision to `Preserve`. Only a genuinely empty
/// directory (or one that holds nothing but a bare `.kronn.json`
/// with zero audits) is `Wipe`-eligible.
///
/// Pure — no logging here so tests can call it without setting up a
/// tracing subscriber. The caller logs the rationale.
pub(crate) fn classify_docs_dir_for_cancel(
    project_path: &std::path::Path,
    dir: &std::path::Path,
) -> DocsCancelAction {
    // Signal 1 — any recorded audit in `.kronn.json`. Even ONE prior
    // audit means the directory holds legitimate user-visible content
    // and the wipe is hostile.
    let prior_state = crate::core::kronn_state::read(project_path);
    if prior_state
        .as_ref()
        .map(|s| s.has_any_audit())
        .unwrap_or(false)
    {
        return DocsCancelAction::Preserve {
            reason: "prior audit recorded in .kronn.json",
        };
    }

    // Signal 2 — any non-state-file entry in the directory. Hand-written
    // notes, leftover files from a previous (un-recorded) Kronn run,
    // even a stray README.md the user dropped in — all flip Preserve.
    // We tolerate a lonely `.kronn.json` (it's a Kronn-management
    // artifact, not user content) ; everything else stops the wipe.
    let has_user_content = std::fs::read_dir(dir)
        .map(|entries| {
            entries.filter_map(|e| e.ok()).any(|e| {
                let name = e.file_name();
                let name_str = name.to_string_lossy();
                name_str != crate::core::kronn_state::KRONN_STATE_FILENAME
                    && name_str != crate::core::audit_run_state::RUN_STATE_FILENAME
                    && !crate::core::doc_provenance::is_blank_record(&e.path())
            })
        })
        .unwrap_or(false);
    if has_user_content {
        return DocsCancelAction::Preserve {
            reason: "user content present (non-state file in dir)",
        };
    }

    DocsCancelAction::Wipe
}

/// 0.8.6 phase 4 hotfix — pure cleanup logic extracted from `cancel_audit`'s
/// `spawn_blocking` closure so unit tests can pin the data-loss-safety
/// rules (audit gap #4, 2026-05-22).
///
/// Contract (NEW behaviour, post-hotfix) :
///   - Docs folders (`docs/`, `doc/`, `ai/`) : preserved when prior content
///     exists ([`classify_docs_dir_for_cancel`] decides) ; only wiped when
///     the directory is genuinely empty (or holds only a 0-audit
///     `.kronn.json`).
///   - `ai/` symlink (migration artifact) : removed unconditionally — pure
///     Kronn-managed, no user content lives in a symlink.
///   - **Root redirector files** (`CLAUDE.md`, `AGENTS.md`, `.cursorrules`,
///     …) : NEVER deleted on cancel. User-edited content there would be
///     destroyed otherwise. Pre-fix behaviour was to wipe them blindly.
///
/// Returns `Err` only on missing project path (caller decides what to do) ;
/// individual filesystem errors are surfaced for the cancel handler to
/// report. Tests use this directly with a `tempdir` root.
pub fn cleanup_audit_files(project_path: &std::path::Path) -> Result<(), String> {
    if !project_path.exists() {
        return Err(format!(
            "Project path not found: {}",
            project_path.display()
        ));
    }

    // Check each candidate docs folder. Skip the wipe when ANY of :
    //   - the dir hosts a `.kronn.json` with finished audits
    //   - the dir hosts ANY non-empty, non-hidden file (could be
    //     hand-written content predating Kronn).
    // The combined check is intentionally pessimistic — false negatives
    // (skip a dir we could have wiped) are harmless, false positives
    // (wipe a dir we shouldn't) are catastrophic.
    let configured = crate::core::docs_location::DocsRoot::of(project_path);
    let mut folders = vec!["docs", "doc", "ai"];
    if !folders.contains(&configured.rel()) {
        folders.push(configured.rel());
    }
    for folder in folders {
        let dir = project_path.join(folder);
        if !dir.exists() || !dir.is_dir() || dir.is_symlink() {
            continue;
        }
        match classify_docs_dir_for_cancel(project_path, &dir) {
            DocsCancelAction::Preserve { reason } => {
                tracing::warn!(
                    "Audit cancel : SKIPPING wipe of {}/ — {} — preserving existing content",
                    folder,
                    reason,
                );
            }
            DocsCancelAction::Wipe => {
                std::fs::remove_dir_all(&dir)
                    .map_err(|e| format!("Failed to remove {}/: {}", folder, e))?;
                tracing::info!(
                    "Removed {}/ directory (was empty / no audit history) from {}",
                    folder,
                    project_path.display(),
                );
            }
        }
    }
    // Drop a `ai` symlink if one was left over from a migration. Symlinks
    // are 100% Kronn-managed (migration-time artifact), safe to remove
    // regardless of `docs/` content.
    let ai_link = project_path.join("ai");
    if ai_link.is_symlink() {
        let _ = std::fs::remove_file(&ai_link);
    }

    // 0.8.6 phase 4 hotfix (2026-05-22) — redirector files at the project
    // root (`CLAUDE.md`, `AGENTS.md`, `.cursorrules`, …) are NO LONGER
    // auto-deleted on cancel.
    //
    // Rationale : the original "always wipe" assumed these files are
    // 100% Kronn-templated. In practice users routinely edit them
    // (AGENTS.md is a vendor-neutral convention — any project may have
    // hand-written content) and a blind `remove_file` is the same
    // data-loss bug the docs/ fix above addresses, just at the project
    // root instead of in a subdir.
    //
    // Safe trade-off : a cancelled greenfield audit leaves the freshly-
    // installed (placeholder-filled) redirectors on disk. Cost = the
    // operator sees a stale `CLAUDE.md` they didn't ask for ; one `rm`
    // away to clean. Compared to "Kronn deleted my hand-written AGENTS.md"
    // the asymmetry is overwhelming.
    //
    // Future deeper fix (not in this hotfix) : track file creation events
    // during the audit run, only delete files demonstrably created on
    // this session. Add TD-20260522-audit-cancel-track-fs.

    Ok(())
}

/// KT-1134 — delete the validation discussion linked to `run_id`, when it
/// belongs to the project. Earlier runs' validations are never touched.
pub(crate) fn delete_run_validation_discussion(
    conn: &rusqlite::Connection,
    project_id: &str,
    run_id: &str,
) -> anyhow::Result<Option<String>> {
    let Some(run) = crate::db::audit_runs::get_by_id(conn, run_id)? else {
        return Ok(None);
    };
    let Some(disc_id) = run
        .validation_discussion_id
        .filter(|_| run.project_id == project_id)
    else {
        return Ok(None);
    };
    let owned = crate::db::discussions::get_discussion(conn, &disc_id)?
        .is_some_and(|disc| disc.project_id.as_deref() == Some(project_id));
    if !owned {
        return Ok(None);
    }
    crate::db::discussions::delete_discussion(conn, &disc_id)?;
    tracing::info!("Deleted validation discussion {disc_id} of cancelled run {run_id}");
    Ok(Some(disc_id))
}

#[cfg(any(windows, all(test, feature = "full-tests")))]
fn windows_audit_stop(pid: u32) -> std::process::Command {
    let mut stop = crate::core::cmd::taskkill_tree(pid);
    stop.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    stop
}

/// POST /api/projects/:id/cancel-audit
/// Cancel a running audit and remove ALL files created by the audit.
pub async fn cancel_audit(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<AiAuditStatus>> {
    // Look up project
    let project = match state
        .db
        .with_conn({
            let id = id.clone();
            move |conn| crate::db::projects::get_project(conn, &id)
        })
        .await
    {
        Ok(Some(p)) => p,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::ProjectMissing,
                "Project not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::ProjectReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    let project_id = project.id.clone();
    // KT-1134 — the run this cancel stops: only its own validation discussion
    // may go, never one an earlier run left for the user.
    let cancelled_run_id = state
        .db
        .with_conn({
            let pid = project_id.clone();
            move |conn| crate::db::audit_runs::running_run_id(conn, &pid)
        })
        .await
        .ok()
        .flatten();

    // 1. REQUEST cancellation and kill any running agent process. We do NOT
    //    clear the flag or the live progress here: the worker that owns the
    //    run acknowledges by finalizing it (mark_cancelled + disarm) and
    //    removing both. Clearing them here is what let a Phase-1 cancel get
    //    lost — the handler removed the flag before the worker's loop ever
    //    checked it, so the audit ran on after a "cancelled" response
    //    (Codex #10).
    {
        let Ok(mut tracker) = state.audit_tracker.lock() else {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::AuditRead,
                "Internal error: audit tracker lock poisoned",
            ));
        };
        tracker.cancelled.insert(project_id.clone());
        // An HTTP agent runs in a task, not in the process killed below.
        if let Some(cancel) = tracker.agent_cancels.remove(&project_id) {
            cancel.cancel();
        }
        if let Some(pid) = tracker.running_pids.remove(&project_id) {
            tracing::info!(
                "Killing audit agent process (PID {}) for project {}",
                pid,
                project_id
            );
            // The agent leads a group of its own (setpgid at spawn): the group
            // goes, then the process itself. By kill(2), never a `kill`
            // program (KT-2378).
            #[cfg(unix)]
            {
                crate::core::cmd::kill_group(pid);
                // SAFETY: getpid(2) only reads this process's id.
                let own = unsafe { libc::getpid() };
                if let Some(pid) = libc::pid_t::try_from(pid)
                    .ok()
                    .filter(|pid| *pid > 1 && *pid != own)
                {
                    // SAFETY: a plain signal to the agent's process.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
            // Windows has no `kill`: the tree goes as a run's own stop ends it (KT-2396).
            #[cfg(windows)]
            {
                let _ = windows_audit_stop(pid).status();
            }
        }
    }

    // Wait for the worker to acknowledge (it removes the flag once it has
    // finalized the run and stopped touching docs/). Generous timeout — a
    // cancel during Phase 1 can't land until the template install / legacy
    // migration spawn_blocking returns. On timeout we must NOT assume "no
    // live worker": a Phase 1 longer than the window is still a live worker,
    // and cleaning docs/ under it would race its writes while the removed
    // flag would let the audit run on. Refuse instead — the flag stays set
    // (a live worker will still honor it at its next check; a truly dead one
    // leaves a stale flag that the next launch clears), and the caller can
    // retry the cancel.
    let acked = wait_for_cancel_ack(
        &state.audit_tracker,
        &project_id,
        std::time::Duration::from_secs(15),
    )
    .await;
    if !acked {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::AuditCancelPending,
            "Cancel requested but not acknowledged by the audit worker yet \
             (a long install phase can delay it). The cancellation stays \
             pending — retry in a moment to complete the cleanup.",
        ));
    }

    let lease =
        match crate::api::audit::docs_write::DocsWriteLease::acquire(&state, &project_id).await {
            Ok(lease) => lease,
            Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::AuditBusy, error)),
        };
    // 2. Delete audit-created files — DATA-LOSS GUARDS via
    // `should_preserve_docs_folder()`.
    //
    // 0.8.6 phase 4 hotfix (2026-05-22) — CRITICAL DATA-LOSS BUG :
    // pre-fix, this handler did `remove_dir_all(docs/)` unconditionally
    // on every cancel. A user who re-launched an audit on a project
    // that ALREADY had legitimate audited (or hand-written) docs/
    // content would lose ALL of it on cancel. Reported live by user
    // 2026-05-22.
    //
    // New behaviour : NEVER wipe docs/ when there is prior content.
    // We detect prior content via two paths :
    //
    //   1. `.kronn.json.audits` non-empty → at least one finished
    //      audit, the directory holds legitimate audited content.
    //   2. No `.kronn.json` but the directory still has files →
    //      hand-written docs that pre-date Kronn audits. Equally
    //      sacred.
    //
    // Only when the directory is provably empty (or missing) do we
    // proceed with the legacy clean-slate logic — and even then we
    // only touch directories that the audit demonstrably populated
    // on this session.
    //
    // Redirector files (CLAUDE.md, .cursorrules, ...) are always safe
    // to remove since their content is 100% kronn-templated and
    // overwritten on every audit run anyway. The operator never edits
    // them by hand.
    let project_path_str = project.path.clone();
    let cleanup_result = lease
        .blocking(move || -> Result<(), String> {
            let project_path = scanner::resolve_host_path(&project_path_str);
            cleanup_audit_files(&project_path)
        })
        .await
        .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    if let Err(e) = cleanup_result {
        // Clear cancellation flag before returning error
        if let Ok(mut tracker) = state.audit_tracker.lock() {
            tracker.cancelled.remove(&project_id);
        }
        return Json(ApiResponse::err_coded(ApiErrorCode::AuditCancelFiles, e));
    }

    // 3. Delete the cancelled run's own validation discussion, if it has one.
    if let Some(run_id) = cancelled_run_id {
        let pid = project_id.clone();
        if let Err(e) = state
            .db
            .with_conn(move |conn| delete_run_validation_discussion(conn, &pid, &run_id))
            .await
        {
            tracing::error!("Failed to delete the cancelled run's validation discussion: {e}");
        }
    }

    // 4. Defensive flag clear. The worker (or the timeout branch above)
    //    already removed it on ack; this only matters if the worker never
    //    ran. Also clear stale progress so an orphaned entry can't linger.
    if let Ok(mut tracker) = state.audit_tracker.lock() {
        tracker.cancelled.remove(&project_id);
        tracker.clear_progress(&project_id);
    }

    // Return updated status (should be NoTemplate now)
    let status = scanner::detect_audit_status(&project.path);
    Json(ApiResponse::ok(status))
}

// ─── 0.8.2 helpers for `audit_runs` completion ─────────────────────────

#[derive(Debug, Default, Clone, Copy)]
pub struct SeverityCounts {
    pub critical: u32,
    pub high: u32,
    pub medium: u32,
    pub low: u32,
}

/// What changed in the sources between the run a resume continues and now,
/// `None` when nothing did or when the earlier run recorded nothing to compare.
pub(crate) fn resume_drift_message(
    previous: &AuditRun,
    head: Option<&str>,
    fingerprint: Option<&str>,
) -> Option<String> {
    let moved_fingerprint = matches!(
        (previous.source_fingerprint.as_deref(), fingerprint),
        (Some(before), Some(now)) if before != now
    );
    let moved_head = matches!(
        (previous.head_sha.as_deref(), head),
        (Some(before), Some(now)) if before != now
    );
    if !moved_fingerprint && !moved_head {
        return None;
    }
    let short = |sha: Option<&str>| sha.map(|s| s.chars().take(10).collect::<String>());
    let head_note = match (short(previous.head_sha.as_deref()), short(head)) {
        (Some(before), Some(now)) if before != now => format!(" (HEAD {before} → {now})"),
        _ => String::new(),
    };
    Some(format!(
        "The sources changed since run {} that this audit resumes{head_note}: the steps it inherits describe the earlier sources.",
        previous.id
    ))
}

/// Scan every sheet of the tech-debt directory that is active debt (the
/// same rule as the project badge: rejected and accepted sheets and
/// `_`-prefixed reports are skipped) and tally findings by severity.
///
/// The severity is matched from the line shape:
///   `- **Severity**: Critical | High | Medium | Low`
/// We accept variations in casing/spacing but only on the canonical
/// four values — anything else (e.g. an agent-emitted `Severe`) doesn't
/// count. Better to under-count than mis-categorize.
pub fn count_td_severities(td_dir: &std::path::Path) -> SeverityCounts {
    let mut counts = SeverityCounts::default();
    let Ok(entries) = std::fs::read_dir(td_dir) else {
        return counts;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(id) = crate::core::td_index::counted_sheet_stem(name) else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if !crate::core::td_index::content_is_active(id, &content) {
            continue;
        }
        // Pick the FIRST Severity line — multiple lines in the same
        // file would be a malformed TD anyway.
        let Some(sev_line) = content.lines().find(|l| {
            let lc = l.to_ascii_lowercase();
            lc.contains("**severity**:") || lc.starts_with("severity:")
        }) else {
            continue;
        };
        let sev = sev_line
            .split(':')
            .nth(1)
            .map(|s| s.trim().trim_start_matches('*').trim().to_ascii_lowercase())
            .unwrap_or_default();
        match sev.as_str() {
            s if s.starts_with("critical") => counts.critical += 1,
            s if s.starts_with("high") => counts.high += 1,
            s if s.starts_with("medium") => counts.medium += 1,
            s if s.starts_with("low") => counts.low += 1,
            _ => {} // unknown — skip silently
        }
    }
    counts
}

/// Reconciliation counters fed into `audit_runs`:
///   - `td_resolved_since_last` = TDs that existed before and were
///     deleted or whose source signature is gone (we approximate with
///     "file gone" — the full classification lives in the reconciliation
///     module and may bucket some Unchanged-with-signature-gone as
///     Fixed too, but the cheap proxy is good enough for the badge).
///   - `td_new_since_last` = TD files that exist now but weren't in
///     the pre-audit snapshot.
///   - `td_carried_over` = TDs present in both (Unchanged or Updated).
pub(crate) fn compute_reconciliation_counts(
    snapshot: &[super::reconciliation::TdSnapshot],
    td_dir: &std::path::Path,
) -> (u32, u32, u32) {
    use std::collections::HashSet;
    let snap_ids: HashSet<&str> = snapshot.iter().map(|s| s.id.as_str()).collect();

    let mut current_ids: HashSet<String> = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(td_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".md")
                || name.starts_with('_')
                || matches!(name, "README.md" | "TEMPLATE.md" | "_template.md")
            {
                continue;
            }
            current_ids.insert(name.trim_end_matches(".md").to_string());
        }
    }

    let resolved = snap_ids
        .iter()
        .filter(|id| !current_ids.contains(**id))
        .count() as u32;
    let new = current_ids
        .iter()
        .filter(|id| !snap_ids.contains(id.as_str()))
        .count() as u32;
    let carried = current_ids
        .iter()
        .filter(|id| snap_ids.contains(id.as_str()))
        .count() as u32;
    (resolved, new, carried)
}

/// Bucket a TD into a specialized audit kind based on (1) an explicit
/// `**Category**: <kind>` line in the file body (written by S2.D3-D4
/// specialized audits) and (2) heuristic slug-matching on the filename
/// as a fallback for TDs produced by the Full audit (which doesn't
/// write a Category line).
///
/// Returns `None` when nothing matches — those TDs don't drive
/// progressive-disclosure recommendations.
pub(crate) fn classify_td_cluster(filename: &str, body: &str) -> Option<&'static str> {
    // 1) Explicit category line wins. Format: `- **Category**: docker`
    let lower_body = body.to_ascii_lowercase();
    for line in lower_body.lines() {
        let trimmed = line.trim().trim_start_matches('-').trim();
        if let Some(rest) = trimmed.strip_prefix("**category**:") {
            let cat = rest.trim().to_string();
            return match cat.as_str() {
                "docker" => Some("Docker"),
                "security" => Some("Security"),
                "performance" => Some("Performance"),
                "accessibility" => Some("Accessibility"),
                "database" => Some("Database"),
                "api" => Some("ApiDesign"),
                _ => None,
            };
        }
    }
    // 2) Slug heuristics on the filename (post `TD-YYYYMMDD-`).
    let slug = filename.to_ascii_lowercase();
    let m = |needles: &[&str]| needles.iter().any(|n| slug.contains(n));
    // Note: "compose-" (hyphen suffix) on purpose — bare "compose" would
    // false-match "composer-install-no-checksum" (a supply-chain finding
    // that happens to live in a Dockerfile but isn't a Docker-class TD).
    if m(&["docker", "dockerfile", "compose-", "image-tag", "layer"]) {
        return Some("Docker");
    }
    // Pull "composer-install" / "supply-chain" / "unverified-download"
    // into Security since the impact (silently swapping the installer
    // binary) is a supply-chain risk, not an image-config issue.
    if m(&["composer-install", "supply-chain", "unverified-download"]) {
        return Some("Security");
    }
    if m(&[
        "secret",
        "credential",
        "auth",
        "csrf",
        "xss",
        "sql-injection",
        "cors",
        "csp",
        "jwt",
        "rce",
        "host-key",
        "strict-host",
        "apikey",
        "api-key",
        "hardcoded-key",
        "leaked-key",
    ]) {
        return Some("Security");
    }
    if m(&[
        "perf",
        "n-plus-one",
        "n+1",
        "missing-index",
        "cache-",
        "bundle-size",
        "slow-query",
        "memory-leak",
    ]) {
        return Some("Performance");
    }
    if m(&[
        "a11y",
        "accessibility",
        "aria",
        "contrast",
        "keyboard",
        "alt-attr",
        "missing-alt",
        "wcag",
    ]) {
        return Some("Accessibility");
    }
    if m(&["migration", "schema", "orm", "foreign-key", "missing-fk"]) {
        return Some("Database");
    }
    if m(&[
        "api-design",
        "openapi",
        "swagger",
        "endpoint-shape",
        "rest-",
        "pagination",
    ]) {
        return Some("ApiDesign");
    }
    None
}

/// Threshold above which a cluster of TDs in the same dimension
/// triggers a progressive-disclosure recommendation card on the
/// project dashboard. 3 is the minimum that signals \"pattern\" vs
/// \"one-off\" (a single docker finding doesn't justify launching a
/// focused Docker audit; three or more does).
pub const CLUSTER_RECOMMENDATION_THRESHOLD: u32 = 3;

/// Scan the TD directory and return per-kind cluster recommendations
/// for the audit_runs row. The JSON shape is `[{\"kind\":..., \"reason\":..., \"cluster_size\":N}]`
/// matching the `AuditRecommendation` struct in `models/projects.rs`.
pub(crate) fn compute_cluster_recommendations(
    td_dir: &std::path::Path,
) -> Vec<crate::models::AuditRecommendation> {
    use std::collections::HashMap;
    let mut counts: HashMap<&'static str, u32> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(td_dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".md")
            || name.starts_with('_')
            || matches!(name, "README.md" | "TEMPLATE.md" | "_template.md")
        {
            continue;
        }
        let body = std::fs::read_to_string(&path).unwrap_or_default();
        if let Some(kind) = classify_td_cluster(name, &body) {
            *counts.entry(kind).or_insert(0) += 1;
        }
    }
    let mut recs: Vec<crate::models::AuditRecommendation> = counts
        .into_iter()
        .filter(|(_, n)| *n >= CLUSTER_RECOMMENDATION_THRESHOLD)
        .map(|(kind, n)| crate::models::AuditRecommendation {
            kind: kind.to_string(),
            reason: format!(
                "{} {}-related findings detected — a focused audit will catch siblings the Full pass missed.",
                n, kind.to_lowercase()
            ),
            // u32 → u8 safe: clusters that big are absurd; saturate to 255.
            cluster_size: n.min(u8::MAX as u32) as u8,
        })
        .collect();
    // Stable order: largest cluster first so the UI surfaces the most
    // impactful recommendation at the top of the card.
    recs.sort_by(|a, b| {
        b.cluster_size
            .cmp(&a.cluster_size)
            .then_with(|| a.kind.cmp(&b.kind))
    });
    recs
}

/// Writes the reconciliation report of a full audit (KT-1595): through the
/// rooted primitive under the project, because it lands in `tech-debt/` right
/// after the agents ran, in a folder a leftover process may have swapped for a
/// link. A link at the report name or in a parent is replaced or refused,
/// never written through.
/// The reconciliation report of a complete full audit: `(report path, text,
/// candidates, updated)`. Every file it reads — the indices the run wrote, the
/// pre-audit sheets, the source a pointer names — is read AFTER the agents ran,
/// through the project's directory fds (KT-1595): a link at one of them, or in
/// a parent, is an ERROR (no report, the audit carries on), never a read of an
/// outside file.
fn build_reconciliation(
    project_path: &std::path::Path,
    index_files: &[String],
    snapshot: Vec<super::reconciliation::TdSnapshot>,
) -> Result<(std::path::PathBuf, String, usize, usize), String> {
    use super::reconciliation::{
        check_signature_in_source, classify, compute_delta_with_index, parse_index_td_ids,
        read_text_strict, render_report, DeltaKind,
    };
    // Index-aware delta (fix 2026-06-03): a prior whose id is still
    // listed in a freshly-written index is `Carried` (re-emitted),
    // NOT a `Missed` candidate. Without this, Step 8's anti-repetition
    // (keep correct detail files verbatim) made every re-listed prior
    // look "missed".
    let mut still_listed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for file in index_files {
        if let Some(content) = read_text_strict(project_path, &project_path.join(file))? {
            still_listed.extend(parse_index_td_ids(&content));
        }
    }
    // Rejected findings and accepted trade-offs leave the index on
    // purpose: they are not reconciliation candidates.
    let mut kept = Vec::with_capacity(snapshot.len());
    for snap in snapshot {
        let settled = read_text_strict(project_path, &snap.path)?
            .and_then(|c| crate::core::audit_validation::td_decision(&c))
            .is_some_and(|decision| decision.leaves_index());
        if !settled {
            kept.push(snap);
        }
    }
    let deltas = compute_delta_with_index(&kept, &still_listed);
    let entries = classify(&deltas, Utc::now(), 90, |snap| {
        check_signature_in_source(snap, project_path)
    });
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let report = render_report(&entries, &today, "Full");
    let report_path = crate::core::docs_location::DocsRoot::of(project_path)
        .file(project_path, "tech-debt")
        .join(format!("_reconciliation-{}.md", today));
    // Re-emitted priors (Updated refreshed OR Carried re-listed) are
    // healthy, not candidates.
    let candidates = entries
        .iter()
        .filter(|e| !matches!(e.delta, DeltaKind::Updated | DeltaKind::Carried))
        .count();
    let updated = entries.len() - candidates;
    Ok((report_path, report, candidates, updated))
}

fn write_reconciliation_report(
    project_path: &std::path::Path,
    report_path: &std::path::Path,
    report: &str,
) -> Result<(), String> {
    crate::core::fs_guard::guarded_replace(project_path, report_path, report.as_bytes())
}

/// The reconciliation report is written by the audit pipeline itself, so these
/// tests are not behind `full-tests`: they are the caller-level swap guarantee.
#[cfg(all(test, unix))] // creates symlinks through std::os::unix
mod reconciliation_report_tests {
    use super::write_reconciliation_report;
    use crate::core::fs_guard::swap_probe;

    const REPORT: &str = "# Reconciliation\n";

    fn project() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("docs/tech-debt")).unwrap();
        (tmp, root)
    }

    #[test]
    fn a_tech_debt_folder_swapped_before_the_report_write_never_receives_it() {
        let (_tmp, root) = project();
        let external = tempfile::tempdir().unwrap();
        let report = root.join("docs/tech-debt/_reconciliation-2026-11-13.md");
        swap_probe::arm(&root.join("docs/tech-debt"), external.path());

        let outcome = write_reconciliation_report(&root, &report, REPORT);

        assert!(swap_probe::fired(), "the swap really happened");
        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(std::fs::read_dir(external.path()).unwrap().count(), 0);
        // The write went to the folder it held (moved, still in the project).
        let held = root.join("docs/tech-debt.moved/_reconciliation-2026-11-13.md");
        assert_eq!(std::fs::read_to_string(held).unwrap(), REPORT);
    }

    #[test]
    fn a_link_at_the_report_name_is_refused_not_written_through() {
        let (_tmp, root) = project();
        let external = tempfile::tempdir().unwrap();
        let victim = external.path().join("victim.md");
        std::fs::write(&victim, "victim").unwrap();
        let report = root.join("docs/tech-debt/_reconciliation-2026-11-13.md");
        std::os::unix::fs::symlink(&victim, &report).unwrap();

        let outcome = write_reconciliation_report(&root, &report, REPORT);

        assert!(outcome.is_err(), "{outcome:?}");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim");
    }

    #[test]
    fn a_tech_debt_folder_that_is_a_link_is_refused() {
        let (_tmp, root) = project();
        let external = tempfile::tempdir().unwrap();
        std::fs::remove_dir_all(root.join("docs/tech-debt")).unwrap();
        std::os::unix::fs::symlink(external.path(), root.join("docs/tech-debt")).unwrap();
        let report = root.join("docs/tech-debt/_reconciliation-2026-11-13.md");

        assert!(write_reconciliation_report(&root, &report, REPORT).is_err());
        assert_eq!(std::fs::read_dir(external.path()).unwrap().count(), 0);
    }

    // KT-1595 (N4): the reconciliation READS the indices, the pre-audit sheets
    // and the sources after the agents ran: a link is an error, never a read.
    use super::super::reconciliation::TdSnapshot;
    use super::build_reconciliation;

    fn snapshot_of(root: &std::path::Path, id: &str) -> TdSnapshot {
        TdSnapshot {
            path: root.join(format!("docs/tech-debt/{id}.md")),
            id: id.to_string(),
            content_hash: "h".into(),
            mtime: chrono::Utc::now(),
        }
    }

    #[test]
    fn an_index_that_is_a_link_stops_the_reconciliation() {
        let (_tmp, root) = project();
        let external = tempfile::tempdir().unwrap();
        std::fs::write(external.path().join("index.md"), "| TD-1-x | outside |\n").unwrap();
        std::os::unix::fs::symlink(
            external.path().join("index.md"),
            root.join("docs/inconsistencies-security.md"),
        )
        .unwrap();

        let built = build_reconciliation(
            &root,
            &["docs/inconsistencies-security.md".to_string()],
            Vec::new(),
        );

        assert!(built.is_err(), "{built:?}");
    }

    #[test]
    fn a_pre_audit_sheet_that_is_a_link_stops_the_reconciliation() {
        let (_tmp, root) = project();
        let external = tempfile::tempdir().unwrap();
        std::fs::write(external.path().join("sheet.md"), "# outside\n").unwrap();
        std::os::unix::fs::symlink(
            external.path().join("sheet.md"),
            root.join("docs/tech-debt/TD-1-x.md"),
        )
        .unwrap();

        let built = build_reconciliation(&root, &[], vec![snapshot_of(&root, "TD-1-x")]);

        assert!(built.is_err(), "{built:?}");
    }

    #[test]
    fn an_index_read_after_a_swap_of_docs_is_the_folder_that_was_held() {
        use crate::core::fs_guard::swap_probe;
        let (_tmp, root) = project();
        std::fs::write(
            root.join("docs/inconsistencies-security.md"),
            "| ID | Problem |\n|---|---|\n| TD-1-x | real |\n",
        )
        .unwrap();
        let external = tempfile::tempdir().unwrap();
        std::fs::write(
            external.path().join("inconsistencies-security.md"),
            "| TD-9-outside | OUTSIDE |\n",
        )
        .unwrap();
        swap_probe::arm(&root.join("docs"), external.path());

        let built = build_reconciliation(
            &root,
            &["docs/inconsistencies-security.md".to_string()],
            Vec::new(),
        );

        assert!(swap_probe::fired(), "the swap really happened");
        // The read held the real folder; the rest of the pass finds `docs` a
        // link and refuses or reads nothing — never the outside index.
        if let Ok((_, report, _, _)) = built {
            assert!(!report.contains("TD-9-outside"), "{report}");
        }
        assert_eq!(std::fs::read_dir(external.path()).unwrap().count(), 1);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod drop_guard_tests {
    use super::AuditDropGuard;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn abandoned_run_is_finalized_as_interrupted() {
        // Only an internal pipeline failure can reach the armed guard.
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        {
            let db = db.clone();
            db.with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('p1', 'P', '/tmp', ?1, ?1)",
                    rusqlite::params![now],
                )?;
                crate::db::audit_runs::insert_running(
                    conn,
                    "r-drop",
                    "p1",
                    "Full",
                    "ClaudeCode",
                    chrono::Utc::now(),
                )
            })
            .await
            .unwrap();
        }
        let tracker = std::sync::Arc::new(std::sync::Mutex::new(crate::AuditTracker::default()));
        if let Ok(mut t) = tracker.lock() {
            t.start_progress("p1", 9, "full_audit");
        }

        {
            let _guard = AuditDropGuard::new(
                db.clone(),
                tracker.clone(),
                Some("r-drop".into()),
                "p1".into(),
            );
            // dropped ARMED — simulates the generator being cancelled
        }
        let rows = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let rows = db
                    .with_conn(|conn| crate::db::audit_runs::list_recent(conn, "p1", 1))
                    .await
                    .unwrap();
                if rows.first().map(|r| r.status.as_str()) == Some("Interrupted") {
                    break rows;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("drop-guard finalize timed out");
        assert_eq!(rows[0].status, "Interrupted");
        assert!(rows[0]
            .report_path
            .as_deref()
            .unwrap_or("")
            .contains("audit pipeline dropped before completion"));
        assert!(
            tracker.lock().unwrap().progress.is_empty(),
            "tracker entry must be cleared"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn disarmed_guard_touches_nothing() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        {
            let db = db.clone();
            db.with_conn(|conn| {
                let now = chrono::Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('p1', 'P', '/tmp', ?1, ?1)",
                    rusqlite::params![now],
                )?;
                crate::db::audit_runs::insert_running(
                    conn,
                    "r-ok",
                    "p1",
                    "Full",
                    "ClaudeCode",
                    chrono::Utc::now(),
                )
            })
            .await
            .unwrap();
        }
        let tracker = std::sync::Arc::new(std::sync::Mutex::new(crate::AuditTracker::default()));
        {
            let mut guard = AuditDropGuard::new(
                db.clone(),
                tracker.clone(),
                Some("r-ok".into()),
                "p1".into(),
            );
            guard.disarm();
        }
        // No async work is spawned when the guard is disarmed; no waiting needed.
        let rows = db
            .with_conn(|conn| crate::db::audit_runs::list_recent(conn, "p1", 1))
            .await
            .unwrap();
        assert_eq!(
            rows[0].status, "Running",
            "a disarmed guard must not finalize anything"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guard_releases_the_lease_on_drop_even_when_disarmed() {
        // The lease must be freed however the run ends — a normal (disarmed)
        // end just as much as an abandonment — or the project wedges: every
        // future launch would hit "already running".
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let tracker = std::sync::Arc::new(std::sync::Mutex::new(crate::AuditTracker::default()));
        assert!(tracker.lock().unwrap().try_acquire_lease("p1"));
        {
            let mut guard = AuditDropGuard::new(db.clone(), tracker.clone(), None, "p1".into());
            guard.hold_lease();
            guard.disarm(); // normal ending
        }
        assert!(
            !tracker.lock().unwrap().leased.contains("p1"),
            "lease must be released on drop after a normal (disarmed) end"
        );
        // And the project is immediately re-acquirable.
        assert!(tracker.lock().unwrap().try_acquire_lease("p1"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn guard_without_lease_leaves_the_set_untouched() {
        // A guard that never took the lease (e.g. the drop-guard tests) must
        // not remove someone else's lease on drop.
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let tracker = std::sync::Arc::new(std::sync::Mutex::new(crate::AuditTracker::default()));
        tracker.lock().unwrap().try_acquire_lease("p1");
        {
            let mut guard = AuditDropGuard::new(db.clone(), tracker.clone(), None, "p1".into());
            guard.disarm(); // never called hold_lease
        }
        assert!(
            tracker.lock().unwrap().leased.contains("p1"),
            "a guard that doesn't own the lease must not release it"
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod finalization_decision_tests {
    use super::{should_optimize_documents, should_write_full_baseline};
    use crate::models::AuditKind;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn validation_discussion_exists_iff_run_completed() {
        // #6 evolved (Codex): the invariant is STRUCTURAL — the validation
        // discussion and the Completed status commit in ONE transaction, so
        // a failure on either side rolls back both. This exercises the exact
        // tx shape the pipeline uses, with `complete` failing (unknown run
        // row → 0-row update → error) — the discussion must vanish with it.
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let outcome = db.with_conn(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at)
                 VALUES ('d-atomic', 'Validation audit AI', 'ClaudeCode', 'fr', datetime('now'), datetime('now'))",
                [],
            )?;
            crate::db::audit_runs::complete(
                &tx, "run-that-does-not-exist", chrono::Utc::now(), "Completed",
                0, 0, 0, 0, 0, 0, 0, 100, None, None,
            )?;
            tx.commit()?;
            Ok(())
        }).await;
        assert!(
            outcome.is_err(),
            "complete on a missing row must fail the tx"
        );
        let orphan = db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM discussions WHERE id = 'd-atomic'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(
            orphan, 0,
            "the discussion must roll back with the failed terminal write"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_transaction_persists_status_discussion_and_link_together() {
        // Happy path of the exact tx shape the pipeline uses: Completed +
        // validation discussion + durable 076 link land in ONE commit.
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        db.with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p1', 'P', '/tmp', ?1, ?1)",
                rusqlite::params![now],
            )?;
            crate::db::audit_runs::insert_running(
                conn, "run-tx", "p1", "Full", "ClaudeCode", chrono::Utc::now(),
            )?;
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at)
                 VALUES ('d-tx', 'p1', 'Validation audit AI', 'ClaudeCode', 'fr', datetime('now'), datetime('now'))",
                [],
            )?;
            crate::db::audit_runs::complete(
                &tx, "run-tx", chrono::Utc::now(), "Completed",
                0, 0, 0, 0, 0, 0, 0, 100, None, None,
            )?;
            crate::db::audit_runs::set_validation_discussion(&tx, "run-tx", "d-tx")?;
            tx.commit()?;
            Ok(())
        }).await.unwrap();
        let run = db
            .with_conn(|conn| Ok(crate::db::audit_runs::get_by_id(conn, "run-tx")?.unwrap()))
            .await
            .unwrap();
        assert_eq!(run.status, "Completed");
        assert_eq!(
            run.validation_discussion_id.as_deref(),
            Some("d-tx"),
            "the durable link must land in the same commit as Completed"
        );
    }

    #[test]
    fn only_full_owns_the_drift_baseline() {
        // #4 — a standalone specialized audit must never rewrite the 9
        // foundation-doc checksums (false-freshness). Only Full does.
        assert!(should_write_full_baseline(AuditKind::Full));
        for k in [
            AuditKind::Security,
            AuditKind::Docker,
            AuditKind::Performance,
            AuditKind::Accessibility,
            AuditKind::Rgaa,
            AuditKind::Database,
            AuditKind::ApiDesign,
            AuditKind::CodeQuality,
            AuditKind::Drift,
            AuditKind::Custom,
        ] {
            assert!(
                !should_write_full_baseline(k),
                "{k:?} must not touch the Full baseline"
            );
        }
    }

    #[test]
    fn only_full_runs_documentary_optimization() {
        assert!(should_optimize_documents(AuditKind::Full));
        for kind in [
            AuditKind::Security,
            AuditKind::Docker,
            AuditKind::Performance,
            AuditKind::Accessibility,
            AuditKind::Rgaa,
            AuditKind::Database,
            AuditKind::ApiDesign,
            AuditKind::CodeQuality,
            AuditKind::Drift,
            AuditKind::Custom,
        ] {
            assert!(!should_optimize_documents(kind), "{kind:?}");
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod cancel_ack_tests {
    use super::wait_for_cancel_ack;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn cancelling_an_audit_on_windows_uses_the_shared_tree_stop() {
        // Inspect the command without ever sending a signal to a real PID.
        let stop = super::windows_audit_stop(7519);
        let shared = crate::core::cmd::taskkill_tree(7519);
        assert_eq!(stop.get_program(), shared.get_program());
        assert!(stop.get_args().eq(shared.get_args()));
        assert_eq!(
            stop.get_args().collect::<Vec<_>>(),
            ["/PID", "7519", "/T", "/F"]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn returns_true_when_worker_acknowledges() {
        // The handler must WAIT for the worker to stop before cleaning up.
        let tracker = Arc::new(Mutex::new(crate::AuditTracker::default()));
        tracker.lock().unwrap().cancelled.insert("p1".into());
        // Simulated worker: acks (removes the flag) after a short delay,
        // like a real one finishing Phase 1 then hitting the cancel check.
        let t2 = tracker.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            t2.lock().unwrap().cancelled.remove("p1");
        });
        let acked = wait_for_cancel_ack(&tracker, "p1", Duration::from_secs(2)).await;
        assert!(acked, "must observe the worker's ack");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timeout_returns_false_and_leaves_the_pending_flag_intact() {
        // A timeout proves NOTHING about the worker (a >window Phase 1 is a
        // live worker): the wait reports it and touches nothing — the handler
        // REFUSES the cancel on this signal (no cleanup, flag stays pending
        // so a live worker still honors it; the caller retries).
        let tracker = Arc::new(Mutex::new(crate::AuditTracker::default()));
        tracker.lock().unwrap().cancelled.insert("p1".into());
        let acked = wait_for_cancel_ack(&tracker, "p1", Duration::from_millis(150)).await;
        assert!(!acked, "must time out when nothing acknowledges");
        assert!(
            tracker.lock().unwrap().cancelled.contains("p1"),
            "wait must not remove the flag itself — the caller refuses, never cleans up"
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod resume_resolution_tests {
    use super::{already_succeeded_step_indices, resolve_resume_row};
    use crate::models::{AuditKind, AuditRun, AuditRunStep};

    fn run(kind: &str, status: &str, project_id: &str, step: u32) -> AuditRun {
        serde_json::from_value(serde_json::json!({
            "id": "r1", "project_id": project_id, "kind": kind,
            "agent_type": "ClaudeCode", "started_at": "2026-07-20T00:00:00Z",
            "status": status, "last_completed_step": step,
        }))
        .unwrap()
    }

    fn request(
        agent: &str,
        tier: Option<&str>,
        connection: Option<&str>,
    ) -> crate::models::LaunchAuditRequest {
        serde_json::from_value(serde_json::json!({
            "agent": agent, "tier": tier, "connection_id": connection,
            "resume_run_id": "r1",
        }))
        .unwrap()
    }

    #[test]
    fn a_resume_without_a_tier_keeps_the_tier_of_the_run_it_continues() {
        use crate::models::ModelTier;
        let mut economy = run("Full", "Interrupted", "p1", 4);
        economy.tier = Some("economy".into());
        let req = request("ClaudeCode", None, None);
        assert_eq!(
            super::launch_footing(&req, Some(&economy)).0,
            ModelTier::Economy
        );
        // The historical default only when nothing is recorded or there is no run.
        let legacy = run("Full", "Interrupted", "p1", 4);
        assert_eq!(
            super::launch_footing(&req, Some(&legacy)).0,
            ModelTier::Reasoning
        );
        assert_eq!(super::launch_footing(&req, None).0, ModelTier::Reasoning);
    }

    #[test]
    fn a_tier_named_by_the_human_wins_over_the_run_s() {
        use crate::models::ModelTier;
        let mut economy = run("Full", "Interrupted", "p1", 4);
        economy.tier = Some("economy".into());
        let req = request("ClaudeCode", Some("reasoning"), None);
        assert_eq!(
            super::launch_footing(&req, Some(&economy)).0,
            ModelTier::Reasoning
        );
    }

    #[test]
    fn a_resume_keeps_the_connection_of_its_agent_only() {
        let mut http = run("Full", "Interrupted", "p1", 4);
        http.agent_type = "LiteLlm".into();
        http.connection_id = Some("conn-a".into());
        let same = request("LiteLlm", None, None);
        assert_eq!(
            super::launch_footing(&same, Some(&http)).1.as_deref(),
            Some("conn-a")
        );
        // Another agent, or another connection named by the human, is not overridden.
        let other_agent = request("ClaudeCode", None, None);
        assert_eq!(super::launch_footing(&other_agent, Some(&http)).1, None);
        let other_conn = request("LiteLlm", None, Some("conn-b"));
        assert_eq!(
            super::launch_footing(&other_conn, Some(&http)).1.as_deref(),
            Some("conn-b")
        );
    }

    #[test]
    fn a_resume_keeps_the_exact_model_only_when_it_names_nothing_of_its_own() {
        let mut http = run("Full", "Interrupted", "p1", 4);
        http.agent_type = "LiteLlm".into();
        http.connection_id = Some("conn-a".into());
        http.requested_model = Some("lab/exact".into());
        let model = |req: &crate::models::LaunchAuditRequest| super::launch_model(req, Some(&http));
        let kept = Ok(Some("lab/exact".to_string()));
        assert_eq!(model(&request("LiteLlm", None, None)), kept);
        assert_eq!(model(&request("LiteLlm", None, Some("conn-a"))), kept);
        for other in [
            request("LiteLlm", Some("economy"), None),
            request("LiteLlm", None, Some("conn-b")),
            request("ClaudeCode", None, None),
        ] {
            assert_eq!(model(&other), Ok(None));
        }
        let mut named = request("LiteLlm", Some("economy"), None);
        named.model = Some(" lab/other ".into());
        assert_eq!(model(&named), Ok(Some("lab/other".into())));
        named.model = Some("-c".into());
        assert!(model(&named).is_err());
    }

    #[test]
    fn a_connection_echoed_from_the_run_counts_as_the_run_s_own() {
        let mut http = run("Full", "Interrupted", "p1", 4);
        http.agent_type = "LiteLlm".into();
        http.connection_id = Some("conn-a".into());
        let echoed = request("LiteLlm", None, Some("conn-a"));
        assert_eq!(
            super::launch_footing(&echoed, Some(&http)),
            (
                crate::models::ModelTier::Reasoning,
                Some("conn-a".into()),
                true
            )
        );
        // A different connection named by the human stays theirs (validated, not replaced).
        let other = request("LiteLlm", None, Some("conn-b"));
        assert!(!super::launch_footing(&other, Some(&http)).2);
        // The same id on another agent is not the run's choice either.
        let other_agent = request("ClaudeCode", None, Some("conn-a"));
        assert!(!super::launch_footing(&other_agent, Some(&http)).2);
    }

    #[test]
    fn a_resume_reports_sources_that_moved_since_the_run_it_continues() {
        let mut previous = run("Full", "Interrupted", "p1", 4);
        assert_eq!(
            super::resume_drift_message(&previous, Some("a"), Some("f")),
            None,
            "nothing recorded"
        );
        previous.head_sha = Some("1111111111aaaa".into());
        previous.source_fingerprint = Some("fp-1".into());
        assert_eq!(
            super::resume_drift_message(&previous, Some("1111111111aaaa"), Some("fp-1")),
            None
        );
        let moved =
            super::resume_drift_message(&previous, Some("2222222222bbbb"), Some("fp-2")).unwrap();
        assert!(moved.contains("r1"), "{moved}");
        assert!(moved.contains("1111111111 → 2222222222"), "{moved}");
        // Uncommitted edits: same HEAD, different fingerprint.
        let dirty =
            super::resume_drift_message(&previous, Some("1111111111aaaa"), Some("fp-2")).unwrap();
        assert!(!dirty.contains("HEAD"), "{dirty}");
    }

    #[test]
    fn interrupted_row_yields_its_own_kind_and_checkpoint() {
        // #1/#3 — kind + checkpoint come from the row, never the client.
        let r = run("Full", "Interrupted", "p1", 12);
        assert_eq!(
            resolve_resume_row("r1", Some(&r), "p1"),
            Ok((AuditKind::Full, 12))
        );
        let r = run("Security", "Interrupted", "p1", 0);
        assert_eq!(
            resolve_resume_row("r1", Some(&r), "p1"),
            Ok((AuditKind::Security, 0))
        );
    }

    #[test]
    fn missing_row_is_a_hard_error_not_a_fresh_run() {
        // A silent fresh run would discard the work the user asked to resume.
        assert!(resolve_resume_row("r1", None, "p1").is_err());
    }

    #[test]
    fn cross_project_row_is_rejected() {
        // #3 — a run id from another project must never launch here.
        let r = run("Full", "Interrupted", "other", 5);
        let err = resolve_resume_row("r1", Some(&r), "p1").unwrap_err();
        assert!(err.contains("another project"), "{err}");
    }

    #[test]
    fn non_interrupted_row_is_rejected() {
        // Only Interrupted runs are resumable; a Completed/Running/Cancelled
        // row must not be re-driven (would double-run or skip everything).
        for status in ["Completed", "Running", "Cancelled", "Failed"] {
            let r = run("Full", status, "p1", 9);
            let err = resolve_resume_row("r1", Some(&r), "p1").unwrap_err();
            assert!(err.contains("not resumable"), "{status}: {err}");
        }
    }

    #[test]
    fn unknown_kind_label_is_rejected_never_defaulted_to_full() {
        // A corrupt/legacy label must fail loudly, never silently run Full
        // (which would execute the wrong, heavier pipeline on resume).
        let r = run("Nonsense", "Interrupted", "p1", 3);
        let err = resolve_resume_row("r1", Some(&r), "p1").unwrap_err();
        assert!(err.contains("unknown kind"), "{err}");
    }

    /// A FINISHED step row (`ended_at` set, as `finalize_audit_step` does).
    fn step(index: u32, cli_success: bool) -> AuditRunStep {
        serde_json::from_value(serde_json::json!({
            "audit_run_id": "r1", "step_index": index, "file_label": "x",
            "started_at": "2026-07-20T00:00:00Z", "ended_at": "2026-07-20T00:00:05Z",
            "cli_success": cli_success,
        }))
        .unwrap()
    }

    #[test]
    fn a_step_that_never_finished_is_not_already_succeeded() {
        // KT-931 — `insert_audit_step_start` defaults `cli_success` to 1 and
        // only `finalize_audit_step` settles it: a row that was started and
        // never finished (agent killed, Mac asleep, step aborted before its
        // gates) must be retried, not skipped as "succeeded".
        let unfinished: AuditRunStep = serde_json::from_value(serde_json::json!({
            "audit_run_id": "r1", "step_index": 5, "file_label": "x",
            "started_at": "2026-07-20T00:00:00Z", "cli_success": true,
        }))
        .unwrap();
        let already = already_succeeded_step_indices(&[step(4, true), unfinished]);
        assert!(already.contains(&4));
        assert!(!already.contains(&5), "{already:?}");
    }

    #[test]
    fn a_warned_step_never_shows_up_as_already_succeeded() {
        // KT-841 — step 3 warned (cli_success=false), steps 1,2,4,5 succeeded
        // cleanly. The set must exclude 3 (must be retried) and include
        // every other index — even though 4 and 5 are AFTER the warning,
        // unlike the old contiguous `<= last_completed_step` checkpoint that
        // used to freeze at 2 and replay 3..=5 wholesale.
        let steps = vec![
            step(1, true),
            step(2, true),
            step(3, false),
            step(4, true),
            step(5, true),
        ];
        let already = already_succeeded_step_indices(&steps);
        assert!(already.contains(&1) && already.contains(&2));
        assert!(already.contains(&4) && already.contains(&5), "{already:?}");
        assert!(
            !already.contains(&3),
            "the warned step must be retried, never skipped: {already:?}"
        );
    }

    #[test]
    fn a_step_that_never_ran_is_not_already_succeeded() {
        let steps = vec![step(1, true)];
        let already = already_succeeded_step_indices(&steps);
        assert!(already.contains(&1));
        assert!(
            !already.contains(&2),
            "an unattempted step is not in the set"
        );
    }
}

// KT-931 — a Full run some of whose steps failed no longer voids the others.
#[cfg(all(test, feature = "full-tests"))]
mod partial_run_tests {
    use super::{
        already_succeeded_step_indices, already_unchanged_step_indices, founding_step_index,
        interruption_reason, step_outcome_label, write_terminal_state, RunOutcome, RunProgress,
        SeverityCounts, TerminalWrite,
    };
    use crate::api::audit::helpers::{partial_run_block, unchanged_steps_block};
    use crate::api::audit::AnalysisStep;
    use crate::models::{Discussion, DiscussionMessage};
    use std::sync::Arc;

    /// The step the bench run lost to the Mac going to sleep.
    const FAILED_STEP: u32 = 5;
    const TOTAL: u32 = 16;

    #[test]
    fn final_documentary_gate_reopens_successes_and_blocks_validation_until_repaired() {
        let mut progress = RunProgress::new(TOTAL, 1..=TOTAL).with_founding_step(Some(1));
        assert!(progress.is_validatable());
        progress.invalidate_success(1);
        progress.invalidate_success(3);
        assert_eq!(progress.steps_to_redo(), vec![1, 3]);
        assert_eq!(progress.succeeded_count(), 14);
        assert!(!progress.is_validatable());
        progress.record_success(1);
        progress.record_success(3);
        assert!(progress.steps_to_redo().is_empty());
        assert!(progress.is_validatable());
    }

    /// The audit loop of the bench run (room af0af6de, run A1): 16 steps, the
    /// fifth fails for an external cause, every other one succeeds.
    fn run_with_step_5_failed() -> RunProgress {
        let mut progress = RunProgress::new(TOTAL, []);
        for step in 1..=TOTAL {
            if step == FAILED_STEP {
                progress.record_failure(step);
            } else {
                progress.record_success(step);
            }
        }
        progress
    }

    #[test]
    fn one_failed_step_leaves_a_partial_run_naming_the_step_to_redo() {
        let progress = run_with_step_5_failed();
        assert_eq!(progress.outcome(), RunOutcome::Partial);
        assert_eq!(progress.steps_to_redo(), vec![FAILED_STEP]);
        assert_eq!(progress.failed_steps(), &[FAILED_STEP]);
    }

    #[test]
    fn the_progress_counts_every_success_including_those_after_the_failure() {
        let mut progress = RunProgress::new(TOTAL, []);
        let mut persisted = Vec::new();
        for step in 1..=TOTAL {
            if step == FAILED_STEP {
                progress.record_failure(step);
            } else {
                persisted.push(progress.record_success(step));
            }
        }
        // 4 before the failure, 11 after: the count never freezes at 4 and
        // never claims the 16th step's index.
        assert_eq!(progress.succeeded_count(), 15);
        assert_eq!(persisted.first(), Some(&1));
        assert_eq!(persisted.last(), Some(&15));
        assert_eq!(persisted.len(), 15);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_run_row_records_the_exact_number_of_successful_steps() {
        let db = crate::db::Database::open_in_memory().unwrap();
        let count = db
            .with_conn(|conn| {
                seed_project_and_run(conn, "run-a1")?;
                let mut progress = RunProgress::new(TOTAL, []);
                for step in 1..=TOTAL {
                    if step == FAILED_STEP {
                        progress.record_failure(step);
                    } else {
                        // What the pipeline persists after each success.
                        let succeeded = progress.record_success(step);
                        crate::db::audit_runs::update_last_completed_step(
                            conn, "run-a1", succeeded,
                        )?;
                    }
                }
                Ok(crate::db::audit_runs::get_by_id(conn, "run-a1")?
                    .unwrap()
                    .last_completed_step)
            })
            .await
            .unwrap();
        assert_eq!(count, 15, "15 of the 16 steps succeeded — not 4, not 16");
    }

    #[test]
    fn a_run_where_every_step_succeeded_is_complete() {
        let mut progress = RunProgress::new(TOTAL, []);
        for step in 1..=TOTAL {
            progress.record_success(step);
        }
        assert_eq!(progress.outcome(), RunOutcome::Complete);
        assert!(progress.steps_to_redo().is_empty());
    }

    #[test]
    fn a_run_where_nothing_succeeded_has_nothing_to_validate() {
        let mut progress = RunProgress::new(TOTAL, []);
        progress.record_failure(1);
        progress.record_failure(2);
        assert_eq!(progress.outcome(), RunOutcome::Nothing);
    }

    #[test]
    fn steps_that_never_ran_are_to_redo_too() {
        // The stream ended after step 3 (rate limit, crash): 4..=16 never ran.
        let mut progress = RunProgress::new(TOTAL, []);
        for step in 1..=3 {
            progress.record_success(step);
        }
        assert_eq!(progress.outcome(), RunOutcome::Partial);
        assert_eq!(progress.steps_to_redo(), (4..=TOTAL).collect::<Vec<_>>());
        assert!(progress.failed_steps().is_empty());
    }

    #[test]
    fn a_resume_reruns_only_the_failed_steps() {
        // The predecessor completed 1..=16 but the 5th.
        let carried = (1..=TOTAL).filter(|step| *step != FAILED_STEP);
        let mut progress = RunProgress::new(TOTAL, carried);
        assert_eq!(
            progress.steps_to_redo(),
            vec![FAILED_STEP],
            "the loop skips every carried step and runs this one only"
        );
        assert_eq!(progress.succeeded_count(), 15);
        // The step now succeeds: the run is complete, with no step run twice.
        assert_eq!(progress.record_success(FAILED_STEP), 16);
        assert_eq!(progress.outcome(), RunOutcome::Complete);
    }

    // KT-1130 — a re-audit: every documentary step was already up to date.
    #[test]
    fn a_run_whose_steps_are_unchanged_is_complete_and_lists_them_apart() {
        let mut progress = RunProgress::new(TOTAL, []).with_founding_step(Some(1));
        for step in 1..TOTAL {
            progress.record_unchanged(step);
        }
        assert_eq!(progress.record_success(TOTAL), TOTAL);
        assert_eq!(progress.outcome(), RunOutcome::Complete);
        assert!(progress.is_validatable());
        assert!(progress.steps_to_redo().is_empty());
        assert_eq!(progress.unchanged_steps(), (1..TOTAL).collect::<Vec<_>>());
        let outcomes: serde_json::Value = serde_json::from_str(&progress.outcomes_json()).unwrap();
        assert_eq!(outcomes["succeeded"], serde_json::json!([TOTAL]));
        assert_eq!(
            outcomes["unchanged"],
            serde_json::json!((1..TOTAL).collect::<Vec<_>>())
        );
        assert_eq!(outcomes["failed"], serde_json::json!([]));
        assert_eq!(
            outcomes["requested"],
            serde_json::json!((1..=TOTAL).collect::<Vec<_>>())
        );
    }

    #[test]
    fn an_unchanged_step_reopened_by_a_gate_is_failed_and_no_longer_unchanged() {
        let mut progress = RunProgress::new(3, []);
        progress.record_unchanged(1);
        progress.record_unchanged(2);
        progress.record_success(3);
        progress.invalidate_success(2);
        assert_eq!(progress.unchanged_steps(), vec![1]);
        assert_eq!(progress.steps_to_redo(), vec![2]);
        // Rewritten on a resume, it is a plain success.
        progress.record_success(1);
        assert!(progress.unchanged_steps().is_empty());
        let outcomes: serde_json::Value = serde_json::from_str(&progress.outcomes_json()).unwrap();
        assert_eq!(outcomes["failed"], serde_json::json!([2]));
        assert_eq!(outcomes["succeeded"], serde_json::json!([1, 3]));
    }

    #[test]
    fn a_resume_keeps_the_carried_unchanged_steps_it_skips() {
        let mut progress = RunProgress::new(4, [1, 2, 3]).with_carried_unchanged([2, 3, 4]);
        // Step 4 was not carried: it cannot be unchanged.
        assert_eq!(progress.unchanged_steps(), vec![2, 3]);
        assert_eq!(progress.steps_to_redo(), vec![4]);
        progress.record_success(4);
        assert_eq!(progress.outcome(), RunOutcome::Complete);
    }

    #[test]
    fn only_finished_clean_unchanged_rows_are_carried_as_unchanged() {
        let row =
            |index: u32, ok: bool, ended: bool, unchanged: bool| -> crate::models::AuditRunStep {
                let mut value = serde_json::json!({
                    "audit_run_id": "r", "step_index": index, "file_label": "x",
                    "started_at": "2026-10-01T00:00:00Z", "cli_success": ok, "unchanged": unchanged,
                });
                if ended {
                    value["ended_at"] = serde_json::json!("2026-10-01T00:00:05Z");
                }
                serde_json::from_value(value).unwrap()
            };
        let steps = [
            row(1, true, true, true),
            row(2, true, true, false),
            row(3, false, true, true),
            row(4, true, false, true),
        ];
        assert_eq!(
            already_unchanged_step_indices(&steps),
            [1].into_iter().collect()
        );
        assert_eq!(
            already_succeeded_step_indices(&steps),
            [1, 2].into_iter().collect()
        );
    }

    #[test]
    fn the_step_done_outcome_names_the_three_results() {
        assert_eq!(step_outcome_label(true, false), "succeeded");
        assert_eq!(step_outcome_label(true, true), "unchanged");
        assert_eq!(step_outcome_label(false, true), "failed");
        assert_eq!(step_outcome_label(false, false), "failed");
    }

    #[test]
    fn the_validation_lists_the_unchanged_steps_in_their_own_section() {
        let listed = [
            (3, "docs/repo-map.md".to_string()),
            (4, "docs/coding-rules.md".to_string()),
        ];
        for (language, title) in [
            ("fr", "## ÉTAPES INCHANGÉES"),
            ("en", "## UNCHANGED STEPS"),
            ("es", "## PASOS SIN CAMBIOS"),
        ] {
            let block = unchanged_steps_block(&listed, TOTAL, language);
            assert!(block.starts_with(title), "{block}");
            assert!(block.contains("- 3/16 — `docs/repo-map.md`"), "{block}");
            assert!(block.contains("- 4/16 — `docs/coding-rules.md`"), "{block}");
        }
        assert!(unchanged_steps_block(&[], TOTAL, "fr").is_empty());
    }

    #[test]
    fn a_checkpoint_outside_the_chain_is_ignored() {
        let progress = RunProgress::new(3, [0, 1, 2, 3, 4, 99]);
        assert_eq!(progress.succeeded_count(), 3);
        assert_eq!(progress.outcome(), RunOutcome::Complete);
    }

    fn step_targeting(target_file: &'static str) -> AnalysisStep {
        AnalysisStep {
            target_file,
            prompt: "",
            sources: &[],
        }
    }

    #[test]
    fn founding_step_index_finds_the_step_that_writes_the_entry_point() {
        let steps = [
            step_targeting("docs/glossary.md"),
            step_targeting("docs/AGENTS.md"),
            step_targeting("docs/repo-map.md"),
        ];
        assert_eq!(founding_step_index(&steps), Some(2));
    }

    #[test]
    fn founding_step_index_is_none_without_an_entry_point_step() {
        let steps = [step_targeting("docs/inconsistencies-security.md")];
        assert_eq!(founding_step_index(&steps), None);
    }

    // KT-931 review (Romuald) — a partial run is only validatable if its
    // founding step (the one producing `docs/AGENTS.md`, step 1 of the Full
    // chain) succeeded: without the entry point the documentation has
    // nowhere to start from.

    #[test]
    fn a_partial_run_is_validatable_when_the_founding_step_succeeded() {
        // (a) the founding step succeeds, another step (5) fails.
        let mut progress = RunProgress::new(TOTAL, []).with_founding_step(Some(1));
        for step in 1..=TOTAL {
            if step == FAILED_STEP {
                progress.record_failure(step);
            } else {
                progress.record_success(step);
            }
        }
        assert_eq!(progress.outcome(), RunOutcome::Partial);
        assert!(progress.founding_step_succeeded());
        assert!(progress.is_validatable());
    }

    #[test]
    fn a_partial_run_is_not_validatable_when_the_founding_step_failed() {
        // (b) the founding step fails, every other step succeeds: no
        // validation, and `steps_to_redo` names the founding step.
        let mut progress = RunProgress::new(TOTAL, []).with_founding_step(Some(1));
        progress.record_failure(1);
        for step in 2..=TOTAL {
            progress.record_success(step);
        }
        assert_eq!(progress.outcome(), RunOutcome::Partial);
        assert!(!progress.founding_step_succeeded());
        assert!(!progress.is_validatable());
        assert!(
            progress.steps_to_redo().contains(&1),
            "{:?}",
            progress.steps_to_redo()
        );
    }

    #[test]
    fn a_lone_success_that_is_not_the_founding_step_is_not_validatable() {
        // (c) 1 success out of 16, and it isn't the founding step.
        let mut progress = RunProgress::new(TOTAL, []).with_founding_step(Some(1));
        progress.record_success(7);
        assert_eq!(progress.outcome(), RunOutcome::Partial);
        assert!(!progress.is_validatable());
    }

    #[test]
    fn the_real_full_chain_s_founding_step_is_step_1() {
        // The pipeline wires `founding_step_index(&steps)` on the chain it
        // actually assembles — pin the real Full chain's answer so the tests
        // above (`Some(1)`) stay true to it.
        let chain = crate::api::audit::assemble_chained_steps(crate::models::AuditKind::Full);
        assert_eq!(founding_step_index(&chain), Some(1));
    }

    #[test]
    fn a_chain_with_no_founding_step_is_unaffected_by_the_gate() {
        // Every sub-audit kind is one step, so it is never `Partial`
        // anyway — but the gate must not retroactively block a kind whose
        // chain has no `docs/AGENTS.md` step.
        let progress = RunProgress::new(1, []);
        assert_eq!(progress.outcome(), RunOutcome::Nothing);
        assert!(progress.founding_step_succeeded());
    }

    fn seed_project_and_run(conn: &rusqlite::Connection, run_id: &str) -> anyhow::Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p1', 'P', '/tmp', ?1, ?1)",
            rusqlite::params![now],
        )?;
        crate::db::audit_runs::insert_running(
            conn,
            run_id,
            "p1",
            "Full",
            "ClaudeCode",
            chrono::Utc::now(),
        )
    }

    /// Insert a finished step row the way `step_start` + `step_done` do.
    fn finish_step(conn: &rusqlite::Connection, run_id: &str, step: u32, success: bool) {
        let now = chrono::Utc::now();
        crate::db::audit_runs::insert_audit_step_start(conn, run_id, step, "docs/x.md", now)
            .unwrap();
        crate::db::audit_runs::finalize_audit_step(
            conn,
            run_id,
            step,
            now,
            10,
            &crate::db::audit_runs::StepTokens::UNKNOWN,
            None,
            success,
            (!success).then_some("rate limited"),
            false,
        )
        .unwrap();
    }

    fn validation_pair(disc_id: &str, prompt: &str) -> (Discussion, DiscussionMessage) {
        let message: DiscussionMessage = serde_json::from_value(serde_json::json!({
            "id": format!("m-{disc_id}"), "role": "User", "content": prompt,
            "timestamp": "2026-10-01T00:00:00Z",
        }))
        .unwrap();
        let discussion: Discussion = serde_json::from_value(serde_json::json!({
            "id": disc_id, "project_id": "p1", "title": "Validation audit AI",
            "agent": "ClaudeCode", "language": "fr", "participants": ["ClaudeCode"],
            "messages": [], "created_at": "2026-10-01T00:00:00Z",
            "updated_at": "2026-10-01T00:00:00Z",
        }))
        .unwrap();
        (discussion, message)
    }

    fn terminal_write(
        run_id: &str,
        fully_succeeded: bool,
        validation: Option<(Discussion, DiscussionMessage)>,
    ) -> TerminalWrite {
        TerminalWrite {
            run_id: run_id.to_string(),
            ended_at: chrono::Utc::now(),
            fully_succeeded,
            counts: SeverityCounts::default(),
            resolved: 0,
            new: 0,
            carried: 0,
            score: 100,
            recs_json: None,
            documents: fully_succeeded.then(|| "{}".to_string()),
            validation,
            interruption_reason: interruption_reason(15, TOTAL, &[FAILED_STEP], &[FAILED_STEP]),
            step_outcomes_json: "{}".into(),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_partial_run_gets_a_validation_discussion_listing_the_step_to_redo() {
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        // The prompt the pipeline builds for the partial run: the block that
        // names the step to redo, ahead of the validation protocol.
        let block = partial_run_block(
            &[(FAILED_STEP, "docs/inconsistencies-security.md".into())],
            TOTAL,
            false,
            "fr",
        );
        let prompt = format!("{block}## Phase 1 — Auto-correction");
        let (run, disc, first_message, resumable, belongs) = db
            .with_conn(move |conn| {
                seed_project_and_run(conn, "run-a1")?;
                // The 15 successes the pipeline persisted as they happened.
                crate::db::audit_runs::update_last_completed_step(conn, "run-a1", 15)?;
                let pair = validation_pair("d-partial", &prompt);
                write_terminal_state(conn, &terminal_write("run-a1", false, Some(pair)))?;
                let run = crate::db::audit_runs::get_by_id(conn, "run-a1")?.unwrap();
                let disc = crate::db::discussions::get_discussion(conn, "d-partial")?;
                let first = disc
                    .as_ref()
                    .and_then(|d| d.messages.first().map(|m| m.content.clone()));
                let resumable = crate::db::audit_runs::latest_resumable(conn, "p1")?;
                let belongs = crate::db::audit_runs::validation_discussion_belongs_to_project(
                    conn,
                    "d-partial",
                    "p1",
                )?;
                Ok((run, disc, first, resumable, belongs))
            })
            .await
            .unwrap();

        // Validation for the successful steps exists and is linked...
        assert!(
            disc.is_some(),
            "the partial run must get its validation discussion"
        );
        assert_eq!(run.validation_discussion_id.as_deref(), Some("d-partial"));
        assert!(
            belongs,
            "its TD cards and redaction boundary must recognise it"
        );
        // ...it lists the step to redo...
        let first_message = first_message.unwrap();
        assert!(first_message.contains("5/16"), "{first_message}");
        assert!(first_message.contains("docs/inconsistencies-security.md"));
        // ...and the run is NOT Completed: resumable, and not validatable.
        assert_eq!(run.status, "Interrupted");
        assert_eq!(resumable.map(|r| r.id).as_deref(), Some("run-a1"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_terminal_write_records_the_step_outcomes() {
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let stored = db
            .with_conn(|conn| {
                seed_project_and_run(conn, "run-out")?;
                let mut write = terminal_write("run-out", true, None);
                write.step_outcomes_json = r#"{"unchanged":[2]}"#.into();
                write_terminal_state(conn, &write)?;
                Ok(crate::db::audit_runs::get_by_id(conn, "run-out")?.unwrap())
            })
            .await
            .unwrap();
        assert_eq!(stored.status, "Completed");
        assert_eq!(
            stored.step_outcomes_json.as_deref(),
            Some(r#"{"unchanged":[2]}"#)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_run_where_nothing_succeeded_gets_no_discussion() {
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let (run, linked) = db
            .with_conn(|conn| {
                seed_project_and_run(conn, "run-none")?;
                write_terminal_state(conn, &terminal_write("run-none", false, None))?;
                let run = crate::db::audit_runs::get_by_id(conn, "run-none")?.unwrap();
                let linked = conn.query_row("SELECT COUNT(*) FROM discussions", [], |r| {
                    r.get::<_, i64>(0)
                })?;
                Ok((run, linked))
            })
            .await
            .unwrap();
        assert_eq!(run.status, "Interrupted");
        assert!(run.validation_discussion_id.is_none());
        assert_eq!(linked, 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_discussion_rolls_back_with_a_failed_partial_terminal_write() {
        // Same atomicity as a Completed run: no orphan discussion if the
        // status write fails (unknown run row).
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let outcome = db
            .with_conn(|conn| {
                seed_project_and_run(conn, "run-real")?;
                let pair = validation_pair("d-orphan", "prompt");
                write_terminal_state(conn, &terminal_write("run-missing", false, Some(pair)))
            })
            .await;
        // `mark_interrupted` on a missing row is a no-op, but the link is not.
        assert!(outcome.is_err(), "linking a missing run must fail the tx");
        let orphans = db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM discussions WHERE id = 'd-orphan'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(orphans, 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn successive_resumes_only_ever_rerun_the_failed_step() {
        // Run A: 15 steps succeed, step 5 fails. Run B resumes it, carries the
        // 15, and step 5 fails AGAIN. Run C must still only have step 5 left —
        // it would replay all 16 if B had forgotten what it skipped.
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let (after_a, after_b, count_b) = db
            .with_conn(|conn| {
                seed_project_and_run(conn, "run-a")?;
                for step in 1..=TOTAL {
                    finish_step(conn, "run-a", step, step != FAILED_STEP);
                }
                let a = already_succeeded_step_indices(&crate::db::audit_runs::list_audit_steps(
                    conn, "run-a",
                )?);

                crate::db::audit_runs::insert_running(
                    conn,
                    "run-b",
                    "p1",
                    "Full",
                    "ClaudeCode",
                    chrono::Utc::now(),
                )?;
                let carried: Vec<(u32, String)> = (1..=TOTAL)
                    .filter(|step| a.contains(step))
                    .map(|step| (step, format!("docs/step-{step}.md")))
                    .collect();
                crate::db::audit_runs::carry_over_steps(
                    conn,
                    "run-b",
                    "run-a",
                    &carried,
                    chrono::Utc::now(),
                )?;
                finish_step(conn, "run-b", FAILED_STEP, false);
                let b = already_succeeded_step_indices(&crate::db::audit_runs::list_audit_steps(
                    conn, "run-b",
                )?);
                let count_b = crate::db::audit_runs::get_by_id(conn, "run-b")?
                    .unwrap()
                    .last_completed_step;
                Ok((a, b, count_b))
            })
            .await
            .unwrap();

        let expected: std::collections::HashSet<u32> =
            (1..=TOTAL).filter(|step| *step != FAILED_STEP).collect();
        assert_eq!(after_a, expected);
        assert_eq!(
            after_b, expected,
            "the second resume must not replay what the first skipped"
        );
        assert_eq!(
            count_b, 15,
            "the resumed run starts from the predecessor's 15 successes"
        );
    }

    #[test]
    fn the_partial_block_names_every_step_to_redo_in_each_language() {
        let to_redo = [(5, "docs/a.md".to_string()), (9, "docs/b.md".to_string())];
        for language in ["fr", "en", "es"] {
            let block = partial_run_block(&to_redo, TOTAL, false, language);
            assert!(
                block.contains("5/16") && block.contains("`docs/a.md`"),
                "{language}: {block}"
            );
            assert!(
                block.contains("9/16") && block.contains("`docs/b.md`"),
                "{language}: {block}"
            );
            assert!(
                block.contains("14"),
                "{language}: 14 steps succeeded: {block}"
            );
        }
        assert!(partial_run_block(&[], TOTAL, false, "fr").is_empty());
    }

    #[test]
    fn the_partial_block_forbids_a_tech_debt_review_when_the_run_produced_none() {
        let to_redo = [(8, "docs/inconsistencies-tech-debt.md".to_string())];
        for language in ["fr", "en", "es"] {
            let none = partial_run_block(&to_redo, TOTAL, true, language);
            let some = partial_run_block(&to_redo, TOTAL, false, language);
            assert!(
                none.len() > some.len(),
                "{language}: the no-TD instruction is missing"
            );
        }
    }

    #[test]
    fn the_interruption_reason_says_what_is_left() {
        let reason = interruption_reason(15, 16, &[5], &[5]);
        assert!(
            reason.contains("15/16") && reason.contains("[5]"),
            "{reason}"
        );
        let early = interruption_reason(3, 16, &[], &[4, 5]);
        assert!(
            early.contains("3/16") && early.contains("[4, 5]"),
            "{early}"
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod rewrite_proof_tests {
    use super::{rewrite_proof_verdict, RewriteProofVerdict};
    use crate::api::audit::validation::TargetSnapshot;

    #[test]
    fn an_identical_present_target_is_unchanged_not_proven() {
        // KT-1130 — the caller ends such a step `unchanged` (all other gates
        // were green); it is never a proven rewrite.
        let pre = TargetSnapshot::Present("hash-a".into());
        let post = Ok(TargetSnapshot::Present("hash-a".into()));
        let verdict = rewrite_proof_verdict("docs/AGENTS.md", &pre, post);
        assert_eq!(verdict, RewriteProofVerdict::Unchanged);
    }

    #[test]
    fn a_target_still_missing_after_the_agent_fails() {
        let pre = TargetSnapshot::Missing;
        let post = Ok(TargetSnapshot::Missing);
        assert!(matches!(
            rewrite_proof_verdict("docs/decisions.md", &pre, post),
            RewriteProofVerdict::Unreadable(reason) if reason.contains("still missing")
        ));
    }

    #[test]
    fn a_full_step_that_actually_rewrites_its_target_passes() {
        let pre = TargetSnapshot::Present("hash-a".into());
        let post = Ok(TargetSnapshot::Present("hash-b".into()));
        assert_eq!(
            rewrite_proof_verdict("docs/AGENTS.md", &pre, post),
            RewriteProofVerdict::Proven
        );
    }

    #[test]
    fn missing_to_present_is_a_proven_rewrite_never_equal_to_missing() {
        let pre = TargetSnapshot::Missing;
        let post = Ok(TargetSnapshot::Present("hash-a".into()));
        assert_eq!(
            rewrite_proof_verdict("docs/tech-debt/TD-x.md", &pre, post),
            RewriteProofVerdict::Proven
        );
    }

    #[test]
    fn unreadable_post_state_fails_with_its_reason() {
        let pre = TargetSnapshot::Present("hash-a".into());
        let post = Err("target unreadable for rewrite proof: permission denied".to_string());
        assert_eq!(
            rewrite_proof_verdict("docs/AGENTS.md", &pre, post),
            RewriteProofVerdict::Unreadable(
                "target unreadable for rewrite proof: permission denied".into()
            )
        );
    }

    #[test]
    fn the_synthetic_review_step_is_exempt_even_when_nothing_changed() {
        // The final chained "REVIEW" pseudo-step writes no file by design —
        // it must never be flagged as a no-op rewrite.
        let pre = TargetSnapshot::Missing;
        let post = Ok(TargetSnapshot::Missing);
        assert_eq!(
            rewrite_proof_verdict("REVIEW", &pre, post),
            RewriteProofVerdict::Skipped
        );
    }

    #[test]
    fn an_empty_target_file_is_exempt() {
        let pre = TargetSnapshot::Missing;
        let post = Ok(TargetSnapshot::Missing);
        assert_eq!(
            rewrite_proof_verdict("", &pre, post),
            RewriteProofVerdict::Skipped
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod cluster_tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn classify_uses_explicit_category_line_first() {
        // Even if the filename SAYS "docker", an explicit Category: security wins.
        let kind = classify_td_cluster(
            "TD-20260512-docker-base-image.md",
            "# Foo\n- **Category**: security\n- **Severity**: High\n",
        );
        assert_eq!(kind, Some("Security"));
    }

    #[test]
    fn classify_falls_back_to_slug_when_no_category_line() {
        assert_eq!(
            classify_td_cluster("TD-20260512-docker-no-user.md", ""),
            Some("Docker")
        );
        assert_eq!(
            classify_td_cluster("TD-20260512-cors-wildcard.md", ""),
            Some("Security")
        );
        assert_eq!(
            classify_td_cluster("TD-20260512-n-plus-one-orders.md", ""),
            Some("Performance")
        );
        assert_eq!(
            classify_td_cluster("TD-20260512-missing-alt-attr.md", ""),
            Some("Accessibility")
        );
    }

    #[test]
    fn apikey_in_template_classifies_as_security() {
        // Real DOCROMS_WEB TD: TD-20260512-here-maps-apikey-in-template.
        // Before the fix, "apikey" wasn't in the Security heuristic, so
        // the cluster detector ignored a legit secret-leak finding.
        assert_eq!(
            classify_td_cluster("TD-20260512-here-maps-apikey-in-template.md", ""),
            Some("Security"),
        );
        assert_eq!(
            classify_td_cluster("TD-20260512-aws-hardcoded-key.md", ""),
            Some("Security"),
        );
    }

    #[test]
    fn composer_install_is_security_not_docker() {
        // Regression: bare "compose" substring matched "composer-install-no-checksum"
        // on DOCROMS_WEB 2026-05-12 audit (false-positive Docker cluster of 5).
        // The fix uses "compose-" with hyphen suffix + a dedicated supply-chain
        // bucket. composer-install belongs to Security (supply-chain).
        assert_eq!(
            classify_td_cluster("TD-20260512-composer-install-no-checksum.md", ""),
            Some("Security"),
        );
        // Real compose findings still match Docker.
        assert_eq!(
            classify_td_cluster("TD-20260512-compose-no-resource-limits.md", ""),
            Some("Docker"),
        );
    }

    #[test]
    fn classify_returns_none_for_unmatched() {
        assert_eq!(classify_td_cluster("TD-20260512-misc-bug.md", ""), None);
        assert_eq!(
            classify_td_cluster("TD-20260512-spelling-mistake.md", ""),
            None
        );
    }

    #[test]
    fn cluster_below_threshold_yields_no_recommendation() {
        let dir = tempdir().unwrap();
        // 2 docker TDs — under the threshold of 3.
        fs::write(dir.path().join("TD-20260512-docker-1.md"), "x").unwrap();
        fs::write(dir.path().join("TD-20260512-docker-2.md"), "x").unwrap();
        let recs = compute_cluster_recommendations(dir.path());
        assert!(recs.is_empty(), "2 hits is below the 3-cluster threshold");
    }

    // ─── 0.8.6 phase 4 hotfix — cancel_audit data-loss guard ──────
    //
    // Pre-fix, `cancel_audit` blindly `remove_dir_all(docs/)` on every
    // cancel call. A user who re-launched an audit on a project with
    // legitimate prior docs (audited or hand-written) lost all that
    // content on cancel — reported live by user 2026-05-22.
    //
    // These tests pin the safety rules of the new
    // `classify_docs_dir_for_cancel` helper. A regression here means
    // the cancel handler is back to data-destruction territory ; the
    // bugs they prevent are NEAR-IMPOSSIBLE to recover from once they
    // ship (operator's local git might not have committed the docs/
    // changes yet).

    #[test]
    fn classify_docs_preserves_when_prior_audit_recorded() {
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(&docs).unwrap();
        // Record a finished audit. This is the exact scenario the user
        // hit : a successful audit, then a relaunch + cancel.
        crate::core::template_manifest::record_audit(project, "full").unwrap();

        let action = classify_docs_dir_for_cancel(project, &docs);
        assert_eq!(
            action,
            DocsCancelAction::Preserve {
                reason: "prior audit recorded in .kronn.json"
            },
        );
    }

    #[test]
    fn classify_docs_preserves_when_user_content_present() {
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(&docs).unwrap();
        // Hand-written file — no `.kronn.json`, no prior audit, but
        // the user wrote their own notes there. Wiping would be
        // catastrophic.
        fs::write(docs.join("AGENTS.md"), "# My agent\nHand-written content").unwrap();

        let action = classify_docs_dir_for_cancel(project, &docs);
        match action {
            DocsCancelAction::Preserve { reason } => {
                assert!(reason.contains("user content"), "got reason: {}", reason);
            }
            DocsCancelAction::Wipe => panic!("MUST preserve user content"),
        }
    }

    #[test]
    fn classify_docs_wipes_the_records_written_before_a_step() {
        let temp = tempfile::tempdir().unwrap();
        let docs = temp.path().join("docs");
        fs::create_dir_all(&docs).unwrap();
        crate::core::kronn_state::ensure_file(temp.path()).unwrap();
        crate::core::doc_provenance::ensure_file(temp.path()).unwrap();
        assert!(matches!(
            classify_docs_dir_for_cancel(temp.path(), &docs),
            DocsCancelAction::Wipe
        ));
    }

    #[test]
    fn classify_docs_preserves_when_subdir_present() {
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(docs.join("tech-debts")).unwrap();
        // A sub-directory counts as user content — could be Kronn's
        // tech-debts/ from a prior audit OR something the operator
        // dropped manually. Either way, hands off.

        let action = classify_docs_dir_for_cancel(project, &docs);
        match action {
            DocsCancelAction::Preserve { reason: _ } => {}
            DocsCancelAction::Wipe => panic!("MUST preserve a dir holding a subdir"),
        }
    }

    #[test]
    fn classify_docs_wipes_when_truly_empty() {
        // ONLY case where the wipe proceeds : the directory exists but
        // contains nothing at all. This is the original "greenfield
        // audit aborted before writing a single file" case.
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(&docs).unwrap();

        let action = classify_docs_dir_for_cancel(project, &docs);
        assert_eq!(action, DocsCancelAction::Wipe);
    }

    #[test]
    fn classify_docs_wipes_when_only_state_file_with_zero_audits() {
        // Defensive : a fresh `.kronn.json` was written but no audit
        // ever completed (e.g. a previous run-and-cancel cycle). The
        // state file alone is not user content — we can wipe.
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(&docs).unwrap();
        // Bare state file with no audits.
        let state = crate::core::kronn_state::KronnState::default();
        let json = serde_json::to_string(&state).unwrap();
        fs::write(docs.join(".kronn.json"), json).unwrap();

        let action = classify_docs_dir_for_cancel(project, &docs);
        assert_eq!(action, DocsCancelAction::Wipe);
    }

    #[test]
    fn classify_docs_prior_audit_beats_empty_dir() {
        // Edge case : `.kronn.json` records prior audits even though
        // the actual files have been deleted by hand. We still
        // preserve — the state file is the historical record and a
        // surprise wipe would clear it too.
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(&docs).unwrap();
        crate::core::template_manifest::record_audit(project, "full").unwrap();
        // Remove every file in docs/ except .kronn.json.
        for entry in fs::read_dir(&docs).unwrap().filter_map(|e| e.ok()) {
            let n = entry.file_name();
            if n.to_string_lossy() != ".kronn.json" {
                let _ = fs::remove_file(entry.path());
            }
        }

        let action = classify_docs_dir_for_cancel(project, &docs);
        match action {
            DocsCancelAction::Preserve { reason } => {
                assert!(reason.contains("prior audit"), "got: {}", reason);
            }
            DocsCancelAction::Wipe => panic!("prior audit must win over empty dir"),
        }
    }

    // ─── 0.8.6 phase 4 audit gap #4 (2026-05-22) — cleanup_audit_files
    //     end-to-end safety, including the "root redirectors NOT deleted"
    //     contract that the unit-fn `classify_docs_dir_for_cancel` doesn't
    //     itself cover. ──────────────────────────────────────────────

    #[test]
    fn cleanup_preserves_root_redirectors_unconditionally() {
        // CRITICAL : a regression that re-adds the redirector wipe loop
        // would silently delete CLAUDE.md / AGENTS.md / .cursorrules on
        // every cancel — same data-loss bug we just fixed. This test
        // pins the "redirectors are NEVER touched" contract from
        // cleanup_audit_files.
        let dir = tempdir().unwrap();
        let project = dir.path();
        // Hand-written root redirectors with valuable content.
        fs::write(
            project.join("CLAUDE.md"),
            "# My personal Claude context\nHand-written rules, do not delete",
        )
        .unwrap();
        fs::write(project.join("AGENTS.md"), "# Vendor-neutral agent context").unwrap();
        fs::write(project.join(".cursorrules"), "personal cursor config").unwrap();
        fs::write(project.join(".windsurfrules"), "windsurf config").unwrap();
        fs::write(project.join(".clinerules"), "cline config").unwrap();

        // Run the cleanup (cancel-audit equivalent).
        cleanup_audit_files(project).expect("cleanup succeeded on empty project");

        // Every root file MUST still exist. Failure = data loss.
        for filename in [
            "CLAUDE.md",
            "AGENTS.md",
            ".cursorrules",
            ".windsurfrules",
            ".clinerules",
        ] {
            let file = project.join(filename);
            assert!(
                file.exists(),
                "Root redirector {} was deleted ! Data loss. {}",
                filename,
                "Reverting to the pre-hotfix behaviour is a critical regression.",
            );
        }
        // Content untouched too.
        let claude_after = fs::read_to_string(project.join("CLAUDE.md")).unwrap();
        assert!(claude_after.contains("Hand-written rules"));
    }

    #[test]
    fn cleanup_preserves_docs_with_user_content_and_root_redirectors() {
        // Belt-and-braces : the user case from 2026-05-22. Re-launching
        // + cancelling on a project with both docs/ content AND root
        // redirectors. Nothing should be deleted.
        let dir = tempdir().unwrap();
        let project = dir.path();
        fs::create_dir_all(project.join("docs")).unwrap();
        fs::write(project.join("docs/AGENTS.md"), "# Project context").unwrap();
        fs::write(project.join("docs/architecture.md"), "# Arch overview").unwrap();
        crate::core::template_manifest::record_audit(project, "full").unwrap();
        fs::write(project.join("CLAUDE.md"), "redirector").unwrap();

        cleanup_audit_files(project).unwrap();

        // docs/ + all its content survives.
        assert!(project.join("docs").is_dir());
        assert!(project.join("docs/AGENTS.md").exists());
        assert!(project.join("docs/architecture.md").exists());
        // .kronn.json survives.
        assert!(project.join("docs/.kronn.json").exists());
        // Root redirector survives.
        assert!(project.join("CLAUDE.md").exists());
    }

    #[test]
    fn cleanup_does_wipe_genuinely_empty_docs_dir() {
        // Inverse of preservation : an audit that created docs/ and
        // crashed before writing anything (or was cancelled mid-creation)
        // leaves an empty dir. THIS we still clean up — original intent
        // of the wipe loop, kept intact.
        let dir = tempdir().unwrap();
        let project = dir.path();
        fs::create_dir_all(project.join("docs")).unwrap();
        // No content, no .kronn.json.

        cleanup_audit_files(project).unwrap();

        assert!(
            !project.join("docs").exists(),
            "Empty docs/ should be removed on cancel"
        );
    }

    #[test]
    fn cleanup_handles_missing_project_path() {
        // Defensive : project path doesn't exist (deleted between
        // cancel-request and cleanup). Returns Err, doesn't panic.
        let result = cleanup_audit_files(std::path::Path::new("/nonexistent/totally-fake-path"));
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("not found"));
    }

    #[test]
    fn classify_docs_preserves_with_both_signals_active() {
        // Belt-and-braces case : both prior audit AND user content.
        // Either signal alone is enough ; both together must still
        // preserve. Tests the OR semantic.
        let dir = tempdir().unwrap();
        let project = dir.path();
        let docs = project.join("docs");
        fs::create_dir_all(&docs).unwrap();
        crate::core::template_manifest::record_audit(project, "full").unwrap();
        fs::write(docs.join("AGENTS.md"), "...").unwrap();

        let action = classify_docs_dir_for_cancel(project, &docs);
        match action {
            DocsCancelAction::Preserve { reason: _ } => {}
            DocsCancelAction::Wipe => panic!("OR semantic — any signal preserves"),
        }
    }

    #[test]
    fn cluster_at_threshold_surfaces_recommendation() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("TD-20260512-docker-1.md"), "x").unwrap();
        fs::write(dir.path().join("TD-20260512-docker-2.md"), "x").unwrap();
        fs::write(dir.path().join("TD-20260512-docker-no-user.md"), "x").unwrap();
        let recs = compute_cluster_recommendations(dir.path());
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].kind, "Docker");
        assert_eq!(recs[0].cluster_size, 3);
    }

    #[test]
    fn multiple_clusters_sorted_by_size_descending() {
        let dir = tempdir().unwrap();
        // 5 security, 3 docker, 1 perf
        for i in 0..5 {
            fs::write(dir.path().join(format!("TD-20260512-jwt-{i}.md")), "x").unwrap();
        }
        for i in 0..3 {
            fs::write(dir.path().join(format!("TD-20260512-docker-{i}.md")), "x").unwrap();
        }
        fs::write(dir.path().join("TD-20260512-perf-single.md"), "x").unwrap();

        let recs = compute_cluster_recommendations(dir.path());
        let kinds: Vec<&str> = recs.iter().map(|r| r.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec!["Security", "Docker"],
            "perf cluster of 1 is below threshold; security (5) should outrank docker (3)"
        );
    }

    #[test]
    fn underscore_and_readme_files_are_skipped() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("_reconciliation-20260512.md"), "x").unwrap();
        fs::write(dir.path().join("README.md"), "x").unwrap();
        fs::write(dir.path().join("TEMPLATE.md"), "x").unwrap();
        fs::write(dir.path().join("TD-20260512-docker-1.md"), "x").unwrap();
        let recs = compute_cluster_recommendations(dir.path());
        assert!(
            recs.is_empty(),
            "only 1 real docker TD after filter, below threshold"
        );
    }

    // ── Extra coverage on category-line + slug classification ──────────

    #[test]
    fn classify_explicit_category_database() {
        let body = "# X\n- **Category**: database\n- **Severity**: High\n";
        assert_eq!(classify_td_cluster("TD-X.md", body), Some("Database"));
    }

    #[test]
    fn classify_explicit_category_api() {
        let body = "# X\n- **Category**: api\n";
        assert_eq!(classify_td_cluster("TD-X.md", body), Some("ApiDesign"));
    }

    #[test]
    fn classify_explicit_category_performance() {
        let body = "- **Category**: performance\n";
        assert_eq!(classify_td_cluster("TD-X.md", body), Some("Performance"));
    }

    #[test]
    fn classify_explicit_category_accessibility() {
        let body = "- **Category**: accessibility\n";
        assert_eq!(classify_td_cluster("TD-X.md", body), Some("Accessibility"));
    }

    #[test]
    fn classify_explicit_category_unknown_yields_none() {
        // Explicit category that's not in the canonical set → None.
        let body = "- **Category**: refactoring\n";
        assert_eq!(classify_td_cluster("TD-X.md", body), None);
    }

    #[test]
    fn classify_slug_database_keywords() {
        for slug in &[
            "TD-20260528-migration-missing-rollback.md",
            "TD-20260528-orm-n1.md",
            "TD-20260528-schema-drift.md",
            "TD-20260528-missing-fk-cascade.md",
            "TD-20260528-foreign-key-stale.md",
        ] {
            assert_eq!(
                classify_td_cluster(slug, ""),
                Some("Database"),
                "slug {slug} should be Database"
            );
        }
    }

    #[test]
    fn classify_slug_api_design_keywords() {
        for slug in &[
            "TD-X-openapi-spec-missing.md",
            "TD-X-swagger-out-of-sync.md",
            "TD-X-endpoint-shape-mismatch.md",
            "TD-X-rest-handler-untyped.md",
            "TD-X-pagination-leak.md",
        ] {
            assert_eq!(
                classify_td_cluster(slug, ""),
                Some("ApiDesign"),
                "slug {slug} should be ApiDesign"
            );
        }
    }

    #[test]
    fn classify_slug_security_keywords_comprehensive() {
        for slug in &[
            "TD-X-secret-leak.md",
            "TD-X-credential-in-yml.md",
            "TD-X-csrf-bypass.md",
            "TD-X-xss-in-template.md",
            "TD-X-sql-injection-orm.md",
            "TD-X-cors-wildcard.md",
            "TD-X-csp-missing.md",
            "TD-X-jwt-no-expiry.md",
            "TD-X-rce-eval.md",
            "TD-X-host-key-hardcoded.md",
            "TD-X-strict-host-disabled.md",
            "TD-X-apikey-in-template.md",
            "TD-X-api-key-frontend.md",
            "TD-X-hardcoded-key-prod.md",
            "TD-X-leaked-key-git.md",
        ] {
            assert_eq!(
                classify_td_cluster(slug, ""),
                Some("Security"),
                "slug {slug} should be Security"
            );
        }
    }

    #[test]
    fn classify_slug_perf_keywords_comprehensive() {
        for slug in &[
            "TD-X-perf-hotspot.md",
            "TD-X-n-plus-one-orders.md",
            "TD-X-cache-stampede.md",
            "TD-X-bundle-size-blow.md",
            "TD-X-slow-query-orders.md",
            "TD-X-memory-leak-loop.md",
        ] {
            assert_eq!(
                classify_td_cluster(slug, ""),
                Some("Performance"),
                "slug {slug} should be Performance"
            );
        }
    }

    #[test]
    fn classify_slug_a11y_keywords_comprehensive() {
        for slug in &[
            "TD-X-a11y-form.md",
            "TD-X-aria-missing-role.md",
            "TD-X-contrast-warn-too-low.md",
            "TD-X-keyboard-trap.md",
            "TD-X-missing-alt.md",
            "TD-X-wcag-violation.md",
        ] {
            assert_eq!(
                classify_td_cluster(slug, ""),
                Some("Accessibility"),
                "slug {slug} should be Accessibility"
            );
        }
    }

    #[test]
    fn classify_explicit_category_overrides_slug() {
        // Slug says docker but explicit Category says security → security wins.
        let body = "- **Category**: security\n";
        assert_eq!(
            classify_td_cluster("TD-20260528-docker-image-no-scan.md", body),
            Some("Security")
        );
    }

    #[test]
    fn classify_unknown_slug_returns_none() {
        // No keyword match → None (not a cluster candidate).
        assert!(classify_td_cluster("TD-X-random-naming-issue.md", "").is_none());
        assert!(classify_td_cluster("TD-X-misc.md", "").is_none());
    }

    #[test]
    fn cluster_recommendations_skip_underscore_files() {
        let dir = tempdir().unwrap();
        for i in 0..5 {
            fs::write(dir.path().join(format!("_internal-{i}.md")), "").unwrap();
        }
        let recs = compute_cluster_recommendations(dir.path());
        assert!(
            recs.is_empty(),
            "underscore-prefixed files must all be skipped"
        );
    }

    #[test]
    fn cluster_recommendations_skip_template_aliases() {
        let dir = tempdir().unwrap();
        for name in &["README.md", "TEMPLATE.md", "_template.md"] {
            fs::write(dir.path().join(name), "TD-like body").unwrap();
        }
        let recs = compute_cluster_recommendations(dir.path());
        assert!(recs.is_empty(), "scaffolding aliases must be excluded");
    }

    #[test]
    fn cluster_recommendations_skip_non_md_files() {
        let dir = tempdir().unwrap();
        // 5 docker findings but in .txt — must not count.
        for i in 0..5 {
            fs::write(dir.path().join(format!("TD-docker-{i}.txt")), "").unwrap();
        }
        let recs = compute_cluster_recommendations(dir.path());
        assert!(recs.is_empty(), "non-.md files should be ignored");
    }

    #[test]
    fn cluster_recommendations_secondary_sort_is_alphabetical_on_tie() {
        // 3 docker + 3 security → both pass threshold, sorted by name when
        // cluster_size matches.
        let dir = tempdir().unwrap();
        for i in 0..3 {
            fs::write(dir.path().join(format!("TD-X-docker-{i}.md")), "").unwrap();
            fs::write(dir.path().join(format!("TD-Y-secret-{i}.md")), "").unwrap();
        }
        let recs = compute_cluster_recommendations(dir.path());
        assert_eq!(recs.len(), 2);
        // Both have cluster_size=3 → alphabetical: Docker < Security.
        assert_eq!(recs[0].kind, "Docker");
        assert_eq!(recs[1].kind, "Security");
    }

    #[test]
    fn cluster_recommendations_empty_dir_returns_empty() {
        let dir = tempdir().unwrap();
        let recs = compute_cluster_recommendations(dir.path());
        assert!(recs.is_empty());
    }

    #[test]
    fn cluster_recommendations_missing_dir_returns_empty() {
        let recs = compute_cluster_recommendations(std::path::Path::new("/does/not/exist"));
        assert!(recs.is_empty());
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod severity_tests {
    use super::*;

    #[test]
    fn count_td_severities_tallies_canonical_values() {
        let tmp = std::env::temp_dir().join(format!("kronn-test-sev-count-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("TD-001.md"), "# X\n- **Severity**: Critical\n").unwrap();
        std::fs::write(tmp.join("TD-002.md"), "# Y\n- **Severity**: High\n").unwrap();
        std::fs::write(
            tmp.join("TD-003.md"),
            "# Z\n- **Severity**: high\n", // lowercase still counts
        )
        .unwrap();
        std::fs::write(tmp.join("TD-004.md"), "# W\n- **Severity**:    Medium\n").unwrap();
        std::fs::write(tmp.join("TD-005.md"), "# V\n- **Severity**: Low\n").unwrap();
        std::fs::write(
            tmp.join("TD-bad.md"),
            "# Bad\n- **Severity**: Severe\n", // unknown — must NOT count
        )
        .unwrap();
        std::fs::write(tmp.join("README.md"), "scaffolding").unwrap();
        std::fs::write(tmp.join("_reconciliation-2026-01-01.md"), "skip me").unwrap();

        let counts = count_td_severities(&tmp);
        assert_eq!(counts.critical, 1);
        assert_eq!(counts.high, 2);
        assert_eq!(counts.medium, 1);
        assert_eq!(counts.low, 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn count_td_severities_zero_on_missing_dir() {
        let counts = count_td_severities(std::path::Path::new("/does/not/exist"));
        assert_eq!(counts.critical, 0);
        assert_eq!(counts.high, 0);
        assert_eq!(counts.medium, 0);
        assert_eq!(counts.low, 0);
    }

    #[test]
    fn count_td_severities_ignores_rejected_tds() {
        let tmp = tempfile::tempdir().unwrap();
        let td_dir = tmp.path();
        // Confirmed by user — still weighs on the score.
        std::fs::write(
            td_dir.join("TD-001.md"),
            "# X\n- **Severity**: Critical\n- **Status**: Confirmed by user\n",
        )
        .unwrap();
        // Rejected — the file stays on disk (only its index row is removed)
        // but must NOT keep weighing on the health score.
        std::fs::write(
            td_dir.join("TD-002.md"),
            "# Y\n- **Severity**: Critical\n- **Status**: Rejected\n",
        )
        .unwrap();
        std::fs::write(
            td_dir.join("TD-003.md"),
            "# Z\n- **Severity**: High\n- **Status**:   Rejected\n",
        )
        .unwrap();

        // Accepted as a decision: not active debt either.
        std::fs::write(
            td_dir.join("TD-004.md"),
            "# W\n- **Severity**: Medium\n- **Status**: Accepted decision\n",
        )
        .unwrap();

        let counts = count_td_severities(td_dir);
        assert_eq!(counts.critical, 1, "only the confirmed TD counts");
        assert_eq!(counts.high, 0, "the rejected High TD must not count");
        assert_eq!(counts.medium, 0, "the accepted Medium TD must not count");
    }

    #[test]
    fn reconciliation_counts_compute_resolved_new_carried() {
        use super::super::reconciliation::TdSnapshot;
        use std::path::PathBuf;

        let tmp =
            std::env::temp_dir().join(format!("kronn-test-recon-counts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // Pre-audit snapshot: 3 TDs (A, B, C).
        let snapshot = vec![
            TdSnapshot {
                path: PathBuf::from("/x/TD-A.md"),
                id: "TD-A".into(),
                content_hash: "h".into(),
                mtime: chrono::Utc::now(),
            },
            TdSnapshot {
                path: PathBuf::from("/x/TD-B.md"),
                id: "TD-B".into(),
                content_hash: "h".into(),
                mtime: chrono::Utc::now(),
            },
            TdSnapshot {
                path: PathBuf::from("/x/TD-C.md"),
                id: "TD-C".into(),
                content_hash: "h".into(),
                mtime: chrono::Utc::now(),
            },
        ];
        // Post-audit state: A is gone (resolved), B is kept (carried),
        // C is kept (carried), D is brand new (new), E too (new).
        std::fs::write(tmp.join("TD-B.md"), "x").unwrap();
        std::fs::write(tmp.join("TD-C.md"), "x").unwrap();
        std::fs::write(tmp.join("TD-D.md"), "x").unwrap();
        std::fs::write(tmp.join("TD-E.md"), "x").unwrap();
        // Scaffolding must not count anywhere.
        std::fs::write(tmp.join("README.md"), "x").unwrap();
        std::fs::write(tmp.join("_reconciliation-2026-05-13.md"), "x").unwrap();

        let (resolved, new, carried) = compute_reconciliation_counts(&snapshot, &tmp);
        assert_eq!(resolved, 1, "A is gone");
        assert_eq!(new, 2, "D + E are new");
        assert_eq!(carried, 2, "B + C carry over");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
