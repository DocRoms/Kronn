import { describe, it, expect } from 'vitest';
import { runGuardStop } from '../guardStop';
import type { RunStatus, StepResult } from '../../types/generated';

const step = (step_name: string, status: RunStatus, output: string, condition_result?: string): StepResult => ({
  step_name, status, output, tokens_used: 0, duration_ms: 0, is_rollback: false,
  ...(condition_result !== undefined && { condition_result }),
});

describe('runGuardStop', () => {
  it('reads the timeout and LLM-call guards from their message', () => {
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [
      step('__guard_timeout__', 'StoppedByGuard', 'Stopped by Timeout guard: 3605s elapsed (limit 3600s)'),
    ] })).toEqual({ kind: 'timeout', limitSecs: '3600' });
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [
      step('__guard_max_llm_calls__', 'StoppedByGuard', 'Stopped by MaxLlmCalls guard: 51 LLM calls (limit 50)'),
    ] })).toEqual({ kind: 'maxLlmCalls', calls: '51', limit: '50' });
  });

  it('reads an Exec step from its envelope: summary, stdout and stderr, never the JSON', () => {
    const output = 'exit 2 — 9 ms\n\n---STEP_OUTPUT---\n'
      + JSON.stringify({ data: { exit_code: 2, stdout: 'NON MERGEABLE\nconflict in a.rs\n', stderr: 'gate: stop' }, status: 'OK', summary: 'exit 2 — 9 ms' })
      + '\n---END_STEP_OUTPUT---\n[SIGNAL: OK]\n[SIGNAL: exit_2]';
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [step('mergeable', 'StoppedByGuard', output, 'Guard')] }))
      .toEqual({ kind: 'step', stepName: 'mergeable', lines: ['exit 2 — 9 ms', 'NON MERGEABLE', 'conflict in a.rs', 'gate: stop'], moreLines: 0 });
  });

  it('reads an agent step as its prose, the envelope set aside', () => {
    const output = 'BLOCAGE: the ticket has no fix version\n---STEP_OUTPUT---\n{"ok":false}\n---END_STEP_OUTPUT---\n[SIGNAL: BLOCAGE]';
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [step('mep', 'StoppedByGuard', output, 'Guard')] }))
      .toEqual({ kind: 'step', stepName: 'mep', lines: ['BLOCAGE: the ticket has no fix version'], moreLines: 0 });
  });

  it('reads the Timeout guard fired mid-step as a timeout, not as a Guard rule', () => {
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [
      step('implement', 'StoppedByGuard', "Step 'implement' stopped by workflow Timeout guard after 3605s (limit 3600s)."),
    ] })).toEqual({ kind: 'timeout', limitSecs: '3600' });
  });

  it('keeps the words of a step stopped by the engine without a Guard rule', () => {
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [
      step('implement', 'StoppedByGuard', ' Stopped by the engine. '),
    ] })).toEqual({ kind: 'engine', message: 'Stopped by the engine.' });
  });

  it('reads an Exec step whose envelope is not JSON as the envelope itself', () => {
    const output = '---STEP_OUTPUT---\nNON MERGEABLE\n---END_STEP_OUTPUT---\n[SIGNAL: exit_2]';
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [step('gate', 'StoppedByGuard', output, 'Guard')] }))
      .toEqual({ kind: 'step', stepName: 'gate', lines: ['NON MERGEABLE'], moreLines: 0 });
  });

  it('keeps the words of an engine guard it has no sentence for', () => {
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [
      step('__guard_llm_calls_unrecorded__', 'StoppedByGuard', ' Calls could not be recorded. '),
    ] })).toEqual({ kind: 'engine', message: 'Calls could not be recorded.' });
  });

  it('is null when the run did not stop on a guard or no step carries the stop', () => {
    expect(runGuardStop({ status: 'Failed', step_results: [step('a', 'StoppedByGuard', 'x')] })).toBeNull();
    expect(runGuardStop({ status: 'StoppedByGuard', step_results: [step('a', 'Success', 'x')] })).toBeNull();
  });
});
