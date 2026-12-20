//! KT-1777 — task workers parked for a network outage: the confirmation of a
//! CLI's transport report, the park, the monitor that probes the parked
//! executions' endpoints and resumes them, and the principal rooms' notices.

use crate::core::network_outage::{self as outage, ProbeOutcome, ResumeCause, TransportSignal};
use crate::core::room_lang::RoomLang;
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
        let lang = room_lang_of(state, &room).await;
        let content = park_notice(lang, &in_room, |id| {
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
        let lang = room_lang_of(state, &room).await;
        post_room_notice(
            state,
            &room,
            &first,
            "orch-network-outage-resume",
            resume_notice(lang, &in_room),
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
            let lang = crate::db::discussions::room_lang(&transaction, &entry.parent_discussion_id);
            let (id, wait) = (&entry.execution_id, minutes(held));
            let content = lang.pick(
                format!("**Panne réseau — intervention requise**\n\nL'exécution `{id}`{task} attend le réseau depuis {wait} min et sa reprise automatique est refusée : {error}\n\nKronn la passe en `Escalated` et ne la retient plus : reprenez-la (`task_exec_resume`), réassignez-la ou annulez-la."),
                format!("**Network outage — intervention required**\n\nExecution `{id}`{task} has been waiting for the network for {wait} min and its automatic resume is refused: {error}\n\nKronn moves it to `Escalated` and no longer holds it: resume it (`task_exec_resume`), reassign it or cancel it."),
                format!("**Caída de red — se requiere intervención**\n\nLa ejecución `{id}`{task} espera la red desde hace {wait} min y se rechaza su reanudación automática: {error}\n\nKronn la pasa a `Escalated` y ya no la retiene: reanúdela (`task_exec_resume`), reasígnela o cancélela."),
                format!("**网络中断 — 需要介入**\n\n执行 `{id}`{task} 已等待网络 {wait} 分钟，其自动恢复被拒绝：{error}\n\nKronn 将其置为 `Escalated`，不再保留：请恢复它（`task_exec_resume`）、重新分配或取消它。"),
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

fn execution_label(entry: &NetworkOutageParked, lang: RoomLang) -> String {
    let id = &entry.execution_id;
    match entry.task_reference.as_deref() {
        Some(reference) => lang.pick(
            format!("`{reference}` (exécution `{id}`)"),
            format!("`{reference}` (execution `{id}`)"),
            format!("`{reference}` (ejecución `{id}`)"),
            format!("`{reference}`（执行 `{id}`）"),
        ),
        None => lang.pick(
            format!("exécution `{id}`"),
            format!("execution `{id}`"),
            format!("ejecución `{id}`"),
            format!("执行 `{id}`"),
        ),
    }
}

/// One line per parked execution: where its provider is checked, or, when it
/// cannot be (no endpoint, an unprobeable route, a probe not trusted), the wait
/// of its own backoff step.
pub(super) fn park_notice(
    lang: RoomLang,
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
            let label = execution_label(entry, lang);
            match checked {
                Some(endpoint) => lang.pick(
                    format!("- {label} — `{agent}`, vérifié sur `{endpoint}`"),
                    format!("- {label} — `{agent}`, checked at `{endpoint}`"),
                    format!("- {label} — `{agent}`, verificado en `{endpoint}`"),
                    format!("- {label} — `{agent}`，已在 `{endpoint}` 检查"),
                ),
                None => {
                    let wait = minutes(outage::unprobeable_backoff(
                        held.map_or(0, |(held, _)| held.backoff_step),
                    ));
                    lang.pick(
                        format!("- {label} — `{agent}`, fournisseur non vérifiable : reprise après une attente de {wait} min"),
                        format!("- {label} — `{agent}`, provider cannot be checked: resumes after a wait of {wait} min"),
                        format!("- {label} — `{agent}`, proveedor no verificable: se reanuda tras una espera de {wait} min"),
                        format!("- {label} — `{agent}`，无法检查 provider：等待 {wait} 分钟后恢复"),
                    )
                }
            }
        })
        .collect();
    let (count, lines, hold) = (parked.len(), lines.join("\n"), minutes(outage::MAX_HOLD));
    lang.pick(
        format!("**Panne réseau — {count} exécution(s) en attente**\n\nLe fournisseur de ces workers ne répond pas (DNS ou connexion) : ce n'est pas un échec de leurs tâches. Kronn a arrêté leurs workers et mis leurs exécutions en attente (`Interrupted`, raison `network_outage`) :\n{lines}\n\nLes workers en file sur le même fournisseur attendent aussi ; tout le reste continue. Kronn vérifie le fournisseur chaque minute et reprend ces exécutions dans leur ordre dès qu'il répond, au plus tard après {hold} min d'attente. Vous n'avez rien à faire."),
        format!("**Network outage — {count} execution(s) waiting**\n\nThe provider of these workers does not answer (DNS or connection): this is not a failure of their tasks. Kronn stopped their workers and put their executions on hold (`Interrupted`, reason `network_outage`):\n{lines}\n\nWorkers queued on the same provider wait too; everything else goes on. Kronn checks the provider every minute and resumes these executions in order as soon as it answers, after {hold} min of waiting at most. You have nothing to do."),
        format!("**Caída de red — {count} ejecución(es) en espera**\n\nEl proveedor de estos workers no responde (DNS o conexión): no es un fallo de sus tareas. Kronn detuvo sus workers y puso sus ejecuciones en espera (`Interrupted`, motivo `network_outage`):\n{lines}\n\nLos workers en cola en el mismo proveedor también esperan; todo lo demás continúa. Kronn comprueba el proveedor cada minuto y reanuda estas ejecuciones en orden en cuanto responde, como máximo tras {hold} min de espera. No tiene nada que hacer."),
        format!("**网络中断 — {count} 个执行在等待**\n\n这些 worker 的 provider 没有响应（DNS 或连接）：这不是它们任务的失败。Kronn 已停止它们的 worker，并将其执行置于等待状态（`Interrupted`，原因 `network_outage`）：\n{lines}\n\n排在同一 provider 上的 worker 也在等待；其余一切照常。Kronn 每分钟检查一次 provider，并在其恢复响应后按顺序恢复这些执行，最多等待 {hold} 分钟。您无需做任何事。"),
    )
}

fn resume_notice(lang: RoomLang, resumed: &[&(NetworkOutageParked, ResumeCause)]) -> String {
    let all_answered = resumed
        .iter()
        .all(|(_, cause)| *cause == ResumeCause::Reachable);
    let count = resumed.len();
    let heading = if all_answered {
        lang.pick(
            format!("**Panne réseau terminée — {count} exécution(s) reprise(s)**"),
            format!("**Network outage over — {count} execution(s) resumed**"),
            format!("**Caída de red terminada — {count} ejecución(es) reanudada(s)**"),
            format!("**网络中断已结束 — 已恢复 {count} 个执行**"),
        )
    } else {
        lang.pick(
            format!("**Panne réseau — {count} exécution(s) reprise(s) après attente**"),
            format!("**Network outage — {count} execution(s) resumed after waiting**"),
            format!("**Caída de red — {count} ejecución(es) reanudada(s) tras la espera**"),
            format!("**网络中断 — 等待后已恢复 {count} 个执行**"),
        )
    };
    let lines: Vec<String> = resumed
        .iter()
        .map(|(entry, cause)| {
            let label = execution_label(entry, lang);
            match cause {
                ResumeCause::Reachable => lang.pick(
                    format!("- {label} : le fournisseur répond de nouveau."),
                    format!("- {label}: the provider answers again."),
                    format!("- {label}: el proveedor vuelve a responder."),
                    format!("- {label}：provider 已重新响应。"),
                ),
                ResumeCause::Backoff(wait) => {
                    let wait = minutes(*wait);
                    lang.pick(
                        format!("- {label} : reprise après {wait} min d'attente ; le fournisseur n'a pas pu être vérifié."),
                        format!("- {label}: resumed after {wait} min of waiting; the provider could not be checked."),
                        format!("- {label}: reanudada tras {wait} min de espera; no se pudo verificar el proveedor."),
                        format!("- {label}：等待 {wait} 分钟后恢复；无法检查 provider。"),
                    )
                }
                ResumeCause::Cap => {
                    let hold = minutes(outage::MAX_HOLD);
                    lang.pick(
                        format!("- {label} : reprise après {hold} min d'attente alors que le fournisseur ne répond toujours pas ; si la panne continue, son worker sera de nouveau mis en attente."),
                        format!("- {label}: resumed after {hold} min of waiting although the provider still does not answer; if the outage goes on, its worker will be put on hold again."),
                        format!("- {label}: reanudada tras {hold} min de espera aunque el proveedor sigue sin responder; si la caída continúa, su worker volverá a ponerse en espera."),
                        format!("- {label}：等待 {hold} 分钟后恢复，但 provider 仍未响应；如果中断持续，其 worker 将再次进入等待。"),
                    )
                }
            }
        })
        .collect();
    let lines = lines.join("\n");
    lang.pick(
        format!("{heading}\n\n{lines}\n\nLeurs workers redémarrent dans leurs sous-discussions."),
        format!("{heading}\n\n{lines}\n\nTheir workers restart in their child discussions."),
        format!("{heading}\n\n{lines}\n\nSus workers se reinician en sus subdiscusiones."),
        format!("{heading}\n\n{lines}\n\n它们的 worker 会在各自的子讨论中重新启动。"),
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

async fn room_lang_of(state: &AppState, room: &str) -> RoomLang {
    let room = room.to_string();
    state
        .db
        .with_read_conn(move |conn| Ok(crate::db::discussions::room_lang(conn, &room)))
        .await
        .unwrap_or_default()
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
