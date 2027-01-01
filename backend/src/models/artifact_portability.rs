//! Versioned Artifact bundles, without credentials or runtime histories. An Artifact
//! file carries dataset definitions only; project resources and pre-#273 files carry values.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{LivePageDatasetKind, QuickApi, QuickExec, QuickPrompt, Workflow};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactBundlePoint {
    pub observed_at: DateTime<Utc>,
    #[ts(type = "any")]
    pub payload: serde_json::Value,
    pub dedupe_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactBundleDataset {
    pub name: String,
    pub kind: LivePageDatasetKind,
    /// Distinguishes a dataset that has never been populated from a JSON null.
    pub has_current: bool,
    #[ts(type = "any")]
    pub current: serde_json::Value,
    #[ts(type = "any")]
    pub schema: Option<serde_json::Value>,
    pub max_points: u32,
    pub max_age_days: Option<u32>,
    pub updated_at: DateTime<Utc>,
    pub points: Vec<ArtifactBundlePoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactBundlePage {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub html: String,
    pub created_by_agent: Option<String>,
    pub datasets: Vec<ArtifactBundleDataset>,
    /// Origins of the third-party content the HTML embeds (`data-kronn-embed`).
    /// It tells the importer what the Artifact needs; it never authorizes
    /// anything, and the destination Kronn still checks every URL it renders.
    /// Omitted when empty, so Artifacts without embeds keep their exact bytes
    /// (and the approval fingerprints of repository resources built on them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub embed_origins: Vec<String>,
    /// The files beside the HTML. Omitted when empty, like the origins above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ArtifactBundleFile>>")]
    pub files: Vec<ArtifactBundleFile>,
    /// It may play video and sound. Omitted when it may not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub media: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactBundleFile {
    pub path: String,
    /// The bytes, in base64. Their type is found again where they arrive.
    pub base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactBundle {
    pub kind: String,
    pub version: u32,
    pub exported_at: DateTime<Utc>,
    pub artifact: ArtifactBundlePage,
    #[serde(default)]
    pub referenced_artifacts: Vec<ArtifactBundlePage>,
    #[serde(default)]
    pub referenced_workflows: Vec<Workflow>,
    #[serde(default)]
    pub referenced_quick_prompts: Vec<QuickPrompt>,
    #[serde(default)]
    pub referenced_quick_apis: Vec<QuickApi>,
    #[serde(default)]
    pub referenced_quick_execs: Vec<QuickExec>,
    /// KT-1446 — custom skills the bundled workflows and Quick Prompts name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<super::BundledSkill>>")]
    pub referenced_skills: Vec<super::BundledSkill>,
    /// KT-1843 — custom directives and profiles the steps and the bundled
    /// Quick objects bind; an import reuses the local one that says the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<super::Directive>>")]
    pub referenced_directives: Vec<super::Directive>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<super::AgentProfile>>")]
    pub referenced_profiles: Vec<super::AgentProfile>,
    /// Literal credentials replaced before export; locations only, never values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redacted_fields: Vec<crate::core::export_secrets::RedactedField>,
    /// KT-1843 — what the exported content names and the file does not hold;
    /// shown before the file leaves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<NotCarried>>")]
    pub not_carried: Vec<NotCarried>,
    /// KT-2203 — the plugin each plugin config the steps name is for (config
    /// id → plugin id), so an importer can offer its own of the same plugin.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(optional, as = "Option<std::collections::BTreeMap<String, String>>")]
    pub connection_plugins: std::collections::BTreeMap<String, String>,
    /// KT-2206 — what the steps cite by id outside the typed fields and the
    /// declared refs, one row per object, and the missing bound objects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<CitedObject>>")]
    pub cited: Vec<CitedObject>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ArtifactResourceKind {
    Artifact,
    Workflow,
    QuickPrompt,
    QuickApi,
    QuickExec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ArtifactImportAction {
    Create,
    Reuse,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactImportChoice {
    pub kind: ArtifactResourceKind,
    pub source_id: String,
    pub action: ArtifactImportAction,
    pub target_id: Option<String>,
}

/// KT-2324 — the name a created Artifact or workflow takes instead of the
/// file's, chosen when a local one already bears that name.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactImportName {
    pub kind: ArtifactResourceKind,
    pub source_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ArtifactImportRequest {
    pub content: String,
    pub project_id: Option<String>,
    #[serde(default)]
    pub choices: Vec<ArtifactImportChoice>,
    /// Source identities of new Quick Execs explicitly reviewed by the user.
    #[serde(default)]
    pub approved_quick_exec_ids: Vec<String>,
    /// The preview digest is required at commit; stale decisions are rejected.
    pub preview_digest: Option<String>,
    /// Origins the Artifact declares that the user chose to allow on this
    /// Kronn. Added to the global list only once the import commits.
    #[serde(default)]
    pub allow_embed_origins: Vec<String>,
    /// How each bundled skill in conflict is settled (KT-1446).
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<super::SkillImportChoice>>")]
    pub skill_choices: Vec<super::SkillImportChoice>,
    /// The local connection chosen for each missing one (KT-2203). A missing
    /// connection without a choice keeps the legacy rebind.
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<ConnectionImportChoice>>")]
    pub connection_choices: Vec<ConnectionImportChoice>,
    /// KT-2202 — the repository bundle this content was read from: the import
    /// remembers it, so the project's panel matches the bundle to its copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bundle_origin: Option<super::RepositoryBundleOrigin>,
    /// KT-2324 — the names the created Artifact and workflows take; a created
    /// resource left out keeps the file's name, or the preview's `suggested_name`.
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<ArtifactImportName>>")]
    pub names: Vec<ArtifactImportName>,
    /// KT-2313 — rewrites the copy this Kronn already has of the Artifact, and those the
    /// import made beside it, instead of adding new ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update_copy: Option<super::BundleCopyUpdate>,
    /// KT-1820 — with `update_copy`: the values already here stay without a choice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<DataImportChoice>>")]
    pub data_choices: Vec<DataImportChoice>,
    /// With `update_copy`, to import: `existing_copy.seen` of the preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update_seen: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ArtifactImportDisposition {
    Create,
    Reuse,
    Update,
    Conflict,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportExecReview {
    pub command: String,
    pub args: Vec<String>,
    pub approved: bool,
    /// The line an update replaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous: Option<ArtifactImportExecLine>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportExecLine {
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportApiReview {
    pub method: Option<String>,
    pub endpoint: String,
    pub plugin: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportEntry {
    pub kind: ArtifactResourceKind,
    pub source_id: String,
    pub name: String,
    pub disposition: ArtifactImportDisposition,
    pub existing_id: Option<String>,
    /// UI translation key suffix: missing, identical, changed, retargeted, chosen, update.
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quick_exec: Option<ArtifactImportExecReview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quick_api: Option<ArtifactImportApiReview>,
    /// KT-2324 — a created Artifact or workflow whose name a local one already
    /// bears: the first free `name (n)`, offered in its place.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub suggested_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportPreview {
    pub title: String,
    pub entries: Vec<ArtifactImportEntry>,
    pub issues: Vec<String>,
    pub warnings: Vec<ArtifactImportWarning>,
    pub digest: String,
    pub can_import: bool,
    /// One row per distinct origin the Artifact embeds content from.
    pub embed_origins: Vec<ArtifactImportEmbedOrigin>,
    /// What the import does with each bundled custom skill (KT-1446).
    pub skills: Vec<super::SkillImportDecision>,
    /// What the import does with each bundled directive and profile (KT-1843).
    pub bindings: Vec<super::BindingImportDecision>,
    /// The plugin and model connections the created resources name that this
    /// Kronn lacks, to bind to a local one (KT-2203).
    pub connections: Vec<ConnectionImportNeed>,
    /// KT-2206 — ids of bundled objects pasted in a step's text (a script,
    /// a prompt, a JsonData payload) that the import rewrites to the copies.
    pub pasted_ids_replaced: u32,
    /// KT-2313 — the copy of this Artifact already here.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub existing_copy: Option<super::ImportCopy>,
    /// KT-1820 — the data with values on both sides.
    pub data: Vec<ImportedData>,
    pub empty_data: Vec<EmptyImportedData>,
    /// KT-2523 — its `js/kronn/core.js` is not the one of this Kronn: it is not kept.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub page_runtime_left_out: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportEmbedOrigin {
    pub origin: String,
    /// Already in this Kronn's allowed sites: nothing to decide.
    pub already_allowed: bool,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportResult {
    pub artifact: super::LivePage,
    pub entries: Vec<ArtifactImportEntry>,
    pub skills: Vec<super::SkillImportDecision>,
    /// What the import did with each bundled directive and profile (KT-1843).
    pub bindings: Vec<super::BindingImportDecision>,
    /// Origins this import added to the allowed sites.
    pub allowed_embed_origins: Vec<String>,
    /// Origins the user chose to add that are NOT allowed although the
    /// Artifact was imported (the configuration could not be saved), with
    /// `embed_origins_error` saying why. Empty when every choice was applied.
    pub not_allowed_embed_origins: Vec<String>,
    pub embed_origins_error: Option<String>,
    /// What the import left to configure about connections (KT-2203), read
    /// from what was stored: a step or trigger on a connection this Kronn
    /// lacks or that cannot run there, a Quick Prompt stored without one.
    pub connection_notes: Vec<ConnectionImportNote>,
    /// What the stored copies leave to fix, from the ids this import gave:
    /// an id a text names that a directive and a profile received apart
    /// (KT-1843).
    pub warnings: Vec<ArtifactImportWarning>,
    /// The workflows this update disabled: a person reviews what changed (KT-2313).
    pub disabled: Vec<String>,
    /// What the export no longer holds, disabled and left to delete.
    pub dropped: Vec<super::ImportDropped>,
}

/// KT-2203 — one connection an import left to configure, where it is used.
/// Read from the stored content, so it says what a run will meet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectionImportNote {
    /// `missing` (not on this Kronn), `other_agent` (goes with another
    /// agent), `decision_model` (not an OpenRouter connection with the Decide
    /// step's decision model), `prompt_default_endpoint` or `prompt_custom`
    /// (a Quick Prompt stored without its connection).
    pub reason: String,
    /// `plugin_connection` or `model_connection`.
    pub kind: String,
    /// `workflow`, `quick_api` or `quick_prompt`.
    pub owner_kind: String,
    /// The owner's id on this Kronn, once imported.
    pub owner_id: String,
    pub owner: String,
    /// The step, when a step uses it.
    pub step: Option<String>,
    /// Where in the step or workflow: `shadow`, `merge`, `decision` or
    /// `trigger` (the Watch trigger); `None` for the step itself.
    pub part: Option<String>,
    /// The shadow's id, for `part = shadow`.
    pub shadow_id: Option<String>,
    /// The id the stored object names (the file's, or the cleared one).
    pub connection_id: String,
    /// The connection's name here, when it is here.
    pub connection_label: Option<String>,
    /// The plugin's name, for a plugin connection the file says the plugin of.
    pub plugin_name: Option<String>,
    /// The agent that uses it (a pair's, a Quick Prompt's).
    pub agent: Option<super::AgentType>,
    /// The agent the connection goes with, for `other_agent`.
    pub expected_agent: Option<super::AgentType>,
    /// The Decide step's decision model, for `decision_model`.
    pub decision_model: Option<String>,
    /// The same note in English, for API and MCP clients.
    pub message: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ArtifactImportWarning {
    pub kind: String,
    pub id: String,
}

/// KT-2203 — a plugin or model connection the imported steps name that this
/// Kronn does not have, with what the importer can bind it to instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectionImportNeed {
    /// `plugin_connection` (a plugin config) or `model_connection`.
    pub kind: String,
    /// The id the file names, from the instance it was exported on.
    pub id: String,
    /// The plugin (server id, e.g. `mcp-github`) the connection is for, when
    /// the file says it; never set for a model connection.
    pub plugin: Option<String>,
    /// This Kronn's name for that plugin, else the plugin id.
    pub plugin_name: Option<String>,
    /// Where the file uses it, one entry per workflow or Quick object.
    pub usages: Vec<ConnectionImportUsage>,
    /// This Kronn's connections of the same plugin, the preferred one first.
    /// For a model connection, the ones every use can run on: the agent each
    /// step, shadow or Quick Prompt pairs it with, or a Decide step's
    /// OpenRouter decision model.
    pub candidates: Vec<ConnectionImportCandidate>,
    /// The candidate chosen when the user says nothing: the only one there is,
    /// for a known plugin or a model connection.
    pub preselected: Option<String>,
    /// `preselected` is what an earlier import of the same object chose here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub kept: bool,
    /// Someone chose another connection here since that import: nothing is preselected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub changed: Option<ConnectionImportChange>,
    /// A model connection this Kronn has under that id, but that cannot run
    /// where the file uses it (another agent, or not a Decide step's decision
    /// model): its name. `None` when the id is not here at all.
    #[serde(default)]
    pub local_label: Option<String>,
    /// Why that local connection does not fit: `agent` (it goes with another
    /// agent than a use's) and/or `decision` (it is not an OpenRouter
    /// connection with a Decide step's decision model). Empty otherwise.
    #[serde(default)]
    pub local_misfit: Vec<String>,
    /// The agents a model connection must go with, where the file uses it.
    #[serde(default)]
    pub for_agents: Vec<super::AgentType>,
    /// The decision models a model connection must serve (a Decide step's).
    #[serde(default)]
    pub for_decision_models: Vec<String>,
}

/// What an earlier import chose for a connection, and what a step uses now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectionImportChange {
    pub id: String,
    pub label: String,
    pub now: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectionImportUsage {
    /// `workflow`, `quick_api` or `quick_prompt`.
    pub owner_kind: String,
    /// The owner's id in the file: two owners of the same name stay apart.
    pub owner_id: String,
    pub owner: String,
    /// The names of the steps that use it, in order; empty for a Quick object.
    pub steps: Vec<String>,
    /// The workflow's Watch trigger polls through it.
    #[serde(default)]
    pub trigger: bool,
    /// A Quick Prompt's own connection: the prompt's agent. Left to configure
    /// later, the prompt is stored without a connection and runs on this
    /// agent's default endpoint here (a Custom one cannot run without one).
    #[serde(default)]
    pub prompt_agent: Option<super::AgentType>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectionImportCandidate {
    pub id: String,
    pub label: String,
}

/// The importer's answer for one [`ConnectionImportNeed`]: a local connection,
/// or `None` to configure it later (the steps keep the file's id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectionImportChoice {
    pub kind: String,
    pub source_id: String,
    pub target_id: Option<String>,
}

/// An object the exported content names and the file does not hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotCarried {
    /// `skill`, `directive`, `profile`, `page`, `workflow`, `quick_prompt`,
    /// `quick_api` or `quick_exec`.
    pub kind: String,
    pub id: String,
    /// Where it is named, e.g. `Review › write_ctx` (workflow, then step).
    pub named_in: String,
}

/// KT-2206 — one object the exported steps name outside the typed fields and
/// the declared refs, or that they bind and that no longer exists here. One
/// per object, with every place that names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CitedObject {
    /// `workflow`, `page`, `quick_prompt`, `quick_api`, `quick_exec`, or, for
    /// a missing one, `skill`, `directive`, `profile`.
    pub kind: String,
    pub id: String,
    /// Its name on this instance; empty when it no longer exists.
    pub name: String,
    /// The name of its project; `None` for a global object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project: Option<String>,
    /// The file carries it (with what it uses) because a step cites its id.
    pub included: bool,
    /// It no longer exists on this instance: nothing can carry it.
    pub missing: bool,
    /// Why the file could not carry it although it exists, or why it is in
    /// the file although it was removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<CitedReason>,
    /// With [`CitedReason::BroughtBack`]: the row whose object uses it by
    /// type, so the file carries it with that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub brought_by: Option<String>,
    pub named_in: Vec<CitedPlace>,
}

/// KT-2206 — why a cited object is not in the file, or is in it although
/// removed. The interface words it; the server's own error stays in its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CitedReason {
    /// It, or something it uses, cannot be read here.
    Unreadable,
    /// The file would hold more objects than it may.
    TooMany,
    /// The file would be larger than it may.
    TooLarge,
    /// It, or something it uses, is outside the calling agent's reach.
    OutOfScope,
    /// Removed, but another cited object uses it by type: it stays with it.
    BroughtBack,
    /// A button of a carried Artifact runs it: added only if the user asks.
    PageAction,
}

/// A step that names a [`CitedObject`], or a Quick object that binds it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CitedPlace {
    /// The citing workflow; `None` for a Quick Prompt or a Quick API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow_id: Option<String>,
    /// The workflow's name, or the Quick object's.
    pub owner: String,
    /// The step's name; `None` when the owner itself names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step: Option<String>,
}

/// KT-2206 — the export of an Artifact or a workflow without some of the
/// objects its steps cite: `exclude` lists their ids, comma-separated.
/// `follow_cited=false` follows no citation at all (a clone keeps calling
/// the originals). `keep` is refused: an older screen sent it here (KT-2580).
#[derive(Debug, Default, Deserialize)]
pub struct ExportQuery {
    #[serde(default)]
    pub exclude: String,
    /// KT-2673 — what an Artifact's buttons run and the user adds to the file.
    #[serde(default)]
    pub include: String,
    #[serde(default)]
    pub follow_cited: Option<bool>,
    #[serde(default)]
    pub keep: String,
    /// KT-1820 — the data the person chose, on the screen that shows it. Never read from an
    /// address: without the screen, an export carries no value.
    #[serde(skip)]
    pub data: Option<Vec<ExportDataChoice>>,
}

/// What an export carries of one dataset (KT-1820).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportDataChoice {
    pub page_id: String,
    pub dataset: String,
    /// Its values leave with the file.
    #[serde(default)]
    pub values: bool,
    /// The objects of its format whose keys are data: the file names none of them.
    #[serde(default)]
    pub maps: Vec<String>,
}

/// A dataset of an export, as the file carries it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportedData {
    pub page_id: String,
    pub page_title: String,
    pub dataset: String,
    pub kind: super::LivePageDatasetKind,
    /// Its format was declared; else Kronn read it from the values.
    pub declared: bool,
    pub fields: Vec<ExportedDataField>,
    /// Names the format shown.
    pub seen: String,
    pub filled: bool,
    pub points: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    /// The file carries its values.
    pub values: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportedDataField {
    /// Its names joined by `/`, `*` for an item of a list or of a map; empty for the whole.
    pub path: String,
    pub types: Vec<String>,
    pub map: bool,
}

/// What becomes of the values an Artifact already has when a file brings others (KT-1820).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DataImportAction {
    /// Those already here stay.
    Keep,
    /// Both together; the file wins where both speak.
    Merge,
    /// Only those of the file.
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DataImportChoice {
    /// The page as the file names it.
    pub page_id: String,
    pub dataset: String,
    pub action: DataImportAction,
    /// The field that names each record of a merged list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
    /// The values here the person was shown (`ImportedData.seen`). Needed to merge or replace:
    /// those published since are never lost unseen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seen: Option<String>,
}

/// A dataset with values both here and in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportedData {
    pub page_id: String,
    pub page_title: String,
    pub dataset: String,
    pub kind: super::LivePageDatasetKind,
    /// The ways to merge both; none when nothing tells their records apart.
    pub merges: Vec<DataMerge>,
    /// Names the values here.
    pub seen: String,
}

/// A dataset that has no value once the file is imported, and what fills it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct EmptyImportedData {
    pub page_id: String,
    pub page_title: String,
    pub dataset: String,
    /// None: the page itself, an agent or a person.
    pub filled_by: Vec<DataFiller>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DataFiller {
    pub workflow: String,
    pub step: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DataMerge {
    /// For a list, the field that names each record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
    pub added: u32,
    pub replaced: u32,
    /// Points past what the dataset keeps, gone once both are together.
    pub dropped: u32,
}

/// The formats a person accepted with the file they downloaded.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct AcceptDataFormats {
    pub formats: Vec<AcceptedDataFormat>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct AcceptedDataFormat {
    pub choice: ExportDataChoice,
    pub seen: String,
}

impl ExportQuery {
    pub fn follows_cited(&self) -> bool {
        self.follow_cited.unwrap_or(true)
    }

    pub fn excluded(&self) -> std::collections::BTreeSet<String> {
        ids_of(&self.exclude)
    }

    pub fn added(&self) -> std::collections::BTreeSet<String> {
        ids_of(&self.include)
    }
}

fn ids_of(list: &str) -> std::collections::BTreeSet<String> {
    list.split(',')
        .map(|id| id.trim().to_ascii_lowercase())
        .filter(|id| !id.is_empty())
        .collect()
}

/// KT-2202 — the export a zip or a folder holds, as the JSON the imports read.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct OpenedExport {
    pub content: String,
}

/// KT-2580 — the export a human reads before keeping some of its masked values.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportKeepRequest {
    pub kind: ExportedKind,
    pub id: String,
    /// The cited objects left out, as in the download.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// The offered objects added, as in the download.
    #[serde(default)]
    pub include: Vec<String>,
    /// The entries of `ExportKeepOffer::choices` to keep.
    #[serde(default)]
    pub keep: Vec<String>,
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<ExportDataChoice>>")]
    pub data: Vec<ExportDataChoice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExportedKind {
    Page,
    Workflow,
    QuickPrompt,
    QuickApi,
    QuickExec,
}

/// What an export offers to keep, and whether this Kronn can keep it at all.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExportKeepPreview {
    #[serde(flatten)]
    pub offer: crate::core::export_keep::ExportKeepOffer,
    /// The masked file these choices come from, as its download gives it.
    pub filename: String,
    pub content: String,
    /// Keeping a value takes the code of an authenticator.
    pub enrolled: bool,
    /// KT-1820 — the datasets of the file, for the person to choose which leave with values.
    #[serde(default)]
    pub data: Vec<ExportedData>,
}
