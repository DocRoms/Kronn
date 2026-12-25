//! Model catalog contract (KT-531).
//!
//! Canonical identity is the pair `(runtime_target_id, model_id)` — never a display
//! label. Resolution order is fixed: live discovery (ACP or an official
//! machine-readable interface) > last valid live snapshot ("cached",
//! explicitly flagged as potentially stale) > operator-configured manual
//! entry > one-time migrated seed from the formerly hardcoded catalog. The UI
//! must never present `Cached` or `Migrated` as a current discovery.

use super::setup::{AgentType, ModelTier};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ModelProvenance {
    /// Confirmed by a live discovery call within this refresh cycle.
    Live,
    /// The last successful live snapshot, kept because the most recent
    /// refresh attempt failed or was not run again yet. Must always be
    /// labeled as potentially stale in the UI.
    Cached,
    /// Configured by the operator for a runtime with no reliable live
    /// catalogue. A functional fallback, never a mandatory mirror of live.
    Manual,
    /// Seeded once from the formerly hardcoded catalog to preserve existing
    /// configurations. Never rewritten by discovery; only reconciliation can
    /// promote the identity to `Live`, or refute it when a complete listing of
    /// what the CLI serves omits it (Codex).
    Migrated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ModelAvailability {
    Available,
    Unavailable,
}

/// Normalized reason a model is unavailable, or why a discovery attempt could
/// not confirm it. Shared verbatim across the catalog, preflight diagnostics
/// and audit history so the UI never has to parse a provider-specific string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ModelUnavailableReason {
    /// Absent from the most recent successful live catalogue for this
    /// runtime, though it was previously seen.
    Disappeared,
    /// Discovery could not authenticate against the runtime/provider.
    AuthRequired,
    /// The discovery call did not complete within its bound.
    Timeout,
    /// The runtime's CLI/binary is not installed or not runnable.
    CliMissing,
    /// The runtime answered but its catalogue payload could not be parsed.
    InvalidCatalog,
    /// The runtime/provider returned an error unrelated to auth or timeout.
    ProviderError,
    /// This runtime has no live discovery path implemented; only cache,
    /// manual or migrated entries can exist for it.
    Unsupported,
    /// The model is listed by the runtime but an actual call answered
    /// not-found (HTTP 404/410): the upstream deployment behind the alias
    /// does not exist for this project or region (KT-941).
    NotFound,
    /// The model is listed by the runtime but an actual call was refused for
    /// this account or key — the proxy's own allow-list, tags or entitlements
    /// (KT-941). Not a verdict on the credential itself.
    AccessDenied,
}

/// KT-2003 — a reason Kronn itself writes (an unavailable agent, a refused
/// model), as a stable code and its parameters. It rides next to the English
/// sentence the API keeps for agents and logs; the interface writes the
/// sentence from its own locale files. A text that comes from a third party
/// (a provider's error body, a CLI's stderr) is a `detail` parameter, quoted
/// as received. An older client ignores the field; a newer code a client does
/// not know falls back to the English sentence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "code", rename_all = "snake_case")]
#[ts(export)]
pub enum CatalogReasonCode {
    /// A native ACP agent runs only with its full-access setting on.
    /// `agent` is the agent's name as Settings › Agents and models shows it.
    NativeFullAccessRequired { agent: String },
    /// The runtime's catalogue could not be refreshed (no detail recorded).
    CatalogNotRefreshed,
    /// The refresh before a launch failed; `detail` is the error as received.
    CatalogRefreshFailed { detail: String },
    /// Reading the catalogue's assignments failed; `detail` as received.
    CatalogLookupFailed { detail: String },
    /// Model discovery did not complete within its bound.
    DiscoveryTimeout,
    /// The agent's CLI is not installed or cannot be started. `agent` is the
    /// agent's name as Settings › Agents and models shows it (as for every `agent` below).
    AgentCliMissing { agent: String },
    /// The agent's CLI must be signed in before it lists its models.
    AgentAuthRequired { agent: String },
    /// KT-2323 — the agent is turned off in Settings › Agents and models.
    AgentTurnedOff { agent: String },
    /// The model list the agent returned cannot be read (wrong shape, an
    /// invalid model identifier).
    CatalogInvalid { agent: String },
    /// The model list the agent returned is larger than Kronn reads.
    CatalogTooLarge { agent: String },
    /// Model discovery failed before an answer could be read.
    DiscoveryFailed { agent: String },
    /// The CLI's model discovery failed: its sign-in and its safe-mode support
    /// are what to check.
    CliDiscoveryFailed { agent: String },
    /// The model list endpoint answered with an HTTP error status.
    CatalogHttpError { agent: String, status: u16 },
    /// The runtime has no live model discovery.
    DiscoveryUnsupported,
    /// The model is absent from the latest successful live catalogue.
    ModelDisappeared { model_id: String },
    /// The model disappeared and no available model replaces it for the tier.
    ModelDisappearedNoReplacement {
        model_id: String,
        tier: ModelTier,
        agent: String,
    },
    /// The model is marked unavailable without a recorded detail.
    ModelUnavailable { model_id: String },
    /// A real call answered not-found: the proxy lists it, the upstream does not answer.
    ModelNotFound { status: u16 },
    /// A real call was refused for this key or project.
    ModelAccessDenied { status: u16 },
    /// The catalogue's capabilities for the model exclude chat.
    ModelNotChat {
        model_id: String,
        capabilities: Vec<String>,
    },
    /// The model is absent from the CLI's complete listing (a notice, the run goes ahead).
    ModelNotListed {
        model_id: String,
        agent: String,
        version: Option<String>,
    },
}

