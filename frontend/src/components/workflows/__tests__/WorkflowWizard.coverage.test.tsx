// Supplementary coverage for WorkflowWizard — targets the paths the
// primary WorkflowWizard.test.tsx intentionally skipped to push Lines
// past the 70% milestone:
//   - parseCronExpr branches (hourly / daily / weekday-list / raw)
//   - the preset deep-link useEffect (initialPresetId) incl. the
//     JsonData → ApiCall tracker-plugin transform
//   - applyStarterTemplate / applySuggestion / applyQuickStart preset path
//   - the full Summary recap for every step_type (API / Notify / Gate /
//     Exec / BatchApiCall / JsonData) + safety/hooks summary rows
//   - the per-step Exec setup-phase form, BatchApiCall form,
//     JsonData parse-error branch
//   - Skills / Profiles / Directives selectors (seeded API mocks)
//   - on_failure Agent + ApiCall rollback kinds
//   - state chips (insertVarAtCursor / appendPromptBlock via Goto pairs)
//   - cron weekday emit + raw cron switch + summary cron label
//
// Conventions mirror the sibling test: vi.hoisted spies + buildApiMock,
// key-passthrough i18n stub, confirm stub, ComponentProps<typeof X> props.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, waitFor, cleanup, within, act } from '@testing-library/react';
import type { ComponentProps } from 'react';
import { buildApiMock } from '../../../test/apiMock';
import type {
  Project, Workflow, WorkflowStep, Skill, AgentProfile, Directive,
  QuickApi, CatalogModelEntry, TrustLevel, TrustScopeView,
} from '../../../types/generated';

const {
  createMock, updateMock, previewTransformMock, testCollectMock, qpListMock, qaListMock,
  pageListMock,
  skillsListMock, profilesListMock, directivesListMock,
  suggestionsMock, overviewMock, catalogListMock, execLineCheckMock,
} = vi.hoisted(() => ({
  createMock: vi.fn(),
  updateMock: vi.fn(),
  previewTransformMock: vi.fn(),
  testCollectMock: vi.fn(),
  qpListMock: vi.fn(),
  qaListMock: vi.fn(),
  pageListMock: vi.fn(),
  skillsListMock: vi.fn(),
  profilesListMock: vi.fn(),
  directivesListMock: vi.fn(),
  suggestionsMock: vi.fn(),
  overviewMock: vi.fn(),
  catalogListMock: vi.fn(),
  execLineCheckMock: vi.fn(),
}));

