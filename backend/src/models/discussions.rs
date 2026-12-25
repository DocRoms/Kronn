// Discussion threads + their messages, plus the API request shapes used to
// create / update / interact with them. The "send a message" / "share with
// peer" / "orchestrate multiple agents" requests live here too because they
// always target a discussion.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use ts_rs::TS;

use super::{AgentType, ModelTier};

/// Durable identity of an Agent step that joined a discussion room.
///
/// This is not a host-launched CLI identity: the workflow and step own the
/// process, while the provider only describes which runtime executes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct WorkflowStepIdentity {
    pub run_id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub step_key: String,
    pub step_name: String,
    /// KT-2009 — the model the step's attempt that posted a message ran, read
    /// from the run's recorded attempts. Only on a message's identity; absent
    /// when the run recorded none, so the header keeps its unknown state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ActiveWorkflowStep {
    #[serde(flatten)]
    pub identity: WorkflowStepIdentity,
    pub agent_type: AgentType,
    pub started_at: String,
    /// KT-1252 — the `run_id` of the room's live `AgentRunProgress` frames for
    /// this step: the bubble reads the run's phase and tool activity from the
    /// run-progress store under it. Absent while the step has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub progress_run_id: Option<String>,
    /// KT-1252 — the run targets this room but its agent has not entered it
    /// yet. `step_*` then name the step the run executes now (the preparation),
    /// and `agent_type` the agent about to enter.
    #[serde(default, skip_serializing_if = "is_false")]
    pub preparing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ActiveAgentDispatch {
    pub id: String,
    pub trigger_message_id: String,
    pub agent_type: AgentType,
    pub status: String,
    /// Number of times this durable dispatch has been claimed. A value above
    /// one makes a post-restart retry distinguishable from a first launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attempts: Option<u32>,
    /// Durable transition reason, notably `backend_restarted` while a crashed
    /// invocation is waiting to resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_error: Option<String>,
    /// Exact external HTTP connection used by a `Custom` dispatch (for
    /// example OpenRouter). The generic agent type alone is not enough to
    /// render or resume that provider honestly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connection_id: Option<String>,
    /// What this dispatch is doing right now — `upstream_wait` while it queues
    /// behind another run, `tool_activity` while a tool is executing. Recorded
    /// durably since 0.9.x but never surfaced, so a turn queued behind a
    /// neighbour looked identical to one that had simply stalled: issue 202
    /// clocked 54 s and 2 min 37 of invisible waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub progress_phase: Option<String>,
    /// KT-1714 — the place of a local task worker still waiting for its slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queue_position: Option<u32>,
}

/// Durable snapshot of the text already emitted by an in-flight agent.
///
/// It lives on `DiscussionDetail` rather than in `messages`: until completion
/// (or boot recovery) this is a checkpoint, not a second transcript row.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InFlightAgentResponse {
    pub message_id: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<AgentType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<ActiveAgentDispatch>,
}

/// A detail refresh: `detail` is omitted when `revision` still matches the
/// one the client sent.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionPoll {
    pub revision: String,
    pub detail: Option<DiscussionDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionDetail {
    #[serde(flatten)]
    pub discussion: Discussion,
    /// Pending and Running jobs, plus terminal Failed jobs for the latest
    /// trigger so a refused participant can explain its absence. Poll for
    /// Pending or Running status, not for an empty list.
    pub active_agent_dispatches: Vec<ActiveAgentDispatch>,
    /// Workflow Agent steps currently attached to this room. They have no
    /// native discussion dispatch, so this separate projection keeps their
    /// activity visible without pretending they are host-launched CLIs.
    #[serde(default)]
    pub active_workflow_steps: Vec<ActiveWorkflowStep>,
    /// Historical step identity keyed by the messages its session authored.
    /// Finished activities remain here so an old message never falls back to
    /// a misleading `CLI N` label after the step exits.
    #[serde(default)]
    pub workflow_step_authors: HashMap<String, WorkflowStepIdentity>,
    /// Durable routing intent keyed by the user-message id. Keeping it next
    /// to the transcript lets the UI show what was requested even when the
    /// concrete model that eventually answered differs.
    #[serde(default)]
    pub message_targets: HashMap<String, Vec<MessageTarget>>,
    /// Latest DB checkpoint for a response that has not reached a terminal
    /// message yet. Lets a reconnect render saved text instead of an empty
    /// loader while boot recovery/re-dispatch is settling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub partial_response: Option<InFlightAgentResponse>,
    /// Who an ordinary turn — one naming nobody — actually reaches, resolved
    /// by the same rule the router uses. The UI cannot derive it: a discussion
    /// keeps its `agent` even when the native responder is switched off, so
    /// reading that field alone announces a destination that receives nothing.
    #[serde(default)]
    pub default_targets: Vec<MessageTarget>,
    /// KT-2369 — the messages a contact delivered in a shared discussion, by
    /// id, with the author's pseudo: only that author edits them.
    #[serde(default)]
    pub peer_messages: HashMap<String, String>,
    /// KT-2369 — among `peer_messages`, those the host relayed for another
    /// member, by id, with the host's name: their author is the host's word.
    #[serde(default)]
    pub relayed_by: HashMap<String, String>,
    /// KT-2369 — the members each message did not reach, by message id (an
    /// empty pseudo is a deleted contact).
    #[serde(default)]
    pub undelivered: HashMap<String, Vec<String>>,
    /// KT-2409 — among `undelivered`, the members whose Kronn could not save
    /// the message: sending it again may reach them.
    #[serde(default)]
    pub not_stored: HashMap<String, Vec<String>>,
    /// Among `undelivered`, the members whose Kronn gave a reason this
    /// version does not know.
    #[serde(default)]
    pub unknown_refusal: HashMap<String, Vec<String>>,
    /// KT-2371 — the contact this discussion was received from; None for a
    /// discussion hosted here. Only its host takes a member's access back.
    #[serde(default)]
    pub received_from: Option<String>,
    /// KT-2369 — the messages older than 0.15.4 of a shared discussion: who
    /// wrote them cannot be told, so none is offered an edit.
    #[serde(default)]
    pub unknown_origin: Vec<String>,
    /// KT-2401 — the members this discussion's share has not reached yet:
    /// each gets it as soon as its link comes up.
    #[serde(default)]
    pub share_pending: Vec<String>,
    /// KT-2369 — a copy made before Kronn recorded hosts whose host cannot be
    /// told: it is neither shared further nor announced.
    #[serde(default)]
    pub host_unknown: bool,
}

