import type { StepResult } from '../types/generated';

const IN_FLIGHT = ['Pending', 'Running', 'WaitingApproval', 'WaitingQuota'];

/** KT-2359 — the step a live run is on. The runner persists an in-flight row
 *  before each step and replaces it in place, so a trailing in-flight row
 *  names the step. Between two steps it is the one after the last recorded,
 *  found by name so a Goto loop does not overshoot. */
export function liveStepName(
  results: Pick<StepResult, 'step_name' | 'status'>[],
  steps: { name: string }[],
): string | null {
  const last = results[results.length - 1];
  if (!last) return steps[0]?.name ?? null;
  if (IN_FLIGHT.includes(last.status)) return last.step_name;
  const at = steps.findIndex(s => s.name === last.step_name);
  return (at >= 0 ? steps[at + 1] : steps[results.length])?.name ?? null;
}

/** The in-flight row of the step a live run is on, if the runner wrote it. */
export function liveStepResult<T extends Pick<StepResult, 'step_name' | 'status'>>(
  results: T[],
  name: string | null,
): T | undefined {
  const last = results[results.length - 1];
  return last && last.step_name === name && IN_FLIGHT.includes(last.status) ? last : undefined;
}
