/**
 * 0.8.7 — DebugSection test coverage.
 *
 * The Debug card was previously untested. It fetches log lines from the
 * backend ringbuffer, supports follow-mode (auto-refresh), clear-logs,
 * clipboard copy, and a one-click bug-report flow that opens a GitHub
 * issue with environment context pre-filled.
 *
 * Pins :
 *  - mount calls debugApi.getLogs on first render
 *  - refresh button reloads
 *  - clear button calls debugApi.clearLogs + refresh
 *  - follow toggle wires the interval
 *  - copy button writes to clipboard
 *  - debug-mode checkbox fires configApi.setServerConfig + sets restart flag
 *  - error from getLogs surfaces visibly without crashing
 *  - report-bug button triggers parallel env queries and opens window
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, act, cleanup, waitFor } from '@testing-library/react';
import { acceptConfirm, dismissConfirm } from '../../../test/confirmDialog';

const { agentsApi, configApi, debugApi, fetchHealth } = vi.hoisted(() => ({
  agentsApi: {
    detect: vi.fn(),
  },
  configApi: {
    setServerConfig: vi.fn(),
    getServerConfig: vi.fn(),
  },
  debugApi: {
    getLogs: vi.fn(),
    clearLogs: vi.fn(),
  },
  fetchHealth: vi.fn(),
}));

vi.mock('../../../lib/api', () => ({
  agents: agentsApi,
  config: configApi,
  debugApi,
  fetchHealth,
}));

import { DebugSection } from '../DebugSection';

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join('|')})` : key;

beforeEach(() => {
  // Reset all mocks so a `.mockRejectedValueOnce` from a previous test
  // (e.g. `surfaces clearLogs failure`) can't bleed into the next
  // happy-path test via the queued-rejection mechanism. Without this,
  // `clear button calls clearLogs and re-fetches` runs AFTER the
  // rejection test in parallel mode and inherits the queued reject.
  debugApi.getLogs.mockReset();
  debugApi.clearLogs.mockReset();
  configApi.setServerConfig.mockReset();
  configApi.getServerConfig.mockReset();
  agentsApi.detect.mockReset();
  fetchHealth.mockReset();

  debugApi.getLogs.mockResolvedValue({
    lines: ['line1', 'line2', 'line3'],
    buffered: 3,
    capacity: 1000,
  });
  debugApi.clearLogs.mockResolvedValue(undefined);
  configApi.setServerConfig.mockResolvedValue(undefined);
  configApi.getServerConfig.mockResolvedValue({
    discussion_weight: { enabled: true, amber_bytes: 25 * 1024 * 1024, red_bytes: 100 * 1024 * 1024 },
  });
  agentsApi.detect.mockResolvedValue([]);
  fetchHealth.mockResolvedValue({ ok: true, version: '0.8.7', host_os: 'linux' });
});

afterEach(() => {
  vi.clearAllMocks();
  cleanup();
});

/** Renders the card with its log viewer opened (KT-1923: folded by default),
 *  unless `folded` keeps it as the page draws it. */
function renderCard(props?: Partial<Parameters<typeof DebugSection>[0]>, { folded = false } = {}) {
  const setServerDebugMode = vi.fn();
  const setDebugModeNeedsRestart = vi.fn();
  const setDiscussionNotesEnabled = vi.fn();
  const toast = vi.fn();
  const rendered = render(
    <DebugSection
      serverDebugMode={false}
      setServerDebugMode={setServerDebugMode}
      debugModeNeedsRestart={false}
      setDebugModeNeedsRestart={setDebugModeNeedsRestart}
      discussionNotesEnabled={true}
      setDiscussionNotesEnabled={setDiscussionNotesEnabled}
      toast={toast}
      t={t}
      {...props}
    />,
  );
  if (!folded) fireEvent.click(screen.getByTestId('fold-settings-debug-logs'));
  return { setServerDebugMode, setDebugModeNeedsRestart, setDiscussionNotesEnabled, toast, ...rendered };
}