/// A bounded read-only view for monitoring several rooms without loading their
/// full transcripts. Missing or unreadable discussions fail independently.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMonitorItem {
    pub id: String,
    pub preview: Option<DiscussionMonitorPreview>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMonitorPreview {
    pub plan: super::PlanningPlanStats,
    pub title: String,
    pub shared_id: Option<String>,
    pub agent: Option<AgentType>,
    pub connection_name: Option<String>,
    pub awaiting_agent: bool,
    pub agent_running: bool,
    pub progress_phase: Option<String>,
    pub pending_question_count: u32,
    pub updated_at: String,
    pub messages: Vec<DiscussionMonitorMessage>,
    pub partial_response: Option<DiscussionMonitorMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMonitorMessage {
    pub id: String,
    pub role: String,
    pub channel: String,
    pub content: String,
    pub truncated: bool,
    pub agent_type: Option<AgentType>,
    pub model: Option<String>,
    pub author_pseudo: Option<String>,
    pub author_cli_ordinal: Option<i64>,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Discussion {
    pub id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub agent: AgentType,
    /// Named HTTP connection backing `agent` when it is `Custom` (or an
    /// explicit LiteLLM/NVIDIA connection). This is the durable "sticky"
    /// target an ordinary reply with no explicit @mention resolves to —
    /// without it, `canonical_targets`'s implicit discussion-agent routing
    /// has no connection to dispatch through (KT-545 DoD #4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    pub language: String,
    pub participants: Vec<AgentType>,
    pub messages: Vec<DiscussionMessage>,
    #[serde(default)]
    pub message_count: u32,
    /// Subset of `message_count` excluding `MessageRole::System` rows. The
    /// streaming layer persists every tool call + every cached-summary
    /// breadcrumb as its own System message, so `message_count` is inflated
    /// from the user's point of view ("2 réponses + 50 outils" comptait 52).
    /// The unread badge tracks this count instead, so System breadcrumbs
    /// don't show up as "messages à lire".
    #[serde(default)]
    pub non_system_message_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directive_ids: Vec<String>,
    #[serde(default)]
    pub archived: bool,
    /// User-pinned / favorite discussion — appears in a dedicated "Favorites"
    /// section at the top of the sidebar regardless of project grouping.
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_workspace_mode")]
    pub workspace_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// Model capability tier for this discussion.
    #[serde(default)]
    pub tier: ModelTier,
    /// 0.8.10 — explicit model override for this discussion (e.g. inherited
    /// from the Quick Prompt that launched it). Wins over `tier` at run time
    /// (threaded to the agent as `model_override`). `None` = resolve from tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Pin the first message (protocol prompt) — always include it in agent prompts, never summarize it.
    /// Used for validation, bootstrap, and briefing discussions.
    #[serde(default)]
    pub pin_first_message: bool,
    /// Cached summary of older messages (eco-design: avoids re-sending full history).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_cache: Option<String>,
    /// Index of the last message included in summary_cache (0-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_up_to_msg_idx: Option<u32>,
    /// How summaries are produced for this discussion. See `SummaryStrategy`
    /// for the semantics. Default `Auto` keeps the historical behaviour
    /// (per-agent thresholds with auto-fire after every reply).
    #[serde(default)]
    pub summary_strategy: SummaryStrategy,
    /// Cumulative count of `kronn-internal` tool calls made by the agent
    /// on this discussion. Bumped each time `disc_meta`, `disc_get_message`
    /// or `disc_summarize` is hit. Surfaced in the ChatHeader as a small
    /// "🔧 N" pill so the user can see when the agent is actively
    /// querying its history.
    #[serde(default)]
    pub introspection_call_count: u32,
    /// Shared discussion UUID (None = local-only, Some = replicated with peers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_id: Option<String>,
    /// Contact IDs this discussion is shared with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_with: Vec<String>,
    /// ID of the batch WorkflowRun that spawned this discussion, if any.
    /// Used for sidebar grouping under the project ("Cadrage to-Frame — 10 avr").
    /// Null for manual discussions created outside of a batch workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_run_id: Option<String>,
    /// The disc is owed an agent run that hasn't produced a durable trace yet
    /// (queued batch child, or a reply in flight). DB-backed so the sidebar's
    /// "en file" state survives navigation, reloads and missed WS frames.
    #[serde(default)]
    pub awaiting_agent: bool,
    /// A provider invocation for this discussion has actually started and is
    /// `Running` right now. Distinct from `awaiting_agent`, which stays true for
    /// the whole obligation — including while the job waits behind the
    /// per-agent concurrency cap.
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_running: bool,
    /// Test mode — branch the main repo was on before the user entered test
    /// mode. `Some` means the user is actively testing this discussion's
    /// branch in their main repo; `None` means normal worktree operation.
    /// Used by `test-mode/exit` to checkout back to the user's prior state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_mode_restore_branch: Option<String>,
    /// Test mode — if the main repo was dirty at enter time and the user opted
    /// in to auto-stash, this holds the stash message (e.g.
    /// `kronn:auto-<disc_id>`) so `exit` can pop the exact stash.
    /// `None` when the main repo was clean or the user declined the stash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_mode_stash_ref: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    // 0.8.4 (#294) — cross-agent memory source binding intentionally
    // NOT exposed on this struct. The columns
    // `source_agent / source_session_id / imported_at / diverged_at`
    // exist on the `discussions` table (migration 054) as a fast
    // "current source pointer" but are read through dedicated DB
    // helpers + a sibling `DiscussionSource` struct in
    // `db::disc_source_history`. Keeping `Discussion` lean avoids
    // breaking 50+ test fixtures + every code site that constructs
    // a discussion (~30 sites). The full link history lives in the
    // append-only `disc_source_history` table.
}

fn default_workspace_mode() -> String {
    "Direct".into()
}

/// Skip a `false` on the wire: a fragment is the exception, and paying a field on
/// every ordinary message would work against the release this lands in.
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionMessage {
    pub id: String,
    pub role: MessageRole,
    #[serde(default)]
    pub channel: MessageChannel,
    pub content: String,
    pub agent_type: Option<AgentType>,
    pub timestamp: DateTime<Utc>,
    #[serde(default)]
    pub tokens_used: u64,
    /// KT-190 — what the JOINED CLI SESSION had spent by the time this message
    /// was posted. A running total, NOT this message's cost, and it lives apart
    /// from `tokens_used` for that reason: a CLI's spend cannot be cut per
    /// message, because between two room messages it also reads files, runs
    /// tests, and may answer in another room. So the UI must label it
    /// differently ("session: 220k"), never render it where a per-message cost
    /// goes.
    ///
    /// `None` for an agent Kronn spawned (its cost IS `tokens_used`) and for a
    /// CLI whose vendor has no collector — where absence means unmeasured, never
    /// free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_tokens_at_message: Option<i64>,
    /// KT-251 — `true` when this is the salvaged BEGINNING of an answer whose
    /// agent was killed mid-sentence, not an answer.
    ///
    /// Exposed so the UI can FOLD it rather than show it as a peer's position.
    /// Nothing is deleted: a fragment is real history and may hold reasoning the
    /// retry never repeated — a user reported seeing "three agents" precisely
    /// because two half-answers looked like real ones.
    #[serde(default, skip_serializing_if = "is_false")]
    pub recovered_partial: bool,
    #[serde(default)]
    pub auth_mode: Option<String>,
    /// Which model tier was used for this message (economy/default/reasoning).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_tier: Option<String>,
    /// 0.8.10 — the CONCRETE model this message ran on (e.g. "qwen3:32b",
    /// "sonnet"), resolved via `runner::effective_model_flag` at commit time.
    /// A discussion can switch models mid-thread, so this is per-message, not
    /// per-discussion. `None` = legacy row or a provider-default run with no
    /// explicit model flag (Codex/Gemini at default tier) → UI falls back to
    /// `model_tier` / the agent name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Cost in USD (real from Claude Code, estimated for other providers)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Author identity (for multi-user / display)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_pseudo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_avatar_email: Option<String>,
    /// 0.8.4 (#294) — when this message came from a CLI transcript
    /// import, the source-side message id. Used by `disc_append` to
    /// dedupe re-pushes of the same exported transcript. NULL = native
    /// Kronn message (created via the UI / API, not imported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_msg_id: Option<String>,
    /// Elapsed milliseconds for an agent reply or a single tool call.
    /// Agent timing spans the run up to message commit. A tool System message
    /// only carries timing when both running and terminal events were observed
    /// for that invocation. Absent for untimed messages and older traces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 0.8.7 anti-hallucination P2 — the lint report for this agent message
    /// (niveau 0 heuristic + niveau 1 mechanical `[src:]` verification),
    /// computed by `core::anti_halluc::analyze` at finalize. `None` on
    /// User/System messages, when the feature is off, or when nothing flagged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lint_report: Option<crate::core::anti_halluc::LintReport>,
    /// 0.9.2 (KT-58) — the agent this message was explicitly dispatched to via a
    /// structured `@agent` mention. Written by the same transaction that
    /// enqueues the dispatch job, so the read model can distinguish "names an
    /// agent" from "awaits that agent's reply". `None` = ordinary prose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent: Option<AgentType>,
    /// 0.9.2 (KT-73) — durable message this one answers. The referenced
    /// message must belong to the same discussion. Portable imports remap the
    /// identifier alongside message ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    /// KT-247 — stable ordinal of the joined CLI session that authored this
    /// message (`1`, `2`, `3`…), resolved through `message_cli_authors`. Lets
    /// the header show "CLI 2" so two same-provider CLIs (two Claude Code) are
    /// distinguishable in the timeline, matching the `@claude-cli-2` alias.
    /// `None` for User/System/native-agent messages and legacy rows with no
    /// recorded CLI author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_cli_ordinal: Option<i64>,
    /// KT-1202 — whether this agent turn continued its CLI/ACP conversation or
    /// started a new one, and why. `None` for runtimes that never resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_continuity: Option<SessionContinuity>,
    /// KT-2526 — the access this turn ran with (`messages.access`): its badge
    /// must not follow the room's level of today. `None`: no record, or unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<MessageAccess>,
    /// KT-1330 — who this message speaks for. `Orchestration` marks what the
    /// orchestrator posts into a room (review requests, delivery summaries,
    /// terminal events, bounces, timeouts…) so the UI can fold a campaign
    /// room's machinery behind a marker WITHOUT sniffing the text. Display
    /// only: every read path for agents (bridge, MCP, prompts) keeps the
    /// message. Skipped on the wire while `Standard`.
    #[serde(default, skip_serializing_if = "MessageKind::is_standard")]
    pub kind: MessageKind,
}

/// KT-2526 — what an agent turn's access badge reads from the record its launch stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageAccess {
    pub level: super::TrustLevel,
    /// The old per-agent switch set the level: shown « sans confinement (ancien
    /// réglage) », never Accès complet.
    #[serde(default, skip_serializing_if = "is_false")]
    pub migrated: bool,
}

impl DiscussionMessage {
    /// KT-1330 — whether this message raises the "à lire" badge. System
    /// breadcrumbs never did; orchestration posts no longer do either, so a
    /// campaign room's machinery cannot keep a room looking unread, whether or
    /// not the viewer folded it away (the badge is server-side, the fold is a
    /// per-browser preference). Mirrors the `non_system_count` SQL in
    /// `db::discussions`.
    pub fn counts_as_unread(&self) -> bool {
        !matches!(self.role, MessageRole::System) && self.kind.is_standard()
    }
}

/// How an agent turn related to the CLI/ACP conversation of the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SessionContinuityStatus {
    /// The stored conversation was continued with only the unseen messages.
    Resumed,
    /// A new conversation received the full history.
    New,
    /// A resume was attempted, refused, and the full history sent instead.
    FallbackFullHistory,
}

