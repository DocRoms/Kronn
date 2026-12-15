// KT-2359 — a live run names the step the runner holds in flight, never the
// one after it.

import { describe, it, expect, vi } from 'vitest';
import { render } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { WorkflowRun, WorkflowStep, StepResult } from '../../../types/generated';
import { liveStepName, liveStepResult } from '../../../lib/liveStep';

vi.mock('../../../lib/api', () => buildApiMock());

import { RunDetail } from '../RunDetail';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t }),
}));

const step = (name: string, type: string): WorkflowStep =>
  ({ name, step_type: { type } } as unknown as WorkflowStep);

const result = (step_name: string, status: StepResult['status'], started_at?: string): StepResult => ({
  step_name,
  status,
  output: '',
  tokens_used: 0,
  duration_ms: status === 'Running' ? 0 : 600,
  started_at,
  is_rollback: false,
} as unknown as StepResult);

const run = (steps: StepResult[]): WorkflowRun => ({
  id: 'run-1',
  workflow_id: 'wf-1',
  status: 'Running',
  trigger_context: null,
  step_results: steps,
  tokens_used: 0,
  shadow_tokens_used: 0,
  workspace_path: null,
  started_at: '2026-12-11T07:50:00Z',
  finished_at: null,
  run_type: 'linear', batch_total: 0, batch_completed: 0, batch_failed: 0, batch_no_response: 0,
  batch_name: null, parent_run_id: null, state: {}, produced_branches: [],
} as unknown as WorkflowRun);

const STEPS = [step('file_queue', 'Exec'), step('review_each', 'Agent'), step('index_passes', 'Exec')];

describe('liveStepName', () => {
  it('names the trailing in-flight row, else the step after the last recorded one', () => {
    expect(liveStepName([], STEPS)).toBe('file_queue');
    expect(liveStepName([result('file_queue', 'Success'), result('review_each', 'Running')], STEPS)).toBe('review_each');
    expect(liveStepName([result('file_queue', 'Success'), result('review_each', 'WaitingApproval')], STEPS)).toBe('review_each');
    expect(liveStepName([result('file_queue', 'Success')], STEPS)).toBe('review_each');
    // A Goto loop recorded file_queue twice: the next step is still review_each.
    expect(liveStepName([result('file_queue', 'Success'), result('review_each', 'Success'), result('file_queue', 'Success')], STEPS)).toBe('review_each');
  });

  it('gives the in-flight row of that step only', () => {
    const running = result('review_each', 'Running', '2026-12-11T07:51:48Z');
    expect(liveStepResult([result('file_queue', 'Success'), running], 'review_each')).toBe(running);
    expect(liveStepResult([result('file_queue', 'Success'), running], 'index_passes')).toBeUndefined();
    expect(liveStepResult([result('review_each', 'Success')], 'review_each')).toBeUndefined();
  });
});

describe('RunDetail — the live step list (KT-2359)', () => {
  it('shows the step the runner holds in flight as running, and the next one as waiting', () => {
    const { container } = render(
      <RunDetail
        run={run([result('file_queue', 'Success'), result('review_each', 'Running', '2026-12-11T07:51:48Z')])}
        workflowSteps={STEPS}
        onDelete={() => {}}
      />,
    );
    const live = container.querySelectorAll('.wf-live-step-status');
    expect(live).toHaveLength(1);
    expect(live[0].closest('div')).toHaveTextContent('review_each');
    expect(live[0]).toHaveTextContent('wf.liveStep.agent');
    expect(container.textContent).not.toContain('wf.liveStep.exec');
  });
});

describe('RunDetail — interrupted history', () => {
  it('explains a retained failure without expanding an empty step', () => {
    const last = { ...result('review_each', 'Interrupted'), terminal_stop: 'Worktree missing.' };
    const history = { ...run([last]), status: 'Failed' as const };
    const { getByTestId, container } = render(<RunDetail run={history} onDelete={() => {}} />);
    const note = getByTestId('wf-terminal-stop');
    expect(note).toHaveTextContent('review_each');
    expect(note).toHaveTextContent('Worktree missing.');
    expect(container.querySelector('.wf-live-step-status')).toBeNull();
  });

  it('explains an expired resume window before opening the technical details', () => {
    const last = { ...result('check', 'Interrupted'),
      terminal_stop: 'Settled by run retention: interrupted and never resumed; nobody resumed it within the interrupted-run lifetime (server.interrupted_worktree_ttl_days).' };
    const history = { ...run([last]), status: 'Failed' as const };
    const { getByTestId } = render(<RunDetail run={history} onDelete={() => {}} />);
    const note = getByTestId('wf-terminal-stop');
    expect(note).toHaveTextContent('wf.run.resumeExpired');
    expect(note.querySelector('details')).toHaveTextContent(last.terminal_stop);
  });

  it('distinguishes an interrupted run from a permanent failure', () => {
    const history = { ...run([result('review_each', 'Interrupted')]), status: 'Interrupted' as const };
    const { getByTestId } = render(<RunDetail run={history} onDelete={() => {}} />);
    expect(getByTestId('wf-terminal-stop')).toHaveTextContent('wf.run.interruption');
  });
});
