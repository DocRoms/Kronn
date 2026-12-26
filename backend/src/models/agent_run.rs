//! The same agent-facing view for a question and a task execution (KT-2686).
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunState {
    Queued,
    Running,
    Review,
    Blocked,
    Succeeded,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunOutcome {
    Succeeded,
    Failed,
    Cancelled,
}

/// An immediately usable call for this reader. The receiving tool still
/// checks the caller and the current state when it handles the call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentRunNextCall {
    pub tool: String,
    #[ts(type = "Record<string, unknown>")]
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentRunView {
    pub run_id: String,
    /// Opaque version of the observed run, echoed unchanged on handover.
    pub version: String,
    pub state: AgentRunState,
    /// Present only when the run has ended.
    pub outcome: Option<AgentRunOutcome>,
    pub reason_code: String,
    pub reason: String,
    /// Absent when a person must decide or no further action is available.
    pub next_call: Option<AgentRunNextCall>,
}
