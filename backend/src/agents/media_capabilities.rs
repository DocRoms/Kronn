//! What a provider says one media model can actually do.
//!
//! The launcher used to offer a hard-coded list — 3 s, 1080p, four ratios —
//! against a catalogue that answers something else entirely: `seedance-2.0-mini`
//! accepts 4..15 s, only 480p/720p, and seven ratios. Offering 3 s meant
//! offering a click that the provider rejects, and hiding six ratios it does
//! support. Nothing here is inferred: a field the provider does not advertise
//! stays empty, and an empty field means "do not offer it", never "offer
//! everything".
//!
//! The two OpenRouter catalogues have DIFFERENT shapes, measured rather than
//! assumed:
//!   * `/v1/videos/models` is flat — `supported_durations`, `supported_resolutions`,
//!     `supported_aspect_ratios`, `supported_frame_images`, `generate_audio`;
//!   * `/v1/images/models` nests typed entries under `supported_parameters`
//!     (`aspect_ratio` and `resolution` as enums, `input_references` as a range).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::models::{MediaModality, MediaReferenceMode};

/// Where a still image can be pinned in a generated clip. Only what the model
/// advertises; nothing is offered by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaFramePosition {
    FirstFrame,
    LastFrame,
}

impl MediaFramePosition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstFrame => "first_frame",
            Self::LastFrame => "last_frame",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "first_frame" => Some(Self::FirstFrame),
            "last_frame" => Some(Self::LastFrame),
            _ => None,
        }
    }
}

/// The advertised envelope of one model, as the launcher must present it.
///
/// Every list is "what the provider named". An empty list is a statement — the
/// capability is not offered — and the UI must render it as such rather than
/// falling back to a default that would be rejected at submission time.
// No `Default`: an envelope without a modality describes nothing, and the
// only honest way to build one is to read a catalogue entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaModelCapabilities {
    pub model: String,
    pub modality: MediaModality,
    /// Seconds, exactly as advertised. Video only.
    pub durations_secs: Vec<u32>,
    pub resolutions: Vec<String>,
    pub aspect_ratios: Vec<String>,
    /// Where a source image may be pinned. Empty means this model does not
    /// take an input frame at all.
    pub frame_positions: Vec<MediaFramePosition>,
    /// How many reference images the model accepts. `None` means the provider
    /// says nothing, which is not the same as zero — but the UI treats both as
    /// "do not offer it" rather than guessing.
    pub max_input_references: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reference_support: Option<crate::models::MediaReferenceSupport>,
    /// Whether the model itself advertises a soundtrack switch. A model that
    /// does not name it must not be shown an audio checkbox (KT-553).
    pub generate_audio: Option<bool>,
    /// Images only. `None` when no catalogue describes the model; one that
    /// describes it without a word about transparency means no.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transparent_background: Option<bool>,
    /// Whether the caller may choose the seed. `None` when nothing says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seed: Option<bool>,
    /// Whether the caller may say what the result must avoid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub negative_prompt: Option<bool>,
    /// Whether a texture that continues across its edges can be asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seamless: Option<bool>,
    /// What the source lacks to make one, when its model could.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seamless_blocker: Option<String>,
    /// Whether PNG can be asked for by name: some models answer in JPEG, which
    /// has no transparency, unless told.
    #[serde(skip)]
    #[ts(skip)]
    pub png_by_name: bool,
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Reads the flat video-catalogue entry.
pub(crate) fn video_capabilities(entry: &Value) -> MediaModelCapabilities {
    MediaModelCapabilities {
        model: entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        modality: MediaModality::Video,
        durations_secs: entry
            .get("supported_durations")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_u64)
                    .map(|value| value as u32)
                    .collect()
            })
            .unwrap_or_default(),
        resolutions: strings(entry.get("supported_resolutions")),
        aspect_ratios: strings(entry.get("supported_aspect_ratios")),
        frame_positions: strings(entry.get("supported_frame_images"))
            .iter()
            .filter_map(|value| MediaFramePosition::parse(value))
            .collect(),
        // Videos advertise no reference-image count anywhere in this
        // catalogue: the only structured image input they name is a frame.
        max_input_references: None,
        reference_support: None,
        generate_audio: entry.get("generate_audio").and_then(Value::as_bool),
        transparent_background: None,
        seed: entry.get("seed").and_then(Value::as_bool),
        negative_prompt: None,
        seamless: None,
        seamless_blocker: None,
        png_by_name: false,
    }
}

