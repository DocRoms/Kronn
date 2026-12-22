//! What the execution of a step hands to the runner and to its room.
use crate::models::{ConditionAction, StepResult};

/// Result of executing a single step.
pub struct StepOutcome {
    pub result: StepResult,
    /// What the on_result conditions decided (None = continue normally)
    pub condition_action: Option<ConditionAction>,
}
