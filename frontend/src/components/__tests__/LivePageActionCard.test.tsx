import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { LivePageAction } from '../../types/generated';
import { ApiRequestError } from '../../lib/apiRequestError';
import { workflowPath } from '../../lib/routes';

const mocks = vi.hoisted(() => ({
  getAction: vi.fn(),
  cancelAction: vi.fn(),
  launchAction: vi.fn(),
}));

const catalog = vi.hoisted(() => ({
  getWorkflow: vi.fn(),
  detect: vi.fn(),
  autoDisabled: vi.fn(),
  reenable: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussionActions: { get: vi.fn(), cancel: vi.fn(), launch: vi.fn() },
  pages: mocks,
  workflows: { get: catalog.getWorkflow, autoDisabled: catalog.autoDisabled, reenable: catalog.reenable },
  agents: { detect: catalog.detect },
  config: { getAgentAccess: () => Promise.resolve({}) },
}));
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
  ModelCatalogPicker: () => null,
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => args.length > 0 ? `${key}:${args.join('/')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}.${count === 1 ? 'one' : 'other'}:${[count, ...args].join('/')}`,
  }),
}));
vi.mock('../RunStatusCard', () => ({
  RunStatusCard: ({ runId }: { runId?: string }) => <div data-testid="run-card">{runId}</div>,
}));

import { LivePageActionCard } from '../LivePageActionCard';

function action(overrides: Partial<LivePageAction> = {}): LivePageAction {
  return {
    id: 'page-action:page-1:ticket',
    live_page_id: 'page-1',
    live_page_revision_id: 'rev-1',
    action_ref: 'ticket',
    kind: 'quick_exec',
    target_id: 'qe-1',
    target_name: 'Open ticket',
    project_id: 'project-1',
    project_name: 'Kronn',
    state: 'proposed',
    values: [{
      name: 'ticket', label: 'Ticket', placeholder: '', description: null,
      required: true, allow_manual_override: false, provenance: 'dynamic_binding',
      source_ref: '<page.dataset.tickets.find(key).id>',
    }],
    shared_run_id: null,
    result_discussion_id: null,
    deep_link: null,
    diagnostic: null,
    launched_at: null,
    finished_at: null,
    created_at: '2026-09-01T08:00:00Z',
    updated_at: '2026-09-01T08:00:00Z',
    stale_source: false, binding_key: null,
    ...overrides,
  };
}

