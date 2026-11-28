//! KT-1777 — task workers parked for a network outage: the confirmation of a
//! CLI's transport report, the park, the monitor that probes the parked
//! executions' endpoints and resumes them, and the principal rooms' notices.

use crate::core::network_outage::{self as outage, ProbeOutcome, ResumeCause, TransportSignal};
use crate::db::orchestration::NetworkOutageParked;
use crate::models::TaskExecutionStatus;
use crate::AppState;
use anyhow::Context;
use std::time::{Duration, Instant};

/// Between two passes of the monitor.
const MONITOR_PERIOD: Duration = Duration::from_secs(5);

fn backend_actor() -> crate::models::PlanningActor {
    crate::models::PlanningActor {
        kind: crate::models::PlanningActorKind::Backend,
        id: Some("orchestrator".into()),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    }
}

/// Resolves `confirmed` with the CLI's report once a probe of the worker's
/// endpoint fails too, or once reports have lasted [`outage::SIGNAL_PERSISTS`]
/// without a silence over [`outage::SIGNAL_GAP`] on an endpoint that cannot be
/// probed. A blip on a reachable endpoint leaves the run to the CLI's retries.
pub(crate) async fn confirm_provider_outage(
    state: AppState,
    agent_type: String,
    reports: TransportSignal,
    confirmed: TransportSignal,
) {
    let endpoint =
        outage::endpoint_for_agent(&agent_type, &crate::core::child_env::parent_var_string);
    let mut run = outage::ReportRun::default();
    let mut last_probe: Option<Instant> = None;
    loop {
        let report = reports.next().await;
        // tokio's clock, so a test can drive the silences.
        let now = tokio::time::Instant::now().into_std();
        let lasted = run.note(now);
        if last_probe.is_some_and(|at| now.duration_since(at) < outage::RUN_PROBE_INTERVAL) {
            continue;
        }
        last_probe = Some(now);
        let outcome = match endpoint.as_ref() {
            Some(endpoint) => state.network_outage.probe(endpoint, now).await,
            None => ProbeOutcome::Unprobeable,
        };
        let persisted = lasted >= outage::SIGNAL_PERSISTS;
        match outcome {
            ProbeOutcome::Unreachable => {
                confirmed.report(report);
                return;
            }
            ProbeOutcome::Unprobeable if persisted => {
                confirmed.report(report);
                return;
            }
            outcome => tracing::info!(
                ?outcome,
                %report,
                "task worker's CLI reports its provider unreachable; the probe does not confirm it, the run goes on"
            ),
        }
    }
}

/// Parks the execution whose worker `job` was stopped for an outage: it goes
/// `Interrupted` with the `network_outage` reason (resumable without a reassign
/// reason), its hold restarts, and the dispatch ends with that failure kind. The
/// room is told by the monitor, once per outage. `false` when the dispatch
/// belongs to no `Working` execution: the caller settles it as before.
pub(super) async fn park_network_outage(
    state: &AppState,
    job: &crate::db::agent_dispatch::AgentDispatchJob,
) -> bool {
    let job_id = job.id.clone();
    let parked = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let Some(interrupted) =
                crate::db::orchestration::interrupt_undelivered_execution_for_dispatch(
                    &transaction,
                    &job_id,
                    crate::db::orchestration::WORKER_NETWORK_OUTAGE_REASON,
                    &backend_actor(),
                )?
            else {
                return Ok(None);
            };
            let agent = crate::db::orchestration::get_task_execution(
                &transaction,
                &interrupted.execution_id,
            )?
            .and_then(|execution| execution.worker_agent_type);
            transaction.commit()?;
            Ok(Some((
                interrupted.execution_id,
                interrupted.parent_discussion_id,
                agent,
            )))
        })
        .await;
    match parked {
        Ok(Some((execution_id, room, agent))) => {
            state
                .network_outage
                .mark_parked(&execution_id, agent, &room, Instant::now());
            tracing::warn!(
                dispatch_job_id = %job.id,
                execution_id = %execution_id,
                "task worker parked: its provider is unreachable (network outage)"
            );
            super::fail_dispatch_job_with_outcome_kind(
                state,
                job,
                "task-worker stopped: failure_kind=network_outage; its CLI could not reach the provider and Kronn's probe failed too, not a task failure. The execution is parked and resumes on its own once the provider answers.",
                crate::db::workflows::BatchChildOutcome::Failed,
                Some("network_outage"),
            )
            .await;
            true
        }
        Ok(None) => false,
        Err(error) => {
            tracing::error!(
                dispatch_job_id = %job.id,
                "parking a worker for a network outage failed, settled as an ordinary failure: {error:#}"
            );
            false
        }
    }
}

