// Workflow definitions, runs, batch runs, and the artifact / guard / safety types.
//
// The workflow ecosystem accumulates a lot — keeping it as one file is
// easier than splitting WorkflowStep / WorkflowRun / BatchRun into
// three more sub-modules: they share helpers (StepType / WorkflowGuards)
// and are always touched together when adding a new step kind.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{
    AgentFallback, AgentType, CatalogPreflightWarning, LivePageDatasetKind, LivePageWriteOperation,
    ModelTier, PromptVariable,
};

/// Why Kronn disabled a workflow on its own (KT-1037).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AutoDisableReason {
    /// An agent changed what the workflow executes.
    AgentEdit,
    /// An agent changed a Quick API or Quick Prompt the workflow uses.
    DependencyEditedByAgent,
    /// An agent created it (create, bundle, accepted proposal).
    CreatedByAgent,
    /// It came from an import.
    Imported,
    /// Not disabled: enabled, but holds Exec lines still awaiting approval.
    /// Never stored; only the review list carries it.
    PendingApproval,
    /// KT-2339 — a schedule paused because its runs can only fail on their
    /// configuration; the summary names the cause.
    RepeatedFailure,
}

impl AutoDisableReason {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::AgentEdit => "agent_edit",
            Self::DependencyEditedByAgent => "dependency_edited_by_agent",
            Self::CreatedByAgent => "created_by_agent",
            Self::Imported => "imported",
            Self::PendingApproval => "pending_approval",
            Self::RepeatedFailure => "repeated_failure",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        Some(match value {
            "agent_edit" => Self::AgentEdit,
            "dependency_edited_by_agent" => Self::DependencyEditedByAgent,
            "created_by_agent" => Self::CreatedByAgent,
            "imported" => Self::Imported,
            "repeated_failure" => Self::RepeatedFailure,
            _ => return None,
        })
    }
}

/// A workflow Kronn disabled on its own and no human has enabled since.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AutoDisabledWorkflow {
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub trigger: WorkflowTrigger,
    pub reason: AutoDisableReason,
    pub disabled_at: DateTime<Utc>,
    /// The agent's name, or "import".
    pub disabled_by: String,
    /// What changed, in a few words ("steps changed by Codex").
    pub summary: String,
    /// False for a workflow listed only because it holds lines to approve.
    #[serde(default)]
    pub enabled: bool,
    /// The Exec lines awaiting a human's approval, sub-workflows included.
    #[serde(default)]
    pub pending_lines: Vec<PendingApprovalLine>,
    /// Approvals that only the editor can give (scripts, saved Quick Execs).
    #[serde(default)]
    pub unlisted_approvals: u32,
    /// The workflows it runs as sub-workflows, nested ones included: the
    /// review shows them inside it rather than as items of their own.
    #[serde(default)]
    pub sub_workflow_ids: Vec<String>,
    /// KT-2339 — for a schedule Kronn paused, the disabled sub-workflow its
    /// runs stop on, read at the listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_sub_workflow: Option<DisabledSubWorkflow>,
    /// The version a person last had is kept: the review shows what changed since.
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub kept_version: bool,
}

/// A disabled workflow that a step runs as a sub-workflow (KT-2339).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DisabledSubWorkflow {
    pub id: String,
    pub name: String,
    /// The step of the paused workflow that reaches it.
    pub step: String,
}

/// One Exec line awaiting a human's approval, read from the readiness verdict.
/// The step's one approval covers its lines; the review gives it through
/// `POST /api/workflows/approve-lines`, the human save of `workflow_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PendingApprovalLine {
    /// The workflow that owns the step (a sub-workflow, not the listed root).
    pub workflow_id: String,
    pub workflow_name: String,
    pub sub_workflow: bool,
    pub step: String,
    pub on_failure: bool,
    /// `main` (command), `setup` or `stdin`.
    pub phase: String,
    /// The line as the run would execute it.
    pub line: String,
    /// Hash of workflow, step, chain, phase and the line's structure (program,
    /// each argument, pinned scripts): what was shown is what is approved.
    pub approval_hash: String,
}

/// `POST /api/workflows/reenable` body: one id or many.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ReenableWorkflowsRequest {
    pub ids: Vec<String>,
    /// KT-2089 — the changes the human read: refused when they are no longer
    /// those, and `ids` must be the ones they came with.
    #[serde(default)]
    #[ts(optional)]
    pub reviewed: Option<ReviewedWorkflowChanges>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ReviewedWorkflowChanges {
    pub workflow_id: String,
    pub revision: String,
}

/// What agents changed since a human last had the workflow running (KT-2089).
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct WorkflowChanges {
    pub workflow_id: String,
    /// Names these changes: a re-enable sends it back.
    pub revision: String,
    /// Empty for a workflow turned off before Kronn kept the earlier version.
    pub resources: Vec<ChangedResource>,
    /// The workflows one re-enable turns on, a sub-workflow before its parent;
    /// empty while lines wait for an approval.
    pub reenable: Vec<WorkflowToReenable>,
    /// One of them starts on its own once enabled.
    pub scheduled: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct WorkflowToReenable {
    pub id: String,
    pub name: String,
}

/// The workflow itself, or a resource it uses, that an agent edited.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ChangedResource {
    pub workflow_id: String,
    pub workflow_name: String,
    /// `workflow`, `prompt`, `qa`, `qe` or `skill`.
    pub kind: String,
    pub id: String,
    pub name: String,
    pub edited_by: String,
    /// The first edit since a human's version.
    pub edited_at: String,
    pub changes: Vec<WorkflowFieldChange>,
    /// Fields whose earlier value was too large to keep.
    pub omitted: Vec<String>,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct WorkflowFieldChange {
    pub field: String,
    /// The step it belongs to.
    pub step: Option<String>,
    /// `None`: it did not exist.
    pub before: Option<String>,
    /// `None`: it is gone.
    pub after: Option<String>,
}

/// A pending line as the review showed it, named by its `approval_hash`.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ShownApprovalLine {
    pub workflow_id: String,
    pub step: String,
    pub on_failure: bool,
    pub approval_hash: String,
}

/// `POST /api/workflows/approve-lines` body (KT-2152): the exact lines the
/// review showed, approved with one strong confirmation, then `ids` enabled
/// once the lines are approved, a sub-workflow before its parent.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ApproveWorkflowLinesRequest {
    pub lines: Vec<ShownApprovalLine>,
    #[serde(default)]
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub trigger: WorkflowTrigger,
    pub steps: Vec<WorkflowStep>,
    pub actions: Vec<WorkflowAction>,
    pub safety: WorkflowSafety,
    pub workspace_config: Option<WorkspaceConfig>,
    pub concurrency_limit: Option<u32>,
    /// Template rendered at launch from non-secret launch variables
    /// (`{{ticketKey}}`): `concurrency_limit` then counts runs per rendered key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency_key: Option<String>,
    /// Execution limits (timeout, LLM calls cap, loop detection). 0.7.0 —
    /// Phase 1 of the Auto-Dev workflow expansion. `None` = use the soft
    /// backend defaults (120 min wall-clock, 100 LLM calls, 10 revisits
    /// per step) so existing workflows get the safety net automatically.
    /// Explicit `Some(WorkflowGuards { ... })` lets users override per
    /// workflow without touching server config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guards: Option<WorkflowGuards>,
    /// 0.7.0 Phase 3 — declared artifacts the workflow's steps may write.
    /// Map key = artifact name (referenced in steps as `{{artifacts.<name>}}`).
    /// Value = relative path inside the run's workspace where Kronn
    /// persists whatever the agent emits in `---ARTIFACT:<name>---...---END_ARTIFACT---`.
    /// Empty by default (rétro-compat). Reading an undeclared artifact
    /// from a template renders empty string — no hard error so partial
    /// pipelines (artifact only set on round 2+ of a loop) keep flowing.
    #[serde(default, skip_serializing_if = "::std::collections::HashMap::is_empty")]
    #[ts(type = "Record<string, ArtifactSpec>")]
    pub artifacts: ::std::collections::HashMap<String, ArtifactSpec>,
    /// 0.7.0 Phase 7 — compensating steps run when the main pipeline ends
    /// in `RunStatus::Failed`. Empty by default (rétro-compat). NOT fired on
    /// Cancelled / StoppedByGuard / Gate-Reject — those are intentional
    /// stops, the operator doesn't want any further automation. Each
    /// rollback step sees the regular template context PLUS
    /// `{{failed_step.name}}` and `{{failed_step.output}}` so the
    /// rollback can react to what specifically broke. If a rollback step
    /// itself fails, subsequent rollback steps are skipped (no recursive
    /// compensation) — the run remains `Failed`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_failure: Vec<WorkflowStep>,
    /// 0.7.0 Phase 5 — allowlist of binaries that `StepType::Exec` is
    /// permitted to invoke for this workflow. Empty list = `Exec` steps
    /// are completely disabled (default: safe). Match is exact on the
    /// binary name (no glob, no regex, no path), so `npm` and
    /// `/usr/local/bin/npm` are different — only the bare name passes.
    /// Validate-time error when an Exec step's `exec_command` isn't in
    /// this list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exec_allowlist: Vec<String>,
    /// 0.6.0 UX pass — variables prompted at manual launch time (mirrors
    /// `QuickPrompt.variables`). When the user clicks "Lancer" on a
    /// workflow with `trigger == Manual` and `!variables.is_empty()`,
    /// the launcher shows a form asking for one value per variable;
    /// the values are merged into the run's `trigger_context` so they
    /// resolve as `{{var_name}}` in step prompts. Empty for trigger-
    /// driven workflows that get their context from the trigger
    /// (issue.* / cron payload). Required variables fail launch when
    /// the value is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<PromptVariable>,
    pub enabled: bool,
    /// User-pinned / favorite workflow — surfaces first in the Workflows
    /// page list, same affordance as `Discussion::pinned`.
    #[serde(default)]
    pub pinned: bool,
    /// KT-851 — the projects this workflow may run for besides `project_id`
    /// (its home project, whose repository carries it). `None` keeps the
    /// single-project behaviour; the project is then resolved at trigger time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_scope: Option<WorkflowProjectScope>,
    /// KT-1100 — how long this workflow's finished runs are kept, overriding
    /// the global retention. `None` inherits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retention: Option<WorkflowRetention>,
    /// KT-1448 — named references to Kronn objects, rendered by steps as
    /// `{{refs.<name>}}` and remapped by export/import like other dependencies.
    #[serde(default, skip_serializing_if = "WorkflowRefs::is_empty")]
    #[ts(optional, as = "Option<WorkflowRefs>")]
    pub refs: WorkflowRefs,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The agent a shadow runs its step on instead of the step's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ShadowAgent {
    pub agent: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// The named HTTP connection (local Ollama, LiteLLM, OpenRouter…) the
    /// agent talks to, when the agent type alone does not say which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
}

/// The prompt a shadow loads instead of its step's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ShadowPrompt {
    /// Another Quick Prompt, or one of its versions.
    QuickPrompt {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        version: Option<u32>,
    },
    /// A prompt written in the shadow.
    Inline { template: String },
}

/// What a shadow may spend before it is stopped. A stopped shadow never fails
/// or delays its step.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ShadowBudget {
    /// Also the generation cap handed to an agent that takes one; checked on
    /// the tokens the shadow spent when it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_tokens: Option<u64>,
    /// Wall-clock limit of the shadow, enforced: it replaces the workflow's
    /// timeout for the shadow, so a slow local model may run longer than the
    /// main step, which never waits for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_duration_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_cost_usd: Option<f64>,
}

impl ShadowBudget {
    pub fn is_empty(&self) -> bool {
        self.max_tokens.is_none() && self.max_duration_secs.is_none() && self.max_cost_usd.is_none()
    }
}

/// A shadow of a step (KT-1449, KT-1459): the step runs once more beside the
/// main execution, on exactly the same input, with what the shadow changes. A
/// shadow that changes nothing measures the determinism of the step's agent.
/// Only the main output continues the workflow; a shadow never runs a step that
/// acts outside Kronn and never fails or delays the main step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StepShadow {
    /// Short slug, unique in the step: the key of the shadow's column in the
    /// comparison.
    pub id: String,
    /// Shown in the comparison; the id when empty.
    #[serde(default)]
    pub label: String,
    /// Off keeps the shadow saved without running it.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Only runs of these projects get this shadow; empty means every run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_ids: Vec<String>,
    /// One run in N gets this shadow. Unset or 1 is every run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sample_every: Option<u32>,
    /// The agent, model and connection the shadow runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent: Option<ShadowAgent>,
    /// The prompt the shadow loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prompt: Option<ShadowPrompt>,
    /// Skill replaced in the shadow: `custom-x` → `custom-x@3`, or any other
    /// skill id; an empty replacement drops the skill. Matched on the base id
    /// of what the step loads.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(type = "Record<string, string>")]
    pub skills: std::collections::BTreeMap<String, String>,
    /// Quick Prompt version the shadow loads instead of the current one.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(type = "Record<string, number>")]
    pub quick_prompt_versions: std::collections::BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub budget: Option<ShadowBudget>,
}

impl Default for StepShadow {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            enabled: true,
            project_ids: Vec::new(),
            sample_every: None,
            agent: None,
            prompt: None,
            skills: Default::default(),
            quick_prompt_versions: Default::default(),
            budget: None,
        }
    }
}

impl StepShadow {
    /// The name shown for the shadow.
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.id
        } else {
            &self.label
        }
    }

    /// Whether the shadow changes nothing of its step.
    pub fn is_identical(&self) -> bool {
        self.agent.is_none()
            && self.prompt.is_none()
            && self.skills.is_empty()
            && self.quick_prompt_versions.is_empty()
    }
}

/// How long a merge waits for its shadows when the step sets no limit.
pub const DEFAULT_SHADOW_MERGE_TIMEOUT_SECS: u64 = 600;
/// The longest wait a step may ask for.
pub const MAX_SHADOW_MERGE_TIMEOUT_SECS: u64 = 3600;

/// The optional merge of a step (KT-1544): the main execution and the shadows
/// it selects are condensed into one result, which becomes the step's output.
/// Without it a step with shadows only compares them (KT-1459).
///
/// The merge waits for the selected shadows up to `timeout_secs`, goes on with
/// those that finished and says which are missing. A condense pass (an Agent)
/// then dedups the points, verifies each against the code and records which
/// executions found it: a point it cannot verify is never published.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ShadowMerge {
    /// Off keeps the setting saved without merging.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// The shadows that merge with the main execution, by id; empty means every
    /// shadow of the step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadows: Vec<String>,
    /// How long to wait for the selected shadows; unset is
    /// `DEFAULT_SHADOW_MERGE_TIMEOUT_SECS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_secs: Option<u64>,
    /// The agent of the condense pass, usually the strongest model; unset runs
    /// it on the step's own agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent: Option<ShadowAgent>,
}

impl Default for ShadowMerge {
    fn default() -> Self {
        Self {
            enabled: true,
            shadows: Vec::new(),
            timeout_secs: None,
            agent: None,
        }
    }
}

impl ShadowMerge {
    /// Whether the shadow `id` is one the merge selects.
    pub fn selects(&self, id: &str) -> bool {
        self.shadows.is_empty() || self.shadows.iter().any(|selected| selected == id)
    }

    pub fn timeout(&self) -> u64 {
        self.timeout_secs
            .unwrap_or(DEFAULT_SHADOW_MERGE_TIMEOUT_SECS)
    }
}

/// The kind of object a workflow ref names (KT-1448).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ResourceRefKind {
    Page,
    Workflow,
    QuickPrompt,
    QuickApi,
    QuickExec,
    Skill,
}

impl ResourceRefKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Workflow => "workflow",
            Self::QuickPrompt => "quick_prompt",
            Self::QuickApi => "quick_api",
            Self::QuickExec => "quick_exec",
            Self::Skill => "skill",
        }
    }
}

/// One named reference of a workflow (KT-1448): which object, by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct ResourceRef {
    pub kind: ResourceRefKind,
    pub id: String,
}

/// Ref name → object, ordered so a definition serializes the same way twice.
pub type WorkflowRefs = ::std::collections::BTreeMap<String, ResourceRef>;

/// Per-workflow run retention (KT-1100). Each window overrides the global one
/// for its class of run; `None` inherits it and `0` keeps those runs forever.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowRetention {
    /// Successful runs that changed nothing. Inherited default: 24 hours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub no_op_hours: Option<u32>,
    /// Successful runs with an effect (or not classified).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub success_days: Option<u32>,
    /// Failed, partial, cancelled and guard-stopped runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure_days: Option<u32>,
}

impl WorkflowRetention {
    pub const KEEP_ALL: Self = Self {
        no_op_hours: Some(0),
        success_days: Some(0),
        failure_days: Some(0),
    };
}

/// What a finished run did (KT-1100). Only top-level successful runs are
/// classified; every other run has no outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRunOutcome {
    /// Every step declared or proved that it changed nothing.
    NoOp,
    /// At least one step had, or may have had, an effect.
    Changed,
}

impl WorkflowRunOutcome {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::NoOp => "no_op",
            Self::Changed => "changed",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "no_op" => Some(Self::NoOp),
            "changed" => Some(Self::Changed),
            _ => None,
        }
    }
}

/// Which projects a multi-project workflow serves (KT-851).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum WorkflowProjectScope {
    /// Every project of this instance.
    All,
    /// These projects, plus the home project when the workflow has one.
    Projects { project_ids: Vec<String> },
}

impl WorkflowProjectScope {
    /// Whether a run of a workflow homed in `home` may target `project_id`.
    pub fn allows(&self, home: Option<&str>, project_id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Projects { project_ids } => {
                home == Some(project_id) || project_ids.iter().any(|id| id == project_id)
            }
        }
    }
}

