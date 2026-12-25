import type { WorkflowRun } from '../types/generated';

/** KT-2088 — the run-state key of a Failed run that can resume from its failed step. */
export const RESUMABLE_FAILURE_STATE_KEY = '__kronn.resumable_failure';
const UNCERTAIN_SIDE_EFFECT_STATE_KEY = '__kronn.uncertain_side_effect';

export type UncertainSideEffectIntent = {
  step_name: string;
  step_type: string;
};

type ResumeState = Pick<WorkflowRun, 'status' | 'state' | 'run_type' | 'parent_run_id'>;

/** The step a run would replay, when it may already have had its external effect. */
export function uncertainSideEffectIntent(run: Pick<WorkflowRun, 'state'>): UncertainSideEffectIntent | null {
  const raw = run.state?.[UNCERTAIN_SIDE_EFFECT_STATE_KEY];
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<UncertainSideEffectIntent>;
    return typeof parsed.step_name === 'string' && typeof parsed.step_type === 'string'
      ? { step_name: parsed.step_name, step_type: parsed.step_type }
      : null;
  } catch {
    // A malformed reserved marker is still uncertain. Do not silently render
    // the ordinary resume path just because its diagnostic payload is damaged.
    return { step_name: '?', step_type: '?' };
  }
}

/** KT-2088 — replaying a SubWorkflow step runs its sub-workflows' steps again. */
export function isSubWorkflowIntent(intent: UncertainSideEffectIntent): boolean {
  return intent.step_type === 'SubWorkflow';
}

/** KT-2088 — the failed step a Failed run resumes from, and the failure it
 *  is (`occurrence`, sent with the resume so it never acts on a later one), while
 *  the run keeps what that needs; `null` for any other run. */
export function resumableFailure(run: ResumeState): { step_name: string; occurrence: string | null } | null {
  if (run.status !== 'Failed' || run.run_type === 'batch' || run.parent_run_id) return null;
  const raw = run.state?.[RESUMABLE_FAILURE_STATE_KEY];
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as { step_name?: unknown; occurrence?: unknown };
    if (typeof parsed.step_name !== 'string') return null;
    const occurrence = typeof parsed.occurrence === 'string' && parsed.occurrence ? parsed.occurrence : null;
    return { step_name: parsed.step_name, occurrence };
  } catch {
    return null;
  }
}

/** KT-2088 — whether a finished run may start again from the beginning, as a new run. */
export function canRelaunch(run: Pick<WorkflowRun, 'status' | 'run_type' | 'parent_run_id' | 'relaunched_as_run_id'>): boolean {
  // Relaunched already: the chain goes on from its last run.
  return !run.relaunched_as_run_id && ['Failed', 'Cancelled', 'StoppedByGuard'].includes(run.status)
    && run.run_type !== 'batch' && run.run_type !== 'subworkflow' && !run.parent_run_id;
}

/** KT-2088 — the resume request of a run: a Failed one names the failure read. */
export function resumeRequest(
  run: ResumeState,
  retryUncertainEffect: boolean,
): { retry_uncertain_effect: boolean; failure_occurrence?: string } {
  const occurrence = resumableFailure(run)?.occurrence;
  return occurrence
    ? { retry_uncertain_effect: retryUncertainEffect, failure_occurrence: occurrence }
    : { retry_uncertain_effect: retryUncertainEffect };
}
