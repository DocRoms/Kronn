// The Automation page with the real router, dashboard and page; only the API
// is mocked. Leaving it with a resource open and coming back through the nav,
// an explicit address, Back/Forward, and a saved resource that no longer exists.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../lib/I18nContext';
import { withDashboardRoutes } from '../../test/routerWrapper';
import { tourAlreadyTaken } from '../../test/tour';
import type { AgentProfile, Directive, Project, QuickPrompt } from '../../types/generated';

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import {
  directives as directivesApi, pages as pagesApi, profiles as profilesApi, projects as projectsApi,
  quickPrompts as quickPromptsApi,
} from '../../lib/api';
import { Dashboard } from '../../pages/Dashboard';

const quickPrompt = (id: string, name: string): QuickPrompt => ({
  id, name, icon: '✨', description: '', prompt_template: name, variables: [], agent: 'ClaudeCode', project_id: null,
  skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', pinned: false,
  created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
});

async function renderDashboard(initialPath: string) {
  await act(async () => {
    render(<I18nProvider>{withDashboardRoutes(<Dashboard onReset={vi.fn()} />, initialPath)}</I18nProvider>);
  });
}

async function clickNav(page: string) {
  await act(async () => { fireEvent.click(document.querySelector<HTMLElement>(`[data-tour-id="nav-${page}"]`)!); });
}

const openQuickPrompt = () => document.querySelector<HTMLElement>('.automation-viewer .qp-card[data-detail="true"]');

beforeEach(() => {
  localStorage.clear();
  tourAlreadyTaken();
  vi.mocked(pagesApi.capability).mockResolvedValue({ activated: false, activated_at: null });
  vi.mocked(quickPromptsApi.list).mockResolvedValue([quickPrompt('qp-1', 'Release notes'), quickPrompt('qp-2', 'Changelog')]);
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.clearAllMocks();
});

