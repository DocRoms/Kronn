//! The library: files stored once by content, per project or in General (KT-2074).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How a file came into the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AssetSourceKind {
    Upload,
    MediaJob,
    DiscussionFile,
    Extraction,
    WorkflowStep,
    Agent,
    /// Copied from another space of the library.
    Copy,
}

impl AssetSourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::MediaJob => "media_job",
            Self::DiscussionFile => "discussion_file",
            Self::Extraction => "extraction",
            Self::WorkflowStep => "workflow_step",
            Self::Agent => "agent",
            Self::Copy => "copy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "upload" => Self::Upload,
            "media_job" => Self::MediaJob,
            "discussion_file" => Self::DiscussionFile,
            "extraction" => Self::Extraction,
            "workflow_step" => Self::WorkflowStep,
            "agent" => Self::Agent,
            "copy" => Self::Copy,
            _ => return None,
        })
    }
}

/// One origin of a file. The discussion, the prompt and the recipe are left out for
/// a caller that may not read that discussion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetSource {
    pub kind: AssetSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub discussion_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt: Option<String>,
    /// What the generation was made with, as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub recipe_json: Option<String>,
    pub creator: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Asset {
    pub id: String,
    /// `None`: the General space.
    pub project_id: Option<String>,
    pub name: String,
    pub media_type: String,
    #[ts(type = "number")]
    pub size: u64,
    pub sha256: String,
    pub tags: Vec<String>,
    pub sources: Vec<AssetSource>,
    /// Made to repeat without a seam: a resize keeps it so.
    #[serde(default)]
    pub seamless: bool,
    pub creator: String,
    pub created_at: String,
    pub updated_at: String,
}

/// What adding a file gave: `already_there` when this space held the same content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetAdded {
    pub asset: Asset,
    pub already_there: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetPage {
    pub assets: Vec<Asset>,
    /// Pass it back as `cursor` for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
}

/// The three limits of the library, set by a person in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetLimits {
    /// Largest file, in MB.
    pub file_mb: u32,
    /// Everything one project, or General, may hold, in MB.
    pub scope_mb: u32,
    /// Disk space always left free, in MB.
    pub min_free_mb: u32,
}

impl Default for AssetLimits {
    fn default() -> Self {
        Self {
            file_mb: 250,
            scope_mb: 5_000,
            min_free_mb: 2_000,
        }
    }
}

impl AssetLimits {
    pub const MB: u64 = 1_000_000;

    pub fn file_bytes(self) -> u64 {
        u64::from(self.file_mb) * Self::MB
    }
    pub fn scope_bytes(self) -> u64 {
        u64::from(self.scope_mb) * Self::MB
    }
    pub fn min_free_bytes(self) -> u64 {
        u64::from(self.min_free_mb) * Self::MB
    }
}

/// Where a finished generation is in the library, or why it is not there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LibraryPlace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// Its file stays in the discussion and can be added again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// What one space holds, next to its limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetUsage {
    pub project_id: Option<String>,
    #[ts(type = "number")]
    pub files: u64,
    #[ts(type = "number")]
    pub bytes: u64,
    pub limits: AssetLimits,
}