describe('LivePageActionCard', () => {
  beforeEach(() => vi.clearAllMocks());

  it('starts an editable field from the row\'s prefill and launches what the reader edits', async () => {
    mocks.launchAction.mockResolvedValue(action({ state: 'launching' }));
    const debrief = action({ values: [{
      name: 'debrief', label: 'Debrief', placeholder: '', description: null,
      required: false, allow_manual_override: false, provenance: 'user_input',
      source_ref: '<page.dataset.framing.find(key).debrief>',
    }] });
    const { rerender } = render(
      <LivePageActionCard action={debrief} bindings={{ debrief: 'EW-1' }}
        onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />,
    );
    const field = screen.getByRole('textbox', { name: 'Debrief' });
    expect(field).toHaveValue('');
    // The row's values arrive after the card opened.
    rerender(
      <LivePageActionCard action={debrief} bindings={{ debrief: 'EW-1' }} prefill={{ debrief: 'Déjà saisi' }}
        onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />,
    );
    expect(field).toHaveValue('Déjà saisi');
    fireEvent.change(field, { target: { value: 'Déjà saisi, complété' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(mocks.launchAction).toHaveBeenCalledWith(debrief.id, {
      variables: { debrief: 'Déjà saisi, complété' },
      bindings: { debrief: 'EW-1' },
    }));
  });

  // KT-2323 — a Page launch refused for its agent reads in the interface's language,
  // from the code and values the server stores beside its English sentence.
  it('words a Quick Prompt launch refused for a turned-off agent from its code', async () => {
    const english = "Quick Prompt 'Triage' not launched, no discussion was created: Kiro is turned off.";
    const prompt = action({ kind: 'quick_prompt', target_id: 'qp-1', target_name: 'Triage' });
    const refused = action({
      kind: 'quick_prompt', target_id: 'qp-1', target_name: 'Triage', state: 'preflight_failed',
      diagnostic: english,
      diagnostic_code: 'agents_unavailable',
      diagnostic_params: { launch: 'quick_prompt', agents: 'Kiro', turned_off: 'Kiro' },
    });
    mocks.launchAction.mockResolvedValue(refused);
    const onChanged = vi.fn();
    const { rerender } = render(
      <LivePageActionCard action={prompt} bindings={{ ticket: 'KT-538' }} onChanged={onChanged} onOpenDiscussion={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(refused));
    rerender(<LivePageActionCard action={refused} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    const line = screen.queryByTestId('thread-card-disclosure');
    if (line?.getAttribute('aria-expanded') === 'false') fireEvent.click(line);

    expect(await screen.findByText(/agentLaunch\.quickPromptRefused/)).toHaveTextContent(
      'agentLaunch.quickPromptRefused:agentLaunch.notEnabled:Kiro',
    );
    expect(screen.queryByText(english)).not.toBeInTheDocument();
  });

  it('never overwrites what the reader already typed with a late prefill', () => {
    const debrief = action({ values: [{
      name: 'debrief', label: 'Debrief', placeholder: '', description: null,
      required: false, allow_manual_override: false, provenance: 'user_input',
      source_ref: '<page.dataset.framing.find(key).debrief>',
    }] });
    const { rerender } = render(
      <LivePageActionCard action={debrief} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />,
    );
    const field = screen.getByRole('textbox', { name: 'Debrief' });
    fireEvent.change(field, { target: { value: 'Mon texte' } });
    rerender(
      <LivePageActionCard action={debrief} prefill={{ debrief: 'Ancien debrief' }}
        onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />,
    );
    expect(field).toHaveValue('Mon texte');
  });

  it('uses the shared native form and forwards only the dataset row selector', async () => {
    mocks.launchAction.mockResolvedValue(action({ state: 'launching' }));
    render(
      <LivePageActionCard
        action={action()}
        bindings={{ ticket: 'KT-538' }}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );

    // KT-1024 — a Page-resolved value is listed in the folded line, never a greyed field.
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
    const resolved = screen.getByTestId('action-card-resolved');
    expect(resolved).not.toHaveAttribute('open');
    expect(resolved.querySelector('summary')).toHaveTextContent('disc.action.resolvedValues.one:1');
    // The row is named on the card, and its value is still resolved from the Page.
    expect(screen.getByTestId('action-card-row')).toHaveTextContent('KT-538');
    expect(screen.getByText(/dynamicBinding.*KT-538/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(mocks.launchAction).toHaveBeenCalledWith(
      'page-action:page-1:ticket',
      { variables: {}, bindings: { ticket: 'KT-538' } },
    ));
  });

  it('names the row with the Page\'s labels, never its raw markers', () => {
    const bound = (name: string, field: string) => ({
      name, label: name, placeholder: '', description: null, required: true,
      allow_manual_override: false, provenance: 'dynamic_binding' as const,
      source_ref: `<page.dataset.todo.find(id).${field}>`,
    });
    render(
      <LivePageActionCard
        action={action({ kind: 'workflow', target_name: 'Ma Todo — déplacer', values: [
          bound('task', 'id'), bound('before', 'id'), bound('column', 'column'),
        ] })}
        bindings={{ before: '__col_in_progress__', column: '__col_in_progress__', task: 't-42' }}
        bindingLabels={{ task: 'Relire le ticket', before: 'En fin de colonne', column: 'En cours' }}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    const row = screen.getByTestId('action-card-row');
    // In the action's value order, whatever order the click's keys came in.
    expect(row).toHaveTextContent(/^Relire le ticket · En fin de colonne · En cours$/);
    expect(row.textContent).not.toContain('__col_');
    // The selectors stay one hover away, and in the folded list of resolved values.
    expect(row).toHaveAttribute('title', expect.stringContaining('__col_in_progress__'));
    expect(screen.getByText(/dynamicBinding.*En cours \(__col_in_progress__\)/)).toBeInTheDocument();
  });

  it('folds Page-resolved values apart from the fields the reader fills', () => {
    render(
      <LivePageActionCard
        action={action({ values: [
          {
            name: 'debrief', label: 'Debrief', placeholder: '', description: null,
            required: false, allow_manual_override: false, provenance: 'user_input',
          },
          {
            name: 'ticket', label: 'Ticket', placeholder: '', description: 'Clicked row',
            required: true, allow_manual_override: false, provenance: 'dynamic_binding',
            source_ref: '<page.dataset.tickets.find(key).id>',
          },
          {
            name: 'token', label: 'Token', placeholder: '', description: null,
            required: false, allow_manual_override: false, provenance: 'project_env',
            source_ref: '<env.TOKEN>',
          },
        ] })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.getAllByRole('textbox')).toHaveLength(1);
    expect(screen.getByRole('textbox', { name: 'Debrief' })).toBeEnabled();
    const resolved = screen.getByTestId('action-card-resolved');
    expect(resolved.querySelector('summary')).toHaveTextContent('disc.action.resolvedValues.other:2');
    expect(resolved).toHaveTextContent('Ticket');
    expect(resolved).toHaveTextContent('Clicked row');
    expect(resolved).toHaveTextContent('disc.action.projectEnv:<env.TOKEN>');
  });

  it('keeps a terminal action anchored and explains a stale Page revision', () => {
    render(
      <LivePageActionCard
        action={action({ state: 'succeeded', stale_source: true, shared_run_id: 'run-1' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.getByText('disc.action.stalePageSource')).toBeInTheDocument();
    expect(screen.getByTestId('run-card')).toHaveTextContent('run-1');
  });

  it('refuses launch when the proposal was removed from the current Page revision', () => {
    render(
      <LivePageActionCard
        action={action({ state: 'proposed', stale_source: true })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.getByText('disc.action.unavailablePageAction')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /disc\.action\.launch/ })).toBeDisabled();
  });

  it('says the run is starting before it has a run to show', () => {
    render(
      <LivePageActionCard
        action={action({ id: 'page-launch:1', state: 'launching', binding_key: 'ticket=EW-7704' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.getByTestId('action-card-starting')).toHaveTextContent('disc.action.starting');
    expect(screen.queryByTestId('run-card')).not.toBeInTheDocument();
    // Reopened from the button, the card still names its row.
    expect(screen.getByTestId('action-card-row')).toHaveTextContent('EW-7704');
  });

  it('a finished run goes back to its offer to launch the same row again', async () => {
    const offer = action();
    const onChanged = vi.fn();
    render(
      <LivePageActionCard
        action={action({ id: 'page-launch:1', state: 'failed', binding_key: 'ticket=EW-7704', shared_run_id: 'run-1' })}
        offer={offer}
        bindings={{ ticket: 'EW-7704' }}
        onChanged={onChanged}
        onOpenDiscussion={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('action-card-relaunch'));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(offer));
    expect(mocks.launchAction).not.toHaveBeenCalled();
  });

  it('offers no relaunch after a success: it would add a duplicate', () => {
    render(
      <LivePageActionCard
        action={action({ id: 'page-launch:1', state: 'succeeded', binding_key: '', shared_run_id: 'run-1' })}
        offer={action()}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('action-card-relaunch')).not.toBeInTheDocument();
  });

  // KT-1516 — the launch answer carries the refusal: the card says why, never "starting".
  it('a launch refused for a full workflow shows its reason at once and offers a relaunch', async () => {
    const offer = action({ kind: 'workflow', target_id: 'wf-1', target_name: 'Coder', values: [] });
    const refused = {
      ...offer, id: 'page-launch:2', state: 'preflight_failed' as const, binding_key: '',
      diagnostic: 'Concurrency limit reached (1/1). Blocked by: run 5d917cf0 of "Coder" is Running. Actions: open the run, or cancel it.',
      diagnostic_code: 'concurrency_limit_reached',
      diagnostic_params: { active: '1', max: '1', run: '5d917cf0' },
    };
    mocks.launchAction.mockResolvedValue(refused);
    catalog.getWorkflow.mockResolvedValue({ id: 'wf-1', steps: [] });
    catalog.detect.mockResolvedValue([]);
    catalog.autoDisabled.mockResolvedValue([]);
    const onChanged = vi.fn();
    const { rerender } = render(
      <LivePageActionCard action={offer} offer={offer} onChanged={onChanged} onOpenDiscussion={vi.fn()} />,
    );
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(refused));
    rerender(<LivePageActionCard action={refused} offer={offer} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    // Worded in the interface language, never the server's English.
    const diagnostic = screen.getByTestId('action-card-diagnostic');
    expect(diagnostic).toHaveTextContent('refusal.concurrencyLimitReached:1/1 refusal.concurrencyLimitHeldBy:5d917cf0');
    expect(diagnostic).not.toHaveTextContent('Concurrency limit reached');
    expect(document.querySelector('.ui-thread-card-state')).toHaveTextContent('disc.action.state.notStarted');
    expect(screen.queryByTestId('action-card-starting')).not.toBeInTheDocument();
    expect(screen.getByTestId('action-card-relaunch')).toBeInTheDocument();
  });

  // KT-1516 — a launch whose result the server could not read back is never a success.
  it('says a launch result is unknown, puts checking its runs first, and never relaunches it', async () => {
    const offer = action({ kind: 'workflow', target_id: 'wf-1', target_name: 'Coder', values: [] });
    mocks.launchAction.mockRejectedValue(new ApiRequestError(
      'Kronn could not confirm whether this launch of workflow "Coder" started.', 'launch_outcome_unknown',
    ));
    catalog.getWorkflow.mockResolvedValue({ id: 'wf-1', steps: [] });
    catalog.detect.mockResolvedValue([]);
    catalog.autoDisabled.mockResolvedValue([]);
    const onChanged = vi.fn();
    render(<LivePageActionCard action={offer} offer={offer} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    const alert = await screen.findByText('disc.action.outcomeUnknown:Coder');
    expect(alert).toHaveAttribute('role', 'alert');
    // Its run may exist: the main action checks the runs; launching stays possible.
    const viewRuns = screen.getByTestId('action-card-view-runs');
    expect(viewRuns).toHaveClass('ui-thread-card-primary');
    expect(viewRuns).toHaveTextContent('disc.action.viewRuns');
    expect(screen.getByTestId('action-card-launch')).not.toHaveClass('ui-thread-card-primary');
    expect(screen.getByTestId('action-card-launch')).toBeEnabled();
    fireEvent.click(viewRuns);
    expect(window.location.pathname).toBe(workflowPath('wf-1'));
    window.history.replaceState(null, '', '/');
    await new Promise(resolve => setTimeout(resolve, 50));
    expect(mocks.launchAction).toHaveBeenCalledTimes(1);
    expect(onChanged).not.toHaveBeenCalled();
  });

  // KT-1516 — a trusted click whose result is unknown opens the card on the same choice.
  it('opens on checking the runs when a trusted launch of the row has an unknown result', () => {
    const offer = action({ kind: 'workflow', target_id: 'wf-1', target_name: 'Coder', values: [] });
    catalog.getWorkflow.mockResolvedValue({ id: 'wf-1', steps: [] });
    catalog.detect.mockResolvedValue([]);
    catalog.autoDisabled.mockResolvedValue([]);
    render(<LivePageActionCard action={offer} offer={offer} outcomeUnknown onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    expect(screen.getByTestId('action-card-view-runs')).toHaveClass('ui-thread-card-primary');
    expect(screen.getByTestId('action-card-launch')).not.toHaveClass('ui-thread-card-primary');
  });

  it('a retry after a failure keeps what the reader typed', async () => {
    const offer = action({ values: [{
      name: 'title', label: 'Title', placeholder: '', description: null,
      required: true, allow_manual_override: false, provenance: 'user_input',
    }] });
    const failed = { ...offer, id: 'page-launch:1', state: 'preflight_failed' as const, diagnostic: 'workflow_disabled: disabled' };
    mocks.launchAction.mockResolvedValue(failed);
    catalog.autoDisabled.mockResolvedValue([]);
    const onChanged = vi.fn();
    const { rerender } = render(
      <LivePageActionCard action={offer} offer={offer} onChanged={onChanged} onOpenDiscussion={vi.fn()} />,
    );
    fireEvent.change(screen.getByRole('textbox', { name: 'Title' }), { target: { value: 'Carte de recette' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(failed));
    rerender(<LivePageActionCard action={failed} offer={offer} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    fireEvent.click(screen.getByTestId('action-card-relaunch'));
    await waitFor(() => expect(onChanged).toHaveBeenCalledWith(offer));
    rerender(<LivePageActionCard action={offer} offer={offer} onChanged={onChanged} onOpenDiscussion={vi.fn()} />);
    expect(screen.getByRole('textbox', { name: 'Title' })).toHaveValue('Carte de recette');
  });

  it('words a disabled workflow in the UI language and offers to review and enable it', async () => {
    catalog.autoDisabled.mockResolvedValue([{
      id: 'wf-add', name: 'Ma Todo — ajouter', project_id: null, trigger: { type: 'Manual' }, reason: 'imported',
      disabled_at: '2026-12-10T09:00:00Z', disabled_by: 'import', summary: 'imported from an artifact',
      enabled: false, pending_lines: [], unlisted_approvals: 0, sub_workflow_ids: [],
    }]);
    catalog.reenable.mockResolvedValue([]);
    vi.stubGlobal('confirm', vi.fn(() => true));
    render(
      <LivePageActionCard
        action={action({
          id: 'page-launch:1', kind: 'workflow', target_id: 'wf-add', target_name: 'Ma Todo — ajouter',
          state: 'preflight_failed', binding_key: '',
          diagnostic: 'workflow_disabled: this workflow is disabled; a human reviews and enables it in Kronn before it runs',
        })}
        offer={action()}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    const diagnostic = screen.getByTestId('action-card-diagnostic');
    expect(diagnostic).toHaveTextContent('disc.action.diagnostic.workflow_disabled');
    expect(diagnostic).not.toHaveTextContent('this workflow is disabled');
    const review = await screen.findByTestId('disabled-workflows-review');
    expect(review).toHaveTextContent('disc.action.disabledWorkflows.one:1');
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    catalog.autoDisabled.mockResolvedValue([]);
    fireEvent.click(screen.getByRole('button', { name: 'wf.autoDisabled.reenable' }));
    await waitFor(() => expect(catalog.reenable).toHaveBeenCalledWith(['wf-add']));
    expect(await screen.findByRole('status')).toHaveTextContent('wf.autoDisabled.reenabled.one:1');
    // Enabled, the failed launch can be retried.
    expect(screen.getByTestId('action-card-relaunch')).toBeInTheDocument();
    vi.unstubAllGlobals();
  });

  it('offers no relaunch without an offer to go back to', () => {
    render(
      <LivePageActionCard
        action={action({ id: 'page-launch:1', state: 'succeeded', binding_key: '' })}
        onChanged={vi.fn()}
        onOpenDiscussion={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('action-card-relaunch')).not.toBeInTheDocument();
  });
});

/// KT-1025 — the Live Page card is the same component: same step agents block.
describe('LivePageActionCard — step agents', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    catalog.getWorkflow.mockResolvedValue({
      id: 'wf-1',
      steps: [{ id: 'step-1', name: 'implement', step_type: { type: 'Agent' }, agent: 'ClaudeCode' }],
    });
    catalog.detect.mockResolvedValue([
      { agent_type: 'ClaudeCode', enabled: true, installed: true, runtime_available: false },
      { agent_type: 'Codex', enabled: true, installed: false, runtime_available: true },
    ]);
    mocks.launchAction.mockResolvedValue(action({ state: 'launching' }));
  });

  const workflowAction = () => action({ kind: 'workflow', target_id: 'wf-1' });

  it('launches with the row selector only when no agent changed', async () => {
    render(<LivePageActionCard action={workflowAction()} bindings={{ ticket: 'KT-1' }} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    await screen.findByTestId('action-card-step-agents');
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(mocks.launchAction).toHaveBeenCalledWith(
      'page-action:page-1:ticket',
      { variables: {}, bindings: { ticket: 'KT-1' } },
    ));
  });

  it('adds the chosen agent to the launch', async () => {
    render(<LivePageActionCard action={workflowAction()} bindings={{ ticket: 'KT-1' }} onChanged={vi.fn()} onOpenDiscussion={vi.fn()} />);
    fireEvent.change(await screen.findByRole('combobox', { name: 'disc.action.stepAgents.agentFor:implement' }), { target: { value: 'Codex' } });
    fireEvent.click(screen.getByRole('button', { name: /disc\.action\.launch/ }));
    await waitFor(() => expect(mocks.launchAction).toHaveBeenCalledWith(
      'page-action:page-1:ticket',
      { variables: {}, bindings: { ticket: 'KT-1' }, step_agents: { 'step-1': { agent: 'Codex' } } },
    ));
  });
});
