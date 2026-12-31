//! Runs a ComfyUI workflow of the user (KT-2729): its pictures sent, its graph queued,
//! then every file it was asked for brought back.

use super::*;
use crate::core::comfyui::{queue_position, view_url, QueuePosition};
use crate::core::comfyui_graph as graphs;
use crate::models::{GraphRun, MediaJobOutput};

/// ComfyUI answers a local job quickly: checked at each tick of the worker.
const POLL_EVERY: Duration = Duration::from_secs(5);
/// A poll or a submission is a short exchange, whatever the graph costs.
const EXCHANGE: Duration = Duration::from_secs(60);

pub(super) async fn advance(
    state: &crate::AppState,
    client: &reqwest::Client,
    job: &MediaJob,
    run: &GraphRun,
    now: DateTime<Utc>,
) -> std::result::Result<(), AdvanceFailure> {
    match next_action(job, now) {
        MediaAction::Expire => {
            let message = match &job.last_error {
                Some(last) => format!("deadline exceeded ({last})"),
                None => "deadline exceeded".to_string(),
            };
            settle_failure(&state.db, &job.id, MediaJobStatus::TimedOut, &message, now)
                .await
                .map_err(transient)
        }
        MediaAction::Poll => follow(state, client, job, run, now).await,
        // Nothing is billed on the user's own server: asked again.
        MediaAction::Submit | MediaAction::RefuseUnsafeResume => {
            submit(state, client, job, run, now).await
        }
    }
}

fn transient(error: impl std::fmt::Display) -> AdvanceFailure {
    AdvanceFailure::Transient(error.to_string())
}

fn permanent(error: impl std::fmt::Display) -> AdvanceFailure {
    AdvanceFailure::Permanent(error.to_string())
}

/// The id a submission gives its run, the same when asked again: a run ComfyUI accepted
/// while its answer was lost is found, not computed twice.
fn run_id(job_id: &str, submitted_at: DateTime<Utc>) -> String {
    let named =
        <sha2::Sha256 as sha2::Digest>::digest(format!("{job_id} {}", submitted_at.to_rfc3339()));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&named[..16]);
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

async fn submit(
    state: &crate::AppState,
    client: &reqwest::Client,
    job: &MediaJob,
    run: &GraphRun,
    now: DateTime<Utc>,
) -> std::result::Result<(), AdvanceFailure> {
    // The version accepted with the launch, or none: a graph or an address changed since
    // then receives nothing, the pictures least of all.
    let approved = crate::api::media_workflows::approved(state, &job.model)
        .await
        .map_err(transient)?
        .filter(|approved| approved.digest == run.digest)
        .ok_or_else(|| {
            permanent(
                "this workflow or its ComfyUI address changed since it was asked: launch it again",
            )
        })?;
    // The answer to an earlier submission was lost: ComfyUI may have taken the graph.
    if let Some(attempted) = job.submit_attempted_at {
        let id = run_id(&job.id, attempted);
        if known(client, &run.address, &id).await? {
            return accepted(state, job, id, now).await;
        }
    }
    if crate::api::comfyui::probe_version(&run.address)
        .await
        .is_none()
    {
        let needs = approved.version.needs.trim();
        let needs = match needs.is_empty() {
            true => String::new(),
            false => format!(". What this workflow needs: {needs}"),
        };
        return Err(permanent(format!(
            "ComfyUI does not answer at {}: start it, then retry the generation{needs}",
            run.address
        )));
    }
    let references = load_references(&state.db, job).await.map_err(permanent)?;
    let sent = upload_comfyui_references(client, &run.address, &job.id, &references)
        .await
        .map_err(|error| permanent(format!("ComfyUI source-image upload failed: {error}")))?;
    let by_id: std::collections::BTreeMap<String, String> =
        job.params.reference_ids().into_iter().zip(sent).collect();
    let uploaded = run
        .inputs
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), by_id.get(value.as_str()?)?.clone())))
        .collect();
    let graph = graphs::build(&approved.version.definition, run, &uploaded).map_err(permanent)?;
    mark_attempt(&state.db, &job.id, now)
        .await
        .map_err(transient)?;
    let answer = client
        .post(format!("{}/prompt", run.address))
        .timeout(EXCHANGE)
        .json(&serde_json::json!({
            "prompt": graph, "client_id": "kronn", "prompt_id": run_id(&job.id, now),
        }))
        .send()
        .await
        .map_err(|error| transient(error.without_url()))?;
    // Only ComfyUI refuses a workflow, never with a server error: after anything else, the
    // run is looked for before it is sent again.
    let unclear = || transient("ComfyUI did not say whether it took the workflow");
    if answer.status().is_server_error() {
        return Err(unclear());
    }
    let answer = answer
        .text()
        .await
        .map_err(|error| transient(error.without_url()))?;
    let handle = graphs::queued(&answer)
        .map_err(permanent)?
        .ok_or_else(unclear)?;
    accepted(state, job, handle, now).await
}