describe('Automation route — the last visit', () => {
  it('reopens the Quick Prompt left open when the nav brings the reader back', async () => {
    await renderDashboard('/workflows/qp/qp-1');
    await waitFor(() => expect(openQuickPrompt()).toHaveTextContent('Release notes'));
    const depth = window.history.length;

    await clickNav('planning');
    expect(window.location.pathname).toBe('/planning');
    expect(openQuickPrompt()).toBeNull();

    await clickNav('workflows');
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp/qp-1'));
    await waitFor(() => expect(openQuickPrompt()).toHaveTextContent('Release notes'));
    // Planning, then Automation: the bare `/workflows` entry was replaced, not added.
    expect(window.history.length).toBe(depth + 2);

    await act(async () => { window.history.back(); });
    await waitFor(() => expect(window.location.pathname).toBe('/planning'));
    await act(async () => { window.history.forward(); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp/qp-1'));
    await waitFor(() => expect(openQuickPrompt()).toHaveTextContent('Release notes'));
  });

  it('lets an explicit address win over the last visit', async () => {
    localStorage.setItem('kronn:automationNavigation', JSON.stringify({ tab: 'quickPrompts', resourceId: 'qp-1' }));
    await renderDashboard('/workflows/qp/qp-2');

    await waitFor(() => expect(openQuickPrompt()).toHaveTextContent('Changelog'));
    expect(window.location.pathname).toBe('/workflows/qp/qp-2');
  });

  it('lets go of a remembered Quick Prompt that no longer exists, in place of the address', async () => {
    localStorage.setItem('kronn:automationNavigation', JSON.stringify({ tab: 'quickPrompts', resourceId: 'qp-gone' }));
    const depth = window.history.length;
    await renderDashboard('/workflows');

    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp'));
    expect(window.history.length).toBe(depth);
    expect(openQuickPrompt()).toBeNull();
  });

  // KT-2320 — on a phone an address that names nothing opens the list, whatever was seen last.
  it('opens the workflows list for a bare address on a phone, not the last visit', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({
      matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn(),
    })));
    localStorage.setItem('kronn:automationNavigation', JSON.stringify({ tab: 'quickPrompts', resourceId: 'qp-1' }));
    try {
      await renderDashboard('/workflows');
      await act(async () => {});

      expect(window.location.pathname).toBe('/workflows');
      expect(openQuickPrompt()).toBeNull();
      expect(screen.getByRole('button', { name: 'Fermer la liste' })).toBeInTheDocument();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('makes choosing the type list from a Quick Prompt a step Back undoes', async () => {
    await renderDashboard('/workflows/qp/qp-1');
    await waitFor(() => expect(openQuickPrompt()).toHaveTextContent('Release notes'));
    const depth = window.history.length;

    // KT-1894 — the Type choice sits in the Filter popover of the list.
    fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="automation-filters"]')!);
    const type = document.querySelector<HTMLSelectElement>('select[data-tour-id="automation-filter-type"]')!;
    await act(async () => { fireEvent.change(type, { target: { value: 'quickPrompts' } }); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp'));
    expect(window.history.length).toBe(depth + 1);
    expect(openQuickPrompt()).toBeNull();

    await act(async () => { window.history.back(); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp/qp-1'));
    await waitFor(() => expect(openQuickPrompt()).toHaveTextContent('Release notes'));

    await act(async () => { window.history.forward(); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp'));
    await waitFor(() => expect(openQuickPrompt()).toBeNull());
  });
});

// KT-1924 — the profile and directive tabs of « Consignes des agents » with the
// real router: the address owns the open sheet, as on every other tab.
const profile = (id: string, name: string, persona: string): AgentProfile => ({
  id, name, persona_name: persona, role: '', avatar: '🤖', color: '#8b5cf6', category: 'Technical',
  persona_prompt: 'Persona.', default_engine: null, is_builtin: false, token_estimate: 1,
} as AgentProfile);
const directive = (id: string, name: string): Directive => ({
  id, name, description: '', icon: '📋', category: 'Output', content: 'Rule.', is_builtin: false,
  token_estimate: 1, conflicts: [],
} as Directive);
const AUTOMATION_VIEW = 'kronn:collection-view:automation';
const profileSheet = () => document.querySelector<HTMLElement>('[data-testid="profile-sheet"]');
const directiveSheet = () => document.querySelector<HTMLElement>('[data-testid="directive-sheet"]');
const sidebarRow = (id: string) =>
  document.querySelector<HTMLElement>(`.automation-sidebar [data-row-id="${id}"] .collection-row-open`);
const sidebarRowIds = () => [...document.querySelectorAll<HTMLElement>('.automation-sidebar [data-row-id]')]
  .map(row => row.dataset['rowId']);
const savedProjectFilter = () => (JSON.parse(localStorage.getItem(AUTOMATION_VIEW) ?? '{}') as { filters?: Record<string, string> })
  .filters?.['project'];
// Past the page's follow effect (a zero-delay timeout) and the catalog loads.
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });

describe('Automation route — profiles and directives (KT-1924)', () => {
  beforeEach(() => {
    vi.mocked(profilesApi.list).mockResolvedValue([profile('custom-kai', 'Architect', 'Kai'), profile('custom-rae', 'Reviewer', 'Rae')]);
    vi.mocked(directivesApi.list).mockResolvedValue([directive('custom-terse', 'Terse'), directive('custom-french', 'French')]);
  });

  it('opens the profile and the directive an address names, and keeps them open', async () => {
    await renderDashboard('/workflows/profiles/custom-kai');
    await waitFor(() => expect(profileSheet()).toHaveTextContent('Kai'));
    await settle();
    expect(profileSheet()).toHaveTextContent('Kai');
    expect(window.location.pathname).toBe('/workflows/profiles/custom-kai');
    cleanup();

    await renderDashboard('/workflows/directives/custom-terse');
    await waitFor(() => expect(directiveSheet()).toHaveTextContent('Terse'));
    await settle();
    expect(directiveSheet()).toHaveTextContent('Terse');
    expect(window.location.pathname).toBe('/workflows/directives/custom-terse');
  });

  it('keeps a profile and a directive picked in the list open once the address follows', async () => {
    await renderDashboard('/workflows/profiles');
    await waitFor(() => expect(sidebarRow('profiles:custom-rae')).not.toBeNull());
    await act(async () => { fireEvent.click(sidebarRow('profiles:custom-rae')!); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/profiles/custom-rae'));
    await settle();
    expect(profileSheet()).toHaveTextContent('Rae');

    await act(async () => { window.history.back(); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/profiles'));
    await waitFor(() => expect(profileSheet()).toBeNull());
    await act(async () => { window.history.forward(); });
    await waitFor(() => expect(profileSheet()).toHaveTextContent('Rae'));
    cleanup();

    await renderDashboard('/workflows/directives');
    await waitFor(() => expect(sidebarRow('directives:custom-french')).not.toBeNull());
    await act(async () => { fireEvent.click(sidebarRow('directives:custom-french')!); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/directives/custom-french'));
    await settle();
    expect(directiveSheet()).toHaveTextContent('French');
  });

  it('renames a custom profile over the first-name override, and keeps its sheet open after the save', async () => {
    vi.mocked(profilesApi.update).mockResolvedValue(profile('custom-kai', 'Architect', 'Kai'));
    vi.mocked(profilesApi.updatePersonaName).mockResolvedValue(profile('custom-kai', 'Architect', 'Kim'));
    await renderDashboard('/workflows/profiles/custom-kai');
    await waitFor(() => expect(profileSheet()).toHaveTextContent('Kai'));
    await act(async () => { fireEvent.click(within(profileSheet()!).getByRole('button', { name: /Modifier/ })); });
    const form = await screen.findByRole('region', { name: 'Modifier le profil' });
    fireEvent.change(within(form).getByRole('textbox', { name: 'Prénom' }), { target: { value: 'Kim' } });
    vi.mocked(profilesApi.list).mockResolvedValue([profile('custom-kai', 'Architect', 'Kim'), profile('custom-rae', 'Reviewer', 'Rae')]);
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: /Enregistrer/ })); });

    expect(profilesApi.update).toHaveBeenCalledWith('custom-kai', expect.objectContaining({ persona_name: 'Kim' }));
    expect(profilesApi.updatePersonaName).toHaveBeenCalledWith('custom-kai', 'Kim');
    await waitFor(() => expect(profileSheet()).toHaveTextContent('Kim'));
    expect(window.location.pathname).toBe('/workflows/profiles/custom-kai');
  });

  it('filters on the project of a « Gérer » arrival, keeping every profile and directive, without saving it', async () => {
    vi.mocked(projectsApi.list).mockResolvedValue([
      { id: 'p-alpha', name: 'Alpha', path: '/work/alpha', repo_url: null, default_skill_ids: [], default_profile_id: 'custom-kai' },
      { id: 'p-beta', name: 'Beta', path: '/work/beta', repo_url: null, default_skill_ids: [], default_profile_id: null },
    ] as unknown as Project[]);
    localStorage.setItem(AUTOMATION_VIEW, JSON.stringify({ favoritesOnly: false, filters: { project: 'p-beta' }, sort: 'name', sortReversed: false }));

    await renderDashboard('/workflows/directives?project=p-alpha');
    await waitFor(() => expect(sidebarRowIds()).toEqual(expect.arrayContaining(['directives:custom-terse', 'directives:custom-french'])));
    // Profiles have no project scope either: every one stays listed.
    expect(sidebarRowIds()).toEqual(expect.arrayContaining(['profiles:custom-kai', 'profiles:custom-rae']));
    // The arrival's project is not written over the saved filter of the other tabs.
    expect(savedProjectFilter()).toBe('p-beta');

    // Leaving the instruction tabs: the saved filter is back, still unchanged.
    fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="automation-filters"]')!);
    const type = document.querySelector<HTMLSelectElement>('select[data-tour-id="automation-filter-type"]')!;
    await act(async () => { fireEvent.change(type, { target: { value: 'quickPrompts' } }); });
    await waitFor(() => expect(window.location.pathname).toBe('/workflows/qp'));
    await settle();
    expect(savedProjectFilter()).toBe('p-beta');
  });
});
