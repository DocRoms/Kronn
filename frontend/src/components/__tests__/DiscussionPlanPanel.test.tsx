import { codex, ollama, openCode } from './taskWorkerFixtures';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import { expectOnePrimary } from '../../test/onePrimary';

const mocks = vi.hoisted(() => ({
  discussionPlan: vi.fn(),
  create: vi.fn(),
  linkDiscussion: vi.fn(),
  update: vi.fn(),
  updateDod: vi.fn(),
  assign: vi.fn(),
  unassign: vi.fn(),
  participants: vi.fn(),
  get: vi.fn(),
  proposals: vi.fn(),
  decideProposalItem: vi.fn(),
  discussion: vi.fn(),
  workspaces: vi.fn(),
  discussionCampaigns: vi.fn(),
  discussionLinks: vi.fn(),
  execution: vi.fn(),
  createCampaign: vi.fn(),
  launch: vi.fn(),
  cancelExecution: vi.fn(),
  reassignExecution: vi.fn(),
  workerCatalogue: vi.fn(),
  extendReviewRounds: vi.fn(),
  reviewExecution: vi.fn(),
  detectAgents: vi.fn(),
  profiles: vi.fn(),
  catalog: vi.fn(),
  gitBranches: vi.fn(),
}));

vi.mock('../../lib/api', () => buildApiMock({
  planning: mocks,
  discussions: {
    get: mocks.discussion,
    workspaces: mocks.workspaces,
    participants: mocks.participants,
  },
  orchestration: {
    workerCatalogue: mocks.workerCatalogue as never,
    discussionCampaigns: mocks.discussionCampaigns,
    discussionLinks: mocks.discussionLinks,
    execution: mocks.execution,
    createCampaign: mocks.createCampaign,
    launch: mocks.launch,
    cancelExecution: mocks.cancelExecution,
    reassignExecution: mocks.reassignExecution,
    extendReviewRounds: mocks.extendReviewRounds,
    reviewExecution: mocks.reviewExecution,
  },
  agents: { detect: mocks.detectAgents },
  projects: { gitBranches: mocks.gitBranches },
  profiles: { list: mocks.profiles },
  modelCatalogApi: { list: mocks.catalog as never },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
  }),
}));

import { DiscussionPlanPanel } from '../DiscussionPlanPanel';
import type {
  DiscussionPlan,
  PlanningDependencySummary,
  PlanningDiscussionRelation,
  PlanningTaskDetail,
  PlanningTaskSummary,
} from '../../types/generated';

/** KT-2354 — a room's campaigns as the server lists them: these views, no task projects. */
const roomOf = (view: unknown) => ({ campaigns: view ? [view] : [], tasks: [], project_names: {} }) as never;

function task(overrides: Partial<PlanningTaskSummary> = {}): PlanningTaskSummary {
  return {
    id: 'task-1',
    reference: 'KT-1',
    parent_id: null,
    parent_reference: null,
    parent_title: null,
    title: 'Build the panel',
    status: 'todo',
    priority: 'normal',
    rank: 1024,
    completed_subtasks: 0,
    total_subtasks: 0,
    project_ids: [],
    discussion_ids: ['disc-1'],
    tags: [],
    blocker_count: 0,
    assignees: [],
    pinned: false, created_at: '2026-07-25T00:00:00Z',
    updated_at: '2026-07-25T00:00:00Z',
    ...overrides,
  };
}

function relation(
  taskOverrides: Partial<PlanningTaskSummary> = {},
  overrides: Partial<PlanningDiscussionRelation> = {},
): PlanningDiscussionRelation {
  return {
    placement: 'active',
    is_primary: false,
    position: 0,
    task: task(taskOverrides),
    active_blockers: [],
    actionable: taskOverrides.status === undefined || taskOverrides.status === 'todo',
    ...overrides,
  };
}

