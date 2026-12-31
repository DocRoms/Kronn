//! What an image or video model of the list accepts, and what it cost here
//! (KT-2710). Read for the page shown, and only when the question is about
//! images or videos: another question reads no media catalogue.

use std::collections::HashMap;

use futures::StreamExt;
use serde::Serialize;

use super::{ModelRow, ModelState};
use crate::agents::media_capabilities::MediaModelCapabilities;
use crate::core::comfyui::ComfyFamily;
use crate::db::media_jobs::MediaHistory;
use crate::models::{AppConfig, ExternalApiConnection, MediaModality, GRAPH_MODEL_PREFIX};
use crate::AppState;

/// A local file asks ComfyUI for its nodes: a few at a time.
const PARALLEL_READS: usize = 4;

/// A field that is absent is one the source does not give, never a refusal.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MediaFacts {
    /// Whether `media_generate` may be given this model now.
    pub usable: bool,
    /// `false`: no readable catalogue names this model, so nothing below says no.
    pub limits_known: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub durations_secs: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub resolutions: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aspect_ratios: Vec<String>,
    /// The `reference_mode` values `media_generate` takes for this model. Empty:
    /// it starts from text only. Absent: nobody says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_images: Option<Vec<&'static str>>,
    /// Shown with the `reference` mode only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_input_references: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generate_audio: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transparent_background: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seamless: Option<bool>,
    /// Why no source image works, when Kronn or ComfyUI is the reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_images_blocker: Option<String>,
    /// What Kronn was billed on average. Absent: never billed here, not free.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_cost: Option<ObservedCost>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ObservedCost {
    pub usd: f64,
    /// `image` or `second`.
    pub per: &'static str,
    pub samples: u32,
}

fn target_of(connection_id: &str) -> String {
    if connection_id == crate::core::comfyui::CONNECTION_ID {
        "comfyui".into()
    } else {
        crate::db::model_catalog::http_runtime_target_id(connection_id)
    }
}

fn makes(row: &ModelRow, modality: MediaModality) -> bool {
    row.types.iter().any(|kind| kind == modality.as_str())
}

/// A model that generated here answered: it is no longer `untried`. A saved workflow is
/// left out: an earlier version of it may have made these, and its row already knows.
pub(super) fn apply_history(rows: &mut [ModelRow], history: &[MediaHistory]) {
    for made in history {
        if made.model.starts_with(GRAPH_MODEL_PREFIX) {
            continue;
        }
        let Some(at) = made.last_success_at else {
            continue;
        };
        let target = target_of(&made.connection_id);
        for row in rows.iter_mut().filter(|row| {
            row.target == target && row.model == made.model && makes(row, made.modality)
        }) {
            row.last_answered_at = row.last_answered_at.max(Some(at));
            if row.state == ModelState::Untried {
                row.state = ModelState::Answered;
            }
        }
    }
}

fn observed_cost(
    history: &[MediaHistory],
    row: &ModelRow,
    modality: MediaModality,
) -> Option<ObservedCost> {
    let made = history.iter().find(|made| {
        made.modality == modality
            && made.model == row.model
            && target_of(&made.connection_id) == row.target
    })?;
    let (usd, samples) = made.unit_cost?;
    Some(ObservedCost {
        usd,
        per: match modality {
            MediaModality::Image => "image",
            MediaModality::Video => "second",
            MediaModality::File => "file",
        },
        samples,
    })
}

/// The modes that work, `[]` when none can, `None` when nobody says: the same
/// three answers `media_generate` gives for a source image.
fn source_images(
    capabilities: &MediaModelCapabilities,
    limits_known: bool,
    carried: bool,
) -> Option<Vec<&'static str>> {
    let modes = capabilities.advertised_modes();
    let refused = match capabilities.modality {
        // An unread catalogue leaves a first or last frame to the provider.
        MediaModality::Video => limits_known,
        MediaModality::Image | MediaModality::File => capabilities.max_input_references == Some(0),
    };
    (!modes.is_empty() || !carried || refused).then_some(modes)
}

pub(super) fn facts(
    connection: &ExternalApiConnection,
    capabilities: MediaModelCapabilities,
    limits_known: bool,
    observed_cost: Option<ObservedCost>,
    usable: bool,
) -> MediaFacts {
    let carried = crate::api::media::carries_source_images(connection);
    let source_images = source_images(&capabilities, limits_known, carried);
    let works = source_images
        .as_ref()
        .is_some_and(|modes| !modes.is_empty());
    // The blocker of a remote video is about several references, not a frame.
    let several_only = capabilities.modality == MediaModality::Video
        && carried
        && !crate::api::comfyui::is_local(connection);
    MediaFacts {
        usable,
        limits_known,
        durations_secs: capabilities.durations_secs,
        resolutions: capabilities.resolutions,
        aspect_ratios: capabilities.aspect_ratios,
        max_input_references: source_images
            .as_ref()
            .is_some_and(|modes| modes.contains(&"reference"))
            .then_some(capabilities.max_input_references)
            .flatten(),
        source_images,
        generate_audio: capabilities.generate_audio,
        transparent_background: capabilities.transparent_background,
        seed: capabilities.seed,
        negative_prompt: capabilities.negative_prompt,
        seamless: capabilities.seamless,
        source_images_blocker: capabilities
            .reference_support
            .and_then(|support| support.blocker)
            .filter(|_| !works && !several_only),
        observed_cost,
    }
}

