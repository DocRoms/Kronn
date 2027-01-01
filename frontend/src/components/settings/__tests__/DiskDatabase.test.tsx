// KT-2142 / KT-2141 — the database part of the disk report: who fills the
// base, what retention cannot reach, "Compact now", and the database copies.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const { diskApi, configApi } = vi.hoisted(() => ({
  diskApi: { compactNow: vi.fn(), compactProgress: vi.fn(), purgeBackups: vi.fn() },
  configApi: { setServerConfig: vi.fn() },
}));

vi.mock('../../../lib/api', () => ({ diskApi, config: configApi }));

import { DiskBackups, DiskDatabase } from '../DiskDatabase';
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

function backups(overrides: Record<string, unknown> = {}) {
  return {
    dir: '/data/backups',
    external: false,
    files: [
      { name: 'kronn-auto-20261127-030000.db', path: '/data/backups/kronn-auto-20261127-030000.db', kind: 'auto', bytes: 24 * GB, modified_at: '2026-11-27T03:00:00Z' },
      { name: '.kronn-auto-20261128-030000.db.partial', path: '/data/backups/.kronn-auto-20261128-030000.db.partial', kind: 'partial', bytes: 9 * GB, modified_at: '2026-11-28T03:00:00Z' },
    ],
    total_bytes: 33 * GB,
    partial_bytes: 9 * GB,
    keep: 7,
    max_bytes: 20 * GB,
    min_free_bytes: 5 * GB,
    last_refusal: { at: '2026-11-28T03:00:00Z', reason: 'free space after the copy would drop under 5 GiB' },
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
    expect(policy).toContain('settings.disk.db.policy.scheduled(settings.disk.db.policy.scheduled.n0.other(50)|settings.disk.db.policy.scheduled.n1.other(30))');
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

describe('DiskBackups', () => {
  it('lists copies and leftovers with the policy and the last refusal', () => {
    render(<DiskBackups backups={backups() as never} busy={false} setBusy={vi.fn()} reload={vi.fn()} toast={vi.fn()} t={t} />);
    const rows = screen.getAllByTestId('disk-backup');
    expect(rows.map(row => row.getAttribute('data-kind'))).toEqual(['auto', 'partial']);
    // Dates follow the UI language (French by default), not the browser locale.
    expect(rows[0].textContent).toContain('27 nov. 2026');
    expect(screen.getByTestId('disk-backups-policy').textContent).toBe('settings.disk.backups.policy.other(7|20 Go|5 Go)');
    expect(screen.getByTestId('disk-backups-refused').textContent).toContain('free space after the copy');
  });

  it('deletes the leftovers of interrupted copies only after a confirmation', async () => {
    const reload = vi.fn().mockResolvedValue(undefined);
    const toast = vi.fn();
    diskApi.purgeBackups.mockResolvedValue([
      { path: '/data/backups/.kronn-auto-20261128-030000.db.partial', purged: true, bytes: 9 * GB, reason: null },
    ]);
    render(<DiskBackups backups={backups() as never} busy={false} setBusy={vi.fn()} reload={reload} toast={toast} t={t} />);
    const button = screen.getByTestId('disk-backups-purge-partials');
    fireEvent.click(button);
    let dialog = await screen.findByRole('alertdialog');
    expect(dialog.textContent).toContain('settings.disk.backups.confirmPartials.one(1|9 Go)');
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(diskApi.purgeBackups).not.toHaveBeenCalled();
    fireEvent.click(button);
    dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'settings.disk.backups.deleteLeftovers.one(1)' }));
    await waitFor(() => expect(diskApi.purgeBackups).toHaveBeenCalledWith(['/data/backups/.kronn-auto-20261128-030000.db.partial']));
    await waitFor(() => expect(reload).toHaveBeenCalled());
    expect(toast).toHaveBeenCalledWith('settings.disk.purged.one(1|9 Go)', 'success');
  });

  it('reports a copy the server refused to delete', async () => {
    diskApi.purgeBackups.mockResolvedValue([
      { path: '/data/backups/kronn-auto-20261127-030000.db', purged: false, bytes: 0, reason: 'not a listed copy' },
    ]);
    const toast = vi.fn();
    render(<DiskBackups backups={backups() as never} busy={false} setBusy={vi.fn()} reload={vi.fn().mockResolvedValue(undefined)} toast={toast} t={t} />);
    fireEvent.click(screen.getAllByTestId('disk-delete-backup')[0]);
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'settings.disk.backups.delete(kronn-auto-20261127-030000.db)' }));
    await waitFor(() => expect(toast).toHaveBeenCalledWith('settings.disk.refused(not a listed copy)', 'error'));
  });
});

describe('RunStorageLimits', () => {
  const values = { keepLastRuns: 50, scheduledDays: 30, stepOutputMaxKib: 256, revisionsKept: 100 };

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
    render(<RunStorageLimits values={{ ...values, scheduledDays: 45, revisionsKept: 100 }} onChange={vi.fn()} t={t} onError={vi.fn()} />);
    const select = screen.getByTestId('run-storage-run_payload_scheduled_days') as HTMLSelectElement;
    expect(select.value).toBe('45');
    expect(Array.from(select.options).map(option => option.value)).toEqual(['7', '14', '30', '45', '60', '90', '0']);
  });

  it('labels each counted option with its plural entry, never the bare key', () => {
    render(<RunStorageLimits values={values} onChange={vi.fn()} t={t} onError={vi.fn()} />);
    const labels = (id: string) => Array.from((screen.getByTestId(id) as HTMLSelectElement).options).map(option => option.textContent);
    expect(labels('run-storage-run_payload_keep_last_runs')).toContain(t('config.runPayloadKeepLast.suggested.other', 50));
    expect(labels('run-storage-run_payload_keep_last_runs')).toContain(t('config.runPayloadKeepLast.runs.other', 10));
    expect(labels('run-storage-run_payload_scheduled_days')).toContain(t('config.runPayloadRetention.suggested.other', 30));
    expect(labels('run-storage-run_payload_scheduled_days')).toContain(t('config.executionVariableRetention.days.other', 7));
  });
});
