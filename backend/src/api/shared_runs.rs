use crate::{
    models::{ApiErrorCode, ApiResponse, MediaJobStatus, SharedRun},
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct ListRunsQuery {
    pub kind: Option<String>,
    pub source_id: Option<String>,
    pub project_id: Option<String>,
    pub discussion_id: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}
fn default_limit() -> u32 {
    50
}

pub async fn persist_and_broadcast(state: &AppState, run: SharedRun) -> anyhow::Result<()> {
    let saved = run.clone();
    state
        .db
        .with_conn(move |conn| crate::db::shared_runs::upsert(conn, &saved))
        .await?;
    let _ = state
        .ws_broadcast
        .send(crate::models::WsMessage::SharedRunUpdated { run_id: run.id });
    Ok(())
}

/// Single publication point for a media job: read the STORED job, project it,
/// persist and broadcast. Every durable transition goes through here, so a
/// caller can never persist a run without emitting the event a live view needs
/// — the two used to be separable, and the broadcast was simply forgotten.
pub async fn publish_media_job(state: &AppState, job_id: &str) -> anyhow::Result<()> {
    let lookup = job_id.to_string();
    let job = state
        .db
        .with_read_conn(move |conn| crate::db::media_jobs::get(conn, &lookup))
        .await?;
    let Some(job) = job else {
        // The job vanished (cascade delete): nothing to publish, and inventing
        // a run for it would leave a ghost in every live view.
        return Ok(());
    };
    let run = crate::db::shared_runs::media_run(&job);
    let published = persist_and_broadcast(state, run).await;

    // A finished generation added a file to the discussion. Without this the
    // assets tab and the message attachments only pick it up on a manual
    // reload, which for a 100 s video reads as "nothing happened".
    if let (MediaJobStatus::Completed, Some(discussion_id), Some(message_id)) = (
        job.status,
        job.discussion_id.as_deref(),
        job.message_id.as_deref(),
    ) {
        if job.context_file_id.is_some() {
            let _ = state
                .ws_broadcast
                .send(crate::models::WsMessage::ContextFilesChanged {
                    discussion_id: discussion_id.to_string(),
                    message_id: message_id.to_string(),
                });
        }
    }
    // The generation has settled, so anyone who asked to be told now is.
    if job.status.is_terminal() {
        if let Err(error) = wake_media_requester(state, &job).await {
            // The asset is published either way; only the notification failed.
            // Logged rather than propagated: losing the wake must not also lose
            // the run that did complete.
            tracing::warn!(job = %job.id, "media wake could not be scheduled: {error}");
        }
    }

    published
}

/// What the woken agent is told. A notification is not a request: it reports a
/// result and asks for nothing, and the wording says so, because a model that
/// reads "did not complete" as "try again" is how one sentence became ten jobs.
pub(crate) fn media_wake_reason(job: &crate::db::media_jobs::MediaJob) -> String {
    let (outcome, instruction) = match job.status {
        MediaJobStatus::Completed => (
            "is ready",
            "Read it with media_job_status and present it to the user.",
        ),
        _ => (
            "did not complete",
            "Read it with media_job_status and tell the user what happened. Do not retry, \
             change the parameters, switch connection or drop references: that is the \
             user's decision.",
        ),
    };
    format!(
        "The {} generation you asked to be called back on {outcome} (job {}). {instruction} \
         This is a notification, not a new request: start another generation only if it \
         builds on this result or the user asks again.",
        job.modality.as_str(),
        job.id,
    )
}

/// Wakes the agent that asked to be called back when this generation settled.
///
/// An agent used to get a job id and nothing else: to act on the result — feed
/// the picture into a clip, or simply report it — it had to poll and then
/// schedule its own wake, a full turn per step. Measured on a live room: one
/// image cost three turns of waiting.
///
/// Fires on failure too. An agent told only about successes waits for ever on a
/// generation the provider refused.
async fn wake_media_requester(
    state: &AppState,
    job: &crate::db::media_jobs::MediaJob,
) -> anyhow::Result<()> {
    let Some(discussion_id) = job.discussion_id.clone() else {
        return Ok(());
    };
    let job_id = job.id.clone();
    // Claimed, not read: `publish_media_job` runs on every state change and can
    // run twice for one settle. A session's request goes only once its message is
    // written, whose id already allows one.
    let Some(payload) = state
        .db
        .with_conn(move |conn| {
            let asked = crate::db::media_jobs::wake_request(conn, &job_id)?;
            match asked.as_deref().and_then(asking_cli) {
                Some(_) => Ok(asked),
                None => crate::db::media_jobs::take_wake_request(conn, &job_id),
            }
        })
        .await?
    else {
        return Ok(());
    };

    let owner = job.id.clone();
    let (asked, accepted) = state
        .db
        .with_read_conn(move |conn| {
            Ok((
                super::media_offer::open(conn, &owner)?.is_some(),
                super::media_offer::accepted(conn, &owner)?,
            ))
        })
        .await?;
    let mut reason = media_wake_reason(job);
    if asked {
        reason.push_str(super::media_offer::ASKED);
    }
    wake_requester(
        state,
        &discussion_id,
        &payload,
        reason,
        // The job id, so a republish cannot enqueue a second wake for one
        // generation even if the claim above were ever bypassed. A person sending it
        // to another source starts it anew.
        format!(
            "media-wake:{}{}",
            job.id,
            if accepted { ":paid" } else { "" }
        ),
    )
    .await?;
    if asking_cli(&payload).is_some() {
        let job_id = job.id.clone();
        state
            .db
            .with_conn(move |conn| crate::db::media_jobs::take_wake_request(conn, &job_id))
            .await?;
    }
    Ok(())
}

/// Tells the sessions an earlier attempt could not.
pub async fn tell_waiting_sessions(state: &AppState) -> anyhow::Result<()> {
    let ids = state
        .db
        .with_read_conn(crate::db::media_jobs::sessions_to_tell)
        .await?;
    for id in ids {
        let lookup = id.clone();
        let job = state
            .db
            .with_read_conn(move |conn| crate::db::media_jobs::get(conn, &lookup))
            .await?;
        if let Some(job) = job {
            if let Err(error) = wake_media_requester(state, &job).await {
                tracing::warn!(job = %id, "the session could not be told yet: {error}");
            }
        }
    }
    Ok(())
}

/// The command-line session a stored request names.
pub(super) fn asking_cli(payload: &str) -> Option<i64> {
    serde_json::from_str::<serde_json::Value>(payload).ok()?["cli_session_id"].as_i64()
}

/// What is stored to tell a joined command-line session, which no scheduler can start.
pub(super) fn cli_wake(session_pk: i64) -> String {
    serde_json::json!({ "cli_session_id": session_pk }).to_string()
}

/// One message addressed to the session: its open wait returns it, a closed one finds
/// it later. It owes no answer. Nothing is written once the session left the room.
async fn tell_cli_session(
    state: &AppState,
    discussion_id: &str,
    session: i64,
    text: String,
    dedupe_key: String,
) -> anyhow::Result<()> {
    let room = discussion_id.to_string();
    state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let known: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
                [&dedupe_key],
                |row| row.get(0),
            )?;
            let present =
                crate::db::discussion_sessions::still_in_room(&transaction, session, &room)?;
            let Some((session, agent_type)) = present.filter(|_| !known) else {
                return Ok(());
            };
            let target = crate::models::MessageTarget::cli(
                crate::db::discussions::parse_agent_type(&agent_type)?,
                session,
            );
            let message =
                crate::core::orchestration_messages::orchestrator_message(dedupe_key.clone(), text);
            crate::db::discussions::insert_message(&transaction, &room, &message)?;
            crate::db::discussions::replace_message_targets(&transaction, &dedupe_key, &[target])?;
            transaction.execute(
                "INSERT OR IGNORE INTO message_no_reply (message_id) VALUES (?1)",
                [&dedupe_key],
            )?;
            transaction.commit()?;
            Ok(())
        })
        .await
}