/// Evidence from a runtime listing, kept apart from availability: a listing
/// is not proof of access, so `NotListed` is a warning, never a refusal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CatalogListing {
    /// No complete listing was read since this row last changed.
    #[default]
    Unknown,
    Listed,
    /// Absent from a complete listing of the runtime, hidden models included.
    NotListed,
}

/// Coarse, catalog-driven cost classification. Never inferred from a
/// hardcoded model name: `Free`/`Paid` are only set when a discovery or
/// reconciliation step has an actual structural signal (see
/// `db::model_catalog::reconcile_live`'s gateway overlay), and an operator can
/// always override via the manual catalog entry. `Unknown` — not `Paid` — is
/// the honest default when no such signal exists (KT-543: OpenCode Zen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ModelCostHint {
    /// Currently free to use, including a vendor-flagged temporary
    /// promotion — the catalog does not distinguish "permanently free" from
    /// "free for now" because the underlying source usually can't either.
    Free,
    Paid,
    Unknown,
}

/// One model as Kronn's shared contract sees it. `id` is an opaque encoding
/// of `(runtime_target_id, model_id)` — stable across reconciliation, free of
/// delimiter ambiguity and never derived from `display_name`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CatalogModelEntry {
    pub id: String,
    /// Durable execution target namespace. CLI families use
    /// `agent:<canonical-slug>`; named OpenAI-compatible connections use
    /// `http:<immutable-connection-id>`. Transport selection is intentionally
    /// not encoded here: direct CLI and ACP are routes to the same target.
    pub runtime_target_id: String,
    /// Projection metadata used by existing UI and runner code. It is not
    /// part of the catalog identity.
    pub agent_type: AgentType,
    /// The exact model identifier as the runtime/provider knows it — what a
    /// `--model` flag or API `model` field must receive.
    pub model_id: String,
    pub display_name: String,
    /// Provider-reported canonical model identity. For Claude aliases this
    /// lets Kronn relate two CLI identifiers without treating either one as
    /// an automatic substitute for the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    /// Provider-supplied explanatory text, retained verbatim when discovery
    /// exposes it. `None` means the source did not report a description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Operator-set label override. When present, selectors show this
    /// instead of `display_name`, even after the record is reconciled to
    /// `Live` (KT-531: operator display choices survive reconciliation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_alias: Option<String>,
    pub provenance: ModelProvenance,
    pub availability: ModelAvailability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<ModelUnavailableReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_detail: Option<String>,
    /// KT-2003 — `unavailable_detail` as a code, when Kronn wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_code: Option<CatalogReasonCode>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub reasoning_modes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_reasoning_mode: Option<String>,
    /// Operator-assigned Economy/Default/Reasoning tier, if any. Survives
    /// reconciliation the same way `display_alias` does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier_assignment: Option<ModelTier>,
    /// Coarse cost classification. `None` means neither reconciliation nor an
    /// operator has assessed it — the UI must render this as "unknown", never
    /// as free or paid. Overlay field: survives reconciliation like
    /// `display_alias`/`tier_assignment`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_hint: Option<ModelCostHint>,
    /// What the source's own listing says of the price. `cost_hint`, the
    /// owner's choice, wins over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub listed_cost: Option<ModelCostHint>,
    /// Free-text confidentiality note (e.g. "routed through a third-party
    /// gateway"). Structural/provider-level, never per-model boilerplate
    /// invented for a specific name. Overlay field, same survival rule as
    /// `cost_hint`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_note: Option<String>,
    /// True when this identity was ever created as a manual entry (even if
    /// its provenance has since been promoted to `Live` by reconciliation).
    /// Kept for the audit trail required by KT-531.
    #[serde(default)]
    pub manual_origin: bool,
    /// First time this identity was ever seen (any provenance).
    pub first_seen_at: DateTime<Utc>,
    /// Last time this identity was confirmed present by a live discovery.
    /// Manual and migrated rows remain `None` until a live reconciliation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<DateTime<Utc>>,
    /// Last time Kronn attempted to verify this identity, live or not.
    pub last_checked_at: DateTime<Utc>,
    /// What the runtime's own model listing says about this model. Evidence
    /// only: `not_listed` warns before launch, it never refuses.
    #[serde(default)]
    #[ts(as = "Option<CatalogListing>", optional)]
    pub listing: CatalogListing,
    /// Last time a real call to this model answered. Being listed is not
    /// being served: `None` means no call has proven it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_answered_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Payload for creating or updating a manual catalog entry. Identity