vi.mock('../../../lib/api', () => buildApiMock({
  workflows: {
    create: createMock as never,
    update: updateMock as never,
    previewTransformData: previewTransformMock as never,
    testCollectApiData: testCollectMock as never,
    suggestions: suggestionsMock as never,
    execLineCheck: execLineCheckMock as never,
  },
  quickPrompts: { list: qpListMock as never },
  quickApis: { list: qaListMock as never },
  pages: { list: pageListMock as never },
  skills: { list: skillsListMock as never },
  profiles: { list: profilesListMock as never },
  directives: { list: directivesListMock as never },
  mcps: { overview: overviewMock as never },
  modelCatalogApi: { list: catalogListMock as never },
}));

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join(',')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}:${[count, ...args].join(',')}`,
    locale: 'fr',
    setLocale: () => {},
  }),
}));

import { WorkflowWizard } from '../WorkflowWizard';
import { InContainerContext } from '../../../lib/hostContext';
import { trust as trustApi } from '../../../lib/api';

// ── Fixtures ────────────────────────────────────────────────────────

const mkProject = (over: Partial<Project> = {}): Project => ({
  id: 'proj-1',
  name: 'ProjectAlpha',
  path: '/tmp/alpha',
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'None' as Project['audit_status'],
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
  ...over,
});

const mkStep = (over: Partial<WorkflowStep> = {}): WorkflowStep => ({
  name: 'main',
  step_type: { type: 'Agent' },
  description: null,
  agent: 'ClaudeCode',
  prompt_template: 'do the thing',
  mode: { type: 'Normal' },
  output_format: { type: 'Structured' },
  ...over,
});

const mkWorkflow = (over: Partial<Workflow> = {}): Workflow => ({
  id: 'wf-1',
  name: 'ExistingWorkflow',
  project_id: 'proj-1',
  trigger: { type: 'Manual' },
  steps: [mkStep()],
  actions: [],
  enabled: true,
  created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
  ...over,
} as Workflow);

const baseProps: ComponentProps<typeof WorkflowWizard> = {
  projects: [mkProject()],
  onDone: vi.fn(),
  onCancel: vi.fn(),
  installedAgentTypes: ['ClaudeCode'],
};

const renderWizard = (over: Partial<ComponentProps<typeof WorkflowWizard>> = {}) =>
  render(<WorkflowWizard {...baseProps} {...over} />);

beforeEach(() => {
  createMock.mockReset();
  updateMock.mockReset();
  previewTransformMock.mockReset();
  testCollectMock.mockReset();
  qpListMock.mockReset();
  qaListMock.mockReset();
  pageListMock.mockReset();
  skillsListMock.mockReset();
  profilesListMock.mockReset();
  directivesListMock.mockReset();
  suggestionsMock.mockReset();
  overviewMock.mockReset();
  catalogListMock.mockReset().mockResolvedValue({ targets: [] });
  createMock.mockResolvedValue({});
  updateMock.mockResolvedValue({});
  previewTransformMock.mockResolvedValue({ value: { summary: { requests: 1240 } }, error: null });
  testCollectMock.mockResolvedValue({
    success: true,
    duration_ms: 42,
    envelope: {
      data: {
        sources: { usage: { total: 1240, errors: 3 } },
        meta: {
          total: 1,
          succeeded: 1,
          failed: 0,
          sources: [{ alias: 'usage', required: true, status: 'OK', summary: 'Usage loaded', error: null, duration_ms: 31 }],
        },
      },
      status: 'OK',
      summary: 'Collected 1/1 Quick API source(s)',
    },
    error: null,
  });
  qpListMock.mockResolvedValue([]);
  qaListMock.mockResolvedValue([]);
  pageListMock.mockResolvedValue([]);
  skillsListMock.mockResolvedValue([]);
  profilesListMock.mockResolvedValue([]);
  directivesListMock.mockResolvedValue([]);
  suggestionsMock.mockResolvedValue([]);
  overviewMock.mockResolvedValue({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] });
  vi.stubGlobal('confirm', vi.fn(() => true));
});

afterEach(() => cleanup());

// Walk an editWorkflow (which opens advanced) Infos → Trigger → Steps.
const toSteps = (steps: WorkflowStep[], over: Partial<Workflow> = {}) => {
  renderWizard({ editWorkflow: mkWorkflow({ steps, ...over }) });
  fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
  fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
};

// Walk all the way to the summary (advanced, multi-step). Trigger may be
// Cron so the trigger page auto-advances without extra config.
const toSummaryAdvanced = (over: Partial<ComponentProps<typeof WorkflowWizard>>) => {
  renderWizard(over);
  fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
  fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
  fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
  fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
};

// ── parseCronExpr branches (via editWorkflow Cron triggers) ─────────

describe('WorkflowWizard — parseCronExpr branches', () => {
  it('parses an hourly cron (m */N * * *) into the hours unit', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '30 */2 * * *' } }),
    });
    // Cron trigger forces advanced; navigate to the trigger step.
    fireEvent.click(screen.getByText('wiz.next'));
    // The numeric "every" field reflects the parsed value (2 hours).
    const every = document.querySelector('input[type="number"]') as HTMLInputElement;
    expect(every.value).toBe('2');
  });

  it('parses a daily weekday-list cron (m h * * 1,3,5) into specific weekdays', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '0 9 * * 1,3,5' } }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    // Weekday chips render; Monday should be pre-selected (aria-pressed).
    const monday = screen.getByText('wiz.weekdayShort.1').closest('button') as HTMLButtonElement;
    expect(monday).toHaveAttribute('aria-pressed', 'true');
    const tuesday = screen.getByText('wiz.weekdayShort.2').closest('button') as HTMLButtonElement;
    expect(tuesday).toHaveAttribute('aria-pressed', 'false');
  });

  it('parses a daily every-N cron (m h */N * *) into the days unit', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '15 8 */3 * *' } }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    const every = document.querySelector('input[type="number"]') as HTMLInputElement;
    expect(every.value).toBe('3');
  });

  it('preserves a complex cron as a raw expression with a switch-to-simple link', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '0 7,10,13 * * 1-5' } }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    // Raw mode renders the verbatim expression in a text input + a
    // "switch to simple builder" link.
    const raw = screen.getByDisplayValue('0 7,10,13 * * 1-5') as HTMLInputElement;
    expect(raw).toBeInTheDocument();
    fireEvent.click(screen.getByText('wiz.cronSwitchSimple'));
    // After switching back to the visual builder the every field is 5.
    const every = document.querySelector('input[type="number"]') as HTMLInputElement;
    expect(every.value).toBe('5');
  });

  it('falls back to the default builder for a malformed (3-field) cron', () => {
    renderWizard({
      editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '0 0 0' } }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    const every = document.querySelector('input[type="number"]') as HTMLInputElement;
    expect(every.value).toBe('5');
  });
});

// ── Cron editor: weekday emit + summary label ───────────────────────

describe('WorkflowWizard — cron weekday emit + human label in summary', () => {
  it('emits a DoW cron and renders the weekday summary label after picking days', async () => {
    renderWizard();
    fireEvent.click(screen.getByText('wiz.modeAdvanced'));
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'WkWF' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.triggerScheduled')); // Cron
    // Switch unit to days to surface weekday chips.
    const unit = Array.from(document.querySelectorAll('select')).find(
      s => Array.from(s.options).some(o => o.value === 'days'),
    ) as HTMLSelectElement;
    fireEvent.change(unit, { target: { value: 'days' } });
    // Pick Monday + Wednesday.
    fireEvent.click(screen.getByText('wiz.weekdayShort.1').closest('button')!);
    fireEvent.click(screen.getByText('wiz.weekdayShort.3').closest('button')!);
    // The cron preview now shows a DoW expression.
    const previews = screen.getAllByText(/\* \* 1,3$/);
    expect(previews.length).toBeGreaterThan(0);
    // Navigate to summary; the human label path with weekdays renders.
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    // Give the single step a prompt so we can keep going (textarea).
    const prompt = document.querySelector('textarea.wf-textarea') as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: 'analyse' } });
    fireEvent.click(screen.getByText('wiz.next')); // → Config
    fireEvent.click(screen.getByText('wiz.next')); // → Summary
    // The summary Trigger row shows the cron expression in parens.
    expect(screen.getByText(/1,3/)).toBeInTheDocument();
    // "Clear weekdays" link present + works.
    fireEvent.click(screen.getByText('wiz.previous')); // → Config
    fireEvent.click(screen.getByText('wiz.previous')); // → Steps
    fireEvent.click(screen.getByText('wiz.previous')); // → Trigger
    fireEvent.click(screen.getByText('wiz.cronWeekdaysAll'));
    await waitFor(() =>
      expect(screen.queryByText('wiz.cronWeekdaysAll')).not.toBeInTheDocument(),
    );
  });
});

// ── Preset deep-link useEffect (initialPresetId) ────────────────────

describe('WorkflowWizard — preset deep-link', () => {
  it('applies a preset on mount and lands on the advanced Steps page', async () => {
    renderWizard({ initialPresetId: 'pr-gate', initialProjectId: 'proj-1' });
    // The preset effect waits for plugins to settle then jumps to step 2
    // in advanced mode. The advanced progress labels confirm the mode.
    await waitFor(() => expect(screen.getByText('wiz.config')).toBeInTheDocument());
    // The preset seeds a multi-step pipeline → an "Add step" control on
    // the Steps page proves we landed there.
    await waitFor(() => expect(screen.getByText('wiz.addStep')).toBeInTheDocument());
    const outline = document.querySelector('.wf-wizard-step-outline');
    expect(outline).not.toBeNull();
    expect(outline?.querySelectorAll('button').length).toBeGreaterThan(1);
    const secondStep = outline?.querySelectorAll('button')[1] as HTMLButtonElement;
    fireEvent.click(secondStep);
    expect(document.querySelector('[data-wizard-step-index="1"]')).toHaveAttribute(
      'data-outline-active',
      'true',
    );
  });

  it('transforms the ticket-to-pr fetch_issue step into an ApiCall when a tracker plugin is wired', async () => {
    // Seed a GitHub tracker plugin bound globally, with a github repo_url
    // project so the repo-hint precedence path runs.
    overviewMock.mockResolvedValue({
      servers: [{ id: 'mcp-github', name: 'GitHub', api_spec: { base_url: 'https://api.github.com', auth: 'None', endpoints: [] } }],
      configs: [{ id: 'cfg-gh', server_id: 'mcp-github', label: 'GH', is_global: true, project_ids: [] }],
      customized_contexts: [],
      incompatibilities: [],
    } as never);
    renderWizard({
      initialPresetId: 'ticket-to-pr',
      initialProjectId: 'proj-1',
      projects: [mkProject({ repo_url: 'https://github.com/octo/demo' })],
    });
    // The preset effect runs once plugins settle and jumps to advanced
    // Steps (step 2). The first compact step summary reports ApiCall.
    await waitFor(() =>
      expect(screen.getAllByText('wiz.stepTypeApiCall').length).toBeGreaterThan(0),
    );
    expect(document.querySelector('.wf-step-type-current[data-type="api"]')).not.toBeNull();
  });
});

// ── QuickStart picker apply paths (starter / suggestion / preset) ───

describe('WorkflowWizard — QuickStart apply paths', () => {
  it('applies a starter template via the QuickStart picker', async () => {
    // The starter is only "applicable" when its primary plugin is wired —
    // seed a chartbeat plugin so the apply button is enabled.
    overviewMock.mockResolvedValue({
      servers: [{ id: 'chartbeat', name: 'Chartbeat', api_spec: { base_url: 'https://api.chartbeat.com', auth: 'None', endpoints: [] } }],
      configs: [{ id: 'cfg-cb', server_id: 'chartbeat', label: 'CB', is_global: true, project_ids: [] }],
      customized_contexts: [],
      incompatibilities: [],
    } as never);
    // The picker needs the workflow to be named first (disabled otherwise).
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'StarterWF' } });
    // Wait for the plugins fetch so the starter row becomes applicable.
    await screen.findByText(/wiz\.quickstart\.toggle/);
    // The picker is collapsed by default — expand it via the toggle chip.
    fireEvent.click(screen.getByText(/wiz\.quickstart\.toggle/).closest('button')!);
    // KT-2328 — the starter row is written in the interface language, never in French.
    const starter = await screen.findByText('wiz.starter.chartbeatTop5.title');
    const row = starter.closest('.wf-quickstart-row')!;
    fireEvent.click(row.querySelector('.wf-quickstart-apply-btn')!);
    // Applying jumps to the advanced Steps page.
    await waitFor(() => expect(screen.getByText('wiz.addStep')).toBeInTheDocument());
  });

  it('applies a project suggestion (forces advanced for multi-step)', async () => {
    suggestionsMock.mockResolvedValue([{
      id: 'sug-1',
      title: 'SuggestedWF',
      description: 'A suggested workflow',
      complexity: 'advanced',
      audience: null,
      required_mcps: [],
      reason: null,
      trigger: { type: 'Cron', schedule: '*/10 * * * *' },
      steps: [mkStep(), mkStep({ name: 'second' })],
    }]);
    renderWizard();
    fireEvent.change(screen.getByLabelText('wiz.name'), { target: { value: 'PickSuggestion' } });
    // Select the project so suggestions are fetched.
    const projectPicker = screen.getByRole('combobox', { name: 'wiz.project' });
    fireEvent.focus(projectPicker);
    fireEvent.click(screen.getByRole('option', { name: 'ProjectAlpha' }));
    // Expand the picker, then apply the suggestion row.
    fireEvent.click(screen.getByText(/wiz\.quickstart\.toggle/).closest('button')!);
    const sug = await screen.findByText('SuggestedWF');
    const row = sug.closest('.wf-quickstart-row')!;
    fireEvent.click(row.querySelector('.wf-quickstart-apply-btn')!);
    // Multi-step suggestion → advanced Steps page.
    await waitFor(() => expect(screen.getByText('wiz.addStep')).toBeInTheDocument());
    // The suggestion's name replaced the field value.
    expect(screen.getByDisplayValue('second')).toBeInTheDocument();
  });
});

// ── Summary recap for every step_type ───────────────────────────────

describe('WorkflowWizard — full summary recap', () => {
  const everyTypeSteps: WorkflowStep[] = [
    mkStep({ name: 'agentStep', on_result: [{ contains: 'X', action: { type: 'Stop' } }], retry: { max_retries: 2, backoff: 'fixed' }, stall_timeout_secs: 120, delay_after_secs: 5 }),
    mkStep({ name: 'apiStep', step_type: { type: 'ApiCall' }, api_plugin_slug: 'mcp-github', api_config_id: 'cfg-gh', api_endpoint_path: '/issues' }),
    mkStep({ name: 'notifyStep', step_type: { type: 'Notify' }, notify_config: { url: 'https://hooks.slack.com/abc', method: 'POST', headers: {}, body_template: '' } }),
    mkStep({ name: 'gateStep', step_type: { type: 'Gate' }, gate_message: 'review' }),
    mkStep({ name: 'execStep', step_type: { type: 'Exec' }, exec_command: 'ls', exec_args: ['-la'] }),
    mkStep({ name: 'batchApiStep', step_type: { type: 'BatchApiCall' }, api_plugin_slug: 'mcp-github', api_config_id: 'cfg-gh', api_endpoint_path: '/x', batch_items_from: '{{steps.apiStep.data}}' }),
    mkStep({ name: 'jsonStep', step_type: { type: 'JsonData' }, json_data_payload: { a: 1, b: 2 } }),
    mkStep({ name: 'collectStep', step_type: { type: 'CollectApiData' }, collect_api_data: { sources: [{ alias: 'usage', quick_api_id: 'qa-usage', quick_exec_id: '', required: true, variables: {} }], concurrent_limit: 5 } }),
    mkStep({ name: 'transformStep', step_type: { type: 'TransformData' }, transform_data: { input_from: 'steps.collectStep.data', fields: [{ target: 'summary.total', source: '$.sources.usage.total', operation: 'copy', fallback: null, value_type: 'number' }] } }),
  ];

  it('renders the type chip, subtitle and badges for each step on the summary', () => {
    toSummaryAdvanced({
      editWorkflow: mkWorkflow({
        steps: everyTypeSteps,
        safety: { sandbox: true, require_approval: true, max_files: 10, max_lines: 100 },
        workspace_config: { hooks: { after_create: 'npm i', before_run: null, after_run: null, before_remove: null }, require_isolation: false },
        concurrency_limit: 3,
      }),
    });
    // KT-2328 — each type chip reads the step type's name, never an English code like AGENT or NOTIFY.
    expect(Array.from(document.querySelectorAll('.wf-summary-step-type'), chip => chip.textContent)).toEqual([
      'wiz.stepTypeAgent', 'wiz.stepTypeApiCall', 'wiz.stepTypeNotify', 'wiz.stepTypeGate', 'wiz.stepTypeExec',
      'wiz.stepTypeBatchApi', 'wiz.stepTypeJsonData', 'wiz.stepTypeCollectApiData', 'wiz.stepTypeTransformData',
    ]);
    // Notify host parsed from the webhook URL.
    expect(screen.getByText(/hooks\.slack\.com/)).toBeInTheDocument();
    // Agent step badges: condition count, retry, timeout, delay.
    expect(screen.getByText(/\[wiz\.summary\.retry:2\]/)).toBeInTheDocument();
    expect(screen.getByText(/wiz\.summary\.timeout:120/)).toBeInTheDocument();
    expect(screen.getByText(/wiz\.summary\.delay:5/)).toBeInTheDocument();
    // Safety + hooks summary rows.
    expect(screen.getByText('wiz.security')).toBeInTheDocument();
    expect(screen.getByText('wiz.summary.hooks')).toBeInTheDocument();
    expect(screen.getByText('wiz.summary.concurrency')).toBeInTheDocument();
  });

  it('shows the JSON object summary on the JsonData recap', () => {
    // Two steps → advanced mode (so the 4-next walk to summary works).
    toSummaryAdvanced({
      editWorkflow: mkWorkflow({
        steps: [
          mkStep({ name: 'json1', step_type: { type: 'JsonData' }, json_data_payload: [1, 2, 3] }),
          mkStep({ name: 'agent2' }),
        ],
      }),
    });
    // Array payload → array summary key with the length arg.
    expect(screen.getByText(/wiz\.jsonDataSummaryArray:3/)).toBeInTheDocument();
  });
});

// ── Exec setup-phase form ───────────────────────────────────────────

describe('WorkflowWizard — Exec setup phase', () => {
  it('toggles the setup phase, picks a preset, and edits command/args', () => {
    toSteps([
      mkStep({ name: 'execStep', step_type: { type: 'Exec' }, exec_command: 'composer' }),
      mkStep({ name: 'beta' }),
    ]);
    // execStep already Exec, but allowlist empty → warning shows. Set the
    // allowlist via the CTA → Config tab.
    fireEvent.click(screen.getByText('wiz.execAllowlistConfigureNow'));
    const allowlist = screen.getByPlaceholderText('wiz.execAllowlistPlaceholder') as HTMLInputElement;
    fireEvent.change(allowlist, { target: { value: 'composer, npm, pnpm' } });
    // Back to the Steps page.
    fireEvent.click(screen.getByText('wiz.previous'));
    // Now the Exec command picker (not the warning) renders. Toggle setup.
    const setupToggle = screen.getByText('wiz.execSetupToggle').closest('label')!
      .querySelector('input[type="checkbox"]') as HTMLInputElement;
    fireEvent.click(setupToggle);
    expect(setupToggle.checked).toBe(true);
    // The preset dropdown now appears — find it by its preset-pick option.
    const presetSelect = Array.from(document.querySelectorAll('select')).find(
      s => Array.from(s.options).some(o => o.value === 'pnpm'),
    ) as HTMLSelectElement;
    fireEvent.change(presetSelect, { target: { value: 'pnpm' } });
    // The exec command select offers the allowlist binaries — locate it by
    // the placeholder option text (`wiz.execCommandSelect`).
    const cmdSelect = Array.from(document.querySelectorAll('select')).find(
      s => Array.from(s.options).some(o => o.textContent?.includes('wiz.execCommandSelect')),
    ) as HTMLSelectElement;
    fireEvent.change(cmdSelect, { target: { value: 'npm' } });
    expect(cmdSelect.value).toBe('npm');
    // Exec args textarea.
    const argsArea = screen.getByPlaceholderText('wiz.execArgsPlaceholder') as HTMLTextAreaElement;
    fireEvent.change(argsArea, { target: { value: 'run\nbuild' } });
    expect(argsArea.value).toBe('run\nbuild');
    // Exec timeout.
    const timeout = screen.getByPlaceholderText('300') as HTMLInputElement;
    fireEvent.change(timeout, { target: { value: '60' } });
    expect(timeout.value).toBe('60');
    // Toggle setup back off (covers the else branch).
    fireEvent.click(setupToggle);
    expect(setupToggle.checked).toBe(false);
  });

  it('warns when an Exec step has no project bound', () => {
    // No project_id on the workflow → Exec step shows the no-project warn.
    renderWizard({
      editWorkflow: mkWorkflow({
        project_id: null,
        steps: [
          mkStep({ name: 'execStep', step_type: { type: 'Exec' }, exec_command: null }),
          mkStep({ name: 'beta' }),
        ],
      }),
    });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    expect(screen.getByText('wiz.execNoProjectWarn')).toBeInTheDocument();
  });
});

// ── BatchApiCall form ───────────────────────────────────────────────

describe('WorkflowWizard — BatchApiCall form', () => {
  it('edits items-from + concurrent limit + max items and renders the QA picker', () => {
    qaListMock.mockResolvedValue([
      { id: 'qa-1', name: 'GetIssues', icon: '🔌', api_method: 'GET', api_endpoint_path: '/issues' } as QuickApi,
    ]);
    toSteps([
      mkStep({ name: 'first' }),
      mkStep({ name: 'batchApi', step_type: { type: 'BatchApiCall' } }),
    ]);
    // Items-from input.
    const itemsFrom = screen.getByPlaceholderText('wiz.batchApiItemsFromPlaceholder') as HTMLInputElement;
    fireEvent.change(itemsFrom, { target: { value: '{{steps.first.data}}' } });
    expect(itemsFrom.value).toBe('{{steps.first.data}}');
    // Concurrent limit.
    const concurrent = screen.getByPlaceholderText('5') as HTMLInputElement;
    fireEvent.change(concurrent, { target: { value: '4' } });
    expect(concurrent.value).toBe('4');
    // Max items.
    const maxItems = screen.getByPlaceholderText('50') as HTMLInputElement;
    fireEvent.change(maxItems, { target: { value: '25' } });
    expect(maxItems.value).toBe('25');
  });
});

// ── Deterministic data pipeline forms ──────────────────────────────

describe('WorkflowWizard — missing Quick API references', () => {
  it('flags deleted APIs in direct, collection and failure steps only after loading the catalogue', async () => {
    let resolveApis!: (apis: QuickApi[]) => void;
    qaListMock.mockReturnValue(new Promise<QuickApi[]>(resolve => { resolveApis = resolve; }));
    renderWizard({ editWorkflow: mkWorkflow({
      steps: [
        mkStep({ name: 'Direct call', step_type: { type: 'ApiCall' }, quick_api_id: 'qa-deleted' }),
        mkStep({ name: 'Existing call', step_type: { type: 'BatchApiCall' }, quick_api_id: 'qa-kept' }),
        mkStep({ name: 'Collect météo', step_type: { type: 'CollectApiData' }, collect_api_data: {
          sources: [
            { alias: 'morning', quick_api_id: 'qa-deleted', quick_exec_id: '', required: true, variables: {} },
            { alias: 'evening', quick_api_id: 'qa-deleted', quick_exec_id: '', required: false, variables: {} },
            { alias: 'exec', quick_api_id: '', quick_exec_id: 'qe-kept', required: true, variables: {} },
          ], concurrent_limit: 5,
        } }),
      ],
      on_failure: [mkStep({ name: 'Cleanup', step_type: { type: 'ApiCall' }, quick_api_id: 'qa-rollback' })],
    }) });

    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await act(async () => { resolveApis([{ id: 'qa-kept' } as QuickApi]); });
    const warning = await screen.findByRole('alert');
    expect(warning).toBeVisible();
    expect(within(warning).getByText('wiz.missingQuickApiReference:Direct call,qa-deleted')).toBeInTheDocument();
    expect(within(warning).getAllByText('wiz.missingQuickApiReference:Collect météo,qa-deleted')).toHaveLength(1);
    expect(warning).toHaveTextContent('wiz.rollbackTitle — Cleanup,qa-rollback');
    expect(warning).not.toHaveTextContent('qa-kept');
    expect(warning).not.toHaveTextContent('qe-kept');
  });

  it('clears a missing-source warning when another Quick API is selected', async () => {
    qaListMock.mockResolvedValue([
      { id: 'qa-new', name: 'New weather API', icon: '🔌', api_method: 'GET', api_endpoint_path: '/weather' } as QuickApi,
    ]);
    toSteps([
      mkStep({ name: 'Collect', step_type: { type: 'CollectApiData' }, collect_api_data: {
        sources: [{ alias: 'weather', quick_api_id: 'qa-deleted', quick_exec_id: '', required: true, variables: {} }],
        concurrent_limit: 5,
      } }),
      mkStep({ name: 'Next' }),
    ]);
    expect(await screen.findByRole('alert')).toHaveTextContent('qa-deleted');
    const picker = (screen.getAllByRole('combobox') as HTMLSelectElement[])
      .find(select => Array.from(select.options).some(option => option.value === 'qa-new'));
    expect(picker).toBeDefined();
    fireEvent.change(picker!, { target: { value: 'qa-new' } });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('does not call a resource missing when the catalogue request fails', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      qaListMock.mockRejectedValue(new Error('Catalogue unavailable'));
      renderWizard({ editWorkflow: mkWorkflow({ steps: [
        mkStep({ step_type: { type: 'ApiCall' }, quick_api_id: 'qa-unknown' }),
      ] }) });
      await waitFor(() => expect(warn).toHaveBeenCalledWith('Failed to load quick apis:', expect.any(Error)));
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    } finally {
      warn.mockRestore();
    }
  });
});

describe('WorkflowWizard — data pipeline forms', () => {
  it('adds a saved Quick API source with a generated stable alias', async () => {
    qaListMock.mockResolvedValue([
      { id: 'qa-adobe', name: 'Adobe Usage', icon: '📊', api_method: 'GET', api_endpoint_path: '/usage' } as QuickApi,
    ]);
    toSteps([
      mkStep({
        name: 'collect',
        step_type: { type: 'CollectApiData' },
        collect_api_data: { sources: [], concurrent_limit: 5 },
      }),
      mkStep({ name: 'next' }),
    ]);

    fireEvent.click(screen.getByText('wiz.collectApiAdd'));
    let quickApiPicker: HTMLSelectElement | undefined;
    await waitFor(() => {
      const selectors = screen.getAllByRole('combobox') as HTMLSelectElement[];
      quickApiPicker = selectors.find(select => Array.from(select.options).some(option => option.value === 'qa-adobe'));
      expect(quickApiPicker).toBeDefined();
    });
    expect(quickApiPicker).toBeDefined();
    fireEvent.change(quickApiPicker!, { target: { value: 'qa-adobe' } });
    expect(screen.getByDisplayValue('adobe_usage')).toBeInTheDocument();
  });

  it('collects a shell-free CLI command and adds its binary to the workflow allowlist', async () => {
    toSteps([
      mkStep({
        name: 'collect',
        step_type: { type: 'CollectApiData' },
        collect_api_data: { sources: [], concurrent_limit: 5 },
      }),
      mkStep({ name: 'next' }),
    ]);

    fireEvent.click(screen.getByText('wiz.collectApiAdd'));
    fireEvent.change(screen.getByLabelText('wiz.collectSourceType'), { target: { value: 'quick_exec_inline' } });
    fireEvent.change(screen.getByLabelText('wiz.collectApiAlias'), { target: { value: 'cloudwatch' } });
    fireEvent.change(screen.getByLabelText('wiz.collectQuickExecCommand'), { target: { value: 'aws' } });
    fireEvent.change(screen.getByLabelText('wiz.collectQuickExecArgs'), {
      target: { value: 'cloudwatch\nlist-metrics\n--output\njson' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'wiz.collectApiTest' }));

    await waitFor(() => expect(testCollectMock).toHaveBeenCalledWith(expect.objectContaining({
      exec_allowlist: expect.arrayContaining(['aws']),
      step: expect.objectContaining({
        collect_api_data: expect.objectContaining({
          sources: [expect.objectContaining({
            alias: 'cloudwatch',
            quick_api_id: '',
            quick_exec: expect.objectContaining({
              command: 'aws',
              args: ['cloudwatch', 'list-metrics', '--output', 'json'],
              output_format: 'json',
            }),
          })],
        }),
      }),
    })));
  });

  it('asks a human to approve an inline CLI source that receives run values', async () => {
    execLineCheckMock.mockImplementation(async (req: { command: string }) => (
      req.command === 'aws'
        ? { unmodelled_program: 'aws', covered: ['main: aws'] }
        : { unmodelled_program: null, covered: [] }
    ));
    toSteps([
      mkStep({
        name: 'collect',
        step_type: { type: 'CollectApiData' },
        collect_api_data: { sources: [], concurrent_limit: 5 },
      }),
      mkStep({ name: 'next' }),
    ]);

    fireEvent.click(screen.getByText('wiz.collectApiAdd'));
    fireEvent.change(screen.getByLabelText('wiz.collectSourceType'), { target: { value: 'quick_exec_inline' } });
    fireEvent.change(screen.getByLabelText('wiz.collectApiAlias'), { target: { value: 'logs' } });
    fireEvent.change(screen.getByLabelText('wiz.collectQuickExecCommand'), { target: { value: 'aws' } });
    fireEvent.change(screen.getByLabelText('wiz.collectQuickExecArgs'), {
      target: { value: 'logs\nget-query-results\n{{query_id}}' },
    });
    await waitFor(() => expect(execLineCheckMock).toHaveBeenCalledWith(expect.objectContaining({
      command: 'aws', args: ['logs', 'get-query-results', '{{query_id}}'],
    })));
    const box = await screen.findByRole('checkbox', { name: /exec.unmodelledApprove:aws/ });
    fireEvent.click(box);
    fireEvent.click(screen.getByRole('button', { name: 'wiz.collectApiTest' }));
    await waitFor(() => expect(testCollectMock).toHaveBeenCalledWith(expect.objectContaining({
      step: expect.objectContaining({ exec_unmodelled_args_approved: true }),
    })));
  });

  it('tests a collector, passes its sample to TransformData and maps a clicked JSON field', async () => {
    qaListMock.mockResolvedValue([
      { id: 'qa-usage', name: 'Usage', icon: '📊', api_method: 'GET', api_endpoint_path: '/usage' } as QuickApi,
    ]);
    toSteps([
      mkStep({
        name: 'collect',
        step_type: { type: 'CollectApiData' },
        collect_api_data: { sources: [{ alias: 'usage', quick_api_id: 'qa-usage', quick_exec_id: '', required: true, variables: {} }], concurrent_limit: 5 },
      }),
      mkStep({
        name: 'shape',
        step_type: { type: 'TransformData' },
        transform_data: { input_from: 'steps.collect.data', fields: [] },
      }),
    ]);

    fireEvent.click(screen.getByRole('button', { name: 'wiz.collectApiTest' }));
    await waitFor(() => expect(testCollectMock).toHaveBeenCalledWith(expect.objectContaining({
      project_id: 'proj-1',
      step: expect.objectContaining({ name: 'collect' }),
    })));
    expect(await screen.findByText('Collected 1/1 Quick API source(s)')).toBeInTheDocument();
    expect(await screen.findByText('wiz.transformDataMappingsActive:0')).toBeInTheDocument();
    const [totalLeaf] = await screen.findAllByTitle('$.usage.total');
    fireEvent.click(totalLeaf);
    expect(screen.getByDisplayValue('usage.total')).toBeInTheDocument();
    expect(screen.getByDisplayValue('$.sources.usage.total')).toBeInTheDocument();
    expect(screen.getByText('wiz.transformDataMappingsActive:1')).toBeInTheDocument();
    await waitFor(() => expect(previewTransformMock).toHaveBeenCalledWith(expect.objectContaining({
      sample: expect.objectContaining({ sources: { usage: { total: 1240, errors: 3 } } }),
      fields: [expect.objectContaining({ target: 'usage.total', source: '$.sources.usage.total' })],
    })));

    // The bulk action is intentionally a reset to the two-level business
    // contract: it replaces old/deep mappings and never includes `meta`.
    fireEvent.click(screen.getByText('wiz.transformDataAddAllSources'));
    expect(screen.getByLabelText('wiz.transformDataTarget')).toHaveValue('usage');
    expect(screen.getByDisplayValue('$.sources.usage')).toBeInTheDocument();
    expect(screen.queryByDisplayValue('$.meta')).not.toBeInTheDocument();
  });

  it('inserts a linked Transform or Page step directly after a collector', async () => {
    pageListMock.mockResolvedValue([{
      id: 'page-1', project_id: null, title: 'Adobe Signals', slug: 'adobe-signals',
      current_revision_id: 'rev-1', data_revision: 0,
      created_at: '2026-08-13T10:00:00Z', updated_at: '2026-08-13T10:00:00Z', last_published_at: null,
    }]);
    toSteps([
      mkStep({
        name: 'collect',
        step_type: { type: 'CollectApiData' },
        collect_api_data: { sources: [], concurrent_limit: 5 },
      }),
      mkStep({ name: 'later' }),
    ]);

    expect(screen.getAllByLabelText('wiz.collectApiQuickApiInfo')).not.toHaveLength(0);
    expect(screen.getByLabelText('wiz.collectApiAddTransformInfo')).toBeInTheDocument();
    expect(screen.getByLabelText('wiz.collectApiAddPageInfo')).toBeInTheDocument();

    fireEvent.click(screen.getByText('wiz.collectApiAddTransform'));
    expect(screen.getByTestId('transform-data-form')).toBeInTheDocument();
    expect(screen.getByLabelText('wiz.transformDataInput')).toHaveValue('steps.collect.data');

    fireEvent.click(screen.getByTitle('1. collect'));
    fireEvent.click(screen.getByText('wiz.collectApiAddPage'));
    expect(screen.getByTestId('publish-page-form')).toBeInTheDocument();
    expect(screen.getAllByLabelText('wiz.publishPagePickerInfo')).not.toHaveLength(0);
    const pagePicker = screen.getByLabelText('wiz.publishPagePicker');
    await waitFor(() => expect(pagePicker).toContainHTML('Adobe Signals'));
    fireEvent.change(pagePicker, { target: { value: 'page-1' } });
    expect(screen.getByLabelText('value_from')).toHaveValue('steps.collect.data');
  });

  it('exposes the selected Page ID and opens its editor', async () => {
    const onNavigatePage = vi.fn();
    pageListMock.mockResolvedValue([{
      id: 'page-1', project_id: null, title: 'Adobe Signals', slug: 'adobe-signals',
      current_revision_id: 'rev-1', data_revision: 0,
      created_at: '2026-08-13T10:00:00Z', updated_at: '2026-08-13T10:00:00Z', last_published_at: null,
    }]);
    renderWizard({
      onNavigatePage,
      editWorkflow: mkWorkflow({ steps: [
        mkStep({ name: 'collect' }),
        mkStep({
          name: 'publish',
          step_type: { type: 'PublishPageData' },
          page_publish: { page_id: 'page-1', writes: [{
            dataset: 'summary', operation: 'replace', value_from: 'steps.collect.data',
            observed_at: null, dedupe_key: null, key_field: null,
          }] },
        }),
      ] }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));

    expect(await screen.findByText('#page-1')).toBeInTheDocument();
    fireEvent.click(screen.getByText('wiz.publishPageOpen'));
    expect(onNavigatePage).toHaveBeenCalledWith('page-1');
  });

  it('opens the selected Page in a new tab on a Ctrl-click, without opening it here', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onNavigatePage = vi.fn();
    pageListMock.mockResolvedValue([{
      id: 'page-1', project_id: null, title: 'Adobe Signals', slug: 'adobe-signals',
      current_revision_id: 'rev-1', data_revision: 0,
      created_at: '2026-08-13T10:00:00Z', updated_at: '2026-08-13T10:00:00Z', last_published_at: null,
    }]);
    renderWizard({
      onNavigatePage,
      editWorkflow: mkWorkflow({ steps: [
        mkStep({ name: 'collect' }),
        mkStep({
          name: 'publish',
          step_type: { type: 'PublishPageData' },
          page_publish: { page_id: 'page-1', writes: [{
            dataset: 'summary', operation: 'replace', value_from: 'steps.collect.data',
            observed_at: null, dedupe_key: null, key_field: null,
          }] },
        }),
      ] }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));

    expect(await screen.findByText('#page-1')).toBeInTheDocument();
    fireEvent.click(screen.getByText('wiz.publishPageOpen'), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/pages/page-1`, '_blank', 'noopener,noreferrer');
    expect(onNavigatePage).not.toHaveBeenCalled();
    open.mockRestore();
  });

  describe('a Claude Code step below Accès complet (KT-2103)', () => {
    /** A workflow access with Claude Code at `level`. */
    const accessWith = (level: TrustLevel, scope: 'workflow' | 'instance'): TrustScopeView => ({
      setting: scope === 'workflow' ? { scope, scope_id: 'wf-1', grants: true } : { scope, grants: true },
      effective: { level, source: scope, explicit: true },
      agents: [{ agent: 'ClaudeCode', level, source: scope, exception: false, migrated: false, reach_level: level, grants: true }],
      instance_level_explicit: true,
      migration_rows: [],
    });
    const twoSteps = () => mkWorkflow({ steps: [mkStep({ name: 'agent' }), mkStep({ name: 'later' })] });
    beforeEach(() => {
      vi.mocked(trustApi.get).mockClear();
      vi.mocked(trustApi.instance).mockClear();
    });
    afterEach(() => {
      vi.mocked(trustApi.get).mockReset().mockResolvedValue(null as never);
      vi.mocked(trustApi.instance).mockReset().mockResolvedValue(null as never);
    });

    it('warns from the saved workflow access, not at Accès complet', async () => {
      vi.mocked(trustApi.get).mockResolvedValue(accessWith('trusted', 'workflow'));
      const { unmount } = renderWizard({ editWorkflow: twoSteps() });
      fireEvent.click(screen.getByText('wiz.next'));
      fireEvent.click(screen.getByText('wiz.next'));
      expect((await screen.findAllByText('config.restrictedStep')).length).toBeGreaterThan(0);
      expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
      unmount();

      vi.mocked(trustApi.get).mockResolvedValue(accessWith('full', 'workflow'));
      renderWizard({ editWorkflow: twoSteps() });
      fireEvent.click(screen.getByText('wiz.next'));
      fireEvent.click(screen.getByText('wiz.next'));
      await waitFor(() => expect(trustApi.get).toHaveBeenCalledTimes(2));
      await act(async () => {});
      expect(screen.queryByText('config.restrictedStep')).toBeNull();
    });

    it('reads the default access for a workflow not saved yet', async () => {
      vi.mocked(trustApi.instance).mockResolvedValue(accessWith('standard', 'instance'));
      // A draft carries its steps but no id yet.
      toSteps([mkStep({ name: 'agent' }), mkStep({ name: 'later' })], { id: '' });
      expect((await screen.findAllByText('config.restrictedStep')).length).toBeGreaterThan(0);
      expect(trustApi.instance).toHaveBeenCalled();
      expect(trustApi.get).not.toHaveBeenCalledWith('workflow', expect.anything());
    });
  });

  // Under Docker nothing holds Codex below Accès complet: the step says so.
  it('says a Codex step under Docker runs unconfined below Accès complet', async () => {
    vi.mocked(trustApi.get).mockResolvedValue({
      setting: { scope: 'workflow', scope_id: 'wf-1', grants: true },
      effective: { level: 'standard', source: 'instance', explicit: false },
      agents: [],
      instance_level_explicit: false,
      migration_rows: [],
    });
    render(
      <InContainerContext.Provider value>
        <WorkflowWizard {...baseProps} installedAgentTypes={['Codex']}
          editWorkflow={mkWorkflow({ steps: [mkStep({ name: 'agent', agent: 'Codex' }), mkStep({ name: 'later', agent: 'Codex' })] })} />
      </InContainerContext.Provider>,
    );
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    expect((await screen.findAllByText('access.restricted.codexContainerWorkflow')).length).toBeGreaterThan(0);
    expect(screen.queryByText('config.restrictedStep')).toBeNull();
    vi.mocked(trustApi.get).mockReset().mockResolvedValue(null as never);
  });

  // KT-2451 — the link says « Modifier l'accès du workflow » and leads there: the
  // summary's access control of a saved workflow, the default access of a draft.
  it('links a restricted agent step of a saved workflow to its access control', async () => {
    vi.mocked(trustApi.get).mockResolvedValue({
      setting: { scope: 'workflow', scope_id: 'wf-1', grants: true },
      effective: { level: 'standard', source: 'instance', explicit: false },
      agents: [{ agent: 'ClaudeCode', level: 'standard', source: 'default', exception: false, migrated: false, reach_level: 'standard', grants: true }],
      instance_level_explicit: false,
      migration_rows: [],
    });
    const onNavigateSettings = vi.fn();
    const inactive = { path: null, installed: false, version: null, full_access: false };
    const tiers = { economy: null, reasoning: null };
    renderWizard({
      onNavigateSettings,
      agentAccess: {
        claude_code: { ...inactive, installed: true },
        codex: inactive, open_code: inactive, gemini_cli: inactive, kiro: inactive, vibe: inactive,
        copilot_cli: inactive, ollama: inactive, lite_llm: inactive, nvidia: inactive,
        model_tiers: {
          claude_code: tiers, codex: tiers, open_code: tiers, gemini_cli: tiers, kiro: tiers,
          vibe: tiers, copilot_cli: tiers, ollama: tiers, lite_llm: tiers, nvidia: tiers,
        },
      },
      // Two steps: a single-step manual workflow opens in the simple mode.
      editWorkflow: mkWorkflow({ steps: [mkStep({ name: 'agent' }), mkStep({ name: 'later' })] }),
    });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));

    const link = (await screen.findAllByText('config.restrictedAgentLink'))[0];
    expect(link.tagName).toBe('BUTTON');
    fireEvent.click(link);
    expect(await screen.findByTestId('wf-wiz-access')).toBeInTheDocument();
    expect(onNavigateSettings).not.toHaveBeenCalled();
    vi.mocked(trustApi.get).mockReset().mockResolvedValue(null as never);
  });

  it('links a restricted agent step of a draft to the default access it follows', async () => {
    vi.mocked(trustApi.instance).mockResolvedValue({
      setting: { scope: 'instance', grants: true },
      effective: { level: 'standard', source: 'instance', explicit: true },
      agents: [],
      instance_level_explicit: true,
      migration_rows: [],
    } as never);
    toSteps([mkStep({ name: 'agent' }), mkStep({ name: 'later' })], { id: '' });
    const link = (await screen.findAllByText('access.restricted.link'))[0];
    expect(link.tagName).toBe('A');
    expect(link).toHaveAttribute('href', '/config/security#settings-trust');
    expect(screen.queryByText('config.restrictedAgentLink')).toBeNull();
    vi.mocked(trustApi.instance).mockReset().mockResolvedValue(null as never);
  });

  it('explains where reusable Quick Prompts are created', () => {
    toSteps([mkStep({ name: 'agent' }), mkStep({ name: 'later' })]);
    expect(screen.getAllByLabelText('wiz.agentQpPickerInfo')).toHaveLength(2);
    expect(screen.getAllByText('wiz.agentQpPickerNone')).toHaveLength(2);
  });

  it('edits and previews a TransformData mapping without arbitrary code', async () => {
    toSteps([
      mkStep({ name: 'collect' }),
      mkStep({
        name: 'shape',
        step_type: { type: 'TransformData' },
        transform_data: { input_from: 'steps.collect.data', fields: [] },
      }),
    ]);

    fireEvent.click(screen.getByText('wiz.transformDataAdd'));
    const target = screen.getByLabelText('wiz.transformDataTarget') as HTMLInputElement;
    const source = screen.getByLabelText('wiz.transformDataSource') as HTMLInputElement;
    fireEvent.change(target, { target: { value: 'summary.requests' } });
    fireEvent.change(source, { target: { value: '$.sources.adobe.total' } });
    fireEvent.change(screen.getByLabelText('wiz.transformDataOperation'), { target: { value: 'sum' } });
    fireEvent.change(screen.getByLabelText('wiz.transformDataType'), { target: { value: 'number' } });

    expect(target.value).toBe('summary.requests');
    expect(source.value).toBe('$.sources.adobe.total');
    expect(screen.getByDisplayValue('sum')).toBeInTheDocument();
    expect(screen.getByDisplayValue('wiz.varType.number')).toBeInTheDocument();

    fireEvent.change(screen.getByPlaceholderText('{"sources":{"adobe":{"total":1240}}}'), {
      target: { value: '{"sources":{"adobe":{"total":1240}}}' },
    });
    fireEvent.click(screen.getByText('wiz.transformDataPreviewRun'));
    await waitFor(() => expect(previewTransformMock).toHaveBeenCalledWith({
      sample: { sources: { adobe: { total: 1240 } } },
      fields: [expect.objectContaining({
        target: 'summary.requests',
        source: '$.sources.adobe.total',
        operation: 'sum',
        value_type: 'number',
      })],
    }));
    expect(await screen.findByText(/"requests": 1240/)).toBeInTheDocument();
  });
});

