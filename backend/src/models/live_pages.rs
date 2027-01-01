use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePage {
    pub id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub slug: String,
    pub current_revision_id: String,
    pub data_revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_published_at: Option<DateTime<Utc>>,
    /// User-pinned / favorite Page — favorites surface first in the library.
    pub pinned: bool,
    /// Archived Pages remain addressable by workflows and can be restored.
    pub archived: bool,
    /// UTF-8 bytes of the current revision's HTML. No limit applies to it:
    /// the UI grades it against the weight thresholds (#252).
    #[serde(default)]
    pub html_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageRevision {
    pub id: String,
    pub page_id: String,
    pub revision: u64,
    /// Its `index.html`.
    pub html: String,
    pub created_by_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    /// The files beside `index.html`, by path. Absent: none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<LivePageFile>>", optional)]
    pub files: Vec<LivePageFile>,
    /// It may play video and sound, from its own files or from its text. Absent: no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub media: bool,
}

/// A file of a revision; its content is read on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageFile {
    pub path: String,
    pub media_type: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub sha256: String,
}

/// One change to the files of an Artifact: exactly one of `content`, `replace`, `asset_id`
/// and `delete`. `index.html` takes the first two.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct LivePageFileChange {
    pub path: String,
    /// The whole text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub content: Option<String>,
    /// Pieces of the text it holds now; each `old` is found exactly once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replace: Option<Vec<TextReplacement>>,
    /// A file of the library: this Artifact's project, or General.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub asset_id: Option<String>,
    /// The bytes of a file that is not text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub base64: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub delete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct TextReplacement {
    pub old: String,
    pub new: String,
}

/// A revision in the history list, without its HTML: the list stays small
/// however heavy each revision is, and one revision's HTML is fetched only
/// when it is compared (#252).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageRevisionSummary {
    pub id: String,
    pub page_id: String,
    pub revision: u64,
    pub html_size_bytes: u64,
    pub created_by_agent: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// The revisions of one Artifact, and what a limit would remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageHistory {
    pub revisions: u32,
    /// Their HTML and their files, each content once.
    pub bytes: u64,
    /// Its own limit; `null` follows `default_kept`. Zero keeps them all.
    pub kept: Option<u32>,
    pub default_kept: u32,
    /// What the limit asked about, else the one in force, would remove now.
    pub removable: RemovableRevisions,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemovableRevisions {
    pub revisions: u32,
    pub bytes: u64,
    /// Those older than this revision, except what an action refers to.
    pub before: u64,
    /// Names these very revisions: sent back with the yes. Empty when nothing goes.
    pub seen: String,
}