/// Declared artifact in a workflow. Phase-3 minimal model — only
/// path + optional format hint. Path is resolved relative to the run's
/// workspace; absolute paths and `..` traversal are rejected at
/// validate-time (`validate_artifact_specs`).
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub struct ArtifactSpec {
    /// Workspace-relative path (e.g. `.kronn/plan.md`).
    pub path: String,
    /// Hint for the UI — `"markdown"`, `"yaml"`, `"json"`, `"text"` —
    /// informational only, the engine doesn't enforce a format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

/// Per-workflow execution limits enforced by the runner. Each field is
/// optional: `None` means "use the runner's soft default". 0 / negative
/// values are rejected at save time (`api::workflows::validate_guards`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub struct WorkflowGuards {
    /// Wall-clock max duration of the run from `WorkflowRun.started_at`.
    /// Includes time spent in `WaitingApproval` (Phase 2 GATE) UNLESS the
    /// runner is later updated to pause the timer there. Triggers
    /// `RunStatus::StoppedByGuard` + `RunEvent::GuardTriggered { kind: Timeout }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,

    /// Hard cap on the number of LLM-spending steps. `Agent` counts as 1,
    /// `BatchQuickPrompt` counts as N (post-fan-out, after items are
    /// resolved), `ApiCall` and `Notify` count as 0. Prevents a Goto
    /// loop or a misconfigured workflow from burning a budget overnight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_llm_calls: Option<u32>,

    /// Max number of times the runner is allowed to revisit the same
    /// step (via `ConditionAction::Goto`). Per-step counter, not total
    /// iterations — a 100-step linear workflow won't trigger this.
    /// Defaults to 10. Triggers `RunStatus::StoppedByGuard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_detection_max_revisits: Option<usize>,
}

/// Soft backend defaults applied when `Workflow.guards` is `None` or any
/// individual field is `None`. Acts as a kill-switch against runaway runs
/// without forcing every user to configure the limits manually.
pub const DEFAULT_GUARD_TIMEOUT_SECS: u64 = 7200; // 2 hours
pub const DEFAULT_GUARD_MAX_LLM_CALLS: u32 = 100;
pub const DEFAULT_GUARD_LOOP_MAX_REVISITS: usize = 10;

impl WorkflowGuards {
    /// Resolve the effective limits, falling back to backend defaults.
    /// Always returns concrete values — never `None`.
    pub fn resolved(&self) -> ResolvedGuards {
        ResolvedGuards {
            timeout_seconds: self.timeout_seconds.unwrap_or(DEFAULT_GUARD_TIMEOUT_SECS),
            max_llm_calls: self.max_llm_calls.unwrap_or(DEFAULT_GUARD_MAX_LLM_CALLS),
            loop_detection_max_revisits: self
                .loop_detection_max_revisits
                .unwrap_or(DEFAULT_GUARD_LOOP_MAX_REVISITS),
        }
    }

    /// Resolve from an `Option<WorkflowGuards>` — `None` (no overrides at
    /// all) yields full defaults.
    pub fn resolve_optional(opt: Option<&WorkflowGuards>) -> ResolvedGuards {
        opt.map(|g| g.resolved())
            .unwrap_or_else(|| WorkflowGuards::default().resolved())
    }
}

/// All-fields-resolved variant used internally by the runner so the
/// guard-check code never has to deal with `Option`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedGuards {
    pub timeout_seconds: u64,
    pub max_llm_calls: u32,
    pub loop_detection_max_revisits: usize,
}

/// Which guard tripped — surfaced verbatim in the SSE `GuardTriggered`
/// event so the frontend can render the right badge / toast / explainer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum GuardKind {
    Timeout,
    MaxLlmCalls,
    LoopDetection { step_name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum WorkflowTrigger {
    Cron {
        schedule: String,
        /// IANA timezone the schedule is read in; absent means Kronn's
        /// global timezone. Triggers saved before it were pinned to UTC.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        timezone: Option<String>,
    },
    Tracker {
        source: TrackerSourceConfig,
        query: String,
        labels: Vec<String>,
        interval: String,
    },
    Manual,
    /// Polls a source through the API broker and creates a run only when it
    /// changed (KT-1099).
    Watch(WatchTrigger),
}

/// What a `Watch` trigger polls, how often, and how it detects a change.
/// The source is an API configured in Kronn, or a saved Quick API whose
/// fields fill the ones left empty here; the request is always a GET.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WatchTrigger {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quick_api_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api_plugin_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api_config_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api_endpoint_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api_query: Option<std::collections::HashMap<String, String>>,
    /// Cron expression of the poll cadence.
    pub interval: String,
    /// IANA timezone `interval` is read in; absent means Kronn's global one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub detection: WatchDetection,
}

/// How a `Watch` poll decides the source changed. Every mode sends the
/// stored `If-None-Match` / `If-Modified-Since` first: a 304 is "unchanged".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum WatchDetection {
    /// A 200 is a change when its ETag / Last-Modified differ from the
    /// stored ones; without either header, the body fingerprint decides.
    #[default]
    Validators,
    /// A 200 is a change when the body's fingerprint differs.
    Body,
    /// A 200 is a change when the fingerprint of this JSONPath's result differs.
    JsonPath { path: String },
}

/// Outcome of the latest `Watch` poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum WatchPollResult {
    /// First poll of this source: its state was recorded, no run.
    Baseline,
    Unchanged,
    Changed,
    /// A change no run could be admitted for (concurrency limit, preflight);
    /// the next poll detects it again.
    Deferred,
    Error,
}

/// Poll history of a `Watch` workflow, shown on its card.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WatchStatus {
    pub last_poll_at: Option<DateTime<Utc>>,
    pub last_result: Option<WatchPollResult>,
    pub last_http_status: Option<u16>,
    pub last_error: Option<String>,
    pub last_change_at: Option<DateTime<Utc>>,
    #[ts(type = "number")]
    pub unchanged_count: u64,
    #[ts(type = "number")]
    pub changed_count: u64,
    #[ts(type = "number")]
    pub error_count: u64,
    pub consecutive_failures: u32,
    /// `consecutive_failures` reached the alert threshold.
    pub failing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum TrackerSourceConfig {
    GitHub { owner: String, repo: String },
}

/// How a step's output is formatted and extracted.
/// `FreeText` (default): raw text, passed as-is via `{{previous_step.output}}`.
/// `Structured`: engine injects format instructions and extracts a JSON envelope
///   (`{"data": ..., "status": "OK|NO_RESULTS|ERROR", "summary": "..."}`).
///   Downstream steps can use `{{previous_step.data}}` and `{{previous_step.summary}}`.
/// `TypedSchema { schema }` (0.7.0 Phase 2): like Structured, but the
///   `data` field is validated against a JSON-Schema subset provided
///   by the workflow author. The schema is serialised into the prompt
///   so the LLM produces conforming output, and the engine rejects
///   non-conforming responses with a repair prompt. Used by Auto-Dev's
///   `validate_ticket` step (output_schema with status enum + score range).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum StepOutputFormat {
    #[default]
    FreeText,
    Structured,
    /// 0.7.0 Phase 2 — like `Structured` but the `data` field is
    /// constrained by a JSON-Schema subset (`type`, `properties`,
    /// `required`, `enum`, `items`, `min`/`max`, `minLength`/`maxLength`).
    /// The schema is serialised into the prompt and validated post-extract.
    /// Mismatches trigger a single repair prompt (same pattern as the
    /// vanilla `Structured` envelope flow).
    ///
    /// 0.8.3 — `on_invalid` controls what happens after repair × 1 still
    /// fails validation. Default (`Continue`) keeps the pre-0.8.3
    /// behavior: warn + use raw output, downstream steps deal with the
    /// garbage. `Fail` fails the step (and the run, unless guarded) with
    /// the validation error as `output`. Use `Fail` for high-stakes
    /// steps like Feasibility-Gated triage where downstream steps
    /// depend on the structured contract holding.
    TypedSchema {
        /// JSON Schema (subset). Stored verbatim; the runner serialises
        /// it into the prompt as-is so the LLM sees the exact shape it
        /// must produce.
        #[ts(type = "any")]
        schema: serde_json::Value,
        #[serde(default)]
        on_invalid: OnInvalid,
    },
}

/// What happens when `TypedSchema` validation still fails after a
/// single repair attempt. `Continue` = 0.7.0 behavior (warn + raw),
/// `Fail` = 0.8.3 strict mode for contract steps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum OnInvalid {
    /// Warn, keep the raw output, let downstream steps deal with it.
    /// Non-breaking default — every existing workflow keeps working.
    #[default]
    Continue,
    /// Mark the step `Failed` with the validation error as `output`.
    /// Used by Feasibility-Gated triage so the implement step never
    /// sees an invalid manifest.
    Fail,
}

