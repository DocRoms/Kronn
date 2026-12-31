//! Several generations asked in one call (KT-2757): checked as a whole, written in
//! one transaction, followed by one id, told once at the end.
//!
//! The end is closed by the worker's loop, never by the job that settles last: two
//! jobs settling together, or a restart in between, still give one notice.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::Json;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;

use super::media::{self, GenerateMediaRequest, GenerateMediaResponse, MediaJobView, Prepared};
use super::media_offer::MediaOffer;
use super::media_request_guard::{self as guard, LimitReached, Requester, MAX_LOCAL_JOBS};
use crate::core::contact_sheet::{self, Cell};
use crate::db::media_batches::{self, Again, MediaBatch, NewMediaBatch, NOT_SENT};
use crate::db::media_jobs::{self, MediaJob, NewMediaJob};
use crate::models::{ApiErrorCode, ApiResponse, MediaJobStatus, MediaModality, MAX_MEDIA_SEED};
use crate::AppState;

const ID_PREFIX: &str = "mbatch-";

/// The agent to tell, and the limits it is held to.
#[derive(Default)]
pub struct Launcher {
    /// None for a person.
    pub requester: Option<Requester>,
    /// What [`super::shared_runs`] needs to wake it once everything settled.
    pub wake: Option<String>,
    /// The source this request already uses, when the call names none.
    pub pinned_connection: Option<String>,
    /// Proves which command-line session resumes a batch, to tell it the end.
    pub session: Option<crate::db::discussion_sessions::SessionCredential>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaBatchStatus {
    Running,
    Completed,
    /// Settled with at least one result missing.
    Incomplete,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct MediaBatchItem {
    /// From 1, the number written on the contact sheet.
    pub index: u32,
    pub job_id: String,
    pub prompt: String,
    pub status: MediaJobStatus,
    pub connection_id: String,
    /// The sources it was asked on first and that could not serve it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub moved_from: Vec<String>,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub seed: Option<u64>,
    /// How long the source worked on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub took_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context_file_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub library: Option<crate::models::LibraryPlace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct MediaBatchView {
    pub batch_id: String,
    pub discussion_id: String,
    pub message_id: String,
    pub modality: MediaModality,
    pub status: MediaBatchStatus,
    pub total: u32,
    pub done: u32,
    /// Tried and not produced.
    pub failed: u32,
    /// Never sent: stopped, cancelled, or held back because the source broke.
    pub not_sent: u32,
    /// How many a resume would ask again. The others may already be billed.
    pub resumable: u32,
    /// The other sources a person is asked to choose from, with their price.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub paid_offer: Option<MediaOffer>,
    /// One picture that shows them all, once settled.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub contact_sheet_file_id: Option<String>,
    pub items: Vec<MediaBatchItem>,
}

/// What a launch answers: a job, or a batch when a list was given.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Launched {
    One(GenerateMediaResponse),
    Batch(Box<MediaBatchView>),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Followed {
    One(Box<MediaJobView>),
    Batch(Box<MediaBatchView>),
}

fn lift<A: Serialize, B: Serialize>(
    mut answer: ApiResponse<A>,
    into: impl FnOnce(A) -> B,
) -> ApiResponse<B> {
    let data = answer.data.take().map(into);
    answer.carrying(data)
}

fn refuse<T: Serialize>(code: ApiErrorCode, message: impl Into<String>) -> ApiResponse<T> {
    ApiResponse::err_coded(code, message.into())
}

/// Whether an id names a batch rather than one of its jobs (`<batch>-<index>`).
pub fn is_batch_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && !rest.contains('-'))
}

/// The id this request always gets: a call sent again finds the first one by it.
pub fn batch_id(discussion_id: &str, key: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"kronn-media-batch-v1\0");
    digest.update(discussion_id.as_bytes());
    digest.update(b"\0");
    digest.update(key.as_bytes());
    let hex: String = digest
        .finalize()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{ID_PREFIX}{hex}")
}

/// The request as it was asked. Compared as text when the same key comes back.
fn asked(req: &GenerateMediaRequest) -> String {
    serde_json::json!({
        "connection_id": req.connection_id,
        "model": req.model,
        "modality": req.modality,
        "prompts": req.prompts,
        "duration_secs": req.duration_secs,
        "resolution": req.resolution,
        "aspect_ratio": req.aspect_ratio,
        "generate_audio": req.generate_audio,
        "transparent_background": req.transparent_background,
        "seed": req.seed,
        "negative_prompt": req.negative_prompt,
        "seamless": req.seamless,
        "reference_asset_ids": req.reference_asset_ids,
        "reference_asset_id": req.reference_asset_id,
        "reference_mode": req.reference_mode,
    })
    .to_string()
}