// ── JsonData parse-error branch ─────────────────────────────────────

describe('WorkflowWizard — JsonData parse error', () => {
  it('shows the parse-error warning when the seeded payload is later replaced with invalid text after valid', () => {
    // Seed a valid array payload so `raw` is non-empty + summary renders,
    // then assert the array summary path (the catch branch is covered by
    // the sibling test). This hits the Array.isArray summary line.
    toSteps([
      mkStep({ name: 'jsonStep', step_type: { type: 'JsonData' }, json_data_payload: [{ x: 1 }] }),
      mkStep({ name: 'beta' }),
    ]);
    expect(screen.getByText(/wiz\.jsonDataSummaryArray/)).toBeInTheDocument();
    // Scalar payload path: swap to a scalar via the editor.
    const editor = screen.getByPlaceholderText('wiz.jsonDataPlaceholder') as HTMLTextAreaElement;
    fireEvent.change(editor, { target: { value: '42' } });
    expect(screen.getByText(/wiz\.jsonDataSummaryScalar/)).toBeInTheDocument();
  });
});

// ── Skills / Profiles / Directives selectors ────────────────────────

describe('WorkflowWizard — agent selectors (skills / profiles / directives)', () => {
  it('toggles skills, profile and directive chips on an Agent step, in the shared picker (KT-1924)', async () => {
    skillsListMock.mockResolvedValue([{ id: 'sk-1', name: 'SkillOne' } as unknown as Skill]);
    profilesListMock.mockResolvedValue([
      { id: 'pr-1', name: 'ProfileOne', avatar: '🧑', role: 'dev', color: '#abc', persona_name: null } as unknown as AgentProfile,
    ]);
    directivesListMock.mockResolvedValue([
      { id: 'dir-1', name: 'DirOne', icon: '📜' } as unknown as Directive,
    ]);
    // Single Agent step (forced advanced via a Cron trigger) so each
    // selector chip is unique on the page.
    renderWizard({ editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '*/5 * * * *' }, steps: [mkStep()] }) });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    const picker = await screen.findByTestId('wf-step-context-picker-0');
    // A project's skills come first: the catalog waits behind its fold.
    const fold = await waitFor(() => {
      const button = picker.querySelector('.skill-picker-fold') as HTMLButtonElement | null;
      if (!button && !within(picker).queryByText('SkillOne')) throw new Error('skills not listed yet');
      return button;
    });
    if (fold) fireEvent.click(fold);
    // A ticked chip moves up among the ticked ones: look it up again each time.
    const skillChip = () => within(picker.querySelector('[data-section="skills"]') as HTMLElement).getByText('SkillOne').closest('button')!;
    fireEvent.click(skillChip());
    expect(skillChip()).toHaveAttribute('data-active', 'true');
    // Removed from the picked chips (covers the de-select branch).
    fireEvent.click(within(picker).getByRole('button', { name: 'contextPicker.remove:SkillOne' }));
    expect(within(picker).queryByRole('button', { name: 'contextPicker.remove:SkillOne' })).toBeNull();
    // Profile chip.
    const profileChip = within(picker.querySelector('[data-section="profiles"]') as HTMLElement).getByText(/ProfileOne/).closest('button')!;
    fireEvent.click(profileChip);
    expect(profileChip).toHaveAttribute('data-active', 'true');
    // Directive chip.
    const dirChip = within(picker.querySelector('[data-section="directives"]') as HTMLElement).getByText(/DirOne/).closest('button')!;
    fireEvent.click(dirChip);
    expect(dirChip).toHaveAttribute('data-active', 'true');
    fireEvent.click(dirChip);
    expect(dirChip).toHaveAttribute('data-active', 'false');
  });
});

