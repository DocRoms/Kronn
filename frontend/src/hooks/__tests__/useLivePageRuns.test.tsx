import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ActiveRunSummary, LivePageDetail, WsMessage } from '../../types/generated';

vi.mock('../../lib/api', () => ({ workflows: { activeRuns: vi.fn() }, pages: { decideGate: vi.fn() } }));

let wsMessage: ((message: WsMessage) => void) | null = null;
let wsConnect: (() => void) | undefined;
let wsEnabled = false;
vi.mock('../useWebSocket', () => ({
  useWebSocket: (onMessage: (message: WsMessage) => void, onConnect?: () => void, enabled = true) => {
    wsMessage = onMessage;
    wsConnect = onConnect;
    wsEnabled = enabled;
    return { connected: true, connectionState: 'connected' };
  },
}));

import { pages, workflows } from '../../lib/api';
import { LIVE_PAGE_RUNS_REFRESH_MS, useLivePageRuns } from '../useLivePageRuns';

const OPTED_IN = '<html><head><meta name="kronn-runs"></head><body></body></html>';

function page(html: string, projectId: string | null = 'proj-a'): LivePageDetail {
  return { id: 'page-1', project_id: projectId, revision: { id: 'rev-1', html } } as unknown as LivePageDetail;
}

function summary(overrides: Partial<ActiveRunSummary>): ActiveRunSummary {
  return {
    run_id: 'run-1', workflow_id: 'wf-1', workflow_name: 'to-test', project_id: 'proj-a',
    status: 'Running', started_at: '2026-12-01T10:00:00Z', ...overrides,
  } as ActiveRunSummary;
}

function runUpdate(overrides: Partial<Extract<WsMessage, { type: 'workflow_run_updated' }>>): WsMessage {
  return {
    type: 'workflow_run_updated', run_id: 'run-1', workflow_id: 'wf-1', status: 'Running',
    step_index: 1, total_steps: 4, current_step: 'build', ...overrides,
  } as WsMessage;
}

function setup(detail: LivePageDetail) {
  const postMessage = vi.fn();
  const iframeRef = { current: { contentWindow: { postMessage } } as unknown as HTMLIFrameElement };
  const onLoad = vi.fn();
  const hook = renderHook(() => useLivePageRuns(iframeRef, 'chan', detail, onLoad));
  const posted = () => postMessage.mock.calls.map(([message]) => message);
  return { hook, onLoad, postMessage, posted };
}

async function flushRefresh() {
  await act(async () => { await vi.advanceTimersByTimeAsync(LIVE_PAGE_RUNS_REFRESH_MS); });
}