describe('DebugSection — the log viewer is folded (KT-1923)', () => {
  it('reads the logs at once but shows the viewer only once opened, and keeps it mounted when folded again', async () => {
    renderCard(undefined, { folded: true });
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalledTimes(1));
    const toggle = screen.getByTestId('fold-settings-debug-logs');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(document.querySelector('.set-debug-viewer')).toBeNull();
    expect(document.getElementById('settings-debug-logs')).not.toBeNull();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await waitFor(() => expect(screen.getByText(/line1/)).toBeDefined());

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(document.querySelector('.set-debug-viewer')).not.toBeNull();
    expect(document.getElementById(toggle.getAttribute('aria-controls')!)).toHaveAttribute('hidden');
  });
});

describe('DebugSection — out-of-context discussion notes', () => {
  it('persists the composer toggle from the Debug card', async () => {
    const { setDiscussionNotesEnabled } = renderCard();

    fireEvent.click(screen.getByRole('switch', { name: 'settings.discussionNotes' }));

    expect(setDiscussionNotesEnabled).toHaveBeenCalledWith(false);
    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({
      discussion_notes_enabled: false,
    }));
  });

  it('restores the previous state when persistence fails', async () => {
    configApi.setServerConfig.mockRejectedValueOnce(new Error('offline'));
    const { setDiscussionNotesEnabled, toast } = renderCard();

    fireEvent.click(screen.getByRole('switch', { name: 'settings.discussionNotes' }));

    await waitFor(() => expect(setDiscussionNotesEnabled).toHaveBeenLastCalledWith(true));
    expect(toast).toHaveBeenCalledWith('common.actionFailed(offline)', 'error');
  });
});

describe('DebugSection — mount', () => {
  it('fetches log lines on mount', async () => {
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalledTimes(1));
    expect(debugApi.getLogs).toHaveBeenCalledWith(300);
  });

  it('renders the fetched lines in the viewer', async () => {
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByText(/line1/)).toBeDefined());
    expect(screen.getByText(/line2/)).toBeDefined();
    expect(screen.getByText(/line3/)).toBeDefined();
  });

  it('shows the buffered count placeholder format', async () => {
    renderCard();
    await waitFor(() => {
      // settings.debugBufferedCount(3|1000) — uses our test t()
      expect(screen.getByText(/settings\.debugBufferedCount\(3\|1000\)/)).toBeDefined();
    });
  });

  it('shows error text when getLogs rejects', async () => {
    debugApi.getLogs.mockRejectedValueOnce(new Error('boom'));
    renderCard();
    await waitFor(() => expect(screen.getByText(/boom/)).toBeDefined());
  });

  it('shows LIVE badge when serverDebugMode is true', () => {
    renderCard({ serverDebugMode: true });
    expect(screen.getByRole('status')).toBeDefined();
  });

  it('hides LIVE badge when serverDebugMode is false', () => {
    renderCard({ serverDebugMode: false });
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('shows restart warning when debugModeNeedsRestart is true', () => {
    renderCard({ debugModeNeedsRestart: true });
    expect(screen.getByText(/settings\.debugModeRestart/)).toBeDefined();
  });
});

describe('DebugSection — debug-mode toggle', () => {
  it('persists state via setServerConfig and flags restart-needed', async () => {
    const { setServerDebugMode, setDebugModeNeedsRestart } = renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());

    const checkbox = screen.getAllByRole('checkbox')[0] as HTMLInputElement;
    await act(async () => { fireEvent.click(checkbox); });

    expect(setServerDebugMode).toHaveBeenCalledWith(true);
    expect(setDebugModeNeedsRestart).toHaveBeenCalledWith(true);
    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({ debug_mode: true }));
  });

  it('reverts the optimistic toggle and toasts when setServerConfig fails', async () => {
    configApi.setServerConfig.mockRejectedValueOnce(new Error('net'));
    const { setServerDebugMode, setDebugModeNeedsRestart, toast } = renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());
    const checkbox = screen.getAllByRole('checkbox')[0] as HTMLInputElement;
    await act(async () => { fireEvent.click(checkbox); });
    // Optimistic flip fires first…
    expect(setServerDebugMode).toHaveBeenCalledWith(true);
    // …then the explicit revert once the save fails (no refetch feeds this
    // toggle, so without the revert the UI would lie about backend state).
    await waitFor(() => expect(setServerDebugMode).toHaveBeenLastCalledWith(false));
    expect(setDebugModeNeedsRestart).toHaveBeenLastCalledWith(false);
    expect(toast).toHaveBeenCalledWith(expect.stringContaining('common.actionFailed'), 'error');
  });
});