/// Runs [`network_outage_tick`] for the life of the backend, beside the
/// dispatcher: probes and resumes never delay a claim.
pub(super) fn spawn_network_outage_monitor(state: AppState) {
    tokio::spawn(async move {
        loop {
            // A pass that panics is logged; the next one still runs.
            let pass = state.clone();
            let ran = tokio::spawn(async move {
                network_outage_tick(&pass, Instant::now()).await;
            })
            .await;
            if let Err(error) = ran {
                tracing::error!("network-outage monitor pass failed: {error}");
            }
            tokio::time::sleep(MONITOR_PERIOD).await;
        }
    });
}

/// One pass over the executions parked for an outage: the due endpoints are
/// probed (each once), each execution whose endpoint answers or whose wait ran
/// out is resumed in launch order, one refused past [`outage::MAX_HOLD`] goes to
/// a person, and each principal room is told. Returns the agents whose queued
/// task workers must wait.
pub(crate) async fn network_outage_tick(state: &AppState, now: Instant) -> Vec<String> {
    let memory = &state.network_outage;
    let parked = match state
        .db
        .with_read_conn(crate::db::orchestration::list_network_outage_parked)
        .await
    {
        Ok(parked) => parked,
        Err(error) => {
            tracing::error!("network-outage scan failed: {error:#}");
            return memory.held_agents();
        }
    };
    let listed: Vec<(String, Option<String>, String)> = parked
        .iter()
        .map(|entry| {
            (
                entry.execution_id.clone(),
                entry.worker_agent_type.clone(),
                entry.parent_discussion_id.clone(),
            )
        })
        .collect();
    memory.sync_parked(&listed, now);
    if parked.is_empty() {
        return Vec::new();
    }
    let due = memory.due_endpoints(now);
    futures::future::join_all(due.iter().map(|endpoint| memory.probe(endpoint, now))).await;

    let mut resumed: Vec<(NetworkOutageParked, ResumeCause)> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for entry in &parked {
        let Some(cause) = memory.resume_due(&entry.execution_id, now) else {
            continue;
        };
        match resume_parked(state, &entry.execution_id).await {
            Ok(()) => {
                memory.resumed(&entry.execution_id, cause, now);
                resumed.push((entry.clone(), cause));
                gone.push(entry.execution_id.clone());
            }
            Err(error) => {
                let held = memory.held_for(&entry.execution_id, now);
                if held < outage::MAX_HOLD {
                    tracing::warn!(
                        execution_id = %entry.execution_id,
                        "parked execution not resumed yet, tried again after the next probe: {error}"
                    );
                    memory.resume_refused(&entry.execution_id, now);
                    continue;
                }
                match escalate_parked(state, entry, &error, held).await {
                    Ok(true) => {
                        memory.released(&entry.execution_id);
                        gone.push(entry.execution_id.clone());
                    }
                    Ok(false) => {}
                    Err(escalation) => {
                        tracing::error!(
                            execution_id = %entry.execution_id,
                            "a parked execution whose resume is refused could not be escalated: {escalation:#}"
                        );
                        memory.resume_refused(&entry.execution_id, now);
                    }
                }
            }
        }
    }

    for room in memory.rooms_to_announce(now) {
        let in_room: Vec<&NetworkOutageParked> = parked
            .iter()
            .filter(|entry| {
                entry.parent_discussion_id == room && !gone.contains(&entry.execution_id)
            })
            .collect();
        if in_room.is_empty() {
            continue;
        }
        let content = park_notice(&in_room, |id| {
            let held = memory.held(id)?;
            let probed = held
                .endpoint
                .as_ref()
                .and_then(|endpoint| memory.latest_probe(endpoint));
            Some((held, probed))
        });
        let first = in_room[0].execution_id.clone();
        if post_room_notice(state, &room, &first, "orch-network-outage-park", content).await {
            memory.announced(&room);
        }
    }

    let mut rooms: Vec<String> = Vec::new();
    for (entry, _) in &resumed {
        if !rooms.contains(&entry.parent_discussion_id) {
            rooms.push(entry.parent_discussion_id.clone());
        }
    }
    for room in rooms {
        let in_room: Vec<&(NetworkOutageParked, ResumeCause)> = resumed
            .iter()
            .filter(|(entry, _)| entry.parent_discussion_id == room)
            .collect();
        let first = in_room[0].0.execution_id.clone();
        post_room_notice(
            state,
            &room,
            &first,
            "orch-network-outage-resume",
            resume_notice(&in_room),
        )
        .await;
    }
    if !resumed.is_empty() {
        state.agent_dispatch_notify.notify_one();
    }
    memory.held_agents()
}