describe('useLivePageRuns', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    wsMessage = null;
    vi.mocked(workflows.activeRuns).mockReset();
    vi.mocked(pages.decideGate).mockReset().mockResolvedValue({ state: 'confirm', workflow_name: 'renamed', seen: 'print-1', can_remember: true });
  });
  afterEach(() => vi.useRealTimers());

  it('stays silent for a Page that does not ask for runs', async () => {
    const { posted } = setup(page('<html><body>x</body></html>'));
    await flushRefresh();
    expect(wsEnabled).toBe(false);
    expect(workflows.activeRuns).not.toHaveBeenCalled();
    expect(posted()).toEqual([]);
  });

  it('posts the project\'s unfinished runs, a Gate flagged as awaiting a decision', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([
      summary({ run_id: 'run-1', status: 'WaitingApproval' }),
      summary({ run_id: 'run-2', workflow_id: 'wf-other', project_id: 'proj-b' }),
    ]);
    const { posted } = setup(page(OPTED_IN));
    await flushRefresh();
    const last = posted().at(-1);
    expect(last).toMatchObject({ type: 'kronn:page-runs', version: 1, channel_id: 'chan', changed: null });
    expect(last.runs).toEqual([expect.objectContaining({
      run_id: 'run-1', workflow_name: 'to-test', awaits_decision: true, link: '/workflows/wf-1/runs/run-1',
    })]);
  });

  it('forwards a pushed update at once and drops the run when it finishes', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([summary({})]);
    const { posted } = setup(page(OPTED_IN));
    await flushRefresh();
    const reads = vi.mocked(workflows.activeRuns).mock.calls.length;

    act(() => wsMessage!(runUpdate({ status: 'WaitingApproval', step_index: 2, current_step: 'gate' })));
    expect(posted().at(-1).changed).toMatchObject({ status: 'WaitingApproval', awaits_decision: true, current_step: 'gate' });
    expect(posted().at(-1).runs).toHaveLength(1);

    act(() => wsMessage!(runUpdate({ status: 'Success' })));
    expect(posted().at(-1).changed).toMatchObject({ status: 'Success', awaits_decision: false });
    expect(posted().at(-1).runs).toEqual([]);
    // A known workflow needs no read.
    expect(vi.mocked(workflows.activeRuns).mock.calls.length).toBe(reads);
  });

  it('leaves a sub-workflow child out, as the bell does, and ignores its pushes', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([
      summary({ run_id: 'run-parent', status: 'WaitingApproval' }),
      summary({ run_id: 'run-child', workflow_id: 'wf-child', status: 'WaitingApproval', parent_run_id: 'run-parent' }),
    ]);
    const { posted } = setup(page(OPTED_IN));
    await flushRefresh();
    expect(posted().at(-1).runs.map((run: { run_id: string }) => run.run_id)).toEqual(['run-parent']);
    const count = posted().length;
    act(() => wsMessage!(runUpdate({ run_id: 'run-child', workflow_id: 'wf-child', status: 'WaitingApproval' })));
    expect(posted()).toHaveLength(count);
  });

  it('reads the list, not a frame, for a run it has not listed: it may be a child', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([summary({})]);
    const { posted } = setup(page(OPTED_IN));
    await flushRefresh();
    const count = posted().length;
    const reads = vi.mocked(workflows.activeRuns).mock.calls.length;
    act(() => wsMessage!(runUpdate({ run_id: 'run-new' })));
    expect(posted()).toHaveLength(count);
    await flushRefresh();
    expect(vi.mocked(workflows.activeRuns).mock.calls.length).toBe(reads + 1);
  });

  it('costs no read for a finished run of a workflow it never listed', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([]);
    setup(page(OPTED_IN));
    await flushRefresh();
    const reads = vi.mocked(workflows.activeRuns).mock.calls.length;
    act(() => wsMessage!(runUpdate({ workflow_id: 'wf-idle', run_id: 'run-9', status: 'Success' })));
    await flushRefresh();
    expect(vi.mocked(workflows.activeRuns).mock.calls.length).toBe(reads);
  });

  it('ignores a run of another project', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([summary({ workflow_id: 'wf-b', project_id: 'proj-b' })]);
    const { posted } = setup(page(OPTED_IN));
    await flushRefresh();
    const count = posted().length;
    const reads = vi.mocked(workflows.activeRuns).mock.calls.length;
    act(() => wsMessage!(runUpdate({ workflow_id: 'wf-b' })));
    await flushRefresh();
    expect(posted()).toHaveLength(count);
    expect(vi.mocked(workflows.activeRuns).mock.calls.length).toBe(reads);
  });

  it('reads the list once for a burst from a workflow it does not know yet', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([]);
    setup(page(OPTED_IN));
    await flushRefresh();
    vi.mocked(workflows.activeRuns).mockResolvedValue([summary({ workflow_id: 'wf-new', run_id: 'run-9' })]);
    const before = vi.mocked(workflows.activeRuns).mock.calls.length;
    act(() => {
      wsMessage!(runUpdate({ workflow_id: 'wf-new', run_id: 'run-9' }));
      wsMessage!(runUpdate({ workflow_id: 'wf-new', run_id: 'run-9', step_index: 2 }));
    });
    await flushRefresh();
    expect(vi.mocked(workflows.activeRuns).mock.calls.length).toBe(before + 1);
  });

  it('reads the list again on reconnection, and gives a reloaded frame the current list', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([summary({})]);
    const { hook, onLoad, posted } = setup(page(OPTED_IN));
    await flushRefresh();
    const before = vi.mocked(workflows.activeRuns).mock.calls.length;
    act(() => wsConnect!());
    await flushRefresh();
    expect(vi.mocked(workflows.activeRuns).mock.calls.length).toBe(before + 1);

    const count = posted().length;
    act(() => hook.result.current.onFrameLoad());
    expect(onLoad).toHaveBeenCalledTimes(1);
    expect(posted()).toHaveLength(count + 1);
    expect(posted().at(-1).runs).toHaveLength(1);
  });

  it('follows every project for a Page that belongs to none', async () => {
    vi.mocked(workflows.activeRuns).mockResolvedValue([
      summary({ run_id: 'run-1' }),
      summary({ run_id: 'run-2', workflow_id: 'wf-b', project_id: 'proj-b' }),
    ]);
    const { posted } = setup(page(OPTED_IN, null));
    await flushRefresh();
    expect(posted().at(-1).runs).toHaveLength(2);
  });

  describe('decideGate', () => {
    const DECIDES = '<html><head><meta name="kronn-runs" content="decide"></head></html>';
    const gate = (overrides: Record<string, unknown> = {}) => ({
      requestId: 'gate-1', runId: 'run-1', decision: 'approve' as const, comment: null, ...overrides,
    });

    async function waitingOnGate(html: string) {
      vi.mocked(workflows.activeRuns).mockResolvedValue([summary({})]);
      const ctx = setup(page(html));
      await flushRefresh();
      act(() => wsMessage!(runUpdate({ step_index: 2, current_step: 'review' })));
      act(() => wsMessage!(runUpdate({ status: 'WaitingApproval', step_index: 2, current_step: null })));
      return ctx;
    }

    const DECIDED = { state: 'decided', new_status: 'Running' } as const;
    type Hook = Awaited<ReturnType<typeof waitingOnGate>>['hook'];
    const ask = (hook: Hook, request = gate()) => act(async () => { hook.result.current.decideGate(request); });
    /** The person agrees, on the card the server asked for. */
    const agree = (hook: Hook, remember = false) => {
      vi.mocked(pages.decideGate).mockResolvedValueOnce(DECIDED);
      return act(async () => { hook.result.current.gateConfirm.confirm(remember); });
    };
    const decided = { type: 'kronn:page-gate-result', version: 1, channel_id: 'chan', request_id: 'gate-1', run_id: 'run-1', ok: true, status: 'Running' };

    it('decides the Gate the Page showed, pinned to its step and to what the card said', async () => {
      const { hook, posted } = await waitingOnGate(DECIDES);
      await ask(hook, gate({ comment: '  ok  ' }));
      const asked = { run_id: 'run-1', gate_step: 'review', page_revision_id: 'rev-1', decision: 'approve', comment: 'ok' };
      expect(pages.decideGate).toHaveBeenCalledWith('page-1', asked);
      expect(hook.result.current.gateConfirm.pending).toMatchObject({ request: { decision: 'approve', comment: 'ok' }, run: { current_step: 'review' }, workflow: 'renamed' });
      await agree(hook, true);
      expect(hook.result.current.gateConfirm.pending).toBeNull();
      expect(pages.decideGate).toHaveBeenLastCalledWith('page-1', { ...asked, confirmed: 'print-1', remember: true });
      expect(posted().at(-1)).toEqual(decided);
    });

    it('opens no card when the person already agreed to it for good', async () => {
      const { hook, posted } = await waitingOnGate(DECIDES);
      vi.mocked(pages.decideGate).mockResolvedValueOnce(DECIDED);
      await ask(hook);
      expect(hook.result.current.gateConfirm.pending).toBeNull();
      expect(posted().at(-1)).toEqual(decided);
    });

    it('drops the card, and its answer, with the document that asked', async () => {
      const { hook, posted } = await waitingOnGate(DECIDES);
      await ask(hook);
      act(() => hook.result.current.onFrameLoad());
      expect(hook.result.current.gateConfirm.pending).toBeNull();
      const count = posted().length;
      act(() => hook.result.current.gateConfirm.cancel());
      expect(posted()).toHaveLength(count);
      await ask(hook, gate({ requestId: 'gate-9' }));
      expect(hook.result.current.gateConfirm.pending).not.toBeNull();
    });

    it('refuses for a Page that only shows runs', async () => {
      const { hook, posted } = await waitingOnGate(OPTED_IN);
      act(() => hook.result.current.decideGate(gate()));
      expect(pages.decideGate).not.toHaveBeenCalled();
      expect(posted().at(-1)).toMatchObject({ type: 'kronn:page-gate-result', ok: false });
    });

    it('refuses a run that does not wait, and changes without a comment', async () => {
      const { hook, posted } = await waitingOnGate(DECIDES);
      act(() => hook.result.current.decideGate(gate({ runId: 'run-unknown' })));
      expect(posted().at(-1)).toMatchObject({ ok: false, run_id: 'run-unknown' });
      act(() => hook.result.current.decideGate(gate({ decision: 'request_changes', comment: '   ' })));
      expect(posted().at(-1)).toMatchObject({ ok: false, error: 'Requesting changes needs a comment.' });
      expect(pages.decideGate).not.toHaveBeenCalled();
    });

    it('hands the backend refusal back to the Page', async () => {
      const { hook, posted } = await waitingOnGate(DECIDES);
      await ask(hook);
      vi.mocked(pages.decideGate).mockRejectedValueOnce(new Error('stale decision rejected'));
      await act(async () => { hook.result.current.gateConfirm.confirm(false); });
      expect(posted().at(-1)).toMatchObject({ ok: false, error: 'stale decision rejected' });
    });

    it('decides nothing until Kronn\'s card confirms, one Gate at a time', async () => {
      const { hook, posted } = await waitingOnGate(DECIDES);
      await ask(hook);
      act(() => hook.result.current.decideGate(gate({ requestId: 'gate-2', decision: 'reject' })));
      expect(posted().at(-1)).toMatchObject({ ok: false, request_id: 'gate-2', error: 'Another Gate decision is waiting for confirmation in Kronn.' });
      act(() => hook.result.current.gateConfirm.cancel());
      expect(posted().at(-1)).toMatchObject({ ok: false, request_id: 'gate-1', error: 'The decision was cancelled in Kronn.' });
      expect(hook.result.current.gateConfirm.pending).toBeNull();
      expect(pages.decideGate).toHaveBeenCalledTimes(1);
    });

    it('pins a run read from the list, before any push, to the Gate the list names', async () => {
      vi.mocked(workflows.activeRuns).mockResolvedValue([summary({ status: 'WaitingApproval', waiting_step: 'deploy', wait_id: '3:then' })]);
      const { hook } = setup(page(DECIDES));
      await flushRefresh();
      await ask(hook);
      expect(pages.decideGate).toHaveBeenCalledWith('page-1', { run_id: 'run-1', gate_step: 'deploy', page_revision_id: 'rev-1', wait_id: '3:then', decision: 'approve' });
    });

    it('takes the Gate from the list on reconnection, not the step a missed push left', async () => {
      const { hook } = await waitingOnGate(DECIDES);
      vi.mocked(workflows.activeRuns).mockResolvedValue([summary({ status: 'WaitingApproval', waiting_step: 'deploy', wait_id: '3:then' })]);
      act(() => wsConnect!());
      await flushRefresh();
      await ask(hook);
      expect(pages.decideGate).toHaveBeenCalledWith('page-1', { run_id: 'run-1', gate_step: 'deploy', page_revision_id: 'rev-1', wait_id: '3:then', decision: 'approve' });
    });

    it('refuses a waiting run whose Gate is not named, rather than decide it unpinned', async () => {
      vi.mocked(workflows.activeRuns).mockResolvedValue([summary({ status: 'WaitingApproval' })]);
      const { hook, posted } = setup(page(DECIDES));
      await flushRefresh();
      act(() => hook.result.current.decideGate(gate()));
      expect(pages.decideGate).not.toHaveBeenCalled();
      expect(posted().at(-1)).toMatchObject({ ok: false, run_id: 'run-1' });
    });
  });
});
