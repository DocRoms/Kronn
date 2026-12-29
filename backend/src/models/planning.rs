use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{AgentType, MessageTargetKind, ModelTier, TaskExecutionStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanningTaskStatus {
    #[default]
    Idea,
    Todo,
    InProgress,
    Blocked,
    Done,
    Archived,
}

impl PlanningTaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idea => "idea",
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }
}

impl std::str::FromStr for PlanningTaskStatus {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "idea" => Ok(Self::Idea),
            "todo" => Ok(Self::Todo),
            "in_progress" => Ok(Self::InProgress),
            "blocked" => Ok(Self::Blocked),
            "done" => Ok(Self::Done),
            "archived" => Ok(Self::Archived),
            _ => anyhow::bail!("Unknown planning task status: {value}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanningTaskPriority {
    Critical,
    High,
    #[default]
    Normal,
    Low,
}

impl PlanningTaskPriority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Normal => "normal",
            Self::Low => "low",
        }
    }
}

impl std::str::FromStr for PlanningTaskPriority {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "critical" => Ok(Self::Critical),
            "high" => Ok(Self::High),
            "normal" => Ok(Self::Normal),
            "low" => Ok(Self::Low),
            _ => anyhow::bail!("Unknown planning task priority: {value}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanningPlacement {
    #[default]
    Active,
    Later,
}

impl PlanningPlacement {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Later => "later",
        }
    }
}

impl std::str::FromStr for PlanningPlacement {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "active" => Ok(Self::Active),
            "later" => Ok(Self::Later),
            _ => anyhow::bail!("Unknown planning placement: {value}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanningActorKind {
    #[default]
    Human,
    Agent,
    /// 0.11.0 (KT-317) — an autonomous Kronn backend transition (claim,
    /// integrate, reconcile). Distinct from `Agent` so a task change made by the
    /// orchestrator is attributable and cannot be spoofed by a chat message.
    Backend,
    /// 0.11.0 (KT-317) — a system/maintenance transition (boot reconcile).
    System,
}

impl PlanningActorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
            Self::Backend => "backend",
            Self::System => "system",
        }
    }
}

impl std::str::FromStr for PlanningActorKind {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "human" => Ok(Self::Human),
            "agent" => Ok(Self::Agent),
            "backend" => Ok(Self::Backend),
            "system" => Ok(Self::System),
            _ => anyhow::bail!("Unknown planning actor kind: {value}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS, Default)]
#[ts(export)]
pub struct PlanningActor {
    #[serde(default)]
    pub kind: PlanningActorKind,
    #[serde(default)]
    pub id: Option<String>,
    /// Durable joined-CLI source session. Two sessions of the same provider
    /// keep the same `id` but are never conflated in the audit trail.
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub source_message_id: Option<String>,
    /// Set by the bridge-token gate, whatever the body says: the session this
    /// actor names is a claim of the caller's and authorises nothing (KT-1954).
    #[serde(default, skip_serializing)]
    #[ts(skip)]
    pub token_declared: bool,
}

/// KT-154 — what an assignee does on the task. Optional on a manual assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanningAssigneeRole {
    Owner,
    Reviewer,
}

impl PlanningAssigneeRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Reviewer => "reviewer",
        }
    }
}

impl std::str::FromStr for PlanningAssigneeRole {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "owner" => Ok(Self::Owner),
            "reviewer" => Ok(Self::Reviewer),
            _ => anyhow::bail!("Unknown planning assignee role: {value}"),
        }
    }
}

/// KT-154 — where an assignee row comes from. `Manual` rows are stored and can
/// be removed; `Execution` rows are the worker of a live TaskExecution, derived
/// at read time and never stored (so they cannot outlive the execution).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PlanningAssigneeSource {
    Manual,
    Execution,
}

/// KT-154 — one agent on a task, identified with the typed KT-116 regime
/// (`kind` + `agent_type` + exact `cli_session_id`), never by provider alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningAssignee {
    pub kind: MessageTargetKind,
    pub agent_type: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    /// Exact joined CLI session (`discussion_sessions.id`) for a `cli` assignee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<i64>,
    /// Stable room ordinal of that session (`@codex-cli-2` → 2), so two CLIs of
    /// one provider read differently in the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_ordinal: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<PlanningAssigneeRole>,
    pub source: PlanningAssigneeSource,
    /// Model tier of an execution worker. Always `None` for a manual assignee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<ModelTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_status: Option<TaskExecutionStatus>,
}