/// Schedules the turn that tells an agent its generations settled. `payload` is what
/// was stored when it asked to be told.
pub(super) async fn wake_requester(
    state: &AppState,
    discussion_id: &str,
    payload: &str,
    reason: String,
    dedupe_key: String,
) -> anyhow::Result<()> {
    let parsed: serde_json::Value = serde_json::from_str(payload)?;
    if let Some(session) = asking_cli(payload) {
        return tell_cli_session(state, discussion_id, session, reason, dedupe_key).await;
    }
    let agent_type: crate::models::AgentType =
        serde_json::from_value(parsed["agent_type"].clone())?;
    let source_dispatch_job_id = parsed["source_dispatch_job_id"]
        .as_str()
        .map(str::to_string);

    // A Stop that landed while this generation ran: the human withdrew the turn
    // that armed the wake, so the result is kept in the room but nobody is
    // called back. The claim above already consumed the request, so a late
    // callback cannot fire it later either.
    if let Some(dispatch_id) = source_dispatch_job_id.clone() {
        let stopped = state
            .db
            .with_read_conn(move |conn| {
                crate::api::media_request_guard::dispatch_was_stopped(conn, &dispatch_id)
            })
            .await?;
        if stopped {
            tracing::info!(wake = %dedupe_key, "media wake dropped: the turn that asked for it was stopped");
            return Ok(());
        }
    }

    crate::api::agent_jobs::schedule_media_wake(
        state,
        crate::api::agent_jobs::NativeAgentJobCaller {
            discussion_id,
            agent_type: &agent_type,
            source_dispatch_job_id: source_dispatch_job_id.as_deref(),
            workspace_root: None,
        },
        crate::models::ScheduleAgentWakeRequest {
            // The soonest the scheduler accepts: the thing being waited on has
            // already happened.
            delay_seconds: 1,
            reason,
            dedupe_key,
            task_execution_id: None,
        },
    )
    .await?;
    Ok(())
}

