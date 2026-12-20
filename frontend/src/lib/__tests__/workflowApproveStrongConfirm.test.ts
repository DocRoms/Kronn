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
