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
    /// The command-line session that asked for it or added it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub cli_session: Option<i64>,
    /// When it was made, when that is known; `created_at` is when it was added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub made_at: Option<String>,
    /// Which file of its generation it is: one may make several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_id: Option<String>,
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
    /// What it is, in the words of a person or an agent.
    #[serde(default)]
    pub description: String,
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
    /// How many files answer the question, all pages together.
    #[serde(default)]
    #[ts(type = "number")]
    pub total: u64,
    /// The page given, from 1: the last one when a later one was asked for.
    #[serde(default)]
    #[ts(type = "number")]
    pub page: usize,
}

/// The order of the files of the library.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AssetSort {
    #[default]
    Newest,
    Oldest,
    Name,
    Largest,
    Smallest,
}

/// Where a file is found outside the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AssetUse {
    Discussion,
    Exported,
    /// Neither in a discussion nor exported.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetTagCount {
    pub tag: String,
    #[ts(type = "number")]
    pub files: u64,
}

/// Several files at once.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetSelection {
    pub ids: Vec<String>,
}

/// What deleting a selection removes, and how many of its files are found elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetSelectionFacts {
    /// Those still in the library, in the order asked.
    pub ids: Vec<String>,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number")]
    pub in_discussions: u64,
    #[ts(type = "number")]
    pub exported: u64,
    #[ts(type = "number")]
    pub other_spaces: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetNotDeleted {
    pub id: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetsDeleted {
    pub deleted: Vec<String>,
    /// Already removed by another request.
    pub gone: Vec<String>,
    pub failed: Vec<AssetNotDeleted>,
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
    /// Largest file of an Artifact, in MB.
    #[serde(default = "default_page_file_mb")]
    pub page_file_mb: u32,
    /// Everything one revision of an Artifact may hold, in MB.
    #[serde(default = "default_page_mb")]
    pub page_mb: u32,
    /// The shared save of an Artifact (`kronn.state`), in MB.
    #[serde(default = "default_page_state_mb")]
    pub page_state_mb: u32,
}

fn default_page_state_mb() -> u32 {
    AssetLimits::default().page_state_mb
}

fn default_page_file_mb() -> u32 {
    AssetLimits::default().page_file_mb
}

fn default_page_mb() -> u32 {
    AssetLimits::default().page_mb
}

impl Default for AssetLimits {
    fn default() -> Self {
        Self {
            file_mb: 250,
            scope_mb: 5_000,
            min_free_mb: 2_000,
            page_file_mb: 50,
            page_mb: 200,
            page_state_mb: 1,
        }
    }
}

impl AssetLimits {
    pub const MB: u64 = 1_000_000;
    /// A save is sent and written whole each time. Same number in `live-page-state-runtime.ts`.
    pub const MAX_PAGE_STATE_MB: u32 = 32;

    pub fn file_bytes(self) -> u64 {
        u64::from(self.file_mb) * Self::MB
    }
    pub fn page_bytes(self) -> u64 {
        u64::from(self.page_mb) * Self::MB
    }
    pub fn page_state_bytes(self) -> u64 {
        u64::from(self.page_state_mb.min(Self::MAX_PAGE_STATE_MB)) * Self::MB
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

/// One origin, with the names a person knows its discussion and its session by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetOrigin {
    pub source: AssetSource,
    /// Absent when the discussion was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub discussion_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetDetails {
    pub asset: Asset,
    pub origins: Vec<AssetOrigin>,
    /// The discussions that hold the same content.
    pub discussions: Vec<AssetInDiscussion>,
    /// Attachments remain to be compared: ask again for the rest.
    pub checking: bool,
    /// The other spaces that hold it; `null` is General.
    pub spaces: Vec<Option<String>>,
    /// The latest first.
    pub exports: Vec<AssetExport>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetInDiscussion {
    pub discussion_id: String,
    pub title: String,
}

/// Where the file was written in a project. It may have moved since.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssetExport {
    /// Absent when the folder is in no known project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_name: Option<String>,
    pub folder: String,
    pub path: String,
    pub media_type: String,
    #[ts(type = "number")]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub height: Option<u32>,
    pub creator: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub cli_session: Option<i64>,
    pub times: u32,
    pub exported_at: String,
}

/// Generations the library does not hold: made before it existed, or refused by it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OlderGenerations {
    #[ts(type = "number")]
    pub files: u64,
    /// At most: a content that is there twice is stored once.
    #[ts(type = "number")]
    pub bytes: u64,
    /// Known, but no longer on the disk.
    #[ts(type = "number")]
    pub missing: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OlderImport {
    #[ts(type = "number")]
    pub added: u64,
    #[ts(type = "number")]
    pub refused: u64,
}