/// A saved ComfyUI workflow: `media_workflow_get` says what it takes.
fn saved_workflow(usable: bool) -> MediaFacts {
    MediaFacts {
        usable,
        limits_known: false,
        durations_secs: Vec::new(),
        resolutions: Vec::new(),
        aspect_ratios: Vec::new(),
        source_images: None,
        max_input_references: None,
        generate_audio: None,
        transparent_background: None,
        seed: None,
        negative_prompt: None,
        seamless: None,
        source_images_blocker: None,
        observed_cost: None,
    }
}

/// A ComfyUI file, run the way the list recognised it: its header may be the only
/// place that says what it is.
async fn describe_local(
    config: &AppConfig,
    row: &ModelRow,
    modality: MediaModality,
) -> MediaModelCapabilities {
    let mut comfyui = config.comfyui.clone();
    let family = row
        .workflow
        .clone()
        .and_then(|name| serde_json::from_value::<ComfyFamily>(name.into()).ok());
    if let Some(family) = family {
        let folder = crate::core::comfyui::folder_of(family);
        comfyui
            .model_families
            .insert(format!("{folder}/{}", row.model), family);
    }
    crate::api::comfyui::reference_capabilities(&comfyui, &row.model, modality).await
}

/// Whether `media_generate` can start this row now: a ComfyUI file Kronn has a workflow
/// for, the model of a slot, or one a person allowed, unless something blocks it.
fn startable(
    config: &AppConfig,
    remote: Option<&ExternalApiConnection>,
    row: &ModelRow,
    modality: MediaModality,
) -> bool {
    if row.state == ModelState::Blocked {
        return false;
    }
    let Some(connection) = remote else {
        return row.workflow.is_some() || row.model.starts_with(GRAPH_MODEL_PREFIX);
    };
    crate::api::media::configured_media_model(connection, modality)
        .is_some_and(|slot| slot == row.model)
        || crate::api::media_models::allowed_besides_slot(
            &config.media_allowed_models,
            &connection.id,
            modality,
        )
        .any(|model| model == row.model)
}

fn asked_modality(kind: Option<&str>) -> Option<MediaModality> {
    MediaModality::parse(kind?)
}

/// `usable` asked of pictures, videos or files: what can start now. A past answer says
/// little there, as a model nobody allows any more once answered.
pub(super) fn keep_usable(
    config: &AppConfig,
    rows: &mut Vec<ModelRow>,
    query: &super::ModelQuery,
    connections: &[ExternalApiConnection],
) -> bool {
    let (Some(asked), Some(modality)) = (query.usable, asked_modality(query.kind.as_deref()))
    else {
        return false;
    };
    rows.retain(|row| {
        if !makes(row, modality) {
            return true;
        }
        let remote = connections
            .iter()
            .find(|connection| target_of(&connection.id) == row.target);
        let known =
            remote.is_some() || row.target == target_of(crate::core::comfyui::CONNECTION_ID);
        let can = known && startable(config, remote, row, modality);
        can == asked
    });
    true
}

/// Fill the page with the envelope `media_generate` checks for each model. Each
/// catalogue is read once for the page, whatever it names.
pub(super) async fn describe(
    state: &AppState,
    config: &AppConfig,
    rows: &mut [ModelRow],
    kind: Option<&str>,
    connections: &[ExternalApiConnection],
    history: &[MediaHistory],
) {
    let Some(modality) = asked_modality(kind) else {
        return;
    };
    let mut remote = Vec::new();
    for connection in connections {
        let target = target_of(&connection.id);
        if rows.iter().any(|row| row.target == target) {
            remote.push(async move {
                let read =
                    crate::api::media::media_catalogue(state, connection, modality, None).await;
                (target, (connection, read))
            });
        }
    }
    let remote: HashMap<_, _> = futures::future::join_all(remote)
        .await
        .into_iter()
        .collect();
    let local = crate::api::comfyui::local_source(&config.comfyui);
    let mut reads = Vec::new();
    for row in rows.iter() {
        let source = remote.get(&row.target);
        let is_local = row.target == target_of(&local.id);
        let local = &local;
        reads.push(async move {
            if row.model.starts_with(crate::models::GRAPH_MODEL_PREFIX) {
                return makes(row, modality)
                    .then(|| saved_workflow(startable(config, None, row, modality)));
            }
            let (connection, advertised) = match source {
                _ if !makes(row, modality) => return None,
                Some((connection, read)) => (
                    *connection,
                    read.as_ref()
                        .and_then(|models| models.iter().find(|entry| entry.model == row.model))
                        .cloned(),
                ),
                None if is_local => (local, Some(describe_local(config, row, modality).await)),
                None => return None,
            };
            let known = advertised.is_some();
            let resolved = crate::api::media_reference_settings::resolve(
                connection,
                &row.model,
                modality,
                advertised,
                &config.media_reference_limits,
            );
            let cost = observed_cost(history, row, modality);
            let usable = startable(config, (!is_local).then_some(connection), row, modality);
            Some(facts(connection, resolved, known, cost, usable))
        });
    }
    let found: Vec<_> = futures::stream::iter(reads)
        .buffered(PARALLEL_READS)
        .collect()
        .await;
    for (row, media) in rows.iter_mut().zip(found) {
        row.media = media;
    }
}