/// A billed source accepted this job and never said it failed: Kronn lost sight of it (its
/// key was removed, the time ran out). It may be made and billed, so it is never sent again.
pub fn to_follow(job: &MediaJob) -> bool {
    job.connection_id != crate::core::comfyui::CONNECTION_ID
        && !job.source_failed
        && job
            .provider_job_id
            .as_deref()
            .is_some_and(|handle| !handle.is_empty())
}

/// May this job be resumed without paying twice? On a billed source: what was never
/// sent, what the source itself said it failed, and what it only has to be asked about.
fn resumable(job: &MediaJob) -> bool {
    let error = job.last_error.as_deref().unwrap_or_default();
    match job.status {
        // Cancelled one by one: someone did not want that one.
        MediaJobStatus::Cancelled => error.starts_with(NOT_SENT),
        MediaJobStatus::Failed | MediaJobStatus::TimedOut => {
            job.connection_id == crate::core::comfyui::CONNECTION_ID
                || job.submit_attempted_at.is_none()
                || job.source_failed
                || to_follow(job)
        }
        _ => false,
    }
}

fn view_of(
    batch: &MediaBatch,
    items: Vec<(u32, MediaJob)>,
    paid_offer: Option<MediaOffer>,
) -> MediaBatchView {
    let count = |wanted: &dyn Fn(&MediaJob) -> bool| {
        items.iter().filter(|(_, job)| wanted(job)).count() as u32
    };
    let never_sent = |job: &MediaJob| {
        !job.status.is_active()
            && job
                .last_error
                .as_deref()
                .is_some_and(|error| error.starts_with(NOT_SENT))
    };
    let done = count(&|job| job.status == MediaJobStatus::Completed);
    let not_sent = count(&never_sent);
    let settled = count(&|job| job.status.is_terminal());
    MediaBatchView {
        batch_id: batch.id.clone(),
        discussion_id: batch.discussion_id.clone(),
        message_id: batch.message_id.clone(),
        modality: batch.modality,
        // Until it is closed, its contact sheet is not there yet.
        status: match (batch.closed, done == batch.total) {
            (false, _) => MediaBatchStatus::Running,
            (true, true) => MediaBatchStatus::Completed,
            (true, false) => MediaBatchStatus::Incomplete,
        },
        total: batch.total,
        done,
        failed: settled - done - not_sent,
        not_sent,
        resumable: count(&resumable),
        paid_offer,
        contact_sheet_file_id: batch.sheet_file_id.clone(),
        items: items
            .into_iter()
            .map(|(index, job)| MediaBatchItem {
                index,
                job_id: job.id,
                prompt: job.prompt,
                status: job.status,
                connection_id: job.connection_id,
                moved_from: job.params.fallback_from,
                model: job.model,
                seed: job.recipe.as_ref().and_then(|recipe| recipe.seed),
                took_ms: job.recipe.as_ref().and_then(|recipe| recipe.took_ms),
                context_file_id: job.context_file_id,
                library: None,
                cost_usd: job.cost.map(|cost| cost.cost_usd),
                last_error: job.last_error,
            })
            .collect(),
    }
}

fn load(conn: &Connection, id: &str) -> anyhow::Result<Option<(MediaBatch, MediaBatchView)>> {
    let Some(batch) = media_batches::get(conn, id)? else {
        return Ok(None);
    };
    let mut view = view_of(
        &batch,
        media_batches::items(conn, id)?,
        super::media_offer::open(conn, id)?,
    );
    for item in &mut view.items {
        item.library = crate::db::assets::place_of_job(conn, &item.job_id)?;
    }
    Ok(Some((batch, view)))
}

/// How each of these jobs starts again on the source it was on.
fn again(jobs: &[MediaJob], now: DateTime<Utc>) -> Vec<Again> {
    jobs.iter()
        .enumerate()
        .map(|(at, job)| {
            let budget = if job.connection_id == crate::core::comfyui::CONNECTION_ID {
                crate::agents::media_worker::LOCAL_DEADLINE
            } else {
                crate::agents::media_worker::DEFAULT_DEADLINE
            };
            Again {
                job: job.id.clone(),
                deadline: deadline(now, budget, at),
                follow: to_follow(job),
            }
        })
        .collect()
}