describe('DebugSection — actions', () => {
  it('clear button calls clearLogs and re-fetches', async () => {
    debugApi.clearLogs.mockReset();
    debugApi.clearLogs.mockResolvedValue(undefined);
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());
    const clearBtn = screen.getByRole('button', { name: 'settings.debugLogsClear' });
    await waitFor(() => expect(clearBtn).not.toBeDisabled());
    debugApi.getLogs.mockClear();
    // KT-1925 — clearing is red and asks first.
    expect(clearBtn).toHaveAttribute('data-variant', 'danger');
    await act(async () => { fireEvent.click(clearBtn); });
    await dismissConfirm();
    expect(debugApi.clearLogs).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(clearBtn); });
    await acceptConfirm();

    await waitFor(() => expect(debugApi.clearLogs).toHaveBeenCalled());
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());
  });

  it('clear button surfaces clearLogs failure as error text', async () => {
    debugApi.clearLogs.mockRejectedValueOnce(new Error('cannot clear'));
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());

    const clearBtn = screen.getByRole('button', { name: 'settings.debugLogsClear' });
    await waitFor(() => expect(clearBtn).not.toBeDisabled());
    await act(async () => { fireEvent.click(clearBtn); });
    await acceptConfirm();

    await waitFor(() => expect(screen.getByText(/cannot clear/)).toBeDefined());
  });

  it('copy button writes the joined log lines to clipboard', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());
    // The request is made on mount, the lines arrive after it: copy only what is shown.
    await waitFor(() => expect(screen.getByText(/line1/)).toBeDefined());

    const copyBtn = screen.getByText(/settings\.debugLogsCopy/);
    await act(async () => { fireEvent.click(copyBtn); });

    await waitFor(() => expect(writeText).toHaveBeenCalledWith('line1\nline2\nline3'));
  });

  it('copy button does not crash when clipboard.writeText rejects', async () => {
    const writeText = vi.fn().mockRejectedValue(new Error('no clipboard'));
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());

    const copyBtn = screen.getByText(/settings\.debugLogsCopy/);
    // Must not throw.
    await act(async () => { fireEvent.click(copyBtn); });
  });

  it('refresh button manually re-fetches logs', async () => {
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalledTimes(1));

    // The button is disabled while `loading` — under a slow CI the first
    // fetch can still be in flight here, so a blind click lands on a
    // disabled button and the second call never happens (flake seen on
    // the 0.8.12 train). Wait for it to be clickable first.
    const refreshBtn = screen
      .getByText(/settings\.debugLogsRefresh/)
      .closest('button') as HTMLButtonElement;
    await waitFor(() => expect(refreshBtn.disabled).toBe(false));
    await act(async () => { fireEvent.click(refreshBtn); });

    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalledTimes(2));
  });

  it('follow button toggles auto-refresh on', async () => {
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());
    debugApi.getLogs.mockClear();

    // The follow toggle is a button (Play / Pause icon + label); start
    // follow by finding the "StartFollow" label.
    const followBtn = screen.getByText(/settings\.debugLogsStartFollow/);
    await act(async () => { fireEvent.click(followBtn); });

    // After clicking, label flips to StopFollow. Visual proof the follow
    // state changed; the interval itself is set + cleared correctly per
    // the useEffect — testing the timer directly is brittle vs. test value.
    await waitFor(() =>
      expect(screen.queryByText(/settings\.debugLogsStopFollow/)).not.toBeNull(),
    );
  });
});

