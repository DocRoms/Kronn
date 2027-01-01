import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { useState } from 'react';
import { render, screen, act, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { ApiRequestError } from '../../lib/apiRequestError';
import {
  discussions as discussionsApi,
  mcps as mcpsApi,
  projects as projectsApi,
  quickApis as quickApisApi,
  quickExecs as quickExecsApi,
  quickPrompts as quickPromptsApi,
  skills as skillsApi,
} from '../../lib/api';
import { WorkflowsPage } from '../WorkflowsPage';
import fr from '../../lib/i18n/locales/fr';
import { expectOnePrimary } from '../../test/onePrimary';
import { readAutomationLastVisit } from '../../lib/automationNavigation';
import { useToast } from '../../hooks/useToast';
import type { AgentsConfig, QuickApi, QuickExec, QuickPrompt, Skill, Workflow, WorkflowSummary } from '../../types/generated';

const mockWorkflowsApi = vi.hoisted(() => ({
  list: vi.fn(),
  get: vi.fn(),
  create: vi.fn(),
  update: vi.fn(),
  delete: vi.fn(),
  trigger: vi.fn(),
  listRuns: vi.fn(),
  countRuns: vi.fn(),
  getRun: vi.fn(),
  deleteRun: vi.fn(),
  deleteAllRuns: vi.fn(),
  cancelRun: vi.fn(),
  resumeRun: vi.fn(),
  activeRuns: vi.fn(),
  triggerStream: vi.fn(),
  importWorkflow: vi.fn(),
  previewImport: vi.fn(),
  autoDisabled: vi.fn(),
  reenable: vi.fn(),
  stepShadows: vi.fn(),
  stepArtifactCount: vi.fn(),
  unsafeSteps: vi.fn(),
  readiness: vi.fn(),
}));

// The one place the default resolved values live: applied once when the mock is
// declared and again before every spec, so the two can never drift apart.
const applyWorkflowsApiDefaults = vi.hoisted(() => () => {
  mockWorkflowsApi.list.mockResolvedValue([]);
  mockWorkflowsApi.listRuns.mockResolvedValue([]);
  mockWorkflowsApi.countRuns.mockResolvedValue(0);
  mockWorkflowsApi.cancelRun.mockResolvedValue({ run_cancelled: true, child_discs_cancelled: 0 });
  mockWorkflowsApi.resumeRun.mockResolvedValue({ run_id: 'run-paused', new_status: 'Running' });
  mockWorkflowsApi.activeRuns.mockResolvedValue([]);
  mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] });
  mockWorkflowsApi.autoDisabled.mockResolvedValue([]);
  mockWorkflowsApi.reenable.mockResolvedValue([]);
  mockWorkflowsApi.stepShadows.mockResolvedValue([]);
  mockWorkflowsApi.stepArtifactCount.mockResolvedValue({ count: 0 });
  mockWorkflowsApi.unsafeSteps.mockResolvedValue([]);
  mockWorkflowsApi.readiness.mockResolvedValue(null);
});
applyWorkflowsApiDefaults();

// 0.8.2 — WorkflowsPage now uses useWebSocket() to listen for live
// WorkflowRunUpdated events. Stub it to a no-op so the test runtime
// doesn't try to open a real WebSocket inside jsdom.
const useWebSocketSpy = vi.hoisted(() => vi.fn(() => ({ connected: false, connectionState: 'connecting' })));
vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: useWebSocketSpy,
}));

// Mock API — WorkflowsPage calls workflowsApi.list() and skillsApi.list() on mount
vi.mock('../../lib/api', () => ({
  workflows: mockWorkflowsApi,
  // KT-1518 — the fallback control of an expanded step lists the installed agents.
  agents: { detect: vi.fn().mockResolvedValue([]) },
  skills: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  projects: {
    usedSkills: vi.fn().mockResolvedValue([]),
    usedSkillFile: vi.fn(),
    repositoryBundleContent: vi.fn(),
  },
  profiles: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  directives: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  discussions: {
    create: vi.fn(),
  },
  quickPrompts: {
    list: vi.fn().mockResolvedValue([]),
    metrics: vi.fn().mockResolvedValue([]),
    history: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    setPinned: vi.fn(),
    delete: vi.fn(),
    batchRun: vi.fn(),
    exportQp: vi.fn(),
    importQp: vi.fn(),
  },
  quickApis: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    setPinned: vi.fn(),
    delete: vi.fn(),
    runQa: vi.fn(),
    batchRunQa: vi.fn(),
    exportQa: vi.fn(),
    importQa: vi.fn(),
  },
  quickExecs: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    setPinned: vi.fn(),
    delete: vi.fn(),
    run: vi.fn(),
    export: vi.fn(),
    import: vi.fn(),
    activate: vi.fn(),
    pendingApprovals: vi.fn().mockResolvedValue([]),
  },
  executionVariables: {
    preview: vi.fn().mockResolvedValue({
      run_kind: 'preview',
      run_id: 'preview-run',
      metadata: {
        id: 'preview-snapshot',
        resolved_at: '2026-09-01T08:00:00Z',
        expires_at: '2026-09-01T08:10:00Z',
        purged: false,
        provenance: [],
      },
    }),
    reveal: vi.fn().mockResolvedValue('project-value'),
    metadata: vi.fn(),
    extend: vi.fn(),
  },
  pages: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
  },
  config: {
    getUiLanguage: vi.fn().mockResolvedValue('fr'),
    saveUiLanguage: vi.fn().mockResolvedValue(undefined),
    // 0.8.6 phase 4 — WorkflowWizard reads default tier on mount.
    getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }),
    // KT-1367 — the wizard reads the decision model to offer the Decide step.
    getModelTiers: vi.fn().mockResolvedValue({}),
    // KT-1518 — an expanded step editor reads the agent fallback chains.
    getAgentFallback: vi.fn().mockResolvedValue({ chains: [], cooldowns: [] }),
  },
  // WorkflowWizard loads the MCP overview at mount (ApiCall plugin picker).
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] }),
    // Opening a Quick Prompt from the sidebar (KT-916 Récents tests) mounts QuickPromptForm, which reads
    // the project's environment names.
    projectEnvironmentNames: vi.fn().mockResolvedValue([]),
    registry: vi.fn().mockResolvedValue([]),
  },
  // 0.8.10 — WorkflowWizard fetches installed Ollama models at mount for the
  // per-step model picker (datalist on Ollama steps).
  ollama: {
    models: vi.fn().mockResolvedValue({ models: [] }),
    health: vi.fn().mockResolvedValue({ reachable: false, models: [] }),
  },
  // KT-531 — AgentSwitchPicker reads the dynamic model catalog when its
  // popover opens. Pre-existing gap in this manual mock (the base catalog
  // foundation landed without updating it) surfaced while testing KT-543;
  // fixed here so opening the picker in these tests doesn't throw.
  modelCatalogApi: {
    list: vi.fn().mockResolvedValue({ targets: [] }),
  },
}));

const defaultModelTiers = {
  claude_code: { economy: null, reasoning: null },
  codex: { economy: null, reasoning: null },
  open_code: { economy: null, reasoning: null },
  gemini_cli: { economy: null, reasoning: null },
  kiro: { economy: null, reasoning: null },
  vibe: { economy: null, reasoning: null },
  copilot_cli: { economy: null, reasoning: null },
  ollama: { economy: null, reasoning: null },
  lite_llm: { economy: null, reasoning: null },
  nvidia: { economy: null, reasoning: null },
};

const restrictedConfig: AgentsConfig = {
  claude_code: { path: null, installed: true, version: null, full_access: false },
  codex: { path: null, installed: true, version: null, full_access: false },
  open_code: { path: null, installed: false, version: null, full_access: false },
  gemini_cli: { path: null, installed: true, version: null, full_access: false },
  kiro: { path: null, installed: false, version: null, full_access: false },
  vibe: { path: null, installed: false, version: null, full_access: false },
  copilot_cli: { path: null, installed: false, version: null, full_access: false },
  ollama: { path: null, installed: false, version: null, full_access: false },
  lite_llm: { path: null, installed: false, version: null, full_access: false },
  nvidia: { path: null, installed: false, version: null, full_access: false },
  model_tiers: defaultModelTiers,
};

const fullConfig: AgentsConfig = {
  claude_code: { path: null, installed: true, version: null, full_access: true },
  codex: { path: null, installed: true, version: null, full_access: true },
  open_code: { path: null, installed: false, version: null, full_access: true },
  gemini_cli: { path: null, installed: true, version: null, full_access: true },
  kiro: { path: null, installed: false, version: null, full_access: true },
  vibe: { path: null, installed: false, version: null, full_access: true },
  copilot_cli: { path: null, installed: false, version: null, full_access: false },
  ollama: { path: null, installed: false, version: null, full_access: false },
  lite_llm: { path: null, installed: false, version: null, full_access: false },
  nvidia: { path: null, installed: false, version: null, full_access: false },
  model_tiers: defaultModelTiers,
};

// The workflows mock is shared by every spec: a value or a call recorded by one
// must not shape the next. Put it back to what it was declared with.
beforeEach(() => {
  vi.clearAllMocks();
  for (const fn of Object.values(mockWorkflowsApi)) fn.mockReset();
  applyWorkflowsApiDefaults();
  // Detail views override these lists for the entire test, including refetches.
  vi.mocked(quickPromptsApi.list).mockReset().mockResolvedValue([]);
  vi.mocked(quickApisApi.list).mockReset().mockResolvedValue([]);
  vi.mocked(quickExecsApi.list).mockReset().mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.removeItem('kronn:automationNavigation');
  localStorage.removeItem('kronn:automationCollapsedSections');
  localStorage.removeItem('kronn:automationGroupBy');
  localStorage.removeItem('kronn:automationLastOpened');
});

const wrap = async (ui: React.ReactElement) => {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(<I18nProvider>{ui}</I18nProvider>);
  });
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
  return result!;
};

/** KT-1898 — opens the workflow detail of `workflow` and its header's « … » menu. */
const openWorkflowMenu = async (workflow: Workflow, summary: WorkflowSummary, toast?: (msg: string, type?: 'success' | 'error' | 'info') => void) => {
  mockWorkflowsApi.list.mockResolvedValue([summary]);
  mockWorkflowsApi.get.mockResolvedValue(workflow);
  await wrap(
    <WorkflowsPage
      projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
      selection={{ tab: 'workflows', resourceId: workflow.id, runId: null }} {...(toast === undefined ? {} : { toast })}
    />,
  );
  const pane = await screen.findByTestId('workflow-detail-pane');
  await screen.findByRole('heading', { level: 1, name: workflow.name });
  await act(async () => { fireEvent.click(within(pane).getByRole('button', { name: 'Plus d’actions' })); });
  return screen.getAllByRole('menuitem');
};

const workflowOf = (summary: WorkflowSummary): Workflow => ({
  id: summary.id, name: summary.name, project_id: null, trigger: { type: 'Manual' },
  steps: [{ name: 'jeu', agent: 'ClaudeCode', prompt_template: 'x', mode: { type: 'Normal' } }],
  actions: [], safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
  workspace_config: null, concurrency_limit: null, enabled: true,
  created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
} as unknown as Workflow);

/** The list's + (KT-1897: the empty states offer the same action). */
const createOrImport = () => within(document.querySelector('.collection-shell-titlebar') as HTMLElement)
  .getByRole('button', { name: 'Créer ou importer' });

const openAutomationActions = () => {
  fireEvent.click(createOrImport());
  return screen.getByRole('dialog', { name: 'Créer ou importer' });
};

const chooseAutomationAction = (name: string) => {
  const dialog = openAutomationActions();
  fireEvent.click(within(dialog).getByRole('button', { name }));
};

/** Opens the list's Filter popover (KT-1894) and returns it. */
const openAutomationFilters = () => {
  const button = screen.getByRole('button', { name: 'Filtres' });
  if (button.getAttribute('aria-expanded') !== 'true') fireEvent.click(button);
  return screen.getByRole('dialog', { name: 'Filtres' });
};

/** The Type choice of the Filter popover (KT-916, KT-1894): '' is « Tout ». */
const automationTypeSelect = () => within(openAutomationFilters()).getByRole('combobox', { name: 'Type' }) as HTMLSelectElement;

/** Chooses a "Grouper par" entry of the bar's "…" menu (KT-1893). */
const chooseAutomationGroupBy = (name: string) => {
  fireEvent.click(screen.getByRole('button', { name: 'Autres actions' }));
  fireEvent.click(within(screen.getByRole('group', { name: 'Grouper par' })).getByRole('menuitemradio', { name }));
};

/** The checked "Grouper par" entries, read from the menu then closed again. */
const checkedAutomationGroupBy = () => {
  fireEvent.click(screen.getByRole('button', { name: 'Autres actions' }));
  const checked = within(screen.getByRole('group', { name: 'Grouper par' })).getAllByRole('menuitemradio')
    .filter(item => item.getAttribute('aria-checked') === 'true')
    .map(item => item.textContent);
  fireEvent.click(screen.getByRole('button', { name: 'Autres actions' }));
  return checked;
};

/** A section of the list (KT-1893), by its id: `kind:workflows`, `project:p-alpha`. */
const automationSection = (id: string) => document.querySelector<HTMLElement>(`.collection-shell-sections [data-section-id="${id}"]`)!;
const automationSectionToggle = (id: string) => automationSection(id).querySelector<HTMLElement>('.collection-section-toggle')!;

/** Picks a type by the label of its option, e.g. `/Quick Prompts \(1\)/`. */
const chooseAutomationType = async (label: RegExp | string) => {
  const select = automationTypeSelect();
  const option = within(select).getByRole('option', { name: label }) as HTMLOptionElement;
  await act(async () => { fireEvent.change(select, { target: { value: option.value } }); });
};