/// The jobs of a batch that may be asked again.
pub fn missing(conn: &Connection, id: &str) -> anyhow::Result<Vec<MediaJob>> {
    Ok(media_batches::items(conn, id)?
        .into_iter()
        .map(|(_, job)| job)
        .filter(resumable)
        .collect())
}

/// Those another source could make without anything being paid twice.
pub fn to_pay_elsewhere(conn: &Connection, id: &str) -> anyhow::Result<Vec<MediaJob>> {
    let mut missing = missing(conn, id)?;
    missing.retain(|job| !to_follow(job));
    Ok(missing)
}

/// Those whose source only has to be asked what became of them.
pub fn followed(conn: &Connection, id: &str, now: DateTime<Utc>) -> anyhow::Result<Vec<Again>> {
    let mut missing = missing(conn, id)?;
    missing.retain(to_follow);
    Ok(again(&missing, now))
}

async fn read(state: &AppState, id: &str) -> anyhow::Result<Option<(MediaBatch, MediaBatchView)>> {
    let id = id.to_string();
    state.db.with_read_conn(move |conn| load(conn, &id)).await
}

/// The batch this very request already started, if any: read before any limit or
/// check, so a call sent again after a lost answer gets its jobs back even when one
/// of them failed or its source is gone.
pub async fn replayed(
    state: &AppState,
    req: &GenerateMediaRequest,
) -> Option<ApiResponse<MediaBatchView>> {
    let key = req.idempotency_key.as_deref().map(str::trim)?;
    let id = batch_id(req.discussion_id.as_deref()?, key);
    match read(state, &id).await {
        Ok(None) => None,
        Ok(Some((batch, view))) if batch.request_json == asked(req) => Some(ApiResponse::ok(view)),
        Ok(Some(_)) => Some(refuse(
            ApiErrorCode::MediaRequestKey,
            "idempotency_key was already used for a different media request",
        )),
        Err(error) => Some(refuse(
            ApiErrorCode::MediaQueueFailed,
            format!("failed to check idempotency key: {error}"),
        )),
    }
}

struct Item {
    job_id: String,
    prompt: String,
    params: crate::models::MediaParams,
    recipe: crate::models::MediaRecipe,
    deadline: DateTime<Utc>,
}

struct Write {
    id: String,
    request_json: String,
    discussion_id: String,
    source_message_id: Option<String>,
    modality: MediaModality,
    connection_id: String,
    model: String,
    items: Vec<Item>,
    session_credential: Option<crate::db::discussion_sessions::SessionCredential>,
    launcher: Launcher,
    local_limit: usize,
}

/// The whole batch or nothing: the limit, its message, its row and its jobs.
fn write(conn: &Connection, batch: Write, now: DateTime<Utc>) -> anyhow::Result<()> {
    use rusqlite::OptionalExtension;
    let transaction = conn.unchecked_transaction()?;
    let project_id = transaction
        .query_row(
            "SELECT project_id FROM discussions WHERE id = ?1",
            [&batch.discussion_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("unknown discussion: {}", batch.discussion_id))?;
    if let Some(source) = batch.source_message_id.as_deref() {
        let belongs: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1 AND discussion_id = ?2)",
            [source, batch.discussion_id.as_str()],
            |row| row.get(0),
        )?;
        anyhow::ensure!(belongs, "source message does not belong to discussion");
    }
    if let Some(requester) = &batch.launcher.requester {
        guard::reserve(
            &transaction,
            requester,
            &batch.discussion_id,
            &batch.connection_id,
            batch.items.len(),
            batch.local_limit,
        )?;
    }
    let root = match &batch.launcher.requester {
        Some(Requester::Request(root)) => Some(root.as_str()),
        _ => None,
    };
    let text = batch
        .items
        .iter()
        .enumerate()
        .map(|(at, item)| format!("{}. {}", at + 1, item.prompt))
        .collect::<Vec<_>>()
        .join("\n");
    let (message_id, message) =
        media::build_prompt_message(&text, now, batch.source_message_id.clone(), &batch.id);
    let session = media::asking_session(
        &transaction,
        batch.session_credential.as_ref(),
        &batch.discussion_id,
    )?;
    media::insert_prompt_message(&transaction, &batch.discussion_id, message, session)?;
    let told = session.map(super::shared_runs::cli_wake);
    media_batches::insert(
        &transaction,
        NewMediaBatch {
            id: &batch.id,
            discussion_id: &batch.discussion_id,
            message_id: &message_id,
            modality: batch.modality,
            request_json: &batch.request_json,
            request_root_id: root,
            total: batch.items.len() as u32,
            wake_agent_json: batch.launcher.wake.as_deref().or(told.as_deref()),
        },
        now,
    )?;
    let owner = crate::db::discussion_sessions::launch_owner(
        &transaction,
        batch.session_credential.as_ref(),
        None,
    )?;
    for (at, item) in batch.items.iter().enumerate() {
        media_jobs::insert(
            &transaction,
            NewMediaJob {
                id: &item.job_id,
                modality: batch.modality,
                connection_id: &batch.connection_id,
                model: &batch.model,
                prompt: &item.prompt,
                params: &item.params,
                discussion_id: Some(&batch.discussion_id),
                message_id: Some(&message_id),
                project_id: project_id.as_deref(),
                scheduled_at: now,
                deadline_at: item.deadline,
            },
            now,
        )?;
        media_jobs::set_recipe(&transaction, &item.job_id, &item.recipe)?;
        media_batches::add_job(&transaction, &item.job_id, &batch.id, at as u32 + 1)?;
        if let Some(root) = root {
            media_jobs::set_request_root(&transaction, &item.job_id, root)?;
        }
        if let Some(owner) = &owner {
            transaction.execute(
                "UPDATE media_jobs SET launch_cli_session_id = ?1 WHERE id = ?2",
                rusqlite::params![owner, item.job_id],
            )?;
        }
    }
    transaction.commit()?;
    Ok(())
}