/// Why a turn did not resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SessionContinuityReason {
    /// No conversation was ever recorded for this agent here.
    NoStoredId,
    /// The recorded conversation ran in another directory.
    ScopeChanged,
    /// The previous turn never completed, so nothing proves what it saw.
    PreviousTurnUnfinished,
    /// The runtime no longer knows the recorded conversation.
    SessionExpired,
    /// The history changed since the agent's last turn.
    HistoryChanged,
    /// Nothing new was written since the agent's last turn.
    NothingNew,
    /// The unseen messages were not shorter than the full history.
    DeltaNotSmaller,
    /// The runtime cannot resume a conversation.
    ResumeUnsupported,
    /// The recorded conversation could not be read.
    StoreUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SessionContinuity {
    pub status: SessionContinuityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SessionContinuityReason>,
}

impl SessionContinuity {
    pub fn resumed() -> Self {
        Self {
            status: SessionContinuityStatus::Resumed,
            reason: None,
        }
    }

    pub fn new_because(reason: SessionContinuityReason) -> Self {
        Self {
            status: SessionContinuityStatus::New,
            reason: Some(reason),
        }
    }

    pub fn fallback_because(reason: SessionContinuityReason) -> Self {
        Self {
            status: SessionContinuityStatus::FallbackFullHistory,
            reason: Some(reason),
        }
    }
}

