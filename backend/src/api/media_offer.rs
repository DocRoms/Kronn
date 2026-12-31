//! When a source cannot serve a generation (KT-2758): what another source must accept
//! to take it over, and the question asked to a person before a source nobody chose is
//! paid. An agent reads the question, and can never answer it.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::media_batches;
use crate::db::media_jobs::{self, MediaJob};
use crate::models::{
    ApiErrorCode, ApiResponse, ConnectionFallbackTarget, MediaJobStatus, MediaModality, MediaParams,
};
use crate::AppState;

/// What an agent is told while the question waits.
pub const ASKED: &str = " Kronn is asking the user whether another source, with its price, should \
     make what is missing: only they can answer, and you are called back if they accept.";

/// One source a person may choose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaPaidOption {
    pub connection_id: String,
    pub connection_name: String,
    pub model: String,
    /// For everything that is missing, from what the same model cost before. Absent
    /// when it never ran here: no price is made up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub estimated_usd: Option<f64>,
}

/// The model a fallback target runs for `modality`: its own explicit one, else
/// the one in its own image / video slot; `None` when the target cannot serve
/// the generation (unknown or without credential, endpoint or slot).
pub async fn usable_model(
    state: &crate::AppState,
    target: &crate::models::ConnectionFallbackTarget,
    modality: MediaModality,
) -> Option<String> {
    let explicit = target
        .model
        .clone()
        .filter(|model| !model.trim().is_empty());
    if target.connection == crate::core::comfyui::CONNECTION_ID {
        let config = state.config.read().await;
        let slot = match modality {
            MediaModality::Image => config.comfyui.image_model.clone(),
            MediaModality::Video => config.comfyui.video_model.clone(),
            MediaModality::File => None,
        };
        return explicit.or(slot).filter(|model| !model.trim().is_empty());
    }
    let id = target.connection.clone();
    let connection = state
        .db
        .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &id))
        .await
        .ok()??;
    let has_endpoint = connection
        .media_endpoint
        .as_deref()
        .or(connection.endpoint.as_deref())
        .is_some_and(|value| !value.trim().is_empty());
    let has_key = state
        .config
        .read()
        .await
        .tokens
        .active_key_for(&connection.credential_slug)
        .is_some();
    let codec = crate::agents::media_codec::codec_for(connection.origin_preset);
    if !has_endpoint || !has_key || !codec.supports(modality) {
        return None;
    }
    let slot = match modality {
        MediaModality::Image => connection.image_model,
        MediaModality::Video => connection.video_model,
        MediaModality::File => None,
    };
    explicit.or(slot).filter(|model| !model.trim().is_empty())
}

/// A question waiting for a person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaOffer {
    /// What an answer names: this very question, not a later one about the same results.
    #[serde(default)]
    pub id: String,
    /// How many results are missing.
    pub count: u32,
    pub options: Vec<MediaPaidOption>,
}

/// An option another source may ignore or refuse while billing for the result.
fn asks_for_more_than_a_text(params: &MediaParams) -> bool {
    params.seed.is_some()
        || params.duration_secs.is_some()
        || params.resolution.is_some()
        || params.aspect_ratio.is_some()
        || params.generate_audio == Some(true)
        || params.negative_prompt.is_some()
        || params.seamless
        || !params.reference_ids().is_empty()
}

/// The settings `model` would run this generation with on another source, or the
/// option it does not take. Nothing asked is ever dropped to make a source fit.
pub async fn taken_over(
    state: &AppState,
    connection_id: &str,
    model: &str,
    job: &MediaJob,
) -> Result<MediaParams, String> {
    let mut params = job.params.clone();
    if params.transparent_background {
        return Err("a transparent background stays with the source it was asked on".into());
    }
    if asks_for_more_than_a_text(&params) {
        params.comfyui_reference_context =
            super::media::accepts(state, connection_id, model, job).await?;
    }
    params.fallback_from.push(job.connection_id.clone());
    Ok(params)
}