describe('WorkflowsPage', () => {
  it('renders the automation empty state through the real page adapter', async () => {
    await wrap(<WorkflowsPage projects={[]} />);
    // KT-1897 — nothing yet: the list says so and offers its create action, neutral…
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    const firstUse = within(sidebar).getByText('Rien ici pour l’instant').closest('.ui-empty-state') as HTMLElement;
    expect(firstUse).toHaveAttribute('data-kind', 'firstUse');
    expect(firstUse).toHaveTextContent('Les workflows, Quick Prompts, actions rapides et skills que vous créez ou importez sont listés ici.');
    expect(within(firstUse).getByRole('button', { name: 'Créer ou importer' })).toHaveAttribute('data-variant', 'neutral');
    // …the viewer has nothing open and holds the one solid create.
    const viewer = document.querySelector('.automation-viewer') as HTMLElement;
    const nothing = within(viewer).getByText('Rien d’ouvert').closest('.ui-empty-state') as HTMLElement;
    expect(nothing).toHaveAttribute('data-kind', 'nothingSelected');
    expect(expectOnePrimary('Créer ou importer')).toBe(within(nothing).getByRole('button', { name: 'Créer ou importer' }));
    fireEvent.click(within(nothing).getByRole('button', { name: 'Créer ou importer' }));
    expect(screen.getByRole('dialog', { name: 'Créer ou importer' })).toBeInTheDocument();
    expect(screen.queryByText('Rien ne correspond à cette recherche ou à ces filtres.')).toBeNull();
  });

  it('covers the narrow rail, empty list, selection, and open menu on the real Automations page', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    await wrap(<WorkflowsPage projects={[]} />);
    expect(screen.getByText('Rien ici pour l’instant')).toBeInTheDocument();

    const workflow = {
      id: 'wf-narrow', name: 'Narrow report', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 0, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    cleanup();
    mockWorkflowsApi.list.mockResolvedValueOnce([workflow]);
    await wrap(<WorkflowsPage projects={[]} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir Narrow report' })).toBeInTheDocument();
    fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Narrow report' }));
    expect(document.querySelector('.automation-page')).toHaveAttribute('data-has-selection', 'true');
    // Selecting a row on a narrow viewport auto-collapses the list, same as
    // Discussions — the row's detail is what the user asked to see next.
    expect(screen.queryByRole('complementary', { name: 'Automatisation' })).toBeNull();
    // KT-2320 — a phone gets the drawer's opener, the one of every collection, not the desktop rail.
    const opener = screen.getByRole('button', { name: 'Ouvrir la liste' });
    expect(opener).toHaveClass('collection-shell-open');
    fireEvent.click(opener);
    expect(openAutomationActions()).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Fermer la liste' }));
    expect(screen.getByRole('button', { name: 'Ouvrir la liste' })).toHaveClass('collection-shell-open');
  });

  it('KT-1525 — the card of a workflow whose last run left a heavy output names the step', async () => {
    const card = (id: string, name: string, bytes: number, step: string | null) => ({
      id, name, project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, created_at: '2026-01-01T00:00:00Z',
      last_run: {
        id: `${id}-run`, status: 'Success', started_at: '2026-10-31T10:00:00Z', finished_at: '2026-10-31T10:01:00Z',
        tokens_used: 0, heaviest_output_bytes: bytes, heaviest_output_step: step,
      },
    }) as WorkflowSummary;
    mockWorkflowsApi.list.mockResolvedValueOnce([
      card('wf-heavy', 'Hourly Jira', 1_153_434, 'collect_jira'),
      card('wf-light', 'Daily digest', 2048, 'digest'),
      card('wf-legacy', 'Old run', 0, null),
    ]);
    await wrap(<WorkflowsPage projects={[]} />);
    const badges = await screen.findAllByTestId('wf-heavy-output-card');
    expect(badges).toHaveLength(1);
    expect(badges[0]).toHaveTextContent('collect_jira');
    expect(badges[0]).toHaveTextContent('1,1 Mo');
    expect(badges[0].getAttribute('title')).toMatch(/collect_jira/);
  });

  it('KT-1657 — a workflow whose run waits on a provider quota reads paused, with its wake time and a Resume now', async () => {
    const wake = '2026-11-11T02:02:00Z';
    mockWorkflowsApi.list.mockResolvedValue([{
      id: 'wf-review', name: 'PR Review v3.4', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 2, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, created_at: '2026-01-01T00:00:00Z',
      last_run: { id: 'run-paused', status: 'WaitingQuota', started_at: '2026-11-09T16:19:00Z', finished_at: null, tokens_used: 0 },
    }] as WorkflowSummary[]);
    mockWorkflowsApi.activeRuns.mockResolvedValue([{
      run_id: 'run-paused', workflow_id: 'wf-review', workflow_name: 'PR Review v3.4', project_id: null,
      status: 'WaitingQuota', started_at: '2026-11-09T16:19:00Z',
      quota: { step_name: 'Agent', agent: 'ClaudeCode', wake_at: wake, reset_at: '2026-11-11T02:00:00Z' },
    }]);
    await wrap(<WorkflowsPage projects={[]} />);

    // The workflow card: paused, not running, with the wake time.
    const notice = await screen.findByTestId('quota-pause-notice');
    expect(notice).toHaveTextContent(`En pause — quota du fournisseur, reprise automatique à ${new Date(wake).toLocaleString('fr')}`);
    const card = notice.closest('.wf-card') as HTMLElement;
    expect(card).toHaveAttribute('data-running', 'false');
    expect(card.querySelector('.wf-run-status-chip')).toHaveTextContent('En pause — quota');
    // The sidebar list row says so too.
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    expect(within(sidebar).getAllByText(/En pause — quota/).length).toBeGreaterThan(0);

    // Resume now, straight from the card, without opening the run.
    await act(async () => { fireEvent.click(within(card).getByTestId('quota-resume-now')); });
    expect(mockWorkflowsApi.resumeRun).toHaveBeenCalledWith('run-paused');
  });

  it('collapses to the shared Discussions-style rail and reopens the sidebar', async () => {
    await wrap(<WorkflowsPage projects={[]} />);
    const collapse = screen.getByRole('button', { name: 'Fermer la liste' });
    expect(collapse).toHaveClass('collection-shell-collapse-button');
    fireEvent.click(collapse);
    expect(screen.queryByRole('complementary', { name: 'Automatisation' })).toBeNull();
    const rail = screen.getByRole('button', { name: 'Ouvrir la liste' });
    expect(rail).toHaveClass('collection-shell-sidebar-rail');
    fireEvent.click(rail);
    expect(screen.getByRole('complementary', { name: 'Automatisation' })).toBeInTheDocument();
  });

  // KT-1899 — with nothing created, "Create or import" is the screen's one solid button.
  it('shows "Create or import" as the one solid button when nothing is created', async () => {
    await wrap(<WorkflowsPage projects={[]} onNavigateDiscussion={vi.fn()} />);
    expectOnePrimary('Créer ou importer');
  });

  it('groups creation and import paths behind one sidebar action', async () => {
    vi.mocked(mcpsApi.overview).mockResolvedValueOnce({
      servers: [{ id: 'api-server', name: 'Configured API', api_spec: {} }],
      configs: [{ id: 'api-config', server_id: 'api-server' }],
      customized_contexts: [],
      incompatibilities: [],
    } as never);

    await wrap(<WorkflowsPage projects={[]} onNavigateDiscussion={vi.fn()} />);

    const primaryAction = createOrImport();
    expect(primaryAction).toHaveClass('collection-shell-create');
    expect(primaryAction).toHaveAttribute('data-tour-id', 'automation-actions');
    expect(screen.queryByRole('button', { name: 'Importer' })).toBeNull();

    const dialog = openAutomationActions();
    expect(await within(dialog).findByRole('button', { name: 'Nouvelle action rapide API' })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: "Créer avec l'IA" })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Nouveau workflow' })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Nouveau Quick Prompt' })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Nouvelle action rapide CLI' })).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Importer' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: 'Créer ou importer' })).toBeNull();
    // Dismissed, the chooser gives focus back to the + it came from.
    expect(primaryAction).toHaveFocus();

    openAutomationActions();
    fireEvent.click(document.querySelector('.wf-import-modal-backdrop') as HTMLElement);
    expect(screen.queryByRole('dialog', { name: 'Créer ou importer' })).toBeNull();
    expect(primaryAction).toHaveFocus();

    chooseAutomationAction('Nouveau Quick Prompt');
    expect(screen.getByRole('heading', { name: 'Nouveau Quick Prompt' })).toBeInTheDocument();
  });

  it('puts the search and its filter button under the title, the chips in a panel it opens, and no bar above the list', async () => {
    const alpha = {
      id: 'wf-alpha', name: 'Alpha report', project_id: 'p-alpha', project_name: 'Alpha',
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    const beta = { ...alpha, id: 'wf-beta', name: 'Beta report', project_id: null, project_name: null };
    mockWorkflowsApi.list.mockResolvedValueOnce([alpha, beta]);
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: alpha.id,
      name: alpha.name,
      project_id: alpha.project_id,
      trigger: { type: 'Manual' },
      steps: [], actions: [], safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null, concurrency_limit: null, enabled: true, pinned: false,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as Workflow);
    mockWorkflowsApi.listRuns.mockResolvedValueOnce([]);

    await wrap(<WorkflowsPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never]} />);

    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    // Top to bottom: title row, search with its filter button, then the list;
    // the filters wait in a closed popover, so the list keeps its lines (KT-1894).
    const titlebar = sidebar.querySelector('.collection-shell-titlebar') as HTMLElement;
    const header = sidebar.querySelector('.collection-shell-header') as HTMLElement;
    expect(titlebar.nextElementSibling).toBe(header);
    expect(header.nextElementSibling).toBe(sidebar.querySelector('.collection-shell-sections'));
    const search = within(header).getByRole('searchbox', { name: 'Rechercher une automatisation…' });
    expect(search).toHaveAttribute('aria-keyshortcuts', '/');
    // One filter button beside the search; the order is in the "…" menu.
    const filterButton = within(header).getByRole('button', { name: 'Filtres' });
    expect(within(header).getAllByRole('button')).toEqual([filterButton]);
    expect(filterButton).toHaveAttribute('data-tour-id', 'automation-filters');
    expect(filterButton).toHaveAttribute('aria-expanded', 'false');
    expect(filterButton).not.toHaveAttribute('aria-controls');

    fireEvent.click(filterButton);
    const controls = screen.getByRole('dialog', { name: 'Filtres' });
    // The popover floats over the list: the list starts right under the field.
    expect(controls.closest('.collection-shell-header')).toBe(header);
    expect(header.nextElementSibling).toBe(sidebar.querySelector('.collection-shell-sections'));
    expect(filterButton).toHaveAttribute('aria-expanded', 'true');
    expect(filterButton).toHaveAttribute('aria-controls', controls.id);
    // Favourites only, Type, Project, State and Recent; "Grouper par" stays in the menu.
    expect(within(controls).getAllByRole('switch').map(entry => entry.closest('label')?.textContent)).toEqual(['Favoris seulement', 'Récents']);
    expect(within(controls).getAllByRole('combobox').map(select => select.getAttribute('data-filter-id'))).toEqual(['kind', 'project', 'state']);
    expect(within(controls).queryByRole('group', { name: 'Grouper par' })).toBeNull();

    // Nothing is left above the list: the main column is the viewer only.
    expect(screen.queryByRole('search', { name: 'Filtres des automatisations' })).toBeNull();
    expect(document.querySelector('.automation-filterbar, .automation-main')).toBeNull();
    expect(document.querySelector('.automation-page')?.children).toHaveLength(2);
    expect(document.querySelector('.automation-page > .automation-viewer')).not.toBeNull();
    // Grouped by type at first.
    expect(automationSectionToggle('kind:workflows')).toHaveTextContent('Workflows2');

    fireEvent.change(search, { target: { value: 'Alpha' } });
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir Alpha report' })).toBeInTheDocument();
    expect(within(sidebar).queryByRole('button', { name: 'Ouvrir Beta report' })).toBeNull();

    // `/` reaches the search from anywhere on the page, and from the sidebar.
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.keyDown(window, { key: '/' });
    expect(search).toHaveFocus();
    const alphaRow = within(sidebar).getByRole('button', { name: 'Ouvrir Alpha report' });
    alphaRow.focus();
    fireEvent.keyDown(alphaRow, { key: '/' });
    expect(search).toHaveFocus();

    // The project is a removable chip, cumulating with the search.
    const project = within(controls).getByRole('combobox', { name: 'Projet' });
    fireEvent.change(project, { target: { value: (within(project).getByRole('option', { name: 'Alpha (1)' }) as HTMLOptionElement).value } });
    const chips = () => within(header).queryByRole('group', { name: 'Filtres actifs' });
    expect(within(chips() as HTMLElement).getByText('Projet : Alpha')).toBeInTheDocument();
    expect(within(chips() as HTMLElement).getByRole('button', { name: 'Effacer les filtres' })).toBeInTheDocument();

    fireEvent.click(within(header).getByRole('button', { name: 'Effacer la recherche' }));
    expect(search).toHaveValue('');
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir Alpha report' })).toBeInTheDocument();
    expect(within(sidebar).queryByRole('button', { name: 'Ouvrir Beta report' })).toBeNull();

    fireEvent.click(within(chips() as HTMLElement).getByRole('button', { name: 'Effacer les filtres' }));
    expect(chips()).toBeNull();
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir Beta report' })).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Alpha report' }));
    });
    await waitFor(() => expect(mockWorkflowsApi.get).toHaveBeenCalledWith('wf-alpha'));
    const detailPane = screen.getByTestId('workflow-detail-pane');
    expect(detailPane).toBeInTheDocument();
    expect(within(detailPane).getByRole('heading', { level: 1, name: 'Alpha report' })).toBeInTheDocument();
    expect(document.querySelector('.automation-page-header')).toBeNull();

  });

  describe('sidebar filters and grouping (KT-916)', () => {
    const summary = (id: string, name: string, over: Partial<WorkflowSummary> = {}): WorkflowSummary => ({
      id, name, project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
      ...over,
    } as WorkflowSummary);
    const promptOf = (id: string, name: string, over: Partial<QuickPrompt> = {}): QuickPrompt => ({
      id, pinned: false, name, icon: '💬', description: '', prompt_template: name, variables: [],
      agent: 'ClaudeCode', project_id: null, skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default',
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      ...over,
    });
    const execOf = (id: string, name: string): QuickExec => ({
      id, name, icon: '⌘', description: '', pinned: false, project_id: null, command: 'aws', args: [],
      timeout_secs: 30, output_format: 'json', variables: [],
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as QuickExec);

    /** Mounts a library of five automations: two workflows (one pinned, one
     *  disabled), two Quick Prompts (one pinned, one in a project) and a Quick Exec. */
    async function showLibrary() {
      mockWorkflowsApi.list.mockResolvedValueOnce([
        summary('wf-alpha', 'Alpha flow', { project_id: 'p-alpha', project_name: 'Alpha', pinned: true }),
        summary('wf-beta', 'Beta flow', { enabled: false }),
      ]);
      vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([
        promptOf('qp-gamma', 'Gamma prompt', { pinned: true }),
        promptOf('qp-alpha', 'Alpha prompt', { project_id: 'p-alpha' }),
      ]);
      vi.mocked(quickExecsApi.list).mockResolvedValueOnce([execOf('qe-delta', 'Delta exec')]);
      await wrap(
        <WorkflowsPage
          projects={[{ id: 'p-alpha', name: 'Alpha' } as never]}
          installedAgentTypes={['ClaudeCode']}
          agentAccess={fullConfig}
        />,
      );
      const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
      const controls = openAutomationFilters();
      // Reopened on each use: opening a row closes the popover.
      const select = (name: string) => within(openAutomationFilters()).getByRole('combobox', { name }) as HTMLSelectElement;
      const choose = (name: string, label: string) => {
        const option = within(select(name)).getByRole('option', { name: label }) as HTMLOptionElement;
        fireEvent.change(select(name), { target: { value: option.value } });
      };
      const chips = () => within(sidebar).queryByRole('group', { name: 'Filtres actifs' });
      return {
        sidebar,
        controls,
        search: within(sidebar).getByRole('searchbox', { name: 'Rechercher une automatisation…' }),
        /** « Favoris seulement » and « Récents », two switches of the popover. */
        toggle: (name: 'Favoris seulement' | 'Récents') => within(openAutomationFilters()).getByRole('switch', { name }),
        select,
        choose,
        chips,
        /** The "Effacer les filtres" of the chips (the empty list has its own). */
        clear: () => (chips() ? within(chips() as HTMLElement).getByRole('button', { name: 'Effacer les filtres' }) : null),
        typeOptions: () => Array.from(automationTypeSelect().options, option => option.textContent),
        projectOptions: () => Array.from(select('Projet').options, option => option.textContent),
      };
    }
    // The open buttons of the list, in the order they are listed.
    const rows = (sidebar: HTMLElement) => within(sidebar.querySelector('.collection-shell-sections') as HTMLElement)
      .queryAllByRole('button', { name: /^Ouvrir / })
      .map(button => button.getAttribute('aria-label'));
    // Each section as "label count", in the order they are listed.
    const groupHeaders = (sidebar: HTMLElement) => Array.from(sidebar.querySelectorAll('.collection-section'), section => [
      section.querySelector('.collection-section-label')?.textContent,
      section.querySelector('.collection-section-count')?.textContent,
    ].filter(Boolean).join(' '));

    it('opens a workflow or a Quick Prompt row in a new tab on a Ctrl-click, without selecting it', async () => {
      const open = vi.spyOn(window, 'open').mockImplementation(() => null);
      const { sidebar } = await showLibrary();
      expect(document.querySelector('.automation-page')).toHaveAttribute('data-has-selection', 'false');

      fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Beta flow' }), { ctrlKey: true });
      expect(open).toHaveBeenLastCalledWith(`${window.location.origin}/workflows/wf-beta`, '_blank', 'noopener,noreferrer');
      fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Gamma prompt' }), { ctrlKey: true });
      expect(open).toHaveBeenLastCalledWith(`${window.location.origin}/workflows/qp/qp-gamma`, '_blank', 'noopener,noreferrer');

      expect(open).toHaveBeenCalledTimes(2);
      expect(document.querySelector('.automation-page')).toHaveAttribute('data-has-selection', 'false');
      expect(localStorage.getItem('kronn:automationLastOpened')).toBeNull();
      open.mockRestore();
    });

    it('groups by type at first, with an icon and a count per group, then by project, then flat', async () => {
      const { sidebar } = await showLibrary();
      expect(checkedAutomationGroupBy()).toEqual(['Type']);
      // KT-2326 — the empty Quick APIs keep their section, with their own empty state.
      expect(groupHeaders(sidebar)).toEqual(['Workflows 2', 'Quick Prompts 2', 'Actions rapides API 0', 'Actions rapides CLI 1']);
      expect(automationSection('kind:workflows').querySelector('.collection-section-icon svg')).not.toBeNull();
      expect(automationSection('kind:quickPrompts').querySelector('.collection-section-icon svg')).not.toBeNull();
      expect(rows(sidebar)).toEqual([
        'Ouvrir Alpha flow', 'Ouvrir Beta flow', 'Ouvrir Gamma prompt', 'Ouvrir Alpha prompt', 'Ouvrir Delta exec',
      ]);
      // A row says the rest of what it is; the group already says its type.
      expect(within(automationSection('kind:workflows')).getAllByText(/^Manuel · 1 étape$/)).toHaveLength(2);

      chooseAutomationGroupBy('Projet');
      expect(checkedAutomationGroupBy()).toEqual(['Projet']);
      expect(groupHeaders(sidebar)).toEqual(['Alpha 2', 'Sans projet 3']);
      const alphaGroup = automationSection('project:p-alpha');
      expect(within(alphaGroup).getAllByRole('button', { name: /^Ouvrir / }).map(button => button.getAttribute('aria-label')))
        .toEqual(['Ouvrir Alpha flow', 'Ouvrir Alpha prompt']);
      // Out of a type group the row names its type.
      expect(within(alphaGroup).getByText('Workflows · Manuel · 1 étape')).toBeInTheDocument();

      // Flat: one section of every automation, still foldable.
      chooseAutomationGroupBy('Aucun');
      expect(groupHeaders(sidebar)).toEqual(['Tout 5']);
      expect(rows(sidebar)).toHaveLength(5);
      expect(within(automationSection('none:all')).getAllByText('Workflows · Manuel · 1 étape')).toHaveLength(2);
    });

    it('remembers the grouping between visits, and starts on Type when nothing is remembered', async () => {
      await showLibrary();
      expect(localStorage.getItem('kronn:automationGroupBy')).toBeNull();
      chooseAutomationGroupBy('Projet');
      expect(localStorage.getItem('kronn:automationGroupBy')).toBe('project');
      cleanup();

      await wrap(<WorkflowsPage projects={[]} />);
      expect(checkedAutomationGroupBy()).toEqual(['Projet']);
      localStorage.removeItem('kronn:automationGroupBy');
      cleanup();

      await wrap(<WorkflowsPage projects={[]} />);
      expect(checkedAutomationGroupBy()).toEqual(['Type']);
    });

    it('falls back to Type when the remembered grouping is unreadable', async () => {
      localStorage.setItem('kronn:automationGroupBy', 'folders');
      await wrap(<WorkflowsPage projects={[]} />);
      expect(checkedAutomationGroupBy()).toEqual(['Type']);
    });

    it('folds a group from its header, which a search or a selection lifts', async () => {
      const { sidebar, search } = await showLibrary();
      const workflows = automationSectionToggle('kind:workflows');
      expect(workflows).toHaveAttribute('aria-expanded', 'true');
      fireEvent.click(workflows);
      expect(workflows).toHaveAttribute('aria-expanded', 'false');
      expect(rows(sidebar)).toEqual(['Ouvrir Gamma prompt', 'Ouvrir Alpha prompt', 'Ouvrir Delta exec']);
      expect(JSON.parse(localStorage.getItem('kronn:automationCollapsedSections') ?? '[]')).toEqual(['kind:workflows']);

      // A search looks inside every group.
      fireEvent.change(search, { target: { value: 'flow' } });
      expect(automationSectionToggle('kind:workflows')).toHaveAttribute('aria-expanded', 'true');
      expect(rows(sidebar)).toEqual(['Ouvrir Alpha flow', 'Ouvrir Beta flow']);
      fireEvent.change(search, { target: { value: '' } });
      expect(automationSectionToggle('kind:workflows')).toHaveAttribute('aria-expanded', 'false');
    });

    // KT-921 — "Je ne peux pas plier la première catégorie (Workflows)": the
    // first group holds the automation that is open, and used to be forced
    // open for that reason.
    it('folds and unfolds the first group too — the one holding the open automation — by type and by project', async () => {
      mockWorkflowsApi.get.mockResolvedValueOnce({
        id: 'wf-alpha', name: 'Alpha flow', project_id: 'p-alpha', trigger: { type: 'Manual' },
        steps: [], actions: [], safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
        workspace_config: null, concurrency_limit: null, enabled: true, pinned: false,
        created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      } as Workflow);
      const { sidebar } = await showLibrary();
      await act(async () => {
        fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Alpha flow' }));
      });
      await waitFor(() => expect(mockWorkflowsApi.get).toHaveBeenCalledWith('wf-alpha'));
      expect(screen.getByTestId('workflow-detail-pane')).toBeInTheDocument();

      const foldsAndUnfolds = (header: HTMLElement, hidden: string[]) => {
        expect(header).toHaveAttribute('aria-expanded', 'true');
        fireEvent.click(header);
        expect(header).toHaveAttribute('aria-expanded', 'false');
        for (const row of hidden) expect(rows(sidebar)).not.toContain(row);
        // The automation stays open in the main column while its row is folded away.
        expect(screen.getByTestId('workflow-detail-pane')).toBeInTheDocument();
        fireEvent.click(header);
        expect(header).toHaveAttribute('aria-expanded', 'true');
        for (const row of hidden) expect(rows(sidebar)).toContain(row);
      };

      // By type: the first group is Workflows, and it holds the open workflow.
      expect(groupHeaders(sidebar)[0]).toBe('Workflows 2');
      foldsAndUnfolds(automationSectionToggle('kind:workflows'), ['Ouvrir Alpha flow', 'Ouvrir Beta flow']);

      // By project: the first group is Alpha, which holds it too.
      chooseAutomationGroupBy('Projet');
      expect(groupHeaders(sidebar)[0]).toBe('Alpha 2');
      foldsAndUnfolds(automationSectionToggle('project:p-alpha'), ['Ouvrir Alpha flow', 'Ouvrir Alpha prompt']);

      // Flat: the one section folds too — and no row is lost.
      chooseAutomationGroupBy('Aucun');
      expect(rows(sidebar)).toHaveLength(5);
      foldsAndUnfolds(automationSectionToggle('none:all'), ['Ouvrir Alpha flow', 'Ouvrir Delta exec']);
    });

    it('counts each type in the type list, "Tout" first, and narrows the list to the chosen one', async () => {
      const { sidebar, typeOptions } = await showLibrary();
      expect(automationTypeSelect()).toHaveValue('');
      expect(typeOptions()).toEqual([
        'Tout (5)', 'Workflows (2)', 'Quick Prompts (2)', 'Actions rapides API (0)', 'Actions rapides CLI (1)', 'Skills (0)', 'Profils (0)', 'Directives (0)',
      ]);

      await chooseAutomationType('Quick Prompts (2)');
      expect(automationTypeSelect()).toHaveValue('quickPrompts');
      expect(within(sidebar).getByRole('group', { name: 'Filtres actifs' })).toHaveTextContent('Type : Quick Prompts');
      expect(new Set(rows(sidebar))).toEqual(new Set(['Ouvrir Gamma prompt', 'Ouvrir Alpha prompt']));

      // "Tout" lifts the filter; the counts did not move with it.
      expect(within(automationTypeSelect()).getByRole('option', { name: 'Tout (5)' })).toBeInTheDocument();
      await chooseAutomationType('Tout (5)');
      expect(automationTypeSelect()).toHaveValue('');
      expect(rows(sidebar)).toContain('Ouvrir Beta flow');
    });

    it('stacks pinned, type, project and search, each count reading what the others leave', async () => {
      const { sidebar, controls, search, toggle, clear, typeOptions } = await showLibrary();
      expect(clear()).toBeNull();

      // Favoris seulement: the two pinned ones.
      fireEvent.click(toggle('Favoris seulement'));
      expect(toggle('Favoris seulement')).toBeChecked();
      expect(new Set(rows(sidebar))).toEqual(new Set(['Ouvrir Alpha flow', 'Ouvrir Gamma prompt']));
      // The type counts now read within the pinned ones only.
      expect(typeOptions()).toEqual([
        'Tout (2)', 'Workflows (1)', 'Quick Prompts (1)', 'Actions rapides API (0)', 'Actions rapides CLI (0)', 'Skills (0)', 'Profils (0)', 'Directives (0)',
      ]);

      // + type: only the pinned workflow is left.
      await chooseAutomationType('Workflows (1)');
      expect(rows(sidebar)).toEqual(['Ouvrir Alpha flow']);

      // + search that matches nothing of it.
      fireEvent.change(search, { target: { value: 'gamma' } });
      expect(rows(sidebar)).toEqual([]);
      expect(within(sidebar).getByText('Rien ne correspond à cette recherche ou à ces filtres.')).toBeInTheDocument();
      // The empty list offers the way out as well.
      expect(within(sidebar.querySelector('.ui-empty-state[data-kind="noResult"]') as HTMLElement).getByRole('button', { name: 'Effacer les filtres' })).toBeInTheDocument();

      // Clearing the filters leaves the search in force.
      fireEvent.click(clear() as HTMLElement);
      expect(rows(sidebar)).toEqual(['Ouvrir Gamma prompt']);
      expect(search).toHaveValue('gamma');
      expect(automationTypeSelect()).toHaveValue('');
      expect(within(openAutomationFilters()).getByRole('switch', { name: 'Favoris seulement' })).not.toBeChecked();
      expect(clear()).toBeNull();
      expect(screen.getByRole('button', { name: 'Filtres' })).not.toHaveAttribute('data-active');
      expect(controls).toBeInTheDocument();
    });

    it('filters by project, without project or one project, and clears from the empty list', async () => {
      const { sidebar, select, choose, clear, projectOptions } = await showLibrary();
      // Only the projects that hold an automation, each counted.
      expect(projectOptions()).toEqual(['Tous les projets', 'Sans projet (3)', 'Alpha (2)']);

      choose('Projet', 'Alpha (2)');
      expect(new Set(rows(sidebar))).toEqual(new Set(['Ouvrir Alpha flow', 'Ouvrir Alpha prompt']));
      // The chip names the project; the select changes it.
      expect(within(sidebar).getByRole('group', { name: 'Filtres actifs' })).toHaveTextContent('Projet : Alpha');
      choose('Projet', 'Sans projet (3)');
      expect(new Set(rows(sidebar))).toEqual(new Set(['Ouvrir Beta flow', 'Ouvrir Gamma prompt', 'Ouvrir Delta exec']));

      // + a type with no automation left in that project: the empty list clears it.
      await chooseAutomationType('Actions rapides API (0)');
      expect(rows(sidebar)).toEqual([]);
      fireEvent.click(within(sidebar.querySelector('.ui-empty-state[data-kind="noResult"]') as HTMLElement).getByRole('button', { name: 'Effacer les filtres' }));
      expect(select('Projet')).toHaveValue('');
      expect(automationTypeSelect()).toHaveValue('');
      expect(rows(sidebar)).toHaveLength(5);
      expect(clear()).toBeNull();
    });

    it('removes the project filter with the cross of its chip, the focus going back to Filtres', async () => {
      const { sidebar, select, choose, chips } = await showLibrary();
      choose('Projet', 'Alpha (2)');
      expect(rows(sidebar)).toHaveLength(2);
      fireEvent.click(within(chips() as HTMLElement).getByRole('button', { name: 'Retirer le filtre « Projet : Alpha »' }));
      expect(rows(sidebar)).toHaveLength(5);
      expect(select('Projet')).toHaveValue('');
      expect(screen.getByRole('button', { name: 'Filtres' })).toHaveFocus();
    });

    it('keeps only the active workflows with "Actifs", the always-on Quick items staying', async () => {
      const { sidebar, select, choose } = await showLibrary();
      expect(Array.from(select('État').options, option => option.textContent)).toEqual(['Tous les états', 'Actifs', 'Désactivés']);
      choose('État', 'Actifs');
      expect(select('État')).toHaveValue('active');
      expect(rows(sidebar)).not.toContain('Ouvrir Beta flow');
      expect(rows(sidebar)).toHaveLength(4);
      choose('État', 'Tous les états');
      expect(rows(sidebar)).toHaveLength(5);
    });

    it('keeps only the disabled workflows with "Désactivés", exclusive with "Actifs" and lifted by "Effacer les filtres"', async () => {
      const { sidebar, select, choose, clear } = await showLibrary();
      choose('État', 'Désactivés');
      expect(select('État')).toHaveValue('disabled');
      // A Quick Prompt, API or Exec has no off switch: none of them is "disabled".
      expect(rows(sidebar)).toEqual(['Ouvrir Beta flow']);

      // One choice holds both: choosing "Actifs" lets go of "Désactivés", and the other way round.
      choose('État', 'Actifs');
      expect(select('État')).toHaveValue('active');
      expect(rows(sidebar)).not.toContain('Ouvrir Beta flow');
      expect(rows(sidebar)).toHaveLength(4);
      choose('État', 'Désactivés');
      expect(rows(sidebar)).toEqual(['Ouvrir Beta flow']);

      // It counts as a set filter, and "Effacer les filtres" resets it.
      fireEvent.click(clear() as HTMLElement);
      expect(within(openAutomationFilters()).getByRole('combobox', { name: 'État' })).toHaveValue('');
      expect(rows(sidebar)).toHaveLength(5);
    });

    it('combines "Désactivés" with the project and the search', async () => {
      const { sidebar, search, choose, projectOptions } = await showLibrary();
      choose('État', 'Désactivés');
      // Beta flow is the disabled one and sits in no project.
      expect(projectOptions()).toEqual(['Tous les projets', 'Sans projet (1)']);
      choose('Projet', 'Sans projet (1)');
      expect(rows(sidebar)).toEqual(['Ouvrir Beta flow']);
      choose('Projet', 'Tous les projets');

      fireEvent.change(search, { target: { value: 'gamma' } });
      expect(rows(sidebar)).toEqual([]);
      fireEvent.change(search, { target: { value: 'beta' } });
      expect(rows(sidebar)).toEqual(['Ouvrir Beta flow']);
    });

    it('keeps the state, project, favourites and Récents filters for the next visit, the type following the tab', async () => {
      const { sidebar, choose, toggle } = await showLibrary();
      choose('État', 'Désactivés');
      choose('Projet', 'Sans projet (1)');
      fireEvent.click(toggle('Favoris seulement'));
      expect(rows(sidebar)).toEqual([]);
      expect(JSON.parse(localStorage.getItem('kronn:collection-view:automation') ?? '{}'))
        .toMatchObject({ favoritesOnly: true, filters: { state: 'disabled', project: '__global__' } });
      cleanup();

      const next = await showLibrary();
      expect(next.select('État')).toHaveValue('disabled');
      expect(next.toggle('Favoris seulement')).toBeChecked();
      expect(next.chips()).toHaveTextContent('État : Désactivés');
      fireEvent.click(next.toggle('Favoris seulement'));
      expect(rows(next.sidebar)).toEqual(['Ouvrir Beta flow']);
      expect(automationTypeSelect()).toHaveValue('');
    });

    it('deletes, in selection mode, only what the "Désactivés" filter leaves in the list', async () => {
      mockWorkflowsApi.delete.mockClear();
      mockWorkflowsApi.delete.mockResolvedValue(undefined);
      vi.stubGlobal('confirm', vi.fn(() => true));
      const { sidebar, choose } = await showLibrary();
      choose('État', 'Désactivés');

      await act(async () => { fireEvent.click(screen.getByLabelText('Autres actions')); });
      await act(async () => { fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' })); });
      // Every row still on screen is selectable, and only those.
      const checkboxes = within(sidebar).getAllByRole('checkbox');
      expect(checkboxes).toHaveLength(1);
      for (const checkbox of checkboxes) await act(async () => { fireEvent.click(checkbox); });

      await act(async () => { fireEvent.click(screen.getByLabelText('Supprimer la sélection')); });
      // KT-1895 — nothing goes before the ConfirmDialog is answered.
      expect(mockWorkflowsApi.delete).not.toHaveBeenCalled();
      await act(async () => { fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Supprimer 1 élément ?' })).getByRole('button', { name: 'Supprimer 1 élément' })); });
      expect(mockWorkflowsApi.delete).toHaveBeenCalledTimes(1);
      expect(mockWorkflowsApi.delete).toHaveBeenCalledWith('wf-beta');
    });

    it('sets the order from the ⋯ menu, favorites staying on top', async () => {
      const { sidebar } = await showLibrary();
      // Flat, so the whole order can be read at once.
      chooseAutomationGroupBy('Aucun');
      expect(rows(sidebar)).toEqual([
        'Ouvrir Alpha flow', 'Ouvrir Gamma prompt', 'Ouvrir Alpha prompt', 'Ouvrir Beta flow', 'Ouvrir Delta exec',
      ]);
      // There is no Sort button in the sidebar any more.
      expect(within(sidebar).queryByRole('button', { name: 'Trier les automatisations' })).toBeNull();

      fireEvent.click(screen.getByLabelText('Autres actions'));
      const menu = screen.getByRole('menu', { name: 'Autres actions' });
      expect(within(within(menu).getByRole('group', { name: 'Trier par' })).getAllByRole('menuitemradio').map(item => item.textContent))
        .toEqual(['Nom', 'Dernière modification', 'Dernière ouverture']);
      expect(within(menu).getByRole('menuitemradio', { name: 'Nom' })).toHaveAttribute('aria-checked', 'true');
      expect(within(menu).getByRole('menuitemcheckbox', { name: 'Sélectionner' })).toBeInTheDocument();
      expect(within(menu).getByRole('menuitemcheckbox', { name: 'Ordre inversé' })).toHaveAttribute('aria-checked', 'false');
      fireEvent.click(within(menu).getByRole('menuitemcheckbox', { name: 'Ordre inversé' }));
      expect(screen.queryByRole('menu', { name: 'Autres actions' })).toBeNull();
      expect(rows(sidebar)).toEqual([
        'Ouvrir Gamma prompt', 'Ouvrir Alpha flow', 'Ouvrir Delta exec', 'Ouvrir Beta flow', 'Ouvrir Alpha prompt',
      ]);
      // The order is kept for the next visit (KT-1894).
      expect(JSON.parse(localStorage.getItem('kronn:collection-view:automation') ?? '{}')).toMatchObject({ sort: 'name', sortReversed: true });
      cleanup();
      await showLibrary();
      chooseAutomationGroupBy('Aucun');
      expect(rows(screen.getByRole('complementary', { name: 'Automatisation' }))[0]).toBe('Ouvrir Gamma prompt');

      fireEvent.click(screen.getByLabelText('Autres actions'));
      expect(screen.getByRole('menuitemcheckbox', { name: 'Ordre inversé' })).toHaveAttribute('aria-checked', 'true');
      fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Ordre inversé' }));
      const restored = rows(screen.getByRole('complementary', { name: 'Automatisation' }));
      expect(restored[0]).toBe('Ouvrir Alpha flow');
      expect(restored[4]).toBe('Ouvrir Delta exec');
    });

    it('lists what was opened, latest first, from the Récents filter, and sorts by last opening', async () => {
      const { sidebar, toggle, clear } = await showLibrary();
      chooseAutomationGroupBy('Aucun');
      expect(localStorage.getItem('kronn:automationLastOpened')).toBeNull();

      // Nothing opened yet: Récents shows nothing, and offers the way out.
      fireEvent.click(toggle('Récents'));
      expect(rows(sidebar)).toEqual([]);
      fireEvent.click(toggle('Récents'));
      expect(rows(sidebar)).toHaveLength(5);

      await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Delta exec' })); });
      await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Alpha prompt' })); });
      expect(Object.keys(JSON.parse(localStorage.getItem('kronn:automationLastOpened') ?? '{}')).sort())
        .toEqual(['quickExecs:qe-delta', 'quickPrompts:qp-alpha']);

      fireEvent.click(toggle('Récents'));
      expect(toggle('Récents')).toBeChecked();
      expect(clear()).not.toBeNull();
      expect(rows(sidebar)).toEqual(['Ouvrir Alpha prompt', 'Ouvrir Delta exec']);

      // Opening the older one again brings it back to the top.
      await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Delta exec' })); });
      expect(rows(sidebar)).toEqual(['Ouvrir Delta exec', 'Ouvrir Alpha prompt']);

      // Out of Récents, "Dernière ouverture" orders the whole list the same way.
      fireEvent.click(toggle('Récents'));
      fireEvent.click(screen.getByLabelText('Autres actions'));
      fireEvent.click(screen.getByRole('menuitemradio', { name: 'Dernière ouverture' }));
      // Favorites stay on top; then what was opened, latest first; then the rest by name.
      expect(rows(sidebar)).toEqual([
        'Ouvrir Alpha flow', 'Ouvrir Gamma prompt', 'Ouvrir Delta exec', 'Ouvrir Alpha prompt', 'Ouvrir Beta flow',
      ]);
    });

    it('combines Récents with the other filters and the search', async () => {
      const { sidebar, search, toggle } = await showLibrary();
      chooseAutomationGroupBy('Aucun');
      await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Delta exec' })); });
      await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Gamma prompt' })); });
      fireEvent.click(toggle('Récents'));
      expect(rows(sidebar)).toEqual(['Ouvrir Gamma prompt', 'Ouvrir Delta exec']);
      fireEvent.click(toggle('Favoris seulement'));
      expect(rows(sidebar)).toEqual(['Ouvrir Gamma prompt']);
      fireEvent.click(toggle('Favoris seulement'));
      fireEvent.change(search, { target: { value: 'delta' } });
      expect(rows(sidebar)).toEqual(['Ouvrir Delta exec']);
    });

    it('still selects several rows and deletes them from a filtered sidebar', async () => {
      mockWorkflowsApi.delete.mockClear();
      mockWorkflowsApi.delete.mockResolvedValue(undefined);
      vi.stubGlobal('confirm', vi.fn(() => true));
      const { toggle } = await showLibrary();
      await chooseAutomationType('Workflows (2)');
      fireEvent.click(toggle('Favoris seulement'));

      await act(async () => { fireEvent.click(screen.getByLabelText('Autres actions')); });
      await act(async () => { fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' })); });
      const boxes = screen.getAllByRole('checkbox');
      expect(boxes).toHaveLength(1);
      await act(async () => { fireEvent.click(boxes[0]); });
      await act(async () => { fireEvent.click(screen.getByLabelText('Supprimer la sélection')); });
      // KT-1895 — nothing goes before the ConfirmDialog is answered.
      expect(mockWorkflowsApi.delete).not.toHaveBeenCalled();
      await act(async () => { fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Supprimer 1 élément ?' })).getByRole('button', { name: 'Supprimer 1 élément' })); });
      expect(mockWorkflowsApi.delete).toHaveBeenCalledTimes(1);
      expect(mockWorkflowsApi.delete).toHaveBeenCalledWith('wf-alpha');
    });

    it('lists a group in full while selecting several rows, even a folded one', async () => {
      const { sidebar } = await showLibrary();
      fireEvent.click(automationSectionToggle('kind:workflows'));
      expect(rows(sidebar)).toHaveLength(3);
      await act(async () => { fireEvent.click(screen.getByLabelText('Autres actions')); });
      await act(async () => { fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' })); });
      expect(within(sidebar).getAllByRole('checkbox')).toHaveLength(5);
    });

    it('keeps the filters inside the drawer at 400 px, and Escape closes the popover before the drawer', async () => {
      vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
      const { sidebar, controls, search, choose, chips } = await showLibrary();

      expect(sidebar).toHaveAttribute('data-mobile', 'true');
      expect(search).toBeInTheDocument();
      // The popover opens inside the drawer, one filter per line.
      expect(sidebar).toContainElement(controls);
      expect(within(controls).getAllByRole('combobox')).toHaveLength(3);
      choose('État', 'Désactivés');
      expect(sidebar).toContainElement(chips());

      fireEvent.keyDown(window, { key: 'Escape' });
      expect(screen.queryByRole('dialog', { name: 'Filtres' })).toBeNull();
      expect(screen.getByRole('complementary', { name: 'Automatisation' })).toBe(sidebar);
    });

    // KT-1893 inventory — every feature the Automation rows and groups had
    // before CollectionShell drew them, for the four kinds of the library:
    //  - Workflow: icon (⚡ on, ○ off), « Manuel · 1 étape » plus the last run,
    //    the run in progress as « En cours », the disabled state as « Désactivé ».
    //  - Quick Prompt: icon, the agent; Quick API: icon, method and endpoint;
    //    Quick Exec: icon, command and output format.
    //  - Every kind: the star (pinned on the server), Copy ID and a confirmed
    //    Delete in the row's menu, a box in selection mode; the type prefix of
    //    the meta outside a type section.
    //  - Groups: by type (Workflows, Quick Prompts, Quick APIs, Quick Execs,
    //    Skills), by project, or one flat section, chosen in the menu's
    //    « Grouper par », remembered; each foldable and counted. The built-in
    //    and repository skills (no Delete, no box) are in WorkflowsPage.skills.
    describe('row and group inventory (KT-1893)', () => {
      const apiOf = (id: string, name: string): QuickApi => ({
        id, name, icon: '🔌', description: '', project_id: null,
        api_plugin_slug: 'demo', api_config_id: 'cfg', api_endpoint_path: '/items',
        variables: [], profile_ids: [], directive_ids: [], pinned: false,
        created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      } as QuickApi);
      const row = (name: string) => screen.getByRole('button', { name: `Ouvrir ${name}` }).closest('.collection-row') as HTMLElement;

      async function showFourKinds() {
        mockWorkflowsApi.list.mockResolvedValueOnce([
          summary('wf-run', 'Running flow', { last_run: { id: 'r1', status: 'Running', started_at: '2026-01-01T00:00:00Z', finished_at: null, tokens_used: 0 } } as Partial<WorkflowSummary>),
          summary('wf-off', 'Off flow', { enabled: false }),
        ]);
        vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([promptOf('qp-one', 'One prompt')]);
        vi.mocked(quickApisApi.list).mockResolvedValueOnce([apiOf('qa-one', 'One api')]);
        vi.mocked(quickExecsApi.list).mockResolvedValueOnce([execOf('qe-one', 'One exec')]);
        await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
        return screen.getByRole('complementary', { name: 'Automatisation' });
      }

      it('draws each kind with its icon, its meta line and its status, under its type section', async () => {
        const sidebar = await showFourKinds();
        expect(Array.from(sidebar.querySelectorAll('.collection-section'), section => section.getAttribute('data-section-id')))
          .toEqual(['kind:workflows', 'kind:quickPrompts', 'kind:quickApis', 'kind:quickExecs']);
        const icon = (name: string) => row(name).querySelector('[data-marker="icon"]');
        expect(icon('Running flow')).toHaveTextContent('⚡');
        expect(icon('Off flow')).toHaveTextContent('○');
        expect(icon('One prompt')).toHaveTextContent('💬');
        expect(icon('One api')).toHaveTextContent('🔌');
        expect(icon('One exec')).toHaveTextContent('⌘');
        expect(within(row('Off flow')).getByText('Manuel · 1 étape')).toBeInTheDocument();
        expect(within(row('One api')).getByText('GET · /items')).toBeInTheDocument();
        expect(within(row('One exec')).getByText('aws · JSON')).toBeInTheDocument();
        // The run in progress and the switched-off workflow say so in words.
        expect(within(row('Running flow')).getByTestId('automation-row-running')).toHaveTextContent('En cours');
        expect(within(row('Off flow')).getByTestId('automation-row-disabled')).toHaveTextContent('Désactivé');
        expect(row('One prompt').querySelector('.collection-row-status')).toBeNull();
      });

      it('stars a row of each kind, on the server', async () => {
        mockWorkflowsApi.update.mockResolvedValue({});
        await showFourKinds();

        await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ajouter aux favoris · Off flow' })); });
        expect(mockWorkflowsApi.update).toHaveBeenCalledWith('wf-off', { pinned: true });
        for (const [name, api, id] of [
          ['One prompt', quickPromptsApi, 'qp-one'], ['One api', quickApisApi, 'qa-one'], ['One exec', quickExecsApi, 'qe-one'],
        ] as const) {
          await act(async () => { fireEvent.click(screen.getByRole('button', { name: `Ajouter aux favoris · ${name}` })); });
          await waitFor(() => expect(api.setPinned).toHaveBeenCalledWith(id, true));
        }
      });

      it('copies the id of a row and deletes it, confirmed, from its menu', async () => {
        const writeText = vi.fn().mockResolvedValue(undefined);
        Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
        vi.stubGlobal('confirm', vi.fn(() => true));
        await showFourKinds();

        fireEvent.click(within(row('One exec')).getByRole('button', { name: 'Plus d’actions · One exec' }));
        await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Copier l’ID' })); });
        await waitFor(() => expect(writeText).toHaveBeenCalledWith('qe-one'));

        fireEvent.click(within(row('One api')).getByRole('button', { name: 'Plus d’actions · One api' }));
        await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Supprimer' })); });
        // KT-1895 — a ConfirmDialog naming the row, never the native confirm.
        const dialog = await screen.findByRole('alertdialog', { name: 'Supprimer 1 élément ?' });
        expect(dialog).toHaveAccessibleDescription('« One api »\nCette action est irréversible.');
        expect(quickApisApi.delete).not.toHaveBeenCalled();
        await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer 1 élément' })); });
        expect(quickApisApi.delete).toHaveBeenCalledWith('qa-one');
      });

      it('names the type of a row outside a type section, and keeps a box per row while selecting', async () => {
        const sidebar = await showFourKinds();
        chooseAutomationGroupBy('Aucun');
        expect(within(row('One prompt')).getByText('Quick Prompts · Claude Code')).toBeInTheDocument();
        await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Autres actions' })); });
        await act(async () => { fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' })); });
        expect(within(sidebar).getAllByRole('checkbox')).toHaveLength(5);
        expect(within(sidebar).getByRole('checkbox', { name: 'One api sélectionné' })).toBeInTheDocument();
      });

      it('offers « Grouper par » as a radio group of the menu, before « Trier par » and the selection, reached with the arrows', async () => {
        const { sidebar } = await showLibrary();
        fireEvent.click(screen.getByRole('button', { name: 'Autres actions' }));
        const menu = screen.getByRole('menu', { name: 'Autres actions' });
        expect(Array.from(menu.querySelectorAll('[role="group"]'), group => group.getAttribute('aria-label')))
          .toEqual(['Grouper par', 'Trier par']);
        const items = Array.from(menu.querySelectorAll<HTMLElement>('[role^="menuitem"]'));
        expect(items.slice(0, 3).map(item => [item.getAttribute('role'), item.textContent, item.getAttribute('aria-checked')]))
          .toEqual([['menuitemradio', 'Type', 'true'], ['menuitemradio', 'Projet', 'false'], ['menuitemradio', 'Aucun', 'false']]);
        expect(items[items.length - 1]).toHaveTextContent('Sélectionner');

        // The menu opens on its first entry, and the arrows walk it without
        // moving the list's row focus.
        expect(items[0]).toHaveFocus();
        fireEvent.keyDown(items[0], { key: 'ArrowDown' });
        expect(within(menu).getByRole('menuitemradio', { name: 'Projet' })).toHaveFocus();
        fireEvent.click(within(menu).getByRole('menuitemradio', { name: 'Projet' }));
        expect(screen.queryByRole('menu')).toBeNull();
        expect(Array.from(sidebar.querySelectorAll('.collection-section'), section => section.getAttribute('data-section-id')))
          .toEqual(['project:p-alpha', 'project:__global__']);
        expect(localStorage.getItem('kronn:automationGroupBy')).toBe('project');
        expect(checkedAutomationGroupBy()).toEqual(['Projet']);
      });
    });
  });

  it('keeps arrow-key navigation on grouped Automation rows rendered by CollectionShell', async () => {
    const alpha = {
      id: 'wf-alpha', name: 'Alpha report', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    const beta = { ...alpha, id: 'wf-beta', name: 'Beta report' };
    mockWorkflowsApi.list.mockResolvedValueOnce([alpha, beta]);

    await wrap(<WorkflowsPage projects={[]} />);

    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    const alphaButton = within(sidebar).getByRole('button', { name: 'Ouvrir Alpha report' });
    const betaButton = within(sidebar).getByRole('button', { name: 'Ouvrir Beta report' });
    alphaButton.focus();
    fireEvent.keyDown(alphaButton, { key: 'ArrowDown' });
    expect(betaButton).toHaveFocus();
  });

  it('activates a Quick Exec that waits from its own page, with the line it shows (KT-2748)', async () => {
    const quickExec = {
      id: 'qe-wait', name: 'Essai du jeu', icon: '⌘', description: '', pinned: false, project_id: null,
      command: 'node', args: ['tests/essai.cjs'], timeout_secs: 60, output_format: 'json', variables: [],
      agent_written: true, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as unknown as QuickExec;
    vi.mocked(quickExecsApi.list).mockResolvedValueOnce([quickExec]).mockResolvedValue([{ ...quickExec, unmodelled_args_approved: true }]);
    vi.mocked(quickExecsApi.pendingApprovals)
      .mockResolvedValueOnce([]).mockResolvedValueOnce([{ id: 'qe-wait', program: 'node', message: '', refused: false }]).mockResolvedValue([]);
    vi.mocked(quickExecsApi.activate).mockResolvedValue(quickExec);

    await wrap(<WorkflowsPage projects={[]} selection={{ tab: 'quickExecs', resourceId: 'qe-wait', runId: null }} />);
    const card = document.querySelector('.qe-card') as HTMLElement;
    expect(within(card).getByRole('button', { name: 'Tester' })).toHaveAttribute('data-variant', 'neutral');
    await act(async () => { fireEvent.click(within(card).getByRole('button', { name: 'Activer « Essai du jeu »' })); });
    expect(quickExecsApi.activate).toHaveBeenCalledWith('qe-wait', expect.objectContaining({ command: 'node', args: ['tests/essai.cjs'] }));
    await waitFor(() => expect(within(card).queryByTestId('qe-pending-activation')).toBeNull());
  });

  it('opens a Quick Exec from the shared sidebar in the common detail area', async () => {
    const quickExec = {
      id: 'qe-aws', name: 'CloudWatch errors', icon: '⌘', description: 'Collecte les erreurs',
      pinned: false,
      project_id: null, command: 'aws',
      args: ['logs', 'start-query', '--log-group-name', '/aws/caddy/production', '--query-string', 'fields @timestamp, @message | filter status >= 500 | sort @timestamp desc'],
      timeout_secs: 60,
      output_format: 'json', variables: [],
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as QuickExec;
    vi.mocked(quickExecsApi.list).mockResolvedValueOnce([quickExec]);

    await wrap(<WorkflowsPage projects={[]} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    expect(within(automationTypeSelect()).getByRole('option', { name: 'Actions rapides CLI (1)' })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });
    await act(async () => {
      fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir CloudWatch errors' }));
    });

    expect(screen.getByRole('heading', { level: 1, name: 'CloudWatch errors' })).toBeInTheDocument();
    const card = document.querySelector('.automation-viewer .qe-card');
    expect(card).not.toBeNull();
    expect(card).toHaveAttribute('data-detail', 'true');
    expect(card).toHaveTextContent('aws');
    expect(card).toHaveTextContent('JSON');
    const commandPreview = card?.querySelector('.qe-command-preview');
    expect(commandPreview?.querySelectorAll('code')).toHaveLength(1);
    expect(commandPreview?.querySelector('.qe-command-line')).toHaveAttribute(
      'title',
      expect.stringContaining('filter status >= 500'),
    );
    // KT-1898 — its run is the header's one primary action.
    expect(within(card as HTMLElement).getByRole('button', { name: 'Tester' }))
      .toHaveAttribute('data-variant', 'primary');
    expect(screen.getByRole('region', { name: 'Éditeur d’action rapide CLI' })).toBeInTheDocument();
    expect(screen.getByDisplayValue('CloudWatch errors')).toBeInTheDocument();
  });

  it('restores the selected automation and the folded sidebar groups', async () => {
    const quickExec = {
      id: 'qe-persisted', name: 'Shared CLI', icon: '⌘', description: 'Persists navigation',
      pinned: false,
      project_id: null, command: 'aws', args: ['sts', 'get-caller-identity'], timeout_secs: 30,
      output_format: 'json', variables: [],
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as QuickExec;
    const workflow = {
      id: 'wf-shared', name: 'Shared flow', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    vi.mocked(quickExecsApi.list)
      .mockResolvedValueOnce([quickExec])
      .mockResolvedValueOnce([quickExec]);
    mockWorkflowsApi.list
      .mockResolvedValueOnce([workflow])
      .mockResolvedValueOnce([workflow]);

    const first = await wrap(<WorkflowsPage projects={[]} />);
    const firstSidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    fireEvent.click(within(firstSidebar).getByRole('button', { name: 'Ouvrir Shared CLI' }));
    expect(await screen.findByRole('heading', { name: 'Shared CLI' })).toBeInTheDocument();

    // The group of the open automation folds like any other (KT-921): the
    // automation itself stays open in the main column.
    const execsGroup = within(firstSidebar).getByRole('button', { name: 'Actions rapides CLI 1' });
    fireEvent.click(execsGroup);
    expect(execsGroup).toHaveAttribute('aria-expanded', 'false');
    expect(screen.getByRole('heading', { name: 'Shared CLI' })).toBeInTheDocument();
    const workflowsGroup = within(firstSidebar).getByRole('button', { name: 'Workflows 1' });
    fireEvent.click(workflowsGroup);
    expect(workflowsGroup).toHaveAttribute('aria-expanded', 'false');

    const search = screen.getByRole('searchbox', { name: 'Rechercher une automatisation…' });
    fireEvent.change(search, { target: { value: 'Shared' } });
    expect(workflowsGroup).toHaveAttribute('aria-expanded', 'true');
    expect(execsGroup).toHaveAttribute('aria-expanded', 'true');
    fireEvent.change(search, { target: { value: '' } });
    expect(workflowsGroup).toHaveAttribute('aria-expanded', 'false');
    expect(execsGroup).toHaveAttribute('aria-expanded', 'false');
    first.unmount();

    // The route reopens a bare `/workflows` on the visit the page saved.
    const lastVisit = readAutomationLastVisit();
    expect(lastVisit).toEqual({ tab: 'quickExecs', resourceId: 'qe-persisted' });
    await wrap(<WorkflowsPage projects={[]} selection={{ ...lastVisit, runId: null }} />);
    const restoredSidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    expect(within(restoredSidebar).getByRole('button', { name: 'Workflows 1' }))
      .toHaveAttribute('aria-expanded', 'false');
    expect(within(restoredSidebar).getByRole('button', { name: 'Actions rapides CLI 1' }))
      .toHaveAttribute('aria-expanded', 'false');
    expect(await screen.findByRole('heading', { name: 'Shared CLI' })).toBeInTheDocument();
  });

  it('drops an addressed automation whose resource no longer exists, and records the tab alone', async () => {
    await wrap(<WorkflowsPage projects={[]} selection={{ tab: 'quickExecs', resourceId: 'qe-deleted', runId: null }} />);

    await waitFor(() => {
      expect(JSON.parse(localStorage.getItem('kronn:automationNavigation') ?? '{}'))
        .toEqual({ tab: 'quickExecs', resourceId: null });
    });
    expect(document.querySelector('.automation-page')).toHaveAttribute('data-has-selection', 'false');
  });

  it('loads the addressed workflow detail instead of only highlighting its row', async () => {
    const summary = {
      id: 'wf-persisted', name: 'Persisted workflow', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 0, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    const workflow = {
      id: summary.id, name: summary.name, project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null, concurrency_limit: null, enabled: true, pinned: false,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as Workflow;
    mockWorkflowsApi.list.mockResolvedValueOnce([summary]);
    mockWorkflowsApi.get.mockResolvedValueOnce(workflow);

    await wrap(<WorkflowsPage projects={[]} selection={{ tab: 'workflows', resourceId: summary.id, runId: null }} />);

    await waitFor(() => expect(mockWorkflowsApi.get).toHaveBeenCalledWith(summary.id));
    expect(screen.getByTestId('workflow-detail-pane')).toBeInTheDocument();
  });

  it('opens a link to a workflow on a phone on that workflow, the list closed behind its opener (KT-2320)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const summary = {
      id: 'wf-linked', name: 'Linked workflow', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 0, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    mockWorkflowsApi.list.mockResolvedValueOnce([summary]);
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: summary.id, name: summary.name, project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null, concurrency_limit: null, enabled: true, pinned: false,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as Workflow);

    await wrap(<WorkflowsPage projects={[]} selection={{ tab: 'workflows', resourceId: summary.id, runId: null }} />);

    expect(await screen.findByTestId('workflow-detail-pane')).toBeInTheDocument();
    expect(screen.queryByRole('complementary', { name: 'Automatisation' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Ouvrir la liste' })).toHaveClass('collection-shell-open');
  });

  it('opens a Quick Prompt editor directly while keeping its command actions', async () => {
    const quickPrompt: QuickPrompt = {
      id: 'qp-summary', name: 'Summarize release', icon: '✍️', description: 'Résumé de livraison',
      pinned: false,
      prompt_template: 'Résume {{changes}}', project_id: null, agent: 'Codex', tier: 'default',
      variables: [{ name: 'changes', label: 'Changements', placeholder: '', description: null, required: true, source: 'user_input', source_ref: null, allow_manual_override: false }],
      skill_ids: [], profile_ids: [], directive_ids: [],
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    };
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([quickPrompt]);
    vi.mocked(quickPromptsApi.update).mockClear();
    vi.mocked(quickPromptsApi.update).mockResolvedValueOnce(quickPrompt);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['Codex']} agentAccess={fullConfig} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    await act(async () => {
      fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Summarize release' }));
    });

    const commandBar = document.querySelector('.automation-viewer .qp-card[data-detail="true"]');
    expect(commandBar).not.toBeNull();
    expect(within(commandBar as HTMLElement).getByRole('button', { name: /Comparer/ })).toBeInTheDocument();
    expect(screen.getByDisplayValue('Summarize release')).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /Changer l'agent ou le mode IA/ })).toHaveLength(1);
    expect(screen.queryByRole('combobox', { name: /Modèle|Effort de raisonnement/ })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Modifier Summarize release' })).toBeNull();

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Enregistrer' }));
    });
    await waitFor(() => expect(quickPromptsApi.update).toHaveBeenCalledWith(
      'qp-summary',
      expect.objectContaining({ name: 'Summarize release' }),
    ));
  });

  it('opens the Quick Prompts tab on the improved Quick Prompt it arrives for, and acknowledges it', async () => {
    const onHighlightConsumed = vi.fn();

    await wrap(<WorkflowsPage projects={[]} highlightQuickPromptId="qp-deployed" onHighlightConsumed={onHighlightConsumed} />);

    expect(automationTypeSelect()).toHaveValue('quickPrompts');
    expect(onHighlightConsumed).toHaveBeenCalledTimes(1);
  });

  it('renders with various agentAccess configs and shows create button', async () => {
    // Without agentAccess
    const { unmount: u1 } = await wrap(<WorkflowsPage projects={[]} />);
    expect(screen.getByText('Automatisation')).toBeDefined();
    expect(createOrImport()).toBeDefined();
    u1();

    // With restricted agentAccess
    const { unmount: u2 } = await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={restrictedConfig}
      />
    );
    expect(screen.getByText('Automatisation')).toBeDefined();
    expect(createOrImport()).toBeDefined();
    u2();

    // With full access agentAccess
    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode']}
        agentAccess={fullConfig}
      />
    );
    expect(screen.getByText('Automatisation')).toBeDefined();
    expect(createOrImport()).toBeDefined();
  });

  // ─── Mobile responsive ─────────────────────────────────────────────────

  it('renders layout without error on mobile viewport', async () => {
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: query.includes('767'),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Page title and create button should still render on mobile
    expect(screen.getByText('Automatisation')).toBeDefined();
    expect(createOrImport()).toBeDefined();

    // The layout should use column direction on mobile (flex-direction: column)
    // Just verify no crash and content is accessible: the filters live in the
    // sidebar, whose type chip lists the Workflows.
    expect(screen.getByRole('searchbox', { name: 'Rechercher une automatisation…' })).toBeDefined();
    expect(within(automationTypeSelect()).getByRole('option', { name: /^Workflows/ })).toBeDefined();

    // Restore default matchMedia
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: false,
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });
  });

  // ─── Workflow edit preserves existing steps ───────────────────────────────

  it('populates steps when editing an existing workflow', async () => {
    const sampleWorkflow: Workflow = {
      id: 'wf-1',
      name: 'My Workflow',
      project_id: null,
      trigger: { type: 'Manual' },
      steps: [
        { name: 'analyze', agent: 'ClaudeCode', prompt_template: 'Analyse this bug', mode: { type: 'Normal' }, step_type: { type: 'Agent' }, output_format: { type: 'FreeText' } },
        { name: 'fix', agent: 'Codex', prompt_template: 'Fix: {{previous_step.output}}', mode: { type: 'Normal' }, step_type: { type: 'Agent' }, output_format: { type: 'FreeText' } },
      ],
      actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null,
      concurrency_limit: null,
      enabled: true,
      pinned: false,
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    };

    const summaries: WorkflowSummary[] = [{
      id: 'wf-1',
      name: 'My Workflow',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 2,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      pinned: false,
      last_run: null,
      created_at: '2026-01-01T00:00:00Z',
    }];

    mockWorkflowsApi.list.mockResolvedValue(summaries);
    mockWorkflowsApi.get.mockResolvedValue(sampleWorkflow);
    mockWorkflowsApi.listRuns.mockResolvedValue([]);

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode', 'Codex']} agentAccess={fullConfig} />
    );

    // Click on the workflow in the list to open detail
    const workflowCard = screen.getByRole('button', { name: 'Ouvrir My Workflow' });
    await act(async () => { fireEvent.click(workflowCard); });

    // Wait for the detail to load and click "Edit"
    await waitFor(() => {
      expect(screen.getByText('Éditer')).toBeDefined();
    });

    await act(async () => {
      fireEvent.click(screen.getByText('Éditer'));
    });

    // Navigate to wizard step 2 (Steps) — click "Suivant" twice (step 0 → 1 → 2)
    const nextButtons = screen.getAllByText('Suivant');
    await act(async () => { fireEvent.click(nextButtons[nextButtons.length - 1]); });
    const nextButtons2 = screen.getAllByText('Suivant');
    await act(async () => { fireEvent.click(nextButtons2[nextButtons2.length - 1]); });

    // Verify both steps are present with their names and prompts
    expect(screen.getByDisplayValue('analyze')).toBeDefined();
    expect(screen.getByDisplayValue('fix')).toBeDefined();
    expect(screen.getByDisplayValue('Analyse this bug')).toBeDefined();
    expect(screen.getByDisplayValue('Fix: {{previous_step.output}}')).toBeDefined();
  });

  it('pinned workflows surface in a cross-project Favoris group (and stay in their project group)', async () => {
    const base = {
      project_id: 'p1', project_name: 'Proj', trigger_type: 'manual',
      step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0, enabled: true,
      last_run: null, created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.list.mockResolvedValue([
      { ...base, id: 'wf-pin', name: 'Pinned WF', pinned: true },
      { ...base, id: 'wf-reg', name: 'Regular WF', pinned: false },
    ]);

    await wrap(
      <WorkflowsPage
        projects={[{ id: 'p1', name: 'Proj' } as never]}
        installedAgentTypes={['ClaudeCode']}
        agentAccess={fullConfig}
      />
    );

    // The sidebar lists each workflow once (KT-916: no Favorites or Recent
    // section repeating it). The unchanged viewer keeps its cross-project
    // Favoris group: the pinned workflow is there and in its project group,
    // the ordinary one only in its project group.
    expect(screen.getAllByText('Favoris')).toHaveLength(1);
    expect(screen.getAllByText('Pinned WF')).toHaveLength(3);
    expect(screen.getAllByText('Regular WF')).toHaveLength(2);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    expect(within(sidebar).getAllByText('Pinned WF')).toHaveLength(1);
    expect(within(sidebar).getByRole('button', { name: 'Retirer des favoris · Pinned WF' })).toHaveAttribute('aria-pressed', 'true');
    expect(within(sidebar).getByRole('button', { name: 'Ajouter aux favoris · Regular WF' })).toHaveAttribute('aria-pressed', 'false');
  });

  it('keeps the pinned workflow, starred and highlighted, in the sidebar while its detail is selected', async () => {
    const summary: WorkflowSummary = {
      id: 'wf-pin', name: 'Pinned detail', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: true, last_run: null, created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.list.mockResolvedValueOnce([summary]);
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: summary.id, name: summary.name, project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [],
      safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
      workspace_config: null, concurrency_limit: null, enabled: true, pinned: true,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as Workflow);

    await wrap(<WorkflowsPage projects={[]} selection={{ tab: 'workflows', resourceId: 'wf-pin', runId: null }} />);

    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    const row = within(sidebar).getByRole('button', { name: 'Ouvrir Pinned detail' });
    expect(row).toHaveAttribute('aria-current', 'true');
    expect(row.closest('.collection-row')).toHaveAttribute('data-selected', 'true');
    expect(within(sidebar).getByRole('button', { name: 'Retirer des favoris · Pinned detail' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('workflow-detail-pane')).toBeInTheDocument();
  });

  it('lists pinned Quick API, Prompt and Exec resources from « Favoris seulement » and toggles them with one API shape', async () => {
    const quickPrompt: QuickPrompt = {
      id: 'qp-favorite', name: 'Prompt favori', icon: '✍️', prompt_template: 'Résume',
      variables: [], agent: 'Codex', project_id: null, skill_ids: [], profile_ids: [],
      directive_ids: [], tier: 'default', description: '', pinned: true,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    };
    const quickApi: QuickApi = {
      id: 'qa-favorite', name: 'API favorite', icon: '🔌', description: '', project_id: null,
      api_plugin_slug: 'demo', api_config_id: 'cfg', api_endpoint_path: '/items',
      variables: [], profile_ids: [], directive_ids: [], pinned: true,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    };
    const quickExec: QuickExec = {
      id: 'qe-favorite', name: 'Exec favori', icon: '⌘', description: '', project_id: null,
      command: 'git', args: ['status'], timeout_secs: 30, output_format: 'text',
      variables: [], pinned: true,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    };
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([quickPrompt]);
    vi.mocked(quickApisApi.list).mockResolvedValueOnce([quickApi]);
    vi.mocked(quickExecsApi.list).mockResolvedValueOnce([quickExec]);
    mockWorkflowsApi.list.mockResolvedValueOnce([]);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['Codex']} agentAccess={fullConfig} />);

    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    // One group per type, each pinned resource starred in its row.
    expect(Array.from(sidebar.querySelectorAll('.collection-section'), section => section.getAttribute('data-section-id')))
      .toEqual(['kind:workflows', 'kind:quickPrompts', 'kind:quickApis', 'kind:quickExecs']);
    const pinned = within(openAutomationFilters()).getByRole('switch', { name: 'Favoris seulement' });
    fireEvent.click(pinned);
    expect(pinned).toBeChecked();
    // All three are pinned: the filter keeps them all.
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir API favorite' })).toBeInTheDocument();
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir Prompt favori' })).toBeInTheDocument();
    expect(within(sidebar).getByRole('button', { name: 'Ouvrir Exec favori' })).toBeInTheDocument();

    fireEvent.click(within(sidebar).getByRole('button', {
      name: 'Retirer des favoris · Prompt favori',
    }));
    await waitFor(() => expect(quickPromptsApi.setPinned).toHaveBeenCalledWith('qp-favorite', false));
  });

  it('the star toggle pins a workflow through the partial update', async () => {
    mockWorkflowsApi.list.mockResolvedValue([{
      id: 'wf-reg', name: 'Regular WF', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    }]);
    mockWorkflowsApi.update.mockResolvedValue({});

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    await act(async () => {
      fireEvent.click(screen.getByLabelText('Ajouter aux favoris'));
    });
    expect(mockWorkflowsApi.update).toHaveBeenCalledWith('wf-reg', { pinned: true });
  });

  it('uses the shared row menu and complete keyboard footer', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    mockWorkflowsApi.list.mockResolvedValue([{
      id: 'wf-reg', name: 'Regular WF', project_id: null, project_name: null,
      trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    }]);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    fireEvent.click(within(sidebar).getByRole('button', { name: 'Plus d’actions · Regular WF' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Copier l’ID' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('wf-reg'));

    const footer = sidebar.querySelector('.disc-sidebar-footer') as HTMLElement;
    expect(footer).toHaveTextContent('Sélectionnez une ressource pour l’ouvrir');
    expect(within(footer).getByText('↑↓')).toBeInTheDocument();
    expect(within(footer).getByText('/')).toBeInTheDocument();
  });

  it('shows an "unsafe interpolation" badge when unsafe_step_count > 0', async () => {
    // KT-1017 — such a workflow is refused at run time; the card says so.
    mockWorkflowsApi.list.mockResolvedValue([{
      id: 'wf-unsafe',
      name: 'Triage',
      project_id: null,
      project_name: null,
      trigger_type: 'tracker',
      step_count: 2,
      misconfigured_step_count: 0,
      unsafe_step_count: 2,
      enabled: true,
      pinned: false,
      last_run: null,
      created_at: '2026-01-01T00:00:00Z',
    }]);

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    await waitFor(() => expect(screen.getAllByText('Triage')).toHaveLength(2));
    expect(screen.getByText('2 interpolation dangereuse')).toBeDefined();
  });

  it('shows a "needs config" badge on the card when misconfigured_step_count > 0', async () => {
    // A freshly AI-generated workflow with an unwired API step: the backend
    // reports misconfigured_step_count > 0 and the card must surface it so the
    // user knows there's wiring left before the workflow can run.
    mockWorkflowsApi.list.mockResolvedValue([{
      id: 'wf-bad',
      name: 'Ticket → PR',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 4,
      misconfigured_step_count: 3,
      unsafe_step_count: 0,
      enabled: true,
      last_run: null,
      created_at: '2026-01-01T00:00:00Z',
    }]);

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    await waitFor(() => expect(screen.getAllByText('Ticket → PR')).toHaveLength(2));
    // i18n: 'wf.needsConfig' = '{0} à configurer' → "3 à configurer"
    expect(screen.getByText('3 à configurer')).toBeDefined();
  });

  it('hides the "needs config" badge when misconfigured_step_count is 0', async () => {
    mockWorkflowsApi.list.mockResolvedValue([{
      id: 'wf-ok',
      name: 'Clean WF',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 2,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      last_run: null,
      created_at: '2026-01-01T00:00:00Z',
    }]);

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    await waitFor(() => expect(screen.getAllByText('Clean WF')).toHaveLength(2));
    expect(screen.queryByText(/à configurer/)).toBeNull();
  });

  // ─── Wizard validation errors on summary page ───────────────────────────

  it('keeps simple mode on the Task page while the prompt is empty, and says why (KT-2325)', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Click "Nouveau workflow" to open wizard
    chooseAutomationAction('Nouveau workflow');

    // Wizard starts in simple mode (3 steps: infos → task → summary)
    // Fill workflow name on step 0
    const nameInput = screen.getByPlaceholderText('ex: Auto-fix 5xx errors');
    await act(async () => { fireEvent.change(nameInput, { target: { value: 'Test WF' } }); });

    // « Suivant » twice: Infos → Task, then refused on the empty prompt.
    for (let i = 0; i < 2; i++) {
      const nextBtns = screen.getAllByText(/Suivant/);
      await act(async () => { fireEvent.click(nextBtns[nextBtns.length - 1]); });
    }

    await waitFor(() => {
      expect(document.body.textContent).toContain('Décrivez la tâche de l\'agent pour passer à l\'étape suivante.');
    });
    expect(screen.getByText('Étape 2 sur 3')).toBeInTheDocument();
    expect(document.body.textContent).not.toContain('Prompt manquant');
  });

  it('disables next button when workflow name is empty on step 0', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Click "Nouveau workflow" to open wizard
    chooseAutomationAction('Nouveau workflow');

    // The "Suivant" button should be disabled since name is empty
    const nextBtns = screen.getAllByText(/Suivant/);
    const nextBtn = nextBtns[nextBtns.length - 1];
    expect(nextBtn.closest('button')!.disabled).toBe(true);
  });

  it('creates a workflow through the wizard in advanced mode', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Click "Nouveau workflow" to open wizard
    chooseAutomationAction('Nouveau workflow');

    // Switch to advanced mode (wizard starts in simple mode)
    const advBtn = screen.getByText(/Avancé/);
    await act(async () => { fireEvent.click(advBtn); });

    // Step 0: fill the workflow name
    const nameInput = screen.getByPlaceholderText('ex: Auto-fix 5xx errors');
    await act(async () => { fireEvent.change(nameInput, { target: { value: 'My CI Workflow' } }); });

    // The "Suivant" button should now be enabled
    let nextBtns = screen.getAllByText(/Suivant/);
    let nextBtn = nextBtns[nextBtns.length - 1];
    expect(nextBtn.closest('button')!.disabled).toBe(false);

    // Navigate to step 1 (trigger)
    await act(async () => { fireEvent.click(nextBtn); });

    // Step 1 should show trigger options — verify the "Manually" trigger button is visible
    expect(document.body.textContent).toContain('Manuellement');

    // Navigate to step 2 (steps)
    nextBtns = screen.getAllByText(/Suivant/);
    nextBtn = nextBtns[nextBtns.length - 1];
    await act(async () => { fireEvent.click(nextBtn); });

    // Step 2 should show step configuration — verify the step name input exists
    const stepNameInputs = document.querySelectorAll('input[placeholder]');
    expect(stepNameInputs.length).toBeGreaterThan(0);

    // Navigate to step 3 (config)
    nextBtns = screen.getAllByText(/Suivant/);
    nextBtn = nextBtns[nextBtns.length - 1];
    await act(async () => { fireEvent.click(nextBtn); });

    // Navigate to step 4 (summary)
    nextBtns = screen.getAllByText(/Suivant/);
    nextBtn = nextBtns[nextBtns.length - 1];
    await act(async () => { fireEvent.click(nextBtn); });

    // Summary step should show the workflow name we entered
    expect(document.body.textContent).toContain('My CI Workflow');
  });

  it('creates a workflow in simple mode (3 steps)', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Click "Nouveau workflow" to open wizard
    chooseAutomationAction('Nouveau workflow');

    // Wizard starts in simple mode — should show "Simple" and "Avancé" toggles
    expect(screen.getByText(/Simple/)).toBeDefined();
    expect(screen.getByText(/Avancé/)).toBeDefined();

    // Step 0: fill the workflow name
    const nameInput = screen.getByPlaceholderText('ex: Auto-fix 5xx errors');
    await act(async () => { fireEvent.change(nameInput, { target: { value: 'Quick Task' } }); });

    // Navigate to step 1 (task)
    let nextBtns = screen.getAllByText(/Suivant/);
    await act(async () => { fireEvent.click(nextBtns[nextBtns.length - 1]); });

    // Step 1 (simple task): should show agent selector, prompt, and trigger toggle
    expect(document.body.textContent).toContain('Agent');
    expect(document.body.textContent).toContain('Manuellement');
    expect(document.body.textContent).toContain('Sur un planning');

    // Fill the prompt
    const promptInput = screen.getByPlaceholderText(/Décrivez la tâche/);
    await act(async () => { fireEvent.change(promptInput, { target: { value: 'Analyse ce projet' } }); });

    // Switch to scheduled trigger
    const scheduleBtn = screen.getByText(/Sur un planning/);
    await act(async () => { fireEvent.click(scheduleBtn); });

    // Should show frequency picker (the « Toutes les » label, agreed with « minutes »)
    expect(document.body.textContent).toContain('Toutes les');

    // Navigate to step 2 (summary)
    nextBtns = screen.getAllByText(/Suivant/);
    await act(async () => { fireEvent.click(nextBtns[nextBtns.length - 1]); });

    // Summary should show the workflow name and cron info
    expect(document.body.textContent).toContain('Quick Task');
    // KT-2328 — French agrees « toutes » with « minutes ».
    expect(document.body.textContent).toMatch(/Toutes les \d+ minutes/);
    expect(document.body.textContent).not.toMatch(/Tous les \d+ minutes/);
  });

  // ─── Inline Stop button on a running workflow card ──────────────────
  it('shows an inline Stop button on a running workflow card and calls cancelRun on click', async () => {
    const runningSummary: WorkflowSummary = {
      id: 'wf-run',
      name: 'RunningAlpha',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 1,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      pinned: false,
      last_run: {
        id: 'run-abc',
        status: 'Running',
        started_at: '2026-01-01T00:00:00Z',
        finished_at: null,
        tokens_used: 0,
      },
      created_at: '2026-01-01T00:00:00Z',
    };
    const idleSummary: WorkflowSummary = {
      id: 'wf-idle',
      name: 'IdleBeta',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 1,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      pinned: false,
      last_run: {
        id: 'run-xyz',
        status: 'Success',
        started_at: '2026-01-01T00:00:00Z',
        finished_at: '2026-01-01T00:10:00Z',
        tokens_used: 42,
      },
      created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.list.mockResolvedValue([runningSummary, idleSummary]);
    mockWorkflowsApi.cancelRun.mockClear();

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // The running card renders a Stop button; the idle card does NOT.
    // There is exactly one inline .wf-card-stop-btn in the DOM.
    const stopButtons = document.querySelectorAll('.wf-card-stop-btn');
    expect(stopButtons.length).toBe(1);

    await act(async () => { fireEvent.click(stopButtons[0]); });
    await waitFor(() => expect(mockWorkflowsApi.cancelRun).toHaveBeenCalledTimes(1));
    expect(mockWorkflowsApi.cancelRun).toHaveBeenCalledWith('wf-run', 'run-abc');
  });

  it('inline Stop click does not open the workflow detail panel', async () => {
    const runningSummary: WorkflowSummary = {
      id: 'wf-run',
      name: 'RunningAlpha',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 1,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      pinned: false,
      last_run: {
        id: 'run-abc',
        status: 'Running',
        started_at: '2026-01-01T00:00:00Z',
        finished_at: null,
        tokens_used: 0,
      },
      created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.list.mockResolvedValue([runningSummary]);
    // If openDetail fires, workflows.get would be called — we assert it is NOT.
    mockWorkflowsApi.get.mockClear();
    mockWorkflowsApi.cancelRun.mockClear();

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    const stopButton = document.querySelector('.wf-card-stop-btn');
    expect(stopButton).not.toBeNull();
    await act(async () => { fireEvent.click(stopButton!); });

    await waitFor(() => expect(mockWorkflowsApi.cancelRun).toHaveBeenCalled());
    // openDetail would have fetched the full Workflow — it must not have.
    expect(mockWorkflowsApi.get).not.toHaveBeenCalled();
  });

  it('deletes a workflow from the last item of its detail menu, after a confirmation (KT-1898)', async () => {
    // A mis-click must destroy nothing: the menu item opens a confirmation first.
    const summary: WorkflowSummary = {
      id: 'wf-del', name: 'DeleteMe', project_id: null, project_name: null, trigger_type: 'manual',
      step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0, enabled: true, pinned: false,
      last_run: null, created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.delete.mockResolvedValue(undefined);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    const items = await openWorkflowMenu(workflowOf(summary), summary);
    const last = items[items.length - 1];
    expect(last).toHaveTextContent('Supprimer…');
    expect(last).toHaveAttribute('data-destructive', 'true');
    expect(items.map(item => item.textContent)).toEqual(['Dupliquer', 'Exporter', 'Rafraîchir', 'Supprimer…']);
    // No other Delete on the screen: the card grid and the header carry none.
    expect(screen.queryByTestId('wf-delete-wf-del')).toBeNull();

    await act(async () => { fireEvent.click(last); });
    const dialog = await screen.findByRole('alertdialog', { name: 'Supprimer « DeleteMe » ?' });
    expect(mockWorkflowsApi.delete).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer' })); });
    expect(mockWorkflowsApi.delete).toHaveBeenCalledWith('wf-del');
  });

  it('deletes one automation straight from its own row menu', async () => {
    // KT-561 — the eye goes to the row, not to the bottom of a card in a grid.
    // Same control as a discussion row, so the gesture is already known.
    const summary: WorkflowSummary = {
      id: 'wf-row',
      name: 'RowOne',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 1,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      pinned: false,
      last_run: null,
      created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.list.mockResolvedValue([summary]);
    mockWorkflowsApi.delete.mockClear();
    mockWorkflowsApi.delete.mockResolvedValue(undefined);
    vi.stubGlobal('confirm', vi.fn(() => true));

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // The trigger names the row it belongs to, so the right menu opens.
    await act(async () => {
      fireEvent.click(screen.getByLabelText('Plus d’actions · RowOne'));
    });
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: /Supprimer/ }));
    });
    await act(async () => {
      fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'Supprimer 1 élément' }));
    });

    expect(mockWorkflowsApi.delete).toHaveBeenCalledWith('wf-row');
  });

  it('deletes several automations at once from the sidebar', async () => {
    // KT-561 — the per-card trash sits at the bottom of a card, which is where
    // nobody found it. The sidebar offers the same power as Discussions: pick
    // several, delete them from the top.
    const summary: WorkflowSummary = {
      id: 'wf-bulk',
      name: 'BulkOne',
      project_id: null,
      project_name: null,
      trigger_type: 'manual',
      step_count: 1,
      misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: true,
      pinned: false,
      last_run: null,
      created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.list.mockResolvedValue([summary]);
    mockWorkflowsApi.delete.mockClear();
    mockWorkflowsApi.delete.mockResolvedValue(undefined);
    vi.stubGlobal('confirm', vi.fn(() => true));

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Selection mode is one click away, in the sidebar's own menu.
    await act(async () => { fireEvent.click(screen.getByLabelText('Autres actions')); });
    await act(async () => { fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' })); });

    const checkbox = screen.getAllByRole('checkbox')
      .find(node => node.getAttribute('aria-label')?.includes('BulkOne'));
    expect(checkbox, 'every row is selectable in selection mode').toBeTruthy();
    await act(async () => { fireEvent.click(checkbox!); });

    await act(async () => { fireEvent.click(screen.getByLabelText('Supprimer la sélection')); });
    await act(async () => { fireEvent.click(within(screen.getByRole('alertdialog', { name: 'Supprimer 1 élément ?' })).getByRole('button', { name: 'Supprimer 1 élément' })); });
    expect(mockWorkflowsApi.delete).toHaveBeenCalledWith('wf-bulk');
  });

  it('keeps a workflow on screen when the server refuses to delete it', async () => {
    const summary: WorkflowSummary = {
      id: 'wf-busy', name: 'BusyOne', project_id: null, project_name: null, trigger_type: 'manual',
      step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0, enabled: true, pinned: false,
      last_run: null, created_at: '2026-01-01T00:00:00Z',
    };
    mockWorkflowsApi.delete.mockRejectedValue(new Error('a run is still in flight'));
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    const toast = vi.fn();
    const items = await openWorkflowMenu(workflowOf(summary), summary, toast);
    await act(async () => { fireEvent.click(items[items.length - 1]); });
    const dialog = await screen.findByRole('alertdialog');
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer' })); });

    await waitFor(() => expect(toast).toHaveBeenCalledWith('a run is still in flight', 'error'));
    // The detail is still there: nothing may look deleted that was not.
    expect(screen.getByRole('heading', { level: 1, name: 'BusyOne' })).toBeInTheDocument();
  });
});

// ── KT-1990 — the library Artifacts made from runs go with them ─────────────
// Each confirmation counts them, apart from the run's own working files.
describe('deleting runs or a workflow counts the library Artifacts made from them (KT-1990)', () => {
  const summary: WorkflowSummary = {
    id: 'wf-games', name: 'Games', project_id: null, project_name: null, trigger_type: 'manual',
    step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0, enabled: true, pinned: false,
    last_run: null, created_at: '2026-01-01T00:00:00Z',
  };
  const workflow = {
    id: 'wf-games', name: 'Games', project_id: null, trigger: { type: 'Manual' },
    steps: [{ name: 'jeu', agent: 'ClaudeCode', prompt_template: 'Make a game', mode: { type: 'Normal' } }],
    actions: [], safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
    workspace_config: null, concurrency_limit: null, enabled: true,
    created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  } as unknown as Workflow;
  const run = {
    id: 'run-7', workflow_id: 'wf-games', status: 'Success', trigger_context: null, step_results: [],
    tokens_used: 0, shadow_tokens_used: 0, workspace_path: null, started_at: '2026-11-21T10:00:00Z',
    finished_at: '2026-11-21T10:01:00Z', run_type: 'linear', produced_branches: [],
  };

  const openDetail = async (runId: string | null = null, toast?: (msg: string, type?: 'success' | 'error' | 'info') => void) => {
    mockWorkflowsApi.list.mockResolvedValue([summary]);
    mockWorkflowsApi.get.mockResolvedValue(workflow);
    mockWorkflowsApi.listRuns.mockResolvedValue([run]);
    mockWorkflowsApi.countRuns.mockResolvedValue(1);
    mockWorkflowsApi.getRun.mockResolvedValue(run);
    await wrap(
      <WorkflowsPage
        projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
        selection={{ tab: 'workflows', resourceId: 'wf-games', runId }} {...(toast === undefined ? {} : { toast })}
      />,
    );
    await waitFor(() => expect(mockWorkflowsApi.get).toHaveBeenCalledWith('wf-games'));
  };

  // fix(ui) — a run opened by its link is listed even when the page hides it
  // (no change): the title counts it, and the hidden ones no longer do.
  it('counts a linked run the page left out, as the list shows it', async () => {
    mockWorkflowsApi.list.mockResolvedValue([summary]);
    mockWorkflowsApi.get.mockResolvedValue(workflow);
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockImplementation((_id: string, hideNoOp?: boolean) => Promise.resolve(hideNoOp ? 0 : 1));
    mockWorkflowsApi.getRun.mockResolvedValue({ ...run, outcome: 'no_op' });
    await wrap(
      <WorkflowsPage
        projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
        selection={{ tab: 'workflows', resourceId: 'wf-games', runId: 'run-7' }}
      />,
    );
    expect(await screen.findByText('Runs (1)')).toBeInTheDocument();
    expect(screen.queryByText(/Afficher les runs sans changement/)).toBeNull();
  });

  it('deleting one run states how many Artifacts go with it', async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal('confirm', confirm);
    mockWorkflowsApi.stepArtifactCount.mockResolvedValue({ count: 3 });
    await openDetail('run-7');
    const button = await screen.findByTitle('Supprimer ce run');
    await act(async () => { fireEvent.click(button); });
    await waitFor(() => expect(confirm).toHaveBeenCalled());
    expect(mockWorkflowsApi.stepArtifactCount).toHaveBeenCalledWith('wf-games', 'run-7');
    const text = String((confirm.mock.calls[0] as unknown[])[0]);
    expect(text).toContain('fichiers de travail');
    expect(text).toContain('3 Artifacts de la bibliothèque');
    // Refused: nothing deleted.
    expect(mockWorkflowsApi.deleteRun).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it('deleting a run with no Artifact adds no sentence about Artifacts', async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal('confirm', confirm);
    mockWorkflowsApi.stepArtifactCount.mockResolvedValue({ count: 0 });
    await openDetail('run-7');
    await act(async () => { fireEvent.click(await screen.findByTitle('Supprimer ce run')); });
    await waitFor(() => expect(confirm).toHaveBeenCalled());
    const text = String((confirm.mock.calls[0] as unknown[])[0]);
    expect(text).toContain('fichiers de travail');
    expect(text).not.toMatch(/Artifact/);
    vi.unstubAllGlobals();
  });

  it('deleting every run states how many Artifacts go with them', async () => {
    const confirm = vi.fn(() => true);
    vi.stubGlobal('confirm', confirm);
    mockWorkflowsApi.stepArtifactCount.mockResolvedValue({ count: 5 });
    mockWorkflowsApi.deleteAllRuns.mockResolvedValue({ deleted: 1, kept: [], kept_branches: [] });
    await openDetail();
    await act(async () => { fireEvent.click(await screen.findByText('Tout supprimer')); });
    await waitFor(() => expect(mockWorkflowsApi.deleteAllRuns).toHaveBeenCalledWith('wf-games'));
    expect(mockWorkflowsApi.stepArtifactCount).toHaveBeenCalledWith('wf-games');
    const text = String((confirm.mock.calls[0] as unknown[])[0]);
    expect(text).toContain('5 Artifacts de la bibliothèque');
    vi.unstubAllGlobals();
  });

  // KT-1197 — what a deletion leaves in place is said, with the reason.
  it('deleting every run names the runs and branches it kept', async () => {
    vi.stubGlobal('confirm', vi.fn(() => true));
    const toast = vi.fn();
    mockWorkflowsApi.stepArtifactCount.mockResolvedValue({ count: 0 });
    mockWorkflowsApi.deleteAllRuns.mockResolvedValue({
      deleted: 3,
      kept: [{ run_id: 'run-7', reason: 'its folder /w/run-7 holds 2 uncommitted change(s)' }],
      kept_branches: ['kronn/games/run-8'],
    });
    await openDetail(undefined, toast);
    await act(async () => { fireEvent.click(await screen.findByText('Tout supprimer')); });
    await waitFor(() => expect(toast).toHaveBeenCalled());
    const [text, kind] = toast.mock.calls[0] ?? [];
    expect(text).toContain('1 run conservé');
    expect(text).toContain('/w/run-7');
    expect(text).toContain('kronn/games/run-8');
    expect(kind).toBe('info');
    vi.unstubAllGlobals();
  });

  // KT-1999 — a second click while the count is read asks nothing more and
  // deletes nothing more: one delete of runs at a time.
  it('a second click on a run delete while the count is read starts no second delete', async () => {
    const confirm = vi.fn(() => true);
    vi.stubGlobal('confirm', confirm);
    let answer: (count: { count: number }) => void = () => {};
    mockWorkflowsApi.stepArtifactCount.mockImplementation(() => new Promise(resolve => { answer = resolve; }));
    mockWorkflowsApi.deleteRun.mockResolvedValue({ deleted: 1, kept: [], kept_branches: [] });
    mockWorkflowsApi.deleteAllRuns.mockResolvedValue({ deleted: 1, kept: [], kept_branches: [] });
    await openDetail('run-7');
    const button = await screen.findByTitle('Supprimer ce run');
    await act(async () => { fireEvent.click(button); });
    await act(async () => { fireEvent.click(button); });
    await act(async () => { fireEvent.click(screen.getByText('Tout supprimer')); });
    expect(mockWorkflowsApi.stepArtifactCount).toHaveBeenCalledTimes(1);
    await act(async () => { answer({ count: 1 }); });
    await waitFor(() => expect(mockWorkflowsApi.deleteRun).toHaveBeenCalledWith('wf-games', 'run-7'));
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(mockWorkflowsApi.deleteRun).toHaveBeenCalledTimes(1);
    expect(mockWorkflowsApi.deleteAllRuns).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  // KT-1999 — a refused delete (a run already deleted elsewhere answers
  // `Run not found`) says why and reads the runs again, so a run that is gone
  // leaves the list instead of keeping a button that does nothing.
  it('a refused run delete shows its message and reads the runs again', async () => {
    vi.stubGlobal('confirm', vi.fn(() => true));
    const toast = vi.fn();
    mockWorkflowsApi.deleteRun.mockRejectedValue(new Error('Run not found'));
    await openDetail('run-7', toast);
    const button = await screen.findByTitle('Supprimer ce run');
    await waitFor(() => expect(mockWorkflowsApi.listRuns).toHaveBeenCalled());
    const reads = mockWorkflowsApi.get.mock.calls.length;
    const runReads = mockWorkflowsApi.listRuns.mock.calls.length;
    const listReads = mockWorkflowsApi.list.mock.calls.length;
    await act(async () => { fireEvent.click(button); });
    await waitFor(() => expect(toast).toHaveBeenCalledWith('Run not found', 'error'));
    await waitFor(() => expect(mockWorkflowsApi.listRuns.mock.calls.length).toBeGreaterThan(runReads));
    expect(mockWorkflowsApi.get.mock.calls.length).toBeGreaterThan(reads);
    expect(mockWorkflowsApi.list.mock.calls.length).toBeGreaterThan(listReads);
    vi.unstubAllGlobals();
  });

  it('a refused delete of every run shows its message and reads the runs again', async () => {
    vi.stubGlobal('confirm', vi.fn(() => true));
    const toast = vi.fn();
    mockWorkflowsApi.deleteAllRuns.mockRejectedValue(new Error('Run not found'));
    await openDetail(null, toast);
    const button = await screen.findByText('Tout supprimer');
    await waitFor(() => expect(mockWorkflowsApi.listRuns).toHaveBeenCalled());
    const reads = mockWorkflowsApi.get.mock.calls.length;
    const runReads = mockWorkflowsApi.listRuns.mock.calls.length;
    const listReads = mockWorkflowsApi.list.mock.calls.length;
    await act(async () => { fireEvent.click(button); });
    await waitFor(() => expect(toast).toHaveBeenCalledWith('Run not found', 'error'));
    await waitFor(() => expect(mockWorkflowsApi.listRuns.mock.calls.length).toBeGreaterThan(runReads));
    expect(mockWorkflowsApi.get.mock.calls.length).toBeGreaterThan(reads);
    expect(mockWorkflowsApi.list.mock.calls.length).toBeGreaterThan(listReads);
    vi.unstubAllGlobals();
  });

  it('deleting the workflow states its runs and the Artifacts made from them before it is confirmed', async () => {
    mockWorkflowsApi.countRuns.mockResolvedValue(4);
    mockWorkflowsApi.stepArtifactCount.mockResolvedValue({ count: 2 });
    const items = await openWorkflowMenu(workflow, summary);
    await act(async () => { fireEvent.click(items[items.length - 1]); });
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('4 runs et 2 Artifacts de la bibliothèque supprimés avec lui ; leurs discussions restent');
    expect(mockWorkflowsApi.delete).not.toHaveBeenCalled();
  });
});

// ── 0.8.11 UX — launch modal + disabled-state comprehension ─────────────────
// The exact flow that silently failed for a real user: a cloned (disabled)
// workflow's Lancer did nothing, and a variable-less workflow shows no popup.
describe('workflow launch modal + disabled-state UX (0.8.11)', () => {
  const labWorkflow = (over: Partial<Workflow> = {}): Workflow => ({
    id: 'wf-lab',
    name: 'PR Review LAB',
    project_id: null,
    trigger: { type: 'Manual' },
    steps: [
      { name: 'prnum', agent: 'ClaudeCode', prompt_template: 'PR {{pr_number}}', mode: { type: 'Normal' } } as never,
      // 2 steps → the wizard opens in ADVANCED mode (per-step editor cards);
      // a single step falls into simple mode where the tier select isn't shown.
      { name: 'reason', agent: 'ClaudeCode', prompt_template: 'Review {{steps.prnum.data.stdout}}', mode: { type: 'Normal' } } as never,
    ],
    actions: [],
    safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
    workspace_config: null,
    concurrency_limit: null,
    variables: [{
      name: 'pr_number', label: 'N° de la PR à reviewer', placeholder: '1800',
      description: null, required: true,
    }],
    enabled: true,
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
    ...over,
  } as Workflow);

  const labSummary = (over: Partial<WorkflowSummary> = {}): WorkflowSummary => ({
    id: 'wf-lab', name: 'PR Review LAB', project_id: null, project_name: null,
    trigger_type: 'manual', step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0,
    enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z', ...over,
  });

  it('follows the address when it changes under the page, and reports what it shows', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    mockWorkflowsApi.getRun.mockResolvedValue(null);
    const onSelectionChange = vi.fn();
    const props = { projects: [], installedAgentTypes: ['ClaudeCode' as const], agentAccess: fullConfig, onSelectionChange };
    const page = await wrap(
      <WorkflowsPage {...props} selection={{ tab: 'quickPrompts', resourceId: null, runId: null }} />,
    );
    // The page's first word restores what the address named.
    expect(onSelectionChange).toHaveBeenCalledWith({ tab: 'quickPrompts', resourceId: null, runId: null }, 'restore');
    expect(JSON.parse(localStorage.getItem('kronn:automationNavigation') ?? '{}')).toEqual({ tab: 'quickPrompts', resourceId: null });

    // Back, a link, a jump from another page: the address names a run.
    await act(async () => {
      page.rerender(
        <I18nProvider>
          <WorkflowsPage {...props} selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: 'run-from-page' }} />
        </I18nProvider>,
      );
    });

    await waitFor(() => expect(mockWorkflowsApi.get).toHaveBeenCalledWith('wf-lab'));
    expect(mockWorkflowsApi.getRun).toHaveBeenCalledWith('wf-lab', 'run-from-page');
    expect(automationTypeSelect()).toHaveValue('workflows');
    expect(screen.getByText('Éditer')).toBeInTheDocument();
    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith(
      { tab: 'workflows', resourceId: 'wf-lab', runId: 'run-from-page' }, 'change',
    ));

    // The reader's own choice is reported as such, with the run let go.
    await chooseAutomationType(/Quick Prompts/);
    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith(
      { tab: 'quickPrompts', resourceId: null, runId: null }, 'change',
    ));
  });

  it('gives the workflow wizard an address: opening it, reopening it from the address, closing it', async () => {
    const onSelectionChange = vi.fn();
    const props = { projects: [], installedAgentTypes: ['ClaudeCode' as const], agentAccess: fullConfig, onSelectionChange };
    const page = await wrap(<WorkflowsPage {...props} selection={{ tab: 'workflows', resourceId: null, runId: null }} />);

    chooseAutomationAction('Nouveau workflow');
    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith(
      { tab: 'workflows', resourceId: null, runId: null, editor: 'create' }, 'change',
    ));
    expect(screen.getByPlaceholderText('ex: Auto-fix 5xx errors')).toBeInTheDocument();

    // Back: the address no longer names the wizard, so it closes.
    await act(async () => {
      page.rerender(
        <I18nProvider>
          <WorkflowsPage {...props} selection={{ tab: 'workflows', resourceId: null, runId: null }} addressToken={{}} />
        </I18nProvider>,
      );
    });
    await waitFor(() => expect(screen.queryByPlaceholderText('ex: Auto-fix 5xx errors')).toBeNull());
  });

  it('opens the wizard straight from its address, and reports it unchanged', async () => {
    const onSelectionChange = vi.fn();
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} onSelectionChange={onSelectionChange}
        selection={{ tab: 'workflows', resourceId: null, runId: null, editor: 'create' }} />,
    );
    expect(screen.getByPlaceholderText('ex: Auto-fix 5xx errors')).toBeInTheDocument();
    // A reload on `/workflows/new` must not be rewritten to the bare list.
    expect(onSelectionChange).toHaveBeenCalledWith({ tab: 'workflows', resourceId: null, runId: null, editor: 'create' }, 'restore');
  });

  it('opens the wizard on a phone with the list drawer closed, from its address or the list\'s action (KT-2325)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
        selection={{ tab: 'workflows', resourceId: null, runId: null, editor: 'create' }} />,
    );
    expect(screen.getByPlaceholderText('ex: Auto-fix 5xx errors')).toBeInTheDocument();
    expect(screen.queryByRole('complementary', { name: 'Automatisation' })).toBeNull();
    cleanup();

    // The bare address opens on the list; « Nouveau workflow » from it closes the drawer.
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    expect(screen.getByRole('complementary', { name: 'Automatisation' })).toBeInTheDocument();
    chooseAutomationAction('Nouveau workflow');
    expect(screen.getByPlaceholderText('ex: Auto-fix 5xx errors')).toBeInTheDocument();
    expect(screen.queryByRole('complementary', { name: 'Automatisation' })).toBeNull();
  });

  it('opens the edit wizard on the workflow its address names, once it is loaded', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    const onSelectionChange = vi.fn();
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} onSelectionChange={onSelectionChange}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null, editor: 'edit' }} />,
    );
    await waitFor(() => expect(mockWorkflowsApi.get).toHaveBeenCalledWith('wf-lab'));
    await waitFor(() => expect(screen.getByDisplayValue(labWorkflow().name)).toBeInTheDocument());
    // Never reported as anything but the edit it was asked for.
    for (const [reported] of onSelectionChange.mock.calls) {
      expect(reported).toEqual({ tab: 'workflows', resourceId: 'wf-lab', runId: null, editor: 'edit' });
    }
  });

  it('shows the readiness warnings of the saved workflow in the editor (KT-2559)', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    mockWorkflowsApi.readiness.mockResolvedValue({
      workflow_id: 'wf-lab', workflow_name: 'Lab', enabled: true, ready: true, blockers: [],
      warnings: [{ workflow_id: 'wf-lab', workflow_name: 'Lab', steps: ['check'], kind: 'unreachable_signal', message: 'm', action: 'a' }],
      human_approval_count: 0, checked_workflow_ids: ['wf-lab'], summary: '',
    });
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null, editor: 'edit' }} />,
    );
    await waitFor(() => expect(screen.getByDisplayValue(labWorkflow().name)).toBeInTheDocument());
    expect(await screen.findByTestId('readiness-warnings')).toBeInTheDocument();
  });

  it('opens the edit wizard on the shadow settings when the address carries #shadow', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    window.history.replaceState(null, '', '#shadow');
    try {
      await wrap(
        <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
          selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null, editor: 'edit' }} />,
      );
      // KT-1710 — a step without shadows: its + Shadow by the agent picker, focused on arrival.
      const add = await screen.findByTestId('wf-wiz-shadow-rows-0-add');
      await waitFor(() => expect(add).toHaveFocus());
    } finally {
      window.history.replaceState(null, '', window.location.pathname);
    }
  });

  it('opens the wizard on the shadow settings from the workflow page entry', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null }} />,
    );
    fireEvent.click(await screen.findByTestId('wf-shadow-entry'));
    expect(await screen.findByTestId('wf-wiz-shadow-rows-0-add')).toBeInTheDocument();
  });

  describe('step shadows edited from the overview (KT-1696)', () => {
    const doubled = () => labWorkflow({
      steps: [
        {
          name: 'advise', agent: 'ClaudeCode', prompt_template: 'x', mode: { type: 'Normal' }, step_type: { type: 'Agent' },
          shadows: [{ id: 'twin', label: 'Twin', enabled: true }, { id: 'other', label: 'Other', enabled: true }],
          shadow_merge: { enabled: true, shadows: ['twin'], timeout_secs: 600 },
        } as never,
        { name: 'publish', agent: 'ClaudeCode', prompt_template: 'y', mode: { type: 'Normal' }, step_type: { type: 'Agent' } } as never,
      ],
    });

    const openOverview = async (toast = vi.fn()) => {
      mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
      mockWorkflowsApi.get.mockResolvedValue(doubled());
      mockWorkflowsApi.listRuns.mockResolvedValue([]);
      mockWorkflowsApi.countRuns.mockResolvedValue(0);
      await wrap(
        <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={toast}
          selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null }} />,
      );
      return toast;
    };

    it('shows the change first, then saves the whole step list with an explicit merge list', async () => {
      let resolveSave: (workflow: Workflow) => void = () => {};
      mockWorkflowsApi.update.mockImplementationOnce(() => new Promise<Workflow>(resolve => { resolveSave = resolve; }));
      const toast = await openOverview();
      const merge = await screen.findByTestId('wf-shadow-rows-0-other-merge');
      expect(merge).toHaveAttribute('aria-checked', 'false');

      fireEvent.click(merge);
      // Optimistic: on screen before the server answered.
      await waitFor(() => expect(screen.getByTestId('wf-shadow-rows-0-other-merge')).toHaveAttribute('aria-checked', 'true'));
      expect(mockWorkflowsApi.update).toHaveBeenCalledTimes(1);
      const [id, body] = mockWorkflowsApi.update.mock.calls[0];
      expect(id).toBe('wf-lab');
      expect(body.steps[0].shadow_merge).toEqual({ enabled: true, shadows: ['twin', 'other'], timeout_secs: 600 });
      expect(body.steps[1]).toEqual(doubled().steps[1]);

      const saved = doubled();
      saved.steps[0].shadow_merge = body.steps[0].shadow_merge;
      await act(async () => { resolveSave(saved); });
      expect(screen.getByTestId('wf-shadow-rows-0-other-merge')).toHaveAttribute('aria-checked', 'true');
      expect(toast).not.toHaveBeenCalled();
    });

    it('puts the change back and says why when the save fails', async () => {
      mockWorkflowsApi.update.mockRejectedValueOnce(new Error('Workflow locked'));
      const toast = await openOverview();
      fireEvent.click(await screen.findByTestId('wf-shadow-rows-0-other-active'));
      await waitFor(() => expect(toast).toHaveBeenCalled());
      expect(toast).toHaveBeenCalledWith(expect.stringContaining('Workflow locked'), 'error');
      await waitFor(() => expect(screen.getByTestId('wf-shadow-rows-0-other-active')).toHaveAttribute('aria-checked', 'true'));
      expect(screen.getByTestId('wf-shadow-rows-0-other')).toHaveAttribute('data-paused', 'false');
    });

    it('removes a shadow and its merge entry in one save', async () => {
      mockWorkflowsApi.update.mockResolvedValueOnce(doubled());
      await openOverview();
      fireEvent.click(await screen.findByTestId('wf-shadow-rows-0-twin-remove'));
      await waitFor(() => expect(mockWorkflowsApi.update).toHaveBeenCalledTimes(1));
      const body = mockWorkflowsApi.update.mock.calls[0][1];
      expect(body.steps[0].shadows.map((shadow: { id: string }) => shadow.id)).toEqual(['other']);
      // The last merged shadow went: the merge is off, its settings kept.
      expect(body.steps[0].shadow_merge).toEqual({ enabled: false, shadows: [], timeout_secs: 600 });
    });
  });

  it('applies the address again under a new token, even when its fields did not change', async () => {
    // Back after a click: the address goes A → B → A. The page may have moved
    // to B on its own (the click) while the B render never committed; the
    // token tells it the address was set again.
    const onSelectionChange = vi.fn();
    const props = { projects: [], onSelectionChange };
    const tokenA = {};
    const page = await wrap(<WorkflowsPage {...props} selection={{ tab: 'quickPrompts', resourceId: null, runId: null }} addressToken={tokenA} />);

    await chooseAutomationType(/Actions rapides API/);
    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith({ tab: 'quickApis', resourceId: null, runId: null }, 'change'));
    expect(automationTypeSelect()).toHaveValue('quickApis');

    await act(async () => {
      page.rerender(
        <I18nProvider>
          <WorkflowsPage {...props} selection={{ tab: 'quickPrompts', resourceId: null, runId: null }} addressToken={{}} />
        </I18nProvider>,
      );
    });

    await waitFor(() => expect(automationTypeSelect()).toHaveValue('quickPrompts'));
    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith({ tab: 'quickPrompts', resourceId: null, runId: null }, 'change'));
  });

  it('opens on the address it is given, says so once, and records it as the last visit', async () => {
    // The page ignores the saved visit: restoring it is the route's job.
    localStorage.setItem('kronn:automationNavigation', JSON.stringify({ tab: 'quickApis', resourceId: 'qa-old' }));
    const onSelectionChange = vi.fn();

    await wrap(<WorkflowsPage projects={[]} onSelectionChange={onSelectionChange}
      selection={{ tab: 'skills', resourceId: null, runId: null }} />);

    expect(onSelectionChange).toHaveBeenCalledExactlyOnceWith({ tab: 'skills', resourceId: null, runId: null }, 'restore');
    expect(JSON.parse(localStorage.getItem('kronn:automationNavigation') ?? '{}')).toEqual({ tab: 'skills', resourceId: null });
  });

  it('opens on the workflows list without an address', async () => {
    localStorage.setItem('kronn:automationNavigation', JSON.stringify({ tab: 'quickApis', resourceId: 'qa-old' }));
    const onSelectionChange = vi.fn();

    await wrap(<WorkflowsPage projects={[]} onSelectionChange={onSelectionChange} />);

    expect(onSelectionChange).toHaveBeenCalledExactlyOnceWith({ tab: 'workflows', resourceId: null, runId: null }, 'restore');
  });

  it('lets go of a resource the loaded list does not know as its own word, not the reader\'s', async () => {
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([]);
    const onSelectionChange = vi.fn();

    await wrap(<WorkflowsPage projects={[]} onSelectionChange={onSelectionChange}
      selection={{ tab: 'quickPrompts', resourceId: 'qp-gone', runId: null }} />);

    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith({ tab: 'quickPrompts', resourceId: null, runId: null }, 'restore'));
    expect(onSelectionChange.mock.calls).toEqual([
      [{ tab: 'quickPrompts', resourceId: 'qp-gone', runId: null }, 'restore'],
      [{ tab: 'quickPrompts', resourceId: null, runId: null }, 'restore'],
    ]);
  });

  // Review #227 — choosing a type from a resource's detail is the reader's
  // step, even when it lands on the list of the same type: Back must bring
  // the resource back, for every type.
  it.each([
    ['workflows', 'wf-lab', () => {
      mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
      mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
      mockWorkflowsApi.listRuns.mockResolvedValue([]);
      mockWorkflowsApi.countRuns.mockResolvedValue(0);
    }],
    ['quickPrompts', 'qp-open', () => {
      vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([{
        id: 'qp-open', name: 'Prompt ouvert', icon: '✍️', prompt_template: 'Résume',
        variables: [], agent: 'ClaudeCode', project_id: null, skill_ids: [], profile_ids: [],
        directive_ids: [], tier: 'default', description: '', pinned: false,
        created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      } satisfies QuickPrompt]);
    }],
    ['quickApis', 'qa-open', () => {
      vi.mocked(quickApisApi.list).mockResolvedValueOnce([{
        id: 'qa-open', name: 'API ouverte', icon: '🔌', description: '', project_id: null,
        api_plugin_slug: 'demo', api_config_id: 'cfg', api_endpoint_path: '/items',
        variables: [], profile_ids: [], directive_ids: [], pinned: false,
        created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      } satisfies QuickApi]);
    }],
    ['quickExecs', 'qe-open', () => {
      vi.mocked(quickExecsApi.list).mockResolvedValueOnce([{
        id: 'qe-open', name: 'Exec ouvert', icon: '⌘', description: '', project_id: null,
        command: 'git', args: ['status'], timeout_secs: 30, output_format: 'text',
        variables: [], pinned: false,
        created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      } satisfies QuickExec]);
    }],
    ['skills', 'skill-open', () => {
      vi.mocked(skillsApi.list).mockResolvedValueOnce([{
        id: 'skill-open', name: 'Skill ouvert', description: '', icon: '🧩', category: 'Domain',
        content: '# Skill\n', is_builtin: false, token_estimate: 10,
      } satisfies Skill]);
    }],
  ] as const)('reports choosing the %s type from one of its resources as the reader\'s step', async (tab, resourceId, mockList) => {
    mockList();
    const onSelectionChange = vi.fn();
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
      onSelectionChange={onSelectionChange} selection={{ tab, resourceId, runId: null }} />);
    expect(onSelectionChange).toHaveBeenCalledWith({ tab, resourceId, runId: null }, 'restore');

    const typeSelect = automationTypeSelect();
    await act(async () => { fireEvent.change(typeSelect, { target: { value: tab } }); });

    await waitFor(() => expect(onSelectionChange).toHaveBeenLastCalledWith({ tab, resourceId: null, runId: null }, 'change'));
    expect(onSelectionChange.mock.calls.filter(([, reason]) => reason === 'restore')).toHaveLength(1);
  });

  it('keeps the full focused run when the compact page already contains its id', async () => {
    mockWorkflowsApi.getRun.mockReset();
    const summary = {
      id: 'run-focused', workflow_id: 'wf-lab', status: 'Failed',
      started_at: '2026-07-24T10:00:00Z', finished_at: '2026-07-24T10:01:00Z',
      step_results: [{ step_name: 'collect', status: 'Failed', output: '', step_kind: 'CollectApiData', tokens_used: 0, duration_ms: 134 }],
      tokens_used: 0, produced_branches: [], state: {},
    };
    const cause = 'news (qa-deleted): QuickApi `qa-deleted` does not exist';
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([summary]);
    mockWorkflowsApi.countRuns.mockResolvedValue(1);
    mockWorkflowsApi.getRun.mockResolvedValue({ ...summary, step_results: [{ ...summary.step_results[0], output: cause }] });
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
      selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: 'run-focused' }} />);
    expect(await screen.findByText(cause.replace(/`/g, ''))).toBeInTheDocument();
    expect(mockWorkflowsApi.getRun).toHaveBeenCalledTimes(1);
  });

  it('Lancer sur un WF à variables ouvre la popup, bloque les requis vides, puis déclenche avec les valeurs', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockReset().mockImplementation(async (
      _id: string,
      _onStepStart: unknown,
      _onStepDone: unknown,
      onRunDone: (result: { status: string }) => void,
    ) => { onRunDone({ status: 'Success' }); });

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);

    // Click the card's Lancer (list-level trigger).
    const lancer = screen.getAllByText('Lancer')[0];
    await act(async () => { fireEvent.click(lancer); });

    // The launch modal opens with the declared variable field + required star.
    await waitFor(() => expect(screen.getByText('N° de la PR à reviewer')).toBeInTheDocument());
    const input = screen.getByPlaceholderText('1800');

    // Submit with the required field EMPTY → inline error, no trigger fired.
    const goButtons = screen.getAllByText('Lancer');
    const modalGo = goButtons[goButtons.length - 1];
    await act(async () => { fireEvent.click(modalGo); });
    expect(screen.getByText(/obligatoire/i)).toBeInTheDocument();
    expect(mockWorkflowsApi.triggerStream).not.toHaveBeenCalled();

    // Fill + submit → modal closes and the trigger fires with the value.
    fireEvent.change(input, { target: { value: '1800' } });
    await act(async () => { fireEvent.click(modalGo); });
    await waitFor(() => expect(mockWorkflowsApi.triggerStream).toHaveBeenCalled());
    const call = mockWorkflowsApi.triggerStream.mock.calls[0];
    expect(call[0]).toBe('wf-lab');
    expect(call.some((a: unknown) => !!a && typeof a === 'object' && (a as Record<string, string>)['pr_number'] === '1800')).toBe(true);
    expect(screen.queryByText('N° de la PR à reviewer')).toBeNull();
  });

  it('masks project variables and does not ask the user to provide them', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      steps: [{ name: 'run', agent: 'ClaudeCode', prompt_template: 'Run securely', mode: { type: 'Normal' } } as never],
      variables: [{
        name: 'token', label: 'API token', placeholder: '', description: null,
        required: true, source: 'project_env', source_ref: '<env.API_TOKEN>',
        allow_manual_override: false,
      }],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockResolvedValue(undefined);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });
    expect(await screen.findByLabelText('API token, valeur du projet masquée')).toHaveValue('••••••');
    expect(screen.getByText(/<env\.API_TOKEN>/)).toBeInTheDocument();
    const buttons = screen.getAllByText('Lancer');
    await act(async () => { fireEvent.click(buttons[buttons.length - 1]); });
    await waitFor(() => expect(mockWorkflowsApi.triggerStream).toHaveBeenCalled());
  });

  it('keeps an allowed project override optional and sends it only when explicitly selected', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      steps: [{ name: 'run', agent: 'ClaudeCode', prompt_template: 'Run securely', mode: { type: 'Normal' } } as never],
      variables: [{
        name: 'token', label: 'API token', placeholder: '', description: null,
        required: true, source: 'project_env', source_ref: '<env.API_TOKEN>',
        allow_manual_override: true,
      }],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockReset().mockImplementation(async (
      _id: string,
      _onStepStart: unknown,
      _onStepDone: unknown,
      onRunDone: (result: { status: string }) => void,
    ) => { onRunDone({ status: 'Success' }); });

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });
    expect(await screen.findByLabelText('API token, valeur du projet masquée')).toHaveValue('••••••');

    // The author allows an override, but the project value remains the default:
    // submitting an empty override must not turn it into a required user input.
    let modalSubmit = document.querySelector('.wf-launch-submit-btn') as HTMLButtonElement;
    await act(async () => { fireEvent.click(modalSubmit); });
    await waitFor(() => expect(mockWorkflowsApi.triggerStream).toHaveBeenCalledTimes(1));

    mockWorkflowsApi.triggerStream.mockClear();
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });
    fireEvent.click(await screen.findByText('Utiliser une autre valeur'));
    const override = screen.getByLabelText('API token, valeur de remplacement');
    fireEvent.change(override, { target: { value: 'manual-value' } });
    modalSubmit = document.querySelector('.wf-launch-submit-btn') as HTMLButtonElement;
    await act(async () => { fireEvent.click(modalSubmit); });
    await waitFor(() => expect(mockWorkflowsApi.triggerStream).toHaveBeenCalledTimes(1));
    expect(mockWorkflowsApi.triggerStream.mock.calls[0].some((argument: unknown) =>
      !!argument && typeof argument === 'object'
      && (argument as Record<string, string>)['token'] === 'manual-value')).toBe(true);
  });

  it('la popup valide le pattern déclaré AVANT de fermer (le rejet backend était invisible)', async () => {
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [{
        name: 'pr_number', label: 'N° de la PR à reviewer', placeholder: '1800',
        description: null, required: true, pattern: '\\d+',
      }],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockResolvedValue(undefined);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });
    await waitFor(() => expect(screen.getByText('N° de la PR à reviewer')).toBeInTheDocument());

    // A value violating the pattern → inline error, modal stays open, no trigger.
    fireEvent.change(screen.getByPlaceholderText('1800'), { target: { value: 'PR-1800' } });
    const goButtons = screen.getAllByText('Lancer');
    const modalGo = goButtons[goButtons.length - 1];
    await act(async () => { fireEvent.click(modalGo); });
    expect(screen.getByText(/format attendu/i)).toBeInTheDocument();
    expect(mockWorkflowsApi.triggerStream).not.toHaveBeenCalled();

    // Conforming value → fires.
    fireEvent.change(screen.getByPlaceholderText('1800'), { target: { value: '1800' } });
    await act(async () => { fireEvent.click(modalGo); });
    await waitFor(() => expect(mockWorkflowsApi.triggerStream).toHaveBeenCalled());
  });

  it("un échec du trigger côté carte remonte un toast d'erreur (plus de clic silencieux)", async () => {
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    // No variables (declared OR auto-detectable) → Lancer fires directly, no modal.
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [],
      steps: [
        { name: 'prnum', agent: 'ClaudeCode', prompt_template: 'Review the PR', mode: { type: 'Normal' } } as never,
        { name: 'reason', agent: 'ClaudeCode', prompt_template: 'Deep review {{steps.prnum.data.stdout}}', mode: { type: 'Normal' } } as never,
      ],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    // triggerStream invokes its onError callback (SSE `error` event, e.g.
    // concurrency limit) — the 4th positional arg of triggerStream.
    mockWorkflowsApi.triggerStream.mockImplementation(
      async (_id: string, _s: unknown, _d: unknown, _done: unknown, onError: (e: string) => void) => {
        onError('Concurrency limit reached (2/2)');
      },
    );
    const toast = vi.fn();

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={toast} />);
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });

    await waitFor(() => expect(toast).toHaveBeenCalled());
    const [msg, kind] = toast.mock.calls[0];
    expect(String(msg)).toMatch(/Concurrency limit/);
    expect(kind).toBe('error');
  });

  it('KT-1657 — the launch toast carries the blocking run, its state, its wake time and the actions, whole', async () => {
    const refusal = 'Concurrency limit reached (1/1). Blocked by: run 5d917cf0 (child of run f50d2fe6) of "PR Review v3.4" is WaitingQuota: paused on a provider quota, resumes automatically at 2026-11-11 02:02 UTC. Actions: resume it now (POST /api/workflow-runs/f50d2fe6-bbbb/resume), open the run, cancel it, or switch the agent of its waiting step (POST /api/workflow-runs/5d917cf0-aaaa/quota-agent).';
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [],
      steps: [
        { name: 'prnum', agent: 'ClaudeCode', prompt_template: 'Review the PR', mode: { type: 'Normal' } } as never,
      ],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockImplementation(
      async (_id: string, _s: unknown, _d: unknown, _done: unknown, onError: (e: string) => void) => {
        onError(refusal);
      },
    );
    const toast = vi.fn();

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={toast} />);
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });

    await waitFor(() => expect(toast).toHaveBeenCalled());
    const [msg, kind] = toast.mock.calls[0];
    expect(kind).toBe('error');
    expect(String(msg)).toBe(`Échec du lancement : ${refusal}`);
    for (const part of ['run 5d917cf0', 'PR Review v3.4', 'WaitingQuota', '2026-11-11 02:02 UTC', 'resume it now', 'open the run', 'cancel it', 'switch the agent']) {
      expect(String(msg)).toContain(part);
    }
  });

  // KT-2323 — refused before its run existed: the toast names the step and the agent, links to the
  // agents, and no « Run terminé — Échec » stands for a run that never was.
  it('a launch refused for its agents names the step, links to the agents and shows no failed run', async () => {
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [],
      steps: [
        { name: 'step-1', agent: 'Codex', prompt_template: 'Review the PR', mode: { type: 'Normal' } } as never,
      ],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockImplementation(
      async (_id: string, _s: unknown, _d: unknown, _done: unknown, onError: (e: string) => void) => {
        onError('agents_unavailable:[{"step":"step-1","position":1,"agent":"Codex","reviewer":false}]');
      },
    );
    const toast = vi.fn();
    const onNavigateSettingsAnchor = vi.fn();

    await wrap(
      <WorkflowsPage
        projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={toast}
        agentStates={[{ agent_type: 'Codex', installed: false, runtime_available: false, enabled: true }]}
        onNavigateSettingsAnchor={onNavigateSettingsAnchor}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null }}
      />,
    );
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });

    await waitFor(() => expect(toast).toHaveBeenCalled());
    const [msg, kind, options] = toast.mock.calls[0];
    expect(kind).toBe('error');
    expect(msg).toBe('Workflow non lancé, aucun run n’a été créé. Étape 1 : Codex n’est pas installé sur cette machine.');
    options.action.onSelect(() => {});
    expect(onNavigateSettingsAnchor).toHaveBeenCalledWith('settings-agent-config');
    expect(screen.queryByText(/Run terminé/)).toBeNull();
  });

  // KT-2386 (round 4) — the connection broke, not the run: no « Échec », and the run list reloads.
  it.each([
    ['with its run id, says Kronn keeps running it', 'run-1', 'stream.runLost', 'info'],
    ['before its run id, says the start was not confirmed', null, 'stream.launchLost', 'error'],
  ] as const)('a launch whose connection is lost %s, never that it failed', async (_case, runId, key, kind) => {
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [],
      steps: [{ name: 'step-1', agent: 'ClaudeCode', prompt_template: 'Review the PR', mode: { type: 'Normal' } } as never],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.getRun.mockResolvedValue(null);
    mockWorkflowsApi.triggerStream.mockImplementation(async (
      _id: string, _s: unknown, _d: unknown, _done: unknown,
      onError: (e: string, refusal?: unknown, lost?: { runId: string | null }) => void,
      _signal: unknown, _variables: unknown, _progress: unknown, onRunStart: (runId: string) => void,
    ) => {
      if (runId) onRunStart(runId);
      onError(fr[key], undefined, { runId });
    });
    const toast = vi.fn();

    await wrap(
      <WorkflowsPage
        projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={toast}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null }}
      />,
    );
    const runListReads = mockWorkflowsApi.listRuns.mock.calls.length;
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });

    await waitFor(() => expect(toast).toHaveBeenCalled());
    expect(toast.mock.calls[0].slice(0, 2)).toEqual([fr[key], kind]);
    expect(screen.queryByText(/Run terminé/)).toBeNull();
    await waitFor(() => expect(mockWorkflowsApi.listRuns.mock.calls.length).toBeGreaterThan(runListReads));
  });

  // Round 6 — a lost launch opens its run by id: a no-op run the list folds is shown all the same.
  it('a lost launch shows its run even when the list folds it as a no-op', async () => {
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [],
      steps: [{ name: 'step-1', agent: 'ClaudeCode', prompt_template: 'Review the PR', mode: { type: 'Normal' } } as never],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockImplementation((_id: string, hideNoOp?: boolean) => Promise.resolve(hideNoOp ? 0 : 1));
    mockWorkflowsApi.getRun.mockResolvedValue({
      id: 'run-1', workflow_id: 'wf-lab', status: 'Success', outcome: 'no_op', trigger_context: null, step_results: [],
      tokens_used: 0, shadow_tokens_used: 0, workspace_path: null, started_at: '2026-12-01T10:00:00Z',
      finished_at: '2026-12-01T10:01:00Z', run_type: 'linear', produced_branches: [],
    });
    mockWorkflowsApi.triggerStream.mockImplementation(async (
      _id: string, _s: unknown, _d: unknown, _done: unknown,
      onError: (e: string, refusal?: unknown, lost?: { runId: string | null }) => void,
      _signal: unknown, _variables: unknown, _progress: unknown, onRunStart: (runId: string) => void,
    ) => {
      onRunStart('run-1');
      onError(fr['stream.runLost'], undefined, { runId: 'run-1' });
    });

    await wrap(
      <WorkflowsPage
        projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={vi.fn()}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null }}
      />,
    );
    expect(await screen.findByText('Runs (0)')).toBeInTheDocument();
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });

    await waitFor(() => expect(mockWorkflowsApi.getRun).toHaveBeenCalledWith('wf-lab', 'run-1'));
    expect(await screen.findByText('Runs (1)')).toBeInTheDocument();
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
  });

  // Round 5 — the server closes a stream its runner ended silently with the run's saved state:
  // a failure says why, a cancellation says so, neither says Kronn keeps running it.
  it.each([
    ['a failure shows its reason', 'error'],
    ['a cancellation says the run was cancelled', 'cancelled'],
  ] as const)('a launch the server closes with the saved run: %s', async (_case, ending) => {
    mockWorkflowsApi.triggerStream.mockClear();
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow({
      variables: [],
      steps: [{ name: 'step-1', agent: 'ClaudeCode', prompt_template: 'Review the PR', mode: { type: 'Normal' } } as never],
    } as Partial<Workflow>));
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.triggerStream.mockImplementation(async (
      _id: string, _s: unknown, _d: unknown,
      onRunDone: (data: { status: string }) => void,
      onError: (e: string) => void,
      _signal: unknown, _variables: unknown, _progress: unknown, onRunStart: (runId: string) => void,
    ) => {
      onRunStart('run-1');
      if (ending === 'error') onError('Workflow run aborted: the pin was refused');
      else onRunDone({ status: 'Cancelled' });
    });
    const toast = vi.fn();

    await wrap(
      <WorkflowsPage
        projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} toast={toast}
        selection={{ tab: 'workflows', resourceId: 'wf-lab', runId: null }}
      />,
    );
    await act(async () => { fireEvent.click(screen.getAllByText('Lancer')[0]); });

    if (ending === 'error') {
      await waitFor(() => expect(toast).toHaveBeenCalled());
      expect(toast.mock.calls[0].slice(0, 2)).toEqual(['Le run s’est arrêté sur une erreur : the pin was refused', 'error']);
    } else {
      expect(await screen.findByText(/Run terminé — Annulé/)).toBeInTheDocument();
      expect(toast).not.toHaveBeenCalled();
    }
    expect(screen.queryByText(fr['stream.runLost'])).toBeNull();
  });

  it('carte désactivée : Lancer est inerte MAIS porte le tooltip explicatif', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary({ enabled: false })]);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);

    const lancer = screen.getAllByText('Lancer')[0].closest('button');
    expect(lancer).toBeDisabled();
    expect(lancer?.getAttribute('title')).toMatch(/désactivé/i);
  });

  it('charge 10 runs au départ puis respecte le choix 50', async () => {
    const run = (id: string) => ({
      id,
      workflow_id: 'wf-lab',
      status: 'Success',
      trigger_context: null,
      step_results: [],
      tokens_used: 0,
      workspace_path: null,
      started_at: `2026-07-24T10:${id.padStart(2, '0')}:00Z`,
      finished_at: `2026-07-24T10:${id.padStart(2, '0')}:30Z`,
      run_type: 'linear',
      batch_total: 0,
      batch_completed: 0,
      batch_failed: 0,
      batch_name: null,
      parent_run_id: null,
      state: {},
      produced_branches: [],
    });
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockReset();
    mockWorkflowsApi.countRuns.mockReset();
    mockWorkflowsApi.countRuns.mockResolvedValue(60);
    mockWorkflowsApi.listRuns
      .mockResolvedValueOnce(Array.from({ length: 10 }, (_, index) => run(String(index))))
      .mockResolvedValueOnce(Array.from({ length: 50 }, (_, index) => run(String(index + 10))));

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir PR Review LAB' })); });
    await waitFor(() => expect(screen.getByText('Runs (60)')).toBeInTheDocument());
    expect(mockWorkflowsApi.listRuns).toHaveBeenNthCalledWith(1, 'wf-lab', 10, 0, true, true);

    fireEvent.change(screen.getByLabelText(/Nombre d’exécutions à charger/i), {
      target: { value: '50' },
    });
    await act(async () => { fireEvent.click(screen.getByText('Afficher')); });
    await waitFor(() => {
      expect(mockWorkflowsApi.listRuns).toHaveBeenNthCalledWith(2, 'wf-lab', 50, 10, true, true);
    });
  });

  it('masque les runs sans changement puis les affiche à la demande (KT-1100)', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockReset();
    mockWorkflowsApi.countRuns.mockReset();
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    // Visible runs, then every run: 1 440 runs without changes are hidden.
    mockWorkflowsApi.countRuns.mockImplementation((_id: string, hideNoOp?: boolean) =>
      Promise.resolve(hideNoOp ? 0 : 1440));

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir PR Review LAB' })); });
    const show = await screen.findByRole('button', { name: 'Afficher les runs sans changement (1440)' });
    expect(mockWorkflowsApi.listRuns).toHaveBeenLastCalledWith('wf-lab', 10, 0, true, true);

    await act(async () => { fireEvent.click(show); });
    await waitFor(() => expect(mockWorkflowsApi.listRuns).toHaveBeenLastCalledWith('wf-lab', 10, 0, true, false));
    expect(screen.getByRole('button', { name: 'Masquer les runs sans changement' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('conserve le scroll de la liste et remonte le détail lors de la sélection', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);

    const listPane = document.querySelector<HTMLElement>('.collection-shell-sections')!;
    listPane.scrollTop = 700;

    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir PR Review LAB' })); });

    expect(listPane.scrollTop).toBe(700);
    const detailPane = screen.getByTestId('workflow-detail-pane');
    expect(detailPane.scrollTop).toBe(0);
  });

  it("change l'agent et le mode IA d'un step en une seule sélection", async () => {
    const agentSettings = {
      model: 'claude-opus',
      tier: 'reasoning',
      reasoning_effort: 'high',
      max_tokens: 12345,
      connection_id: 'previous-target',
    } as const;
    const workflow = labWorkflow({
      steps: [
        {
          name: 'prnum',
          step_type: { type: 'Agent' },
          agent: 'ClaudeCode',
          agent_settings: agentSettings,
          prompt_template: 'PR {{pr_number}}',
          mode: { type: 'Normal' },
        } as never,
        {
          name: 'reason',
          step_type: { type: 'Agent' },
          agent: 'ClaudeCode',
          prompt_template: 'Review {{steps.prnum.data.stdout}}',
          mode: { type: 'Normal' },
        } as never,
      ],
    });
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(workflow);
    mockWorkflowsApi.listRuns.mockResolvedValue([]);
    mockWorkflowsApi.countRuns.mockResolvedValue(0);
    mockWorkflowsApi.update.mockReset().mockResolvedValue({
      ...workflow,
      steps: workflow.steps.map((step, index) =>
        index === 0 ? { ...step, agent: 'Codex' } : step
      ),
    });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />
    );
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir PR Review LAB' })); });
    await waitFor(() => expect(screen.getByText('Éditer')).toBeInTheDocument());

    // The selected Agent step deliberately exposes the same switcher in the
    // compact pipeline and in its preview card. Exercise the preview control
    // explicitly so this regression test keeps asserting the inline editor
    // surface instead of depending on a globally unique accessible name.
    const previewPanel = screen.getByRole('tabpanel', { name: 'Aperçu' });
    fireEvent.click(within(previewPanel).getByLabelText(/Changer l'agent ou le mode IA de l'étape « prnum »/i));
    await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · Avancé' })); });

    await waitFor(() => expect(mockWorkflowsApi.update).toHaveBeenCalledTimes(1));
    const [, request] = mockWorkflowsApi.update.mock.calls[0];
    expect(request.steps[0]).toMatchObject({
      agent: 'Codex',
      agent_settings: {
        ...agentSettings,
        model: null,
        reasoning_effort: null,
        connection_id: null,
        tier: 'reasoning',
      },
    });
    expect(request.steps[1].agent).toBe('ClaudeCode');
  });

  it('wizard : chaque step Agent expose le sélecteur agent × mode IA et applique le changement', async () => {
    mockWorkflowsApi.list.mockResolvedValue([labSummary()]);
    mockWorkflowsApi.get.mockResolvedValue(labWorkflow());
    mockWorkflowsApi.listRuns.mockResolvedValue([]);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ouvrir PR Review LAB' })); });
    await waitFor(() => expect(screen.getByText('Éditer')).toBeDefined());
    await act(async () => { fireEvent.click(screen.getByText('Éditer')); });

    // Navigate to the Steps stage — adaptive: click "Suivant" until the step
    // editor (name input 'prnum') is visible (a declared-variables workflow can
    // add a stage vs the plain flow).
    for (let i = 0; i < 5 && !screen.queryByDisplayValue('prnum'); i++) {
      const next = screen.queryAllByText('Suivant');
      if (!next.length) break;
      await act(async () => { fireEvent.click(next[next.length - 1]); });
    }
    await waitFor(() => expect(screen.getByDisplayValue('prnum')).toBeInTheDocument());

    const agentTierPicker = screen.getAllByRole('button', { name: /^Agent et mode IA( — |$)/ })[0];
    expect(agentTierPicker).toHaveTextContent('🎯');
    fireEvent.click(agentTierPicker);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Claude Code · Avancé' }));
    expect(agentTierPicker).toHaveTextContent('🧠');
  });

  it('uses the workflow card hierarchy for Quick Prompts', async () => {
    const qp: QuickPrompt = {
      id: 'qp-release-notes',
      pinned: false,
      name: 'Release notes',
      icon: '✍️',
      description: 'Prépare des notes de version claires et actionnables.',
      prompt_template: 'Résume {{changes}}',
      variables: [{
        name: 'changes',
        label: 'Changements',
        placeholder: 'feat: ...',
        description: null,
        required: true,
        source: 'user_input',
        source_ref: null,
        allow_manual_override: false,
      }],
      agent: 'Codex',
      project_id: null,
      skill_ids: [],
      profile_ids: [],
      directive_ids: [],
      tier: 'default',
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    };
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([qp]);

    const { container } = await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['Codex']}
        agentAccess={fullConfig}
      />
    );
    await chooseAutomationType(/Quick Prompts \(1\)/);

    const card = container.querySelector('[data-qp-id="qp-release-notes"]');
    expect(card).toHaveAttribute('data-kind', 'prompt');
    expect(card?.querySelector('.qp-card-identity')).toHaveTextContent('Release notes');
    expect(card?.querySelector('.qp-card-desc')).toHaveTextContent('Prépare des notes de version');
    expect(card?.querySelector('.qp-card-meta')).toHaveTextContent('1 variable');
    expect(card?.querySelector('.qp-card-tools')).toBeInTheDocument();
    expect(card?.querySelector('.qp-card-primary-actions')).toHaveTextContent('Lancer');
    expect(screen.getByLabelText('Éditer Release notes')).toBeInTheDocument();
  });

  it('filters Quick Prompts by agent without changing the selected sort', async () => {
    const qp = (id: string, name: string, agent: QuickPrompt['agent']): QuickPrompt => ({
      id,
      pinned: false,
      name,
      icon: '✨',
      description: '',
      prompt_template: name,
      variables: [],
      agent,
      project_id: null,
      skill_ids: [],
      profile_ids: [],
      directive_ids: [],
      tier: 'default',
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    });
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([
      qp('qp-codex', 'Codex prompt', 'Codex'),
      qp('qp-claude', 'Claude prompt', 'ClaudeCode'),
    ]);

    const { container } = await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />
    );
    await chooseAutomationType(/Quick Prompts \(2\)/);

    fireEvent.change(screen.getByLabelText('Filtrer les Quick Prompts par agent'), {
      target: { value: 'Codex' },
    });
    expect(container.querySelector('[data-qp-id="qp-codex"]')).toBeInTheDocument();
    expect(container.querySelector('[data-qp-id="qp-claude"]')).not.toBeInTheDocument();
    expect(screen.getByLabelText('Trier les Quick Prompts')).toHaveValue('name');
  });

  it('changes a Quick Prompt agent and AI mode together from its card', async () => {
    const qp: QuickPrompt = {
      id: 'qp-agent-tier',
      pinned: false,
      name: 'Review release',
      icon: '🔎',
      description: '',
      prompt_template: 'Review',
      variables: [],
      agent: 'ClaudeCode',
      project_id: null,
      skill_ids: [],
      profile_ids: [],
      directive_ids: [],
      tier: 'default',
      connection_id: 'previous-target',
      agent_settings: { model: 'opus', tier: 'default', reasoning_effort: 'xhigh', max_tokens: 12345, connection_id: 'previous-target' },
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    };
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([qp]);
    vi.mocked(quickPromptsApi.update).mockReset().mockResolvedValue(qp);

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />,
    );
    await chooseAutomationType(/Quick Prompts \(1\)/);

    const trigger = screen.getByRole('button', {
      name: /Changer l'agent ou le mode IA du QP « Review release »/,
    });
    expect(trigger).toHaveTextContent('🎯');
    // The saved per-QP override wins over the tier mapping until a new choice clears it.
    expect(trigger).toHaveAttribute('title', expect.stringContaining('opus'));
    fireEvent.click(trigger);
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · Avancé' }));
    });

    await waitFor(() => expect(quickPromptsApi.update).toHaveBeenCalledWith(
      'qp-agent-tier',
      expect.objectContaining({
        agent: 'Codex',
        tier: 'reasoning',
        connection_id: null,
        agent_settings: expect.objectContaining({ model: null, tier: 'reasoning', reasoning_effort: null, max_tokens: 12345, connection_id: null }),
      }),
    ));
  });

  it('lists the secrets an export masked before the import is confirmed', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({
      kind: 'kronn.quick_api',
      version: 1,
      quick_api: { name: 'Masked QA', variables: [] },
      redacted_fields: [
        { kind: 'quick_api', resource_id: 'qa-1', name: 'Masked QA', field: 'api_headers.Authorization' },
      ],
    });
    const file = new File([content], 'masked.kronn-qa.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [file] } });
    });
    const note = await screen.findByTestId('import-redacted-fields');
    expect(note).toHaveTextContent('Secrets retirés de ce fichier');
    // KT-2329 — a readable name, the raw path kept as a tooltip.
    expect(note).toHaveTextContent('Action rapide API « Masked QA » : En-tête Authorization');
    expect(note).not.toHaveTextContent('api_headers');
    expect(within(note).getByTitle('api_headers.Authorization')).toBeInTheDocument();
    expect(quickApisApi.importQa).not.toHaveBeenCalled();
  });

  it('KT-2329 — names a masked webhook URL by its step, not by its path', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({
      kind: 'kronn.workflow',
      version: 4,
      workflow: { name: 'Daily', steps: [{ name: 'Notify' }] },
      redacted_fields: [
        { kind: 'workflow_step', resource_id: 'wf-1', name: 'Daily › Notify', field: 'notify_config.url' },
        { kind: 'workflow_step', resource_id: 'wf-1', name: 'Daily › Notify', field: 'custom.unknown' },
      ],
    });
    const file = new File([content], 'daily.kronn-workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [file] } });
    });
    const items = within(await screen.findByTestId('import-redacted-fields')).getAllByRole('listitem');
    expect(items[0]).toHaveTextContent('Étape « Daily › Notify » : URL de notification');
    expect(items[0]).toHaveAttribute('title', 'notify_config.url');
    expect(items[1]).toHaveTextContent('Étape « Daily › Notify » : custom.unknown');
  });

  it('offers AI-assisted creation and global JSON import from the Quick APIs tab', async () => {
    const onNavigateDiscussion = vi.fn();
    vi.mocked(discussionsApi.create).mockResolvedValueOnce({ id: 'disc-qa-architect' } as never);
    vi.mocked(quickApisApi.importQa).mockImplementationOnce(async (_payload, onNotes) => {
      onNotes?.([{
        reason: 'missing', kind: 'plugin_connection', owner_kind: 'quick_api', owner_id: 'qa-imported', owner: 'Imported QA',
        step: null, part: null, shadow_id: null, connection_id: 'mcp-github/test', connection_label: null, plugin_name: 'GitHub',
        agent: null, expected_agent: null, decision_model: null, message: 'English sentence',
      }]);
      return { id: 'qa-imported' } as never;
    });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode']}
        agentAccess={fullConfig}
        onNavigateDiscussion={onNavigateDiscussion}
      />
    );
    await chooseAutomationType(/Actions rapides API \(0\)/);

    const actionDialog = openAutomationActions();
    expect(within(actionDialog).getByRole('button', { name: 'Importer' })).toHaveAttribute(
      'title',
      expect.stringContaining('Le type est détecté automatiquement'),
    );
    await act(async () => {
      fireEvent.click(within(actionDialog).getByRole('button', { name: /Créer avec l'IA/ }));
    });

    await waitFor(() => expect(discussionsApi.create).toHaveBeenCalledWith(
      expect.objectContaining({
        title: 'Architecte d’action rapide API',
        initial_prompt: expect.stringContaining('qa_create_draft'),
        skill_ids: [],
        tier: 'reasoning',
      }),
    ));
    expect(onNavigateDiscussion).toHaveBeenCalledWith('disc-qa-architect');

    chooseAutomationAction('Importer');
    const globalModalTitle = screen.getByRole('heading', { name: 'Importer dans Automatisation' });
    const modal = globalModalTitle.closest('[role="dialog"]');
    expect(modal).not.toBeNull();
    expect(globalModalTitle).toBeInTheDocument();
    expect(screen.getByText(/\.zip/)).toBeInTheDocument();

    const content = JSON.stringify({
      kind: 'kronn.quick_api',
      version: 1,
      quick_api: {
        name: 'Imported QA',
        variables: [{ name: 'ticket' }],
      },
    });
    const file = new File([content], 'imported.kronn-qa.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    const fileInput = document.querySelector<HTMLInputElement>('input[type="file"]');
    expect(fileInput).not.toBeNull();
    await act(async () => {
      fireEvent.change(fileInput!, { target: { files: [file] } });
    });
    await waitFor(() => expect(screen.getByText('Imported QA')).toBeInTheDocument());
    expect(screen.getByRole('heading', { name: 'Importer une action rapide API' })).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(within(modal as HTMLElement).getByRole('button', { name: 'Importer' }));
    });
    await waitFor(() => expect(quickApisApi.importQa).toHaveBeenCalledWith({
      content,
      project_id: null,
    }, expect.any(Function)));
    expect(await screen.findByTestId('import-connection-followups')).toHaveTextContent('mcp-github/test');
  });

  it('keeps the global importer available while an Automation resource is selected', async () => {
    const qp: QuickPrompt = {
      id: 'qp-selected', name: 'Selected prompt', icon: '🧪', description: '',
      pinned: false,
      prompt_template: 'Test', variables: [], agent: 'ClaudeCode', project_id: null,
      skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', agent_settings: null,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    };
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([qp]);

    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />);
    await chooseAutomationType(/Quick Prompts \(1\)/);
    fireEvent.click(screen.getByRole('button', { name: 'Ouvrir Selected prompt' }));

    const actionDialog = openAutomationActions();
    expect(within(actionDialog).getByRole('button', { name: 'Importer' })).toBeInTheDocument();
  });

  it('routes Quick Prompt and Quick Exec files through their existing import APIs', async () => {
    const toast = vi.fn();
    const raw = 'Name must be 1-200 characters';
    const refused = new ApiRequestError(raw, 'quick_name_invalid', {
      success: false, error: raw, error_code: 'quick_name_invalid', error_params: { max: '200' },
    });
    vi.mocked(quickPromptsApi.importQp).mockRejectedValueOnce(refused).mockResolvedValueOnce({ id: 'qp-imported' } as never);
    vi.mocked(quickExecsApi.import).mockResolvedValueOnce({ id: 'qe-imported' } as never);
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} toast={toast} />,
    );

    const importFile = async (content: string, filename: string, expectedTitle: string) => {
      chooseAutomationAction('Importer');
      const file = new File([content], filename, { type: 'application/json' });
      Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
      await act(async () => {
        fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
          target: { files: [file] },
        });
      });
      const modal = screen.getByRole('heading', { name: expectedTitle }).closest('[role="dialog"]');
      await act(async () => {
        fireEvent.click(within(modal as HTMLElement).getByRole('button', { name: 'Importer' }));
      });
    };

    const qpContent = JSON.stringify({
      kind: 'kronn.quick_prompt', quick_prompt: { name: 'Imported prompt', variables: [] },
    });
    await importFile(qpContent, 'prompt.json', 'Importer un Quick Prompt');
    expect(toast).toHaveBeenCalledWith(fr['refusal.quickNameInvalid'].replace('{0}', '200'), 'error');
    const modal = screen.getByRole('heading', { name: 'Importer un Quick Prompt' }).closest('[role="dialog"]');
    await act(async () => {
      fireEvent.click(within(modal as HTMLElement).getByRole('button', { name: 'Importer' }));
    });
    expect(quickPromptsApi.importQp).toHaveBeenCalledTimes(2);
    await waitFor(() => expect(quickPromptsApi.importQp).toHaveBeenCalledWith({
      content: qpContent,
      project_id: null,
    }, expect.any(Function)));

    const qeContent = JSON.stringify({
      kind: 'kronn.quick_exec', quick_exec: { name: 'Imported exec', variables: [] },
    });
    await importFile(qeContent, 'exec.json', 'Importer une action rapide CLI');
    await waitFor(() => expect(quickExecsApi.import).toHaveBeenCalledWith({
      content: qeContent,
      project_id: null,
    }));
  });

  // KT-2329 — a Quick Prompt file named as an existing one: the drawer warns, as for a workflow,
  // and the import creates it under the free name it offers, never a silent duplicate.
  it('warns of a Quick Prompt name already taken and imports under the free name it offers', async () => {
    const existing: QuickPrompt = {
      id: 'qp-existing', name: 'Digest', icon: '🧪', description: '', pinned: false,
      prompt_template: 'Test', variables: [], agent: 'ClaudeCode', project_id: null,
      skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', agent_settings: null,
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    };
    // Once: the tests after this one read their own lists.
    vi.mocked(quickPromptsApi.list).mockResolvedValueOnce([existing]);
    vi.mocked(quickPromptsApi.importQp).mockResolvedValueOnce({ id: 'qp-imported' } as never);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />);
    chooseAutomationAction('Importer');
    const content = JSON.stringify({
      kind: 'kronn.quick_prompt', version: 1, quick_prompt: { name: 'Digest', prompt_template: 'Résume {{x}}', variables: [] },
    });
    const file = new File([content], 'digest.kronn-qp.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [file] } });
    });
    const modal = screen.getByRole('heading', { name: 'Importer un Quick Prompt' }).closest('[role="dialog"]') as HTMLElement;
    const note = within(modal).getByTestId('import-name-taken');
    expect(note).toHaveTextContent('Un Quick Prompt porte déjà ce nom : il sera importé sous le nom ci-dessous.');
    const name = within(note).getByRole('textbox', { name: 'Nom du Quick Prompt importé' });
    expect(name).toHaveValue('Digest (2)');
    fireEvent.change(name, { target: { value: 'Digest — équipe' } });
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Importer' }));
    });
    await waitFor(() => expect(quickPromptsApi.importQp).toHaveBeenCalledTimes(1));
    const sent = JSON.parse(vi.mocked(quickPromptsApi.importQp).mock.calls[0][0].content);
    expect(sent).toEqual({
      kind: 'kronn.quick_prompt', version: 1, quick_prompt: { name: 'Digest — équipe', prompt_template: 'Résume {{x}}', variables: [] },
    });
  });

  // KT-2329 (review) — the name typed in place of a taken one is checked too, for each kind,
  // and an action rapide API or CLI is imported under the free name the user chose.
  const stamp = { created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z' };
  it.each([
    {
      kind: 'Quick Prompt', title: 'Importer un Quick Prompt', field: 'quick_prompt', label: 'Nom du Quick Prompt importé',
      seed: () => vi.mocked(quickPromptsApi.list).mockResolvedValueOnce(['Digest', 'Digest — équipe'].map((name, i) => ({
        id: `qp-${i}`, name, icon: '🧪', description: '', pinned: false, prompt_template: 'x', variables: [], agent: 'ClaudeCode',
        project_id: null, skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', agent_settings: null, ...stamp,
      }) as QuickPrompt)),
      importer: () => vi.mocked(quickPromptsApi.importQp),
    },
    {
      kind: 'action rapide API', title: 'Importer une action rapide API', field: 'quick_api', label: 'Nom de l’action rapide API importée',
      seed: () => vi.mocked(quickApisApi.list).mockResolvedValueOnce(['Digest', 'Digest — équipe'].map((name, i) => ({
        id: `qa-${i}`, name, icon: '🔌', description: '', project_id: null, api_plugin_slug: 'demo', api_config_id: 'cfg',
        api_endpoint_path: '/items', variables: [], profile_ids: [], directive_ids: [], pinned: false, ...stamp,
      }) as QuickApi)),
      importer: () => vi.mocked(quickApisApi.importQa),
    },
    {
      kind: 'action rapide CLI', title: 'Importer une action rapide CLI', field: 'quick_exec', label: 'Nom de l’action rapide CLI importée',
      seed: () => vi.mocked(quickExecsApi.list).mockResolvedValueOnce(['Digest', 'Digest — équipe'].map((name, i) => ({
        id: `qe-${i}`, name, icon: '⌘', description: '', pinned: false, project_id: null, command: 'aws', args: [],
        timeout_secs: 30, output_format: 'json', variables: [], ...stamp,
      }) as QuickExec)),
      importer: () => vi.mocked(quickExecsApi.import),
    },
  ])('refuses a typed $kind name that is taken too, then imports under a free one', async ({ title, field, label, seed, importer }) => {
    seed();
    importer().mockResolvedValueOnce({ id: 'imported' } as never);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />);
    chooseAutomationAction('Importer');
    const content = JSON.stringify({ kind: `kronn.${field}`, version: 1, [field]: { name: 'Digest', variables: [] } });
    const file = new File([content], 'digest.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [file] } });
    });
    const modal = screen.getByRole('heading', { name: title }).closest('[role="dialog"]') as HTMLElement;
    const note = within(modal).getByTestId('import-name-taken');
    const name = within(note).getByRole('textbox', { name: label });
    expect(name).toHaveValue('Digest (2)');
    expect(within(note).queryByTestId('import-name-still-taken')).toBeNull();
    for (const taken of ['Digest', ' Digest — équipe ']) {
      fireEvent.change(name, { target: { value: taken } });
      expect(within(note).getByTestId('import-name-still-taken')).toHaveTextContent('Ce nom est pris aussi : choisissez-en un autre.');
      expect(name).toHaveAttribute('aria-invalid', 'true');
      const confirm = within(modal).getByRole('button', { name: 'Importer' });
      expect(confirm).toBeDisabled();
      await act(async () => { fireEvent.click(confirm); });
      expect(importer()).not.toHaveBeenCalled();
    }
    fireEvent.change(name, { target: { value: 'Digest — nuit' } });
    expect(within(note).queryByTestId('import-name-still-taken')).toBeNull();
    await act(async () => { fireEvent.click(within(modal).getByRole('button', { name: 'Importer' })); });
    await waitFor(() => expect(importer()).toHaveBeenCalledTimes(1));
    expect(JSON.parse(importer().mock.calls[0][0].content)[field]).toEqual({ name: 'Digest — nuit', variables: [] });
  });

  it('shows explicit errors for invalid and ambiguous Automation exports', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />,
    );
    chooseAutomationAction('Importer');
    const input = document.querySelector<HTMLInputElement>('input[type="file"]')!;

    const invalidContent = JSON.stringify({ kind: 'kronn.unknown', item: {} });
    const invalidFile = new File([invalidContent], 'invalid.json', { type: 'application/json' });
    Object.defineProperty(invalidFile, 'text', { value: vi.fn().mockResolvedValue(invalidContent) });
    await act(async () => {
      fireEvent.change(input, { target: { files: [invalidFile] } });
    });
    expect(await screen.findByText(/Export Kronn non pris en charge/)).toBeInTheDocument();

    const ambiguousContent = JSON.stringify({
      kind: 'kronn.workflow',
      workflow: { name: 'Workflow' },
      quick_exec: { name: 'Exec' },
    });
    const ambiguousFile = new File([ambiguousContent], 'ambiguous.json', { type: 'application/json' });
    Object.defineProperty(ambiguousFile, 'text', { value: vi.fn().mockResolvedValue(ambiguousContent) });
    await act(async () => {
      fireEvent.change(input, { target: { files: [ambiguousFile] } });
    });
    expect(await screen.findByText(/Export Kronn ambigu/)).toBeInTheDocument();
  });

  it('shows the auto-disabled banner only when Kronn disabled workflows, and badges them in the list', async () => {
    mockWorkflowsApi.list.mockResolvedValueOnce([{
      id: 'wf-agent', name: 'Agent made', project_id: null, project_name: null, trigger_type: 'Cron',
      step_count: 1, enabled: false, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
      human_approval_count: 2,
    }]);
    mockWorkflowsApi.autoDisabled.mockResolvedValueOnce([{
      id: 'wf-agent', name: 'Agent made', project_id: null, trigger: { type: 'Cron', schedule: '* * * * *' },
      reason: 'created_by_agent', disabled_at: '2026-10-07T09:00:00Z', disabled_by: 'Codex',
      summary: 'created by Codex', enabled: false, pending_lines: [], unlisted_approvals: 0, sub_workflow_ids: [],
    }]);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />);
    expect(await screen.findByTestId('auto-disabled-banner')).toHaveTextContent('1 workflow a été modifié');
    expect(screen.getByTestId('auto-disabled-badge')).toHaveTextContent('Créé par un agent');
    // KT-2127 — lines awaiting approval show on the card, enabled or not.
    expect(screen.getByTestId('pending-approval-badge')).toHaveTextContent("2 lignes en attente d'approbation");
  });

  // Round 3 (B1) — a disabled sub-workflow is no line awaiting approval: it has its own badge.
  it('counts a disabled sub-workflow apart from the lines awaiting approval', async () => {
    mockWorkflowsApi.list.mockResolvedValueOnce([{
      id: 'wf-parent', name: 'Parent', project_id: null, project_name: null, trigger_type: 'manual',
      step_count: 2, enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
      human_approval_count: 0, disabled_child_count: 2,
    }]);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />);
    expect(await screen.findByTestId('disabled-child-badge')).toHaveTextContent('2 sous-workflows désactivés');
    expect(screen.queryByTestId('pending-approval-badge')).toBeNull();
  });

  it('KT-2212 — says which activations the banner waits for, and drops it once the page gives them', async () => {
    const summary: WorkflowSummary = {
      id: 'wf-qe', name: 'Collecte agent', project_id: null, project_name: null, trigger_type: 'manual',
      step_count: 1, misconfigured_step_count: 0, unsafe_step_count: 0, enabled: true, pinned: false,
      last_run: null, created_at: '2026-01-01T00:00:00Z',
    };
    const blocker = {
      workflow_id: 'wf-qe', workflow_name: 'Collecte agent', step: 'collect', on_failure: false,
      kind: 'human_approval' as const, phase: 'source', source_alias: 'a', reason: 'unmodelled_program',
      message: 'Action rapide CLI « Compter » en attente d’activation', action: '', human_only: true,
      quick_exec: { id: 'qe-count', name: 'Compter', source_alias: 'a', program: 'wc' },
    };
    // What waits is read from the server: it changes only once the activation is sent.
    let activated = false;
    mockWorkflowsApi.list.mockResolvedValue([summary]);
    mockWorkflowsApi.get.mockResolvedValue(workflowOf(summary));
    mockWorkflowsApi.autoDisabled.mockImplementation(async () => (activated ? [] : [{
      id: 'wf-qe', name: 'Collecte agent', project_id: null, trigger: { type: 'Manual' },
      reason: 'pending_approval', disabled_at: '2026-12-10T08:00:00Z', disabled_by: '', summary: '',
      enabled: true, pending_lines: [], unlisted_approvals: 1, sub_workflow_ids: [],
    }]));
    mockWorkflowsApi.readiness.mockImplementation(async () => ({
      workflow_id: 'wf-qe', workflow_name: 'Collecte agent', enabled: true, ready: activated,
      blockers: activated ? [] : [blocker], human_approval_count: activated ? 0 : 1,
      checked_workflow_ids: ['wf-qe'], summary: '',
    }));
    vi.mocked(quickExecsApi.list).mockResolvedValue([{
      id: 'qe-count', name: 'Compter', icon: '⌘', description: '', project_id: null, command: 'wc',
      args: ['-l', '/etc/hosts'], timeout_secs: 30, output_format: 'text', variables: [], pinned: false,
      agent_written: true, created_at: '2026-12-10T08:00:00Z', updated_at: '2026-12-10T08:00:00Z',
    } as QuickExec]);
    vi.mocked(quickExecsApi.activate).mockImplementation(async () => { activated = true; return {} as never; });

    try {
      await wrap(
        <WorkflowsPage
          projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig}
          selection={{ tab: 'workflows', resourceId: 'wf-qe', runId: null }}
        />,
      );
      const banner = await screen.findByTestId('auto-disabled-banner');
      expect(banner).toHaveTextContent(
        "1 activation attend un humain : elle se donne sur la page du workflow, panneau « En attente d'activation ».",
      );
      // The panel the banner names is the one that activates it.
      const panel = await screen.findByRole('alert', { name: /^En attente d'activation : / });
      await act(async () => {
        fireEvent.click(within(panel).getByRole('button', { name: /^Activer « Compter »/ }));
      });
      expect(quickExecsApi.activate).toHaveBeenCalledWith('qe-count', expect.objectContaining({ command: 'wc' }));
      await waitFor(() => expect(screen.queryByTestId('auto-disabled-banner')).not.toBeInTheDocument());
    } finally {
      vi.mocked(quickExecsApi.activate).mockReset();
    }
  });

  it('hides the auto-disabled banner when there is none', async () => {
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />);
    await waitFor(() => expect(mockWorkflowsApi.autoDisabled).toHaveBeenCalled());
    expect(screen.queryByTestId('auto-disabled-banner')).not.toBeInTheDocument();
  });

  it('previews a workflow import as disabled, with its trigger and Exec steps', async () => {
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />,
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({
      kind: 'kronn.workflow',
      version: 3,
      workflow: {
        name: 'Nightly',
        trigger: { type: 'Cron', schedule: '* * * * *' },
        exec_allowlist: ['bash'],
        steps: [{ step_type: { type: 'Exec' } }, { step_type: { type: 'Agent' } }],
      },
    });
    const file = new File([content], 'workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
        target: { files: [file] },
      });
    });
    expect(await screen.findByTestId('import-disabled-note')).toHaveTextContent(/importé désactivé/);
    expect(screen.getByText('* * * * *').parentElement).toHaveTextContent('Déclencheur : Planifié — * * * * *');
    expect(screen.getByText('bash')).toBeInTheDocument();
  });

  it('keeps the file and destination when preview or import fails and folds the server detail', async () => {
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Weekly', steps: [] } });
    const origin = { project_id: 'p-alpha', path: 'automations/weekly.kronn-workflow.json' };
    vi.mocked(projectsApi.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content });
    const preview = 'Unsupported export version';
    mockWorkflowsApi.previewImport.mockRejectedValueOnce(new ApiRequestError(preview, 'workflow_import_version', {
      error: preview, error_params: { max: '4' },
    }));
    const detail = 'Workflow must have at least one step';
    mockWorkflowsApi.importWorkflow.mockRejectedValueOnce(new ApiRequestError(detail, 'workflow_save_steps_empty', {
      error: detail,
    }));
    const toast = vi.fn();
    await wrap(
      <WorkflowsPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never]} installedAgentTypes={[]} agentAccess={fullConfig}
        pendingBundleImport={origin} toast={toast} />,
    );
    const modal = await screen.findByRole('dialog', { name: 'Importer un workflow' });
    const drawer = within(modal);
    const warning = await drawer.findByRole('alert');
    expect(warning).toHaveTextContent('jusqu’à la version 4');
    expect(drawer.getByText(preview)).not.toBeVisible();
    fireEvent.change(drawer.getByRole('combobox'), { target: { value: '' } });
    expect(drawer.queryByRole('alert')).toBeNull();
    await waitFor(() => expect(drawer.getByRole('button', { name: 'Importer' })).toBeEnabled());
    await act(async () => { fireEvent.click(drawer.getByRole('button', { name: 'Importer' })); });
    expect(drawer.getByRole('alert')).toHaveTextContent('Ajoutez au moins une étape au workflow.');
    expect(drawer.getByText(detail)).not.toBeVisible();
    fireEvent.click(drawer.getByText('Détails'));
    expect(drawer.getByText(detail)).toBeVisible();
    expect(drawer.getByText('Weekly')).toBeVisible();
    expect(drawer.getByRole('combobox')).toHaveValue('');
    expect(toast).not.toHaveBeenCalled();
    fireEvent.click(drawer.getByRole('button', { name: /Choisir un autre fichier/ }));
    expect(screen.queryByText(detail)).toBeNull();
  });

  it('dispatches the Pages capability reconciliation after a workflow import', async () => {
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-imported' }, connection_notes: [] });
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: 'wf-imported', name: 'Imported workflow', project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [], variables: [], enabled: false,
      pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    });
    const activated = vi.fn();
    window.addEventListener('kronn:pages-activated', activated, { once: true });

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />,
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({
      kind: 'kronn.workflow',
      version: 3,
      workflow: { name: 'Imported workflow', steps: [] },
      referenced_pages: [{ id: 'page-old', slug: 'ops', title: 'Ops', html: '<main />', datasets: [] }],
    });
    const file = new File([content], 'workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
        target: { files: [file] },
      });
    });
    const modal = screen.getByRole('heading', { name: 'Importer un workflow' }).closest('[role="dialog"]');
    await act(async () => {
      fireEvent.click(within(modal as HTMLElement).getByRole('button', { name: 'Importer' }));
    });

    await waitFor(() => expect(activated).toHaveBeenCalledOnce());
    expect(mockWorkflowsApi.importWorkflow.mock.lastCall?.[0]).toStrictEqual({
      content, project_id: null, skill_choices: [], connection_choices: [],
    });
    window.removeEventListener('kronn:pages-activated', activated);
  });

  it('KT-2202 — opens the drawer on a repository bundle and imports it with its origin, once', async () => {
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Nightly', steps: [] } });
    const origin = { project_id: 'p-alpha', path: 'automations/nightly/nightly.kronn-workflow.json' };
    vi.mocked(projectsApi.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content });
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-nightly' }, connection_notes: [] });
    const consumed = vi.fn();
    await wrap(
      <WorkflowsPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never]} installedAgentTypes={[]} agentAccess={fullConfig}
        pendingBundleImport={origin} onPendingBundleImportConsumed={consumed} />,
    );
    const modal = (await screen.findByRole('heading', { name: 'Importer un workflow' })).closest('[role="dialog"]') as HTMLElement;
    expect(projectsApi.repositoryBundleContent).toHaveBeenCalledWith('p-alpha', origin.path);
    expect(consumed).toHaveBeenCalledOnce();
    expect(within(modal).getByText('Nightly')).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Importer' }));
    });
    await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith({
      content, project_id: 'p-alpha', skill_choices: [], connection_choices: [], bundle_origin: origin,
    }));
  });

  it('KT-2202 — an update from the repository rewrites the copy it names, in its own project, from its own file', async () => {
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Nightly', steps: [] } });
    const origin = { project_id: 'p-alpha', path: 'automations/nightly/nightly.kronn-workflow.json' };
    vi.mocked(projectsApi.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content });
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-nightly' }, connection_notes: [] });
    await wrap(
      <WorkflowsPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never, { id: 'p-beta', name: 'Beta' } as never]}
        installedAgentTypes={[]} agentAccess={fullConfig}
        pendingBundleImport={{ ...origin, update_copy: 'overwrite' }} onPendingBundleImportConsumed={vi.fn()} />,
    );
    const modal = (await screen.findByRole('heading', { name: 'Mettre à jour depuis le dépôt' })).closest('[role="dialog"]') as HTMLElement;
    expect(within(modal).getByTestId('import-update-project')).toHaveTextContent('Alpha');
    expect(within(modal).queryByRole('combobox')).not.toBeInTheDocument();
    expect(within(modal).queryByRole('button', { name: /Choisir un autre fichier/ })).not.toBeInTheDocument();
    expect(within(modal).getByTestId('import-disabled-note')).toHaveTextContent('La copie est réécrite');
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Mettre à jour la copie' }));
    });
    await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith({
      content, project_id: 'p-alpha', skill_choices: [], connection_choices: [], bundle_origin: origin, update_copy: 'overwrite', data_choices: [],
    }));
  });

  describe('KT-2202 — a workflow already here', () => {
    const copy = { id: 'wf-here', name: 'Ours', status: 'conflict', to_confirm: true, other_origin: '', other_identity: false, changed_children: [], dropped: [], seen: 'as-shown' };
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Nightly', steps: [] } });
    const sent = { content, project_id: null, skill_choices: [], connection_choices: [] };
    const openFile = async (existing_copy: object, data: object[] = [], projects: string[] = []) => {
      mockWorkflowsApi.previewImport.mockResolvedValue({ data, empty_data: [], skills: [], missing_skills: [], existing_copy });
      mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-here' }, connection_notes: [] });
      await wrap(<WorkflowsPage projects={projects.map(id => ({ id, name: id }) as never)} installedAgentTypes={[]} agentAccess={fullConfig} />);
      chooseAutomationAction('Importer');
      const file = new File([content], 'workflow.json', { type: 'application/json' });
      Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
      await act(async () => {
        fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, { target: { files: [file] } });
      });
      return screen.findByTestId('import-existing-copy');
    };
    afterEach(() => { mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] }); });

    it('is updated only once the person confirms what it replaces', async () => {
      const block = await openFile(copy);
      expect(block).toHaveTextContent('Ours');
      expect(block).toHaveTextContent('vient d’un fichier');
      const update = screen.getByRole('button', { name: 'Mettre à jour la copie' });
      expect(update).toBeDisabled();
      fireEvent.click(within(block).getByRole('checkbox'));
      await act(async () => { fireEvent.click(update); });
      await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith({ ...sent, update_copy: 'overwrite', data_choices: [], update_seen: 'as-shown' }));
    });

    it('keeps the data already here, and replaces it only once confirmed (KT-1820)', async () => {
      const data = [{ page_id: 'p', page_title: 'Board', dataset: 'sales', kind: 'snapshot', merges: [], seen: 'here' }];
      await openFile({ ...copy, status: 'repository_newer', to_confirm: false, other_origin: undefined }, data);
      const update = screen.getByRole('button', { name: 'Mettre à jour la copie' });
      expect(screen.getByRole('radio', { name: 'Garder celles d’ici' })).toBeChecked();
      fireEvent.click(screen.getByRole('radio', { name: 'Remplacer par celles du fichier' }));
      expect(update).toBeDisabled();
      fireEvent.click(screen.getByRole('checkbox', { name: /seront perdues/ }));
      await act(async () => { fireEvent.click(update); });
      await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith(expect.objectContaining({
        update_copy: 'if_unchanged', data_choices: [{ page_id: 'p', dataset: 'sales', action: 'replace', seen: 'here' }] })));
    });

    it('asks again for the data of another project, even when it holds the same (KT-1820)', async () => {
      const data = [{ page_id: 'p', page_title: 'Board', dataset: 'sales', kind: 'snapshot', merges: [], seen: 'here' }];
      await openFile({ ...copy, status: 'repository_newer', to_confirm: false, other_origin: undefined }, data, ['p-a', 'p-b']);
      fireEvent.click(screen.getByRole('radio', { name: 'Remplacer par celles du fichier' }));
      await act(async () => { fireEvent.change(screen.getByLabelText('Attacher au projet (optionnel)'), { target: { value: 'p-b' } }); });
      expect(await screen.findByRole('radio', { name: 'Garder celles d’ici' })).toBeChecked();
    });

    it('needs no confirmation when nothing changed here, and another copy can be added', async () => {
      const block = await openFile({ ...copy, status: 'repository_newer', to_confirm: false, other_origin: undefined });
      expect(within(block).queryByRole('checkbox')).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'Mettre à jour la copie' })).toBeEnabled();
      fireEvent.click(within(block).getByRole('radio', { name: 'Ajouter une autre copie' }));
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Importer' })); });
      await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith(sent));
    });

    it('says what the file no longer holds, and leaves deleting it to the person', async () => {
      const dropped = [{ kind: 'quick_exec', id: 'qe-old', name: 'Disk' }];
      const block = await openFile({ ...copy, status: 'repository_newer', to_confirm: false, dropped });
      expect(block).toHaveTextContent('Disk');
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Mettre à jour la copie' })); });
      expect(await screen.findByTestId('import-dropped')).toHaveTextContent('Disk');
    });
  });

  it('KT-2202 — the imported workflow stays open while the list that holds it is still on its way', async () => {
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Nightly', steps: [] } });
    const origin = { project_id: 'p-alpha', path: 'automations/nightly/nightly.kronn-workflow.json' };
    vi.mocked(projectsApi.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content });
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-nightly' }, connection_notes: [] });
    mockWorkflowsApi.get.mockResolvedValue({
      id: 'wf-nightly', name: 'Nightly', project_id: 'p-alpha',
      trigger: { type: 'Manual' }, steps: [], actions: [], variables: [], enabled: false,
      pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    });
    await wrap(
      <WorkflowsPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never]} installedAgentTypes={[]} agentAccess={fullConfig}
        pendingBundleImport={origin} onPendingBundleImportConsumed={vi.fn()} />,
    );
    // The list that holds the copy comes back after the copy is opened.
    const row = {
      id: 'wf-nightly', name: 'Nightly', project_id: 'p-alpha', project_name: 'Alpha',
      trigger_type: 'manual', step_count: 0, misconfigured_step_count: 0, unsafe_step_count: 0,
      enabled: false, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
    } as WorkflowSummary;
    mockWorkflowsApi.list.mockImplementation(() => new Promise(resolve => setTimeout(() => resolve([row]), 80)));
    const modal = (await screen.findByRole('heading', { name: 'Importer un workflow' })).closest('[role="dialog"]') as HTMLElement;
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Importer' }));
    });
    const pane = await screen.findByTestId('workflow-detail-pane');
    await waitFor(() => expect(pane).toHaveTextContent('Nightly'));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 150)); });
    expect(screen.getByTestId('workflow-detail-pane')).toHaveTextContent('Nightly');
  });

  it('KT-2202 — a bundle imported into another project is a plain copy, and an odd-shaped one still opens', async () => {
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: { odd: 1 }, steps: {}, exec_allowlist: 'rm' } });
    const origin = { project_id: 'p-alpha', path: 'automations/odd/odd.kronn-workflow.json' };
    vi.mocked(projectsApi.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content });
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-odd' }, connection_notes: [] });
    await wrap(
      <WorkflowsPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never, { id: 'p-beta', name: 'Beta' } as never]}
        installedAgentTypes={[]} agentAccess={fullConfig} pendingBundleImport={origin} onPendingBundleImportConsumed={vi.fn()} />,
    );
    const modal = (await screen.findByRole('heading', { name: 'Importer un workflow' })).closest('[role="dialog"]') as HTMLElement;
    expect(within(modal).getByText('?')).toBeInTheDocument();
    fireEvent.change(within(modal).getByRole('combobox'), { target: { value: 'p-beta' } });
    await waitFor(() => expect(within(modal).getByRole('button', { name: 'Importer' })).toBeEnabled());
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Importer' }));
    });
    await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalled());
    const request = mockWorkflowsApi.importWorkflow.mock.calls[0][0];
    expect(request).toMatchObject({ project_id: 'p-beta' });
    expect(request.bundle_origin).toBeUndefined();
  });

  it('shows the file\'s custom skills and imports with the conflict choice', async () => {
    mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [],
      skills: [
        { source_id: 'custom-review', name: 'Review', action: 'conflict', existing_id: 'custom-review', resolution: 'create_copy' },
        { source_id: 'custom-style', name: 'Style', action: 'create', existing_id: null },
      ],
      bindings: [
        { kind: 'directive', source_id: 'custom-style', name: 'House style', action: 'reuse', existing_id: 'custom-our-style' },
        { kind: 'profile', source_id: 'custom-cap', name: 'Release captain', action: 'create', existing_id: null },
      ],
      missing_skills: ['custom-gone'],
    });
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-skills' }, connection_notes: [] });
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: 'wf-skills', name: 'Skilled', project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [], variables: [], enabled: false,
      pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    });
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />,
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Skilled', steps: [] } });
    const file = new File([content], 'workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
        target: { files: [file] },
      });
    });
    const skills = await screen.findByTestId('import-skills');
    expect(mockWorkflowsApi.previewImport).toHaveBeenCalledWith({ content, project_id: null });
    expect(within(skills).getByText('Style')).toBeInTheDocument();
    expect(screen.getByTestId('import-missing-skills')).toHaveTextContent('custom-gone');
    // KT-1843 — bundled directives and profiles: reused or created, never copied twice.
    expect(within(screen.getByTestId('import-bindings')).getAllByRole('listitem').map(row => row.textContent)).toEqual([
      'Directive House style identique à un élément présent : réutilisé, aucune copie',
      'Profil Release captain absent ici : créé',
    ]);
    const choice = within(skills).getByRole('combobox');
    expect(choice).toHaveValue('create_copy');
    fireEvent.change(choice, { target: { value: 'use_existing' } });
    const modal = screen.getByRole('heading', { name: 'Importer un workflow' }).closest('[role="dialog"]');
    await act(async () => {
      fireEvent.click(within(modal as HTMLElement).getByRole('button', { name: 'Importer' }));
    });
    await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith({
      content, project_id: null,
      skill_choices: [{ source_id: 'custom-review', resolution: 'use_existing' }],
      connection_choices: [],
    }));
    mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] });
  });

  // KT-2203 — a connection the file names and this Kronn lacks is bound on import.
  it('lists the missing connections and imports with the chosen local one', async () => {
    mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [],
      skills: [], bindings: [], missing_skills: [],
      connections: [
        {
          kind: 'plugin_connection', id: 'foreign-gh', plugin: 'mcp-github', plugin_name: 'GitHub',
          usages: [{ owner_kind: 'workflow', owner_id: 'wf-1', owner: 'Reviews', steps: ['List PRs', 'Comment'], trigger: false, prompt_agent: null }],
          candidates: [{ id: 'cfg-gh', label: 'GitHub perso' }], preselected: 'cfg-gh', local_label: null, local_misfit: [], for_agents: [], for_decision_models: [],
        },
        {
          kind: 'plugin_connection', id: 'foreign-jira', plugin: 'mcp-atlassian', plugin_name: 'Atlassian',
          usages: [{ owner_kind: 'workflow', owner_id: 'wf-1', owner: 'Reviews', steps: ['Open ticket'], trigger: false, prompt_agent: null }], candidates: [], preselected: null, local_label: null, local_misfit: [], for_agents: [], for_decision_models: [],
        },
      ],
    });
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-conn' }, connection_notes: [] });
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: 'wf-conn', name: 'Reviews', project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [], variables: [], enabled: false,
      pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    });
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />,
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Reviews', steps: [] } });
    const file = new File([content], 'workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
        target: { files: [file] },
      });
    });
    const block = await screen.findByTestId('import-connections');
    expect(within(block).getByText('Connexions à relier')).toBeInTheDocument();
    expect(within(block).getByText('1 sur 2 reliée')).toBeInTheDocument();
    expect(within(block).getByText('2 étapes de « Reviews »')).toBeInTheDocument();
    expect(within(block).getByText('Seule connexion GitHub ici, choisie d’office')).toBeInTheDocument();
    expect(within(block).getByRole('link', { name: 'Configurer Atlassian' })).toHaveAttribute('href', '/plugins');
    const modal = screen.getByRole('heading', { name: 'Importer un workflow' }).closest('[role="dialog"]') as HTMLElement;
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Importer et configurer ensuite' }));
    });
    await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith({
      content, project_id: null, skill_choices: [],
      connection_choices: [
        { kind: 'plugin_connection', source_id: 'foreign-gh', target_id: 'cfg-gh' },
        { kind: 'plugin_connection', source_id: 'foreign-jira', target_id: null },
      ],
    }));
    // No note from the server: the drawer closes, as before.
    await waitFor(() => expect(screen.queryByRole('heading', { name: 'Importer un workflow' })).not.toBeInTheDocument());
    mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] });
  });

  // KT-2203 round 2 — a Quick Prompt left without its connection says what it
  // runs on, in the row and once the workflow is imported. Round 4: what the
  // import left stays in the drawer, on the real toast stack (at most 3
  // transient toasts): four notes, four rows, none evicted.
  it('says a Quick Prompt left without its connection runs on the default endpoint', async () => {
    mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [],
      skills: [], bindings: [], missing_skills: [],
      connections: [{
        kind: 'model_connection', id: 'src-nvidia', plugin: null, plugin_name: null,
        usages: [{ owner_kind: 'quick_prompt', owner_id: 'qp-1', owner: 'Summarise', steps: [], trigger: false, prompt_agent: 'Nvidia' }],
        candidates: [], preselected: null, local_label: null, local_misfit: [], for_agents: ['Nvidia'], for_decision_models: [],
      }],
    });
    // What the server stored and left to configure: the prompt, a step on a
    // connection this Kronn lacks, the Watch trigger's plugin config and a
    // Decide step whose model is not served. The drawer says all four.
    const note = {
      kind: 'model_connection', owner_kind: 'workflow', owner_id: 'wf-qp', owner: 'Reviews',
      step: null, part: null, shadow_id: null, connection_label: null, plugin_name: null,
      agent: null, expected_agent: null, decision_model: null, message: 'English sentence',
    };
    mockWorkflowsApi.importWorkflow.mockResolvedValueOnce({ workflow: { id: 'wf-qp' }, connection_notes: [
      { ...note, reason: 'prompt_default_endpoint', owner_kind: 'quick_prompt', owner_id: 'qp-new', owner: 'Summarise',
        connection_id: 'src-nvidia', agent: 'Nvidia' },
      { ...note, reason: 'missing', step: 'Résumer le diff', connection_id: 'src-litellm' },
      { ...note, reason: 'missing', kind: 'plugin_connection', part: 'trigger', connection_id: 'src-gh', plugin_name: 'GitHub' },
      { ...note, reason: 'decision_model', step: 'Trier', part: 'decision', connection_id: 'or-1',
        connection_label: 'OpenRouter', decision_model: 'm-small' },
    ] });
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: 'wf-qp', name: 'Reviews', project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [], variables: [], enabled: false,
      pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    });
    function WithToasts() {
      const { toast, ToastContainer } = useToast();
      return <>
        <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} toast={toast} />
        <ToastContainer />
      </>;
    }
    await wrap(<WithToasts />);
    chooseAutomationAction('Importer');
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Reviews', steps: [] } });
    const file = new File([content], 'workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
        target: { files: [file] },
      });
    });
    const block = await screen.findByTestId('import-connections');
    const sentence = 'Sans connexion, « Summarise » utilisera le point d’accès NVIDIA par défaut de ce Kronn.';
    expect(within(block).getByTestId('import-connection-prompt-default')).toHaveTextContent(sentence);
    expect(within(block).getByTestId('import-connection-none'))
      .toHaveTextContent('Aucune connexion compatible (pour NVIDIA) sur ce Kronn.');
    const modal = screen.getByRole('heading', { name: 'Importer un workflow' }).closest('[role="dialog"]') as HTMLElement;
    await act(async () => {
      fireEvent.click(within(modal).getByRole('button', { name: 'Importer et configurer ensuite' }));
    });
    const left = await within(modal).findByTestId('import-connection-followups');
    expect(left).toHaveTextContent('Importé. Reste à configurer :');
    const rows = within(left).getAllByRole('listitem').map(row => row.textContent);
    expect(rows).toEqual([
      sentence,
      'Workflow « Reviews », étape « Résumer le diff » : la connexion modèle src-litellm n’est pas sur ce Kronn ; le run la refuse tant qu’aucune n’est choisie.',
      expect.stringContaining('src-gh'),
      expect.stringContaining('« OpenRouter » ne sert pas le modèle de décision m-small'),
    ]);
    // One toast only, the success one: nothing to evict.
    expect(screen.getByText(/^Workflow « Reviews » importé, désactivé/)).toBeInTheDocument();
    // The drawer no longer offers to import, and refreshes nothing on focus.
    expect(within(modal).queryByTestId('import-connections')).not.toBeInTheDocument();
    const previews = mockWorkflowsApi.previewImport.mock.calls.length;
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    expect(mockWorkflowsApi.previewImport.mock.calls.length).toBe(previews);
    // The header « × » is named « Fermer » too (KT-2329): the footer one is the last.
    await act(async () => { fireEvent.click(within(modal).getAllByRole('button', { name: 'Fermer' }).at(-1)!); });
    expect(screen.queryByTestId('import-connection-followups')).not.toBeInTheDocument();
    mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] });
  });

  it('imports once when Confirm is clicked twice in the same task', async () => {
    let resolveImport: (v: { workflow: { id: string }; connection_notes: [] }) => void = () => {};
    mockWorkflowsApi.importWorkflow.mockClear();
    mockWorkflowsApi.importWorkflow.mockImplementationOnce(
      () => new Promise<{ workflow: { id: string }; connection_notes: [] }>((resolve) => { resolveImport = resolve; }),
    );
    mockWorkflowsApi.get.mockResolvedValueOnce({
      id: 'wf-once', name: 'Once', project_id: null,
      trigger: { type: 'Manual' }, steps: [], actions: [], variables: [], enabled: false,
      pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    });
    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />,
    );
    chooseAutomationAction('Importer');
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 3, workflow: { name: 'Once', steps: [] } });
    const file = new File([content], 'workflow.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: vi.fn().mockResolvedValue(content) });
    await act(async () => {
      fireEvent.change(document.querySelector<HTMLInputElement>('input[type="file"]')!, {
        target: { files: [file] },
      });
    });
    const modal = screen.getByRole('heading', { name: 'Importer un workflow' }).closest('[role="dialog"]');
    const confirm = within(modal as HTMLElement).getByRole('button', { name: 'Importer' });
    // Both clicks land before React re-renders the disabled button.
    act(() => {
      confirm.click();
      confirm.click();
    });
    await act(async () => { resolveImport({ workflow: { id: 'wf-once' }, connection_notes: [] }); });
    expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledTimes(1);
  });

  it('groups Quick APIs by API and sorts each group by endpoint', async () => {
    const qa = (
      id: string,
      name: string,
      plugin: string,
      endpoint: string,
    ): QuickApi => ({
      id,
      pinned: false,
      name,
      icon: '⚡',
      description: '',
      project_id: null,
      api_plugin_slug: plugin,
      api_config_id: `${plugin}-config`,
      api_endpoint_path: endpoint,
      variables: [],
      profile_ids: [],
      directive_ids: [],
      created_at: '2026-01-01T00:00:00Z',
      updated_at: '2026-01-01T00:00:00Z',
    });
    vi.mocked(quickApisApi.list).mockResolvedValueOnce([
      qa('jira-z', 'Create ticket', 'jira', '/tickets/z'),
      qa('chartbeat-z', 'Top pages', 'chartbeat', '/top'),
      qa('jira-a', 'Find ticket', 'jira', '/tickets/a'),
    ]);

    const { container } = await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={[]} agentAccess={fullConfig} />
    );
    await chooseAutomationType(/Actions rapides API \(3\)/);
    fireEvent.change(screen.getByLabelText('Trier les actions rapides API'), {
      target: { value: 'endpoint' },
    });

    const rowOrder = () => Array.from(container.querySelectorAll('.qp-list > *')).map(row =>
      row.classList.contains('quick-api-group-heading')
        ? `group:${row.textContent}`
        : `qa:${row.getAttribute('data-qa-id')}`
    );
    expect(rowOrder()).toEqual([
      'group:chartbeatAPI',
      'qa:chartbeat-z',
      'group:jiraAPI',
      'qa:jira-a',
      'qa:jira-z',
    ]);

    fireEvent.click(screen.getByRole('button', { name: 'Inverser l’ordre' }));
    expect(rowOrder()).toEqual([
      'group:jiraAPI',
      'qa:jira-z',
      'qa:jira-a',
      'group:chartbeatAPI',
      'qa:chartbeat-z',
    ]);
    expect(screen.getByRole('button', { name: 'Rétablir l’ordre par défaut' }))
      .toHaveAttribute('aria-pressed', 'true');

    fireEvent.change(screen.getByLabelText('Filtrer les actions rapides API par API'), {
      target: { value: 'jira' },
    });
    expect(rowOrder()).toEqual([
      'group:jiraAPI',
      'qa:jira-z',
      'qa:jira-a',
    ]);

    const jiraCard = container.querySelector('[data-qa-id="jira-a"]');
    expect(jiraCard).toHaveAttribute('data-kind', 'api');
    expect(jiraCard?.querySelector('.qp-card-identity')).toHaveTextContent('Find ticket');
    expect(jiraCard?.querySelector('.qp-card-api-plugin')).toHaveTextContent('jira');
    expect(jiraCard?.querySelector('.qp-card-endpoint')).toHaveTextContent('GET/tickets/a');
    expect(jiraCard?.querySelector('.qp-card-tools')).toBeInTheDocument();
    expect(jiraCard?.querySelector('.qp-card-primary-actions')).toHaveTextContent('Lancer');
  });
});

// KT-1148 — Automation looked frozen: every Dashboard poll re-rendered the
// whole page, and a pending list read as "no workflow".
describe('WorkflowsPage loading and re-renders', () => {
  it('shows the shared loader, not the empty state, while the list is pending', async () => {
    let answer: (value: WorkflowSummary[]) => void = () => {};
    mockWorkflowsApi.list.mockReturnValueOnce(new Promise(resolve => { answer = resolve; }));
    await wrap(<WorkflowsPage projects={[]} />);
    // KT-1897 — the list and the workflows' gallery both wait.
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    expect(within(sidebar).getByRole('status')).toHaveTextContent('Chargement...');
    expect(screen.queryByText('Rien ici pour l’instant')).toBeNull();

    await act(async () => { answer([]); });
    expect(within(sidebar).queryByRole('status')).toBeNull();
    expect(within(sidebar).getByText('Rien ici pour l’instant')).toBeInTheDocument();
  });

  it('does not re-render when its parent re-renders with the same props', async () => {
    const projects: never[] = [];
    const toast = vi.fn();
    function Host() {
      const [ticks, setTicks] = useState(0);
      return <>
        <button type="button" onClick={() => setTicks(ticks + 1)}>poll {ticks}</button>
        <WorkflowsPage projects={projects} toast={toast} />
      </>;
    }
    await wrap(<Host />);
    const renders = useWebSocketSpy.mock.calls.length;
    expect(renders).toBeGreaterThan(0);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'poll 0' })); });
    expect(screen.getByRole('button', { name: 'poll 1' })).toBeInTheDocument();
    expect(useWebSocketSpy.mock.calls.length).toBe(renders);
  });
});

// ── KT-1898 — one detail header on the Quick items ──────────────────────────
// The title is the page's h1, every action of the old command bar is still
// reachable, and Delete is the last item of the « … » menu, confirmed first.
describe('Quick item details share the detail header (KT-1898)', () => {
  const quickPrompt: QuickPrompt = {
    id: 'qp-head', name: 'Head prompt', icon: '✍️', description: '', pinned: false,
    prompt_template: 'Résume {{changes}}', project_id: null, agent: 'Codex', tier: 'default',
    variables: [{ name: 'changes', label: 'Changements', placeholder: '', description: null, required: true, source: 'user_input', source_ref: null, allow_manual_override: false }],
    skill_ids: [], profile_ids: [], directive_ids: [],
    created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  };
  const quickApi: QuickApi = {
    id: 'qa-head', name: 'Head API', icon: '🔌', description: '', project_id: null,
    api_plugin_slug: 'demo', api_config_id: 'cfg', api_endpoint_path: '/items',
    variables: [], profile_ids: [], directive_ids: [], pinned: false,
    created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  };
  const quickExec: QuickExec = {
    id: 'qe-head', name: 'Head exec', icon: '⌘', description: '', project_id: null,
    command: 'git', args: ['status'], timeout_secs: 30, output_format: 'text',
    variables: [], pinned: false,
    created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  };

  const open = async (name: string, api = quickApi) => {
    vi.mocked(quickPromptsApi.list).mockResolvedValue([quickPrompt]);
    vi.mocked(quickApisApi.list).mockResolvedValue([api]);
    vi.mocked(quickExecsApi.list).mockResolvedValue([quickExec]);
    mockWorkflowsApi.list.mockResolvedValue([]);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['Codex']} agentAccess={fullConfig} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: `Ouvrir ${name}` })); });
    expect(screen.getByRole('heading', { level: 1, name })).toBeInTheDocument();
    const card = document.querySelector('.automation-viewer .qp-card[data-detail="true"]') as HTMLElement;
    expect(card.querySelector('.ui-detail-header')).not.toBeNull();
    return card;
  };
  const menuOf = async (card: HTMLElement) => {
    await act(async () => { fireEvent.click(within(card).getByRole('button', { name: 'Plus d’actions' })); });
    return screen.getAllByRole('menuitem');
  };

  it('Quick Prompt: Run, Compare, versions in the header; batch, improve, export, then Delete in the menu', async () => {
    vi.mocked(quickPromptsApi.delete).mockResolvedValue(undefined);
    const card = await open('Head prompt');
    expect(within(card).getByRole('button', { name: 'Lancer' })).toHaveAttribute('data-variant', 'primary');
    expect(within(card).getByRole('button', { name: 'Comparer' })).toBeInTheDocument();
    // KT-1900 — the versions moved from a header button to the Details side panel.
    expect(within(card).queryByTestId('qp-history-toggle')).toBeNull();
    expect(within(card).getByTestId('qp-details-btn')).toHaveAttribute('aria-controls', 'detail-panel-quickPrompt');
    expect(within(card).getByRole('button', { name: 'Ajouter aux favoris · Head prompt' })).toBeInTheDocument();
    expect(card.querySelector('.copy-id-pill')).not.toBeNull();
    expect(card.querySelector('.kr-agent-switch-btn, .qp-card-agent-static')).not.toBeNull();
    // The trash left the middle of the bar.
    expect(screen.queryByTestId('qp-delete-qp-head')).toBeNull();

    const items = await menuOf(card);
    expect(items.map(item => item.textContent)).toEqual([
      'Lancer en lot', 'Améliorer ce QP avec l\'IA', 'Dupliquer', 'Exporter ce Quick Prompt', 'Supprimer…',
    ]);
    expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
    await act(async () => { fireEvent.click(items[items.length - 1]); });
    const dialog = await screen.findByRole('alertdialog', { name: 'Supprimer « Head prompt » ?' });
    // The usage count is not mocked here: an unreadable count is said, never read as « nothing ».
    expect(dialog).toHaveTextContent('Impact inconnu');
    expect(quickPromptsApi.delete).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer' })); });
    expect(quickPromptsApi.delete).toHaveBeenCalledWith('qp-head');
  });

  it('offers to reload an API list that failed and clears the warning after a successful reload', async () => {
    vi.mocked(quickApisApi.list).mockRejectedValueOnce(new ApiRequestError('DB error', 'quick_api_load_failed', { error: 'DB error' }))
      .mockResolvedValueOnce([quickApi]);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['Codex']} agentAccess={fullConfig} />);
    const alert = await screen.findByText(/Impossible de charger les actions rapides API/);
    await act(async () => { fireEvent.click(within(alert).getByRole('button', { name: 'Rafraîchir' })); });
    expect(await screen.findByRole('button', { name: 'Ouvrir Head API' })).toBeInTheDocument();
    expect(screen.queryByText(/Impossible de charger les actions rapides API/)).not.toBeInTheDocument();
  });

  it('shows the localized API launch refusal in place of a run card', async () => {
    const card = await open('Head API');
    vi.mocked(quickApisApi.runQa).mockRejectedValueOnce(new ApiRequestError('DB error', 'quick_api_run_failed', { error: 'DB error' }));
    await act(async () => { fireEvent.click(within(card).getByRole('button', { name: 'Lancer (en direct)' })); });
    const alert = await within(card).findByRole('alert');
    expect(alert).toHaveTextContent('Consultez l’historique des runs');
    expect(alert).not.toHaveTextContent('DB error');
  });

  it('shows a rejected API batch, retains its input and reports a preflight failure on retry', async () => {
    const card = await open('Head API', { ...quickApi, variables: quickPrompt.variables });
    const items = await menuOf(card);
    const batch = items.find(item => item.textContent?.startsWith('Batch'));
    expect(batch).toBeDefined();
    await act(async () => { fireEvent.click(batch!); });
    const input = card.querySelector('.qp-launch-form textarea') as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: 'entrée 1\nentrée 2' } });
    vi.mocked(quickApisApi.batchRunQa)
      .mockRejectedValueOnce(new ApiRequestError('Preflight', 'quick_api_variables_failed', { error: 'Preflight' }))
      .mockResolvedValueOnce({ status: 'ERROR', run_id: 'qa-run', envelope: null, error: 'Approval required', duration_ms: 0 });
    const submit = within(card).getByRole('button', { name: 'Lancer le batch' });
    await act(async () => { fireEvent.click(submit); });
    expect(await within(card).findByRole('alert')).toHaveTextContent('Vérifiez les valeurs et les sources');
    expect(input).toHaveValue('entrée 1\nentrée 2');
    await act(async () => { fireEvent.click(submit); });
    expect(await within(card).findByRole('alert')).toHaveTextContent('Approval required');
  });

  it('Quick API: Run in the header; export, then Delete in the menu', async () => {
    const card = await open('Head API');
    expect(within(card).getByRole('button', { name: 'Lancer (en direct)' })).toHaveAttribute('data-variant', 'primary');
    expect(within(card).getByRole('button', { name: 'Ajouter aux favoris · Head API' })).toBeInTheDocument();
    expect(card).toHaveTextContent('/items');
    expect(screen.queryByTestId('qa-delete-qa-head')).toBeNull();
    const items = await menuOf(card);
    expect(items.map(item => item.textContent)).toEqual(['Exporter (JSON)', 'Supprimer…']);
    expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
  });

  it('Quick Exec: Run in the header; export, then Delete in the menu', async () => {
    vi.mocked(quickExecsApi.delete).mockResolvedValue(undefined);
    const card = await open('Head exec');
    expect(within(card).getByRole('button', { name: 'Tester' })).toHaveAttribute('data-variant', 'primary');
    expect(screen.queryByTestId('qe-delete-qe-head')).toBeNull();
    const items = await menuOf(card);
    expect(items.map(item => item.textContent)).toEqual(['Exporter', 'Supprimer…']);
    await act(async () => { fireEvent.click(items[1]); });
    const dialog = await screen.findByRole('alertdialog', { name: 'Supprimer « Head exec » ?' });
    // Cancel keeps it: nothing is deleted.
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Annuler' })); });
    expect(quickExecsApi.delete).not.toHaveBeenCalled();
  });

  // KT-1900 — Details opens the shared side panel on Versions (the former 560 px drawer).
  it('Details opens the Versions panel; Escape closes it, back on Details, then leaves the Quick Prompt', async () => {
    vi.mocked(quickPromptsApi.history).mockResolvedValue([
      { id: 'v2', qp_id: 'qp-head', version_index: 2, prompt_template: 'Résume {{changes}}', created_at: '2026-01-02T00:00:00Z' },
      { id: 'v1', qp_id: 'qp-head', version_index: 1, prompt_template: 'Résume', created_at: '2026-01-01T00:00:00Z' },
    ] as never);
    const card = await open('Head prompt');
    const details = within(card).getByTestId('qp-details-btn');
    expect(details).toHaveAttribute('aria-expanded', 'false');
    await act(async () => { fireEvent.click(details); });
    expect(details).toHaveAttribute('aria-expanded', 'true');
    const panel = screen.getByTestId('detail-panel-quickPrompt');
    expect(panel.id).toBe('detail-panel-quickPrompt');
    expect(panel).not.toHaveAttribute('aria-modal');
    // Its one view: no rail, the header names it.
    expect(within(panel).queryByRole('tablist')).toBeNull();
    expect(panel.querySelector('.side-panel-shell-view')).toHaveTextContent('Versions');
    expect(await within(panel).findByTestId('qp-history-version-2')).toBeInTheDocument();
    expect(within(panel).getByTestId('qp-history-version-1')).toBeInTheDocument();
    // One header: the Quick Prompt's name, the count in its meta.
    expect(within(panel).getByRole('heading', { level: 2, name: 'Head prompt' })).toBeInTheDocument();
    expect(within(panel).getByTestId('qp-history-count')).toHaveTextContent('2');

    await act(async () => { fireEvent.keyDown(document.body, { key: 'Escape' }); });
    expect(screen.queryByTestId('detail-panel-quickPrompt')).toBeNull();
    expect(details).toHaveFocus();
    expect(screen.getByRole('heading', { level: 1, name: 'Head prompt' })).toBeInTheDocument();
    await act(async () => { fireEvent.keyDown(document.body, { key: 'Escape' }); });
    expect(screen.queryByRole('heading', { level: 1, name: 'Head prompt' })).toBeNull();
  });

  it('a list card\'s history button opens the Quick Prompt on its Versions panel', async () => {
    vi.mocked(quickPromptsApi.list).mockResolvedValue([quickPrompt]);
    vi.mocked(quickApisApi.list).mockResolvedValue([quickApi]);
    vi.mocked(quickExecsApi.list).mockResolvedValue([quickExec]);
    mockWorkflowsApi.list.mockResolvedValue([]);
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['Codex']} agentAccess={fullConfig} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Head prompt' })); });
    await act(async () => { fireEvent.keyDown(document.body, { key: 'Escape' }); });
    const toggle = await screen.findByTestId('qp-history-toggle');
    await act(async () => { fireEvent.click(toggle); });
    expect(screen.getByRole('heading', { level: 1, name: 'Head prompt' })).toBeInTheDocument();
    const panel = screen.getByTestId('detail-panel-quickPrompt');
    expect(panel.querySelector('.side-panel-shell-view')).toHaveTextContent('Versions');
  });

  it('Escape leaves an open Quick item; the detail has no cross', async () => {
    const card = await open('Head exec');
    expect(within(card).queryByRole('button', { name: /Fermer/ })).toBeNull();
    await act(async () => { fireEvent.keyDown(document.body, { key: 'Escape' }); });
    expect(screen.queryByRole('heading', { level: 1, name: 'Head exec' })).toBeNull();
  });
});

// KT-2476 — the detail's Disable shares the list's in-flight lock, and its
// answer never pulls the user back to the workflow it disabled.
describe('workflow detail enable/disable', () => {
  const summaryOf = (id: string, name: string): WorkflowSummary => ({
    id, name, project_id: null, project_name: null, trigger_type: 'cron', step_count: 1,
    misconfigured_step_count: 0, unsafe_step_count: 0, enabled: true, pinned: false, last_run: null,
    created_at: '2026-01-01T00:00:00Z',
  } as WorkflowSummary);
  const alpha = summaryOf('wf-alpha', 'Alpha cron');
  const beta = summaryOf('wf-beta', 'Beta cron');

  /** Opens Alpha with a Disable whose PUT waits for `resolve`. */
  async function openAlphaWithPendingDisable() {
    mockWorkflowsApi.list.mockResolvedValue([alpha, beta]);
    mockWorkflowsApi.get.mockImplementation(async (id: string) => workflowOf(id === alpha.id ? alpha : beta));
    let resolve: (wf: Workflow) => void = () => {};
    mockWorkflowsApi.update.mockImplementation(() => new Promise<Workflow>(done => { resolve = done; }));
    await wrap(<WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />);
    const sidebar = screen.getByRole('complementary', { name: 'Automatisation' });
    await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Alpha cron' })); });
    const pane = await screen.findByTestId('workflow-detail-pane');
    await within(pane).findByRole('heading', { level: 1, name: 'Alpha cron' });
    return { sidebar, pane, finish: () => resolve({ ...workflowOf(alpha), enabled: false }) };
  }

  it('sends one update for a double click on Disable', async () => {
    const { pane, finish } = await openAlphaWithPendingDisable();
    const disable = within(pane).getByRole('button', { name: 'Désactiver' });
    fireEvent.click(disable);
    fireEvent.click(disable);
    expect(mockWorkflowsApi.update).toHaveBeenCalledTimes(1);
    expect(mockWorkflowsApi.update).toHaveBeenCalledWith('wf-alpha', { enabled: false });
    await act(async () => { finish(); });
    expect(within(screen.getByTestId('workflow-detail-pane')).getByText('Désactivé')).toBeInTheDocument();
  });

  it('stays on the workflow opened while the update ran, and leaves it as it was', async () => {
    const { sidebar, pane, finish } = await openAlphaWithPendingDisable();
    fireEvent.click(within(pane).getByRole('button', { name: 'Désactiver' }));
    await act(async () => { fireEvent.click(within(sidebar).getByRole('button', { name: 'Ouvrir Beta cron' })); });
    await within(screen.getByTestId('workflow-detail-pane')).findByRole('heading', { level: 1, name: 'Beta cron' });
    mockWorkflowsApi.get.mockClear();

    await act(async () => { finish(); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const shown = screen.getByTestId('workflow-detail-pane');
    expect(within(shown).getByRole('heading', { level: 1, name: 'Beta cron' })).toBeInTheDocument();
    expect(within(shown).getByText('Activé')).toBeInTheDocument();
    expect(mockWorkflowsApi.get).not.toHaveBeenCalledWith('wf-alpha');
  });

  it('stays closed when the detail was closed before the update answered', async () => {
    const { pane, finish } = await openAlphaWithPendingDisable();
    fireEvent.click(within(pane).getByRole('button', { name: 'Désactiver' }));
    await act(async () => { fireEvent.click(within(pane).getByRole('button', { name: 'Retour à la liste' })); });
    expect(screen.queryByTestId('workflow-detail-pane')).toBeNull();
    mockWorkflowsApi.get.mockClear();

    await act(async () => { finish(); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    expect(screen.queryByTestId('workflow-detail-pane')).toBeNull();
    expect(mockWorkflowsApi.get).not.toHaveBeenCalledWith('wf-alpha');
  });
});
