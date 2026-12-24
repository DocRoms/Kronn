import { act, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { RunStatusCard } from '../RunStatusCard';
import { sharedRunStatusCardModel, workflowRunStatusCardModel } from '../../lib/runStatusCardModel';
import { I18nProvider } from '../../lib/I18nContext';
import { setUILocale } from '../../lib/i18n';
import { runsApi, getApiBase, getAuthToken } from '../../lib/api';
import { activeWebSocketCountForTests } from '../../hooks/useWebSocket';
import type { SharedRun } from '../../types/generated';

vi.mock('../../lib/api', () => ({
  runsApi: { get: vi.fn(), list: vi.fn() },
  getApiBase: vi.fn(() => ''),
  getAuthToken: vi.fn(() => null),
  config: { getUiLanguage: vi.fn().mockResolvedValue('fr') },
}));

// ─── Mock WebSocket — mirrors hooks/__tests__/useWebSocket.test.ts so the
// shared-socket registry (hooks/useWebSocket.ts) runs for real against a
// controllable transport instead of a live connection. ──────────────────
class MockWebSocket {
  static instances: MockWebSocket[] = [];
  url: string;
  readyState = 0;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  sent: string[] = [];
  constructor(url: string) {
    this.url = url;
    MockWebSocket.instances.push(this);
  }
  send(data: string) { this.sent.push(data); }
  close() { this.readyState = 3; this.onclose?.(); }
  simulateOpen() { this.readyState = 1; this.onopen?.(); }
  simulateMessage(data: string) { this.onmessage?.({ data }); }
  static readonly OPEN = 1;
}

function sharedRun(overrides: Partial<SharedRun>): SharedRun {
  return {
    id: 'run-1',
    kind: 'quick_api',
    source_id: 'source-1',
    project_id: null,
    discussion_id: null,
    status: 'running',
    started_at: '2026-08-31T10:00:00Z',
    finished_at: null,
    duration_ms: null,
    result: null,
    diagnostic: null,
    created_at: '2026-08-31T10:00:00Z',
    updated_at: '2026-08-31T10:00:00Z',
    ...overrides,
  };
}

// ─── IntersectionObserver mock — captures the callback so tests can flip
// visibility deterministically instead of relying on real layout. ────────
class MockIntersectionObserver {
  static instances: MockIntersectionObserver[] = [];
  callback: (entries: Array<{ isIntersecting: boolean }>) => void;
  constructor(callback: (entries: Array<{ isIntersecting: boolean }>) => void) {
    this.callback = callback;
    MockIntersectionObserver.instances.push(this);
  }
  observe() {}
  disconnect() {}
  setIntersecting(value: boolean) { this.callback([{ isIntersecting: value }]); }
}

describe('RunStatusCard', () => {
  let originalWebSocket: typeof WebSocket;
  let originalIntersectionObserver: typeof IntersectionObserver | undefined;

  beforeEach(() => {
    MockWebSocket.instances = [];
    MockIntersectionObserver.instances = [];
    originalWebSocket = globalThis.WebSocket;
    (globalThis as any).WebSocket = MockWebSocket;
    originalIntersectionObserver = globalThis.IntersectionObserver;
    (globalThis as any).IntersectionObserver = MockIntersectionObserver;
    vi.mocked(getApiBase).mockReturnValue('');
    vi.mocked(getAuthToken).mockReturnValue(null);
    vi.mocked(runsApi.get).mockReset();
  });

  afterEach(() => {
    globalThis.WebSocket = originalWebSocket;
    if (originalIntersectionObserver) globalThis.IntersectionObserver = originalIntersectionObserver;
    else delete (globalThis as any).IntersectionObserver;
  });

  it('keeps the planned workflow total when a live refresh only knows started steps', async () => {
    const run = sharedRun({
      kind: 'workflow',
      result: { progress: { completed: 1, total: 2, current_label: 'check' } },
    });
    vi.mocked(runsApi.get).mockResolvedValue(run);
    render(<RunStatusCard model={sharedRunStatusCardModel(run)} runId={run.id} workflowStepCount={3} />);
    act(() => MockIntersectionObserver.instances[0].setIntersecting(true));
    await waitFor(() => expect(runsApi.get).toHaveBeenCalled());
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '1');
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuemax', '3');
    expect(screen.getByText('check')).toBeInTheDocument();
  });

  it('keeps recorded totals for finished runs even if the workflow has grown', () => {
    const run = sharedRun({
      kind: 'workflow', status: 'success',
      result: { progress: { completed: 2, total: 2 } },
    });
    render(<RunStatusCard model={sharedRunStatusCardModel(run)} workflowStepCount={3} />);
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuemax', '2');
  });

  it('labels an interrupted step instead of showing the placeholder duration', () => {
    const run = sharedRun({
      kind: 'workflow', status: 'failed',
      result: { steps: [{ step_name: 'publish', status: 'Interrupted', duration_ms: 0 }] },
    });
    render(<RunStatusCard model={sharedRunStatusCardModel(run)} />);
    const row = screen.getByRole('listitem');
    expect(row).toHaveTextContent('run.status.interrupted');
    expect(row.querySelector('.run-status-card-step-duration')).toBeNull();
  });

  it('renders only measured workflow progress and duration', () => {
    const model = workflowRunStatusCardModel({
      id: 'run-1',
      status: 'Running',
      started_at: '2026-08-31T10:00:00Z',
      finished_at: null,
      step_results: [
        { step_name: 'collect', status: 'Success' },
        { step_name: 'publish', status: 'Running' },
      ],
    });

    render(<RunStatusCard model={model} />);

    expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-kind', 'workflow');
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '1');
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuemax', '2');
    expect(screen.getByText('publish')).toBeInTheDocument();
  });

  it('reads a workflow stopped by a guard as stopped by a guard, not as timed out', () => {
    const model = workflowRunStatusCardModel({
      id: 'run-guard',
      status: 'StoppedByGuard',
      started_at: '2026-08-31T10:00:00Z',
      finished_at: '2026-08-31T10:00:05Z',
      step_results: [{ step_name: 'mergeable', status: 'StoppedByGuard' }],
    });
    expect(model.status).toBe('stopped_by_guard');

    setUILocale('fr');
    const { container } = render(<I18nProvider><RunStatusCard model={model} /></I18nProvider>);

    const status = container.querySelector('.run-status-card-status');
    expect(status).toHaveAttribute('data-status', 'stopped_by_guard');
    expect(status).toHaveTextContent('Arrêté par un garde-fou');
    expect(status).not.toHaveTextContent('Délai dépassé');
  });

  it('marks the step a guard stopped with a shield, not a failure cross', () => {
    const { container } = render(
      <RunStatusCard
        model={{
          id: 'run-guard-steps',
          kind: 'workflow',
          status: 'stopped_by_guard',
          durationMs: 19,
          result: { steps: [{ step_name: 'mergeable', step_kind: 'Exec', status: 'StoppedByGuard', duration_ms: 19 }] },
        }}
      />,
    );
    const item = container.querySelector('.run-status-card-steps li');
    expect(item).toHaveAttribute('data-status', 'stoppedbyguard');
    expect(item?.querySelector('svg')?.getAttribute('class')).toMatch(/lucide-shield/);
  });

  it('reads a finished workflow as its steps, never as a JSON dump', () => {
    render(
      <RunStatusCard
        model={{
          id: 'run-frame',
          kind: 'workflow',
          status: 'success',
          durationMs: 2368,
          result: {
            progress: { completed: 3, total: 3, current_label: null },
            steps: [
              { step_name: 'fetch', step_kind: 'ApiCall', status: 'Success', duration_ms: 425 },
              { step_name: 'reshape', step_kind: 'Exec', status: 'Success', duration_ms: 24 },
              { step_name: 'triage', step_kind: 'BatchQuickPrompt', status: 'Failed', duration_ms: 1 },
            ],
          },
        }}
      />,
    );

    const steps = screen.getByTestId('run-status-card-steps');
    expect(within(steps).getAllByRole('listitem').map(item => item.getAttribute('data-status')))
      .toEqual(['success', 'success', 'failed']);
    expect(within(steps).getByText('fetch')).toBeInTheDocument();
    expect(within(steps).getByText('wiz.stepTypeApiCall')).toBeInTheDocument();
    expect(screen.queryByText(/"steps"/)).not.toBeInTheDocument();
  });

  // KT-2175 — the owner's empty queue: exit 3 routed by the step's own rule.
  it('draws a routed step as a neutral outcome, never with the failure icon', () => {
    render(
      <RunStatusCard
        model={{
          id: 'run-routed',
          kind: 'workflow',
          status: 'success',
          result: {
            progress: { completed: 2, total: 2, current_label: null },
            steps: [
              { step_name: 'file_queue', step_kind: 'Exec', status: 'Routed', duration_ms: 39 },
              { step_name: 'triage', step_kind: 'Exec', status: 'Failed', duration_ms: 1 },
            ],
          },
        }}
      />,
    );

    const [routed, failed] = within(screen.getByTestId('run-status-card-steps')).getAllByRole('listitem');
    expect(routed).toHaveAttribute('data-status', 'routed');
    expect(within(routed).getByRole('img', { name: 'run.status.routed' })).toBeInTheDocument();
    expect(routed.querySelector('.lucide-circle-x, .lucide-x-circle')).toBeNull();
    expect(failed.querySelector('.lucide-circle-x, .lucide-x-circle')).not.toBeNull();
  });

  it('reads a Quick API result as its summary and first rows, the raw payload folded', () => {
    render(
      <RunStatusCard
        model={{
          id: 'run-qa',
          kind: 'quick_api',
          status: 'success',
          result: {
            status: 'OK',
            summary: 'POST https://api.github.com/graphql → 7 items',
            data: Array.from({ length: 7 }, (_, index) => ({ number: index + 1, title: `PR ${index + 1}` })),
          },
        }}
      />,
    );

    const preview = screen.getByTestId('run-status-card-api-preview');
    expect(within(preview).getByText('POST https://api.github.com/graphql → 7 items')).toBeInTheDocument();
    expect(within(preview).getAllByRole('row')).toHaveLength(6); // header + 5
    expect(within(preview).getByText('PR 1')).toBeInTheDocument();
    expect(within(preview).queryByText('PR 6')).not.toBeInTheDocument();
    // The whole payload is still there, folded rather than printed first.
    expect(screen.getByTestId('run-status-card-result-fold')).not.toHaveAttribute('open');
  });

  it("reads a Quick Exec's flat JSON output as key → value", () => {
    render(
      <RunStatusCard
        model={{ id: 'run-qe', kind: 'quick_exec', status: 'success', result: { python: '3.14.7', ok: true } }}
      />,
    );
    const output = screen.getByTestId('run-status-card-exec-output');
    expect(within(output).getByText('python')).toBeInTheDocument();
    expect(within(output).getByText('3.14.7')).toBeInTheDocument();
    expect(screen.getByTestId('run-status-card-result-fold')).toBeInTheDocument();
  });

  it('makes unavailable duration and diagnostics explicit for a failed direct run', () => {
    render(
      <RunStatusCard
        model={{
          id: 'qa-1',
          kind: 'quick_api',
          status: 'preflight_failed',
          diagnostic: 'The configured API is unavailable.',
          freshness: 'unavailable',
        }}
      />,
    );

    expect(screen.getByText('run.durationUnavailable')).toBeInTheDocument();
    expect(screen.getByText('The configured API is unavailable.')).toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
  });

  it('rehydrates Quick Exec diagnostics without mixing stderr into the result', async () => {
    setUILocale('fr');
    vi.mocked(runsApi.get).mockResolvedValue(sharedRun({
      id: 'qe-warning', kind: 'quick_exec', status: 'success',
      result: { count: 12 }, exec_details: { exit_code: 0, stderr: 'Source returned a warning ☀' },
    }));
    render(<I18nProvider><RunStatusCard runId="qe-warning" /></I18nProvider>);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    const diagnostics = await screen.findByTestId('run-status-card-exec-diagnostics');
    expect(within(diagnostics).getByText('Code de sortie : 0')).toBeInTheDocument();
    expect(within(diagnostics).getByText('Source returned a warning ☀')).toBeInTheDocument();
    expect(diagnostics.querySelector('details')).not.toHaveAttribute('open');
    const data = screen.getByTestId('run-status-card-exec-output');
    expect(data).toHaveTextContent('count');
    expect(data).toHaveTextContent('12');
    expect(data).not.toHaveTextContent('Source returned a warning');
    expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-status', 'success');
  });

  it('keeps an unknown exit code unknown and bounds the stderr preview', () => {
    render(<RunStatusCard model={{
      id: 'qe-signalled', kind: 'quick_exec', status: 'failed',
      execDetails: { exit_code: null, stderr: 'x'.repeat(50_000) },
    }} />);
    const diagnostics = screen.getByTestId('run-status-card-exec-diagnostics');
    expect(diagnostics).toHaveTextContent('run.exitCodeUnknown');
    expect(diagnostics).toHaveTextContent('run.resultTruncated');
    expect(diagnostics.textContent!.length).toBeLessThan(50_000);
    expect(within(diagnostics).queryByText('run.exitCode')).not.toBeInTheDocument();
  });

  it('does not invent process diagnostics for an older Quick Exec run', () => {
    render(<RunStatusCard model={{ id: 'old-qe', kind: 'quick_exec', status: 'success', result: 'done' }} />);
    expect(screen.queryByTestId('run-status-card-exec-diagnostics')).not.toBeInTheDocument();
  });

  it('uses the newer parent status off screen without fetching or accepting a late stale read', async () => {
    const renderCard = (run: SharedRun) => <RunStatusCard runId={run.id} model={sharedRunStatusCardModel(run)} />;
    const first = sharedRun({ status: 'queued' });
    const read = sharedRun({ status: 'running', updated_at: '2026-08-31T10:00:02Z' });
    const latest = sharedRun({ status: 'success', updated_at: '2026-08-31T12:00:03+02:00' });
    vi.mocked(runsApi.get).mockResolvedValue(read);
    const { rerender } = render(renderCard(first));
    const card = screen.getByTestId('run-status-card');
    const observer = MockIntersectionObserver.instances[0];
    act(() => { observer.setIntersecting(true); });
    await waitFor(() => expect(card).toHaveAttribute('data-status', 'running'));
    act(() => { observer.setIntersecting(false); });
    rerender(renderCard({ ...first, updated_at: '2026-08-31T12:00:01+02:00' }));
    expect(card).toHaveAttribute('data-status', 'running');
    rerender(renderCard(latest));
    expect(card).toHaveAttribute('data-status', 'success');
    expect(runsApi.get).toHaveBeenCalledTimes(1);
    await act(async () => { observer.setIntersecting(true); });
    expect(runsApi.get).toHaveBeenCalledTimes(2);
    expect(card).toHaveAttribute('data-status', 'success');
  });

  it('rehydrates from server state via runId, with no freshness note once the run is over', async () => {
    vi.mocked(runsApi.get).mockResolvedValue(sharedRun({ id: 'run-2', kind: 'quick_exec', status: 'success', finished_at: '2026-08-31T10:00:05Z', duration_ms: 5000 }));

    render(<RunStatusCard runId="run-2" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });

    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('run-2', expect.any(AbortSignal)));
    await waitFor(() => expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-status', 'success'));
    expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-kind', 'quick_exec');
    // KT-2328 — a finished run's state is final: where it was read from is noise.
    expect(screen.queryByText('run.freshness.rehydrated')).not.toBeInTheDocument();
  });

  it('says a running run shows its last known state', () => {
    render(<RunStatusCard model={{ id: 'live', kind: 'quick_exec', status: 'running', freshness: 'rehydrated' }} />);
    expect(screen.getByText('run.freshness.rehydrated')).toBeInTheDocument();
  });

  it('renders a QP run linked to its discussion and a workflow run linked to its detail page', async () => {
    vi.mocked(runsApi.get).mockResolvedValueOnce(sharedRun({ id: 'run-qp', kind: 'quick_prompt', status: 'success', discussion_id: 'disc-9' }));
    render(<RunStatusCard runId="run-qp" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(screen.getByTestId('run-status-card').querySelector('.run-status-card-link')).toHaveAttribute('href', '/discussions/disc-9'));

    vi.mocked(runsApi.get).mockResolvedValueOnce(sharedRun({ id: 'run-wf', kind: 'workflow', status: 'running', source_id: 'wf-1', discussion_id: null }));
    render(<RunStatusCard runId="run-wf" />);
    act(() => { MockIntersectionObserver.instances[MockIntersectionObserver.instances.length - 1].setIntersecting(true); });
    const cards = screen.getAllByTestId('run-status-card');
    const workflowCard = cards[cards.length - 1];
    await waitFor(() => expect(workflowCard.querySelector('.run-status-card-link')).toHaveAttribute('href', '/workflows/wf-1/runs/run-wf'));
  });

  it('follows its address in this tab on a plain click, and leaves a modified click to the browser', async () => {
    vi.mocked(runsApi.get).mockResolvedValueOnce(sharedRun({ id: 'run-wf', kind: 'workflow', status: 'success', source_id: 'wf 1', discussion_id: null }));
    const popstate = vi.fn();
    window.addEventListener('popstate', popstate);
    render(<RunStatusCard runId="run-wf" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    const link = await waitFor(() => {
      const found = screen.getByTestId('run-status-card').querySelector<HTMLAnchorElement>('.run-status-card-link');
      expect(found).toHaveAttribute('href', '/workflows/wf%201/runs/run-wf');
      return found!;
    });

    const modified = new MouseEvent('click', { bubbles: true, cancelable: true, ctrlKey: true });
    link.dispatchEvent(modified);
    expect(modified.defaultPrevented).toBe(false);
    expect(popstate).not.toHaveBeenCalled();

    const plain = new MouseEvent('click', { bubbles: true, cancelable: true });
    act(() => { link.dispatchEvent(plain); });
    expect(plain.defaultPrevented).toBe(true);
    expect(window.location.pathname).toBe('/workflows/wf%201/runs/run-wf');
    expect(popstate).toHaveBeenCalledTimes(1);
    window.removeEventListener('popstate', popstate);
    window.history.replaceState(null, '', '/');
  });

  it('gives a media run with no discussion no link: it has no page of its own', async () => {
    vi.mocked(runsApi.get).mockResolvedValueOnce(sharedRun({ id: 'run-media', kind: 'media', status: 'success', source_id: 'media-1', discussion_id: null }));
    render(<RunStatusCard runId="run-media" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(screen.getByTestId('run-status-card')).toHaveAttribute('data-kind', 'media'));
    expect(screen.getByTestId('run-status-card').querySelector('.run-status-card-link')).toBeNull();
  });

  it('deep-links a standalone QA/QE run (no discussion) to its source in the workflows list', async () => {
    vi.mocked(runsApi.get).mockResolvedValueOnce(sharedRun({ id: 'run-qa', kind: 'quick_api', status: 'success', source_id: 'qa-7', discussion_id: null }));
    render(<RunStatusCard runId="run-qa" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(screen.getByTestId('run-status-card').querySelector('.run-status-card-link')).toHaveAttribute('href', '/workflows/qa/qa-7'));

    vi.mocked(runsApi.get).mockResolvedValueOnce(sharedRun({ id: 'run-qe', kind: 'quick_exec', status: 'failed', source_id: 'qe-3', discussion_id: null }));
    render(<RunStatusCard runId="run-qe" />);
    act(() => { MockIntersectionObserver.instances[MockIntersectionObserver.instances.length - 1].setIntersecting(true); });
    const cards = screen.getAllByTestId('run-status-card');
    const qeCard = cards[cards.length - 1];
    await waitFor(() => expect(qeCard.querySelector('.run-status-card-link')).toHaveAttribute('href', '/workflows/qe/qe-3'));
  });

  it('isolates two concurrent runs over one shared WebSocket — each hydrates only on its own SharedRunUpdated event', async () => {
    vi.mocked(runsApi.get).mockImplementation(async (id: string) => {
      if (id === 'run-a') return sharedRun({ id: 'run-a', kind: 'quick_api', status: 'running' });
      return sharedRun({ id: 'run-b', kind: 'quick_exec', status: 'running' });
    });

    render(
      <>
        <div data-testid="card-a"><RunStatusCard runId="run-a" /></div>
        <div data-testid="card-b"><RunStatusCard runId="run-b" /></div>
      </>,
    );
    act(() => { MockIntersectionObserver.instances.forEach(observer => observer.setIntersecting(true)); });

    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('run-a', expect.any(AbortSignal)));
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('run-b', expect.any(AbortSignal)));

    // Both cards are active (running) → they share the single underlying socket.
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));
    const callsBefore = vi.mocked(runsApi.get).mock.calls.length;

    vi.mocked(runsApi.get).mockImplementation(async (id: string) => {
      if (id === 'run-a') return sharedRun({ id: 'run-a', kind: 'quick_api', status: 'success', finished_at: '2026-08-31T10:00:01Z', duration_ms: 1000 });
      return sharedRun({ id: 'run-b', kind: 'quick_exec', status: 'running' });
    });

    act(() => {
      MockWebSocket.instances[0].simulateMessage(JSON.stringify({ type: 'shared_run_updated', run_id: 'run-a' }));
    });

    await waitFor(() => expect(within(screen.getByTestId('card-a')).getByTestId('run-status-card')).toHaveAttribute('data-status', 'success'));
    // run-b never received a matching event — it must still be running, untouched.
    expect(within(screen.getByTestId('card-b')).getByTestId('run-status-card')).toHaveAttribute('data-status', 'running');
    // Exactly one extra fetch happened (run-a's rehydrate) — run-b was not re-fetched.
    expect(vi.mocked(runsApi.get).mock.calls.length).toBe(callsBefore + 1);
  });

  it('stops rendering a huge result instead of putting megabytes in the DOM', async () => {
    // A workflow result reached several megabytes on the live instance, and the
    // card pretty-printed all of it into a <pre>, twenty cards to a discussion.
    // The card is a summary and links to the run for the rest, so there is no
    // size at which dumping more helps.
    const huge = 'y'.repeat(200_000);
    vi.mocked(runsApi.get).mockResolvedValue(
      sharedRun({ id: 'huge-1', kind: 'workflow', result: { steps: [{ output: huge }] } }),
    );

    render(<RunStatusCard runId="huge-1" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('huge-1', expect.any(AbortSignal)));

    const rendered = await screen.findByText(/y{100}/);
    expect(rendered.textContent!.length).toBeLessThan(25_000);
    expect(rendered.textContent).toContain('run.resultTruncated');
    // The guard itself must be measured: a fixture that never got big would
    // pass this test while proving nothing.
    expect(huge.length).toBeGreaterThan(25_000);
  });

  it('hydrates a media run on its own event and shows the produced geometry, not a progress bar', async () => {
    // KT-540: media reuses this card and this socket. The scoping is shared by
    // every kind, so what matters here is that a media run behaves like the
    // others AND never grows a progress bar the provider cannot measure.
    vi.mocked(runsApi.get).mockResolvedValue(
      sharedRun({
        id: 'media-1',
        kind: 'media',
        discussion_id: 'disc-1',
        result: {
          schema_version: 1,
          modality: 'video',
          phase: 'polling',
          width: 864,
          height: 496,
          media_duration_ms: 5042,
        },
      }),
    );

    render(<RunStatusCard runId="media-1" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('media-1', expect.any(AbortSignal)));
    // The socket opens only once the card is active; without this the first
    // simulateMessage races the subscription.
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));

    vi.mocked(runsApi.get).mockClear();
    await act(async () => {
      MockWebSocket.instances[0].simulateMessage(
        JSON.stringify({ type: 'shared_run_updated', run_id: 'other-run' }),
      );
    });
    expect(runsApi.get).not.toHaveBeenCalled();

    await act(async () => {
      MockWebSocket.instances[0].simulateMessage(
        JSON.stringify({ type: 'shared_run_updated', run_id: 'media-1' }),
      );
    });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('media-1', expect.any(AbortSignal)));

    // Real geometry from the produced file, and no invented progress.
    await waitFor(() =>
      expect(screen.getByTestId('run-status-card-media-size').textContent).toBe('864×496'),
    );
    expect(screen.queryByRole('progressbar')).toBeNull();
  });

  it('stops rehydrating on live events once the card leaves the viewport', async () => {
    vi.mocked(runsApi.get).mockResolvedValue(sharedRun({ id: 'run-3', kind: 'quick_api', status: 'running' }));

    render(<RunStatusCard runId="run-3" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));

    // Leave the viewport.
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(false); });

    // The shared socket registry drops its only subscriber and tears down —
    // an off-screen card must not keep a live connection open (DoD #6).
    await waitFor(() => expect(activeWebSocketCountForTests()).toBe(0));

    const callsBefore = vi.mocked(runsApi.get).mock.calls.length;
    act(() => {
      MockWebSocket.instances[0].simulateMessage(JSON.stringify({ type: 'shared_run_updated', run_id: 'run-3' }));
    });
    // No re-fetch: the card suspended its subscription while off-screen.
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(vi.mocked(runsApi.get).mock.calls.length).toBe(callsBefore);
  });

  it('measures bounded cost on a long list: only intersecting cards fetch/subscribe, the rest cost nothing until visible (DoD #6/#7)', async () => {
    const CARD_COUNT = 30;
    const VISIBLE_COUNT = 2;
    vi.mocked(runsApi.get).mockImplementation(async (id: string) =>
      sharedRun({ id, kind: 'quick_api', status: 'running' }),
    );

    render(
      <>
        {Array.from({ length: CARD_COUNT }, (_, i) => (
          <RunStatusCard key={i} runId={`bulk-run-${i}`} />
        ))}
      </>,
    );

    // Mounting a long list off-screen must not itself cost anything: with no
    // intersection measured yet, zero cards have fetched or opened a socket.
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(runsApi.get).not.toHaveBeenCalled();
    expect(MockWebSocket.instances).toHaveLength(0);

    // Only the 2 cards actually scrolled into view report an intersection.
    act(() => {
      for (let i = 0; i < VISIBLE_COUNT; i += 1) MockIntersectionObserver.instances[i].setIntersecting(true);
    });

    // Exactly the visible cards fetch — the other 28 stay untouched.
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(VISIBLE_COUNT));
    for (let i = 0; i < VISIBLE_COUNT; i += 1) expect(runsApi.get).toHaveBeenCalledWith(`bulk-run-${i}`, expect.any(AbortSignal));
    // The 2 active visible cards share ONE socket (hooks/useWebSocket.ts) —
    // the measured proof that N live cards never open N connections.
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));

    const callsAfterVisible = vi.mocked(runsApi.get).mock.calls.length;
    expect(callsAfterVisible).toBe(VISIBLE_COUNT);

    // Those 2 cards scroll back off-screen too: the shared socket tears down
    // entirely — a fully off-screen list of any size costs 0 live connections.
    act(() => {
      for (let i = 0; i < VISIBLE_COUNT; i += 1) MockIntersectionObserver.instances[i].setIntersecting(false);
    });
    await waitFor(() => expect(activeWebSocketCountForTests()).toBe(0));

    // A burst of updates for every run, replayed after teardown, must not
    // cause any suspended card to re-fetch — the cost stays flat (0 extra
    // fetches) rather than O(updates × cards).
    act(() => {
      for (let i = 0; i < CARD_COUNT; i += 1) {
        if (MockWebSocket.instances[0]) {
          MockWebSocket.instances[0].simulateMessage(JSON.stringify({ type: 'shared_run_updated', run_id: `bulk-run-${i}` }));
        }
      }
    });
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(vi.mocked(runsApi.get).mock.calls.length).toBe(callsAfterVisible);
  });

  // KT-2201 — a read shared with one from before the event answered last and put the card
  // back to « queued » for good; aborting a read per event cost a request each.
  it('reads once more after a burst of events and never shows the answer they superseded', async () => {
    const answers: Array<(run: SharedRun) => void> = [];
    vi.mocked(runsApi.get).mockImplementation(() => new Promise<SharedRun>(resolve => { answers.push(resolve); }));
    const queued = sharedRun({ id: 'run-m', kind: 'media', status: 'queued', started_at: null });

    render(<RunStatusCard model={sharedRunStatusCardModel(queued, 'live')} runId="run-m" />);
    const card = screen.getByTestId('run-status-card');
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));

    act(() => {
      MockWebSocket.instances[0].simulateOpen();
      for (let i = 0; i < 5; i += 1) {
        MockWebSocket.instances[0].simulateMessage(JSON.stringify({ type: 'shared_run_updated', run_id: 'run-m' }));
      }
    });
    expect(runsApi.get).toHaveBeenCalledTimes(1);

    // The answer to the read sent before the events is not drawn: one more read is sent.
    await act(async () => { answers[0](sharedRun({ id: 'run-m', kind: 'media', status: 'running' })); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(2));
    expect(card).toHaveAttribute('data-status', 'queued');

    await act(async () => {
      answers[1](sharedRun({ id: 'run-m', kind: 'media', status: 'success', finished_at: '2026-08-31T10:00:03Z', duration_ms: 3000 }));
    });
    expect(card).toHaveAttribute('data-status', 'success');
    expect(runsApi.get).toHaveBeenCalledTimes(2);
    // Each a request of its own: a shared one would answer with a read already in flight.
    for (const [, signal] of vi.mocked(runsApi.get).mock.calls) expect(signal).toBeInstanceOf(AbortSignal);
  });

  it('drops the read of a run it no longer shows', async () => {
    let answerX!: (run: SharedRun) => void;
    vi.mocked(runsApi.get).mockImplementation(id => (id === 'run-x'
      ? new Promise<SharedRun>(resolve => { answerX = resolve; })
      : Promise.resolve(sharedRun({ id: 'run-y', kind: 'media', status: 'success', finished_at: '2026-08-31T10:00:03Z', duration_ms: 3000 }))));
    const queued = (id: string) => sharedRunStatusCardModel(sharedRun({ id, kind: 'media', status: 'queued', started_at: null }), 'live');

    const { rerender } = render(<RunStatusCard model={queued('run-x')} runId="run-x" />);
    const card = screen.getByTestId('run-status-card');
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));
    // An event during X's read asks for one more read of X.
    act(() => {
      MockWebSocket.instances[0].simulateMessage(JSON.stringify({ type: 'shared_run_updated', run_id: 'run-x' }));
    });

    rerender(<RunStatusCard model={queued('run-y')} runId="run-y" />);
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledWith('run-y', expect.any(AbortSignal)));
    await waitFor(() => expect(card).toHaveAttribute('data-status', 'success'));
    const [readX, signalX] = vi.mocked(runsApi.get).mock.calls[0];
    expect(readX).toBe('run-x');
    expect(signalX?.aborted).toBe(true);

    await act(async () => { answerX(sharedRun({ id: 'run-x', kind: 'media', status: 'failed' })); });
    expect(card).toHaveAttribute('data-status', 'success');
    expect(vi.mocked(runsApi.get).mock.calls.filter(([id]) => id === 'run-x')).toHaveLength(1);
  });

  it('drops its read in flight when it unmounts', async () => {
    vi.mocked(runsApi.get).mockImplementationOnce(() => new Promise<SharedRun>(() => {}));
    const { unmount } = render(<RunStatusCard model={sharedRunStatusCardModel(sharedRun({ id: 'run-u' }), 'live')} runId="run-u" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(1));
    unmount();
    expect(vi.mocked(runsApi.get).mock.calls[0][1]?.aborted).toBe(true);
  });

  it('rehydrates on WebSocket reconnect (restart) so progress is never invented across a reconnect gap', async () => {
    vi.mocked(runsApi.get).mockResolvedValue(sharedRun({ id: 'run-4', kind: 'workflow', status: 'running' }));

    render(<RunStatusCard runId="run-4" />);
    act(() => { MockIntersectionObserver.instances[0].setIntersecting(true); });
    await waitFor(() => expect(runsApi.get).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(MockWebSocket.instances).toHaveLength(1));

    act(() => { MockWebSocket.instances[0].simulateOpen(); });
    await waitFor(() => expect(vi.mocked(runsApi.get).mock.calls.length).toBeGreaterThanOrEqual(2));
  });
});