// 0.8.6 — `Default` is required by the agent-API broker
// (`src/api/agent_api.rs::agent_api_call`) which builds a synthetic
// `WorkflowStep` for ApiCall execution from a thin agent-supplied
// payload. Every field already has serde / type defaults so the
// derive is a free upgrade; no nullable/Option field changed.
#[derive(Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowStep {
    /// Durable opaque identity of this step. `name` remains the editable
    /// workflow-local alias used by expressions and Goto rules; `id` is the
    /// stable identity exposed by the UI and APIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub step_type: StepType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    // 0.8.5 — agent / prompt_template / mode are only meaningful for
    // LLM-driven steps (Agent, BatchQuickPrompt). For ApiCall / Exec /
    // Gate / Notify / JsonData / BatchApiCall steps the wizard sent
    // empty / placeholder values just to satisfy serde, and a sloppy
    // payload missing one of them returned a 422 with no actionable
    // info ("missing field `prompt_template`"). With serde defaults
    // those fields become optional in JSON; runtime validation still
    // enforces them per step_type (see workflow runner dispatch).
    #[serde(default)]
    pub agent: AgentType,
    #[serde(default)]
    pub prompt_template: String,
    #[serde(default)]
    pub mode: StepMode,
    #[serde(default)]
    pub output_format: StepOutputFormat,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_config_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_settings: Option<AgentSettings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_result: Vec<StepConditionRule>,
    /// #8 — first-class handling of a step STALL/timeout. When the step exhausts
    /// its attempts on a stall (no output for `stall_timeout_secs`), the runner
    /// applies this action (Goto a recovery/notify step, or Stop gracefully)
    /// instead of failing the whole run. `None` = legacy behaviour (the stall
    /// fails the step and tips into the rollback chain). Stored in `steps_json`
    /// alongside `on_result` — no migration; absent on older workflows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_timeout: Option<ConditionAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_timeout_secs: Option<u64>,
    /// Hard ceiling on the step's wall-clock time, in seconds, whether or not it
    /// keeps producing output (`stall_timeout_secs` only catches silence). Past
    /// it an Agent or Exec step is killed, fails with "maximum duration exceeded"
    /// and its partial output is kept; a declared `on_timeout` then routes the
    /// run like a stall does. A step cut this way is not retried. `None` = no
    /// ceiling beyond the existing timeouts. Agent and Exec steps only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_after_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_ids: Vec<String>,
    /// KT-1449 — the step acts outside Kronn (posts, writes, sends): a shadow
    /// never runs it, and it cannot carry shadows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub external_effect: bool,
    /// KT-1459 — the shadows of this step: each re-runs only this step beside
    /// the main execution, on the same input. Human-only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadows: Vec<StepShadow>,
    /// KT-1544 — optional: condense the main execution with the selected
    /// shadows into the step's output. Off by default; human-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shadow_merge: Option<ShadowMerge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directive_ids: Vec<String>,

    // ─── BatchQuickPrompt fields ─────────────────────────────────────────
    // All Option<> so existing Agent/ApiCall steps deserialize unchanged.
    // Only meaningful when `step_type == BatchQuickPrompt`.
    /// Id of the Quick Prompt to fan out. Required for BatchQuickPrompt steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_quick_prompt_id: Option<String>,

    /// Template expression that resolves to the list of items. Each item
    /// becomes one child discussion. Examples:
    /// - `"{{steps.fetch_tickets.data.tickets}}"` — structured JSON array
    /// - `"{{steps.fetch_tickets.output}}"` — raw text (parsed as one id per line)
    ///
    /// Required for BatchQuickPrompt steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_items_from: Option<String>,

    /// If true (default), the linear workflow run waits for all child
    /// discussions to finish before moving to the next step. Uses the existing
    /// `BatchRunFinished` WS broadcast as the wake signal — no polling.
    /// If false, the batch is fired and the linear run advances immediately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_wait_for_completion: Option<bool>,

    /// Safety cap for the number of items spawned by this step. Falls back to
    /// the global 50-item cap enforced by `create_batch_run` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_max_items: Option<u32>,

    /// Workspace mode for each batch child discussion: `"Direct"` (default)
    /// or `"Isolated"` for per-disc git worktrees. Isolated is required when
    /// the agents will write code in parallel — otherwise they clobber each
    /// other in the main working tree. Requires the workflow to have a
    /// project_id, otherwise the step fails early.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_workspace_mode: Option<String>,

    /// Chain additional Quick Prompts after the initial one inside each
    /// child discussion. Each QP is auto-sent as a User message once the
    /// previous agent response completes, and the agent is re-fired.
    /// The batch progress counter only increments after the ENTIRE chain
    /// (initial QP + all chained QPs) finishes for a given discussion.
    /// Example: `["qp-review", "qp-summary"]` after the primary `batch_quick_prompt_id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub batch_chain_prompt_ids: Vec<String>,

    /// Concurrent fan-out cap for `StepType::BatchApiCall` (HTTP path only).
    /// `None` falls back to a conservative default (5). HTTP can scale much
    /// higher than agent runs (no LLM, just network) but providers rate-limit
    /// — Jira/GitHub typically OK up to 10-20 in parallel, beyond that you
    /// risk 429s. Distinct from BatchQuickPrompt (which goes through the
    /// global agent_semaphore).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_concurrent_limit: Option<u32>,

    /// 0.6.0 — when set on a `BatchApiCall` step, the executor loads the
    /// referenced `QuickApi` from the DB at run-time and uses its API
    /// config (plugin, endpoint, method, body, etc.) instead of the
    /// step's own inline `api_*` fields. Mirror of `batch_quick_prompt_id`.
    /// `None` keeps inline-config behaviour. 0.7+ — étendu à `StepType::ApiCall`
    /// (single, non-batch) avec la même sémantique per-field override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_api_id: Option<String>,

    /// 0.7+ — référence vers un `QuickPrompt` saved. Quand set sur un step
    /// `Agent`, le runner charge le QP au run-time et utilise son
    /// `prompt_template`, son `agent`, son `tier`, et ses `skill_ids` ; les
    /// fields renseignés sur le step écrasent ceux du QP (per-field override).
    /// Permet de définir un prompt canonique côté Quick Prompts et de le
    /// réutiliser dans N workflows. Pas de variables au niveau step :
    /// les `{{var}}` du QP sont résolus avec le `TemplateContext` du
    /// workflow (launch variables / state / steps.X / etc.). Mirror du
    /// pattern `quick_api_id` pour les ApiCall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_prompt_id: Option<String>,

    /// Version of `quick_prompt_id` the step loads; unset follows its latest
    /// version. A shadow of the step may still test another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_prompt_version: Option<u32>,

    /// Optional bindings from Quick Prompt variable names to workflow
    /// template expressions. This keeps the QP reusable from the library
    /// (`{{production_errors}}`) while an Agent step can feed it from an
    /// upstream result (`{{steps.shape.data.toppages}}`). Applied when the
    /// step inherits the QP prompt; an inline prompt override remains the
    /// source of truth and ignores these bindings.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub quick_prompt_variables: std::collections::HashMap<String, String>,

    // ─── Notify fields ───────────────────────────────────────────────────
    // Only meaningful when `step_type == Notify`. Webhook-based workflow
    // finalizer: posts to an external URL with a rendered body. Zero agent
    // tokens consumed — direct HTTP from Rust.
    /// Webhook configuration for `StepType::Notify`. URL and body support
    /// the same `{{steps.X.output}}` / `{{steps.X.data}}` templates as
    /// agent prompts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_config: Option<NotifyConfig>,

    // ─── ApiCall fields (désagentification — 0.5.2) ──────────────────────
    // Only meaningful when `step_type == ApiCall`. Calls a Kronn-configured
    // API plugin directly from the Rust engine — zero agent tokens. Params
    // support the same `{{steps.X.data}}` templates as agent prompts.
    // See `docs/operations/deagent-apicall.md` for the full contract.
    /// Registry slug of the plugin to invoke (e.g. `"chartbeat"`, `"jira"`).
    /// The slug resolves to an `ApiSpec` in the plugin registry; the request
    /// base URL comes from that spec and is NEVER templated from the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_plugin_slug: Option<String>,

    /// `McpConfig.id` of the specific credential set to use. The plugin can
    /// be configured multiple times per project (e.g. two Jira instances);
    /// this picks one. Decrypted env lives in the DB row and is loaded at
    /// step execution via `collect_active_api_plugins`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_config_id: Option<String>,

    /// Endpoint path as declared in `ApiSpec.endpoints[].path` — prefix-
    /// matched against the allowlist in the executor so a step can't reach
    /// arbitrary paths under the plugin's `base_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_endpoint_path: Option<String>,

    /// HTTP method override. Defaults to the method of the endpoint in the
    /// plugin registry. Uppercase: `GET | POST | PUT | PATCH | DELETE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_method: Option<String>,

    /// Path-segment parameters (e.g. `/repos/{owner}/{repo}` → `{owner}` and
    /// `{repo}`). The executor scans `api_endpoint_path` for `{key}` tokens
    /// and substitutes each match with the value from this map at request
    /// time. Values support `{{steps.X.data}}` templates so a previous
    /// fetch can drive the segment dynamically. Tokens with no entry stay
    /// literal — the request will fail because `/repos/{owner}/...` is not
    /// a real GitHub path. This way the spec-declared template stays in
    /// `api_endpoint_path` (round-trip safe across re-edits) while the
    /// concrete values live separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_path_params: Option<std::collections::HashMap<String, String>>,

    /// Query-string parameters. Values support `{{steps.X.data}}` templates.
    /// Rendered values are percent-encoded AFTER template expansion to
    /// prevent injection (`&` / `=` in a templated value would corrupt the
    /// query otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_query: Option<std::collections::HashMap<String, String>>,

    /// Extra headers (auth headers come from the plugin spec, not here).
    /// String values templatable; keys are literal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_headers: Option<std::collections::HashMap<String, String>>,

    /// JSON body for POST/PUT/PATCH. Rendered by walking the `Value` tree
    /// and interpolating string leaves only — no string-level interpolation,
    /// which would allow JSON injection via templated content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_body: Option<serde_json::Value>,

    /// How to extract a value from the JSON response. The extracted `data`
    /// is what downstream steps read via `{{steps.X.data}}`; batch QP steps
    /// expect an array and fail-fast if it's a scalar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_extract: Option<ExtractSpec>,

    /// Pagination strategy. `Auto` (default-ish) inspects the response for
    /// `nextPageToken` / `startAt`+`total` / `page` and walks accordingly,
    /// concatenating arrays. Hard-capped at 50 pages to prevent runaway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_pagination: Option<PaginationSpec>,

    /// Per-request timeout in milliseconds. Defaults to 30 000 ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_timeout_ms: Option<u64>,

    /// Max retries on 5xx / 429 with exponential backoff. Defaults to 2.
    /// Idempotent GETs retry freely; endpoints flagged `side_effect: true`
    /// in the plugin spec skip retry entirely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_max_retries: Option<u8>,

    /// Context variable name under which the extracted data is stored.
    /// Downstream steps reference it as `{{steps.<output_var>.data}}`.
    /// Defaults to the step's `name` field when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_output_var: Option<String>,

    /// How a 2xx body is decoded. Absent = JSON, exactly as before; `Binary`
    /// returns an allowed media type as base64 instead of parsing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_response: Option<ApiResponseMode>,

    // ─── Gate fields (0.7.0 Phase 4 — human-in-the-loop) ─────────────
    // Only meaningful when `step_type == Gate`. The runner stops the
    // run with `RunStatus::WaitingApproval`; a human decides via the
    // dashboard. Templates resolve at gate-execution time so the
    // operator sees the actual values, not the literal `{{X}}`.
    /// Markdown message shown to the operator on the run-detail page.
    /// Templates supported. Empty string falls back to a default
    /// "Décision humaine requise" placeholder in the UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_message: Option<String>,

    /// Step name to jump to when the operator picks "Request Changes".
    /// `None` → falls back to the previous step (one step back), which
    /// matches the Auto-Dev `pause_pre_merge` → `goto: implement` pattern.
    /// Set explicitly to a step name for non-default targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_request_changes_target: Option<String>,

    /// Several steps the operator may send the run back to on "Request
    /// Changes" (e.g. `["recette", "develop"]`); the operator picks one when
    /// deciding, and the first is the default. When empty, the single
    /// `gate_request_changes_target` above is the only choice — see
    /// [`WorkflowStep::gate_request_changes_choices`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gate_request_changes_targets: Vec<String>,

    /// 0.7.0 P1-1 — optional webhook URL to POST when the run enters
    /// `WaitingApproval` on this gate. Best-effort fire-and-forget;
    /// failures are logged but never block the run. Templated, so
    /// users can drop `{{state.slack_url}}` etc. Body :
    /// `{run_id, workflow_id, workflow_name, step_name, message}`.
    /// The "ping ops when a Gate fires" use case Cyndie + Antony
    /// flagged as blocker for team-wide deployment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_notify_url: Option<String>,

    /// 0.8.6 (#25) — `true` means commit the run's own worktree as a
    /// checkpoint before pausing the run on this Gate. The SHA is stored in
    /// `WorkflowRun.state["checkpoint:<step.name>"]`. On "Request changes",
    /// the target re-runs on top of that post-implementation commit, once
    /// the runner has checked the worktree is still clean and at that SHA.
    /// Only a run with workspace isolation gets a checkpoint:
    /// in shared mode none is taken and the Gate message says so, since it
    /// would commit the operator's checkout (KT-1042). Defaults to `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_checkpoint_before: Option<bool>,

    /// 0.8.6 (#26) — opt-in countdown in seconds. When set on a Gate
    /// step and the run enters `WaitingApproval`, the runner spawns a
    /// background task that auto-approves the gate after this delay
    /// if no human has decided. `None` = manual forever (default).
    /// Valid range : `1..=86400` (1s to 24h). Out-of-range values are
    /// rejected at workflow save time. Use cases : low-stakes
    /// validation gates, nocturnal AutoPilot runs. NEVER set on a
    /// destructive merge / deploy gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_auto_approve_after_secs: Option<u32>,

    // ─── Exec fields (0.7.0 Phase 5 — direct shell, no LLM) ──────────────
    // Only meaningful when `step_type == Exec`. Defence in depth:
    //   1. `command` is the binary name verbatim — match-tested against
    //      `Workflow.exec_allowlist` at save time (rejected if absent).
    //   2. NEVER passed through a shell (`sh -c`, `bash -c`) — spawned
    //      directly via `crate::core::cmd::async_cmd` with args as
    //      separate argv elements. So pipes, redirections, glob
    //      expansion DO NOT apply.
    //   3. Args ARE templated (`{{steps.X.summary}}` etc.) but the
    //      rendered value is passed as a single literal argument — even
    //      if it contains `; rm -rf /`, the OS receives one argv string,
    //      not a shell command.
    //   4. `command` itself is NOT templated — locked at save time.
    /// Binary to execute. Must match an entry in `Workflow.exec_allowlist`
    /// exactly (no glob, no regex). NOT templated — locked at save time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_command: Option<String>,

    /// Arguments passed verbatim to the binary. Each entry is one argv
    /// element. Templates `{{steps.X}}` are rendered, but the result
    /// becomes a literal argument — no shell metachar interpretation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exec_args: Vec<String>,

    /// Per-step timeout in seconds. Defaults to 300s (5 min) if unset.
    /// Held to the validation ceiling (1800s unless the owner raised it, at most
    /// 14400s) at validate time and again at run time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_timeout_secs: Option<u32>,

    /// 0.8.2 — Optional setup command that runs IMMEDIATELY BEFORE the
    /// main `exec_command`. Designed for the worktree-dependency-install
    /// pattern: `composer install` / `pnpm install` / etc., so the main
    /// command (e.g. `make test`) has the artifacts it needs even though
    /// the worktree starts with only git-tracked files (no `vendor/`,
    /// no `node_modules/`, no `target/`).
    ///
    /// Same allowlist + char-validation + timeout rules as `exec_command`.
    /// Templates `{{steps.X}}` resolve normally. If the setup fails
    /// (non-zero exit), the step fails IMMEDIATELY without running the
    /// main command — the user sees the setup's stderr.
    ///
    /// When `None`, the executor skips straight to `exec_command` (no
    /// extra subprocess overhead). Backward-compatible default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_setup_command: Option<String>,
    /// Argv for `exec_setup_command`. Same literal-argv semantics as
    /// `exec_args` (no shell, no metachar interpretation). Use
    /// `[\"-c\", \"<oneliner>\"]` if you need to wrap a shell line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exec_setup_args: Vec<String>,
    /// 0.8.8 — Optional data piped to the MAIN command's **stdin**.
    /// Templated like `exec_args` (`{{steps.X.data_json}}` etc.) and
    /// rendered to a literal string, but unlike argv it is NOT subject to
    /// the OS `ARG_MAX` ceiling (~128 KB on Linux) — so a large reshaped
    /// payload (e.g. an enriched Jira backlog) can be fed to a `jq` /
    /// reshape / node script without exploding the argument list. When
    /// `None`, stdin stays `/dev/null` (backward-compatible). Applies to
    /// the main `exec_command` only, not `exec_setup_command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exec_stdin: Option<String>,
    /// KT-918 — repository files the main command runs (the entry script and
    /// the modules it loads), relative to the repository of the workflow's
    /// home project. Each carries the approved content hash; the step runs a
    /// verified copy and fails before running when a file no longer matches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exec_script_files: Vec<ExecScriptFile>,
    /// KT-1017 — a human confirmed that the programs of this step that the
    /// classifier does not model treat their arguments as plain data, so
    /// templated values may reach them. Never set by an agent's save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exec_unmodelled_args_approved: Option<bool>,
    /// KT-1017 — an agent last wrote this step's command lines: any value
    /// they carry needs a human's approval. Set by the server on save, never
    /// read from the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exec_agent_written: Option<bool>,
    /// KT-1492 — the approval above came from a trust level, not from a human:
    /// the step runs under the level's OS sandbox, and lowering the level
    /// withdraws the approval. Set by the server only. It is (de)serialized
    /// because it is stored with the step and sealed in exports, so every
    /// route that takes a step from outside (create, update, import, bundle)
    /// overwrites it from the stored workflow; a request body never decides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exec_approved_by_trust: Option<bool>,
    /// KT-1017 — which of the step's lines an agent last wrote: `main`,
    /// `setup`, `stdin`, `source:<alias>`. Set by the server on save; a human
    /// edit re-attributes only the line it changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub exec_agent_lines: Vec<String>,

    // ─── JsonData fields (0.7+ — déterministe data source) ───────────────
    // Only meaningful when `step_type == JsonData`. Zéro token, zéro
    // réseau. Le runner sérialise `json_data_payload` dans une envelope
    // Structured et la passe au step suivant. Cas d'usage : alimenter un
    // BatchQuickPrompt sans API derrière. Voir json_data_step.rs.
    /// Payload JSON émis par le step. Validé au save (parse JSON valide,
    /// taille raisonnable). Aucun templating au runtime — la valeur est
    /// retournée telle quelle, ce qui permet à un downstream batch de la
    /// consommer via `{{steps.<name>.data}}` exactement comme une réponse
    /// API. Si tu as besoin de `{{var}}` dans le payload, mets ça dans
    /// un Agent step ou un ApiCall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_data_payload: Option<serde_json::Value>,

    // ─── Data pipeline fields (0.10.0) ─────────────────────────────────
    /// Plusieurs Quick APIs indépendantes exécutées comme une seule source
    /// logique. Les réponses extraites restent intactes sous leur alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collect_api_data: Option<CollectApiDataConfig>,

    /// Recette déclarative et déterministe appliquée à une valeur JSON typée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform_data: Option<TransformDataConfig>,

    // ─── PublishPageData fields (0.10.0 — Pages vivantes) ───────────────
    /// Configuration atomique du sink Page. Le step résout chaque
    /// `value_from` comme une valeur JSON typée depuis le contexte du run,
    /// puis publie toutes les écritures dans une seule transaction SQLite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_publish: Option<PublishPageDataConfig>,

    /// KT-1030 — for `StepType::TaskBoard`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_board: Option<TaskBoardConfig>,

    /// KT-1367 — for `StepType::Decide`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub decide: Option<DecideConfig>,

    /// 2026-06-11 (Phase 1) — for `StepType::SubWorkflow`: the id of the
    /// workflow to run as a nested child. Required for that step type
    /// (enforced at save). `None` for every other step type. Mirrors the
    /// `batch_quick_prompt_id` / `quick_api_id` "reference another entity by
    /// id" pattern, keeping `StepType` a bare tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_workflow_id: Option<String>,

    /// 2026-06-12 (Phase 3b MVP) — for `StepType::SubWorkflow`: when set, the
    /// child workflow is executed ONCE PER ITEM of the JSON array stored in
    /// this workspace-relative file (e.g. `.kronn/tasks.json`, written by a
    /// triage step). Sequential fan-out in the SHARED parent worktree: before
    /// each child run the engine writes the item to `.kronn/current_task.json`
    /// so the child's prompts read ONLY their slice (scoped context = fewer
    /// tokens + more deterministic). `None` = single child run (Phase 1/2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_workflow_foreach_file: Option<String>,

    /// For `SubWorkflow` and `TriggerWorkflow`: child launch variable name →
    /// template rendered in this run. The child's snapshot is prepared from
    /// these values like a manual launch's.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    #[ts(type = "Record<string, string>")]
    pub sub_workflow_variables: std::collections::HashMap<String, String>,

    /// 2026-06-13 — "Multi-agent review" advanced option on an Agent step.
    /// When set, the step runs its own agent normally, THEN opens a shared
    /// Kronn discussion and invites a SECOND agent (a different model family,
    /// e.g. Codex reviewing Claude's plan) to debate the output until they
    /// reach agreement — instead of a successive `Goto` re-run loop that
    /// re-reads everything from scratch each round. Cheaper (the reviewer
    /// reads the artifact once, then only the conversation delta) and a real
    /// back-and-forth rather than a file relay. `None` = plain Agent step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_agent_review: Option<MultiAgentReviewConfig>,

    /// KT-793 — Agent steps only: a template rendering to a discussion id. The
    /// step's agent joins that room as its principal without an invite token,
    /// on every launch and every resume of the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    /// Absolute local repository paths made readable, never writable, by this
    /// Agent step. Supported by Claude Code and Codex only; empty preserves
    /// the existing launch policy. Paths are validated again before launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_repos: Vec<String>,
    /// KT-909 — `DelegateSubtasks` steps only. The step's `agent` and
    /// `agent_settings` are the reviewer's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delegate_subtasks: Option<DelegateSubtasksConfig>,
}

impl WorkflowStep {
    /// The steps a Gate offers on "Request Changes", default first: the
    /// `gate_request_changes_targets` list, or the single legacy
    /// `gate_request_changes_target` as a one-element list, or nothing.
    pub fn gate_request_changes_choices(&self) -> Vec<String> {
        if !self.gate_request_changes_targets.is_empty() {
            return self.gate_request_changes_targets.clone();
        }
        self.gate_request_changes_target
            .iter()
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .collect()
    }
}

crate::debug_without_secrets!(WorkflowStep { id, name, step_type, description, agent, prompt_template, mode, output_format, mcp_config_ids, agent_settings, on_result, on_timeout, stall_timeout_secs, max_duration_secs, retry, delay_after_secs, skill_ids, external_effect, shadows, shadow_merge, profile_ids, directive_ids, batch_quick_prompt_id, batch_items_from, batch_wait_for_completion, batch_max_items, batch_workspace_mode, batch_chain_prompt_ids, batch_concurrent_limit, quick_api_id, quick_prompt_id, quick_prompt_version, notify_config, api_plugin_slug, api_config_id, api_endpoint_path, api_method, api_path_params, api_query, api_body, api_extract, api_pagination, api_timeout_ms, api_max_retries, api_output_var, api_response, gate_message, gate_request_changes_target, gate_request_changes_targets, gate_notify_url, gate_checkpoint_before, gate_auto_approve_after_secs, exec_command, exec_args, exec_timeout_secs, exec_setup_command, exec_setup_args, exec_stdin, exec_script_files, exec_unmodelled_args_approved, exec_agent_written, exec_approved_by_trust, exec_agent_lines, json_data_payload, collect_api_data, transform_data, page_publish, task_board, decide, sub_workflow_id, sub_workflow_foreach_file, multi_agent_review, room_id, read_only_repos, delegate_subtasks; masked: api_headers, quick_prompt_variables, sub_workflow_variables });

/// KT-909 — what a `DelegateSubtasks` step delegates and how.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DelegateSubtasksConfig {
    /// Parent task reference or id; templated (`{{steps.guard.data.taskId}}`).
    pub parent_task: String,
    /// `worker:<key>` subtask tag → worker. The first tag found here wins.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(
        as = "Option<std::collections::BTreeMap<String, DelegateWorker>>",
        optional
    )]
    pub worker_map: std::collections::BTreeMap<String, DelegateWorker>,
    /// Worker for a subtask whose tags match no `worker_map` entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_worker: Option<DelegateWorker>,
    /// Executions in flight at once. Default 1, maximum 8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub concurrency: Option<u32>,
    /// Review rounds per subtask before it escalates. Maximum 10; unset uses
    /// Settings > Workers (default 5, or unlimited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_review_rounds: Option<u32>,
    /// Commands run on each approved candidate before it is integrated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<crate::models::ValidationSpec>>", optional)]
    pub validations: Vec<crate::models::ValidationSpec>,
    /// Integration branch; templated. Default: the branch checked out in the
    /// run's working directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_branch: Option<String>,
    /// Bound on the whole step. Default 6 h. Executions survive it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_secs: Option<u64>,
}

/// A native worker identity for delegated subtasks (CLI sessions excluded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DelegateWorker {
    pub agent: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tier: Option<ModelTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
}

/// Config for the "Multi-agent review" option on an Agent step (see
/// `WorkflowStep::multi_agent_review`). A discussion is created, the step's
/// own agent posts its output, the `reviewer_agent` is invited, and the two
/// debate (reusing the multi-agent orchestration core) until they converge
/// or `max_rounds` is hit.
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub struct MultiAgentReviewConfig {
    /// The second agent invited to challenge the step's output. Pick a
    /// DIFFERENT model family than the step's agent to avoid same-model blind
    /// spots (the whole point of a second pair of eyes).
    pub reviewer_agent: AgentType,
    /// Reasoning tier for the reviewer (None = the agent's default tier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_tier: Option<ModelTier>,
    /// The debate framing posted into the discussion to open the exchange,
    /// e.g. "Voici le plan émis par <initial>. <reviewer>, challenge sa
    /// pertinence ; vous devez parvenir à un accord global avant de continuer."
    pub debate_prompt: String,
    /// Max debate rounds before falling through with the best-so-far result
    /// (bounded so a never-converging debate can't hang the run). Default 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<u32>,
}