async fn accepted(
    state: &crate::AppState,
    job: &MediaJob,
    handle: String,
    now: DateTime<Utc>,
) -> std::result::Result<(), AdvanceFailure> {
    let id = job.id.clone();
    state
        .db
        .with_conn(move |conn| media_jobs::record_submission(conn, &id, &handle, now))
        .await
        .map_err(transient)?;
    reschedule(&state.db, &job.id, POLL_EVERY, now)
        .await
        .map_err(transient)
}

/// One page of ComfyUI. Only a server nobody runs any more ends the generation: one that
/// is busy or stumbles is asked again, until the time limit.
async fn read(
    client: &reqwest::Client,
    address: &str,
    path: &str,
) -> std::result::Result<String, AdvanceFailure> {
    let answer = async {
        let answer = client
            .get(format!("{address}{path}"))
            .timeout(EXCHANGE)
            .send()
            .await?
            .error_for_status()?;
        answer.text().await
    };
    answer.await.map_err(|error: reqwest::Error| {
        let stopped = error.is_connect();
        let error = error.without_url();
        match stopped {
            true => permanent(format!(
                "ComfyUI stopped answering at {address} during the generation: {error}"
            )),
            false => transient(format!("ComfyUI at {address}: {error}")),
        }
    })
}

/// Whether ComfyUI has this run, waiting, running or done.
async fn known(
    client: &reqwest::Client,
    address: &str,
    id: &str,
) -> std::result::Result<bool, AdvanceFailure> {
    let queue = read(client, address, "/queue").await?;
    if queue_position(id, &queue).map_err(transient)? != QueuePosition::Absent {
        return Ok(true);
    }
    let history = read(client, address, &format!("/history/{id}")).await?;
    let history: serde_json::Value = serde_json::from_str(&history).map_err(transient)?;
    Ok(history.get(id).is_some())
}

async fn follow(
    state: &crate::AppState,
    client: &reqwest::Client,
    job: &MediaJob,
    run: &GraphRun,
    now: DateTime<Utc>,
) -> std::result::Result<(), AdvanceFailure> {
    let handle = job.provider_job_id.as_deref().unwrap_or_default();
    let run_page = format!("/history/{handle}");
    let history = read(client, &run.address, &run_page).await?;
    let mut finished = graphs::finished(handle, &history, &run.outputs).map_err(transient)?;
    if finished == graphs::Finished::NotYet {
        let queue = read(client, &run.address, "/queue").await?;
        match queue_position(handle, &queue).map_err(transient)? {
            // Its time starts when ComfyUI starts it.
            QueuePosition::Pending => {
                let (id, until) = (job.id.clone(), graphs::deadline(run, now));
                state
                    .db
                    .with_conn(move |conn| media_jobs::set_deadline(conn, &id, until))
                    .await
                    .map_err(transient)?;
            }
            QueuePosition::Running => {}
            QueuePosition::Absent => {
                // It may have finished between the two reads.
                let history = read(client, &run.address, &run_page).await?;
                finished = graphs::finished(handle, &history, &run.outputs).map_err(transient)?;
                if finished == graphs::Finished::NotYet {
                    return Err(permanent(
                        "ComfyUI no longer knows this generation (it was restarted or its \
                         queue was cleared): retry it",
                    ));
                }
            }
        }
    }
    match finished {
        graphs::Finished::NotYet => reschedule(&state.db, &job.id, POLL_EVERY, now)
            .await
            .map_err(transient),
        graphs::Finished::Failed(message) => {
            let (id, message) = (job.id.clone(), format!("ComfyUI: {message}"));
            state
                .db
                .with_conn(move |conn| media_jobs::fail_at_source(conn, &id, &message, now))
                .await
                .map_err(transient)
        }
        graphs::Finished::Made { files, took_ms } => {
            bring_back(state, job, run, &files, took_ms, now)
                .await
                .map_err(transient)
        }
    }
}