function plan(overrides: Partial<DiscussionPlan> = {}): DiscussionPlan {
  return {
    discussion_id: 'disc-1',
    primary_objective: task(),
    active: [
      relation({}, { is_primary: true }),
    ],
    later: [],
    completed_active: 0,
    total_active: 1,
    stats: { ready: 1, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
    ...overrides,
  };
}

function detail(overrides: Partial<PlanningTaskDetail> = {}): PlanningTaskDetail {
  return {
    ...task(),
    subtasks: [],
    description: '',
    blocked_reason: null,
    definition_of_done: [],
    links: [],
    blockers: [],
    blocking: [],
    events: [],
    ...overrides,
  };
}

describe('DiscussionPlanPanel', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    sessionStorage.clear();
    mocks.discussionPlan.mockResolvedValue(plan());
    mocks.update.mockResolvedValue({});
    mocks.updateDod.mockResolvedValue({});
    mocks.get.mockResolvedValue(detail());
    mocks.proposals.mockResolvedValue({
      proposals: [],
      pending_proposal_count: 0,
      pending_item_count: 0,
    });
    mocks.discussion.mockResolvedValue({
      id: 'disc-1', project_id: null, title: 'Test', agent: 'Codex',
      language: 'fr', participants: [], messages: [], message_count: 0,
    });
    mocks.workspaces.mockResolvedValue([]);
    mocks.participants.mockResolvedValue([]);
    mocks.discussionCampaigns.mockResolvedValue(roomOf(null));
    mocks.discussionLinks.mockResolvedValue([]);
    mocks.detectAgents.mockResolvedValue([]);
    mocks.workerCatalogue.mockResolvedValue({ workers: [codex, ollama, openCode] });
    mocks.profiles.mockResolvedValue([]);
    mocks.catalog.mockResolvedValue({ targets: [] });
  });

  it('renders the primary objective and compact active timeline', async () => {
    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );
    expect(await screen.findAllByText('Build the panel')).toHaveLength(2);
    expect(screen.getAllByText('KT-1')).toHaveLength(2);
    expect(screen.getByText('planning.progress:0/1')).toBeInTheDocument();
    expect(screen.getAllByTitle('planning.copyTaskId:KT-1')).toHaveLength(2);
  });

  it('shows a task integrated into a feature branch as awaiting its merge, not as done', async () => {
    const active = [
      relation({
        id: 'awaiting', title: 'Integrated task', status: 'in_progress',
        awaiting_merge: { branch: 'autocode/kt-1495', sha: 'abc123' },
      }),
      relation({ id: 'plain', title: 'Plain task', status: 'in_progress' }),
    ];
    mocks.discussionPlan.mockResolvedValue(plan({ primary_objective: null, active }));
    render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

    await screen.findByText('Integrated task');
    expect(screen.getAllByText('planning.status.awaitingMerge:autocode/kt-1495').length).toBeGreaterThan(0);
    expect(screen.queryByText('planning.status.done')).not.toBeInTheDocument();
    expect(screen.getAllByText('planning.status.in_progress').length).toBeGreaterThan(0);
  });

  it('replaces the in-progress indicator with the awaiting-merge chip instead of adding to it', async () => {
    const active = [
      relation({
        id: 'awaiting', title: 'Integrated task', status: 'in_progress',
        awaiting_merge: { branch: 'autocode/kt-1495', sha: 'abc123' },
      }),
    ];
    mocks.discussionPlan.mockResolvedValue(plan({ primary_objective: null, active }));
    const { container } = render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

    await screen.findByText('Integrated task');
    expect(screen.getAllByText('planning.status.awaitingMerge:autocode/kt-1495').length).toBeGreaterThan(0);
    expect(container.querySelector('.plan-task-progress')).toBeNull();
  });

  it('cuts a long branch name in the awaiting-merge pill and keeps the full name on its title', async () => {
    const branch = 'autocode/campaign/kt-1519-tasks-are-marked-done-too-early';
    const active = [
      relation({
        id: 'awaiting', title: 'Integrated task', status: 'in_progress',
        awaiting_merge: { branch, sha: '0123456789abcdef' },
      }),
    ];
    mocks.discussionPlan.mockResolvedValue(plan({ primary_objective: null, active }));
    render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

    await screen.findByText('Integrated task');
    expect(screen.queryByText(`planning.status.awaitingMerge:${branch}`)).not.toBeInTheDocument();
    expect(screen.getAllByText(/^planning\.status\.awaitingMerge:….*done-too-early$/).length).toBeGreaterThan(0);
    expect(screen.getAllByTitle(`${branch} @ 01234567`).length).toBeGreaterThan(0);
  });

  it('opens the explicit linked task even when browser storage is unavailable', async () => {
    const storage = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('storage unavailable'); });
    try {
      const { container } = render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" onClose={vi.fn()} toast={vi.fn()} />);
      await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('task-1'));
      await waitFor(() => expect(container.querySelector('.plan-detail')).not.toBeNull());
      expect(within(container.querySelector<HTMLElement>('.plan-detail')!).getByText('Build the panel')).toBeInTheDocument();
      expect(mocks.create).not.toHaveBeenCalled();
      expect(mocks.update).not.toHaveBeenCalled();
    } finally { storage.mockRestore(); }
  });

  it('renders the selected task description as Markdown with a raw switch', async () => {
    localStorage.clear();
    mocks.get.mockResolvedValue(detail({ description: '## Scope\n\n- panel\n- page' }));
    const { container } = render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" onClose={vi.fn()} toast={vi.fn()} />);
    await waitFor(() => expect(container.querySelector('.plan-detail')).not.toBeNull());
    const selected = container.querySelector<HTMLElement>('.plan-detail')!;
    expect(await within(selected).findByRole('heading', { level: 2, name: 'Scope' })).toBeInTheDocument();
    fireEvent.click(within(selected).getByRole('switch', { name: 'planning.descriptionRawHintReadOnly' }));
    expect(selected.querySelector('pre.task-description-source')?.textContent).toBe('## Scope\n\n- panel\n- page');
    localStorage.clear();
  });

  it('jumps to a worker room straight from the task row', async () => {
    // The shortcut existed only inside the execution detail card, so seeing a
    // worker's discussion meant drilling in first. The row is where someone
    // scanning the plan asks the question.
    const onNavigateDiscussion = vi.fn();
    mocks.discussionLinks.mockResolvedValue([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1',
      task_reference: 'KT-1', task_title: 'Build the panel',
      parent_discussion_id: 'disc-1', sub_discussion_id: 'child-room',
      status: 'Working',
    }]);

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
        toast={vi.fn()}
      />,
    );

    const jump = await screen.findAllByTitle('orch.openSubDiscussion');
    fireEvent.click(jump[0]);
    expect(onNavigateDiscussion).toHaveBeenCalledWith('child-room');
  });

  it('opens a worker room in a new tab on a Ctrl-click, without navigating in the app', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onNavigateDiscussion = vi.fn();
    mocks.discussionLinks.mockResolvedValue([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1',
      task_reference: 'KT-1', task_title: 'Build the panel',
      parent_discussion_id: 'disc-1', sub_discussion_id: 'child-room',
      status: 'Working',
    }]);

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
        toast={vi.fn()}
      />,
    );

    const jump = await screen.findAllByTitle('orch.openSubDiscussion');
    fireEvent.click(jump[0], { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/discussions/child-room`, '_blank', 'noopener,noreferrer');
    expect(onNavigateDiscussion).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('opens a task workspace branch in a new tab on a Ctrl-click, and in the app with its workspace on a plain click', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onNavigateDiscussion = vi.fn();
    mocks.get.mockResolvedValue(detail({
      workspaces: [{
        id: 'workspace-4',
        disc_id: 'disc-4',
        branch: 'feature/kt-142',
        state: 'attached',
        ownership: 'external',
        session_agent_type: 'Codex',
      }],
    }));
    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
        toast={vi.fn()}
      />,
    );

    await screen.findByText('planning.progress:0/1');
    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    const branch = (await screen.findByText('feature/kt-142')).closest('button') as HTMLElement;

    fireEvent.click(branch, { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/discussions/disc-4`, '_blank', 'noopener,noreferrer');
    expect(onNavigateDiscussion).not.toHaveBeenCalled();

    fireEvent.click(branch);
    expect(onNavigateDiscussion).toHaveBeenCalledWith('disc-4', { gitWorkspaceId: 'workspace-4' });
    expect(open).toHaveBeenCalledTimes(1);
    open.mockRestore();
  });

  it('offers no jump for a task that has no worker room', async () => {
    // The affordance must not appear on every row: an unlaunched task has
    // nowhere to go, and a dead control is worse than none.
    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        onNavigateDiscussion={vi.fn()}
        toast={vi.fn()}
      />,
    );

    await screen.findAllByText('Build the panel');
    expect(screen.queryByTitle('orch.openSubDiscussion')).not.toBeInTheDocument();
  });

  it('mounts campaign launch controls in the real discussion plan', async () => {
    mocks.discussionCampaigns.mockResolvedValue(roomOf({
      run: {
        id: 'run-1',
        status: 'active',
        target_branch: 'main',
        allowed_agents: ['Codex'],
        validations: [],
        max_review_rounds: 3,
      },
      candidates: [{
        task: task(),
        plan_position: 0,
        launchable: true,
        reasons: [],
      }],
      principal_attention: {
        active_executions: 0,
        cli_executions: 0,
        awaiting_review: 0,
        awaiting_human: 0,
        ready_tasks: 1,
        actions: [],
      },
    }));

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    fireEvent.click(await screen.findByTestId('orch-launch-KT-1'));
    expect(screen.getByRole('dialog', { name: 'orch.config.title' })).toBeInTheDocument();
  });

  it('shows one solid button, Launch with an agent, for a launchable task (KT-1899)', async () => {
    mocks.discussionCampaigns.mockResolvedValue(roomOf({
      run: {
        id: 'run-1', status: 'active', target_branch: 'main', allowed_agents: ['Codex'],
        validations: [], max_review_rounds: 3,
      },
      candidates: [{ task: task(), plan_position: 0, launchable: true, reasons: [] }],
      principal_attention: {
        active_executions: 0, cli_executions: 0, awaiting_review: 0, awaiting_human: 0, ready_tasks: 1, actions: [],
      },
    }));
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    // The campaign row and the task detail both offer it; only the detail's is solid.
    await waitFor(() => expect(screen.getAllByRole('button', { name: 'orch.launch' })).toHaveLength(2));
    const panel = container.querySelector<HTMLElement>('.plan-panel')!;
    expect(panel).toHaveAttribute('data-solid-scope');
    expectOnePrimary('orch.launch', panel);
    // Quick create stays available, but neutral.
    expect(screen.getByRole('button', { name: 'planning.createAction' })).not.toHaveAttribute('data-variant', 'primary');
  });

  describe('a task of another project (KT-2354)', () => {
    const idle = {
      active_executions: 0, cli_executions: 0, awaiting_review: 0, awaiting_human: 0, ready_tasks: 0, actions: [],
    };
    const sdkTask = { id: 'task-b', reference: 'KT-2', title: 'Document the SDK' };
    // The room's own campaign, in project A: it lists B's task as out of its scope.
    const campaignA = {
      run: {
        id: 'run-a', project_id: 'proj-a', status: 'active', target_branch: 'main',
        allowed_agents: ['Codex'], validations: [], max_review_rounds: 3,
      },
      candidates: [{
        task: task(sdkTask), plan_position: 0, launchable: false,
        reasons: [{ code: 'out_of_scope', detail: 'task does not belong exclusively to the campaign project' }],
      }],
      principal_attention: idle,
    };
    const roomWith = (runsWorkers: boolean) => ({
      campaigns: [campaignA],
      tasks: [{ task_id: 'task-b', project_id: 'proj-b', project_name: 'docs-sdk', runs_workers: runsWorkers }],
      project_names: { 'proj-a': 'docs-api' },
    }) as never;

    beforeEach(() => {
      mocks.discussion.mockResolvedValue({
        id: 'disc-1', project_id: 'proj-a', title: 'Test', agent: 'Codex',
        language: 'fr', participants: [], messages: [], message_count: 0,
      });
      mocks.discussionPlan.mockResolvedValue(plan({
        primary_objective: null,
        active: [relation(sdkTask)],
      }));
      mocks.get.mockResolvedValue(detail(sdkTask));
    });

    it('launches it in a new campaign of its project, on that project\'s default branch', async () => {
      mocks.discussionCampaigns.mockResolvedValue(roomWith(true));
      mocks.gitBranches.mockResolvedValue({ current_branch: 'feature', default_branch: 'develop', branches: [] });
      mocks.createCampaign.mockResolvedValue({
        run: { id: 'run-b', project_id: 'proj-b', target_branch: 'develop', allowed_agents: ['Codex'], validations: [] },
        candidates: [], principal_attention: idle,
      });
      mocks.launch.mockResolvedValue({ execution: { id: 'exec-b' } });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      // A's campaign does not list B's task as refused: it launches elsewhere.
      fireEvent.click(await screen.findByRole('button', { name: 'orch.launch' }));
      expect(screen.queryByTestId('orch-reasons-KT-2')).toBeNull();
      const dialog = screen.getByRole('dialog', { name: 'orch.config.title' });
      expect(within(dialog).getByText('KT-2 · docs-sdk')).toBeInTheDocument();
      await waitFor(() => expect(within(dialog).getByTestId('launch-target-branch')).toHaveValue('develop'));
      expect(mocks.gitBranches).toHaveBeenCalledWith('proj-b');
      expect(mocks.workerCatalogue).toHaveBeenCalledWith('disc-1', 'proj-b');
      await waitFor(() => expect(within(dialog).getByRole('button', { name: 'orch.launch' })).toBeEnabled());
      fireEvent.click(within(dialog).getByRole('button', { name: 'orch.launch' }));

      await waitFor(() => expect(mocks.launch).toHaveBeenCalled());
      expect(mocks.createCampaign).toHaveBeenCalledWith(expect.objectContaining({
        discussion_id: 'disc-1', project_id: 'proj-b', target_branch: 'develop',
      }));
      expect(mocks.launch.mock.calls[0][0]).toBe('run-b');
      expect(mocks.launch.mock.calls[0][1]).toBe('KT-2');
    });

    it('launches it in its project\'s campaign when the room already runs one there', async () => {
      const campaignB = {
        run: { ...campaignA.run, id: 'run-b', project_id: 'proj-b', target_branch: 'develop' },
        candidates: [{ task: task(sdkTask), plan_position: 0, launchable: true, reasons: [] }],
        principal_attention: idle,
      };
      mocks.discussionCampaigns.mockResolvedValue({
        campaigns: [campaignA, campaignB],
        tasks: [{ task_id: 'task-b', project_id: 'proj-b', project_name: 'docs-sdk', runs_workers: true }],
        project_names: { 'proj-a': 'docs-api', 'proj-b': 'docs-sdk' },
      });
      mocks.launch.mockResolvedValue({ execution: { id: 'exec-b' } });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      // Two campaigns: B's names its project (A's has nothing to launch).
      expect(await screen.findByTestId('orch-campaign-project')).toHaveTextContent('docs-sdk');
      fireEvent.click(screen.getByTestId('orch-launch-KT-2'));
      const dialog = screen.getByRole('dialog', { name: 'orch.config.title' });
      await waitFor(() => expect(within(dialog).getByRole('button', { name: 'orch.launch' })).toBeEnabled());
      fireEvent.click(within(dialog).getByRole('button', { name: 'orch.launch' }));

      await waitFor(() => expect(mocks.launch).toHaveBeenCalled());
      expect(mocks.createCampaign).not.toHaveBeenCalled();
      expect(mocks.launch.mock.calls[0][0]).toBe('run-b');
    });

    it('says where to open the project when the room holds no code grant on it', async () => {
      mocks.discussionCampaigns.mockResolvedValue(roomWith(false));
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      expect(await screen.findByTestId('plan-launch-no-code-grant'))
        .toHaveTextContent('orch.launch.noCodeGrant:docs-sdk');
      expect(screen.queryByRole('button', { name: 'orch.launch' })).toBeNull();
    });

    it('names the project of a lone campaign that works outside the room\'s project', async () => {
      const campaignB = {
        run: { ...campaignA.run, id: 'run-b', project_id: 'proj-b', target_branch: 'develop' },
        candidates: [{ task: task(sdkTask), plan_position: 0, launchable: true, reasons: [] }],
        principal_attention: idle,
      };
      mocks.discussionCampaigns.mockResolvedValue({
        campaigns: [campaignB],
        tasks: [{ task_id: 'task-b', project_id: 'proj-b', project_name: 'docs-sdk', runs_workers: true }],
        project_names: { 'proj-b': 'docs-sdk' },
      });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      expect(await screen.findByTestId('orch-campaign-project')).toHaveTextContent('docs-sdk');
    });

    it('says where to open the project even while its campaign is still listed', async () => {
      const campaignB = {
        run: { ...campaignA.run, id: 'run-b', project_id: 'proj-b', target_branch: 'develop' },
        candidates: [{
          task: task(sdkTask), plan_position: 0, launchable: false,
          reasons: [{ code: 'project_scope', detail: 'the room no longer holds a code grant on the campaign\'s project' }],
        }],
        principal_attention: idle,
      };
      mocks.discussionCampaigns.mockResolvedValue({
        campaigns: [campaignA, campaignB],
        tasks: [{ task_id: 'task-b', project_id: 'proj-b', project_name: 'docs-sdk', runs_workers: false }],
        project_names: { 'proj-a': 'docs-api', 'proj-b': 'docs-sdk' },
      });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      expect(await screen.findByTestId('plan-launch-no-code-grant'))
        .toHaveTextContent('orch.launch.noCodeGrant:docs-sdk');
      expect(screen.queryByRole('button', { name: 'orch.launch' })).toBeNull();
    });

    it('does not blame a missing grant for a task with no single project', async () => {
      mocks.discussionCampaigns.mockResolvedValue({
        campaigns: [],
        tasks: [{ task_id: 'task-b', project_id: null, project_name: null, runs_workers: false }],
        project_names: {},
      });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      expect(await screen.findByRole('button', { name: 'orch.launch' })).toBeInTheDocument();
      expect(screen.queryByTestId('plan-launch-no-code-grant')).toBeNull();
    });

    it('prefers its project\'s own campaign to one without a project, as the server does', async () => {
      const unnamed = {
        run: { ...campaignA.run, id: 'run-unnamed', project_id: null },
        candidates: [{ task: task(sdkTask), plan_position: 0, launchable: true, reasons: [] }],
        principal_attention: idle,
      };
      const campaignB = {
        run: { ...campaignA.run, id: 'run-b', project_id: 'proj-b', target_branch: 'develop' },
        candidates: [{ task: task(sdkTask), plan_position: 0, launchable: true, reasons: [] }],
        principal_attention: idle,
      };
      mocks.discussionCampaigns.mockResolvedValue({
        campaigns: [unnamed, campaignB],
        tasks: [{ task_id: 'task-b', project_id: 'proj-b', project_name: 'docs-sdk', runs_workers: true }],
        project_names: { 'proj-b': 'docs-sdk' },
      });
      mocks.launch.mockResolvedValue({ execution: { id: 'exec-b' } });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-b" onClose={vi.fn()} toast={vi.fn()} />);

      fireEvent.click((await screen.findAllByTestId('orch-launch-KT-2'))[0]);
      const dialog = screen.getByRole('dialog', { name: 'orch.config.title' });
      await waitFor(() => expect(within(dialog).getByRole('button', { name: 'orch.launch' })).toBeEnabled());
      fireEvent.click(within(dialog).getByRole('button', { name: 'orch.launch' }));

      await waitFor(() => expect(mocks.launch).toHaveBeenCalled());
      expect(mocks.launch.mock.calls[0][0]).toBe('run-b');
    });
  });

  it('requires one explicit principal proof per DoD before approval', async () => {
    const activeTask = task({ status: 'in_progress' });
    mocks.discussionPlan.mockResolvedValue(plan({
      primary_objective: activeTask,
      active: [relation({ status: 'in_progress' }, { is_primary: true, actionable: false })],
      stats: { ready: 0, blocked: 0, in_progress: 1, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
    }));
    mocks.get.mockResolvedValue(detail({
      status: 'in_progress',
      definition_of_done: [{ id: 'dod-1', sentence: 'The code compiles', completed: false, position: 0, verification: 'worker' }],
    }));
    mocks.discussionLinks.mockResolvedValue([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1',
      task_reference: 'KT-1', task_title: 'Build the panel',
      parent_discussion_id: 'disc-1', sub_discussion_id: 'child-room',
      status: 'AwaitingReview',
    }]);
    mocks.execution.mockResolvedValue({
      lineage: {
        execution: { id: 'exec-1', status: 'AwaitingReview', attempt_no: 2 },
        task_reference: 'KT-1', task_title: 'Build the panel',
        parent_discussion_id: 'disc-1', sub_discussion_id: 'child-room',
        workspace_canonical_path: '/tmp/worker',
      },
      target_branch: 'main',
      definition_of_done: [{ id: 'dod-1', sentence: 'The code compiles', completed: false, position: 0, verification: 'worker' }],
      attempts: [{
        attempt_no: 2,
        delivery: { head_sha: 'abc12345' },
        review: null,
      }],
      validation_runs: [],
      recovery: null,
      usage: {
        duration_ms: 1000, in_app_tokens: 0, in_app_messages: 0,
        in_app_breakdown: null, in_app_cost_unknown_reasons: [],
        in_app_cost_usd: null, in_app_cost_is_partial: false,
        cli_traffic_tokens: null, cli_billable_tokens: null,
        cli_sessions: 0, cli_sessions_measured: 0, cli_sessions_unmeasured: 0,
      },
    });
    mocks.reviewExecution.mockResolvedValue({ verdict: 'approve', execution: {} });

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    fireEvent.click((await screen.findAllByRole('button', { name: 'Build the panel' }))[0]);
    fireEvent.click(await screen.findByTestId('orch-exec-approve'));
    const dialog = screen.getByRole('dialog', { name: 'orch.exec.approve' });
    const submit = within(dialog).getByRole('button', { name: 'orch.exec.approve' });
    expect(submit).toBeDisabled();

    fireEvent.click(within(dialog).getByRole('checkbox', { name: 'The code compiles' }));
    fireEvent.change(within(dialog).getByRole('textbox', { name: 'orch.approveEvidence' }), {
      target: { value: 'cargo test: exit 0' },
    });
    expect(submit).toBeEnabled();
    fireEvent.click(submit);

    await waitFor(() => expect(mocks.reviewExecution.mock.lastCall).toStrictEqual(['exec-1', {
      version: '1',
      task_ref: 'KT-1',
      decision: 'approve',
      reviewed_head_sha: 'abc12345',
      dod_verifications: [{
        dod_id: 'dod-1',
        met: true,
        evidence: 'cargo test: exit 0',
      }],
    }]));
  });

  describe('the execution card (KT-1683)', () => {
    const execution = (status: string) => ({
      lineage: {
        execution: { id: 'exec-1', status, attempt_no: 1, interrupted_from_status: null },
        task_reference: 'KT-1', task_title: 'Build the panel',
        parent_discussion_id: 'disc-1', sub_discussion_id: 'child-room', workspace_canonical_path: '/tmp/worker',
      },
      target_branch: 'main', definition_of_done: [], attempts: [], validation_runs: [], recovery: null,
      usage: {
        duration_ms: 1000, in_app_tokens: 0, in_app_messages: 0, in_app_breakdown: null, in_app_cost_unknown_reasons: [],
        in_app_cost_usd: null, in_app_cost_is_partial: false, cli_traffic_tokens: null, cli_billable_tokens: null,
        cli_sessions: 0, cli_sessions_measured: 0, cli_sessions_unmeasured: 0,
      },
    });
    const withExecution = (status: string) => {
      mocks.discussionLinks.mockResolvedValue([{
        execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1', task_title: 'Build the panel',
        parent_discussion_id: 'disc-1', sub_discussion_id: 'child-room', status,
      }]);
      mocks.execution.mockResolvedValue(execution(status));
    };

    it('opens the decision asked from a review notice on arrival', async () => {
      withExecution('AwaitingReview');
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" initialExecutionAction="request_changes" toast={vi.fn()} />);
      const dialog = await screen.findByRole('dialog', { name: 'orch.exec.requestChanges' });
      expect(screen.queryByRole('dialog', { name: 'orch.exec.approve' })).toBeNull();

      mocks.reviewExecution.mockResolvedValueOnce({ verdict: 'request_changes', execution: {} });
      fireEvent.change(within(dialog).getByRole('textbox'), { target: { value: '  Add a test  ' } });
      fireEvent.click(within(dialog).getByRole('button', { name: 'orch.exec.requestChanges' }));
      await waitFor(() => expect(mocks.reviewExecution.mock.lastCall).toStrictEqual(['exec-1', {
        version: '1', task_ref: 'KT-1', decision: 'request_changes', comment: 'Add a test',
      }]));
    });

    it('does not open a decision the execution no longer allows', async () => {
      withExecution('Working');
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" initialExecutionAction="approve" toast={vi.fn()} />);
      expect(await screen.findByTestId('orch-exec-stop')).toBeInTheDocument();
      expect(screen.queryByRole('dialog', { name: 'orch.exec.approve' })).toBeNull();
      // KT-2301 — and says why, instead of dropping the request in silence.
      expect(await screen.findByText('orch.decision.noLongerAllowed:Working')).toBeInTheDocument();
    });

    // KT-2301 — an approve keeps the execution id the card's detail is keyed on.
    it('shows the new status without Approve once an approve succeeds', async () => {
      withExecution('AwaitingReview');
      let reviewed = false;
      mocks.execution.mockImplementation(async () => ({
        ...execution(reviewed ? 'Integrating' : 'AwaitingReview'),
        attempts: [{ attempt_no: 1, delivery: { head_sha: 'abc12345' }, review: null }],
      }));
      mocks.reviewExecution.mockImplementation(async () => { reviewed = true; return { verdict: 'approve', execution: {} }; });
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" toast={vi.fn()} />);
      fireEvent.click(await screen.findByTestId('orch-exec-approve'));
      const dialog = screen.getByRole('dialog', { name: 'orch.exec.approve' });
      fireEvent.click(within(dialog).getByRole('button', { name: 'orch.exec.approve' }));
      await waitFor(() => expect(screen.getByTestId('orch-exec-status')).toHaveTextContent('orch.exec.status.integrating'));
      expect(screen.queryByTestId('orch-exec-approve')).toBeNull();
    });

    it('stops through a confirmation that says what is kept', async () => {
      withExecution('AwaitingReview');
      mocks.cancelExecution.mockResolvedValue({});
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" toast={vi.fn()} />);
      fireEvent.click(await screen.findByTestId('orch-exec-stop'));
      const dialog = screen.getByRole('alertdialog', { name: 'orch.stopTitle:KT-1' });
      expect(dialog).toHaveTextContent('orch.stopConfirm');
      fireEvent.click(within(dialog).getByRole('button', { name: 'orch.stopAction' }));
      await waitFor(() => expect(mocks.cancelExecution).toHaveBeenCalledWith('exec-1', expect.any(String)));
      expect(screen.queryByRole('alertdialog')).toBeNull();
    });

    it('offers to launch the task again once its execution was stopped', async () => {
      withExecution('Cancelled');
      render(<DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" toast={vi.fn()} />);
      // The button shows once the task is selected; the card waits for its execution to load.
      expect(await screen.findByTestId('orch-exec-card')).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'orch.launch' })).toBeInTheDocument();
    });
  });

  it('refreshes an open plan in the background', async () => {
    vi.useFakeTimers();
    try {
      render(
        <DiscussionPlanPanel
          discussionId="disc-1"
          onClose={vi.fn()}
          toast={vi.fn()}
        />,
      );
      await act(async () => {
        await Promise.resolve();
      });
      expect(mocks.discussionPlan).toHaveBeenCalledTimes(1);

      await act(async () => {
        vi.advanceTimersByTime(5_000);
        await Promise.resolve();
      });
      expect(mocks.discussionPlan).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('searches reassignment targets and clears the previous model only after selecting a new target', async () => {
    mocks.discussionCampaigns.mockResolvedValue(roomOf({ run: { allowed_agents: ['Codex', 'Ollama'] }, candidates: [], principal_attention: {} }));
    mocks.discussionLinks.mockResolvedValue([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
      task_title: 'Build the panel', parent_discussion_id: 'disc-1', sub_discussion_id: null, status: 'Working',
    }]);
    mocks.execution.mockResolvedValue({
      lineage: { execution: { id: 'exec-1', status: 'Working', attempt_no: 1, worker_agent_type: 'Codex', worker_model: 'saved-override' }, task_reference: 'KT-1', task_title: 'Build the panel', parent_discussion_id: 'disc-1', sub_discussion_id: null, workspace_canonical_path: null },
      target_branch: 'main', definition_of_done: [], attempts: [], validation_runs: [], recovery: null,
      usage: { duration_ms: 0, in_app_tokens: 0, in_app_messages: 0, in_app_breakdown: null, in_app_cost_unknown_reasons: [], in_app_cost_usd: null, in_app_cost_is_partial: false, cli_traffic_tokens: null, cli_billable_tokens: null, cli_sessions: 0, cli_sessions_measured: 0, cli_sessions_unmeasured: 0 },
    });
    mocks.catalog.mockResolvedValue({ targets: [] });
    render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

    fireEvent.click((await screen.findAllByRole('button', { name: 'Build the panel' }))[0]);
    fireEvent.click(await screen.findByTestId('orch-exec-reassign'));
    const dialog = screen.getByRole('dialog', { name: 'orch.exec.reassign' });
    expect(within(dialog).getByRole('combobox', { name: 'wiz.model' })).toHaveValue('⚠ saved-override');

    fireEvent.click(await within(dialog).findByRole('button', { name: 'orch.config.agent' }));
    const search = screen.getByRole('searchbox', { name: 'agentPicker.search' });
    fireEvent.change(search, { target: { value: 'olla' } });
    fireEvent.click(screen.getByRole('menuitem', { name: 'Ollama' }));
    await waitFor(() => expect(within(dialog).getByRole('button', { name: 'orch.config.agent' })).toHaveTextContent('Ollama'));
    expect(within(dialog).getByRole('combobox', { name: 'wiz.model' })).toHaveValue('');

    await waitFor(() => expect(within(dialog).getByRole('button', { name: 'orch.exec.reassign' })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole('button', { name: 'orch.exec.reassign' }));
    await waitFor(() => expect(mocks.reassignExecution).toHaveBeenCalledWith('exec-1', {
      target: ollama.worker, model: null, profile_id: null,
    }, 'Réassignation demandée depuis le panneau d’orchestration'));
  });

  it('extends an escalated execution at its review-round limit from the panel (KT-1345)', async () => {
    mocks.discussionCampaigns.mockResolvedValue(roomOf({ run: { allowed_agents: ['Codex'] }, candidates: [], principal_attention: {} }));
    mocks.discussionLinks.mockResolvedValue([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
      task_title: 'Build the panel', parent_discussion_id: 'disc-1', sub_discussion_id: null, status: 'Escalated',
    }]);
    mocks.execution.mockResolvedValue({
      lineage: { execution: { id: 'exec-1', status: 'Escalated', attempt_no: 1, review_rounds: 4, max_review_rounds: 3, worker_agent_type: 'Codex', worker_model: null }, task_reference: 'KT-1', task_title: 'Build the panel', parent_discussion_id: 'disc-1', sub_discussion_id: null, workspace_canonical_path: null },
      target_branch: 'main', definition_of_done: [], attempts: [], validation_runs: [], recovery: null,
      usage: { duration_ms: 0, in_app_tokens: 0, in_app_messages: 0, in_app_breakdown: null, in_app_cost_unknown_reasons: [], in_app_cost_usd: null, in_app_cost_is_partial: false, cli_traffic_tokens: null, cli_billable_tokens: null, cli_sessions: 0, cli_sessions_measured: 0, cli_sessions_unmeasured: 0 },
    });
    mocks.extendReviewRounds.mockResolvedValue({ max_review_rounds: 5, reoffered_to_worker: true });
    render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

    fireEvent.click((await screen.findAllByRole('button', { name: 'Build the panel' }))[0]);
    expect(await screen.findByTestId('orch-exec-rounds')).toHaveTextContent('4 / 3');
    fireEvent.click(await screen.findByTestId('orch-exec-extend'));
    expect(screen.getByTestId('orch-extend-current')).toHaveTextContent('orch.extend.current:4/3');
    fireEvent.change(screen.getByTestId('orch-extend-by'), { target: { value: '2' } });
    fireEvent.click(screen.getByTestId('orch-extend-confirm'));
    await waitFor(() => expect(mocks.extendReviewRounds).toHaveBeenCalledWith(
      'exec-1', 2, expect.stringContaining('Limite de tours'),
    ));
    await waitFor(() => expect(screen.queryByTestId('orch-extend-form')).not.toBeInTheDocument());
  });

  it('keeps a reassignment model override when its target is not changed', async () => {
    mocks.discussionCampaigns.mockResolvedValue(roomOf({ run: { allowed_agents: ['Codex'] }, candidates: [], principal_attention: {} }));
    mocks.discussionLinks.mockResolvedValue([{
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
      task_title: 'Build the panel', parent_discussion_id: 'disc-1', sub_discussion_id: null, status: 'Working',
    }]);
    mocks.execution.mockResolvedValue({
      lineage: { execution: { id: 'exec-1', status: 'Working', attempt_no: 1, worker_agent_type: 'Codex', worker_model: 'saved-override' }, task_reference: 'KT-1', task_title: 'Build the panel', parent_discussion_id: 'disc-1', sub_discussion_id: null, workspace_canonical_path: null },
      target_branch: 'main', definition_of_done: [], attempts: [], validation_runs: [], recovery: null,
      usage: { duration_ms: 0, in_app_tokens: 0, in_app_messages: 0, in_app_breakdown: null, in_app_cost_unknown_reasons: [], in_app_cost_usd: null, in_app_cost_is_partial: false, cli_traffic_tokens: null, cli_billable_tokens: null, cli_sessions: 0, cli_sessions_measured: 0, cli_sessions_unmeasured: 0 },
    });
    render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

    fireEvent.click((await screen.findAllByRole('button', { name: 'Build the panel' }))[0]);
    fireEvent.click(await screen.findByTestId('orch-exec-reassign'));
    const dialog = screen.getByRole('dialog', { name: 'orch.exec.reassign' });
    expect(dialog.querySelector('label label')).toBeNull();
    expect(within(dialog).getByRole('combobox', { name: 'wiz.model' })).toHaveValue('⚠ saved-override');

    await waitFor(() => expect(within(dialog).getByRole('button', { name: 'orch.exec.reassign' })).toBeEnabled());
    fireEvent.click(within(dialog).getByRole('button', { name: 'orch.exec.reassign' }));
    await waitFor(() => expect(mocks.reassignExecution).toHaveBeenCalledWith('exec-1', {
      target: { kind: 'agent', agent_type: 'Codex' }, model: 'saved-override', profile_id: null,
    }, 'Réassignation demandée depuis le panneau d’orchestration'));
  });

  it('moves a task between active and later without recreating it', async () => {
    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );
    fireEvent.click(await screen.findByTitle('planning.moveLater'));
    await waitFor(() => expect(mocks.linkDiscussion).toHaveBeenCalledWith('task-1', {
      discussion_id: 'disc-1',
      placement: 'later',
      is_primary: true,
    }));
  });

  it('quick-creates a todo and links it as the first primary objective', async () => {
    const empty = plan({
      primary_objective: null,
      active: [],
      later: [],
      total_active: 0,
    });
    const created = task({ id: 'task-new', reference: 'KT-2', title: 'New task' });
    mocks.discussionPlan.mockResolvedValue(empty);
    mocks.create.mockResolvedValue(created);
    mocks.linkDiscussion.mockResolvedValue(plan({
      primary_objective: created,
      active: [
        relation(created, { is_primary: true }),
      ],
    }));

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );
    const input = await screen.findByPlaceholderText('planning.quickCreate');
    fireEvent.change(input, { target: { value: 'New task' } });
    fireEvent.keyDown(input, { key: 'Enter' });

    await waitFor(() => expect(mocks.create).toHaveBeenCalledWith({
      title: 'New task',
      status: 'todo',
    }));
    expect(mocks.linkDiscussion).toHaveBeenCalledWith('task-new', {
      discussion_id: 'disc-1',
      placement: 'active',
      is_primary: true,
    });
  });

  it('checks a task by changing its global status to done', async () => {
    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );
    const check = await screen.findByLabelText('planning.markDone');
    fireEvent.click(check);
    await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', {
      status: 'done',
    }));
    expect(mocks.discussionPlan).toHaveBeenCalledTimes(2);
  });

  it('checks a Definition of Done item and shows its updated progress', async () => {
    const initial = detail({
      definition_of_done: [{
        id: 'dod-1',
        sentence: 'Ship the focused test',
        completed: false,
        position: 0,
        verification: 'worker',
      }],
    });
    const updated = detail({
      definition_of_done: [{
        id: 'dod-2',
        sentence: 'Ship the focused test',
        completed: true,
        position: 0,
        verification: 'worker',
      }],
    });
    mocks.get.mockResolvedValueOnce(initial).mockResolvedValue(updated);
    mocks.updateDod.mockResolvedValue(updated);
    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );
    await screen.findByText('planning.progress:0/1');
    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    const dod = await screen.findByLabelText('planning.checkDod:Ship the focused test');
    fireEvent.click(dod);
    await waitFor(() => expect(mocks.updateDod).toHaveBeenCalledWith(
      'task-1',
      'dod-1',
      { completed: true },
    ));
    expect(await screen.findByText(/planning\.definitionOfDone · 1\/1/)).toBeInTheDocument();
  });

  it('asks for the proof of a post-integration criterion and sends it with the tick (KT-1931)', async () => {
    const item = { id: 'dod-live', sentence: 'Seen on a live run', completed: false, position: 0, verification: 'post_integration' as const };
    const initial = detail({ definition_of_done: [item] });
    const updated = detail({ definition_of_done: [{ ...item, completed: true, evidence: 'run 42 ended green' }] });
    mocks.get.mockResolvedValueOnce(initial).mockResolvedValue(updated);
    mocks.updateDod.mockResolvedValue(updated);
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    await screen.findByText('planning.progress:0/1');
    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    const dod = await screen.findByLabelText('planning.checkDod:Seen on a live run');

    fireEvent.click(dod);
    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
    expect(screen.queryByTestId('dod-evidence-prompt')).not.toBeInTheDocument();
    expect(mocks.updateDod).not.toHaveBeenCalled();

    fireEvent.click(dod);
    const confirm = screen.getByRole('button', { name: 'planning.dodEvidenceConfirm' });
    expect(confirm).toBeDisabled();
    fireEvent.change(screen.getByPlaceholderText('planning.dodEvidencePlaceholder'), { target: { value: ' run 42 ended green ' } });
    fireEvent.click(confirm);
    await waitFor(() => expect(mocks.updateDod).toHaveBeenCalledWith(
      'task-1',
      'dod-live',
      { completed: true, evidence: 'run 42 ended green' },
    ));
    expect(await screen.findByText(/planning\.definitionOfDone · 1\/1/)).toBeInTheDocument();
    expect(screen.queryByTestId('dod-evidence-prompt')).not.toBeInTheDocument();
  });

  it('expands and collapses the bounded current and actionable task lists', async () => {
    const blockedCurrent = relation({
      id: 'current-blocked',
      reference: 'KT-9',
      title: 'Current but blocked',
      status: 'in_progress',
      blocker_count: 1,
    }, {
      position: 0,
      active_blockers: [{
        id: 'blocker-current',
        reference: 'KT-8',
        title: 'Current blocker',
        status: 'todo',
        project_ids: [],
        discussion_ids: [],
      }],
      actionable: false,
    });
    const current = Array.from({ length: 4 }, (_, index) => relation({
      id: `current-${index}`,
      reference: `KT-${index + 10}`,
      title: `Current ${index + 1}`,
      status: 'in_progress',
    }, {
      position: index,
      actionable: false,
    }));
    const ready = Array.from({ length: 7 }, (_, index) => relation({
      id: `ready-${index}`,
      reference: `KT-${index + 20}`,
      title: `Ready ${index + 1}`,
    }, {
      position: index + current.length,
      actionable: true,
    }));
    mocks.discussionPlan.mockResolvedValue(plan({
      primary_objective: null,
      active: [blockedCurrent, ...current, ...ready],
      total_active: 12,
      stats: {
        ready: 7,
        blocked: 3,
        in_progress: 4,
        awaiting_merge: 0,
        ideas: 1,
        done: 3,
        later: 6,
      },
    }));

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    expect(await screen.findByText('Current 1')).toBeInTheDocument();
    expect(screen.getByText('Current 3')).toBeInTheDocument();
    expect(screen.queryByText('Current but blocked')).not.toBeInTheDocument();
    expect(screen.queryByText('Current 4')).not.toBeInTheDocument();
    const moreCurrent = screen.getByRole('button', { name: 'planning.moreCurrent:1' });
    expect(moreCurrent).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(moreCurrent);
    expect(screen.getByText('Current 4')).toBeInTheDocument();
    const collapseCurrent = screen.getByRole('button', { name: 'planning.collapseCurrent' });
    expect(collapseCurrent).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(collapseCurrent);
    expect(screen.queryByText('Current 4')).not.toBeInTheDocument();
    expect(screen.getByText('Ready 1')).toBeInTheDocument();
    expect(screen.getByText('Ready 5')).toBeInTheDocument();
    expect(screen.queryByText('Ready 6')).not.toBeInTheDocument();
    const moreReady = screen.getByRole('button', { name: 'planning.moreReady:2' });
    fireEvent.click(moreReady);
    expect(screen.getByText('Ready 6')).toBeInTheDocument();
    expect(screen.getByText('Ready 7')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'planning.collapseReady' }));
    expect(screen.queryByText('Ready 6')).not.toBeInTheDocument();
    expect(screen.getByText('planning.focusReady:7')).toBeInTheDocument();
    expect(screen.getByText('planning.focusBlocked:3')).toBeInTheDocument();
    expect(screen.getByText('planning.focusDone:3')).toBeInTheDocument();
    expect(screen.getByText('planning.focusIdeas:1')).toBeInTheDocument();
    expect(screen.getByText('planning.focusLater:6')).toBeInTheDocument();
  });

  it('promotes a task into Up next when its final dependency is completed', async () => {
    const blocker: PlanningDependencySummary = {
      id: 'blocker-1',
      reference: 'KT-90',
      title: 'External blocker',
      status: 'todo',
      project_ids: [],
      discussion_ids: ['disc-other'],
    };
    const waiting = relation({
      id: 'waiting',
      reference: 'KT-91',
      title: 'Waiting task',
      blocker_count: 1,
    }, {
      active_blockers: [blocker],
      actionable: false,
    });
    const unblocked = relation({
      id: 'waiting',
      reference: 'KT-91',
      title: 'Waiting task',
      blocker_count: 0,
    }, {
      actionable: true,
    });
    mocks.discussionPlan
      .mockResolvedValueOnce(plan({
        primary_objective: null,
        active: [waiting],
        stats: { ready: 0, blocked: 1, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
      }))
      .mockResolvedValue(plan({
        primary_objective: null,
        active: [unblocked],
        stats: { ready: 1, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
      }));

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    expect(await screen.findByText('planning.noActionable')).toBeInTheDocument();
    expect(screen.queryByText('Waiting task')).not.toBeInTheDocument();
    window.dispatchEvent(new CustomEvent('kronn:plan-proposals-changed', {
      detail: { discussionId: 'disc-1' },
    }));
    expect(await screen.findByText('Waiting task')).toBeInTheDocument();
    expect(screen.queryByText('planning.noActionable')).not.toBeInTheDocument();
  });

  it('indents only explicitly linked subtasks and keeps orphan parent context', async () => {
    const parent = relation({
      id: 'parent',
      reference: 'KT-100',
      title: 'Linked parent',
    });
    const child = relation({
      id: 'child',
      reference: 'KT-101',
      title: 'Linked child',
      parent_id: 'parent',
      parent_reference: 'KT-100',
      parent_title: 'Linked parent',
    }, {
      position: 1,
    });
    const orphan = relation({
      id: 'orphan',
      reference: 'KT-102',
      title: 'Orphan child',
      parent_id: 'outside-plan',
      parent_reference: 'KT-99',
      parent_title: 'Outside parent',
    }, {
      position: 2,
    });
    mocks.discussionPlan.mockResolvedValue(plan({
      primary_objective: null,
      active: [parent, child, orphan],
      total_active: 3,
      stats: { ready: 3, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
    }));

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    const linkedChild = (await screen.findByText('Linked child')).closest('.plan-task');
    const orphanChild = screen.getByText('Orphan child').closest('.plan-task');
    expect(linkedChild).toHaveAttribute('data-depth', '1');
    expect(orphanChild).toHaveAttribute('data-depth', '0');
    expect(screen.getByText('KT-99 · Outside parent')).toBeInTheDocument();
  });

  it('loads one detail per selection and renders internal and external dependency targets', async () => {
    const internal = relation({
      id: 'task-internal',
      reference: 'KT-200',
      title: 'Internal blocker',
    }, {
      position: 1,
    });
    const selectedDetail = detail({
      blockers: [
        task({
          id: 'task-internal',
          reference: 'KT-200',
          title: 'Internal blocker',
        }),
        task({
          id: 'task-external',
          reference: 'KT-201',
          title: 'External blocker',
          project_ids: ['project-external'],
          discussion_ids: ['disc-external'],
        }),
      ],
      blocking: [
        task({
          id: 'task-blocked',
          reference: 'KT-202',
          title: 'Downstream task',
          status: 'blocked',
        }),
      ],
    });
    mocks.discussionPlan.mockResolvedValue(plan({
      active: [relation({}, { is_primary: true }), internal],
      total_active: 2,
      stats: { ready: 2, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
    }));
    mocks.get
      .mockResolvedValueOnce(selectedDetail)
      .mockResolvedValueOnce(detail({
        id: 'task-internal',
        reference: 'KT-200',
        title: 'Internal blocker',
      }))
      .mockResolvedValueOnce(selectedDetail);
    const onNavigateDiscussion = vi.fn();
    const onNavigateProject = vi.fn();
    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        onNavigateDiscussion={onNavigateDiscussion}
        onNavigateProject={onNavigateProject}
        toast={vi.fn()}
      />,
    );

    await screen.findByText('planning.progress:0/2');
    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    expect(await screen.findByText('planning.blockedBy')).toBeInTheDocument();
    expect(mocks.get).toHaveBeenCalledTimes(1);
    expect(screen.getByText('planning.blocks')).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText('planning.selectDependency:Internal blocker'));
    await waitFor(() => expect(mocks.get).toHaveBeenLastCalledWith('task-internal'));
    expect(mocks.get).toHaveBeenCalledTimes(2);

    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    await screen.findByLabelText('planning.openDependencyDiscussion:External blocker');
    fireEvent.click(screen.getByLabelText('planning.openDependencyDiscussion:External blocker'));
    fireEvent.click(screen.getByLabelText('planning.openDependencyProject:External blocker'));
    expect(onNavigateDiscussion).toHaveBeenCalledWith('disc-external');
    expect(onNavigateProject).toHaveBeenCalledWith('project-external');
  });

  it('keeps task mutations available in the selected detail', async () => {
    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    await screen.findByText('planning.progress:0/1');
    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    await screen.findByLabelText('planning.taskActions');
    fireEvent.click(screen.getAllByText('planning.markDone').at(-1) as HTMLElement);
    await waitFor(() => expect(mocks.update).toHaveBeenCalledWith('task-1', {
      status: 'done',
    }));
    fireEvent.click(screen.getByText('planning.removePrimary'));
    await waitFor(() => expect(mocks.linkDiscussion).toHaveBeenCalledWith('task-1', {
      discussion_id: 'disc-1',
      placement: 'active',
      is_primary: false,
    }));
  });

  it('keeps the all-tasks search when switching back to Focus', async () => {
    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    await screen.findByText('planning.progress:0/1');
    fireEvent.click(screen.getByText('planning.allView'));
    const search = screen.getByPlaceholderText('planning.allSearchPlaceholder');
    fireEvent.change(search, { target: { value: 'KT-1' } });
    fireEvent.click(screen.getByText('planning.focusView'));
    expect(screen.queryByPlaceholderText('planning.allSearchPlaceholder')).not.toBeInTheDocument();
    fireEvent.click(screen.getByText('planning.allView'));
    expect(screen.getByPlaceholderText('planning.allSearchPlaceholder')).toHaveValue('KT-1');
  });

  describe('in-progress view', () => {
    beforeEach(() => {
      // Give the real virtual list a viewport: jsdom has no layout by default.
      vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
        const height = this.classList.contains('plan-all-scroll') ? 480 : 60;
        return { height, width: 320, top: 0, left: 0, right: 320, bottom: height, x: 0, y: 0, toJSON: () => ({}) };
      });
      vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(480);
      // @tanstack/virtual-core 3.22 sizes the viewport from clientHeight.
      vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockImplementation(function (this: HTMLElement) {
        return this.classList.contains('plan-all-scroll') ? 480 : 60;
      });
      vi.stubGlobal('ResizeObserver', class {
        private callback: ResizeObserverCallback;
        constructor(callback: ResizeObserverCallback) { this.callback = callback; }
        observe(element: Element) {
          this.callback([{ target: element, contentRect: element.getBoundingClientRect() } as ResizeObserverEntry], this as unknown as ResizeObserver);
        }
        unobserve() {}
        disconnect() {}
      });
    });

    afterEach(() => {
      vi.restoreAllMocks();
      vi.unstubAllGlobals();
    });

    it('shows an accessible activity indicator only for in-progress tasks in Focus and All', async () => {
      const active = ['in_progress', 'todo', 'blocked', 'done', 'archived', 'idea'].map((status, index) => relation({
        id: `status-${index}`, title: `Task ${status}`, status: status as PlanningTaskSummary['status'],
      }));
      mocks.discussionPlan.mockResolvedValue(plan({ primary_objective: null, active }));
      render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);

      await screen.findByText('Task in_progress');
      expect(screen.getAllByRole('img', { name: 'planning.status.in_progress' })).toHaveLength(1);
      fireEvent.click(screen.getByRole('button', { name: 'planning.allView' }));
      const rows = await screen.findAllByRole('option');
      expect(rows).toHaveLength(6);
      for (const row of rows) {
        expect(within(row).queryAllByRole('img', { name: 'planning.status.in_progress' }))
          .toHaveLength(row.textContent?.includes('Task in_progress') ? 1 : 0);
      }
    });

    it('includes all ongoing tasks, including blocked and Later relations, independently of summary chips', async () => {
      const current = Array.from({ length: 4 }, (_, index) => relation({
        id: `current-${index}`, title: `Current ${index}`, status: 'in_progress',
      }));
      current[0].active_blockers = [task({ id: 'dependency' })];
      current[0].task.blocker_count = 1;
      const later = relation({ id: 'later-current', title: 'Later current', status: 'in_progress' }, { placement: 'later' });
      mocks.discussionPlan.mockResolvedValue(plan({
        primary_objective: null,
        active: [...current, relation({ title: 'Unstarted task' })],
        later: [later, relation({ id: 'later-todo', title: 'Later todo' }, { placement: 'later' })],
        stats: { ready: 1, blocked: 1, in_progress: 3, awaiting_merge: 0, ideas: 0, done: 0, later: 2 },
      }));
      render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);
      fireEvent.click(await screen.findByLabelText('planning.filterBlocked'));
      const ongoing = screen.getByRole('button', { name: 'planning.status.in_progress' });
      fireEvent.click(ongoing);

      expect(ongoing).toHaveAttribute('aria-pressed', 'true');
      expect(screen.getByLabelText('planning.filterBlocked')).toHaveAttribute('aria-pressed', 'false');
      const list = screen.getByRole('listbox', { name: 'planning.status.in_progress' });
      expect(within(list).getAllByRole('option')).toHaveLength(5);
      expect(within(list).getByText('Current 0')).toBeInTheDocument();
      expect(within(list).getByText('Current 3')).toBeInTheDocument();
      expect(within(list).getByText('Later current')).toBeInTheDocument();
      expect(screen.queryByText('Unstarted task')).not.toBeInTheDocument();
      expect(screen.queryByText('Later todo')).not.toBeInTheDocument();

      fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'Later current' } });
      expect(within(list).getAllByRole('option')).toHaveLength(1);
      fireEvent.click(within(list).getByRole('option'));
      await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('later-current'));
    });

    it('restores the selected view after reopening and does not share it with another room', async () => {
      const props = { onClose: vi.fn(), toast: vi.fn() };
      const first = render(<DiscussionPlanPanel discussionId="disc-1" {...props} />);
      fireEvent.click(await screen.findByRole('button', { name: 'planning.status.in_progress' }));
      first.unmount();
      const second = render(<DiscussionPlanPanel discussionId="disc-1" {...props} />);
      expect(await screen.findByRole('button', { name: 'planning.status.in_progress' })).toHaveAttribute('aria-pressed', 'true');
      expect(screen.getByText('planning.allEmpty')).toBeInTheDocument();
      second.unmount();
      render(<DiscussionPlanPanel discussionId="disc-2" {...props} />);
      expect(await screen.findByRole('button', { name: 'planning.focusView' })).toHaveAttribute('aria-pressed', 'true');
    });

    it('updates membership and indicators on refresh while keeping an empty status filter selected', async () => {
      const running = relation({ id: 'running', title: 'Finishing task', status: 'in_progress' });
      mocks.discussionPlan.mockResolvedValue(plan({ primary_objective: null, active: [running] }));
      render(<DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />);
      fireEvent.click(await screen.findByRole('button', { name: 'planning.status.in_progress' }));
      expect(screen.getByText('Finishing task')).toBeInTheDocument();
      mocks.discussionPlan.mockResolvedValue(plan({
        primary_objective: null, active: [relation({ id: 'running', title: 'Finishing task', status: 'done' })],
      }));
      act(() => window.dispatchEvent(new CustomEvent('kronn:plan-proposals-changed', { detail: { discussionId: 'disc-1' } })));
      expect(await screen.findByText('planning.allEmpty')).toBeInTheDocument();
      expect(screen.queryByText('Finishing task')).not.toBeInTheDocument();
      expect(screen.queryByRole('img', { name: 'planning.status.in_progress' })).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'planning.status.in_progress' })).toHaveAttribute('aria-pressed', 'true');

      mocks.discussionPlan.mockResolvedValue(plan({ primary_objective: null, active: [running] }));
      act(() => window.dispatchEvent(new CustomEvent('kronn:plan-proposals-changed', { detail: { discussionId: 'disc-1' } })));
      expect(await screen.findByText('Finishing task')).toBeInTheDocument();
      expect(screen.getByRole('img', { name: 'planning.status.in_progress' })).toBeInTheDocument();
    });
  });

  it('uses summary chips as reversible filters for the complete plan', async () => {
    const ready = relation({
      id: 'task-ready',
      reference: 'KT-301',
      title: 'Ready task',
    }, {
      actionable: true,
    });
    const blocked = relation({
      id: 'task-blocked',
      reference: 'KT-302',
      title: 'Blocked task',
      status: 'blocked',
    }, {
      position: 1,
      actionable: false,
    });
    const completed = relation({
      id: 'task-done',
      reference: 'KT-303',
      title: 'Completed task',
      status: 'done',
    }, {
      position: 2,
      actionable: false,
    });
    const later = relation({
      id: 'task-later',
      reference: 'KT-304',
      title: 'Later task',
    }, {
      placement: 'later',
      actionable: false,
    });
    mocks.discussionPlan.mockResolvedValue(plan({
      primary_objective: null,
      active: [ready, blocked, completed],
      later: [later],
      total_active: 3,
      completed_active: 1,
      stats: { ready: 1, blocked: 1, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 1, later: 1 },
    }));

    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    const blockedFilter = await screen.findByLabelText('planning.filterBlocked');
    fireEvent.click(blockedFilter);
    expect(blockedFilter).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByPlaceholderText('planning.allSearchPlaceholder')).toBeInTheDocument();
    expect(container.querySelector('.plan-panel-list')).toHaveAttribute('data-view-mode', 'all');
    await waitFor(() => expect(screen.getByRole('listbox')).toHaveAttribute(
      'aria-activedescendant',
      'plan-all-option-task-blocked',
    ));

    fireEvent.click(blockedFilter);
    expect(blockedFilter).toHaveAttribute('aria-pressed', 'false');

    const laterFilter = screen.getByLabelText('planning.filterLater');
    fireEvent.click(laterFilter);
    expect(laterFilter).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByPlaceholderText('planning.allSearchPlaceholder')).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('listbox')).toHaveAttribute(
      'aria-activedescendant',
      'plan-all-option-task-later',
    ));
  });

  it('names every button of the view, the list and the open task detail (KT-1884)', async () => {
    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );
    const unnamed = () => [...container.querySelectorAll<HTMLElement>('button')]
      .filter(button => !(button.getAttribute('aria-label') ?? '').trim()
        && !(button.getAttribute('aria-labelledby') ?? '').trim()
        && !(button.textContent ?? '').trim()
        && !(button.getAttribute('title') ?? '').trim())
      .map(button => button.outerHTML.slice(0, 120));

    await screen.findByText('planning.progress:0/1');
    // The quick-create submit, icon only.
    expect(screen.getByRole('button', { name: 'planning.createAction' })).toBeInTheDocument();
    for (const button of container.querySelectorAll('button')) expect(button).toHaveAccessibleName();
    expect(unnamed()).toEqual([]);

    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    await screen.findByLabelText('planning.taskActions');
    const detailClose = screen.getByRole('button', { name: 'planning.closeTaskDetail' });
    expect(detailClose.closest('.plan-detail-head')).not.toBeNull();
    for (const button of container.querySelectorAll('button')) expect(button).toHaveAccessibleName();
    expect(unnamed()).toEqual([]);

    fireEvent.click(detailClose);
    await waitFor(() => expect(container.querySelector('.plan-detail')).toBeNull());
  });

  it('keeps the selected task detail outside the independently scrollable plan list', async () => {
    const { container } = render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    await screen.findByText('planning.progress:0/1');
    fireEvent.click(container.querySelector('.plan-task-open') as HTMLElement);
    await screen.findByLabelText('planning.taskActions');

    const body = container.querySelector<HTMLElement>('.plan-panel-body');
    const list = container.querySelector<HTMLElement>('.plan-panel-list');
    const selectedDetail = container.querySelector<HTMLElement>('.plan-detail');
    expect(body).toHaveAttribute('data-detail-open', 'true');
    expect(list?.parentElement).toBe(body);
    expect(selectedDetail?.parentElement).toBe(body);
    expect(list).not.toContainElement(selectedDetail);
  });

  it('shows the durable proposal inbox and accepts one item idempotently', async () => {
    mocks.proposals.mockResolvedValue({
      proposals: [{
        id: 'proposal:message-1:0',
        discussion_id: 'disc-1',
        source_message_id: 'message-1',
        fence_index: 0,
        aggregate_state: 'pending',
        items: [{
          id: 'proposal:message-1:0:item:0',
          item_index: 0,
          action: 'create',
          payload: { title: 'Ship the inbox' },
          state: 'pending',
        }],
        created_at: '2026-07-26T00:00:00Z',
        updated_at: '2026-07-26T00:00:00Z',
      }],
      pending_proposal_count: 1,
      pending_item_count: 1,
    });
    mocks.decideProposalItem.mockResolvedValue({
      item: {
        id: 'proposal:message-1:0:item:0',
        item_index: 0,
        action: 'create',
        payload: { title: 'Ship the inbox' },
        state: 'accepted',
        result_task_id: 'task-new',
      },
      aggregate_state: 'applied',
    });

    render(
      <DiscussionPlanPanel
        discussionId="disc-1"
        onClose={vi.fn()}
        toast={vi.fn()}
      />,
    );

    expect(await screen.findByText('planning.proposalInbox')).toBeInTheDocument();
    expect(screen.getByText('Ship the inbox')).toBeInTheDocument();
    fireEvent.click(screen.getByText('planning.acceptProposal'));
    await waitFor(() => expect(mocks.decideProposalItem).toHaveBeenCalledWith(
      'proposal:message-1:0',
      'proposal:message-1:0:item:0',
      expect.objectContaining({
        decision: 'accept',
        idempotency_key: expect.any(String),
      }),
    ));
  });
  it('shows who is on each task without opening it, and the execution worker too', async () => {
    mocks.discussionPlan.mockResolvedValue(plan({
      active: [relation({
        assignees: [
          {
            kind: 'cli',
            agent_type: 'Codex',
            cli_session_id: 12,
            cli_ordinal: 2,
            role: 'owner',
            source: 'manual',
          },
          {
            kind: 'cli',
            agent_type: 'ClaudeCode',
            cli_session_id: 21,
            cli_ordinal: 1,
            role: 'owner',
            source: 'execution',
            tier: 'reasoning',
            execution_id: 'exec-1',
            execution_status: 'Working',
          },
        ],
      })],
    }));
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />,
    );

    await screen.findByText('planning.progress:0/1');
    const chips = container.querySelectorAll('.plan-task [data-testid="task-assignees"] .task-assignee');
    expect(chips).toHaveLength(2);
    // Two CLIs of one provider stay readable as such: the room ordinal shows.
    expect(chips[0].textContent).toContain('Codex planning.assignee.cliShort 2');
    expect(chips[1].getAttribute('data-source')).toBe('execution');
    expect(chips[1].getAttribute('aria-label')).toContain('planning.assignee.runningWorker');
    expect(chips[1].getAttribute('aria-label')).toContain('disc.tier.reasoning');
    expect(mocks.get).not.toHaveBeenCalled();
  });

  it('assigns a joined CLI from the plan quick menu and refreshes the plan', async () => {
    mocks.participants.mockResolvedValue([{
      id: 12,
      disc_id: 'disc-1',
      agent_type: 'Codex',
      status: 'active',
      cli_ordinal: 2,
    }]);
    mocks.assign.mockResolvedValue(detail());
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    await screen.findByText('planning.progress:0/1');
    const plansBefore = mocks.discussionPlan.mock.calls.length;

    fireEvent.click(container.querySelector('.task-assignee-trigger') as HTMLElement);
    const reviewer = await screen.findByRole('button', {
      name: 'planning.assignee.setRole:Codex planning.assignee.cli 2/planning.assignee.role.reviewer',
    });
    fireEvent.click(reviewer);

    await waitFor(() => expect(mocks.assign).toHaveBeenCalledWith('task-1', {
      assignee: {
        kind: 'cli',
        agent_type: 'Codex',
        cli_session_id: 12,
        connection_id: null,
        role: 'reviewer',
      },
    }));
    await waitFor(() => expect(mocks.discussionPlan.mock.calls.length).toBeGreaterThan(plansBefore));
  });

  it('unassigns by pressing the active role again, and never touches an execution worker', async () => {
    mocks.participants.mockResolvedValue([{
      id: 12,
      disc_id: 'disc-1',
      agent_type: 'Codex',
      status: 'active',
      cli_ordinal: 1,
    }, {
      id: 21,
      disc_id: 'disc-1',
      agent_type: 'ClaudeCode',
      status: 'active',
      cli_ordinal: 1,
    }]);
    mocks.unassign.mockResolvedValue(detail());
    mocks.discussionPlan.mockResolvedValue(plan({
      active: [relation({
        assignees: [
          { kind: 'cli', agent_type: 'Codex', cli_session_id: 12, cli_ordinal: 1, role: 'owner', source: 'manual' },
          { kind: 'cli', agent_type: 'ClaudeCode', cli_session_id: 21, cli_ordinal: 1, role: 'owner', source: 'execution' },
        ],
      })],
    }));
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    await screen.findByText('planning.progress:0/1');

    fireEvent.click(container.querySelector('.task-assignee-trigger') as HTMLElement);
    const worker = await screen.findByRole('button', {
      name: 'planning.assignee.setRole:Claude Code planning.assignee.cli/planning.assignee.role.reviewer',
    });
    fireEvent.click(worker);
    expect(mocks.assign).not.toHaveBeenCalled();
    expect(mocks.unassign).not.toHaveBeenCalled();

    const owner = screen.getByRole('button', {
      name: 'planning.assignee.setRole:Codex planning.assignee.cli/planning.assignee.role.owner',
    });
    expect(owner.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(owner);
    await waitFor(() => expect(mocks.unassign).toHaveBeenCalledWith('task-1', {
      assignee: {
        kind: 'cli',
        agent_type: 'Codex',
        cli_session_id: 12,
        connection_id: null,
        role: null,
      },
    }));
  });

  it('assigns and unassigns from the task sheet, which follows the answer', async () => {
    // The sheet picker is the same component as the quick menu in another
    // layout (variant="inline": open, no popover): it must write the same
    // calls and refresh the sheet it sits in.
    const codex = {
      kind: 'cli' as const,
      agent_type: 'Codex' as const,
      cli_session_id: 12,
      cli_ordinal: 1,
      role: 'owner' as const,
      source: 'manual' as const,
    };
    mocks.participants.mockResolvedValue([{
      id: 12, disc_id: 'disc-1', agent_type: 'Codex', status: 'active', cli_ordinal: 1,
    }]);
    // The backend is the source of truth: after a write, a reload of the task
    // (the plan refresh re-reads the open sheet) returns what the write did.
    mocks.assign.mockImplementation(async () => {
      mocks.get.mockResolvedValue(detail({ assignees: [codex] }));
      return detail({ assignees: [codex] });
    });
    mocks.unassign.mockImplementation(async () => {
      mocks.get.mockResolvedValue(detail({ assignees: [] }));
      return detail({ assignees: [] });
    });
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    await waitFor(() => expect(container.querySelector('.plan-detail')).not.toBeNull());
    const sheet = container.querySelector<HTMLElement>('.plan-detail')!;

    // Inline: the choices are there without opening anything.
    const ownerName = 'planning.assignee.setRole:Codex planning.assignee.cli/planning.assignee.role.owner';
    const owner = await within(sheet).findByRole('button', { name: ownerName });
    expect(sheet.querySelector('.task-assignee-popover')).toBeNull();
    expect(sheet.querySelector('[data-testid="task-assignees"]')).toBeNull();
    expect(owner.getAttribute('aria-pressed')).toBe('false');

    fireEvent.click(owner);
    await waitFor(() => expect(mocks.assign).toHaveBeenCalledWith('task-1', {
      assignee: {
        kind: 'cli',
        agent_type: 'Codex',
        cli_session_id: 12,
        connection_id: null,
        role: 'owner',
      },
    }));
    // The sheet shows the assignee the backend returned, no reopen needed.
    await waitFor(() => expect(
      sheet.querySelectorAll('[data-testid="task-assignees"] .task-assignee'),
    ).toHaveLength(1));
    await waitFor(() => expect(
      within(sheet).getByRole('button', { name: ownerName }).getAttribute('aria-pressed'),
    ).toBe('true'));

    fireEvent.click(within(sheet).getByRole('button', { name: ownerName }));
    await waitFor(() => expect(mocks.unassign).toHaveBeenCalledWith('task-1', {
      assignee: {
        kind: 'cli',
        agent_type: 'Codex',
        cli_session_id: 12,
        connection_id: null,
        role: null,
      },
    }));
    await waitFor(() => expect(
      sheet.querySelector('[data-testid="task-assignees"]'),
    ).toBeNull());
    expect(mocks.assign).toHaveBeenCalledTimes(1);
  });

  it('offers a Custom discussion agent with its connection, so the backend accepts it', async () => {
    mocks.discussion.mockResolvedValue({
      id: 'disc-1', project_id: null, title: 'Test', agent: 'Custom', connection_id: 'conn-7',
      language: 'fr', participants: [], messages: [], message_count: 0,
    });
    mocks.assign.mockResolvedValue(detail());
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    await waitFor(() => expect(container.querySelector('.plan-detail')).not.toBeNull());
    const sheet = container.querySelector<HTMLElement>('.plan-detail')!;

    fireEvent.click(await within(sheet).findByRole('button', {
      name: 'planning.assignee.setRole:Custom/planning.assignee.role.owner',
    }));

    await waitFor(() => expect(mocks.assign).toHaveBeenCalledWith('task-1', {
      assignee: {
        kind: 'discussion_agent',
        agent_type: 'Custom',
        cli_session_id: null,
        connection_id: 'conn-7',
        role: 'owner',
      },
    }));
  });

  it('does not offer a Custom discussion agent that has no connection', async () => {
    // Offering it would be a button that can only answer with a 4xx.
    mocks.discussion.mockResolvedValue({
      id: 'disc-1', project_id: null, title: 'Test', agent: 'Custom', connection_id: null,
      language: 'fr', participants: [], messages: [], message_count: 0,
    });
    const { container } = render(
      <DiscussionPlanPanel discussionId="disc-1" initialTaskId="task-1" onClose={vi.fn()} toast={vi.fn()} />,
    );
    await waitFor(() => expect(container.querySelector('.plan-detail')).not.toBeNull());
    const sheet = container.querySelector<HTMLElement>('.plan-detail')!;

    expect(await within(sheet).findByText('planning.assignee.noCandidates')).toBeInTheDocument();
    expect(within(sheet).queryByRole('button', {
      name: /planning\.assignee\.setRole:Custom/,
    })).toBeNull();
  });
});
