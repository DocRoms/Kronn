// KT-2175 — a step whose error its own on_result rule routed reads as a
// neutral routed outcome naming the exit and the target, never as Failed.

import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { WorkflowRun, StepResult } from '../../../types/generated';
import { isFinishedStep, routedOutcome } from '../../../lib/routedStep';

vi.mock('../../../lib/api', () => buildApiMock());

import { RunDetail } from '../RunDetail';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t }),
}));

const exitOutput = (code: number) =>
  `exit ${code} — 40 ms\n\n---STEP_OUTPUT---\n{}\n---END_STEP_OUTPUT---\n[SIGNAL: ERROR]\n[SIGNAL: exit_${code}]`;

const mkResult = (over: Partial<StepResult>): StepResult => ({
  step_name: 'file_queue',
  status: 'Routed',
  output: exitOutput(3),
  tokens_used: 0,
  duration_ms: 40,
  condition_result: 'Goto:index_passes',
  is_rollback: false,
  ...over,
});

const mkRun = (steps: StepResult[]): WorkflowRun => ({
  id: 'run-1',
  workflow_id: 'wf-1',
  status: 'Success',
  trigger_context: null,
  step_results: steps,
  tokens_used: 0,
  shadow_tokens_used: 0,
  workspace_path: null,
  started_at: '2026-11-30T16:40:00Z',
  finished_at: '2026-11-30T16:40:01Z',
  run_type: 'linear', batch_total: 0, batch_completed: 0, batch_failed: 0, batch_no_response: 0,
  batch_name: null, parent_run_id: null, state: {}, produced_branches: [],
});

describe('routedOutcome', () => {
  it('reads the exit code and the Goto target of a Routed step only', () => {
    expect(routedOutcome(mkResult({}))).toEqual({ exitCode: 3, target: 'index_passes' });
    expect(routedOutcome(mkResult({ condition_result: 'Skip' }))).toEqual({ exitCode: 3, target: null });
    expect(routedOutcome(mkResult({ output: 'agent error\n[SIGNAL: ERROR]' }))).toEqual({ exitCode: null, target: 'index_passes' });
    expect(routedOutcome(mkResult({ status: 'Failed' }))).toBeNull();
  });

  it('counts a routed step as finished', () => {
    expect(isFinishedStep({ status: 'Routed' })).toBe(true);
    expect(isFinishedStep({ status: 'Running' })).toBe(false);
  });
});

describe('RunDetail — a routed step (KT-2175)', () => {
  it('shows the exit and its target in a neutral badge, not the Goto condition', () => {
    render(<RunDetail run={mkRun([mkResult({})])} onDelete={() => {}} />);
    const badge = screen.getByTestId('wf-step-routed');
    expect(badge).toHaveTextContent('wf.run.routedExitGoto:3,index_passes');
    expect(badge).toHaveAttribute('data-action', 'routed');
    expect(badge).toHaveAttribute('title', 'wf.run.routedHint');
    expect(screen.queryByText(/Goto →/)).not.toBeInTheDocument();
  });

  it('names a skip, and reads Routed instead of Failed in the expanded step', () => {
    render(<RunDetail run={mkRun([mkResult({ condition_result: 'Skip', output: exitOutput(5) })])} onDelete={() => {}} />);
    expect(screen.getByTestId('wf-step-routed')).toHaveTextContent('wf.run.routedExitSkip:5');
    fireEvent.click(screen.getByRole('button', { name: /file_queue/ }));
    expect(screen.getByText('run.status.routed')).toBeInTheDocument();
    expect(screen.queryByText('Failed')).not.toBeInTheDocument();
  });

  it('keeps a failed step with a Stop rule as a failure', () => {
    render(<RunDetail run={mkRun([mkResult({ status: 'Failed', condition_result: 'Stop' })])} onDelete={() => {}} />);
    expect(screen.queryByTestId('wf-step-routed')).not.toBeInTheDocument();
    expect(screen.getByText('Stop')).toBeInTheDocument();
  });
});