/// Per-discussion summary strategy.
///
/// There is no automatic summary any more. It used to fire after every reply
/// past a per-agent threshold, and it had been dead in practice for a while:
/// the global default was `Off`, which acted as a master kill-switch, so a
/// discussion displaying `Auto` never summarised. Removed in 0.13.0 rather
/// than repaired — every runtime can now read the thread back itself
/// (`disc_read` over MCP or as a declared tool), which is cheaper and more
/// precise than a summary generated in advance for a need nobody expressed.
///
/// `OnDemand` keeps the cache alive so an explicit `disc_summarize` call —
/// from the agent or from a human reopening a long room — writes into it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum SummaryStrategy {
    /// Summarise only when asked, through `disc_summarize`. The default:
    /// rows written as `Auto` before 0.13.0 read back as this.
    #[default]
    OnDemand,
    /// Never summarise. The agent receives the raw transcript until its
    /// context window saturates. Suitable for big-context models on
    /// short-to-medium threads, or when token cost matters more than
    /// context completeness.
    Off,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MessageChannel {
    #[default]
    Main,
    Note,
}

/// KT-1330 — the durable origin of a message, orthogonal to `role`/`channel`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MessageKind {
    #[default]
    Standard,
    /// Posted by the orchestrator, not typed by a human nor produced by an agent.
    Orchestration,
    /// KT-2242 — a System line reporting a failure (agent error, refused start,
    /// blocked validation): the only System line the UI draws as an error.
    Failure,
}