/// KT-154 — the identity a caller assigns or removes. Same shape as the
/// persisted assignee minus the derived fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningAssigneeInput {
    pub kind: MessageTargetKind,
    pub agent_type: AgentType,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub cli_session_id: Option<i64>,
    #[serde(default)]
    pub role: Option<PlanningAssigneeRole>,
}

/// KT-154 — `assignee: None` means "the acting agent itself": the server
/// resolves the actor's exact joined CLI session and refuses when it cannot.
/// `role` applies to that self-assignment (default `owner`).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AssignPlanningTaskRequest {
    #[serde(default)]
    pub assignee: Option<PlanningAssigneeInput>,
    #[serde(default)]
    pub role: Option<PlanningAssigneeRole>,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnassignPlanningTaskRequest {
    #[serde(default)]
    pub assignee: Option<PlanningAssigneeInput>,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTaskSummary {
    pub id: String,
    pub reference: String,
    pub parent_id: Option<String>,
    pub parent_reference: Option<String>,
    pub parent_title: Option<String>,
    pub title: String,
    pub status: PlanningTaskStatus,
    pub priority: PlanningTaskPriority,
    pub rank: i64,
    pub completed_subtasks: u32,
    pub total_subtasks: u32,
    pub project_ids: Vec<String>,
    pub discussion_ids: Vec<String>,
    pub tags: Vec<String>,
    pub blocker_count: u32,
    /// KT-154 — manual assignees first (assignment order), then the worker of a
    /// live TaskExecution when it is not already assigned by hand.
    #[serde(default)]
    pub assignees: Vec<PlanningAssignee>,
    /// KT-1254 — unticked post-integration DoD items: the principal's live
    /// checks still owed on this task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_checks: Vec<PlanningLiveCheck>,
    /// KT-1519 — the delivery is integrated into a branch that is not the
    /// default branch: the task is not `done`, it awaits that branch's merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting_merge: Option<PlanningAwaitingMerge>,
    /// Favourite on the Tasks page (KT-1896). Not journalled: a pin is the
    /// reader's choice, not a change of the task.
    #[serde(default)]
    pub pinned: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl PlanningTaskSummary {
    /// KT-1519 — the task no longer holds its dependents back: it is done or
    /// archived, or integrated into a campaign branch (awaiting its merge) that
    /// the next task builds on. One rule for the plan, launch and campaign
    /// reads; the SQL twins exclude a blocker that is `in_progress` with an
    /// `awaiting_merge_branch` (the only state `awaiting_merge` is read in).
    pub fn satisfies_dependents(&self) -> bool {
        matches!(
            self.status,
            PlanningTaskStatus::Done | PlanningTaskStatus::Archived
        ) || self.awaiting_merge.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningDodItem {
    pub id: String,
    pub sentence: String,
    pub completed: bool,
    pub position: i64,
    /// KT-1254 — who proves the item and when. `Worker` (default) is covered by
    /// the delivery; `PostIntegration` is the principal's live check, made
    /// after integration, and never blocks approve.
    #[serde(default)]
    pub verification: PlanningDodVerification,
    /// KT-1254 / KT-1262 — the proof the item was ticked on: the principal's
    /// live evidence for a post-integration item, or what an integrating
    /// approve verified for a worker item. Cleared when the item is unticked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

/// KT-1254 — how a DoD item is verified.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum PlanningDodVerification {
    /// Proved by the worker's delivery, before integration.
    #[default]
    Worker,
    /// A principal live check after integration; approve integrates with it
    /// pending and the task closes once it is ticked with evidence.
    PostIntegration,
}

impl PlanningDodVerification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::PostIntegration => "post_integration",
        }
    }

    pub fn from_db(value: &str) -> Self {
        if value == "post_integration" {
            Self::PostIntegration
        } else {
            Self::Worker
        }
    }
}

/// KT-1519 — where an integrated task's change waits for the merge.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningAwaitingMerge {
    /// The non-default branch the delivery was integrated into.
    pub branch: String,
    /// The integrated commit; the task closes once the default branch holds it.
    pub sha: String,
}

