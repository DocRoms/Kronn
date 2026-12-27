// ProjectList — missing-path banner + filter (0.8.9).
//
// After a cross-OS import, projects whose directory doesn't resolve are flagged
// `path_exists === false`. The list surfaces a persistent banner (count, sing.
// vs plural) and a one-click toggle to filter down to just those projects.
// ProjectCard is stubbed — this exercises the list's own logic only.

import { afterEach, beforeEach, describe, it, expect, vi } from 'vitest';
import { cleanup, render, screen, fireEvent, waitFor, within } from '@testing-library/react';
import type { AuditProgress, Discussion, DriftCheckResponse, McpConfigDisplay, Project, WorkflowSummary } from '../../types/generated';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) =>
      args.length ? `${key} ${args.map(String).join(' ')}` : key,
    tp: (key: string, count: number) => `${key} ${count}`,
  }),
}));
vi.mock('../ProjectCard', () => ({
  ProjectCard: ({ project }: { project: Project }) => (
    <div data-testid={`card-${project.id}`}>{project.name}</div>
  ),
}));
vi.mock('../MatrixText', () => ({ MatrixText: ({ text }: { text: string }) => <span>{text}</span> }));
const deleteProject = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));
const dockerRunning = vi.hoisted(() => vi.fn().mockResolvedValue({ project_ids: [], checked_at: '2026-08-30T08:00:00Z' }));
const scanProjects = vi.hoisted(() => vi.fn().mockResolvedValue([]));
const updateProject = vi.hoisted(() => vi.fn().mockResolvedValue({}));
vi.mock('../../lib/api', () => ({ projects: { delete: deleteProject, dockerRunning, scan: scanProjects, update: updateProject } }));

import { ProjectList } from '../ProjectList';
import { StrongConfirmDeclined, StrongConfirmExhausted } from '../../lib/strongConfirm';
import { ApiRequestError } from '../../lib/apiRequestError';
import { expectOnePrimary } from '../../test/onePrimary';
import { visibleSolidButtons } from '../../lib/solidButtons';

const noop = () => {};
// KT-1893 — the shell draws the rows: a section by its id, a row by the project's.
const section = (id: string) => document.querySelector<HTMLElement>(`[data-section-id="${id}"]`)!;
/** KT-1894 — the « Afficher » choice of the list's Filter popover. */
const showProjects = (value: string) => {
  const trigger = screen.getByRole('button', { name: 'collection.filters' });
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
  fireEvent.change(screen.getByRole('combobox', { name: 'projects.master.filter.label' }), { target: { value } });
};
const item = (id: string, sectionId = 'all') => document.querySelector<HTMLElement>(`[data-section-id="${sectionId}"] [data-row-id="${id}"]`);
const openButton = (id: string) => item(id)!.querySelector<HTMLElement>('.collection-row-open')!;

function proj(id: string, name: string, path: string, path_exists?: boolean, updatedAt = '2026-01-01T00:00:00Z'): Project {
  return {
    id, name, path,
    repo_url: null, token_override: null,
    ai_config: { detected: false, configs: [] },
    audit_status: 'NoTemplate', ai_todo_count: 0, tech_debt_count: 0,
    needs_docs_migration: false, path_exists, pinned: false,
    created_at: '2026-01-01T00:00:00Z', updated_at: updatedAt,
  } as Project;
}

function renderList(
  projects: Project[], loading = false, onAddProject?: () => void,
  driftByProject: Record<string, DriftCheckResponse> = {},
) {
  return render(
    <ProjectList
      projects={projects}
      loading={loading}
      discussions={[]}
      discussionsByProject={{}}
      driftByProject={driftByProject}
      agents={[]}
      allSkills={[]}
      mcpConfigs={[]}
      workflows={[]}
      configLanguage="fr"
      toast={noop}
      onNavigate={noop}
      onSetDiscPrefill={noop}
      onAutoRunDiscussion={noop}
      onOpenDiscussion={noop}
      onRefetch={noop}
      onRefetchDiscussions={noop}
      onRefetchSkills={noop}
      onRefetchDrift={noop}
      expandedId={null}
      onSetExpandedId={noop}
      {...(onAddProject === undefined ? {} : { onAddProject })}
    />
  );
}