impl MessageKind {
    pub(crate) fn is_standard(&self) -> bool {
        matches!(self, MessageKind::Standard)
    }

    /// Id prefixes the orchestrator has always minted its room messages with.
    /// Only the fallback for rows stored before `messages.kind` existed; new
    /// posts set the kind explicitly.
    pub(crate) fn from_legacy_id(id: &str) -> Self {
        if id.starts_with("orch-") || id.starts_with("delivery-summary:") {
            MessageKind::Orchestration
        } else {
            MessageKind::Standard
        }
    }

    /// Stored value wins; an unset column (legacy row) falls back to the id.
    pub fn resolve(stored: Option<&str>, id: &str) -> Self {
        match stored {
            Some("orchestration") => MessageKind::Orchestration,
            Some("failure") => MessageKind::Failure,
            Some(_) => MessageKind::Standard,
            None => Self::from_legacy_id(id),
        }
    }

    /// `None` for `Standard`, leaving the column unset: a later read of such a
    /// row applies the id fallback, which is a no-op for ordinary ids.
    pub fn stored(self) -> Option<&'static str> {
        match self {
            MessageKind::Standard => None,
            MessageKind::Orchestration => Some("orchestration"),
            MessageKind::Failure => Some("failure"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub enum MessageRole {
    // `User` is the default so `#[serde(default)]` on federated frames from an
    // older peer (no `role` field on the wire) decodes to the historical
    // behaviour (every federated message used to land as User).
    #[default]
    User,
    Agent,
    System,
}

#[derive(Deserialize, TS)]
#[ts(export)]
pub struct CreateDiscussionRequest {
    pub project_id: Option<String>,
    pub title: String,
    pub agent: AgentType,
    /// Named connection backing `agent` (KT-545) — persisted as the
    /// discussion's sticky target so ordinary replies with no explicit
    /// @mention keep dispatching through the same connection.
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default = "super::setup::default_language")]
    pub language: String,
    pub initial_prompt: String,
    /// Explicit recipients of the initial message, including per-agent tier
    /// overrides selected from the new-discussion composer.
    #[serde(default)]
    pub initial_targets: Vec<MessageTarget>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default)]
    pub directive_ids: Vec<String>,
    #[serde(default)]
    pub workspace_mode: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    /// KT-1645 — the commit a review discussion looks at. Setting it gives the
    /// discussion its own detached worktree at that commit (workspace mode
    /// `Review`): the agent never runs in the project's main checkout, whatever
    /// `workspace_mode` asked for. Needs a `project_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_head: Option<String>,
    /// KT-1645 — start of the reviewed range (`review_base..review_head`).
    /// Checked to exist; only valid together with `review_head`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_base: Option<String>,
    /// Model capability tier (economy / default / reasoning).
    #[serde(default)]
    pub tier: ModelTier,
    /// KT-1993 — an exact model id pinned at creation (the picker's "Custom"
    /// choice). Wins over the tier, and over a model inherited from the Quick
    /// Prompt that launched this discussion. Absent = resolve from the tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// 0.8.5 — when this discussion is being spawned by a Quick Prompt
    /// launch (single, batch, or compare-agents path that bypasses
    /// `create_batch_run`), the originating QP id. The backend
    /// resolves the current version_index and stamps both on the
    /// `discussions` row so the metrics aggregator can group.
    /// `None` = not a QP launch (briefing / manual / etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub originating_qp_id: Option<String>,
    /// Raw launch inputs for an originating Quick Prompt. The server resolves
    /// project/context sources and renders the canonical stored template.
    #[serde(default)]
    pub launch_variables: std::collections::HashMap<String, String>,
    /// F9 — create a "human-only" disc: the agent runner never spawns on
    /// `send_message`. Used by the contact-click → 1:1 human↔human chat flow.
    #[serde(default)]
    pub no_agent: bool,
    /// KT-1111 — a configuration assistant's conversation: linked in the
    /// creation transaction, its secrets masked before the first insert.
    #[serde(default)]
    #[ts(optional)]
    pub assistant: Option<super::db::AssistantContext>,
}

