// DiscussionSidebar — grouping / collapse / search / batch-pastille coverage.
//
// The contact-add, markAllRead and source-badge suites already exercise
// the header + cross-agent paths. This suite targets the previously
// uncovered render branches:
//   - discussions grouped by project + org headers (multi-org → multiple
//     headers, "Local" sorts last)
//   - global (no-project) group rendering + collapse toggle fires
//     onToggleGroup with the right key
//   - project group collapse hides its discs, expand shows them
//   - pinned / Favorites cross-project section (ordering + always visible)
//   - search filter narrows the list (title + id-prefix), clears, and the
//     clear button resets it; no-match shows nothing
//   - the PROJECT_LOOSE_LIMIT "+N more" expander
//   - batch group folder: pastille (status pill), parent-workflow pill
//     navigation, delete + retry confirm flows
//   - selecting a discussion fires onSelect
//
// projectsApi.discSources is mocked (empty) via the shared apiMock so the
// source-filter dropdown stays hidden and the useEffect resolves cleanly.

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock({ discussions: { searchMessages: vi.fn().mockResolvedValue([]) } });
});

import { discussions as discussionsApi, projects as projectsApi } from '../../lib/api';
import { DiscussionSidebar } from '../DiscussionSidebar';
import { discussionAgentModel } from '../../lib/agentModelResolution';
import type { Discussion, Project, BatchRunSummary, ExecutionDiscussionLink } from '../../types/generated';