describe('ProjectList — missing-path banner', () => {
  beforeEach(() => {
    localStorage.clear();
    deleteProject.mockClear();
    dockerRunning.mockClear();
    dockerRunning.mockResolvedValue({ project_ids: [], checked_at: '2026-08-30T08:00:00Z' });
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });
  it('mounts one detail card while keeping every project in the compact list', () => {
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta', true),
      proj('p3', 'Gamma', '/repos/gamma', true),
    ]);

    expect(section('all').querySelectorAll('.collection-row')).toHaveLength(3);
    expect(screen.getAllByTestId(/^card-/)).toHaveLength(1);
    expect(screen.getByRole('complementary', { name: 'projects.title' })).toHaveClass('collection-shell-sidebar');
  });

  it('renders the project empty states through the real collection adapter', () => {
    const onAddProject = vi.fn();
    renderList([], false, onAddProject);
    // KT-1897 — the list offers Add a project, neutral; the detail holds the solid one.
    const first = screen.getByText('projects.empty.title').closest('.ui-empty-state') as HTMLElement;
    expect(first).toHaveAttribute('data-kind', 'firstUse');
    expect(first).toHaveTextContent('projects.empty.description');
    fireEvent.click(within(first).getByRole('button', { name: 'projects.bootstrap' }));
    const nothing = screen.getByText('projects.master.title').closest('.ui-empty-state') as HTMLElement;
    expect(nothing).toHaveAttribute('data-kind', 'nothingSelected');
    expect(nothing).toHaveTextContent('projects.master.select');
    fireEvent.click(expectOnePrimary('projects.bootstrap'));
    expect(onAddProject).toHaveBeenCalledTimes(2);
  });

  // KT-1868 — projects exist but the default filter hides them: not "no project yet".
  it('says "no match" rather than "no project yet" when a filter hides every project', () => {
    renderList([proj('p1', 'Hidden', '/repos/.hidden', true)]);
    expect(screen.getByText('projects.emptySearch').closest('.ui-empty-state')).toHaveAttribute('data-kind', 'noResult');
    expect(screen.queryByText('projects.empty.title')).toBeNull();
  });

  it('keeps the loading state inside the mounted master/detail shell', () => {
    const { container } = renderList([], true);

    const shell = container.querySelector('.project-shell');
    expect(shell).not.toBeNull();
    expect(shell?.querySelector('.collection-shell-sidebar [role="status"]')).toHaveTextContent('common.loading');
    expect(shell?.querySelector('.collection-shell-detail > .project-detail-loading'))
      .toHaveTextContent('projects.loading');
    expect(container.querySelector('.dash-loading-bar')).toBeNull();
    expect(container.querySelector('.ui-empty-state')).toBeNull();
  });

  it('covers the narrow rail, empty list, selection, and open menu on the real project list', () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const { rerender } = renderList([], false, noop);
    expect(screen.getByText('projects.empty.title')).toBeInTheDocument();

    rerender(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={noop} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        expandedId={null} onSetExpandedId={noop}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    expect(screen.getByRole('menu')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'collection.closeCollection' }));
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-open');
    fireEvent.click(screen.getByRole('button', { name: 'collection.openCollection' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Alpha.*collection\.selectItem/ }));
    expect(screen.getByRole('checkbox', { name: /Alpha.*collection\.selectItem/ })).toBeChecked();
  });

  it('opens a link to a project on a phone on that project, and closes the open list when a link names another (KT-2320)', () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const projects = [proj('p1', 'Alpha', '/repos/alpha', true), proj('p2', 'Beta', '/repos/beta', true)];
    const list = (expandedId: string | null) => (
      <ProjectList
        projects={projects}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={noop} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        expandedId={expandedId} onSetExpandedId={noop}
      />
    );
    const drawer = () => screen.queryByRole('complementary', { name: 'projects.title' });
    const view = render(list(null));
    expect(drawer()).toBeInTheDocument();

    view.unmount();
    const linked = render(list('p1'));
    expect(drawer()).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'collection.openCollection' }));
    expect(drawer()).toBeInTheDocument();
    linked.rerender(list('p2'));
    expect(drawer()).toBeNull();
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-open');
  });

  it('selects a project through the shared flat-list row contract', () => {
    const onSetExpandedId = vi.fn();
    render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true), proj('p2', 'Beta', '/repos/beta', true)]}
        discussions={[]}
        discussionsByProject={{}}
        driftByProject={{}}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={noop}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
        expandedId={null}
        onSetExpandedId={onSetExpandedId}
      />,
    );

    const alphaRow = openButton('p1');
    expect(alphaRow).toHaveAttribute('aria-current', 'true');
    fireEvent.click(openButton('p2'));
    expect(onSetExpandedId).toHaveBeenCalledWith('p2');
  });

  it('opens a project row in a new tab on Ctrl-click, without selecting it here', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onSetExpandedId = vi.fn();
    render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true), proj('p2', 'Beta', '/repos/beta', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={noop} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        expandedId={null} onSetExpandedId={onSetExpandedId}
      />,
    );

    fireEvent.click(openButton('p2'), { ctrlKey: true });

    expect(open).toHaveBeenCalledWith(`${window.location.origin}/projects/p2`, '_blank', 'noopener,noreferrer');
    // The list auto-selects its first project on mount; the Ctrl-clicked one stays unselected.
    expect(onSetExpandedId).not.toHaveBeenCalledWith('p2');
    open.mockRestore();
  });

  it('hides the banner when every path resolves', () => {
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta'), // undefined = treated as present
    ]);
    expect(screen.queryByTestId('missing-path-banner')).not.toBeInTheDocument();
  });

  it('marks running Docker projects and filters the list to them', async () => {
    dockerRunning.mockResolvedValueOnce({
      project_ids: ['p2'],
      checked_at: '2026-08-30T08:00:00Z',
    });
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta', true),
    ]);

    // A labelled marker before the title.
    expect((await screen.findAllByRole('img', { name: 'projects.master.dockerUp' }))[0]).toHaveAttribute('data-marker', 'docker');
    showProjects('docker');

    expect(item('p1')).not.toBeInTheDocument();
    expect(item('p2')!).toBeInTheDocument();
  });

  it('shows the singular banner for exactly one missing project', () => {
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta', false),
    ]);
    expect(screen.getByTestId('missing-path-banner')).toBeInTheDocument();
    expect(screen.getByText('projects.missingBanner 1')).toBeInTheDocument();
  });

  it('shows the plural banner with the count for several missing projects', () => {
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', false),
      proj('p2', 'Beta', '/repos/beta', false),
      proj('p3', 'Gamma', '/repos/gamma', true),
    ]);
    expect(screen.getByText('projects.missingBanner 2')).toBeInTheDocument();
  });

  it('filters down to only the missing projects when the toggle is clicked', () => {
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta', false),
    ]);
    // Both compact list entries are visible initially. Only one heavy detail
    // card is mounted at a time by the master/detail layout.
    expect(item('p1')!).toBeInTheDocument();
    expect(item('p2')!).toBeInTheDocument();

    fireEvent.click(screen.getByText('projects.missingBanner.showOnly'));

    // Now only the missing one remains; the toggle flips to "show all".
    expect(item('p1')).not.toBeInTheDocument();
    expect(item('p2')!).toBeInTheDocument();
    expect(screen.getByText('projects.missingBanner.showAll')).toBeInTheDocument();
  });

  it('uses the shared title, favorite, collapse, and bulk-delete interactions', async () => {
    const onRefetch = vi.fn();
    render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true), proj('p2', 'Beta', '/repos/beta', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={vi.fn()} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={onRefetch} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        expandedId={null} onSetExpandedId={noop}
      />,
    );
    expect(screen.getByText('projects.title').closest('.collection-shell-title')).toHaveTextContent('projects.title · 2');
    fireEvent.click(within(section('all')).getByRole('button', { name: /wf\.pin · Alpha/ }));
    // KT-1896 — the favourite is the project's `pinned`, written through its API.
    expect(updateProject).toHaveBeenCalledWith('p1', { pinned: true });
    await waitFor(() => expect(onRefetch).toHaveBeenCalled());
    expect(localStorage.getItem('kronn:collection-favorites:projects')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    expect(item('p1')!).toBeInTheDocument();
    expect(item('p2')).toBeNull();
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    fireEvent.keyDown(window, { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Alpha.*collection\.selectItem/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Beta.*collection\.selectItem/ }));
    fireEvent.click(screen.getByRole('button', { name: 'collection.deleteSelected' }));
    // KT-1895 — a ConfirmDialog names the count and the projects; nothing is deleted before it.
    const dialog = screen.getByRole('alertdialog', { name: 'projects.bulk.deleteTitle 2' });
    expect(dialog).toHaveAccessibleDescription(/collection\.confirm\.itemName Alpha.*collection\.confirm\.itemName Beta/);
    expect(deleteProject).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'projects.bulk.deleteAction 2' }));
    await waitFor(() => expect(deleteProject).toHaveBeenCalledTimes(2));
    expect(onRefetch).toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'collection.closeCollection' }));
    expect(screen.queryByRole('complementary', { name: 'projects.title' })).toBeNull();
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-sidebar-rail');
  });

  it('reads favourites from the project, never from this browser, and puts the star back on a refusal', async () => {
    // A set left by an older version names Beta: the list does not read it.
    localStorage.setItem('kronn:collection-favorites:projects', JSON.stringify(['p2']));
    const toast = vi.fn();
    updateProject.mockRejectedValueOnce(new Error('offline'));
    render(
      <ProjectList
        projects={[{ ...proj('p1', 'Alpha', '/repos/alpha', true), pinned: true }, proj('p2', 'Beta', '/repos/beta', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={toast} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        expandedId={null} onSetExpandedId={noop}
      />,
    );
    expect(within(section('favorites')).getByText('Alpha')).toBeInTheDocument();
    expect(within(section('favorites')).queryByText('Beta')).toBeNull();

    fireEvent.click(within(section('all')).getByRole('button', { name: 'wf.unpin · Alpha' }));
    expect(updateProject).toHaveBeenCalledWith('p1', { pinned: false });
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringMatching(/^collection\.favoriteError /), 'error'));
    expect(within(section('favorites')).getByText('Alpha')).toBeInTheDocument();
  });

  it('uses the shared row menu and keyboard footer', async () => {
    const onRefetch = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const { container } = render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={vi.fn()} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={onRefetch} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        expandedId={null} onSetExpandedId={noop}
      />,
    );

    const row = item('p1')!;
    fireEvent.click(within(row).getByRole('button', { name: 'collection.moreActions · Alpha' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.copyId' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('p1'));
    // Delete is the menu's last, destructive entry.
    fireEvent.click(within(row).getByRole('button', { name: 'collection.moreActions · Alpha' }));
    const entries = within(screen.getByRole('menu')).getAllByRole('menuitem');
    expect(entries.at(-1)).toHaveAccessibleName('disc.delete');
    expect(entries.at(-1)).toHaveAttribute('data-destructive', 'true');
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.delete' }));
    await waitFor(() => expect(deleteProject).toHaveBeenCalledWith('p1'));
    expect(onRefetch).toHaveBeenCalled();

    const footer = container.querySelector('.disc-sidebar-footer') as HTMLElement;
    expect(footer).toHaveTextContent('projects.sidebar.hint');
    expect(within(footer).getByText('↑↓')).toBeInTheDocument();
    expect(within(footer).getByText('/')).toBeInTheDocument();
  });

  it('renders persistent Favorites, Recent, and canonical All sections', async () => {
    // Recents need a large workspace (SMART_SECTIONS_MIN_ITEMS), as in Discussions.
    const projects = Array.from({ length: 22 }, (_, index) => {
      const number = index + 1;
      const suffix = String(number).padStart(2, '0');
      return number === 22 ? { ...proj(
        `p${number}`,
        `Project ${suffix}`,
        `/repos/project-${suffix}`,
        true,
        `2026-01-${suffix}T00:00:00Z`,
      ), pinned: true } : proj(
        `p${number}`,
        `Project ${suffix}`,
        `/repos/project-${suffix}`,
        true,
        `2026-01-${suffix}T00:00:00Z`,
      );
    });
    const view = renderList(projects);

    const favorites = section('favorites');
    expect(within(favorites).getByRole('button', { name: /disc\.favorites\s*1/ })).toHaveClass('collection-section-toggle');
    const recent = section('recent');
    const all = section('all');
    expect([...all.parentElement!.children].map(node => node.getAttribute('data-section-id')).filter(Boolean))
      .toEqual(['favorites', 'recent', 'all']);
    expect(within(favorites).getByText('Project 22')).toBeInTheDocument();
    expect(within(recent).getAllByText(/^Project /).map(node => node.textContent)).toEqual([
      'Project 21', 'Project 20', 'Project 19', 'Project 18', 'Project 17',
      'Project 16', 'Project 15', 'Project 14', 'Project 13', 'Project 12',
    ]);
    expect(within(recent).queryByText('Project 22')).toBeNull();
    expect(all.querySelectorAll('.collection-row')).toHaveLength(22);

    const favoriteCanonicalRow = item('p22')!;
    expect(favoriteCanonicalRow.querySelector('.collection-row-meta')).toHaveTextContent('/repos/project-22');
    expect(within(favoriteCanonicalRow).getByRole('button', { name: 'wf.unpin · Project 22' }))
      .toHaveClass('kr-favorite-toggle');
    expect(item('p1')).toHaveAttribute('data-selected', 'true');

    const recentToggle = within(recent).getByRole('button', { name: /disc\.recent/ });
    fireEvent.click(recentToggle);
    expect(recentToggle).toHaveAttribute('aria-expanded', 'false');
    expect(within(recent).queryByText('Project 21')).toBeNull();
    expect(localStorage.getItem('kronn:project-sidebar-collapsed-sections')).toContain('recent');

    view.unmount();
    renderList(projects);
    const persistedRecent = section('recent');
    expect(within(persistedRecent).getByRole('button', { name: /disc\.recent/ })).toHaveAttribute('aria-expanded', 'false');
    expect(within(persistedRecent).queryByText('Project 21')).toBeNull();

    fireEvent.change(screen.getByRole('searchbox', { name: 'projects.search' }), { target: { value: 'Project 21' } });
    await waitFor(() => expect(within(persistedRecent).getByText('Project 21')).toBeInTheDocument());
    expect(within(persistedRecent).getByRole('button', { name: /disc\.recent/ })).toHaveAttribute('aria-expanded', 'true');
  });

  // KT-2335 — one project showed twice, under RÉCENTS and under TOUS.
  it('lists a small workspace once, without a Recent section', () => {
    renderList([proj('p1', 'Alpha', '/repos/alpha', true), proj('p2', 'Beta', '/repos/beta', true)]);
    expect([...document.querySelectorAll('[data-section-id]')].map(node => node.getAttribute('data-section-id')))
      .toEqual(['all']);
    expect(document.querySelectorAll('[data-row-id="p1"]')).toHaveLength(1);
  });

  it('detects repositories behind a folder icon, not the search magnifier', () => {
    renderList([proj('p1', 'Alpha', '/repos/alpha', true)], false, vi.fn());
    const detect = screen.getByTestId('detect-repos-btn');
    expect(detect.querySelector('svg.lucide-folder-search')).not.toBeNull();
    expect(detect.querySelector('svg.lucide-search')).toBeNull();
  });

  it('opens the existing add-project flow from the primary header action', () => {
    const onAddProject = vi.fn();
    render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={noop} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        onAddProject={onAddProject} expandedId={null} onSetExpandedId={noop}
      />,
    );

    const addButton = screen.getByRole('button', { name: 'projects.bootstrap' });
    expect(addButton).toHaveClass('collection-shell-create');
    expect(addButton).toHaveAttribute('data-tour-id', 'new-project-btn');
    fireEvent.click(addButton);
    expect(onAddProject).toHaveBeenCalledOnce();
  });

  it('makes Add a project the one solid button while no project is open (KT-1899)', () => {
    renderList([], false, noop);
    expectOnePrimary('projects.bootstrap');
  });

  it('turns Add a project neutral once a project is open: its detail holds the solid action (KT-1899)', () => {
    renderList([proj('p1', 'Alpha', '/repos/alpha', true)], false, noop);
    expect(screen.getByRole('button', { name: 'projects.bootstrap' })).toHaveAttribute('data-variant', 'neutral');
    expect(visibleSolidButtons(document.body)).toHaveLength(0);
  });

  it('offers Detect repositories next to the add-project action (KT-1684), and opens its preview', async () => {
    render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true)]}
        discussions={[]} discussionsByProject={{}} driftByProject={{}} agents={[]} allSkills={[]} mcpConfigs={[]} workflows={[]}
        configLanguage="fr" toast={noop} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        onAddProject={noop} expandedId={null} onSetExpandedId={noop}
      />,
    );
    const detect = screen.getByRole('button', { name: 'projects.detect.title' });
    const add = screen.getByRole('button', { name: 'projects.bootstrap' });
    // The one page action, right before "+" in the list bar.
    const bar = detect.closest('.collection-shell-title-actions') as HTMLElement;
    expect(add.closest('.collection-shell-title-actions')).toBe(bar);
    expect(detect.compareDocumentPosition(add) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(scanProjects).not.toHaveBeenCalled();

    fireEvent.click(detect);
    expect(await screen.findByRole('dialog')).toBeInTheDocument();
    await waitFor(() => expect(scanProjects).toHaveBeenCalledTimes(1));
  });

  it('separates icon-only filtering and sorting beside the shared search, both kept across a reload', () => {
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta', true),
    ]);

    const search = screen.getByRole('searchbox', { name: 'projects.search' });
    fireEvent.keyDown(window, { key: '/' });
    expect(search).toHaveFocus();

    fireEvent.change(search, { target: { value: 'Alpha' } });
    const searchHeader = search.closest<HTMLElement>('.collection-shell-header')!;
    // The path is searched too, as the user types.
    expect(item('p2')).toBeNull();
    fireEvent.change(search, { target: { value: '/repos/beta' } });
    expect(item('p1')).toBeNull();
    expect(item('p2')!).toBeInTheDocument();
    fireEvent.click(within(searchHeader).getByRole('button', { name: 'ui.searchField.clear' }));
    expect(search).toHaveValue('');

    // KT-1893 — the shell's filter button; the sort is a "Sort by" group of the "…" menu.
    const filterButton = within(searchHeader).getByRole('button', { name: 'collection.filters' });
    expect(filterButton).toHaveClass('collection-shell-filter-action');
    expect(within(searchHeader).queryByRole('button', { name: 'projects.master.sort' })).toBeNull();
    expect(filterButton).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('combobox', { name: 'projects.master.filter.label' })).toBeNull();

    fireEvent.click(filterButton);
    expect(filterButton).toHaveAttribute('aria-expanded', 'true');
    // « Visible projects » is the default: no chip, the button at rest.
    expect(screen.getByRole('combobox', { name: 'projects.master.filter.label' })).toHaveValue('visible');
    expect(filterButton).not.toHaveAttribute('data-active');
    showProjects('attention');
    expect(filterButton).toHaveAttribute('data-active', 'true');
    expect(screen.getByRole('group', { name: 'collection.activeFilters' }))
      .toHaveTextContent('collection.filterChip projects.master.filter.label projects.master.filter.attention');

    const rowOrder = () => Array.from(section('all').querySelectorAll<HTMLElement>('.collection-row'), row => row.dataset['rowId']);
    showProjects('all');
    expect(rowOrder()).toEqual(['p1', 'p2']);
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    const sortGroup = screen.getByRole('group', { name: 'collection.sort.label' });
    expect(within(sortGroup).getByRole('menuitemradio', { name: 'projects.master.sort.name' })).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(within(sortGroup).getByRole('menuitemradio', { name: 'projects.master.sort.status' }));
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    expect(screen.getByRole('menuitemradio', { name: 'projects.master.sort.status' })).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.sort.reverse' }));
    expect(rowOrder()).toEqual(['p2', 'p1']);

    // KT-1894 — the filter and the sort survive a reload.
    cleanup();
    renderList([
      proj('p1', 'Alpha', '/repos/alpha', true),
      proj('p2', 'Beta', '/repos/beta', true),
    ]);
    expect(rowOrder()).toEqual(['p2', 'p1']);
    expect(screen.getByRole('group', { name: 'collection.activeFilters' }))
      .toHaveTextContent('collection.filterChip projects.master.filter.label projects.master.filter.all');
  });
});