/// The real `/resume`; only a worker back at work counts as resumed.
async fn resume_parked(state: &AppState, execution_id: &str) -> Result<(), String> {
    let response = crate::api::orchestration::resume_execution(
        axum::extract::State(state.clone()),
        axum::extract::Path(execution_id.to_string()),
    )
    .await
    .0;
    if !response.success {
        return Err(response
            .error
            .unwrap_or_else(|| "the resume was refused".to_string()));
    }
    let id = execution_id.to_string();
    let status = state
        .db
        .with_read_conn(move |conn| {
            Ok(crate::db::orchestration::get_task_execution(conn, &id)?
                .map(|execution| execution.status))
        })
        .await
        .map_err(|error| error.to_string())?;
    match status {
        Some(TaskExecutionStatus::Working) => Ok(()),
        Some(other) => Err(format!(
            "the execution is {} after its resume",
            other.as_str()
        )),
        None => Err("the execution vanished".to_string()),
    }
}

fn minutes(duration: Duration) -> u64 {
    duration.as_secs().div_ceil(60)
}

/// A parked execution whose resume is still refused past the hold: handed to a
/// person (`Escalated`), with one notice, so it no longer holds anything.
/// `false` when it moved meanwhile.
async fn escalate_parked(
    state: &AppState,
    entry: &NetworkOutageParked,
    error: &str,
    held: Duration,
) -> anyhow::Result<bool> {
    let entry = entry.clone();
    let error = error.chars().take(400).collect::<String>();
    state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let Some(execution) =
                crate::db::orchestration::get_task_execution(&transaction, &entry.execution_id)?
            else {
                return Ok(false);
            };
            if execution.status != TaskExecutionStatus::Interrupted {
                return Ok(false);
            }
            let reason = format!(
                "{}: resume refused after {} min on hold: {error}",
                crate::db::orchestration::WORKER_NETWORK_OUTAGE_REASON,
                minutes(held)
            );
            if !crate::db::orchestration::transition_execution(
                &transaction,
                &entry.execution_id,
                TaskExecutionStatus::Escalated,
                &backend_actor(),
                serde_json::json!({ "recovery": "network_outage_escalated", "reason": reason }),
            )? {
                return Ok(false);
            }
            transaction.execute(
                "UPDATE task_execution_recovery SET recovery_action = ?2, recovery_reason = ?3, \
                 pending = 0, updated_at = ?4 WHERE task_execution_id = ?1",
                rusqlite::params![
                    entry.execution_id,
                    crate::models::ExecutionRecoveryAction::AwaitHuman.as_str(),
                    reason,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            let task = entry
                .task_reference
                .as_deref()
                .map(|reference| format!(" ({reference})"))
                .unwrap_or_default();
            let content = format!(
                "**Panne réseau — intervention requise**\n\nL'exécution `{}`{task} attend le réseau depuis {} min et sa reprise automatique est refusée : {error}\n\nKronn la passe en `Escalated` et ne la retient plus : reprenez-la (`task_exec_resume`), réassignez-la ou annulez-la.",
                entry.execution_id,
                minutes(held),
            );
            insert_room_notice(
                &transaction,
                &entry.parent_discussion_id,
                &entry.execution_id,
                "orch-network-outage-escalated",
                content,
            )?;
            transaction.commit()?;
            Ok(true)
        })
        .await
}

fn execution_label(entry: &NetworkOutageParked) -> String {
    match entry.task_reference.as_deref() {
        Some(reference) => format!("`{reference}` (exécution `{}`)", entry.execution_id),
        None => format!("exécution `{}`", entry.execution_id),
    }
}

