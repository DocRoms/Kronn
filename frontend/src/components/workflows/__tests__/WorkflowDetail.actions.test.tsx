// WorkflowDetail — actions + run-history coverage.
//
// The collapsed-pipeline view is covered by WorkflowDetail.steps.test.tsx.
// This file targets the rest of the component's behavior:
//   - header actions: edit / refresh / trigger / export wiring + the
//     trigger button's disabled gating (workflow.enabled, triggering),
//   - the trigger-label variants (Manual / Cron / Tracker),
//   - the runs list: empty state, run count, delete-all, collapse toggle,
//   - per-run RunDetail wiring: delete → onDeleteRun, cancel → cancelRun +
//     onRefresh (incl. the catch branch), gate decision → decideRun +
//     onRefresh + onGateDecided,
//   - the synthesized live-run view (effectiveLiveRun from runs[]) +
//     its in-flight cancel button (confirm-gated) hitting cancelRun,
//   - the LiveFinishedBanner status variants (success / waiting / failed),
//   - the "📋 N conversations" batch chip → onNavigateToBatch.
//
// Mocking follows the apiMock factory convention (steps.test.tsx) with
// per-test overrides on the workflows.* methods this component calls.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import { expectOnePrimary } from '../../../test/onePrimary';
import { workflows as workflowsApi } from '../../../lib/api';
import { ApiRequestError } from '../../../lib/apiRequestError';
import { getUILocale, t as translate } from '../../../lib/i18n';

const { cancelRun, resumeRun, decideRun, listBatchRunSummaries, getRun } = vi.hoisted(() => ({
  cancelRun: vi.fn(),
  resumeRun: vi.fn(),
  decideRun: vi.fn(),
  listBatchRunSummaries: vi.fn(),
  getRun: vi.fn(),
}));

vi.mock('../../../lib/api', () =>
  buildApiMock({
    workflows: {
      // decideRun isn't in the default factory shape — wire it here so the
      // gate-decision path resolves. cancelRun + listBatchRunSummaries are
      // in the factory but we want our spies so we can assert calls.
      cancelRun,
      resumeRun,
      decideRun,
      listBatchRunSummaries,
      getRun,
    },
  }),
);

import { WorkflowDetail, LiveFinishedBanner, type LiveRunState } from '../WorkflowDetail';
import type {
  Workflow,
  WorkflowStep,
  WorkflowRun,
  StepResult,
  WorkflowTrigger,
} from '../../../types/generated';

// ---- fixtures ---------------------------------------------------------

const mkStep = (partial: Partial<WorkflowStep> & { name: string }): WorkflowStep => ({
  step_type: { type: 'Agent' },
  description: null,
  agent: 'ClaudeCode',
  prompt_template: 'do the thing',
  mode: { type: 'Normal' },
  output_format: { type: 'FreeText' },
  mcp_config_ids: [],
  agent_settings: null,
  on_result: [],
  stall_timeout_secs: null,
  retry: null,
  skill_ids: [],
  directive_ids: [],
  profile_ids: [],
  delay_after_secs: null,
  batch_quick_prompt_id: null,
  batch_items_from: null,
  batch_wait_for_completion: null,
  batch_max_items: null,
  batch_workspace_mode: null,
  batch_chain_prompt_ids: [],
  notify_config: null,
  ...partial,
} as unknown as WorkflowStep);

const mkWorkflow = (partial: Partial<Workflow> = {}): Workflow => ({
  id: 'wf-1',
  name: 'Ticket Autopilot',
  project_id: null,
  trigger: { type: 'Manual' } as WorkflowTrigger,
  steps: [
    mkStep({ name: 'analyze', step_type: { type: 'Agent' } }),
    mkStep({ name: 'notify_done', step_type: { type: 'Notify' } }),
  ],
  actions: [],
  safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
  workspace_config: null,
  concurrency_limit: null,
  enabled: true,
  created_at: new Date().toISOString(),
  updated_at: new Date().toISOString(),
  ...partial,
} as unknown as Workflow);

const mkStepResult = (partial: Partial<StepResult> & { step_name: string }): StepResult => ({
  status: 'Success',
  output: '',
  tokens_used: 0,
  duration_ms: 0,
  ...partial,
} as unknown as StepResult);

const mkRun = (partial: Partial<WorkflowRun> & { id: string; status: WorkflowRun['status'] }): WorkflowRun => ({
  workflow_id: 'wf-1',
  trigger_context: null,
  step_results: [],
  tokens_used: 0,
  workspace_path: null,
  started_at: new Date('2026-05-29T10:00:00Z').toISOString(),
  finished_at: new Date('2026-05-29T10:01:00Z').toISOString(),
  produced_branches: [],
  ...partial,
} as unknown as WorkflowRun);

// Full-props bag typed against the real component props to dodge tsc's
// narrow-literal rejection on partial spreads.
type Props = React.ComponentProps<typeof WorkflowDetail>;

const baseProps = (): Props => ({
  workflow: mkWorkflow(),
  runs: [],
  liveRun: null,
  onTrigger: vi.fn(),
  onRefresh: vi.fn(),
  onEdit: vi.fn(),
  onDeleteRun: vi.fn(),
  onDeleteAllRuns: vi.fn(),
  triggering: false,
});

const renderDetail = (overrides: Partial<Props> = {}) => {
  const props = { ...baseProps(), ...overrides };
  return { props, ...render(<WorkflowDetail {...props} />) };
};

beforeEach(() => {
  cancelRun.mockReset().mockResolvedValue({ run_cancelled: true, child_discs_cancelled: 0 });
  resumeRun.mockReset().mockResolvedValue({ run_id: 'r1', new_status: 'Running' });
  decideRun.mockReset().mockResolvedValue({ run_id: 'r1', new_status: 'Running' });
  listBatchRunSummaries.mockReset().mockResolvedValue([]);
  getRun.mockReset().mockResolvedValue(null);
});

afterEach(() => {
  vi.clearAllMocks();
  vi.unstubAllGlobals();
  cleanup();
});

// ---- header actions ---------------------------------------------------