crate::debug_without_secrets!(CreateDiscussionRequest { project_id, title, agent, connection_id, language, initial_prompt, initial_targets, skill_ids, profile_ids, directive_ids, workspace_mode, base_branch, review_head, review_base, tier, model, originating_qp_id, no_agent, assistant; masked: launch_variables });

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct UpdateDiscussionRequest {
    pub title: Option<String>,
    pub archived: Option<bool>,
    pub pinned: Option<bool>,
    pub skill_ids: Option<Vec<String>>,
    pub profile_ids: Option<Vec<String>>,
    pub directive_ids: Option<Vec<String>>,
    /// Change project: Some(Some("id")) = set, Some(None) = unset, absent = no change
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Option<String>>,
    /// Change model tier for this discussion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<ModelTier>,
    /// Switch the primary agent for this discussion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentType>,
    /// KT-1993 — the exact model. `Some(Some(id))` = set (validated by
    /// `normalize_exact_model`: trimmed, one line, at most 256 characters, no
    /// leading `-`), `Some(None)` = clear (the tier applies again),
    /// absent = no change. Changing `agent` or `connection_id`, or sending a
    /// `tier`, without a model clears the stored model.
    #[serde(
        default,
        with = "super::optional_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(as = "_")]
    pub model: Option<Option<String>>,
    /// Change the sticky named connection (KT-545). `Some(Some("id"))` = set,
    /// `Some(None)` = clear, absent = no change — same convention as
    /// `project_id`. Validated against `agent` (post-update if both are
    /// present in the same request).
    #[serde(
        default,
        with = "super::optional_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(as = "_")]
    pub connection_id: Option<Option<String>>,
    /// Change the auto-summary policy. Persists in `discussions.summary_strategy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_strategy: Option<SummaryStrategy>,
    /// Disable or restore Kronn's native fallback for this discussion. Joined
    /// peers remain participants and continue receiving turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_agent: Option<bool>,
    /// Disable generated agent-to-agent handoffs for this discussion even
    /// when the global opt-in is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_handoffs_disabled: Option<bool>,
    /// Remove the financial quota for this discussion only. The global master
    /// switch, per-agent blocks and structural loop guards still apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_handoffs_unlimited: Option<bool>,
    /// Add these native agents to the participants without dispatching them,
    /// so an orchestrating agent may hand off to them. Never removes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach_agents: Option<Vec<AgentType>>,
    /// Per-discussion encrypted execution-variable retention override.
    /// Zero keeps values only for the lifetime of the active run.
    #[serde(
        default,
        with = "super::optional_field",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(as = "_")]
    pub execution_variable_retention_days: Option<Option<u32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionNativeAgentMode {
    pub disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionAgentHandoffMode {
    pub global_enabled: bool,
    pub disabled: bool,
    pub unlimited_override: bool,
    pub effective_enabled: bool,
    /// `None` means no financial quota; structural loop guards still apply.
    pub paid_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionExecutionVariableRetention {
    /// Global default from server configuration.
    pub global_days: u32,
    /// Discussion-specific override. `None` means inherit the global default.
    pub override_days: Option<u32>,
    /// Value used for the next execution in this discussion.
    pub effective_days: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MessageTargetKind {
    DiscussionAgent,
    Agent,
    Cli,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageTarget {
    pub kind: MessageTargetKind,
    pub agent_type: AgentType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Pin for a dynamic external connection. It is optional for the native
    /// HTTP providers copied from `agent_list`, whose configuration is resolved
    /// server-side from `agent_type`, but mandatory for `Custom` targets.
    pub connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<i64>,
    /// Optional per-turn tier override. `None` preserves the historical
    /// discussion-wide routing; joined CLI sessions always ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<ModelTier>,
}

impl MessageTarget {
    pub fn discussion_agent(agent_type: AgentType) -> Self {
        Self {
            kind: MessageTargetKind::DiscussionAgent,
            agent_type,
            connection_id: None,
            cli_session_id: None,
            tier: None,
        }
    }

    pub fn agent(agent_type: AgentType) -> Self {
        Self {
            kind: MessageTargetKind::Agent,
            agent_type,
            connection_id: None,
            cli_session_id: None,
            tier: None,
        }
    }

    pub fn cli(agent_type: AgentType, cli_session_id: i64) -> Self {
        Self {
            kind: MessageTargetKind::Cli,
            agent_type,
            connection_id: None,
            cli_session_id: Some(cli_session_id),
            tier: None,
        }
    }

    pub fn with_tier(mut self, tier: ModelTier) -> Self {
        self.tier = Some(tier);
        self
    }

    pub fn with_connection(mut self, connection_id: impl Into<String>) -> Self {
        self.connection_id = Some(connection_id.into());
        self
    }
}

#[derive(Deserialize, TS)]
#[ts(export)]
pub struct SendMessageRequest {
    pub content: String,
    /// Notes remain visible in the human timeline but never wake or enter an
    /// agent's context unless an explicit note-reading tool is used.
    #[serde(default)]
    pub channel: MessageChannel,
    /// Durable target identities selected by current clients. Unlike the
    /// compatibility `target_agents` projection, this distinguishes the
    /// configured discussion agent, a one-shot agent, and a joined CLI.
    #[serde(default)]
    pub targets: Vec<MessageTarget>,
    /// Expand to every responder already visible in the discussion: the
    /// configured agent, previously-addressed one-shot agents, and non-left
    /// joined CLI sessions. It never means every installed agent.
    #[serde(default)]
    pub target_all: bool,
    /// Every explicit `@agent` addressee, deduplicated in textual order.
    /// `target_agent` below remains accepted for older clients.
    #[serde(default)]
    pub target_agents: Vec<AgentType>,
    #[serde(default)]
    pub target_agent: Option<AgentType>,
    #[serde(default)]
    pub client_message_id: Option<String>,
    /// KT-619 — the human's publication grant, when this message carries a
    /// `kronn-important` fence. Absent for every ordinary message, and absent
    /// is simply "no card": this endpoint has no caller identity of its own, so
    /// the grant is the only thing that can authorise one.
    #[serde(default)]
    pub publication_grant: Option<String>,
    /// The single-use proof issued for this exact body, in this room.
    #[serde(default)]
    pub publication_proof: Option<String>,
    /// Persist the User turn and its dispatch obligations without claiming a
    /// runner for this HTTP/SSE request. Used by the durable composer outbox:
    /// the scheduler starts it only after the discussion's current run ends.
    #[serde(default)]
    pub defer_dispatch: bool,
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    /// KT-1111 — values to mask out of `content` before it is stored or
    /// sent to a model. Used for this request only, never stored.
    #[serde(default)]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub assistant_secrets: super::db::TransientSecrets,
    /// KT-2343 — the custom-API helper's description, sent apart from
    /// `content`: the server places it at the top of the message as an agent
    /// reads it stored, never as sent.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub assistant_description: Option<String>,
}

crate::debug_without_secrets!(SendMessageRequest { content, channel, targets, target_all, target_agents, target_agent, client_message_id, publication_proof, defer_dispatch, reply_to_message_id, assistant_secrets; masked: publication_grant, assistant_description });

/// Atomic edit/resend request. `expected_revision` is the opaque timestamp
/// exposed on the target message. `idempotency_key` is generated once by the
/// UI and reused when the same HTTP request is retried.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct ReviseMessageRequest {
    pub message_id: String,
    pub content: String,
    pub expected_revision: String,
    pub idempotency_key: String,
    #[serde(default)]
    pub targets: Vec<MessageTarget>,
    #[serde(default)]
    pub target_all: bool,
    #[serde(default)]
    pub target_agent: Option<AgentType>,
    /// Plural replacement for `target_agent`; empty preserves legacy clients.
    #[serde(default)]
    pub target_agents: Vec<AgentType>,
    /// Retry resends a turn whose original targets may have left the room
    /// since. With this set, targets that are no longer part of the
    /// discussion are dropped (and counted in the receipt) instead of failing
    /// the whole revision; an explicit edit leaves it unset and stays strict.
    #[serde(default)]
    pub drop_departed_targets: bool,
}

#[derive(Debug, Clone, Default, Deserialize, TS)]
#[ts(export)]
pub struct RunAgentRequest {
    /// Stable per-click key. Reusing it after a transport retry returns the
    /// original durable obligation instead of launching a second agent turn.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct RetryAgentDispatchRequest {
    /// Failed dispatch referenced by the durable System error card.
    pub dispatch_id: String,
    /// Stable per-click key. A repeated browser request returns the same
    /// replacement job instead of launching the provider twice.
    pub idempotency_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RetryAgentDispatchResponse {
    pub dispatch_id: String,
    pub trigger_message_id: String,
    pub agent_type: AgentType,
    pub duplicate: bool,
}

/// The `accepted` event of a sent message: it is stored.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageAcceptedReceipt {
    pub message_id: String,
    pub sort_order: i64,
    pub duplicate: bool,
    /// KT-2343 — with an `assistant_description` only: whether the description
    /// placed differs from the one sent (something in it was masked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description_masked: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct MessageRevisionReceipt {
    pub event_id: String,
    pub message_id: String,
    pub revision: String,
    pub sort_order: i64,
    pub duplicate: bool,
    pub dispatch_job_id: Option<String>,
    /// Requested targets dropped because they left the discussion
    /// (`drop_departed_targets`); the client says so instead of failing.
    #[serde(default)]
    pub dropped_targets: u32,
}

#[derive(Debug, Clone)]
pub struct MessageRevisionEvent {
    pub id: String,
    pub discussion_id: String,
    pub target_message_id: String,
    pub previous_content_hash: String,
    pub expected_revision: String,
    pub revision: String,
    pub content: String,
    pub target_agent: Option<AgentType>,
    pub idempotency_key: String,
    pub sort_order: i64,
    pub dispatch_job_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct ShareDiscussionRequest {
    pub contact_ids: Vec<String>,
}

/// One orchestration/debate participant. `connection_id` disambiguates
/// between named HTTP connections that share `AgentType::Custom` (KT-545
/// DoD #4) — without it, two different "Custom" connections in the same
/// debate would be indistinguishable.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct OrchestrationParticipant {
    pub agent_type: AgentType,
    #[serde(default)]
    pub connection_id: Option<String>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct OrchestrationRequest {
    pub agents: Vec<OrchestrationParticipant>,
    pub max_rounds: Option<u32>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default)]
    pub directive_ids: Vec<String>,
}

/// What a running agent is doing, as its live reply bubble shows it
/// (KT-1108). The startup phases come first, in launch order; the last three
/// follow the agent's own output once the prompt is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunPhase {
    /// Kronn builds the context and the launch.
    Preparing,
    /// A native ACP runtime is being spawned.
    Launching,
    /// The ACP `initialize` handshake.
    Initializing,
    /// `session/new` or `session/resume`: the runtime starts the project's MCP servers.
    OpeningSession,
    /// The chosen model is applied to the session.
    SelectingModel,
    /// A CLI starts, with its own MCP servers, before it reports itself ready.
    StartingCli,
    /// The prompt is sent; nothing has come back from the model yet.
    WaitingModel,
    Thinking,
    Tool,
    Responding,
    /// A request after a tool: the model has not answered it yet.
    WaitingNextAnswer,
}

impl AgentRunPhase {
    /// Phases before the model's first output.
    pub(crate) fn is_startup(self) -> bool {
        self <= Self::WaitingModel
    }
}

/// Why a run's live progress ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStop {
    Finished,
    Failed,
    Cancelled,
    /// Kronn stopped the agent after its inactivity delay.
    Idle,
    /// A startup bound or the run's global timeout expired.
    TimedOut,
}