/// (`runtime_target_id` + `model_id`) is immutable once created — editing it would
/// silently orphan every reference that already resolved to the old
/// identity, so a caller who wants a different `model_id` must delete and
/// recreate the entry.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct UpsertManualModelRequest {
    pub runtime_target_id: String,
    pub agent_type: AgentType,
    pub model_id: String,
    pub display_name: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub reasoning_modes: Vec<String>,
    #[serde(default)]
    pub default_reasoning_mode: Option<String>,
    #[serde(default)]
    pub tier_assignment: Option<ModelTier>,
    /// Operator override/correction. Unlike `tier_assignment`, `None` here
    /// preserves whatever value already exists (manually set or
    /// auto-derived by reconciliation) instead of clearing it — an unrelated
    /// edit (e.g. renaming the model) must not silently wipe an
    /// auto-detected OpenCode Zen cost/privacy overlay just because the
    /// caller's form doesn't know about this field yet. Send `Some(..)` to
    /// set or correct it.
    #[serde(default)]
    pub cost_hint: Option<ModelCostHint>,
    #[serde(default)]
    pub privacy_note: Option<String>,
}

/// Response for one runtime target — the resolved list plus
/// the metadata a selector needs to render provenance honestly.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ModelCatalogView {
    pub runtime_target_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_label: Option<String>,
    pub agent_type: AgentType,
    pub models: Vec<CatalogModelEntry>,
    /// Whether the most recent refresh attempt for this runtime reached a
    /// live source successfully. `false` means every model below is at best
    /// `Cached`/`Manual`/`Migrated`.
    pub live_refresh_ok: bool,
    /// The live snapshot backing this view is older than the freshness
    /// window, or there has never been one. The UI must never present
    /// `Cached`/`Migrated` entries as a current discovery when this is true.
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_live_success_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempt_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_reason: Option<ModelUnavailableReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_detail: Option<String>,
    /// KT-2003 — `last_error_detail` as a code, when Kronn wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<CatalogReasonCode>,
    /// Referenced models that the latest successful catalogue no longer
    /// contains. This is a warning only: changing a reference remains an
    /// explicit operator action.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alerts: Vec<ModelCatalogAlert>,
    /// The launch decision for each tier of an agent's own target, computed by
    /// the same function as the preflight. Empty for HTTP connection targets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tier_verdicts: Vec<CatalogTierVerdict>,
}