/// Reads the nested image-catalogue entry, whose parameters are typed.
pub(crate) fn image_capabilities(entry: &Value) -> MediaModelCapabilities {
    let parameters = entry.get("supported_parameters");
    let listed = |name: &str| {
        parameters
            .and_then(|parameters| parameters.get(name))
            .filter(|parameter| parameter.get("type").and_then(Value::as_str) == Some("enum"))
            .map(|parameter| strings(parameter.get("values")))
            .unwrap_or_default()
    };
    let max_input_references = parameters
        .and_then(|parameters| parameters.get("input_references"))
        .filter(|references| references.get("type").and_then(Value::as_str) == Some("range"))
        .and_then(|references| references.get("max"))
        .and_then(Value::as_u64)
        .map(|max| max as u32);
    let formats = listed("output_format");
    let png_by_name = formats.iter().any(|format| format == "png");
    MediaModelCapabilities {
        model: entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        modality: MediaModality::Image,
        durations_secs: Vec::new(),
        resolutions: listed("resolution"),
        aspect_ratios: listed("aspect_ratio"),
        frame_positions: Vec::new(),
        max_input_references,
        reference_support: None,
        generate_audio: None,
        transparent_background: Some(
            listed("background")
                .iter()
                .any(|value| value == "transparent")
                && (formats.is_empty() || png_by_name),
        ),
        // Listed as `{"type": "boolean"}`: named means accepted.
        seed: parameters.map(|parameters| parameters.get("seed").is_some()),
        negative_prompt: None,
        seamless: None,
        seamless_blocker: None,
        png_by_name,
    }
}

/// Reads every named entry of one catalogue payload, in the provider's order.
/// `None` when the payload is not a catalogue: "this provider lists nothing we
/// can read" is not "this provider has no model".
///
/// An entry with a value the parser does not know keeps what did parse.
pub fn catalogue_capabilities(
    body: &Value,
    modality: MediaModality,
) -> Option<Vec<MediaModelCapabilities>> {
    Some(
        body.get("data")?
            .as_array()?
            .iter()
            .map(|entry| match modality {
                MediaModality::Video => video_capabilities(entry),
                // No provider catalogue describes a saved workflow.
                MediaModality::Image | MediaModality::File => image_capabilities(entry),
            })
            .filter(|entry| !entry.model.is_empty())
            .collect(),
    )
}

impl MediaModelCapabilities {
    /// Whether this model advertises the requested use of a source image.
    ///
    /// A frame is checked against `supported_frame_images`; a visual reference
    /// against the reference count, because no video model lists "reference"
    /// as a frame — the two are different capabilities in both catalogues, and
    /// treating them as one would offer image-to-video on a model that only
    /// accepts reference pictures.
    pub fn supports_reference_mode(&self, mode: MediaReferenceMode) -> bool {
        match mode.frame_capability() {
            Some(frame) => self
                .frame_positions
                .iter()
                .any(|position| position.as_str() == frame),
            None => self.max_input_references.unwrap_or(0) > 0,
        }
    }

    /// What to name in a refusal, so the caller knows what to pick instead.
    pub fn advertised_modes(&self) -> Vec<&'static str> {
        let mut modes: Vec<&'static str> = self
            .frame_positions
            .iter()
            .map(|position| position.as_str())
            .collect();
        if self.max_input_references.unwrap_or(0) > 0 {
            modes.push("reference");
        }
        modes
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn capabilities_for(
        body: &Value,
        model: &str,
        modality: MediaModality,
    ) -> Option<MediaModelCapabilities> {
        catalogue_capabilities(body, modality)?
            .into_iter()
            .find(|entry| entry.model == model)
    }

