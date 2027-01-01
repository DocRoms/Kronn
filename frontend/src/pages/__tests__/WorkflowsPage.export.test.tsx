import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { WorkflowsPage } from '../WorkflowsPage';
import { triggerDownload } from '../../lib/downloadBlob';
import type { Workflow, WorkflowSummary } from '../../types/generated';
import { ApiRequestError } from '../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../lib/strongConfirm';

// KT-1843, KT-2206 — an export whose steps cite objects by id sums up what it
// carries for them before the file leaves.

const mockSkillsApi = vi.hoisted(() => ({
  list: vi.fn(),
  create: vi.fn(),
  update: vi.fn(),
  delete: vi.fn(),
}));
const mockProjectsApi = vi.hoisted(() => ({
  usedSkills: vi.fn(),
  usedSkillFile: vi.fn(),
}));
const mockWorkflowsApi = vi.hoisted(() => ({
  list: vi.fn(),
  get: vi.fn(),
  create: vi.fn(),
  update: vi.fn(),
  delete: vi.fn(),
  trigger: vi.fn(),
  listRuns: vi.fn().mockResolvedValue([]),
  countRuns: vi.fn().mockResolvedValue(0),
  getRun: vi.fn(),
  deleteRun: vi.fn(),
  deleteAllRuns: vi.fn(),
  cancelRun: vi.fn(),
  triggerStream: vi.fn(),
  exportWorkflow: vi.fn(),
  importWorkflow: vi.fn(),
  previewImport: vi.fn().mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] }),
  autoDisabled: vi.fn().mockResolvedValue([]),
  reenable: vi.fn().mockResolvedValue([]),
}));
const mockExportsApi = vi.hoisted(() => ({ preview: vi.fn(), kept: vi.fn(), acceptFormats: vi.fn(async () => 1),
  folder: async (blob: Blob) => ({ filename: 'pr-review.zip', blob }) }));
const mockQuickPromptsApi = vi.hoisted(() => ({
  list: vi.fn(),
  create: vi.fn(),
  update: vi.fn(),
  setPinned: vi.fn(),
  delete: vi.fn(),
  batchRun: vi.fn(),
  compareAgents: vi.fn(),
  exportQp: vi.fn(),
  importQp: vi.fn(),
}));

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: () => ({ connected: false, connectionState: 'connecting' }),
}));

vi.mock('../../lib/api', () => ({
  workflows: mockWorkflowsApi,
  exportsApi: mockExportsApi,
  skills: mockSkillsApi,
  projects: mockProjectsApi,
  profiles: { list: vi.fn().mockResolvedValue([]), get: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  directives: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  quickPrompts: mockQuickPromptsApi,
  quickApis: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn() },
  quickExecs: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), setPinned: vi.fn(), delete: vi.fn() },
  config: { getUiLanguage: vi.fn().mockResolvedValue('fr'), saveUiLanguage: vi.fn().mockResolvedValue(undefined), getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }) },
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] }),
    registry: vi.fn().mockResolvedValue([]),
  },
  discussions: { create: vi.fn() },
  modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }) },
  externalApi: { list: vi.fn().mockResolvedValue([]) },
}));
vi.mock('../../lib/downloadBlob', () => ({ triggerDownload: vi.fn() }));

const SUMMARY = {
  id: 'wf-review', name: 'PR review', project_id: null, project_name: null,
  trigger_type: 'manual', step_count: 0, misconfigured_step_count: 0, unsafe_step_count: 0,
  enabled: true, pinned: false, last_run: null, created_at: '2026-01-01T00:00:00Z',
} as WorkflowSummary;
const WORKFLOW = {
  id: SUMMARY.id, name: SUMMARY.name, project_id: null,
  trigger: { type: 'Manual' }, steps: [], actions: [],
  safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
  workspace_config: null, concurrency_limit: null, enabled: true, pinned: false,
  created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
} as Workflow;
const JIRA = '0ceb120c-0000-4000-8000-000000000001';
const CITED = [
  { kind: 'workflow', id: JIRA, name: 'autoCode — lecture Jira', project: 'demo_web', included: true, missing: false,
    named_in: [{ workflow_id: 'wf-review', owner: 'PR review', step: 'publish' }] },
  { kind: 'skill', id: 'custom-gone', name: '', included: false, missing: true,
    named_in: [{ workflow_id: 'wf-review', owner: 'PR review', step: 'review' }] },
];
const file = (envelope: object) => ({
  filename: 'pr-review.kronn-workflow.json',
  blob: new Blob([JSON.stringify({ version: 1, ...envelope })], { type: 'application/json' }),
});

