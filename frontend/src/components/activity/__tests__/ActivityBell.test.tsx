import { useState } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../../lib/I18nContext';
import { SYNCED_KEYS } from '../../../lib/uiPreferences';
import type { ActivityOverview, ActivityRow } from '../../../types/generated';
import { SidePanelShell } from '../../SidePanelShell';
import { ACTIVITY_PINNED_KEY, ActivityBell } from '../ActivityBell';

vi.mock('../../../lib/api', async () => {
  const { buildApiMock } = await import('../../../test/apiMock');
  return buildApiMock();
});

import { activity as activityApi } from '../../../lib/api';
import type { WsMessage } from '../../../types/generated';
import { ACTIVITY_PUSH_COALESCE_MS } from '../../../hooks/useActivityOverview';

const ws: { message?: (message: WsMessage) => void; connect?: () => void } = {};
vi.mock('../../../hooks/useWebSocket', () => ({
  useWebSocket: (onMessage: (message: WsMessage) => void, onConnect?: () => void) => {
    ws.message = onMessage;
    if (onConnect) ws.connect = onConnect;
    else delete ws.connect;
    return { connected: true, connectionState: 'connected' };
  },
}));

const runUpdated = (status: string): WsMessage => ({
  type: 'workflow_run_updated', run_id: 'run-1', workflow_id: 'wf-1', status,
  step_index: 2, total_steps: 5, current_step: 'deployer_gate',
});

const row = (overrides: Partial<ActivityRow> & Pick<ActivityRow, 'id' | 'type'>): ActivityRow => ({
  compartment: 'running', state: 'running', source: 'test', title: overrides.id,
  started_at: '2026-11-10T11:56:00Z', stalled: false, actions: [], ...overrides,
});

const overview = (rows: ActivityRow[]): ActivityOverview => ({
  rows, stall_after_secs: 900, generated_at: '2026-11-10T12:00:00Z', unavailable_sources: [],
});

function serve(rows: ActivityRow[]) {
  vi.mocked(activityApi.overview).mockResolvedValue(overview(rows));
}

async function renderBell(props: Partial<React.ComponentProps<typeof ActivityBell>> = {}) {
  await act(async () => {
    render(<I18nProvider><ActivityBell onOpenLink={vi.fn()} {...props} /></I18nProvider>);
  });
  return screen.getByTestId('activity-bell');
}

beforeEach(() => { serve([]); localStorage.clear(); });
afterEach(() => { cleanup(); vi.useRealTimers(); vi.clearAllMocks(); });

