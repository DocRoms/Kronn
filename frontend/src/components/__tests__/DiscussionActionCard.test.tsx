import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DiscussionAction, DiscussionActionValue } from '../../types/generated';

const mocks = vi.hoisted(() => ({
  list: vi.fn(),
  get: vi.fn(),
  cancel: vi.fn(),
  launch: vi.fn(),
}));

const catalog = vi.hoisted(() => ({
  getWorkflow: vi.fn(),
  detect: vi.fn(),
  getRun: vi.fn((): Promise<unknown> => Promise.reject(new Error('no run'))),
  resumeRun: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussionActions: mocks,
  workflows: { get: catalog.getWorkflow, getRun: catalog.getRun, resumeRun: catalog.resumeRun },
  agents: { detect: catalog.detect },
  config: { getAgentAccess: () => Promise.resolve({}) },
  runsApi: {
    outcome: vi.fn(() => Promise.resolve({ discussion_count: 0, discussions: [] })),
    discussionOutcome: vi.fn((id: string) => Promise.resolve({ discussion_count: 1, discussions: [{ id, title: 'Result', agent: 'ClaudeCode', agent_status: 'answered', answer_excerpt: null, answer_truncated: false, answered_at: null, diagnostic: null, updated_at: '2026-09-18T10:00:00Z' }] })),
  },
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}.${count === 1 ? 'one' : 'other'}:${[count, ...args].join('/')}`,
  }),
}));
// The shared catalogue selectors (KT-630) as plain controls, so a test can drive them.
vi.mock('../AgentSwitchPicker', () => ({
  AgentSwitchPicker: ({ currentAgent, availableAgents, onChange, ariaLabel }: {
    currentAgent: string; availableAgents: string[]; onChange: (agent: string) => Promise<void>; ariaLabel: string;
  }) => (
    <select aria-label={ariaLabel} value={currentAgent} onChange={event => void onChange(event.target.value)}>
      {availableAgents.map(agent => <option key={agent} value={agent}>{agent}</option>)}
    </select>
  ),
}));
vi.mock('../ModelCatalogPicker', () => ({
  ModelCatalogPicker: ({ agent, value, onChange, reasoningEffort, onReasoningChange }: {
    agent: string; value: string; onChange: (model: string) => void;
    reasoningEffort: string; onReasoningChange: (effort: string) => void;
  }) => (
    <>
      <input aria-label={`model for ${agent}`} value={value} onChange={event => onChange(event.target.value)} />
      <input aria-label={`effort for ${agent}`} value={reasoningEffort} onChange={event => onReasoningChange(event.target.value)} />
    </>
  ),
}));
vi.mock('../RunStatusCard', () => ({
  RunStatusCard: ({ runId }: { runId?: string }) => <div data-testid="run-card">{runId}</div>,
}));

import { DiscussionActionCard } from '../DiscussionActionCard';

function variable(overrides: Partial<DiscussionActionValue> = {}): DiscussionActionValue {
  return {
    name: 'language',
    label: 'Language',
    placeholder: 'Choose a language',
    description: null,
    required: true,
    allow_manual_override: false,
    provenance: 'user_input',
    ...overrides,
  };
}

function action(overrides: Partial<DiscussionAction> = {}): DiscussionAction {
  return {
    id: 'action:msg-1:0',
    discussion_id: 'disc-1',
    source_message_id: 'msg-1',
    fence_index: 0,
    kind: 'quick_prompt',
    target_id: 'qp-1',
    target_name: 'Translate issue',
    project_id: 'project-1',
    project_name: 'Kronn',
    state: 'proposed',
    values: [variable()],
    shared_run_id: null,
    result_discussion_id: null,
    deep_link: null,
    diagnostic: null,
    launched_at: null,
    finished_at: null,
    created_at: '2026-09-01T08:00:00Z',
    updated_at: '2026-09-01T08:00:00Z',
    ...overrides,
  };
}

describe('DiscussionActionCard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    catalog.getRun.mockImplementation(() => Promise.reject(new Error('no run')));
  });

  // KT-2088 — the card of a failed workflow run resumes it from its failed step,
  // only while the run can; a succeeded one stays single-use.
  it('resumes a failed workflow run from its failed step while it can', async () => {
    const failedRun = {
      id: 'run-9', workflow_id: 'wf-9', status: 'Failed', run_type: 'linear', parent_run_id: null,
      state: {
        '__kronn.resumable_failure': JSON.stringify({
          version: 1, step_name: 'second', step_type: 'JsonData', occurrence: 'failure-a',
        }),
      },
    };
    catalog.getRun.mockImplementation(() => Promise.resolve(failedRun));
    catalog.resumeRun.mockResolvedValue({ run_id: 'run-9', new_status: 'Running' });
    const failed = action({ kind: 'workflow', target_id: 'wf-9', state: 'failed', shared_run_id: 'run-9' });
    const running = { ...failed, state: 'running' as const };
    const succeeded = { ...failed, state: 'succeeded' as const };
    mocks.get.mockResolvedValue(running);
    const onChanged = vi.fn();
    const { rerender } = render(
      <DiscussionActionCard action={failed} onChanged={onChanged} onOpenDiscussion={vi.fn()} />,
    );
    expand();
    fireEvent.click(await screen.findByTestId('resume-failed-run'));
    // The request names the failure it read, so it never acts on a later one.
    await waitFor(() => expect(catalog.resumeRun).toHaveBeenCalledWith(
      'run-9', { retry_uncertain_effect: false, failure_occurrence: 'failure-a' },
    ));
    expect(catalog.getRun).toHaveBeenCalledWith('wf-9', 'run-9');
    // The same action id goes up to the card: Running, then Succeeded.
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(running));
    rerender(<DiscussionActionCard action={running} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    expect(screen.queryByTestId('resume-failed-run')).toBeNull();
    expect(screen.getByTestId(`discussion-action-${failed.id}`)).toHaveAttribute('data-detail', 'running');
    rerender(<DiscussionActionCard action={succeeded} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    expect(screen.queryByTestId('resume-failed-run')).toBeNull();
    expect(screen.getByTestId(`discussion-action-${failed.id}`)).toHaveAttribute('data-detail', 'succeeded');
  });

  it('offers no resume for a failed run that cannot resume, nor for a success', async () => {
    catalog.getRun.mockImplementation(() => Promise.resolve({
      id: 'run-9', workflow_id: 'wf-9', status: 'Failed', run_type: 'linear', parent_run_id: null, state: {},
    }));
    const { unmount } = render(
      <DiscussionActionCard
        action={action({ kind: 'workflow', target_id: 'wf-9', state: 'failed', shared_run_id: 'run-9' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    await waitFor(() => expect(catalog.getRun).toHaveBeenCalled());
    expect(screen.queryByTestId('resume-failed-run')).toBeNull();
    unmount();
    catalog.getRun.mockClear();
    render(
      <DiscussionActionCard
        action={action({ kind: 'workflow', target_id: 'wf-9', state: 'succeeded', shared_run_id: 'run-9' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    expect(catalog.getRun).not.toHaveBeenCalled();
    expect(screen.queryByTestId('resume-failed-run')).toBeNull();
  });

  // KT-2088 — a run that did not succeed is not a fulfilled intention; a success is.
  it.each([
    ['failed', true], ['cancelled', true], ['succeeded', false], ['running', false],
  ] as const)('a %s workflow card offers to start again: %s', (state, offered) => {
    catalog.getRun.mockImplementation(() => Promise.resolve(null));
    render(
      <DiscussionActionCard
        action={action({ kind: 'workflow', target_id: 'wf-9', state, shared_run_id: 'run-9' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    expect(screen.queryByTestId('relaunch-run') !== null).toBe(offered);
  });

  // KT-1903 — a proposed card is open; a launched one folds to its disclosure line.
  const expand = () => {
    const line = screen.queryByTestId('thread-card-disclosure');
    if (line?.getAttribute('aria-expanded') === 'false') fireEvent.click(line);
  };

  it('keeps launch human-gated and synchronously prevents a double click', async () => {
    let resolveLaunch!: (value: DiscussionAction) => void;
    mocks.launch.mockReturnValue(new Promise(resolve => { resolveLaunch = resolve; }));
    const onChanged = vi.fn();
    render(<DiscussionActionCard action={action()} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    expand();

    const launch = screen.getByRole('button', { name: /disc\.action\.launch/ });
    expect(launch).toBeDisabled();
    fireEvent.change(screen.getByRole('textbox', { name: 'Language' }), { target: { value: 'fr' } });
    expect(launch).toBeEnabled();
    fireEvent.click(launch);
    fireEvent.click(launch);

    expect(mocks.launch).toHaveBeenCalledTimes(1);
    expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', { variables: { language: 'fr' } });

    resolveLaunch(action({ state: 'launching', values: [variable({ value: 'fr' })] }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
  });

  // KT-1903 — the same launch through the ThreadCard shell: Cancel then
  // Launch on the right, and Ctrl/Cmd+Enter in a field launches.
  it('launches with the same request from Ctrl/Cmd+Enter in a field, Launch last in the footer', async () => {
    mocks.launch.mockResolvedValue(action({ state: 'launching', values: [variable({ value: 'fr' })] }));
    const onChanged = vi.fn();
    render(<DiscussionActionCard action={action()} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    const card = screen.getByTestId('discussion-action-action:msg-1:0');
    expect(card).toHaveAttribute('data-state', 'pending');
    expect(card).toHaveAttribute('data-detail', 'proposed');
    expect(screen.getByRole('region', { name: /Translate issue/ })).toBe(card);
    const footer = [...card.querySelectorAll('.ui-thread-card-footer button')].map(b => b.getAttribute('data-testid'));
    expect(footer).toEqual(['action-card-cancel', 'action-card-launch']);

    const field = screen.getByRole('textbox', { name: 'Language' });
    fireEvent.keyDown(field, { key: 'Enter', ctrlKey: true });
    expect(mocks.launch).not.toHaveBeenCalled();
    fireEvent.change(field, { target: { value: 'fr' } });
    fireEvent.keyDown(field, { key: 'Enter', metaKey: true });
    expect(mocks.launch).toHaveBeenCalledTimes(1);
    expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', { variables: { language: 'fr' } });
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(expect.objectContaining({ state: 'launching' })));
  });

  it('folds a cancelled card as refused and a finished one as resolved', () => {
    const { rerender } = render(
      <DiscussionActionCard action={action({ state: 'cancelled' })} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />,
    );
    const card = screen.getByTestId('discussion-action-action:msg-1:0');
    expect(card).toHaveAttribute('data-state', 'refused');
    expect(card).toHaveTextContent('disc.action.state.cancelled');
    expect(screen.getByTestId('thread-card-disclosure')).toHaveAttribute('aria-expanded', 'false');
    rerender(<DiscussionActionCard action={action({ state: 'failed', diagnostic: 'boom' })} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expect(card).toHaveAttribute('data-state', 'resolved');
    expect(card).toHaveTextContent('disc.action.state.failed');
  });

  // KT-2323 — a launch refused for its agent reads in the interface's language,
  // from the code and values the server stores beside its English sentence.
  it('words a launch refused for a turned-off agent from its code, not the English sentence', async () => {
    const english = 'Workflow not launched, no run was created: step 1 needs Claude Code, which is turned off.';
    mocks.launch.mockResolvedValue(action({
      kind: 'workflow',
      state: 'preflight_failed',
      values: [variable({ value: 'fr' })],
      diagnostic: english,
      diagnostic_code: 'agents_unavailable',
      diagnostic_params: {
        launch: 'workflow',
        agents: 'ClaudeCode',
        turned_off: 'ClaudeCode',
        steps: JSON.stringify([{ step: 'step-1', position: 1, agent: 'ClaudeCode', reviewer: false, turned_off: true }]),
      },
    }));
    catalog.getWorkflow.mockResolvedValue(null);
    const onChanged = vi.fn();
    const { rerender } = render(
      <DiscussionActionCard action={action({ kind: 'workflow' })} onChanged={onChanged} onOpenDiscussion={vi.fn()} />,
    );
    expand();
    fireEvent.change(screen.getByRole('textbox', { name: 'Language' }), { target: { value: 'fr' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(expect.objectContaining({ state: 'preflight_failed' })));
    rerender(<DiscussionActionCard action={onChanged.mock.calls[0][0]} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    expand();

    const alert = await screen.findByText(/agentLaunch\.workflowRefused/);
    expect(alert).toHaveTextContent(
      'agentLaunch.workflowRefused:agentLaunch.stepLine:wiz.stepPosition:1/agentLaunch.notEnabled:Claude Code',
    );
    expect(screen.queryByText(english)).not.toBeInTheDocument();
  });

  // KT-2339 B2 — a launch refused on the workflow's configuration reads from its code too.
  it('words a launch refused on a foreach or a disabled sub-workflow from its code', () => {
    const english = 'Workflow not launched, no run was created: step SubWorkflow « review_each » runs a foreach…';
    const { rerender } = render(
      <DiscussionActionCard
        action={action({
          kind: 'workflow', state: 'preflight_failed', diagnostic: english,
          diagnostic_code: 'sub_workflow_foreach_needs_worktree', diagnostic_params: { step: 'review_each' },
        })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    expect(screen.getByTestId('action-card-diagnostic')).toHaveTextContent('refusal.subWorkflowForeachNeedsWorktree:review_each');
    expect(screen.queryByText(english)).not.toBeInTheDocument();
    rerender(
      <DiscussionActionCard
        action={action({
          kind: 'workflow', state: 'preflight_failed', diagnostic: english,
          diagnostic_code: 'sub_workflow_child_disabled', diagnostic_params: { step: 'review_each', child: 'Revue', child_id: 'c1' },
        })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    expect(screen.getByTestId('action-card-diagnostic')).toHaveTextContent('refusal.subWorkflowChildDisabled:review_each/Revue');
  });

  // KT-1516 — a launch refused at its workflow's run limit was never started:
  // no preparation failed, so its chip does not say one did.
  it('labels a launch refused at the run limit as not started, and only that refusal', () => {
    const refused = (diagnostic_code: string, diagnostic_params: Record<string, string>) => (
      <DiscussionActionCard
        action={action({ kind: 'workflow', state: 'preflight_failed', diagnostic: 'Refused.', diagnostic_code, diagnostic_params })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />
    );
    const chip = () => document.querySelector('.ui-thread-card-state');
    const { rerender } = render(refused('concurrency_limit_reached', { active: '1', max: '1', run: '5d917cf0' }));
    expect(chip()).toHaveTextContent('disc.action.state.notStarted');
    rerender(refused('sub_workflow_child_disabled', { step: 'review_each', child: 'Revue', child_id: 'c1' }));
    expect(chip()).toHaveTextContent('disc.action.state.preflight_failed');
  });

  it('shows agent suggestions as editable and can restore the original value', () => {
    render(
      <DiscussionActionCard
        action={action({
          values: [variable({
            provenance: 'agent_suggestion',
            value: 'fr',
            suggested_value: 'fr',
            suggested_by: '@claude-cli',
          })],
        })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    const input = screen.getByRole('textbox', { name: 'Language' });
    expect(input).toHaveValue('fr');
    expect(screen.getByText('disc.action.suggestedBy:@claude-cli')).toBeInTheDocument();
    fireEvent.change(input, { target: { value: 'en' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.restoreSuggestion/ }));
    expect(input).toHaveValue('fr');
  });

  it('shows a placeholder as an example, never as the value it would send', () => {
    render(
      <DiscussionActionCard
        action={action({ values: [
          variable({ name: 'banc', label: 'Banc', placeholder: 'ollama', required: false }),
          variable({ name: 'delay', label: 'Delay', placeholder: 'ex. 30 min', required: false }),
          variable({ name: 'source', label: 'Source', placeholder: 'Saisissez la phrase source…', required: false }),
        ] })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    const banc = screen.getByRole('textbox', { name: 'Banc' });
    expect(banc).toHaveAttribute('placeholder', 'disc.action.placeholderExample:ollama');
    expect(banc).toHaveValue('');
    // Already an example, or an instruction: left as its author wrote it.
    expect(screen.getByRole('textbox', { name: 'Delay' })).toHaveAttribute('placeholder', 'ex. 30 min');
    expect(screen.getByRole('textbox', { name: 'Source' })).toHaveAttribute('placeholder', 'Saisissez la phrase source…');
  });

  it('keeps project environment references masked and read-only', () => {
    render(
      <DiscussionActionCard
        action={action({ values: [variable({
          provenance: 'project_env',
          source_ref: '<env.PROJECT_TOKEN>',
        })] })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
    expect(screen.getByText(/PROJECT_TOKEN/)).toBeInTheDocument();
  });

  /// KT-1024 — only editable values are fields; Kronn-resolved ones fold into one line.
  it('renders editable values as fields and folds the resolved ones into one closed line', () => {
    render(
      <DiscussionActionCard
        action={action({ values: [
          variable(),
          variable({ name: 'suggested', label: 'Suggested', provenance: 'agent_suggestion', value: 'x', suggested_value: 'x' }),
          variable({ name: 'token', label: 'Token', provenance: 'project_env', source_ref: '<env.TOKEN>', description: 'API token' }),
          variable({ name: 'branch', label: 'Branch', provenance: 'kronn_context', source_ref: 'git.branch' }),
        ] })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    const fields = screen.getAllByRole('textbox');
    expect(fields).toHaveLength(2);
    fields.forEach(field => expect(field).toBeEnabled());
    expect(document.querySelector('input:disabled')).toBeNull();
    const resolved = screen.getByTestId('action-card-resolved');
    expect(resolved.tagName).toBe('DETAILS');
    expect(resolved).not.toHaveAttribute('open');
    expect(resolved.querySelector('summary')).toHaveTextContent('disc.action.resolvedValues.other:2');
    expect(resolved).toHaveTextContent('Token');
    expect(resolved).toHaveTextContent('API token');
    expect(resolved).toHaveTextContent('disc.action.projectEnv:<env.TOKEN>');
    expect(resolved).toHaveTextContent('disc.action.kronnContext:git.branch');
  });

  // KT-2307 — a button asks only for its own fields; the rest is told, never typed or sent.
  it('shows what a button does not ask for as resolved, and does not send it', () => {
    render(
      <DiscussionActionCard
        action={action({ values: [
          variable({ value: 'fr' }),
          variable({ name: 'images', label: 'Images', required: false, unlisted: true }),
          variable({
            name: 'soft', label: 'Soft purge', required: false, unlisted: true, value: 'yes',
            control: { type: 'select', options: [{ value: 'yes', label: 'Yes, softly', enabled: true }] },
          }),
          variable({ name: 'region', label: 'Region', provenance: 'kronn_context', source_ref: 'git.branch', allow_manual_override: true, unlisted: true }),
        ] })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    expect(screen.getAllByRole('textbox')).toHaveLength(1);
    expect(screen.queryByRole('combobox')).not.toBeInTheDocument();
    const resolved = screen.getByTestId('action-card-resolved');
    expect(resolved).toHaveTextContent('Imagesdisc.action.unlistedEmpty');
    expect(resolved).toHaveTextContent('disc.action.unlistedDefault:Yes, softly');
    expect(resolved).toHaveTextContent('disc.action.kronnContext:git.branch');
    fireEvent.click(screen.getByTestId('action-card-launch'));
    expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', { variables: { language: 'fr' } });
  });

  it('shows no resolved line when every value is editable', () => {
    render(<DiscussionActionCard action={action()} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expand();
    expect(screen.queryByTestId('action-card-resolved')).not.toBeInTheDocument();
  });

  it('lets an operator override an allow_manual_override environment value, and never requires it', async () => {
    mocks.launch.mockResolvedValue(action({ state: 'launching' }));
    const onChanged = vi.fn();
    render(
      <DiscussionActionCard
        action={action({ values: [variable({
          name: 'token',
          label: 'Token',
          provenance: 'project_env',
          source_ref: '<env.PROJECT_TOKEN>',
          allow_manual_override: true,
          required: true,
        })] })}
        onChanged={onChanged}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expand();
    const input = screen.getByRole('textbox', { name: 'Token' });
    expect(input).not.toBeDisabled();
    expect(screen.queryByTestId('action-card-resolved')).not.toBeInTheDocument();
    // An override-eligible env value is never a blocking requirement — Kronn
    // still resolves it when the launcher leaves the field blank.
    expect(screen.queryByText('Token *')).not.toBeInTheDocument();
    const launch = screen.getByRole('button', { name: /disc\.action\.launch/ });
    expect(launch).toBeEnabled();

    fireEvent.change(input, { target: { value: 'operator-override' } });
    fireEvent.click(launch);
    expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', { variables: { token: 'operator-override' } });
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(expect.objectContaining({ state: 'launching' })));
  });

  it('cancels an untouched proposal and opens the durable result discussion', async () => {
    const cancelled = action({ state: 'cancelled', finished_at: '2026-09-01T08:01:00Z' });
    mocks.cancel.mockResolvedValue(cancelled);
    const onChanged = vi.fn();
    const onOpenDiscussion = vi.fn();
    const view = render(
      <DiscussionActionCard action={action()} onChanged={onChanged} onOpenDiscussion={onOpenDiscussion} />,
    );
    expand();
    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
    await waitFor(() => expect(mocks.cancel).toHaveBeenCalledWith('action:msg-1:0'));

    view.rerender(
      <DiscussionActionCard
        action={action({ state: 'succeeded', result_discussion_id: 'disc-result' })}
        onChanged={onChanged}
        onOpenDiscussion={onOpenDiscussion}
      />,
    );
    // Resolved: folded to its line until it is opened.
    expand();
    fireEvent.click(await screen.findByRole('button', { name: /disc\.action\.openDiscussion/ }));
    expect(onOpenDiscussion).toHaveBeenCalledWith('disc-result');
    // A fence is one intention: a discussion card is never relaunched.
    expect(screen.queryByTestId('action-card-relaunch')).not.toBeInTheDocument();
  });

  // The card's own `discussion-action-card__open` button never renders once a
  // result discussion exists (the outcome panel takes over), so the result is
  // opened from the outcome panel inside the expanded card.
  it('opens the result discussion address in a new tab on a Ctrl-click', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onOpenDiscussion = vi.fn();
    render(
      <DiscussionActionCard
        action={action({ state: 'succeeded', result_discussion_id: 'disc-result' })}
        onChanged={vi.fn()}
        onOpenDiscussion={onOpenDiscussion}
      />,
    );
    expand();
    fireEvent.click(await screen.findByTestId('run-outcome-open'), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(
      `${window.location.origin}/discussions/disc-result`, '_blank', 'noopener,noreferrer',
    );
    expect(onOpenDiscussion).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('renders the shared run deep-link card after a QA/QE/Workflow launch', () => {
    render(
      <DiscussionActionCard
        action={action({ kind: 'workflow', state: 'running', shared_run_id: 'run-42' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('run-card')).not.toBeInTheDocument();
    expand();
    expect(screen.getByTestId('run-card')).toHaveTextContent('run-42');
  });
});

/// KT-582 — the guard that refused a card aimed at another project is gone.
/// Naming the project it will run in is the condition for having lifted it.
describe('DiscussionActionCard — where it runs', () => {
  it('names the target project on the card', () => {
    render(
      <DiscussionActionCard
        action={action({ project_name: 'DOCROMS_WEB' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.getByTestId('action-card-project')).toHaveTextContent('DOCROMS_WEB');
  });

  /// A project deleted after the proposal returns no name. The card still
  /// renders — losing the card would lose the trace of what was proposed.
  it('renders without the chip when the project has no name', () => {
    render(
      <DiscussionActionCard
        action={action({ project_name: null })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('action-card-project')).toBeNull();
    // The card itself survives: losing it would lose the trace of what was
    // proposed, which is the opposite of the point.
    expect(screen.getByRole('heading', { name: /Translate issue/ })).toBeInTheDocument();
  });
});

/// KT-1025 — a workflow launch card lists its Agent steps and can change their
/// agent for this launch only; without a change the request is unchanged.
describe('DiscussionActionCard — step agents', () => {
  const draftId = '11111111-1111-4111-8111-111111111111';
  const shipId = '22222222-2222-4222-8222-222222222222';

  beforeEach(() => {
    vi.clearAllMocks();
    catalog.getWorkflow.mockResolvedValue({
      id: 'wf-1',
      steps: [
        { id: draftId, name: 'draft', step_type: { type: 'Agent' }, agent: 'ClaudeCode', agent_settings: { model: 'opus', reasoning_effort: 'high' } },
        { id: 'gate', name: 'review', step_type: { type: 'Gate' }, agent: 'ClaudeCode' },
        { id: shipId, name: 'ship', step_type: { type: 'Agent' }, agent: 'Codex' },
      ],
    });
    catalog.detect.mockResolvedValue([
      { agent_type: 'ClaudeCode', enabled: true, installed: true, runtime_available: false },
      { agent_type: 'Codex', enabled: true, installed: true, runtime_available: false },
      { agent_type: 'Vibe', enabled: false, installed: true, runtime_available: false },
    ]);
    mocks.launch.mockResolvedValue(action({ kind: 'workflow', state: 'launching' }));
  });

  const workflowAction = () => action({ kind: 'workflow', target_id: 'wf-1', values: [] });
  // KT-1903 — a proposed card is open; a launched one folds to its disclosure line.
  const expand = () => {
    const line = screen.queryByTestId('thread-card-disclosure');
    if (line?.getAttribute('aria-expanded') === 'false') fireEvent.click(line);
  };
  const launch = () => fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));

  it('lists only the Agent steps with their planned agent, folded, and launches unchanged without a change', async () => {
    render(<DiscussionActionCard action={workflowAction()} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expand();
    const details = await screen.findByTestId('action-card-step-agents');
    expect(details.tagName).toBe('DETAILS');
    expect(details).not.toHaveAttribute('open');
    expect(details.querySelector('summary')).toHaveTextContent('disc.action.stepAgents.summary:2');
    expect(screen.getByTestId(`step-agent-${draftId}`)).toHaveTextContent('disc.action.stepAgents.planned:Claude Code · opus · high');
    expect(screen.queryByText('review')).not.toBeInTheDocument();
    // Only agents the run preflight accepts are offered.
    const picker = screen.getByRole('combobox', { name: 'disc.action.stepAgents.agentFor:draft' });
    expect(Array.from((picker as HTMLSelectElement).options).map(option => option.value)).toEqual(['ClaudeCode', 'Codex']);

    launch();
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledTimes(1));
    expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', { variables: {} });
  });

  it('sends the changed agent for that step only, a new agent starting from its default model', async () => {
    render(<DiscussionActionCard action={workflowAction()} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expand();
    fireEvent.change(await screen.findByRole('combobox', { name: 'disc.action.stepAgents.agentFor:draft' }), { target: { value: 'Codex' } });
    expect(screen.getByTestId('action-card-step-agents').querySelector('summary')).toHaveTextContent('disc.action.stepAgents.changed:1');
    launch();
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', {
      variables: {},
      step_agents: { [draftId]: { agent: 'Codex' } },
    }));
  });

  it('keeps the planned agent and effort when only the model changes, and forgets a change put back', async () => {
    render(<DiscussionActionCard action={workflowAction()} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expand();
    const model = await screen.findByRole('textbox', { name: 'model for ClaudeCode' });
    fireEvent.change(model, { target: { value: 'sonnet' } });
    fireEvent.change(screen.getByRole('textbox', { name: 'effort for Codex' }), { target: { value: 'low' } });
    launch();
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', {
      variables: {},
      step_agents: {
        [draftId]: { agent: 'ClaudeCode', model: 'sonnet', reasoning_effort: 'high' },
        [shipId]: { agent: 'Codex', reasoning_effort: 'low' },
      },
    }));
  });

  it('a reset step goes back to the planned agent and out of the request', async () => {
    mocks.launch.mockClear();
    render(<DiscussionActionCard action={workflowAction()} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expand();
    fireEvent.change(await screen.findByRole('combobox', { name: 'disc.action.stepAgents.agentFor:ship' }), { target: { value: 'ClaudeCode' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.stepAgents\.reset/ }));
    expect(screen.getByRole('combobox', { name: 'disc.action.stepAgents.agentFor:ship' })).toHaveValue('Codex');
    launch();
    await waitFor(() => expect(mocks.launch).toHaveBeenCalledWith('action:msg-1:0', { variables: {} }));
  });

  it('reads no workflow for another kind of action', () => {
    render(<DiscussionActionCard action={action()} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expand();
    expect(catalog.getWorkflow).not.toHaveBeenCalled();
    expect(screen.queryByTestId('action-card-step-agents')).not.toBeInTheDocument();
  });
});