/// Extraction specification for an `ApiCall` step's JSON response.
/// Implements RFC 9535 JSONPath via the `serde_json_path` crate.
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub struct ExtractSpec {
    /// JSONPath expression, e.g. `$.issues[*].key` or `$.data.viewer.zones[0].zoneTag`.
    /// Evaluated against the full response (after pagination concat if enabled).
    pub path: String,

    /// Default value when the path resolves to nothing. Keeps workflows
    /// alive on empty results. Omit = `null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<serde_json::Value>,

    /// If true and the extraction returns `null` / empty array, the step
    /// emits the `NO_RESULTS` signal (status stays `Success`) so `on_result`
    /// conditions (Skip, Stop, Goto) can branch on "the API returned
    /// nothing". 2026-06-10: default flipped to **true** — a silent empty
    /// extraction was a recurring footgun (the step looked OK while
    /// downstream `{{steps.X.data}}` was empty). Existing rows that
    /// serialized `false` explicitly keep their behaviour (no migration);
    /// only specs that omit the field (new / AI-generated) get the safer
    /// default. Set `false` deliberately when an empty result is normal.
    #[serde(default = "default_true")]
    pub fail_on_empty: bool,
}

/// serde default for `ExtractSpec::fail_on_empty` (2026-06-10).
fn default_true() -> bool {
    true
}

/// Response decoding for `ApiCall` / `BatchApiCall`.
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
#[serde(tag = "type")]
pub enum ApiResponseMode {
    /// Parse the body as JSON (the behaviour when `api_response` is absent).
    Json,
    /// Return the body as `{content_type, size, base64, data_uri}`. Only the
    /// declared media types are accepted, so the broker cannot proxy arbitrary
    /// files, and a body over the cap is refused rather than truncated.
    Binary {
        /// Exact types (`image/png`) or a family (`image/*`). Empty = `image/*`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        accept: Vec<String>,
        /// Largest accepted body in bytes. Default 256 KiB, at most 2 MiB.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<u64>,
    },
}

/// Pagination strategy for an `ApiCall` step. `Auto` covers the three most
/// common REST patterns; explicit variants let advanced users hardcode the
/// cursor/offset paths for non-standard APIs (Cloudflare GraphQL for ex.).
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
#[serde(tag = "type")]
pub enum PaginationSpec {
    /// No pagination — issue the request once and return the response.
    None,

    /// Auto-detect: inspects the response for `nextPageToken` (cursor),
    /// `startAt`+`total`+`maxResults` (offset), or `page`+`has_more` (page).
    /// Walks until exhausted or `max_pages` reached.
    Auto {
        /// Safety cap. Defaults to 50 when unset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pages: Option<u32>,
    },

    /// Classic offset pagination: `GET …?start_param=0&limit_param=100`,
    /// increments `start` by `limit` until `len(items) < limit` or
    /// `total_path` reports all consumed.
    Offset {
        start_param: String,
        limit_param: String,
        limit: u32,
        /// JSONPath to the total count in the response, e.g. `$.total`.
        total_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pages: Option<u32>,
    },

    /// Cursor-based: response exposes a next-cursor path that feeds back
    /// into `cursor_param` on the next call. Terminates when the path
    /// resolves to null/absent.
    Cursor {
        cursor_param: String,
        /// JSONPath to the next cursor value, e.g. `$.pageInfo.endCursor`.
        next_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pages: Option<u32>,
    },

    /// GitHub-style: the continuation signal is the `Link: <…>; rel="next"`
    /// RESPONSE HEADER, not a body field, and the body is typically a bare
    /// top-level array. Walks `rel="next"` until absent. `page_size_param` /
    /// `page_size` seed page 1 (e.g. `per_page=100`); later pages reuse the
    /// server's own next URL verbatim.
    LinkHeader {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_size_param: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_size: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pages: Option<u32>,
    },

    /// Page number: increment `page_param` from 1, stop when `has_more_path`
    /// is false or there are no more results.
    Page {
        page_param: String,
        page_size_param: String,
        page_size: u32,
        /// JSONPath to a boolean / truthy "has more" indicator.
        has_more_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_pages: Option<u32>,
    },
}

/// Configuration for a `StepType::Notify` webhook step. Rendered at run-time
/// (URL + body support template expressions like `{{previous_step.summary}}`).
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NotifyConfig {
    /// Target URL. Supports template variables.
    pub url: String,
    /// HTTP method — "POST" (default), "PUT", "GET". Only these three are
    /// accepted; anything else fails at execution time.
    #[serde(default = "default_notify_method")]
    pub method: String,
    /// Custom headers. Case-insensitive on the wire — we send them as given.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub headers: std::collections::HashMap<String, String>,
    /// Request body. Templated. Sent as-is — set `Content-Type: application/json`
    /// in `headers` if the body is JSON. Ignored for GET.
    #[serde(default)]
    pub body_template: String,
}

crate::debug_without_secrets!(NotifyConfig { url, method, body_template; masked: headers });

fn default_notify_method() -> String {
    "POST".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum StepMode {
    // 0.8.5 — `Normal` is the only variant today and is `Default` so
    // `WorkflowStep` can mark `mode` as `#[serde(default)]`. Required at
    // the type level for forward-compat (we plan a `Slash` variant for
    // /slash-command steps after 0.9.0) but optional in JSON for clients
    // that don't care (ApiCall, Exec, …).
    #[default]
    Normal,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum StepType {
    #[default]
    Agent,
    ApiCall,
    /// Fan out a Quick Prompt over a list of items (rendered from a previous
    /// step's output) — spawns N child discussions via the shared `create_batch_run`
    /// helper and optionally waits for all of them to finish before moving on.
    /// Phase 2 batch workflows (2026-04-10).
    BatchQuickPrompt,
    /// Direct webhook/HTTP call — zero agent tokens. Used as a finalizer
    /// (send completion notification, trigger downstream pipeline) or as
    /// a mechanical data step (create GitHub issue, post to Slack) without
    /// spawning an LLM. Shipped 0.3.5.
    Notify,
    /// 0.7.0 Phase 4 — human-in-the-loop pause. The run halts at this
    /// step with `RunStatus::WaitingApproval`; a human operator decides
    /// from the UI (`POST /api/workflows/runs/:id/decide`) whether the
    /// workflow continues, jumps to another step (request_changes), or
    /// stops. Zero tokens — no LLM is spawned for the gate itself.
    Gate,
    /// 0.7.0 Phase 5 — direct shell execution. Zero tokens, runs a
    /// pre-allowlisted binary in the workflow's workspace. Defence in
    /// depth: binary must be in `Workflow.exec_allowlist`, NEVER goes
    /// through `sh -c`, args are templated but passed as literal argv
    /// (no shell interpretation), workdir locked to the workspace,
    /// timeout-bounded. Typical use: `cargo test`, `npm run build`,
    /// `make deploy`.
    Exec,
    /// 0.6.0 — fan out an API call over a list of items, in parallel,
    /// **with zero LLM tokens**. The mechanical counterpart of
    /// `BatchQuickPrompt`: same fan-out semantics, but each child fires
    /// a templated HTTP request via the configured plugin instead of
    /// spawning an agent. Used by Feature Planner to bulk-create Jira
    /// tickets (one POST /issue per planned sub-task) without paying
    /// the per-ticket agent loop. Concurrency capped by
    /// `batch_concurrent_limit` (default 5) to avoid hammering the
    /// upstream API.
    BatchApiCall,
    /// 0.7+ — déterministe data source : émet un payload JSON littéral
    /// stocké dans le step (`json_data_payload`). Zéro token, zéro réseau.
    /// Cas d'usage : workflow batch sur une liste figée (ex: 10 hosts
    /// hardcodés alimentent un BatchQuickPrompt sans avoir à monter une
    /// API). Aussi utile comme fixture de dev — on construit le pipeline
    /// sur du JsonData puis on remplace par un `ApiCall` quand la vraie
    /// source est prête. Output toujours `Structured` : envelope
    /// `{data: payload, status: "OK", summary: "JSON data (N items)"}`.
    JsonData,
    /// 0.10.0 — exécute plusieurs Quick APIs indépendantes en parallèle et
    /// agrège leurs données extraites sous des aliases stables. Une source
    /// optionnelle en échec produit PARTIAL ; une source requise bloque le run.
    CollectApiData,
    /// 0.10.0 — transforme une valeur JSON sans agent ni shell. Une recette
    /// ordonnée construit un nouvel objet via JSONPath et des agrégations sûres.
    TransformData,
    /// 0.10.0 — publie une ou plusieurs valeurs JSON typées dans les
    /// datasets d'une Page vivante. Zéro token, zéro réseau et transaction
    /// atomique : aucune écriture partielle si un dataset est invalide.
    PublishPageData,
    /// 2026-06-11 (Phase 1) — run ANOTHER workflow as a nested child run.
    /// The target is `WorkflowStep.sub_workflow_id`. The child run executes
    /// with its OWN steps, Goto/loops and conditions (the engine is
    /// re-entrant), under a SHARED budget + bounded recursion depth + cycle
    /// detection. MVP constraints (spec `docs/design/recursive-subworkflows.md`):
    /// no `Gate` allowed inside a sub-workflow, no `SubWorkflow` in an
    /// `on_failure` rollback chain. The child's terminal status maps to this
    /// step's status (→ the parent's `on_result` can branch on it), and its
    /// run id is recorded on the `StepResult.child_run_id` for drill-down.
    SubWorkflow,
    /// Launch another workflow (`sub_workflow_id`) as an independent run and
    /// continue at once. The child is created like a manual launch (variables
    /// from `sub_workflow_variables`, its own concurrency limit) and records
    /// this run as `triggered_by_run_id`; cycles between workflows are allowed.
    TriggerWorkflow,
    /// KT-909 — run a parent task's subtasks as task executions without an
    /// orchestrator agent: launch, wait mechanically, and call the step's
    /// agent once per delivery, only to review it. Config: `delegate_subtasks`.
    DelegateSubtasks,
    /// KT-1030 — read or change the planning tasks that share one tag, as a
    /// board (to do / in progress / done) with an order Kronn stores. Zero
    /// tokens, no network: config in `WorkflowStep.task_board`.
    TaskBoard,
    /// KT-1367 — asks the configured decision model typed questions about a
    /// templated state and branches on the answers through `on_result`. Zero
    /// agent tokens; local (Ollama) only for now. Config in
    /// `WorkflowStep.decide`.
    Decide,
}

impl StepType {
    /// Every step type, in the order authors are shown them. The one list the
    /// authoring surfaces render (`workflow_step_schema`, the workflow guide,
    /// the MCP greeting): a variant added to the enum fails `name` to compile
    /// until it is named, and a test fails until it is listed here.
    pub const ALL: [StepType; 16] = [
        StepType::Agent,
        StepType::ApiCall,
        StepType::BatchApiCall,
        StepType::BatchQuickPrompt,
        StepType::Exec,
        StepType::Gate,
        StepType::Notify,
        StepType::JsonData,
        StepType::CollectApiData,
        StepType::TransformData,
        StepType::PublishPageData,
        StepType::SubWorkflow,
        StepType::TriggerWorkflow,
        StepType::DelegateSubtasks,
        StepType::TaskBoard,
        StepType::Decide,
    ];

    /// The tag a step's `step_type` carries (`{"type": "<name>"}`).
    pub fn name(&self) -> &'static str {
        match self {
            StepType::Agent => "Agent",
            StepType::ApiCall => "ApiCall",
            StepType::BatchQuickPrompt => "BatchQuickPrompt",
            StepType::Notify => "Notify",
            StepType::Gate => "Gate",
            StepType::Exec => "Exec",
            StepType::BatchApiCall => "BatchApiCall",
            StepType::JsonData => "JsonData",
            StepType::CollectApiData => "CollectApiData",
            StepType::TransformData => "TransformData",
            StepType::PublishPageData => "PublishPageData",
            StepType::SubWorkflow => "SubWorkflow",
            StepType::TriggerWorkflow => "TriggerWorkflow",
            StepType::DelegateSubtasks => "DelegateSubtasks",
            StepType::TaskBoard => "TaskBoard",
            StepType::Decide => "Decide",
        }
    }

    /// The step kind as the French interface names it (`wiz.stepType*` in fr.ts),
    /// for the server's messages about a step.
    pub fn interface_term(&self) -> &'static str {
        match self {
            StepType::Agent => "Agent (IA)",
            StepType::ApiCall => "API",
            StepType::BatchQuickPrompt => "Quick Prompt en lot",
            StepType::Notify => "Notification",
            StepType::Gate => "Validation humaine",
            StepType::Exec => "Exec",
            StepType::BatchApiCall => "API en lot",
            StepType::JsonData => "JSON",
            StepType::CollectApiData => "Collecter des données",
            StepType::TransformData => "Transformer les données",
            StepType::PublishPageData => "Mettre à jour un Artifact",
            StepType::SubWorkflow => "Sous-workflow",
            StepType::TriggerWorkflow => "Déclencher un workflow",
            StepType::DelegateSubtasks => "Déléguer les sous-tâches",
            StepType::TaskBoard => "Tableau de tâches",
            StepType::Decide => "Décision (IA)",
        }
    }

    /// The English wizard label for API diagnostics.
    pub fn interface_term_en(&self) -> &'static str {
        match self {
            StepType::Agent => "Agent (AI)",
            StepType::ApiCall => "API",
            StepType::BatchQuickPrompt => "Batch QP",
            StepType::Notify => "Notify",
            StepType::Gate => "Gate",
            StepType::Exec => "Exec",
            StepType::BatchApiCall => "Batch API",
            StepType::JsonData => "JSON",
            StepType::CollectApiData => "Collect data",
            StepType::TransformData => "Transform data",
            StepType::PublishPageData => "Update an Artifact",
            StepType::SubWorkflow => "Sub-workflow",
            StepType::TriggerWorkflow => "Trigger a workflow",
            StepType::DelegateSubtasks => "Delegate subtasks",
            StepType::TaskBoard => "Task board",
            StepType::Decide => "Decision (AI)",
        }
    }

    /// The names of [`StepType::ALL`].
    pub fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(StepType::name).collect()
    }
}

/// What a `TaskBoard` step does before returning the board's rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TaskBoardOperation {
    /// Only read the board.
    #[default]
    Read,
    /// Create a task (`title`, `description`, `tags`) at the top of "to do".
    Add,
    /// Done becomes to do (back on top), anything else becomes done (`task`).
    Toggle,
    /// Move `task` into `column` before `before` (a task id, or the column's
    /// end marker `__col_<column>__`).
    Move,
    /// Change the `title` and `description` of `task`.
    Edit,
    /// Create a discussion about `task` and link it, once per task. The
    /// discussion uses the step's `agent`.
    Discuss,
}

/// KT-1367 — what a `Decide` step asks its decision model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DecideConfig {
    /// What the model reads, templated like a prompt (`{{steps.x.output}}`).
    pub state: String,
    /// Asked in one call, 1 to 64.
    pub questions: Vec<DecideQuestion>,
    /// Below this confidence an answer is not trusted: the step emits
    /// `<id>_unsure` and `low_confidence` instead. `None` = the default of
    /// each question kind, measured in docs/research.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min_confidence: Option<f32>,
    /// KT-1697 — this step's own decision model. `None` = the configured
    /// Decision model (`model_tiers.ollama.decision`). Without `connection_id`
    /// it is a local Ollama model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// KT-1697 — the external API connection `model` comes from. Only an
    /// OpenRouter connection has a documented decision contract
    /// (`POST /api/v1/systemone`); a step on a connection that is gone or can no
    /// longer serve `model` is flagged by readiness and refused at run time,
    /// never swapped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connection_id: Option<String>,
}

/// One typed question. Its answer becomes the signal `<id>_<answer>`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DecideQuestion {
    /// Lowercase letters, digits and `_`; unique in the step.
    pub id: String,
    #[serde(default)]
    pub kind: DecideKind,
    pub instructions: String,
    /// `choice`: 2 to 26 options, id → what it means. `noul`: optional
    /// meanings of `true` and `false`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(optional, as = "Option<std::collections::BTreeMap<String, String>>")]
    pub options: std::collections::BTreeMap<String, String>,
    /// `score`: 2 to 10 levels, lowest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub levels: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum DecideKind {
    /// Yes or no: signal `<id>_yes` or `<id>_no`.
    #[default]
    Noul,
    /// One of the options: signal `<id>_<option>`.
    Choice,
    /// A level, numbered from 1: signal `<id>_<level>`.
    Score,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TaskBoardConfig {
    /// The tag every task of the board carries. A step never touches a task
    /// without it.
    pub tag: String,
    #[serde(default)]
    pub operation: TaskBoardOperation,
    /// Runtime templates, each read only by the operations that name it.
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub column: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Extra tags for `add`, comma separated.
    #[serde(default)]
    pub tags: String,
    /// Recently done tasks the board shows (default 15, at most 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub done_limit: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CollectApiDataConfig {
    #[serde(default)]
    pub sources: Vec<CollectApiDataSource>,
    /// Nombre maximal d'appels simultanés. Défaut 5, maximum 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrent_limit: Option<u32>,
}

#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CollectApiDataSource {
    /// Clé stable dans `data.sources`.
    pub alias: String,
    /// Quick API enregistrée à exécuter. Vide lorsque la source est une
    /// commande CLI déterministe (`quick_exec`).
    #[serde(default)]
    pub quick_api_id: String,
    /// Quick Exec enregistré. Vide pour les anciennes sources CLI inline.
    #[serde(default)]
    pub quick_exec_id: String,
    /// Commande CLI directe, sans shell, utile lorsque le plugin ne fournit
    /// pas de spec REST mais expose un client local (AWS CLI, Fastly CLI…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_exec: Option<CollectQuickExecSource>,
    /// Une erreur sur cette source fait échouer le step. Défaut : true.
    #[serde(default = "default_true")]
    pub required: bool,
    /// Variables locales injectées avant le rendu de cette Quick API. Les
    /// valeurs peuvent elles-mêmes référencer le contexte du workflow.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub variables: std::collections::HashMap<String, String>,
}