afterEach(() => {
  cleanup();
  vi.mocked(triggerDownload).mockClear();
  mockWorkflowsApi.exportWorkflow.mockReset();
  mockExportsApi.preview.mockReset();
  mockExportsApi.kept.mockReset();
});

/** KT-1898 — Export is an item of the detail header's « … » menu. */
const clickExport = async () => {
  const pane = await screen.findByTestId('workflow-detail-pane');
  const more = await within(pane).findByRole('button', { name: 'Plus d’actions' });
  await act(async () => { fireEvent.click(more); });
  await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Exporter' })); });
};

const openAndExport = async (envelope: object, get: (id: string) => Promise<Workflow> = async () => WORKFLOW) => {
  mockSkillsApi.list.mockResolvedValue([]);
  mockProjectsApi.usedSkills.mockResolvedValue([]);
  mockQuickPromptsApi.list.mockResolvedValue([]);
  mockWorkflowsApi.list.mockResolvedValue([SUMMARY]);
  mockWorkflowsApi.get.mockImplementation(get);
  mockWorkflowsApi.exportWorkflow.mockResolvedValue(file(envelope));
  const toast = vi.fn();
  await act(async () => {
    render(
      <I18nProvider>
        <WorkflowsPage projects={[]} toast={toast} selection={{ tab: 'workflows', resourceId: SUMMARY.id, runId: null }} />
      </I18nProvider>,
    );
  });
  await clickExport();
  await waitFor(() => expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledWith(SUMMARY.id, [], []));
  return toast;
};

