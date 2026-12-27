// KT-2212 round 15 (N4) — « Approuver » on a step a trust level approved
// replaces the level's mark: the server answers 403
// `strong_confirmation_required` unless the code is given, as it does for a
// Quick Exec `/activate`. The workflow save then asks for the code, buys a
// grant bound to that one call and repeats the same request with it.
//
// A pin, not a mutation proof: the page already asks for the code on any
// unsuccessful answer carrying `strong_confirmation_required` (`api()` throws
// `ApiRequestError` for it, `withStrongConfirm` asks), so no frontend change
// was needed and these tests pass on 5fd272268 and beae294c5 alike. What
// round 16 (B3) changed is the server: it now answers that 403 for every
// human approval of an agent's step (a re-approve after a revoke, a rename,
// the tick of a waiting step), which `strong_confirm_gate.rs` proves.
import { describe, it, expect, vi, afterEach } from 'vitest';
import { waitFor } from '@testing-library/react';
import { workflows } from '../api';
import { currentStrongPrompt } from '../strongConfirm';
import { closeCodeWindow, confirms } from '../strongCodeWindow';
import type { UpdateWorkflowRequest, Workflow } from '../../types/generated';

function json(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
}

const approve = {
  steps: [{
    name: 'list', step_type: { type: 'Exec' }, exec_command: 'aws', exec_args: ['s3', 'ls', '{{x}}'],
    exec_approved_by_trust: false, exec_unmodelled_args_approved: true,
  }],
} as unknown as UpdateWorkflowRequest;

const saved = { id: 'wf1', name: 'level wf', steps: [] } as unknown as Workflow;

afterEach(() => {
  closeCodeWindow();
  vi.unstubAllGlobals();
});

describe('replacing a level approval on a step asks for the strong confirmation', () => {
  it('asks for the code, buys a grant for the PUT and repeats it with the grant', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(json({
        success: false, error: 'this action needs the strong confirmation', error_code: 'strong_confirmation_required',
      }, 403))
      .mockResolvedValueOnce(json({ success: true, data: { grant: 'kronn-grant-1', expires_in_secs: 120 } }))
      .mockResolvedValueOnce(json({ success: true, data: saved }));
    vi.stubGlobal('fetch', fetchMock);

    const pending = workflows.update('wf1', approve);

    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    const prompt = currentStrongPrompt()!;
    expect(prompt.method).toBe('PUT');
    expect(prompt.path).toBe('/api/workflows/wf1');
    prompt.answer('123456');

    expect((await pending).id).toBe('wf1');
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect(JSON.parse(fetchMock.mock.calls[1][1].body as string)).toEqual({
      method: 'PUT', path: '/api/workflows/wf1', code: '123456',
    });
    const retry = fetchMock.mock.calls[2];
    expect(String(retry[0])).toContain('/api/workflows/wf1');
    expect((retry[1].headers as Record<string, string>)['X-Kronn-Grant']).toBe('kronn-grant-1');
    expect(JSON.parse(retry[1].body as string)).toEqual(approve);
  });

  it('asks for the code when « Approuver » re-approves a step after a revoke', async () => {
    const reApprove = {
      steps: [{
        name: 'list', step_type: { type: 'Exec' }, exec_command: 'aws', exec_args: ['s3', 'ls', '{{x}}'],
        exec_agent_written: true, exec_agent_lines: ['main'], exec_unmodelled_args_approved: true,
      }],
    } as unknown as UpdateWorkflowRequest;
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(json({
        success: false, error: 'this action needs the strong confirmation', error_code: 'strong_confirmation_required',
      }, 403))
      .mockResolvedValueOnce(json({ success: true, data: { grant: 'kronn-grant-2', expires_in_secs: 120 } }))
      .mockResolvedValueOnce(json({ success: true, data: saved }));
    vi.stubGlobal('fetch', fetchMock);

    const pending = workflows.update('wf1', reApprove);
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('654321');
    expect((await pending).id).toBe('wf1');
    expect(fetchMock).toHaveBeenCalledTimes(3);
    expect((fetchMock.mock.calls[2][1].headers as Record<string, string>)['X-Kronn-Grant']).toBe('kronn-grant-2');
    expect(JSON.parse(fetchMock.mock.calls[2][1].body as string)).toEqual(reApprove);
  });

  it('asks nothing for an ordinary save the server takes', async () => {
    const fetchMock = vi.fn().mockResolvedValueOnce(json({ success: true, data: saved }));
    vi.stubGlobal('fetch', fetchMock);
    await workflows.update('wf1', { name: 'renamed' } as unknown as UpdateWorkflowRequest);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(currentStrongPrompt()).toBeNull();
  });
});