/// The revisions of every Artifact together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePagesHistory {
    pub pages: u32,
    pub revisions: u32,
    pub bytes: u64,
    /// The limit of those without one of their own; zero keeps them all.
    pub kept: u32,
    /// How many of those without a limit of their own lose some, and what.
    pub removable_pages: u32,
    pub removable: RemovableRevisions,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct KeepRevisionsRequest {
    /// Zero keeps them all. `null`, for one Artifact, follows the setting.
    pub kept: Option<u32>,
    /// `removable.seen`, as it was shown: refused when something else would go.
    #[serde(default)]
    pub seen: String,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct RemoveRevisionsRequest {
    /// `removable.before` and `removable.seen`, as they were shown.
    pub before: u64,
    #[serde(default)]
    pub seen: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum LivePageDatasetKind {
    Snapshot,
    TimeSeries,
    Collection,
}

impl LivePageDatasetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::TimeSeries => "time_series",
            Self::Collection => "collection",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDataset {
    pub id: String,
    pub page_id: String,
    pub name: String,
    pub kind: LivePageDatasetKind,
    #[ts(type = "any")]
    pub current: Option<serde_json::Value>,
    #[ts(type = "any")]
    pub schema: Option<serde_json::Value>,
    pub max_points: u32,
    pub max_age_days: Option<u32>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDatasetPoint {
    pub id: String,
    pub dataset_id: String,
    pub observed_at: DateTime<Utc>,
    #[ts(type = "any")]
    pub payload: serde_json::Value,
    pub workflow_run_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDatasetView {
    #[serde(flatten)]
    pub dataset: LivePageDataset,
    pub points: Vec<LivePageDatasetPoint>,
    /// Compact UTF-8 JSON bytes currently retained for this dataset. This
    /// includes the snapshot/collection value and retained time-series point
    /// payloads, but excludes SQLite row metadata and the optional schema.
    pub data_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDetail {
    #[serde(flatten)]
    pub page: LivePage,
    pub revision: LivePageRevision,
    pub datasets: Vec<LivePageDatasetView>,
    /// Former slugs that still open this Page after a rename.
    #[serde(default)]
    pub slug_aliases: Vec<String>,
}

/// `GET /api/pages/{id}/data`: what an open view needs to catch up with the
/// Page. `full` carries the whole Page whenever the publication journal cannot
/// account for every revision the reader missed; otherwise `datasets` holds
/// only the datasets that changed since the reader's revision.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDataDelta {
    pub page: LivePage,
    pub full: Option<LivePageDetail>,
    pub datasets: Vec<LivePageDatasetView>,
}

/// One step that loads a Page resource, with the version each of its shadows loads.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageResourceUse {
    pub workflow_id: String,
    pub workflow_name: String,
    pub step_name: String,
    /// What the normal execution loads: a skill id (`custom-x@3` when pinned)
    /// or, for a Quick Prompt, `None` (its current version).
    pub normal: Option<String>,
    /// What each enabled shadow of the step loads instead, when it names this
    /// resource (KT-1459).
    #[serde(default)]
    pub shadows: Vec<LivePageResourceShadow>,
}

/// The version one shadow of a step tests for a resource a Page's workflow uses.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageResourceShadow {
    pub shadow_id: String,
    pub label: String,
    /// A skill id (`custom-x@3`), `v3` for a Quick Prompt version, or an empty
    /// string when the shadow drops the skill.
    pub version: String,
}

/// A Quick Prompt or a skill one of the Page's workflows uses (KT-1450).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageResource {
    /// `quick_prompt` or `skill`.
    pub kind: String,
    pub id: String,
    pub name: String,
    pub latest_version: Option<u32>,
    pub uses: Vec<LivePageResourceUse>,
}

/// Live workflow configurations that publish into this Page. A Page is not
/// owned by one workflow: several workflows may feed the same destination.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageWorkflowLink {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub step_names: Vec<String>,
}

