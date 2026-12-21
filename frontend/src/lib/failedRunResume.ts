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

/** KT-2088 — the failed step a Failed run resumes from, while it keeps what that
 *  needs; `null` for any other run (a child, a batch, an expired one). */
export function resumableFailure(run: ResumeState): { step_name: string } | null {
  if (run.status !== 'Failed' || run.run_type === 'batch' || run.parent_run_id) return null;
  const raw = run.state?.[RESUMABLE_FAILURE_STATE_KEY];
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as { step_name?: unknown };
    return typeof parsed.step_name === 'string' ? { step_name: parsed.step_name } : null;
  } catch {
    return null;
  }
}