/// The sources that could make `missing` in place of the one that failed.
async fn options(state: &AppState, missing: &[MediaJob]) -> anyhow::Result<Vec<MediaPaidOption>> {
    let Some(first) = missing.first() else {
        return Ok(Vec::new());
    };
    let connections = state
        .db
        .with_read_conn(crate::db::external_api_connections::list)
        .await?;
    let mut options = Vec::new();
    for connection in connections {
        if first.connection_id == connection.id
            || first.params.fallback_from.contains(&connection.id)
        {
            continue;
        }
        let target = ConnectionFallbackTarget {
            connection: connection.id.clone(),
            model: None,
        };
        let Some(model) = usable_model(state, &target, first.modality).await else {
            continue;
        };
        if taken_over(state, &connection.id, &model, first)
            .await
            .is_err()
        {
            continue;
        }
        let (id, name, modality) = (connection.id.clone(), model.clone(), first.modality);
        let unit = state
            .db
            .with_read_conn(move |conn| media_jobs::observed_unit_cost(conn, &id, &name, modality))
            .await?;
        // A video is billed by the second, a picture by itself.
        let units: Option<f64> = missing
            .iter()
            .map(|job| match modality {
                MediaModality::Image | MediaModality::File => Some(1.0),
                MediaModality::Video => job.params.duration_secs.map(f64::from),
            })
            .sum();
        options.push(MediaPaidOption {
            connection_id: connection.id,
            connection_name: connection.display_name,
            model,
            estimated_usd: unit.zip(units).map(|((unit, _), units)| unit * units),
        });
    }
    Ok(options)
}

/// Asks a person whether another source should make what is missing. `true` when the
/// question is there to answer. `wake` is who to tell if the answer is yes.
pub async fn propose(
    state: &AppState,
    owner: &str,
    missing: &[MediaJob],
    wake: Option<String>,
) -> anyhow::Result<bool> {
    let options = options(state, missing).await?;
    if options.is_empty() {
        return Ok(false);
    }
    let offer = MediaOffer {
        id: uuid::Uuid::new_v4().to_string(),
        count: missing.len() as u32,
        options,
    };
    let owner = owner.to_string();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO media_paid_offers
                     (owner_id, options_json, wake_agent_json, created_at, offer_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(owner_id) DO UPDATE SET options_json = ?2, wake_agent_json = ?3,
                     created_at = ?4, offer_id = ?5, answer = NULL, answered_at = NULL",
                params![
                    owner,
                    serde_json::to_string(&offer)?,
                    wake,
                    Utc::now().to_rfc3339(),
                    offer.id
                ],
            )?;
            Ok(())
        })
        .await?;
    Ok(true)
}

/// The question waiting for a person about this job or batch.
pub fn open(conn: &Connection, owner: &str) -> anyhow::Result<Option<MediaOffer>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT options_json FROM media_paid_offers WHERE owner_id = ?1 AND answer IS NULL",
            [owner],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
}

/// Whether a person already sent this generation to another source.
pub fn accepted(conn: &Connection, owner: &str) -> anyhow::Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM media_paid_offers WHERE owner_id = ?1 AND answer <> '')",
        [owner],
        |row| row.get(0),
    )?)
}

/// The question no longer stands: what is missing is asked again another way.
pub fn withdraw(conn: &Connection, owner: &str) -> anyhow::Result<()> {
    conn.execute(
        "DELETE FROM media_paid_offers WHERE owner_id = ?1 AND answer IS NULL",
        [owner],
    )?;
    Ok(())
}