/// One data refresh that changed a dataset, recorded in the Page publication
/// ledger; a refresh that changed nothing is not recorded.
/// Workflow fields remain optional because Pages may also be published
/// directly and workflow deletion preserves the historical publication.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePagePublication {
    pub id: String,
    pub page_id: String,
    pub data_revision: u64,
    pub workflow_id: Option<String>,
    pub workflow_name: Option<String>,
    pub workflow_run_id: Option<String>,
    pub datasets_updated: Vec<String>,
    pub content_changed: bool,
    pub changed_datasets: Vec<String>,
    pub unchanged_datasets: Vec<String>,
    pub points_added: u32,
    pub points_removed: u32,
    pub published_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDiscussionLink {
    pub discussion_id: String,
    pub title: String,
    pub relation: LivePageDiscussionRelation,
    pub archived: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_message_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum LivePageDiscussionRelation {
    CreatedFrom,
    Attached,
}

impl LivePageDiscussionRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreatedFrom => "created_from",
            Self::Attached => "attached",
        }
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct CreateLivePageDataset {
    pub name: String,
    pub kind: LivePageDatasetKind,
    /// Optional mock/seed value used by Page Studio previews. For a
    /// time-series dataset this may be an array of point payloads.
    #[ts(type = "any")]
    pub initial: Option<serde_json::Value>,
    #[ts(type = "any")]
    pub schema: Option<serde_json::Value>,
    pub max_points: Option<u32>,
    pub max_age_days: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct CreateLivePageRequest {
    pub title: String,
    pub slug: Option<String>,
    pub project_id: Option<String>,
    pub html: String,
    pub created_by_agent: Option<String>,
    /// Optional discussion that originated this Page. Agents set this to the
    /// current room so the artifact remains discoverable from both places.
    pub discussion_id: Option<String>,
    /// Optional source message, which must belong to discussion_id.
    #[ts(optional)]
    pub source_message_id: Option<String>,
    #[serde(default)]
    pub datasets: Vec<CreateLivePageDataset>,
    /// Lets it play video and sound.
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub media: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct UpdateLivePageRequest {
    pub title: Option<String>,
    /// New slug; the previous one keeps resolving to this Page.
    pub slug: Option<String>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct LinkLivePageDiscussionRequest {
    pub discussion_id: String,
    pub relation: Option<LivePageDiscussionRelation>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct UpdateLivePageHtmlRequest {
    /// Left out: the one of the revision it starts from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub html: Option<String>,
    /// Files left out are kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<LivePageFileChange>>", optional)]
    pub files: Vec<LivePageFileChange>,
    /// Start from this older revision, its files included, to restore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_revision_id: Option<String>,
    /// Whether it may play video and sound. Left out: as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub media: Option<bool>,
    pub created_by_agent: Option<String>,
    /// The HTML revision this edit started from. When given and no longer
    /// the Page's current one, the save is refused instead of overwriting.
    #[serde(default)]
    #[ts(optional)]
    pub base_revision_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, TS)]
#[ts(export)]
#[serde(deny_unknown_fields)]
pub struct SplitLivePageRequest {
    /// Without it, only what would move is said.
    #[serde(default)]
    pub apply: bool,
    /// The files its data holds move too. Data has no revision: the earlier one is not kept.
    #[serde(default)]
    #[ts(optional)]
    pub data: Option<bool>,
    /// The `seen` of the preview, needed to apply: refused when the page changed since, or
    /// its data when they move.
    #[serde(default)]
    #[ts(optional)]
    pub seen: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub created_by_agent: Option<String>,
}

/// What moves out of an Artifact, before and after.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageSplit {
    /// What was looked at: to send back with `apply`.
    pub seen: String,
    #[ts(type = "number")]
    pub html_before: u64,
    #[ts(type = "number")]
    pub html_after: u64,
    /// Files of the Artifact made from its HTML.
    pub files: Vec<LivePageSplitFile>,
    /// Seen without `apply`; with it, only when `data` was asked.
    pub datasets: Vec<LivePageDatasetSplit>,
    /// The new revision. Absent: nothing was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<LivePageRevision>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageSplitFile {
    pub path: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// What a script still carries in base64: only its author can make it read a file.
    #[ts(type = "number")]
    pub raw_base64_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDatasetSplit {
    pub name: String,
    /// Files moved to the library; the data names each `kronn-asset:<id>`.
    pub files: u32,
    #[ts(type = "number")]
    pub bytes_before: u64,
    #[ts(type = "number")]
    pub bytes_after: u64,
    /// Files in base64 left in place: they do not say what they are, and the page's own
    /// code reads them. They move once that code reads a file.
    #[ts(type = "number")]
    pub raw_base64_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum LivePageWriteOperation {
    Replace,
    Append,
    Upsert,
    /// Empties any kind: the snapshot or collection value, or every point of
    /// a time series. `value` is ignored.
    Clear,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(try_from = "RawLivePageWrite")]
pub struct LivePageWrite {
    pub dataset: String,
    pub operation: LivePageWriteOperation,
    /// Required, `null` included; only `clear` may omit it.
    #[ts(type = "any")]
    pub value: serde_json::Value,
    pub observed_at: Option<DateTime<Utc>>,
    pub dedupe_key: Option<String>,
    pub key_field: Option<String>,
}

/// The wire form, which tells an omitted `value` from an explicit `null`.
#[derive(Deserialize)]
struct RawLivePageWrite {
    dataset: String,
    operation: LivePageWriteOperation,
    #[serde(default, deserialize_with = "super::deserialize_optional_field")]
    value: Option<Option<serde_json::Value>>,
    observed_at: Option<DateTime<Utc>>,
    dedupe_key: Option<String>,
    key_field: Option<String>,
}

impl TryFrom<RawLivePageWrite> for LivePageWrite {
    type Error = String;

    fn try_from(raw: RawLivePageWrite) -> Result<Self, Self::Error> {
        let value = match raw.value {
            Some(value) => value.unwrap_or(serde_json::Value::Null),
            None if raw.operation == LivePageWriteOperation::Clear => serde_json::Value::Null,
            None => return Err("missing field `value`".into()),
        };
        Ok(Self {
            dataset: raw.dataset,
            operation: raw.operation,
            value,
            observed_at: raw.observed_at,
            dedupe_key: raw.dedupe_key,
            key_field: raw.key_field,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PublishLivePageRequest {
    pub workflow_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub writes: Vec<LivePageWrite>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PublishLivePageResult {
    pub page_id: String,
    pub data_revision: u64,
    pub datasets_updated: Vec<String>,
    pub content_changed: bool,
    pub changed_datasets: Vec<String>,
    pub unchanged_datasets: Vec<String>,
    pub points_added: u32,
    pub points_removed: u32,
    pub published_at: DateTime<Utc>,
}

/// `PATCH /api/pages/{id}/datasets/{name}`: new retention limits. Existing
/// points beyond them are pruned at once. `max_age_days: null` lifts the age
/// limit; an absent field keeps its value.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[ts(export)]
pub struct UpdateLivePageDatasetRequest {
    #[serde(default)]
    #[ts(optional)]
    pub max_points: Option<u32>,
    #[serde(default, with = "super::optional_field")]
    #[ts(optional, type = "number | null")]
    pub max_age_days: Option<Option<u32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateLivePageDatasetResult {
    pub dataset: LivePageDataset,
    pub points_removed: u32,
    pub data_revision: u64,
}

/// `POST /api/pages/{id}/datasets/{name}/refresh`: what a page asked with
/// `kronn.data.refresh(name)` (KT-2523).
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[ts(export)]
pub struct RefreshLivePageDatasetRequest {
    /// The `seen` of the card a person has just confirmed.
    #[serde(default)]
    #[ts(optional)]
    pub confirmed: Option<String>,
    /// KT-2774 — with `confirmed`: the next one needs no card.
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub remember: bool,
}

/// What a person let a page do again without its card (KT-2774).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum LivePageApprovalKind {
    Refresh,
    Gate,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageApproval {
    pub id: String,
    pub kind: LivePageApprovalKind,
    /// The data of a refresh, the step of a Gate.
    pub subject: String,
    /// The answer of a Gate; empty for a refresh.
    pub decision: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub approved_at: String,
    /// The project whose runs a Gate's approval covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_name: Option<String>,
}

/// `POST /api/pages/{id}/gate-decisions`: what a page asked with `kronn.gates.decide`.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DecidePageGateRequest {
    pub run_id: String,
    /// The Gate the page showed as waiting.
    pub gate_step: String,
    /// The revision of the page that asks.
    pub page_revision_id: String,
    /// The `wait_id` of the run as the page saw it. Without it a person confirms.
    #[serde(default)]
    #[ts(optional)]
    pub wait_id: Option<String>,
    pub decision: String,
    #[serde(default)]
    #[ts(optional)]
    pub comment: Option<String>,
    /// The `seen` of the card a person has just confirmed.
    #[serde(default)]
    #[ts(optional)]
    pub confirmed: Option<String>,
    /// With `confirmed`: this answer to this Gate needs no card from now on.
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub remember: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
pub enum PageGateDecision {
    Decided {
        new_status: super::RunStatus,
    },
    /// Nothing is decided: a person confirms this very wait first.
    Confirm {
        workflow_name: String,
        /// The project of the run, for a page that decides in all of them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        project_name: Option<String>,
        seen: String,
        /// Whether the card may offer not to ask again.
        can_remember: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
pub enum LivePageDatasetRefresh {
    Launched {
        run_id: String,
    },
    /// Nothing ran: a person confirms this very workflow first.
    Confirm {
        workflow_name: String,
        seen: String,
        /// The other workflows it runs, by name.
        also_runs: Vec<String>,
        /// Whether the card may offer not to ask again (KT-2774).
        can_remember: bool,
        /// Why it may not: a reason of the buttons' approvals.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        always_asks: Option<String>,
    },
    Refused {
        reason: DatasetRefreshRefusal,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DatasetRefreshRefusal {
    NotFound,
    NoProducer,
    MultipleProducers,
    MissingVariables,
    Busy,
    Failed,
}

/// A workflow whose `PublishPageData` step writes one dataset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDatasetWriter {
    pub workflow_id: String,
    pub workflow_name: String,
    pub enabled: bool,
}

/// What reads or writes one dataset: the check made before deleting it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePageDatasetUsage {
    pub name: String,
    pub writers: Vec<LivePageDatasetWriter>,
    /// The dataset name appears as a whole word in the current HTML revision.
    pub html_referenced: bool,
    /// Page buttons (`action_ref`) whose values bind to this dataset.
    pub action_refs: Vec<String>,
}

impl LivePageDatasetUsage {
    pub fn is_referenced(&self) -> bool {
        !self.writers.is_empty() || self.html_referenced || !self.action_refs.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DeleteLivePageDatasetResult {
    pub page_id: String,
    pub name: String,
    pub data_revision: u64,
    /// The references a forced deletion went past; empty otherwise.
    pub overridden: LivePageDatasetUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LivePagesCapability {
    pub activated: bool,
    pub activated_at: Option<DateTime<Utc>>,
}

/// `POST /api/config/embed-origins`: origins to allow and to revoke, applied
/// together. Each one is normalized; an invalid one rejects the whole change.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EmbedOriginsChange {
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
}