describe('WorkflowsPage — export report (KT-1843)', () => {
  it('downloads at once an export that carries everything it names', async () => {
    const toast = await openAndExport({});
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(toast).toHaveBeenCalledWith(expect.stringContaining('PR review'), 'success');
  });

  it('sums up what the file carries for its citations, and downloads it as built once confirmed', async () => {
    const toast = await openAndExport({ cited: CITED });
    const dialog = await screen.findByTestId('export-cited');
    expect(triggerDownload).not.toHaveBeenCalled();
    expect(toast).not.toHaveBeenCalled();
    const rows = within(dialog).getAllByTestId('export-cited-row');
    expect(rows).toHaveLength(1);
    expect(rows[0]).toHaveTextContent('autoCode — lecture Jira');
    expect(rows[0]).toHaveTextContent('cité dans 1 étape de 1 workflow');
    expect(within(dialog).getByTestId('export-cited-missing-row')).toHaveTextContent('custom-gone');

    await act(async () => { fireEvent.click(within(dialog).getByTestId('export-cited-download')); });
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledTimes(1);
    expect(vi.mocked(triggerDownload).mock.calls[0][0]).toBe('pr-review.zip');
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(toast).toHaveBeenCalledWith(expect.stringContaining('PR review'), 'success');
  });

  it('builds the file again without a removed row, and with it once put back', async () => {
    await openAndExport({ cited: CITED });
    const dialog = await screen.findByTestId('export-cited');
    const without = file({ cited: [{ ...CITED[0], included: false }] });
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(without);
    await act(async () => {
      fireEvent.click(within(dialog).getByRole('button', { name: 'Retirer autoCode — lecture Jira du fichier' }));
    });
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenLastCalledWith(SUMMARY.id, [JIRA], []);
    expect(await within(dialog).findByTestId('export-cited-warning'))
      .toHaveTextContent('Sur une autre instance, 1 étape appellera un objet absent.');

    // Put back: the file is built again with it, the one that downloads.
    const whole = file({ cited: CITED });
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(whole);
    await act(async () => {
      fireEvent.click(within(dialog).getByRole('button', { name: 'Remettre autoCode — lecture Jira dans le fichier' }));
    });
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenLastCalledWith(SUMMARY.id, [], []);
    await waitFor(() => expect(within(dialog).queryByTestId('export-cited-warning')).toBeNull());
    await act(async () => { fireEvent.click(within(dialog).getByTestId('export-cited-download')); });
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(vi.mocked(triggerDownload).mock.calls[0][1]).toBe(whole.blob);
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledTimes(3);
  });

  it('answers only the last of two quick exports: an older answer neither opens the summary nor downloads', async () => {
    let first: (value: ReturnType<typeof file>) => void = () => {};
    let second: (value: ReturnType<typeof file>) => void = () => {};
    mockWorkflowsApi.exportWorkflow
      .mockReturnValueOnce(new Promise(resolve => { first = resolve; }))
      .mockReturnValueOnce(new Promise(resolve => { second = resolve; }));
    await openAndExport({ cited: CITED });
    await clickExport();
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledTimes(2);
    const latest = file({});
    await act(async () => { second(latest); });
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    await act(async () => { first(file({ cited: CITED })); });
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(triggerDownload).toHaveBeenCalledTimes(1);
    expect(vi.mocked(triggerDownload).mock.calls[0][1]).toBe(latest.blob);
  });

  it('drops a rebuild that lands after Cancel: the summary stays closed', async () => {
    await openAndExport({ cited: CITED });
    const dialog = await screen.findByTestId('export-cited');
    let land: (value: ReturnType<typeof file>) => void = () => {};
    mockWorkflowsApi.exportWorkflow.mockReturnValueOnce(new Promise(resolve => { land = resolve; }));
    await act(async () => {
      fireEvent.click(within(dialog).getByRole('button', { name: 'Retirer autoCode — lecture Jira du fichier' }));
    });
    // The rebuild is in flight: the summary says so.
    expect(within(dialog).getByRole('status')).toHaveTextContent('Mise à jour du fichier…');
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Annuler' })); });
    expect(screen.queryByTestId('export-cited')).toBeNull();
    await act(async () => { land(file({ cited: [{ ...CITED[0], included: false }] })); });
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(triggerDownload).not.toHaveBeenCalled();
  });

  it('shows a failed rebuild inside the summary, which still describes the file before it', async () => {
    const toast = await openAndExport({ cited: CITED });
    const dialog = await screen.findByTestId('export-cited');
    mockWorkflowsApi.exportWorkflow.mockRejectedValueOnce(new Error('Network down'));
    await act(async () => {
      fireEvent.click(within(dialog).getByRole('button', { name: 'Retirer autoCode — lecture Jira du fichier' }));
    });
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('Le fichier n’a pas pu être reconstruit');
    expect(within(dialog).queryByTestId('export-cited-warning')).toBeNull();
    expect(toast).not.toHaveBeenCalled();
  });

  it('downloads nothing when the reader closes the summary', async () => {
    const toast = await openAndExport({ cited: CITED });
    const dialog = await screen.findByTestId('export-cited');
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Annuler' })); });
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(triggerDownload).not.toHaveBeenCalled();
    expect(toast).not.toHaveBeenCalled();
  });
});

