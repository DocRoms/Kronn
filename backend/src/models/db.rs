// Database snapshot + export/import payloads. `DbInfo` is the small
// header the Settings page renders; `DbExport` is the full self-contained
// dump consumed by the import wizard with path remapping.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    AgentProfile, Contact, Directive, Discussion, Learning, LearningRejection, McpConfig,
    McpServer, Project, QuickApi, QuickExec, QuickPrompt, QuickPromptVersion, Skill, Workflow,
};

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct DbInfo {
    pub size_bytes: u64,
    pub project_count: u32,
    pub discussion_count: u32,
    pub message_count: u32,
    pub mcp_count: u32,
    pub workflow_count: u32,
    pub workflow_run_count: u32,
    pub custom_skill_count: u32,
    pub custom_profile_count: u32,
    pub custom_directive_count: u32,
    /// The `config.toml` this instance reads: the platform's data directory,
    /// or `KRONN_DATA_DIR`'s (KT-2335).
    pub config_path: String,
}

/// Where the database's weight actually sits, one entry per table.
///
/// Counts answer "how much is in here"; they do not answer "what should I
/// purge". A table of 34 678 messages weighing 41 MB and a table of 2 554
/// workflow runs weighing 2 620 MB are indistinguishable by row count, and the
/// second is the one worth acting on.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct DbTableUsage {
    pub name: String,
    /// The table's own b-tree plus every index on it — what dropping the rows
    /// would actually give back.
    pub bytes: u64,
    /// Of `bytes`, the part held by indexes rather than the rows themselves.
    pub index_bytes: u64,
    pub rows: u64,
}

/// The weight breakdown the Settings page charts.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct DbUsage {
    /// The `.db` file on disk.
    pub file_bytes: u64,
    /// The write-ahead log beside it. Counted apart because it is not durable
    /// weight — a checkpoint reclaims it — and reporting it inside the total
    /// would make a freshly checkpointed database look like it shrank.
    pub wal_bytes: u64,
    /// Pages the file still holds but no longer uses. This is what a VACUUM
    /// returns to the filesystem, and it is why a purge can leave the file the
    /// same size.
    pub free_bytes: u64,
    /// Every table, biggest first. The list is short enough to send whole;
    /// folding the tail is the chart's decision, not the measurement's.
    pub tables: Vec<DbTableUsage>,
}

/// What `POST /api/db/compact` changed, measured on disk around the VACUUM.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct DbCompaction {
    pub file_bytes_before: u64,
    pub wal_bytes_before: u64,
    pub file_bytes_after: u64,
    pub wal_bytes_after: u64,
    pub duration_ms: u64,
}

/// Current export schema version. Bump when a new table/field is added to
/// `DbExport` so import can WARN when restoring an older backup (whose missing
/// tables must NOT wipe newer data — see `do_import_db`'s selective clear).
pub const CURRENT_EXPORT_VERSION: u32 = 9;

