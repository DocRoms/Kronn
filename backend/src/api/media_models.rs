//! Which model a generation may run (KT-2755): the one in the slot, or another the
//! caller names. A ComfyUI file costs nothing, so every one Kronn can run is
//! allowed; on a billed source, only those a person added to the slot's.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::media::{configured_media_model, connection_by_id};
use crate::models::{
    ApiErrorCode, ApiResponse, ExternalApiConnection, MediaAllowedModel, MediaModality,
};
use crate::AppState;

/// More than anyone picks by hand; it bounds what one save writes.
const MAX_ALLOWED: usize = 50;

/// The models a person allowed on a billed source, besides its slot.
pub fn allowed_besides_slot<'a>(
    allowed: &'a [MediaAllowedModel],
    connection_id: &'a str,
    modality: MediaModality,
) -> impl Iterator<Item = &'a str> {
    allowed
        .iter()
        .filter(move |entry| entry.connection_id == connection_id && entry.modality == modality)
        .map(|entry| entry.model.as_str())
}

/// Every model a generation may name on this source, the slot's first.
async fn usable(
    state: &AppState,
    connection: &ExternalApiConnection,
    modality: MediaModality,
) -> Result<Vec<String>, String> {
    let mut models: Vec<String> = configured_media_model(connection, modality)
        .into_iter()
        .collect();
    let config = state.config.read().await.clone();
    let others: Vec<String> = if crate::api::comfyui::is_local(connection) {
        let base = crate::api::comfyui::base_url(&config.comfyui);
        crate::api::comfyui::installed_models(&base, &config.comfyui)
            .await
            .map_err(|_| {
                format!("ComfyUI does not answer at {base}, so its models cannot be read")
            })?
            .into_iter()
            .filter(|installed| installed.modality == Some(modality))
            .map(|installed| installed.file)
            .collect()
    } else {
        allowed_besides_slot(&config.media_allowed_models, &connection.id, modality)
            .map(str::to_string)
            .collect()
    };
    for model in others {
        if !models.contains(&model) {
            models.push(model);
        }
    }
    Ok(models)
}

/// The model to run: the one asked for when it may run, else the slot's. A model
/// that may not is refused with those that may, never replaced.
pub async fn choose(
    state: &AppState,
    connection: &ExternalApiConnection,
    modality: MediaModality,
    asked: Option<&str>,
) -> Result<Option<String>, String> {
    let slot = configured_media_model(connection, modality);
    let Some(asked) = asked else { return Ok(slot) };
    if slot.as_deref() == Some(asked) {
        return Ok(slot);
    }
    let models = usable(state, connection, modality).await?;
    if models.iter().any(|model| model == asked) {
        return Ok(Some(asked.to_string()));
    }
    let named = if models.is_empty() {
        "none".to_string()
    } else {
        models.join(", ")
    };
    Err(format!(
        "model '{asked}' cannot run as {} on {}. Models that can: {named}.{}",
        modality.as_str(),
        connection.display_name,
        if crate::api::comfyui::is_local(connection) {
            " For another file, a person chooses its workflow in the ComfyUI card."
        } else {
            " A person allows another one in Settings › Agents and models."
        }
    ))
}

/// The installed ComfyUI models that make a texture that repeats.
async fn seamless_models(state: &AppState) -> Vec<String> {
    let config = state.config.read().await.comfyui.clone();
    if crate::api::comfyui::local_connection(&config).is_none() {
        return Vec::new();
    }
    let base = crate::api::comfyui::base_url(&config);
    crate::api::comfyui::installed_models(&base, &config)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|installed| {
            installed
                .family
                .is_some_and(|family| family.takes_seamless())
        })
        .map(|installed| installed.file)
        .collect()
}

/// Why `model` cannot make a texture that repeats, with the models that can.
/// Never a picture with a seam in place of the one asked for.
pub async fn seamless_refusal(
    state: &AppState,
    connection: &ExternalApiConnection,
    model: &str,
    capabilities: &crate::agents::media_capabilities::MediaModelCapabilities,
) -> Option<String> {
    if capabilities.seamless == Some(true) {
        return None;
    }
    if let Some(blocker) = &capabilities.seamless_blocker {
        return Some(format!(
            "model '{model}' could make a seamless texture, but {blocker}"
        ));
    }
    let able = seamless_models(state).await;
    let able = if able.is_empty() {
        "No installed model can: ComfyUI needs a FLUX one.".to_string()
    } else {
        format!(
            "Models that can, on connection {}: {}.",
            crate::core::comfyui::CONNECTION_ID,
            able.join(", ")
        )
    };
    Some(format!(
        "model '{model}' on {} cannot make a seamless texture: its edges would not match. {able}",
        connection.display_name
    ))
}