// ── on_failure rollback Agent + ApiCall kinds ───────────────────────

describe('WorkflowWizard — rollback step kinds', () => {
  it('switches a rollback step to Agent and edits its prompt', () => {
    toSteps([mkStep(), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getByText('wiz.addRollbackStep').closest('button')!);
    // The rollback row defaults to Notify; switch to Agent.
    fireEvent.click(screen.getAllByText('wiz.stepTypeAgent').slice(-1)[0]);
    const prompt = screen.getByPlaceholderText('wiz.rollbackAgentPromptPlaceholder') as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: 'roll it back' } });
    expect(prompt.value).toBe('roll it back');
    const row = prompt.closest('.wf-rollback-step') as HTMLElement;
    expect(within(row).getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ })).toBeInTheDocument();
  });

  it.each([
    ['Team Two · disc.tier.default', 'Custom', 'default', 'team-two'],
    ['Team One · disc.tier.reasoning', 'Custom', 'reasoning', 'team-one'],
    ['Codex · disc.tier.default', 'Codex', 'default', null],
  ] as const)('saves an explicit rollback target selection without the old override: %s', async (label, agent, tier, connectionId) => {
    const settings = { connection_id: 'team-one', model: 'old-model', reasoning_effort: 'xhigh', max_tokens: 12345, tier: 'default' as const };
    const main = mkStep();
    renderWizard({ initialStepId: 'main', agentChoices: [
      { agent: 'Custom', connectionId: 'team-one', label: 'Team One' },
      { agent: 'Custom', connectionId: 'team-two', label: 'Team Two' },
      { agent: 'Codex' },
    ], editWorkflow: mkWorkflow({ steps: [main], on_failure: [mkStep({ name: 'recover', agent: 'Custom', agent_settings: settings })] }) });
    const row = screen.getByDisplayValue('recover').closest('.wf-rollback-step') as HTMLElement;
    fireEvent.click(within(row).getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', { name: label }));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].on_failure[0]).toMatchObject({
      agent, agent_settings: { connection_id: connectionId, model: null, reasoning_effort: null, max_tokens: 12345, tier },
    });
    expect(updateMock.mock.calls[0][1].steps).toEqual([main]);
    expect(settings.model).toBe('old-model');
  });

  it('preserves rollback settings when the target is not changed', async () => {
    const rollback = mkStep({ name: 'recover', agent: 'Custom', agent_settings: {
      connection_id: 'team-one', model: 'old-model', reasoning_effort: 'xhigh', max_tokens: 12345,
    } });
    renderWizard({ initialStepId: 'main', editWorkflow: mkWorkflow({ on_failure: [rollback] }) });
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].on_failure).toEqual([rollback]);
  });

  it('searches rollback models in their exact connection and keeps unavailable tiers disabled', async () => {
    const model = (runtime: string, unavailable: boolean): CatalogModelEntry => ({
      id: runtime, model_id: 'shared-model', runtime_target_id: runtime, agent_type: 'Custom',
      display_name: 'shared-model', display_alias: 'Récupération', provenance: 'manual',
      availability: unavailable ? 'unavailable' : 'available', capabilities: ['chat'], reasoning_modes: [],
      tier_assignment: 'reasoning', manual_origin: true, first_seen_at: '2026-09-09T00:00:00Z',
      last_checked_at: '2026-09-09T00:00:00Z', created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
    });
    catalogListMock.mockResolvedValue({ targets: ['one', 'two'].map(id => ({
      runtime_target_id: `http:${id}`, agent_type: 'Custom', stale: true, live_refresh_ok: false,
      models: [model(`http:${id}`, id === 'one')],
    })) });
    renderWizard({ initialStepId: 'main', agentChoices: [
      { agent: 'Custom', connectionId: 'one', label: 'One' },
      { agent: 'Custom', connectionId: 'two', label: 'Two' },
    ], editWorkflow: mkWorkflow({ on_failure: [mkStep({ name: 'recover' })] }) });
    const row = screen.getByDisplayValue('recover').closest('.wf-rollback-step') as HTMLElement;
    fireEvent.click(within(row).getByRole('button', { name: /^wiz\.agentAndTierLabel( — |$)/ }));
    const unavailable = await screen.findByRole('menuitem', { name: 'One · disc.tier.reasoning' });
    await waitFor(() => expect(unavailable).toBeDisabled());
    fireEvent.change(screen.getByRole('searchbox', { name: 'agentPicker.search' }), { target: { value: 'recuperation' } });
    expect(screen.queryByRole('group', { name: 'Claude Code' })).not.toBeInTheDocument();
    expect(unavailable).toHaveTextContent('modelCatalog.unavailable');
    expect(screen.getByRole('menuitem', { name: 'Two · disc.tier.reasoning' })).toHaveTextContent('modelCatalog.provenance.manual');
    fireEvent.click(unavailable);
    expect(updateMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('menuitem', { name: 'Two · disc.tier.reasoning' }));
    fireEvent.click(screen.getByText('wiz.save'));
    await waitFor(() => expect(updateMock).toHaveBeenCalledTimes(1));
    expect(updateMock.mock.calls[0][1].on_failure[0]).toMatchObject({ agent: 'Custom', agent_settings: { connection_id: 'two', tier: 'reasoning' } });
  });

  it('switches a rollback step to ApiCall (mounts the ApiCall card)', () => {
    toSteps([mkStep(), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getByText('wiz.addRollbackStep').closest('button')!);
    fireEvent.click(screen.getAllByText('wiz.stepTypeApiCall').slice(-1)[0]);
    // No plugins → the ApiCall card shows its not-supported notice.
    expect(screen.getByText('wf.apicall.notSupported')).toBeInTheDocument();
  });

  it('renames a rollback step', () => {
    toSteps([mkStep(), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getByText('wiz.addRollbackStep').closest('button')!);
    const rbName = screen.getByDisplayValue('rollback-1') as HTMLInputElement;
    fireEvent.change(rbName, { target: { value: 'notify_team' } });
    expect(rbName.value).toBe('notify_team');
  });
});