describe('ActivityBell', () => {
  it('is always in the header, even with nothing running, and it stands still', async () => {
    const bell = await renderBell();
    expect(bell).toBeInTheDocument();
    expect(bell).toHaveAttribute('data-running', 'false');
    expect(bell).toHaveAccessibleName('Activité — rien en cours');
    expect(screen.queryByTestId('activity-bell-badge')).toBeNull();
  });

  it('animates while something runs and says how many in its accessible name', async () => {
    serve([
      row({ id: 'a', type: 'agent_turn' }),
      row({ id: 'b', type: 'workflow_run', state: 'queued' }),
    ]);
    const bell = await renderBell();
    expect(bell).toHaveAttribute('data-running', 'true');
    expect(bell).toHaveAccessibleName('Activité — 2 en cours');
  });

  it('does not animate for a run that is only paused on a provider quota', async () => {
    serve([row({ id: 'p', type: 'workflow_run', state: 'paused', wake_at: '2026-11-11T02:02:00Z' })]);
    const bell = await renderBell();
    expect(bell).toHaveAttribute('data-running', 'false');
    expect(bell).toHaveAccessibleName('Activité — 1 en cours');
  });

  it('stops animating once what ran has finished, on the next poll', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    serve([row({ id: 'a', type: 'agent_turn' })]);
    const bell = await renderBell();
    expect(bell).toHaveAttribute('data-running', 'true');

    serve([]);
    await act(async () => { vi.advanceTimersByTime(3_000); });
    expect(bell).toHaveAttribute('data-running', 'false');
  });

  it('polls quickly while something runs and slowly when idle', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    await renderBell();
    expect(activityApi.overview).toHaveBeenCalledTimes(1);
    await act(async () => { vi.advanceTimersByTime(14_000); });
    expect(activityApi.overview).toHaveBeenCalledTimes(1);
    await act(async () => { vi.advanceTimersByTime(1_000); });
    expect(activityApi.overview).toHaveBeenCalledTimes(2);
  });

  it('carries a counter for what waits for the owner', async () => {
    serve([
      row({ id: 'ask1', type: 'agent_turn', compartment: 'needs_decision' }),
      row({ id: 'ask2', type: 'agent_turn', compartment: 'needs_decision' }),
      row({ id: 'run', type: 'agent_turn' }),
    ]);
    const bell = await renderBell();
    expect(screen.getByTestId('activity-bell-badge')).toHaveTextContent('2');
    expect(bell).toHaveAccessibleName('Activité — 2 vous attendent, 1 en cours');
  });

  it('opens the panel on click and closes it on a second click, keeping its disclosure state honest', async () => {
    serve([row({ id: 'a', type: 'agent_turn', title: 'Fix the login' })]);
    const bell = await renderBell();
    expect(bell).toHaveAttribute('aria-haspopup', 'dialog');
    expect(bell).toHaveAttribute('aria-expanded', 'false');
    expect(bell).not.toHaveAttribute('aria-controls');

    await act(async () => { fireEvent.click(bell); });
    expect(screen.getByRole('dialog', { name: 'Activité' })).toHaveTextContent('Fix the login');
    expect(bell).toHaveAttribute('aria-expanded', 'true');
    expect(bell).toHaveAttribute('aria-controls', 'activity-panel');

    // A pointerdown on the trigger is not an outside click: the click that
    // follows closes the panel instead of reopening it.
    await act(async () => {
      fireEvent.pointerDown(bell);
      fireEvent.click(bell);
    });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(bell).toHaveAttribute('aria-expanded', 'false');
  });

  it('shows the current state when opened, not the last poll', async () => {
    const bell = await renderBell();
    expect(activityApi.overview).toHaveBeenCalledTimes(1);
    serve([row({ id: 'new', type: 'agent_turn', title: 'Started a second ago' })]);
    await act(async () => { fireEvent.click(bell); });
    expect(activityApi.overview).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('dialog')).toHaveTextContent('Started a second ago');
  });

  it('closes the panel and hands the link over when a row is opened', async () => {
    serve([row({ id: 'a', type: 'agent_turn', title: 'Fix the login', link: { target: 'discussion', id: 'd1' } })]);
    const onOpenLink = vi.fn();
    const bell = await renderBell({ onOpenLink });
    await act(async () => { fireEvent.click(bell); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir Fix the login' })); });
    expect(onOpenLink).toHaveBeenCalledWith({ target: 'discussion', id: 'd1' });
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('lists a workflow awaiting approval as a decision, names its lines and opens the review', async () => {
    serve([row({
      id: 'workflow_approvals:wf-1', type: 'workflow_approval', compartment: 'needs_decision', state: 'paused',
      title: 'PR Review v3.4', detail: '4', link: { target: 'workflow_review', id: 'wf-1' },
    })]);
    const onOpenLink = vi.fn();
    const bell = await renderBell({ onOpenLink });
    expect(screen.getByTestId('activity-bell-badge')).toHaveTextContent('1');
    await act(async () => { fireEvent.click(bell); });
    const entry = screen.getByRole('dialog');
    expect(entry).toHaveTextContent('PR Review v3.4');
    expect(entry).toHaveTextContent('4 lignes');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir PR Review v3.4' })); });
    expect(onOpenLink).toHaveBeenCalledWith({ target: 'workflow_review', id: 'wf-1' });
  });

  it('lists a run stopped on a Gate as a decision, without pause wording, and opens the run', async () => {
    serve([row({
      id: 'workflow_runs:run-1', type: 'workflow_gate', compartment: 'needs_decision', state: 'paused',
      title: 'to-test-cross-repo', link: { target: 'workflow', id: 'wf-1', run_id: 'run-1' },
    })]);
    const onOpenLink = vi.fn();
    const bell = await renderBell({ onOpenLink });
    expect(screen.getByTestId('activity-bell-badge')).toHaveTextContent('1');
    await act(async () => { fireEvent.click(bell); });
    const entry = screen.getByRole('dialog');
    expect(screen.getByTestId('activity-waiting')).toHaveTextContent('Vous attend');
    expect(entry).toHaveTextContent('Validation humaine');
    expect(screen.queryByTestId('activity-row-state')).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir to-test-cross-repo' })); });
    expect(onOpenLink).toHaveBeenCalledWith({ target: 'workflow', id: 'wf-1', run_id: 'run-1' });
  });

  it('reads the overview once per burst of pushed run updates, without waiting for the poll', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'] });
    await renderBell();
    const before = vi.mocked(activityApi.overview).mock.calls.length;
    serve([row({
      id: 'workflow_runs:run-1', type: 'workflow_gate', compartment: 'needs_decision', state: 'paused',
    })]);
    act(() => {
      ws.message?.(runUpdated('Running'));
      ws.message?.(runUpdated('WaitingApproval'));
      ws.message?.({ type: 'embed_origins_changed' });
    });
    expect(vi.mocked(activityApi.overview).mock.calls.length).toBe(before);
    await act(async () => { vi.advanceTimersByTime(ACTIVITY_PUSH_COALESCE_MS); });
    expect(vi.mocked(activityApi.overview).mock.calls.length).toBe(before + 1);
    expect(screen.getByTestId('activity-bell-badge')).toHaveTextContent('1');
  });

  it('reads the overview again when the socket reconnects', async () => {
    await renderBell();
    const before = vi.mocked(activityApi.overview).mock.calls.length;
    await act(async () => { ws.connect?.(); });
    expect(vi.mocked(activityApi.overview).mock.calls.length).toBe(before + 1);
  });

  it('drops the entry once the workflow is approved and enabled', async () => {
    serve([row({
      id: 'workflow_approvals:wf-1', type: 'workflow_approval', compartment: 'needs_decision', state: 'paused',
      title: 'PR Review v3.4', detail: '1',
    })]);
    const bell = await renderBell();
    expect(screen.getByTestId('activity-bell-badge')).toBeInTheDocument();
    serve([]);
    await act(async () => { fireEvent.click(bell); });
    expect(screen.queryByTestId('activity-bell-badge')).toBeNull();
    expect(screen.getByRole('dialog')).not.toHaveTextContent('PR Review v3.4');
  });

  it('refreshes itself and its host after an action settles', async () => {
    serve([row({
      id: 'a', type: 'agent_turn', title: 'Fix the login',
      actions: [{ id: 'stop_dispatch', kind: 'stop', args: { discussion_id: 'd1', dispatch_id: 'j1' } }],
    })]);
    const stop = vi.fn().mockResolvedValue(undefined);
    const onActionSettled = vi.fn();
    const bell = await renderBell({ handlers: { stop_dispatch: stop }, onActionSettled });
    await act(async () => { fireEvent.click(bell); });
    const before = vi.mocked(activityApi.overview).mock.calls.length;

    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Arrêter : Fix the login/ })); });
    expect(stop).toHaveBeenCalledWith({ discussion_id: 'd1', dispatch_id: 'j1' });
    expect(onActionSettled).toHaveBeenCalledTimes(1);
    expect(vi.mocked(activityApi.overview).mock.calls.length).toBeGreaterThan(before);
  });

  it('keeps the last good view when a poll fails, and says so in the panel', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    serve([row({ id: 'a', type: 'agent_turn', title: 'Fix the login' })]);
    const bell = await renderBell();
    vi.mocked(activityApi.overview).mockRejectedValue(new Error('offline'));
    await act(async () => { vi.advanceTimersByTime(3_000); });
    expect(bell).toHaveAttribute('data-running', 'true');
    await act(async () => { fireEvent.click(bell); });
    expect(screen.getByRole('dialog')).toHaveTextContent('Fix the login');
    expect(screen.getByRole('alert')).toHaveTextContent('périmé');
  });
});