// KT-2152 — the review's approval takes the code itself, spent on the one
// request that names the lines: a grant would be bound to the route only.
describe('approving the lines the review shows takes the code itself', () => {
  it('sends the code with the very request it confirms, never a grant', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(json({
        success: false, error: 'this action needs the strong confirmation', error_code: 'strong_confirmation_required',
      }, 403))
      .mockResolvedValueOnce(json({ success: true, data: [] }));
    vi.stubGlobal('fetch', fetchMock);
    const body = {
      lines: [{ workflow_id: 'wf1', step: 'plan', on_failure: false, approval_hash: 'h1' }],
      ids: ['wf1'],
    };

    const pending = workflows.approveLines(body);

    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('123456');
    expect(await pending).toEqual([]);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const retry = fetchMock.mock.calls[1];
    expect(String(retry[0])).toContain('/api/workflows/approve-lines');
    const headers = retry[1].headers as Record<string, string>;
    expect(headers['X-Kronn-Confirm']).toBe('123456');
    expect(headers['X-Kronn-Grant']).toBeUndefined();
    expect(JSON.parse(retry[1].body as string)).toEqual(body);
  });
});

// KT-2713 — with a code that stays valid, each approval opens the dialog but
// only the first one takes the code.
describe('approving several commands while a code stays valid', () => {
  const asked = () => json({
    success: false, error: 'this action needs the strong confirmation', error_code: 'strong_confirmation_required',
    data: { valid_for_secs: 120, covered: 'approve' },
  }, 403);
  const minted = () => json({
    success: true, data: { grant: 'g1', expires_in_secs: 120, code_window: { token: 'kcw_1', valid_for_secs: 120, approves: true } },
  });
  const headersOf = (call: unknown[]) => (call[1] as RequestInit).headers as Record<string, string>;
  const lines = { lines: [{ workflow_id: 'wf1', step: 'plan', on_failure: false, approval_hash: 'h1' }], ids: ['wf1'] };

  it('takes the code once, then a confirmation for the next step', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(asked()).mockResolvedValueOnce(minted()).mockResolvedValueOnce(json({ success: true, data: saved }))
      .mockResolvedValueOnce(asked()).mockResolvedValueOnce(json({ success: true, data: saved }))
      .mockResolvedValue(json({ success: true, data: true }));
    vi.stubGlobal('fetch', fetchMock);

    const first = workflows.update('wf1', approve);
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('123456');
    await first;

    const second = workflows.update('wf1', approve);
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer(true);
    await second;
    const sent = headersOf(fetchMock.mock.calls[4]!);
    expect(sent['X-Kronn-Code-Window']).toBe('kcw_1');
    expect(sent['X-Kronn-Code-Window-Confirmed']).toBe('1');
    expect(sent['X-Kronn-Confirm']).toBeUndefined();
  });

  it('opens the window from the review of the shown lines too', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(asked()).mockResolvedValueOnce(minted())
      .mockResolvedValue(json({ success: true, data: [] }));
    vi.stubGlobal('fetch', fetchMock);
    const pending = workflows.approveLines(lines);
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('123456');
    expect(await pending).toEqual([]);
    const sent = headersOf(fetchMock.mock.calls[2]!);
    expect(sent['X-Kronn-Code-Window']).toBe('kcw_1');
    expect(sent['X-Kronn-Code-Window-Confirmed']).toBe('1');
    expect(sent['X-Kronn-Grant']).toBeUndefined();
  });

  it('asks for another code when the duration was turned off meanwhile', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(asked())
      .mockResolvedValueOnce(json({ success: true, data: { grant: 'g1', expires_in_secs: 120 } }))
      .mockResolvedValue(json({ success: true, data: [] }));
    vi.stubGlobal('fetch', fetchMock);
    const pending = workflows.approveLines(lines);
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('123456');
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('654321');
    await pending;
    expect(headersOf(fetchMock.mock.calls[2]!)['X-Kronn-Confirm']).toBe('654321');
  });

  it('does not take a code typed to read a value for an approval', () => {
    const window = { token: 'kcw_1', until: Date.now() + 1000, approves: false };
    expect(confirms(window, 'confirm')).toBe(true);
    expect(confirms(window, 'approve')).toBe(false);
    expect(confirms({ ...window, approves: true }, 'approve')).toBe(true);
    expect(confirms(null, 'approve')).toBe(false);
  });
});