/// KT-1254 — a pending principal live check, as the plan shows it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningLiveCheck {
    pub dod_id: String,
    pub sentence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTaskLink {
    pub id: String,
    pub label: String,
    pub url: String,
    pub position: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTaskEvent {
    pub id: String,
    pub action: String,
    pub actor_kind: PlanningActorKind,
    pub actor_id: Option<String>,
    pub actor_session_id: Option<String>,
    pub changes: serde_json::Value,
    pub source_message_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningWorkspaceSummary {
    pub id: String,
    pub disc_id: String,
    pub branch: String,
    pub state: String,
    pub ownership: String,
    pub session_agent_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTaskChange {
    pub task_id: String,
    pub task_reference: String,
    pub task_title: String,
    #[serde(flatten)]
    pub event: PlanningTaskEvent,
}

/// KT-2695 — the ticket a task has in its project's own tracker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTicket {
    /// The tracker's kind, as the project profile declares it.
    pub kind: String,
    /// `pending`, `linked`, `uncertain` (created or not: the answer was lost) or `failed`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTaskDetail {
    #[serde(flatten)]
    pub summary: PlanningTaskSummary,
    pub subtasks: Vec<PlanningTaskSummary>,
    pub description: String,
    pub blocked_reason: Option<String>,
    pub definition_of_done: Vec<PlanningDodItem>,
    pub links: Vec<PlanningTaskLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<PlanningTicket>,
    pub blockers: Vec<PlanningTaskSummary>,
    pub blocking: Vec<PlanningTaskSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<PlanningWorkspaceSummary>,
    pub events: Vec<PlanningTaskEvent>,
    /// KT-2210 — on an update's answer only: the board tags the update kept
    /// although its `tags` left them out (a task board's card keeps its tag
    /// until it is done or a human removes the tag).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_board_tags: Vec<String>,
}

/// KT-30 — minimal, read-only dependency reference for the plan projection.
/// Just enough to render a blocked task's active blockers (and, later, the
/// dependency neighbourhood) WITHOUT loading each blocker's full detail. Never
/// recursive: a blocker's own blockers are not expanded here.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningDependencySummary {
    pub id: String,
    pub reference: String,
    pub title: String,
    pub status: PlanningTaskStatus,
    pub project_ids: Vec<String>,
    pub discussion_ids: Vec<String>,
}

/// KT-30 — bucketed counts over the ACTIVE relations of a discussion plan,
/// under a strict precedence so every Active task lands in exactly one bucket:
/// `done` > `blocked` > `awaiting_merge` > `in_progress` > `ideas` > `ready`. The
/// six Active buckets sum to `DiscussionPlan::total_active`; `later` is the separate Later
/// count.
///
/// `ready` is exactly the `actionable` relations — a `Todo` with no active
/// blocker — so a UI "X ready" label never overcounts. A nascent `Idea` (not
/// yet started, not actionable) has its own `ideas` bucket rather than
/// inflating `ready`.
///
/// `awaiting_merge` (KT-1519) holds the open tasks whose change is integrated
/// into a feature branch that is not merged yet: finished work, but not `done`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningPlanStats {
    pub ready: u32,
    pub blocked: u32,
    pub in_progress: u32,
    pub awaiting_merge: u32,
    pub ideas: u32,
    pub done: u32,
    pub later: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningDiscussionRelation {
    pub placement: PlanningPlacement,
    pub is_primary: bool,
    pub position: i64,
    pub task: PlanningTaskSummary,
    /// KT-30 — this task's ACTIVE blockers (status not done/archived), loaded in
    /// one batched pass for the whole plan. Empty when nothing blocks it.
    pub active_blockers: Vec<PlanningDependencySummary>,
    /// KT-30 — ready to pick up: an ACTIVE relation whose task is `Todo` with no
    /// active blocker. A Later relation, or one that is done/blocked/in-progress
    /// (or a mere `Idea`), is never `actionable`. The API does NOT pre-select a
    /// "next" set — it delivers plan order + this flag; the UI takes the first N.
    pub actionable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionPlan {
    pub discussion_id: String,
    pub primary_objective: Option<PlanningTaskSummary>,
    pub active: Vec<PlanningDiscussionRelation>,
    pub later: Vec<PlanningDiscussionRelation>,
    /// Retained aliases (== `stats.done` / sum of the five Active buckets) so
    /// existing MCP/UI consumers keep working during the KT-30 split.
    pub completed_active: u32,
    pub total_active: u32,
    /// KT-30 — bucketed Active counts + the Later count.
    pub stats: PlanningPlanStats,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreatePlanningDodItem {
    #[serde(default)]
    pub id: Option<String>,
    pub sentence: String,
    #[serde(default)]
    pub completed: bool,
    /// KT-1254 — `None` keeps an existing item's mode (`Worker` for a new one).
    #[serde(default)]
    #[ts(optional)]
    pub verification: Option<PlanningDodVerification>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreatePlanningTaskLink {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CreatePlanningTaskRequest {
    pub title: String,
    /// Optional discussion to link atomically as an active plan item.
    #[serde(default)]
    pub discussion_id: Option<String>,
    /// Opaque caller-scoped retry key. The same key and content returns the
    /// existing task; reusing it for different content is a conflict.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub status: PlanningTaskStatus,
    #[serde(default)]
    pub priority: PlanningTaskPriority,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub project_ids: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub definition_of_done: Vec<CreatePlanningDodItem>,
    #[serde(default)]
    pub links: Vec<CreatePlanningTaskLink>,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdatePlanningTaskRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<PlanningTaskStatus>,
    #[serde(default)]
    pub priority: Option<PlanningTaskPriority>,
    #[serde(default, with = "super::optional_field")]
    #[ts(as = "_")]
    pub parent_id: Option<Option<String>>,
    #[serde(default, with = "super::optional_field")]
    #[ts(as = "_")]
    pub blocked_reason: Option<Option<String>>,
    #[serde(default)]
    pub rank: Option<i64>,
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
    /// Replaces every tag of the task.
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// Adds these tags and leaves the others as they are now (KT-799), so two
    /// writers never erase each other's. Not with `tags`.
    #[serde(default)]
    #[ts(optional)]
    pub add_tags: Option<Vec<String>>,
    /// Removes these tags only. Not with `tags`.
    #[serde(default)]
    #[ts(optional)]
    pub remove_tags: Option<Vec<String>>,
    #[serde(default)]
    pub definition_of_done: Option<Vec<CreatePlanningDodItem>>,
    /// Appends these criteria and leaves the others as they are now (KT-2746).
    /// Not with `definition_of_done`.
    #[serde(default)]
    #[ts(optional)]
    pub add_definition_of_done: Option<Vec<CreatePlanningDodItem>>,
    #[serde(default)]
    pub links: Option<Vec<CreatePlanningTaskLink>>,
    /// Pin/unpin as favourite; omit to leave untouched.
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UnlinkPlanningDiscussionRequest {
    pub discussion_id: String,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LinkPlanningDiscussionRequest {
    pub discussion_id: String,
    #[serde(default)]
    pub placement: PlanningPlacement,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub position: Option<i64>,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AddPlanningBlockerRequest {
    pub blocker_task_id: String,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RemovePlanningBlockerRequest {
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdatePlanningDodItemRequest {
    pub completed: bool,
    /// Required to tick a post-integration item: the principal's live proof.
    #[serde(default)]
    pub evidence: Option<String>,
    #[serde(default)]
    pub actor: PlanningActor,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PlanningTaskListQuery {
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub status: Option<PlanningTaskStatus>,
    #[serde(default)]
    pub priority: Option<PlanningTaskPriority>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub discussion_id: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub with_discussion: Option<bool>,
    #[serde(default)]
    pub cursor: Option<i64>,
    #[serde(default = "default_planning_limit")]
    pub limit: u32,
    /// The per-project and General counts cost two grouped queries. They ride
    /// on the first page by default; `false` skips them for a caller that only
    /// reads `total`.
    #[serde(default)]
    pub with_counts: Option<bool>,
}

fn default_planning_limit() -> u32 {
    50
}

impl Default for PlanningTaskListQuery {
    fn default() -> Self {
        Self {
            search: None,
            status: None,
            priority: None,
            project_id: None,
            discussion_id: None,
            tag: None,
            with_discussion: None,
            cursor: None,
            limit: default_planning_limit(),
            with_counts: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PlanningTaskListResponse {
    pub items: Vec<PlanningTaskSummary>,
    pub next_cursor: Option<i64>,
    /// Every task matching the query, whatever the page: the one number the
    /// project tab, the Planning page and `task_list` agree on.
    pub total: i64,
    /// The same count per project, over the same filtered set: a task counts
    /// for a project through a direct link or a linked discussion, and a task
    /// in two projects counts in both. A project with no match is absent.
    /// Present on the first page only (cursor 0 or absent), and not when
    /// `with_counts=false`: omitted otherwise, never an empty map that would
    /// read as "no project has a task".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_totals: Option<std::collections::HashMap<String, i64>>,
    /// Matching tasks whose projects, direct or through a linked discussion,
    /// are none: the rows of the Planning sidebar's "General" group. Present
    /// with `project_totals`, omitted otherwise, never a 0 that was not computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unassigned_total: Option<i64>,
}
