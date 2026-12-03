import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { LivePageAction, LivePageDetail } from '../../types/generated';

const details: Record<string, LivePageDetail> = Object.fromEntries(['page-1', 'page-2', 'page-3'].map((id, index) => [id, {
  id,
  project_id: null,
  title: `Report ${index + 1}`,
  slug: `report-${index + 1}`,
  current_revision_id: `rev-${index + 1}`,
  data_revision: 1,
  created_at: '2026-08-29T10:00:00Z',
  updated_at: '2026-08-29T10:00:00Z',
  last_published_at: null,
  pinned: false,
  archived: false, html_size_bytes: 0,
  revision: {
    id: `rev-${index + 1}`,
    page_id: id,
    revision: 1,
    html: `<main><h1>Report ${index + 1}</h1></main>`,
    created_by_agent: null,
    created_at: '2026-08-29T10:00:00Z',
  },
  datasets: [],
  slug_aliases: [],
}]));
const relays = vi.hoisted(() => [] as {
  connect: ReturnType<typeof vi.fn>;
  dispose: ReturnType<typeof vi.fn>;
  onGate: ((request: { requestId: string; runId: string; decision: 'approve'; comment: null }) => void) | undefined;
  onAction: ((intent: {
    actionRef: string;
    bindings: Record<string, string>;
    anchor: { left: number; top: number; width: number; height: number };
  }) => void) | null;
}[]);

vi.mock('../../lib/api', () => ({
  pages: { get: vi.fn(), runFolders: vi.fn(() => Promise.resolve([])), actions: vi.fn(), actionLaunches: vi.fn(() => Promise.resolve([])), getAction: vi.fn(), cancelAction: vi.fn(), launchAction: vi.fn() },
  // The card reads a workflow's Agent steps (KT-1025); none here.
  workflows: { get: vi.fn(() => Promise.resolve({ steps: [] })) },
  agents: { detect: vi.fn(() => Promise.resolve([])) },
  runsApi: {
    outcome: vi.fn(() => Promise.resolve({ discussion_count: 0, discussions: [] })),
    discussionOutcome: vi.fn((id: string) => Promise.resolve({ discussion_count: 1, discussions: [{ id, title: 'Result', agent: 'ClaudeCode', agent_status: 'answered', answer_excerpt: null, answer_truncated: false, answered_at: null, diagnostic: null, updated_at: '2026-09-18T10:00:00Z' }] })),
  },
}));
vi.mock('../../hooks/useWebSocket', () => ({ useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })) }));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string, ...args: (string | number)[]) => args.length ? `${key}:${args.join(',')}` : key }),
}));
vi.mock('../../lib/live-page-sandbox', async importOriginal => ({
  ...await importOriginal<Record<string, unknown>>(),
  createLivePageOpenLinkRelay: vi.fn((_channel, options) => {
    const relay = { connect: vi.fn(), dispose: vi.fn(), onAction: options?.onAction, onGate: options?.onGate };
    relays.push(relay);
    return relay;
  }),
}));
vi.mock('../../components/RunStatusCard', () => ({
  RunStatusCard: ({ runId }: { runId?: string }) => <div data-testid="run-card">{runId}</div>,
}));

import { pages as pagesApi } from '../../lib/api';
import { StandaloneLivePageMosaic } from '../StandaloneLivePageMosaic';

function pageAction(pageId: string, actionRef: string, overrides: Partial<LivePageAction> = {}): LivePageAction {
  return {
    id: `page-action:${pageId}:${actionRef}`, live_page_id: pageId, live_page_revision_id: `rev-${pageId}`,
    action_ref: actionRef, kind: 'workflow', target_id: 'wf-1', target_name: `Refresh ${pageId}`,
    project_id: null, project_name: null, state: 'proposed', values: [], shared_run_id: null,
    result_discussion_id: null, deep_link: null, diagnostic: null, launched_at: null,
    finished_at: null, created_at: '2026-08-29T10:00:00Z', updated_at: '2026-08-29T10:00:00Z',
    stale_source: false, binding_key: null,
    ...overrides,
  };
}

const anchor = { left: 12, top: 16, width: 90, height: 24 };

beforeEach(() => {
  // Call history must not carry over from the spec that ran before.
  vi.clearAllMocks();
  relays.length = 0;
  vi.mocked(pagesApi.get).mockImplementation(async pageId => details[pageId]);
  vi.mocked(pagesApi.actions).mockResolvedValue([]);
});

afterEach(() => {
  vi.restoreAllMocks();
  sessionStorage.clear();
});

