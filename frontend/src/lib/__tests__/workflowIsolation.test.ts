import { describe, it, expect, vi, beforeEach } from 'vitest';

const { calls, api } = vi.hoisted(() => {
  const calls: string[] = [];
  return {
    calls,
    api: {
      get: vi.fn(async () => ({ id: 'wf-1', workspace_config: { hooks: { before_run: 'make' }, require_isolation: false } })),
      update: vi.fn(async (..._args: unknown[]) => { calls.push('update'); return {}; }),
      reenable: vi.fn(async (..._args: unknown[]) => { calls.push('reenable'); return []; }),
    },
  };
});
vi.mock('../api', () => ({ workflows: api }));

import { requireIsolationAndEnable } from '../workflowIsolation';

describe('requireIsolationAndEnable (KT-2339)', () => {
  beforeEach(() => { calls.length = 0; vi.clearAllMocks(); });

  it('keeps the workflow\'s other workspace settings, requires isolation, then enables it', async () => {
    await requireIsolationAndEnable('wf-1');
    expect(api.update).toHaveBeenCalledWith('wf-1', {
      workspace_config: { hooks: { before_run: 'make' }, require_isolation: true },
    });
    expect(api.reenable).toHaveBeenCalledWith(['wf-1']);
    expect(calls).toEqual(['update', 'reenable']);
  });

  it('enables nothing when the save is refused', async () => {
    api.update.mockRejectedValueOnce(new Error('refused'));
    await expect(requireIsolationAndEnable('wf-1')).rejects.toThrow('refused');
    expect(api.reenable).not.toHaveBeenCalled();
  });
});