/// Scoping the run listing by project/discussion is only meaningful when the
/// caller's scope actually exists: an unknown id silently returning an empty
/// list would look identical to "this project/discussion has no runs yet",
/// which hides typos and stale ids from a rehydrating client. Fail closed
/// with an explicit error instead.
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListRunsQuery>,
) -> Json<ApiResponse<Vec<SharedRun>>> {
    if let Some(project_id) = query.project_id.clone() {
        match state
            .db
            .with_conn(move |conn| crate::db::projects::get_project(conn, &project_id))
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::ProjectMissing,
                    "Unknown project_id scope",
                ))
            }
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SharedRunRead,
                    format!("DB error: {error}"),
                ))
            }
        }
    }
    if let Some(discussion_id) = query.discussion_id.clone() {
        match state
            .db
            .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &discussion_id))
            .await
        {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscussionMissing,
                    "Unknown discussion_id scope",
                ))
            }
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::SharedRunRead,
                    format!("DB error: {error}"),
                ))
            }
        }
    }
    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::shared_runs::list(
                conn,
                query.kind.as_deref(),
                query.source_id.as_deref(),
                query.project_id.as_deref(),
                query.discussion_id.as_deref(),
                query.limit,
                query.offset,
            )
        })
        .await;
    match result {
        Ok(runs) => Json(ApiResponse::ok(runs)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SharedRunRead,
            format!("DB error: {error}"),
        )),
    }
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<SharedRun>> {
    match state
        .db
        .with_conn(move |conn| crate::db::shared_runs::get(conn, &id))
        .await
    {
        Ok(Some(run)) => Json(ApiResponse::ok(run)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::SharedRunMissing,
            "Run not found",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SharedRunRead,
            format!("DB error: {error}"),
        )),
    }
}

/// What a run produced — the discussions of its whole tree, each with its
/// agent's state and the beginning of its latest answer. Read on the
/// companion connection: an action card polls it while an agent works.
pub async fn outcome(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<crate::db::run_outcome::RunOutcome>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::run_outcome::for_run(conn, &id))
        .await
    {
        Ok(outcome) => Json(ApiResponse::ok(outcome)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SharedOutcome,
            format!("Unable to read run outcome: {error}"),
        )),
    }
}

