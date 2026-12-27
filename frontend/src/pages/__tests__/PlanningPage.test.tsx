import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

const mocks = vi.hoisted(() => ({
  list: vi.fn(),
  create: vi.fn(),
  get: vi.fn(),
  update: vi.fn(),
  removeBlocker: vi.fn(),
  updateDod: vi.fn(),
}));
const launchMocks = vi.hoisted(() => ({
  discussionCampaigns: vi.fn(),
  workspaces: vi.fn(),
  discussionLinks: vi.fn().mockResolvedValue([]),
}));

// The defaults cover the launch dialog the task header opens (KT-1901).
vi.mock('../../lib/api', () => buildApiMock({
  planning: {
    ...mocks,
    linkDiscussion: vi.fn(),
    addBlocker: vi.fn(),
    removeBlocker: mocks.removeBlocker,
    discussionPlan: vi.fn(),
    changes: vi.fn(),
  } as never,
  orchestration: { discussionCampaigns: launchMocks.discussionCampaigns as never, discussionLinks: launchMocks.discussionLinks as never },
  discussions: { workspaces: launchMocks.workspaces as never },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
    tp: (key: string, count: number) => `${key}:${count}`,
  }),
}));

import { PlanningPage } from '../PlanningPage';
import { expectOnePrimary } from '../../test/onePrimary';
import { acceptConfirm, dismissConfirm } from '../../test/confirmDialog';
import { MAX_PLANNING_PAGES } from '../../lib/planningPages';
import type { Discussion, JsonValue, PlanningTaskDetail, PlanningTaskEvent, PlanningTaskListResponse, PlanningTaskSummary, Project } from '../../types/generated';

/** KT-2354 — a room's campaigns as the server lists them: these views, no task projects. */
const roomOf = (view: unknown) => ({ campaigns: view ? [view] : [], tasks: [], project_names: {} }) as never;

function summary(overrides: Partial<PlanningTaskSummary> = {}): PlanningTaskSummary {
  return {
    id: 'task-1',
    reference: 'KT-1',
    parent_id: null,
    parent_reference: null,
    parent_title: null,
    title: 'Upgrade PHP',
    status: 'todo',
    priority: 'high',
    rank: 1024,
    completed_subtasks: 0,
    total_subtasks: 0,
    project_ids: [],
    discussion_ids: [],
    tags: ['platform'],
    blocker_count: 0,
    assignees: [],
    pinned: false,
    created_at: '2026-07-25T00:00:00Z',
    updated_at: '2026-07-25T00:00:00Z',
    ...overrides,
  };
}

function detail(task: PlanningTaskSummary = summary()): PlanningTaskDetail {
  return {
    ...task,
    subtasks: [],
    description: 'Move the runtime forward.',
    blocked_reason: null,
    definition_of_done: [],
    links: [],
    blockers: [],
    blocking: [],
    events: [],
  };
}

/** A list answer whose counts are the ones the backend would report for `items`. */
function listPage(
  items: PlanningTaskSummary[],
  overrides: Partial<PlanningTaskListResponse> = {},
): PlanningTaskListResponse {
  const project_totals: Record<string, number> = {};
  for (const task of items) {
    for (const id of task.project_ids) project_totals[id] = (project_totals[id] ?? 0) + 1;
  }
  return {
    items,
    next_cursor: null,
    total: items.length,
    project_totals,
    unassigned_total: items.filter(task => task.project_ids.length === 0).length,
    ...overrides,
  };
}

async function findCanonicalTaskRow(title: string): Promise<HTMLButtonElement> {
  const matches = await screen.findAllByText(title);
  const match = matches.find(node => node.closest('[data-section-id="projects"]'));
  const row = match?.closest<HTMLButtonElement>('button.collection-shell-row-button');
  if (!row) throw new Error(`Missing canonical Planning row: ${title}`);
  return row;
}

/** The list's + (KT-1897: the empty states offer the same action). */
const quickCreate = () => within(document.querySelector('.collection-shell-titlebar') as HTMLElement)
  .getByRole('button', { name: 'planning.quickCreate' });

