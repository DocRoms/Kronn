// KT-1683 — an execution's controls on the notice that asks for its review:
// Stop acts there, behind a confirmation that says what is kept; the other
// decisions open the execution card in the plan.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { TaskExecutionDetail, TaskExecutionStatus } from '../../types/generated';
import en from '../../lib/i18n/locales/en';
import fr from '../../lib/i18n/locales/fr';
import es from '../../lib/i18n/locales/es';
import zh from '../../lib/i18n/locales/zh';

const { executionMock, cancelMock } = vi.hoisted(() => ({ executionMock: vi.fn(), cancelMock: vi.fn() }));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock({ orchestration: { execution: executionMock as never, cancelExecution: cancelMock as never } });
});
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => (args.length > 0 ? `${key}:${args.join(',')}` : key),
    locale: 'en',
    setLocale: () => {},
  }),
}));

import { ExecutionDecisionBar } from '../ExecutionDecisionBar';
import { decisionExecutionId } from '../../lib/orch-actions';

const detail = (status: TaskExecutionStatus, interruptedFrom: TaskExecutionStatus | null = null) => ({
  lineage: {
    execution: { id: 'exec-1', status, interrupted_from_status: interruptedFrom },
    task_reference: 'KT-7',
    task_title: 'Ship it',
  },
}) as unknown as TaskExecutionDetail;

const renderBar = async (status: TaskExecutionStatus, interruptedFrom: TaskExecutionStatus | null = null) => {
  executionMock.mockReset().mockResolvedValue(detail(status, interruptedFrom));
  cancelMock.mockReset().mockResolvedValue({});
  render(<ExecutionDecisionBar discussionId="disc-1" executionId="exec-1" />);
  await waitFor(() => expect(executionMock).toHaveBeenCalledWith('exec-1'));
};

afterEach(cleanup);

describe('decisionExecutionId', () => {
  it('reads the execution of a review request or a review to resume, and of nothing else', () => {
    expect(decisionExecutionId('orch-review-request:0b9e6f4c-2d71-4a3e-9c58-7f1a2b3c4d5e:2')).toBe('0b9e6f4c-2d71-4a3e-9c58-7f1a2b3c4d5e');
    expect(decisionExecutionId('orch-recovery-review:exec-1:0')).toBe('exec-1');
    expect(decisionExecutionId('orch-brief:exec-1:0')).toBeNull();
    expect(decisionExecutionId('orch-review-request:exec-1')).toBeNull();
    expect(decisionExecutionId('')).toBeNull();
  });
});

describe('ExecutionDecisionBar', () => {
  it('offers Stop next to approve and request changes on an execution awaiting review', async () => {
    await renderBar('AwaitingReview');
    const bar = await screen.findByTestId('orch-decision-bar');
    expect(bar).toHaveAccessibleName('orch.decision.label:KT-7');
    expect(within(bar).getAllByRole('button').map(button => button.textContent)).toEqual([
      'orch.exec.approve', 'orch.exec.requestChanges', 'orch.exec.stop',
    ]);
  });

  it('offers Stop next to reassign on an interrupted execution, and Stop alone on a blocked one', async () => {
    await renderBar('Interrupted', 'Working');
    expect(await screen.findByTestId('orch-decision-reassign')).toBeInTheDocument();
    expect(screen.getByTestId('orch-decision-stop')).toBeInTheDocument();
    expect(screen.queryByTestId('orch-decision-approve')).toBeNull();
    cleanup();
    await renderBar('Blocked');
    expect(await screen.findByTestId('orch-decision-stop')).toBeInTheDocument();
    expect(screen.queryByTestId('orch-decision-reassign')).toBeNull();
    expect(screen.queryByTestId('orch-decision-approve')).toBeNull();
  });

  it('offers nothing on a finished execution', async () => {
    await renderBar('Done');
    await Promise.resolve();
    expect(screen.queryByTestId('orch-decision-bar')).toBeNull();
  });

  it('opens the execution card in the plan on the decision asked', async () => {
    await renderBar('AwaitingReview');
    const seen: unknown[] = [];
    const listener = (event: Event) => seen.push((event as CustomEvent).detail);
    window.addEventListener('kronn:open-discussion-plan', listener);
    try {
      fireEvent.click(await screen.findByTestId('orch-decision-request-changes'));
      await waitFor(() => expect(seen).toEqual([{ discussionId: 'disc-1', taskReference: 'KT-7', executionAction: 'request_changes' }]));
    } finally {
      window.removeEventListener('kronn:open-discussion-plan', listener);
    }
  });

  // KT-2301 — the notice was read at mount; the execution may have moved on.
  it('re-reads the execution before acting, and says so when the decision no longer applies', async () => {
    await renderBar('AwaitingReview');
    const seen: unknown[] = [];
    const listener = (event: Event) => seen.push((event as CustomEvent).detail);
    window.addEventListener('kronn:open-discussion-plan', listener);
    try {
      executionMock.mockResolvedValue(detail('Integrating'));
      fireEvent.click(await screen.findByTestId('orch-decision-approve'));
      expect(await screen.findByRole('alert')).toHaveTextContent('orch.decision.noLongerAllowed:Integrating');
      expect(seen).toEqual([]);
      expect(screen.queryByTestId('orch-decision-approve')).toBeNull();
    } finally {
      window.removeEventListener('kronn:open-discussion-plan', listener);
    }
  });

  it('stops only after a confirmation that says what is kept, through the cancel endpoint', async () => {
    await renderBar('AwaitingReview');
    fireEvent.click(await screen.findByTestId('orch-decision-stop'));
    const dialog = screen.getByRole('alertdialog', { name: 'orch.stopTitle:KT-7' });
    expect(dialog).toHaveTextContent('orch.stopConfirm');
    // Cancel keeps it running.
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    expect(cancelMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('orch-decision-stop'));
    fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'orch.stopAction' }));
    await waitFor(() => expect(cancelMock).toHaveBeenCalledWith('exec-1', expect.any(String)));
    expect(await screen.findByTestId('orch-decision-stopped')).toHaveTextContent('orch.decision.stopped');
    expect(screen.queryByTestId('orch-decision-bar')).toBeNull();
  });

  it('says why a stop failed, and keeps the controls', async () => {
    await renderBar('AwaitingReview');
    cancelMock.mockRejectedValue(new Error('refused'));
    fireEvent.click(await screen.findByTestId('orch-decision-stop'));
    fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'orch.stopAction' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('refused');
    expect(screen.getByTestId('orch-decision-stop')).toBeInTheDocument();
  });
});

describe('the stop confirmation text', () => {
  it('says in each locale that the branch and the worktree are kept, and how to relaunch', () => {
    expect(en['orch.stopConfirm']).toMatch(/branch and worktree are kept.*relaunch/);
    expect(fr['orch.stopConfirm']).toMatch(/branche et son worktree sont conservés.*relancer/);
    expect(es['orch.stopConfirm']).toMatch(/rama y su worktree se conservan.*relanzar/);
    expect(zh['orch.stopConfirm']).toMatch(/分支和工作树会保留.*重新启动/);
  });
});