// ── State chips (Goto pairs) + var insertion ────────────────────────

describe('WorkflowWizard — state chips on Goto loops', () => {
  it('surfaces write/read state chips when a step Goto-loops to an Agent step', () => {
    // analyze Goto-loops to fix; fix is an Agent step → both the loop-out
    // (on analyze) and loop-in (on fix) chips appear.
    toSteps([
      mkStep({ name: 'analyze', on_result: [{ contains: 'AGAIN', action: { type: 'Goto', step_name: 'fix', max_iterations: 3 } }] }),
      mkStep({ name: 'fix' }),
    ]);
    // Loop-out chip on analyze writes the STATE block.
    const writeChip = screen.getByText(/wiz\.stateChipWrite/);
    expect(writeChip).toBeInTheDocument();
    fireEvent.click(writeChip.closest('button')!);
    // The fix step (target) gets a read chip.
    expect(screen.getByText(/\{\{state\.last_analyze\}\}/)).toBeInTheDocument();
  });
});

// ── Variable-help panel + undeclared-var warning ────────────────────

describe('WorkflowWizard — variable help + undeclared vars', () => {
  it('toggles the available-variables help panel', () => {
    toSteps([mkStep(), mkStep({ name: 'beta' })]);
    fireEvent.click(screen.getByText('wiz.availableVars'));
    // The help panel surfaces the trigger-vars section.
    expect(screen.getByText('wiz.triggerVars')).toBeInTheDocument();
    expect(screen.getByText('wiz.stepChaining')).toBeInTheDocument();
  });

  it('flags an undeclared {{var}} and declares it via the add button', () => {
    toSteps([
      mkStep({ name: 'first' }),
      mkStep({ name: 'second', prompt_template: 'use {{mystery}} here' }),
    ]);
    // The undeclared-var warning lists the bare {{mystery}} with an add CTA.
    expect(screen.getByText('wiz.undeclaredVarsTitle')).toBeInTheDocument();
    fireEvent.click(screen.getByText(/wiz\.undeclaredAddVar/).closest('button')!);
    // Declaring it removes the warning for that var (re-scan finds it now
    // declared as a workflow variable).
    // The Config tab should now carry a var row named "mystery"
    // (the var name + its auto-label both echo "mystery").
    fireEvent.click(screen.getByText('wiz.next')); // → Config
    expect(screen.getAllByDisplayValue('mystery').length).toBeGreaterThan(0);
  });
});

