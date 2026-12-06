// DbUsageChart — the answer to "what should I purge".
//
// The measurement it renders exists because row counts mislead: the instance
// that prompted it held 34 678 messages in 41 MB and 2 554 workflow runs in
// 2 620 MB. A chart that ranked by count would have pointed at the messages.

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';

const { configApi } = vi.hoisted(() => ({
  configApi: { dbUsage: vi.fn(), dbCompact: vi.fn() },
}));

vi.mock('../../../lib/api', () => ({ config: configApi }));
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: unknown[]) => (args.length ? `${key} ${args.join(' | ')}` : key),
    locale: 'en',
  }),
}));

import { DbUsageChart } from '../DbUsageChart';

const MB = 1024 * 1024;

function usage(overrides: Record<string, unknown> = {}) {
  return {
    file_bytes: 7_200 * MB,
    wal_bytes: 141 * MB,
    free_bytes: 0,
    tables: [
      { name: 'workflow_runs', bytes: 4_540 * MB, index_bytes: 2 * MB, rows: 7_122 },
      { name: 'shared_runs', bytes: 2_620 * MB, index_bytes: MB, rows: 2_554 },
      { name: 'messages', bytes: 41 * MB, index_bytes: 4 * MB, rows: 34_678 },
    ],
    ...overrides,
  };
}

describe('DbUsageChart', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    configApi.dbUsage.mockResolvedValue(usage());
  });

  it('does not measure until asked', async () => {
    // dbstat walks the b-trees — about a second on a 7 GB database. Opening
    // Settings must not cost that, so the measurement is an explicit action.
    render(<DbUsageChart />);
    expect(configApi.dbUsage).not.toHaveBeenCalled();
    expect(screen.getByText('config.dbUsage.measure')).toBeInTheDocument();
  });

  it('ranks by weight, not by row count', async () => {
    render(<DbUsageChart />);
    fireEvent.click(screen.getByRole('button', { name: /config.dbUsage.measure/ }));
    await waitFor(() => expect(screen.getByText('workflow_runs')).toBeInTheDocument());

    const rows = screen.getAllByRole('row');
    const order = rows.map(row => within(row).getAllByRole('cell')[0].textContent);
    expect(order).toEqual(['workflow_runs', 'shared_runs', 'messages']);

    // The table with the most rows by a factor of five is last, which is the
    // whole point: it is also the lightest.
    const messages = rows[2];
    expect(within(messages).getByText('41.0 Mo')).toBeInTheDocument();
  });

  it('folds the tail rather than dropping it, so the parts still add up', async () => {
    const tail = Array.from({ length: 12 }, (_, i) => ({
      name: `small_${i}`,
      bytes: 10 * MB,
      index_bytes: 0,
      rows: 100,
    }));
    configApi.dbUsage.mockResolvedValue(usage({ tables: [...usage().tables, ...tail] }));

    render(<DbUsageChart />);
    fireEvent.click(screen.getByRole('button', { name: /config.dbUsage.measure/ }));
    await waitFor(() => expect(screen.getByText('workflow_runs')).toBeInTheDocument());

    // 3 charted + 12 small = 15 tables, capped at 8 charted plus one fold.
    expect(screen.getAllByRole('row')).toHaveLength(9);
    expect(screen.getByText(/config.dbUsage.otherTables/)).toBeInTheDocument();

    const percentages = screen
      .getAllByRole('row')
      .map(row => Number(within(row).getAllByRole('cell')[2].textContent!.replace(' %', '')));
    const total = percentages.reduce((sum, value) => sum + value, 0);
    expect(total).toBeGreaterThan(99);
    expect(total).toBeLessThan(101);
  });

  it('reports freed pages separately, so a purge that frees no disk is legible', async () => {
    // Deleting rows returns pages to the freelist, not to the filesystem.
    // Without this line an operator purges, sees the same file size, and
    // concludes nothing happened.
    configApi.dbUsage.mockResolvedValue(usage({ free_bytes: 900 * MB }));

    render(<DbUsageChart />);
    fireEvent.click(screen.getByRole('button', { name: /config.dbUsage.measure/ }));

    await waitFor(() => expect(screen.getByText(/config.dbUsage.free/)).toBeInTheDocument());
    expect(screen.getByText(/900.0 Mo/)).toBeInTheDocument();
  });

  describe('compaction', () => {
    async function measured(freeBytes: number) {
      configApi.dbUsage.mockResolvedValue(usage({ free_bytes: freeBytes }));
      render(<DbUsageChart />);
      fireEvent.click(screen.getByRole('button', { name: /config.dbUsage.measure/ }));
      return screen.findByRole('button', { name: /config.dbCompact.action/ });
    }

    it('asks first, then reports the size before and after and measures again', async () => {
      // KT-984 — a purge only frees pages inside the file; the VACUUM that
      // gives them back pauses writes, so it is never run without consent.
      configApi.dbCompact.mockResolvedValue({
        file_bytes_before: 4_118 * MB,
        wal_bytes_before: 0,
        file_bytes_after: 833 * MB,
        wal_bytes_after: 0,
        duration_ms: 4_440,
      });
      const button = await measured(3_273 * MB);
      fireEvent.click(button);
      fireEvent.click(button);
      // KT-1925 — the question is a ConfirmDialog, not window.confirm.
      expect(await screen.findByRole('alertdialog')).toHaveTextContent('config.dbCompact.confirm');
      await acceptConfirm();

      expect(await screen.findByRole('status')).toHaveTextContent('config.dbCompact.done 4.02 Go | 833.0 Mo');
      expect(configApi.dbCompact).toHaveBeenCalledTimes(1);
      expect(configApi.dbUsage).toHaveBeenCalledTimes(2);
    });

    it('does nothing when the confirmation is declined', async () => {
      fireEvent.click(await measured(900 * MB));
      await dismissConfirm();
      expect(configApi.dbCompact).not.toHaveBeenCalled();
    });

    it('is disabled when no page is free', async () => {
      expect(await measured(0)).toBeDisabled();
    });

    it('shows why the backend refused', async () => {
      configApi.dbCompact.mockRejectedValue(new Error('workflow runs are in progress'));
      fireEvent.click(await measured(900 * MB));
      await acceptConfirm();
      expect(await screen.findByText('workflow runs are in progress')).toBeInTheDocument();
    });
  });

  it('surfaces a failed measurement instead of showing an empty chart', async () => {
    configApi.dbUsage.mockRejectedValue(new Error('database is locked'));

    render(<DbUsageChart />);
    fireEvent.click(screen.getByRole('button', { name: /config.dbUsage.measure/ }));

    await waitFor(() => expect(screen.getByText('database is locked')).toBeInTheDocument());
    expect(screen.queryByRole('row')).not.toBeInTheDocument();
  });
});
