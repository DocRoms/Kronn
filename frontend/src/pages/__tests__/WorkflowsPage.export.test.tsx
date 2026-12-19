import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { WorkflowsPage } from '../WorkflowsPage';
import { triggerDownload } from '../../lib/downloadBlob';
import type { Workflow, WorkflowSummary } from '../../types/generated';
import { ApiRequestError } from '../../lib/apiRequestError';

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
  previewImport: vi.fn().mockResolvedValue({ skills: [], missing_skills: [] }),
  autoDisabled: vi.fn().mockResolvedValue([]),
  reenable: vi.fn().mockResolvedValue([]),
}));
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
    expect(vi.mocked(triggerDownload).mock.calls[0][0]).toBe('pr-review.kronn-workflow.json');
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

// KT-2329 — every notify URL is masked; the user may keep one before the file leaves.
describe('WorkflowsPage — notify URLs of an export (KT-2329)', () => {
  const PLACE = 'wf-alert.steps.0.notify_config.url';
  const ENTRY = `${PLACE}#0123456789abcdef`;
  const ALERT = { ...WORKFLOW, id: 'wf-alert', name: 'Alerter',
    steps: [{ name: 'ping', notify_config: { url: 'https://example.test/hooks/ada', method: 'POST', headers: {}, body_template: '' } }],
  } as unknown as Workflow;
  const MASKED = { redacted_fields: [
    { kind: 'workflow_step', resource_id: 'wf-alert', name: 'Alerter › ping', field: 'notify_config.url', keep: ENTRY, place: PLACE },
  ] };
  const NAME = 'Garder dans l’export l’URL de notification de l’étape « Alerter › ping »';
  const CHANGED = 'Une URL de notification cochée a changé depuis son affichage';
  /** SHA-256 of each URL shown, as the server computes it. */
  const ADA_SHA = '0c1f2522ca975928064829a8e1ee43a9fb9206660797abf05ef2d68644547ddf';
  const EVE_SHA = 'e282719797c73289409abe27191f389b9ac4fca93c8b09f0edb9c6bf3933d446';

  it('masks it by default, offers to keep it, and downloads the file built keeping it', async () => {
    await openAndExport(MASKED, async id => (id === 'wf-alert' ? ALERT : WORKFLOW));
    const dialog = await screen.findByTestId('export-cited');
    expect(dialog).toHaveTextContent('1 URL de notification est masquée dans le fichier');
    expect(dialog).toHaveTextContent('URL de notification');
    expect(dialog).toHaveTextContent('Étape « Alerter › ping »');
    expect(dialog).not.toHaveTextContent('notify_config');
    expect(await within(dialog).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    const name = 'Garder dans l’export l’URL de notification de l’étape « Alerter › ping »';
    expect(within(dialog).getByRole('checkbox', { name })).not.toBeChecked();
    expect(triggerDownload).not.toHaveBeenCalled();

    const kept = file({ redacted_fields: [] });
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(file(MASKED)).mockResolvedValueOnce(kept);
    await act(async () => { fireEvent.click(within(dialog).getByRole('checkbox', { name })); });
    await waitFor(() => expect(mockWorkflowsApi.exportWorkflow).toHaveBeenLastCalledWith(SUMMARY.id, [], [`${ENTRY}#${ADA_SHA}`]));
    await waitFor(() => expect(screen.getByRole('checkbox', { name })).toBeChecked());
    // The dialog says what the file now holds: the URL is no longer masked.
    const after = screen.getByTestId('export-cited');
    expect(after).toHaveTextContent('1 URL de notification est gardée telle quelle dans le fichier');
    expect(after).not.toHaveTextContent('est masquée');
    expect(within(after).getByTestId('export-urls-why')).toHaveTextContent(
      'Masquées par défaut : une URL peut être elle-même la clé. Une URL cochée est écrite telle quelle');
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(vi.mocked(triggerDownload).mock.calls[0][1]).toBe(kept.blob);
  });

  it('lets a URL be kept only once its value is shown', async () => {
    let answer: (workflow: Workflow) => void = () => {};
    await openAndExport(MASKED, id => (id === 'wf-alert'
      ? new Promise<Workflow>(resolve => { answer = resolve; })
      : Promise.resolve(WORKFLOW)));
    const dialog = await screen.findByTestId('export-cited');
    expect(within(dialog).getByTestId('export-url-value')).toHaveTextContent('…');
    expect(within(dialog).getByTestId('export-url-keep')).toBeDisabled();
    await act(async () => { answer(ALERT); });
    expect(await within(dialog).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    expect(within(dialog).getByTestId('export-url-keep')).toBeEnabled();
  });

  it('cannot keep a URL whose value cannot be read', async () => {
    await openAndExport(MASKED, async id => {
      if (id === 'wf-alert') throw new Error('gone');
      return WORKFLOW;
    });
    const dialog = await screen.findByTestId('export-cited');
    expect(await within(dialog).findByText('Valeur illisible')).toBeInTheDocument();
    expect(within(dialog).getByTestId('export-url-keep')).toBeDisabled();
  });

  it('downloads the masked file when the user keeps nothing', async () => {
    await openAndExport(MASKED, async id => (id === 'wf-alert' ? ALERT : WORKFLOW));
    await screen.findByTestId('export-cited');
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    const text = await (vi.mocked(triggerDownload).mock.calls[0][1] as Blob).text();
    expect(JSON.parse(text).redacted_fields[0].keep).toBe(ENTRY);
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledTimes(1);
  });

  // The step's URL changed between the masked build and the one keeping it:
  // the server refuses, the dialog says so and reads the file again, so a new
  // tick keeps the new URL. A Gate's URL stays masked and counted throughout.
  it('says a ticked URL changed when the server refuses it, then keeps the new URL once ticked again', async () => {
    const GATE = { kind: 'workflow_step', resource_id: 'wf-alert', name: 'Alerter › valider', field: 'gate_notify_url' };
    const MOVED = `${PLACE}#aaaaaaaaaaaaaaaa`;
    const before = { redacted_fields: [...MASKED.redacted_fields, GATE] };
    const after = { redacted_fields: [{ ...MASKED.redacted_fields[0], keep: MOVED }, GATE] };
    let current = ALERT;
    await openAndExport(before, async id => (id === 'wf-alert' ? current : WORKFLOW));
    const dialog = await screen.findByTestId('export-cited');
    expect(dialog).toHaveTextContent('2 URL de notification sont masquées dans le fichier');
    expect(await within(dialog).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    current = { ...ALERT, steps: [{ ...ALERT.steps[0], notify_config: { ...ALERT.steps[0].notify_config!, url: 'https://example.test/hooks/eve' } }] };
    const reread = file(after);
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(file(before)).mockRejectedValueOnce(
      new ApiRequestError('A notify URL to keep changed', 'export_keep_changed', { success: false }))
      .mockResolvedValueOnce(reread);
    await act(async () => { fireEvent.click(within(dialog).getByRole('checkbox', { name: NAME })); });
    expect(await screen.findByTestId('export-cited-notice')).toHaveTextContent(CHANGED);
    expect(screen.queryByTestId('export-cited-error')).toBeNull();
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenNthCalledWith(3, SUMMARY.id, [], [`${ENTRY}#${ADA_SHA}`]);
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenLastCalledWith(SUMMARY.id, [], []);
    expect(screen.getByRole('checkbox', { name: NAME })).not.toBeChecked();
    expect(await screen.findByText('https://example.test/hooks/eve')).toBeInTheDocument();
    expect(screen.getByTestId('export-cited')).toHaveTextContent('2 URL de notification sont masquées dans le fichier');

    const kept = file({ redacted_fields: [GATE] });
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(file(after)).mockResolvedValueOnce(kept);
    await act(async () => { fireEvent.click(screen.getByRole('checkbox', { name: NAME })); });
    await waitFor(() => expect(mockWorkflowsApi.exportWorkflow).toHaveBeenLastCalledWith(SUMMARY.id, [], [`${MOVED}#${EVE_SHA}`]));
    await waitFor(() => expect(screen.getByRole('checkbox', { name: NAME })).toBeChecked());
    expect(screen.getByTestId('export-cited')).toHaveTextContent('1 URL de notification est masquée dans le fichier');
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(vi.mocked(triggerDownload).mock.calls[0][1]).toBe(kept.blob);
  });

  // The masked build already offers the URL at that place under another
  // entry: nothing is asked of the server with the old one.
  it('says a ticked URL changed when the file offers another one at its place', async () => {
    await openAndExport(MASKED, async id => (id === 'wf-alert' ? ALERT : WORKFLOW));
    const dialog = await screen.findByTestId('export-cited');
    expect(await within(dialog).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    const moved = { redacted_fields: [{ ...MASKED.redacted_fields[0], keep: `${PLACE}#aaaaaaaaaaaaaaaa` }] };
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(file(moved));
    await act(async () => { fireEvent.click(within(dialog).getByRole('checkbox', { name: NAME })); });
    expect(await screen.findByTestId('export-cited-notice')).toHaveTextContent(CHANGED);
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenCalledTimes(2);
    expect(mockWorkflowsApi.exportWorkflow).toHaveBeenLastCalledWith(SUMMARY.id, [], []);
    expect(screen.getByRole('checkbox', { name: NAME })).not.toBeChecked();
  });

  // An entry the server says names nothing: the rebuild failed, in French.
  it('shows a refused entry in the interface language', async () => {
    await openAndExport(MASKED, async id => (id === 'wf-alert' ? ALERT : WORKFLOW));
    const dialog = await screen.findByTestId('export-cited');
    expect(await within(dialog).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    mockWorkflowsApi.exportWorkflow.mockResolvedValueOnce(file(MASKED)).mockRejectedValueOnce(
      new ApiRequestError('An entry of `keep` names no notify URL of this export', 'export_keep_unknown', { success: false }));
    await act(async () => { fireEvent.click(within(dialog).getByRole('checkbox', { name: NAME })); });
    expect(await screen.findByTestId('export-cited-error')).toHaveTextContent(
      'L’export devait garder autre chose qu’une URL de notification de ce fichier');
  });
});