    #[test]
    fn the_whole_catalogue_is_read_and_an_unknown_value_drops_only_itself() {
        let videos = catalogue_capabilities(
            &json!({"data": [
                {"id": "one/clip", "supported_durations": [4, 5],
                 "supported_frame_images": ["middle_frame", "first_frame"]},
                {"id": "two/clip"},
                {"supported_durations": [8]}
            ]}),
            MediaModality::Video,
        )
        .unwrap();
        let names: Vec<_> = videos.iter().map(|video| video.model.as_str()).collect();
        assert_eq!(names, ["one/clip", "two/clip"]);
        assert_eq!(videos[0].durations_secs, [4, 5]);
        assert_eq!(videos[0].frame_positions, [MediaFramePosition::FirstFrame]);
        assert!(videos[1].frame_positions.is_empty());
        for unreadable in [json!({}), json!([]), json!({"data": "soon"})] {
            assert_eq!(
                catalogue_capabilities(&unreadable, MediaModality::Image),
                None
            );
        }
        assert_eq!(
            catalogue_capabilities(&json!({"data": []}), MediaModality::Image),
            Some(vec![])
        );
    }

    /// Captured verbatim from `GET /api/v1/videos/models` on 2026-09-02.
    fn seedance() -> Value {
        json!({"data": [{
            "id": "bytedance/seedance-2.0-mini",
            "name": "ByteDance: Seedance 2.0 Mini",
            "supported_resolutions": ["480p", "720p"],
            "supported_aspect_ratios": ["1:1", "3:4", "9:16", "4:3", "16:9", "21:9", "9:21"],
            "supported_durations": [4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            "supported_frame_images": ["first_frame", "last_frame"],
            "generate_audio": true,
            "seed": true
        }]})
    }

    /// Captured verbatim from `GET /api/v1/images/models` on 2026-09-02.
    fn nano_banana() -> Value {
        json!({"data": [{
            "id": "google/gemini-2.5-flash-image",
            "architecture": {"input_modalities": ["image", "text"], "output_modalities": ["image", "text"]},
            "supported_parameters": {
                "aspect_ratio": {"type": "enum", "values": ["1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9"]},
                "n": {"type": "range", "min": 1, "max": 1},
                "input_references": {"type": "range", "min": 0, "max": 3}
            }
        }]})
    }

    #[test]
    fn a_video_model_is_read_from_the_flat_catalogue() {
        let caps = capabilities_for(
            &seedance(),
            "bytedance/seedance-2.0-mini",
            MediaModality::Video,
        )
        .expect("the model is in the catalogue");
        // The launcher offered 3 s and 1080p, which this model rejects, and
        // hid six of the seven ratios it accepts.
        assert_eq!(caps.durations_secs.first(), Some(&4));
        assert_eq!(caps.durations_secs.last(), Some(&15));
        assert!(!caps.durations_secs.contains(&3));
        assert_eq!(caps.resolutions, vec!["480p", "720p"]);
        assert!(!caps.resolutions.iter().any(|value| value == "1080p"));
        assert_eq!(caps.aspect_ratios.len(), 7);
        assert_eq!(
            caps.frame_positions,
            vec![
                MediaFramePosition::FirstFrame,
                MediaFramePosition::LastFrame
            ]
        );
        assert_eq!(caps.generate_audio, Some(true));
    }

    #[test]
    fn an_image_model_is_read_from_the_nested_catalogue() {
        let caps = capabilities_for(
            &nano_banana(),
            "google/gemini-2.5-flash-image",
            MediaModality::Image,
        )
        .expect("the model is in the catalogue");
        assert_eq!(caps.aspect_ratios.len(), 10);
        assert_eq!(caps.max_input_references, Some(3));
        // Durations and frame positions belong to video; reading them here
        // would offer a clip's controls on a picture.
        assert!(caps.durations_secs.is_empty());
        assert!(caps.frame_positions.is_empty());
    }

    #[test]
    fn a_model_that_advertises_nothing_offers_nothing() {
        // Four of the 28 video models name no frame image at all. Treating
        // absence as "everything" would offer a mode the provider refuses.
        let body = json!({"data": [{"id": "runway/aleph-2", "supported_frame_images": null}]});
        let caps = capabilities_for(&body, "runway/aleph-2", MediaModality::Video).unwrap();
        assert!(caps.frame_positions.is_empty());
        assert!(caps.durations_secs.is_empty());
        assert!(caps.resolutions.is_empty());
        assert_eq!(caps.generate_audio, None);
    }

    #[test]
    fn a_transparent_background_needs_a_format_that_can_carry_it() {
        let read = |parameters: Value| {
            let entry = image_capabilities(&json!({"id": "m", "supported_parameters": parameters}));
            (entry.transparent_background, entry.png_by_name)
        };
        let values = |values: &[&str]| json!({"type": "enum", "values": values});
        let clear = values(&["auto", "transparent"]);
        assert_eq!(read(json!({"background": clear})), (Some(true), false));
        assert_eq!(
            read(json!({"background": clear, "output_format": values(&["png", "jpeg"])})),
            (Some(true), true)
        );
        assert_eq!(
            read(json!({"background": clear, "output_format": values(&["jpeg"])})),
            (Some(false), false)
        );
        assert_eq!(
            read(json!({"background": values(&["auto", "opaque"])})).0,
            Some(false)
        );
        assert_eq!(read(json!({})).0, Some(false));
        let silent = image_capabilities(&json!({"id": "m"}));
        assert_eq!(silent.transparent_background, Some(false));
    }

    #[test]
    fn an_unknown_model_is_absent_not_empty() {
        // "The provider never mentioned it" must stay distinguishable from
        // "it supports nothing": only the first lets the caller keep the
        // operator's own configuration.
        assert!(capabilities_for(&seedance(), "some/other-model", MediaModality::Video).is_none());
    }

    #[test]
    fn a_frame_mode_is_checked_against_frames_and_a_reference_against_references() {
        let video = capabilities_for(
            &seedance(),
            "bytedance/seedance-2.0-mini",
            MediaModality::Video,
        )
        .unwrap();
        assert!(video.supports_reference_mode(MediaReferenceMode::FirstFrame));
        assert!(video.supports_reference_mode(MediaReferenceMode::LastFrame));
        // No video model lists "reference" as a frame, and this one advertises
        // no reference count either: offering it would be image-to-video on a
        // capability the provider never named.
        assert!(!video.supports_reference_mode(MediaReferenceMode::Reference));
        assert_eq!(video.advertised_modes(), vec!["first_frame", "last_frame"]);

        let image = capabilities_for(
            &nano_banana(),
            "google/gemini-2.5-flash-image",
            MediaModality::Image,
        )
        .unwrap();
        assert!(image.supports_reference_mode(MediaReferenceMode::Reference));
        assert!(!image.supports_reference_mode(MediaReferenceMode::FirstFrame));
        assert_eq!(image.advertised_modes(), vec!["reference"]);
    }

    #[test]
    fn a_model_advertising_only_a_first_frame_refuses_the_last_one() {
        // 9 of the 28 video models are in exactly this case.
        let body =
            json!({"data": [{"id": "alibaba/wan-3.0", "supported_frame_images": ["first_frame"]}]});
        let caps = capabilities_for(&body, "alibaba/wan-3.0", MediaModality::Video).unwrap();
        assert!(caps.supports_reference_mode(MediaReferenceMode::FirstFrame));
        assert!(!caps.supports_reference_mode(MediaReferenceMode::LastFrame));
    }

    #[test]
    fn an_unparseable_frame_position_is_dropped_rather_than_guessed() {
        let body = json!({"data": [{
            "id": "m", "supported_frame_images": ["first_frame", "middle_frame"]
        }]});
        let caps = capabilities_for(&body, "m", MediaModality::Video).unwrap();
        assert_eq!(caps.frame_positions, vec![MediaFramePosition::FirstFrame]);
    }
}