/// The end of the `at`-th job to run: those before it take their time first.
pub(super) fn deadline(
    now: DateTime<Utc>,
    budget: std::time::Duration,
    at: usize,
) -> DateTime<Utc> {
    let turns = at as u32 / media_batches::IN_FLIGHT + 1;
    now + chrono::Duration::from_std(budget * turns).unwrap_or(chrono::Duration::minutes(90))
}

pub(super) async fn publish(state: &AppState, jobs: &[String]) {
    for job in jobs {
        if let Err(error) = super::shared_runs::publish_media_job(state, job).await {
            tracing::warn!(%job, "media run publication failed: {error}");
        }
    }
}

pub async fn launch(
    state: &AppState,
    mut req: GenerateMediaRequest,
    launcher: Launcher,
) -> ApiResponse<MediaBatchView> {
    let options = |message: String| refuse(ApiErrorCode::MediaOptions, message);
    let saved = |model: &str| model.trim().starts_with(crate::models::GRAPH_MODEL_PREFIX);
    if req.model.as_deref().is_some_and(saved) {
        return options("a saved workflow makes one result per call, without `prompts`".into());
    }
    if !req.prompt.trim().is_empty() {
        return options("give either `prompt` or `prompts`, not both".into());
    }
    let prompts: Vec<String> = req
        .prompts
        .iter()
        .map(|prompt| prompt.trim().to_string())
        .collect();
    if let Some(at) = prompts.iter().position(String::is_empty) {
        return refuse(
            ApiErrorCode::MediaPrompt,
            format!("text {} of `prompts` is empty", at + 1),
        );
    }
    if prompts.len() > MAX_LOCAL_JOBS {
        return options(format!("`prompts` holds at most {MAX_LOCAL_JOBS} texts"));
    }
    let Some(discussion_id) = req.discussion_id.clone() else {
        return options("a list of `prompts` needs the discussion its results land in".into());
    };
    if req
        .seed
        .is_some_and(|seed| seed > MAX_MEDIA_SEED - (prompts.len() as u64).saturating_sub(1))
    {
        return options(format!(
            "each text takes the next seed, so `seed` must leave room for {} of them under {MAX_MEDIA_SEED}",
            prompts.len()
        ));
    }
    let key = req
        .idempotency_key
        .as_deref()
        .map(str::trim)
        .map(str::to_string);
    if key
        .as_ref()
        .is_some_and(|key| !(8..=200).contains(&key.len()))
    {
        return refuse(
            ApiErrorCode::MediaRequestKey,
            "idempotency_key must contain between 8 and 200 bytes",
        );
    }
    if let Some(answer) = replayed(state, &req).await {
        return answer;
    }
    let request_json = asked(&req);
    let named = req.connection_id.clone();
    if let Some(pinned) = &launcher.pinned_connection {
        req.connection_id = Some(pinned.clone());
    }
    let Prepared {
        connection,
        model,
        params,
        budget,
    } = match media::prepare(state, &req).await {
        Ok(prepared) => prepared,
        Err(refused) => return refused.into_response(),
    };
    req.connection_id = named;

    let id = batch_id(
        &discussion_id,
        &key.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
    );
    let now = Utc::now();
    let job_id = |at: usize| format!("{id}-{}", at + 1);
    // Only the seed changes from one text to the next.
    let recipe = super::media_recipe::resolve(
        state,
        &connection.id,
        req.modality,
        &model,
        &params,
        &job_id(0),
    )
    .await;
    let items = prompts
        .into_iter()
        .enumerate()
        .map(|(at, prompt)| {
            let seed = params.seed.map(|seed| seed + at as u64);
            let mut params = params.clone();
            let mut recipe = recipe.clone();
            params.seed = seed;
            recipe.seed = recipe
                .seed
                .map(|_| seed.unwrap_or_else(|| crate::core::comfyui::seed_for(&job_id(at))));
            Item {
                job_id: job_id(at),
                prompt,
                params,
                recipe,
                deadline: deadline(now, budget, at),
            }
        })
        .collect::<Vec<_>>();
    let jobs: Vec<String> = items.iter().map(|item| item.job_id.clone()).collect();
    let batch = Write {
        id: id.clone(),
        request_json,
        discussion_id,
        source_message_id: req.message_id.clone(),
        modality: req.modality,
        connection_id: connection.id,
        model,
        items,
        session_credential: req.session_credential.clone(),
        launcher,
        local_limit: guard::local_limit(state).await,
    };
    if let Err(error) = state
        .db
        .with_conn(move |conn| write(conn, batch, now))
        .await
    {
        // The same call twice at once: the one that wrote second reads the first, even
        // when the first took the last places.
        return match replayed(state, &req).await {
            Some(answer) => answer,
            None if error.is::<LimitReached>() => options(error.to_string()),
            None => refuse(
                ApiErrorCode::MediaQueueFailed,
                format!("failed to queue the batch: {error}"),
            ),
        };
    }
    publish(state, &jobs).await;
    answer(state, &id).await
}

