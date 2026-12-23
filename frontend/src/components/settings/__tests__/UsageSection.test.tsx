/**
 * 0.8.7 — UsageSection coverage push.
 *
 * UsageSection ships agent usage / cost data via ccusage (~700 LOC).
 * Previously 0 tests. This file pins :
 *  - formatPeriod() — daily / weekly / monthly bucket presentation
 *  - rowsPerPage() — per-bucket page sizing
 *  - mount fetches the daily report
 *  - period selector switches the fetch to weekly / monthly
 *  - refresh button re-fires the same fetch
 *  - error state renders without crashing
 *  - empty data set renders the empty placeholder
 *
 * Strategy : exported helpers tested directly (no DOM round-trip) +
 * full-mount tests with mocked usage API.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, act, cleanup, waitFor, within } from '@testing-library/react';

const { usageApi, telemetryApi, rtkApi } = vi.hoisted(() => ({
  usageApi: {
    http: vi.fn(),
    get: vi.fn(),
  },
  rtkApi: {
    version: vi.fn(),
  },
  telemetryApi: {
    coverage: vi.fn(),
  },
}));

vi.mock('../../../lib/api', () => ({
  usage: usageApi,
  rtk: rtkApi,
  telemetry: telemetryApi,
  measuredRatio: (row: {
    sessions: number;
    attributed: number;
    attributed_without_counters: number;
  }) => row.sessions === 0
    ? null
    : (row.attributed - row.attributed_without_counters) / row.sessions,
}));
vi.mock('../../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) =>
      args.length ? `${key}(${args.join('|')})` : key,
    tp: (key: string, ...args: (string | number)[]) => `${key}(${args.join('|')})`,
    locale: 'en-US',
  }),
}));

import { UsageSection } from '../UsageSection';
import { formatPeriod, rowsPerPage } from '../usageFormat';

const ccusageRelease = (over: Record<string, unknown> = {}) => ({
  available: false, installed: null, latest_known: null, checked_at: null, check_error: null,
  update_available: false, update_command: null,
  ccusage: {
    installed: '20.0.42', latest: '20.0.51', checked_at: '2026-12-06T10:00:00Z', check_error: null,
    update_available: true, update_command: 'npx --yes ccusage@20.0.51 --version', ...over,
  },
});

beforeEach(() => {
  usageApi.http.mockReset().mockResolvedValue([]);
  telemetryApi.coverage.mockResolvedValue([]);
  rtkApi.version.mockReset().mockResolvedValue(ccusageRelease({ update_available: false, latest: '20.0.42' }));
  usageApi.get.mockResolvedValue({
    period_kind: 'daily',
    rows: [
      {
        period: '2026-05-28',
        agent: 'all',
        models_used: ['claude-opus-4-7', 'gpt-4o'],
        model_breakdowns: [
          {
            model_name: 'claude-opus-4-7', input_tokens: 5500,
            output_tokens: 500, cache_creation_tokens: 500,
            cache_read_tokens: 3500, total_tokens: 10000, cost: 0.30,
          },
          {
            model_name: 'gpt-4o', input_tokens: 1500,
            output_tokens: 500, cache_creation_tokens: 0,
            cache_read_tokens: 500, total_tokens: 2500, cost: 0.12,
          },
        ],
        input_tokens: 7000,
        output_tokens: 1000,
        cache_creation_tokens: 500,
        cache_read_tokens: 4000,
        total_cost: 0.42,
        total_tokens: 12500,
      },
    ],
    totals: {
      input_tokens: 7000,
      output_tokens: 1000,
      cache_creation_tokens: 500,
      cache_read_tokens: 4000,
      total_cost: 0.42,
      total_tokens: 12500,
    },
    agents_detected: ['claude', 'codex'],
  });
});

afterEach(() => {
  vi.clearAllMocks();
  cleanup();
});

describe('formatPeriod()', () => {
  it('returns the date as-is for daily buckets', () => {
    expect(formatPeriod('daily', '2026-05-28', 'en-US')).toBe('2026-05-28');
  });

  it('renders a start→end range for weekly buckets', () => {
    // 6 days after 2026-05-25 (Mon) = 2026-05-31 (Sun).
    expect(formatPeriod('weekly', '2026-05-25', 'en-US')).toBe('2026-05-25 → 2026-05-31');
  });

  it('localizes the month name for monthly buckets', () => {
    const out = formatPeriod('monthly', '2026-05', 'en-US');
    // toLocaleDateString in en-US returns "May 2026" — we just verify it's
    // not the raw 2026-05 input.
    expect(out).not.toBe('2026-05');
    expect(out).toMatch(/2026/);
  });

  it('falls back to raw input on malformed monthly key', () => {
    expect(formatPeriod('monthly', 'garbage', 'en-US')).toBe('garbage');
  });

  it('returns the raw input on unknown kind', () => {
    expect(formatPeriod('hourly', 'x', 'en-US')).toBe('x');
  });

  it('handles invalid weekly date without crashing', () => {
    expect(formatPeriod('weekly', 'not-a-date', 'en-US')).toBe('not-a-date');
  });
});

describe('rowsPerPage()', () => {
  it('returns 30 for daily', () => {
    expect(rowsPerPage('daily')).toBe(30);
  });
  it('returns 15 for weekly', () => {
    expect(rowsPerPage('weekly')).toBe(15);
  });
  it('returns 12 for monthly', () => {
    expect(rowsPerPage('monthly')).toBe(12);
  });
  it('returns 30 as fallback for unknown', () => {
    expect(rowsPerPage('hourly')).toBe(30);
    expect(rowsPerPage('')).toBe(30);
  });
});

describe('UsageSection — mount', () => {
  it('keeps external token coverage beside the usage report in Settings', async () => {
    render(<UsageSection />);
    await waitFor(() => expect(telemetryApi.coverage).toHaveBeenCalledTimes(1));
    expect(screen.getByTestId('telemetry-coverage-panel')).toBeInTheDocument();
    expect(screen.getAllByText('telemetryCoverage.title')).toHaveLength(1);
  });

  it('fetches the daily report on mount', async () => {
    render(<UsageSection />);
    await waitFor(() => expect(usageApi.get).toHaveBeenCalledWith('daily'));
  });

  it('filters totals by agent and limits model choices to that agent', async () => {
    render(<UsageSection />);
    const agentSelect = await screen.findByTestId('usage-agent-filter');

    await act(async () => {
      fireEvent.change(agentSelect, { target: { value: 'claude' } });
    });

    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$0.30');
    expect(screen.getByTestId('usage-model-filter')).toHaveValue('all');
    expect(screen.getByRole('option', { name: 'claude-opus-4-7' })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: 'gpt-4o' })).not.toBeInTheDocument();
    expect(screen.queryByTestId('usage-agent-codex')).not.toBeInTheDocument();
  });

  it('filters exact token components and cost by model', async () => {
    render(<UsageSection />);
    const modelSelect = await screen.findByTestId('usage-model-filter');

    await act(async () => {
      fireEvent.change(modelSelect, { target: { value: 'gpt-4o' } });
      fireEvent.click(screen.getByTestId('usage-details-toggle'));
    });

    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$0.12');
    const cells = screen.getByTestId('usage-table').querySelectorAll('tbody td');
    expect(cells[1]).toHaveTextContent('2k');
    expect(cells[2]).toHaveTextContent('500');
    expect(cells[3]).toHaveTextContent('500');
    expect(cells[4]).toHaveTextContent('3k');
  });

  it('switches between analysis rankings and usage details', async () => {
    render(<UsageSection />);
    await screen.findByTestId('usage-agent-filter');

    expect(screen.queryByTestId('usage-analysis')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('usage-analysis-toggle'));

    expect(screen.getByTestId('usage-analysis')).toBeInTheDocument();
    expect(screen.queryByTestId('usage-table')).not.toBeInTheDocument();
    expect(screen.getByText('usage.analysis.efficiencyTop')).toBeInTheDocument();
    expect(screen.getByText('usage.analysis.tipRtk')).toBeInTheDocument();
    expect(screen.getByText('usage.analysis.tipApi')).toBeInTheDocument();
    expect(screen.getByText('usage.analysis.tipLocal')).toBeInTheDocument();

    const mostUsed = within(screen.getByTestId('usage-analysis-most-used'));
    const mostUsedRows = mostUsed.getAllByRole('listitem');
    expect(mostUsedRows).toHaveLength(2);
    expect(mostUsedRows[0]).toHaveTextContent('1');
    expect(mostUsedRows[0]).toHaveTextContent('claude-opus-4-7');
    expect(mostUsedRows[0]).toHaveTextContent('10k usage.analysis.tokens');
    expect(mostUsedRows[0]).toHaveTextContent('$0.30');
    expect(mostUsedRows[1]).toHaveTextContent('2');
    expect(mostUsedRows[1]).toHaveTextContent('gpt-4o');
    expect(mostUsedRows[1]).toHaveTextContent('3k usage.analysis.tokens');
    expect(mostUsedRows[1]).toHaveTextContent('$0.12');

    const leastExpensive = within(screen.getByTestId('usage-analysis-least-expensive'));
    expect(leastExpensive.getAllByRole('listitem')[0]).toHaveTextContent('gpt-4o');
    expect([...document.querySelectorAll('.set-usage-efficiency-rank')]
      .map(rank => rank.textContent)).toEqual(['1', '2']);

    fireEvent.click(screen.getByTestId('usage-details-toggle'));
    expect(screen.queryByTestId('usage-analysis')).not.toBeInTheDocument();
    expect(screen.getByTestId('usage-table')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('usage-details-toggle'));
    expect(screen.queryByTestId('usage-table')).not.toBeInTheDocument();
  });

  it('handles a usage.get failure without crashing the card', async () => {
    usageApi.get.mockRejectedValueOnce(new Error('boom'));
    render(<UsageSection />);
    await waitFor(() => expect(usageApi.get).toHaveBeenCalled());
    // The card stays mounted — no throw escaped to the test.
    expect(screen.getByTestId('usage-section')).toBeDefined();
    expect(screen.getByTestId('usage-error')).toHaveTextContent('usage.errorRead');
  });

  it('turns a missing ccusage binary into a useful state', async () => {
    usageApi.get.mockRejectedValueOnce(new Error('ccusage not available (ENOENT)'));
    render(<UsageSection />);

    expect(await screen.findByTestId('usage-error')).toHaveTextContent('usage.errorToolMissing');
  });

  it('explains that the report is local and global', async () => {
    render(<UsageSection />);
    fireEvent.click(screen.getByRole('button', { name: 'usage.infoTitle' }));

    expect(screen.getByText('usage.infoLocal')).toBeInTheDocument();
    expect(screen.getByText('usage.infoScope')).toBeInTheDocument();
  });

  it('renders empty placeholder when periods is empty', async () => {
    usageApi.get.mockResolvedValueOnce({
      period_kind: 'daily',
      rows: [],
      totals: {
        input_tokens: 0,
        output_tokens: 0,
        cache_creation_tokens: 0,
        cache_read_tokens: 0,
        total_cost: 0,
        total_tokens: 0,
      },
      agents_detected: [],
    });
    render(<UsageSection />);
    expect(await screen.findByTestId('usage-empty')).toHaveTextContent('usage.empty');
  });
});

describe('UsageSection — period switching', () => {
  it('resets agent and model filters when the report period changes', async () => {
    render(<UsageSection />);
    const agentSelect = await screen.findByTestId('usage-agent-filter');
    await act(async () => {
      fireEvent.change(agentSelect, { target: { value: 'claude' } });
      fireEvent.change(screen.getByTestId('usage-model-filter'), {
        target: { value: 'claude-opus-4-7' },
      });
      fireEvent.click(screen.getByTestId('usage-period-weekly'));
    });

    await waitFor(() => expect(usageApi.get).toHaveBeenCalledWith('weekly'));
    expect(screen.getByTestId('usage-agent-filter')).toHaveValue('all');
    expect(screen.getByTestId('usage-model-filter')).toHaveValue('all');
  });

  it('opens agent details on selection, allows closing them and switches back from analysis', async () => {
    render(<UsageSection />);
    const agent = await screen.findByTestId('usage-agent-filter');
    const details = screen.getByTestId('usage-details-toggle');
    expect(details).toHaveAttribute('aria-expanded', 'false');
    fireEvent.change(agent, { target: { value: 'claude' } });
    expect(details).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('usage-table')).toHaveTextContent('$0.30');
    fireEvent.click(details);
    expect(screen.queryByTestId('usage-table')).toBeNull();
    fireEvent.click(screen.getByTestId('usage-analysis-toggle'));
    fireEvent.change(agent, { target: { value: 'codex' } });
    expect(screen.queryByTestId('usage-analysis')).toBeNull();
    expect(screen.getByTestId('usage-table')).toHaveTextContent('$0.12');
  });

  it('sums calendar years across CLI and HTTP, then reuses monthly data for all time', async () => {
    const sample = await usageApi.get();
    usageApi.get.mockClear().mockResolvedValue({
      ...sample, period_kind: 'monthly', totals: { ...sample.totals, total_cost: 9 },
      rows: [['2026-01', 2], ['2025-12', 4], ['2026-12', 3]].map(([period, total_cost]) => ({
        ...sample.rows[0], period, total_cost,
      })),
    });
    usageApi.http.mockResolvedValue([
      { day: '2024-02-29', provider: 'OpenRouter', cost_usd: 2, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
      { day: '2025-12-31', provider: 'LiteLLM', cost_usd: 1, unpriced: 1, calls: 2, failed_without_usage: 0, tokens: null },
      { day: '2026-01-01', provider: 'LiteLLM', cost_usd: 3, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
    ]);
    render(<UsageSection />);
    fireEvent.click(screen.getByTestId('usage-period-yearly'));
    expect(await screen.findByTestId('usage-combined')).toHaveTextContent('$8.00');
    expect(usageApi.get).toHaveBeenLastCalledWith('monthly');
    const bucket = screen.getByTestId('usage-bucket');
    expect(bucket).toHaveValue('2026');
    fireEvent.click(screen.getByTestId('usage-details-toggle'));
    expect(within(screen.getByTestId('usage-table')).getAllByRole('row')).toHaveLength(3);
    fireEvent.change(bucket, { target: { value: '2025' } });
    expect(screen.getByTestId('usage-combined')).toHaveTextContent('$5.00');
    expect(screen.getByTestId('usage-unpriced')).toHaveTextContent('usage.unpriced(1)');
    fireEvent.change(bucket, { target: { value: '2024' } });
    expect(screen.getByTestId('usage-combined')).toHaveTextContent('$2.00');
    expect(screen.queryByTestId('usage-total-cost')).toBeNull();
    fireEvent.click(screen.getByTestId('usage-period-all'));
    expect(screen.queryByTestId('usage-bucket')).toBeNull();
    expect(screen.getByTestId('usage-combined')).toHaveTextContent('$15.00');
    expect(usageApi.get).toHaveBeenCalledTimes(2);
    expect(usageApi.http).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('usage-period-monthly'));
    expect(screen.getByTestId('usage-bucket')).toHaveValue('2026-12');
    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$3.00');
  });

  it('ignores a click on the active tab and keeps refresh available', async () => {
    render(<UsageSection />);
    await screen.findByTestId('usage-total-cost');
    fireEvent.click(screen.getByTestId('usage-period-daily'));
    expect(screen.getByTestId('usage-refresh')).toBeEnabled();
    expect(usageApi.get).toHaveBeenCalledTimes(1);
  });

  it('shows the selected bucket even when all three reports share a lifetime total', async () => {
    const sample = await usageApi.get();
    const row = sample.rows[0];
    const reports = {
      daily: ['2026-05-28', 1],
      weekly: ['2026-05-25', 4],
      monthly: ['2026-05', 8],
    } as const;
    usageApi.get.mockImplementation(async (kind: keyof typeof reports) => {
      const [period, cost] = reports[kind];
      return {
        ...sample, period_kind: kind, totals: { ...sample.totals, total_cost: 10 },
        rows: [
          { ...row, period, total_cost: cost, total_tokens: cost * 100 },
          { ...row, period: kind === 'monthly' ? '2026-04' : '2026-04-06', total_cost: 10 - cost },
        ],
      };
    });
    render(<UsageSection />);
    expect(await screen.findByTestId('usage-total-cost')).toHaveTextContent('$1.00');
    for (const kind of ['weekly', 'monthly', 'daily'] as const) {
      fireEvent.click(screen.getByTestId(`usage-period-${kind}`));
      const [key, cost] = reports[kind];
      expect(await screen.findByTestId('usage-total-cost')).toHaveTextContent(`$${cost}.00`);
      expect(screen.getByTestId('usage-total-tokens')).toHaveTextContent(String(cost * 100));
      expect(screen.getByTestId('usage-bucket')).toHaveValue(key);
      expect(usageApi.get).toHaveBeenLastCalledWith(kind);
    }
    fireEvent.change(screen.getByTestId('usage-bucket'), { target: { value: '2026-04-06' } });
    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$9.00');
    fireEvent.change(screen.getByTestId('usage-bucket'), { target: { value: 'all' } });
    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$10.00');
  });

  it('hides stale figures and ignores a late refresh after switching tabs', async () => {
    const sample = await usageApi.get();
    function pending() {
      let resolve!: (value: typeof sample) => void;
      const promise = new Promise<typeof sample>(done => { resolve = done; });
      return { promise, resolve };
    }
    const slow = pending();
    const weekly = pending();
    usageApi.get.mockResolvedValueOnce(sample).mockReturnValueOnce(slow.promise).mockReturnValueOnce(weekly.promise);
    render(<UsageSection />);
    await screen.findByTestId('usage-total-cost');
    const section = screen.getByTestId('usage-section');
    vi.spyOn(section, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 800, 526.5));
    fireEvent.click(screen.getByTestId('usage-refresh'));
    expect(section.style.minHeight).toBe('526.5px');
    fireEvent.click(screen.getByTestId('usage-period-weekly'));
    expect(section.style.minHeight).toBe('526.5px');
    expect(screen.queryByTestId('usage-total-cost')).toBeNull();
    expect(screen.getByTestId('usage-loading')).toBeVisible();
    await act(async () => weekly.resolve({
      ...sample, period_kind: 'weekly', rows: [{ ...sample.rows[0], period: '2026-05-25', total_cost: 5 }],
    }));
    expect(section.style.minHeight).toBe('');
    await act(async () => slow.resolve(sample));
    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$5.00');
    expect(screen.getByTestId('usage-bucket')).toHaveValue('2026-05-25');
  });
});

describe('UsageSection — refresh', () => {
  it('refreshes the selected period', async () => {
    render(<UsageSection />);
    await screen.findByTestId('usage-total-cost');
    fireEvent.click(screen.getByTestId('usage-period-weekly'));
    await screen.findByTestId('usage-total-cost');
    fireEvent.click(screen.getByTestId('usage-refresh'));
    await waitFor(() => expect(usageApi.get).toHaveBeenCalledTimes(3));
    expect(usageApi.get).toHaveBeenLastCalledWith('weekly');
  });

  it('shows the versions and opens the update with the command for the way ccusage was found', async () => {
    rtkApi.version.mockResolvedValue(ccusageRelease());
    render(<UsageSection />);
    expect(await screen.findByTestId('ccusage-release')).toHaveTextContent('config.ccusageVersion(20.0.42|20.0.51)');
    const pill = screen.getByTestId('ccusage-update-pill');
    expect(pill).toHaveTextContent('config.update.pill(20.0.51)');
    fireEvent.click(pill);
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveTextContent('config.update.modalTitle(ccusage)');
    expect(dialog.querySelector('pre')).toHaveTextContent('npx --yes ccusage@20.0.51 --version');
    expect(dialog).not.toHaveTextContent('config.update.unconfirmed');
  });

  it('says the latest version is unconfirmed when the release check failed', async () => {
    rtkApi.version.mockResolvedValue(ccusageRelease({ check_error: 'Official source timed out.' }));
    render(<UsageSection />);
    expect(await screen.findByText('config.releaseCheckFailed(Official source timed out.)')).toBeInTheDocument();
    const pill = screen.getByTestId('ccusage-update-pill');
    expect(pill).toHaveTextContent('config.update.pillUnconfirmed(20.0.51)');
    fireEvent.click(pill);
    expect(screen.getByRole('dialog')).toHaveTextContent('config.update.unconfirmed(Official source timed out.)');
  });

  it('explains instead of guessing when Kronn cannot tell how ccusage was installed', async () => {
    rtkApi.version.mockResolvedValue(ccusageRelease({ update_command: null }));
    render(<UsageSection />);
    fireEvent.click(await screen.findByTestId('ccusage-update-pill'));
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveTextContent('config.update.noCommand(ccusage)');
    expect(dialog.querySelector('pre')).toBeNull();
  });

  it('shows no update pill when ccusage is current, and reloads the release with the refresh button', async () => {
    render(<UsageSection />);
    expect(await screen.findByTestId('ccusage-release')).toHaveTextContent('config.ccusageVersion(20.0.42|20.0.42)');
    expect(screen.queryByTestId('ccusage-update-pill')).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByTestId('usage-refresh')).not.toBeDisabled());
    fireEvent.click(screen.getByTestId('usage-refresh'));
    await waitFor(() => expect(rtkApi.version).toHaveBeenCalledTimes(2));
  });
});

describe('combined agent spending', () => {
  it('keeps known zero, unknown prices and the CLI subtotal distinct', async () => {
    usageApi.http.mockResolvedValue([
      { day: '2026-05-28', provider: 'OpenRouter', cost_usd: 0.58, unpriced: 1, calls: 2, failed_without_usage: 0, tokens: null },
      { day: '2026-05-28', provider: 'LiteLLM', cost_usd: null, unpriced: 2, calls: 3, failed_without_usage: 0, tokens: null },
      { day: '2026-05-28', provider: 'Ollama', cost_usd: 0, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
      { day: '2026-05-27', provider: 'LiteLLM', cost_usd: 3, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
    ]);
    render(<UsageSection />);
    expect(await screen.findByTestId('usage-combined')).toHaveTextContent('$1.00');
    expect(screen.getByTestId('usage-unpriced')).toHaveTextContent('usage.unpriced(3)');
    expect(screen.getByTestId('usage-http-LiteLLM')).toHaveTextContent('usage.unknown');
    expect(screen.getByTestId('usage-http-Ollama')).toHaveTextContent('$0.00');
    fireEvent.change(screen.getByTestId('usage-agent-filter'), { target: { value: 'claude' } });
    expect(screen.getByTestId('usage-total-cost')).toHaveTextContent('$0.30');
    expect(screen.getByTestId('usage-combined')).toHaveTextContent('$1.00');
    fireEvent.change(screen.getByTestId('usage-bucket'), { target: { value: 'all' } });
    expect(screen.getByTestId('usage-combined')).toHaveTextContent('$4.00');
  });

  it('counts calls, priced calls, failures and tokens per provider over the period', async () => {
    usageApi.http.mockResolvedValue([
      { day: '2026-05-28', provider: 'LiteLLM', cost_usd: 0.4, unpriced: 1, calls: 9, failed_without_usage: 5, tokens: 700 },
      { day: '2026-05-28', provider: 'Ollama', cost_usd: null, unpriced: 0, calls: 2, failed_without_usage: 2, tokens: null },
    ]);
    render(<UsageSection />);
    const litellm = await screen.findByTestId('usage-http-LiteLLM');
    expect(litellm).toHaveTextContent('usage.httpCalls(9|3)');
    expect(litellm).toHaveTextContent('usage.httpTokens(700|700)');
    expect(litellm).toHaveTextContent('usage.unpriced(1)');
    expect(litellm).toHaveTextContent('usage.httpFailedCalls(5)');
    const ollama = screen.getByTestId('usage-http-Ollama');
    expect(ollama).toHaveTextContent('usage.tokensUnknown');
    expect(ollama).not.toHaveTextContent('usage.unpriced');
    expect(screen.queryByText('usage.weekHelp')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('usage-period-weekly'));
    expect(await screen.findByText('usage.weekHelp')).toBeInTheDocument();
  });

  it('groups HTTP days by Monday and month, even without ccusage', async () => {
    usageApi.get.mockRejectedValue(new Error('ccusage not available'));
    usageApi.http.mockResolvedValue([
      { day: '2026-03-29', provider: 'LiteLLM', cost_usd: 4, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
      { day: '2026-03-30', provider: 'OpenRouter', cost_usd: 2, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
      { day: '2026-04-01', provider: 'OpenRouter', cost_usd: 1, unpriced: 0, calls: 1, failed_without_usage: 0, tokens: null },
    ]);
    render(<UsageSection />);
    expect(await screen.findByTestId('usage-combined')).toHaveTextContent('$1.00');
    expect(screen.getByTestId('usage-error')).toHaveTextContent('usage.errorToolMissing');
    fireEvent.click(screen.getByTestId('usage-period-weekly'));
    expect(await screen.findByTestId('usage-combined')).toHaveTextContent('$3.00');
    expect(screen.getByTestId('usage-bucket')).toHaveValue('2026-03-30');
    fireEvent.click(screen.getByTestId('usage-period-monthly'));
    expect(await screen.findByTestId('usage-combined')).toHaveTextContent('$1.00');
    expect(usageApi.http).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('usage-refresh'));
    await waitFor(() => expect(usageApi.http).toHaveBeenCalledTimes(2));
  });

  it('does not turn a missing HTTP price into a free call', async () => {
    usageApi.http.mockResolvedValue([{ day: '2026-05-29', provider: 'other', cost_usd: null, unpriced: 1, calls: 2, failed_without_usage: 0, tokens: null }]);
    render(<UsageSection />);
    expect(await screen.findByTestId('usage-combined')).toHaveTextContent('usage.unknown');
    expect(screen.queryByTestId('usage-total-cost')).toBeNull();
  });

  it('keeps ccusage available when the HTTP report fails', async () => {
    usageApi.http.mockRejectedValue(new Error('HTTP unavailable'));
    render(<UsageSection />);
    expect(await screen.findByTestId('usage-total-cost')).toHaveTextContent('$0.42');
    expect(screen.getByText('usage.httpFailed')).toBeVisible();
  });
});
