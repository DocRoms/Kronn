import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AutoDisabledWorkflow, PendingApprovalLine } from '../../../types/generated';
import { ApiRequestError } from '../../../lib/apiRequestError';

const api = vi.hoisted(() => ({ autoDisabled: vi.fn(), reenable: vi.fn(), get: vi.fn(), update: vi.fn(), approveLines: vi.fn() }));
vi.mock('../../../lib/api', () => ({ workflows: api }));
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: unknown[]) => [key, ...args].join('|'),
    locale: 'en',
    tp: (key: string, count: number, ...args: unknown[]) => [key, count, ...args].join('|'),
  }),
}));

import { DisabledWorkflowsReview } from '../DisabledWorkflowsReview';

const imported = (id: string, name: string, extra: Partial<AutoDisabledWorkflow> = {}): AutoDisabledWorkflow => ({
  id, name, project_id: null, trigger: { type: 'Manual' }, reason: 'imported',
  disabled_at: '2026-12-10T09:00:00Z', disabled_by: 'import', summary: 'imported from an artifact',
  enabled: false, pending_lines: [], unlisted_approvals: 0, sub_workflow_ids: [], ...extra,
});

describe('DisabledWorkflowsReview (KT-2324)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal('confirm', vi.fn(() => true));
  });
  afterEach(() => vi.unstubAllGlobals());

  it('reviews only the workflows of its scope, with their sub-workflows', async () => {
    api.autoDisabled.mockResolvedValue([
      imported('wf-add', 'Ma Todo — ajouter', { sub_workflow_ids: ['wf-child'] }),
      imported('wf-child', 'Ma Todo — enfant'),
      imported('wf-elsewhere', 'Autre page — ajouter'),
    ]);
    render(<DisabledWorkflowsReview workflowIds={['wf-add', 'wf-refresh']} banner={count => `banner ${count}`} />);
    expect(await screen.findByTestId('auto-disabled-banner')).toHaveTextContent('banner 2');
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    expect(screen.getByTestId('auto-disabled-panel')).toHaveTextContent('Ma Todo — ajouter');
    expect(screen.getByTestId('auto-disabled-panel')).not.toHaveTextContent('Autre page');
  });

  it('enables nothing on its own, and only what the human confirms', async () => {
    api.autoDisabled.mockResolvedValueOnce([imported('wf-add', 'Ma Todo — ajouter'), imported('wf-move', 'Ma Todo — déplacer')]);
    api.reenable.mockResolvedValue([]);
    const onEnabled = vi.fn();
    render(<DisabledWorkflowsReview workflowIds={['wf-add', 'wf-move']} banner={count => `banner ${count}`} onEnabled={onEnabled} />);
    await screen.findByTestId('auto-disabled-banner');
    expect(api.reenable).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    api.autoDisabled.mockResolvedValue([]);
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.reenableAll' }));
    // KT-2324 — the app's dialog asks first.
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmAll|2');
    expect(api.reenable).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.autoDisabled.reenableAll' }));
    await waitFor(() => expect(api.reenable).toHaveBeenCalledWith(['wf-add', 'wf-move']));
    expect(await screen.findByRole('status')).toHaveTextContent('wf.autoDisabled.reenabled|2');
    // The list is read again after the status: the banner goes once it answers.
    await waitFor(() => expect(screen.queryByTestId('auto-disabled-banner')).not.toBeInTheDocument());
    expect(onEnabled).toHaveBeenCalledTimes(1);
  });

  // KT-2339 — a schedule Kronn paused for a foreach without a worktree: one
  // click requires isolation and enables it; a refusal is worded, not raw.
  it('requires isolation and enables a paused schedule in one click', async () => {
    const paused = imported('wf-fan', 'Revue nocturne', {
      trigger: { type: 'Cron', schedule: '0 3 * * *' }, reason: 'repeated_failure', disabled_by: 'Kronn',
      summary: 'paused before its scheduled run: sub_workflow_foreach_needs_worktree',
    });
    api.autoDisabled.mockResolvedValue([paused]);
    api.get.mockResolvedValue({ id: 'wf-fan', workspace_config: null });
    api.update.mockResolvedValue({});
    api.reenable.mockResolvedValue([]);
    render(<DisabledWorkflowsReview workflowIds={['wf-fan']} banner={count => `banner ${count}`} />);
    fireEvent.click(await screen.findByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    fireEvent.click(screen.getByTestId('auto-disabled-require-isolation'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmScheduledTitle|Revue nocturne');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.autoDisabled.reenable' }));
    await waitFor(() => expect(api.reenable).toHaveBeenCalledWith(['wf-fan']));
    expect(api.update).toHaveBeenCalledWith('wf-fan', { workspace_config: { hooks: {}, require_isolation: true } });
    expect(await screen.findByRole('status')).toHaveTextContent('wf.autoDisabled.reenabled|1');
  });

  it('words the refusal when the schedule still cannot run', async () => {
    const { ApiRequestError } = await import('../../../lib/apiRequestError');
    const paused = imported('wf-fan', 'Revue nocturne', {
      reason: 'repeated_failure', disabled_by: 'Kronn',
      summary: 'paused after 3 scheduled runs failed: sub_workflow_foreach_needs_worktree',
    });
    api.autoDisabled.mockResolvedValue([paused]);
    api.get.mockResolvedValue({ id: 'wf-fan', workspace_config: null });
    api.update.mockRejectedValue(new ApiRequestError(
      'Étape Sous-workflow « review_each » : sa boucle foreach lit un fichier du worktree…', 'sub_workflow_foreach_needs_worktree',
      { error_params: { step: 'review_each' } },
    ));
    render(<DisabledWorkflowsReview workflowIds={['wf-fan']} banner={count => `banner ${count}`} />);
    fireEvent.click(await screen.findByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    fireEvent.click(screen.getByTestId('auto-disabled-require-isolation'));
    expect(await screen.findByRole('status')).toHaveTextContent('refusal.subWorkflowForeachNeedsWorktree|review_each');
    expect(api.reenable).not.toHaveBeenCalled();
  });

  // KT-2152 — « Tout réactiver » over lines of several workflows: one request,
  // so one strong-confirmation code, not one per workflow.
  it('approves every shown line and enables the workflows in one request', async () => {
    const pending = (workflow_id: string, approval_hash: string): PendingApprovalLine => ({
      workflow_id, workflow_name: workflow_id, sub_workflow: false, step: 'plan', on_failure: false,
      phase: 'main', line: 'terraform plan {{x}}', approval_hash,
    });
    const items = [
      imported('wf-a', 'A', { pending_lines: [pending('wf-a', 'h-a')] }),
      imported('wf-b', 'B', { pending_lines: [pending('wf-b', 'h-b')] }),
      imported('wf-c', 'C', { pending_lines: [pending('wf-c', 'h-c')] }),
    ];
    api.autoDisabled.mockResolvedValue(items);
    api.approveLines.mockResolvedValue([]);
    render(<DisabledWorkflowsReview workflowIds={['wf-a', 'wf-b', 'wf-c']} banner={count => `banner|${count}`} />);
    fireEvent.click(await screen.findByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.reenableAll' }));
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.approveAll|3' }));
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.autoDisabled.approveAll|3' }));
    await waitFor(() => expect(api.approveLines).toHaveBeenCalledTimes(1));
    expect(api.approveLines.mock.calls[0][0].lines.map((l: { approval_hash: string }) => l.approval_hash)).toEqual(['h-a', 'h-b', 'h-c']);
    expect(api.approveLines.mock.calls[0][0].ids).toEqual(['wf-a', 'wf-b', 'wf-c']);
    expect(await screen.findByRole('status')).toHaveTextContent('wf.autoDisabled.approvedToast|3');
    expect(api.update).not.toHaveBeenCalled();
    expect(api.reenable).not.toHaveBeenCalled();
  });

  it('says the lines changed when the server refuses the list it was shown', async () => {
    const line: PendingApprovalLine = {
      workflow_id: 'wf-a', workflow_name: 'A', sub_workflow: false, step: 'plan', on_failure: false,
      phase: 'main', line: 'terraform plan {{x}}', approval_hash: 'h-a',
    };
    api.autoDisabled.mockResolvedValue([imported('wf-a', 'A', { pending_lines: [line] })]);
    api.approveLines.mockRejectedValue(new ApiRequestError('moved', 'changed_meanwhile'));
    render(<DisabledWorkflowsReview workflowIds={['wf-a']} banner={count => `banner|${count}`} />);
    fireEvent.click(await screen.findByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    fireEvent.click(screen.getByText('wf.autoDisabled.approveAndReenable|1'));
    expect(await screen.findByRole('status')).toHaveTextContent('wf.autoDisabled.changed');
    expect(api.approveLines).toHaveBeenCalledTimes(1);
  });

  it('words a step the review cannot approve in the interface language', async () => {
    const line: PendingApprovalLine = {
      workflow_id: 'wf-a', workflow_name: 'A', sub_workflow: false, step: 'plan', on_failure: false,
      phase: 'main', line: 'bash scripts/plan.sh {{x}}', approval_hash: 'h-a',
    };
    api.autoDisabled.mockResolvedValue([imported('wf-a', 'A', { pending_lines: [line] })]);
    api.approveLines.mockRejectedValue(new ApiRequestError('needs the editor', 'approval_needs_editor', {
      success: false, error: 'needs the editor', error_code: 'approval_needs_editor',
      error_params: { workflow: 'A', step: 'plan' },
    }));
    render(<DisabledWorkflowsReview workflowIds={['wf-a']} banner={count => `banner|${count}`} />);
    fireEvent.click(await screen.findByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    fireEvent.click(screen.getByText('wf.autoDisabled.approveAndReenable|1'));
    expect(await screen.findByRole('status')).toHaveTextContent('refusal.approvalNeedsEditor|A|plan');
  });

  it('shows nothing when none of its workflows is disabled', async () => {
    api.autoDisabled.mockResolvedValue([imported('wf-elsewhere', 'Autre')]);
    const { container } = render(<DisabledWorkflowsReview workflowIds={['wf-add']} banner={() => 'banner'} />);
    await waitFor(() => expect(api.autoDisabled).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });
});