async fn answer(state: &AppState, id: &str) -> ApiResponse<MediaBatchView> {
    match read(state, id).await {
        Ok(Some((_, view))) => ApiResponse::ok(view),
        Ok(None) => refuse(
            ApiErrorCode::MediaJobMissing,
            format!("unknown media batch: {id}"),
        ),
        Err(error) => refuse(
            ApiErrorCode::MediaJobRead,
            format!("failed to read the batch: {error}"),
        ),
    }
}

/// Asks again what is missing, with the texts, options and seeds of the first time.
/// What was produced is kept.
pub async fn resume(state: &AppState, id: &str, launcher: Launcher) -> ApiResponse<MediaBatchView> {
    let options = |message: String| refuse(ApiErrorCode::MediaOptions, message);
    let (batch, view) = match read(state, id).await {
        Ok(Some(found)) => found,
        _ => return answer(state, id).await,
    };
    if !batch.closed {
        // A resume sent twice, or one that came before the end.
        return ApiResponse::ok(view);
    }
    if let (Some(Requester::Request(root)), Some(first)) =
        (&launcher.requester, &batch.request_root_id)
    {
        if root == first {
            return options(
                "this batch did not complete within the same request: report it to the user, who \
                 decides whether the missing ones are asked again"
                    .into(),
            );
        }
    }
    if view.resumable == 0 {
        return options(if view.done == view.total {
            "nothing is missing in this batch".into()
        } else {
            "nothing can be asked again safely: the missing ones may already be billed, or were \
             cancelled one by one"
                .into()
        });
    }
    let now = Utc::now();
    let local_limit = guard::local_limit(state).await;
    let id_owned = id.to_string();
    let resumed = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            super::media_offer::withdraw(&transaction, &id_owned)?;
            let missing = missing(&transaction, &id_owned)?;
            if let Some(requester) = &launcher.requester {
                for local in [true, false] {
                    let of_source: Vec<&MediaJob> = missing
                        .iter()
                        .filter(|job| {
                            (job.connection_id == crate::core::comfyui::CONNECTION_ID) == local
                        })
                        .collect();
                    if let Some(first) = of_source.first() {
                        guard::reserve(
                            &transaction,
                            requester,
                            &batch.discussion_id,
                            &first.connection_id,
                            of_source.len(),
                            local_limit,
                        )?;
                    }
                }
            }
            let jobs = again(&missing, now);
            let root = match &launcher.requester {
                Some(Requester::Request(root)) => Some(root.as_str()),
                _ => None,
            };
            let told = media::asking_session(
                &transaction,
                launcher.session.as_ref(),
                &batch.discussion_id,
            )?
            .map(super::shared_runs::cli_wake);
            media_batches::reopen(
                &transaction,
                &id_owned,
                &jobs,
                root,
                launcher.wake.as_deref().or(told.as_deref()),
                now,
            )?;
            transaction.commit()?;
            Ok(jobs.into_iter().map(|again| again.job).collect::<Vec<_>>())
        })
        .await;
    match resumed {
        Ok(jobs) => publish(state, &jobs).await,
        Err(error) if error.is::<LimitReached>() => return options(error.to_string()),
        Err(error) => {
            return refuse(
                ApiErrorCode::MediaQueueFailed,
                format!("failed to resume the batch: {error}"),
            )
        }
    }
    answer(state, id).await
}