// KT-1893 — inventory of what a Projects row and its list offered before the
// shell drew them, and where each one is now. A feature that disappears fails here.
//
//   row "…" menu   copy ID, Delete last
//   row star       add to / remove from Favorites
//   row status     audit running / validating / validated / to validate / MVP defined / to prepare
//   row markers    Docker up, hidden project
//   row badges     missing path, tech debt, stale docs
//   row meta       path · discussions · plugins · workflows
//   sections       Favorites, Recent (10, from 20 projects), All; folding persisted, undone by a search or a selection
//   list bar       "Detect repositories", "+" add, "…" sort by (4 + reverse) / select several, filter → panel
describe('Projects list row (KT-1893 inventory)', () => {
  beforeEach(() => {
    localStorage.clear();
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  });
  afterEach(() => vi.unstubAllGlobals());

  it('keeps validated projects with incomplete docs in the attention filter', () => {
    const projects = ['clean', 'incomplete'].map(id => ({
      ...proj(id, id, '/repos/' + id, true), audit_status: 'Validated' as const,
    }));
    renderList(projects, false, undefined, {
      incomplete: { stale_sections: [], placeholder_docs: [{}] } as unknown as DriftCheckResponse,
    });
    showProjects('attention');
    expect(item('incomplete')).toHaveTextContent('audit.placeholderDocs 1');
    expect(item('clean')).toBeNull();
  });

  it('keeps every row action, marker, badge, status, section and list-bar entry', async () => {
    dockerRunning.mockResolvedValueOnce({ project_ids: ['p1'], checked_at: '2026-08-30T08:00:00Z' });
    const alpha = { ...proj('p1', 'Alpha', '/repos/alpha', false), audit_status: 'Validated', tech_debt_count: 2, pinned: true } as Project;
    const projects = [
      alpha,
      { ...proj('p2', 'Beta', '/repos/beta', true), audit_status: 'Audited' } as Project,
      { ...proj('p3', 'Gamma', '/repos/gamma', true), audit_status: 'Audited' } as Project,
      { ...proj('p4', 'Delta', '/repos/delta', true), audit_status: 'Bootstrapped' } as Project,
      proj('p5', 'Epsilon', '/repos/epsilon', true),
      proj('p6', 'Zeta', '/repos/zeta', true),
      proj('p7', 'Secret', '/repos/.secret', true),
    ];
    const onAddProject = vi.fn();
    render(
      <ProjectList
        projects={projects}
        activeAudits={[{ project_id: 'p6' } as AuditProgress]}
        discussions={[]}
        discussionsByProject={{
          p1: [{ id: 'd1', title: 'Chat', archived: false } as Discussion],
          p3: [{ id: 'd2', title: 'Validation audit AI', archived: false } as Discussion],
        }}
        driftByProject={{ p1: { stale_sections: [{}], placeholder_docs: [{}, {}] } as unknown as DriftCheckResponse }}
        agents={[]} allSkills={[]}
        mcpConfigs={[{ is_global: true, project_ids: [] } as unknown as McpConfigDisplay]}
        workflows={[{ project_id: 'p1' } as WorkflowSummary]}
        configLanguage="fr" toast={noop} onNavigate={noop} onSetDiscPrefill={noop} onAutoRunDiscussion={noop}
        onOpenDiscussion={noop} onRefetch={noop} onRefetchDiscussions={noop} onRefetchSkills={noop} onRefetchDrift={noop}
        onAddProject={onAddProject} expandedId={null} onSetExpandedId={noop}
      />,
    );

    const row = item('p1')!;
    expect(await within(row).findByRole('img', { name: 'projects.master.dockerUp' })).toBeInTheDocument();
    expect(within(row).getByRole('img', { name: 'projects.master.pathMissing' })).toHaveTextContent('projects.master.pathMissing');
    expect(within(row).getByRole('img', { name: 'projects.techDebtBadge 2' })).toHaveTextContent('projects.row.techDebt 2');
    expect(within(row).getByRole('img', { name: 'projects.row.stale 1' })).toBeInTheDocument();
    const alerts = row.querySelector<HTMLElement>('.collection-row-alerts')!;
    expect(alerts).toHaveTextContent('audit.placeholderDocs 2');
    expect(alerts).toHaveTextContent('projects.row.stale 1');
    expect(alerts).toHaveTextContent('projects.row.techDebt 2');
    expect(alerts).toHaveTextContent('projects.master.pathMissing');
    expect(row.querySelector('.collection-row-title')).not.toContainElement(alerts);
    const meta = row.querySelector<HTMLElement>('.collection-row-meta')!;
    expect(within(meta).getByTitle('/repos/alpha')).toHaveTextContent('/repos/alpha');
    for (const kind of ['discussions', 'plugins', 'workflows']) {
      expect(within(meta).getByRole('img', { name: `projects.row.${kind} 1` })).toHaveTextContent('1');
    }
    expect(item('p2')!.querySelector('.collection-row-alerts')).toBeNull();
    const status = (id: string) => item(id)!.querySelector('.collection-row-status');
    expect(status('p1')).toHaveTextContent('projects.master.status.validated');
    expect(status('p2')).toHaveTextContent('projects.master.status.toValidate');
    expect(status('p3')).toHaveTextContent('projects.status.validating');
    expect(status('p4')).toHaveTextContent('projects.status.bootstrapped');
    expect(status('p5')).toHaveTextContent('projects.master.status.toPrepare');
    expect(status('p6')).toHaveTextContent('projects.master.status.auditRunning');
    expect(within(row).getByRole('button', { name: 'wf.unpin · Alpha' })).toBeInTheDocument();
    fireEvent.click(within(row).getByRole('button', { name: 'collection.moreActions · Alpha' }));
    expect(within(screen.getByRole('menu')).getAllByRole('menuitem').map(entry => entry.textContent)).toEqual(['disc.copyId', 'disc.delete']);
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });

    expect([...document.querySelectorAll('[data-section-id]')].map(node => node.getAttribute('data-section-id')))
      .toEqual(['favorites', 'all']);

    fireEvent.click(screen.getByRole('button', { name: 'projects.detect.title' }));
    expect(await screen.findByRole('dialog')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'projects.bootstrap' }));
    expect(onAddProject).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    expect([...screen.getByRole('group', { name: 'collection.sort.label' }).querySelectorAll('[role^="menuitem"]')].map(entry => entry.textContent))
      .toEqual(['projects.master.sort.name', 'projects.master.sort.updated', 'projects.master.sort.status', 'projects.master.sort.techDebt', 'collection.sort.reverse']);
    expect(screen.getByRole('menuitemcheckbox', { name: 'collection.select' })).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });

    // The hidden project waits behind its filter, with its marker.
    expect(item('p7')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    const show = screen.getByRole('combobox', { name: 'projects.master.filter.label' }) as HTMLSelectElement;
    expect(Array.from(show.options, option => option.textContent)).toEqual(
      ['visible', 'attention', 'validated', 'dockerRunning', 'missing', 'hidden', 'all'].map(id => `projects.master.filter.${id}`),
    );
    expect(screen.getByRole('switch', { name: 'collection.favoritesOnly' })).toBeInTheDocument();
    showProjects('hidden');
    expect(within(item('p7')!).getByRole('img', { name: 'projects.row.hidden' })).toBeInTheDocument();
  });
});

