import type { StepResult } from '../types/generated';

/** KT-2175 — what the rule of a Routed step did: the exit code its runner
 *  signal names (null when the error was not an exit), and the Goto target
 *  (null for a Skip). */
export interface RoutedOutcome {
  exitCode: number | null;
  target: string | null;
}

export function routedOutcome(sr: Pick<StepResult, 'status' | 'output' | 'condition_result'>): RoutedOutcome | null {
  if (sr.status !== 'Routed') return null;
  const exits = [...sr.output.matchAll(/\[SIGNAL: exit_(\d+)\]/g)];
  const last = exits[exits.length - 1];
  const cr = sr.condition_result ?? '';
  return {
    exitCode: last ? Number(last[1]) : null,
    target: cr.startsWith('Goto:') ? cr.slice(5) : null,
  };
}

/** A step that ran to its end: succeeded, failed, or routed by its rule. */
export function isFinishedStep(step: Pick<StepResult, 'status'>): boolean {
  return step.status === 'Success' || step.status === 'Failed' || step.status === 'Routed';
}