crate::debug_without_secrets!(CollectApiDataSource { alias, quick_api_id, quick_exec_id, quick_exec, required; masked: variables });

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CollectQuickExecSource {
    /// Nom nu du binaire. Il doit aussi figurer dans `exec_allowlist` du WF.
    pub command: String,
    /// Arguments littéraux, rendus séparément par le moteur de templates.
    #[serde(default)]
    pub args: Vec<String>,
    /// Timeout borné entre 1 et 1 800 secondes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u32>,
    /// Interprétation du stdout avant insertion dans `data.sources.<alias>`.
    #[serde(default)]
    pub output_format: CollectQuickExecOutputFormat,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum CollectQuickExecOutputFormat {
    #[default]
    Json,
    Text,
    Lines,
    Csv,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TransformDataConfig {
    /// Chemin typé du contexte, par exemple `steps.collect.data`.
    pub input_from: String,
    #[serde(default)]
    pub fields: Vec<TransformDataField>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TransformDataField {
    /// Chemin pointé dans le nouvel objet, par exemple `summary.requests`.
    pub target: String,
    /// JSONPath RFC 9535 relatif à `input_from`, par exemple
    /// `$.sources.adobe.total` ou `$.items[*].count`.
    pub source: String,
    #[serde(default)]
    pub operation: TransformDataOperation,
    /// Valeur utilisée lorsque le JSONPath ne retourne rien.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<serde_json::Value>,
    /// Conversion explicite appliquée après sélection/agrégation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_type: Option<TransformDataValueType>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TransformDataOperation {
    #[default]
    Copy,
    Count,
    Sum,
    Average,
    Min,
    Max,
    First,
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TransformDataValueType {
    String,
    Number,
    Boolean,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PublishPageDataConfig {
    /// Id ou slug stable de la Page. Peut être un template runtime.
    pub page_id: String,
    #[serde(default)]
    pub writes: Vec<PublishPageDataWrite>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PublishPageDataWrite {
    pub dataset: String,
    pub operation: LivePageWriteOperation,
    /// Chemin typé du contexte, avec ou sans doubles accolades.
    /// Exemple : `steps.fetch_metrics.data.series`. Absent pour `clear` ;
    /// la validation l'exige pour les autres opérations.
    #[serde(default)]
    pub value_from: String,
    /// Date RFC3339 optionnelle, template runtime autorisé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// Clé d'idempotence optionnelle. En append, Kronn utilise par défaut
    /// `<run_id>:<write_index>` afin qu'une reprise ne duplique pas les points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_field: Option<String>,
}

/// KT-1998 — the `model` of saved agent settings (a Quick Prompt, a workflow
/// step) through the shared rule `models::setup::check_optional_model`.
pub fn check_agent_settings_model(settings: Option<&AgentSettings>) -> Result<(), String> {
    crate::models::setup::check_optional_model(settings.and_then(|s| s.model.as_deref()))
        .map_err(|error| format!("agent_settings.model: {error}"))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentSettings {
    /// Explicit model override (expert mode). Takes priority over tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Abstract tier selection. Resolved to a concrete --model flag per agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<ModelTier>,
    /// Which named external HTTP connection this step talks to.
    ///
    /// `AgentType::Custom` is shared by every non-legacy OpenAI-compatible
    /// connection, so the agent type alone cannot say WHICH one — two
    /// OpenRouter accounts, or an OpenRouter and a self-hosted LiteLLM, are
    /// indistinguishable without it. Discussions, Quick Prompts, Compare and
    /// orchestration all carry this identity already; steps did not, so a step
    /// pointed at a named connection failed every run with "the selected
    /// external API connection is unavailable" — advice the step author had no
    /// way to act on, since there was no selector to re-pick from.
    ///
    /// `None` for every other agent type, which resolve from their own config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// KT-908 — the tools this Agent step declares. `None` keeps today's
    /// launch exactly; a declaration replaces the catalogue, the MCP servers
    /// and the CLI's skill listing with what it names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tools: Option<StepTools>,
    /// KT-1693 — this step's own fallback, for the mode the step runs in (its
    /// tier: eco, standard or advanced). `None`: the row of the agent applies;
    /// `Some(empty)`: no fallback for this step; links: they replace the row,
    /// then the rows of the fallbacks go on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback: Option<Vec<AgentFallback>>,
    /// The step drives the owner's own browser: logged-in sessions, real
    /// network, real console. Only a human sets it, it needs the Full trust
    /// level when the step runs, and it is not available under Docker (the
    /// browser lives on the host). Each agent satisfies it through its own
    /// adapter: Claude Code through the Claude in Chrome extension
    /// (`claude --chrome`); an agent with no such adapter is refused at save.
    /// The extension is attached to one browser, so Kronn runs one such step
    /// at a time across every run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub owner_browser: Option<bool>,
    /// KT-2528 — below Full access, a Claude Code or Codex step may edit the
    /// files of its run's isolated worktree, inside the OS sandbox a discussion
    /// uses. Absent or false: the step only reads. With no isolated worktree, or
    /// on a host with no sandbox, it only reads too. Full access ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub edit_files: Option<bool>,
}

impl AgentSettings {
    /// Whether the step asked to edit its run's worktree below Full access.
    pub fn wants_to_edit_files(settings: Option<&Self>) -> bool {
        settings.and_then(|s| s.edit_files).unwrap_or(false)
    }

    /// Whether the step asked for the owner's browser.
    pub fn wants_owner_browser(settings: Option<&Self>) -> bool {
        settings.and_then(|s| s.owner_browser).unwrap_or(false)
    }

    /// Why `agent` cannot drive the owner's browser; `None` when an adapter
    /// provides it. Today only Claude Code does (Claude in Chrome): a browser
    /// MCP server (Chrome DevTools, Playwright) would open a browser of its
    /// own, not the owner's logged-in one.
    pub fn owner_browser_refusal(agent: &AgentType) -> Option<String> {
        (*agent != AgentType::ClaudeCode).then(|| {
            format!(
                "{agent:?} n’a aucun adaptateur pour le navigateur du propriétaire. Seul Claude Code peut utiliser Claude in Chrome."
            )
        })
    }
}

/// What a workflow Agent step may call (KT-908). Both lists empty = no tool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StepTools {
    /// Built-in Claude Code tools (`Read`, `Bash`, `Edit`…). Claude Code only.
    #[serde(default)]
    pub cli: Vec<String>,
    /// `kronn-internal` tools, loaded with their schemas at start; no other
    /// MCP server is mounted.
    #[serde(default)]
    pub kronn_internal: Vec<String>,
}

impl StepTools {
    /// Save-time rules for a step running on `agent`.
    pub fn validate(&self, agent: &crate::models::AgentType) -> Result<(), String> {
        use crate::models::AgentType;
        let native_acp = matches!(
            agent,
            AgentType::GeminiCli
                | AgentType::Kiro
                | AgentType::CopilotCli
                | AgentType::Vibe
                | AgentType::OpenCode
        );
        if !matches!(agent, AgentType::ClaudeCode | AgentType::Codex) && !native_acp {
            return Err(format!(
                "`agent_settings.tools` is supported for Claude Code, Codex and the ACP agents, not {agent:?}"
            ));
        }
        if !self.cli.is_empty() && *agent != AgentType::ClaudeCode {
            return Err(
                "`agent_settings.tools.cli` restricts Claude Code's built-in tools; other agents accept `kronn_internal` only"
                    .into(),
            );
        }
        let valid = |name: &String, lower: bool| {
            let mut chars = name.chars();
            chars.next().is_some_and(|c| {
                if lower {
                    c.is_ascii_lowercase()
                } else {
                    c.is_ascii_alphabetic()
                }
            }) && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
                && name.len() <= 64
        };
        if self.cli.len() > 64 || self.kronn_internal.len() > 64 {
            return Err("`agent_settings.tools` lists at most 64 tools of each kind".into());
        }
        if let Some(bad) = self.cli.iter().find(|name| !valid(name, false)) {
            return Err(format!(
                "`agent_settings.tools.cli`: invalid tool name `{bad}`"
            ));
        }
        if let Some(bad) = self.kronn_internal.iter().find(|name| !valid(name, true)) {
            return Err(format!(
                "`agent_settings.tools.kronn_internal`: invalid tool name `{bad}`"
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StepConditionRule {
    pub contains: String,
    pub action: ConditionAction,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum ConditionAction {
    Stop,
    /// Deliberate stop by a gate the workflow declares (« not mergeable
    /// yet », « ticket not in To Deploy »): the run ends `StoppedByGuard`,
    /// never `Failed`, even when the step itself failed (an Exec `exit 2`).
    /// The step output is the recorded reason; no `on_failure` rollback.
    Guard,
    Skip,
    /// Jump back (or forward) to `step_name`. Optional `max_iterations`
    /// scopes the loop: after the same Goto fires that many times,
    /// the runner falls through instead of jumping (run continues
    /// past the loop). Without `max_iterations` the workflow-level
    /// `loop_detection_max_revisits` guard remains the only safety
    /// net — fine for short loops, but per-loop scoping is cleaner
    /// when you have several independent loops in the same workflow.
    /// 0.7.0 Phase 6.
    Goto {
        step_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_iterations: Option<u32>,
    },
}

impl ConditionAction {
    /// The `StepResult.condition_result` label: `Stop`, `Guard`, `Skip`
    /// or `Goto:<step>`.
    pub fn result_label(&self) -> String {
        match self {
            ConditionAction::Stop => "Stop".to_string(),
            ConditionAction::Guard => "Guard".to_string(),
            ConditionAction::Skip => "Skip".to_string(),
            ConditionAction::Goto { step_name, .. } => format!("Goto:{step_name}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RetryConfig {
    pub max_retries: u32,
    #[serde(default = "default_backoff")]
    pub backoff: String,
}

fn default_backoff() -> String {
    "exponential".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type")]
pub enum WorkflowAction {
    CreatePr {
        title_template: String,
        body_template: String,
        branch_template: String,
    },
    CommentIssue {
        body_template: String,
    },
    UpdateTrackerStatus {
        status: String,
    },
    CreateIssue {
        title_template: String,
        body_template: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowSafety {
    #[serde(default)]
    pub sandbox: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_files: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lines: Option<u32>,
    #[serde(default)]
    pub require_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkspaceConfig {
    #[serde(default)]
    pub hooks: WorkspaceHooks,
    /// When true, a run gets its own git worktree and MUST NOT fall back to the
    /// main checkout if creation fails. Set on code-pushing presets
    /// (Ticket→PR, AutoDev…). Default false means the workflow intentionally
    /// runs in the project's main tree under the per-project exclusivity guard;
    /// this is the safe, low-overhead choice for read-only audit, fan-out and
    /// reporting workflows. Legacy configs that declare workspace hooks still
    /// request a worktree so those hooks do not silently stop running.
    #[serde(default)]
    pub require_isolation: bool,
    /// Declares that the workflow never writes the project's checkout (it
    /// reads it, or works through absolute paths / page data), so its
    /// non-isolated runs skip the per-project exclusivity lock.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub main_tree_read_only: bool,
    /// Commit a fresh run's worktree starts from (`origin/main`, a tag, a SHA)
    /// instead of the checkout's HEAD. A `<remote>/<branch>` value is fetched
    /// first and a failed fetch refuses the run. Setting it requests a worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkspaceHooks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_create: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_remove: Option<String>,
}

impl WorkspaceHooks {
    /// the project says how its worktrees are prepared; a workflow
    /// that knows better says so field by field. What the workflow declares
    /// wins; what it leaves out comes from the project. Same shape as a step
    /// overriding its Quick Prompt.
    pub fn inherit(project: &WorkspaceHooks, workflow: Option<&WorkspaceHooks>) -> WorkspaceHooks {
        let Some(workflow) = workflow else {
            return project.clone();
        };
        let pick = |own: &Option<String>, inherited: &Option<String>| {
            own.clone().or_else(|| inherited.clone())
        };
        WorkspaceHooks {
            after_create: pick(&workflow.after_create, &project.after_create),
            before_run: pick(&workflow.before_run, &project.before_run),
            after_run: pick(&workflow.after_run, &project.after_run),
            before_remove: pick(&workflow.before_remove, &project.before_remove),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == WorkspaceHooks::default()
    }
}

// ─── Workflow Runs ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowRun {
    pub id: String,
    pub workflow_id: String,
    /// The number of the revision it executes (KT-2522); `None` for a run older than the
    /// history, or once a person deleted that revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workflow_revision: Option<u32>,
    pub status: RunStatus,
    #[ts(type = "any")]
    pub trigger_context: Option<serde_json::Value>,
    pub step_results: Vec<StepResult>,
    pub tokens_used: u64,
    /// What the run's shadows spent, on top of `tokens_used` (KT-1957).
    #[serde(default)]
    pub shadow_tokens_used: u64,
    pub workspace_path: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Linear workflow run vs batch fan-out. Default "linear" for backward
    /// compatibility with existing runs created before Phase 1b.
    #[serde(default = "default_run_type")]
    pub run_type: String,
    /// For batch runs: target number of child discussions. 0 for linear runs.
    #[serde(default)]
    pub batch_total: u32,
    /// For batch runs: number of successfully-completed child discussions.
    #[serde(default)]
    pub batch_completed: u32,
    /// For batch runs: number of child discussions that ended with an error.
    #[serde(default)]
    pub batch_failed: u32,
    /// For batch runs: failed children that reached a terminal agent execution
    /// without persisting any Agent reply. This is a subset of
    /// `batch_failed`, kept separately so the UI never disguises silence as a
    /// normal agent error.
    #[serde(default)]
    pub batch_no_response: u32,
    /// For batch runs: display name shown in the sidebar group header.
    /// Example: "Cadrage to-Frame — 10 avr 14:00".
    #[serde(default)]
    pub batch_name: Option<String>,
    /// Link a child batch run back to the linear workflow run that spawned it
    /// via a `BatchQuickPrompt` step. `None` for top-level runs (both linear
    /// runs and manual batch runs triggered from the UI).
    #[serde(default)]
    pub parent_run_id: Option<String>,
    /// 0.7.0 Phase 6 — durable state map carried across iterations and
    /// resume cycles (Gate, restart). Agents write entries by emitting
    /// `---STATE:<key>=<value>---` blocks in their output (parsed
    /// alongside artifacts); steps read them via `{{state.<key>}}`.
    /// Used for retry counters, accumulated verdicts, and any other
    /// cross-iteration memory that doesn't belong in step outputs.
    /// Empty by default. Persisted as a JSON object on the run row.
    #[serde(default, skip_serializing_if = "::std::collections::HashMap::is_empty")]
    #[ts(type = "Record<string, string>")]
    pub state: ::std::collections::HashMap<String, String>,
    /// 0.7.0 — branches preserved by the runner during worktree cleanup
    /// because their HEAD held commits not on any known base ref. The UI
    /// surfaces them on the run detail page so the operator can recover
    /// the work even when the agent's push step failed (pre-push hook
    /// blocked, no auth, network down, …).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub produced_branches: Vec<ProducedBranch>,
    /// The workflow's `concurrency_key` as rendered for this run at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub concurrency_key: Option<String>,
    /// The run whose `TriggerWorkflow` step launched this one. Unlike
    /// `parent_run_id`, the two runs have independent lifecycles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triggered_by_run_id: Option<String>,
    /// KT-2088 — the finished run this one relaunches from its start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaunched_from_run_id: Option<String>,
    /// Derived when read, never stored: the last run that relaunched this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaunched_as_run_id: Option<String>,
    /// The project resolved at launch: the workflow's own, or the launcher's
    /// for a global workflow. Resume and worktree cleanup read it first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// KT-1100 — set once a top-level run succeeds; `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outcome: Option<WorkflowRunOutcome>,
    /// Provenance enrichment (DERIVED, not persisted). When this run is a
    /// sub-workflow child (`parent_run_id` set), these resolve the parent run's
    /// workflow id + name + tick time so the UI can render
    /// "↳ depuis <parent> · <date>" (clickable) without an extra round-trip.
    /// Populated ONLY by `list_runs` / `get_run` via a single batch JOIN;
    /// `None` on insert, on top-level runs, and when the parent was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_workflow_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_workflow_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_started_at: Option<DateTime<Utc>>,
}

/// One preserved branch on a workflow run. Mirrors `workspace::PreservedBranch`
/// but lives on the model side so it can serialize to JSON for storage and
/// type-export for the frontend.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProducedBranch {
    pub branch_name: String,
    pub head_sha: String,
    pub ahead: u32,
    /// True when the branch had an upstream tracking ref at cleanup time —
    /// i.e. the agent at least *tried* to push (and may have partially
    /// succeeded; check `ahead` for unpushed commits).
    pub pushed_upstream: bool,
}

fn default_run_type() -> String {
    "linear".to_string()
}

/// A run its deletion left in place, and why (KT-1197).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct KeptRun {
    pub run_id: String,
    pub reason: String,
}

/// What deleting runs did (KT-1197): their folders go with them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunDeletion {
    pub deleted: u32,
    pub kept: Vec<KeptRun>,
    /// Branches left in place because they hold commits no base has.
    pub kept_branches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum RunStatus {
    Pending,
    Running,
    Success,
    /// Terminal degraded success: at least one child completed successfully
    /// and at least one child failed. Used by batch fan-out runs so a useful
    /// partial result is never reported as a complete success.
    Partial,
    Failed,
    Cancelled,
    WaitingApproval,
    /// 0.7.0 — terminal state distinct from `Failed`: the run hit a
    /// `WorkflowGuards` limit (timeout, max LLM calls, loop detection) or
    /// an `on_result` Guard rule (a gate the workflow declares refused).
    /// UX surfaces this with a shield icon (orange, not red) so users
    /// can tell a self-protected stop from a real failure.
    StoppedByGuard,
    /// 0.8.11 — terminal state for a run that was in flight when the backend
    /// process died (crash, container restart, `kill -9`, dev-watcher reload).
    /// Reconciled at boot from a stuck `Running`/`Pending` row. Distinct from
    /// `Failed` (the workflow didn't error — the host went away) so it doesn't
    /// poison "last run succeeded" cron logic or read as a real failure.
    Interrupted,
    /// KT-811 — non-terminal: an Agent step was refused for a provider quota or
    /// session limit. The engine resumes it at that step after the announced
    /// reset; without a usable reset it stays parked until a manual resume.
    WaitingQuota,
    /// KT-2175 — a step's status only, never a run's: the step ended in
    /// error and one of its own `on_result` rules routed the run on (a Goto or
    /// a Skip it honoured), e.g. a script's `exit 3` for an empty queue. Not a
    /// failure anywhere; `condition_result` names the route.
    Routed,
}

impl RunStatus {
    /// Canonical terminal set — the states no ordinary write may leave.
    /// Exhaustive match on purpose: adding a variant breaks compilation here,
    /// so a future status can't silently escape the state-machine guards.
    pub fn is_terminal(&self) -> bool {
        match self {
            RunStatus::Success
            | RunStatus::Partial
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::StoppedByGuard
            | RunStatus::Interrupted
            | RunStatus::Routed => true,
            RunStatus::Pending
            | RunStatus::Running
            | RunStatus::WaitingApproval
            | RunStatus::WaitingQuota => false,
        }
    }
}

/// KT-811 — why a quota-refused step waits for a human instead of a timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum QuotaParkReason {
    /// The refusal named no reset time Kronn can trust.
    NoResetTime,
    /// Legacy: an older engine parked a reset past the wall-clock timeout.
    /// The wake sweep now schedules these from their reset.
    AfterDeadline,
    /// The provider kept refusing after several automatic wake-ups.
    TooManyAttempts,
    /// The automatic resume was refused by the resume preconditions.
    NotResumable,
}

/// KT-811 — a step refused for a provider quota, not an agent failure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QuotaWait {
    /// Identity of this wait: a park or a claim applies only to the wait it read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The reset instant the provider announced, when it could be parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<DateTime<Utc>>,
    /// When the engine resumes the step; `None` while parked or not waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_at: Option<DateTime<Utc>>,
    /// Consecutive quota refusals of this step, this one included.
    #[serde(default)]
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked: Option<QuotaParkReason>,
    /// Why an automatic resume was refused, when `parked` is `NotResumable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct NativeToolCallLog {
    /// Public Kronn-native tool name. Arguments and results are deliberately
    /// absent: workflow history must remain useful without persisting request
    /// payloads, API parameters, or anything that could contain a secret.
    pub name: String,
    pub ok: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowAgentProvenance {
    pub attempts: Vec<WorkflowAgentAttempt>,
    /// One-based attempt id whose output the step retained. Absent when no
    /// attempt produced a retained output, including preflight failures.
    pub selected_attempt: Option<u32>,
    /// KT-2124 — the configured attempts that did not serve the step, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<WorkflowAgentFallback>,
    /// KT-2479 — the runtime notices Kronn put before the agent's answer in the
    /// stored output, exactly: later steps read the output without them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_notices: Option<String>,
}

/// KT-2124 — one hop of a step off its configured agent. The notice used to
/// lead the step's output; it is metadata now, so downstream steps read the
/// agent's answer alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowAgentFallback {
    /// The agent the step was configured with (or the one that just failed).
    pub from_agent: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_model: Option<String>,
    /// The link that took over; `None` when nothing in the chain could.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to_agent: Option<AgentType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to_model: Option<String>,
    /// `rate_limit`, `quota_exhausted`, `outage`, `not_authenticated`, ...
    pub reason: String,
    /// When the provider said it is back, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub until: Option<DateTime<Utc>>,
    /// The configured agent was never launched: its cooldown was running.
    #[serde(default)]
    pub skipped: bool,
    /// The line the room and the run log carry for this hop.
    pub notice: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum WorkflowAgentAttemptRole {
    Initial,
    /// KT-2124 — the attempt that served the step after its configured agent
    /// could not.
    Fallback,
    Repair,
    Escalation,
    Review,
    Author,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowAgentAttempt {
    pub id: u32,
    pub role: WorkflowAgentAttemptRole,
    /// One-based outer Agent retry; repair/debate retain their parent's number.
    pub retry: u32,
    pub agent: AgentType,
    pub tier: ModelTier,
    pub connection_id: Option<String>,
    /// Model requested at preflight after resolving any connection or tier
    /// default, before a catalogue fallback is applied.
    pub requested_model: Option<String>,
    /// Model resolved at the actual launch boundary. Not provider observation.
    pub resolved_model: Option<String>,
    /// Non-blocking catalogue fallback applied before this attempt. Absent
    /// when the requested model was still available or catalogue state did not
    /// require a replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight_warning: Option<CatalogPreflightWarning>,
    /// Whether the transport applied that selection. None means unknown or no
    /// selection; native ACP can explicitly retain its default (false).
    pub model_applied: Option<bool>,
    /// Distinct model identifiers reported by structured runtime responses.
    /// Empty means unreported; never inferred from generated prose or config.
    pub observed_models: Vec<String>,
    pub format_fallback: bool,
    /// Resolved npx executable and package arguments when direct CLI launch failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub npx_fallback_command: Option<Vec<String>>,
    /// Last successful version probe for that command in the run's working directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub npx_fallback_version: Option<String>,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub succeeded: bool,
    /// Prompt tokens read from the provider's prompt cache, on top of the
    /// uncached input counted in `tokens_used`. `None` when not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_prompt_tokens: Option<u64>,
    /// Prompt tokens written to the provider's prompt cache. `None` when not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_prompt_tokens: Option<u64>,
    /// The CLI's own session id for this attempt, as the runtime reported it on
    /// its `init` line — the name of the transcript it wrote (KT-911). `null`
    /// for a runtime with no CLI session, or when it never got as far as
    /// reporting one.
    #[serde(default)]
    pub session_id: Option<String>,
    /// What this attempt cost in USD, computed like a discussion reply's cost
    /// (KT-894): the agent's own figure when it gives one, else the detailed
    /// counters at the rates of the model that served it. `null` is unknown,
    /// never free — `cost_unknown_reason` then says why.
    #[serde(default)]
    pub cost_usd: Option<f64>,
    /// Why `cost_usd` is `null`, or only a part of what a failed attempt spent.
    /// Absent when the whole cost is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_unknown_reason: Option<String>,
    /// Tokens the runtime reported, up to the failure for a failed attempt.
    /// `None`: nothing was reported, or the attempt predates this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tokens_used: Option<u64>,
}

impl WorkflowAgentAttempt {
    /// The model this attempt ran: what the runtime reported serving it, else
    /// the one resolved at launch, unless the transport refused to apply it.
    pub fn served_model(&self) -> Option<String> {
        if !self.observed_models.is_empty() {
            Some(self.observed_models.join(" / "))
        } else if self.model_applied == Some(false) {
            None
        } else {
            self.resolved_model.clone()
        }
    }
}

impl WorkflowAgentProvenance {
    /// Cache reads and writes summed over the attempts that reported them.
    pub fn prompt_cache_totals(&self) -> (Option<u64>, Option<u64>) {
        fn sum(values: impl Iterator<Item = Option<u64>>) -> Option<u64> {
            values.flatten().fold(None, |total: Option<u64>, value| {
                Some(total.unwrap_or(0).saturating_add(value))
            })
        }
        (
            sum(self.attempts.iter().map(|a| a.cached_prompt_tokens)),
            sum(self.attempts.iter().map(|a| a.cache_write_prompt_tokens)),
        )
    }
}

/// What kind of action an agent's tool call is, from a fixed table
/// (`agents::activity::category_of`). The only description of a call that
/// leaves the agent's run: its name, arguments and targets never do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum ActivityCategory {
    Read,
    Search,
    Edit,
    Execute,
    Web,
    Mcp,
    Kronn,
    Think,
    #[default]
    Other,
}

impl ActivityCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Search => "Search",
            Self::Edit => "Edit",
            Self::Execute => "Execute",
            Self::Web => "Web",
            Self::Mcp => "Mcp",
            Self::Kronn => "Kronn",
            Self::Think => "Think",
            Self::Other => "Other",
        }
    }
}

/// The latest tool call an agent started: its category and the count. A row
/// stored before 0.14.3 also held the tool's name and target; they are not
/// read back, so they are never served again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentActivity {
    #[serde(default)]
    pub category: ActivityCategory,
    pub at: DateTime<Utc>,
    /// Tool calls the launch has started so far, this one included.
    #[serde(default)]
    pub calls: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StepResult {
    pub step_name: String,
    pub status: RunStatus,
    pub output: String,
    /// `None` when an agent ran but its runtime reported no usage: a step
    /// that called a model was not free, so unknown must not read as zero.
    #[serde(default)]
    pub tokens_used: Option<u64>,
    pub duration_ms: u64,
    /// 0.8.2 — Wall-clock timestamp at which the step started executing.
    /// Optional for backward compatibility with runs written before this
    /// field existed (front-end falls back to the legacy `runStart + sum
    /// of prior durations` estimate when missing). The primary driver for
    /// adding this was the Gate step's `duration_ms`: it used to record
    /// only the executor render time (~0ms), so the time spent paused on
    /// WaitingApproval was invisible to the live-elapsed counter for the
    /// NEXT step (which then showed `now - runStart - 0ms` ≈ the full
    /// pause duration). With `started_at`, the resume handler can compute
    /// `duration_ms = now - started_at` on approval and surface the real
    /// pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    /// What happened after this step: null = continued normally, or the condition action triggered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition_result: Option<String>,
    /// For `output_format: Structured` steps only — did the agent actually
    /// produce the `---STEP_OUTPUT---` envelope (possibly after repair)?
    /// `Some(true)`  = envelope found, `.data/.summary/.status` populated.
    /// `Some(false)` = Structured requested but extraction failed even after
    ///                 repair, downstream `{{steps.X.data}}` won't resolve.
    /// `None`        = FreeText step, the concept does not apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope_detected: Option<bool>,
    /// Snapshot of the step's `step_type.type` at execution time
    /// (`"Agent" | "ApiCall" | "Notify" | "BatchQuickPrompt" | "Custom"`).
    /// Frozen on the run row so editing the workflow afterwards (changing
    /// the step type, swapping the agent, retargeting the API plugin)
    /// doesn't corrupt the historical record. `None` is tolerated for
    /// rows written before this field existed — the frontend falls back
    /// to "(legacy)" rather than crashing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_kind: Option<String>,
    /// Snapshot of `step.agent` for Agent / Custom steps. `None` for
    /// non-agent steps (ApiCall, Notify, Batch). Lets the run-detail UI
    /// say "Codex was used here" even after the workflow was edited to
    /// run with a different agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_agent: Option<AgentType>,
    /// 2026-06-13 — the model/tier actually RESOLVED for this Agent step at
    /// run time (e.g. "opus", "sonnet · reasoning", "haiku · economy"). Stamped
    /// from the step's tier + the user's model_tiers config, so the run-detail
    /// UI shows the real model on EVERY agent step — including the per-item
    /// fan-out routing (low→economy/high→reasoning), not just steps with an
    /// explicit tier in their definition. `None` for non-agent steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_model: Option<String>,
    /// Snapshot of the API plugin slug for ApiCall steps (`mcp-github`,
    /// `api-chartbeat`, …). `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_api_plugin_slug: Option<String>,
    /// Snapshot of the resolved endpoint path for ApiCall steps. Stored
    /// AFTER path-param substitution so reviewers see the actual URL
    /// path that was hit (`/repos/anthropics/anthropic-cookbook/issues`
    /// rather than the template `/repos/{owner}/{repo}/issues`). `None`
    /// for non-API steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_api_endpoint_path: Option<String>,
    /// 2026-06-10 (audit P1) — true when this result was produced by the
    /// `on_failure` compensation chain, NOT the nominal step sequence.
    /// Pre-fix, rollback results were appended to `step_results` with no
    /// marker: a green `alert-ops` right after a red `fetch-ticket` read
    /// as "the run continued past the failure". The UI renders these
    /// under a dedicated ROLLBACK section. `default` keeps legacy rows
    /// (and every nominal constructor) at `false`.
    #[serde(default)]
    pub is_rollback: bool,
    /// 2026-06-11 (Phase 1) — for a `SubWorkflow` step: the id of the child
    /// run it spawned, so the UI can drill from this step into the nested
    /// run tree (`GET /runs/:id/tree`). `None` for every other step type and
    /// for legacy rows. The inverse of `WorkflowRun.parent_run_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_run_id: Option<String>,
    /// Captured execution provenance. Older rows have no such information;
    /// reading them must never manufacture attempts from today's config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_provenance: Option<Box<WorkflowAgentProvenance>>,
    /// Bounded Kronn-native calls made by an HTTP Agent step (Ollama or
    /// LiteLLM). Only tool name + outcome are persisted; arguments/results
    /// stay in the provider round-trip and can never leak into run history.
    #[serde(default, skip_serializing_if = "is_empty_tool_call_log")]
    pub native_tool_calls: Box<[NativeToolCallLog]>,
    /// Prompt-cache reads of this step's agent attempts. `tokens_used` counts
    /// only uncached input and output, so this is additional. `None` when not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_prompt_tokens: Option<u64>,
    /// Prompt-cache writes of this step's agent attempts. `None` when not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_prompt_tokens: Option<u64>,
    /// Latest tool call of an Agent step while it runs. The terminal result
    /// replaces the in-flight row, so it survives only an interrupted step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<AgentActivity>,
    /// KT-811 — set when the provider refused the step for a quota or session
    /// limit, so the run reads "quota" rather than "failed".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_wait: Option<QuotaWait>,
    /// Why the run ends at this step for good: no `on_failure`, no quota wait,
    /// no recovery rule (a Security limit, a counter failure).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_stop: Option<String>,
    /// KT-1525 — UTF-8 bytes of `output`, stamped when the step completes. A
    /// heavy output slows every run, the run storage and the page it feeds;
    /// the run view grades it against the configured threshold. `None` on a
    /// run recorded before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_bytes: Option<u64>,
    /// True when retention or a storage limit removed part of this output.
    /// On the run-detail API, output is then empty. Do not parse the preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_truncated: Option<bool>,
    /// Masked, display-only text in place of a missing result in run detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_preview: Option<String>,
}

impl StepResult {
    /// What later steps read (KT-2479): the output without the notices Kronn
    /// recorded putting before it, only while it still starts with them.
    pub fn answer(&self) -> &str {
        self.agent_provenance
            .as_deref()
            .and_then(|provenance| provenance.output_notices.as_deref())
            .and_then(|prefix| self.output.strip_prefix(prefix))
            .unwrap_or(&self.output)
    }
}

/// The heaviest step output of a run: its size and its step's name.
pub fn heaviest_output(results: &[StepResult]) -> (u64, Option<String>) {
    results
        .iter()
        .map(|result| {
            (
                result.output_bytes.unwrap_or(result.output.len() as u64),
                result,
            )
        })
        .max_by_key(|(bytes, _)| *bytes)
        .map_or((0, None), |(bytes, result)| {
            (bytes, Some(result.step_name.clone()))
        })
}

const CAP_NOTE_SLACK: usize = 512;

/// KT-2142 — `output` cut to its first and last `max_bytes / 2` around a note
/// of what was left out, or `None` when it already fits. Char boundaries hold.
pub(crate) fn cap_step_output(output: &str, max_bytes: usize) -> Option<String> {
    // The note fits in the slack, so a capped output is never cut again.
    if max_bytes == 0 || output.len() <= max_bytes + CAP_NOTE_SLACK {
        return None;
    }
    let half = max_bytes / 2;
    let mut head_end = half.min(output.len());
    while head_end > 0 && !output.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = output.len().saturating_sub(half).max(head_end);
    while tail_start < output.len() && !output.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    Some(format!(
        "{}\n\n[... {} of {} bytes left out by Kronn: a stored step output keeps its first and last {} KiB (server.run_step_output_max_kib) ...]\n\n{}",
        &output[..head_end],
        tail_start - head_end,
        output.len(),
        half / 1024,
        &output[tail_start..]
    ))
}

/// Cap every output of `results` at `max_bytes`, stamping `output_bytes` first
/// so the run view keeps the real size. Returns how many were cut.
pub fn cap_step_outputs(results: &mut [StepResult], max_bytes: usize) -> usize {
    let mut cut = 0;
    for result in results.iter_mut() {
        if let Some(capped) = cap_step_output(&result.output, max_bytes) {
            result
                .output_bytes
                .get_or_insert(result.output.len() as u64);
            result.output_truncated = Some(true);
            result.output = capped;
            cut += 1;
        }
    }
    cut
}

fn is_empty_tool_call_log(value: &[NativeToolCallLog]) -> bool {
    value.is_empty()
}

// ─── Workflow API requests ────────────────────────────────────────────────

#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreateWorkflowRequest {
    pub name: String,
    pub project_id: Option<String>,
    pub trigger: WorkflowTrigger,
    pub steps: Vec<WorkflowStep>,
    #[serde(default)]
    pub actions: Vec<WorkflowAction>,
    #[serde(default)]
    pub safety: Option<WorkflowSafety>,
    #[serde(default)]
    pub workspace_config: Option<WorkspaceConfig>,
    #[serde(default)]
    pub concurrency_limit: Option<u32>,
    #[serde(default)]
    pub concurrency_key: Option<String>,
    #[serde(default)]
    pub guards: Option<WorkflowGuards>,
    #[serde(default)]
    #[ts(type = "Record<string, ArtifactSpec>")]
    pub artifacts: ::std::collections::HashMap<String, ArtifactSpec>,
    #[serde(default)]
    pub on_failure: Vec<WorkflowStep>,
    #[serde(default)]
    pub exec_allowlist: Vec<String>,
    #[serde(default)]
    pub variables: Vec<PromptVariable>,
    /// 0.8.5 — optional initial state. Default `true` for back-compat
    /// (every UI-driven create stays enabled by default). The MCP
    /// `workflow_create_draft` tool sets this to `false` so an
    /// agent-spawned workflow lands in the user's Workflows page in a
    /// disabled state, ready for review + manual enable. Avoids the
    /// "agent just created a cron workflow that fires unattended"
    /// failure mode while still letting agents accelerate the
    /// adoption of Kronn by drafting common patterns autonomously.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_scope: Option<WorkflowProjectScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retention: Option<WorkflowRetention>,
    #[serde(default, skip_serializing_if = "WorkflowRefs::is_empty")]
    #[ts(optional, as = "Option<WorkflowRefs>")]
    pub refs: WorkflowRefs,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct UpdateWorkflowRequest {
    pub name: Option<String>,
    #[serde(default, with = "super::optional_field")]
    #[ts(as = "_")]
    pub project_id: Option<Option<String>>,
    pub trigger: Option<WorkflowTrigger>,
    pub steps: Option<Vec<WorkflowStep>>,
    pub actions: Option<Vec<WorkflowAction>>,
    pub safety: Option<WorkflowSafety>,
    pub workspace_config: Option<WorkspaceConfig>,
    pub concurrency_limit: Option<u32>,
    /// `null` clears the key; omitted keeps it.
    #[serde(default, with = "super::optional_field")]
    #[ts(as = "_")]
    pub concurrency_key: Option<Option<String>>,
    pub guards: Option<WorkflowGuards>,
    /// Replace the artifact map entirely when present. To clear all
    /// declarations, send `Some({})`. Omit the field to leave existing
    /// declarations untouched.
    #[serde(default)]
    #[ts(type = "Record<string, ArtifactSpec> | null")]
    pub artifacts: Option<::std::collections::HashMap<String, ArtifactSpec>>,
    /// Replace the rollback chain entirely when present. To clear it,
    /// send `Some([])`. Omit to leave the existing chain untouched.
    #[serde(default)]
    pub on_failure: Option<Vec<WorkflowStep>>,
    /// Replace the Exec allowlist entirely when present. Send
    /// `Some([])` to disable Exec steps; omit to leave it untouched.
    #[serde(default)]
    pub exec_allowlist: Option<Vec<String>>,
    /// Replace launch-time variables entirely when present. `Some([])`
    /// to clear, omit to keep existing.
    #[serde(default)]
    pub variables: Option<Vec<PromptVariable>>,
    pub enabled: Option<bool>,
    /// Pin/unpin as favorite; omit to leave untouched.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// `null` makes the workflow single-project again; omitted keeps it.
    #[serde(default, with = "super::optional_field")]
    #[ts(optional, as = "_")]
    pub project_scope: Option<Option<WorkflowProjectScope>>,
    /// `null` returns to the global retention; omitted keeps it.
    #[serde(default, with = "super::optional_field")]
    #[ts(optional, as = "_")]
    pub retention: Option<Option<WorkflowRetention>>,
    /// Replaces every named ref when present; omitted keeps them.
    #[serde(default)]
    #[ts(optional)]
    pub refs: Option<WorkflowRefs>,
    /// The `updated_at` the caller read: a save that approves a step is refused
    /// (`changed_meanwhile`) when the workflow was saved since.
    #[serde(default)]
    #[ts(optional)]
    pub expected_updated_at: Option<DateTime<Utc>>,
    /// The revision this save puts back: set by the server, never by a request. An absent
    /// field then clears the stored one.
    #[serde(skip)]
    #[ts(skip)]
    pub restored_from: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowSummary {
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub trigger_type: String,
    pub step_count: u32,
    /// Number of steps missing required config (unwired API plugin/endpoint,
    /// batch QP ref, agent prompt, …). Lets the card flag a freshly
    /// AI-generated workflow that still needs wiring, without fetching its
    /// full step list. 0 = ready to run.
    pub misconfigured_step_count: u32,
    /// Exec command lines (main or setup) that interpolate a value into
    /// inline code: refused at run time until fixed (KT-1017).
    #[serde(default)]
    pub unsafe_step_count: u32,
    /// Every known refusal of a run, its sub-workflows and rollback chain
    /// included (KT-1138). 0 is not a promise that a run succeeds.
    #[serde(default)]
    #[ts(optional)]
    pub blocker_count: Option<u32>,
    /// The blockers only a human can lift (approvals of agent-written lines).
    #[serde(default)]
    #[ts(optional)]
    pub human_approval_count: Option<u32>,
    /// KT-2339 — the steps that run a disabled sub-workflow, chain included.
    #[serde(default)]
    #[ts(optional)]
    pub disabled_child_count: Option<u32>,
    pub enabled: bool,
    /// User-pinned / favorite — the list surfaces pinned workflows first.
    #[serde(default)]
    pub pinned: bool,
    pub last_run: Option<WorkflowRunSummary>,
    /// Poll history of a `Watch` trigger; absent for other triggers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub watch: Option<WatchStatus>,
    pub created_at: DateTime<Utc>,
}

/// One repository file an Exec step runs (KT-918): its repository-relative
/// path and the approved content hash. An empty hash is pinned to the current
/// content when the workflow is saved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExecScriptFile {
    pub path: String,
    #[serde(default)]
    pub sha256: String,
}

/// Where a declared file stands against its approved hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ExecScriptFileState {
    /// The file matches its approved hash.
    Approved,
    /// The file changed since approval: the step refuses to run.
    Changed,
    /// No hash yet: saving the workflow approves the current content.
    Pending,
    /// Missing, outside the repository or behind an escaping symlink.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExecScriptFileStatus {
    pub path: String,
    pub state: ExecScriptFileState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// `POST /api/workflows/exec-scripts/status`: the declared files of one step
/// checked against the home project's repository.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ExecScriptStatusRequest {
    #[serde(default)]
    #[ts(optional)]
    pub project_id: Option<String>,
    pub files: Vec<ExecScriptFile>,
}

/// An Exec command line that interpolates a template value into inline code
/// (`bash -c`, `python3 -c`…). It is refused at run time; `suggested_args`
/// is a provably equivalent rewrite, `manual_fix` says why there is none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnsafeExecStep {
    pub step_name: String,
    /// The step belongs to the `on_failure` chain.
    pub on_failure: bool,
    /// `main` (`exec_command`), `setup` (`exec_setup_command`) or `source`
    /// (an inline Quick Exec of a CollectApiData step).
    pub phase: String,
    /// The CollectApiData source alias when `phase` is `source`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_alias: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    /// The offending placeholder, e.g. `{{issue.title}}` (empty when malformed).
    pub placeholder: String,
    /// `inline_code_interpolation` or `malformed_placeholder`.
    pub reason: String,
    pub suggested_args: Option<Vec<String>>,
    pub manual_fix: Option<String>,
    /// An agent wrote the line: it waits for a human's approval.
    #[serde(default)]
    pub agent_written: bool,
    /// Names a line `POST /api/workflows/approve-lines` can approve as shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approval_hash: Option<String>,
}

/// What keeps a run from starting (KT-1138).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowBlockerKind {
    /// A saved rule the run checks again: missing command, allowlist, path.
    ValidationError,
    /// A required field of the step type is missing.
    MisconfiguredStep,
    /// An agent-written line or script waits for a human's approval.
    HumanApproval,
    /// A value reaches code or an option position: rewrite the step.
    UnsafeInterpolation,
    /// A sub-workflow or triggered workflow that does not exist.
    MissingChild,
    /// A sub-workflow that calls an ancestor, or nests too deep.
    ChildCycle,
    /// The diagnostic itself could not be computed.
    CollectionError,
}

/// One known refusal, with where it is and what lifts it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowBlocker {
    pub workflow_id: String,
    pub workflow_name: String,
    /// The step, or `None` for a workflow-level blocker.
    pub step: Option<String>,
    /// The step belongs to the `on_failure` (rollback) chain.
    pub on_failure: bool,
    pub kind: WorkflowBlockerKind,
    /// `main`, `setup`, `stdin`, `source` or `script` for an Exec line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phase: Option<String>,
    /// The alias of the inline CollectApiData source a `source` phase names
    /// (KT-2212 round 14), so a page matches a stale source to its findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_alias: Option<String>,
    /// The runtime validator's own reason code, e.g. `unmodelled_program`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    pub message: String,
    pub action: String,
    /// Only a human can lift it: an agent must report it, never work around it.
    pub human_only: bool,
    /// A saved Quick Exec a CollectApiData source runs (KT-1398): the human
    /// approves it there, so the page can approve it or open it directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quick_exec: Option<BlockedQuickExec>,
    /// KT-2339 — the disabled sub-workflow the step runs, so the page can
    /// name it and enable it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disabled_sub_workflow: Option<DisabledSubWorkflow>,
}

/// The saved Quick Exec behind a blocker, and the program it hands run values to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BlockedQuickExec {
    pub id: String,
    pub name: String,
    /// The CollectApiData source alias that runs it.
    pub source_alias: String,
    /// The program that receives run values, e.g. `aws`.
    pub program: String,
}

/// A sign that a workflow drifts from the authoring doctrine (KT-1216).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowWarningKind {
    /// The same script or inline code sits in several Exec steps.
    DuplicatedExecScript,
    /// An Exec runs `gh`/`curl` against a service that has a configured plugin.
    ExecBypassesPlugin,
    /// KT-2223 — a workflow runs this one as a SubWorkflow foreach from another
    /// project: its runs fail at that step.
    ForeachParentInOtherProject,
    /// KT-2482 — an `on_result` rule names a signal its step never emits.
    UnreachableSignal,
    /// KT-2483 — Bash 3.2 can misread a backtick in a nested heredoc.
    BashHeredocSubstitution,
    /// A route can reach a reader before its input is available.
    MissingStepData,
    /// A shadow runs on a model known unavailable: each run skips it.
    ShadowModelUnavailable,
}

/// An advisory finding: the workflow can still start, but it was built against
/// the doctrine served by `workflow_step_schema` (`authoring_doctrine`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowWarning {
    pub workflow_id: String,
    pub workflow_name: String,
    /// The steps that show it, in workflow order.
    pub steps: Vec<String>,
    pub kind: WorkflowWarningKind,
    pub message: String,
    pub action: String,
}

/// Whether a saved workflow can start, as far as Kronn can tell before a run
/// (KT-1138). Saving and enabling are separate facts, not proof of readiness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowReadiness {
    pub workflow_id: String,
    pub workflow_name: String,
    pub enabled: bool,
    /// No known blocker in the workflow, its sub-workflows and rollback
    /// chains. The run can still fail on what only a run reveals.
    pub ready: bool,
    pub blockers: Vec<WorkflowBlocker>,
    pub human_approval_count: u32,
    /// KT-2339 — the steps that run a disabled sub-workflow. A human enables
    /// it, which is no approval: `human_approval_count` leaves them out.
    #[serde(default)]
    #[ts(optional, as = "Option<u32>")]
    pub disabled_child_count: u32,
    /// Design drift (KT-1216): advisory, never a blocker, never part of `ready`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<WorkflowWarning>>")]
    pub warnings: Vec<WorkflowWarning>,
    /// The workflows checked: this one, then its sub-workflows.
    pub checked_workflow_ids: Vec<String>,
    /// One line for an agent or a human to read first.
    pub summary: String,
}

#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowRunSummary {
    pub id: String,
    pub status: RunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub tokens_used: u64,
    /// KT-1525 — bytes of the run's heaviest step output (0 when unknown) and
    /// that step's name, so the workflow card can warn without reading the
    /// run's payload. The UI grades it against the configured threshold.
    #[serde(default)]
    #[ts(optional)]
    pub heaviest_output_bytes: Option<u64>,
    #[serde(default)]
    #[ts(optional)]
    pub heaviest_output_step: Option<String>,
}

/// One run that is not finished (KT-1657): the board `workflow_active_runs`
/// and the UI's active-run indicators read. A run paused on a provider quota
/// is listed with its wake time, so it is never mistaken for a run that is
/// working, nor invisible while it still holds a concurrency slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ActiveRunSummary {
    pub run_id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub project_id: Option<String>,
    pub status: RunStatus,
    pub started_at: DateTime<Utc>,
    /// The sub-workflow's parent run; a child's wait is resumed through it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_run_id: Option<String>,
    /// The quota wait, for a `WaitingQuota` run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quota: Option<ActiveRunQuota>,
    /// The last sign of life the run records: the end of its latest finished
    /// step, else its start. A step in progress records nothing until it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_activity_at: Option<DateTime<Utc>>,
    /// The Gate a `WaitingApproval` run waits on: its waiting step's name. A
    /// decision taken from this row pins it (`gate_step`), so a later Gate is
    /// never decided in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub waiting_step: Option<String>,
    /// Which wait that is: the same Gate reached again is another one (KT-2774).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wait_id: Option<String>,
}

/// What a `WaitingQuota` run is parked on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ActiveRunQuota {
    /// The step that was refused.
    pub step_name: String,
    /// The agent the refused step runs on, when it is an Agent step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent: Option<AgentType>,
    /// When the engine resumes the run on its own; `None` while parked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wake_at: Option<DateTime<Utc>>,
    /// The reset the provider announced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reset_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parked: Option<QuotaParkReason>,
}

/// Compact summary of a batch workflow run, with its parent linear run
/// resolved to a human-friendly (workflow name + run sequence number) label.
/// Consumed by the discussion sidebar to render a clickable pastille on each
/// batch group ("↗ run #3 de Recap hebdo") so users can trace a batch back
/// to the workflow that spawned it.
#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct BatchRunSummary {
    pub run_id: String,
    pub batch_name: Option<String>,
    pub batch_total: u32,
    pub batch_completed: u32,
    pub batch_failed: u32,
    pub batch_no_response: u32,
    pub status: RunStatus,
    /// Id + name of the Quick Prompt that this batch fans out. Resolved from
    /// the batch run's virtual `qp:<id>` workflow_id prefix. Used by the
    /// sidebar as the batch folder label (instead of the first child disc's
    /// title, which is just one ticket id among N and misleads users).
    pub quick_prompt_id: Option<String>,
    pub quick_prompt_name: Option<String>,
    pub quick_prompt_icon: Option<String>,
    /// Parent linear workflow run id (None for top-level manual batches).
    pub parent_run_id: Option<String>,
    /// Name of the workflow that spawned this batch, resolved at query time.
    /// None when the parent run was deleted or this is a manual batch.
    pub parent_workflow_id: Option<String>,
    pub parent_workflow_name: Option<String>,
    /// 1-based position of the parent linear run among all runs of that
    /// workflow (ordered by started_at). None for manual batches.
    pub parent_run_sequence: Option<u32>,
    /// KT-2209 — whether a child's work is live: an agent, a dispatch or a
    /// resume job (a command) registered under one of its keys, as the batch
    /// delete checks. The sidebar offers « Stop the batch » while it is.
    #[serde(default)]
    pub live_work: bool,
}

// ─── Workflow suggestions ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowSuggestion {
    pub id: String,
    pub title: String,
    pub description: String,
    pub reason: String,
    pub required_mcps: Vec<String>,
    pub audience: String,
    pub complexity: String,
    pub trigger: WorkflowTrigger,
    pub steps: Vec<WorkflowStep>,
}

