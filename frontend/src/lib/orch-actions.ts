import type { TaskExecutionStatus } from '../types/generated';

/** A finished execution: nothing left to stop, decide or reassign. */
export function isTerminalExecution(status: TaskExecutionStatus): boolean {
  return status === 'Done' || status === 'Failed' || status === 'Cancelled';
}

/** The execution an orchestrator notice asks a human to decide on:
 *  `orch-review-request:<exec>:<attempt>` and `orch-recovery-review:<exec>:<attempt>`. */
export function decisionExecutionId(messageId: string): string | null {
  return /^orch-(?:review-request|recovery-review):(.+):\d+$/.exec(messageId)?.[1] ?? null;
}

/** Which controls a state actually allows. Kept as data rather than scattered
 *  conditions: an action offered in the wrong state is a promise the backend
 *  will refuse, and the user only finds out after clicking. */
export function allowedActions(
  status: TaskExecutionStatus,
  interruptedFromStatus: TaskExecutionStatus | null = null,
): {
  approve: boolean;
  requestChanges: boolean;
  stop: boolean;
  reassign: boolean;
  /** Raise the review-round limit (KT-1345): any live execution. */
  extendRounds: boolean;
} {
  const terminal = isTerminalExecution(status);
  const reviewable = status === 'AwaitingReview';
  return {
    approve: reviewable,
    requestChanges: reviewable,
    // Stopping a finished execution is not a no-op, it is a wrong idea.
    stop: !terminal,
    // The limit is the execution's own; raising it needs no state change, and
    // the backend re-offers an execution the limit itself had escalated.
    extendRounds: !terminal,
    // Mirrors `reassign_execution_worker`: a live worker may be replaced, and
    // an Interrupted checkpoint may be resumed with another worker. Blocked
    // and Escalated are policy/human holds, not reassignment states.
    reassign: status === 'Working'
      || status === 'ChangesRequested'
      || (status === 'Interrupted'
        && (interruptedFromStatus === 'Working' || interruptedFromStatus === 'ChangesRequested')),
  };
}