// The sidebar reads the plural translator from the context, the rest from its `t` prop.
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    locale: 'en',
    t: (key: string) => key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}:${[count, ...args].join(',')}`,
  }),
}));


const noop = () => {};
const EXEC_CHILD_ROWS = '[data-section-id^="__exec_children__:"] .collection-row';
const RUN = '[data-section-id="batch::run-123"]';

const baseProps = {
  discussions: [] as Discussion[],
  projects: [] as Project[],
  activeId: null as string | null,
  sendingMap: {} as Record<string, boolean>,
  lastSeenMsgCount: {} as Record<string, number>,
  contacts: [],
  contactsOnline: {},
  wsConnected: true,
  isMobile: false,
  onSelect: noop,
  onArchive: noop,
  onUnarchive: noop,
  onDelete: noop,
  onTogglePin: noop,
  onNewDiscussion: noop,
  onClose: noop,
  onContactAdd: vi.fn().mockResolvedValue(undefined),
  onContactDelete: vi.fn().mockResolvedValue(undefined),
  toast: vi.fn(),
  t: (key: string, ...args: (string | number)[]) =>
    args.length > 0 ? `${key}:${args.join(',')}` : key,
  collapsedGroups: new Set<string>(),
  onToggleGroup: noop,
};

const mkDisc = (over: Partial<Discussion> & { id: string }): Discussion => ({
  project_id: null,
  title: `Discussion ${over.id}`,
  agent: 'ClaudeCode',
  language: 'fr',
  participants: ['ClaudeCode'],
  messages: [],
  message_count: 0,
  non_system_message_count: 0, tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
  archived: false,
  pinned: false, pin_first_message: false,
  workspace_mode: 'Direct',
  created_at: '2026-05-15T10:00:00Z',
  updated_at: '2026-05-15T10:00:00Z',
  awaiting_agent: false,
  ...over,
});

const mkProject = (id: string, name: string, repo_url: string | null = null): Project => ({
  id,
  name,
  path: `/repos/${name}`,
  repo_url,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-05-15T10:00:00Z',
  updated_at: '2026-05-15T10:00:00Z',
});

const mkBatchSummary = (over: Partial<BatchRunSummary> & { run_id: string }): BatchRunSummary => ({
  batch_name: null,
  batch_total: 1,
  batch_completed: 1,
  batch_failed: 0,
  batch_no_response: 0,
  status: 'Success',
  quick_prompt_id: null,
  quick_prompt_name: null,
  quick_prompt_icon: null,
  parent_run_id: null,
  parent_workflow_id: null,
  parent_workflow_name: null,
  parent_run_sequence: null,
  live_work: false,
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  // No source bindings → source-filter dropdown stays hidden, useEffect
  // resolves with an empty list. mockResolvedValue (not Once) so the
  // effect re-fire on discussions.length change still resolves.
  (projectsApi.discSources as ReturnType<typeof vi.fn>).mockResolvedValue([]);
});

describe('DiscussionSidebar — grouping', () => {
  it('renders the resolved external provider label instead of the Custom wire type', () => {
    const discussion = mkDisc({ id: 'openrouter-disc', agent: 'Custom' });
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={[discussion]}
        agentLabels={{ 'openrouter-disc': 'OpenRouter' }}
      />,
    );

    const summary = document.querySelector('.collection-row-meta')!;
    expect(summary.querySelector('.ui-agent-identity-name')).toHaveTextContent(/^OpenRouter$/);
    expect(summary).not.toHaveTextContent('Custom');
    expect(screen.getByRole('button', {
      name: 'Discussion openrouter-disc — disc.row.messageCount:0, OpenRouter · ui.agentIdentity.model.providerDefault',
    })).toBeInTheDocument();
  });

  // KT-1936 — the list row is the one surface where the model stays off screen:
  // in the tooltip and the accessible name only.
  it('keeps the model of a row in its tooltip and accessible name, not on screen', () => {
    const discussion = { ...mkDisc({ id: 'model-disc', agent: 'Codex' }), model: 'gpt-5.5-codex' };
    render(<DiscussionSidebar {...baseProps} discussions={[discussion]} />);
    const agent = document.querySelector('.disc-item-agent')!;
    expect(agent.querySelector('.ui-agent-identity')).toHaveAttribute('data-size', 'compact');
    expect(agent.querySelector('[data-testid="agent-identity-model"]')).toBeNull();
    expect(agent.querySelector('.ui-visually-hidden')).toHaveTextContent('gpt-5.5-codex');
    expect(agent).toHaveAttribute('title', 'Codex · gpt-5.5-codex');
    expect(screen.getByRole('button', { name: 'Discussion model-disc — disc.row.messageCount:0, Codex · gpt-5.5-codex' })).toBeInTheDocument();
  });

  // KT-1936 review, finding 3 — the row names the model the header names: on a
  // mode whose configuration names a model, that model; « default model » only
  // when nobody can name one.
  it('announces the model of the discussion\'s mode, as the header does, else the unknown state', () => {
    const empty = { economy: null, default: null, reasoning: null };
    const familyTiers = {
      claude_code: empty, codex: empty, gemini_cli: empty, kiro: empty, vibe: empty,
      copilot_cli: empty, ollama: empty, lite_llm: empty, nvidia: empty,
      open_code: { economy: null, default: null, reasoning: 'opencode-go/kimi-k3.1-pro' },
    };
    const room = { ...mkDisc({ id: 'room', agent: 'OpenCode' }), tier: 'reasoning' as const, model: null };
    const other = { ...mkDisc({ id: 'other', agent: 'OpenCode' }), tier: 'default' as const, model: null };
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={[room, other]}
        agentModels={{
          room: discussionAgentModel(room, { familyTiers }),
          other: discussionAgentModel(other, { familyTiers }),
        }}
      />,
    );
    expect(screen.getByRole('button', { name: 'Discussion room — disc.row.messageCount:0, OpenCode · opencode-go/kimi-k3.1-pro' }))
      .toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Discussion other — disc.row.messageCount:0, OpenCode · ui.agentIdentity.model.providerDefault' }))
      .toBeInTheDocument();
    expect(document.querySelector('[title="OpenCode · opencode-go/kimi-k3.1-pro"]')).not.toBeNull();
  });

  it('keeps the shared-shell and discussion sizing classes on the sidebar', () => {
    render(<DiscussionSidebar {...baseProps} />);
    expect(screen.getByRole('complementary', { name: 'nav.discussions' }))
      .toHaveClass('collection-shell-sidebar', 'disc-sidebar');
  });

  it('nests execution rooms once under their principal and keeps orphans visible', async () => {
    const onSelect = vi.fn();
    const projects = [mkProject('p-1', 'Kronn')];
    const discussions = [
      mkDisc({ id: 'parent', project_id: 'p-1', title: 'Principal room' }),
      mkDisc({
        id: 'child', project_id: 'p-1', title: 'Worker room',
        message_count: 3, non_system_message_count: 3,
      }),
      mkDisc({ id: 'orphan', project_id: 'p-1', title: 'Orphan worker' }),
    ];
    const executionLinks: ExecutionDiscussionLink[] = [
      {
        execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1',
        task_reference: 'KT-323', task_title: 'Wire orchestration UX',
        parent_discussion_id: 'parent', sub_discussion_id: 'child', status: 'Working', dispatch_job_id: null,
      },
      {
        execution_id: 'exec-orphan', orchestration_run_id: 'run-1', task_id: 'task-2',
        task_reference: 'KT-999', task_title: 'Missing parent',
        parent_discussion_id: 'missing', sub_discussion_id: 'orphan', status: 'Interrupted', dispatch_job_id: null,
      },
    ];

    const { container } = render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={discussions}
        executionLinks={executionLinks}
        lastSeenMsgCount={{ child: 1 }}
        onSelect={onSelect}
      />,
    );

    // KT-1892 — a child row's meta line names its task: reference · title · status.
    expect(await screen.findByText('KT-323 · Wire orchestration UX · Working')).toBeInTheDocument();
    expect(container.querySelectorAll(EXEC_CHILD_ROWS)).toHaveLength(1);
    expect(screen.getAllByText('Worker room')).toHaveLength(1);
    expect(screen.getByText('Orphan worker')).toBeInTheDocument();
    expect(container.querySelector('.collection-section-count')).toHaveTextContent('3');
    expect(container.querySelector('.collection-section-badge')).toHaveTextContent('2');

    const child = container.querySelector(EXEC_CHILD_ROWS);
    // KT-464 — the star also carries "Worker room" in its own label; only the
    // open button's name has the em dash.
    fireEvent.click(within(child as HTMLElement).getByRole('button', { name: /^Worker room — / }));
    expect(onSelect).toHaveBeenCalledWith('child', 3);
  });

  it('folds a parent past one execution and leaves a single child alone', async () => {
    // Children used to render unconditionally, so a parent with several
    // executions stretched the sidebar with no way to fold it back. The
    // control only appears past one child: hiding a lone execution behind a
    // click would trade one annoyance for another.
    const onToggleGroup = vi.fn();
    const projects = [mkProject('p-1', 'Kronn')];
    const discussions = [
      mkDisc({ id: 'solo', project_id: 'p-1', title: 'One execution' }),
      mkDisc({ id: 'solo-child', project_id: 'p-1', title: 'Solo worker' }),
      mkDisc({ id: 'busy', project_id: 'p-1', title: 'Two executions' }),
      mkDisc({ id: 'busy-a', project_id: 'p-1', title: 'Worker A' }),
      mkDisc({ id: 'busy-b', project_id: 'p-1', title: 'Worker B' }),
    ];
    const link = (id: string, parent: string, child: string): ExecutionDiscussionLink => ({
      execution_id: id, orchestration_run_id: 'run-1', task_id: `task-${id}`,
      task_reference: `KT-${id}`, task_title: `Task ${id}`,
      parent_discussion_id: parent, sub_discussion_id: child, status: 'Working', dispatch_job_id: null,
    });

    const { container } = render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={discussions}
        executionLinks={[
          link('solo1', 'solo', 'solo-child'),
          link('busyA', 'busy', 'busy-a'),
          link('busyB', 'busy', 'busy-b'),
        ]}
        onToggleGroup={onToggleGroup}
      />,
    );

    await screen.findByText('Solo worker');
    // One toggle only: the single-execution parent must not get one.
    const toggles = container.querySelectorAll('[data-section-id^="__exec_children__:"] button.collection-section-toggle');
    expect(toggles).toHaveLength(1);
    expect(toggles[0]).toHaveTextContent('2');
    // Children are visible by default — folding on the user's behalf would
    // hide work they just launched.
    expect(toggles[0]).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelectorAll(EXEC_CHILD_ROWS)).toHaveLength(3);

    fireEvent.click(toggles[0]);
    expect(onToggleGroup).toHaveBeenCalledWith('__exec_children__:busy');
  });

  it('hides a folded parent\'s children without touching its siblings', async () => {
    const projects = [mkProject('p-1', 'Kronn')];
    const discussions = [
      mkDisc({ id: 'busy', project_id: 'p-1', title: 'Two executions' }),
      mkDisc({ id: 'busy-a', project_id: 'p-1', title: 'Worker A' }),
      mkDisc({ id: 'busy-b', project_id: 'p-1', title: 'Worker B' }),
      mkDisc({ id: 'other', project_id: 'p-1', title: 'Untouched parent' }),
      mkDisc({ id: 'other-a', project_id: 'p-1', title: 'Worker C' }),
      mkDisc({ id: 'other-b', project_id: 'p-1', title: 'Worker D' }),
    ];
    const link = (id: string, parent: string, child: string): ExecutionDiscussionLink => ({
      execution_id: id, orchestration_run_id: 'run-1', task_id: `task-${id}`,
      task_reference: `KT-${id}`, task_title: `Task ${id}`,
      parent_discussion_id: parent, sub_discussion_id: child, status: 'Working', dispatch_job_id: null,
    });

    const { container } = render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={discussions}
        executionLinks={[
          link('busyA', 'busy', 'busy-a'),
          link('busyB', 'busy', 'busy-b'),
          link('otherC', 'other', 'other-a'),
          link('otherD', 'other', 'other-b'),
        ]}
        collapsedGroups={new Set(['__exec_children__:busy'])}
      />,
    );

    await screen.findByText('Worker C');
    expect(screen.queryByText('Worker A')).not.toBeInTheDocument();
    expect(screen.queryByText('Worker B')).not.toBeInTheDocument();
    // The fold is per parent: the other one keeps its children.
    expect(container.querySelectorAll(EXEC_CHILD_ROWS)).toHaveLength(2);
    const folded = container.querySelector('[data-section-id="__exec_children__:busy"] .collection-section-toggle');
    expect(folded).toHaveAttribute('aria-expanded', 'false');
  });

  it('keeps a pinned execution room reachable from Favoris', async () => {
    // Favoris is a shortcut, not the tree. The canonical list drops execution
    // children so they are not rendered twice under Projects — correct there,
    // but it also made a pinned sub-discussion impossible to reach directly,
    // which is the whole point of pinning one.
    const projects = [mkProject('p-1', 'Kronn')];
    const discussions = [
      mkDisc({ id: 'parent', project_id: 'p-1', title: 'Principal room' }),
      mkDisc({ id: 'child', project_id: 'p-1', title: 'Pinned worker', pinned: true }),
    ];

    const { container } = render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={discussions}
        executionLinks={[{
          execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1',
          task_reference: 'KT-1', task_title: 'Pinned task',
          parent_discussion_id: 'parent', sub_discussion_id: 'child', status: 'Working', dispatch_job_id: null,
        }]}
      />,
    );

    const favorites = await waitFor(() => {
      const section = container.querySelector('[data-section-id="__favorites__"]');
      expect(section).toBeTruthy();
      return section as HTMLElement;
    });
    expect(within(favorites).getByText('Pinned worker')).toBeInTheDocument();
    // Still nested under its parent: the shortcut adds a route, it does not
    // move the child out of the tree.
    expect(container.querySelectorAll(EXEC_CHILD_ROWS)).toHaveLength(1);
  });

  it('renders one org header per distinct org, "Local" sorts last', async () => {
    const projects = [
      mkProject('p-acme', 'AcmeRepo', 'git@github.com:acme-org/AcmeRepo.git'),
      mkProject('p-zeta', 'ZetaRepo', 'git@github.com:zeta-org/ZetaRepo.git'),
      mkProject('p-local', 'LocalRepo', null), // no repo_url → "Local" group
    ];
    const discussions = [
      mkDisc({ id: 'd-acme', project_id: 'p-acme', title: 'Acme thread' }),
      mkDisc({ id: 'd-zeta', project_id: 'p-zeta', title: 'Zeta thread' }),
      mkDisc({ id: 'd-local', project_id: 'p-local', title: 'Local thread' }),
    ];

    render(<DiscussionSidebar {...baseProps} projects={projects} discussions={discussions} />);

    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // Three distinct orgs → three org headers. The `t('disc.local')` mock
    // returns the key "disc.local" for the no-repo group.
    const orgHeaders = document.querySelectorAll('[data-section-id^="org::"] > .collection-section-header');
    expect(orgHeaders).toHaveLength(3);
    const orgTexts = Array.from(orgHeaders).map(h => h.textContent ?? '');
    expect(orgTexts.some(t => t.includes('acme-org'))).toBe(true);
    expect(orgTexts.some(t => t.includes('zeta-org'))).toBe(true);
    // "Local" (disc.local) sorts last.
    expect(orgTexts[orgTexts.length - 1]).toContain('disc.local');

    // Each project folder + its disc render.
    expect(screen.getByText('Acme thread')).toBeInTheDocument();
    expect(screen.getByText('Zeta thread')).toBeInTheDocument();
    expect(screen.getByText('Local thread')).toBeInTheDocument();
  });

  it('renders the global (no-project) group and toggles it via onToggleGroup', async () => {
    const onToggleGroup = vi.fn();
    const discussions = [
      mkDisc({ id: 'g1', project_id: null, title: 'Global one' }),
    ];
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={discussions}
        onToggleGroup={onToggleGroup}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    expect(screen.getByText('Global one')).toBeInTheDocument();
    // The global group header uses key '__global__'.
    const globalBtn = screen.getByText('disc.noProject').closest('button')!;
    expect(globalBtn).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(globalBtn);
    expect(onToggleGroup).toHaveBeenCalledWith('__global__');
  });

  it('a collapsed group key hides its discs (no search override)', async () => {
    const discussions = [
      mkDisc({ id: 'g1', project_id: null, title: 'Hidden global thread' }),
    ];
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={discussions}
        collapsedGroups={new Set(['__global__'])}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // Header still renders, but the disc inside is collapsed away.
    expect(screen.getByText('disc.noProject')).toBeInTheDocument();
    expect(screen.queryByText('Hidden global thread')).toBeNull();
    // Collapsed header reports aria-expanded=false.
    const globalBtn = screen.getByText('disc.noProject').closest('button')!;
    expect(globalBtn).toHaveAttribute('aria-expanded', 'false');
  });

  it('collapses the complete canonical tree behind the Projects section', async () => {
    const onToggleGroup = vi.fn();
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={[mkDisc({ id: 'g1', project_id: null, title: 'Canonical thread' })]}
        collapsedGroups={new Set(['__projects__'])}
        onToggleGroup={onToggleGroup}
      />,
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const projectsButton = screen.getByText('projects.title').closest('button')!;
    expect(projectsButton).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Canonical thread')).toBeNull();
    fireEvent.click(projectsButton);
    expect(onToggleGroup).toHaveBeenCalledWith('__projects__');
  });

  it('clicking a project folder fires onToggleGroup with the project id', async () => {
    const onToggleGroup = vi.fn();
    const projects = [mkProject('p1', 'ProjectAlpha')];
    const discussions = [mkDisc({ id: 'd1', project_id: 'p1', title: 'Alpha thread' })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={discussions}
        onToggleGroup={onToggleGroup}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const folderBtn = screen.getByText('ProjectAlpha').closest('button')!;
    fireEvent.click(folderBtn);
    expect(onToggleGroup).toHaveBeenCalledWith('p1');
  });

  it('selecting a discussion fires onSelect with the non-System message count', async () => {
    const onSelect = vi.fn();
    // The selection basis is `unseenBasis` → `non_system_message_count`, NOT the
    // raw `message_count` (which is inflated by tool-log / summary / refusal
    // System rows). Here the disc has 12 raw rows but only 7 user/agent ones.
    const discussions = [mkDisc({
      id: 'd1', project_id: null, title: 'Click me',
      message_count: 12, non_system_message_count: 7, tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
    })];
    render(<DiscussionSidebar {...baseProps} discussions={discussions} onSelect={onSelect} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // The row is a native button: its click path is shared by pointer and
    // keyboard activation (the browser synthesizes click for Enter/Space).
    // KT-464 — the row's favorite toggle also carries "Click me" in its own
    // label; only the open button's name has the em dash + count.
    const row = screen.getByRole('button', { name: /^Click me — / });
    fireEvent.click(row);
    expect(onSelect).toHaveBeenCalledWith('d1', 7);
  });
});

describe('DiscussionSidebar — pinned / favorites section', () => {
  it('renders pinned discs cross-project, sorted by updated_at desc', async () => {
    const discussions = [
      mkDisc({ id: 'p-old', pinned: true, pin_first_message: false, title: 'Pinned older', updated_at: '2026-05-10T00:00:00Z' }),
      mkDisc({ id: 'p-new', pinned: true, pin_first_message: false, title: 'Pinned newer', updated_at: '2026-05-20T00:00:00Z' }),
      mkDisc({ id: 'reg', pinned: false, pin_first_message: false, title: 'Regular' }),
    ];
    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // Favorites header renders with the pinned count.
    const favHeader = screen.getByText('disc.favorites');
    expect(favHeader).toBeInTheDocument();
    expect(favHeader.closest('button')).toHaveClass('collection-section-toggle');

    // Scope to the favorites <div> (header + its pinned items). The same
    // pinned disc also renders in its project/global group via a `pin-<id>`
    // vs plain key, so a global getByText would match twice — we query
    // within the favorites container instead.
    const favSection = favHeader.closest('.collection-section') as HTMLElement;
    const newer = within(favSection).getByText('Pinned newer');
    const older = within(favSection).getByText('Pinned older');
    expect(newer).toBeInTheDocument();
    expect(older).toBeInTheDocument();
    // DOM order inside Favorites: newer precedes older (sort desc by updated_at).
    expect(newer.compareDocumentPosition(older) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('no favorites header when nothing is pinned', async () => {
    const discussions = [mkDisc({ id: 'reg', pinned: false, pin_first_message: false, title: 'Regular' })];
    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    expect(screen.queryByText('disc.favorites')).toBeNull();
  });

  it('favorites section is collapsible like any other group', async () => {
    const onToggleGroup = vi.fn();
    const discussions = [
      mkDisc({ id: 'p1', project_id: null, pinned: true, pin_first_message: false, title: 'Pinned thread' }),
    ];

    // Expanded by default: header click reports the toggle upward.
    const { unmount } = render(
      <DiscussionSidebar {...baseProps} discussions={discussions} onToggleGroup={onToggleGroup} />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    fireEvent.click(screen.getByText('disc.favorites'));
    expect(onToggleGroup).toHaveBeenCalledWith('__favorites__');
    unmount();

    // Collapsed: header stays, pinned item hidden inside Favorites (it
    // still renders once in its own group below — hence queryAllByText).
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={discussions}
        collapsedGroups={new Set(['__favorites__'])}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    expect(screen.getByText('disc.favorites')).toBeInTheDocument();
    expect(screen.queryAllByText('Pinned thread')).toHaveLength(1);
  });
});

// KT-1894 — typing filters the rows by title at once; Enter also searches
// the messages and lists the matches as the first section.
describe('DiscussionSidebar — search', () => {
  const discussions = [
    mkDisc({ id: 'aabbccdd', project_id: null, title: 'Apple pie recipe' }),
    mkDisc({ id: 'eeff0011', project_id: null, title: 'Banana bread' }),
  ];
  const searchField = () => screen.getByRole('searchbox', { name: 'disc.globalSearch.placeholder' });

  it('filters the rows by title as the user types, and the clear button shows them all again', async () => {
    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    fireEvent.change(searchField(), { target: { value: 'BANANA' } });
    expect(screen.queryByText('Apple pie recipe')).toBeNull();
    expect(screen.getByText('Banana bread')).toBeInTheDocument();
    // Without a message search wired, no hint promises one.
    expect(screen.queryByText('disc.globalSearch.hint')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'ui.searchField.clear' }));
    expect(searchField()).toHaveValue('');
    expect(screen.getByText('Apple pie recipe')).toBeInTheDocument();
    expect(screen.getByText('Banana bread')).toBeInTheDocument();
  });

  it('keeps the page-wide slash shortcut bound to the search field', async () => {
    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    fireEvent.keyDown(window, { key: '/' });
    expect(searchField()).toHaveFocus();
  });

  it('keeps grouped discussion rows in the shared arrow-key navigation', async () => {
    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const sidebar = screen.getByRole('complementary', { name: 'nav.discussions' });
    const rows = Array.from(sidebar.querySelectorAll<HTMLButtonElement>('.collection-shell-row-button'));
    fireEvent.keyDown(sidebar, { key: 'ArrowDown' });
    expect(rows).toContain(document.activeElement);
    fireEvent.keyDown(sidebar, { key: 'End' });
    expect(rows).toContain(document.activeElement);
  });

  it('on Enter, also searches the messages and lists the matches above the rows', async () => {
    const searchMessages = vi.mocked(discussionsApi.searchMessages);
    searchMessages.mockClear();
    searchMessages.mockResolvedValue([{
      disc_id: 'aabbccdd', disc_title: 'Apple pie recipe', message_id: 'm-1', sort_order: 3, role: 'Agent',
      timestamp: '2026-07-27T10:00:00Z', snippet: 'a banana in the pie', agent_type: 'Codex', author_pseudo: null, project_id: null,
    }]);
    const onOpenGlobalSearchResult = vi.fn();
    render(<DiscussionSidebar {...baseProps} discussions={discussions} globalSearchAuthors={['Codex']} onOpenGlobalSearchResult={onOpenGlobalSearchResult} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // Enter on an empty field asks nothing.
    fireEvent.keyDown(searchField(), { key: 'Enter' });
    expect(screen.queryByTestId('global-search-panel')).toBeNull();

    fireEvent.change(searchField(), { target: { value: 'banana' } });
    expect(screen.getByText('disc.globalSearch.hint')).toBeInTheDocument();
    expect(searchMessages).not.toHaveBeenCalled();
    fireEvent.keyDown(searchField(), { key: 'Enter' });

    const panel = await screen.findByTestId('global-search-panel');
    await waitFor(() => expect(searchMessages).toHaveBeenCalledWith(expect.objectContaining({ q: 'banana', offset: 0 })));
    // The matches are the list's first section, the field stays the only one.
    expect(panel.parentElement?.firstElementChild).toBe(panel);
    expect(screen.getAllByRole('searchbox')).toHaveLength(1);
    const hit = await within(panel).findByRole('button', { name: /Apple pie recipe/ });
    fireEvent.click(hit);
    expect(onOpenGlobalSearchResult).toHaveBeenCalledWith(expect.objectContaining({ message_id: 'm-1' }));

    // Emptying the field closes the matches and shows every row again.
    fireEvent.change(searchField(), { target: { value: '' } });
    expect(screen.queryByTestId('global-search-panel')).toBeNull();
    expect(screen.getByText('Apple pie recipe')).toBeInTheDocument();
  });

  it('closes the message matches from their own button, keeping the typed filter', async () => {
    render(<DiscussionSidebar {...baseProps} discussions={discussions} onOpenGlobalSearchResult={noop} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    fireEvent.change(searchField(), { target: { value: 'banana' } });
    fireEvent.keyDown(searchField(), { key: 'Enter' });
    await screen.findByTestId('global-search-panel');
    fireEvent.click(screen.getByLabelText('disc.globalSearch.close'));
    expect(screen.queryByTestId('global-search-panel')).toBeNull();
    expect(searchField()).toHaveValue('banana');
    expect(screen.queryByText('Apple pie recipe')).toBeNull();
  });
});

describe('DiscussionSidebar — high-volume smart sections', () => {
  it('shows unique Follow up / Favorites / Recent shortcuts above the canonical tree', async () => {
    const discussions = Array.from({ length: 20 }, (_, index) => mkDisc({
      id: `smart-${index}`,
      title: `Smart discussion ${index}`,
      pinned: index === 0 || index === 1,
      non_system_message_count: index === 2 ? 3 : 0,
      message_count: index === 2 ? 3 : 0,
      updated_at: `2026-07-${String(20 + Math.min(index, 9)).padStart(2, '0')}T10:00:00Z`,
    }));

    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={discussions}
        sendingMap={{ 'smart-1': true }}
      />,
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const followUp = document.querySelector('[data-section-id="__follow_up__"]') as HTMLElement;
    const favorites = document.querySelector('[data-section-id="__favorites__"]') as HTMLElement;
    const recent = document.querySelector('[data-section-id="__recent__"]') as HTMLElement;
    expect(followUp).not.toBeNull();
    expect(favorites).not.toBeNull();
    expect(recent).not.toBeNull();

    // A running favorite stays in Favoris, unread joins Follow up, and neither
    // leaks into another smart section. The canonical project/general tree
    // still contains every discussion below those shortcuts.
    expect(within(followUp).queryByText('Smart discussion 1')).toBeNull();
    expect(within(followUp).getByText('Smart discussion 2')).toBeInTheDocument();
    expect(within(favorites).getByText('Smart discussion 1')).toBeInTheDocument();
    expect(within(favorites).getByText('Smart discussion 0')).toBeInTheDocument();
    expect(within(recent).queryByText('Smart discussion 0')).toBeNull();
    expect(within(recent).queryByText('Smart discussion 1')).toBeNull();
    expect(within(recent).queryByText('Smart discussion 2')).toBeNull();
  });

  // Smart sections only exist from 20 discussions on, which is where a live
  // favorite used to drop out of Favoris into Follow up.
  const favoriteStateFixture = () => [
    ...Array.from({ length: 20 }, (_, index) => mkDisc({ id: `filler-${index}`, title: `Filler ${index}` })),
    mkDisc({ id: 'fav-running', title: 'Fav running', pinned: true, agent_running: true }),
    mkDisc({ id: 'fav-queued', title: 'Fav queued', pinned: true, awaiting_agent: true }),
    mkDisc({ id: 'fav-sending', title: 'Fav sending', pinned: true }),
    mkDisc({ id: 'fav-idle', title: 'Fav idle', pinned: true, updated_at: '2026-05-20T00:00:00Z' }),
    mkDisc({ id: 'plain-running', title: 'Plain running', agent_running: true }),
  ];

  it('keeps every favorite in Favoris while an agent runs or waits in it, live first', async () => {
    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={favoriteStateFixture()}
        sendingMap={{ 'fav-sending': true }}
      />,
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const favorites = document.querySelector('[data-section-id="__favorites__"]') as HTMLElement;
    expect(favorites).not.toBeNull();
    const titles = ['Fav running', 'Fav queued', 'Fav sending', 'Fav idle'];
    for (const title of titles) {
      expect(within(favorites).getByText(title)).toBeInTheDocument();
    }
    expect(within(favorites).queryByText('Plain running')).toBeNull();
    // Live favorites sort ahead of the idle one even though it is more recent.
    const idle = within(favorites).getByText('Fav idle');
    for (const title of ['Fav running', 'Fav queued', 'Fav sending']) {
      expect(within(favorites).getByText(title).compareDocumentPosition(idle) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }

    // Follow up keeps unpinned live work only: one shortcut row per discussion.
    const followUp = document.querySelector('[data-section-id="__follow_up__"]') as HTMLElement;
    expect(within(followUp).getByText('Plain running')).toBeInTheDocument();
    for (const title of titles) {
      expect(within(followUp).queryByText(title)).toBeNull();
    }
  });

  it('caps shortcut rows until the user explicitly asks for the rest', async () => {
    const discussions = Array.from({ length: 20 }, (_, index) => mkDisc({
      id: `unread-${index}`,
      title: `Unread discussion ${index}`,
      non_system_message_count: 2,
      message_count: 2,
      updated_at: `2026-07-${String(1 + index).padStart(2, '0')}T10:00:00Z`,
    }));

    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const followUp = document.querySelector('[data-section-id="__follow_up__"]') as HTMLElement;
    // KT-464 — each star also carries the title; only the open button has the em dash.
    const openRowName = /^Unread discussion \d+ — /;
    expect(within(followUp).getAllByRole('button', { name: openRowName })).toHaveLength(5);
    fireEvent.click(within(followUp).getByText(/15 disc\.showMore/));
    expect(within(followUp).getAllByRole('button', { name: openRowName })).toHaveLength(20);
  });
});

describe('DiscussionSidebar — archive paging', () => {
  it('mounts archived discussions 50 at a time', async () => {
    const discussions = Array.from({ length: 55 }, (_, index) => mkDisc({
      id: `archive-${index}`,
      title: `Archived discussion ${index}`,
      archived: true,
      updated_at: `2026-06-${String(1 + (index % 28)).padStart(2, '0')}T10:00:00Z`,
    }));

    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    fireEvent.click(screen.getByText('disc.archived'));
    expect(document.querySelectorAll('.collection-row-title-text')).toHaveLength(50);

    fireEvent.click(screen.getByText('+ 5 disc.showMore'));
    expect(document.querySelectorAll('.collection-row-title-text')).toHaveLength(55);
  });
});

describe('DiscussionSidebar — loose-disc cap (+N more)', () => {
  it('caps loose discs at PROJECT_LOOSE_LIMIT then expands on click', async () => {
    const projects = [mkProject('p1', 'ProjectAlpha')];
    // 12 loose discs > the 10 cap → 2 hidden behind "+2 more".
    const discussions = Array.from({ length: 12 }, (_, i) =>
      mkDisc({
        id: `d${String(i).padStart(2, '0')}`,
        project_id: 'p1',
        title: `Thread ${String(i).padStart(2, '0')}`,
        // Stable desc sort: higher index = newer.
        updated_at: `2026-05-${String(10 + i).padStart(2, '0')}T00:00:00Z`,
      })
    );
    render(<DiscussionSidebar {...baseProps} projects={projects} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // 10 of 12 mounted initially.
    expect(document.querySelectorAll('.collection-row-title-text')).toHaveLength(10);
    const more = screen.getByText(/disc\.showMore/);
    // Hidden count = 2.
    expect(more.textContent).toContain('2');

    fireEvent.click(more);
    // After expand: all 12 mount.
    await waitFor(() => {
      expect(document.querySelectorAll('.collection-row-title-text')).toHaveLength(12);
    });
  });
});

describe('DiscussionSidebar — batch groups', () => {
  const runId = 'run-123';
  const batchDiscs = [
    mkDisc({ id: 'b1', project_id: 'p1', workflow_run_id: runId, title: 'EW-100 — agent A', message_count: 4 }),
    mkDisc({ id: 'b2', project_id: 'p1', workflow_run_id: runId, title: 'EW-100 — agent B', message_count: 4 }),
  ];
  const projects = [mkProject('p1', 'ProjectAlpha')];
  // KT-1892 — the run's "…" is the design-system menu: a trigger, then menuitems.
  const openBatchMenu = () => {
    fireEvent.click(screen.getByRole('button', { name: 'disc.batchMoreActions' }));
  };
  const runMeta = () => document.querySelector(`${RUN} > .collection-section-header .collection-section-meta`) as HTMLElement;

  const mixed = [mkDisc({ id: 'human', project_id: 'p1', title: 'Editorial conversation' }), ...batchDiscs];
  const conversations = '[data-section-id="conversations::p1"]';
  const executions = '[data-section-id="executions::p1"]';

  it('puts conversations first and keeps finished executions under a separate closed sibling', async () => {
    const { container } = render(<DiscussionSidebar {...baseProps} projects={projects} discussions={mixed} />);
    const project = container.querySelector('[data-section-id="p1"]')!;
    const chats = project.querySelector(conversations)!;
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    const runs = project.querySelector(executions)!;
    expect(chats).toHaveTextContent('Editorial conversation');
    expect(chats.nextElementSibling).toBe(runs);
    const toggle = runs.querySelector('button')!;
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(project.querySelector(RUN)).toBeNull();
    fireEvent.click(toggle);
    expect(runs.querySelector(RUN)).toBeInTheDocument();
    expect(runs).not.toHaveTextContent('Editorial conversation');
    fireEvent.click(toggle);
    expect(project.querySelector(RUN)).toBeNull();
  });

  it.each([
    { activeId: 'b1' },
    { sendingMap: { b2: true } },
    { openBatchRuns: new Set([runId]) },
  ])('reveals the execution path for active, running and deep-linked batches (%#)', async overrides => {
    const { container } = render(<DiscussionSidebar {...baseProps} {...overrides} projects={projects} discussions={mixed} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    const runs = container.querySelector(executions)!;
    expect(runs.querySelector(RUN)).toHaveTextContent('EW-100 — agent A');
    expect(container.querySelector(conversations)).toHaveTextContent('Editorial conversation');
  });

  const completedLinks: ExecutionDiscussionLink[] = ['worker1', 'worker2'].map(id => ({
    execution_id: id, orchestration_run_id: 'orch', task_id: id, task_reference: id,
    task_title: id, parent_discussion_id: 'human', sub_discussion_id: id, status: 'Done', dispatch_job_id: null,
  }));
  const withWorkers = [...mixed, ...completedLinks.map(link => mkDisc({
    id: link.sub_discussion_id, title: link.task_title, project_id: 'p1',
  }))];

  it('folds completed delegated groups but keeps them reachable under their own conversation', async () => {
    const { container } = render(<DiscussionSidebar {...baseProps} projects={projects} discussions={withWorkers} executionLinks={completedLinks} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    const chats = container.querySelector(conversations)!;
    const toggle = chats.querySelector('[data-section-id="__exec_children__:human"] button')!;
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle);
    expect(chats.querySelectorAll(EXEC_CHILD_ROWS)).toHaveLength(2);
    expect(chats.querySelector('.collection-section-count')).toHaveTextContent('3');
  });

  it('reveals the entire path to a delegated discussion inside a batch, exactly once', async () => {
    const links = completedLinks.map(link => ({ ...link, parent_discussion_id: 'b1' }));
    const { container } = render(<DiscussionSidebar {...baseProps} activeId="worker1" projects={projects}
      discussions={withWorkers} executionLinks={links} collapsedGroups={new Set(['batch-only::run-123'])} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    expect(container.querySelector(executions)?.querySelector(RUN)).toHaveTextContent('worker1');
    expect(container.querySelectorAll(EXEC_CHILD_ROWS)).toHaveLength(2);
  });

  it('keeps auto-opened execution chevrons usable, including for a live delegated task', async () => {
    const links = completedLinks.map(link => ({ ...link, parent_discussion_id: 'b1' }));
    const { container } = render(<DiscussionSidebar {...baseProps} projects={projects} discussions={withWorkers}
      executionLinks={links} sendingMap={{ worker1: true }} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    for (const selector of [RUN, '[data-section-id="batch-only::run-123"]', executions]) {
      const toggle = container.querySelector(`${selector} > .collection-section-header button`)!;
      expect(toggle).toHaveAttribute('aria-expanded', 'true');
      fireEvent.click(toggle);
      expect(toggle).toHaveAttribute('aria-expanded', 'false');
    }
  });

  it('renders a batch folder with a done status pastille', async () => {
    const summaries = [mkBatchSummary({
      run_id: runId,
      quick_prompt_name: 'Compare agents',
      quick_prompt_icon: '🤝',
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // The hierarchy is stable even for one run: QP → run → discussions.
    const campaign = document.querySelector('[data-section-id="batch-only::run-123"]');
    const wrap = document.querySelector(RUN);
    expect(campaign).not.toBeNull();
    expect(wrap).not.toBeNull();
    expect(campaign!.contains(wrap)).toBe(true);
    expect(within(campaign as HTMLElement).getAllByText('Compare agents')).toHaveLength(1);
    expect(wrap!.textContent).not.toContain('Compare agents');
    // The campaign counts its discussions and says what the number is.
    expect(within(campaign as HTMLElement).getByText('disc.batchCampaignStats:disc.batchCampaignStats.n0:1,disc.batchCampaignStats.n1:2')).toHaveClass('ui-visually-hidden');
    // 2/2 messages ≥ 2 and none sending → "✓ 2/2" done pill.
    expect(runMeta()).toHaveAttribute('data-tone', 'success');
    expect(runMeta()).toHaveTextContent('2/2');
    expect(wrap!.textContent).toContain('disc.batchRunId:run123');
  });

  it('copies the complete run id from the run menu without toggling the run folder', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    const onToggleBatchRun = vi.fn();
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        onToggleBatchRun={onToggleBatchRun}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: `disc.batchCopyRunId:${runId}` }));

    await waitFor(() => expect(writeText).toHaveBeenCalledWith(runId));
    expect(baseProps.toast).toHaveBeenCalledWith('disc.idCopied', 'success');
    expect(onToggleBatchRun).not.toHaveBeenCalled();
  });

  it('shows the durable partial breakdown instead of a success pill', async () => {
    const summaries = [mkBatchSummary({
      run_id: runId,
      status: 'Partial',
      batch_total: 6,
      batch_completed: 4,
      batch_failed: 2,
      batch_no_response: 1,
      quick_prompt_name: 'Compare agents',
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const pill = runMeta();
    expect(pill).toHaveAttribute('data-tone', 'warning');
    expect(pill).toHaveTextContent('4/6');
    expect(pill).toHaveTextContent('1✕');
    expect(pill).toHaveTextContent('1∅');
  });

  it('a running batch (disc in sendingMap) flips the pastille to running', async () => {
    const summaries = [mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        sendingMap={{ b1: true }}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    expect(runMeta()).toHaveAttribute('data-tone', 'info');
    expect(runMeta()).toHaveTextContent('⏳');
  });

  // KT-2270 — a batch that did not succeed never reads as a success. The
  // capture: a batch of 3 stopped before any child answered read « 0/3 » in green.
  const renderRunWith = async (status: BatchRunSummary['status']) => {
    const summaries = [mkBatchSummary({
      run_id: runId,
      status,
      batch_total: 3,
      batch_completed: 0,
      quick_prompt_name: 'Compare agents',
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    return runMeta();
  };

  it.each([
    ['Cancelled', 'neutral', '■ 0/3 · disc.batchStopped'],
    ['StoppedByGuard', 'warning', '■ 0/3 · disc.batchGuardStopped'],
    ['Interrupted', 'neutral', '■ 0/3 · disc.batchInterrupted'],
  ] as const)('a batch %s says how it stopped, never a success tint (KT-2270)', async (status, tone, text) => {
    const pill = await renderRunWith(status);
    expect(pill).toHaveAttribute('data-tone', tone);
    expect(pill).toHaveTextContent(text);
    expect(pill.textContent).not.toContain('✓');
  });

  it.each(['Pending', 'Running', 'WaitingApproval', 'WaitingQuota'] as const)(
    'a batch run still %s with no child live this instant reads as running, not done (KT-2270)',
    async status => {
      const pill = await renderRunWith(status);
      expect(pill).toHaveAttribute('data-tone', 'info');
      expect(pill).toHaveTextContent('⏳');
      expect(pill.textContent).not.toContain('✓');
    },
  );

  it('a failed batch keeps its failure pill (KT-2270)', async () => {
    const pill = await renderRunWith('Failed');
    expect(pill).toHaveAttribute('data-tone', 'danger');
    expect(pill).toHaveTextContent('✕ 0/3');
  });

  // KT-2270 — every child answered (2/2), so only the run's status can tell a success.
  it.each([
    ['Interrupted', '■ 2/2 · disc.batchInterrupted', 'neutral'],
    ['StoppedByGuard', '■ 2/2 · disc.batchGuardStopped', 'warning'],
  ] as const)('a batch %s with every child answered is not green (KT-2270)', async (status, text, tone) => {
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[mkBatchSummary({ run_id: runId, status, batch_total: 2, batch_completed: 2 })]}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    expect(runMeta()).toHaveAttribute('data-tone', tone);
    expect(runMeta()).toHaveTextContent(text);
    expect(runMeta().textContent).not.toContain('✓');
  });

  it('a batch whose status is not known yet is neither green nor ticked (KT-2270)', async () => {
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[]}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    expect(runMeta()).toHaveAttribute('data-tone', 'neutral');
    expect(runMeta()).toHaveTextContent('2/2');
    expect(runMeta().textContent).not.toContain('✓');
  });

  it('a batch status this page does not word is neither green nor ticked (KT-2270)', async () => {
    const pill = await renderRunWith('Archived' as unknown as BatchRunSummary['status']);
    expect(pill).toHaveAttribute('data-tone', 'neutral');
    expect(pill.textContent).not.toContain('✓');
  });

  it('parent-workflow entry navigates via onNavigateWorkflow', async () => {
    const onNavigateWorkflow = vi.fn();
    const summaries = [mkBatchSummary({
      run_id: runId,
      quick_prompt_name: 'Compare agents',
      parent_workflow_id: 'wf-99',
      parent_workflow_name: 'Nightly Audit',
      parent_run_sequence: 5,
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onNavigateWorkflow={onNavigateWorkflow}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: /Nightly Audit/ }));
    expect(onNavigateWorkflow).toHaveBeenCalledWith('wf-99');
  });

  it('parent-workflow entry opens the workflow in a new tab on Ctrl-click, without navigating here', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onNavigateWorkflow = vi.fn();
    const summaries = [mkBatchSummary({
      run_id: runId,
      quick_prompt_name: 'Compare agents',
      parent_workflow_id: 'wf-99',
      parent_workflow_name: 'Nightly Audit',
      parent_run_sequence: 5,
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onNavigateWorkflow={onNavigateWorkflow}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: /Nightly Audit/ }), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/workflows/wf-99`, '_blank', 'noopener,noreferrer');
    expect(onNavigateWorkflow).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('delete-batch entry confirms then calls onDeleteBatch with run id + count', async () => {
    const onDeleteBatch = vi.fn();
    const summaries = [mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onDeleteBatch={onDeleteBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    const remove = screen.getByRole('menuitem', { name: 'disc.batchDeleteAction' });
    // The one destructive entry closes the menu.
    expect(screen.getAllByRole('menuitem').at(-1)).toBe(remove);
    fireEvent.click(remove);
    // KT-1895 — a ConfirmDialog, not the native confirm.
    const dialog = await screen.findByRole('alertdialog', { name: /disc\.batchDeleteTitle/ });
    expect(onDeleteBatch).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'disc.batchDeleteConfirmLabel' }));
    await waitFor(() => expect(onDeleteBatch).toHaveBeenCalledWith(runId, 2));
  });

  it('retry-batch entry (with quick_prompt_id) confirms then calls onRetryBatch', async () => {
    const onRetryBatch = vi.fn();
    const summaries = [mkBatchSummary({
      run_id: runId,
      quick_prompt_id: 'qp-7',
      quick_prompt_name: 'Compare agents',
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onRetryBatch={onRetryBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: /disc\.batchRetryAction/ }));
    const dialog = await screen.findByRole('alertdialog', { name: 'disc.batchRetryTitle' });
    expect(onRetryBatch).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'disc.batchRetryConfirmLabel' }));
    await waitFor(() => expect(onRetryBatch).toHaveBeenCalledWith(runId, 'qp-7', ['b1', 'b2']));
  });

  // KT-2271 — running it again would double a batch still at work.
  it('offers no retry while the batch is live', async () => {
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        sendingMap={{ b1: true }}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_id: 'qp-7', quick_prompt_name: 'Compare agents' })]}
        onRetryBatch={vi.fn()}
        onStopBatch={vi.fn()}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    expect(screen.getByRole('menuitem', { name: /disc\.batchStopAction/ })).toBeTruthy();
    expect(screen.queryByRole('menuitem', { name: /disc\.batchRetryAction/ })).toBeNull();
  });

  // KT-2209 — a batch delete refused while a child's agent runs names this action.
  it('stop-batch button confirms then calls onStopBatch with the run id', async () => {
    const onStopBatch = vi.fn();
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        sendingMap={{ b1: true }}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        onStopBatch={onStopBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: /disc\.batchStopAction/ }));
    // KT-2209 — the ConfirmDialog asks (no native confirm, KT-1881).
    const dialog = await screen.findByRole('alertdialog', { name: 'disc.batchStopConfirmTitle:Compare agents' });
    expect(within(dialog).getByText('disc.batchStopConfirm')).toBeTruthy();
    expect(onStopBatch).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'disc.batchStopAction' }));
    await waitFor(() => expect(onStopBatch).toHaveBeenCalledWith(runId));
  });

  it('cancelling the stop confirm does NOT call onStopBatch', async () => {
    const onStopBatch = vi.fn();
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        sendingMap={{ b1: true }}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        onStopBatch={onStopBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: /disc\.batchStopAction/ }));
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'common.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(onStopBatch).not.toHaveBeenCalled();
  });

  // KT-2209 — a finished batch has nothing to stop: its menu does not offer it.
  it('a finished batch menu offers no « Stop the batch »', async () => {
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        onStopBatch={vi.fn()}
        onDeleteBatch={vi.fn()}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    expect(screen.queryByRole('menuitem', { name: /disc\.batchStopAction/ })).toBeNull();
  });

  // KT-2209 — a batch that looks finished while a child still runs a command:
  // its delete was refused and named « Stop the batch », so the menu offers it.
  it('a finished-looking batch whose delete found live work offers « Stop the batch »', async () => {
    const onStopBatch = vi.fn();
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        liveBatchRunIds={new Set([runId])}
        onStopBatch={onStopBatch}
        onDeleteBatch={vi.fn()}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: /disc\.batchStopAction/ }));
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'disc.batchStopAction' }));
    await waitFor(() => expect(onStopBatch).toHaveBeenCalledWith(runId));
  });

  // KT-2209 — a finished batch whose summary reports a child's work live (a
  // command running after its agent's turn) offers « Stop the batch » with no
  // refused delete first; once a refresh reports it ended, the item goes.
  it('a finished batch offers « Stop the batch » exactly while its summary reports live work', async () => {
    const props = {
      ...baseProps,
      projects,
      discussions: batchDiscs,
      onStopBatch: vi.fn(),
      onDeleteBatch: vi.fn(),
    };
    const live = [mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents', live_work: true })];
    const { rerender } = render(<DiscussionSidebar {...props} batchSummaries={live} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    const stop = screen.getByRole('menuitem', { name: /disc\.batchStopAction/ });
    // KT-2270 — the composer's filled stop square, not an empty box that reads as a checkbox.
    expect(stop.querySelector('svg')).toHaveAttribute('fill', 'currentColor');

    const ended = [mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })];
    rerender(<DiscussionSidebar {...props} batchSummaries={ended} />);
    // The menu is still open: only the item went.
    expect(screen.getByRole('menuitem', { name: /disc\.batchDeleteAction/ })).toBeTruthy();
    expect(screen.queryByRole('menuitem', { name: /disc\.batchStopAction/ })).toBeNull();
  });

  it('review-batch entry calls onReviewBatch with run id, label, and child ids', async () => {
    const onReviewBatch = vi.fn();
    const summaries = [mkBatchSummary({
      run_id: runId,
      quick_prompt_name: 'Analyse tickets',
    })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onReviewBatch={onReviewBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.batchReviewAction' }));
    expect(onReviewBatch).toHaveBeenCalledWith(runId, 'Analyse tickets', ['b1', 'b2']);
  });

  it('compare-batch entry opens the side-by-side workspace for any existing batch', async () => {
    const onCompareBatch = vi.fn();
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        onCompareBatch={onCompareBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.compare.action' }));
    expect(onCompareBatch).toHaveBeenCalledWith(runId, 'Compare agents', ['b1', 'b2']);
  });

  it('moves focus into the run menu and restores it on Escape', async () => {
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
        onReviewBatch={vi.fn()}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const trigger = screen.getByRole('button', { name: 'disc.batchMoreActions' });
    fireEvent.click(trigger);
    const action = screen.getByRole('menuitem', { name: 'disc.batchReviewAction' });
    await waitFor(() => expect(action).toHaveFocus());

    fireEvent.keyDown(action, { key: 'Escape' });
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('cancelling the delete confirm does NOT call onDeleteBatch', async () => {
    const onDeleteBatch = vi.fn();
    const summaries = [mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onDeleteBatch={onDeleteBatch}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    openBatchMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.batchDeleteAction' }));
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(onDeleteBatch).not.toHaveBeenCalled();
  });

  it('toggling a batch folder uses the non-persisted run expansion callback', async () => {
    const onToggleBatchRun = vi.fn();
    const onToggleGroup = vi.fn();
    const summaries = [mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })];
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        batchSummaries={summaries}
        onToggleBatchRun={onToggleBatchRun}
        onToggleGroup={onToggleGroup}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const folderBtn = document.querySelector<HTMLButtonElement>(`${RUN} > .collection-section-header .collection-section-toggle`)!;
    expect(folderBtn).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(folderBtn);
    expect(onToggleBatchRun).toHaveBeenCalledWith('run-123');
    expect(onToggleGroup).not.toHaveBeenCalled();
  });

  it('groups repeated runs of one Quick Prompt under a single compact heading', async () => {
    const runTwo = 'run-456';
    const discussions = [
      ...batchDiscs,
      mkDisc({ id: 'b3', project_id: 'p1', workflow_run_id: runTwo, title: 'EW-200 — agent A', message_count: 4 }),
      mkDisc({ id: 'b4', project_id: 'p1', workflow_run_id: runTwo, title: 'EW-200 — agent B', message_count: 4 }),
    ];
    const summaries = [
      mkBatchSummary({
        run_id: runId,
        quick_prompt_id: 'qp-review',
        quick_prompt_name: 'PR Review 3.3 shadow',
        quick_prompt_icon: '🔎',
      }),
      mkBatchSummary({
        run_id: runTwo,
        quick_prompt_id: 'qp-review',
        quick_prompt_name: 'PR Review 3.3 shadow',
        quick_prompt_icon: '🔎',
      }),
    ];

    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={discussions}
        batchSummaries={summaries}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const campaign = document.querySelector('[data-section-id="qp-batches::qp-review"]')!;
    expect(campaign).not.toBeNull();
    expect(within(campaign as HTMLElement).getAllByText('PR Review 3.3 shadow')).toHaveLength(1);
    expect(within(campaign as HTMLElement).getByText('disc.batchCampaignStats:disc.batchCampaignStats.n0:2,disc.batchCampaignStats.n1:4')).toBeInTheDocument();
    const runs = campaign.querySelectorAll('[data-section-id^="batch::"]');
    expect(runs).toHaveLength(2);
    for (const run of runs) expect(run.textContent).not.toContain('PR Review 3.3 shadow');
    expect(campaign.textContent).toContain('disc.batchRunId:run123');
    expect(campaign.textContent).toContain('disc.batchRunId:run456');
    // Individual conversations are lazy-mounted: four historical runs no
    // longer flood the sidebar until the user opens the chosen execution.
    expect(screen.queryByText('EW-100 — agent A')).toBeNull();
    expect(screen.queryByText('EW-200 — agent A')).toBeNull();
  });

  it('auto-opens the active run even when historical batch children default closed', async () => {
    render(
      <DiscussionSidebar
        {...baseProps}
        projects={projects}
        discussions={batchDiscs}
        activeId="b1"
        batchSummaries={[mkBatchSummary({ run_id: runId, quick_prompt_name: 'Compare agents' })]}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    expect(screen.getByText('EW-100 — agent A')).toBeInTheDocument();
    expect(screen.getByText('EW-100 — agent B')).toBeInTheDocument();
  });
});

describe('DiscussionSidebar — empty + archives', () => {
  it('shows the empty placeholder when there are no discussions', async () => {
    render(<DiscussionSidebar {...baseProps} discussions={[]} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());
    expect(screen.getByText('disc.empty.title').closest('.ui-empty-state')).toHaveAttribute('data-kind', 'firstUse');
  });

  it('archives section toggles open to reveal archived discs', async () => {
    const discussions = [
      mkDisc({ id: 'live', project_id: null, title: 'Live thread' }),
      mkDisc({ id: 'arch', project_id: null, title: 'Archived thread', archived: true }),
    ];
    render(<DiscussionSidebar {...baseProps} discussions={discussions} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    // Archived header renders with count; the disc is collapsed by default.
    const archHeader = screen.getByText('disc.archived').closest('button')!;
    expect(archHeader).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Archived thread')).toBeNull();

    fireEvent.click(archHeader);
    await waitFor(() => {
      expect(screen.getByText('Archived thread')).toBeInTheDocument();
    });
    expect(archHeader).toHaveAttribute('aria-expanded', 'true');
  });
});

describe('DiscussionSidebar — queued (awaiting_agent) indicator', () => {
  // The hourglass must come from the DB field too, NOT only from the live
  // batch_run_child_queued WS frame: that frame is lost when the page isn't
  // mounted at batch-launch time (or on reload / WS reconnect), and every
  // waiting disc rendered as if it were done.
  it('shows the hourglass from disc.awaiting_agent alone (no WS queuedMap)', async () => {
    const discussions = [
      mkDisc({ id: 'q1', project_id: null, title: 'Waiting child', awaiting_agent: true }),
    ];

    render(<DiscussionSidebar {...baseProps} discussions={discussions} queuedMap={{}} />);
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    const dot = document.querySelector('[data-testid="disc-queued-status"]');
    expect(dot).not.toBeNull();
    expect(dot!.textContent).toContain('disc.row.queued');
    expect(dot).toHaveAttribute('title', 'disc.queued');
  });

  it('running wins over queued: no hourglass when sendingMap is set', async () => {
    const discussions = [
      mkDisc({ id: 'q2', project_id: null, title: 'Running child', awaiting_agent: true }),
    ];

    render(
      <DiscussionSidebar
        {...baseProps}
        discussions={discussions}
        sendingMap={{ q2: true }}
        queuedMap={{}}
      />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    expect(document.querySelector('[data-testid="disc-queued-status"]')).toBeNull();
  });

  // The reload case. `awaiting_agent` stays set for the WHOLE run, so alone it
  // cannot say whether the agent is waiting for a slot or already working —
  // and a reload leaves `sendingMap` empty, which used to show an hourglass
  // over a job that was running. `agent_running` is the DB's answer.
  it('no hourglass over a running job after a reload, with sendingMap empty', async () => {
    const discussions = [
      mkDisc({
        id: 'q3',
        project_id: null,
        title: 'Reloaded mid-run',
        awaiting_agent: true,
        agent_running: true,
      }),
    ];

    render(
      <DiscussionSidebar {...baseProps} discussions={discussions} sendingMap={{}} queuedMap={{}} />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    expect(document.querySelector('[data-testid="disc-queued-status"]')).toBeNull();
  });

  it('still shows the hourglass after a reload when the job is only queued', async () => {
    // The other half: dropping the hourglass whenever the page reloads would
    // trade one wrong state for another. A Pending job must still read queued.
    const discussions = [
      mkDisc({
        id: 'q4',
        project_id: null,
        title: 'Reloaded while queued',
        awaiting_agent: true,
        agent_running: false,
      }),
    ];

    render(
      <DiscussionSidebar {...baseProps} discussions={discussions} sendingMap={{}} queuedMap={{}} />
    );
    await waitFor(() => expect(projectsApi.discSources).toHaveBeenCalled());

    expect(document.querySelector('[data-testid="disc-queued-status"]')).not.toBeNull();
  });
});