describe('ProjectList — bulk delete with a code per project (KT-2332)', () => {
  const declined = () => new StrongConfirmDeclined(new ApiRequestError('code required', 'strong_confirmation_required'));
  const toast = vi.fn();
  const onRefetch = vi.fn();
  const deleteBoth = async () => {
    render(
      <ProjectList
        projects={[proj('p1', 'Alpha', '/repos/alpha', true), proj('p2', 'Beta', '/repos/beta', true)]}
        loading={false}
        discussions={[]}
        discussionsByProject={{}}
        driftByProject={{}}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={toast}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={onRefetch}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
        expandedId={null}
        onSetExpandedId={noop}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Alpha.*collection\.selectItem/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Beta.*collection\.selectItem/ }));
    fireEvent.click(screen.getByRole('button', { name: 'collection.deleteSelected' }));
    const dialog = screen.getByRole('alertdialog', { name: 'projects.bulk.deleteTitle 2' });
    fireEvent.click(within(dialog).getByRole('button', { name: 'projects.bulk.deleteAction 2' }));
  };

  beforeEach(() => {
    localStorage.clear();
    toast.mockReset();
    onRefetch.mockReset();
    deleteProject.mockReset();
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  });
  afterEach(() => {
    deleteProject.mockReset().mockResolvedValue(undefined);
    vi.unstubAllGlobals();
    cleanup();
  });

  it('a declined code keeps that project selected and counts only the deleted one', async () => {
    deleteProject.mockImplementation((id: string) => (id === 'p1' ? Promise.resolve() : Promise.reject(declined())));
    await deleteBoth();
    await waitFor(() => expect(toast).toHaveBeenCalledWith('collection.deleteSuccess 1', 'success'));
    expect(deleteProject.mock.calls).toEqual([['p1'], ['p2']]);
    expect(onRefetch).toHaveBeenCalledTimes(1);
    expect(toast).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('checkbox', { name: /Beta.*collection\.selectItem/ })).toBeChecked();
  });

  it('closing the first code dialog stops the batch: nothing deleted, nothing said', async () => {
    deleteProject.mockRejectedValue(declined());
    await deleteBoth();
    await waitFor(() => expect(deleteProject).toHaveBeenCalledTimes(1));
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(deleteProject).toHaveBeenCalledTimes(1);
    expect(onRefetch).not.toHaveBeenCalled();
    expect(toast).not.toHaveBeenCalled();
    expect(screen.getByRole('checkbox', { name: /Alpha.*collection\.selectItem/ })).toBeChecked();
    expect(screen.getByRole('checkbox', { name: /Beta.*collection\.selectItem/ })).toBeChecked();
  });

  const exhausted = () => new StrongConfirmExhausted(new ApiRequestError('send the current code in the X-Kronn-Confirm header', 'strong_confirmation_required'));

  it('tries run out on the first project: the batch stops there and says the rest was not deleted', async () => {
    deleteProject.mockRejectedValue(exhausted());
    await deleteBoth();
    await waitFor(() => expect(toast).toHaveBeenCalledWith('collection.deleteCodesRanOut', 'error'));
    expect(deleteProject).toHaveBeenCalledTimes(1);
    expect(onRefetch).not.toHaveBeenCalled();
    expect(toast).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('checkbox', { name: /Beta.*collection\.selectItem/ })).toBeChecked();
  });

  it('tries that run out after another failure still say that failure', async () => {
    deleteProject.mockImplementation((id: string) => Promise.reject(id === 'p1' ? new Error('busy') : exhausted()));
    await deleteBoth();
    await waitFor(() => expect(toast).toHaveBeenCalledWith('collection.deleteCodesRanOut', 'error'));
    expect(toast).toHaveBeenCalledWith('collection.deleteError busy', 'error');
    expect(toast).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('checkbox', { name: /Alpha.*collection\.selectItem/ })).toBeChecked();
  });

  it('a failure is reported once and the batch goes on', async () => {
    deleteProject.mockImplementation((id: string) => (id === 'p1' ? Promise.reject(new Error('busy')) : Promise.resolve()));
    await deleteBoth();
    await waitFor(() => expect(toast).toHaveBeenCalledWith('collection.deleteError busy', 'error'));
    expect(deleteProject.mock.calls).toEqual([['p1'], ['p2']]);
    expect(toast).toHaveBeenCalledWith('collection.deleteSuccess 1', 'success');
    expect(toast).toHaveBeenCalledTimes(2);
  });
});
