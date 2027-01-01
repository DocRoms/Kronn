// DiskSection (KT-1318) — free space, Kronn's usage by kind and task, and a purge
// that takes orphans by default and a named entry only after a confirmation.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';

const { diskApi, configApi } = vi.hoisted(() => ({
  diskApi: { report: vi.fn(), worktrees: vi.fn(), purgeOrphans: vi.fn(), purgeEntries: vi.fn() },
  configApi: { setServerConfig: vi.fn() },
}));

vi.mock('../../../lib/api', () => ({ diskApi, config: configApi, assets: { limits: () => new Promise(() => {}) }, pages: { allHistory: () => new Promise(() => {}) } }));

import { DiskSection } from '../DiskSection';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join('|')})` : key;
const GB = 1024 ** 3;

function entry(overrides: Record<string, unknown> = {}) {
  return {
    project_id: 'p1',
    kind: 'lane_build_dir',
    path: '/repo/target/wt-kt-1-aaaa',
    name: 'wt-kt-1-aaaa',
    bytes: 12 * GB,
    unique_bytes: 3 * GB,
    bytes_are_partial: false,
    idle_seconds: 8 * 3600,
    owner: { task_ref: 'KT-1', execution_id: 'exec-1', status: 'done' },
    state: 'orphan',
    reason: null,
    purgeable: true,
    ...overrides,
  };
}

function report(overrides: Record<string, unknown> = {}) {
  return {
    available_bytes: 20 * GB,
    under_pressure: false,
    policy: { launch_min_free_gib: 30, sweep_idle_hours: 6, stalled_build_days: 3, worktree_warn_count: 48, worktree_warn_gib: 100, warning_gib: 20, critical_gib: 5 },
    volumes: [],
    totals: [
      { kind: 'worktree', entries: 1, bytes: GB, unique_bytes: GB, bytes_are_partial: false, orphan_bytes: 0, orphan_unique_bytes: 0 },
      { kind: 'lane_build_dir', entries: 3, bytes: 40 * GB, unique_bytes: 9 * GB, bytes_are_partial: true, orphan_bytes: 12 * GB, orphan_unique_bytes: 3 * GB },
      { kind: 'cache', entries: 0, bytes: 0, unique_bytes: 0, bytes_are_partial: false, orphan_bytes: 0, orphan_unique_bytes: 0 },
    ],
    apparent_bytes: 41 * GB,
    unique_bytes: 10 * GB,
    orphan_bytes: 12 * GB,
    orphan_unique_bytes: 3 * GB,
    orphan_count: 1,
    entries: [
      entry(),
      entry({
        path: '/repo/target/wt-kt-2-bbbb',
        name: 'wt-kt-2-bbbb',
        owner: { task_ref: 'KT-2', execution_id: 'exec-2', status: 'working' },
        state: 'active',
        reason: 'execution exec-2 is working',
        purgeable: false,
        idle_seconds: 60,
      }),
      entry({
        path: '/repo/target/wt-0151-integration',
        name: 'wt-0151-integration',
        owner: null,
        state: 'foreign',
        reason: 'no marker',
        purgeable: false,
      }),
    ],
    ...overrides,
  };
}

async function measured(next = report(), toast = vi.fn()) {
  diskApi.report.mockResolvedValue(next);
  render(<DiskSection toast={toast} t={t} />);
  fireEvent.click(screen.getByTestId('disk-measure'));
  await screen.findByTestId('disk-entries');
}

beforeEach(() => {
  vi.clearAllMocks();
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('DiskSection', () => {
  it('measures only on demand, never on mount', () => {
    render(<DiskSection toast={vi.fn()} t={t} />);
    expect(diskApi.report).not.toHaveBeenCalled();
    expect(screen.getByTestId('disk-measure')).toBeTruthy();
  });

  it('shows free space, totals by kind and each entry with its task, state and age', async () => {
    await measured();
    expect(screen.getByTestId('disk-free').textContent).toContain('20 Go');
    const totals = screen.getByTestId('disk-totals');
    // The real figure leads; the apparent one (clone-shared blocks counted in full) is labelled.
    expect(within(totals).getByText('settings.disk.real(≥ 9 Go)')).toBeTruthy();
    expect(totals.textContent).toContain('settings.disk.apparent(40 Go)');
    const rows = screen.getAllByTestId('disk-entry');
    expect(rows).toHaveLength(3);
    expect(rows[0].textContent).toContain('KT-1 · done');
    expect(within(rows[0]).getByTestId('disk-entry-size').textContent).toBe('settings.disk.real(3 Go)');
    expect(within(rows[0]).getByTestId('disk-entry-size').getAttribute('title')).toBe('settings.disk.apparent(12 Go)');
    expect(rows[0].textContent).toContain('settings.disk.hours(8)');
    expect(rows[0].getAttribute('data-state')).toBe('orphan');
    expect(rows[1].textContent).toContain('KT-2 · working');
    expect(rows[2].textContent).toContain('—');
  });

  it('offers a delete only on entries a confirmed delete may take', async () => {
    await measured();
    const rows = screen.getAllByTestId('disk-entry');
    expect(within(rows[0]).queryByTestId('disk-delete-entry')).toBeTruthy();
    expect(within(rows[1]).queryByTestId('disk-delete-entry')).toBeNull();
    expect(within(rows[2]).queryByTestId('disk-delete-entry')).toBeNull();
  });

  it('purges orphans only after a confirmation, then reloads', async () => {
    const toast = vi.fn();
    await measured(report(), toast);
    diskApi.purgeOrphans.mockResolvedValue({
      mode: 'orphans',
      items: [{ path: '/repo/target/wt-kt-1-aaaa', purged: true, bytes: 12 * GB, unique_bytes: 3 * GB, bytes_are_partial: false, reason: null }],
      freed_bytes: 12 * GB,
      freed_unique_bytes: 3 * GB,
      kept: 2,
      available_bytes_before: 29 * GB,
      available_bytes_after: 32 * GB,
    });
    expect(screen.getByTestId('disk-purge-orphans')).toHaveAttribute('data-variant', 'danger');
    fireEvent.click(screen.getByTestId('disk-purge-orphans'));
    await dismissConfirm();
    expect(diskApi.purgeOrphans).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('disk-purge-orphans'));
    await acceptConfirm();
    await waitFor(() => expect(diskApi.purgeOrphans).toHaveBeenCalledTimes(1));
    expect(diskApi.purgeEntries).not.toHaveBeenCalled();
    await waitFor(() => expect(diskApi.report).toHaveBeenCalledTimes(2));
    // One removed folder reads in the singular (French by default).
    expect(toast).toHaveBeenCalledWith('settings.disk.purged.one(1|3 Go)', 'success');
  });

  it('disables the orphan purge when there is no orphan', async () => {
    await measured(report({ orphan_count: 0, orphan_bytes: 0 }));
    expect((screen.getByTestId('disk-purge-orphans') as HTMLButtonElement).disabled).toBe(true);
  });

  it('deletes one named entry only after a confirmation, naming it', async () => {
    await measured();
    diskApi.purgeEntries.mockResolvedValue({
      mode: 'entries',
      items: [{ path: '/repo/target/wt-kt-1-aaaa', purged: true, bytes: 12 * GB, unique_bytes: 3 * GB, bytes_are_partial: false, reason: null }],
      freed_bytes: 12 * GB,
      freed_unique_bytes: 3 * GB,
      kept: 0,
      available_bytes_before: null,
      available_bytes_after: null,
    });
    const button = within(screen.getAllByTestId('disk-entry')[0]).getByTestId('disk-delete-entry');
    // KT-1925 — a red action whose ConfirmDialog names the entry.
    expect(button).toHaveAttribute('data-variant', 'danger');

    fireEvent.click(button);
    await dismissConfirm();
    expect(diskApi.purgeEntries).not.toHaveBeenCalled();
    fireEvent.click(button);
    const dialog = await acceptConfirm();

    await waitFor(() =>
      expect(diskApi.purgeEntries).toHaveBeenCalledWith(['/repo/target/wt-kt-1-aaaa'], 'p1'),
    );
    expect(dialog.textContent).toContain('/repo/target/wt-kt-1-aaaa');
  });

  it('says so when the pressure line is crossed', async () => {
    await measured(report({ under_pressure: true }));
    expect(screen.getByTestId('disk-pressure').textContent).toContain('settings.disk.pressure(30)');
  });

  it('saves the two thresholds as whole numbers and refuses anything else', async () => {
    await measured();
    configApi.setServerConfig.mockResolvedValue(undefined);
    const [launch, idle, stalled] = within(screen.getByTestId('disk-policy')).getAllByRole('spinbutton');
    expect((stalled as HTMLInputElement).value).toBe('3');
    fireEvent.change(launch, { target: { value: '50' } });
    fireEvent.change(idle, { target: { value: '2' } });
    fireEvent.change(stalled, { target: { value: '5' } });
    fireEvent.click(within(screen.getByTestId('disk-policy')).getByText('settings.disk.savePolicy'));
    await waitFor(() =>
      expect(configApi.setServerConfig).toHaveBeenCalledWith({
        disk_launch_min_free_gib: 50,
        disk_sweep_idle_hours: 2,
        disk_stalled_build_days: 5,
        disk_worktree_warn_count: 48,
        disk_worktree_warn_gib: 100,
      }),
    );

    configApi.setServerConfig.mockClear();
    fireEvent.change(launch, { target: { value: '1.5' } });
    fireEvent.click(within(screen.getByTestId('disk-policy')).getByText('settings.disk.savePolicy'));
    expect(configApi.setServerConfig).not.toHaveBeenCalled();

    // Zero idle hours would make every finished lane an orphan at once: refused.
    fireEvent.change(launch, { target: { value: '50' } });
    fireEvent.change(idle, { target: { value: '0' } });
    fireEvent.click(within(screen.getByTestId('disk-policy')).getByText('settings.disk.savePolicy'));
    expect(configApi.setServerConfig).not.toHaveBeenCalled();

    // Zero days would offer every blocked execution's build dir at once: refused.
    fireEvent.change(idle, { target: { value: '2' } });
    fireEvent.change(stalled, { target: { value: '0' } });
    fireEvent.click(within(screen.getByTestId('disk-policy')).getByText('settings.disk.savePolicy'));
    expect(configApi.setServerConfig).not.toHaveBeenCalled();
  });

  it('labels apparent bytes when the file system cannot tell the real ones', async () => {
    await measured(report({
      unique_bytes: null,
      totals: report().totals.map(total => ({ ...total, unique_bytes: null })),
      entries: [entry({ unique_bytes: null })],
    }));
    expect(screen.getByTestId('disk-entry-size').textContent).toBe('settings.disk.apparent(12 Go)');
    expect(screen.getByTestId('disk-totals').textContent).not.toContain('settings.disk.real');
    // The explanation of apparent vs real is always on screen.
    expect(screen.getByTestId('disk-size-rule').textContent).toContain('settings.disk.sizeRule');
  });

  it('offers foreign, ownerless and stalled build dirs one by one, each with its own warning', async () => {
    await measured(report({
      entries: [
        entry({ path: '/r/target/wt-human', name: 'wt-human', owner: null, state: 'foreign', purgeable: true, idle_seconds: 90 * 3600 }),
        entry({ path: '/r/target/wt-kt-9-zzzz', name: 'wt-kt-9-zzzz', owner: { task_ref: 'KT-9', execution_id: 'e9', status: 'Blocked' }, state: 'stalled', purgeable: true, idle_seconds: 5 * 86_400 }),
        entry({ kind: 'worktree', path: '/r/.kronn/worktrees/stray', name: 'stray', owner: null, state: 'kept', purgeable: true, idle_seconds: 9 * 86_400 }),
        entry({ path: '/r/target/wt-kt-8-yyyy', name: 'wt-kt-8-yyyy', state: 'active', purgeable: false }),
      ],
    }));
    const rows = screen.getAllByTestId('disk-entry');
    expect(rows.map(row => row.getAttribute('data-state'))).toEqual(['foreign', 'stalled', 'kept', 'active']);
    expect(rows[1].textContent).toContain('KT-9 · Blocked');
    expect(rows[1].textContent).toContain('settings.disk.days(5)');
    expect(within(rows[3]).queryByTestId('disk-delete-entry')).toBeNull();
    diskApi.purgeEntries.mockResolvedValue({
      mode: 'entries', items: [{ path: 'p', purged: true, bytes: 1, unique_bytes: 1, bytes_are_partial: false, reason: null }],
      freed_bytes: 1, freed_unique_bytes: 1, kept: 0, available_bytes_before: null, available_bytes_after: null,
    });
    const questions: string[] = [];
    for (const row of rows.slice(0, 3)) {
      fireEvent.click(within(row).getByTestId('disk-delete-entry'));
      const dialog = await dismissConfirm();
      questions.push(String(within(dialog).getByRole('heading').textContent).split('(')[0]);
    }
    // Nothing is deleted on a declined confirmation, and each case asked its own question.
    expect(diskApi.purgeEntries).not.toHaveBeenCalled();
    expect(questions).toEqual([
      'settings.disk.confirmForeign',
      'settings.disk.confirmStalled',
      'settings.disk.confirmOwnerless',
    ]);
  });

  it('surfaces a failing report instead of crashing', async () => {
    diskApi.report.mockRejectedValue(new Error('backend down'));
    render(<DiskSection toast={vi.fn()} t={t} />);
    fireEvent.click(screen.getByTestId('disk-measure'));
    expect((await screen.findByRole('alert')).textContent).toContain('backend down');
  });
});

describe('Git worktree inventory', () => {
  const volumes = [{ project_id: 'p1', project_name: 'Atlas', registered_worktrees: 1 }, { project_id: 'p2', project_name: 'Other', registered_worktrees: 1 }];
  const inventory = {
    count: 67, max_count: 64, path_bytes: 4096, max_path_bytes: 32768,
    applies: true, partial: false, over_limit: true,
    entries: [
      { path: '/repo', branch: 'main', main: true },
      { path: '/repo/task', branch: 'fix', origin: { kind: 'execution', managed: true, title: 'KT-12', id: 'abc1234567' } },
      { path: '/outside', branch: null, external: true, locked: true },
    ],
    refs: [],
  };

  it('warns about a project past either limit, and about none when they are off (KT-1197)', async () => {
    const folder = entry({ path: '/repo/task', kind: 'worktree', bytes: 200 * GB, unique_bytes: 120 * GB });
    const over = [{ ...volumes[0] }, { ...volumes[1], registered_worktrees: 49 }];
    await measured(report({ volumes: over, entries: [folder] }));
    expect(screen.getByText('settings.disk.git.overLimit(Atlas|1|120 Go)')).toBeTruthy();
    expect(screen.getByText(/overLimit\(Other\|49\|/)).toBeTruthy();
    cleanup();
    const policy = { ...report().policy, worktree_warn_count: 0, worktree_warn_gib: 0 };
    await measured(report({ volumes: over, entries: [folder], policy }));
    expect(screen.queryByText(/overLimit/)).toBeNull();
  });

  it('lists the branches and backups no folder is on, with their task and merge state (KT-1197)', async () => {
    const committed_at = Math.floor(Date.now() / 1000) - 8 * 3600;
    diskApi.worktrees.mockResolvedValue({
      ...inventory,
      entries: [{ path: '/repo/task', branch: 'kronn/task/a', merged: false, unsaved: true, committed_at }],
      refs: [
        { name: 'kronn/task/b', backup: false, merged: true, committed_at, task: 'KT-9' },
        { name: 'refs/kronn-backup/c', backup: true, merged: false, committed_at, task: null },
      ],
    });
    await measured(report({ volumes }));
    fireEvent.click(screen.getByTestId('disk-inventory-load'));
    const refs = within(await screen.findByTestId('disk-inventory-refs'));
    expect(refs.getByText('settings.disk.git.refs(2)')).toBeTruthy();
    const shown = refs.getAllByRole('row').slice(1).map(row => row.textContent);
    expect(shown[0]).toContain('kronn/task/bKT-9settings.disk.git.mergedsettings.disk.hours(8)');
    expect(shown[1]).toContain('settings.disk.git.backupsettings.disk.git.unmerged');
    expect(screen.getAllByText('settings.disk.git.unmerged')).toHaveLength(1);
    expect(screen.getByText('settings.disk.git.unmerged · settings.disk.git.unsaved')).toBeTruthy();
  });

  it('only reads the selected project on request and reuses measured sizes without a purge action', async () => {
    diskApi.worktrees.mockResolvedValue(inventory);
    await measured(report({ volumes, entries: [entry({ path: '/repo/task', kind: 'worktree', bytes_are_partial: true })] }));
    expect(diskApi.worktrees).not.toHaveBeenCalled();
    const panel = within(screen.getByRole('region', { name: 'settings.disk.git.title' }));
    fireEvent.click(panel.getByTestId('disk-inventory-load'));
    await panel.findByText('/outside');
    expect(diskApi.worktrees).toHaveBeenCalledWith('p1');
    expect(panel.getByText('settings.disk.git.excess(3)')).toBeTruthy();
    expect(panel.getByText('settings.disk.git.rule(64|32768)')).toBeTruthy();
    expect(panel.getByText('settings.disk.git.execution(KT-12|abc12345)')).toBeTruthy();
    expect(panel.getByText('settings.disk.git.unknown')).toBeTruthy();
    expect(panel.getByText('settings.disk.git.external · settings.disk.git.locked')).toBeTruthy();
    expect(panel.getByText('settings.disk.git.detached')).toBeTruthy();
    expect(panel.getByText('≥ 12 Go')).toBeTruthy();
    expect(panel.getByText('settings.disk.hours(8)')).toBeTruthy();
    expect(panel.getAllByRole('button')).toHaveLength(1);
    fireEvent.change(panel.getByRole('combobox'), { target: { value: 'p2' } });
    expect(panel.queryByText('/outside')).toBeNull();
    expect(diskApi.worktrees).toHaveBeenCalledTimes(1);
    diskApi.worktrees.mockResolvedValueOnce({ ...inventory, count: 2, applies: false, partial: true, entries: [] });
    fireEvent.click(panel.getByTestId('disk-inventory-load'));
    expect((await panel.findByRole('alert')).textContent).toBe('settings.disk.git.partial');
    expect(diskApi.worktrees).toHaveBeenLastCalledWith('p2');
    expect(panel.queryByRole('table')).toBeNull();
    expect(panel.getByText('settings.disk.git.rule(64|32768)').classList.contains('set-expose-warn')).toBe(false);
  });

  it('can retry a failed lookup and shows a byte-only overflow on macOS', async () => {
    diskApi.worktrees.mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce({
      ...inventory, count: 61, path_bytes: 32769,
    });
    await measured(report({ volumes }));
    const button = screen.getByTestId('disk-inventory-load');
    fireEvent.click(button);
    expect((await screen.findByRole('alert')).textContent).toBe('settings.disk.git.failed');
    fireEvent.click(button);
    await screen.findByText('settings.disk.git.paths(32769|32768)');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText('settings.disk.git.rule(64|32768)').classList.contains('set-expose-warn')).toBe(true);
    expect(screen.queryByText(/settings.disk.git.excess/)).toBeNull();
  });
});