/// The size and duration of a file already brought back.
async fn measured(state: &crate::AppState, output: &MediaJobOutput) -> Result<MediaRendered> {
    let id = output.context_file_id.clone();
    let file = state
        .db
        .with_read_conn(move |conn| Ok(crate::db::discussions::get_context_file(conn, &id)?))
        .await?;
    // A person may have deleted it since: the job goes on without its size.
    let bytes = match file.and_then(|file| file.disk_path) {
        Some(path) => tokio::fs::read(path).await.unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(probe_rendered(&bytes, output.kind))
}

/// Every file, in the declared order. One already here is not asked again: a download cut
/// short is taken up where it stopped, and ComfyUI computes nothing twice.
async fn bring_back(
    state: &crate::AppState,
    job: &MediaJob,
    run: &GraphRun,
    files: &[graphs::MadeFile],
    took_ms: Option<u64>,
    now: DateTime<Utc>,
) -> Result<()> {
    let discussion_id = job
        .discussion_id
        .clone()
        .ok_or_else(|| anyhow!("media job has no discussion to attach its files to"))?;
    let lookup = job.id.clone();
    let mut here = state
        .db
        .with_read_conn(move |conn| crate::db::media_workflows::outputs(conn, &lookup))
        .await?;
    // Ten models of one workflow are told apart by their picture.
    let made_from = match job.params.reference_ids().as_slice() {
        [only] => {
            let only = only.clone();
            state
                .db
                .with_read_conn(move |conn| {
                    Ok(crate::db::discussions::get_context_file(conn, &only)?)
                })
                .await?
                .map(|file| file.filename)
        }
        _ => None,
    };
    let dirs =
        crate::core::context_files::discussion_attachment_dirs(&state.db, &discussion_id).await;
    let mut first = match here.first() {
        Some(output) => measured(state, output).await?,
        None => MediaRendered::default(),
    };
    for (position, file) in files.iter().enumerate().skip(here.len()) {
        let url = view_url(&run.address, &file.file)?;
        let cleared = validate_asset_url(
            &url,
            &run.address,
            &crate::agents::media_asset_url::AssetHostPolicy::credentialed_only(&[]),
        )?;
        let bytes = download_asset(&cleared, "", DOWNLOAD_PUBLIC).await?;
        if position == 0 {
            first = probe_rendered(&bytes, file.kind);
        }
        let file_id = uuid::Uuid::new_v4().to_string();
        let filename = graphs::file_name(
            made_from.as_deref(),
            &file.name,
            &file.file.filename,
            &file_id,
        );
        let mime = crate::core::asset_store::recognise(&bytes)
            .unwrap_or_else(|| crate::core::context_files::mime_from_extension(&filename));
        let disk_path = crate::core::context_files::save_file_to_dir_or_disk(
            &dirs.durable,
            &file_id,
            &filename,
            &bytes,
        )?;
        if let Some(agent_dir) = dirs.agent.as_deref() {
            crate::core::context_files::agent_readable_path(&disk_path, agent_dir);
        }
        let output = MediaJobOutput {
            name: file.name.clone(),
            kind: file.kind,
            context_file_id: file_id,
        };
        here.push(output.clone());
        let (id, anchor) = (job.id.clone(), job.message_id.clone());
        let (room, size) = (discussion_id.clone(), bytes.len() as u64);
        state
            .db
            .with_conn(move |conn| {
                let write = conn.unchecked_transaction()?;
                let file = &output.context_file_id;
                crate::db::discussions::insert_context_file(
                    &write,
                    file,
                    &room,
                    &filename,
                    mime,
                    size,
                    "",
                    Some(&disk_path),
                )?;
                if let Some(message) = &anchor {
                    crate::db::discussions::anchor_context_file_to_message(&write, file, message)?;
                }
                crate::db::media_workflows::add_output(&write, &id, position, &output)?;
                write.commit()?;
                Ok(())
            })
            .await?;
    }
    let (id, handle) = (job.id.clone(), job.provider_job_id.clone());
    let main = here
        .first()
        .map(|output| output.context_file_id.clone())
        .ok_or_else(|| anyhow!("ComfyUI reported no output file"))?;
    state
        .db
        .with_conn(move |conn| {
            media_jobs::complete(
                conn,
                &id,
                Completion {
                    context_file_id: &main,
                    rendered: &first,
                    cost: None,
                    generation_id: handle.as_deref(),
                    took_ms,
                },
                now,
            )
        })
        .await
}