/// Before the worker sends anything: the rest of a local batch whose source broke
/// is held back, to be resumed once it works again.
pub async fn hold_back(state: &AppState, now: DateTime<Utc>) -> anyhow::Result<()> {
    let held = state
        .db
        .with_conn(move |conn| {
            media_batches::hold_back(
                conn,
                crate::core::comfyui::CONNECTION_ID,
                crate::core::comfyui::is_down,
                now,
            )
        })
        .await?;
    publish(state, &held).await;
    Ok(())
}

/// Ends every batch with nothing left to run: contact sheet, then notice, then the
/// mark that says both are done. `refused` tells a source that turned a job away, by its
/// connection and its error, from a job that failed.
pub async fn close_finished(
    state: &AppState,
    refused: fn(&str, &str) -> bool,
) -> anyhow::Result<()> {
    let finished = state.db.with_read_conn(media_batches::finished).await?;
    for id in finished {
        let Some((mut batch, view)) = read(state, &id).await? else {
            continue;
        };
        match draw_sheet(state, &batch, &view).await {
            Ok(Some(file)) => batch.sheet_file_id = Some(file),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(batch = %id, "the contact sheet could not be made: {error}")
            }
        }
        let missing_of = id.clone();
        let missing = state
            .db
            .with_read_conn(move |conn| to_pay_elsewhere(conn, &missing_of))
            .await?;
        // A result that failed by itself would fail elsewhere too, and be billed.
        let source_stopped = missing.iter().any(|job| {
            let error = job.last_error.as_deref().unwrap_or_default();
            refused(&job.connection_id, error)
                || error
                    .strip_prefix(NOT_SENT)
                    .is_some_and(|why| why.starts_with(media_batches::SOURCE_STOPPED))
        });
        let wake = batch.wake_agent_json.clone();
        let offered = source_stopped
            && super::media_offer::propose(state, &id, &missing, wake)
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(batch = %id, "no other source could be offered: {error}");
                    false
                });
        if let Some(payload) = batch.wake_agent_json.as_deref() {
            if let Err(error) = super::shared_runs::wake_requester(
                state,
                &batch.discussion_id,
                payload,
                notice(&view, batch.sheet_file_id.as_deref(), offered),
                format!("media-wake:{id}:{}", batch.round),
            )
            .await
            {
                // The results are in the room either way.
                tracing::warn!(batch = %id, "media wake could not be scheduled: {error}");
                // A session is told by one message: the batch stays open until it is written.
                if super::shared_runs::asking_cli(payload).is_some() {
                    continue;
                }
            }
        }
        let round = batch.round;
        state
            .db
            .with_conn(move |conn| media_batches::close(conn, &id, round, Utc::now()))
            .await?;
    }
    Ok(())
}