// KT-2580 — each masked value is one row; the user may keep some before the file leaves.
describe('WorkflowsPage — masked values of an export (KT-2580)', () => {
  const MASKED = { redacted_fields: [
    { kind: 'workflow_step', resource_id: SUMMARY.id, name: 'PR review › push', field: 'exec_args.1' },
  ] };
  const choice = (id: string, before: string) => ({
    id, kind: 'workflow_step', resource_id: SUMMARY.id, name: 'PR review › push', field: 'exec_args.1',
    step: 4, rollback: false, line: 2, occurrence: id === 'one' ? 1 : 2, before, after: ' now',
  });
  const REFUSED = { kind: 'workflow_step', resource_id: SUMMARY.id, name: 'PR review › push', field: 'exec_args.2',
    step: 4, rollback: false, before: '', after: '', refused: 'uncertain_bounds' };
  const offer = (over: object = {}) => ({
    choices: [choice('one', 'login --token '), choice('two', 'login --token ••• --token '), REFUSED],
    opened: [], not_listed: 0, kept: [], data: [], approval: 'approval-none', enrolled: true,
    filename: 'pr-review.kronn-workflow.json', content: JSON.stringify({ version: 1, ...MASKED }), ...over,
  });
  const ticks = () => screen.getAllByTestId('export-keep-tick');
  const tick = (at: number) => act(async () => { fireEvent.click(ticks()[at]); });
  const open = async () => {
    mockExportsApi.preview.mockResolvedValueOnce(offer());
    const toast = await openAndExport(MASKED);
    await screen.findByTestId('export-cited');
    return toast;
  };

  it('lists each masked value by its place, none kept, and downloads the masked file as built', async () => {
    await open();
    const dialog = screen.getByTestId('export-cited');
    expect(dialog).toHaveTextContent('3 valeurs sont masquées dans le fichier');
    const rows = within(dialog).getAllByTestId('export-keep-row');
    expect(rows[0]).toHaveTextContent('Étape « PR review › push » · n° 4 · ligne 2 · valeur 1');
    expect(ticks().map(box => box.getAttribute('aria-label')?.slice(-8))).toEqual(['valeur 1', 'valeur 2']);
    expect(within(rows[1]).getByTestId('export-keep-context')).toHaveTextContent('login --token ••• --token ••• now');
    expect(within(rows[2]).getByTestId('export-keep-refused')).toHaveTextContent('ne peut pas dire avec certitude');
    expect(within(rows[2]).queryByRole('checkbox')).toBeNull();
    for (const box of ticks()) expect(box).not.toBeChecked();
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(mockExportsApi.kept).not.toHaveBeenCalled();
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledTimes(1);
  });

  it('says the file will hold the value in clear, then downloads the one the server wrote', async () => {
    await open();
    mockExportsApi.preview.mockResolvedValueOnce(offer({ kept: ['two'], approval: 'approval-two' }));
    await tick(1);
    expect(mockExportsApi.preview).toHaveBeenLastCalledWith({ kind: 'workflow', id: SUMMARY.id, exclude: [], include: [], keep: ['two'], data: [] });
    expect(ticks().map(box => (box as HTMLInputElement).checked)).toEqual([false, true]);
    expect(screen.getByTestId('export-keep-clear')).toHaveTextContent('Le fichier contiendra 1 valeur en clair');
    expect(screen.getByTestId('export-cited')).toHaveTextContent('2 valeurs sont masquées dans le fichier');
    const kept = file({ kept_fields: [], redacted_fields: [] });
    mockExportsApi.kept.mockResolvedValueOnce(kept);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Confirmer et télécharger' })); });
    expect(mockExportsApi.kept).toHaveBeenCalledWith(
      { kind: 'workflow', id: SUMMARY.id, exclude: [], include: [], keep: ['two'], data: [] }, 'approval-two', kept.filename);
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(vi.mocked(triggerDownload).mock.calls[0][1]).toBe(kept.blob);
    expect(screen.queryByTestId('export-cited')).toBeNull();
  });

  it('keeps the choices when the code dialog is closed, and forgets them once the export is cancelled', async () => {
    await open();
    mockExportsApi.preview.mockResolvedValueOnce(offer({ kept: ['one'], approval: 'approval-one' }));
    await tick(0);
    mockExportsApi.kept.mockRejectedValueOnce(new StrongConfirmDeclined(
      new ApiRequestError('needs a code', 'strong_confirmation_required', { success: false })));
    await act(async () => { fireEvent.click(screen.getByTestId('export-cited-download')); });
    expect(ticks()[0]).toBeChecked();
    expect(screen.queryByTestId('export-cited-error')).toBeNull();
    expect(triggerDownload).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Annuler' }));

    mockExportsApi.preview.mockResolvedValueOnce(offer());
    await clickExport();
    await screen.findByTestId('export-cited');
    expect(mockExportsApi.preview).toHaveBeenLastCalledWith({ kind: 'workflow', id: SUMMARY.id, exclude: [], include: [], keep: [], data: [] });
    expect(ticks()[0]).not.toBeChecked();
  });

  it('drops a choice whose value changed, and says so', async () => {
    await open();
    mockExportsApi.preview.mockResolvedValueOnce(offer({ kept: [] }));
    await tick(0);
    expect(await screen.findByTestId('export-cited-notice')).toHaveTextContent('Le contenu exporté a changé depuis son affichage');
    expect(ticks()[0]).not.toBeChecked();
  });

  it('asks for every choice again when the server says the export changed', async () => {
    await open();
    mockExportsApi.preview.mockResolvedValueOnce(offer({ kept: ['one'], approval: 'approval-one' }));
    await tick(0);
    mockExportsApi.kept.mockRejectedValueOnce(new ApiRequestError('changed', 'export_keep_changed', { success: false }));
    mockExportsApi.preview.mockResolvedValueOnce(offer());
    await act(async () => { fireEvent.click(screen.getByTestId('export-cited-download')); });
    expect(await screen.findByTestId('export-cited-notice')).toHaveTextContent('Le contenu exporté a changé');
    expect(ticks()[0]).not.toBeChecked();
    expect(mockExportsApi.preview).toHaveBeenLastCalledWith({ kind: 'workflow', id: SUMMARY.id, exclude: [], include: [], keep: [], data: [] });
    expect(triggerDownload).not.toHaveBeenCalled();
  });

  it('shows what the export cites now, with the choices of that same content', async () => {
    await open();
    expect(screen.queryByTestId('export-cited-row')).toBeNull();
    const content = JSON.stringify({ version: 1, ...MASKED, cited: CITED });
    mockExportsApi.preview.mockResolvedValueOnce(offer({ kept: ['one'], approval: 'approval-one', content }));
    await tick(0);
    expect(screen.getByTestId('export-cited-row')).toHaveTextContent('autoCode — lecture Jira');
    expect(ticks()[0]).toBeChecked();
    // Unticked, the file that downloads is the one the summary describes.
    mockExportsApi.preview.mockResolvedValueOnce(offer({ content }));
    await tick(0);
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(await (vi.mocked(triggerDownload).mock.calls[0][1] as Blob).text()).toBe(content);
  });

  it('gives the masked file at once when the authenticator went away meanwhile', async () => {
    await open();
    mockExportsApi.preview.mockResolvedValueOnce(offer({ enrolled: false }));
    await tick(0);
    expect(screen.getByTestId('export-keep-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('export-cited-notice')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Télécharger' }));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(mockExportsApi.kept).not.toHaveBeenCalled();
  });

  it('explains how to keep a value when no authenticator is set up, the masked file still there', async () => {
    mockExportsApi.preview.mockResolvedValueOnce(offer({ enrolled: false }));
    await openAndExport(MASKED);
    await screen.findByTestId('export-cited');
    expect(screen.getByTestId('export-keep-unavailable')).toHaveTextContent('Activez d’abord un authentificateur');
    expect(screen.getByRole('link', { name: 'Activer un authentificateur' }))
      .toHaveAttribute('href', '/config/security#settings-authenticator');
    for (const box of ticks()) expect(box).toBeDisabled();
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
  });

  it('still offers the masked file when its values cannot be listed', async () => {
    mockExportsApi.preview.mockRejectedValueOnce(new Error('Network down'));
    await openAndExport(MASKED);
    expect(await screen.findByTestId('export-cited-error')).toHaveTextContent('le fichier masqué peut être téléchargé');
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
  });
});
