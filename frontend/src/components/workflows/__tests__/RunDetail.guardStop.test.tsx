// A run stopped on purpose by a guard says which guard stopped it and why,
// at run level, instead of leaving it to the step list.

import { describe, it, expect, vi } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { RunStatus, StepResult, WorkflowRun } from '../../../types/generated';

vi.mock('../../../lib/api', () => buildApiMock());

import { RunDetail } from '../RunDetail';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({ t, tp: t }),
}));

const step = (step_name: string, status: RunStatus, output: string, condition_result?: string): StepResult => ({
  step_name, status, output, tokens_used: 0, duration_ms: 600, is_rollback: false,
  ...(condition_result !== undefined && { condition_result }),
});

const mkRun = (status: RunStatus, step_results: StepResult[]): WorkflowRun => ({
  id: 'run-1',
  workflow_id: 'wf-1',
  status,
  trigger_context: null,
  step_results,
  tokens_used: 0,
  shadow_tokens_used: 0,
  workspace_path: null,
  started_at: '2026-12-05T08:00:00Z',
  finished_at: '2026-12-05T08:00:05Z',
  run_type: 'linear', batch_total: 0, batch_completed: 0, batch_failed: 0, batch_no_response: 0,
  batch_name: null, parent_run_id: null, state: {}, produced_branches: [],
});

describe('RunDetail — stopped by a guard', () => {
  it('names the step whose Guard rule stopped the run and shows its output, signals left out', () => {
    const output = ['NON MERGEABLE', '', 'conflict in src/a.rs', '[SIGNAL: exit_2]',
      'l3', 'l4', 'l5', 'l6', 'l7', 'l8'].join('\n');
    render(<RunDetail run={mkRun('StoppedByGuard', [
      step('fetch', 'Success', 'ok'),
      step('mergeable', 'StoppedByGuard', output, 'Guard'),
    ])} onDelete={() => {}} />);

    const notice = screen.getByTestId('wf-guard-stop');
    expect(within(notice).getByText('wf.guards.stoppedBy.title')).toBeInTheDocument();
    expect(notice.textContent).toContain('wf.guards.stoppedBy.step:mergeable');
    const pre = notice.querySelector('pre');
    expect(pre?.textContent).toBe('NON MERGEABLE\nconflict in src/a.rs\nl3\nl4\nl5\nl6');
    expect(notice.textContent).not.toContain('[SIGNAL:');
    expect(notice.textContent).toContain('wf.guards.stoppedBy.moreLines:2');
  });

  it('reads an engine guard in plain words', () => {
    render(<RunDetail run={mkRun('StoppedByGuard', [
      step('loop', 'Success', 'ok'),
      step('__guard_loop_detection__', 'StoppedByGuard',
        "Stopped by LoopDetection guard: step 'loop' visited 4 times (limit 3)"),
    ])} onDelete={() => {}} />);
    expect(screen.getByTestId('wf-guard-stop').textContent)
      .toContain('wf.guards.stoppedBy.loopDetection:loop,4');
  });

  it('reads the Timeout guard fired mid-step as a timeout, never as a Guard rule', () => {
    render(<RunDetail run={mkRun('StoppedByGuard', [
      step('implement', 'StoppedByGuard', "Step 'implement' stopped by workflow Timeout guard after 3605s (limit 3600s)."),
    ])} onDelete={() => {}} />);
    const notice = screen.getByTestId('wf-guard-stop');
    expect(notice.textContent).toContain('wf.guards.stoppedBy.timeout:3600');
    expect(notice.textContent).not.toContain('wf.guards.stoppedBy.step');
  });

  it('says nothing for a failed run', () => {
    render(<RunDetail run={mkRun('Failed', [step('mergeable', 'Failed', 'boom')])} onDelete={() => {}} />);
    expect(screen.queryByTestId('wf-guard-stop')).toBeNull();
  });
});
