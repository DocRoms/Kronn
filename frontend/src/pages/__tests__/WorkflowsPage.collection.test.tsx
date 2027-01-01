import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { WorkflowsPage } from '../WorkflowsPage';
import { expectOnePrimary } from '../../test/onePrimary';
import { mcps, quickExecs as quickExecsApi } from '../../lib/api';
import type { QuickExec, QuickPrompt, Workflow, WorkflowSummary } from '../../types/generated';

// KT-2326, KT-2329 — Automation behaves as the other collections: an empty type
// says so with its own create, what was just made opens, Duplicate copies.

const mockWorkflowsApi = vi.hoisted(() => ({
  list: vi.fn(), get: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn(), trigger: vi.fn(),
  listRuns: vi.fn(), countRuns: vi.fn(), getRun: vi.fn(), deleteRun: vi.fn(), deleteAllRuns: vi.fn(),
  cancelRun: vi.fn(), triggerStream: vi.fn(), importWorkflow: vi.fn(), previewImport: vi.fn(),
  autoDisabled: vi.fn(), reenable: vi.fn(), clone: vi.fn(), activeRuns: vi.fn(),
}));
const mockQuickPromptsApi = vi.hoisted(() => ({
  list: vi.fn(), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn(), batchRun: vi.fn(),
  compareAgents: vi.fn(), exportQp: vi.fn(), importQp: vi.fn(), metrics: vi.fn(), history: vi.fn(),
}));
const wsHandler = vi.hoisted(() => ({ current: null as null | ((msg: unknown) => void) }));

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: (handler: (msg: unknown) => void) => {
    wsHandler.current = handler;
    return { connected: false, connectionState: 'connecting' };
  },
}));

vi.mock('../../lib/api', () => ({
  workflows: mockWorkflowsApi,
  agents: { detect: vi.fn().mockResolvedValue([]) },
  skills: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  projects: { usedSkills: vi.fn().mockResolvedValue([]), usedSkillFile: vi.fn(), repositoryBundleContent: vi.fn() },
  profiles: { list: vi.fn().mockResolvedValue([]), get: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  directives: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  quickPrompts: mockQuickPromptsApi,
  quickApis: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn() },
  quickExecs: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn() },
  config: { getUiLanguage: vi.fn().mockResolvedValue('fr'), saveUiLanguage: vi.fn().mockResolvedValue(undefined), getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }) },
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] }),
    registry: vi.fn().mockResolvedValue([]),
    projectEnvironmentNames: vi.fn().mockResolvedValue([]),
  },
  discussions: { create: vi.fn() },
  modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }) },
  externalApi: { list: vi.fn().mockResolvedValue([]) },
}));

const SUMMARY = {
  id: 'wf-alpha', name: 'Alpha', project_id: null, project_name: null,
  trigger_type: 'manual', step_count: 0, misconfigured_step_count: 0, unsafe_step_count: 0,
  enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
} as WorkflowSummary;
const workflowOf = (summary: WorkflowSummary) => ({
  id: summary.id, name: summary.name, project_id: null, trigger: { type: 'Manual' }, steps: [], actions: [],
  safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
  workspace_config: null, concurrency_limit: null, enabled: summary.enabled, pinned: false,
  created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
} as Workflow);
const QP = {
  id: 'qp-head', name: 'Head prompt', icon: '✍️', prompt_template: 'Résume {{ticket}}',
  variables: [{ name: 'ticket', label: 'Ticket', placeholder: '', description: null, required: true, source: 'user_input', source_ref: null, allow_manual_override: false }],
  agent: 'Codex', project_id: null, skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default',
  description: '', pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
} as unknown as QuickPrompt;

/** A list reload held open, to see what the page does while it is in flight. */
const deferred = <T,>() => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
};
const flush = () => act(async () => { await new Promise(done => setTimeout(done, 20)); });

const renderPage = async (props: Partial<Parameters<typeof WorkflowsPage>[0]> = {}) => {
  await act(async () => {
    render(<I18nProvider><WorkflowsPage projects={[]} {...props} /></I18nProvider>);
  });
  await flush();
};
const sidebar = () => screen.getByRole('complementary', { name: 'Automatisation' });
const rowMenu = (name: string) => within(sidebar()).getByRole('button', { name: `Plus d’actions · ${name}` });

