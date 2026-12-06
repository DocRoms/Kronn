import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { LivePageAction } from '../../types/generated';

const mocks = vi.hoisted(() => ({
  getAction: vi.fn(),
  cancelAction: vi.fn(),
  launchAction: vi.fn(),
}));

const catalog = vi.hoisted(() => ({
  getWorkflow: vi.fn(),
  detect: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussionActions: { get: vi.fn(), cancel: vi.fn(), launch: vi.fn() },
  pages: mocks,
  workflows: { get: catalog.getWorkflow },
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