/// One line per parked execution: where its provider is checked, or, when it
/// cannot be (no endpoint, an unprobeable route, a probe not trusted), the wait
/// of its own backoff step.
pub(super) fn park_notice(
    parked: &[&NetworkOutageParked],
    held_of: impl Fn(&str) -> Option<(outage::HeldExecution, Option<ProbeOutcome>)>,
) -> String {
    let lines: Vec<String> = parked
        .iter()
        .map(|entry| {
            let agent = entry.worker_agent_type.as_deref().unwrap_or("?");
            let held = held_of(&entry.execution_id);
            let checked = held.as_ref().and_then(|(held, probed)| {
                held.endpoint
                    .as_ref()
                    .filter(|_| !held.distrust_probe && *probed != Some(ProbeOutcome::Unprobeable))
            });
            match checked {
                Some(endpoint) => format!(
                    "- {} — `{agent}`, vérifié sur `{endpoint}`",
                    execution_label(entry)
                ),
                None => format!(
                    "- {} — `{agent}`, fournisseur non vérifiable : reprise après une attente de {} min",
                    execution_label(entry),
                    minutes(outage::unprobeable_backoff(
                        held.map_or(0, |(held, _)| held.backoff_step)
                    ))
                ),
            }
        })
        .collect();
    format!(
        "**Panne réseau — {} exécution(s) en attente**\n\nLe fournisseur de ces workers ne répond pas (DNS ou connexion) : ce n'est pas un échec de leurs tâches. Kronn a arrêté leurs workers et mis leurs exécutions en attente (`Interrupted`, raison `network_outage`) :\n{}\n\nLes workers en file sur le même fournisseur attendent aussi ; tout le reste continue. Kronn vérifie le fournisseur chaque minute et reprend ces exécutions dans leur ordre dès qu'il répond, au plus tard après {} min d'attente. Vous n'avez rien à faire.",
        parked.len(),
        lines.join("\n"),
        minutes(outage::MAX_HOLD),
    )
}

fn resume_notice(resumed: &[&(NetworkOutageParked, ResumeCause)]) -> String {
    let all_answered = resumed
        .iter()
        .all(|(_, cause)| *cause == ResumeCause::Reachable);
    let heading = if all_answered {
        format!(
            "**Panne réseau terminée — {} exécution(s) reprise(s)**",
            resumed.len()
        )
    } else {
        format!(
            "**Panne réseau — {} exécution(s) reprise(s) après attente**",
            resumed.len()
        )
    };
    let lines: Vec<String> = resumed
        .iter()
        .map(|(entry, cause)| {
            let label = execution_label(entry);
            match cause {
                ResumeCause::Reachable => format!("- {label} : le fournisseur répond de nouveau."),
                ResumeCause::Backoff(wait) => format!(
                    "- {label} : reprise après {} min d'attente ; le fournisseur n'a pas pu être vérifié.",
                    minutes(*wait)
                ),
                ResumeCause::Cap => format!(
                    "- {label} : reprise après {} min d'attente alors que le fournisseur ne répond toujours pas ; si la panne continue, son worker sera de nouveau mis en attente.",
                    minutes(outage::MAX_HOLD)
                ),
            }
        })
        .collect();
    format!(
        "{heading}\n\n{}\n\nLeurs workers redémarrent dans leurs sous-discussions.",
        lines.join("\n")
    )
}

fn insert_room_notice(
    transaction: &rusqlite::Connection,
    room: &str,
    execution_id: &str,
    kind: &str,
    content: String,
) -> anyhow::Result<()> {
    let parent = crate::db::discussions::get_discussion(transaction, room)?
        .context("principal room vanished before the network-outage notice")?;
    let target =
        crate::db::orchestration::principal_notice_target(transaction, execution_id, parent.agent)?;
    let message = crate::api::orchestration::orchestrator_message(
        format!(
            "{kind}:{execution_id}:{}",
            chrono::Utc::now().timestamp_millis()
        ),
        content,
    );
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        transaction,
        room,
        &message,
        &[target],
        &[],
        None,
    )?;
    Ok(())
}

async fn post_room_notice(
    state: &AppState,
    room: &str,
    execution_id: &str,
    kind: &'static str,
    content: String,
) -> bool {
    let (room, execution_id) = (room.to_string(), execution_id.to_string());
    let posted = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            insert_room_notice(&transaction, &room, &execution_id, kind, content)?;
            transaction.commit()?;
            Ok(())
        })
        .await;
    match posted {
        Ok(()) => true,
        Err(error) => {
            tracing::error!("network-outage notice could not be posted: {error:#}");
            false
        }
    }
}
