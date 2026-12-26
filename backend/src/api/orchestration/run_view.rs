//! KT-2686. Project an authorized execution for an agent following a run.
//! The internal state and evidence remain available in the full status.
use crate::models::{
    AgentRunNextCall, AgentRunOutcome, AgentRunState, AgentRunView, BlockedReasonCode,
    TaskExecutionDetail, TaskExecutionProgressPhase, TaskExecutionStatus,
};
use serde_json::json;

fn base_state(status: TaskExecutionStatus) -> (AgentRunState, Option<AgentRunOutcome>) {
    use TaskExecutionStatus::*;
    match status {
        Pending | Provisioning => (AgentRunState::Queued, None),
        Working | ChangesRequested | Approved | Integrating | Validating | Applying => {
            (AgentRunState::Running, None)
        }
        AwaitingReview => (AgentRunState::Review, None),
        Blocked | Interrupted | Escalated => (AgentRunState::Blocked, None),
        Done => (AgentRunState::Succeeded, Some(AgentRunOutcome::Succeeded)),
        Failed => (AgentRunState::Stopped, Some(AgentRunOutcome::Failed)),
        Cancelled => (AgentRunState::Stopped, Some(AgentRunOutcome::Cancelled)),
    }
}

pub(super) fn refused_cli_delivery(detail: &TaskExecutionDetail) -> bool {
    let exec = &detail.lineage.execution;
    exec.status == TaskExecutionStatus::Working
        && exec.worker_cli_session_id.is_some()
        && detail.last_delivery_refusal.is_some()
}

/// The caller has already established party membership. Only a principal
/// gets steering calls. A review, cancellation or reassignment needs further
/// input, so never synthesize evidence, a reason or a replacement worker.
pub fn execution_run_view(detail: &TaskExecutionDetail, principal: bool) -> AgentRunView {
    let exec = &detail.lineage.execution;
    let (mut state, outcome) = base_state(exec.status);
    let advice = super::compact_next_action(detail);
    let tool = advice.as_ref().and_then(|a| a.tool);
    let waiting_offer = exec.status == TaskExecutionStatus::Blocked
        && exec.blocked_reason_code == Some(BlockedReasonCode::AwaitingWorkerAcceptance);
    let refused = refused_cli_delivery(detail);
    // A previous dispatch can leave processes in the worktree. There is
    // no safe one-call relaunch until the principal has stopped them.
    let processes_left = matches!(
        exec.status,
        TaskExecutionStatus::Interrupted | TaskExecutionStatus::Escalated
    ) && detail.recovery.as_ref().is_some_and(|recovery| {
        recovery
            .recovery_reason
            .starts_with(crate::db::orchestration::WORKER_STALLED_PROCESSES_LEFT_REASON)
    });
    if waiting_offer
        || (matches!(
            exec.status,
            TaskExecutionStatus::Working | TaskExecutionStatus::Validating
        ) && detail.progress.phase == TaskExecutionProgressPhase::Queued
            && !refused)
    {
        state = AgentRunState::Queued;
    } else if outcome.is_none()
        && (refused
            || tool == Some("task_exec_resume")
            || (exec.status == TaskExecutionStatus::Working
                && detail.progress.phase == TaskExecutionProgressPhase::Failed))
    {
        state = AgentRunState::Blocked;
    }

    let code = match (state, outcome) {
        (_, Some(AgentRunOutcome::Cancelled)) => "cancelled",
        (_, Some(AgentRunOutcome::Failed)) => "failed",
        (AgentRunState::Succeeded, _) => "succeeded",
        (AgentRunState::Stopped, _) => "stopped",
        (AgentRunState::Queued, _) if waiting_offer => "awaiting_worker_acceptance",
        (AgentRunState::Queued, _) => "queued",
        (AgentRunState::Running, _) => "running",
        (AgentRunState::Review, _) => "review_required",
        (AgentRunState::Blocked, _) if refused => "delivery_refused",
        (AgentRunState::Blocked, _) if processes_left => "processes_left",
        (AgentRunState::Blocked, _) => exec
            .blocked_reason_code
            .map(|code| code.as_str())
            .unwrap_or(match tool {
                Some("task_exec_resume") => "resume_available",
                Some("task_exec_reassign") => "reassignment_required",
                _ => "decision_required",
            }),
    };
    let next_call = if !principal || outcome.is_some() || processes_left {
        None
    } else {
        match tool {
            Some("task_exec_status") => Some(AgentRunNextCall {
                tool: "task_exec_status".into(),
                arguments: json!({"task_execution_id":exec.id, "view":"run",
                    "wait_for": if waiting_offer { vec!["Working", "AwaitingReview", "Interrupted", "Escalated"] }
                    else { vec!["AwaitingReview", "Interrupted", "Escalated", "Blocked"] }}),
            }),
            Some("task_exec_resume") if exec.blocked_reason_code.is_none() => {
                Some(AgentRunNextCall {
                    tool: "task_exec_resume".into(),
                    arguments: json!({"task_execution_id":exec.id}),
                })
            }
            Some("task_exec_review") => Some(AgentRunNextCall {
                tool: "task_exec_status".into(),
                arguments: json!({"task_execution_id":exec.id, "view":"full"}),
            }),
            _ => None,
        }
    };
    let reason = match outcome {
        Some(AgentRunOutcome::Succeeded) => "The task was integrated.".into(),
        Some(AgentRunOutcome::Failed) => {
            super::compact_last_error(detail).unwrap_or_else(|| "The execution failed.".into())
        }
        Some(AgentRunOutcome::Cancelled) => "The execution was cancelled.".into(),
        None if state == AgentRunState::Queued && exec.status == TaskExecutionStatus::Validating =>
            detail.progress.reason.clone().unwrap_or_else(|| "Waiting for a build slot.".into()),
        None if refused => super::compact_last_error(detail)
            .unwrap_or_else(|| "The worker must correct its delivery.".into()),
        None if !principal => {
            "Another agent leads this run. If it left, take over with agent_handover({run_id, version}).".into()
        }
        None => {
            let next = advice.map_or("A decision is required.", |action| action.reason);
            match super::compact_last_error(detail).filter(|_| state == AgentRunState::Blocked) {
                Some(error) => format!("{error} — {next}"),
                None => next.to_owned(),
            }
        }
    };
    AgentRunView {
        run_id: exec.id.clone(),
        version: crate::db::orchestration::lead::version(exec, detail.lead.as_ref()),
        state,
        outcome,
        reason_code: code.into(),
        reason,
        next_call,
    }
}

