// Agent capability definitions: Skills (WHAT — domain expertise),
// Profiles (WHO — persona), Directives (HOW — output behavior).
//
// All three are user-pickable in the discussion launcher and stack
// onto the agent's system prompt at run time.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// ─── Skills (multi-select) ─────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum SkillCategory {
    Language,
    Domain,
    Business,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub category: SkillCategory,
    pub content: String,
    pub is_builtin: bool,
    /// Estimated token cost when injected into an agent prompt (~4 chars = 1 token).
    pub token_estimate: u32,
    /// agentskills.io: SPDX license identifier or reference to bundled LICENSE file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// agentskills.io: space-delimited list of pre-approved tools (e.g. "Bash Read Grep").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<String>,
    /// Optional auto-activation trigger regexes keyed by locale. When
    /// the user types a message matching one of these patterns, the
    /// frontend auto-adds this skill to the current discussion. The
    /// `common` entry always applies; the locale-specific entries
    /// apply when the discussion's language matches. See the YAML
    /// frontmatter convention in `backend/src/skills/kronn-docs.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_triggers: Option<AutoTriggers>,
    /// 0.7+ — true when the skill content was vendored from a third-party
    /// open-source project (see `THIRD_PARTY_SKILLS.md` at repo root).
    /// The frontend renders a "🔗 External" badge to make attribution
    /// visible in-app. Set via the `external: true` frontmatter field on
    /// builtin skills under `backend/src/skills/external/`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub external: bool,
    /// 0.7+ — when `external` is true, points to the upstream project
    /// (clickable in the UI for attribution). Set via the `source_url`
    /// frontmatter field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// Named positional arguments in the Claude Code skills format
    /// (`arguments:` header, `$name` in the body). Non-empty = "Variabilisé".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<String>,
    /// Claude Code `argument-hint`: what autocomplete shows after the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    /// Kronn's own description of the arguments (label, default, control),
    /// read from the `metadata.kronn-variables` JSON string.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<SkillVariable>,
    /// The one project a custom skill belongs to (`metadata.kronn-project`):
    /// offered and loaded only there. `None` = global.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
}

/// One saved state of a custom skill (KT-1434): every save that changes the
/// file adds the next version; the newest one is what agents load.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillVersion {
    pub skill_id: String,
    pub version_index: u32,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub category: SkillCategory,
    pub content: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub current: bool,
}

/// A custom skill carried by a workflow or Page export (KT-1446): the file as
/// stored, so the importer recreates it byte for byte.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BundledSkill {
    /// The id on the exporting Kronn (`custom-<slug>`).
    pub id: String,
    pub name: String,
    /// The newest version index on the exporting Kronn, when it has a history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<u32>,
    /// Hex sha256 of `content`.
    pub sha256: String,
    /// The skill file (frontmatter + body), without any project scope.
    pub content: String,
}

/// What an import does with one bundled skill (KT-1446).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SkillImportAction {
    /// A local custom skill has the same content: steps use it.
    Reuse,
    /// No local skill matches: a new custom skill is created.
    Create,
    /// A local skill has the same name but other content.
    Conflict,
}

/// The importer's answer to a conflict (KT-1446).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SkillConflictResolution {
    /// Steps use the local skill of the same name.
    UseExisting,
    /// A copy of the bundled skill is created under a free name.
    #[default]
    CreateCopy,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillImportChoice {
    /// The bundled skill's id on the exporting Kronn.
    pub source_id: String,
    pub resolution: SkillConflictResolution,
}

/// One bundled skill as an import preview shows it (KT-1446).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillImportDecision {
    pub source_id: String,
    pub name: String,
    pub action: SkillImportAction,
    /// The local skill reused, or in conflict.
    pub existing_id: Option<String>,
    /// How a conflict is settled: the request's choice, else `create_copy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resolution: Option<SkillConflictResolution>,
}

/// What a bundled binding is (KT-1843).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BindingKind {
    Directive,
    Profile,
}

/// One bundled directive or profile as an import preview shows it (KT-1843):
/// reused when a local custom one says the same thing, created otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BindingImportDecision {
    pub kind: BindingKind,
    pub source_id: String,
    pub name: String,
    /// `reuse` or `create`.
    pub action: SkillImportAction,
    /// The local entry reused.
    pub existing_id: Option<String>,
}

/// Kronn's description of one skill argument. Stored as JSON under the flat
/// `kronn-variables` metadata key: the Agent Skills `metadata` is a string map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillVariable {
    /// One of the names declared in `arguments`.
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "skill_variable_required")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
    /// How Kronn asks for the value; a plain text field when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<crate::models::PromptVariableControl>,
}

fn skill_variable_required() -> bool {
    true
}

/// Auto-trigger regex buckets declared in a skill's frontmatter YAML.
///
/// ```yaml
/// auto_triggers:
///   common:
///     - "\\b(pdf|docx?|xlsx?)\\b"
///   fr:
///     - "génér.+(fichier|rapport)"
///   en:
///     - "generate.+(file|report)"
/// ```
///
/// The frontend combines `common` + the entry matching the discussion
/// language (or `en` as fallback) into a single regex list, and tests
/// every pattern against the pending message.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AutoTriggers {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub common: Vec<String>,
    /// Per-locale patterns keyed by IETF language tag (`fr`, `en`, `es`,
    /// ...). Additional locales can be added without a code change.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    #[ts(type = "Record<string, string[]>")]
    pub locales: std::collections::HashMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct CreateSkillRequest {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub category: SkillCategory,
    pub content: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub allowed_tools: Option<String>,
    /// Absent keeps the skill's project on update, `null` makes it global.
    #[serde(default, deserialize_with = "super::deserialize_optional_field")]
    #[ts(optional, type = "string | null")]
    pub project_id: Option<Option<String>>,
}

// ─── Agent Profiles (single-select) ────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ProfileCategory {
    Technical,
    Business,
    Meta,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub persona_name: String,
    pub role: String,
    pub avatar: String,
    pub color: String,
    pub category: ProfileCategory,
    pub persona_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_engine: Option<String>,
    pub is_builtin: bool,
    /// Estimated token cost when injected into an agent prompt (~4 chars = 1 token).
    pub token_estimate: u32,
}

impl AgentProfile {
    /// The name the profile speaks under: its persona, else its own name (KT-2335).
    pub fn speaker_name(&self) -> &str {
        match self.persona_name.trim() {
            "" => &self.name,
            persona => persona,
        }
    }
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct CreateProfileRequest {
    pub name: String,
    #[serde(default)]
    pub persona_name: String,
    pub role: String,
    pub avatar: String,
    pub color: String,
    pub category: ProfileCategory,
    pub persona_prompt: String,
    #[serde(default)]
    pub default_engine: Option<String>,
}

// ─── Directives (multi-select) ─────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum DirectiveCategory {
    Output,
    Language,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Directive {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub category: DirectiveCategory,
    pub content: String,
    pub is_builtin: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// Estimated token cost when injected into an agent prompt (~4 chars = 1 token).
    pub token_estimate: u32,
    /// Optional URL to the source project — set on directives that adapt
    /// third-party prompts (e.g. Caveman → github.com/JuliusBrussee/caveman).
    /// Surfaces as a small "↗ Source" link in the settings card. MIT-licensed
    /// adaptations should include this for attribution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct CreateDirectiveRequest {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub category: DirectiveCategory,
    pub content: String,
    #[serde(default)]
    pub conflicts: Vec<String>,
}