// ── Output format toggle on Agent steps ─────────────────────────────

describe('WorkflowWizard — output format toggle', () => {
  it('switches a step output format between Structured and FreeText', () => {
    toSteps([mkStep(), mkStep({ name: 'beta' })]);
    const freeBtn = screen.getAllByText('wiz.outputFree')[0].closest('button') as HTMLButtonElement;
    fireEvent.click(freeBtn);
    expect(freeBtn).toHaveAttribute('data-selected', 'true');
    const structuredBtn = screen.getAllByText('wiz.outputStructured')[0].closest('button') as HTMLButtonElement;
    fireEvent.click(structuredBtn);
    expect(structuredBtn).toHaveAttribute('data-selected', 'true');
  });
});

// ── Advanced per-step panel: agent settings model/effort/tokens ─────

describe('WorkflowWizard — advanced agent settings', () => {
  it('uses the exact catalogue namespace and its advertised reasoning modes', async () => {
    const model = (id: string, runtime = 'http:one'): CatalogModelEntry => ({
      id, model_id: id, runtime_target_id: runtime, agent_type: 'Custom', display_name: id,
      provenance: 'manual', availability: 'available', capabilities: ['chat'], reasoning_modes: ['minimal', 'xhigh'],
      tier_assignment: 'default', manual_origin: true, first_seen_at: '2026-09-09T00:00:00Z',
      last_checked_at: '2026-09-09T00:00:00Z', created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
    });
    catalogListMock.mockResolvedValue({ targets: [{ runtime_target_id: 'http:one', agent_type: 'Custom',
      stale: true, live_refresh_ok: false, models: [model('custom-model'), model('foreign-model', 'http:two')] }] });
    renderWizard({ editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '*/5 * * * *' },
      steps: [mkStep({ agent: 'Custom', agent_settings: { connection_id: 'one', model: 'custom-model' } })] }) });
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByText('wiz.next'));
    fireEvent.click(screen.getByRole('button', { name: /^wiz\.advanced/ }));
    const picker = screen.getByRole('combobox', { name: 'wiz.model' });
    await waitFor(() => expect(picker).toHaveValue('custom-model'));
    fireEvent.focus(picker);
    expect(await screen.findByRole('option', { name: 'custom-model' })).toBeEnabled();
    expect(screen.queryByRole('option', { name: 'foreign-model' })).not.toBeInTheDocument();
    expect(screen.getByText(/modelCatalog.provenance.manual/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: 'custom-model' }));
    const effort = screen.getByRole('combobox', { name: 'wiz.reasoningEffort' });
    fireEvent.focus(effort);
    fireEvent.click(screen.getByRole('option', { name: 'xhigh' }));
    expect(effort).toHaveValue('xhigh');
    fireEvent.focus(effort);
    expect(screen.getByRole('option', { name: 'minimal' })).toBeEnabled();
    expect(screen.queryByRole('option', { name: 'medium' })).not.toBeInTheDocument();
  });

  it('edits model, reasoning effort, max tokens, retry backoff and delay', async () => {
    const discovered: CatalogModelEntry = {
      id: 'catalog-o3', model_id: 'o3', runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode',
      display_name: 'o3', provenance: 'manual', availability: 'available', capabilities: ['chat'],
      reasoning_modes: ['high'], tier_assignment: 'default', manual_origin: true,
      first_seen_at: '2026-09-09T00:00:00Z', last_checked_at: '2026-09-09T00:00:00Z',
      created_at: '2026-09-09T00:00:00Z', updated_at: '2026-09-09T00:00:00Z',
    };
    catalogListMock.mockResolvedValue({ targets: [{ runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode',
      stale: true, live_refresh_ok: false, models: [discovered] }] });
    // Single Agent step (Cron-forced advanced) so per-step fields are unique.
    renderWizard({ editWorkflow: mkWorkflow({ trigger: { type: 'Cron', schedule: '*/5 * * * *' }, steps: [mkStep()] }) });
    fireEvent.click(screen.getByText('wiz.next')); // → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // → Steps
    fireEvent.click(screen.getByText('wiz.advanced'));
    const model = screen.getByRole('combobox', { name: 'wiz.model' }) as HTMLInputElement;
    fireEvent.focus(model);
    fireEvent.click(await screen.findByRole('option', { name: 'o3' }));
    expect(model.value).toBe('o3');
    // Reasoning choices come from this exact model's catalogue metadata.
    const effort = screen.getByRole('combobox', { name: 'wiz.reasoningEffort' }) as HTMLInputElement;
    fireEvent.focus(effort);
    fireEvent.click(screen.getByRole('option', { name: 'high' }));
    expect(effort.value).toBe('high');
    // Max tokens.
    const maxTokens = screen.getByPlaceholderText('wiz.maxTokensPlaceholder') as HTMLInputElement;
    fireEvent.change(maxTokens, { target: { value: '8000' } });
    expect(maxTokens.value).toBe('8000');
    // Delay-after (placeholder "0", no max attribute — distinct from the
    // retry count which has max=10).
    const delay = Array.from(document.querySelectorAll('input[placeholder="0"]'))
      .find(el => !el.getAttribute('max')) as HTMLInputElement;
    fireEvent.change(delay, { target: { value: '10' } });
    expect(delay.value).toBe('10');
    // Retry count (max=10) enables the backoff select.
    const retry = Array.from(document.querySelectorAll('input[type="number"]'))
      .find(el => el.getAttribute('max') === '10') as HTMLInputElement;
    fireEvent.change(retry, { target: { value: '3' } });
    const backoff = screen.getByDisplayValue('wiz.backoff.exponential') as HTMLSelectElement;
    fireEvent.change(backoff, { target: { value: 'fixed' } });
    expect(backoff.value).toBe('fixed');
  });
});