describe('WorkflowDetail — header actions', () => {
  it('loads the omitted collection error when its run is expanded', async () => {
    const summary = mkRun({ id: 'collect-run', status: 'Failed', step_results: [
      mkStepResult({ step_name: 'collect', step_kind: 'CollectApiData', status: 'Failed', output: '' }),
    ] });
    const cause = 'news (qa-deleted): QuickApi `qa-deleted` does not exist';
    getRun.mockResolvedValue({ ...summary, step_results: [{ ...summary.step_results[0], output: cause }] });
    // The collapsed row previews it as plain text, markdown code marks dropped.
    const { container } = renderDetail({ runs: [summary] });
    const row = container.querySelector<HTMLButtonElement>('.wf-run-compact')!;
    if (row.getAttribute('aria-expanded') !== 'true') fireEvent.click(row);
    expect(await screen.findByText(cause.replace(/`/g, ''))).toBeInTheDocument();
    expect(getRun).toHaveBeenCalledWith('wf-1', 'collect-run');
  });

  it('opens a run in a new tab on a Ctrl-click on its row, without expanding it', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const { container } = renderDetail({ runs: [mkRun({ id: 'run-42', status: 'Success' })] });
    const row = container.querySelector<HTMLButtonElement>('.wf-run-compact')!;
    expect(row).toHaveAttribute('aria-expanded', 'false');

    fireEvent.click(row, { ctrlKey: true });

    expect(open).toHaveBeenCalledWith(`${window.location.origin}/workflows/wf-1/runs/run-42`, '_blank', 'noopener,noreferrer');
    expect(row).toHaveAttribute('aria-expanded', 'false');
    open.mockRestore();
  });

  it('shows copied feedback on the workflow ID pill while copying the full ID', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });
    const id = '12345678-90ab-cdef-1234-567890abcdef';
    const { container } = renderDetail({ workflow: mkWorkflow({ id }) });
    const pill = container.querySelector<HTMLButtonElement>('.wf-id-pill');

    fireEvent.click(pill!);
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(id));
    expect(pill?.getAttribute('data-copied')).toBe('true');
    expect(pill?.querySelector('svg')).not.toBeNull();
  });

  it('keeps the workflow ID pill right next to the title, never behind a fold (KT-1530)', () => {
    const { container } = renderDetail({ workflow: mkWorkflow({ id: '12345678-90ab-cdef-1234-567890abcdef' }) });
    // KT-1898 — the title is the page's h1, the pill in the slot right after it.
    const heading = screen.getByRole('heading', { level: 1, name: 'Ticket Autopilot' });
    const pill = container.querySelector('.wf-id-pill');
    expect(pill).toHaveTextContent('#12345678');
    expect(pill!.closest('.ui-header-meta')!.previousElementSibling).toBe(heading);
  });

  it('renders the workflow name and the Manual trigger label', () => {
    const { container } = renderDetail();
    expect(screen.getByText('Ticket Autopilot')).toBeInTheDocument();
    expect(screen.getByText('wf.manual')).toBeInTheDocument();
    expect(container.querySelector('.ui-detail-header')).not.toBeNull();
  });

  it('shows a Cron trigger label with the schedule', () => {
    renderDetail({
      workflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '0 9 * * *' } as unknown as WorkflowTrigger }),
    });
    expect(screen.getByText('Cron: 0 9 * * * (wiz.timezoneKronn)')).toBeInTheDocument();
  });

  it('shows a Tracker trigger label with owner/repo', () => {
    renderDetail({
      workflow: mkWorkflow({
        trigger: { type: 'Tracker', source: { owner: 'OrgAlpha', repo: 'svc-beta' } } as unknown as WorkflowTrigger,
      }),
    });
    expect(screen.getByText('Tracker: OrgAlpha/svc-beta')).toBeInTheDocument();
  });

  it('fires onEdit when the edit button is clicked', () => {
    const { props } = renderDetail();
    fireEvent.click(screen.getByText('wf.edit'));
    expect(props.onEdit).toHaveBeenCalledTimes(1);
  });

  it('invites to set up the shadow when it is off, and opens the wizard on it', () => {
    const { props } = renderDetail();
    const entry = screen.getByTestId('wf-shadow-entry');
    expect(entry).toHaveAttribute('data-active', 'false');
    expect(entry).toHaveTextContent('wf.shadow.entryOff');
    fireEvent.click(entry);
    expect(props.onEdit).toHaveBeenCalledWith('shadow');
  });

  it('summarises the active shadows of the steps: how many, on how many steps, in which projects', () => {
    renderDetail({
      workflow: mkWorkflow({
        steps: [
          { name: 'review', step_type: { type: 'Agent' }, agent: 'ClaudeCode', prompt_template: 'x', shadows: [
            { id: 'a', label: '', enabled: true, project_ids: ['p1'], skills: { 'custom-a': 'custom-a@2' } },
            { id: 'b', label: '', enabled: true, project_ids: ['p1'], quick_prompt_versions: { qp1: 3 } },
          ] },
          { name: 'after', step_type: { type: 'Agent' }, agent: 'ClaudeCode', prompt_template: 'y' },
        ] as unknown as Workflow['steps'],
      }),
      projects: [{
        id: 'p1', name: 'Alpha', path: '/repos/alpha', repo_url: null, token_override: null,
        ai_config: { detected: false, configs: [] }, audit_status: 'NoTemplate',
        ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
        pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      }],
    });
    const entry = screen.getByTestId('wf-shadow-entry');
    expect(entry).toHaveAttribute('data-active', 'true');
    expect(entry.textContent).toMatch(/wf\.shadow\.entryShadows.*wf\.shadow\.entrySteps/);
    expect(entry).toHaveAccessibleName(expect.stringContaining('wf.shadow.entryTitleOn'));
  });

  it('fires onRefresh from the header menu', () => {
    const { props } = renderDetail();
    openMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: 'wf.refresh' }));
    expect(props.onRefresh).toHaveBeenCalledTimes(1);
  });

  it('fires onTrigger when the launch button is clicked', () => {
    const { props } = renderDetail();
    fireEvent.click(screen.getByText('wf.launch'));
    expect(props.onTrigger).toHaveBeenCalledTimes(1);
  });

  it('disables the launch button while triggering', () => {
    renderDetail({ triggering: true });
    const launch = screen.getByText('wf.launch').closest('button') as HTMLButtonElement;
    expect(launch.disabled).toBe(true);
  });

  // ── 0.8.11 UX — a disabled workflow must EXPLAIN itself, not sit mute ──
  it('disabled workflow: launch button carries an explanatory tooltip', () => {
    renderDetail({ workflow: mkWorkflow({ enabled: false }) });
    const launch = screen.getByText('wf.launch').closest('button');
    expect(launch).toBeDisabled();
    expect(launch).toHaveAttribute('title', 'wf.launchDisabledHint');
  });

  it('disabled workflow: shows the Désactivé chip and a one-click Activer that calls onToggleEnabled(true)', () => {
    const onToggleEnabled = vi.fn();
    renderDetail({ workflow: mkWorkflow({ enabled: false }), onToggleEnabled });
    expect(screen.getByText(/wf\.disabledChip/)).toBeInTheDocument();
    fireEvent.click(screen.getByText('wf.enableNow'));
    expect(onToggleEnabled).toHaveBeenCalledWith(true);
  });

  // KT-2476 — an enabled Cron kept firing with no way to stop it from its page.
  it('enabled Cron workflow: shows its state and a Disable that says the trigger stops', () => {
    const onToggleEnabled = vi.fn();
    renderDetail({
      workflow: mkWorkflow({ enabled: true, trigger: { type: 'Cron', schedule: '*/5 * * * *' } as unknown as WorkflowTrigger }),
      onToggleEnabled,
    });
    expect(screen.getByText('wf.enabledChip')).toBeInTheDocument();
    expect(screen.queryByText(/wf\.disabledChip/)).toBeNull();
    expect(screen.queryByText('wf.enableNow')).toBeNull();
    const disable = screen.getByRole('button', { name: 'wf.disableNow' });
    expect(disable).toHaveAttribute('title', 'wf.disableScheduledHint');
    fireEvent.click(disable);
    expect(onToggleEnabled).toHaveBeenCalledWith(false);
  });

  it('enabled manual workflow: Disable says it can no longer be launched', () => {
    renderDetail({ workflow: mkWorkflow({ enabled: true }), onToggleEnabled: vi.fn() });
    expect(screen.getByRole('button', { name: 'wf.disableNow' })).toHaveAttribute('title', 'wf.disableHint');
  });

  it('disables the launch button when the workflow is disabled', () => {
    renderDetail({ workflow: mkWorkflow({ enabled: false }) });
    const launch = screen.getByText('wf.launch').closest('button') as HTMLButtonElement;
    expect(launch.disabled).toBe(true);
  });

  it('offers Export in the menu only when onExport is supplied and wires it', () => {
    const onExport = vi.fn();
    const { rerender } = render(<WorkflowDetail {...baseProps()} />);
    openMenu();
    expect(screen.queryByRole('menuitem', { name: 'wf.export' })).toBeNull();
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });
    rerender(<WorkflowDetail {...baseProps()} onExport={onExport} />);
    openMenu();
    fireEvent.click(screen.getByRole('menuitem', { name: 'wf.export' }));
    expect(onExport).toHaveBeenCalledTimes(1);
  });

  // KT-1898 — one header: primary Run, Edit, Details, then the menu whose last item is Delete.
  it('lays the header out in its slots, Delete last in the menu', () => {
    const onDelete = vi.fn();
    const { container } = renderDetail({ onDelete, onExport: vi.fn() });
    const actions = container.querySelector('.ui-detail-header .ui-header-actions')!;
    expect([...actions.querySelectorAll('button')].map(b => b.textContent || b.getAttribute('aria-label')))
      .toEqual(['wf.launch', 'wf.edit', 'ui.detail.details', 'ui.detail.more']);
    expect(screen.getByText('wf.launch').closest('button')).toHaveAttribute('data-variant', 'primary');
    openMenu();
    const items = screen.getAllByRole('menuitem');
    expect(items.map(item => item.textContent)).toEqual(['wf.export', 'wf.refresh', 'automation.deleteMenuItem']);
    expect(items[2]).toHaveAttribute('data-destructive', 'true');
    fireEvent.click(items[2]);
    expect(onDelete).toHaveBeenCalledTimes(1);
  });

  // KT-1899 — one solid button: Launch, or Stop in its place on a running execution (KT-1683).
  it('shows Launch as the one solid button when no execution runs', () => {
    renderDetail();
    expectOnePrimary('wf.launch');
  });

  it('puts Stop in Launch\'s place, as the one solid button, on a running execution', () => {
    renderDetail({ runs: [mkRun({ id: 'run-live', status: 'Running', finished_at: null })] });
    expectOnePrimary('wf.cancelRun');
    expect(screen.queryByText('wf.launch')).toBeNull();
  });

  it('opens the access side panel from Details, and Escape leaves the detail only once it is closed', () => {
    const onClose = vi.fn();
    renderDetail({ onClose });
    const details = screen.getByRole('button', { name: 'ui.detail.details' });
    fireEvent.click(details);
    expect(details).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('detail-panel-workflow')).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('detail-panel-workflow')).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

const openMenu = () => fireEvent.click(screen.getByRole('button', { name: 'ui.detail.more' }));

// ---- runs list --------------------------------------------------------

describe('WorkflowDetail — runs list', () => {
  it('shows the empty-runs message and no delete-all button when there are no runs', () => {
    renderDetail({ runs: [] });
    expect(screen.getByText('wf.noRuns')).toBeInTheDocument();
    expect(screen.getByText('wf.detail.runsTitle')).toBeInTheDocument();
    expect(screen.queryByText('wf.deleteAll')).toBeNull();
  });

  it('renders one RunDetail card per run with the run count', () => {
    const runs = [
      mkRun({ id: 'r1', status: 'Success' }),
      mkRun({ id: 'r2', status: 'Failed' }),
    ];
    renderDetail({ runs });
    expect(screen.getByText('wf.detail.runsTitle')).toBeInTheDocument();
    expect(screen.getByText('run.status.success')).toBeInTheDocument();
    expect(screen.getByText('run.status.failed')).toBeInTheDocument();
  });

  it('loads the next server page when older runs remain', () => {
    const onLoadMoreRuns = vi.fn();
    const runs = Array.from({ length: 10 }, (_, index) =>
      mkRun({ id: `run-${index}`, status: 'Success' })
    );
    renderDetail({ runs, totalRuns: 500, hasMoreRuns: true, onLoadMoreRuns });

    expect(screen.getByText('wf.detail.runsTitle')).toBeInTheDocument();
    const amount = screen.getByLabelText('wf.runs.loadAmountLabel');
    expect(screen.getByRole('option', { name: '10' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: '50' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: '100' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'wf.runs.loadAll' })).toBeInTheDocument();

    fireEvent.change(amount, { target: { value: '50' } });
    fireEvent.click(screen.getByText('wf.runs.loadPrefix'));
    expect(onLoadMoreRuns).toHaveBeenCalledWith(50);

    onLoadMoreRuns.mockClear();
    fireEvent.click(screen.getByText('wf.runs.loadSuffix'));
    expect(onLoadMoreRuns).toHaveBeenCalledWith(50);

    onLoadMoreRuns.mockClear();
    fireEvent.click(amount);
    expect(onLoadMoreRuns).not.toHaveBeenCalled();

    fireEvent.change(amount, { target: { value: 'all' } });
    const loadArea = screen.getByText('wf.runs.loadSuffix').closest('.wf-runs-load-more');
    expect(loadArea).not.toBeNull();
    fireEvent.click(loadArea!);
    expect(onLoadMoreRuns).toHaveBeenLastCalledWith('all');
  });

  it('fires onDeleteAllRuns from the delete-all button', () => {
    const { props } = renderDetail({ runs: [mkRun({ id: 'r1', status: 'Success' })] });
    fireEvent.click(screen.getByText('wf.deleteAll'));
    expect(props.onDeleteAllRuns).toHaveBeenCalledTimes(1);
  });

  it('offers the secured variable inspector on an expanded run', () => {
    renderDetail({ runs: [mkRun({ id: 'r-secret', status: 'Success' })] });
    // #6 — terminal runs render collapsed; expand to reach the RunDetail body
    // where the secured execution-variable inspector lives.
    fireEvent.click(screen.getByRole('button', { name: /run\.status\.success/ }));
    expect(screen.getByRole('button', { name: 'executionVariables.inspect' })).toBeInTheDocument();
  });

  it('a closed code dialog on a reveal leaves the variable masked, with no unhandled rejection (KT-2332)', async () => {
    const { executionVariables } = await import('../../../lib/api');
    const { StrongConfirmDeclined } = await import('../../../lib/strongConfirm');
    const { ApiRequestError } = await import('../../../lib/apiRequestError');
    vi.mocked(executionVariables.metadata).mockResolvedValue({
      id: 'snap-1', resolved_at: '2026-01-01T00:00:00Z', expires_at: null, purged: false,
      provenance: [{ name: 'token', source: 'user_input', source_ref: null, effective_source_ref: 'input', overridden: false }],
    });
    vi.mocked(executionVariables.reveal).mockRejectedValue(new StrongConfirmDeclined(
      new ApiRequestError('code required', 'strong_confirmation_required'),
    ));
    const unhandled: unknown[] = [];
    const onUnhandled = (reason: unknown) => { unhandled.push(reason); };
    process.on('unhandledRejection', onUnhandled);
    try {
      renderDetail({ runs: [mkRun({ id: 'r-secret', status: 'Success' })] });
      fireEvent.click(screen.getByRole('button', { name: /run\.status\.success/ }));
      fireEvent.click(screen.getByRole('button', { name: 'executionVariables.inspect' }));
      fireEvent.click(await screen.findByRole('button', { name: 'executionVariables.reveal' }));
      await waitFor(() => expect(executionVariables.reveal).toHaveBeenCalledWith('workflow', 'r-secret', 'token'));
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(unhandled).toEqual([]);
      expect(screen.getByLabelText('executionVariables.masked')).toHaveValue('••••••');
      expect(screen.queryByRole('alert')).toBeNull();
    } finally {
      process.off('unhandledRejection', onUnhandled);
    }
  });

  it.each<[string, () => Promise<Error>, () => string, RegExp]>([
    ['a network failure', async () => new TypeError('Failed to fetch'), () => translate(getUILocale(), 'userError.network'), /Failed to fetch/],
    ['a coded refusal', async () => {
      const { ApiRequestError } = await import('../../../lib/apiRequestError');
      return new ApiRequestError('needs a local caller or the operator token', 'local_or_token_required');
    }, () => 'refusal.localOrTokenRequired', /operator token/],
    ['the value gone', async () => {
      const { ApiRequestError } = await import('../../../lib/apiRequestError');
      return new ApiRequestError('Variable unavailable or expired', 'variable_unavailable', {
        success: false, error: 'Variable unavailable or expired', error_code: 'variable_unavailable',
      });
    }, () => 'refusal.variableUnavailable', /unavailable or expired/],
  ])('says why a variable was not revealed, in the interface words, after %s', async (_, failure, said, english) => {
    const { executionVariables } = await import('../../../lib/api');
    vi.mocked(executionVariables.metadata).mockResolvedValue({
      id: 'snap-1', resolved_at: '2026-01-01T00:00:00Z', expires_at: null, purged: false,
      provenance: [{ name: 'token', source: 'user_input', source_ref: null, effective_source_ref: 'input', overridden: false }],
    });
    vi.mocked(executionVariables.reveal).mockRejectedValue(await failure());
    renderDetail({ runs: [mkRun({ id: 'r-secret', status: 'Success' })] });
    fireEvent.click(screen.getByRole('button', { name: /run\.status\.success/ }));
    fireEvent.click(screen.getByRole('button', { name: 'executionVariables.inspect' }));
    fireEvent.click(await screen.findByRole('button', { name: 'executionVariables.reveal' }));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('executionVariables.revealFailed');
    expect(alert).toHaveTextContent(said());
    expect(alert.textContent).not.toMatch(english);
    expect(alert).toHaveAttribute('data-tone', 'danger');
    expect(screen.getByLabelText('executionVariables.masked')).toHaveValue('••••••');
  });

  it('collapses the runs list when the chevron toggle is clicked', () => {
    renderDetail({ runs: [mkRun({ id: 'r1', status: 'Success' })] });
    expect(screen.getByText('run.status.success')).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText('wf.detail.collapseRuns'));
    // Collapsed → the run card (and the empty-state) are unmounted.
    expect(screen.queryByText('run.status.success')).toBeNull();
    expect(screen.queryByText('wf.noRuns')).toBeNull();
  });
});

// ---- per-run actions (RunDetail wiring) -------------------------------

describe('WorkflowDetail — per-run actions', () => {
  it('fires onDeleteRun with the run id from a run card delete button', () => {
    const { props } = renderDetail({ runs: [mkRun({ id: 'run-42', status: 'Success' })] });
    // #6 — terminal runs render as a collapsed compact row; expand to reach
    // the full RunDetail (and its delete button).
    fireEvent.click(screen.getByRole('button', { name: /run\.status\.success/ }));
    fireEvent.click(screen.getByTitle('wf.deleteRun'));
    expect(props.onDeleteRun).toHaveBeenCalledWith('run-42');
  });

  it('cancel on a Running run calls cancelRun then onRefresh', async () => {
    vi.stubGlobal('confirm', vi.fn().mockReturnValue(true));
    const { props } = renderDetail({
      runs: [mkRun({ id: 'run-run', status: 'Running', finished_at: null })],
    });
    // The RunDetail card's cancel (the one that calls onRefresh) is the
    // last one titled wf.cancelRun — click that one.
    const cancelBtns = screen.getAllByTitle('wf.cancelRun');
    fireEvent.click(cancelBtns[cancelBtns.length - 1]);
    await waitFor(() => expect(cancelRun).toHaveBeenCalledWith('wf-1', 'run-run'));
    await waitFor(() => expect(props.onRefresh).toHaveBeenCalled());
  });

  it('explains a coded cancellation refusal without refreshing the run', async () => {
    vi.stubGlobal('confirm', vi.fn().mockReturnValue(true));
    cancelRun.mockRejectedValueOnce(new ApiRequestError('cannot cancel', 'workflow_run_cancel'));
    const toast = vi.fn();
    const { props } = renderDetail({
      runs: [mkRun({ id: 'run-run', status: 'Running', finished_at: null })],
      toast,
    });
    const cancel = screen.getAllByTitle('wf.cancelRun').at(-1);
    if (!cancel) throw new Error('Missing cancellation button');
    fireEvent.click(cancel);
    await waitFor(() => expect(toast).toHaveBeenCalledWith('refusal.workflowRunCancel', 'error'));
    expect(props.onRefresh).not.toHaveBeenCalled();
  });

  it('swallows a cancelRun rejection without crashing (catch branch)', async () => {
    vi.stubGlobal('confirm', vi.fn().mockReturnValue(true));
    cancelRun.mockRejectedValue(new Error('already finished'));
    const { props } = renderDetail({
      runs: [mkRun({ id: 'run-run', status: 'Running', finished_at: null })],
    });
    const cancelBtns = screen.getAllByTitle('wf.cancelRun');
    fireEvent.click(cancelBtns[cancelBtns.length - 1]);
    await waitFor(() => expect(cancelRun).toHaveBeenCalled());
    // onRefresh is NOT called on the failure path (catch swallows it).
    expect(props.onRefresh).not.toHaveBeenCalled();
  });

  it('gate decision calls decideRun, onRefresh, and onGateDecided', async () => {
    const onGateDecided = vi.fn();
    const gateRun = mkRun({
      id: 'gate-run',
      status: 'WaitingApproval',
      finished_at: null,
      step_results: [
        mkStepResult({
          step_name: 'plan_gate',
          status: 'WaitingApproval',
          step_kind: 'Gate',
          output: 'Approve to continue?',
          started_at: new Date('2026-05-29T10:00:30Z').toISOString(),
        }),
      ],
    });
    const { props } = renderDetail({
      workflow: mkWorkflow({ steps: [mkStep({ name: 'plan_gate', step_type: { type: 'Gate' } })] }),
      runs: [gateRun],
      onGateDecided,
    });
    fireEvent.click(screen.getByText('wf.gate.approve'));
    await waitFor(() =>
      expect(decideRun).toHaveBeenCalledWith('wf-1', 'gate-run', { decision: 'approve', comment: null }),
    );
    await waitFor(() => expect(props.onRefresh).toHaveBeenCalled());
    await waitFor(() => expect(onGateDecided).toHaveBeenCalled());
  });
});

// ---- 0.8.11 — per-step model tier badge -----------------------------------
describe('WorkflowDetail — step model tier badge', () => {
  it('shows a tier badge for a non-default (reasoning) Agent step', () => {
    renderDetail({
      workflow: mkWorkflow({
        steps: [mkStep({ name: 'reason', step_type: { type: 'Agent' },
          agent_settings: { tier: 'reasoning' } })],
      }),
    });
    expect(screen.getAllByTitle('disc.tier.reasoning').length).toBeGreaterThan(0);
  });

  it('shows no tier badge for a default-tier step (default = the norm, no noise)', () => {
    renderDetail({
      workflow: mkWorkflow({
        steps: [mkStep({ name: 'reason', step_type: { type: 'Agent' },
          agent_settings: { tier: 'default' } })],
      }),
    });
    expect(screen.queryByTitle('disc.tier.default')).toBeNull();
    expect(screen.queryByTitle('disc.tier.reasoning')).toBeNull();
  });
});

// ---- synthesized live run (effectiveLiveRun from runs[]) --------------

describe('WorkflowDetail — synthesized live run', () => {
  it('derives a live progress view from a Running run when liveRun is null', () => {
    const run = mkRun({
      id: 'live-run',
      status: 'Running',
      finished_at: null,
      step_results: [
        mkStepResult({ step_name: 'analyze', status: 'Success', duration_ms: 5000 }),
      ],
    });
    renderDetail({ runs: [run], liveRun: null });
    // Live block header + progress (1 of 2 steps completed).
    expect(screen.getByText('wf.running')).toBeInTheDocument();
    expect(screen.getByText('wf.detail.stepsProgress')).toBeInTheDocument();
  });

  // KT-2359 — the runner's in-flight row names the running step; the next
  // one waits.
  it('shows the step the runner holds in flight as current, and the next one as waiting', () => {
    const run = mkRun({
      id: 'live-run',
      status: 'Running',
      finished_at: null,
      step_results: [mkStepResult({ step_name: 'analyze', status: 'Running', started_at: '2026-05-29T10:00:01Z' })],
    });
    const { container } = renderDetail({ runs: [run], liveRun: null });
    const current = container.querySelectorAll('.wf-live-step[data-state="current"]');
    expect(current).toHaveLength(1);
    expect(current[0]).toHaveTextContent('analyze');
    const next = [...container.querySelectorAll('.wf-live-step')].find(el => el.textContent?.includes('notify_done'));
    expect(next).toHaveTextContent('wf.pending');
  });

  it('synthesized live run exposes a confirm-gated cancel button hitting cancelRun', async () => {
    vi.stubGlobal('confirm', vi.fn().mockReturnValue(true));
    const run = mkRun({
      id: 'live-run',
      status: 'Running',
      finished_at: null,
      step_results: [mkStepResult({ step_name: 'analyze', status: 'Success', duration_ms: 1000 })],
    });
    renderDetail({ runs: [run], liveRun: null });
    // KT-1683 — the header's Stop, in Launch's place, cancels the live run.
    fireEvent.click(screen.getByTestId('wf-stop-run'));
    await waitFor(() => expect(cancelRun).toHaveBeenCalledWith('wf-1', 'live-run'));
  });

  it('does not cancel when the confirm dialog is dismissed', () => {
    vi.stubGlobal('confirm', vi.fn().mockReturnValue(false));
    const run = mkRun({
      id: 'live-run',
      status: 'Running',
      finished_at: null,
      step_results: [mkStepResult({ step_name: 'analyze', status: 'Success', duration_ms: 1000 })],
    });
    renderDetail({ runs: [run], liveRun: null });
    fireEvent.click(screen.getByTestId('wf-stop-run'));
    expect(cancelRun).not.toHaveBeenCalled();
  });

  it('prefers an explicit unfinished liveRun for the current workflow', () => {
    const liveRun: LiveRunState = {
      workflowId: 'wf-1',
      runId: 'sse-run',
      currentStep: 'analyze',
      stepIndex: 0,
      totalSteps: 2,
      completedSteps: [],
      currentStepText: '',
      startedAt: Date.now(),
      currentStepStartedAt: Date.now(),
      finished: false,
      status: 'Running',
    };
    renderDetail({ liveRun, runs: [] });
    expect(screen.getByText('wf.running')).toBeInTheDocument();
    expect(screen.getByText('wf.detail.stepsProgress')).toBeInTheDocument();
  });
});

// ---- LiveFinishedBanner (exported) ------------------------------------

describe('WorkflowDetail — finished banner', () => {
  const t = (key: string, ...args: (string | number)[]) =>
    args.length ? `${key}(${args.join('|')})` : key;

  it('renders a success banner', () => {
    const { container } = render(<LiveFinishedBanner status="Success" stepsExecuted={3} t={t} />);
    expect(container.querySelector('[data-status="success"]')).not.toBeNull();
    expect(screen.getByText('wf.runDone(run.status.success)')).toBeInTheDocument();
  });

  it('renders a waiting banner distinct from failed', () => {
    const { container } = render(<LiveFinishedBanner status="WaitingApproval" stepsExecuted={1} t={t} />);
    expect(container.querySelector('[data-status="waiting"]')).not.toBeNull();
    expect(screen.getByText('wf.runWaiting')).toBeInTheDocument();
  });

  it('renders a failed banner for any non-success/non-waiting status', () => {
    const { container } = render(<LiveFinishedBanner status="Failed" stepsExecuted={2} t={t} />);
    expect(container.querySelector('[data-status="failed"]')).not.toBeNull();
    expect(screen.getByText('wf.runDone(run.status.failed)')).toBeInTheDocument();
  });

  it('mounts the finished banner inside the detail tree when liveRun is finished', () => {
    const liveRun: LiveRunState = {
      workflowId: 'wf-1',
      runId: 'done-run',
      currentStep: null,
      stepIndex: 2,
      totalSteps: 2,
      completedSteps: [
        mkStepResult({ step_name: 'analyze', status: 'Success', duration_ms: 1000 }),
        mkStepResult({ step_name: 'notify_done', status: 'Success', duration_ms: 500 }),
      ],
      currentStepText: '',
      startedAt: Date.now(),
      currentStepStartedAt: null,
      finished: true,
      status: 'Success',
    };
    const { container } = renderDetail({ liveRun, runs: [] });
    expect(container.querySelector('.wf-live-finished[data-status="success"]')).not.toBeNull();
  });
});

// ---- batch chip -------------------------------------------------------

describe('WorkflowDetail — batch conversations chip', () => {
  it('renders the batch chip and routes onNavigateToBatch on click', async () => {
    const onNavigateToBatch = vi.fn();
    listBatchRunSummaries.mockResolvedValue([
      {
        run_id: 'batch-99',
        batch_name: null,
        batch_total: 4,
        status: 'Success',
        quick_prompt_id: null,
        quick_prompt_name: null,
        quick_prompt_icon: null,
        parent_run_id: 'run-parent',
        parent_workflow_id: 'wf-1',
        parent_workflow_name: 'Ticket Autopilot',
      },
    ]);
    renderDetail({
      // hasBatchStep gate: the workflow must carry a BatchQuickPrompt step
      // for listBatchRunSummaries to fire.
      workflow: mkWorkflow({
        steps: [mkStep({ name: 'fanout', step_type: { type: 'BatchQuickPrompt' } })],
      }),
      runs: [mkRun({ id: 'run-parent', status: 'Success' })],
      onNavigateToBatch,
    });
    // #6 — the (terminal) parent run is a collapsed compact row; expand it so
    // the batch chip (rendered alongside the full RunDetail) is present.
    fireEvent.click(await screen.findByRole('button', { name: /run\.status\.success/ }));
    // No I18nProvider in the test tree → useT() falls back to the default
    // context whose t() returns the raw key (args dropped), so the chip
    // label is the bare key.
    const chip = await screen.findByText('wf.runBatchChip');
    fireEvent.click(chip);
    expect(onNavigateToBatch).toHaveBeenCalledWith('batch-99');
  });
});

// ---- #6 compact rows -------------------------------------------------
describe('WorkflowDetail — compact run rows', () => {
  it('collapses a terminal run and expands its detail on click', () => {
    const { container } = renderDetail({ runs: [mkRun({ id: 'r1', status: 'Success' })] });
    expect(container.querySelector('.wf-run-compact [data-status="Success"]'))
      .toHaveAttribute('data-current', 'true');
    // Collapsed: the full RunDetail (its delete button) is not mounted.
    expect(screen.queryByTitle('wf.deleteRun')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /run\.status\.success/ }));
    expect(screen.getByTitle('wf.deleteRun')).toBeInTheDocument();
  });

  it('expands a non-terminal run by default (needs attention)', () => {
    renderDetail({ runs: [mkRun({ id: 'r1', status: 'WaitingApproval', finished_at: null })] });
    const row = screen.getByRole('button', { name: /run\.status\.waiting_approval/ });
    expect(row).toHaveAttribute('aria-expanded', 'true');
  });

  it('keeps the resume status trail visible while the terminal run is collapsed', () => {
    renderDetail({
      runs: [mkRun({
        id: 'resumed',
        status: 'Success',
        state: {
          '__kronn.resume_history': JSON.stringify({
            v: 1,
            events: [{ status: 'Interrupted' }, { status: 'Running' }],
          }),
        },
      })],
    });

    const row = screen.getByRole('button', { name: /run\.status\.interrupted.*run\.status\.running.*run\.status\.success/ });
    expect(row).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByTestId('wf-run-status-trail')).toBeInTheDocument();
  });

  // KT-2088 — a child resumes with its root run: its view opens the root's,
  // where the decision about what the resume may replay is read and answered.
  it.each([
    ['a child', [] as string[]],
    ['a grandchild', ['mid-run']],
  ])('opens the root run from %s and resumes nothing from its view', async (_label, middle) => {
    const onNavigateToRun = vi.fn();
    const root = mkRun({ id: 'root-run', workflow_id: 'root-wf', status: 'Interrupted' });
    const mid = mkRun({
      id: 'mid-run',
      workflow_id: 'mid-wf',
      status: 'Interrupted',
      run_type: 'subworkflow',
      parent_run_id: 'root-run',
      parent_workflow_id: 'root-wf',
    });
    const parent = middle.length ? mid : root;
    const child = mkRun({
      id: 'child-run',
      workflow_id: 'child-wf',
      status: 'Interrupted',
      run_type: 'subworkflow',
      parent_run_id: parent.id,
      parent_workflow_id: parent.workflow_id,
      parent_workflow_name: 'Parent workflow',
      state: {
        '__kronn.uncertain_side_effect': JSON.stringify({ step_name: 'effect', step_type: 'Exec' }),
      },
    });
    const byId: Record<string, WorkflowRun> = { 'root-run': root, 'mid-run': mid, 'child-run': child };
    getRun.mockImplementation(async (_workflowId: string, runId: string) => byId[runId] ?? null);
    const confirmRetry = vi.fn(() => true);
    vi.stubGlobal('confirm', confirmRetry);
    renderDetail({
      workflow: mkWorkflow({ id: 'child-wf' }),
      runs: [child],
      focusRunId: child.id,
      onNavigateToRun,
    });

    fireEvent.click(await screen.findByTestId('resume-from-root-run'));

    await waitFor(() => expect(onNavigateToRun).toHaveBeenCalledWith('root-wf', 'root-run'));
    expect(resumeRun).not.toHaveBeenCalled();
    expect(confirmRetry).not.toHaveBeenCalled();
    expect(screen.queryByText('wf.resumeRun')).toBeNull();
    expect(screen.queryByText('wf.resumeUncertain')).toBeNull();
    vi.unstubAllGlobals();
  });

  it('does not offer to resume a child directly when root navigation is unavailable', async () => {
    const child = mkRun({
      id: 'child-run', status: 'Interrupted', run_type: 'subworkflow',
      parent_run_id: 'parent-run', parent_workflow_id: 'parent-wf', parent_workflow_name: 'Parent',
    });
    getRun.mockResolvedValue(child);
    renderDetail({ runs: [child], focusRunId: child.id });
    expect(await screen.findByRole('button', { name: 'Parent' })).toBeDisabled();
    expect(screen.queryByTestId('resume-from-root-run')).toBeNull();
    expect(screen.queryByText('wf.resumeRun')).toBeNull();
    expect(resumeRun).not.toHaveBeenCalled();
  });

  // KT-2088 — a root that cannot be read is said, not silently skipped.
  it('says so when the root run of a child cannot be found', async () => {
    const onNavigateToRun = vi.fn();
    const toast = vi.fn();
    const child = mkRun({
      id: 'child-run',
      workflow_id: 'child-wf',
      status: 'Interrupted',
      run_type: 'subworkflow',
      parent_run_id: 'gone-run',
      parent_workflow_id: 'gone-wf',
    });
    getRun.mockResolvedValue(null);
    renderDetail({
      workflow: mkWorkflow({ id: 'child-wf' }),
      runs: [child],
      focusRunId: child.id,
      onNavigateToRun,
      toast,
    });

    fireEvent.click(await screen.findByTestId('resume-from-root-run'));

    await waitFor(() => expect(toast).toHaveBeenCalledWith('wf.resumeRootRunMissing', 'error'));
    expect(onNavigateToRun).not.toHaveBeenCalled();
    expect(resumeRun).not.toHaveBeenCalled();
  });

  // KT-2088 — a refused resume says why: an old run whose replay cannot be
  // told keeps its button, and would otherwise explain nothing.
  it('says why a resume is refused', async () => {
    const toast = vi.fn();
    resumeRun.mockRejectedValue(new ApiRequestError('cannot be told', 'run_resume_unknown_replay', {
      error_code: 'run_resume_unknown_replay',
      error_params: { step: 'renamed' },
    }));
    renderDetail({
      runs: [mkRun({ id: 'old-run', status: 'Interrupted', finished_at: null })],
      focusRunId: 'old-run',
      toast,
    });

    fireEvent.click(await screen.findByText('wf.resumeRun'));

    await waitFor(() => expect(toast).toHaveBeenCalledWith('refusal.runResumeUnknownReplay', 'error'));
  });

  it('#11 — focusRunId auto-expands the targeted (otherwise-collapsed) run', () => {
    renderDetail({
      runs: [
        mkRun({ id: 'other', status: 'Success' }),
        mkRun({ id: 'target-run', status: 'Success' }),
      ],
      focusRunId: 'target-run',
    });
    // The focused terminal run is force-expanded → its RunDetail (delete
    // button) is mounted even though terminal runs collapse by default.
    expect(screen.getByTitle('wf.deleteRun')).toBeInTheDocument();
  });

  it('groups sub-runs of the same parent tick under a collapsible accordion', () => {
    const { container } = renderDetail({
      runs: [
        mkRun({ id: 's1', status: 'Success', parent_run_id: 'tick-1', parent_workflow_name: 'Cron Parent' }),
        mkRun({ id: 's2', status: 'Failed', parent_run_id: 'tick-1', parent_workflow_name: 'Cron Parent' }),
      ],
    });
    // Group header present; both terminal → collapsed by default → no per-run
    // compact rows rendered yet (queried by their distinctive class).
    const header = screen.getByRole('button', { name: /Cron Parent/ });
    expect(header).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelectorAll('.wf-run-compact')).toHaveLength(0);
    // Expand the group → both sub-run compact rows appear.
    fireEvent.click(header);
    const rows = container.querySelectorAll('.wf-run-compact');
    expect(rows).toHaveLength(2);
    expect([...rows].map(r => r.getAttribute('data-status')).sort()).toEqual(['Failed', 'Success']);
  });
});

describe('WorkflowDetail — step shadows (KT-1459)', () => {
  const normal = mkRun({ id: 'n1', status: 'Success', tokens_used: 300, step_results: [mkStepResult({ step_name: 'lire', output: 'a' })] });
  const former = mkRun({ id: 's1', status: 'Failed', tokens_used: 200, trigger_context: { __variant__: 'shadow', __shadow_of__: 'n1' }, step_results: [mkStepResult({ step_name: 'lire', output: 'b' })] });
  const expand = (container: HTMLElement, runId: string) => {
    const row = container.querySelector<HTMLButtonElement>(`[data-run-id="${runId}"] .wf-run-compact`)!;
    if (row.getAttribute('aria-expanded') !== 'true') fireEvent.click(row);
  };
  const execution = (shadowId: string | undefined, extra: Record<string, unknown> = {}) => ({
    shadow_id: shadowId, label: shadowId ?? '', status: 'success', output: 'verdict',
    identity: { agent: 'ClaudeCode', model: 'opus', prompt: 'qp@1', skills: [] },
    tokens_used: 100, duration_ms: 1000, cost_usd: 0.1, model: 'opus', ...extra,
  });

  it('lists every run as its own row: a step shadow is no run', () => {
    const { container } = renderDetail({ runs: [normal, mkRun({ id: 'n2', status: 'Success' })] });
    expect(container.querySelectorAll('[data-testid="wf-run-item"]')).toHaveLength(2);
    expect(screen.queryByTestId('wf-run-pair-tabs')).toBeNull();
    expect(screen.queryByTestId('wf-run-shadow-paired')).toBeNull();
  });

  it('keeps a run of the former workflow-level shadow as its own row, with its badge', () => {
    const { container } = renderDetail({ runs: [former, normal] });
    const rows = container.querySelectorAll('[data-testid="wf-run-item"]');
    expect([...rows].map(row => row.getAttribute('data-run-id'))).toEqual(['s1', 'n1']);
    expect(screen.getAllByTestId('wf-run-shadow-badge')).toHaveLength(1);
    expand(container, 's1');
    expect(screen.getByTitle('wf.deleteRun')).toBeInTheDocument();
  });

  it('marks, on its row, a run whose audit reported possible secrets', () => {
    // KT-1796 — a successful run stays collapsed: the row itself says it.
    const flagged = { ...normal, id: 'p1', state: { '__kronn.docs_possible_secrets.lire': '{"documents":[{"path":"docs/a.md","lines":[2],"more_lines":0}],"more_documents":0}' } };
    const { container } = renderDetail({ runs: [flagged, normal] });
    const badges = screen.getAllByTestId('wf-run-possible-secrets');
    expect(badges).toHaveLength(1);
    expect(container.querySelector('[data-run-id="p1"]')?.contains(badges[0])).toBe(true);
  });

  it('shows, in a run whose step ran shadows, the main execution beside them', async () => {
    vi.mocked(workflowsApi.stepShadows).mockResolvedValue([{
      step_name: 'lire', result_index: 0,
      main: execution(undefined, { output: 'main verdict' }),
      shadows: [execution('qwen', { label: 'Qwen', output: 'qwen verdict', identity: { agent: 'Ollama', model: 'qwen3', prompt: 'qp@1', skills: [] }, model: 'qwen3' })],
    }] as never);
    const { container } = renderDetail({ runs: [normal] });
    expand(container, 'n1');
    expect(await screen.findByTestId('wf-step-shadow-compare-lire')).toBeInTheDocument();
    expect(workflowsApi.stepShadows).toHaveBeenCalledWith('wf-1', 'n1');
    expect(screen.getByTestId('wf-shadow-exec-lire-main')).toBeInTheDocument();
    expect(screen.getByTestId('wf-shadow-exec-lire-qwen-differs').textContent).toContain('Ollama');
  });

  it('shows no comparison in a run whose steps ran no shadow', async () => {
    vi.mocked(workflowsApi.stepShadows).mockResolvedValue([]);
    const { container } = renderDetail({ runs: [normal] });
    expand(container, 'n1');
    await waitFor(() => expect(workflowsApi.stepShadows).toHaveBeenCalled());
    expect(screen.queryByTestId('wf-step-shadow-compare')).toBeNull();
  });
});