beforeEach(() => {
  for (const fn of Object.values(mockWorkflowsApi)) fn.mockReset();
  for (const fn of Object.values(mockQuickPromptsApi)) fn.mockReset();
  mockWorkflowsApi.list.mockResolvedValue([SUMMARY]);
  mockWorkflowsApi.get.mockResolvedValue(workflowOf(SUMMARY));
  mockWorkflowsApi.listRuns.mockResolvedValue([]);
  mockWorkflowsApi.countRuns.mockResolvedValue(0);
  mockWorkflowsApi.activeRuns.mockResolvedValue([]);
  mockWorkflowsApi.previewImport.mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] });
  mockWorkflowsApi.autoDisabled.mockResolvedValue([]);
  mockQuickPromptsApi.list.mockResolvedValue([]);
  mockQuickPromptsApi.metrics.mockResolvedValue([]);
  mockQuickPromptsApi.history.mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  localStorage.removeItem('kronn:automationNavigation');
  localStorage.removeItem('kronn:automationCollapsedSections');
  localStorage.removeItem('kronn:automationLastOpened');
});

describe('WorkflowsPage — empty types (KT-2326)', () => {
  it('keeps an empty type in the list and the viewer, each with its own create', async () => {
    await renderPage({ selection: { tab: 'quickPrompts', resourceId: null, runId: null } });
    const empty = within(sidebar()).getByTestId('automation-empty-quickPrompts');
    expect(empty).toHaveTextContent('Aucun Quick Prompt');
    expect(within(sidebar()).getByTestId('automation-empty-quickApis')).toHaveTextContent('Aucune action rapide API');
    const viewer = document.querySelector('.automation-viewer') as HTMLElement;
    expect(within(viewer).getByText('Aucun Quick Prompt').closest('.ui-empty-state')).toHaveAttribute('data-kind', 'firstUse');
    expect(within(viewer).queryByText('Rien d’ouvert')).toBeNull();
    expect(expectOnePrimary('Nouveau Quick Prompt').closest('.automation-viewer')).not.toBeNull();
    fireEvent.click(within(empty).getByRole('button', { name: 'Nouveau Quick Prompt' }));
    expect(screen.getByRole('heading', { name: 'Nouveau Quick Prompt' })).toBeInTheDocument();
  });

  it('offers a Quick API in « Créer ou importer » even before an API plugin exists', async () => {
    const onNavigateMcp = vi.fn();
    await renderPage({ onNavigateMcp });
    fireEvent.click(within(document.querySelector('.collection-shell-titlebar') as HTMLElement).getByRole('button', { name: 'Créer ou importer' }));
    const dialog = screen.getByRole('dialog', { name: 'Créer ou importer' });
    fireEvent.click(within(dialog).getByRole('button', { name: /Nouvelle action rapide API/ }));
    const viewer = document.querySelector('.automation-viewer') as HTMLElement;
    fireEvent.click(await within(viewer).findByRole('button', { name: 'Configurer un plugin →' }));
    expect(onNavigateMcp).toHaveBeenCalledOnce();
  });

  it('opens the Quick API form for a click made while the plugins load', async () => {
    let answer: (overview: unknown) => void = () => {};
    vi.mocked(mcps.overview).mockReturnValueOnce(new Promise(resolve => { answer = resolve; }) as never);
    await renderPage();
    fireEvent.click(within(document.querySelector('.collection-shell-titlebar') as HTMLElement).getByRole('button', { name: 'Créer ou importer' }));
    const option = within(screen.getByRole('dialog', { name: 'Créer ou importer' })).getByRole('button', { name: /Nouvelle action rapide API/ });
    expect(option).not.toHaveTextContent('Configurez');
    fireEvent.click(option);
    expect(document.querySelector('.qp-form')).toBeNull();
    await act(async () => answer({ servers: [{ id: 'crm', name: 'CRM', api_spec: { endpoints: [] } }], configs: [{ id: 'cfg', server_id: 'crm' }] }));
    expect(document.querySelector('.qp-form')).not.toBeNull();
  });
});

describe('WorkflowsPage — Quick Exec card (KT-2326)', () => {
  it('shows its run settings in the chips of the other cards, the format by its form label', async () => {
    vi.mocked(quickExecsApi.list).mockResolvedValueOnce([{
      id: 'qe-log', name: 'Log tail', icon: '⌘', description: '', project_id: null, pinned: false,
      command: 'tail', args: ['-n', '{{lines}}'], timeout_secs: 60, output_format: 'text',
      variables: [{ name: 'lines', label: 'Lines', placeholder: '', description: null, required: true, source: 'user_input', source_ref: null, allow_manual_override: false }],
      created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    } as unknown as QuickExec]);
    await renderPage({ selection: { tab: 'quickExecs', resourceId: null, runId: null } });
    const meta = document.querySelector('.qe-card .qp-card-meta') as HTMLElement;
    const settings = within(meta).getByTestId('qe-card-meta-qe-log');
    expect(settings).toHaveClass('qp-card-metrics-chip');
    expect(settings).toHaveTextContent(/^Texte · 60s$/);
    expect(meta).not.toHaveTextContent('TEXT');
    expect(meta.querySelector('.qp-card-vars')).toHaveTextContent('1 variable');
  });
});