/// Records the answer, once. `None` when there was no question left to answer.
fn settle(
    conn: &Connection,
    offer: &str,
    answer: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Option<Option<String>>> {
    let answered = conn.execute(
        "UPDATE media_paid_offers SET answer = ?2, answered_at = ?3
         WHERE offer_id = ?1 AND answer IS NULL",
        params![offer, answer, now.to_rfc3339()],
    )?;
    if answered == 0 {
        return Ok(None);
    }
    Ok(Some(conn.query_row(
        "SELECT wake_agent_json FROM media_paid_offers WHERE offer_id = ?1",
        [offer],
        |row| row.get(0),
    )?))
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct AnswerMediaOffer {
    /// The source to pay, among those offered. Absent: none, and nothing is spent.
    #[serde(default)]
    #[ts(optional)]
    pub connection_id: Option<String>,
}

/// `POST /api/media/offers/{id}`: a person's answer to that question.
pub async fn answer(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    headers: HeaderMap,
    Path(offer): Path<String>,
    Json(asked): Json<AnswerMediaOffer>,
) -> Result<Json<ApiResponse<bool>>, Response> {
    // KT-2342 PERSON_ONLY_ROUTES
    if bridge.is_some() || headers.contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER) {
        return Err(super::strong_confirm::person_only());
    }
    Ok(Json(
        match answered(&state, &offer, asked.connection_id).await {
            Ok(()) => ApiResponse::ok(true),
            Err(error) => ApiResponse::err_coded(ApiErrorCode::MediaOptions, error.to_string()),
        },
    ))
}

async fn answered(state: &AppState, offer: &str, chosen: Option<String>) -> anyhow::Result<()> {
    const GONE: &str = "this question was already answered, or no longer stands";
    let now = Utc::now();
    let asked = offer.to_string();
    let Some(chosen) = chosen else {
        let declined = state
            .db
            .with_conn(move |conn| settle(conn, &asked, "", now))
            .await?;
        anyhow::ensure!(declined.is_some(), GONE);
        return Ok(());
    };
    let found = state
        .db
        .with_read_conn(move |conn| {
            let owner: Option<String> = conn
                .query_row(
                    "SELECT owner_id FROM media_paid_offers WHERE offer_id = ?1 AND answer IS NULL",
                    [&asked],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(owner) = owner else {
                return Ok(None);
            };
            let missing: Vec<MediaJob> = if super::media_batch::is_batch_id(&owner) {
                super::media_batch::to_pay_elsewhere(conn, &owner)?
            } else {
                media_jobs::get(conn, &owner)?
                    .into_iter()
                    .filter(|job| job.status == MediaJobStatus::Failed)
                    .filter(|job| !super::media_batch::to_follow(job))
                    .collect()
            };
            Ok(open(conn, &owner)?.map(|offered| (owner, offered, missing)))
        })
        .await?;
    let (owner, offered, missing) = found.ok_or_else(|| anyhow::anyhow!(GONE))?;
    let batch = super::media_batch::is_batch_id(&owner);
    // What the person read is what is paid: as many results, no more.
    anyhow::ensure!(offered.count as usize == missing.len(), GONE);
    let option = offered
        .options
        .into_iter()
        .find(|option| option.connection_id == chosen)
        .filter(|_| !missing.is_empty())
        .ok_or_else(|| anyhow::anyhow!(GONE))?;
    // Checked again: the source may have changed since the question was asked. The
    // model stays the one the person read.
    let target = ConnectionFallbackTarget {
        connection: option.connection_id.clone(),
        model: Some(option.model.clone()),
    };
    anyhow::ensure!(
        usable_model(state, &target, missing[0].modality)
            .await
            .is_some(),
        "'{}' can no longer be used: check its key and its address",
        option.connection_name
    );
    let mut moves = Vec::with_capacity(missing.len());
    for (at, job) in missing.iter().enumerate() {
        let params = taken_over(state, &option.connection_id, &option.model, job)
            .await
            .map_err(|refusal| anyhow::anyhow!(refusal))?;
        let recipe = super::media_recipe::resolve(
            state,
            &option.connection_id,
            job.modality,
            &option.model,
            &params,
            &job.id,
        )
        .await;
        let deadline =
            super::media_batch::deadline(now, crate::agents::media_worker::DEFAULT_DEADLINE, at);
        moves.push((job.id.clone(), params, recipe, deadline));
    }
    let (id, asked) = (owner, offer.to_string());
    let changed: Vec<String> = moves.iter().map(|(job, ..)| job.clone()).collect();
    state
        .db
        .with_conn(move |conn| {
            let transaction = conn.unchecked_transaction()?;
            let wake = settle(&transaction, &asked, &option.connection_id, now)?
                .ok_or_else(|| anyhow::anyhow!(GONE))?;
            if batch {
                // What the first source accepted is asked about there, not paid again.
                let followed = super::media_batch::followed(&transaction, &id, now)?;
                let opened = media_batches::reopen(
                    &transaction,
                    &id,
                    &followed,
                    None,
                    wake.as_deref(),
                    now,
                )?;
                anyhow::ensure!(opened, GONE);
            } else if let Some(wake) = &wake {
                media_jobs::set_wake_request(&transaction, &id, wake)?;
            }
            for (job, params, recipe, deadline) in &moves {
                let moved = media_jobs::restart_elsewhere(
                    &transaction,
                    job,
                    &option.connection_id,
                    &option.model,
                    params,
                    *deadline,
                    now,
                )?;
                anyhow::ensure!(moved, GONE);
                media_jobs::set_recipe(&transaction, job, recipe)?;
            }
            transaction.commit()?;
            Ok(())
        })
        .await?;
    super::media_batch::publish(state, &changed).await;
    Ok(())
}