#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DbExport {
    pub version: u32,
    pub exported_at: DateTime<Utc>,
    pub projects: Vec<Project>,
    pub discussions: Vec<Discussion>,
    #[serde(default)]
    pub workflows: Vec<Workflow>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
    #[serde(default)]
    pub mcp_configs: Vec<McpConfig>,
    #[serde(default)]
    pub custom_skills: Vec<Skill>,
    #[serde(default)]
    pub custom_directives: Vec<Directive>,
    #[serde(default)]
    pub custom_profiles: Vec<AgentProfile>,
    #[serde(default)]
    pub contacts: Vec<Contact>,
    #[serde(default)]
    pub quick_prompts: Vec<QuickPrompt>,
    /// 0.8.9 — Quick APIs (reusable saved API calls). `#[serde(default)]` keeps
    /// v3 exports (which had no `quick_apis` field) importable.
    #[serde(default)]
    pub quick_apis: Vec<QuickApi>,
    /// v6 — reusable shell-free CLI collectors. Older exports leave the local
    /// Quick Exec library untouched because this field deserializes empty.
    #[serde(default)]
    pub quick_execs: Vec<QuickExec>,
    /// 0.8.9 — Continual-learning candidates (the agent-proposed durable
    /// facts/preferences). Same back-compat default as `quick_apis`.
    #[serde(default)]
    pub learnings: Vec<Learning>,
    /// v5 (passe D) — QP version history; without it, imports silently lost
    /// the version metrics lineage. `default` keeps v4 exports importable.
    #[serde(default)]
    pub quick_prompt_versions: Vec<QuickPromptVersion>,
    /// v5 (passe D) — anti-repetition rejection counters for learnings.
    #[serde(default)]
    pub learning_rejections: Vec<LearningRejection>,
    /// v7 (KT-1111) — what makes a discussion an assistant conversation.
    /// Older archives have none: their discussions import as ordinary ones.
    #[serde(default)]
    pub assistant_conversations: Vec<AssistantConversationLink>,
    /// v7 (KT-1026) — plugin access policies. `None` (an older export) keeps
    /// the local policies; `Some` replaces them, an empty list included.
    #[serde(default)]
    #[ts(optional)]
    pub api_access_policies: Option<Vec<crate::models::ApiAccessPolicyEntry>>,
    /// KT-1017 — a MAC, under this instance's key, over the workflows and
    /// Quick Execs: a restore keeps their approvals only when it verifies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trust_seal: Option<String>,
    /// v8 (KT-1602) — uploaded context files: the rows only. The bytes travel
    /// as `context-files/<id>` entries of the ZIP, not inside this JSON. An
    /// older archive has none: the local context files are left as they are.
    #[serde(default)]
    pub context_files: Vec<ContextFileRecord>,
    /// KT-2729 — ComfyUI workflows a person saved. Added to those already here, never
    /// replaced, and approved again before they run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ExportedGraph>>")]
    pub media_workflows: Vec<ExportedGraph>,
    /// v9 (KT-2202) — the revisions of the workflows. An older archive has none: the
    /// history here stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow_history: Option<WorkflowHistory>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowHistory {
    /// Each text once, by its hash.
    pub texts: std::collections::BTreeMap<String, String>,
    pub revisions: Vec<ArchivedWorkflowRevision>,
    /// As `trust_seal`, over this history: without it, its lines are an agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seal: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArchivedWorkflowRevision {
    pub id: String,
    pub workflow_id: String,
    pub revision: u32,
    pub place: String,
    pub author_kind: crate::models::WorkflowAuthorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restored_from: Option<u32>,
    pub created_at: DateTime<Utc>,
    /// Path to the hash of its text.
    pub files: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportedGraph {
    pub id: String,
    pub version: crate::models::SavedGraph,
    /// A change that waited beside the version that ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub change: Option<crate::models::SavedGraph>,
}

/// A `context_files` row as exported. The bytes are a separate, optional ZIP
/// entry (`has_blob`), and the source machine's `disk_path` is kept out of the
/// archive: an import writes the bytes under its own context-file store.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ContextFileRecord {
    pub id: String,
    pub discussion_id: String,
    pub filename: String,
    pub mime_type: String,
    pub original_size: u64,
    pub extracted_text: String,
    pub extracted_size: u64,
    pub message_id: Option<String>,
    #[serde(default)]
    pub extracted_from_asset_id: Option<String>,
    /// The column as stored (`YYYY-MM-DD HH:MM:SS`), kept verbatim.
    pub created_at: String,
    /// The file's bytes are in the archive as `context-files/<id>`.
    #[serde(default)]
    pub has_blob: bool,
    /// Where the bytes live on THIS machine, for the exporter only: never
    /// written to the archive, never read back from one.
    #[serde(skip)]
    #[ts(skip)]
    pub disk_path: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportResult {
    pub warnings: Vec<String>,
    pub invalid_paths: Vec<String>,
    /// Artifacts the archive added.
    pub artifacts_added: u32,
    /// Titles of those already here, left as they are.
    pub artifacts_kept: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AssistantKind {
    /// The Custom API plugin form (create or edit).
    CustomApi,
    /// An ApiCall step of a workflow or a Quick API.
    ApiCallStep,
}

impl AssistantKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CustomApi => "custom_api",
            Self::ApiCallStep => "api_call_step",
        }
    }
}

/// A link as stored, for the logical export.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssistantConversationLink {
    pub discussion_id: String,
    pub kind: AssistantKind,
    pub target_id: Option<String>,
    pub target_step: Option<String>,
    pub plugin_id: Option<String>,
    pub target_label: String,
    pub last_proposal_signature: Option<String>,
    pub last_applied_signature: Option<String>,
    pub last_applied_at: Option<String>,
    pub created_at: String,
}

/// Secret values a client sends with a request so the server can mask them.
/// Used for that request only: never stored, never logged.
#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub struct TransientSecrets(Vec<String>);

impl TransientSecrets {
    pub fn values(&self) -> &[String] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|value| value.trim().is_empty())
    }
}

impl std::fmt::Debug for TransientSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TransientSecrets({} redacted)", self.0.len())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl From<Vec<String>> for TransientSecrets {
    fn from(values: Vec<String>) -> Self {
        Self(values)
    }
}

/// What a discussion is created for when it is an assistant conversation:
/// the link is written in the discussion's own transaction, and `secrets`
/// are masked out of its title and first message before anything is stored.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct AssistantContext {
    pub kind: AssistantKind,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub target_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub target_step: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub plugin_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub target_label: Option<String>,
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub secrets: TransientSecrets,
}
