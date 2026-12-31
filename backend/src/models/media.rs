//! Media generation (image / video) over HTTP providers.
//!
//! Two provider facts drive this whole model, both measured rather than
//! assumed on `bytedance/seedance-2.0-mini` (5 s, "480p", 16:9):
//!   * the requested resolution is NOT what comes back (864x496), so rendered
//!     dimensions are read from the produced file, never from the request;
//!   * the billed cost is NOT rate x duration (0.0708932 USD against 0.0678
//!     implied) and the usage payload carries no token count, so the declared
//!     cost is persisted verbatim in its own counter.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// An operator limit belongs to an exact serving model, not to a mutable slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaReferenceLimit {
    pub connection_id: String,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow: Option<String>,
    pub model: String,
    pub modality: MediaModality,
    pub max_input_references: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaReferenceLimitSource {
    Provider,
    Workflow,
    Configured,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaReferenceSupport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow: Option<String>,
    pub source: MediaReferenceLimitSource,
    pub advertised_max: Option<u32>,
    pub configured_max: Option<u32>,
    /// A missing transport or dependency is not evidence about the model.
    pub blocker: Option<String>,
}

/// A model a person allows on a billed source, besides the one in its slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaAllowedModel {
    pub connection_id: String,
    pub modality: MediaModality,
    pub model: String,
}

/// The local workflow accepted with the source images, kept across queueing and retries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComfyReferenceContext {
    pub endpoint: String,
    pub family: crate::core::comfyui::ComfyFamily,
    pub settings: crate::core::comfyui::ComfyGenSettings,
}

/// What the model outputs. The execution family is the same for both, so this
/// belongs to the job and its result — not to a separate run kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaModality {
    Image,
    Video,
    /// Anything else a ComfyUI workflow of the user makes: a 3D model, a sound, a text.
    File,
}

impl MediaModality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::File => "file",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            "file" => Some(Self::File),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaJobStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

impl MediaJobStatus {
    /// Whether this generation has stopped moving — settled, one way or another.
    ///
    /// Named rather than matched at each site: a caller that lists only the
    /// happy endings leaves an agent waiting for ever on a clip the provider
    /// refused, and that mistake is invisible until someone is stuck.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "timed_out" => Some(Self::TimedOut),
            _ => None,
        }
    }

    /// A job still owed work. Terminal states are never re-claimed.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }

    /// Maps to the shared run vocabulary consumed by `RunStatusCard`. Typed
    /// rather than a string: a typo in a status name would otherwise reach
    /// the UI as an unknown state.
    pub fn shared_run_status(self) -> crate::models::SharedRunStatus {
        use crate::models::SharedRunStatus as S;
        match self {
            Self::Pending => S::Queued,
            Self::Running => S::Running,
            Self::Completed => S::Success,
            Self::Failed => S::Failed,
            Self::Cancelled => S::Cancelled,
            Self::TimedOut => S::Timeout,
        }
    }
}

/// How a source image is used by a generation.
///
/// Kept apart from the provider's advertised `MediaFramePosition`: this is what
/// the CALLER asked for and what the job persists, while the capability is what
/// one model happens to accept today. A model losing `last_frame` tomorrow must
/// not silently reinterpret a stored job as something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaReferenceMode {
    /// The clip starts on this exact picture.
    FirstFrame,
    /// The clip ends on this exact picture.
    LastFrame,
    /// A visual reference the model draws from, not a frame it must reproduce.
    Reference,
}

impl MediaReferenceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstFrame => "first_frame",
            Self::LastFrame => "last_frame",
            Self::Reference => "reference",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "first_frame" => Some(Self::FirstFrame),
            "last_frame" => Some(Self::LastFrame),
            "reference" => Some(Self::Reference),
            _ => None,
        }
    }

    /// The advertised capability this mode requires, when it is a frame at
    /// all. `Reference` is not a frame: no model advertises it under
    /// `supported_frame_images`, so it is checked against reference support.
    pub fn frame_capability(self) -> Option<&'static str> {
        match self {
            Self::FirstFrame => Some("first_frame"),
            Self::LastFrame => Some("last_frame"),
            Self::Reference => None,
        }
    }
}

