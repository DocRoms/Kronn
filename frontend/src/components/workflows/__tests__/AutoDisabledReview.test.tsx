import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { cleanup, render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { AutoDisabledWorkflow, PendingApprovalLine } from '../../../types/generated';

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: unknown[]) => [key, ...args].join('|'),
    locale: 'en',
    tp: (key: string, count: number, ...args: unknown[]) => [key, count, ...args].join('|'),
  }),
}));

import { AutoDisabledReview } from '../AutoDisabledReview';

const manual: AutoDisabledWorkflow = {
  id: 'wf-manual',
  name: 'Weekly digest',
  project_id: null,
  trigger: { type: 'Manual' },
  reason: 'agent_edit',
  disabled_at: '2026-10-07T09:00:00Z',
  disabled_by: 'Codex',
  summary: 'steps changed by Codex',
  enabled: false,
  pending_lines: [],
  unlisted_approvals: 0,
  sub_workflow_ids: [],
};
const cron: AutoDisabledWorkflow = {
  ...manual,
  id: 'wf-cron',
  name: 'Nightly import',
  trigger: { type: 'Cron', schedule: '0 3 * * *' },
  reason: 'imported',
  disabled_by: 'import',
  summary: 'imported from the file of « Nightly import »',
};

/** KT-2324 — the question the app's dialog asks, then the answer: its action or Cancel. */
async function answer(title: string, accept: boolean) {
  const dialog = await screen.findByRole('alertdialog');
  expect(dialog).toHaveTextContent(title);
  // The action is the dialog's last button, Cancel the one before it.
  const buttons = within(dialog).getAllByRole('button');
  fireEvent.click(accept ? buttons[buttons.length - 1] : within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
  await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
}

describe('AutoDisabledReview', () => {
  // The native confirm is never asked: every question goes through the app's dialog.
  const nativeConfirm = vi.fn(() => true);
  beforeEach(() => {
    nativeConfirm.mockClear();
    vi.stubGlobal('confirm', nativeConfirm);
  });
  afterEach(() => {
    expect(nativeConfirm).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it('keeps a workflow\'s re-enable button on its row, in a readable neutral style (KT-2324)', () => {
    render(<AutoDisabledReview items={[manual]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.details' }));
    const row = screen.getByTestId('auto-disabled-row');
    const actions = within(row).getByTestId('auto-disabled-row-actions');
    expect(actions.parentElement).toBe(row);
    expect(within(actions).getByRole('button', { name: 'wf.autoDisabled.reenable' })).toBeInTheDocument();
    const css = readFileSync(resolve(__dirname, '../AutoDisabledReview.css'), 'utf8');
    expect(css).toMatch(/\.wf-auto-disabled-row > \.wf-auto-disabled-row-actions \{[^}]*flex: 0 1 auto;/);
    expect(css).toMatch(/\.wf-auto-disabled \.wf-small-btn \{[^}]*color: var\(--kr-text-primary\);/);
  });

  it('renders nothing when no workflow was disabled by Kronn', () => {
    const { container } = render(
      <AutoDisabledReview items={[]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it('shows the count and lists each workflow with its reason, summary, author and link', () => {
    const onOpen = vi.fn();
    render(<AutoDisabledReview items={[manual, cron]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={onOpen} />);
    expect(screen.getByTestId('auto-disabled-banner')).toHaveTextContent('wf.autoDisabled.banner|2');
    expect(screen.queryByTestId('auto-disabled-panel')).not.toBeInTheDocument();

    fireEvent.click(screen.getByText('wf.autoDisabled.details'));
    const rows = screen.getAllByTestId('auto-disabled-row');
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent('wf.autoDisabled.reason.agent_edit');
    expect(rows[0]).toHaveTextContent('wf.autoDisabled.summary.changed|wf.autoDisabled.part.steps|Codex');
    expect(rows[0]).toHaveTextContent('wf.autoDisabled.byWhen|Codex|');
    expect(rows[1]).toHaveTextContent('wf.autoDisabled.reason.imported');

    fireEvent.click(screen.getByText('Weekly digest'));
    expect(onOpen).toHaveBeenCalledWith('wf-manual');
  });

  it('re-enables a manual workflow without asking, and asks first for a Cron one', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    render(<AutoDisabledReview items={[manual, cron]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
    fireEvent.click(screen.getByText('wf.autoDisabled.details'));
    const buttons = screen.getAllByText('wf.autoDisabled.reenable');

    fireEvent.click(buttons[0]);
    await waitFor(() => expect(onReenable).toHaveBeenCalledWith(['wf-manual']));
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();

    fireEvent.click(buttons[1]);
    await answer('wf.autoDisabled.confirmScheduledTitle|Nightly import', false);
    expect(onReenable).toHaveBeenCalledTimes(1);

    fireEvent.click(buttons[1]);
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmScheduled');
    expect(within(dialog).getByRole('button', { name: 'wf.autoDisabled.reenable' })).toBeInTheDocument();
    await answer('wf.autoDisabled.confirmScheduledTitle|Nightly import', true);
    await waitFor(() => expect(onReenable).toHaveBeenLastCalledWith(['wf-cron']));
  });

  it('re-enables all after a confirmation that counts the scheduled ones', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    render(<AutoDisabledReview items={[manual, cron]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
    fireEvent.click(screen.getByText('wf.autoDisabled.details'));
    fireEvent.click(screen.getByText('wf.autoDisabled.reenableAll'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmAll|2');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmAllScheduled|1');
    expect(onReenable).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.autoDisabled.reenableAll' }));
    await waitFor(() => expect(onReenable).toHaveBeenCalledWith(['wf-manual', 'wf-cron']));
  });

  it('names the one workflow it re-enables when only one is scheduled', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    render(<AutoDisabledReview items={[cron]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
    fireEvent.click(screen.getByText('wf.autoDisabled.details'));
    fireEvent.click(screen.getByText('wf.autoDisabled.reenableAll'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmScheduled');
    expect(dialog).not.toHaveTextContent('wf.autoDisabled.confirmAllScheduled');
    expect(dialog).not.toHaveTextContent('wf.autoDisabled.confirmAllApproves');
    await answer('wf.autoDisabled.confirmAll|1', true);
    await waitFor(() => expect(onReenable).toHaveBeenCalledWith(['wf-cron']));
  });

  it('re-enables nothing when « Tout réactiver » is cancelled in the dialog', async () => {
    const onReenable = vi.fn().mockResolvedValue(undefined);
    render(<AutoDisabledReview items={[manual]} onReenable={onReenable} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
    fireEvent.click(screen.getByText('wf.autoDisabled.details'));
    fireEvent.click(screen.getByText('wf.autoDisabled.reenableAll'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('wf.autoDisabled.confirmAll|1');
    expect(dialog).not.toHaveTextContent('wf.autoDisabled.confirmAllScheduled');
    await answer('wf.autoDisabled.confirmAll|1', false);
    expect(onReenable).not.toHaveBeenCalled();
  });
  describe('lines awaiting approval (KT-2127)', () => {
    const line = (over: Partial<PendingApprovalLine>): PendingApprovalLine => ({
      workflow_id: 'wf-review',
      workflow_name: 'PR Review',
      sub_workflow: false,
      step: 'validate',
      on_failure: false,
      phase: 'stdin',
      line: '{"config":{{review_config}}} '.repeat(4).trim(),
      approval_hash: 'h-validate',
      ...over,
    });
    const short = line({ step: 'write_ctx', phase: 'main', line: 'python3 write_ctx.py', approval_hash: 'h-short' });
    const long = line({});
    const inSub = line({
      workflow_id: 'wf-sub', workflow_name: 'Multi-repo selection', sub_workflow: true,
      step: 'record', phase: 'main', line: 'python3 record.py '.repeat(6).trim(), approval_hash: 'h-sub',
    });
    const reviewed: AutoDisabledWorkflow = { ...manual, id: 'wf-review', name: 'PR Review', pending_lines: [short, long, inSub] };
    const other: AutoDisabledWorkflow = {
      ...manual, id: 'wf-other', name: 'Other', pending_lines: [line({ workflow_id: 'wf-other', step: 'sanitize', approval_hash: 'h-other' })],
    };

    function setup(items: AutoDisabledWorkflow[]) {
      const handlers = { onReenable: vi.fn().mockResolvedValue(undefined), onApprove: vi.fn().mockResolvedValue(undefined), onEdit: vi.fn(), onOpen: vi.fn() };
      render(<AutoDisabledReview items={items} {...handlers} />);
      fireEvent.click(screen.getByText('wf.autoDisabled.details'));
      return handlers;
    }

    it('opens the changes of a workflow an update turned off (#953)', () => {
      const updated = { ...reviewed, enabled: false, reason: 'imported' as const, pending_lines: [] };
      setup([{ ...updated, kept_version: true, summary: 'updated from the file of « Board »' }]);
      expect(screen.getByTestId('auto-disabled-changes')).toBeInTheDocument();
      expect(screen.getByTestId('auto-disabled-summary')).toHaveTextContent('Board');
      cleanup();
      setup([{ ...updated, summary: 'imported from the file of « Board »' }]);
      expect(screen.queryByTestId('auto-disabled-changes')).toBeNull();
    });

    it('lists every pending line with its step, phase and line, sub-workflows named', () => {
      setup([reviewed]);
      const rows = screen.getAllByTestId('pending-line');
      expect(rows).toHaveLength(3);
      expect(rows[0]).toHaveTextContent('write_ctx');
      expect(rows[0]).toHaveTextContent('wf.autoDisabled.phase.main');
      expect(rows[0]).toHaveTextContent('python3 write_ctx.py');
      expect(rows[1]).toHaveTextContent('wf.autoDisabled.phase.stdin');
      expect(screen.getByTestId('pending-subworkflow')).toHaveTextContent('wf.autoDisabled.subWorkflow|Multi-repo selection');
      expect(screen.getByTestId('auto-disabled-banner-lines')).toHaveTextContent('wf.autoDisabled.bannerLines|3');
    });

    it('keeps a long line hidden until it is shown, and counts it as seen once displayed', () => {
      setup([reviewed]);
      expect(screen.queryByText(long.line)).not.toBeInTheDocument();
      expect(screen.getAllByText('wf.autoDisabled.lineHidden')).toHaveLength(2);
      expect(screen.getAllByTestId('pending-seen')).toHaveLength(1);
      fireEvent.click(screen.getAllByText('wf.autoDisabled.show')[0]);
      expect(screen.getByText(long.line)).toBeInTheDocument();
      expect(screen.getAllByTestId('pending-seen')).toHaveLength(2);
    });

    it('approves nothing until every line has been shown, then approves exactly those lines and re-enables', async () => {
      const { onApprove, onReenable } = setup([reviewed]);
      const approve = screen.getByText('wf.autoDisabled.approveAndReenable|3');
      expect(approve).toBeDisabled();
      expect(screen.getByTestId('pending-hint')).toHaveTextContent('wf.autoDisabled.remaining|2|3');
      fireEvent.click(approve);
      expect(onApprove).not.toHaveBeenCalled();

      fireEvent.click(screen.getAllByText('wf.autoDisabled.show')[0]);
      expect(approve).toBeDisabled();
      fireEvent.click(screen.getAllByText('wf.autoDisabled.show')[0]);
      expect(approve).toBeEnabled();
      fireEvent.click(approve);
      await waitFor(() => expect(onApprove).toHaveBeenCalledWith([short, long, inSub], ['wf-review']));
      expect(onReenable).not.toHaveBeenCalled();
    });

    it('asks first for a scheduled workflow before approving its lines', async () => {
      const scheduled = { ...reviewed, trigger: { type: 'Cron', schedule: '0 7 * * 1-5' } as AutoDisabledWorkflow['trigger'], pending_lines: [short] };
      const { onApprove } = setup([scheduled]);
      fireEvent.click(screen.getByText('wf.autoDisabled.approveAndReenable|1'));
      await answer('wf.autoDisabled.confirmScheduledTitle|PR Review', false);
      expect(onApprove).not.toHaveBeenCalled();
    });

    it('never approves silently from "Tout réactiver": it shows every line first, then a second click approves', async () => {
      const { onApprove, onReenable } = setup([reviewed, other]);
      fireEvent.click(screen.getByText('wf.autoDisabled.reenableAll'));
      expect(onApprove).not.toHaveBeenCalled();
      expect(onReenable).not.toHaveBeenCalled();
      expect(screen.queryByText('wf.autoDisabled.lineHidden')).not.toBeInTheDocument();
      expect(screen.getAllByTestId('pending-line')).toHaveLength(4);
      expect(screen.getByTestId('review-all-hint')).toBeInTheDocument();

      fireEvent.click(screen.getByText('wf.autoDisabled.approveAll|4'));
      // The dialog says the click approves the lines too, and its action says so.
      const dialog = await screen.findByRole('alertdialog');
      expect(dialog).toHaveTextContent('wf.autoDisabled.confirmAllApproves|4');
      expect(within(dialog).getByRole('button', { name: 'wf.autoDisabled.approveAll|4' })).toBeInTheDocument();
      await answer('wf.autoDisabled.confirmAll|2', true);
      await waitFor(() => expect(onApprove).toHaveBeenCalledTimes(1));
      expect(onApprove.mock.calls[0][0].map((l: PendingApprovalLine) => l.approval_hash).sort())
        .toEqual(['h-other', 'h-short', 'h-sub', 'h-validate']);
      expect(onApprove.mock.calls[0][1]).toEqual(['wf-review', 'wf-other']);
    });

    it('keeps the simple re-enable for a workflow with no pending line, and sends the activations left to the workflow page', () => {
      const scripted = { ...manual, id: 'wf-script', name: 'Scripted', unlisted_approvals: 2 };
      const { onOpen, onEdit } = setup([scripted]);
      // KT-2212 — named by the panel that gives them, not by the editor, which cannot activate a Quick Exec.
      expect(screen.getByTestId('pending-unlisted')).toHaveTextContent('wf.autoDisabled.unlisted|2|wf.approvalPanelName');
      expect(screen.getByText('wf.autoDisabled.reenable')).toBeInTheDocument();
      expect(screen.queryByText('wf.autoDisabled.openEditor')).not.toBeInTheDocument();
      fireEvent.click(screen.getByText('wf.autoDisabled.openWorkflow'));
      expect(onOpen).toHaveBeenCalledWith('wf-script');
      expect(onEdit).not.toHaveBeenCalled();
    });

    // KT-2212 — an enabled workflow whose Quick Execs wait: nothing is listed
    // or disabled, and the banner still says what waits and where.
    const waitingQuickExecs: AutoDisabledWorkflow = {
      ...manual, id: 'wf-qe', name: 'Collect', reason: 'pending_approval', enabled: true,
      disabled_by: '', summary: '', unlisted_approvals: 2,
    };

    it('says what waits when only activations outside the list remain', () => {
      render(<AutoDisabledReview items={[waitingQuickExecs]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
      const banner = screen.getByTestId('auto-disabled-banner');
      expect(screen.getByTestId('auto-disabled-banner-unlisted')).toHaveTextContent('wf.autoDisabled.bannerUnlisted|2|wf.approvalPanelName');
      expect(banner.textContent).not.toContain('wf.autoDisabled.banner|');
      expect(banner.textContent).not.toContain(' · ');
    });

    it('counts the activations of a sub-workflow once, on its root', () => {
      const root = { ...waitingQuickExecs, sub_workflow_ids: ['wf-sub'] };
      const child = { ...waitingQuickExecs, id: 'wf-sub', name: 'Sub', unlisted_approvals: 1 };
      render(<AutoDisabledReview items={[root, child]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
      expect(screen.getByTestId('auto-disabled-banner-unlisted')).toHaveTextContent('wf.autoDisabled.bannerUnlisted|2|');
    });

    it('adds the activations after the disabled workflows and the lines', () => {
      render(<AutoDisabledReview items={[manual, waitingQuickExecs]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
      expect(screen.getByTestId('auto-disabled-banner')).toHaveTextContent(
        'wf.autoDisabled.banner|1 · wf.autoDisabled.bannerUnlisted|2|wf.approvalPanelName',
      );
    });

    it('renders nothing once nothing waits any more', () => {
      const { container, rerender } = render(
        <AutoDisabledReview items={[waitingQuickExecs]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />,
      );
      expect(screen.getByTestId('auto-disabled-banner')).toBeInTheDocument();
      rerender(<AutoDisabledReview items={[{ ...waitingQuickExecs, unlisted_approvals: 0 }]} onReenable={vi.fn()} onApprove={vi.fn()} onEdit={vi.fn()} onOpen={vi.fn()} />);
      expect(container).toBeEmptyDOMElement();
    });

    it('shows a sub-workflow once, inside its root, and re-enables it with the root', async () => {
      const root: AutoDisabledWorkflow = { ...reviewed, sub_workflow_ids: ['wf-sub'] };
      const child: AutoDisabledWorkflow = {
        ...manual, id: 'wf-sub', name: 'Multi-repo selection', pending_lines: [inSub],
      };
      const { onApprove } = setup([root, child]);
      expect(screen.getAllByTestId('auto-disabled-row')).toHaveLength(1);
      expect(screen.getAllByTestId('pending-line')).toHaveLength(3);
      expect(screen.getByTestId('auto-disabled-banner-lines')).toHaveTextContent('wf.autoDisabled.bannerLines|3');
      expect(screen.getByTestId('pending-hint')).toHaveTextContent('wf.autoDisabled.alsoReenables|1|« Multi-repo selection »');
      for (const button of screen.getAllByText('wf.autoDisabled.show')) fireEvent.click(button);
      fireEvent.click(screen.getByText('wf.autoDisabled.approveAndReenable|3'));
      await waitFor(() => expect(onApprove).toHaveBeenCalledWith([short, long, inSub], ['wf-review', 'wf-sub']));
    });

    it('keeps its own item for a sub-workflow no listed root uses', () => {
      const child: AutoDisabledWorkflow = { ...manual, id: 'wf-sub', name: 'Multi-repo selection', pending_lines: [inSub] };
      setup([reviewed, child]);
      expect(screen.getAllByTestId('auto-disabled-row')).toHaveLength(2);
    });

    it('lists an enabled workflow that only holds lines, with no re-enable button for it', () => {
      const enabledHolding = { ...reviewed, enabled: true, reason: 'pending_approval' as const, pending_lines: [short] };
      setup([enabledHolding]);
      expect(screen.getByText('wf.autoDisabled.approve|1')).toBeEnabled();
      expect(screen.queryByText('wf.autoDisabled.reenableAll')).not.toBeInTheDocument();
    });
  });
});