/// 0.7.0 UX pass — payload for `POST /api/workflows/import`.
/// `content` is the raw JSON of a `WorkflowExportEnvelope` (string
/// rather than nested object so the frontend can `JSON.parse` once
/// from the dropped file and pass it through). `project_id` is the
/// importer's project to attach the workflow to — `None` keeps it
/// unattached (the user picks a project later via the wizard).
#[derive(Clone, Debug, Deserialize, TS)]
#[ts(export)]
pub struct ImportWorkflowRequest {
    pub content: String,
    pub project_id: Option<String>,
    /// How each bundled skill in conflict is settled (KT-1446); a conflict
    /// without a choice gets a copy.
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<super::SkillImportChoice>>")]
    pub skill_choices: Vec<super::SkillImportChoice>,
    /// The local connection chosen for each missing one (KT-2203). A missing
    /// connection without a choice keeps the legacy rebind.
    #[serde(default)]
    #[ts(optional, as = "Option<Vec<super::ConnectionImportChoice>>")]
    pub connection_choices: Vec<super::ConnectionImportChoice>,
    /// KT-2206 — leaves the ids pasted in scripts and prompts as they are:
    /// a clone keeps calling the originals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub keep_pasted: Option<bool>,
    /// KT-2202 — the repository bundle this content was read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bundle_origin: Option<super::RepositoryBundleOrigin>,
    /// KT-2202 — rewrites the copy this Kronn already has of the workflow, known by
    /// the identity its export carries, under its id, instead of adding a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update_copy: Option<BundleCopyUpdate>,
    /// KT-1820 — with `update_copy`: the values already here stay without a choice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<super::DataImportChoice>>")]
    pub data_choices: Vec<super::DataImportChoice>,
    /// With `update_copy`: `existing_copy.seen` of the preview, so what is replaced is what was
    /// shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub update_seen: Option<String>,
}

