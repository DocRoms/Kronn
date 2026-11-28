// KT-2142 — the database part of the disk report: who fills the base, what
// retention cannot reach, and "Compact now".

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const { diskApi, configApi } = vi.hoisted(() => ({
  diskApi: { compactNow: vi.fn(), compactProgress: vi.fn() },
  configApi: { setServerConfig: vi.fn() },
}));

vi.mock('../../../lib/api', () => ({ diskApi, config: configApi }));

import { DiskDatabase } from '../DiskDatabase';
import { RunStorageLimits } from '../RunStorageLimits';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join('|')})` : key;
const GB = 1024 ** 3;
const MB = 1024 ** 2;

const idle = {
  running: false, phase: null, started_at: null, settled: 0, compacted: 0, deleted: 0,
  reclaimed_bytes: 0, estimate_secs: null, finished_at: null, error: null, note: null,
};

function database(overrides: Record<string, unknown> = {}) {
  return {
    path: '/data/kronn.db',
    file_bytes: 24 * GB,
    wal_bytes: 0,
    free_bytes: 0,
    live_bytes: 24 * GB,
    incremental_vacuum: false,
    compact_estimate_secs: 250,
    largest_workflows: [
      { workflow_id: 'wf-veille', workflow_name: 'Veille', scheduled: true, runs: 1200, compacted_runs: 0, bytes: 22 * GB, largest_run_bytes: 40 * MB },
      { workflow_id: 'wf-revue', workflow_name: null, scheduled: false, runs: 3, compacted_runs: 1, bytes: MB, largest_run_bytes: MB },
    ],
    holds: [
      { reason: 'scheduled_window', runs: 50, bytes: GB },
      { reason: 'referenced:discussions.workflow_run_id', runs: 2, bytes: MB },
    ],
    retention: { payload_days: 0, keep_last_runs: 50, scheduled_days: 30, step_output_max_kib: 256 },
    progress: idle,
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('DiskDatabase', () => {
  it('shows the base size, the heaviest workflows and what retention cannot reach', () => {
    render(<DiskDatabase database={database() as never} busy={false} reload={vi.fn()} toast={vi.fn()} t={t} />);
    expect(screen.getByTestId('disk-db-size').textContent).toContain('24 Go');
    const rows = screen.getAllByTestId('disk-db-workflow');
    expect(rows[0].textContent).toContain('Veille');
    expect(rows[0].textContent).toContain('settings.disk.db.scheduled');
    expect(rows[1].textContent).toContain('wf-revue');
    const holds = within(screen.getByTestId('disk-db-holds')).getAllByRole('listitem');
    expect(holds[0].textContent).toContain('settings.disk.db.hold.scheduled_window');
    expect(holds[1].textContent).toContain('settings.disk.db.hold.referenced(discussions.workflow_run_id)');
    expect(holds[0].textContent).toContain('settings.disk.db.holdRuns.other(50|1 Go)');
    const policy = screen.getByTestId('disk-db-policy').textContent ?? '';
    expect(policy).toContain('settings.disk.db.policy.windowOff');
    expect(policy).toContain('settings.disk.db.policy.scheduled(50|30)');
    expect(screen.getByText('settings.disk.db.notIncremental')).toBeTruthy();
  });

  it('compacts only after a confirmation that states the expected duration, then follows the progress', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const reload = vi.fn().mockResolvedValue(undefined);
    const toast = vi.fn();
    render(<DiskDatabase database={database() as never} busy={false} reload={reload} toast={toast} t={t} />);
    const button = screen.getByTestId('disk-compact-now');
    expect(button.textContent).toContain('settings.disk.db.compactNow(settings.disk.minutes(5))');

    fireEvent.click(button);
    let dialog = await screen.findByRole('alertdialog');
    expect(dialog.textContent).toContain('settings.disk.db.compactConfirm(settings.disk.minutes(5))');
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(diskApi.compactNow).not.toHaveBeenCalled();

    diskApi.compactNow.mockResolvedValue({ started: true, progress: { ...idle, running: true, phase: 'compacting', compacted: 25 } });
    diskApi.compactProgress.mockResolvedValue({ ...idle, finished_at: '2026-11-28T10:00:00Z', compacted: 1150, reclaimed_bytes: 20 * GB });
    fireEvent.click(button);
    dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'settings.disk.db.compactAction' }));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('settings.disk.db.compactStarted', 'success'));
    expect(screen.getByTestId('disk-db-progress').textContent).toContain('settings.disk.db.phase.compacting');
    expect(screen.getByTestId('disk-compact-now')).toHaveProperty('disabled', true);

    await act(async () => { vi.advanceTimersByTime(3_000); });
    await waitFor(() => expect(reload).toHaveBeenCalled());
    expect(diskApi.compactProgress).toHaveBeenCalledTimes(1);
  });
});

describe('RunStorageLimits', () => {
  const values = { keepLastRuns: 50, scheduledDays: 30, stepOutputMaxKib: 256 };

  it('saves one bound and rolls it back when the server refuses', async () => {
    const onChange = vi.fn();
    const onError = vi.fn();
    configApi.setServerConfig.mockRejectedValueOnce(new Error('nope'));
    render(<RunStorageLimits values={values} onChange={onChange} t={t} onError={onError} />);
    fireEvent.change(screen.getByTestId('run-storage-run_payload_keep_last_runs'), { target: { value: '100' } });
    expect(onChange).toHaveBeenCalledWith({ ...values, keepLastRuns: 100 });
    await waitFor(() => expect(onError).toHaveBeenCalled());
    expect(configApi.setServerConfig).toHaveBeenCalledWith({ run_payload_keep_last_runs: 100 });
    expect(onChange).toHaveBeenLastCalledWith(values);
  });

  it('keeps a value set by hand among the options', () => {
    render(<RunStorageLimits values={{ ...values, scheduledDays: 45 }} onChange={vi.fn()} t={t} onError={vi.fn()} />);
    const select = screen.getByTestId('run-storage-run_payload_scheduled_days') as HTMLSelectElement;
    expect(select.value).toBe('45');
    expect(Array.from(select.options).map(option => option.value)).toEqual(['7', '14', '30', '45', '60', '90', '0']);
  });
});