describe('StandaloneLivePageMosaic', () => {
  it('loads every selected Page in its own opaque sandbox and applies the preset', async () => {
    const previousTitle = document.title;
    const view = render(
      <StandaloneLivePageMosaic
        pageIds={['page-1', 'page-2', 'page-3']}
        layout="three-left"
      />,
    );

    expect(screen.getByTestId('standalone-live-page-mosaic')).toHaveAttribute('data-layout', 'three-left');
    const frames = await screen.findAllByTestId('standalone-live-page-mosaic-frame');
    expect(pagesApi.get).toHaveBeenCalledTimes(3);
    expect(frames.map(frame => frame.getAttribute('title'))).toEqual(['Report 1', 'Report 2', 'Report 3']);
    // KT-1990 — each tile names what it shows, visibly, in the order asked.
    expect(screen.getAllByTestId('standalone-live-page-mosaic-caption').map(caption => caption.textContent))
      .toEqual(['Report 1', 'Report 2', 'Report 3']);
    frames.forEach((frame, index) => {
      expect(frame).toHaveAttribute('sandbox', 'allow-scripts');
      expect(frame).not.toHaveAttribute('allow-same-origin');
      expect(frame.getAttribute('srcdoc')).toContain("connect-src 'none'");
      expect(frame.getAttribute('srcdoc')).toContain(`Report ${index + 1}`);
    });
    await waitFor(() => expect(relays.every(relay => relay.connect.mock.calls.length > 0)).toBe(true));
    expect(document.title).toBe('pages.mosaic.documentTitle · Kronn');

    view.unmount();
    expect(document.title).toBe(previousTitle);
    expect(relays.every(relay => relay.dispose.mock.calls.length === 1)).toBe(true);
  });

  it('names each execution as the Artifacts list does, and leaves another Page its title', async () => {
    const link = (page_id: string, shadow_id: string, label: string, model?: string) => ({
      page_id, run_id: 'run-1', result_index: 0, step_name: 'jeu', shadow_id, label, model, created_at: '2026-12-01T10:00:00Z',
    });
    vi.mocked(pagesApi.runFolders).mockResolvedValue([{
      run_id: 'run-1', workflow_id: 'wf-1', workflow_name: 'Jeux', run_number: 3, run_started_at: '2026-12-01T10:00:00Z',
      artifacts: [link('page-1', '', 'main', 'sonnet'), link('page-2', 'sh-1', 'Qwen 3.8 27B (local)', 'qwen3.8:27b-mlx')],
    }] as unknown as Awaited<ReturnType<typeof pagesApi.runFolders>>);
    render(<StandaloneLivePageMosaic pageIds={['page-1', 'page-2', 'page-3']} layout="three-left" />);
    await waitFor(() => expect(screen.getAllByTestId('standalone-live-page-mosaic-caption').map(caption => caption.textContent))
      .toEqual(['wf.shadow.compare.main · sonnet', 'Qwen 3.8 27B (local) · qwen3.8:27b-mlx', 'Report 3']));
    // The full title stays on hover, and the frame keeps its opaque sandbox.
    expect(screen.getAllByTestId('standalone-live-page-mosaic-caption').map(caption => caption.getAttribute('title')))
      .toEqual(['Report 1', 'Report 2', 'Report 3']);
    for (const frame of screen.getAllByTestId('standalone-live-page-mosaic-frame')) {
      expect(frame.getAttribute('sandbox')).toBe('allow-scripts');
    }
  });

  it('keeps each tile\'s actions isolated: a valid click in one tile never leaks into a sibling', async () => {
    vi.mocked(pagesApi.actions).mockImplementation(async pageId => {
      if (pageId === 'page-1') return [pageAction('page-1', 'ticket')];
      if (pageId === 'page-2') return [pageAction('page-2', 'refresh')];
      return [];
    });
    render(<StandaloneLivePageMosaic pageIds={['page-1', 'page-2', 'page-3']} layout="three-left" />);
    await screen.findAllByTestId('standalone-live-page-mosaic-frame');
    await waitFor(() => expect(relays).toHaveLength(3));
    const tiles = document.querySelectorAll('.standalone-live-page-mosaic-tile');
    expect(tiles).toHaveLength(3);

    // Valid click in tile 1 (page-1) only shows its own card.
    act(() => relays[0].onAction?.({ actionRef: 'ticket', bindings: {}, anchor }));
    expect(await within(tiles[0] as HTMLElement).findByTestId('live-page-action-page-action:page-1:ticket'))
      .toBeInTheDocument();
    expect(within(tiles[1] as HTMLElement).queryByTestId(/^live-page-action-/)).not.toBeInTheDocument();
    expect(within(tiles[2] as HTMLElement).queryByTestId(/^live-page-action-/)).not.toBeInTheDocument();

    // `refresh` only exists on page-2: clicking it from tile 1 (page-1) fails
    // closed even though the ref is valid for a sibling tile.
    act(() => relays[0].onAction?.({ actionRef: 'refresh', bindings: {}, anchor }));
    expect(await within(tiles[0] as HTMLElement).findByText('disc.action.unavailablePageAction')).toBeInTheDocument();

    // Tile 2 (page-2) can still launch its own `refresh` action independently.
    act(() => relays[1].onAction?.({ actionRef: 'refresh', bindings: {}, anchor }));
    expect(await within(tiles[1] as HTMLElement).findByTestId('live-page-action-page-action:page-2:refresh')).toBeInTheDocument();
    expect(within(tiles[2] as HTMLElement).queryByTestId(/^live-page-action-/)).not.toBeInTheDocument();
    expect(within(tiles[2] as HTMLElement).queryByText('disc.action.unavailablePageAction')).not.toBeInTheDocument();
  });

  it('opens a succeeded Quick Prompt tile action result discussion in a new same-origin tab', async () => {
    const openSpy = vi.spyOn(window, 'open').mockReturnValue(null);
    const succeeded = pageAction('page-1', 'qp', {
      kind: 'quick_prompt', state: 'succeeded', shared_run_id: 'run-1', result_discussion_id: 'disc-77',
    });
    vi.mocked(pagesApi.actions).mockImplementation(async pageId => pageId === 'page-1' ? [succeeded] : []);
    render(<StandaloneLivePageMosaic pageIds={['page-1', 'page-2']} layout="two-columns" />);
    await screen.findAllByTestId('standalone-live-page-mosaic-frame');
    await waitFor(() => expect(relays).toHaveLength(2));

    act(() => relays[0].onAction?.({ actionRef: 'qp', bindings: {}, anchor }));
    await screen.findByTestId(`live-page-action-${succeeded.id}`);
    fireEvent.click(await screen.findByRole('button', { name: /disc\.action\.openDiscussion/ }));

    // The address carries the discussion, so the new tab needs nothing cloned
    // from this one — which is what lets it open with no opener at all.
    const openedUrl = openSpy.mock.calls[0][0] as string;
    expect(openedUrl.startsWith(`${window.location.origin}/discussions/`)).toBe(true);
    expect(openSpy.mock.calls[0].slice(1)).toEqual(['_blank', 'noopener,noreferrer']);
  });

  it('renders a failed non-QP tile action in its terminal state without a discussion link', async () => {
    const failed = pageAction('page-2', 'sync', {
      kind: 'quick_exec', state: 'failed', shared_run_id: 'run-2',
      diagnostic: 'The Quick Exec failed.', result_discussion_id: null,
    });
    vi.mocked(pagesApi.actions).mockImplementation(async pageId => pageId === 'page-2' ? [failed] : []);
    render(<StandaloneLivePageMosaic pageIds={['page-1', 'page-2']} layout="two-columns" />);
    await screen.findAllByTestId('standalone-live-page-mosaic-frame');
    await waitFor(() => expect(relays).toHaveLength(2));

    act(() => relays[1].onAction?.({ actionRef: 'sync', bindings: {}, anchor }));

    expect(await screen.findByText('The Quick Exec failed.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /disc\.action\.openDiscussion/ })).not.toBeInTheDocument();
  });

  it('wires the run feed of each tile: a loaded frame gets the runs, and a Gate request reaches the host', async () => {
    const html = '<html><head><meta name="kronn-runs"></head><body></body></html>';
    vi.mocked(pagesApi.get).mockImplementation(async pageId => ({ ...details[pageId], revision: { ...details[pageId].revision, html } }));
    render(<StandaloneLivePageMosaic pageIds={['page-1', 'page-2']} layout="two-columns" />);
    const frames = await screen.findAllByTestId('standalone-live-page-mosaic-frame') as HTMLIFrameElement[];
    await waitFor(() => expect(relays.filter(relay => relay.onGate)).toHaveLength(2));
    const post = vi.spyOn(frames[0].contentWindow!, 'postMessage');

    act(() => { frames[0].dispatchEvent(new Event('load')); });
    expect(post.mock.calls.map(([message]) => (message as { type?: string }).type)).toContain('kronn:page-runs');

    act(() => relays[0].onGate?.({ requestId: 'gate-1', runId: 'run-1', decision: 'approve', comment: null }));
    expect(post).toHaveBeenCalledWith(expect.objectContaining({ type: 'kronn:page-gate-result', request_id: 'gate-1', ok: false }), '*');
  });
});