/// How an update from a repository bundle treats its copy (KT-2202).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BundleCopyUpdate {
    /// Refused when the copy was changed in Kronn since, or comes from elsewhere.
    IfUnchanged,
    /// Replaces the copy all the same: the person confirmed.
    Overwrite,
}

/// The workflow or the Artifact of this Kronn an import is of (KT-2202).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportCopy {
    pub id: String,
    pub name: String,
    pub status: super::ProjectRepositoryResourceStatus,
    /// Updating it replaces something: the person confirms first.
    pub to_confirm: bool,
    /// Sent back to update it: void once it, or the one an import finds, is another.
    pub seen: String,
    /// Where the copy comes from when it is not where this export does: the path of a
    /// repository bundle, empty for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub other_origin: Option<String>,
    /// The export at this path is now of another one.
    pub other_identity: bool,
    /// The copies made beside it that changed here: an update replaces them too.
    pub changed_children: Vec<String>,
    /// What an import made beside it and the export no longer holds (#953).
    pub dropped: Vec<ImportDropped>,
}

/// What `POST /api/workflows/import` would do with the file's skills
/// (KT-1446), for the import dialog.
#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowImportPreview {
    pub skills: Vec<super::SkillImportDecision>,
    /// What the import does with each bundled directive and profile (KT-1843).
    #[serde(default)]
    pub bindings: Vec<super::BindingImportDecision>,
    /// Skills the steps name that neither this Kronn nor the file has.
    pub missing_skills: Vec<String>,
    /// The plugin and model connections the file names that this Kronn
    /// lacks, to bind to a local one (KT-2203).
    #[serde(default)]
    pub connections: Vec<super::ConnectionImportNeed>,
    /// KT-2206 — ids of bundled objects pasted in a step's text (a script,
    /// a prompt, a JsonData payload) that the import rewrites to the copies.
    #[serde(default)]
    pub pasted_ids_replaced: u32,
    /// KT-2202 — the copy of this workflow already here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub existing_copy: Option<ImportCopy>,
    /// KT-1820 — the data with values on both sides.
    #[serde(default)]
    pub data: Vec<super::ImportedData>,
    #[serde(default)]
    pub empty_data: Vec<super::EmptyImportedData>,
    /// KT-2523 — the `js/kronn/core.js` of a page is not the one of this Kronn: it is not kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub page_runtime_left_out: bool,
}