/// Whether this source runs `model`, without a word when it does not: used to find
/// the source of a model named alone.
pub async fn runs(
    state: &AppState,
    connection: &ExternalApiConnection,
    modality: MediaModality,
    model: &str,
) -> bool {
    matches!(
        choose(state, connection, modality, Some(model)).await,
        Ok(Some(_))
    )
}

#[derive(Debug, Deserialize)]
pub struct UsableModelsQuery {
    pub connection_id: String,
    pub modality: MediaModality,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct UsableMediaModels {
    /// The model of the slot, run when none is named.
    pub configured: Option<String>,
    /// Every model that may run, the slot's included.
    pub models: Vec<String>,
    /// For a picture, the local ComfyUI models that make a texture that repeats,
    /// whatever the source asked about.
    #[serde(default)]
    pub seamless: Vec<String>,
}

async fn source(
    state: &AppState,
    id: &str,
) -> Result<ExternalApiConnection, (ApiErrorCode, String)> {
    match connection_by_id(state, id).await {
        Ok(Some(connection)) => Ok(connection),
        Ok(None) => Err((
            ApiErrorCode::MediaConnection,
            format!("unknown connection: {id}"),
        )),
        Err(error) => Err((
            ApiErrorCode::MediaConnectionRead,
            format!("failed to read connection: {error}"),
        )),
    }
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<UsableModelsQuery>,
) -> Json<ApiResponse<UsableMediaModels>> {
    let connection = match source(&state, &query.connection_id).await {
        Ok(connection) => connection,
        Err((code, message)) => return Json(ApiResponse::err_coded(code, message)),
    };
    let configured = configured_media_model(&connection, query.modality);
    match usable(&state, &connection, query.modality).await {
        Ok(models) => {
            let seamless = match query.modality {
                MediaModality::Image => seamless_models(&state).await,
                _ => Vec::new(),
            };
            Json(ApiResponse::ok(UsableMediaModels {
                configured,
                models,
                seamless,
            }))
        }
        Err(message) => Json(ApiResponse::err_coded(ApiErrorCode::MediaOptions, message)),
    }
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct SetAllowedMediaModels {
    pub connection_id: String,
    pub modality: MediaModality,
    /// The whole list, the slot's model left out.
    pub models: Vec<String>,
}

/// A person widens or narrows what agents may spend on. An agent may not.
pub async fn set_allowed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SetAllowedMediaModels>,
) -> Json<ApiResponse<UsableMediaModels>> {
    let refuse = |message: &str| {
        Json(ApiResponse::err_coded(
            ApiErrorCode::MediaOptions,
            message.to_string(),
        ))
    };
    if headers.contains_key(crate::core::bridge_token::AGENT_MARKER_HEADER) {
        return refuse("only a person allows a model on a billed source");
    }
    let connection = match source(&state, &req.connection_id).await {
        Ok(connection) => connection,
        Err((code, message)) => return Json(ApiResponse::err_coded(code, message)),
    };
    if crate::api::comfyui::is_local(&connection) {
        return refuse("every compatible ComfyUI model is already allowed");
    }
    let mut models: Vec<String> = Vec::new();
    for model in &req.models {
        let model = model.trim();
        if !model.is_empty() && !models.iter().any(|kept| kept == model) {
            models.push(model.to_string());
        }
    }
    if models.len() > MAX_ALLOWED || models.iter().any(|model| model.len() > 300) {
        return refuse("too many models, or a model name that is too long");
    }
    {
        let mut config = state.config.write().await;
        let mut next = config.clone();
        next.media_allowed_models
            .retain(|entry| entry.connection_id != connection.id || entry.modality != req.modality);
        next.media_allowed_models
            .extend(models.into_iter().map(|model| MediaAllowedModel {
                connection_id: connection.id.clone(),
                modality: req.modality,
                model,
            }));
        if let Err(error) = crate::core::config::save(&next).await {
            return refuse(&format!("the allowed models were not saved: {error}"));
        }
        *config = next;
    }
    list(
        State(state),
        Query(UsableModelsQuery {
            connection_id: connection.id,
            modality: req.modality,
        }),
    )
    .await
}
