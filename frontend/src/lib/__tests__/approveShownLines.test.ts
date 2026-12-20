// KT-2152 — the review's lines are approved in one request, so the owner types
// one strong-confirmation code for the whole list, not one per workflow.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { PendingApprovalLine } from '../../types/generated';
import { ApiRequestError } from '../apiRequestError';

const api = vi.hoisted(() => ({ approveLines: vi.fn(), autoDisabled: vi.fn(), get: vi.fn(), update: vi.fn(), reenable: vi.fn() }));
vi.mock('../api', () => ({ workflows: api }));

import { approveShownLines } from '../approveShownLines';

const line = (workflow_id: string, step: string, approval_hash: string, on_failure = false): PendingApprovalLine => ({
  workflow_id, workflow_name: workflow_id, sub_workflow: false, step, on_failure,
  phase: 'main', line: `terraform ${step} {{x}}`, approval_hash,
});

describe('approveShownLines', () => {
  beforeEach(() => vi.clearAllMocks());

  it('approves the lines of several workflows and enables them in a single request', async () => {
    api.approveLines.mockResolvedValue([]);
    const lines = [line('wf-a', 'plan', 'h-a'), line('wf-a', 'undo', 'h-a2', true), line('wf-b', 'plan', 'h-b')];

    expect(await approveShownLines(lines, ['wf-b', 'wf-a'])).toBe('approved');

    expect(api.approveLines).toHaveBeenCalledTimes(1);
    expect(api.approveLines).toHaveBeenCalledWith({
      lines: [
        { workflow_id: 'wf-a', step: 'plan', on_failure: false, approval_hash: 'h-a' },
        { workflow_id: 'wf-a', step: 'undo', on_failure: true, approval_hash: 'h-a2' },
        { workflow_id: 'wf-b', step: 'plan', on_failure: false, approval_hash: 'h-b' },
      ],
      ids: ['wf-b', 'wf-a'],
    });
    for (const other of [api.autoDisabled, api.get, api.update, api.reenable]) expect(other).not.toHaveBeenCalled();
  });

  it('answers « changed » when the server finds the list moved, and passes any other refusal on', async () => {
    api.approveLines.mockRejectedValueOnce(new ApiRequestError('moved', 'changed_meanwhile'));
    expect(await approveShownLines([line('wf-a', 'plan', 'h-a')], ['wf-a'])).toBe('changed');

    const declined = new ApiRequestError('declined', 'strong_confirmation_required');
    api.approveLines.mockRejectedValueOnce(declined);
    await expect(approveShownLines([line('wf-a', 'plan', 'h-a')], ['wf-a'])).rejects.toBe(declined);
  });
});