/// The same view inside the full status: its reader already has the delivery, so
/// the next step is their decision, which no call can fill in for them.
pub(super) fn beside_the_full_detail(mut view: AgentRunView) -> AgentRunView {
    if view.state == AgentRunState::Review && view.next_call.take().is_some() {
        view.reason = format!("{}: send your decision with task_exec_review", view.reason);
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_execution_status_has_a_public_state_and_only_terminal_states_have_an_outcome() {
        use AgentRunState as State;
        use TaskExecutionStatus::*;
        for (status, expected) in [
            (Pending, State::Queued),
            (Provisioning, State::Queued),
            (Blocked, State::Blocked),
            (Working, State::Running),
            (AwaitingReview, State::Review),
            (Approved, State::Running),
            (ChangesRequested, State::Running),
            (Integrating, State::Running),
            (Validating, State::Running),
            (Applying, State::Running),
            (Escalated, State::Blocked),
            (Interrupted, State::Blocked),
            (Done, State::Succeeded),
            (Failed, State::Stopped),
            (Cancelled, State::Stopped),
        ] {
            let (state, outcome) = base_state(status);
            assert_eq!(state, expected, "{status:?}");
            assert_eq!(outcome.is_some(), status.is_terminal(), "{status:?}");
        }
        assert_eq!(base_state(Cancelled).1, Some(AgentRunOutcome::Cancelled));
        assert_eq!(base_state(Failed).1, Some(AgentRunOutcome::Failed));
    }

    #[test]
    fn the_full_status_of_a_delivery_asks_for_the_decision_not_for_another_read() {
        let view = |state| AgentRunView {
            run_id: "e1".into(),
            version: "v".into(),
            state,
            outcome: None,
            reason_code: "code".into(),
            reason: "review the delivery at head_sha".into(),
            next_call: Some(AgentRunNextCall {
                tool: "task_exec_status".into(),
                arguments: json!({"task_execution_id": "e1", "view": "full"}),
            }),
        };
        let review = beside_the_full_detail(view(AgentRunState::Review));
        assert!(review.next_call.is_none());
        assert!(review.reason.ends_with("with task_exec_review"));
        let running = beside_the_full_detail(view(AgentRunState::Running));
        assert!(running.next_call.is_some());
        // Another agent leads: nothing to call, and their reason stays.
        let mut other = view(AgentRunState::Review);
        other.next_call = None;
        assert_eq!(
            beside_the_full_detail(other).reason,
            "review the delivery at head_sha"
        );
    }
}