/// A copy its export no longer holds. An update disables it; only a person deletes it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportDropped {
    pub kind: super::ArtifactResourceKind,
    pub id: String,
    pub name: String,
}

/// 0.6.0 UX pass — optional payload for `POST /api/workflows/:id/trigger`.
/// `variables` carries user-entered values matching `Workflow.variables`
/// (manual launch). The keys become `{{var_name}}` in step prompts via
/// the run's `trigger_context`. Empty/missing body keeps the legacy
/// "trigger with no variables" flow working — back-compat for tracker
/// triggers that don't need variables.
#[derive(Deserialize, Default, TS)]
#[ts(export)]
pub struct TriggerWorkflowRequest {
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub variables: ::std::collections::HashMap<String, String>,
    /// Non-secret entries seeded into the run's `state` at creation, e.g. the
    /// ticket a run is about, so the run list can be filtered on them even if
    /// the run fails before any step writes its state.
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub state: ::std::collections::HashMap<String, String>,
    /// The project to run a multi-project workflow for (KT-851).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    /// This run's agent for some Agent steps, keyed by step id or name
    /// (KT-1025). Stored on the run; the workflow is never modified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub step_agents: Option<StepAgents>,
}

crate::debug_without_secrets!(TriggerWorkflowRequest { state, project_id, step_agents; masked: variables });

/// The agent one Agent step runs on for a single run (KT-1025). It replaces
/// the step's agent, model and effort; every other step setting is kept.
/// `None` for model or effort means the agent's default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct StepAgentOverride {
    pub agent: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reasoning_effort: Option<String>,
}

/// Step id or name → the agent it runs on for this run (KT-1025).
pub type StepAgents = ::std::collections::HashMap<String, StepAgentOverride>;

/// Self-contained envelope produced by `GET /api/workflows/:id/export`.
/// Designed to be saved to disk, mailed, attached to a Github issue, etc.
/// `version: 4` is the current shape (bundled custom skills, named refs);
/// older versions still import.
#[derive(Debug, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowExportEnvelope {
    /// Discriminator: always `"kronn.workflow"` for this envelope.
    pub kind: String,
    /// Schema version. Bumped on incompatible changes.
    pub version: u32,
    /// ISO-8601 timestamp of the export, for audit and human readability.
    pub exported_at: DateTime<Utc>,
    /// The workflow definition. `id`, `project_id`, `created_at`,
    /// `updated_at`, `enabled` are kept in the wire format (so a
    /// roundtrip is lossless to inspect) but DROPPED at import — the
    /// importer mints fresh values for those fields.
    pub workflow: Workflow,
    /// QPs referenced by Agent, BatchQuickPrompt or chained batch steps.
    /// Bundled so the importer doesn't need to fetch them separately.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_quick_prompts: Vec<super::QuickPrompt>,
    /// Quick APIs referenced directly or through CollectApiData sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_quick_apis: Vec<super::QuickApi>,
    /// Saved Quick Execs referenced by CollectApiData sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_quick_execs: Vec<super::QuickExec>,
    /// Page templates and dataset contracts targeted by PublishPageData steps.
    /// Retained production payloads and publication/run history are excluded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_pages: Vec<WorkflowExportPage>,
    /// #10 — sub-workflows referenced (transitively) by `SubWorkflow` steps,
    /// bundled so a clone/import recreates the whole parent+child graph in one
    /// atomic operation and remaps `sub_workflow_id` to the fresh child ids.
    /// Empty when the workflow has no SubWorkflow steps. Excludes the root.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_workflows: Vec<Workflow>,
    /// KT-1446 — custom skills the steps, bundled Quick Prompts and refs name.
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
    /// Fields whose literal secret was replaced before export (never the
    /// value). An importer shows them so nothing silently runs without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redacted_fields: Vec<crate::core::export_secrets::RedactedField>,
    /// KT-1843 — what the exported content names and the file does not hold;
    /// shown before the file leaves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::models::NotCarried>>")]
    pub not_carried: Vec<crate::models::NotCarried>,
    /// KT-2203 — the plugin each plugin config the steps name is for (config
    /// id → plugin id), so an importer can offer its own of the same plugin.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[ts(optional, as = "Option<std::collections::BTreeMap<String, String>>")]
    pub connection_plugins: std::collections::BTreeMap<String, String>,
    /// KT-2206 — what the steps cite by id outside the typed fields and the
    /// declared refs, one row per object, and the missing bound objects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::models::CitedObject>>")]
    pub cited: Vec<crate::models::CitedObject>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowExportPage {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub html: String,
    pub created_by_agent: Option<String>,
    pub datasets: Vec<WorkflowExportPageDataset>,
    /// The files beside the HTML. Omitted when empty: an export without them is as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::models::ArtifactBundleFile>>")]
    pub files: Vec<crate::models::ArtifactBundleFile>,
    /// It may play video and sound. Omitted when it may not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub media: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowExportPageDataset {
    pub name: String,
    pub kind: LivePageDatasetKind,
    #[ts(type = "any")]
    pub schema: Option<serde_json::Value>,
    pub max_points: u32,
    pub max_age_days: Option<u32>,
    /// KT-1820 — its values, only when the person who exported it asked for them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub has_current: bool,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    #[ts(type = "any")]
    pub current: serde_json::Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::models::ArtifactBundlePoint>>")]
    pub points: Vec<crate::models::ArtifactBundlePoint>,
}

#[derive(Deserialize, TS)]
#[ts(export)]
pub struct TestStepRequest {
    pub step: WorkflowStep,
    pub project_id: Option<String>,
    /// KT-2451 — the saved workflow the step belongs to: the test runs at its
    /// level. A step not saved yet runs at the instance's.
    #[serde(default)]
    pub workflow_id: Option<String>,
    /// Mock previous step output (raw text or structured JSON)
    #[serde(default)]
    pub mock_previous_output: Option<String>,
    /// Additional mock variables: {"issue.title": "...", "steps.collect.data": "..."}
    #[serde(default)]
    pub mock_variables: Option<std::collections::HashMap<String, String>>,
    /// The workflow's declared launch variables: a blank optional mock takes its
    /// `{{name ?? "text"}}` fallback, as the run does.
    #[serde(default)]
    pub variables: Vec<PromptVariable>,
    /// Dry run: agent describes what it would do without executing any write actions
    #[serde(default)]
    pub dry_run: bool,
}

crate::debug_without_secrets!(TestStepRequest { step, project_id, workflow_id, mock_previous_output, variables, dry_run; masked: mock_variables });

#[cfg(all(test, feature = "full-tests"))]
mod step_deserialization_tests {
    use super::*;

    #[test]
    fn workspace_config_require_isolation_defaults_false_for_legacy_rows() {
        // Back-compat: a workflow saved before the field existed has a
        // workspace_config with only `hooks`. It MUST deserialize with
        // require_isolation = false. The runner preserves the legacy hook
        // behavior by requesting a worktree, but may still fall back to the
        // main tree when creation fails.
        let legacy: WorkspaceConfig = serde_json::from_str(r#"{"hooks":{}}"#).unwrap();
        assert!(!legacy.require_isolation);

        // And the new field round-trips when present.
        let modern: WorkspaceConfig =
            serde_json::from_str(r#"{"hooks":{},"require_isolation":true}"#).unwrap();
        assert!(modern.require_isolation);
        assert!(
            !modern.main_tree_read_only,
            "writing the tree stays the default"
        );

        let read_only: WorkspaceConfig =
            serde_json::from_str(r#"{"hooks":{},"main_tree_read_only":true}"#).unwrap();
        assert!(read_only.main_tree_read_only);
        assert_eq!(
            serde_json::to_value(&legacy).unwrap(),
            serde_json::json!({"hooks": {}, "require_isolation": false}),
            "an unset flag is not serialized"
        );
        assert_eq!(legacy.base_ref, None, "no starting point by default");
        let based: WorkspaceConfig =
            serde_json::from_str(r#"{"hooks":{},"base_ref":"origin/main"}"#).unwrap();
        assert_eq!(based.base_ref.as_deref(), Some("origin/main"));
        assert_eq!(
            serde_json::to_value(&based).unwrap()["base_ref"],
            "origin/main"
        );
    }

    /// 0.8.5 dogfooding regression test — JIRA helper case.
    ///
    /// The wizard's ApiCall step card composed a payload with `step_type:
    /// "ApiCall"` + `api_*` fields but NO `agent` / `prompt_template` /
    /// `mode`. Pre-fix serde rejected with `missing field
    /// "prompt_template"` and axum returned 422 with the body as
    /// text/plain — the frontend swallowed the body and the user saw a
    /// bare "Server error (HTTP 422)" with no clue what was wrong. Now
    /// the LLM-only fields default and an ApiCall step can be a minimal
    /// JSON. The frontend api.ts also surfaces non-JSON error bodies,
    /// so future serde rejects are at least diagnosable.
    #[test]
    fn workflow_step_apicall_deserialises_without_llm_fields() {
        let json = r#"{
            "name": "fetch_issue",
            "step_type": { "type": "ApiCall" },
            "api_plugin_slug": "mcp-atlassian",
            "api_config_id": "cfg-1",
            "api_endpoint_path": "/rest/api/3/issue/EW-7247",
            "api_method": "GET"
        }"#;
        let step: WorkflowStep = serde_json::from_str(json)
            .expect("ApiCall step with no agent/prompt/mode must deserialise");
        assert_eq!(step.name, "fetch_issue");
        assert!(matches!(step.step_type, StepType::ApiCall));
        // Defaults kicked in for the LLM-only fields.
        assert_eq!(step.prompt_template, "");
        assert!(matches!(step.agent, crate::models::AgentType::ClaudeCode));
        assert!(matches!(step.mode, StepMode::Normal));
    }

    /// Agent steps still require an explicit prompt at runtime, but the
    /// JSON shape stays permissive at deserialisation — runtime
    /// validation lives in the workflow runner dispatch, not in serde.
    /// This test pins that a fully-populated Agent step round-trips.
    #[test]
    fn workflow_step_agent_roundtrips_with_explicit_fields() {
        let json = r#"{
            "name": "summarise",
            "step_type": { "type": "Agent" },
            "agent": "Codex",
            "prompt_template": "Résumez {{steps.fetch.data}}",
            "mode": { "type": "Normal" }
        }"#;
        let step: WorkflowStep = serde_json::from_str(json).expect("Agent step must deserialise");
        assert_eq!(step.prompt_template, "Résumez {{steps.fetch.data}}");
        assert!(matches!(step.agent, crate::models::AgentType::Codex));
    }
}

/// A command line to check for the step editor and the Quick Exec form.
#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct ExecLineCheckRequest {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// The step's `exec_stdin` template, when it has one.
    #[serde(default)]
    pub stdin: Option<String>,
    /// The step's setup line, which the same approval covers.
    #[serde(default)]
    pub setup_command: Option<String>,
    #[serde(default)]
    pub setup_args: Vec<String>,
    /// An agent last wrote these lines: any value needs the approval.
    #[serde(default)]
    pub agent_written: bool,
    /// The step's pinned scripts (`exec_script_files` paths): a script shape
    /// on one of them needs no approval.
    #[serde(default)]
    pub declared_scripts: Vec<String>,
    /// A saved Quick Exec's line (KT-2212): one an agent wrote waits for an
    /// activation whatever its arguments, so the form offers it.
    #[serde(default)]
    pub quick_exec: bool,
}

/// What the editors need to know about one command line.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct ExecLineCheck {
    /// The unmodelled program that receives a value from the run, when the
    /// line needs a human's approval to be saved (KT-1017).
    pub unmodelled_program: Option<String>,
    /// Every line the approval covers, as `phase: program` (`main: aws`,
    /// `setup: terraform`, `stdin: duckdb`); empty when none needs it.
    pub covered: Vec<String>,
}

/// KT-2270 — what a batch delete kept: a worktree, or a branch whose worktree went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BatchDeleteKeptKind {
    Worktree,
    Branch,
}

/// KT-2270 — why a batch delete kept an item, a code the interface words; `other`
/// is a text Kronn did not write (git's output, a failed check), quoted as received.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "code", rename_all = "snake_case")]
#[ts(export)]
pub enum BatchDeleteKeptReason {
    /// Discussions outside the batch work in this worktree too.
    SharedWorktree {
        discussions: Vec<String>,
    },
    /// Git no longer lists it as a worktree: it is never judged nor removed.
    UnregisteredWorktree,
    /// It is not one of the project's registered `.kronn/worktrees`.
    UnmanagedWorktree,
    /// It was written to during the delete.
    UnsavedWork,
    /// Its state cannot be read (a broken or reftable repository).
    UnreadableWorktree,
    /// It holds a nested repository Kronn never removes by hand.
    NestedRepository,
    /// Its removal stopped midway.
    PartlyRemoved,
    /// A commit on the branch is reachable from no other ref.
    UnmergedCommit {
        commit: String,
    },
    /// Another discussion, worktree row or active orchestration run names the branch.
    BranchInUse,
    /// The worktree was on this branch, not on the discussion's `expected` one.
    NotTheDiscussionBranch {
        expected: String,
    },
    /// The discussion names no branch of its own.
    NoOwnBranch,
    Other,
}

/// KT-2270 — one worktree or branch a batch delete kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct BatchDeleteKept {
    pub kind: BatchDeleteKeptKind,
    /// The worktree's path as its row named it (a worktree).
    pub path: Option<String>,
    /// The branch (a branch, when known).
    pub branch: Option<String>,
    pub reason: BatchDeleteKeptReason,
    /// The English sentence `kept_worktrees` or `kept_branches` carries, for
    /// agents and logs.
    pub detail: String,
}

impl BatchDeleteKept {
    pub fn worktree(path: String, reason: BatchDeleteKeptReason, detail: String) -> Self {
        Self {
            kind: BatchDeleteKeptKind::Worktree,
            path: Some(path),
            branch: None,
            reason,
            detail,
        }
    }

    pub fn branch(branch: Option<String>, reason: BatchDeleteKeptReason, detail: String) -> Self {
        Self {
            kind: BatchDeleteKeptKind::Branch,
            path: None,
            branch,
            reason,
            detail,
        }
    }

    pub fn shared_worktree(path: String, discussions: Vec<String>) -> Self {
        let detail = Self::shared_worktree_detail(&path, &discussions);
        Self::worktree(
            path,
            BatchDeleteKeptReason::SharedWorktree { discussions },
            detail,
        )
    }

    /// Why a delete keeps a worktree other discussions also name: one sentence
    /// for the delete of one discussion and the batch delete.
    pub fn shared_worktree_detail(path: &str, sharers: &[String]) -> String {
        format!(
            "worktree kept at {path}: it is also the worktree of discussion(s) {}",
            sharers.join(", ")
        )
    }
}

/// Who made a revision of a workflow (KT-2522).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WorkflowAuthorKind {
    Person,
    Agent,
    /// An imported file, or an update from a repository.
    Import,
    /// Kronn itself: a repair, an approval taken back.
    System,
    /// The definition as it was when its history began.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowAuthor {
    pub kind: WorkflowAuthorKind,
    pub name: Option<String>,
    /// The revision this save puts back.
    pub restored_from: Option<u32>,
}

impl WorkflowAuthor {
    pub fn new(kind: WorkflowAuthorKind, name: Option<&str>) -> Self {
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        Self {
            kind,
            name: name.map(str::to_string),
            restored_from: None,
        }
    }

    pub fn system(what: &str) -> Self {
        Self::new(WorkflowAuthorKind::System, Some(what))
    }

    pub fn import() -> Self {
        Self::new(WorkflowAuthorKind::Import, None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowRevisionSummary {
    pub id: String,
    pub revision: u32,
    pub author_kind: WorkflowAuthorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restored_from: Option<u32>,
    pub created_at: DateTime<Utc>,
    /// The files that differ from the revision kept before it; empty for the oldest one.
    pub changed: Vec<String>,
    /// Runs still kept that executed it.
    pub runs: u32,
}

/// One revision, its scripts and prompts as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowRevision {
    #[serde(flatten)]
    #[ts(flatten)]
    pub summary: WorkflowRevisionSummary,
    /// `workflow.json`, as an object: what an agent may see of it is checked field by field.
    #[ts(type = "Record<string, unknown>")]
    pub definition: serde_json::Value,
    /// Its other files by path, named by `{"file": path}` in the definition.
    pub contents: std::collections::BTreeMap<String, String>,
}