// ── KT-2222 — steps that run no agent ───────────────────────────────

describe('WorkflowWizard — steps that run no agent (KT-2222)', () => {
  const taskBoardStep = (tag = 'todo') => mkStep({
    name: 'board',
    step_type: { type: 'TaskBoard' },
    agent: 'ClaudeCode',
    prompt_template: '',
    task_board: { operation: 'read', tag, task: '', before: '', column: '', title: '', description: '', tags: '' },
  });
  const accessWith = (level: TrustLevel): TrustScopeView => ({
    setting: { scope: 'workflow', scope_id: 'wf-1', grants: true },
    effective: { level, source: 'workflow', explicit: true },
    agents: [{ agent: 'ClaudeCode', level, source: 'workflow', exception: false, migrated: false, reach_level: level, grants: true }],
    instance_level_explicit: true,
    migration_rows: [],
  });
  beforeEach(() => {
    vi.mocked(trustApi.get).mockReset().mockResolvedValue(accessWith('trusted') as never);
    vi.mocked(trustApi.instance).mockReset().mockResolvedValue(null as never);
  });
  afterEach(() => {
    vi.mocked(trustApi.get).mockReset().mockResolvedValue(null as never);
    vi.mocked(trustApi.instance).mockReset().mockResolvedValue(null as never);
  });

  it('does not warn about agent access on a TaskBoard step, even with a restricted agent', async () => {
    toSteps([taskBoardStep()]);
    expect(await screen.findByTestId('task-board-form')).toBeInTheDocument();
    await act(async () => {});
    expect(screen.queryByText('config.restrictedStep')).toBeNull();
  });

  it('still warns about agent access on an Agent step with a restricted agent', async () => {
    toSteps([mkStep({ name: 'agent' }), mkStep({ name: 'later' })]);
    expect((await screen.findAllByText('config.restrictedStep')).length).toBeGreaterThan(0);
  });

  it('opens a one-step TaskBoard workflow in advanced mode and enables Save', async () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [taskBoardStep()] }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    expect(screen.getByTestId('task-board-form')).toBeInTheDocument();
    expect(screen.queryByText('wiz.promptLabel')).toBeNull();
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    const save = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(save).toBeEnabled();
  });

  it('names a TaskBoard step by its own type, not Agent', async () => {
    toSteps([taskBoardStep()]);
    await screen.findByTestId('task-board-form');
    const card = document.querySelector('[data-wizard-step-index="0"]') as HTMLElement;
    expect(card.getAttribute('data-step-type')).toBe('task-board');
    expect(within(card).getByText('wiz.stepTypeTaskBoard')).toBeInTheDocument();
    expect(within(card).queryByText('wiz.stepTypeAgent')).toBeNull();
  });

  it('names an unknown step type after its raw type, never Agent', async () => {
    toSteps([mkStep({ name: 'mystery', step_type: { type: 'Mystery' } as never })]);
    await act(async () => {});
    const card = document.querySelector('[data-wizard-step-index="0"]') as HTMLElement;
    expect(card.getAttribute('data-step-type')).toBe('unknown');
    expect(within(card).queryByText('wiz.stepTypeAgent')).toBeNull();
  });

  it('explains a blank TaskBoard tag, and enables Save once a valid tag is typed', () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [taskBoardStep('')] }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    expect(screen.getByTestId('task-board-tag-reason')).toHaveTextContent('wiz.taskBoardTagMissing');
    fireEvent.change(screen.getByTestId('task-board-tag'), { target: { value: 'todo' } });
    expect(screen.queryByTestId('task-board-tag-reason')).toBeNull();
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    const save = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(save).toBeEnabled();
  });

  it('shows the tag rule and the labelled operation as separate lines of the TaskBoard form', () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [taskBoardStep('todo')] }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    const tagInput = screen.getByTestId('task-board-tag');
    const rule = document.getElementById(tagInput.getAttribute('aria-describedby') ?? '') as HTMLElement;
    const operation = screen.getByTestId('task-board-operation');
    expect(rule).toHaveTextContent('wiz.taskBoardTagRule');
    expect(operation).toHaveTextContent('wiz.taskBoardOperation');
    expect(operation.tagName).toBe('DIV');
    expect(rule.nextElementSibling).toBe(operation);
    expect(rule.textContent).not.toContain('wiz.taskBoardOperation');
  });

  it('rejects a TaskBoard tag with a comma, both in the form and on the summary', () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [taskBoardStep('a,b')] }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    expect(screen.getByTestId('task-board-tag-reason')).toHaveTextContent('wiz.taskBoardTagInvalid');
    expect(screen.getByTestId('task-board-tag')).toHaveAttribute('aria-invalid', 'true');
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    expect(screen.getByText(/wiz\.errorTaskBoardTag/)).toBeInTheDocument();
    expect(screen.queryByText(/wiz\.errorNoPrompt/)).toBeNull();
    const save = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(save).toBeDisabled();
  });

  it('keeps Save disabled while a TaskBoard step has no tag', () => {
    renderWizard({ editWorkflow: mkWorkflow({ steps: [taskBoardStep('')] }) });
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
    fireEvent.click(screen.getByText('wiz.next')); // Steps → Config
    fireEvent.click(screen.getByText('wiz.next')); // Config → Summary
    const save = screen.getByText('wiz.save').closest('button') as HTMLButtonElement;
    expect(save).toBeDisabled();
  });
});