describe('PlanningPage', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    sessionStorage.clear();
    localStorage.clear();
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    mocks.list.mockResolvedValue(listPage([
      summary(),
      summary({
        id: 'task-done',
        reference: 'KT-2',
        title: 'Old task',
        status: 'done',
        priority: 'low',
      }),
    ]));
    mocks.create.mockResolvedValue(detail(summary({
      id: 'task-new',
      reference: 'KT-3',
      title: 'New idea',
      status: 'idea',
      priority: 'critical',
    })));
    mocks.get.mockResolvedValue(detail());
    mocks.update.mockImplementation(async (_id, patch) => detail({ ...summary(), ...patch }));
    mocks.removeBlocker.mockResolvedValue(detail());
    launchMocks.discussionCampaigns.mockResolvedValue(roomOf(null));
    launchMocks.workspaces.mockResolvedValue([]);
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  describe('ticking a post-integration criterion (KT-1931)', () => {
    const live = { id: 'dod-live', sentence: 'Seen on a live run', completed: false, position: 0, verification: 'post_integration' as const };
    const worker = { id: 'dod-worker', sentence: 'The code compiles', completed: false, position: 1, verification: 'worker' as const };
    async function openDetail(toast = vi.fn()) {
      mocks.get.mockResolvedValue({ ...detail(), definition_of_done: [live, worker] });
      render(<PlanningPage projects={[]} discussions={[]} toast={toast} onNavigateDiscussion={vi.fn()} />);
      fireEvent.click(await findCanonicalTaskRow(summary().title));
      return screen.findByLabelText('planning.checkDod:Seen on a live run');
    }

    it('asks for the proof and sends it with the tick', async () => {
      mocks.updateDod.mockResolvedValue({
        ...detail(),
        definition_of_done: [{ ...live, completed: true, evidence: 'run 42 ended green' }, worker],
      });
      fireEvent.click(await openDetail());
      expect(mocks.updateDod).not.toHaveBeenCalled();
      const prompt = within(screen.getByTestId('dod-evidence-prompt'));
      const confirm = prompt.getByRole('button', { name: 'planning.dodEvidenceConfirm' });
      expect(confirm).toBeDisabled();
      fireEvent.change(prompt.getByRole('textbox'), { target: { value: '   ' } });
      expect(confirm).toBeDisabled();
      fireEvent.change(prompt.getByRole('textbox'), { target: { value: '  run 42 ended green ' } });
      fireEvent.click(confirm);
      await waitFor(() => expect(mocks.updateDod).toHaveBeenCalledWith(
        'task-1', 'dod-live', { completed: true, evidence: 'run 42 ended green' },
      ));
      await waitFor(() => expect(screen.queryByTestId('dod-evidence-prompt')).not.toBeInTheDocument());
      expect(screen.getByLabelText('planning.uncheckDod:Seen on a live run')).toBeInTheDocument();
    });

    it('sends nothing when the proof is cancelled', async () => {
      fireEvent.click(await openDetail());
      fireEvent.click(within(screen.getByTestId('dod-evidence-prompt')).getByRole('button', { name: 'common.cancel' }));
      expect(screen.queryByTestId('dod-evidence-prompt')).not.toBeInTheDocument();
      expect(mocks.updateDod).not.toHaveBeenCalled();
      expect(screen.getByLabelText('planning.checkDod:Seen on a live run')).toBeInTheDocument();
    });

    it('keeps the criterion unticked and the proof on screen when the server refuses', async () => {
      const toast = vi.fn();
      mocks.updateDod.mockRejectedValue(new Error('refused'));
      fireEvent.click(await openDetail(toast));
      const prompt = within(screen.getByTestId('dod-evidence-prompt'));
      fireEvent.change(prompt.getByRole('textbox'), { target: { value: 'seen' } });
      fireEvent.click(prompt.getByRole('button', { name: 'planning.dodEvidenceConfirm' }));
      await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.any(String), 'error'));
      expect(prompt.getByRole('textbox')).toHaveValue('seen');
      expect(screen.getByLabelText('planning.checkDod:Seen on a live run')).toBeInTheDocument();
    });

    it('ticks a worker criterion at once, without a proof', async () => {
      mocks.updateDod.mockResolvedValue({
        ...detail(),
        definition_of_done: [live, { ...worker, completed: true }],
      });
      await openDetail();
      fireEvent.click(screen.getByLabelText('planning.checkDod:The code compiles'));
      await waitFor(() => expect(mocks.updateDod).toHaveBeenCalledWith('task-1', 'dod-worker', { completed: true }));
      expect(screen.queryByTestId('dod-evidence-prompt')).not.toBeInTheDocument();
    });
  });

  it('renders tasks in the shared collection sidebar', async () => {
    const { container } = render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    expect(await findCanonicalTaskRow('Upgrade PHP')).toBeInTheDocument();
    expect(container.querySelector('.collection-shell-sidebar')).not.toBeNull();
    expect(await findCanonicalTaskRow('Old task')).toBeInTheDocument();
  });

  it('shows "awaiting merge" as the row status, with the full branch in its hint', async () => {
    const branch = 'autocode/campaign/kt-1519-tasks-are-marked-done-too-early';
    mocks.list.mockResolvedValue(listPage([
      summary({ id: 'awaiting', reference: 'KT-1519', title: 'Integrated task', status: 'in_progress', awaiting_merge: { branch, sha: '0123456789abcdef' } }),
    ]));
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    const row = await findCanonicalTaskRow('Integrated task');
    // KT-1519 — the long branch name stays out of the row: a short status, the rest on hover.
    const status = within(row).getByTestId('planning-row-status');
    expect(status).toHaveTextContent('planning.row.awaitingMerge');
    expect(status.getAttribute('title')).toMatch(/^planning\.status\.awaitingMerge:….*done-too-early — /);
    expect(status.getAttribute('title')).toContain(`${branch} @ 01234567`);
    expect(row.querySelector('.collection-row-meta')).toHaveTextContent(/^KT-1519$/);
  });

  it('shows the task status as the row status for a task not awaiting a merge', async () => {
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    const row = await findCanonicalTaskRow('Upgrade PHP');
    expect(within(row).getByTestId('planning-row-status')).toHaveTextContent(/^planning\.status\./);
  });

  it('renders the planning empty states through the real page adapter', async () => {
    mocks.list.mockResolvedValueOnce(listPage([]));
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    // KT-1897 — an empty store: the list offers its create, the detail holds the solid one.
    const first = (await screen.findByText('planning.empty.title')).closest('.ui-empty-state') as HTMLElement;
    expect(first).toHaveAttribute('data-kind', 'firstUse');
    expect(first).toHaveTextContent('planning.empty.description');
    fireEvent.click(within(first).getByRole('button', { name: 'planning.quickCreate' }));
    expect(screen.getByRole('dialog', { name: 'planning.createTitle' })).toBeInTheDocument();
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' });
    const nothing = screen.getByText('planning.selectTitle').closest('.ui-empty-state') as HTMLElement;
    expect(nothing).toHaveAttribute('data-kind', 'nothingSelected');
    expect(nothing).toHaveTextContent('planning.selectHint');
    expect(expectOnePrimary('planning.quickCreate')).toBe(within(nothing).getByRole('button', { name: 'planning.quickCreate' }));
  });

  // KT-1868 — "no result" only once a search or a filter narrows the list.
  it('says "nothing yet" with no filter and "no result" under a search or a filter', async () => {
    mocks.list.mockResolvedValue(listPage([]));
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    expect(await screen.findByText('planning.empty.title')).toBeInTheDocument();
    expect(screen.queryByText('planning.emptyBacklogFiltered')).toBeNull();

    fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value: 'nothing' } });
    expect(await screen.findByText('planning.emptyBacklogFiltered')).toBeInTheDocument();
    expect(screen.queryByText('planning.empty.title')).toBeNull();

    fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value: '' } });
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    fireEvent.change(screen.getByRole('combobox', { name: 'planning.filter.status' }), { target: { value: 'blocked' } });
    expect(await screen.findByText('planning.emptyBacklogFiltered')).toBeInTheDocument();
  });

  it('covers the narrow rail, empty backlog, selection, and open menu on the real Planning page', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    mocks.list.mockResolvedValueOnce(listPage([]));
    const props = { projects: [], discussions: [], toast: vi.fn(), onNavigateDiscussion: vi.fn() };
    const view = render(<PlanningPage {...props} />);
    expect(await screen.findByText('planning.empty.title')).toBeInTheDocument();

    mocks.list.mockReset();
    mocks.list.mockResolvedValue(listPage([summary()]));
    view.unmount();
    render(<PlanningPage {...props} />);
    await findCanonicalTaskRow('Upgrade PHP');
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    expect(screen.getByRole('menu')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'collection.closeCollection' }));
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-open');
    fireEvent.click(screen.getByRole('button', { name: 'collection.openCollection' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Upgrade PHP.*collection\.selectItem/ }));
    expect(screen.getByRole('checkbox', { name: /Upgrade PHP.*collection\.selectItem/ })).toBeChecked();
  });

  it('opens a link to a task on a phone on that task, and closes the open list when a link names another (KT-2320)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const props = { projects: [], discussions: [], toast: vi.fn(), onNavigateDiscussion: vi.fn(), onSelectedTaskChange: vi.fn() };
    const list = () => screen.queryByRole('complementary', { name: 'planning.title' });
    const view = render(<PlanningPage {...props} selectedTaskId="task-1" />);
    await waitFor(() => expect(mocks.get).toHaveBeenCalled());
    expect(list()).toBeNull();
    const opener = screen.getByRole('button', { name: 'collection.openCollection' });
    expect(opener).toHaveClass('collection-shell-open');
    fireEvent.click(opener);
    await findCanonicalTaskRow('Upgrade PHP');

    view.rerender(<PlanningPage {...props} selectedTaskId="task-done" />);
    expect(list()).toBeNull();
  });

  it('reads favourites from the task, never from this browser', async () => {
    const favorite = summary({ id: 'task-favorite', title: 'Pinned task', pinned: true });
    const visible = summary({ id: 'task-visible', title: 'Visible task' });
    // A set left by an older version names the other task: the list does not read it.
    localStorage.setItem('kronn:collection-favorites:planning', JSON.stringify([visible.id]));
    mocks.list.mockImplementation(async () => listPage([favorite, visible]));

    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    await findCanonicalTaskRow(visible.title);
    const favoriteSection = screen.getByText('disc.favorites').closest('.collection-section') as HTMLElement;
    expect(within(favoriteSection).getByText('Pinned task')).toBeInTheDocument();
    expect(within(favoriteSection).queryByText('Visible task')).toBeNull();
  });

  it('puts the star back and says so when the task refuses the pin', async () => {
    const toast = vi.fn();
    mocks.update.mockRejectedValueOnce(new Error('offline'));
    render(<PlanningPage projects={[]} discussions={[]} toast={toast} onNavigateDiscussion={vi.fn()} />);
    const taskRow = await findCanonicalTaskRow('Upgrade PHP');
    fireEvent.click(within(taskRow.closest('.collection-row') as HTMLElement).getByRole('button', { name: /wf\.pin · Upgrade PHP/ }));
    expect(mocks.update).toHaveBeenCalledWith('task-1', { pinned: true });
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringMatching(/^collection\.favoriteError:/), 'error'));
    expect(document.querySelector('[data-section-id="favorites"]')).toBeNull();
  });

  // KT-2335 — on a small backlog Recent only repeated rows the project tree shows.
  it('lists each task once on a small backlog, without a Recent section', async () => {
    const tasks = Array.from({ length: 4 }, (_, index) => summary({
      id: `small-${index}`, reference: `KT-${index + 300}`, title: `Small ${index}`, project_ids: [],
      updated_at: `2026-08-${String(20 - index).padStart(2, '0')}T10:00:00Z`,
    }));
    mocks.list.mockResolvedValueOnce(listPage(tasks));
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    await findCanonicalTaskRow('Small 0');
    expect(document.querySelector('[data-section-id="recent"]')).toBeNull();
    for (const task of tasks) expect(screen.getAllByText(task.title)).toHaveLength(1);
  });

  it('orders favorite and recent shortcuts on a large backlog while keeping the complete project tree', async () => {
    const favorite = summary({
      id: 'favorite-task', reference: 'KT-100', title: 'Favorite task',
      project_ids: ['project-alpha'], updated_at: '2026-08-31T10:00:00Z', pinned: true,
    });
    // KT-2335 — Recent shows from SMART_SECTIONS_MIN_ITEMS tasks, as in Projects and Discussions.
    const recentTasks = Array.from({ length: 19 }, (_, index) => summary({
      id: `recent-${index}`,
      reference: `KT-${index + 101}`,
      title: `Recent ${index}`,
      project_ids: index === 0
        ? ['project-alpha', 'project-beta']
        : index === 1 ? ['project-beta'] : [],
      updated_at: `2026-08-${String(30 - index).padStart(2, '0')}T10:00:00Z`,
    }));
    const projects = [
      { id: 'project-alpha', name: 'Alpha' },
      { id: 'project-beta', name: 'Beta' },
    ] as Project[];
    mocks.list.mockResolvedValueOnce(listPage([favorite, ...recentTasks]));

    render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    await findCanonicalTaskRow(favorite.title);

    const favoriteSection = screen.getByText('disc.favorites').closest('.collection-section') as HTMLElement;
    expect(within(favoriteSection).getByRole('button', { name: /disc\.favorites\s*1/ })).toHaveClass('collection-section-toggle');
    const recentSection = screen.getByText('disc.recent').closest('.collection-section') as HTMLElement;
    const projectsSection = screen.getByText('projects.title').closest('.collection-section') as HTMLElement;
    expect([...recentSection.querySelectorAll('.collection-row-title-text')].map(node => node.textContent))
      .toEqual(recentTasks.slice(0, 10).map(task => task.title));
    expect(within(recentSection).queryByText(favorite.title)).toBeNull();
    expect(within(favoriteSection).getByText(favorite.title)).toBeInTheDocument();
    expect(within(projectsSection).getAllByText(favorite.title)).toHaveLength(1);

    const alpha = projectsSection.querySelector<HTMLElement>('[data-section-id="project:project-alpha"]')!;
    const beta = projectsSection.querySelector<HTMLElement>('[data-section-id="project:project-beta"]')!;
    const general = projectsSection.querySelector<HTMLElement>('[data-section-id="general"]')!;
    expect(within(alpha).getByText('Recent 0')).toBeInTheDocument();
    expect(within(beta).getByText('Recent 0')).toBeInTheDocument();
    expect(within(general).getByText('Recent 2')).toBeInTheDocument();

    const alphaToggle = within(alpha).getByRole('button', { name: /Alpha/ });
    fireEvent.click(alphaToggle);
    expect(alphaToggle).toHaveAttribute('aria-expanded', 'false');
    expect(within(alpha).queryByText(favorite.title)).toBeNull();
    await waitFor(() => expect(JSON.parse(
      localStorage.getItem('kronn:planningCollapsedSections') ?? '[]',
    )).toContain('project:project-alpha'));

    const betaRecentRow = within(beta).getByText('Recent 0')
      .closest<HTMLButtonElement>('button.collection-shell-row-button')!;
    fireEvent.click(betaRecentRow);
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('recent-0'));
    expect(betaRecentRow).toHaveAttribute('aria-current', 'true');
  });

  it('lists every page, so a project group shows exactly the rows its count announces', async () => {
    // 150 tasks sit in Alpha and a page holds 100: the sidebar pages through
    // both, so the group's count (the backend's, the one the project tab and
    // task_list report) equals the rows it lists.
    const alphaRows = Array.from({ length: 150 }, (_, index) => summary({
      id: `alpha-${index}`, reference: `KT-${index + 10}`, title: `Alpha task ${index}`,
      project_ids: ['project-alpha'],
    }));
    const loose = summary({ id: 'loose', reference: 'KT-500', title: 'Loose task' });
    const everything = [...alphaRows, loose];
    mocks.list.mockImplementation(async filters => {
      const start = filters.cursor ?? 0;
      const end = start + (filters.limit ?? 100);
      // Like the backend: the grouped counts ride on the first page only.
      return listPage(everything.slice(start, end), {
        next_cursor: end < everything.length ? end : null,
        total: everything.length,
        project_totals: start === 0 ? { 'project-alpha': 150 } : {},
        unassigned_total: start === 0 ? 1 : 0,
      });
    });
    const projects = [{ id: 'project-alpha', name: 'Alpha' }] as Project[];

    render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    await findCanonicalTaskRow('Alpha task 149');

    expect(mocks.list).toHaveBeenCalledTimes(2);
    expect(mocks.list).toHaveBeenNthCalledWith(2, expect.objectContaining({ cursor: 100, limit: 100 }));
    const projectsSection = screen.getByText('projects.title').closest('.collection-section') as HTMLElement;
    const group = (name: string) => projectsSection.querySelector<HTMLElement>(`[data-section-id="${name}"]`)!;
    const count = (name: string) => group(name).querySelector(':scope > .collection-section-header .collection-section-count')?.textContent;
    const listed = (name: string) => group(name).querySelectorAll('button.collection-shell-row-button').length;
    expect(count('project:project-alpha')).toBe('150');
    expect(listed('project:project-alpha')).toBe(150);
    expect(count('general')).toBe('1');
    expect(listed('general')).toBe(1);
    expect(projectsSection.querySelector('.collection-section-toggle .collection-section-count')?.textContent).toBe('151');
  });

  it('counts a task linked to a project only through a discussion in that project, not in General', async () => {
    // The backend reports such a task's project in `project_ids`, so it is
    // listed under Alpha; the General count is the backend's, and equals the
    // rows General lists (the one task with no project at all).
    const viaDiscussion = summary({
      id: 'via-discussion', reference: 'KT-20', title: 'Via discussion',
      project_ids: ['project-alpha'], discussion_ids: ['disc-1'],
    });
    const direct = summary({
      id: 'direct', reference: 'KT-21', title: 'Direct task', project_ids: ['project-alpha'],
    });
    const loose = summary({ id: 'loose', reference: 'KT-22', title: 'Loose task' });
    mocks.list.mockResolvedValue(listPage([viaDiscussion, direct, loose], {
      total: 3,
      project_totals: { 'project-alpha': 2 },
      unassigned_total: 1,
    }));
    const projects = [{ id: 'project-alpha', name: 'Alpha' }] as Project[];

    render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    await findCanonicalTaskRow('Via discussion');

    const projectsSection = screen.getByText('projects.title').closest('.collection-section') as HTMLElement;
    const group = (name: string) => projectsSection.querySelector<HTMLElement>(`[data-section-id="${name}"]`)!;
    const count = (name: string) => group(name).querySelector(':scope > .collection-section-header .collection-section-count')?.textContent;
    const listed = (name: string) => group(name).querySelectorAll('button.collection-shell-row-button').length;
    expect(count('project:project-alpha')).toBe('2');
    expect(listed('project:project-alpha')).toBe(2);
    expect(count('general')).toBe('1');
    expect(listed('general')).toBe(1);
    expect(within(group('general')).queryByText('Via discussion')).toBeNull();
  });

  it('lists, under a search, every task the backend counted, even one matched only by its description', async () => {
    // The backend search also reads the description; the label the shell could
    // filter on (title, reference, tags) does not carry it.
    const descriptions: Record<string, string> = {
      'by-title': 'Nothing relevant',
      'by-description': 'Move the runtime forward',
      other: 'Unrelated',
    };
    const byTitle = summary({
      id: 'by-title', reference: 'KT-30', title: 'Runtime bump', tags: [], project_ids: ['project-alpha'],
    });
    const byDescription = summary({
      id: 'by-description', reference: 'KT-31', title: 'Upgrade PHP', tags: [], project_ids: ['project-alpha'],
    });
    const other = summary({ id: 'other', reference: 'KT-32', title: 'Other', tags: [], project_ids: ['project-alpha'] });
    mocks.list.mockImplementation(async filters => {
      const needle = (filters.search ?? '').toLowerCase();
      const matches = [byTitle, byDescription, other].filter(task => !needle || [
        task.title, task.reference, descriptions[task.id],
      ].some(field => field.toLowerCase().includes(needle)));
      return listPage(matches);
    });
    const projects = [{ id: 'project-alpha', name: 'Alpha' }] as Project[];

    render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    await findCanonicalTaskRow('Other');
    fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value: 'runtime' } });
    await waitFor(() => expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'runtime' })));
    await waitFor(() => expect(screen.queryByText('Other')).toBeNull());

    const projectsSection = screen.getByText('projects.title').closest('.collection-section') as HTMLElement;
    const alpha = projectsSection.querySelector<HTMLElement>('[data-section-id="project:project-alpha"]')!;
    expect(alpha.querySelector(':scope > .collection-section-header .collection-section-count')?.textContent).toBe('2');
    expect(alpha.querySelectorAll('button.collection-shell-row-button')).toHaveLength(2);
    expect(within(alpha).getByText('Upgrade PHP')).toBeInTheDocument();
  });

  it('does not report a failure of a request a newer one superseded', async () => {
    const toast = vi.fn();
    let rejectFirst: (cause: Error) => void = () => {};
    mocks.list.mockReset();
    mocks.list
      .mockImplementationOnce(() => new Promise((_, reject) => { rejectFirst = reject; }))
      .mockResolvedValue(listPage([summary()]));

    render(<PlanningPage projects={[]} discussions={[]} toast={toast} onNavigateDiscussion={vi.fn()} />);
    await waitFor(() => expect(mocks.list).toHaveBeenCalledTimes(1));
    fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value: 'php' } });
    await findCanonicalTaskRow('Upgrade PHP');
    expect(mocks.list).toHaveBeenCalledTimes(2);

    await act(async () => { rejectFirst(new Error('stale')); });

    expect(toast).not.toHaveBeenCalled();
  });

  it('says so when the page ceiling stops the list short of its count', async () => {
    // KT-2364 — one task a page: the ceiling counts pages, and drawing 5,000
    // rows outran the wait on a loaded host.
    const total = MAX_PLANNING_PAGES * 100 + 1;
    mocks.list.mockImplementation(async filters => {
      const start = filters.cursor ?? 0;
      const end = start + (filters.limit ?? 100);
      const page = start / 100;
      return listPage([summary({ id: `bulk-${page}`, reference: `KT-${page + 10}`, title: `Bulk ${page}` })], {
        next_cursor: end < total ? end : null,
        total,
        project_totals: {},
        unassigned_total: start === 0 ? total : 0,
      });
    });

    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    expect(await screen.findByText(`planning.truncated:${MAX_PLANNING_PAGES}/${total}`)).toBeInTheDocument();
    expect(mocks.list).toHaveBeenCalledTimes(MAX_PLANNING_PAGES);
    expect(Math.max(...mocks.list.mock.calls.map(([filters]) => filters.cursor ?? 0))).toBe((MAX_PLANNING_PAGES - 1) * 100);
  });

  it('uses the shared title, favorites, collapse, and bulk archive flow', async () => {
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    const taskRow = await findCanonicalTaskRow('Upgrade PHP');
    expect(document.querySelector('.collection-shell-title')).toHaveTextContent('planning.title · 2');
    mocks.update.mockResolvedValueOnce(detail(summary({ pinned: true })));
    fireEvent.click(within(taskRow.closest('.collection-row') as HTMLElement).getByRole('button', { name: /wf\.pin · Upgrade PHP/ }));
    // KT-1896 — the favourite is the task's `pinned`, written through its API.
    expect(mocks.update).toHaveBeenCalledWith('task-1', { pinned: true });
    const favoriteSection = screen.getByText('disc.favorites').closest('.collection-section') as HTMLElement;
    expect(within(favoriteSection).getByText('Upgrade PHP')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Upgrade PHP.*collection\.selectItem/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Old task.*collection\.selectItem/ }));
    fireEvent.click(screen.getByRole('button', { name: 'collection.archiveSelected' }));
    // KT-1895 — the ConfirmDialog names the count and the tasks first.
    const dialog = screen.getByRole('alertdialog', { name: 'planning.bulk.archiveTitle:2' });
    expect(dialog).toHaveAccessibleDescription(/collection\.confirm\.itemName:Upgrade PHP/);
    // Nothing is archived before the confirmation: the pin is the only call.
    expect(mocks.update).toHaveBeenCalledTimes(1);
    fireEvent.click(within(dialog).getByRole('button', { name: 'planning.bulk.archiveAction:2' }));
    await waitFor(() => expect(mocks.update).toHaveBeenCalledTimes(3));
    expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'archived' });
    expect(mocks.update).toHaveBeenCalledWith('task-done', { status: 'archived' });
    fireEvent.click(screen.getByRole('button', { name: 'collection.closeCollection' }));
    expect(screen.queryByRole('complementary', { name: 'planning.title' })).toBeNull();
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-sidebar-rail');
  });

  it('uses the shared row menu and keyboard footer', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const { container } = render(
      <PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />,
    );
    const taskRow = await findCanonicalTaskRow('Upgrade PHP');
    const item = taskRow.closest('.collection-row') as HTMLElement;
    fireEvent.click(within(item).getByRole('button', { name: 'collection.moreActions · Upgrade PHP' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.copyId' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('task-1'));
    fireEvent.click(within(item).getByRole('button', { name: 'collection.moreActions · Upgrade PHP' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.archive' }));
    // KT-1895 — a row's archive asks too, in a ConfirmDialog naming the task;
    // KT-2243 — which says how to get it back.
    const dialog = await screen.findByRole('alertdialog', { name: 'planning.bulk.archiveTitle:1' });
    expect(dialog).toHaveAccessibleDescription('collection.confirm.itemName:Upgrade PHP planning.archiveConfirm.message');
    fireEvent.click(within(dialog).getByRole('button', { name: 'planning.bulk.archiveAction:1' }));
    await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'archived' }));

    const footer = container.querySelector('.disc-sidebar-footer') as HTMLElement;
    expect(footer).toHaveTextContent('planning.sidebar.hint');
    expect(within(footer).getByText('↑↓')).toBeInTheDocument();
    expect(within(footer).getByText('/')).toBeInTheDocument();
  });

  it('keeps Planning task rows in the shared keyboard and active-row contract', async () => {
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );

    const first = await findCanonicalTaskRow('Upgrade PHP');
    const second = await findCanonicalTaskRow('Old task');
    first.focus();
    fireEvent.keyDown(first, { key: 'ArrowDown' });
    expect(second).toHaveFocus();

    fireEvent.click(second);
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('task-done'));
    expect(second).toHaveAttribute('aria-current', 'true');
  });

  describe('after a mutation, the rows and the counts are read together', () => {
    /** What the server holds: every list answer is derived from it, as the backend does. */
    function serve(initial: PlanningTaskSummary[]) {
      const store = [...initial];
      mocks.list.mockImplementation(async () => listPage(store.filter(task => task.status !== 'archived')));
      mocks.update.mockImplementation(async (id: string, patch: { status?: PlanningTaskSummary['status'] }) => {
        const task = store.find(item => item.id === id)!;
        Object.assign(task, patch);
        return detail(task);
      });
      return store;
    }
    const projects = [{ id: 'project-alpha', name: 'Alpha' }] as Project[];
    const groupOf = (name: string) => screen.getByText('projects.title')
      .closest('.collection-section')!
      .querySelector<HTMLElement>(`[data-section-id="${name}"]`)!;
    const countOf = (name: string) => groupOf(name).querySelector(':scope > .collection-section-header .collection-section-count')?.textContent;
    const listedIn = (name: string) => groupOf(name).querySelectorAll('button.collection-shell-row-button').length;
    const totalCount = () => screen.getByText('projects.title')
      .closest('.collection-section')!
      .querySelector(':scope > .collection-section-header .collection-section-count')?.textContent;

    async function createFromDialog(title: string) {
      fireEvent.click(quickCreate());
      fireEvent.change(screen.getByRole('textbox', { name: 'planning.taskTitle' }), { target: { value: title } });
      fireEvent.click(screen.getByRole('button', { name: 'planning.createAction' }));
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    }

    it('counts a task created through the quick-create dialog', async () => {
      const store = serve([
        summary({ id: 'g-1', reference: 'KT-1', title: 'General one' }),
        summary({ id: 'g-2', reference: 'KT-2', title: 'General two' }),
      ]);
      mocks.create.mockImplementation(async input => {
        const created = summary({ id: 'g-3', reference: 'KT-3', title: input.title, status: 'idea' });
        store.push(created);
        return detail(created);
      });

      render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      await findCanonicalTaskRow('General one');
      expect(totalCount()).toBe('2');
      expect(countOf('general')).toBe('2');

      await createFromDialog('General three');

      await findCanonicalTaskRow('General three');
      await waitFor(() => expect(totalCount()).toBe('3'));
      expect(countOf('general')).toBe('3');
      expect(listedIn('general')).toBe(3);
    });

    it('keeps the current filters when it re-reads after a creation', async () => {
      const store = serve([summary({ id: 'g-1', reference: 'KT-1', title: 'General one' })]);
      mocks.create.mockImplementation(async input => {
        const created = summary({ id: 'g-2', reference: 'KT-2', title: input.title, status: 'idea' });
        store.push(created);
        return detail(created);
      });

      render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      await findCanonicalTaskRow('General one');
      fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value: 'general' } });
      await waitFor(() => expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'general' })));
      mocks.list.mockClear();

      await createFromDialog('General two');

      await waitFor(() => expect(mocks.list).toHaveBeenCalled());
      expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'general' }));
    });

    it('counts a subtask created from the detail panel in its parent project', async () => {
      const parent = summary({ id: 'parent', reference: 'KT-1', title: 'Parent task', project_ids: ['project-alpha'] });
      const store = serve([parent]);
      mocks.get.mockImplementation(async id => detail(store.find(task => task.id === id)!));
      mocks.create.mockImplementation(async input => {
        const created = summary({
          id: 'child', reference: 'KT-2', title: input.title, parent_id: 'parent',
          project_ids: input.project_ids ?? [],
        });
        store.push(created);
        return detail(created);
      });

      render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      fireEvent.click(await findCanonicalTaskRow('Parent task'));
      expect(countOf('project:project-alpha')).toBe('1');
      const input = await screen.findByPlaceholderText('planning.addSubtask');
      fireEvent.change(input, { target: { value: 'Child task' } });
      fireEvent.keyDown(input, { key: 'Enter' });

      await waitFor(() => expect(totalCount()).toBe('2'));
      expect(countOf('project:project-alpha')).toBe('2');
      expect(listedIn('project:project-alpha')).toBe(2);
    });

    describe('a mutation that settles after the filters changed', () => {
      /** A server that filters by title, as the search does, over two fixed tasks. */
      function serveFiltered() {
        const store = [
          summary({ id: 'alpha', reference: 'KT-1', title: 'Alpha task' }),
          summary({ id: 'beta', reference: 'KT-2', title: 'Beta task' }),
        ];
        mocks.list.mockImplementation(async (params: { search?: string }) => listPage(
          store.filter(task => !params.search || task.title.toLowerCase().includes(params.search.toLowerCase())),
        ));
        mocks.get.mockImplementation(async id => detail(store.find(task => task.id === id)!));
        return store;
      }
      const rowTitles = () => [...document.querySelectorAll('[data-section-id="projects"] button.collection-shell-row-button')]
        .map(row => (row.textContent ?? '').match(/(Alpha|Beta|Gamma) task/)?.[0])
        .sort();
      async function searchFor(value: string) {
        fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value } });
        await waitFor(() => expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: value })));
        await waitFor(() => expect(rowTitles()).toEqual(['Beta task']));
      }

      it('keeps the new search when a detail save finishes after it', async () => {
        serveFiltered();
        let finishSave!: () => void;
        mocks.update.mockImplementation((id: string) => new Promise(resolve => {
          finishSave = () => resolve(detail(summary({ id, reference: 'KT-1', title: 'Alpha task' })));
        }));

        render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
        fireEvent.click(await findCanonicalTaskRow('Alpha task'));
        // Save sends what changed (KT-2330): an edit first.
        fireEvent.change(await screen.findByRole('textbox', { name: 'planning.field.title' }), { target: { value: 'Alpha task, renamed' } });
        fireEvent.click(screen.getByRole('button', { name: 'common.save' }));
        await waitFor(() => expect(mocks.update).toHaveBeenCalled());

        await searchFor('beta');
        const readsBefore = mocks.list.mock.calls.length;
        await act(async () => { finishSave(); });

        await waitFor(() => expect(mocks.list.mock.calls.length).toBeGreaterThan(readsBefore));
        expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'beta' }));
        expect(rowTitles()).toEqual(['Beta task']);
        expect(totalCount()).toBe('1');
      });

      it('keeps the new search when a quick creation finishes after it', async () => {
        const store = serveFiltered();
        let finishCreate!: () => void;
        mocks.create.mockImplementation((input: { title: string }) => new Promise(resolve => {
          finishCreate = () => {
            const created = summary({ id: 'gamma', reference: 'KT-3', title: input.title, status: 'idea' });
            store.push(created);
            resolve(detail(created));
          };
        }));

        render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
        await findCanonicalTaskRow('Alpha task');
        fireEvent.click(quickCreate());
        fireEvent.change(screen.getByRole('textbox', { name: 'planning.taskTitle' }), { target: { value: 'Gamma task' } });
        fireEvent.click(screen.getByRole('button', { name: 'planning.createAction' }));
        await waitFor(() => expect(mocks.create).toHaveBeenCalled());

        await searchFor('beta');
        const readsBefore = mocks.list.mock.calls.length;
        await act(async () => { finishCreate(); });

        await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
        await waitFor(() => expect(mocks.list.mock.calls.length).toBeGreaterThan(readsBefore));
        expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'beta' }));
        expect(rowTitles()).toEqual(['Beta task']);
        expect(totalCount()).toBe('1');
      });
    });

    it('counts a task a bulk archive took out of the backlog', async () => {
      serve([
        summary({ id: 'a-1', reference: 'KT-1', title: 'Keep me', project_ids: ['project-alpha'] }),
        summary({ id: 'a-2', reference: 'KT-2', title: 'Archive me', project_ids: ['project-alpha'] }),
      ]);

      render(<PlanningPage projects={projects} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      await findCanonicalTaskRow('Archive me');
      expect(countOf('project:project-alpha')).toBe('2');
      fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
      fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
      fireEvent.click(screen.getByRole('checkbox', { name: /Archive me.*collection\.selectItem/ }));
      fireEvent.click(screen.getByRole('button', { name: 'collection.archiveSelected' }));
      fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'planning.bulk.archiveAction:1' }));

      await waitFor(() => expect(countOf('project:project-alpha')).toBe('1'));
      expect(totalCount()).toBe('1');
      expect(listedIn('project:project-alpha')).toBe(1);
    });
  });

  it('opens task creation from the compact header action and removes the inline form', async () => {
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    await findCanonicalTaskRow('Upgrade PHP');
    expect(screen.queryByPlaceholderText('planning.newIdea')).toBeNull();

    const trigger = quickCreate();
    // KT-1897 — with no task open, the detail's create is the solid one, the + stays neutral.
    expect(trigger).toHaveAttribute('data-variant', 'neutral');
    expect(expectOnePrimary('planning.quickCreate').closest('.collection-shell-detail')).not.toBeNull();
    fireEvent.click(trigger);

    const dialog = screen.getByRole('dialog', { name: 'planning.createTitle' });
    expect(dialog).toHaveAttribute('aria-modal', 'true');
    // KT-1899 — the dialog is a screen of its own: Create is its one solid button.
    expectOnePrimary('planning.createAction', dialog);
    const input = screen.getByRole('textbox', { name: 'planning.taskTitle' });
    expect(input).toHaveFocus();
    fireEvent.change(input, { target: { value: 'New idea' } });
    fireEvent.change(screen.getByRole('combobox', { name: 'planning.priorityField' }), {
      target: { value: 'critical' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'planning.createAction' }));

    await waitFor(() => expect(mocks.create).toHaveBeenCalledWith({
      title: 'New idea',
      priority: 'critical',
      status: 'idea',
    }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(trigger).toHaveFocus();
  });

  // KT-2329 — like every collection, the planning opens the task it just created.
  it('opens the task it just created', async () => {
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    await findCanonicalTaskRow('Upgrade PHP');
    fireEvent.click(quickCreate());
    fireEvent.change(screen.getByRole('textbox', { name: 'planning.taskTitle' }), { target: { value: 'New idea' } });
    fireEvent.click(screen.getByRole('button', { name: 'planning.createAction' }));
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('task-new'));
    expect(screen.getByRole('complementary', { name: 'planning.taskActions' })).toBeInTheDocument();
  });

  it('closes task creation with Escape or the backdrop and restores header focus', async () => {
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    await findCanonicalTaskRow('Upgrade PHP');
    const trigger = quickCreate();

    fireEvent.click(trigger);
    const input = screen.getByRole('textbox', { name: 'planning.taskTitle' });
    fireEvent.change(input, { target: { value: 'A draft' } });
    fireEvent.keyDown(input, { key: 'Escape' });
    // KT-1909 — a typed title is asked about; keeping it keeps the dialog.
    fireEvent.click(screen.getByRole('button', { name: 'form.unsaved.keep' }));
    expect(input).toHaveValue('A draft');
    fireEvent.keyDown(input, { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: 'form.unsaved.discard' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(trigger).toHaveFocus();

    fireEvent.click(trigger);
    expect(screen.getByRole('textbox', { name: 'planning.taskTitle' })).toHaveValue('');
    const backdrop = screen.getByRole('dialog').parentElement;
    expect(backdrop).toHaveClass('planning-create-modal-backdrop');
    fireEvent.mouseDown(backdrop!);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(trigger).toHaveFocus();
    expect(mocks.create).not.toHaveBeenCalled();
  });

  it('keeps its filters and "favourites only" across a reload, sent to the server or applied here (KT-1894)', async () => {
    const page = () => <PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />;
    const first = render(page());
    await findCanonicalTaskRow('Upgrade PHP');
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    fireEvent.change(screen.getByRole('combobox', { name: 'planning.filter.status' }), { target: { value: 'todo' } });
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    await waitFor(() => expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ status: 'todo' })));
    first.unmount();

    mocks.list.mockClear();
    render(page());
    await waitFor(() => expect(mocks.list).toHaveBeenCalledWith(expect.objectContaining({ status: 'todo' })));
    const chips = screen.getByRole('group', { name: 'collection.activeFilters' });
    expect(within(chips).getByText('collection.favoritesOnly')).toBeInTheDocument();
    expect(within(chips).getByText('collection.filterChip:planning.filter.status/planning.status.todo')).toBeInTheDocument();
    // No task is a favourite: none is listed, and the empty state says a filter hides them.
    expect(screen.queryByText('Upgrade PHP')).toBeNull();
  });

  it('labels filter controls for assistive technology', async () => {
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    await findCanonicalTaskRow('Upgrade PHP');

    const search = screen.getByRole('searchbox', { name: 'planning.search' });
    fireEvent.keyDown(window, { key: '/' });
    expect(search).toHaveFocus();
    fireEvent.change(search, { target: { value: 'Upgrade' } });
    const searchHeader = search.closest<HTMLElement>('.collection-shell-header')!;
    fireEvent.click(within(searchHeader).getByRole('button', { name: 'ui.searchField.clear' }));
    expect(search).toHaveValue('');

    const filterButton = within(searchHeader).getByRole('button', { name: 'collection.filters' });
    expect(filterButton).toHaveClass('collection-shell-filter-action');
    expect(filterButton).toHaveAttribute('aria-expanded', 'false');
    expect(filterButton).not.toHaveAttribute('aria-controls');
    expect(screen.queryByRole('combobox', { name: 'planning.filter.status' })).toBeNull();

    fireEvent.click(filterButton);
    expect(filterButton).toHaveAttribute('aria-expanded', 'true');
    expect(filterButton).toHaveAttribute('aria-controls', screen.getByRole('dialog', { name: 'collection.filters' }).id);
    expect(screen.getByRole('combobox', { name: 'planning.filter.status' })).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'planning.filter.project' })).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'planning.filter.link' })).toBeInTheDocument();

    fireEvent.change(screen.getByRole('combobox', { name: 'planning.filter.status' }), { target: { value: 'todo' } });
    expect(filterButton).toHaveAttribute('data-active', 'true');
    expect(filterButton.querySelector('strong')).toBeNull();
    await waitFor(() => expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ status: 'todo' })));
    fireEvent.click(filterButton);
    expect(screen.queryByRole('combobox', { name: 'planning.filter.status' })).toBeNull();
  });

  it('opens the full detail only after a task is selected', async () => {
    const { container } = render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('task-1'));
    expect(await screen.findByText('Move the runtime forward.')).toBeInTheDocument();
    const panel = screen.getByRole('complementary', { name: 'planning.taskActions' });
    const header = panel.querySelector(':scope > .ui-detail-header');
    expect(header).toHaveClass('collection-detail-header');
    // KT-1898 — the task is the page h1, its reference copyable, its state a badge, no cross.
    expect(within(panel).getByRole('heading', { level: 1, name: 'Upgrade PHP' })).toBeInTheDocument();
    expect(header!.querySelector('.ui-header-meta .copy-id-pill')).toHaveTextContent('KT-1');
    expect(header!.querySelector('.ui-header-status')).toHaveTextContent('planning.status.');
    expect(within(panel).queryByRole('button', { name: 'common.close' })).toBeNull();
    expect(panel.querySelector('.planning-detail-form')).not.toBeNull();
    expect(container.querySelector('.collection-shell-detail > .planning-detail')).toBe(panel);
  });

  it('renders the description as Markdown and saves a raw edit as the one field it changed', async () => {
    const task = detail();
    task.description = '# Runtime\n\n| Step | State |\n| --- | --- |\n| PHP | todo |';
    mocks.get.mockResolvedValue(task);
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    const panel = await screen.findByRole('complementary', { name: 'planning.taskActions' });
    expect(await within(panel).findByRole('heading', { level: 1, name: 'Runtime' })).toBeInTheDocument();
    expect(panel.querySelector('.task-description-rendered table')).not.toBeNull();
    expect(within(panel).queryByDisplayValue(/# Runtime/)).toBeNull();

    fireEvent.click(within(panel).getByRole('switch', { name: 'planning.descriptionRawHint' }));
    fireEvent.change(within(panel).getByRole('textbox', { name: 'planning.description' }), {
      target: { value: '## New plan' },
    });
    // Back to the rendered view: the unsaved edit must survive the switch.
    fireEvent.click(within(panel).getByRole('switch'));
    expect(within(panel).getByRole('heading', { level: 2, name: 'New plan' })).toBeInTheDocument();
    fireEvent.click(within(panel).getByText('common.save'));

    await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { description: '## New plan' }));
  });

  it('opens a task row in a new tab on a Ctrl-click, without selecting it', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/planning/task-1`, '_blank', 'noopener,noreferrer');
    expect(mocks.get).not.toHaveBeenCalled();
    expect(screen.queryByRole('complementary', { name: 'planning.taskActions' })).toBeNull();
    open.mockRestore();
  });

  it('opens a linked discussion of a task in a new tab on a Ctrl-click, without navigating in the app', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    mocks.get.mockResolvedValue(detail(summary({ discussion_ids: ['disc-7'] })));
    const onNavigateDiscussion = vi.fn();
    render(
      <PlanningPage
        initialSelectedTaskId="task-1"
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
      />,
    );
    const link = await screen.findByRole('button', { name: 'disc-7' });
    fireEvent.click(link, { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/discussions/disc-7`, '_blank', 'noopener,noreferrer');
    expect(onNavigateDiscussion).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('shows the ticket of a task, and says when its creation or its owner is not confirmed', async () => {
    const show = async (ticket: PlanningTaskDetail['ticket']) => {
      mocks.get.mockResolvedValue({ ...detail(summary()), ticket });
      const view = render(
        <PlanningPage initialSelectedTaskId="task-1" projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />,
      );
      const section = (await screen.findByText('planning.ticket')).closest('section') as HTMLElement;
      const text = section.textContent;
      const link = section.querySelector('a')?.getAttribute('href') ?? null;
      view.unmount();
      return { text, link };
    };
    const base = { kind: 'github', key: null, url: null, error: null };
    const linked = { ...base, state: 'linked', key: '#7', url: 'https://forge.example/7' };
    expect(await show(linked)).toEqual({ text: 'planning.ticket#7', link: 'https://forge.example/7' });
    expect((await show({ ...linked, error: 'offline' })).text).toContain('planning.ticket.unconfirmed');
    expect(await show({ ...base, state: 'uncertain', error: 'timeout' }))
      .toEqual({ text: 'planning.ticketplanning.ticket.uncertainplanning.ticket.detailstimeout', link: null });
    expect((await show({ ...base, state: 'failed' })).text).toContain('planning.ticket.failed');
  });

  it('opens the parent, a subtask, a blocker and a workspace of a task in a new tab on a Ctrl-click, without moving in the app', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const child = detail(summary({
      parent_id: 'task-parent',
      parent_reference: 'KT-0',
      parent_title: 'Platform upgrade',
    }));
    child.subtasks = [summary({ id: 'task-sub', reference: 'KT-5', title: 'Bump composer' })];
    child.blockers = [summary({ id: 'task-blocker', reference: 'KT-9', title: 'Dependency' })];
    child.workspaces = [{
      id: 'workspace-3',
      disc_id: 'disc-3',
      branch: 'feature/kt-141',
      state: 'attached',
      ownership: 'external',
      session_agent_type: 'Codex',
    }];
    mocks.get.mockResolvedValue(child);
    const onNavigateDiscussion = vi.fn();
    const { container } = render(
      <PlanningPage
        initialSelectedTaskId="task-1"
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
      />,
    );
    const workspace = (await screen.findByText('feature/kt-141')).closest('button') as HTMLElement;
    const loads = mocks.get.mock.calls.length;

    fireEvent.click(container.querySelector('.planning-parent-link') as HTMLElement, { ctrlKey: true });
    fireEvent.click(screen.getByText('Bump composer').closest('button') as HTMLElement, { ctrlKey: true });
    fireEvent.click(container.querySelector('.planning-blocker-row button') as HTMLElement, { ctrlKey: true });
    fireEvent.click(workspace, { ctrlKey: true });

    expect(open.mock.calls).toEqual([
      [`${window.location.origin}/planning/task-parent`, '_blank', 'noopener,noreferrer'],
      [`${window.location.origin}/planning/task-sub`, '_blank', 'noopener,noreferrer'],
      [`${window.location.origin}/planning/task-blocker`, '_blank', 'noopener,noreferrer'],
      [`${window.location.origin}/discussions/disc-3`, '_blank', 'noopener,noreferrer'],
    ]);
    expect(mocks.get).toHaveBeenCalledTimes(loads);
    expect(onNavigateDiscussion).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('opens a directly linked task detail on mount', async () => {
    render(
      <PlanningPage
        initialSelectedTaskId="task-1"
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );

    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('task-1'));
    expect(await screen.findByText('Move the runtime forward.')).toBeInTheDocument();
  });

  it('keeps a valid initial selection that is outside the first loaded task page', async () => {
    const outsideFirstPage = summary({
      id: 'task-outside-first-page',
      reference: 'KT-101',
      title: 'Outside first page',
    });
    mocks.list.mockResolvedValueOnce(listPage([summary()]));
    mocks.get.mockResolvedValueOnce(detail(outsideFirstPage));
    render(
      <PlanningPage
        initialSelectedTaskId={outsideFirstPage.id}
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    await findCanonicalTaskRow('Upgrade PHP');
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith(outsideFirstPage.id));
    expect(await screen.findByText('Move the runtime forward.')).toBeInTheDocument();
    expect(screen.getByRole('complementary', { name: 'planning.taskActions' })).toBeInTheDocument();
  });

  it('reports every selection to the owner of the address, and follows what it is given', async () => {
    const onSelectedTaskChange = vi.fn();
    const view = render(
      <PlanningPage
        selectedTaskId={null}
        onSelectedTaskChange={onSelectedTaskChange}
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    const row = await findCanonicalTaskRow('Upgrade PHP');

    fireEvent.click(row);

    // Controlled: the page asks, and shows nothing until it is given the task.
    expect(onSelectedTaskChange).toHaveBeenCalledWith('task-1');
    expect(screen.getByText('planning.selectHint')).toBeInTheDocument();
    expect(mocks.get).not.toHaveBeenCalled();

    view.rerender(
      <PlanningPage
        selectedTaskId="task-1"
        onSelectedTaskChange={onSelectedTaskChange}
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('task-1'));
    expect(await screen.findByText('Move the runtime forward.')).toBeInTheDocument();

    // KT-1898 — no cross on a centre detail: Escape leaves it.
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(onSelectedTaskChange).toHaveBeenLastCalledWith(null);
  });

  // KT-1900 — the task's activity left the form for the shared side panel.
  it('opens the side panel from Details on the activity, which the centre no longer shows', async () => {
    const task = detail(summary());
    task.events = [
      { id: 'ev-1', action: 'status', actor_kind: 'agent', actor_id: 'claude', actor_session_id: null, changes: null, source_message_id: null, created_at: '2026-07-26T00:00:00Z' },
      { id: 'ev-2', action: 'created', actor_kind: 'human', actor_id: null, actor_session_id: null, changes: null, source_message_id: null, created_at: '2026-07-25T00:00:00Z' },
    ];
    mocks.get.mockResolvedValue(task);
    const onSelectedTaskChange = vi.fn();
    render(
      <PlanningPage
        selectedTaskId="task-1"
        onSelectedTaskChange={onSelectedTaskChange}
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    const details = await screen.findByTestId('task-details-btn');
    expect(screen.queryByText('planning.event.status')).toBeNull();
    expect(details).toHaveAttribute('aria-controls', 'detail-panel-task');

    fireEvent.click(details);
    const panel = screen.getByTestId('detail-panel-task');
    expect(details).toHaveAttribute('aria-expanded', 'true');
    expect(panel).toHaveAttribute('id', 'detail-panel-task');
    expect(within(panel).getByRole('heading', { level: 2, name: 'Upgrade PHP' })).toBeInTheDocument();
    const rows = within(within(panel).getByTestId('task-activity')).getAllByRole('listitem');
    expect(rows.map(row => row.querySelector('.planning-detail-event-label')?.textContent))
      .toEqual(['planning.event.status', 'planning.event.created']);
    expect(rows[0].querySelector('.planning-detail-event-meta')).toHaveTextContent(/^claude · /);
    // One panel: no rail, its name is the header's.
    expect(within(panel).queryByRole('tablist')).toBeNull();
    expect(panel.querySelector('.side-panel-shell-view')).toHaveTextContent('planning.activity');

    // Escape closes the panel first, then leaves the task.
    fireEvent.keyDown(within(panel).getByTestId('task-activity'), { key: 'Escape' });
    expect(screen.queryByTestId('detail-panel-task')).toBeNull();
    expect(details).toHaveFocus();
    expect(onSelectedTaskChange).not.toHaveBeenCalledWith(null);
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(onSelectedTaskChange).toHaveBeenLastCalledWith(null);
  });

  it('names each activity event in words: a known action, an imported one, and one it does not know', async () => {
    const task = detail(summary());
    const event = (id: string, action: string) => ({
      id, action, actor_kind: 'human' as const, actor_id: null, actor_session_id: null, changes: null, source_message_id: null, created_at: '2026-07-25T00:00:00Z',
    });
    task.events = [
      event('ev-1', 'discussion_linked'),
      event('ev-2', 'imported_source:updated'),
      event('ev-3', 'archived_by_sweep'),
    ];
    mocks.get.mockResolvedValue(task);
    render(
      <PlanningPage
        selectedTaskId="task-1"
        onSelectedTaskChange={vi.fn()}
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    fireEvent.click(await screen.findByTestId('task-details-btn'));
    const labels = [...screen.getByTestId('task-activity').querySelectorAll('.planning-detail-event-label')].map(el => el.textContent);
    expect(labels).toEqual(['planning.event.discussion_linked', 'planning.event.imported:planning.event.updated', 'Archived by sweep']);
  });

  it('shows the task the address names, never the previous one while it loads', async () => {
    const first = detail(summary());
    const second = detail(summary({ id: 'task-2', reference: 'KT-2', title: 'Second' }));
    second.description = 'The second description.';
    let releaseSecond!: () => void;
    mocks.get.mockImplementation((id: string) => id === 'task-1'
      ? Promise.resolve(first)
      : new Promise(resolve => { releaseSecond = () => resolve(second); }));
    const props = { onSelectedTaskChange: vi.fn(), projects: [], discussions: [], toast: vi.fn(), onNavigateDiscussion: vi.fn() };
    const view = render(<PlanningPage selectedTaskId="task-1" {...props} />);
    expect(await screen.findByText('Move the runtime forward.')).toBeInTheDocument();

    // Back, a link: the address changes without a click in the page.
    view.rerender(<PlanningPage selectedTaskId="task-2" {...props} />);

    expect(screen.queryByText('Move the runtime forward.')).toBeNull();
    expect(screen.getByRole('complementary', { name: 'planning.taskActions' }).querySelector('.planning-state')).not.toBeNull();
    await act(async () => { releaseSecond(); });
    expect(await screen.findByText('The second description.')).toBeInTheDocument();
    expect(props.onSelectedTaskChange).not.toHaveBeenCalled();
  });

  it('clears a directly linked selection when its detail cannot be loaded', async () => {
    const toast = vi.fn();
    mocks.get.mockRejectedValueOnce(new Error('Task no longer exists'));
    render(
      <PlanningPage
        initialSelectedTaskId="missing-task"
        projects={[]}
        discussions={[]}
        toast={toast}
        onNavigateDiscussion={vi.fn()}
      />,
    );

    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('missing-task'));
    expect(await screen.findByText('planning.selectHint')).toBeInTheDocument();
    expect(screen.queryByRole('complementary', { name: 'planning.taskActions' })).toBeNull();
    expect(toast).toHaveBeenCalled();
  });

  it('opens a linked discussion with the exact workspace selected for its Git panel', async () => {
    const linked = detail();
    linked.workspaces = [{
      id: 'workspace-2',
      disc_id: 'disc-2',
      branch: 'feature/kt-140',
      state: 'attached',
      ownership: 'external',
      session_agent_type: 'Codex',
    }];
    mocks.get.mockResolvedValue(linked);
    const onNavigateDiscussion = vi.fn();
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
      />,
    );

    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    fireEvent.click(await screen.findByText('feature/kt-140'));

    expect(onNavigateDiscussion).toHaveBeenCalledWith('disc-2', { gitWorkspaceId: 'workspace-2' });
    expect(sessionStorage.getItem('kronn:discussion-workspace-target')).toBeNull();
  });

  // KT-1683 — the task view links to the card of its live execution.
  it('opens the execution card of a task that runs, in the room that runs it', async () => {
    mocks.get.mockResolvedValue(detail());
    launchMocks.discussionLinks.mockResolvedValueOnce([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: detail().id, task_reference: 'KT-140', task_title: 'Upgrade PHP',
      parent_discussion_id: 'room-1', sub_discussion_id: 'child-1', status: 'AwaitingReview',
    }]);
    const onNavigateDiscussion = vi.fn();
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={onNavigateDiscussion} />);

    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    fireEvent.click(await screen.findByTestId('planning-live-execution'));

    expect(onNavigateDiscussion).toHaveBeenCalledWith('room-1', { planTaskId: detail().id });
  });

  it('creates a subtask from the detail panel with inherited priority and project links', async () => {
    const parent = detail({
      ...summary(),
      project_ids: ['project-1'],
    });
    mocks.get.mockResolvedValue(parent);
    mocks.create.mockResolvedValue(detail(summary({
      id: 'child-1',
      reference: 'KT-2',
      parent_id: 'task-1',
      parent_reference: 'KT-1',
      parent_title: 'Upgrade PHP',
      title: 'Update CI image',
    })));
    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );
    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    const input = await screen.findByPlaceholderText('planning.addSubtask');
    fireEvent.change(input, { target: { value: 'Update CI image' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(mocks.create).toHaveBeenCalledWith({
      title: 'Update CI image',
      status: 'todo',
      priority: 'high',
      parent_id: 'task-1',
      project_ids: ['project-1'],
    }));
  });

  it('offers to unblock a task when every blocker is done or archived', async () => {
    const blocked = detail(summary({ status: 'blocked', blocker_count: 0 }));
    blocked.blocked_reason = 'Waiting for the old migration.';
    blocked.blockers = [
      summary({
        id: 'blocker-archived',
        reference: 'KT-9',
        title: 'Legacy migration',
        status: 'archived',
      }),
    ];
    mocks.get.mockResolvedValue(blocked);

    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );

    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    fireEvent.click(await screen.findByText('planning.unblock'));

    await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', {
      status: 'todo',
      blocked_reason: null,
    }));
  });

  it('removes one blocker without changing the task status', async () => {
    const blocked = detail(summary({ status: 'blocked', blocker_count: 1 }));
    blocked.blockers = [summary({
      id: 'blocker-9',
      reference: 'KT-9',
      title: 'Dependency',
      status: 'todo',
    })];
    mocks.get.mockResolvedValue(blocked);
    mocks.removeBlocker.mockResolvedValue(detail(summary({
      status: 'blocked',
      blocker_count: 0,
    })));

    render(
      <PlanningPage
        projects={[]}
        discussions={[]}
        toast={vi.fn()}
        onNavigateDiscussion={vi.fn()}
      />,
    );

    fireEvent.click(await findCanonicalTaskRow('Upgrade PHP'));
    fireEvent.click(await screen.findByRole('button', {
      name: 'planning.removeBlocker:KT-9',
    }));

    await waitFor(() => expect(mocks.removeBlocker).toHaveBeenCalledWith(
      'task-1',
      'blocker-9',
    ));
    expect(mocks.update).not.toHaveBeenCalled();
  });

  // KT-1148 — the first load does not wait out the filter debounce, and the
  // sidebar shows the shared loader rather than an empty backlog meanwhile.
  it('starts the first load at once and shows the loader until it answers', async () => {
    let answer: (value: PlanningTaskListResponse) => void = () => {};
    mocks.list.mockReturnValueOnce(new Promise(resolve => { answer = resolve; }));
    render(
      <PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />,
    );
    expect(mocks.list).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('status')).toHaveTextContent('common.loading');
    expect(screen.queryByText('planning.empty.title')).toBeNull();

    answer(listPage([]));
    expect(await screen.findByText('planning.empty.title')).toBeInTheDocument();
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('drops the loader when the first load fails', async () => {
    const toast = vi.fn();
    mocks.list.mockRejectedValueOnce(new Error('down'));
    render(<PlanningPage projects={[]} discussions={[]} toast={toast} onNavigateDiscussion={vi.fn()} />);
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.any(String), 'error'));
    // KT-1897 — a failed load is never read as an empty backlog.
    expect(screen.queryByRole('status')).toBeNull();
    expect(screen.queryByText('planning.empty.title')).toBeNull();
    expect(screen.queryByText('planning.emptyBacklogFiltered')).toBeNull();
  });

  it('still debounces the loads that follow a filter change', async () => {
    render(<PlanningPage projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
    expect(await findCanonicalTaskRow('Upgrade PHP')).toBeInTheDocument();
    expect(mocks.list).toHaveBeenCalledTimes(1);
    vi.useFakeTimers();
    try {
      fireEvent.change(screen.getByRole('searchbox', { name: 'planning.search' }), { target: { value: 'php' } });
      expect(mocks.list).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(200);
      expect(mocks.list).toHaveBeenCalledTimes(2);
      expect(mocks.list).toHaveBeenLastCalledWith(expect.objectContaining({ search: 'php' }));
    } finally {
      vi.useRealTimers();
    }
  });

  describe('the task header: its status step and "Hand to an agent" (KT-1901)', () => {
    async function openTask(task: PlanningTaskDetail, discussions: Discussion[] = [], toast = vi.fn()) {
      mocks.get.mockResolvedValue(task);
      render(<PlanningPage initialSelectedTaskId="task-1" projects={[]} discussions={discussions} toast={toast} onNavigateDiscussion={vi.fn()} />);
      await screen.findByRole('heading', { level: 1, name: task.title });
      const panel = screen.getByRole('complementary', { name: 'planning.taskActions' });
      return { panel, actions: panel.querySelector<HTMLElement>('.ui-header-actions')! };
    }
    const discussion = (id: string, title: string) => ({ id, title, project_id: 'project-1', agent: 'ClaudeCode' }) as Discussion;

    it.each(['idea', 'todo'] as const)('starts a task in "%s": Start is the one primary, and Save never sends the old status back', async status => {
      const { panel, actions } = await openTask(detail(summary({ status })));
      const start = within(actions).getByRole('button', { name: 'planning.action.start' });
      expect(start).toHaveAttribute('data-variant', 'primary');
      expect(panel.querySelectorAll('[data-variant="primary"]')).toHaveLength(1);
      expect(within(panel).getByRole('button', { name: 'common.save' })).toHaveAttribute('data-variant', 'neutral');

      fireEvent.click(start);
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'in_progress' }));
      // The status changed: the header moves on to Finish, the form follows.
      expect(await within(actions).findByRole('button', { name: 'planning.action.finish' })).toBeInTheDocument();
      expect(within(panel).getByRole('combobox', { name: 'planning.field.status' })).toHaveValue('in_progress');
      // Nothing left to save; an edit then sends itself alone, never a status.
      expect(within(panel).getByRole('button', { name: 'common.save' })).toBeDisabled();
      fireEvent.change(within(panel).getByRole('combobox', { name: 'planning.field.priority' }), { target: { value: 'low' } });
      fireEvent.click(within(panel).getByRole('button', { name: 'common.save' }));
      await waitFor(() => expect(mocks.update).toHaveBeenLastCalledWith('task-1', { priority: 'low' }));
    });

    it('finishes a task in progress', async () => {
      const { actions } = await openTask(detail(summary({ status: 'in_progress' })));
      const finish = within(actions).getByRole('button', { name: 'planning.action.finish' });
      expect(finish).toHaveAttribute('data-variant', 'primary');
      fireEvent.click(finish);
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'done' }));
    });

    it('reopens a done task, as a secondary action, and offers no hand-over', async () => {
      const { panel, actions } = await openTask(detail(summary({ status: 'done', discussion_ids: ['disc-7'] })));
      expect(panel.querySelector('.ui-header-actions [data-variant="primary"]')).toBeNull();
      expect(within(actions).queryByRole('button', { name: 'planning.handToAgent' })).toBeNull();
      const reopen = within(actions).getByRole('button', { name: 'planning.action.reopen' });
      expect(reopen).toHaveAttribute('data-variant', 'neutral');
      fireEvent.click(reopen);
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'todo' }));
    });

    it('unblocks a blocked task and restores an archived one, both secondary', async () => {
      const blocked = detail(summary({ status: 'blocked' }));
      blocked.blocked_reason = 'Waiting for the vendor.';
      const first = await openTask(blocked);
      expect(first.panel.querySelector('.ui-header-actions [data-variant="primary"]')).toBeNull();
      fireEvent.click(within(first.actions).getByRole('button', { name: 'planning.unblock' }));
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'todo', blocked_reason: null }));
      cleanup();

      // An archive that recorded no previous status (older than KT-2243) restores to Todo.
      const second = await openTask(detail(summary({ status: 'archived' })));
      const restore = within(second.actions).getByRole('button', { name: 'planning.action.restore' });
      expect(restore).toHaveAttribute('data-variant', 'neutral');
      fireEvent.click(restore);
      await waitFor(() => expect(mocks.update).toHaveBeenLastCalledWith('task-1', { status: 'todo' }));
    });

    // KT-2243 — a task is removed by archiving it, from the header's « … » menu.
    const archivedEvent = (id: string, changes: { [key: string]: JsonValue }, created_at: string): PlanningTaskEvent => ({
      id, action: 'updated', actor_kind: 'human' as const, actor_id: null, actor_session_id: null,
      changes, source_message_id: null, created_at,
    });

    it('restores an archived task to the status it had before its latest archive', async () => {
      const task = detail(summary({ status: 'archived' }));
      // Newest first: the latest archive left "blocked", an older one "done".
      task.events = [
        archivedEvent('ev-3', { status: 'archived', previous_status: 'blocked' }, '2026-12-05T10:00:00Z'),
        archivedEvent('ev-2', { status: 'blocked' }, '2026-12-04T10:00:00Z'),
        archivedEvent('ev-1', { status: 'archived', previous_status: 'done' }, '2026-12-03T10:00:00Z'),
      ];
      const { actions } = await openTask(task);
      // Nothing left to archive: the status step restores it, no « … » menu.
      expect(screen.queryByTestId('planning-detail-menu-btn')).toBeNull();
      fireEvent.click(within(actions).getByRole('button', { name: 'planning.action.restore' }));
      await waitFor(() => expect(mocks.update).toHaveBeenLastCalledWith('task-1', { status: 'blocked' }));
    });

    it('ends the header\'s « … » menu with Archive, which asks first and says the task can be restored', async () => {
      const toast = vi.fn();
      mocks.get.mockResolvedValue(detail(summary({ status: 'in_progress' })));
      render(<PlanningPage initialSelectedTaskId="task-1" projects={[]} discussions={[]} toast={toast} onNavigateDiscussion={vi.fn()} />);
      const heading = await screen.findByRole('heading', { level: 1, name: 'Upgrade PHP' });
      fireEvent.click(screen.getByTestId('planning-detail-menu-btn'));
      const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
      expect(items.at(-1)).toHaveTextContent('planning.archive');
      fireEvent.click(items.at(-1)!);

      const dialog = await screen.findByRole('alertdialog', { name: 'planning.bulk.archiveTitle:1' });
      expect(dialog).toHaveAccessibleDescription('collection.confirm.itemName:Upgrade PHP planning.archiveConfirm.message');
      // Cancel archives nothing.
      fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
      expect(mocks.update).not.toHaveBeenCalled();

      fireEvent.click(screen.getByTestId('planning-detail-menu-btn'));
      fireEvent.click(within(screen.getByRole('menu')).getByRole('menuitem', { name: 'planning.archive' }));
      fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'planning.bulk.archiveAction:1' }));
      // The existing status write, through the existing update route.
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'archived' }));
      expect(mocks.update).toHaveBeenCalledTimes(1);
      await waitFor(() => expect(toast).toHaveBeenCalledWith('collection.archiveSuccess:1', 'success'));
      // The archived task leaves the detail, as from a row.
      await waitFor(() => expect(heading).not.toBeInTheDocument());
    });

    it('does not archive a task whose execution runs, and the dialog says why', async () => {
      mocks.get.mockResolvedValue(detail(summary({
        status: 'in_progress',
        assignees: [{
          kind: 'cli', agent_type: 'ClaudeCode', source: 'execution',
          execution_id: 'exec-1', execution_status: 'Working',
        }],
      })));
      render(<PlanningPage initialSelectedTaskId="task-1" projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      await screen.findByRole('heading', { level: 1, name: 'Upgrade PHP' });
      fireEvent.click(screen.getByTestId('planning-detail-menu-btn'));
      fireEvent.click(within(screen.getByRole('menu')).getByRole('menuitem', { name: 'planning.archive' }));

      const dialog = await screen.findByRole('alertdialog', { name: 'planning.archiveBlocked.title:KT-1' });
      expect(dialog).toHaveAccessibleDescription('planning.archiveBlocked.message');
      // No way to archive from here: only Close.
      expect(within(dialog).queryByRole('button', { name: /archiveAction/ })).toBeNull();
      fireEvent.click(within(dialog).getByRole('button', { name: 'common.close' }));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
      expect(mocks.update).not.toHaveBeenCalled();
    });

    it('says why when the backend refuses to archive a running task', async () => {
      const toast = vi.fn();
      mocks.update.mockRejectedValueOnce(new Error('KT-1 cannot be archived while its execution exec-9 is running (Pending): cancel the execution or let it finish first'));
      render(<PlanningPage initialSelectedTaskId="task-1" projects={[]} discussions={[]} toast={toast} onNavigateDiscussion={vi.fn()} />);
      await screen.findByRole('heading', { level: 1, name: 'Upgrade PHP' });
      fireEvent.click(screen.getByTestId('planning-detail-menu-btn'));
      fireEvent.click(within(screen.getByRole('menu')).getByRole('menuitem', { name: 'planning.archive' }));
      fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'planning.bulk.archiveAction:1' }));
      await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('cannot be archived while its execution exec-9 is running'), 'error'));
      expect(screen.getByRole('heading', { level: 1, name: 'Upgrade PHP' })).toBeInTheDocument();
    });

    it('hands the task to an agent through its linked discussion, in the plan panel\'s launch dialog', async () => {
      const { actions } = await openTask(
        detail(summary({ discussion_ids: ['disc-7'] })),
        [discussion('disc-7', 'Runtime upgrade')],
      );
      fireEvent.click(within(actions).getByRole('button', { name: 'planning.handToAgent' }));
      const dialog = await screen.findByRole('dialog', { name: 'orch.config.title' });
      expect(dialog).toHaveTextContent('KT-1');
      expect(launchMocks.discussionCampaigns).toHaveBeenCalledWith('disc-7');
      expect(launchMocks.workspaces).toHaveBeenCalledWith('disc-7');
    });

    it('refuses with where to open the project when the room holds no code grant on the task\'s (KT-2354)', async () => {
      launchMocks.discussionCampaigns.mockResolvedValue({
        campaigns: [],
        tasks: [{ task_id: 'task-1', project_id: 'project-2', project_name: 'docs-sdk', runs_workers: false }],
        project_names: {},
      });
      const toast = vi.fn();
      const { actions } = await openTask(
        detail(summary({ discussion_ids: ['disc-7'] })),
        [discussion('disc-7', 'Runtime upgrade')],
        toast,
      );
      fireEvent.click(within(actions).getByRole('button', { name: 'planning.handToAgent' }));
      await waitFor(() => expect(toast).toHaveBeenCalledWith('orch.launch.noCodeGrant:docs-sdk', 'error'));
      expect(screen.queryByRole('dialog', { name: 'orch.config.title' })).toBeNull();
    });

    it('asks which discussion when several are linked, listed by title', async () => {
      const { actions } = await openTask(
        detail(summary({ discussion_ids: ['disc-7', 'disc-8'] })),
        [discussion('disc-7', 'Runtime upgrade'), discussion('disc-8', 'Security review')],
      );
      fireEvent.click(within(actions).getByRole('button', { name: 'planning.handToAgent' }));
      const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
      expect(items.map(item => item.textContent)).toEqual(['Runtime upgrade', 'Security review']);
      fireEvent.click(items[1]);
      expect(await screen.findByRole('dialog', { name: 'orch.config.title' })).toBeInTheDocument();
      expect(launchMocks.discussionCampaigns).toHaveBeenCalledWith('disc-8');
    });

    it('without a linked discussion, says why it cannot hand over and leads to the link control', async () => {
      const { panel, actions } = await openTask(detail());
      const hand = within(actions).getByRole('button', { name: 'planning.handToAgent' });
      expect(hand).toHaveAttribute('aria-disabled', 'true');
      expect(hand).not.toBeDisabled();
      expect(hand).toHaveAccessibleDescription('planning.handToAgentNeedsDiscussion');
      fireEvent.click(hand);
      expect(launchMocks.discussionCampaigns).not.toHaveBeenCalled();
      expect(screen.queryByRole('dialog')).toBeNull();

      const header = panel.querySelector<HTMLElement>('.ui-detail-header')!;
      fireEvent.click(within(header).getByRole('button', { name: 'planning.linkDiscussion' }));
      expect(within(panel).getByRole('combobox', { name: 'planning.linkDiscussion' })).toHaveFocus();
    });
  });

  // KT-1893 — inventory of what a Tasks row and its list offered before the
  // shell drew them, and where each one is now. A feature that disappears fails here.
  //
  //   row "…" menu   copy ID, archive (not on an archived task)
  //   row star       add to / remove from favourites
  //   row status     the task status; "awaiting merge" with the branch in the hint (KT-1519)
  //   row meta       reference · parent task · done/total subtasks (· project, in a shortcut section)
  //   sections       Favourites, Recent (10, from 20 tasks), Projects → General + one per project, backend counts
  //   list bar       task count, ? help, "+" quick create, "…" select several, filter → panel
  //   truncation     "first N of M" notice, now above the footer → 'says so when the page ceiling…'
  describe('the task detail (KT-2330)', () => {
    async function openTask(task: PlanningTaskDetail) {
      mocks.get.mockResolvedValue(task);
      render(<PlanningPage initialSelectedTaskId="task-1" projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      await screen.findByRole('heading', { level: 1, name: task.title });
      return screen.getByRole('complementary', { name: 'planning.taskActions' });
    }

    it('names every field, gives a new criterion a placeholder and puts the discussion link under its heading', async () => {
      const panel = await openTask(detail());
      expect(within(panel).getByRole('textbox', { name: 'planning.field.title' })).toHaveValue('Upgrade PHP');
      expect(within(panel).getByRole('combobox', { name: 'planning.field.status' })).toHaveValue('todo');
      expect(within(panel).getByRole('combobox', { name: 'planning.field.priority' })).toHaveValue('high');
      expect(within(panel).getByRole('combobox', { name: 'planning.addProject' })).toBeInTheDocument();
      expect(within(panel).getByRole('textbox', { name: 'planning.blockerReference' })).toBeInTheDocument();
      expect(within(panel).getByRole('button', { name: 'planning.addBlocker' })).toBeDisabled();

      fireEvent.click(within(panel).getByRole('button', { name: 'planning.addDod' }));
      expect(within(panel).getByRole('textbox', { name: 'planning.dodCriterion:1' })).toHaveAttribute('placeholder', 'planning.dodPlaceholder');

      const section = within(panel).getByRole('combobox', { name: 'planning.linkDiscussion' }).closest('section')!;
      expect(within(section).getByRole('heading', { level: 3, name: 'planning.linkedDiscussions' })).toBeInTheDocument();
      // « Ma Todo » lists the tasks tagged « todo »: the tag field says so.
      expect(within(panel).getByRole('textbox', { name: 'planning.tags' })).toHaveAccessibleDescription('planning.tagsTodoHint');
    });

    it('asks before starting a task that still waits on another, and names only its open blockers', async () => {
      const task = detail(summary({ blocker_count: 2 }));
      task.blockers = [
        summary({ id: 'blocker-3', reference: 'KT-3', title: 'Fix the page', status: 'idea' }),
        summary({ id: 'blocker-4', reference: 'KT-4', title: 'Write the guide', status: 'done' }),
      ];
      const panel = await openTask(task);
      const start = within(panel).getByRole('button', { name: 'planning.action.start' });

      fireEvent.click(start);
      const dialog = await screen.findByRole('alertdialog');
      expect(dialog).toHaveTextContent('planning.startBlocked.title:KT-1');
      expect(dialog).toHaveTextContent('planning.startBlocked.message:planning.startBlocked.blocker:KT-3/planning.status.idea');
      expect(dialog).not.toHaveTextContent('KT-4');
      await dismissConfirm();
      expect(mocks.update).not.toHaveBeenCalled();

      fireEvent.click(start);
      // The start resumes after the answer: inside act, so its state updates are awaited.
      await act(async () => { await acceptConfirm('planning.startBlocked.action:KT-1'); });
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'in_progress' }));
      expect(await within(panel).findByRole('button', { name: 'planning.action.finish' })).toBeInTheDocument();
    });

    it('asks the same when the form saves it in progress, and starts at once once every blocker is closed', async () => {
      const task = detail(summary({ blocker_count: 1 }));
      task.blockers = [summary({ id: 'blocker-3', reference: 'KT-3', title: 'Fix the page', status: 'in_progress' })];
      const panel = await openTask(task);
      fireEvent.change(within(panel).getByRole('combobox', { name: 'planning.field.status' }), { target: { value: 'in_progress' } });
      fireEvent.click(within(panel).getByRole('button', { name: 'common.save' }));
      expect(await screen.findByRole('alertdialog')).toHaveTextContent('planning.startBlocked.blocker:KT-3/planning.status.in_progress');
      await dismissConfirm();
      expect(mocks.update).not.toHaveBeenCalled();
      cleanup();

      const unblocked = detail(summary({ blocker_count: 1 }));
      unblocked.blockers = [summary({ id: 'blocker-4', reference: 'KT-4', title: 'Write the guide', status: 'archived' })];
      const second = await openTask(unblocked);
      fireEvent.click(within(second).getByRole('button', { name: 'planning.action.start' }));
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { status: 'in_progress' }));
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });

    it('saves a criterion ticked before it was ever saved with the form, then ticks it by its id', async () => {
      const stored = (completed: boolean) => {
        const task = detail();
        task.definition_of_done = [{ id: 'dod-new', sentence: 'The demo runs', completed, position: 0, verification: 'worker' }];
        return task;
      };
      mocks.update.mockResolvedValueOnce(stored(true));
      mocks.updateDod.mockResolvedValueOnce(stored(false));
      const panel = await openTask(detail());
      fireEvent.click(within(panel).getByRole('button', { name: 'planning.addDod' }));
      fireEvent.change(within(panel).getByRole('textbox', { name: 'planning.dodCriterion:1' }), { target: { value: 'The demo runs ' } });

      // Unsaved, it is ticked in the form: Save then writes it once.
      fireEvent.click(within(panel).getByRole('button', { name: 'planning.checkDod:The demo runs' }));
      expect(mocks.update).not.toHaveBeenCalled();
      fireEvent.click(within(panel).getByRole('button', { name: 'common.save' }));
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', {
        definition_of_done: [{ id: '', sentence: 'The demo runs', completed: true, verification: 'worker' }],
      }));

      // Saved, it has the server's id: nothing is left to save, and a tick goes to that criterion.
      await waitFor(() => expect(within(panel).getByRole('button', { name: 'common.save' })).toBeDisabled());
      fireEvent.click(within(panel).getByRole('button', { name: 'planning.uncheckDod:The demo runs' }));
      await waitFor(() => expect(mocks.updateDod).toHaveBeenCalledWith('task-1', 'dod-new', { completed: false }));
      expect(mocks.update).toHaveBeenCalledTimes(1);
    });

    it('saves only the fields the form changed', async () => {
      const panel = await openTask(detail());
      const save = within(panel).getByRole('button', { name: 'common.save' });
      expect(save).toBeDisabled();
      fireEvent.change(within(panel).getByRole('combobox', { name: 'planning.field.priority' }), { target: { value: 'critical' } });
      fireEvent.change(within(panel).getByRole('textbox', { name: 'planning.tags' }), { target: { value: 'platform, todo' } });
      fireEvent.click(save);
      await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', { priority: 'critical', tags: ['platform', 'todo'] }));
    });

    it('says in the activity what each edit changed, from the values older events recorded', async () => {
      const task = detail(summary({ title: 'Prepare the demo v2', status: 'in_progress', priority: 'critical' }));
      const event = (id: string, action: string, changes: JsonValue, minute: number): PlanningTaskEvent => ({
        id, action, actor_kind: 'human', actor_id: null, actor_session_id: null, changes, source_message_id: null,
        created_at: `2026-12-10T07:0${minute}:00Z`,
      });
      const wholeForm = { title: 'Prepare the demo', description: 'For the committee', priority: 'critical', blocked_reason: null, tags: ['demo'], project_ids: [], definition_of_done: [], links: [] };
      task.events = [
        event('ev-5', 'status', { status: 'in_progress', via: 'orchestration_checkpoint' }, 5),
        event('ev-4', 'updated', { title: 'Prepare the demo v2' }, 4),
        // Saves of the whole form, as the page sent them before: only what moved is listed.
        event('ev-3', 'updated', { ...wholeForm, status: 'todo' }, 3),
        event('ev-2', 'updated', { ...wholeForm, status: 'idea' }, 2),
        event('ev-1', 'created', { status: 'idea', priority: 'high' }, 1),
      ];
      mocks.get.mockResolvedValue(task);
      render(<PlanningPage selectedTaskId="task-1" onSelectedTaskChange={vi.fn()} projects={[]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      fireEvent.click(await screen.findByTestId('task-details-btn'));

      const rows = [...screen.getByTestId('task-activity').querySelectorAll(':scope > li')];
      expect(rows.map(row => [...row.querySelectorAll('.planning-detail-event-changes > li')].map(item => item.textContent))).toEqual([
        ['planning.change.fromTo:planning.field.status/planning.status.todo/planning.status.in_progress'],
        ['planning.change.fromTo:planning.field.title/Prepare the demo/Prepare the demo v2'],
        ['planning.change.fromTo:planning.field.status/planning.status.idea/planning.status.todo'],
        [
          'planning.change.to:planning.field.title/Prepare the demo',
          'planning.change.fromTo:planning.field.priority/planning.priority.high/planning.priority.critical',
          'planning.field.description',
          'planning.change.to:planning.field.tags/demo',
        ],
        [],
      ]);
      expect(rows.map(row => row.querySelector('.planning-detail-event-label')?.textContent)).toEqual([
        'planning.event.status', 'planning.event.updated', 'planning.event.updated', 'planning.event.updated', 'planning.event.created',
      ]);
    });
  });

  describe('Tasks list row (KT-1893 inventory)', () => {
    it('keeps every row action, status, meta, section and list-bar entry', async () => {
      const writeText = vi.fn().mockResolvedValue(undefined);
      Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
      mocks.list.mockResolvedValue(listPage([
        summary({ id: 'fav', reference: 'KT-9', title: 'Favourite task', project_ids: ['alpha'], pinned: true }),
        summary({
          id: 'child', reference: 'KT-10', title: 'Child task', status: 'blocked', project_ids: ['alpha'],
          parent_id: 'p', parent_reference: 'KT-2', parent_title: 'Epic', completed_subtasks: 1, total_subtasks: 3,
        }),
        summary({ id: 'old', reference: 'KT-11', title: 'Archived task', status: 'archived' }),
      ]));
      render(<PlanningPage projects={[{ id: 'alpha', name: 'Alpha' } as Project]} discussions={[]} toast={vi.fn()} onNavigateDiscussion={vi.fn()} />);
      const child = await findCanonicalTaskRow('Child task');

      // Sections, with the project groups nested under Projects.
      const top = Array.from(document.querySelectorAll('.collection-shell-sections > .collection-section'), section => section.getAttribute('data-section-id'));
      expect(top).toEqual(['favorites', 'projects']);
      const nested = Array.from(document.querySelectorAll('[data-section-id="projects"] .collection-section'), section => section.getAttribute('data-section-id'));
      expect(nested).toEqual(['general', 'project:alpha']);

      // Row: meta, status, star, menu.
      expect(child.querySelector('.collection-row-meta')).toHaveTextContent('KT-10 · KT-2 Epic · 1/3');
      expect(within(child).getByTestId('planning-row-status')).toHaveTextContent('planning.status.blocked');
      const favRow = document.querySelector('[data-section-id="favorites"] [data-row-id="fav"]') as HTMLElement;
      expect(favRow.querySelector('.collection-row-meta')).toHaveTextContent('KT-9 · Alpha');
      mocks.update.mockResolvedValueOnce(detail(summary({ id: 'fav', reference: 'KT-9', title: 'Favourite task', project_ids: ['alpha'] })));
      fireEvent.click(within(favRow).getByRole('button', { name: /wf\.unpin · Favourite task/ }));
      expect(mocks.update).toHaveBeenCalledWith('fav', { pinned: false });
      const childItem = child.closest('.collection-row') as HTMLElement;
      fireEvent.click(within(childItem).getByRole('button', { name: 'collection.moreActions · Child task' }));
      expect(screen.getAllByRole('menuitem').map(item => item.textContent)).toEqual(['disc.copyId', 'disc.archive']);
      fireEvent.click(screen.getByRole('menuitem', { name: 'disc.copyId' }));
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('child'));
      const archived = (await findCanonicalTaskRow('Archived task')).closest('.collection-row') as HTMLElement;
      fireEvent.click(within(archived).getByRole('button', { name: 'collection.moreActions · Archived task' }));
      expect(screen.getAllByRole('menuitem').map(item => item.textContent)).toEqual(['disc.copyId']);
      fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' });

      // List bar.
      expect(document.querySelector('.collection-shell-title')).toHaveTextContent('planning.title · 3');
      const bar = document.querySelector('.collection-shell-title-actions') as HTMLElement;
      expect(bar.querySelector('.kr-context-help-trigger')).not.toBeNull();
      expect(within(bar).getByRole('button', { name: 'planning.quickCreate' })).toHaveAttribute('data-variant', 'neutral');
      expect(screen.getByRole('button', { name: 'collection.filters' })).toHaveClass('collection-shell-filter-action');
      fireEvent.click(within(bar).getByRole('button', { name: 'collection.moreActions' }));
      expect(screen.getByRole('menuitemcheckbox', { name: 'collection.select' })).toBeInTheDocument();
    });
  });
});