/// Whether a tier can launch, and on which model. `requested_model` is `None`
/// when nothing is configured and the runtime's own default applies.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct CatalogTierVerdict {
    pub tier: ModelTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_model: Option<String>,
    pub launchable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ModelUnavailableReason>,
    /// Why the tier is refused, or why another model runs in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// KT-2003 — `detail` as a code, when Kronn wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_code: Option<CatalogReasonCode>,
    /// A launchable tier's pre-launch warning (model absent from the listing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// KT-2003 — `notice` as a code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_code: Option<CatalogReasonCode>,
}

impl CatalogTierVerdict {
    pub fn from_decision(
        tier: ModelTier,
        requested_model: Option<String>,
        decision: Result<Option<CatalogPreflightResolution>, Box<CatalogPreflightFailure>>,
    ) -> Self {
        match decision {
            Ok(resolution) => {
                let warning = resolution.as_ref().and_then(|r| r.warning.clone());
                let notice = resolution.as_ref().and_then(|r| r.notice.clone());
                let notice_code = resolution.as_ref().and_then(|r| r.notice_code.clone());
                Self {
                    tier,
                    notice,
                    notice_code,
                    effective_model: resolution
                        .and_then(|r| r.effective_model)
                        .or_else(|| requested_model.clone()),
                    requested_model,
                    launchable: true,
                    reason: warning.as_ref().map(|w| w.reason),
                    detail_code: warning.as_ref().and_then(|w| w.detail_code.clone()),
                    detail: warning.map(|w| w.detail),
                }
            }
            Err(failure) => Self {
                tier,
                requested_model,
                effective_model: None,
                launchable: false,
                reason: Some(failure.reason),
                detail: Some(failure.detail),
                detail_code: failure.detail_code,
                notice: None,
                notice_code: None,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ModelCatalogReferenceKind {
    WorkflowStep,
    ModelTier,
    QuickPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ModelCatalogReference {
    pub kind: ModelCatalogReferenceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    /// Human-facing resource and location name, for example
    /// `Release workflow · review` or `ClaudeCode · reasoning`.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct ModelCatalogAlert {
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub references: Vec<ModelCatalogReference>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ModelCatalogSnapshot {
    pub targets: Vec<ModelCatalogView>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct RefreshModelCatalogRequest {
    pub runtime_target_id: String,
    pub agent_type: AgentType,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DeleteManualModelRequest {
    pub runtime_target_id: String,
    pub model_id: String,
}

/// Structured, catalog-driven preflight diagnostic. Shared by discussion
/// dispatch, Quick Prompt runs, comparisons and workflow steps so the UI
/// renders one consistent card regardless of the launch surface.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct CatalogPreflightFailure {
    pub runtime_target_id: String,
    pub agent_type: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub reason: ModelUnavailableReason,
    pub detail: String,
    /// KT-2003 — `detail` as a code, when Kronn wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_code: Option<CatalogReasonCode>,
    pub last_checked_at: DateTime<Utc>,
    /// Machine-readable recommended next step (`"configure_manual_model"`,
    /// `"recheck_catalog"`, `"install_cli"`, `"authenticate"`,
    /// `"choose_another_model"`). The frontend
    /// maps this to the recheck/settings shortcut; it is deliberately not a
    /// prose sentence so i18n stays centralized in the frontend dictionaries.
    pub recommended_action: String,
    /// Live identifier resolving to the same provider model, when discovery
    /// reported one. Refusals expose it as operator guidance; successful
    /// same-agent fallbacks use `CatalogPreflightWarning` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CatalogReplacementSource {
    ResolvedModel,
    EquivalentTier,
}

/// Non-blocking catalogue decision made immediately before a launch. The
/// requested and effective identifiers remain distinct so execution history
/// can explain an automatic same-agent replacement without rewriting config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CatalogPreflightWarning {
    pub requested_model: String,
    pub effective_model: String,
    pub reason: ModelUnavailableReason,
    pub detail: String,
    /// KT-2003 — `detail` as a code, when Kronn wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_code: Option<CatalogReasonCode>,
    pub replacement_source: CatalogReplacementSource,
    pub equivalent_tier: ModelTier,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CatalogPreflightResolution {
    pub requested_model: Option<String>,
    pub effective_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<CatalogPreflightWarning>,
    /// Shown before the run, which still goes ahead: the runtime's complete
    /// listing does not contain the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// KT-2003 — `notice` as a code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_code: Option<CatalogReasonCode>,
}