/// Generation parameters as REQUESTED. The provider may honour them loosely,
/// so nothing downstream may treat these as describing the output.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_ratio: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generate_audio: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub transparent_background: bool,
    /// The model the caller named. Absent: the slot decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// Chosen by the caller. The seed really used is in the recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub seed: Option<u64>,
    /// What the result must avoid. Empty avoids nothing; absent keeps the
    /// source's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub negative_prompt: Option<String>,
    /// A texture that continues across its own edges, on both axes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seamless: bool,
    /// Asked by name only when the model's catalogue lists it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_format: Option<String>,
    /// Context files of the SAME discussion used as visual sources. Only ids
    /// are stored: the bytes are read at execution time, so a job resumed
    /// after a restart re-reads the same files instead of carrying a copy of
    /// them — and no local path or private URL is ever persisted, sent to a
    /// browser or handed to an agent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_asset_ids: Vec<String>,
    /// Single-image form written before several references existed. Read, and
    /// never written again: jobs recorded then must keep running unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_asset_id: Option<String>,
    /// What those images are for. Meaningless — and refused — without an asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_mode: Option<MediaReferenceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comfyui_reference_context: Option<ComfyReferenceContext>,
    /// What a saved workflow was asked, a seed nobody chose left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub graph: Option<super::GraphRun>,
    /// KT-1706 — the sources (ComfyUI, connection ids) this generation was already
    /// handed over from because they could not serve it, so a fallback never
    /// comes back to one of them. Written by the runner only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_from: Vec<String>,
}

impl MediaParams {
    /// The source images of this job, whichever form recorded them. One list,
    /// so no caller has to remember that an older job wrote a single id.
    pub fn reference_ids(&self) -> Vec<String> {
        if !self.reference_asset_ids.is_empty() {
            return self.reference_asset_ids.clone();
        }
        self.reference_asset_id.clone().into_iter().collect()
    }
}

/// Largest seed a caller may choose: 48 bits, exact in a browser's numbers and
/// the range Kronn draws its own seeds from.
pub const MAX_MEDIA_SEED: u64 = (1 << 48) - 1;

/// What a generation runs with, fixed when it is accepted, so that a setting
/// changed while it waits does not change it, and so that it can be made again.
/// A field is absent when the source does not let Kronn choose it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaRecipe {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub negative_prompt: Option<String>,
    /// `true` when the picture was made to repeat; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seamless: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub steps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cfg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sampler: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scheduler: Option<String>,
    /// How much of a source image is redrawn, for a workflow that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub denoise: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
    /// The local workflow that runs the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow: Option<crate::core::comfyui::ComfyFamily>,
    /// What a saved workflow runs with, its seeds included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub graph: Option<super::GraphRun>,
    /// How long the source worked on it. Absent until it is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub took_ms: Option<u64>,
}

/// Cost of one generation, as the provider declared it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaCost {
    /// Verbatim provider value. Recomputing it from a published rate drifts
    /// from the actual invoice.
    pub cost_usd: f64,
    /// Bring-your-own-key generations can legitimately cost nothing; keeping
    /// the flag stops a zero from looking like a measurement failure.
    pub is_byok: bool,
}

/// What actually came back, read from the produced file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaRendered {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Coarse provider phase, for progress reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MediaPhase {
    Submitting,
    Polling,
    Downloading,
    Persisting,
}

/// Versioned payload published on the shared run. `progress` is absent unless
/// the provider actually measures it — an invented percentage is worse than
/// none, because it looks authoritative.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MediaRunResult {
    pub schema_version: u32,
    pub modality: MediaModality,
    pub phase: MediaPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_byok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_duration_ms: Option<u64>,
    /// The pictures this generation started from, so a viewer can see what a
    /// result was built on without reading the job's parameters. Ids, like
    /// everywhere else: the projection reaches a browser.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_asset_ids: Vec<String>,
    /// Single-image form of the field above, kept readable for runs published
    /// before a generation could start from several pictures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_asset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_mode: Option<MediaReferenceMode>,
    /// The model that ran, so a failed bubble says what failed (KT-1214).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recipe: Option<MediaRecipe>,
    /// The sources it was asked on first and that could not serve it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub moved_from: Vec<String>,
}

