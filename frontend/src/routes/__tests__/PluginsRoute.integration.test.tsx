// The Plugins page with the real router, dashboard and page; only the API is
// mocked. `/plugins/<id>` while the list loads, once it has loaded, and for a
// config that does not exist.
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../lib/I18nContext';
import { withDashboardRoutes } from '../../test/routerWrapper';
import { tourAlreadyTaken } from '../../test/tour';
import type { McpConfigDisplay, McpOverview, Project } from '../../types/generated';

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import { mcps as mcpsApi, pages as pagesApi, projects as projectsApi } from '../../lib/api';
import { Dashboard } from '../../pages/Dashboard';

const config = (id: string, label: string): McpConfigDisplay => ({
  id, server_id: 'github', server_name: 'GitHub', label,
  env_keys: [], env_masked: [], args_override: null, is_global: false, include_general: true,
  project_ids: [], project_names: [], secrets_broken: false, host_sync: 'None',
  preferred_interface: 'mcp', interfaces: ['mcp'], effective_kind: 'mcp', effective_preferred_interface: 'mcp',
  credential_source: 'stored', last_probes: [], token_probe: false, pinned: false
});

const overview: McpOverview = {
  servers: [{ id: 'github', name: 'GitHub', description: 'GitHub server', transport: { Stdio: { command: 'npx', args: [] } }, source: 'Registry' }],
  configs: [config('c1', 'GitHub Main'), config('c2', 'GitHub Docs')],
  customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
};

async function renderDashboard(initialPath: string) {
  await act(async () => {
    render(<I18nProvider>{withDashboardRoutes(<Dashboard onReset={vi.fn()} />, initialPath)}</I18nProvider>);
  });
}

const openDetail = () => document.querySelector('.mcp-detail-inline');

beforeEach(() => {
  localStorage.clear();
  tourAlreadyTaken();
  vi.mocked(pagesApi.capability).mockResolvedValue({ activated: false, activated_at: null });
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.clearAllMocks();
});

describe('Plugins route — a direct link to a plugin', () => {
  it('keeps its target while the list is still loading, then opens it', async () => {
    let deliver!: (value: McpOverview) => void;
    vi.mocked(mcpsApi.overview).mockReturnValue(new Promise(resolve => { deliver = resolve; }));
    await renderDashboard('/plugins/c1');

    expect(window.location.pathname).toBe('/plugins/c1');
    expect(openDetail()).toBeNull();

    await act(async () => deliver(overview));

    expect(window.location.pathname).toBe('/plugins/c1');
    await waitFor(() => expect(openDetail()).not.toBeNull());
    expect(screen.getByRole('button', { name: 'GitHub Main — Voir les détails' })).toHaveAttribute('aria-current', 'true');
  });

  it('opens the plugin when the list is already there, as on a reload', async () => {
    vi.mocked(mcpsApi.overview).mockResolvedValue(overview);
    await renderDashboard('/plugins/c2');

    await waitFor(() => expect(openDetail()).not.toBeNull());
    expect(window.location.pathname).toBe('/plugins/c2');
    expect(screen.getByRole('button', { name: 'GitHub Docs — Voir les détails' })).toHaveAttribute('aria-current', 'true');
  });

  it('lets go of a plugin the loaded list does not know, in place of the address', async () => {
    vi.mocked(mcpsApi.overview).mockResolvedValue(overview);
    const depth = window.history.length;
    await renderDashboard('/plugins/gone');

    await waitFor(() => expect(window.location.pathname).toBe('/plugins'));
    expect(window.history.length).toBe(depth);
    expect(openDetail()).toBeNull();
  });
});

describe('Plugins route — a link from a project (KT-2333)', () => {
  const project = (id: string, name: string): Project => ({
    id, name, path: `/repos/${name}`, repo_url: null, token_override: null,
    ai_config: { detected: false, configs: [] }, audit_status: 'NoTemplate',
    ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
    pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  });

  it('filters the list on the project the address names, then drops it from the address', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([project('p1', 'Website'), project('p2', 'Docs')]);
    vi.mocked(mcpsApi.overview).mockResolvedValue({
      ...overview,
      configs: [
        { ...config('c1', 'GitHub Main'), include_general: false, project_ids: ['p1'] },
        { ...config('c2', 'GitHub Docs'), include_general: false, project_ids: ['p2'] },
      ],
    });
    await renderDashboard('/plugins?project=p1');

    await waitFor(() => expect(window.location.search).toBe(''));
    expect(window.location.pathname).toBe('/plugins');
    await waitFor(() => expect(screen.getByRole('button', { name: 'GitHub Main — Voir les détails' })).toBeInTheDocument());
    expect(screen.queryByRole('button', { name: 'GitHub Docs — Voir les détails' })).toBeNull();
  });
});
