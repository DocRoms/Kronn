import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import type { RelaunchPlan, WorkflowRun } from '../../../types/generated';

const api = vi.hoisted(() => ({ relaunchPlan: vi.fn(), relaunchRun: vi.fn(), get: vi.fn() }));
vi.mock('../../../lib/api', () => buildApiMock({ workflows: api as never }));
const t = (key: string, ...args: (string | number)[]) => (args.length > 0 ? `${key}:${args.join(',')}` : key);
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({ t, tp: t, locale: 'en' }),
}));

import { canRelaunch } from '../../../lib/failedRunResume';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { RelaunchRunButton } from '../RelaunchRunButton';

const plan = (over: Partial<RelaunchPlan> = {}): RelaunchPlan => ({
  workflow_id: 'wf', values: { ticket: 'KT-1' }, hidden: [], gone: [], trigger_fields: [], effects: [], ...over,
});
const variable = (name: string, over = {}) => ({
  name, label: name, placeholder: '', required: true, allow_manual_override: false, ...over,
});

async function open(onRelaunched = vi.fn()) {
  render(<RelaunchRunButton runId="run-1" onRelaunched={onRelaunched} />);
  fireEvent.click(screen.getByTestId('relaunch-run'));
  return screen.findByTestId('relaunch-run-dialog');
}

describe('RelaunchRunButton (KT-2088)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.get.mockResolvedValue({ id: 'wf', steps: [], variables: [variable('ticket')] });
    api.relaunchPlan.mockResolvedValue(plan());
    api.relaunchRun.mockResolvedValue({ run_id: 'run-2', workflow_id: 'wf', relaunched_from_run_id: 'run-1' });
  });

  it('shows the values of the run, sends the edited ones once, and gives the new run', async () => {
    const onRelaunched = vi.fn();
    const dialog = await open(onRelaunched);
    expect(api.relaunchRun).not.toHaveBeenCalled();
    const field = within(dialog).getByRole('textbox', { name: 'ticket' });
    expect(field).toHaveValue('KT-1');
    fireEvent.change(field, { target: { value: 'KT-2' } });
    const launch = within(dialog).getByRole('button', { name: 'wf.relaunch.confirm' });
    fireEvent.click(launch);
    fireEvent.click(launch);
    await waitFor(() => expect(onRelaunched).toHaveBeenCalledWith('run-2'));
    expect(api.relaunchRun).toHaveBeenCalledTimes(1);
    expect(api.relaunchRun).toHaveBeenCalledWith('run-1', { variables: { ticket: 'KT-2' }, effects_confirmed: false });
    expect(screen.queryByTestId('relaunch-run-dialog')).toBeNull();
  });

  it('names the steps that may act twice before confirming them', async () => {
    api.relaunchPlan.mockResolvedValue(plan({ effects: [{ step_name: 'announce', step_type: 'Notify' }] }));
    const dialog = await open();
    expect(within(dialog).getByTestId('relaunch-run-effects')).toHaveTextContent('announce');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.relaunch.confirmEffects' }));
    await waitFor(() => expect(api.relaunchRun).toHaveBeenCalledWith(
      'run-1', { variables: { ticket: 'KT-1' }, effects_confirmed: true },
    ));
  });

  it('never shows a secret value, and gives the same one again when left empty', async () => {
    api.get.mockResolvedValue({ id: 'wf', steps: [], variables: [variable('ticket'), variable('api_token')] });
    api.relaunchPlan.mockResolvedValue(plan({ hidden: ['api_token'] }));
    const dialog = await open();
    expect(within(dialog).getByRole('textbox', { name: 'api_token' })).toHaveValue('');
    expect(dialog).toHaveTextContent('wf.relaunch.hiddenValue');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.relaunch.confirm' }));
    await waitFor(() => expect(api.relaunchRun).toHaveBeenCalledWith(
      'run-1', { variables: { ticket: 'KT-1' }, effects_confirmed: false },
    ));
  });

  it('asks again for a value Kronn no longer keeps', async () => {
    api.relaunchPlan.mockResolvedValue(plan({ values: {}, gone: ['ticket'] }));
    const dialog = await open();
    expect(dialog).toHaveTextContent('wf.relaunch.goneValue');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.relaunch.confirm' }));
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('wf.launchModalRequired:1,ticket');
    expect(api.relaunchRun).not.toHaveBeenCalled();
  });

  it.each([
    ['kept', { values: { current_task: '{"number":42}' } }, '{"number":42}'],
    ['no longer kept', { values: {}, gone: ['current_task'] }, ''],
    ['secret', { values: {}, hidden: ['current_task'] }, ''],
  ])('lets the reader edit the item of a manual launch, %s', async (_case, over, shown) => {
    api.get.mockResolvedValue({
      id: 'wf', variables: [],
      steps: [{ name: 'ask', step_type: { type: 'Gate' }, gate_message: '[{{current_task.number}}]' }],
    });
    api.relaunchPlan.mockResolvedValue(plan(over));
    const dialog = await open();
    const fields = within(dialog).getAllByRole('textbox');
    expect(fields).toHaveLength(1);
    expect(fields[0]).toHaveAccessibleName('current_task');
    expect(fields[0]).toHaveValue(shown);
    fireEvent.change(fields[0]!, { target: { value: '{"number":43}' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.relaunch.confirm' }));
    await waitFor(() => expect(api.relaunchRun).toHaveBeenCalledWith(
      'run-1', { variables: { current_task: '{"number":43}' }, effects_confirmed: false },
    ));
  });

  it('keeps the dialog and says why a launch is refused', async () => {
    api.relaunchRun.mockRejectedValue(new ApiRequestError('running', 'run_relaunch_already', {
      error_code: 'run_relaunch_already', error_params: { run_id: 'run-2' },
    }));
    const onRelaunched = vi.fn();
    const dialog = await open(onRelaunched);
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.relaunch.confirm' }));
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('refusal.runRelaunchAlready');
    expect(onRelaunched).not.toHaveBeenCalled();
  });

  it('is offered for a finished run of its own that did not succeed', () => {
    const run = (over: Partial<WorkflowRun>) => canRelaunch({
      status: 'Failed', run_type: 'linear', parent_run_id: null, ...over,
    });
    expect(run({})).toBe(true);
    expect(run({ status: 'Cancelled' })).toBe(true);
    expect(run({ status: 'StoppedByGuard' })).toBe(true);
    for (const status of ['Success', 'Running', 'WaitingApproval', 'Interrupted'] as const) {
      expect(run({ status })).toBe(false);
    }
    expect(run({ run_type: 'batch' })).toBe(false);
    expect(run({ parent_run_id: 'parent' })).toBe(false);
    expect(run({ relaunched_as_run_id: 'run-2' })).toBe(false);
  });
});