describe('WorkflowsPage — Quick Prompt launch form (KT-2326)', () => {
  it('flags a missing required value on its field, and keeps one launch form, so one solid submit', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([QP]);
    await renderPage({ selection: { tab: 'quickPrompts', resourceId: null, runId: null } });
    const card = document.querySelector('.qp-card') as HTMLElement;
    fireEvent.click(within(card).getAllByRole('button', { name: 'Lancer' })[0]);
    const form = card.querySelector('.qp-launch-form') as HTMLElement;
    await act(async () => { fireEvent.click(within(form).getByRole('button', { name: 'Lancer' })); });
    const input = within(form).getByRole('textbox', { name: 'Ticket' });
    expect(input).toHaveAttribute('aria-invalid', 'true');
    expect(input).toHaveAccessibleDescription('Valeur obligatoire');
    expectOnePrimary('Lancer');
    fireEvent.click(within(card).getByRole('button', { name: 'Lancer en lot Head prompt' }));
    expect(within(card).queryByRole('textbox', { name: 'Ticket' })).toBeNull();
    expect(card.querySelectorAll('.qp-launch-form')).toHaveLength(1);
    expectOnePrimary(/Lancer en lot/);
  });
});

describe('WorkflowsPage — collection consistency (KT-2329)', () => {
  it('duplicates a Quick Prompt under a free « (copie) » name, and opens the copy once the list reloads', async () => {
    const copy = { ...QP, id: 'qp-copy', name: 'Head prompt (copie)' };
    mockQuickPromptsApi.list.mockResolvedValueOnce([QP]);
    const reload = deferred<QuickPrompt[]>();
    mockQuickPromptsApi.list.mockReturnValueOnce(reload.promise);
    mockQuickPromptsApi.create.mockResolvedValue(copy);
    await renderPage();
    await act(async () => { fireEvent.click(rowMenu('Head prompt')); });
    await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Dupliquer' })); });
    expect(mockQuickPromptsApi.create).toHaveBeenCalledWith(expect.objectContaining({
      name: 'Head prompt (copie)', prompt_template: QP.prompt_template, variables: QP.variables, agent: 'Codex',
    }));
    // The reload is still in flight: the new selection must outlive it.
    await flush();
    await act(async () => { reload.resolve([QP, copy]); });
    await flush();
    expect(document.querySelector('.qp-card[data-detail="true"]')).toHaveTextContent('Head prompt (copie)');
  });

  it('duplicates a workflow through its export, disabled, and opens the copy', async () => {
    const copySummary = { ...SUMMARY, id: 'wf-copy', name: 'Alpha (copie)', enabled: false };
    const reload = deferred<WorkflowSummary[]>();
    mockWorkflowsApi.list.mockResolvedValueOnce([SUMMARY]).mockReturnValueOnce(reload.promise);
    mockWorkflowsApi.clone.mockResolvedValue(workflowOf(copySummary));
    mockWorkflowsApi.get.mockImplementation(async (id: string) => workflowOf(id === 'wf-copy' ? copySummary : SUMMARY));
    await renderPage();
    await act(async () => { fireEvent.click(rowMenu('Alpha')); });
    await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Dupliquer' })); });
    expect(mockWorkflowsApi.clone).toHaveBeenCalledWith('wf-alpha', 'Alpha (copie)', null);
    await flush();
    await act(async () => { reload.resolve([SUMMARY, copySummary]); });
    await flush();
    expect(await screen.findByRole('heading', { level: 1, name: 'Alpha (copie)' })).toBeInTheDocument();
  });

  it('reloads a row once when a run changes its status, as after a gate', async () => {
    await renderPage();
    const calls = mockWorkflowsApi.list.mock.calls.length;
    const update = { type: 'workflow_run_updated', run_id: 'run-1', workflow_id: 'wf-alpha', status: 'WaitingApproval' };
    await act(async () => { wsHandler.current?.(update); });
    await act(async () => { wsHandler.current?.(update); });
    expect(mockWorkflowsApi.list).toHaveBeenCalledTimes(calls + 1);
    await act(async () => { wsHandler.current?.({ ...update, workflow_id: 'wf-unknown' }); });
    expect(mockWorkflowsApi.list).toHaveBeenCalledTimes(calls + 1);
  });

  describe('import drawer', () => {
    const content = JSON.stringify({ kind: 'kronn.workflow', version: 4, workflow: { name: 'Alpha', steps: [] } });
    const origin = { project_id: 'p-alpha', path: 'automations/alpha/alpha.kronn-workflow.json' };
    const openDrawer = async () => {
      const { projects } = await import('../../lib/api');
      vi.mocked(projects.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content } as never);
      await renderPage({
        projects: [{ id: 'p-alpha', name: 'Alpha project' } as never],
        pendingBundleImport: origin, onPendingBundleImportConsumed: vi.fn(),
      });
      return screen.findByRole('dialog', { name: 'Importer un workflow' });
    };

    it('is a modal dialog named by its title, that Escape closes', async () => {
      const dialog = await openDrawer();
      expect(dialog).toHaveAttribute('aria-modal', 'true');
      await act(async () => { fireEvent.keyDown(dialog, { key: 'Escape' }); });
      expect(screen.queryByRole('dialog', { name: 'Importer un workflow' })).toBeNull();
    });

    it('warns of a taken name and imports under the free one it offers', async () => {
      mockWorkflowsApi.importWorkflow.mockResolvedValue({ workflow: { id: 'wf-imported', name: 'Alpha' }, connection_notes: [] });
      mockWorkflowsApi.update.mockResolvedValue(workflowOf({ ...SUMMARY, id: 'wf-imported', name: 'Alpha (2)' }));
      const dialog = await openDrawer();
      const note = within(dialog).getByTestId('import-name-taken');
      expect(within(note).getByRole('textbox', { name: 'Nom du workflow importé' })).toHaveValue('Alpha (2)');
      await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Importer' })); });
      await waitFor(() => expect(mockWorkflowsApi.update).toHaveBeenCalledWith('wf-imported', { name: 'Alpha (2)' }));
    });

    // KT-2329 (review) — the name typed in its place is checked too: a taken one imports nothing.
    it('refuses a typed name that is taken too', async () => {
      const dialog = await openDrawer();
      const name = within(within(dialog).getByTestId('import-name-taken')).getByRole('textbox', { name: 'Nom du workflow importé' });
      fireEvent.change(name, { target: { value: 'Alpha' } });
      expect(within(dialog).getByTestId('import-name-still-taken')).toHaveTextContent('Ce nom est pris aussi : choisissez-en un autre.');
      const confirm = within(dialog).getByRole('button', { name: 'Importer' });
      expect(confirm).toBeDisabled();
      await act(async () => { fireEvent.click(confirm); });
      expect(mockWorkflowsApi.importWorkflow).not.toHaveBeenCalled();
      // The server holds no name unique, whatever its case: « alpha » beside « Alpha » imports.
      fireEvent.change(name, { target: { value: 'alpha' } });
      expect(within(dialog).queryByTestId('import-name-still-taken')).toBeNull();
      expect(within(dialog).getByRole('button', { name: 'Importer' })).toBeEnabled();
    });

    it('updating its own copy in place is not a name clash and renames nothing (KT-2202)', async () => {
      const { projects } = await import('../../lib/api');
      vi.mocked(projects.repositoryBundleContent).mockResolvedValueOnce({ path: origin.path, content } as never);
      mockWorkflowsApi.importWorkflow.mockResolvedValue({ workflow: { id: 'wf-alpha', name: 'Alpha' }, connection_notes: [] });
      await renderPage({
        projects: [{ id: 'p-alpha', name: 'Alpha project' } as never],
        pendingBundleImport: { ...origin, update_copy: 'overwrite' }, onPendingBundleImportConsumed: vi.fn(),
      });
      const dialog = await screen.findByRole('dialog', { name: 'Mettre à jour depuis le dépôt' });
      expect(within(dialog).queryByTestId('import-name-taken')).toBeNull();
      await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Mettre à jour la copie' })); });
      await waitFor(() => expect(mockWorkflowsApi.importWorkflow).toHaveBeenCalledWith(
        expect.objectContaining({ bundle_origin: origin, update_copy: 'overwrite' }),
      ));
      expect(mockWorkflowsApi.update).not.toHaveBeenCalled();
    });
  });
});