/// What the agent is told, once, with the exact count.
fn notice(view: &MediaBatchView, sheet: Option<&str>, offered: bool) -> String {
    let mut text = format!(
        "{} of the {} {}s you asked for in one call are done (batch {}).",
        view.done,
        view.total,
        view.modality.as_str(),
        view.batch_id,
    );
    if view.failed > 0 {
        text.push_str(&format!(" {} failed.", view.failed));
    }
    if view.not_sent > 0 {
        text.push_str(&format!(" {} were not sent.", view.not_sent));
    }
    let first_error = view
        .items
        .iter()
        .find(|item| item.status != MediaJobStatus::Completed)
        .and_then(|item| item.last_error.as_deref());
    if let Some(error) = first_error {
        let error: String = error.chars().take(300).collect();
        text.push_str(&format!(" First reason: {error}."));
    }
    text.push_str(" Read it with media_job_status, `job_id` being the batch id.");
    if let Some(sheet) = sheet {
        text.push_str(&format!(
            " One picture shows them all: context file {sheet}."
        ));
    }
    text.push_str(if view.done == view.total {
        " Present the results to the user."
    } else {
        " Present what is done and tell the user what is missing. Do not generate again on your \
         own: if the user asks for the missing ones, media_generate with `resume_batch` does only \
         those."
    });
    if offered {
        text.push_str(super::media_offer::ASKED);
    }
    text.push_str(" This is a notification, not a new request.");
    text
}

/// Puts the pictures of a batch on one sheet, in its discussion. `None` when there is
/// nothing to compare, or when this round already has its own.
async fn draw_sheet(
    state: &AppState,
    batch: &MediaBatch,
    view: &MediaBatchView,
) -> anyhow::Result<Option<String>> {
    if batch.modality != MediaModality::Image || view.done < 2 {
        return Ok(None);
    }
    let (id, sheet) = (batch.id.clone(), batch.sheet_file_id.clone());
    let (cells, old) = state
        .db
        .with_read_conn(move |conn| {
            let mut cells = Vec::new();
            for (number, job) in media_batches::items(conn, &id)? {
                let file = match job.context_file_id.as_deref() {
                    Some(file) => crate::db::discussions::get_context_file(conn, file)?,
                    None => None,
                };
                cells.push(Cell {
                    number,
                    path: file.and_then(|file| file.disk_path),
                    repeat: job.params.seamless,
                });
            }
            let old = match sheet.as_deref() {
                Some(sheet) => crate::db::discussions::get_context_file(conn, sheet)?,
                None => None,
            };
            Ok((cells, old))
        })
        .await?;
    let filename = format!(
        "contact-sheet-{}-{}.jpg",
        &batch.id[ID_PREFIX.len()..ID_PREFIX.len() + 8],
        batch.round
    );
    if old.as_ref().is_some_and(|old| old.filename == filename) {
        // Drawn before a restart cut the closing short.
        return Ok(None);
    }
    let bytes = tokio::task::spawn_blocking(move || contact_sheet::draw(&cells)).await??;
    let file_id = uuid::Uuid::new_v4().to_string();
    let dirs =
        crate::core::context_files::discussion_attachment_dirs(&state.db, &batch.discussion_id)
            .await;
    let path = crate::core::context_files::save_file_to_dir_or_disk(
        &dirs.durable,
        &file_id,
        &filename,
        &bytes,
    )?;
    if let Some(agent_dir) = dirs.agent.as_deref() {
        crate::core::context_files::agent_readable_path(&path, agent_dir);
    }
    let (written, batch_id) = (file_id.clone(), batch.id.clone());
    let (discussion_id, message_id) = (batch.discussion_id.clone(), batch.message_id.clone());
    state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            crate::db::discussions::insert_context_file(
                &transaction,
                &written,
                &discussion_id,
                &filename,
                "image/jpeg",
                bytes.len() as u64,
                "",
                Some(&path),
            )?;
            crate::db::discussions::anchor_context_file_to_message(
                &transaction,
                &written,
                &message_id,
            )?;
            media_batches::set_sheet(&transaction, &batch_id, &written)?;
            if let Some(old) = &old {
                crate::db::discussions::delete_context_file(&transaction, &discussion_id, &old.id)?;
            }
            transaction.commit()?;
            if let Some(path) = old.and_then(|old| old.disk_path) {
                // The sheet of the round before; it no longer shows the batch.
                let _ = std::fs::remove_file(path);
            }
            Ok(())
        })
        .await?;
    let _ = state
        .ws_broadcast
        .send(crate::models::WsMessage::ContextFilesChanged {
            discussion_id: batch.discussion_id.clone(),
            message_id: batch.message_id.clone(),
        });
    Ok(Some(file_id))
}