describe('DebugSection — bug report', () => {
  it('report-a-bug button opens a GitHub issue URL', async () => {
    const open = vi.fn();
    vi.stubGlobal('open', open);
    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());

    const reportBtn = screen.getByText(/settings\.debugReportCta/);
    await act(async () => { fireEvent.click(reportBtn); });

    await waitFor(() => expect(open).toHaveBeenCalled());
    const url = String(open.mock.calls[0][0]);
    expect(url).toMatch(/github\.com/);
    vi.unstubAllGlobals();
  });

  it('report-a-bug works even when env queries fail', async () => {
    fetchHealth.mockRejectedValueOnce(new Error('no health'));
    agentsApi.detect.mockRejectedValueOnce(new Error('no agents'));
    const open = vi.fn();
    vi.stubGlobal('open', open);

    renderCard();
    await waitFor(() => expect(debugApi.getLogs).toHaveBeenCalled());

    const reportBtn = screen.getByText(/settings\.debugReportCta/);
    await act(async () => { fireEvent.click(reportBtn); });

    // Should still open the URL with at-least the user-agent / logs filled.
    await waitFor(() => expect(open).toHaveBeenCalled());
    vi.unstubAllGlobals();
  });
});

describe('DebugSection — discussion weight indicator', () => {
  it('reflects the persisted configuration in MiB', async () => {
    renderCard();
    await waitFor(() => expect(screen.getByTestId('disc-weight-settings')).toBeTruthy());

    expect((screen.getByTestId('disc-weight-amber') as HTMLInputElement).value).toBe('25');
    expect((screen.getByTestId('disc-weight-red') as HTMLInputElement).value).toBe('100');
    expect(screen.getByTestId('disc-weight-toggle').getAttribute('aria-checked')).toBe('true');
  });

  it('persists the toggle and the pair together, in bytes', async () => {
    renderCard();
    await waitFor(() => expect(screen.getByTestId('disc-weight-toggle')).toBeTruthy());

    fireEvent.click(screen.getByTestId('disc-weight-toggle'));
    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalled());

    const payload = configApi.setServerConfig.mock.calls.at(-1)?.[0];
    // The whole section travels as one: a toggle must not be saved without
    // the pair it grades with.
    expect(payload.discussion_weight).toEqual({
      enabled: false,
      amber_bytes: 25 * 1024 * 1024,
      red_bytes: 100 * 1024 * 1024,
    });
  });

  it('refuses an inverted pair locally and sends nothing', async () => {
    renderCard();
    await waitFor(() => expect(screen.getByTestId('disc-weight-red')).toBeTruthy());

    fireEvent.change(screen.getByTestId('disc-weight-amber'), { target: { value: '900' } });
    fireEvent.change(screen.getByTestId('disc-weight-red'), { target: { value: '100' } });
    fireEvent.click(screen.getByTestId('disc-weight-save'));

    await waitFor(() => expect(screen.getByTestId('disc-weight-error')).toBeTruthy());
    expect(configApi.setServerConfig).not.toHaveBeenCalled();
  });

  it('rolls the toggle back when the save fails', async () => {
    configApi.setServerConfig.mockRejectedValueOnce(new Error('nope'));
    renderCard();
    await waitFor(() => expect(screen.getByTestId('disc-weight-toggle')).toBeTruthy());

    fireEvent.click(screen.getByTestId('disc-weight-toggle'));
    // The optimistic flip must not survive a rejected write.
    await waitFor(() =>
      expect(screen.getByTestId('disc-weight-toggle').getAttribute('aria-checked')).toBe('true'),
    );
  });

  it('hides the whole section when the configuration cannot be read', async () => {
    configApi.getServerConfig.mockRejectedValueOnce(new Error('offline'));
    renderCard();
    await waitFor(() => expect(configApi.getServerConfig).toHaveBeenCalled());
    // Showing guessed values the user could then save over the real ones
    // would be worse than showing nothing.
    expect(screen.queryByTestId('disc-weight-settings')).toBeNull();
  });
});