/// The same projection for a launch whose result is a single discussion, such
/// as a Quick Prompt started from a card.
pub async fn discussion_outcome(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<crate::db::run_outcome::RunOutcome>> {
    match state
        .db
        .with_read_conn(move |conn| crate::db::run_outcome::for_discussion(conn, &id))
        .await
    {
        Ok(outcome) => Json(ApiResponse::ok(outcome)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::SharedOutcome,
            format!("Unable to read discussion outcome: {error}"),
        )),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::media_jobs::{self, Completion, NewMediaJob};
    use crate::models::{MediaModality, MediaParams, MediaRendered, WsMessage};
    use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
    use chrono::Utc;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    /// GET /api/runs and /api/runs/{id}: a projection an older build stored
    /// with a step's tool name and target serves neither.
    #[tokio::test]
    async fn the_run_routes_never_serve_a_legacy_activitys_name_or_target() {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory db"));
        let config = Arc::new(RwLock::new(crate::core::config::default_config()));
        let state = AppState::new_defaults(config, db, DEFAULT_MAX_CONCURRENT_AGENTS);
        state
            .db
            .with_conn(|conn| {
                let now = Utc::now();
                crate::db::shared_runs::upsert(
                    conn,
                    &SharedRun {
                        exec_details: None,
                        id: "legacy".into(),
                        kind: crate::models::SharedRunKind::Workflow,
                        source_id: "wf".into(),
                        project_id: None,
                        discussion_id: None,
                        status: crate::models::SharedRunStatus::Failed,
                        started_at: Some(now),
                        finished_at: Some(now),
                        duration_ms: Some(1),
                        result: Some(serde_json::json!({"steps": [{
                            "step_name": "build", "status": "Running", "output": "",
                            "duration_ms": 0,
                            "last_activity": {"tool": "hunter2-tool",
                                "target": "cat hunter2-target",
                                "at": "2026-10-01T00:00:00Z", "calls": 2}
                        }]})),
                        diagnostic: None,
                        created_at: now,
                        updated_at: now,
                    },
                )
            })
            .await
            .unwrap();
        let one = get(State(state.clone()), Path("legacy".into())).await.0;
        let all = list(
            State(state.clone()),
            Query(ListRunsQuery {
                kind: None,
                source_id: None,
                project_id: None,
                discussion_id: None,
                limit: 20,
                offset: 0,
            }),
        )
        .await
        .0;
        for served in [
            serde_json::to_string(&one).unwrap(),
            serde_json::to_string(&all).unwrap(),
        ] {
            assert!(served.contains("\"calls\":2"), "{served}");
            assert!(!served.contains("hunter2"), "{served}");
        }
    }

    #[tokio::test]
    async fn completing_a_media_job_tells_the_open_discussion_its_files_changed() {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory db"));
        let config = Arc::new(RwLock::new(crate::core::config::default_config()));
        let state = AppState::new_defaults(config, db, DEFAULT_MAX_CONCURRENT_AGENTS);

        let now = Utc::now();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at) \
                     VALUES ('d-1', 'Media', ?1, ?1)",
                    ["2026-09-01T09:00:00Z"],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
                     VALUES ('m-launch', 'd-1', 'User', 'un chat', ?1, 1)",
                    ["2026-09-01T09:00:00Z"],
                )?;
                crate::db::discussions::insert_context_file(
                    conn,
                    "file-1",
                    "d-1",
                    "image-abc.png",
                    "image/png",
                    1234,
                    "",
                    Some("/tmp/kronn-test/image-abc.png"),
                )?;
                media_jobs::insert(
                    conn,
                    NewMediaJob {
                        id: "job-1",
                        modality: MediaModality::Image,
                        connection_id: "conn-1",
                        model: "google/gemini-2.5-flash-image",
                        prompt: "un chat",
                        params: &MediaParams::default(),
                        discussion_id: Some("d-1"),
                        message_id: Some("m-launch"),
                        project_id: None,
                        scheduled_at: now,
                        deadline_at: now + chrono::Duration::minutes(20),
                    },
                    now,
                )?;
                media_jobs::complete(
                    conn,
                    "job-1",
                    Completion {
                        context_file_id: "file-1",
                        rendered: &MediaRendered::default(),
                        cost: None,
                        generation_id: None,
                        took_ms: None,
                    },
                    now,
                )?;
                Ok(())
            })
            .await
            .expect("seed");

        // Subscribed before publishing: the broadcast is not replayed, so a
        // late subscriber would see nothing and the test would prove nothing.
        let mut ws = state.ws_broadcast.subscribe();
        publish_media_job(&state, "job-1")
            .await
            .expect("publication");

        let mut refreshed = false;
        while let Ok(message) = ws.try_recv() {
            if let WsMessage::ContextFilesChanged {
                discussion_id,
                message_id,
            } = message
            {
                if discussion_id == "d-1" && message_id == "m-launch" {
                    refreshed = true;
                }
            }
        }
        assert!(
            refreshed,
            "a finished generation must announce the new file, or the assets tab \
             only shows it after a manual reload"
        );
    }

    #[tokio::test]
    async fn a_job_still_running_announces_no_file() {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory db"));
        let config = Arc::new(RwLock::new(crate::core::config::default_config()));
        let state = AppState::new_defaults(config, db, DEFAULT_MAX_CONCURRENT_AGENTS);
        let now = Utc::now();
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at) \
                     VALUES ('d-1', 'Media', ?1, ?1)",
                    ["2026-09-01T09:00:00Z"],
                )?;
                media_jobs::insert(
                    conn,
                    NewMediaJob {
                        id: "job-2",
                        modality: MediaModality::Video,
                        connection_id: "conn-1",
                        model: "bytedance/seedance-2.0-mini",
                        prompt: "un chat",
                        params: &MediaParams::default(),
                        discussion_id: Some("d-1"),
                        message_id: None,
                        project_id: None,
                        scheduled_at: now,
                        deadline_at: now + chrono::Duration::minutes(20),
                    },
                    now,
                )?;
                Ok(())
            })
            .await
            .expect("seed");

        let mut ws = state.ws_broadcast.subscribe();
        publish_media_job(&state, "job-2")
            .await
            .expect("publication");
        while let Ok(message) = ws.try_recv() {
            assert!(
                !matches!(message, WsMessage::ContextFilesChanged { .. }),
                "nothing was attached yet; announcing a file change would make \
                 the UI refetch for nothing"
            );
        }
    }
}
