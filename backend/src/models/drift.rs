//! Reports returned by repository drift checks.
use super::{PlaceholderDoc, TemplateUpdate};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

// ─── Audit Drift Detection ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DriftCheckResponse {
    #[serde(default)]
    #[ts(optional)]
    pub template_update: Option<TemplateUpdate>,
    pub audit_date: Option<String>,
    pub stale_sections: Vec<DriftSection>,
    pub fresh_sections: Vec<String>,
    pub total_sections: usize,
    /// "Sources clean" badge, recomputed from the cited lines.
    #[serde(default)]
    pub sources_state: crate::core::citation_drift::SourcesState,
    #[serde(default)]
    pub broken_citations: usize,
    /// Paths the docs' prose names that are gone, which no citation covers
    /// (KT-1168). Counted apart from `broken_citations`.
    #[serde(default)]
    #[ts(optional)]
    pub missing_paths: Option<usize>,
    /// Template docs that still hold raw `{{PLACEHOLDERS}}` (KT-1203).
    #[serde(default)]
    pub placeholder_docs: Vec<PlaceholderDoc>,
}

/// `GET /api/projects/:id/citation-drift`: broken and moved citations per
/// section, plus the last scheduled re-verification.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CitationDriftResponse {
    #[serde(flatten)]
    pub report: crate::core::citation_drift::CitationDriftReport,
    pub last_scheduled_check: Option<crate::core::citation_drift::ScheduledCheck>,
}

/// Whole-repository inputs that changed, distinct from paths (KT-2722).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DriftScope {
    Head,
    TrackedFiles,
    SourceTree,
}

impl DriftScope {
    /// Extract only checksum keys, including the suffixes added by check_drift.
    pub fn extract(sources: &mut Vec<String>) -> Option<Vec<Self>> {
        let mut scopes = Vec::new();
        sources.retain(|source| {
            let key = source
                .strip_suffix(" (deleted)")
                .or_else(|| source.strip_suffix(" (new)"))
                .unwrap_or(source);
            let scope = match key {
                "__GIT_HEAD__" => Self::Head,
                "__GIT_LS_FILES__" => Self::TrackedFiles,
                "__GIT_SOURCE_TREE__" => Self::SourceTree,
                _ => return true,
            };
            scopes.push(scope);
            false
        });
        (!scopes.is_empty()).then_some(scopes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DriftSection {
    pub ai_file: String,
    pub audit_step: usize,
    pub changed_sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub changed_scopes: Option<Vec<DriftScope>>,
    /// Gone paths the doc's prose names, none accepted yet (KT-1168).
    #[serde(default)]
    pub missing_paths: Vec<crate::core::doc_relevance::VanishedPaths>,
}

/// What "Revalider l'audit" does with one section (KT-1168).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum RevalidationAction {
    /// Only moved citations: Kronn rewrites their line numbers, no agent.
    Reanchor,
    /// Broken citations, human sections included: the audit step re-verifies
    /// them and a human-validated doc is then marked to reconfirm (KT-1079).
    Agent,
    /// Nothing left for Kronn to rewrite: a person acknowledges it.
    Human,
    /// Broken, but no audit step owns the doc (or it was deleted): by hand.
    Manual,
}

/// A citation inside a human-owned section, listed for its owner: Kronn may
/// correct it, and its owner then reconfirms the doc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HumanCitationTodo {
    pub section: String,
    pub citation: crate::core::citation_drift::CitationStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RevalidationSection {
    pub doc: String,
    /// The Full audit step that owns the doc, when one does.
    #[ts(type = "number | null")]
    pub step: Option<usize>,
    pub action: RevalidationAction,
    pub doc_missing: bool,
    /// Moved citations outside human sections, re-anchored without an agent.
    pub reanchor: Vec<crate::core::citation_drift::CitationStatus>,
    /// Broken citations outside human sections.
    pub broken: Vec<crate::core::citation_drift::CitationStatus>,
    pub human: Vec<HumanCitationTodo>,
    /// The doc's sections that are outdated or no longer relevant to the
    /// code, with the evidence and the corrections Kronn proposes.
    #[serde(default)]
    pub relevance: Vec<crate::core::doc_relevance::SectionRelevance>,
    /// Sent to the agent only to re-read prose no citation or path anchors
    /// (KT-1292): never re-read, or edited / its step's sources changed since.
    #[serde(default)]
    #[ts(skip)]
    pub reread: bool,
}

/// A doc whose every section is unanchored, and when an agent pass last
/// re-read it (KT-1292).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnanchoredDoc {
    pub doc: String,
    /// RFC 3339; `None` when no pass has re-read it since it last changed.
    pub reviewed_at: Option<String>,
    /// An audit step owns the doc, so a pass can re-read it; `false` when none
    /// does (it is listed, never queued).
    pub owned: bool,
}

/// `GET /api/projects/:id/revalidation`: the deterministic part of
/// "Revalider l'audit", computed without writing anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct RevalidationPlan {
    pub sources_state: crate::core::citation_drift::SourcesState,
    /// Sections with something to do; clean ones are left out.
    pub sections: Vec<RevalidationSection>,
    /// Full audit steps the bounded agent pass runs, in chain order.
    #[ts(type = "number[]")]
    pub agent_steps: Vec<usize>,
    #[ts(type = "number")]
    pub reanchor_count: usize,
    #[ts(type = "number")]
    pub human_count: usize,
    /// Sections per verdict over every doc, and how many of the stale ones
    /// nobody revised since validation (KT-1168).
    #[serde(default)]
    pub relevance: crate::core::doc_relevance::RelevanceCounts,
    /// The sections Kronn cannot measure (no citation, no path), listed so
    /// each is confronted with the code: by a person or by the agent pass.
    #[serde(default)]
    pub unanchored: Vec<crate::core::doc_relevance::SectionRelevance>,
    /// The docs made only of such sections, with their last re-read date.
    #[serde(default)]
    pub unanchored_docs: Vec<UnanchoredDoc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_inputs_are_scopes_and_real_paths_stay_in_changed_sources() {
        let mut paths = vec![
            "__GIT_HEAD__ (deleted)".to_owned(),
            "src/__GIT_HEAD__".to_owned(),
            "__GIT_LS_FILES__".to_owned(),
            "__GIT_SOURCE_TREE__ (new)".to_owned(),
            "src/lib.rs (new)".to_owned(),
        ];
        let scopes = DriftScope::extract(&mut paths);
        assert_eq!(
            serde_json::to_value(scopes).unwrap(),
            serde_json::json!(["head", "tracked_files", "source_tree"])
        );
        assert_eq!(paths, ["src/__GIT_HEAD__", "src/lib.rs (new)"]);
        assert_eq!(DriftScope::extract(&mut paths), None);
    }
}
