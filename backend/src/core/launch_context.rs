//! Deterministic launch context threaded from a source discussion or Live
//! Page into the Quick Prompt, Quick API, Quick Exec and Workflow runners a
//! `kronn-action` proposal may launch (KT-476 discussions, KT-538 Pages).
//!
//! A launch always prefers a target's own declared project. This context
//! only fills the gap for a GLOBAL target so it resolves the same project
//! environment/worktree (and, for a discussion origin, the source
//! discussion's retention override) that a human would get triggering it
//! directly from that project — instead of silently falling back to no
//! project (temp dir, no env) as every runner did before this existed.

use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct LaunchContext {
    /// Verified CLI seat that started this run, never inherited by a child.
    pub launch_cli_session_id: Option<i64>,
    pub discussion_id: Option<String>,
    pub project_id: Option<String>,
    pub context: HashMap<String, String>,
    /// The workflow run whose `TriggerWorkflow` step is launching this one.
    pub triggered_by_run_id: Option<String>,
    /// The finished run this launch relaunches from its start (KT-2088).
    pub relaunched_from_run_id: Option<String>,
    /// What the trigger gave that run beside its variables (a tracker's issue,
    /// a watch's event), given again.
    pub trigger_fields: serde_json::Map<String, serde_json::Value>,
    /// A project chosen explicitly for a multi-project workflow (KT-851);
    /// unlike `project_id`, refused when the workflow does not serve it.
    pub requested_project_id: Option<String>,
    /// Agents chosen at launch for some Agent steps of a workflow (KT-1025).
    pub step_agents: crate::models::StepAgents,
}

impl LaunchContext {
    pub fn from_discussion(discussion_id: String, project_id: Option<String>) -> Self {
        Self {
            discussion_id: Some(discussion_id),
            project_id,
            launch_cli_session_id: None,
            context: HashMap::new(),
            triggered_by_run_id: None,
            relaunched_from_run_id: None,
            trigger_fields: Default::default(),
            requested_project_id: None,
            step_agents: Default::default(),
        }
    }

    /// A Live Page has no discussion turn to attribute a retention override
    /// to, so `discussion_id` stays `None` (the default retention applies) —
    /// only the project fallback for a GLOBAL target is threaded through.
    pub fn from_live_page(project_id: Option<String>) -> Self {
        Self {
            discussion_id: None,
            project_id,
            launch_cli_session_id: None,
            context: HashMap::new(),
            triggered_by_run_id: None,
            relaunched_from_run_id: None,
            trigger_fields: Default::default(),
            requested_project_id: None,
            step_agents: Default::default(),
        }
    }

    /// A target's own declared project always wins; a global target falls
    /// back to this context's project (e.g. the discussion that proposed it).
    pub fn effective_project_id<'a>(
        &'a self,
        target_project_id: Option<&'a str>,
    ) -> Option<&'a str> {
        target_project_id.or(self.project_id.as_deref())
    }
}