/// When a startup phase began, in milliseconds since the run started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentRunPhaseMark {
    pub phase: AgentRunPhase,
    pub at_ms: u32,
}

/// One run's live progress. Categories, counts and durations only: never a
/// tool's name, argument or target, nor any text from the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentRunProgress {
    pub phase: AgentRunPhase,
    /// Milliseconds spent in `phase` so far.
    pub phase_ms: u32,
    /// Milliseconds since the run started, frozen once it stopped.
    pub elapsed_ms: u32,
    /// The startup phases reached, in order.
    pub timeline: Vec<AgentRunPhaseMark>,
    /// How many MCP servers the session declares, when it declares any.
    pub mcp_servers: Option<u32>,
    /// The latest tool calls, newest first.
    pub activity: Vec<super::AuditActivityEntry>,
    pub tool_calls: u32,
    /// Milliseconds since the agent last showed any sign of life.
    pub silent_ms: u32,
    /// The silence after which Kronn stops the agent, when one applies now.
    pub idle_limit_ms: Option<u32>,
    /// Time from the start of this run to the next provider attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_retry_at_ms: Option<u32>,
    pub stopped: Option<AgentRunStop>,
}

/// Workspace mode of a discussion that reviews a commit (KT-1645): it owns a
/// detached worktree and never falls back to the project's main checkout.
pub const REVIEW_WORKSPACE_MODE: &str = "Review";

#[cfg(test)]
mod channel_wire_tests {
    use super::{MessageChannel, SendMessageRequest};

    /// KT-1357 — the matrix bench answered the validation discussion with
    /// `"channel": "Main"`; every reply was a 422 and the agent never ran again.
    #[test]
    fn the_message_channel_is_written_in_lower_case() {
        let main: SendMessageRequest =
            serde_json::from_str(r#"{"content":"ok","channel":"main"}"#).unwrap();
        assert_eq!(main.channel, MessageChannel::Main);
        let note: SendMessageRequest =
            serde_json::from_str(r#"{"content":"ok","channel":"note"}"#).unwrap();
        assert_eq!(note.channel, MessageChannel::Note);
        let refused =
            serde_json::from_str::<SendMessageRequest>(r#"{"content":"ok","channel":"Main"}"#)
                .unwrap_err()
                .to_string();
        assert!(refused.contains("unknown variant `Main`"), "{refused}");
    }
}
