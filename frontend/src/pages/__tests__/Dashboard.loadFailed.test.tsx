// KT-1890 — a page whose first load fails says so with Retry, and never shows
// its "nothing yet" state. The real pages, through the real route table.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../lib/I18nContext';
import { withDashboardRoutes } from '../../test/routerWrapper';
import { tourAlreadyTaken } from '../../test/tour';

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import * as api from '../../lib/api';
import { Dashboard } from '../Dashboard';

const PAGES: [string, string, () => ReturnType<typeof vi.fn>][] = [
  ['Projects', '/projects', () => vi.mocked(api.projects.list) as never],
  ['Discussions', '/discussions', () => vi.mocked(api.discussions.list) as never],
  ['Plugins', '/plugins', () => vi.mocked(api.mcps.overview) as never],
  ['Automation', '/workflows', () => vi.mocked(api.workflows.list) as never],
  ['Automation, only Quick Prompts', '/workflows', () => vi.mocked(api.quickPrompts.list) as never],
  ['Automation, only Quick APIs', '/workflows', () => vi.mocked(api.quickApis.list) as never],
  ['Planning', '/planning', () => vi.mocked(api.planning.list) as never],
  ['Artifacts', '/pages', () => vi.mocked(api.pages.list) as never],
  ['Settings', '/config', () => vi.mocked(api.config.getServerConfig) as never],
];

beforeEach(() => {
  sessionStorage.clear();
  localStorage.clear();
  tourAlreadyTaken();
  vi.mocked(api.pages.capability).mockResolvedValue({ activated: true, activated_at: '2026-01-01T00:00:00Z' });
});
afterEach(() => { cleanup(); vi.clearAllMocks(); });

describe('A failed first load', () => {
  it.each(PAGES)('%s shows an error with Retry, not its empty state', async (_name, path, read) => {
    const answer = read().getMockImplementation();
    read().mockRejectedValue(new Error('boom'));
    await act(async () => {
      render(<I18nProvider>{withDashboardRoutes(<Dashboard onReset={vi.fn()} />, path)}</I18nProvider>);
    });
    // Settings also names the section whose form could not be filled.
    const failed = await screen.findAllByTestId('load-failed', {}, { timeout: 4000 });
    expect(failed[0]).toHaveAttribute('role', 'alert');
    expect(document.querySelector('.ui-empty-state[data-kind="firstUse"]')).toBeNull();
    expect(screen.queryByText('Aucun plugin pour cet accès dans ce périmètre.')).toBeNull();

    const calls = read().mock.calls.length;
    read().mockImplementation(answer ?? (async () => []));
    for (const notice of failed) fireEvent.click(within(notice).getByRole('button'));
    expect(read().mock.calls.length).toBeGreaterThan(calls);
    await waitFor(() => expect(screen.queryAllByTestId('load-failed')).toEqual([]));
  });
});