/// `POST /api/media/generate`: one text, a list, or the rest of a batch.
pub async fn generate_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    caller: super::assets::Caller,
    Json(req): Json<GenerateMediaRequest>,
) -> Json<ApiResponse<Launched>> {
    let by_agent = bridge.is_some()
        || req.session_credential.is_some()
        || headers.contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER);
    let requester = by_agent.then_some(Requester::Room);
    let batched = |view| Launched::Batch(Box::new(view));
    let launcher = |requester| Launcher {
        requester,
        ..Launcher::default()
    };
    Json(if let Some(id) = req.resume_batch.as_deref() {
        if let Some(refused) = other_room(&state, id, req.discussion_id.as_deref()).await {
            return Json(lift(refused, batched));
        }
        let launcher = Launcher {
            session: req.session_credential.clone(),
            ..launcher(requester)
        };
        lift(resume(&state, id, launcher).await, batched)
    } else if req.prompts.is_empty() {
        lift(
            media::generate_for(state, bridge, caller, req, requester)
                .await
                .0,
            Launched::One,
        )
    } else {
        lift(launch(&state, req, launcher(requester)).await, batched)
    })
}

/// A batch is resumed from its own discussion, which is what an agent's access was
/// checked on. The answer for another one is the one for a batch that does not exist.
pub async fn other_room(
    state: &AppState,
    id: &str,
    discussion_id: Option<&str>,
) -> Option<ApiResponse<MediaBatchView>> {
    let found = read(state, id).await.ok().flatten();
    if found.is_some_and(|(batch, _)| Some(batch.discussion_id.as_str()) == discussion_id) {
        return None;
    }
    Some(refuse(
        ApiErrorCode::MediaJobMissing,
        format!("no media batch {id} in this discussion"),
    ))
}

/// `GET /api/media/jobs/{id}`: a job or a batch, by its id.
pub async fn read_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<Followed>> {
    Json(if is_batch_id(&id) {
        lift(answer(&state, &id).await, |view| {
            Followed::Batch(Box::new(view))
        })
    } else {
        lift(media::get_job(State(state), Path(id)).await.0, |job| {
            Followed::One(Box::new(job))
        })
    })
}

/// `POST /api/media/jobs/{id}/cancel`, for a job or for what a batch has left. A
/// cancelled batch still tells its end; only Stop drops the notice.
pub async fn cancel_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<bool>> {
    if !is_batch_id(&id) {
        return media::cancel_job(State(state), Path(id)).await;
    }
    let batch = id.clone();
    let now = Utc::now();
    let cancelled = state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let unsent = media_batches::cancel_unsent(&transaction, &batch, now)?;
            let at_the_source: Vec<String> = media_batches::items(&transaction, &batch)?
                .into_iter()
                .filter(|(_, job)| job.status.is_active())
                .map(|(_, job)| job.id)
                .collect();
            transaction.commit()?;
            Ok((unsent, at_the_source))
        })
        .await;
    let (unsent, at_the_source) = match cancelled {
        Ok(cancelled) => cancelled,
        Err(error) => return Json(media::cancel_failed(&error)),
    };
    publish(&state, &unsent).await;
    let mut any = !unsent.is_empty();
    for job in at_the_source {
        let one = media::cancel_job(State(state.clone()), Path(job)).await;
        any |= one.0.data == Some(true);
    }
    Json(ApiResponse::ok(any))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaLocalLimit {
    /// Local generations one human request may start.
    pub limit: u32,
}

pub async fn get_local_limit(State(state): State<AppState>) -> Json<ApiResponse<MediaLocalLimit>> {
    Json(ApiResponse::ok(MediaLocalLimit {
        limit: guard::local_limit(&state).await as u32,
    }))
}

/// A person sets how much one request may ask of this machine. An agent may not.
pub async fn set_local_limit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(asked): Json<MediaLocalLimit>,
) -> Json<ApiResponse<MediaLocalLimit>> {
    if headers.contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER) {
        return Json(refuse(
            ApiErrorCode::MediaOptions,
            "only a person sets how many generations a request may start",
        ));
    }
    if !(1..=MAX_LOCAL_JOBS as u32).contains(&asked.limit) {
        return Json(refuse(
            ApiErrorCode::MediaOptions,
            format!("the limit is a number between 1 and {MAX_LOCAL_JOBS}"),
        ));
    }
    let mut config = state.config.write().await;
    let mut next = config.clone();
    next.media_local_limit = Some(asked.limit);
    if let Err(error) = crate::core::config::save(&next).await {
        return Json(refuse(
            ApiErrorCode::MediaOptions,
            format!("the limit was not saved: {error}"),
        ));
    }
    *config = next;
    Json(ApiResponse::ok(asked))
}