pub const MEDIA_RUN_RESULT_SCHEMA_VERSION: u32 = 1;

impl MediaRunResult {
    pub fn new(modality: MediaModality, phase: MediaPhase) -> Self {
        Self {
            schema_version: MEDIA_RUN_RESULT_SCHEMA_VERSION,
            modality,
            phase,
            progress: None,
            generation_id: None,
            asset_id: None,
            message_id: None,
            cost_usd: None,
            is_byok: None,
            width: None,
            height: None,
            media_duration_ms: None,
            reference_asset_ids: Vec::new(),
            reference_asset_id: None,
            reference_mode: None,
            model: None,
            recipe: None,
            moved_from: Vec::new(),
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn a_job_recorded_with_a_single_image_still_names_its_source() {
        // Jobs written before a generation could start from several pictures
        // must keep running: the runner asks for one list and gets it.
        let old = MediaParams {
            reference_asset_id: Some("asset-1".into()),
            reference_mode: Some(MediaReferenceMode::FirstFrame),
            ..MediaParams::default()
        };
        assert_eq!(old.reference_ids(), vec!["asset-1".to_string()]);

        let new = MediaParams {
            reference_asset_ids: vec!["a".into(), "b".into()],
            reference_mode: Some(MediaReferenceMode::Reference),
            ..MediaParams::default()
        };
        assert_eq!(new.reference_ids(), vec!["a".to_string(), "b".to_string()]);

        assert!(MediaParams::default().reference_ids().is_empty());
    }

    #[test]
    fn statuses_round_trip_through_their_db_form() {
        for status in [
            MediaJobStatus::Pending,
            MediaJobStatus::Running,
            MediaJobStatus::Completed,
            MediaJobStatus::Failed,
            MediaJobStatus::Cancelled,
            MediaJobStatus::TimedOut,
        ] {
            assert_eq!(MediaJobStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(MediaJobStatus::parse("Running"), None, "parsing is exact");
    }

    #[test]
    fn only_pending_and_running_are_claimable() {
        assert!(MediaJobStatus::Pending.is_active());
        assert!(MediaJobStatus::Running.is_active());
        for done in [
            MediaJobStatus::Completed,
            MediaJobStatus::Failed,
            MediaJobStatus::Cancelled,
            MediaJobStatus::TimedOut,
        ] {
            assert!(!done.is_active());
        }
    }

    #[test]
    fn shared_run_mapping_matches_the_agreed_vocabulary() {
        // Compared on the wire form, which is what RunStatusCard reads.
        let wire = |s: MediaJobStatus| serde_json::to_string(&s.shared_run_status()).unwrap();
        assert_eq!(wire(MediaJobStatus::Pending), "\"queued\"");
        assert_eq!(wire(MediaJobStatus::Running), "\"running\"");
        assert_eq!(wire(MediaJobStatus::Completed), "\"success\"");
        assert_eq!(wire(MediaJobStatus::Failed), "\"failed\"");
        assert_eq!(wire(MediaJobStatus::Cancelled), "\"cancelled\"");
        assert_eq!(wire(MediaJobStatus::TimedOut), "\"timeout\"");
    }

    #[test]
    fn media_is_a_single_shared_run_kind() {
        // Guards the contract: no per-modality kind may appear.
        let kind = serde_json::to_string(&crate::models::SharedRunKind::Media).unwrap();
        assert_eq!(kind, "\"media\"");
    }

    #[test]
    fn a_fresh_run_result_carries_no_invented_progress() {
        let r = MediaRunResult::new(MediaModality::Video, MediaPhase::Polling);
        assert_eq!(r.schema_version, 1);
        assert!(r.progress.is_none(), "progress exists only when measured");
        // Omitted rather than serialised as null, so consumers cannot read a
        // placeholder as a real measurement.
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains("progress"), "got {json}");
    }

    #[test]
    fn modality_serialises_lowercase_for_the_wire_and_the_db() {
        assert_eq!(MediaModality::Video.as_str(), "video");
        assert_eq!(
            serde_json::to_string(&MediaModality::Image).unwrap(),
            "\"image\""
        );
        assert_eq!(MediaModality::parse("video"), Some(MediaModality::Video));
        assert_eq!(MediaModality::parse("Video"), None);
    }
}