describe('ActivityBell — the side panel (KT-2247)', () => {
  // A page with its own « Détails » side panel and a way to navigate.
  function Page() {
    const [details, setDetails] = useState(false);
    const [path, setPath] = useState('/discussions');
    return (
      <I18nProvider>
        <ActivityBell onOpenLink={vi.fn()} locationKey={path} />
        <button type="button" onClick={() => setDetails(true)}>Détails</button>
        <button type="button" onClick={() => setPath('/workflows')}>Navigate</button>
        {details && (
          <SidePanelShell
            testId="detail-panel" title="Refonte" railLabel="Vues" closeLabel="Fermer"
            items={[{ id: 'settings', label: 'Réglages', icon: null }]} activeId="settings"
            onSelect={() => {}} onClose={() => setDetails(false)}
          >
            <p>Réglages</p>
          </SidePanelShell>
        )}
      </I18nProvider>
    );
  }
  const renderPage = async () => { await act(async () => { render(<Page />); }); return screen.getByTestId('activity-bell'); };
  const panel = () => screen.queryByTestId('activity-panel');

  it('opens the activity in the shared side panel, titled « Activité », with a pin and a close button', async () => {
    const bell = await renderPage();
    await act(async () => { fireEvent.click(bell); });
    const shell = screen.getByRole('dialog', { name: 'Activité' });
    expect(shell).toHaveClass('side-panel-shell');
    expect(shell).not.toHaveAttribute('aria-modal');
    expect(screen.getByTestId('activity-pin')).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByTestId('activity-pin')).toHaveAccessibleName('Garder ouvert à côté de la page');
    expect(screen.getByTestId('activity-panel-close')).toHaveAccessibleName('Fermer');
  });

  it('closes on Escape and gives the focus back to the bell', async () => {
    const bell = await renderPage();
    bell.focus();
    await act(async () => { fireEvent.click(bell); });
    expect(panel()).toContainElement(document.activeElement as HTMLElement);
    await act(async () => { fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }); });
    expect(panel()).toBeNull();
    expect(bell).toHaveFocus();
    expect(bell).toHaveAttribute('aria-expanded', 'false');
  });

  it('unpinned, closes on a click outside and on navigation', async () => {
    const bell = await renderPage();
    await act(async () => { fireEvent.click(bell); });
    await act(async () => { fireEvent.pointerDown(screen.getByRole('button', { name: 'Navigate' })); });
    expect(panel()).toBeNull();

    await act(async () => { fireEvent.click(bell); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Navigate' })); });
    expect(panel()).toBeNull();
  });

  it('pinned, stays open beside the page through clicks and navigation, as a labelled region, and remembers it', async () => {
    expect(SYNCED_KEYS).toContain(ACTIVITY_PINNED_KEY);
    const bell = await renderPage();
    await act(async () => { fireEvent.click(bell); });
    await act(async () => { fireEvent.click(screen.getByTestId('activity-pin')); });
    expect(localStorage.getItem(ACTIVITY_PINNED_KEY)).toBe('true');
    expect(screen.getByTestId('activity-pin')).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('complementary', { name: 'Activité' })).toBe(panel());

    const navigate = screen.getByRole('button', { name: 'Navigate' });
    await act(async () => {
      fireEvent.pointerDown(navigate);
      fireEvent.click(navigate);
    });
    expect(panel()).toBeInTheDocument();

    // A later visit reads the preference: the panel opens pinned.
    cleanup();
    const again = await renderPage();
    await act(async () => { fireEvent.click(again); });
    expect(screen.getByTestId('activity-pin')).toHaveAttribute('aria-pressed', 'true');
    await act(async () => { fireEvent.click(screen.getByTestId('activity-pin')); });
    expect(localStorage.getItem(ACTIVITY_PINNED_KEY)).toBe('false');
    expect(screen.getByRole('dialog', { name: 'Activité' })).toBe(panel());
  });

  it('shares the slot with « Détails »: opening one replaces the other', async () => {
    localStorage.setItem(ACTIVITY_PINNED_KEY, 'true');
    const bell = await renderPage();
    await act(async () => { fireEvent.click(bell); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Détails' })); });
    expect(panel()).toBeNull();
    expect(screen.getByTestId('detail-panel')).toBeInTheDocument();
    expect(bell).toHaveAttribute('aria-expanded', 'false');

    await act(async () => { fireEvent.click(bell); });
    expect(panel()).toBeInTheDocument();
    expect(screen.queryByTestId('detail-panel')).toBeNull();
  });
});
