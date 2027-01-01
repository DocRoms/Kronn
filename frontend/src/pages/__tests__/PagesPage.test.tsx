import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { ApiRequestError } from '../../lib/apiRequestError';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { formatRelativeTime } from '../../lib/relativeTime';
import en from '../../lib/i18n/locales/en';
import es from '../../lib/i18n/locales/es';
import fr from '../../lib/i18n/locales/fr';
import zh from '../../lib/i18n/locales/zh';
import { resolve } from 'node:path';
import type { LivePage, LivePageAction, LivePageDetail, LivePagePublication, LivePageRevision, LivePageRevisionSummary, WorkflowSummary } from '../../types/generated';
import { expectOnePrimary } from '../../test/onePrimary';

const page: LivePage = {
  id: 'page-1', project_id: null, title: 'Adobe Signals', slug: 'adobe-signals',
  current_revision_id: 'rev-2', data_revision: 3,
  created_at: '2026-08-13T10:00:00Z', updated_at: '2026-08-13T10:00:00Z',
  last_published_at: '2026-08-13T10:00:00Z',
  pinned: false, archived: false, html_size_bytes: 31,
};
const detail: LivePageDetail = {
  ...page,
  revision: { id: 'rev-2', page_id: page.id, revision: 2, html: '<main>\n<h1>Adobe</h1>\n</main>', created_by_agent: 'Codex', created_at: page.created_at },
  datasets: [{
    id: 'dataset-1', page_id: page.id, name: 'summary', kind: 'snapshot',
    current: { total: 1240 }, schema: null, max_points: 50_000, max_age_days: null,
    updated_at: page.updated_at, points: [], data_size_bytes: 1536,
  }],
  slug_aliases: [],
};
const legacyRevision: LivePageRevision = { id: 'rev-1', page_id: page.id, revision: 1, html: '<h1>Adobe legacy</h1>', created_by_agent: 'Claude', created_at: '2026-08-12T10:00:00Z' };
const archivedRevision: LivePageRevision = { id: 'rev-0', page_id: page.id, revision: 0, html: '<h1>Adobe archived</h1>', created_by_agent: 'Claude', created_at: '2026-08-11T10:00:00Z' };
const summarize = ({ html, ...revision }: LivePageRevision): LivePageRevisionSummary => ({ ...revision, html_size_bytes: html.length });
const publications: LivePagePublication[] = [3, 2, 1].map(dataRevision => ({
  id: `publication-${dataRevision}`,
  page_id: page.id,
  data_revision: dataRevision,
  workflow_id: 'wf-1',
  workflow_name: 'Adobe cron',
  workflow_run_id: `run-${dataRevision}`,
  datasets_updated: ['summary'],
  content_changed: dataRevision !== 2,
  changed_datasets: dataRevision !== 2 ? ['summary'] : [],
  unchanged_datasets: dataRevision === 2 ? ['summary'] : [],
  points_added: 0,
  points_removed: 0,
  published_at: `2026-08-13T0${dataRevision}:00:00Z`,
}));
const linkRelay = vi.hoisted(() => ({ connect: vi.fn(), dispose: vi.fn() }));
const actionRelay = vi.hoisted(() => ({ onAction: null as ((intent: {
  actionRef: string;
  bindings: Record<string, string>;
  anchor: { left: number; top: number; width: number; height: number };
}) => void) | null }));

vi.mock('../../lib/api', () => ({
  exportsApi: {
    preview: vi.fn(async () => ({ choices: [], opened: [], not_listed: 1, kept: [], approval: '', enrolled: true,
      filename: 'adobe-signals.kronn-artifact.json', content: JSON.stringify({ redacted_fields: [
        { kind: 'quick_api', resource_id: 'qa', name: 'Metrics', field: 'api_headers.Authorization' },
      ] }), data: [] })), kept: vi.fn(), acceptFormats: vi.fn(async () => 1),
    folder: vi.fn(async (blob: Blob) => ({ filename: 'adobe-signals.zip', blob })),
  },
  projects: { list: vi.fn().mockResolvedValue([]) },
  discussionActions: { get: vi.fn(), cancel: vi.fn(), launch: vi.fn() },
  docs: { generatePdf: vi.fn(), generateDocx: vi.fn(), generateCsv: vi.fn() },
  pages: {
    list: vi.fn(), get: vi.fn(), data: vi.fn(), revisions: vi.fn(), revision: vi.fn(), workflows: vi.fn(), publications: vi.fn(), discussions: vi.fn(),
    actions: vi.fn(), actionLaunches: vi.fn(() => Promise.resolve([])), getAction: vi.fn(), cancelAction: vi.fn(), launchAction: vi.fn(),
    actionTrusts: vi.fn(() => Promise.resolve([])),
    update: vi.fn(), delete: vi.fn(), updateHtml: vi.fn(), split: vi.fn(),
    history: vi.fn(() => Promise.resolve({ revisions: 1, bytes: 10, kept: null, default_kept: 0, removable: { revisions: 0, bytes: 0, before: 0 } })),
    datasetUsage: vi.fn(() => Promise.resolve([])), resources: vi.fn(() => Promise.resolve([])), deleteDataset: vi.fn(), updateDataset: vi.fn(), publish: vi.fn(),
    exportArtifact: vi.fn(), previewImport: vi.fn(), importArtifact: vi.fn(),
    defaultTodo: vi.fn(() => Promise.resolve({ state: 'installed', page_id: null, workflow_ids: [], own_page_id: null, update_available: false })),
    installDefaultTodo: vi.fn(),
    runFolders: vi.fn(() => Promise.resolve([])), deleteRunFolder: vi.fn(),
  },
  // The card reads a workflow's Agent steps (KT-1025); none here.
  workflows: {
    triggerStream: vi.fn(), get: vi.fn(() => Promise.resolve({ steps: [] })),
    autoDisabled: vi.fn(() => Promise.resolve([])), reenable: vi.fn(() => Promise.resolve([])),
  },
  agents: { detect: vi.fn(() => Promise.resolve([])) },
}));
vi.mock('../../lib/downloadBlob', () => ({ triggerDownload: vi.fn() }));
// The embed allow-list (KT-1115) listens on the WebSocket; no socket here.
vi.mock('../../hooks/useWebSocket', () => ({ useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })) }));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    locale: 'fr',
    t: (key: string, ...args: (string | number)[]) => args.length > 0 ? `${key}:${args.join(',')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}:${[count, ...args].join(',')}`,
  }),
}));
vi.mock('../../lib/live-page-sandbox', async importOriginal => ({
  ...await importOriginal<Record<string, unknown>>(),
  createLivePageOpenLinkRelay: vi.fn((_channel, options) => {
    actionRelay.onAction = options?.onAction;
    return linkRelay;
  }),
  requestRenderedPageHtml: vi.fn(),
}));

import { docs as docsApi, exportsApi, pages as pagesApi, workflows as workflowsApi } from '../../lib/api';
import { requestRenderedPageHtml } from '../../lib/live-page-sandbox';
import { HtmlCodeEditor, HtmlRevisionDiff } from '../../components/HtmlCodeEditor';
import { PagesPage } from '../PagesPage';
import { triggerDownload } from '../../lib/downloadBlob';


/** KT-1898 — picks an action of the header's « … » menu. */
function headerAction(label: string) {
  fireEvent.click(screen.getByTestId('live-page-header-menu'));
  fireEvent.click(within(screen.getByRole('menu')).getByRole('menuitem', { name: label }));
}

function openHeaderDetails() {
  const toggle = screen.getByTestId('live-page-header-details-toggle');
  if (toggle.getAttribute('aria-expanded') !== 'true') fireEvent.click(toggle);
}

// KT-1893 — refresh and "select several" live in the list bar's "…" menu.
function chooseListMenu(name: string) {
  fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

/** KT-1895 — "…" > Select, the one way into the bulk selection. */
function enterSelection() {
  fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
  fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
}

function getCanonicalPageRow(title: string): HTMLElement {
  const section = document.querySelector('[data-section-id="projects"]') as HTMLElement;
  return within(section).getByLabelText(new RegExp(`pages\\.(?:open|select):${title}`));
}

beforeEach(() => {
  // Call history must not carry over from the spec that ran before.
  vi.clearAllMocks();
  vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  localStorage.removeItem('kronn:pageNavigation');
  localStorage.removeItem('kronn:pageCollapsedSections');
  linkRelay.connect.mockClear();
  linkRelay.dispose.mockClear();
  actionRelay.onAction = null;
  vi.mocked(pagesApi.list).mockResolvedValue([page]);
  vi.mocked(pagesApi.get).mockResolvedValue(detail);
  vi.mocked(pagesApi.data).mockResolvedValue({ page, full: null, datasets: [] });
  vi.mocked(pagesApi.revisions).mockResolvedValue([detail.revision, legacyRevision].map(summarize));
  vi.mocked(pagesApi.revision).mockImplementation(async (_id, revisionId) =>
    [detail.revision, legacyRevision, archivedRevision].find(revision => revision.id === revisionId)!);
  vi.mocked(pagesApi.workflows).mockResolvedValue([{ id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] }]);
  vi.mocked(pagesApi.publications).mockResolvedValue(publications);
  vi.mocked(pagesApi.discussions).mockResolvedValue([]);
  vi.mocked(pagesApi.actions).mockResolvedValue([]);
  vi.mocked(pagesApi.update).mockImplementation(async (_id, request) => ({
    ...detail,
    title: request.title ?? detail.title,
    pinned: request.pinned ?? detail.pinned,
    archived: request.archived ?? detail.archived,
  }));
  vi.mocked(pagesApi.delete).mockResolvedValue(undefined);
  vi.mocked(pagesApi.updateHtml).mockResolvedValue({ ...detail.revision, id: 'rev-3', revision: 3 });
  vi.mocked(docsApi.generatePdf).mockResolvedValue({ path: '/tmp/adobe-signals.pdf', download_url: '/api/docs/file/page-1/adobe-signals.pdf', size_bytes: 123 });
  vi.mocked(docsApi.generateDocx).mockResolvedValue({ path: '/tmp/adobe-signals.docx', download_url: '/api/docs/file/page-1/adobe-signals.docx', size_bytes: 456 });
  vi.mocked(docsApi.generateCsv).mockResolvedValue({ path: '/tmp/adobe-signals-summary.csv', download_url: '/api/docs/file/page-1/adobe-signals-summary.csv', size_bytes: 42 });
  vi.mocked(requestRenderedPageHtml).mockResolvedValue({
    html: '<html><body>Rendered report</body></html>',
    pageImages: ['data:image/png;base64,cGFnZQ=='], missing: [],
  });
  vi.mocked(workflowsApi.triggerStream).mockImplementation(async (_id, _onStart, _onStep, onDone) => {
    onDone({ status: 'Completed' });
  });
});

afterEach(() => {
  localStorage.removeItem('kronn:pageNavigation');
  localStorage.removeItem('kronn:pageCollapsedSections');
  vi.unstubAllGlobals();
});

describe('PagesPage', () => {
  it('downloads the portable bundle exactly once for synchronous clicks', async () => {
    const bundle = { kind: 'kronn.artifact', version: 1, artifact: { html: '<h1>Équipe</h1>' } };
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue(bundle as never);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    const button = screen.getByRole('button', { name: 'pages.exportArtifact' });
    act(() => { button.click(); button.click(); });
    await waitFor(() => expect(triggerDownload).toHaveBeenCalled());
    expect(pagesApi.exportArtifact).toHaveBeenCalledTimes(1);
    expect(pagesApi.exportArtifact).toHaveBeenCalledWith(page.id, []);
    const [filename, blob] = vi.mocked(triggerDownload).mock.calls.at(-1)!;
    expect(filename).toBe('adobe-signals.zip');
    expect(JSON.parse(await blob.text())).toEqual(bundle);
  });

  it('says the Artifact export happened (KT-2324)', async () => {
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue({ kind: 'kronn.artifact', version: 1, artifact: { html: '<h1>A</h1>' } } as never);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalled());
    expect(await screen.findByText('pages.exportDone:Adobe Signals')).toBeInTheDocument();
  });

  it('says up front that the Artifact\'s workflows are disabled and offers one review (KT-2324)', async () => {
    const disabled = (id: string, name: string) => ({
      id, name, project_id: null, trigger: { type: 'Manual' as const }, reason: 'imported' as const,
      disabled_at: page.created_at, disabled_by: 'import', summary: 'imported from an artifact',
      enabled: false, pending_lines: [], unlisted_approvals: 0, sub_workflow_ids: [],
    });
    const offer: LivePageAction = {
      id: 'page-action:page-1:add', live_page_id: 'page-1', live_page_revision_id: 'rev-2',
      action_ref: 'add', kind: 'workflow', target_id: 'wf-add', target_name: 'Ma Todo — ajouter',
      project_id: null, project_name: null, state: 'proposed', shared_run_id: null, values: [],
      result_discussion_id: null, deep_link: null, diagnostic: null, launched_at: null,
      finished_at: null, created_at: page.created_at, updated_at: page.updated_at, stale_source: false, binding_key: null,
    };
    vi.mocked(pagesApi.actions).mockResolvedValue([offer]);
    vi.mocked(workflowsApi.autoDisabled).mockResolvedValue([
      disabled('wf-1', 'Adobe cron'), disabled('wf-add', 'Ma Todo — ajouter'), disabled('wf-other', 'Elsewhere'),
    ]);
    vi.stubGlobal('confirm', vi.fn(() => true));
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const notice = await screen.findByTestId('disabled-workflows-review');
    expect(within(notice).getByTestId('auto-disabled-banner')).toHaveTextContent('pages.disabledWorkflows.banner:2');
    expect(workflowsApi.reenable).not.toHaveBeenCalled();
    fireEvent.click(within(notice).getByRole('button', { name: 'wf.autoDisabled.reviewAndEnable' }));
    vi.mocked(workflowsApi.autoDisabled).mockResolvedValue([]);
    fireEvent.click(within(notice).getByRole('button', { name: 'wf.autoDisabled.reenableAll' }));
    // Asked in the app's dialog, never the native confirm.
    const dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByRole('button', { name: 'wf.autoDisabled.reenableAll' }));
    await waitFor(() => expect(workflowsApi.reenable).toHaveBeenCalledWith(['wf-1', 'wf-add']));
    await waitFor(() => expect(screen.queryByTestId('disabled-workflows-review')).toBeNull());
    expect(await screen.findByRole('status')).toHaveTextContent('wf.autoDisabled.reenabled:2');
  });

  it('ignores a late revision answer so the comparison matches the last pick', async () => {
    let answerLegacy: (revision: LivePageRevision) => void = () => {};
    vi.mocked(pagesApi.revisions).mockResolvedValue([detail.revision, legacyRevision, archivedRevision].map(summarize));
    vi.mocked(pagesApi.revision).mockImplementation((_id, revisionId) => revisionId === 'rev-1'
      ? new Promise(resolve => { answerLegacy = resolve; })
      : Promise.resolve(archivedRevision));
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.editHtml');
    const picker = screen.getByLabelText('pages.compareRevision');
    fireEvent.change(picker, { target: { value: 'rev-1' } });
    fireEvent.change(picker, { target: { value: 'rev-0' } });
    expect(await screen.findByTestId('live-page-html-diff')).toHaveTextContent('Adobe archived');
    await act(async () => { answerLegacy(legacyRevision); });
    expect(screen.getByTestId('live-page-html-diff')).toHaveTextContent('Adobe archived');
    expect(screen.getByRole('button', { name: /pages.restoreRevision:0/ })).toBeEnabled();
  });

  it('restores an older revision with its files', async () => {
    const file = (path: string, sha256: string) => ({ path, sha256, media_type: 'text/css', size_bytes: 3 });
    const older = { ...legacyRevision, files: [file('a.css', 'one'), file('old.css', 'x')] };
    vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, revision: { ...detail.revision, files: [file('a.css', 'two')] } });
    vi.mocked(pagesApi.revisions).mockResolvedValue([detail.revision, older].map(summarize));
    vi.mocked(pagesApi.revision).mockResolvedValue(older);
    vi.mocked(pagesApi.updateHtml).mockResolvedValue({ ...older, id: 'rev-3' });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.editHtml');
    fireEvent.change(screen.getByLabelText('pages.compareRevision'), { target: { value: older.id } });
    const files = await screen.findByRole('region', { name: 'pages.files.title' });
    expect(files).toHaveTextContent('a.css pages.files.changed');
    expect(files).toHaveTextContent('old.css pages.files.removed');
    fireEvent.click(screen.getByRole('button', { name: /pages.restoreRevision/ }));
    expect(screen.getByText(/pages.files.restored/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'pages.saveRevision' }));
    await waitFor(() => expect(pagesApi.updateHtml).toHaveBeenCalledWith(detail.id, {
      html: older.html, created_by_agent: null, base_revision_id: detail.revision.id, from_revision_id: older.id,
    }));
  });

  it('clears the pick when its revision cannot be loaded', async () => {
    vi.mocked(pagesApi.revisions).mockResolvedValue([detail.revision, legacyRevision, archivedRevision].map(summarize));
    vi.mocked(pagesApi.revision).mockImplementation(async (_id, revisionId) => {
      if (revisionId === 'rev-0') throw new Error('revision gone');
      return legacyRevision;
    });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.editHtml');
    const picker = screen.getByLabelText('pages.compareRevision');
    fireEvent.change(picker, { target: { value: 'rev-1' } });
    expect(await screen.findByTestId('live-page-html-diff')).toHaveTextContent('Adobe legacy');
    fireEvent.change(picker, { target: { value: 'rev-0' } });
    await waitFor(() => expect(picker).toHaveValue(''));
    expect(screen.queryByTestId('live-page-html-diff')).toBeNull();
    expect(await screen.findByText('revision gone')).toBeInTheDocument();
  });

  it('grades the HTML weight in the header and badges a heavy page in the list', async () => {
    const heavy = { ...page, html_size_bytes: 5 * 1024 * 1024 };
    vi.mocked(pagesApi.list).mockResolvedValue([heavy]);
    vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, html_size_bytes: heavy.html_size_bytes });
    render(<PagesPage />);
    const pill = await screen.findByLabelText('pages.htmlWeight.veryHeavy:5 Mo');
    expect(pill).toHaveAttribute('data-weight', 'very-heavy');
    expect(document.querySelector('.live-pages-weight-badge[data-weight="very-heavy"]')).toHaveTextContent('5 Mo');
  });

  it('grades the weight of the datasets a workflow publishes, in the header and per dataset (KT-1525)', async () => {
    vi.mocked(pagesApi.get).mockResolvedValue({
      ...detail,
      datasets: [
        ...detail.datasets,
        {
          id: 'dataset-jira', page_id: page.id, name: 'jira_issues', kind: 'time_series',
          current: null, schema: null, max_points: 50_000, max_age_days: null, updated_at: page.updated_at,
          points: [{ id: 'p1', dataset_id: 'dataset-jira', observed_at: page.updated_at, payload: { issues: [] }, workflow_run_id: 'run-1' }],
          data_size_bytes: 300 * 1024,
        },
      ],
    });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    // The Page total (summary 1.5 KB + 300 KB) is heavy: warned in the header, like the HTML.
    const header = (await screen.findAllByTestId('dataset-weight-badge'))[0];
    expect(header).toHaveAttribute('data-weight', 'heavy');
    expect(header.getAttribute('aria-label')).toBe('pages.datasetWeight.heavy:pages.datasetWeight.total,302 Ko');
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    const datasets = within(await screen.findByTestId('live-page-sync-datasets'));
    // Only the heavy dataset carries a badge, named; the light one stays plain.
    const badges = datasets.getAllByTestId('dataset-weight-badge');
    expect(badges).toHaveLength(1);
    expect(badges[0].getAttribute('aria-label')).toBe('pages.datasetWeight.heavy:jira_issues,300 Ko');
    expect(badges[0].closest('li')).toHaveTextContent('jira_issues');
  });

  it('shows no dataset warning for a light page', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    expect(screen.queryByTestId('dataset-weight-badge')).toBeNull();
  });

  it('shows a light page in green without a list badge', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    openHeaderDetails();
    const pill = await screen.findByLabelText('pages.htmlWeight.ok:31 o');
    expect(pill).toHaveAttribute('data-weight', 'ok');
    expect(document.querySelector('.live-pages-weight-badge')).toBeNull();
  });

  it('says which secrets the exported bundle masked', async () => {
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue({ kind: 'kronn.artifact', version: 1, redacted_fields: [
      { kind: 'quick_api', resource_id: 'qa', name: 'Metrics', field: 'api_headers.Authorization' },
    ] } as never);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    fireEvent.click(await screen.findByTestId('export-cited-download'));
    expect(await screen.findByTestId('artifact-export-redacted')).toHaveTextContent('imp.exportRedacted');
  });

  // KT-1820 — the values leave only when ticked, and the format shown is kept once the file left.
  it('asks what leaves of the data, then keeps the format that was shown', async () => {
    vi.mocked(triggerDownload).mockClear();
    vi.mocked(exportsApi.acceptFormats).mockClear();
    const bundle = { kind: 'kronn.artifact', version: 1, artifact: { datasets: [{ name: 'sales' }] } };
    const sales = { page_id: 'page-1', page_title: 'Board', dataset: 'sales', kind: 'snapshot' as const, declared: false, seen: 'seen-1',
      filled: true, points: 0, bytes: 20, values: false, fields: [{ path: 'total', types: ['integer'], map: false }] };
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue(bundle as never);
    vi.mocked(exportsApi.preview).mockImplementation(async request => ({ choices: [], opened: [], not_listed: 0, kept: [], approval: '',
      enrolled: true, filename: 'board.json', content: JSON.stringify({ ...bundle, values: request.data?.[0]?.values ?? false }),
      data: [{ ...sales, values: request.data?.[0]?.values ?? false }] }));
    onTestFinished(() => { vi.mocked(pagesApi.exportArtifact).mockReset(); });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    expect(await screen.findByTestId('export-data-values')).not.toBeChecked();
    await act(async () => { fireEvent.click(screen.getByTestId('export-data-values')); });
    expect(screen.getByTestId('export-data-values')).toBeChecked();
    expect(exportsApi.acceptFormats).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByTestId('export-cited-download')); });
    expect(await (vi.mocked(triggerDownload).mock.calls[0]?.[1] as Blob).text()).toContain('"values":true');
    expect(exportsApi.acceptFormats).toHaveBeenCalledWith({ formats: [
      { seen: 'seen-1', choice: { page_id: 'page-1', dataset: 'sales', values: true, maps: [] } }] });
  });

  it('sums up what the bundle carries for its citations before it downloads (KT-2206)', async () => {
    vi.mocked(triggerDownload).mockClear();
    const cited = [{ kind: 'workflow', id: '4339ea95-0000-4000-8000-000000000001', name: 'Jira read', included: true,
      missing: false, named_in: [{ workflow_id: 'wf-1', owner: 'Refresh', step: 'call' }] }];
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue({ kind: 'kronn.artifact', version: 1, cited } as never);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    const dialog = await screen.findByTestId('export-cited');
    expect(dialog).toHaveTextContent('Jira read');
    expect(triggerDownload).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(triggerDownload).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    fireEvent.click(await screen.findByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(vi.mocked(triggerDownload).mock.calls[0][0]).toBe('adobe-signals.zip');
    expect(screen.queryByTestId('export-cited')).toBeNull();

    // A removed row: the bundle is built again without it, the summary shows
    // what the server built, and that file downloads.
    vi.mocked(triggerDownload).mockClear();
    vi.mocked(pagesApi.exportArtifact).mockClear();
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    const removed = { kind: 'kronn.artifact', version: 1, cited: [{ ...cited[0], included: false }] };
    vi.mocked(pagesApi.exportArtifact).mockResolvedValueOnce(removed as never);
    fireEvent.click(await screen.findByRole('button', { name: 'exp.cited.removeNamed:Jira read' }));
    expect(await screen.findByTestId('export-cited-warning')).toHaveTextContent('exp.cited.removedWarning:1');
    expect(vi.mocked(pagesApi.exportArtifact).mock.calls.at(-1)?.[1]).toEqual([cited[0].id]);
    fireEvent.click(screen.getByTestId('export-cited-download'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledTimes(1));
    expect(await (vi.mocked(triggerDownload).mock.calls[0][1] as Blob).text()).toBe(JSON.stringify(removed));
    expect(pagesApi.exportArtifact).toHaveBeenCalledTimes(2);
  });

  // KT-2580 — a masked value of the bundle, kept from its row: the server writes that file.
  it('downloads the bundle that keeps the value the user ticks (KT-2580)', async () => {
    vi.mocked(triggerDownload).mockClear();
    const masked = { kind: 'kronn.artifact', version: 1, redacted_fields: [
      { kind: 'workflow_step', resource_id: 'wf-alert', name: 'Alerter › ping', field: 'notify_config.url' },
    ] };
    const offer = { choices: [{ id: 'one', kind: 'workflow_step', resource_id: 'wf-alert', name: 'Alerter › ping',
      field: 'notify_config.url', step: 1, rollback: false, before: '', after: '' }],
    opened: [], not_listed: 0, kept: [] as string[], approval: 'none', enrolled: true,
    filename: 'adobe-signals.kronn-artifact.json', content: JSON.stringify(masked), data: [] };
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue(masked as never);
    vi.mocked(exportsApi.preview).mockImplementation(async request => (
      { ...offer, kept: request.keep ?? [], approval: `for:${(request.keep ?? []).join()}` }));
    const kept = { filename: 'adobe-signals.kronn-artifact.json', blob: new Blob(['{}']) };
    vi.mocked(exportsApi.kept).mockResolvedValue(kept);
    onTestFinished(() => { vi.mocked(pagesApi.exportArtifact).mockReset(); });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    expect(await screen.findByTestId('export-cited')).toHaveTextContent('exp.keep.dialogTitle:1');
    await act(async () => { fireEvent.click(screen.getByTestId('export-keep-tick')); });
    expect(screen.getByTestId('export-cited')).toHaveTextContent('exp.keep.dialogTitleKept:1');
    await act(async () => { fireEvent.click(screen.getByTestId('export-cited-download')); });
    expect(exportsApi.kept).toHaveBeenCalledWith(
      { kind: 'page', id: page.id, exclude: [], include: [], keep: ['one'], data: [] }, 'for:one', kept.filename);
    expect(vi.mocked(triggerDownload).mock.calls).toEqual([['adobe-signals.zip', kept.blob]]);
  });

  it('drops a rebuild that lands after Cancel, and shows a failed one in the summary (KT-2206)', async () => {
    vi.mocked(triggerDownload).mockClear();
    const cited = [{ kind: 'workflow', id: '4339ea95-0000-4000-8000-000000000001', name: 'Jira read', included: true,
      missing: false, named_in: [{ workflow_id: 'wf-1', owner: 'Refresh', step: 'call' }] }];
    vi.mocked(pagesApi.exportArtifact).mockResolvedValue({ kind: 'kronn.artifact', version: 1, cited } as never);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    let land: (value: unknown) => void = () => {};
    vi.mocked(pagesApi.exportArtifact).mockReturnValueOnce(new Promise(resolve => { land = resolve; }) as never);
    fireEvent.click(await screen.findByRole('button', { name: 'exp.cited.removeNamed:Jira read' }));
    expect(screen.getByRole('status')).toHaveTextContent('exp.cited.updating');
    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
    expect(screen.queryByTestId('export-cited')).toBeNull();
    await act(async () => { land({ kind: 'kronn.artifact', version: 1, cited: [{ ...cited[0], included: false }] }); });
    expect(screen.queryByTestId('export-cited')).toBeNull();

    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    vi.mocked(pagesApi.exportArtifact).mockRejectedValueOnce(new Error('Network down'));
    fireEvent.click(await screen.findByRole('button', { name: 'exp.cited.removeNamed:Jira read' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('exp.cited.failed');
    expect(screen.getByTestId('export-cited')).toBeInTheDocument();
    expect(triggerDownload).not.toHaveBeenCalled();
  });

  it('drops an export answer that lands after the summary it would replace was cancelled (KT-2206)', async () => {
    vi.mocked(triggerDownload).mockClear();
    const cited = [{ kind: 'workflow', id: '4339ea95-0000-4000-8000-000000000001', name: 'Jira read', included: true,
      missing: false, named_in: [{ workflow_id: 'wf-1', owner: 'Refresh', step: 'call' }] }];
    vi.mocked(pagesApi.exportArtifact).mockResolvedValueOnce({ kind: 'kronn.artifact', version: 1, cited } as never);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact' }));
    await screen.findByTestId('export-cited');
    // The summary is modal and a second export is refused while one runs, so
    // only a click behind the summary starts another export now; its answer
    // still counts only while it is the latest request.
    let land: (value: unknown) => void = () => {};
    vi.mocked(pagesApi.exportArtifact).mockReturnValueOnce(new Promise(resolve => { land = resolve; }) as never);
    fireEvent.click(screen.getByRole('button', { name: 'pages.exportArtifact', hidden: true }));
    expect(pagesApi.exportArtifact).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
    expect(screen.queryByTestId('export-cited')).toBeNull();
    await act(async () => { land({ kind: 'kronn.artifact', version: 1, cited }); });
    expect(screen.queryByTestId('export-cited')).toBeNull();
    expect(triggerDownload).not.toHaveBeenCalled();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('offers an import even when no Artifact exists', async () => {
    vi.mocked(pagesApi.list).mockResolvedValue([]);
    render(<PagesPage />);
    // KT-1897 — the list's first use offers it, as the list's + does.
    const first = (await screen.findByText('pages.empty')).closest('.ui-empty-state') as HTMLElement;
    expect(first).toHaveAttribute('data-kind', 'firstUse');
    expect(first).toHaveTextContent('pages.emptyDescription');
    fireEvent.click(within(first).getByRole('button', { name: 'pages.import.title' }));
    expect(await screen.findByRole('dialog', { name: 'pages.import.title' })).toBeInTheDocument();
    expect(pagesApi.importArtifact).not.toHaveBeenCalled();
  });

  it('links an Artifact to its exact source message even in standalone mode', async () => {
    vi.mocked(pagesApi.discussions).mockResolvedValue([{
      discussion_id: 'source-disc', title: 'Original discussion', relation: 'created_from',
      archived: false, source_message_id: 'source-message',
    }]);
    render(<PagesPage />);
    const link = await screen.findByRole('link', { name: 'Original discussion · pages.sourceMessage' });
    expect(link).toHaveAttribute('href', `${window.location.origin}/discussions/source-disc?message=source-message`);
    expect(link).toHaveAttribute('target', '_blank');
    expect(link).toHaveAttribute('rel', 'noopener noreferrer');
  });

  it('opens the shared native action card from a sandbox intention', async () => {
    const pageAction: LivePageAction = {
      id: 'page-action:page-1:refresh', live_page_id: 'page-1', live_page_revision_id: 'rev-2',
      action_ref: 'refresh', kind: 'workflow', target_id: 'wf-1', target_name: 'Refresh report',
      project_id: null, project_name: null, state: 'proposed', shared_run_id: null,
      values: [{
        name: 'scope', label: 'Scope', placeholder: 'weekly', description: null, required: false,
        allow_manual_override: false, provenance: 'user_input',
      }],
      result_discussion_id: null, deep_link: null, diagnostic: null, launched_at: null,
      finished_at: null, created_at: page.created_at, updated_at: page.updated_at, stale_source: false, binding_key: null,
    };
    vi.mocked(pagesApi.actions).mockResolvedValue([pageAction]);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    const click = () => act(() => actionRelay.onAction?.({
      actionRef: 'refresh', bindings: {},
      anchor: { left: 24, top: 40, width: 120, height: 32 },
    }));
    // KT-1903 — the shared ThreadCard, pending and therefore always open: no fold toggle.
    const expectOpenCard = () => {
      const card = screen.getByTestId(`live-page-action-${pageAction.id}`);
      expect(card).toHaveAttribute('data-kind', 'action');
      expect(card).toHaveAttribute('data-state', 'pending');
      expect(card).toHaveAttribute('data-detail', 'proposed');
      expect(within(card).getByRole('heading', { name: /Refresh report/ })).toBeInTheDocument();
      expect(within(card).queryByTestId('thread-card-disclosure')).not.toBeInTheDocument();
      expect(within(card).getByTestId('action-card-launch')).toBeVisible();
      expect(within(card).getByTestId('action-card-cancel')).toBeVisible();
      return card;
    };

    click();
    await screen.findByTestId(`live-page-action-${pageAction.id}`);
    const card = expectOpenCard();
    fireEvent.change(within(card).getByPlaceholderText('disc.action.placeholderExample:weekly'), {
      target: { value: 'monthly' },
    });

    // A second click on the same CTA closes its card; the next one is a new
    // intention and remounts a fresh form, so what was typed cannot leak into it.
    click();
    expect(screen.queryByTestId(`live-page-action-${pageAction.id}`)).not.toBeInTheDocument();
    click();
    expect(within(expectOpenCard()).getByPlaceholderText('disc.action.placeholderExample:weekly')).toHaveValue('');
  });

  it('keeps an open card and what was typed in it across two auto-refreshes', async () => {
    const pageAction: LivePageAction = {
      id: 'page-action:page-1:frame', live_page_id: 'page-1', live_page_revision_id: 'rev-2',
      action_ref: 'frame', kind: 'workflow', target_id: 'wf-1', target_name: 'Frame ticket',
      project_id: null, project_name: null, state: 'proposed', shared_run_id: null,
      values: [{
        name: 'banc', label: 'Banc', placeholder: 'ollama', description: null, required: false,
        allow_manual_override: false, provenance: 'user_input',
      }],
      result_discussion_id: null, deep_link: null, diagnostic: null, launched_at: null,
      finished_at: null, created_at: page.created_at, updated_at: page.updated_at, stale_source: false, binding_key: null,
    };
    vi.mocked(pagesApi.actions).mockResolvedValue([pageAction]);
    vi.useFakeTimers();
    try {
      render(<PagesPage />);
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      act(() => actionRelay.onAction?.({
        actionRef: 'frame', bindings: {},
        anchor: { left: 24, top: 40, width: 120, height: 32 },
      }));
      const field = screen.getByPlaceholderText('disc.action.placeholderExample:ollama');
      fireEvent.change(field, { target: { value: 'litellm' } });

      vi.mocked(pagesApi.actions).mockClear();
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });

      expect(pagesApi.actions).toHaveBeenCalledTimes(2);
      expect(screen.getByTestId(`live-page-action-${pageAction.id}`)).toBeInTheDocument();
      expect(screen.getByPlaceholderText('disc.action.placeholderExample:ollama')).toHaveValue('litellm');

      // A refresh that no longer offers the action closes its card.
      vi.mocked(pagesApi.actions).mockResolvedValue([]);
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      expect(screen.queryByTestId(`live-page-action-${pageAction.id}`)).not.toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('fails closed on an action removed from the current Page revision', async () => {
    vi.mocked(pagesApi.actions).mockResolvedValue([]);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    act(() => actionRelay.onAction?.({
      actionRef: 'ghost', bindings: {},
      anchor: { left: 24, top: 40, width: 120, height: 32 },
    }));

    expect(await screen.findByRole('alert')).toHaveTextContent('disc.action.unavailablePageAction');
    expect(screen.queryByTestId(/^live-page-action-/)).not.toBeInTheDocument();
  });

  it('keeps the historical responsive sidebar classes on the shared shell', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    expect(screen.getByRole('complementary', { name: 'pages.title' }))
      .toHaveClass('disc-sidebar', 'live-pages-list');
    expect(document.querySelector('.live-pages-viewer-header'))
      .toHaveClass('ui-detail-header', 'collection-detail-header');
  });

  it('keeps the Page id next to the title, apart from the header buttons (KT-1141, KT-1530, KT-1898)', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const header = document.querySelector('.live-pages-viewer-header')!;
    // Visible without opening anything: right after the title, never behind Details.
    const idPill = header.querySelector('.ui-header-title-row .copy-id-pill');
    expect(idPill).not.toBeNull();
    expect(document.getElementById('live-page-side-panel')).toBeNull();
    expect(idPill).toHaveClass('live-pages-id-pill');
    expect(idPill).toHaveAttribute('title', expect.stringContaining('pages.copyId'));
    expect(idPill!.closest('.ui-header-actions')).toBeNull();

    const css = readFileSync(resolve(__dirname, '../PagesPage.css'), 'utf8');
    const rule = (selector: string) => [...css.matchAll(new RegExp(`(?:^|\\n)${selector.replace(/[.*]/g, '\\$&')}\\s*\\{([^}]*)\\}`, 'g'))]
      .map(match => match[1]).join(';');
    expect(rule('.live-pages-id-pill span')).toContain('text-overflow: ellipsis');
  });

  it('uses the shared search field with shortcut and inline clear', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    const search = screen.getByRole('searchbox', { name: 'pages.search' });
    expect(search).toHaveClass('ui-search-field-input');
    expect(search).toHaveAttribute('aria-keyshortcuts', '/');

    fireEvent.keyDown(window, { key: '/' });
    expect(search).toHaveFocus();

    fireEvent.change(search, { target: { value: 'Adobe' } });
    const clear = screen.getByRole('button', { name: 'ui.searchField.clear' });
    expect(clear).toHaveClass('ui-search-field-clear');
    fireEvent.click(clear);
    expect(search).toHaveValue('');
  });

  it('filters the rows at once by title or slug, and keeps "favourites only" across a reload (KT-1894)', async () => {
    vi.mocked(pagesApi.list).mockResolvedValue([
      { ...page, id: 'starred', title: 'Weekly report', slug: 'weekly-report', pinned: true },
      { ...page, id: 'other', title: 'Release notes', slug: 'notes-0154' },
    ]);
    const first = render(<PagesPage />);
    const sidebar = await screen.findByRole('complementary', { name: 'pages.title' });
    await within(sidebar).findAllByText('Release notes');
    const search = within(sidebar).getByRole('searchbox', { name: 'pages.search' });

    fireEvent.change(search, { target: { value: '0154' } });
    expect(within(sidebar).queryAllByText('Weekly report')).toHaveLength(0);
    expect(within(sidebar).getAllByText('Release notes').length).toBeGreaterThan(0);
    fireEvent.change(search, { target: { value: '' } });

    fireEvent.click(within(sidebar).getByRole('button', { name: 'collection.filters' }));
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    expect(within(sidebar).queryAllByText('Release notes')).toHaveLength(0);
    first.unmount();

    render(<PagesPage />);
    const reloaded = await screen.findByRole('complementary', { name: 'pages.title' });
    await within(reloaded).findAllByText('Weekly report');
    expect(within(reloaded).queryAllByText('Release notes')).toHaveLength(0);
    expect(within(reloaded).getByRole('group', { name: 'collection.activeFilters' })).toHaveTextContent('collection.favoritesOnly');
  });

  it('collapses to the shared Discussions-style rail and reopens the sidebar', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const collapse = screen.getByRole('button', { name: 'collection.closeCollection' });
    expect(collapse).toHaveClass('collection-shell-collapse-button');
    fireEvent.click(collapse);
    expect(screen.queryByRole('complementary', { name: 'pages.title' })).toBeNull();
    const rail = screen.getByRole('button', { name: 'collection.openCollection' });
    expect(rail).toHaveClass('collection-shell-sidebar-rail');
    fireEvent.click(rail);
    expect(screen.getByRole('complementary', { name: 'pages.title' })).toBeInTheDocument();
  });

  // KT-1899 — one solid button per screen: Import while no Artifact is open, Open (or Sync) on one.
  it('shows the nothing-open state\'s Import as the one solid button while no Artifact is open', async () => {
    vi.mocked(pagesApi.list).mockResolvedValue([]);
    render(<PagesPage />);
    const nothing = (await screen.findByText('pages.selectTitle')).closest('.ui-empty-state') as HTMLElement;
    expect(nothing).toHaveAttribute('data-kind', 'nothingSelected');
    expect(nothing).toHaveTextContent('pages.selectDescription');
    // KT-1897 — the list's + stays neutral beside it.
    expect(expectOnePrimary('pages.import.title')).toBe(within(nothing).getByRole('button', { name: 'pages.import.title' }));
    expect(document.querySelector('.collection-shell-create')).toHaveAttribute('data-variant', 'neutral');
    fireEvent.click(within(nothing).getByRole('button', { name: 'pages.import.title' }));
    expect(await screen.findByRole('dialog', { name: 'pages.import.title' })).toBeInTheDocument();
  });

  it('shows Open as the viewer\'s one solid button for an Artifact refreshed on its own', async () => {
    const workflows = [{ id: 'wf-1', trigger_type: 'cron' }] as WorkflowSummary[];
    render(<PagesPage workflows={workflows} />);
    await screen.findByTestId('live-page-frame');
    await waitFor(() => expect(pagesApi.workflows).toHaveBeenCalled());
    expectOnePrimary(`pages.openInNewTab:${page.title}`);
    expect(screen.getByTestId('live-page-refresh-menu')).toHaveAttribute('data-variant', 'neutral');
    expect(screen.getByRole('button', { name: 'pages.import.title' })).toHaveAttribute('data-variant', 'neutral');
  });

  it('puts Sync in Open\'s place for an Artifact whose workflows only run by hand', async () => {
    const workflows = [{ id: 'wf-1', trigger_type: 'manual' }] as WorkflowSummary[];
    render(<PagesPage workflows={workflows} />);
    await screen.findByTestId('live-page-frame');
    await waitFor(() => expect(screen.getByTestId('live-page-refresh-menu')).toHaveAttribute('data-variant', 'primary'));
    expectOnePrimary('pages.syncAction');
  });

  it('reloads the Page list from the list bar\u2019s \u00ab \u2026 \u00bb menu', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    vi.mocked(pagesApi.list).mockClear();

    chooseListMenu('pages.refresh');

    await waitFor(() => expect(pagesApi.list).toHaveBeenCalledOnce());
  });

  // KT-736: the mount effect used to depend on `refresh`, whose identity
  // changes with `selectedId` — so it re-fired (and doubled the GET) on
  // mount and on every page switch, on top of the 30s auto-refresh timer.
  it('fetches the Page detail exactly once per 30s auto-refresh cycle', async () => {
    vi.useFakeTimers();
    try {
      // Earlier specs in this file may still have an unresolved fetch chain
      // recorded on this shared mock; start the count from this render only.
      vi.mocked(pagesApi.get).mockClear();
      render(<PagesPage />);
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      expect(pagesApi.get).toHaveBeenCalledTimes(1);

      // KT-1819: the timer compares the revision; it never re-reads the Page.
      vi.mocked(pagesApi.get).mockClear();
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      expect(pagesApi.data).toHaveBeenCalledTimes(1);
      expect(pagesApi.data).toHaveBeenLastCalledWith('page-1', 3, 'rev-2');

      await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
      expect(pagesApi.data).toHaveBeenCalledTimes(2);
      expect(pagesApi.get).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it('reads only the dataset a publication changed, and keeps the others', async () => {
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    const kept = { ...detail.datasets[0], id: 'dataset-2', name: 'kept', current: { untouched: true } };
    vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, datasets: [detail.datasets[0], kept] });
    render(<PagesPage />);
    const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
    const post = vi.spyOn(frame.contentWindow!, 'postMessage');
    vi.mocked(pagesApi.get).mockClear();
    vi.mocked(pagesApi.data).mockResolvedValue({
      page: { ...page, data_revision: 4 },
      full: null,
      datasets: [{ ...detail.datasets[0], current: { total: 99 } }],
    });

    const handlers = vi.mocked(useWebSocket).mock.calls.map(([handler]) => handler);
    await act(async () => {
      handlers.forEach(handler => handler({ type: 'live_page_data_changed', page_id: 'page-1', data_revision: 4 }));
    });

    // The frame gets the whole snapshot, as after a full read.
    await waitFor(() => expect(post).toHaveBeenCalledWith(expect.objectContaining({
      type: 'kronn:page-data',
      data: expect.objectContaining({
        page: expect.objectContaining({ data_revision: 4 }),
        datasets: {
          summary: { kind: 'snapshot', current: { total: 99 }, points: [] },
          kept: { kind: 'snapshot', current: { untouched: true }, points: [] },
        },
      }),
    }), '*'));
    expect(pagesApi.data).toHaveBeenCalledWith('page-1', 3, 'rev-2');
    expect(pagesApi.get).not.toHaveBeenCalled();
  });

  it('words the sync panel for what the journal holds: publications that changed data', async () => {
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      // Publishes identical data: it runs, and leaves no journal entry.
      { id: 'wf-quiet', name: 'Quiet cron', enabled: true, step_names: ['publish'] },
    ]);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    const workflows = within(screen.getByTestId('live-page-sync-workflows'));
    expect(workflows.getByText(/^pages\.workflowLastChange/)).toBeInTheDocument();
    expect(workflows.getByText('pages.workflowNoRecentChange')).toBeInTheDocument();
    expect(within(screen.getByTestId('live-page-sync-history')).getByText('pages.recentChangesHint')).toBeInTheDocument();
    // The words themselves: a change, never "no publication" under a fresh "Synced".
    for (const [locale, change] of [[en, /change/i], [fr, /change|modifi/i], [es, /cambi/i], [zh, /更改/]] as const) {
      for (const key of ['pages.workflowLastChange', 'pages.workflowNoRecentChange', 'pages.recentChangesHint']) {
        expect(locale[key]).toMatch(change);
      }
    }
  });

  describe('answers out of order (KT-1819)', () => {
    function deferred<T>() {
      let resolve!: (value: T) => void;
      let reject!: (cause: Error) => void;
      const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
      return { promise, resolve, reject };
    }
    const other: LivePage = { ...page, id: 'page-2', title: 'Second', slug: 'second' };
    const otherDetail: LivePageDetail = {
      ...detail, ...other,
      revision: { ...detail.revision, id: 'rev-b', page_id: other.id, html: '<h1>Second</h1>' },
    };
    const revisionsPosted = (post: { mock: { calls: unknown[][] } }) => post.mock.calls
      .map(([message]) => message as { type?: string; data?: { page: { data_revision: number } } })
      .filter(message => message.type === 'kronn:page-data')
      .map(message => message.data!.page.data_revision);
    // The frame's own load event may post the revision first shown after the
    // spy is in place: what counts is everything from the first newer one on.
    const postedSinceNewer = (post: { mock: { calls: unknown[][] } }) => {
      const revisions = revisionsPosted(post);
      const first = revisions.findIndex(revision => revision !== page.data_revision);
      return first < 0 ? [] : revisions.slice(first);
    };
    const publish = async (revision: number, pageId = page.id) => {
      const { useWebSocket } = await import('../../hooks/useWebSocket');
      const handlers = vi.mocked(useWebSocket).mock.calls.map(([handler]) => handler);
      await act(async () => {
        handlers.forEach(handler => handler({ type: 'live_page_data_changed', page_id: pageId, data_revision: revision }));
      });
    };

    it('keeps what a publish brought when a full read started before it answers late', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      const full = deferred<LivePageDetail>();
      vi.mocked(pagesApi.get).mockClear();
      vi.mocked(pagesApi.get).mockReturnValue(full.promise);
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledTimes(1));
      vi.mocked(pagesApi.data).mockResolvedValue({ page: { ...page, data_revision: 4 }, full: null, datasets: [] });
      await publish(4);
      await waitFor(() => expect(postedSinceNewer(post)).toEqual([4]));

      // The full read was asked before the publication: it still holds revision 3.
      await act(async () => { full.resolve(detail); });

      expect(postedSinceNewer(post)).toEqual([4]);
    });

    it('shows a newly selected Page when a publish for it arrives during its first load', async () => {
      const first = deferred<LivePageDetail>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      let reads = 0;
      vi.mocked(pagesApi.get).mockImplementation(id => {
        if (id !== other.id) return Promise.resolve(detail);
        reads += 1;
        return reads === 1 ? first.promise : Promise.resolve(otherDetail);
      });
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(reads).toBe(1));
      // The publish is read and answered while the first load is still out.
      await publish(4, other.id);

      await act(async () => { first.resolve(otherDetail); });

      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
      // What the editor saves is the Page shown, with its own HTML.
      headerAction('pages.editHtml');
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>Second</h1>');
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await waitFor(() => expect(pagesApi.updateHtml).toHaveBeenCalledTimes(1));
      expect(pagesApi.updateHtml).toHaveBeenCalledWith(other.id, { html: '<h1>Second</h1>', created_by_agent: null, base_revision_id: 'rev-b' });
    });

    it('never saves the HTML of one Page into another', async () => {
      const first = deferred<LivePageDetail>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      let reads = 0;
      vi.mocked(pagesApi.get).mockImplementation(id => {
        if (id !== other.id) return Promise.resolve(detail);
        reads += 1;
        return reads === 1 ? first.promise : Promise.resolve(otherDetail);
      });
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(reads).toBe(1));
      await publish(4, other.id);
      await act(async () => { first.resolve(otherDetail); });

      // Whatever Page the editor is on, the HTML saved is that Page's own.
      await screen.findByTestId('live-page-header-menu');
    headerAction('pages.editHtml');
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await waitFor(() => expect(pagesApi.updateHtml).toHaveBeenCalledTimes(1));

      const [savedInto, saved] = vi.mocked(pagesApi.updateHtml).mock.calls[0];
      const own = savedInto === other.id ? otherDetail.revision.html : detail.revision.html;
      expect(saved.html).toBe(own);
    });

    it('opens the Page when a publish for it arrives during the very first load', async () => {
      const first = deferred<LivePageDetail>();
      vi.mocked(pagesApi.get).mockReturnValueOnce(first.promise);
      render(<PagesPage />);
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledTimes(1));
      await publish(4);

      await act(async () => { first.resolve(detail); });

      expect(await screen.findByTestId('live-page-frame')).toBeInTheDocument();
    });

    it('shows what an older read brought when the read started after it fails', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      const slow = deferred<{ page: LivePage; full: null; datasets: [] }>();
      vi.mocked(pagesApi.data).mockReturnValue(slow.promise);
      await publish(4);
      // A full reload starts after it and fails on one of its panels.
      vi.mocked(pagesApi.workflows).mockRejectedValueOnce(new Error('panel away'));
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(screen.getByText('panel away')).toBeInTheDocument());

      await act(async () => { slow.resolve({ page: { ...page, data_revision: 4 }, full: null, datasets: [] }); });

      expect(postedSinceNewer(post)).toEqual([4]);
    });

    it('keeps updating during a burst of publishes that each start before the last one answered', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      const answers = [4, 5, 6].map(() => deferred<{ page: LivePage; full: null; datasets: [] }>());
      let burst = 0;
      vi.mocked(pagesApi.data).mockImplementation(() => answers[burst].promise);
      await publish(4);
      burst = 1;
      await publish(5);
      burst = 2;
      await publish(6);

      await act(async () => { answers[0].resolve({ page: { ...page, data_revision: 4 }, full: null, datasets: [] }); });
      expect(revisionsPosted(post).at(-1)).toBe(4);
      await act(async () => { answers[1].resolve({ page: { ...page, data_revision: 5 }, full: null, datasets: [] }); });
      expect(revisionsPosted(post).at(-1)).toBe(5);
    });

    it('shows nothing new of the Page it left while the next one is still loading', async () => {
      const late = deferred<LivePageDetail>();
      const next = deferred<LivePageDetail>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      vi.mocked(pagesApi.get).mockClear();
      vi.mocked(pagesApi.get).mockImplementation(id => (id === other.id ? next.promise : late.promise));
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(page.id));
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(other.id));

      await act(async () => { late.resolve({ ...detail, title: 'Adobe late' }); });

      expect(screen.queryByRole('heading', { name: 'Adobe late' })).toBeNull();
      await act(async () => { next.resolve(otherDetail); });
      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
    });

    it('does not bring a Page back when its save ends after the user opened another', async () => {
      const saved = deferred<LivePageRevision>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      vi.mocked(pagesApi.get).mockImplementation(async id => (id === other.id ? otherDetail : detail));
      vi.mocked(pagesApi.updateHtml).mockReturnValue(saved.promise);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      headerAction('pages.editHtml');
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await waitFor(() => expect(pagesApi.updateHtml).toHaveBeenCalledTimes(1));
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
      vi.mocked(pagesApi.get).mockClear();

      await act(async () => { saved.resolve({ ...detail.revision, id: 'rev-3', revision: 3 }); });
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

      expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument();
      expect(pagesApi.get).not.toHaveBeenCalledWith(page.id);
    });

    it('polls the visible Artifact list every 10 seconds without overlapping or reloading panels', async () => {
      vi.useFakeTimers();
      const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');
      try {
        const tick = async (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
        const pending = deferred<LivePage[]>();
        render(<PagesPage />);
        await tick(0);
        vi.mocked(pagesApi.list).mockReturnValueOnce(pending.promise);
        await tick(9_999);
        expect(pagesApi.list).toHaveBeenCalledTimes(1);
        await tick(1);
        expect(pagesApi.list).toHaveBeenCalledTimes(2);
        await tick(10_000);
        expect(pagesApi.list).toHaveBeenCalledTimes(2);
        await act(async () => { pending.resolve([page, other]); });
        expect(screen.getByText('Second')).toBeInTheDocument();
        expect(pagesApi.data).not.toHaveBeenCalled();
        expect(pagesApi.get).toHaveBeenCalledTimes(1);
        visibility.mockReturnValue('hidden');
        await tick(30_000);
        expect(pagesApi.list).toHaveBeenCalledTimes(2);
        visibility.mockReturnValue('visible');
        await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
        expect(pagesApi.list).toHaveBeenCalledTimes(3);
        expect(pagesApi.data).toHaveBeenCalledTimes(1);
      } finally {
        visibility.mockRestore();
        vi.useRealTimers();
      }
    });

    it('keeps the Page the user opened while the timer was reading the library', async () => {
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      vi.mocked(pagesApi.get).mockImplementation(async id => (id === other.id ? otherDetail : detail));
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        render(<PagesPage />);
        await screen.findByTestId('live-page-frame');
        const library = deferred<LivePage[]>();
        vi.mocked(pagesApi.list).mockClear();
        vi.mocked(pagesApi.list).mockReturnValue(library.promise);
        await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
        expect(pagesApi.list).toHaveBeenCalledTimes(1);
        fireEvent.click(getCanonicalPageRow('Second'));
        await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
        vi.mocked(pagesApi.get).mockClear();

        await act(async () => { library.resolve([page, other]); });
        await act(async () => { await vi.advanceTimersByTimeAsync(10); });

        expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument();
        expect(pagesApi.get).not.toHaveBeenCalledWith(page.id);
      } finally {
        vi.useRealTimers();
      }
    });

    const agentHtml = '<h1>agent</h1>';
    const agentDetail: LivePageDetail = {
      ...detail, current_revision_id: 'rev-3', data_revision: 4,
      revision: { ...detail.revision, id: 'rev-3', revision: 3, html: agentHtml },
    };
    const agentSavesHtml = async () => {
      vi.mocked(pagesApi.data).mockResolvedValue({
        page: { ...page, current_revision_id: 'rev-3', data_revision: 4 }, full: agentDetail, datasets: [],
      });
      vi.mocked(pagesApi.get).mockResolvedValue(agentDetail);
      await publish(4);
    };

    it('opens the editor on the HTML the Page has now, not the one it was loaded with', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await agentSavesHtml();

      headerAction('pages.editHtml');

      await waitFor(() => expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue(agentHtml));
    });

    it('keeps what the user typed when the Page is reloaded under the open editor', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      headerAction('pages.editHtml');
      fireEvent.change(screen.getByLabelText('pages.htmlTitle'), { target: { value: '<h1>typed</h1>' } });
      vi.mocked(pagesApi.get).mockClear();

      chooseListMenu('pages.refresh');
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledTimes(1));
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>typed</h1>');
    });

    // Another editor saved r3 while this one was open on r2: nothing told this view.
    const anotherEditorSaved = (current: LivePageDetail = agentDetail) => {
      refusedFor(current.revision.id);
      vi.mocked(pagesApi.get).mockResolvedValue(current);
    };
    // The 409 of a save: the envelope plus the revision the Page has now.
    const refusedFor = (revisionId: string) => {
      vi.mocked(pagesApi.updateHtml).mockRejectedValueOnce(new ApiRequestError(
        'The Page HTML changed', 'conflict', { success: false, error_code: 'conflict', current_revision_id: revisionId },
      ));
    };
    // The HTML saved meanwhile has reached the view: the notice can be acted on.
    const conflictShown = async () => {
      await screen.findByText('pages.htmlChangedElsewhere');
      await waitFor(() => expect(screen.getByText('pages.htmlOverwrite')).toBeEnabled());
    };
    const typeHtml = async (html = '<h1>typed</h1>') => {
      headerAction('pages.editHtml');
      fireEvent.change(screen.getByLabelText('pages.htmlTitle'), { target: { value: html } });
    };
    const savedWith = () => vi.mocked(pagesApi.updateHtml).mock.calls.map(([, request]) => request);

    it('asks before saving over HTML the server says changed since the editor opened', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      anotherEditorSaved();

      fireEvent.click(screen.getByText('pages.saveRevision'));

      expect(await screen.findByText('pages.htmlChangedElsewhere')).toBeInTheDocument();
      expect(savedWith()).toEqual([{ html: '<h1>typed</h1>', created_by_agent: null, base_revision_id: 'rev-2' }]);
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>typed</h1>');

      // Saving over it names the revision the user was just told about.
      await conflictShown();
      vi.mocked(pagesApi.updateHtml).mockResolvedValue({ ...agentDetail.revision, id: 'rev-4', revision: 4 });
      fireEvent.click(screen.getByText('pages.htmlOverwrite'));
      await waitFor(() => expect(savedWith()).toHaveLength(2));
      expect(savedWith()[1]).toEqual({ html: '<h1>typed</h1>', created_by_agent: null, base_revision_id: 'rev-3' });
    });

    it('asks again when yet another revision lands before the user saves over the first', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      anotherEditorSaved();
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await conflictShown();
      const fourth: LivePageDetail = {
        ...agentDetail, current_revision_id: 'rev-4',
        revision: { ...agentDetail.revision, id: 'rev-4', revision: 4, html: '<h1>fourth</h1>' },
      };
      anotherEditorSaved(fourth);

      fireEvent.click(screen.getByText('pages.htmlOverwrite'));

      await waitFor(() => expect(savedWith()).toHaveLength(2));
      expect(savedWith()[1].base_revision_id).toBe('rev-3');
      // Refused again: the notice is back, the fourth revision was not overwritten.
      expect(await screen.findByText('pages.htmlChangedElsewhere')).toBeInTheDocument();
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>typed</h1>');
    });

    it('lets the user take the HTML that changed instead of saving over it', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      anotherEditorSaved();
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await conflictShown();

      fireEvent.click(screen.getByText('pages.htmlReloadDraft'));

      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue(agentHtml);
      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();
      // The draft now starts from that revision: saving it is no conflict.
      vi.mocked(pagesApi.updateHtml).mockResolvedValue({ ...agentDetail.revision, id: 'rev-4', revision: 4 });
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await waitFor(() => expect(savedWith()).toHaveLength(2));
      expect(savedWith()[1]).toEqual({ html: agentHtml, created_by_agent: null, base_revision_id: 'rev-3' });
    });

    it('does not conflict with its own save when the reload after it fails', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      vi.mocked(pagesApi.workflows).mockRejectedValueOnce(new Error('panel away'));

      fireEvent.click(screen.getByText('pages.saveRevision'));
      await screen.findByText('panel away');
      fireEvent.click(screen.getByText('pages.saveRevision'));

      await waitFor(() => expect(savedWith()).toHaveLength(2));
      expect(savedWith().map(request => request.base_revision_id)).toEqual(['rev-2', 'rev-3']);
      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();
    });

    it('saves again from the revision it just created', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      vi.mocked(pagesApi.get).mockResolvedValue({
        ...agentDetail, revision: { ...agentDetail.revision, html: '<h1>typed</h1>' },
      });
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await waitFor(() => expect(screen.queryByLabelText('pages.htmlTitle')).toBeNull());

      vi.mocked(pagesApi.updateHtml).mockResolvedValue({ ...agentDetail.revision, id: 'rev-4', revision: 4 });
      await typeHtml('<h1>again</h1>');
      fireEvent.click(screen.getByText('pages.saveRevision'));

      await waitFor(() => expect(savedWith()).toHaveLength(2));
      expect(savedWith()[1]).toEqual({ html: '<h1>again</h1>', created_by_agent: null, base_revision_id: 'rev-3' });
      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();
    });

    it('forgets the conflict when the editor is closed', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      anotherEditorSaved();
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await screen.findByText('pages.htmlChangedElsewhere');

      headerAction('pages.closeEditor');
      headerAction('pages.editHtml');

      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();
    });

    it('offers to read the new HTML again, and nothing else, when reading it failed', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      refusedFor('rev-3');
      vi.mocked(pagesApi.get).mockRejectedValueOnce(new Error('offline'));

      fireEvent.click(screen.getByText('pages.saveRevision'));

      expect(await screen.findByText('pages.htmlConflictUnread')).toBeInTheDocument();
      expect(screen.getByText('pages.htmlOverwrite')).toBeDisabled();
      expect(screen.getByText('pages.htmlReloadDraft')).toBeDisabled();
      // Neither a save from the stale base nor the old HTML in place of the draft.
      fireEvent.click(screen.getByText('pages.htmlOverwrite'));
      fireEvent.click(screen.getByText('pages.htmlReloadDraft'));
      expect(savedWith()).toHaveLength(1);
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>typed</h1>');
      expect(screen.getByText('pages.htmlChangedElsewhere')).toBeInTheDocument();

      vi.mocked(pagesApi.get).mockResolvedValue(agentDetail);
      fireEvent.click(screen.getByText('pages.htmlConflictRetry'));

      await conflictShown();
      expect(screen.queryByText('pages.htmlConflictUnread')).toBeNull();
      fireEvent.click(screen.getByText('pages.htmlReloadDraft'));
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue(agentHtml);
    });

    it('shows the new HTML after a refusal even when a panel of the Page fails to load', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      anotherEditorSaved();
      vi.mocked(pagesApi.workflows).mockRejectedValue(new Error('panel away'));

      fireEvent.click(screen.getByText('pages.saveRevision'));
      await conflictShown();
      fireEvent.click(screen.getByText('pages.htmlReloadDraft'));

      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue(agentHtml);
    });

    it('ignores both choices until the new HTML has arrived', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      refusedFor('rev-3');
      let arrive: (detail: LivePageDetail) => void = () => {};
      vi.mocked(pagesApi.get).mockReturnValueOnce(new Promise(resolve => { arrive = resolve; }));

      fireEvent.click(screen.getByText('pages.saveRevision'));
      await screen.findByText('pages.htmlChangedElsewhere');
      fireEvent.click(screen.getByText('pages.htmlOverwrite'));
      fireEvent.click(screen.getByText('pages.htmlReloadDraft'));

      expect(savedWith()).toHaveLength(1);
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>typed</h1>');
      expect(screen.getByText('pages.htmlChangedElsewhere')).toBeInTheDocument();

      await act(async () => { arrive(agentDetail); });
      await conflictShown();
    });

    it('leaves nothing of a conflict on the Page the user opens while its HTML is still being read', async () => {
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      refusedFor('rev-3');
      let arrive: (detail: LivePageDetail) => void = () => {};
      vi.mocked(pagesApi.get).mockReturnValueOnce(new Promise(resolve => { arrive = resolve; }));
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await screen.findByText('pages.htmlChangedElsewhere');
      vi.mocked(pagesApi.get).mockImplementation(async id => (id === other.id ? otherDetail : agentDetail));

      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();
      // The read of the first Page lands late: the second one stays as it is.
      await act(async () => { arrive(agentDetail); });
      expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument();
      headerAction('pages.editHtml');
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue('<h1>Second</h1>');
      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();

      // Back on the first Page, the editor opens on its HTML with no notice left.
      fireEvent.click(getCanonicalPageRow(page.title));
      await waitFor(() => expect(screen.getByRole('heading', { name: page.title })).toBeInTheDocument());
      headerAction('pages.editHtml');
      expect(screen.getByLabelText('pages.htmlTitle')).toHaveValue(agentHtml);
      expect(screen.queryByText('pages.htmlChangedElsewhere')).toBeNull();
      expect(screen.getByText('pages.saveRevision')).toBeEnabled();
    });

    it('saves over the revision the server named, not a later one the view has read', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      await typeHtml();
      refusedFor('rev-3');
      vi.mocked(pagesApi.get).mockResolvedValue({
        ...agentDetail, current_revision_id: 'rev-4',
        revision: { ...agentDetail.revision, id: 'rev-4', revision: 4, html: '<h1>fourth</h1>' },
      });
      fireEvent.click(screen.getByText('pages.saveRevision'));
      await conflictShown();
      refusedFor('rev-4');

      fireEvent.click(screen.getByText('pages.htmlOverwrite'));

      await waitFor(() => expect(savedWith()).toHaveLength(2));
      expect(savedWith()[1].base_revision_id).toBe('rev-3');
      await conflictShown();
    });

    it('leaves a whole-Page answer with older data to the next incremental read', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      vi.mocked(pagesApi.data).mockResolvedValue({ page: { ...page, data_revision: 4 }, full: null, datasets: [] });
      await publish(4);
      await waitFor(() => expect(revisionsPosted(post).at(-1)).toBe(4));
      // A whole-Page read answers with revision 3: served early, or a restored database.
      vi.mocked(pagesApi.get).mockClear();
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledTimes(1));
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
      expect(revisionsPosted(post).at(-1)).toBe(4);

      // The incremental read says the server really is at 3: its full answer is shown.
      vi.mocked(pagesApi.data).mockResolvedValue({ page, full: detail, datasets: [] });
      await publish(3);

      await waitFor(() => expect(revisionsPosted(post).at(-1)).toBe(3));
      expect(vi.mocked(pagesApi.data).mock.calls.at(-1)?.[1]).toBe(4);
    });

    it('never saves a title typed on one Page into another', async () => {
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      vi.mocked(pagesApi.get).mockImplementation(async id => (id === other.id ? otherDetail : detail));
      const view = render(<PagesPage selectedPageId={page.id} />);
      await screen.findByTestId('live-page-frame');
      headerAction('pages.rename');
      fireEvent.change(screen.getByLabelText('pages.titleInput'), { target: { value: 'Renamed' } });
      headerAction('pages.editHtml');

      // The address moves to another Page (Back, a link).
      view.rerender(<PagesPage selectedPageId={other.id} />);

      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
      expect(screen.queryByLabelText('pages.titleInput')).toBeNull();
      expect(screen.queryByLabelText('pages.htmlTitle')).toBeNull();
      expect(pagesApi.update).not.toHaveBeenCalled();
    });

    it('leaves the title being typed on a Page alone when the rename of another one ends', async () => {
      const renamed = deferred<LivePageDetail>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      vi.mocked(pagesApi.get).mockImplementation(async id => (id === other.id ? otherDetail : detail));
      vi.mocked(pagesApi.update).mockReturnValue(renamed.promise);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      headerAction('pages.rename');
      fireEvent.change(screen.getByLabelText('pages.titleInput'), { target: { value: 'Adobe renamed' } });
      fireEvent.click(screen.getByLabelText('pages.saveTitle'));
      await waitFor(() => expect(pagesApi.update).toHaveBeenCalledTimes(1));
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
      headerAction('pages.rename');
      fireEvent.change(screen.getByLabelText('pages.titleInput'), { target: { value: 'Second typed' } });

      await act(async () => { renamed.resolve({ ...detail, title: 'Adobe renamed' }); });

      expect(screen.getByLabelText('pages.titleInput')).toHaveValue('Second typed');
    });

    it('leaves the editor open when the load of a Page the user came back from answers late', async () => {
      const slow = deferred<LivePageDetail>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      vi.mocked(pagesApi.get).mockImplementation(id => (id === other.id ? slow.promise : Promise.resolve(detail)));
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(other.id));
      vi.mocked(pagesApi.get).mockClear();
      fireEvent.click(getCanonicalPageRow('Adobe Signals'));
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(page.id));
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
      headerAction('pages.editHtml');
      expect(screen.getByLabelText('pages.htmlTitle')).toBeInTheDocument();

      await act(async () => { slow.resolve(otherDetail); });
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

      expect(screen.getByLabelText('pages.htmlTitle')).toBeInTheDocument();
    });

    it('does not go back to older data when two reads are answered out of order', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      const first = deferred<{ page: LivePage; full: null; datasets: [] }>();
      const second = deferred<{ page: LivePage; full: null; datasets: [] }>();
      let asked = false;
      vi.mocked(pagesApi.data).mockImplementation(() => (asked ? second.promise : first.promise));
      await publish(4);
      asked = true;
      await publish(4);

      // The read started first was served after the publication, the second before it.
      await act(async () => { first.resolve({ page: { ...page, data_revision: 4 }, full: null, datasets: [] }); });
      await act(async () => { second.resolve({ page, full: null, datasets: [] }); });

      expect(revisionsPosted(post).at(-1)).toBe(4);
    });

    it('compares an answer with what is shown, even one shown in the same turn', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      const first = deferred<{ page: LivePage; full: null; datasets: [] }>();
      const second = deferred<{ page: LivePage; full: null; datasets: [] }>();
      let asked = false;
      vi.mocked(pagesApi.data).mockImplementation(() => (asked ? second.promise : first.promise));
      await publish(4);
      asked = true;
      await publish(4);

      // Both answers land before React renders the first.
      await act(async () => {
        first.resolve({ page: { ...page, data_revision: 4 }, full: null, datasets: [] });
        second.resolve({ page, full: null, datasets: [] });
      });

      expect(revisionsPosted(post).at(-1)).toBe(4);
    });

    it('still takes the full state of a Page that went back to an older revision', async () => {
      render(<PagesPage />);
      const frame = await screen.findByTestId('live-page-frame') as HTMLIFrameElement;
      const post = vi.spyOn(frame.contentWindow!, 'postMessage');
      const restored: LivePageDetail = { ...detail, data_revision: 1 };
      vi.mocked(pagesApi.data).mockResolvedValue({ page: { ...page, data_revision: 1 }, full: restored, datasets: [] });

      await publish(1);

      await waitFor(() => expect(revisionsPosted(post).at(-1)).toBe(1));
    });

    it('stays empty when the read of a Page answers after the library lost every Page', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const late = deferred<LivePageDetail>();
      vi.mocked(pagesApi.get).mockReturnValue(late.promise);
      vi.mocked(pagesApi.get).mockClear();
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledTimes(1));
      vi.mocked(pagesApi.list).mockResolvedValue([]);
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(screen.queryByTestId('live-page-frame')).toBeNull());

      await act(async () => { late.resolve(detail); });

      expect(screen.queryByTestId('live-page-frame')).toBeNull();
    });

    it('ignores the late answer of the Page it left: neither its detail nor its panels come back', async () => {
      const late = deferred<LivePageDetail>();
      vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      // A full read of the first Page is in flight when the second is opened.
      vi.mocked(pagesApi.get).mockClear();
      vi.mocked(pagesApi.get).mockImplementation(id => (id === other.id ? Promise.resolve(otherDetail) : late.promise));
      vi.mocked(pagesApi.workflows).mockImplementation(async id => (
        id === other.id ? [] : [{ id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] }]
      ));
      chooseListMenu('pages.refresh');
      await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(page.id));
      fireEvent.click(getCanonicalPageRow('Second'));
      await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());

      await act(async () => { late.resolve(detail); });

      expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument();
      expect(screen.queryByRole('heading', { name: 'Adobe Signals' })).toBeNull();
      fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
      expect(within(screen.getByTestId('live-page-sync-workflows')).queryByText('Adobe cron')).toBeNull();
    });
  });

  it('fetches a newly selected Page detail exactly once, not twice', async () => {
    const other: LivePage = { ...page, id: 'page-2', title: 'Second' };
    const otherDetail: LivePageDetail = { ...detail, ...other };
    vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === other.id ? otherDetail : detail);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    vi.mocked(pagesApi.get).mockClear();

    fireEvent.click(getCanonicalPageRow('Second'));
    await waitFor(() => expect(screen.getByRole('heading', { name: 'Second' })).toBeInTheDocument());
    // Give a stray re-triggered effect a chance to fire before counting.
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

    expect(pagesApi.get).toHaveBeenCalledTimes(1);
  });

  it('opens a Page row in a new tab on a Ctrl-click, without selecting it', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const other: LivePage = { ...page, id: 'page-2', title: 'Second' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    // No mockClear: a later test reads this mock's first recorded call.
    const callsBefore = vi.mocked(pagesApi.get).mock.calls.length;

    fireEvent.click(getCanonicalPageRow('Second'), { ctrlKey: true });
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

    expect(open).toHaveBeenCalledWith(`${window.location.origin}/pages/page-2`, '_blank', 'noopener,noreferrer');
    expect(vi.mocked(pagesApi.get).mock.calls.slice(callsBefore).map(([id]) => id)).not.toContain('page-2');
    expect(screen.queryByRole('heading', { name: 'Second' })).toBeNull();
    open.mockRestore();
  });

  it('uses checkbox semantics for transient Page bulk selection', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    enterSelection();
    const row = screen.getByRole('checkbox', { name: 'Adobe Signals collection.selectItem' });
    expect(row).not.toBeChecked();
    fireEvent.click(row);
    expect(row).toBeChecked();
  });

  it('covers the narrow rail, empty list, selection, and open menu on the real Pages page', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    vi.mocked(pagesApi.list).mockResolvedValueOnce([]);
    const view = render(<PagesPage />);
    await screen.findByText('pages.empty');

    view.unmount();
    const secondPage = { ...page, id: 'page-2', title: 'Audience', slug: 'audience' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, secondPage]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === secondPage.id ? { ...detail, ...secondPage } : detail);
    render(<PagesPage />);
    await screen.findAllByText('Audience');
    await act(async () => {});
    // KT-2320 — on a phone an address that names no Page opens the list: no Page is opened in its place.
    expect(screen.getByRole('complementary', { name: 'pages.title' })).toBeInTheDocument();
    expect(screen.queryByTestId('live-page-frame')).toBeNull();
    expect(pagesApi.get).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'collection.closeCollection' }));
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-open');
    fireEvent.click(screen.getByRole('button', { name: 'collection.openCollection' }));
    enterSelection();
    fireEvent.click(screen.getByRole('checkbox', { name: 'Adobe Signals collection.selectItem' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Audience collection.selectItem' }));
    expect(screen.getByRole('checkbox', { name: 'Adobe Signals collection.selectItem' })).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: 'pages.mosaic.open:2' }));
    expect(screen.getByRole('menu')).toBeInTheDocument();
  });

  it('opens the list on a phone for a bare address, not the last Page seen (KT-2320)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const secondPage = { ...page, id: 'page-2', title: 'Audience', slug: 'audience' };
    localStorage.setItem('kronn:pageNavigation', JSON.stringify({ resourceId: secondPage.id }));
    vi.mocked(pagesApi.list).mockResolvedValue([page, secondPage]);
    render(<PagesPage />);
    await screen.findAllByText('Audience');
    await act(async () => {});
    expect(screen.getByRole('complementary', { name: 'pages.title' })).toBeInTheDocument();
    expect(screen.queryByTestId('live-page-frame')).toBeNull();
    expect(pagesApi.get).not.toHaveBeenCalled();
  });

  it('opens a link to a Page on a phone on that Page, the list closed behind its opener (KT-2320)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const secondPage = { ...page, id: 'page-2', title: 'Audience', slug: 'audience' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, secondPage]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === secondPage.id ? { ...detail, ...secondPage } : detail);
    render(<PagesPage selectedPageId={secondPage.id} />);
    await screen.findByTestId('live-page-frame');
    expect(screen.queryByRole('complementary', { name: 'pages.title' })).toBeNull();
    expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-open');
  });

  it('shows the list on a phone once the Page shown is deleted (KT-2320)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const secondPage = { ...page, id: 'page-2', title: 'Audience', slug: 'audience' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, secondPage]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === secondPage.id ? { ...detail, ...secondPage } : detail);
    render(<PagesPage selectedPageId={secondPage.id} />);
    await screen.findByTestId('live-page-frame');
    vi.mocked(pagesApi.list).mockResolvedValue([page]);
    headerAction('pages.delete');
    const dialog = await screen.findByRole('alertdialog', { name: 'pages.bulk.deleteTitle:1' });
    fireEvent.click(within(dialog).getByRole('button', { name: 'pages.bulk.deleteAction:1' }));
    await waitFor(() => expect(pagesApi.delete).toHaveBeenCalledWith(secondPage.id));
    await waitFor(() => expect(screen.getByRole('complementary', { name: 'pages.title' })).toBeInTheDocument());
    expect(screen.queryByTestId('live-page-frame')).toBeNull();
  });

  it('keeps a phone list the person closed closed when the timer reads the library again (KT-2320)', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    vi.useFakeTimers();
    try {
      render(<PagesPage />);
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      fireEvent.click(screen.getByRole('button', { name: 'collection.closeCollection' }));
      expect(screen.queryByRole('complementary', { name: 'pages.title' })).toBeNull();
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(pagesApi.list).toHaveBeenCalledTimes(2);
      expect(screen.queryByRole('complementary', { name: 'pages.title' })).toBeNull();
      expect(screen.getByRole('button', { name: 'collection.openCollection' })).toHaveClass('collection-shell-open');
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens selected Pages in one external mosaic tab with count-specific presets', async () => {
    const page2: LivePage = { ...page, id: 'page-2', title: 'Audience', slug: 'audience' };
    const page3: LivePage = { ...page, id: 'page-3', title: 'Acquisition', slug: 'acquisition' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, page2, page3]);

    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    enterSelection();
    fireEvent.click(getCanonicalPageRow('Adobe Signals'));
    fireEvent.click(getCanonicalPageRow('Audience'));
    fireEvent.click(getCanonicalPageRow('Acquisition'));

    // KT-1895 — the mosaic is a bulk action whose menu lists the layouts for the count.
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const mosaicMenu = screen.getByRole('button', { name: 'pages.mosaic.open:3' });
    expect(mosaicMenu).toHaveAttribute('aria-haspopup', 'menu');
    fireEvent.click(mosaicMenu);
    const layouts = within(screen.getByRole('menu')).getAllByRole('menuitem').map(item => item.textContent);
    expect(layouts).toEqual([
      'pages.mosaic.layout.auto', 'pages.mosaic.layout.threeTop', 'pages.mosaic.layout.threeBottom',
      'pages.mosaic.layout.threeLeft', 'pages.mosaic.layout.threeRight',
    ]);
    fireEvent.click(screen.getByRole('menuitem', { name: 'pages.mosaic.layout.auto' }));
    expect(open).toHaveBeenCalledWith(
      `${window.location.origin}/standalone/pages/mosaic?page=page-1&page=page-2&page=page-3&layout=auto`,
      '_blank',
      'noopener,noreferrer',
    );
    // Opening a mosaic in another tab keeps the selection for a next action.
    expect(screen.getByRole('checkbox', { name: 'Acquisition collection.selectItem' })).toBeChecked();
    open.mockRestore();
  });

  it('renders authored HTML in a script-only opaque sandbox', async () => {
    const onNavigateWorkflow = vi.fn();
    render(<PagesPage onNavigateWorkflow={onNavigateWorkflow} />);
    const frame = await screen.findByTestId('live-page-frame');
    await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(page.id));
    expect(frame).toHaveAttribute('sandbox', 'allow-scripts');
    expect(frame).not.toHaveAttribute('allow-same-origin');
    expect(frame.getAttribute('srcdoc')).toContain("connect-src 'none'");
    expect(frame.getAttribute('srcdoc')).toContain('<h1>Adobe</h1>');
    expect(linkRelay.connect).toHaveBeenCalledWith((frame as HTMLIFrameElement).contentWindow);
    const standaloneLink = screen.getByRole('link', { name: 'pages.openInNewTab:Adobe Signals' });
    expect(standaloneLink).toHaveAttribute('href', `${window.location.origin}/standalone/pages/page-1`);
    expect(standaloneLink).toHaveAttribute('target', '_blank');
    expect(standaloneLink).toHaveAttribute('rel', 'noopener noreferrer');
    openHeaderDetails();
    expect(screen.getByText('pages.revisionSummary:3,2')).toBeInTheDocument();
    const refreshTrigger = screen.getByTestId('live-page-refresh-menu');
    expect(refreshTrigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByTestId('live-page-recent-refreshes')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    expect(refreshTrigger).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeVisible();
    expect(screen.getAllByText('1,5 Ko').length).toBeGreaterThanOrEqual(2);
    expect(screen.getByTitle('pages.datasetSizeTitle:summary,1,5 Ko')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Adobe cron' })).toHaveAttribute('href', '/workflows/wf-1');
    expect(screen.getByText('#page-1')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('link', { name: 'Adobe cron' }));
    expect(onNavigateWorkflow).toHaveBeenCalledWith('wf-1');
  });

  it('shows the three latest successful workflow refreshes and opens their workflow', async () => {
    const onNavigateWorkflow = vi.fn();
    render(<PagesPage onNavigateWorkflow={onNavigateWorkflow} />);

    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    expect(pagesApi.publications).toHaveBeenCalledWith(page.id);
    expect(screen.getAllByLabelText('pages.openRefreshRun:Adobe cron')).toHaveLength(3);
    expect(screen.getByText('pages.dataRevision:3')).toBeInTheDocument();
    expect(screen.getByText('pages.dataRevision:2')).toBeInTheDocument();
    expect(screen.getByText('pages.dataRevision:1')).toBeInTheDocument();
    expect(screen.getAllByText('pages.refreshChanged')).toHaveLength(2);
    expect(screen.getByText('pages.refreshUnchanged')).toBeInTheDocument();
    expect(screen.getByText('pages.unchangedDataset:summary')).toBeInTheDocument();

    const runs = screen.getAllByRole('link', { name: 'pages.openRefreshRun:Adobe cron' });
    expect(runs.map(run => run.getAttribute('href'))).toEqual([
      '/workflows/wf-1/runs/run-3', '/workflows/wf-1/runs/run-2', '/workflows/wf-1/runs/run-1',
    ]);
    fireEvent.click(runs[0]);
    expect(onNavigateWorkflow).toHaveBeenCalledWith('wf-1', 'run-3');
  });

  it('links the related discussion, workflow and runs: a plain click stays in the app, a modified click is the browser\'s', async () => {
    vi.mocked(pagesApi.discussions).mockResolvedValue([{
      discussion_id: 'linked-disc', title: 'Linked discussion', relation: 'attached', archived: false,
    }]);
    const onNavigateDiscussion = vi.fn();
    const onNavigateWorkflow = vi.fn();
    render(<PagesPage onNavigateDiscussion={onNavigateDiscussion} onNavigateWorkflow={onNavigateWorkflow} />);
    const discussion = await screen.findByRole('link', { name: 'Linked discussion' });
    expect(discussion).toHaveAttribute('href', '/discussions/linked-disc');
    expect(discussion).not.toHaveAttribute('target');

    // A modified or middle click: the browser opens a new tab, this one stays.
    for (const init of [{ ctrlKey: true }, { metaKey: true }, { shiftKey: true }, { button: 1 }]) {
      const click = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ...init });
      discussion.dispatchEvent(click);
      expect(click.defaultPrevented).toBe(false);
    }
    expect(onNavigateDiscussion).not.toHaveBeenCalled();

    const plain = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
    discussion.dispatchEvent(plain);
    expect(plain.defaultPrevented).toBe(true);
    expect(onNavigateDiscussion).toHaveBeenCalledExactlyOnceWith('linked-disc');

    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    const workflow = screen.getByRole('link', { name: 'Adobe cron' });
    const run = screen.getAllByRole('link', { name: 'pages.openRefreshRun:Adobe cron' })[0];
    for (const link of [workflow, run]) {
      const click = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ctrlKey: true });
      link.dispatchEvent(click);
      expect(click.defaultPrevented).toBe(false);
    }
    expect(onNavigateWorkflow).not.toHaveBeenCalled();
  });

  it('creates an immutable HTML revision from the Page editor', async () => {
    const { container } = render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.editHtml');
    const editor = screen.getByLabelText('pages.htmlTitle');
    expect(container.querySelectorAll('.live-pages-code-gutter > span')).toHaveLength(3);
    expect(container.querySelector('.live-pages-code-highlight .hljs-tag')).toBeInTheDocument();
    fireEvent.change(editor, { target: { value: '<h1>Nouvelle révision</h1>' } });
    const save = screen.getByText('pages.saveRevision');
    fireEvent.click(save);
    fireEvent.click(save);
    await waitFor(() => expect(pagesApi.updateHtml).toHaveBeenCalledWith(page.id, {
      html: '<h1>Nouvelle révision</h1>',
      created_by_agent: null,
      base_revision_id: 'rev-2',
    }));
    expect(pagesApi.updateHtml).toHaveBeenCalledTimes(1);
  });

  it('renames a Page, normalizes the title and restores it after a reload', async () => {
    const view = render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.rename');
    const input = screen.getByLabelText('pages.titleInput');
    fireEvent.change(input, { target: { value: '  Production health  ' } });
    fireEvent.click(screen.getByLabelText('pages.saveTitle'));

    await waitFor(() => expect(pagesApi.update).toHaveBeenCalledWith(page.id, {
      title: 'Production health',
    }));
    expect(await screen.findByRole('heading', { name: 'Production health' })).toBeInTheDocument();
    expect(getCanonicalPageRow('Production health')).toBeInTheDocument();

    view.unmount();
    const persisted = { ...detail, title: 'Production health' };
    vi.mocked(pagesApi.list).mockResolvedValueOnce([persisted]);
    vi.mocked(pagesApi.get).mockResolvedValueOnce(persisted);
    render(<PagesPage />);
    expect(await screen.findByRole('heading', { name: 'Production health' })).toBeInTheDocument();
  });

  it('refuses empty and overlong Page titles before calling the backend', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.rename');
    const input = screen.getByLabelText('pages.titleInput');
    const updateCallsBeforeValidation = vi.mocked(pagesApi.update).mock.calls.length;

    fireEvent.change(input, { target: { value: '   ' } });
    fireEvent.click(screen.getByLabelText('pages.saveTitle'));
    expect(screen.getByRole('alert')).toHaveTextContent('pages.titleRequired');
    expect(pagesApi.update).toHaveBeenCalledTimes(updateCallsBeforeValidation);

    fireEvent.change(input, { target: { value: 'x'.repeat(201) } });
    fireEvent.click(screen.getByLabelText('pages.saveTitle'));
    expect(screen.getByRole('alert')).toHaveTextContent('pages.titleTooLong');
    expect(pagesApi.update).toHaveBeenCalledTimes(updateCallsBeforeValidation);
  });

  it('rolls the visible draft back to the persisted title when rename fails', async () => {
    vi.mocked(pagesApi.update).mockRejectedValueOnce(new Error('Backend unavailable'));
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.rename');
    const input = screen.getByLabelText('pages.titleInput');
    fireEvent.change(input, { target: { value: 'Unsaved title' } });
    fireEvent.click(screen.getByLabelText('pages.saveTitle'));

    expect(await screen.findByRole('alert')).toHaveTextContent('Backend unavailable');
    expect(input).toHaveValue('Adobe Signals');
    expect(getCanonicalPageRow('Adobe Signals')).toBeInTheDocument();
  });

  it('exports the data-materialized Page DOM as PDF from the header', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const renderedHtml = '<html><head><style>.metric{color:red}</style></head><body><strong class="metric">1240</strong></body></html>';
    vi.mocked(requestRenderedPageHtml).mockResolvedValueOnce({
      html: renderedHtml,
      pageImages: ['data:image/png;base64,cGFnZQ=='], missing: [],
    });
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByRole('button', { name: 'PDF' }));
    await waitFor(() => expect(docsApi.generatePdf).toHaveBeenCalledWith({
      discussion_id: page.id,
      html: renderedHtml,
      page_images: ['data:image/png;base64,cGFnZQ=='],
      filename: 'adobe-signals.pdf',
      page_size: 'A4',
    }));
    expect(await screen.findByText('adobe-signals.pdf')).toBeInTheDocument();
  });

  it('uses the same materialized Page DOM for DOCX export', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    const renderedHtml = '<html><head><style>body{background:#123}</style></head><body>Rendered report</body></html>';
    vi.mocked(requestRenderedPageHtml).mockResolvedValueOnce({
      html: renderedHtml,
      pageImages: ['data:image/png;base64,cGFnZQ=='], missing: [],
    });
    fireEvent.click(screen.getByRole('button', { name: 'DOCX' }));
    await waitFor(() => expect(docsApi.generateDocx).toHaveBeenCalledWith({
      discussion_id: page.id,
      html: renderedHtml,
      page_images: ['data:image/png;base64,cGFnZQ=='],
      filename: 'adobe-signals.docx',
    }));
  });

  // KT-2328 — a board's column markers are bookkeeping: never shown as rows or columns.
  it('previews a board dataset without its column markers', async () => {
    const board = {
      id: 'dataset-board', page_id: page.id, name: 'todo', kind: 'collection' as const,
      current: [
        { id: '__col_todo__', column: 'todo', sentinel: true },
        { id: '__col_done__', column: 'done', sentinel: true },
      ],
      schema: null, max_points: 50_000, max_age_days: null, updated_at: page.updated_at, points: [], data_size_bytes: 120,
    };
    vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, datasets: [board] });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByRole('button', { name: 'pages.datasetStorage' }));
    expect(screen.getByText('pages.datasetKind.collection')).toBeInTheDocument();
    expect(screen.getByText('pages.datasetNoRows')).toBeInTheDocument();
    expect(screen.queryByRole('columnheader', { name: 'sentinel' })).toBeNull();
    expect(screen.queryByText(/__col_/)).toBeNull();
  });

  it('opens retained dataset values and exports a flattened CSV', async () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    vi.mocked(pagesApi.get).mockResolvedValue({
      ...detail,
      datasets: [
        ...detail.datasets,
        {
          id: 'dataset-2', page_id: page.id, name: 'errors', kind: 'collection',
          current: [{ code: 500 }], schema: null, max_points: 50_000, max_age_days: null,
          updated_at: page.updated_at, points: [], data_size_bytes: 20,
        },
      ],
    });
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByRole('button', { name: 'pages.datasetStorage' }));
    expect(screen.getByRole('combobox', { name: 'pages.datasetView:summary' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'summary · 1,5 Ko' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: 'errors · 20 o' })).toBeInTheDocument();
    expect(screen.getByRole('columnheader', { name: 'total' })).toBeInTheDocument();
    expect(screen.getByRole('cell', { name: '1240' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'CSV' }));
    await waitFor(() => expect(docsApi.generateCsv).toHaveBeenCalledWith({
      discussion_id: page.id,
      rows: [['total'], [1240]],
      delimiter: ';',
      filename: 'adobe-signals-summary.csv',
    }));
    expect(click).toHaveBeenCalled();
    click.mockRestore();
  });

  it('compares an older HTML revision in isolated previews without mutating the draft', async () => {
    vi.mocked(pagesApi.updateHtml).mockClear();
    vi.mocked(pagesApi.launchAction).mockClear();
    vi.mocked(pagesApi.cancelAction).mockClear();
    vi.mocked(pagesApi.getAction).mockClear();
    vi.mocked(pagesApi.revisions).mockResolvedValue([detail.revision, legacyRevision, archivedRevision].map(summarize));
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    headerAction('pages.editHtml');

    fireEvent.change(screen.getByLabelText('pages.htmlTitle'), { target: { value: '<h1>Current draft</h1>' } });
    fireEvent.change(screen.getByLabelText('pages.compareRevision'), { target: { value: 'rev-1' } });
    expect(await screen.findByTestId('live-page-html-diff')).toHaveTextContent('Adobe legacy');
    expect(pagesApi.revision).toHaveBeenCalledWith(page.id, 'rev-1');
    fireEvent.click(screen.getByRole('button', { name: 'pages.preview' }));
    const previews = screen.getByTestId('live-page-html-preview-diff').querySelectorAll('iframe');
    expect(previews).toHaveLength(2);
    expect(previews[0]).toHaveAttribute('sandbox', '');
    expect(previews[0]).toHaveAttribute('srcdoc', expect.stringContaining('Adobe legacy'));
    expect(previews[1]).toHaveAttribute('srcdoc', expect.stringContaining('Current draft'));

    fireEvent.change(screen.getByLabelText('pages.compareRevision'), { target: { value: 'rev-0' } });
    await waitFor(() => expect(previews[0]).toHaveAttribute('srcdoc', expect.stringContaining('Adobe archived')));
    expect(previews[1]).toHaveAttribute('srcdoc', expect.stringContaining('Current draft'));

    expect(pagesApi.updateHtml).not.toHaveBeenCalled();
    expect(pagesApi.launchAction).not.toHaveBeenCalled();
    expect(pagesApi.cancelAction).not.toHaveBeenCalled();
    expect(pagesApi.getAction).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'pages.code' }));
    expect(screen.getByTestId('live-page-html-diff')).toHaveTextContent('Adobe archived');
    expect(screen.getByTestId('live-page-html-diff')).toHaveTextContent('Current draft');
  });

  it('keeps a very heavy HTML as plain text in the editor and the diff', () => {
    const heavy = `<h1 class="x">${'a'.repeat(4 * 1024 * 1024)}</h1>`;
    const { container, rerender } = render(<HtmlCodeEditor value="<h1>Light</h1>" onChange={() => {}} ariaLabel="html" />);
    expect(container.querySelector('.live-pages-code-highlight')).not.toBeNull();
    rerender(<HtmlCodeEditor value={heavy} onChange={() => {}} ariaLabel="html" />);
    expect(container.querySelector('.live-pages-code-editor')).toHaveAttribute('data-plain', 'true');
    expect(container.querySelector('.live-pages-code-highlight')).toBeNull();
    expect(container.querySelector('.live-pages-code-gutter')).toBeNull();
    expect(screen.getByLabelText('html')).toHaveValue(heavy);

    rerender(
      <HtmlRevisionDiff
        previous="<h1>Old</h1>"
        current={heavy}
        previousLabel="r1"
        currentLabel="draft"
        codeLabel="code"
        previewLabel="preview"
        previewLimitations="limits"
      />,
    );
    const diff = screen.getByTestId('live-page-html-diff');
    expect(diff.querySelector('.hljs-tag, [class^="hljs"]')).toBeNull();
    expect(diff).toHaveTextContent('<h1>Old</h1>');
  });

  it('updates the active static preview when comparison revision and draft props change without mutations', () => {
    vi.mocked(pagesApi.updateHtml).mockClear();
    vi.mocked(pagesApi.launchAction).mockClear();
    const { rerender } = render(
      <HtmlRevisionDiff
        previous="<h1>Adobe legacy</h1>"
        current="<h1>Current draft</h1>"
        previousLabel="r1"
        currentLabel="Current draft"
        codeLabel="Code"
        previewLabel="Preview"
        previewLimitations="Static preview"
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Preview' }));
    rerender(
      <HtmlRevisionDiff
        previous="<h1>Adobe archived</h1>"
        current="<h1>Updated current draft</h1>"
        previousLabel="r0"
        currentLabel="Current draft"
        codeLabel="Code"
        previewLabel="Preview"
        previewLimitations="Static preview"
      />,
    );

    const previews = screen.getByTestId('live-page-html-preview-diff').querySelectorAll('iframe');
    expect(previews[0]).toHaveAttribute('srcdoc', expect.stringContaining('Adobe archived'));
    expect(previews[1]).toHaveAttribute('srcdoc', expect.stringContaining('Updated current draft'));
    expect(pagesApi.updateHtml).not.toHaveBeenCalled();
    expect(pagesApi.launchAction).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Code' }));
    expect(screen.getByTestId('live-page-html-diff')).toHaveTextContent('Adobe archived');
    expect(screen.getByTestId('live-page-html-diff')).toHaveTextContent('Updated current draft');
  });

  it('shows distinct running, successful and failed Sync states', async () => {
    let finishRun: ((result: { status: string }) => void) | undefined;
    let failRun: ((message: string) => void) | undefined;
    vi.mocked(workflowsApi.triggerStream).mockImplementation(async (
      _id, _onStart, _onStep, onDone, onError,
    ) => {
      finishRun = onDone;
      failRun = onError;
    });
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    const sync = screen.getByLabelText('pages.runLinkedWorkflow:Adobe cron');
    expect(sync).toHaveAttribute('data-state', 'idle');
    fireEvent.click(sync);

    await waitFor(() => expect(workflowsApi.triggerStream).toHaveBeenCalledWith(
      'wf-1',
      expect.any(Function),
      expect.any(Function),
      expect.any(Function),
      expect.any(Function),
      undefined,
      undefined,
      undefined,
      expect.any(Function),
    ));
    expect(sync).toHaveAttribute('data-state', 'running');
    expect(sync.querySelector('.lucide-loader-circle')).toBeInTheDocument();

    await act(async () => { finishRun?.({ status: 'Success' }); });
    expect(sync).toHaveAttribute('data-state', 'success');
    expect(screen.getByTestId('live-page-sync-success-icon')).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('pages.workflowRunSuccess');

    fireEvent.click(sync);
    await act(async () => { failRun?.('Network unavailable'); });
    expect(sync).toHaveAttribute('data-state', 'error');
    expect(screen.getByTestId('live-page-sync-error-icon')).toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('Network unavailable');

    // A reason the server is known to give, in the interface language.
    fireEvent.click(sync);
    await act(async () => { failRun?.('Workflow run aborted: the pin was refused'); });
    expect(screen.getByRole('alert')).toHaveTextContent('wf.runAborted:the pin was refused');
  });

  it('opens a vertical side panel with separate workflow, dataset and history zones', async () => {
    const { container } = render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));

    const panel = screen.getByTestId('live-page-recent-refreshes');
    // KT-1900 — the shared Drawer, beside the page: a dialog, not modal.
    expect(panel).toHaveAttribute('role', 'dialog');
    expect(panel).not.toHaveAttribute('aria-modal');
    expect(panel).toHaveClass('side-panel-shell', 'ui-drawer');
    expect(within(panel).getByRole('tablist')).toHaveAttribute('aria-orientation', 'vertical');
    expect(container.querySelector('.live-pages-refresh-popover')).toBeNull();
    const workflows = within(panel).getByTestId('live-page-sync-workflows');
    const datasets = within(panel).getByTestId('live-page-sync-datasets');
    const history = within(panel).getByTestId('live-page-sync-history');
    expect(workflows.compareDocumentPosition(datasets) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(datasets.compareDocumentPosition(history) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(workflows).getAllByRole('listitem')).toHaveLength(1);
    expect(within(datasets).getByText('summary')).toBeInTheDocument();
    expect(within(history).getAllByLabelText('pages.openRefreshRun:Adobe cron')).toHaveLength(3);
  });

  it('"Run all workflows" launches every enabled linked workflow, skips the disabled ones and shows each state', async () => {
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      { id: 'wf-2', name: 'Weekly digest', enabled: true, step_names: ['publish'] },
      { id: 'wf-3', name: 'Old import', enabled: false, step_names: ['publish'] },
    ]);
    vi.mocked(workflowsApi.triggerStream).mockImplementation(async (id, _onStart, _onStep, onDone, onError) => {
      if (id === 'wf-1') onDone({ status: 'Success' });
      else onError('Network unavailable');
    });
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));

    fireEvent.click(screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:2' }));

    await waitFor(() => expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(2));
    const launched = vi.mocked(workflowsApi.triggerStream).mock.calls.map(call => call[0]);
    expect(launched).toEqual(['wf-1', 'wf-2']);
    expect(screen.getByLabelText('pages.runLinkedWorkflow:Adobe cron')).toHaveAttribute('data-state', 'success');
    expect(screen.getByLabelText('pages.runLinkedWorkflow:Weekly digest')).toHaveAttribute('data-state', 'error');
    const disabled = screen.getByLabelText('pages.runDisabledWorkflow');
    expect(disabled).toBeDisabled();
    expect(disabled).toHaveAttribute('data-state', 'idle');
    expect(screen.getByText('pages.workflowSkipped')).toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('pages.workflowRunSuccess');
    expect(screen.getByRole('alert')).toHaveTextContent('Network unavailable');
  });

  // KT-2386 (round 4) — the connection broke, not the run: Kronn keeps running it, never shown as failed.
  it('a linked run whose connection is lost is not shown as failed', async () => {
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      { id: 'wf-2', name: 'Weekly digest', enabled: true, step_names: ['publish'] },
    ]);
    vi.mocked(workflowsApi.triggerStream).mockImplementation(async (id, _onStart, _onStep, onDone, onError, _signal, _variables, _progress, onRunStart) => {
      if (id === 'wf-1') onDone({ status: 'Success' });
      else {
        onRunStart?.('run-9');
        (onError as (error: string, refusal?: unknown, lost?: { runId: string | null }) => void)('stream.runLost', undefined, { runId: 'run-9' });
      }
    });
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:2' }));

    await waitFor(() => expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(2));
    const lost = screen.getByLabelText('pages.runLinkedWorkflow:Weekly digest');
    expect(lost).not.toHaveAttribute('data-state', 'error');
    expect(lost).not.toBeDisabled();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText('stream.runLost')).toBeInTheDocument();
  });

  it('"Run all workflows" starts each workflow once when clicked twice synchronously', async () => {
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      { id: 'wf-2', name: 'Weekly digest', enabled: true, step_names: ['publish'] },
    ]);
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation(() => new Promise<void>(() => {}));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    const button = screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:2' });

    act(() => { button.click(); button.click(); });

    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('button', { name: 'pages.runAllProgress:0,2' })).toBeDisabled();
  });

  it('a single run blocks "Run all" for the same workflow', async () => {
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      { id: 'wf-2', name: 'Weekly digest', enabled: true, step_names: ['publish'] },
    ]);
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation(() => new Promise<void>(() => {}));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    const single = screen.getByLabelText('pages.runLinkedWorkflow:Adobe cron');

    act(() => { single.click(); single.click(); });
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(1);

    const runAll = screen.getByRole('button', { name: 'pages.runAllWorkflowsReplaying' });
    expect(runAll).toBeDisabled();
    act(() => { runAll.click(); });
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(1);
  });

  it('shows the "n / N" progress of "Run all" and releases the locks when the runs end', async () => {
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      { id: 'wf-2', name: 'Weekly digest', enabled: true, step_names: ['publish'] },
    ]);
    const finish: Record<string, () => void> = {};
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation((id, _onStart, _onStep, onDone) => new Promise<void>(resolve => {
      finish[id] = () => { onDone({ status: 'Success' }); resolve(); };
    }));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    fireEvent.click(screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:2' }));
    expect(screen.getByRole('button', { name: 'pages.runAllProgress:0,2' })).toBeInTheDocument();

    await act(async () => { finish['wf-1'](); });
    expect(screen.getByRole('button', { name: 'pages.runAllProgress:1,2' })).toBeInTheDocument();
    await act(async () => { finish['wf-2'](); });
    await waitFor(() => expect(screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:2' })).toBeEnabled());

    fireEvent.click(screen.getByLabelText('pages.runLinkedWorkflow:Adobe cron'));
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(3);
  });

  it('keeps a running workflow locked and tracked when switching Page and coming back', async () => {
    const otherPage = { ...page, id: 'page-2', title: 'Other Page', slug: 'other-page' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, otherPage]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === page.id ? detail : { ...detail, ...otherPage });
    vi.mocked(pagesApi.workflows).mockImplementation(async id => id === page.id
      ? [{ id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] }] : []);
    let finish: () => void = () => undefined;
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation((_id, _onStart, _onStep, onDone) => new Promise<void>(resolve => {
      finish = () => { onDone({ status: 'Success' }); resolve(); };
    }));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    fireEvent.click(await screen.findByLabelText('pages.runLinkedWorkflow:Adobe cron'));
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(1);

    fireEvent.click(getCanonicalPageRow('Other Page'));
    await waitFor(() => expect(screen.queryByLabelText('pages.runLinkedWorkflow:Adobe cron')).not.toBeInTheDocument());
    fireEvent.click(getCanonicalPageRow('Adobe Signals'));
    const run = await screen.findByLabelText('pages.runLinkedWorkflow:Adobe cron');
    expect(run).toHaveAttribute('data-state', 'running');
    fireEvent.click(run);
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(1);

    await act(async () => { finish(); });
    await waitFor(() => expect(screen.getByLabelText('pages.runLinkedWorkflow:Adobe cron')).toHaveAttribute('data-state', 'success'));
  });

  it('disables "Run all" with a reason on another Page while a batch is still running', async () => {
    const otherPage = { ...page, id: 'page-2', title: 'Other Page', slug: 'other-page' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, otherPage]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === page.id ? detail : { ...detail, ...otherPage });
    vi.mocked(pagesApi.workflows).mockImplementation(async id => id === page.id
      ? [{ id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] }, { id: 'wf-2', name: 'Jira cron', enabled: true, step_names: ['publish'] }]
      : [{ id: 'wf-3', name: 'Other cron', enabled: true, step_names: ['publish'] }, { id: 'wf-4', name: 'Other digest', enabled: true, step_names: ['publish'] }]);
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation(() => new Promise<void>(() => {}));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    fireEvent.click(await screen.findByRole('button', { name: 'pages.runAllWorkflowsCount:2' }));
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(2);

    fireEvent.click(getCanonicalPageRow('Other Page'));
    await screen.findByLabelText('pages.runLinkedWorkflow:Other cron');
    const runAll = screen.getByRole('button', { name: 'pages.runAllWorkflowsReplaying' });
    expect(runAll).toBeDisabled();
    expect(runAll).toHaveAttribute('title', 'pages.runAllWorkflowsBusy');
    fireEvent.click(runAll);
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(2);
  });

  it('keeps "Run all" on the busy reason, not the empty-queue one, while the batch runs on the current Page', async () => {
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
      { id: 'wf-2', name: 'Jira cron', enabled: true, step_names: ['publish'] },
    ]);
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation(() => new Promise<void>(() => {}));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    fireEvent.click(await screen.findByRole('button', { name: 'pages.runAllWorkflowsCount:2' }));
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(2);

    const runAll = screen.getByRole('button', { name: 'pages.runAllProgress:0,2' });
    expect(runAll).toBeDisabled();
    expect(runAll).toHaveAttribute('title', 'pages.runAllWorkflowsBusy');
  });

  it('keeps "Run all" on the in-progress reason, not the empty-queue one, while a single workflow runs on the current Page', async () => {
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-1', name: 'Adobe cron', enabled: true, step_names: ['publish'] },
    ]);
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(workflowsApi.triggerStream).mockImplementation(() => new Promise<void>(() => {}));
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
    fireEvent.click(await screen.findByLabelText('pages.runLinkedWorkflow:Adobe cron'));
    expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(1);

    // The running workflow leaves the replay queue (0 queued) but the button
    // must say a run is in progress, not that nothing is enabled.
    // The label itself says so too ("Replay in progress…"), not only the tooltip.
    const runAll = screen.getByRole('button', { name: 'pages.runAllWorkflowsReplaying' });
    expect(runAll).toBeDisabled();
    expect(runAll).toHaveAttribute('title', 'pages.runAllWorkflowsRunning');
  });

  it('one Escape closes the Export popover first, the next one the Sync panel', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    const summary = screen.getByText('pages.export').closest('summary')!;
    fireEvent.click(summary);

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByTestId('live-page-export-menu')).not.toHaveAttribute('open');
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('live-page-recent-refreshes')).not.toBeInTheDocument();
  });

  it('"Run all workflows" is unavailable when no linked workflow is enabled', async () => {
    vi.mocked(workflowsApi.triggerStream).mockClear();
    vi.mocked(pagesApi.workflows).mockResolvedValue([
      { id: 'wf-3', name: 'Old import', enabled: false, step_names: ['publish'] },
    ]);
    render(<PagesPage />);
    fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));

    expect(screen.getByRole('button', { name: 'pages.runAllWorkflows' })).toBeDisabled();
    expect(workflowsApi.triggerStream).not.toHaveBeenCalled();
  });

  it('orders recent shortcuts on a large collection, excludes favorites, and keeps the complete canonical Page list', async () => {
    const favorite = {
      ...page,
      id: 'favorite-page',
      title: 'Favorite Page',
      slug: 'favorite-page',
      pinned: true,
      updated_at: '2026-08-31T10:00:00Z',
    };
    // KT-2335 — Recent shows from SMART_SECTIONS_MIN_ITEMS Pages, as in Projects and Discussions.
    const recentPages = Array.from({ length: 19 }, (_, index) => ({
      ...page,
      id: `recent-page-${index}`,
      title: `Recent Page ${index}`,
      slug: `recent-page-${index}`,
      updated_at: `2026-08-${String(30 - index).padStart(2, '0')}T10:00:00Z`,
    }));
    vi.mocked(pagesApi.list).mockResolvedValue([favorite, ...recentPages]);

    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    const favoriteSection = screen.getByText('pages.filter.favorites').closest('.collection-section') as HTMLElement;
    expect(within(favoriteSection).getByRole('button', { name: /pages\.filter\.favorites\s*1/ })).toHaveClass('collection-section-toggle');
    const recentSection = screen.getByText('disc.recent').closest('.collection-section') as HTMLElement;
    const canonicalSection = document.querySelector('[data-section-id="projects"]') as HTMLElement;
    expect([...recentSection.querySelectorAll('.collection-row-title-text')].map(node => node.textContent))
      .toEqual(recentPages.slice(0, 10).map(item => item.title));
    expect(within(recentSection).queryByText(favorite.title)).toBeNull();
    expect(within(favoriteSection).getByText(favorite.title)).toBeInTheDocument();
    expect(within(canonicalSection).getByText(favorite.title)).toBeInTheDocument();
    expect(canonicalSection.querySelectorAll('.collection-row')).toHaveLength(20);

    const recentToggle = within(recentSection).getByRole('button', { name: /disc\.recent/ });
    fireEvent.click(recentToggle);
    expect(recentToggle).toHaveAttribute('aria-expanded', 'false');
    expect(within(recentSection).queryByText('Recent Page 0')).toBeNull();
    await waitFor(() => expect(JSON.parse(
      localStorage.getItem('kronn:pageCollapsedSections') ?? '[]',
    )).toContain('recent'));
  });

  // KT-2335 — on a small collection Recent only repeated rows the full list shows.
  it('lists each Page once on a small collection, without a Recent section', async () => {
    const pages = Array.from({ length: 5 }, (_, index) => ({
      ...page, id: `small-${index}`, title: `Small Page ${index}`, slug: `small-${index}`,
    }));
    vi.mocked(pagesApi.list).mockResolvedValue(pages);
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    expect(document.querySelector('[data-section-id="recent"]')).toBeNull();
    expect(document.querySelectorAll('.collection-row')).toHaveLength(5);
  });

  it('searches, favorites and archives Pages with the library interactions', async () => {
    const other = { ...page, id: 'page-2', title: 'Jira Delivery', slug: 'jira-delivery' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
    const { container } = render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: 'Jira' } });
    expect(screen.getAllByText('Jira Delivery').length).toBeGreaterThan(0);
    expect(screen.queryByLabelText('pages.open:Adobe Signals')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: '' } });

    const favoriteButtons = screen.getAllByLabelText(/^pages\.favorite/);
    fireEvent.click(favoriteButtons[0]);
    await waitFor(() => expect(pagesApi.update).toHaveBeenCalledWith(page.id, { pinned: true }));
    await waitFor(() => {
      // The Page appears in both Favorites and the complete list, but each row
      // must render one star only: the stateful favorite action itself.
      const rows = Array.from(container.querySelectorAll('.collection-row'));
      expect(rows).toHaveLength(3);
      expect(rows.every(row => row.querySelectorAll('.lucide-star').length === 1)).toBe(true);
    });

    enterSelection();
    fireEvent.click(getCanonicalPageRow('Adobe Signals'));
    fireEvent.click(within(screen.getByRole('group', { name: 'collection.selection.label' })).getByRole('button', { name: 'pages.archive' }));
    const dialog = screen.getByRole('alertdialog', { name: 'pages.bulk.archiveTitle:1' });
    expect(dialog).toHaveAccessibleDescription('collection.confirm.itemName:Adobe Signals');
    fireEvent.click(within(dialog).getByRole('button', { name: 'pages.bulk.archiveAction:1' }));
    await waitFor(() => expect(pagesApi.update).toHaveBeenCalledWith(page.id, { archived: true }));
  });

  it('reports the Page it opens on its own, then opens the one the address names', async () => {
    const second: LivePage = { ...page, id: 'page-2', title: 'Beta Board', slug: 'beta-board' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, second]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === second.id ? { ...detail, ...second } : detail);
    const onSelectedPageChange = vi.fn();
    const view = render(<PagesPage selectedPageId={null} onSelectedPageChange={onSelectedPageChange} />);

    // Nothing named by the address: the library opens its first Page and says so.
    await waitFor(() => expect(onSelectedPageChange).toHaveBeenLastCalledWith(page.id));
    expect(getCanonicalPageRow('Adobe Signals')).toHaveAttribute('aria-current', 'true');

    // Back, a link: the address changes without a click in the page.
    view.rerender(<PagesPage selectedPageId={second.id} onSelectedPageChange={onSelectedPageChange} />);

    await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(second.id));
    await waitFor(() => expect(getCanonicalPageRow('Beta Board')).toHaveAttribute('aria-current', 'true'));
    expect(onSelectedPageChange).toHaveBeenLastCalledWith(second.id);
  });

  it('comes back to the address when the reader moved away and it is set again', async () => {
    const second: LivePage = { ...page, id: 'page-2', title: 'Beta Board', slug: 'beta-board' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, second]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === second.id ? { ...detail, ...second } : detail);
    const props = { onSelectedPageChange: vi.fn() };
    const view = render(<PagesPage selectedPageId={page.id} {...props} />);
    await waitFor(() => expect(getCanonicalPageRow('Adobe Signals')).toHaveAttribute('aria-current', 'true'));

    // The reader opens the second Page; the address is then set to the first
    // again (Back) while its id, as a prop, never changed.
    fireEvent.click(getCanonicalPageRow('Beta Board'));
    await waitFor(() => expect(getCanonicalPageRow('Beta Board')).toHaveAttribute('aria-current', 'true'));
    view.rerender(<PagesPage selectedPageId={page.id} {...props} />);

    await waitFor(() => expect(getCanonicalPageRow('Adobe Signals')).toHaveAttribute('aria-current', 'true'));
  });

  it('opens the Page the address names, not the last visit', async () => {
    const second: LivePage = { ...page, id: 'page-2', title: 'Beta Board', slug: 'beta-board' };
    localStorage.setItem('kronn:pageNavigation', JSON.stringify({ resourceId: page.id }));
    vi.mocked(pagesApi.list).mockResolvedValue([page, second]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === second.id ? { ...detail, ...second } : detail);

    render(<PagesPage selectedPageId={second.id} onSelectedPageChange={vi.fn()} />);

    await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(second.id));
    expect(vi.mocked(pagesApi.get).mock.calls[0][0]).toBe(second.id);
    await waitFor(() => expect(getCanonicalPageRow('Beta Board')).toHaveAttribute('aria-current', 'true'));
    expect(getCanonicalPageRow('Adobe Signals')).not.toHaveAttribute('aria-current', 'true');
  });

  it('uses the shared row menu and complete keyboard footer', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const { container } = render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    const row = getCanonicalPageRow('Adobe Signals').closest('.collection-row') as HTMLElement;
    fireEvent.click(within(row).getByRole('button', { name: 'collection.moreActions · Adobe Signals' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.copyId' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(page.id));
    fireEvent.click(within(row).getByRole('button', { name: 'collection.moreActions · Adobe Signals' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'pages.archive' }));
    // KT-1895 — a row's archive asks in a ConfirmDialog naming the Artifact.
    const dialog = await screen.findByRole('alertdialog', { name: 'pages.bulk.archiveTitle:1' });
    expect(pagesApi.update).not.toHaveBeenCalledWith(page.id, { archived: true });
    fireEvent.click(within(dialog).getByRole('button', { name: 'pages.bulk.archiveAction:1' }));
    await waitFor(() => expect(pagesApi.update).toHaveBeenCalledWith(page.id, { archived: true }));

    const footer = container.querySelector('.disc-sidebar-footer') as HTMLElement;
    expect(footer).toHaveTextContent('pages.sidebar.hint');
    expect(within(footer).getByText('↑↓')).toBeInTheDocument();
    expect(within(footer).getByText('/')).toBeInTheDocument();
  });

  it('keeps keyboard navigation, active-row state, and empty state in the custom sidebar renderer', async () => {
    const other = { ...page, id: 'page-2', title: 'Jira Delivery', slug: 'jira-delivery' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === other.id ? { ...detail, ...other } : detail);
    render(<PagesPage />);

    await screen.findByTestId('live-page-frame');
    const listSection = document.querySelector('[data-section-id="projects"]') as HTMLElement;
    const first = within(listSection).getByLabelText('pages.open:Adobe Signals');
    const second = within(listSection).getByLabelText('pages.open:Jira Delivery');
    expect(first).toHaveAttribute('aria-current', 'true');

    first.focus();
    fireEvent.keyDown(first, { key: 'ArrowDown' });
    expect(second).toHaveFocus();

    fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: 'No match' } });
    expect(screen.getByText('pages.noSearchResults')).toBeInTheDocument();
  });

  it('groups the canonical Page list under no-project and organization project folders', async () => {
    const projectPage = {
      ...page,
      id: 'page-project',
      project_id: 'project-alpha',
      title: 'Project health',
      slug: 'project-health',
    };
    const secondProjectPage = {
      ...page,
      id: 'page-project-beta',
      project_id: 'project-beta',
      title: 'Beta health',
      slug: 'beta-health',
    };
    vi.mocked(pagesApi.list).mockResolvedValue([page, projectPage, secondProjectPage]);

    render(<PagesPage projects={[
      { id: 'project-alpha', name: 'Alpha', repo_url: 'https://github.com/acme/alpha' } as never,
      { id: 'project-beta', name: 'Beta', repo_url: 'https://github.com/beta-inc/beta' } as never,
    ]} />);
    await screen.findByTestId('live-page-frame');

    const projectsSection = document.querySelector('[data-section-id="projects"]') as HTMLElement;
    const noProjectButton = within(projectsSection).getByRole('button', { name: /disc\.noProject/ });
    const projectButton = within(projectsSection).getByRole('button', { name: /Alpha/ });
    expect(noProjectButton).toHaveAttribute('aria-expanded', 'true');
    expect(projectButton).toHaveAttribute('aria-expanded', 'true');
    expect(within(projectsSection).getByLabelText('pages.open:Adobe Signals')).toBeInTheDocument();
    expect(within(projectsSection).getByLabelText('pages.open:Project health')).toBeInTheDocument();
    expect(within(projectsSection).getByText('acme')).toBeInTheDocument();
    expect(within(projectsSection).getByText('beta-inc')).toBeInTheDocument();
  });

  it('restores the selected Page and collapsed sidebar sections', async () => {
    const other = { ...page, id: 'page-2', title: 'Jira Delivery', slug: 'jira-delivery' };
    const otherDetail = { ...detail, ...other };
    localStorage.setItem('kronn:pageNavigation', JSON.stringify({ resourceId: other.id }));
    localStorage.setItem('kronn:pageCollapsedSections', JSON.stringify(['projects', 'archives']));
    vi.mocked(pagesApi.list).mockResolvedValue([page, other]);
    vi.mocked(pagesApi.get).mockImplementation(async id => id === other.id ? otherDetail : detail);

    render(<PagesPage />);

    await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(other.id));
    expect(screen.getByRole('heading', { name: other.title })).toBeInTheDocument();
    expect(screen.getByText('projects.title').closest('button')).toHaveAttribute('aria-expanded', 'false');
    expect(JSON.parse(localStorage.getItem('kronn:pageNavigation') ?? '{}')).toEqual({ resourceId: other.id });
  });

  it('temporarily expands matching sections without losing their saved state', async () => {
    localStorage.setItem('kronn:pageCollapsedSections', JSON.stringify(['projects', 'archives']));
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    const activeSection = screen.getByText('projects.title').closest('button');
    expect(activeSection).toHaveAttribute('aria-expanded', 'false');
    fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: 'Adobe' } });
    expect(activeSection).toHaveAttribute('aria-expanded', 'true');
    expect(getCanonicalPageRow('Adobe Signals')).toBeInTheDocument();
    expect(JSON.parse(localStorage.getItem('kronn:pageCollapsedSections') ?? '[]')).toEqual(['projects', 'archives']);
    fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: '' } });
    expect(activeSection).toHaveAttribute('aria-expanded', 'false');
  });

  it('falls back safely when the saved Page no longer exists', async () => {
    localStorage.setItem('kronn:pageNavigation', JSON.stringify({ resourceId: 'deleted-page' }));
    render(<PagesPage />);

    await waitFor(() => expect(pagesApi.get).toHaveBeenCalledWith(page.id));
    await waitFor(() => expect(JSON.parse(localStorage.getItem('kronn:pageNavigation') ?? '{}'))
      .toEqual({ resourceId: page.id }));
  });
});

// ─── Popover dismiss (KT-463) ──────────────────────────────────────────────
// The Export and Sync popovers are native <details>/<summary>: nothing about
// them closes on an outside click or Escape by default.

describe('PagesPage — popover dismiss (KT-463)', () => {
  it('clicking outside the Export popover closes it', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    expect(screen.getByTestId('live-page-export-menu')).toHaveAttribute('open');

    fireEvent.mouseDown(document.body);
    expect(screen.getByTestId('live-page-export-menu')).not.toHaveAttribute('open');
  });

  // KT-1900 — the side panel sits beside the page, as on every detail: a
  // click in the page does not close it; Escape and its cross do.
  it('clicking outside the Sync panel leaves it open', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();

    fireEvent.mouseDown(document.body);
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();
  });

  it('a click on a button inside the Export popover does not close it prematurely, and still exports', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));

    fireEvent.mouseDown(screen.getByRole('button', { name: 'PDF' }));
    expect(screen.getByTestId('live-page-export-menu')).toHaveAttribute('open');
    fireEvent.click(screen.getByRole('button', { name: 'PDF' }));
    await waitFor(() => expect(docsApi.generatePdf).toHaveBeenCalled());
  });

  it('a click inside the Sync panel does not close it, and the workflow link still navigates', async () => {
    const onNavigateWorkflow = vi.fn();
    render(<PagesPage onNavigateWorkflow={onNavigateWorkflow} />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));

    fireEvent.mouseDown(screen.getByRole('link', { name: 'Adobe cron' }));
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('link', { name: 'Adobe cron' }));
    expect(onNavigateWorkflow).toHaveBeenCalledWith('wf-1');
  });

  it('clicking inside the open Export popover leaves it open, and the Sync panel too', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    fireEvent.click(screen.getByText('pages.export'));
    fireEvent.click(screen.getByTestId('live-page-refresh-menu'));
    expect(screen.getByTestId('live-page-export-menu')).toHaveAttribute('open');
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();

    // Outside the Sync panel, but inside the Export popover.
    fireEvent.mouseDown(screen.getByRole('button', { name: 'PDF' }));
    expect(screen.getByTestId('live-page-export-menu')).toHaveAttribute('open');
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();
  });

  it('Escape closes the Export popover and returns focus to its summary', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const summary = screen.getByText('pages.export').closest('summary')!;
    fireEvent.click(summary);
    expect(screen.getByTestId('live-page-export-menu')).toHaveAttribute('open');

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByTestId('live-page-export-menu')).not.toHaveAttribute('open');
    expect(document.activeElement).toBe(summary);
  });

  it('Escape closes the Sync panel and returns focus to its trigger', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const trigger = screen.getByTestId('live-page-refresh-menu');
    fireEvent.click(trigger);
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('live-page-recent-refreshes')).not.toBeInTheDocument();
    expect(document.activeElement).toBe(trigger);
  });

  it('the trigger and the close button also close the Sync panel', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');
    const trigger = screen.getByTestId('live-page-refresh-menu');
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole('button', { name: 'pages.closeSyncPanel' }));
    expect(screen.queryByTestId('live-page-recent-refreshes')).not.toBeInTheDocument();

    fireEvent.click(trigger);
    expect(screen.getByTestId('live-page-recent-refreshes')).toBeInTheDocument();
    fireEvent.click(trigger);
    expect(screen.queryByTestId('live-page-recent-refreshes')).not.toBeInTheDocument();
  });

  it('Escape and an outside click are no-ops when no popover is open', async () => {
    render(<PagesPage />);
    await screen.findByTestId('live-page-frame');

    expect(() => {
      fireEvent.keyDown(document, { key: 'Escape' });
      fireEvent.mouseDown(document.body);
    }).not.toThrow();
    expect(screen.getByTestId('live-page-export-menu')).not.toHaveAttribute('open');
    expect(screen.queryByTestId('live-page-recent-refreshes')).not.toBeInTheDocument();
  });

  describe('header shared with the discussion (KT-1344, KT-1530)', () => {
    it('puts Open (primary), Sync, Export, Details and « … » in that order at the end of the header (KT-1898)', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const header = document.querySelector('.live-pages-viewer-header')!;
      const actions = header.querySelector('.ui-header-actions')!;
      const open = within(actions as HTMLElement).getByRole('link', { name: 'pages.openInNewTab:Adobe Signals' });
      const sync = screen.getByTestId('live-page-refresh-menu');
      const exportMenu = screen.getByTestId('live-page-export-menu');
      const details = screen.getByTestId('live-page-header-details-toggle');
      const menu = screen.getByTestId('live-page-header-menu');
      expect([...actions.children]).toEqual([open, sync, exportMenu, details, menu.closest('.ui-header-actions > *')]);
      expect(open).toHaveAttribute('data-variant', 'primary');
      expect(sync).toHaveAttribute('data-variant', 'neutral');
      expect(details).toHaveAttribute('data-variant', 'neutral');
      expect(sync).toHaveTextContent('pages.syncAction');
    });

    it('splits a heavy page once its preview is agreed, on the revision that was seen (KT-2076)', async () => {
      const seen = {
        seen: 'r1:4', html_before: 9000, html_after: 900, files: [{ path: 'js/a1.js', size_bytes: 8000, raw_base64_bytes: 0 }],
        datasets: [{ name: 'tracks', files: 2, bytes_before: 7000, bytes_after: 70, raw_base64_bytes: 5000 }],
      };
      vi.mocked(pagesApi.split).mockResolvedValueOnce(seen).mockResolvedValueOnce({ ...seen, revision: detail.revision });
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      headerAction('pages.split.action');
      const dialog = await screen.findByRole('alertdialog');
      expect(dialog).toHaveTextContent('js/a1.js');
      expect(dialog).toHaveTextContent('pages.split.raw');
      expect(pagesApi.split).toHaveBeenCalledTimes(1);
      fireEvent.click(within(dialog).getByRole('checkbox'));
      fireEvent.click(within(dialog).getByRole('button', { name: 'pages.split.confirm' }));
      await waitFor(() => expect(pagesApi.split).toHaveBeenLastCalledWith(detail.id, {
        apply: true, data: true, seen: 'r1:4',
      }));
    });

    it('asks nothing more when only the data of a page can move (KT-2076)', async () => {
      const seen = {
        seen: 'r1:4', html_before: 90, html_after: 90, files: [],
        datasets: [{ name: 'tracks', files: 2, bytes_before: 7000, bytes_after: 70, raw_base64_bytes: 0 }],
      };
      vi.mocked(pagesApi.split).mockResolvedValueOnce(seen).mockResolvedValueOnce({ ...seen, revision: detail.revision });
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      headerAction('pages.split.action');
      const dialog = await screen.findByRole('alertdialog');
      expect(dialog).toHaveTextContent('pages.split.onlyData');
      expect(within(dialog).queryByRole('checkbox')).toBeNull();
      fireEvent.click(within(dialog).getByRole('button', { name: 'pages.split.confirm' }));
      await waitFor(() => expect(pagesApi.split).toHaveBeenLastCalledWith(detail.id, { apply: true, data: true, seen: 'r1:4' }));
    });

    it('ends the « … » menu with Delete; every former header action stays reachable (KT-1898)', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      expect(screen.getByRole('heading', { level: 1, name: 'Adobe Signals' })).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'pages.favorite' })).toHaveAttribute('aria-pressed', 'false');
      fireEvent.click(screen.getByTestId('live-page-header-menu'));
      const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
      expect(items.map(item => item.textContent)).toEqual(['pages.editHtml', 'pages.split.action', 'pages.rename', 'pages.archive', 'pages.delete']);
      expect(items[4]).toHaveAttribute('data-destructive', 'true');
      fireEvent.click(items[4]);
      // KT-1895 — a ConfirmDialog naming the Artifact still guards it.
      const dialog = await screen.findByRole('alertdialog', { name: 'pages.bulk.deleteTitle:1' });
      expect(dialog).toHaveAccessibleDescription('collection.confirm.itemName:Adobe Signals\ncollection.confirm.irreversible');
      fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
      expect(pagesApi.delete).not.toHaveBeenCalled();
    });

    it('shows the sync freshness as a status badge beside the title', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const fresh = screen.getByTestId('live-page-sync-freshness');
      await waitFor(() => expect(fresh).toHaveTextContent(/^pages\.refreshSynced · /));
      expect(fresh).toHaveAttribute('data-state', 'synced');
      expect(fresh.closest('.ui-header-status')).not.toBeNull();
    });

    it('dates the sync from the last refresh, even one that changed nothing and left no journal entry', async () => {
      const refreshedAt = new Date(Date.now() - 60_000).toISOString();
      vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, last_published_at: refreshedAt });
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const fresh = screen.getByTestId('live-page-sync-freshness');
      await waitFor(() => expect(fresh).toHaveTextContent(`pages.refreshSynced · ${formatRelativeTime(refreshedAt, 'fr')}`));
      expect(screen.getByTestId('live-page-refresh-menu').title).toContain(formatRelativeTime(refreshedAt, 'fr'));
    });

    it('shows a standalone brief without promising a first run or offering an empty sync', async () => {
      vi.mocked(pagesApi.workflows).mockResolvedValue([]);
      vi.mocked(pagesApi.publications).mockResolvedValue([]);
      vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, datasets: [], last_published_at: null });
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      expect(screen.queryByTestId('live-page-sync-freshness')).not.toBeInTheDocument();
      expect(screen.queryByTestId('live-page-refresh-menu')).not.toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'pages.datasetStorage' })).not.toBeInTheDocument();
      expect(screen.getByTestId('live-page-export-menu')).toBeInTheDocument();
      fireEvent.click(screen.getByTestId('live-page-header-details-toggle'));
      expect(await screen.findByRole('tab', { name: /pages.linkedWorkflows/ })).toBeInTheDocument();
    });

    it('says the page is waiting for its first run when nothing was published yet', async () => {
      vi.mocked(pagesApi.publications).mockResolvedValue([]);
      vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, last_published_at: null });
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const fresh = await screen.findByTestId('live-page-sync-freshness');
      expect(fresh).toHaveTextContent('pages.refreshWaiting');
      expect(fresh).toHaveAttribute('data-state', 'waiting');
    });

    it('keeps the id next to the title, in the title block', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const title = document.querySelector('.live-pages-viewer-header .ui-header-title-row')!;
      expect(title.querySelector('h1')).toHaveTextContent('Adobe Signals');
      expect(title.querySelector('.copy-id-pill')).not.toBeNull();
    });

    it('opens Info from Details and keeps the Linked workflows tab distinct from its trigger', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const toggle = screen.getByTestId('live-page-header-details-toggle');
      expect(toggle).toHaveAttribute('aria-expanded', 'false');
      expect(toggle).toHaveAttribute('aria-controls', 'live-page-side-panel');
      expect(toggle).toHaveAttribute('title', 'ui.detail.detailsShow');
      expect(document.getElementById('live-page-side-panel')).toBeNull();

      fireEvent.click(toggle);
      const panel = document.getElementById('live-page-side-panel')!;
      expect(toggle).toHaveAttribute('aria-expanded', 'true');
      expect(toggle).toHaveAttribute('title', 'ui.detail.detailsHide');
      expect(within(panel).getByRole('tab', { name: 'pages.panelRail.info', selected: true })).toBeVisible();
      const workflows = within(panel).getByRole('tab', { name: 'pages.linkedWorkflows', selected: false });
      expect(workflows).toHaveAttribute('title', 'pages.linkedWorkflows');
      expect(panel).toHaveTextContent('pages.revisionSummary:3,2');
      expect(panel.querySelector('.live-page-slug-pill')).not.toBeNull();
      // The sync content is on the other tab.
      expect(screen.queryByTestId('live-page-sync-workflows')).toBeNull();

      fireEvent.click(toggle);
      expect(document.getElementById('live-page-side-panel')).toBeNull();
    });

    it('switches between the Linked workflows and Info tabs of the same panel', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const sync = screen.getByTestId('live-page-refresh-menu');
      const details = screen.getByTestId('live-page-header-details-toggle');

      fireEvent.click(sync);
      expect(screen.getByTestId('live-page-sync-workflows')).toBeInTheDocument();
      expect(sync).toHaveAttribute('aria-expanded', 'true');
      expect(details).toHaveAttribute('aria-expanded', 'false');

      fireEvent.click(screen.getByTestId('live-page-panel-tab-details'));
      expect(screen.queryByTestId('live-page-sync-workflows')).toBeNull();
      expect(details).toHaveAttribute('aria-expanded', 'true');
      expect(sync).toHaveAttribute('aria-expanded', 'false');

      fireEvent.click(screen.getByRole('tab', { name: 'pages.linkedWorkflows' }));
      expect(screen.getByRole('tabpanel', { name: 'pages.linkedWorkflows' })).toBeVisible();
      expect(screen.getByTestId('live-page-panel-tab-sync')).toHaveAttribute('aria-selected', 'true');
      fireEvent.click(details);
      // The header buttons are toggles for their own tab only.
      fireEvent.click(sync);
      expect(screen.getByTestId('live-page-sync-workflows')).toBeInTheDocument();
      expect(document.querySelectorAll('#live-page-side-panel')).toHaveLength(1);
    });

    it('does not remember anything in localStorage: no folded row is left', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      fireEvent.click(screen.getByTestId('live-page-header-details-toggle'));
      expect(localStorage.getItem('kronn:artifactHeaderDetails')).toBeNull();
    });

    it('returns focus to Details when its panel closes from the close button', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const details = screen.getByTestId('live-page-header-details-toggle');
      fireEvent.click(details);
      fireEvent.click(screen.getByRole('button', { name: 'pages.closeSyncPanel' }));
      expect(document.activeElement).toBe(details);
    });

    it('keeps a heavy Page warning on the visible row instead of the fold', async () => {
      vi.mocked(pagesApi.get).mockResolvedValue({ ...detail, html_size_bytes: 5 * 1024 * 1024 });
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const warning = await screen.findByLabelText(/pages\.htmlWeight\.veryHeavy/);
      expect(warning.closest('.ui-header-description')).not.toBeNull();
    });

    it('returns focus to the Sync trigger when the panel closes from its close button', async () => {
      render(<PagesPage />);
      await screen.findByTestId('live-page-frame');
      const trigger = screen.getByTestId('live-page-refresh-menu');
      fireEvent.click(trigger);
      fireEvent.click(screen.getByRole('button', { name: 'pages.closeSyncPanel' }));
      expect(document.activeElement).toBe(trigger);
    });
  });

  describe('"Sync the N workflows" count (KT-1344)', () => {
    const wf = (id: string, enabled = true) => ({ id, name: id, enabled, step_names: ['publish'] });

    it('reads the plain label, disabled with a reason, when nothing can be replayed', async () => {
      vi.mocked(pagesApi.workflows).mockResolvedValue([wf('wf-3', false)]);
      render(<PagesPage />);
      fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
      const button = screen.getByRole('button', { name: 'pages.runAllWorkflows' });
      expect(button).toBeDisabled();
      expect(button).toHaveAttribute('title', 'pages.runAllWorkflowsNone');
    });

    it('reads the singular label for one workflow', async () => {
      vi.mocked(pagesApi.workflows).mockResolvedValue([wf('wf-1'), wf('wf-3', false)]);
      render(<PagesPage />);
      fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
      const button = screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:1' });
      expect(button).toBeEnabled();
    });

    it('counts the queue run-all replays: enabled workflows only, and launches exactly that many', async () => {
      vi.mocked(pagesApi.workflows).mockResolvedValue([wf('wf-1'), wf('wf-2'), wf('wf-3', false), wf('wf-4')]);
      vi.mocked(workflowsApi.triggerStream).mockClear();
      vi.mocked(workflowsApi.triggerStream).mockImplementation(() => new Promise<void>(() => {}));
      render(<PagesPage />);
      fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));

      fireEvent.click(screen.getByRole('button', { name: 'pages.runAllWorkflowsCount:3' }));

      expect(workflowsApi.triggerStream).toHaveBeenCalledTimes(3);
      expect(vi.mocked(workflowsApi.triggerStream).mock.calls.map(call => call[0])).toEqual(['wf-1', 'wf-2', 'wf-4']);
      expect(screen.getByRole('button', { name: 'pages.runAllProgress:0,3' })).toBeDisabled();
    });

    it('follows the links when the Page changes', async () => {
      const otherPage = { ...page, id: 'page-2', title: 'Other Page', slug: 'other-page' };
      vi.mocked(pagesApi.list).mockResolvedValue([page, otherPage]);
      vi.mocked(pagesApi.get).mockImplementation(async id => id === page.id ? detail : { ...detail, ...otherPage });
      vi.mocked(pagesApi.workflows).mockImplementation(async id => id === page.id
        ? [wf('wf-1'), wf('wf-2')] : [wf('wf-5')]);
      render(<PagesPage />);
      fireEvent.click(await screen.findByTestId('live-page-refresh-menu'));
      expect(await screen.findByRole('button', { name: 'pages.runAllWorkflowsCount:2' })).toBeInTheDocument();

      fireEvent.click(getCanonicalPageRow('Other Page'));
      expect(await screen.findByRole('button', { name: 'pages.runAllWorkflowsCount:1' })).toBeInTheDocument();
    });
  });

  describe('run folders (KT-1990)', () => {
    const render1: LivePage = { ...page, id: 'render-main', title: 'Jeux · jeu · main', slug: 'jeux-jeu-main' };
    const render2: LivePage = { ...page, id: 'render-qwen', title: 'Jeux · jeu · Qwen', slug: 'jeux-jeu-qwen' };
    const link = (pageId: string, shadowId: string, label: string, model: string) => ({
      page_id: pageId, run_id: 'run-7', result_index: 0, step_name: 'jeu', shadow_id: shadowId, label, model,
      created_at: '2026-11-21T00:00:00Z',
    });
    const folder = (links: ReturnType<typeof link>[]) => ({
      run_id: 'run-7', workflow_id: 'wf', workflow_name: 'Jeux', run_number: 4, run_started_at: '2026-11-21T00:00:00Z',
      artifacts: links,
    });

    // KT-1893 — a folder is a section of the shell, its menu the section's « … ».
    const runFolder = (runId = 'run-7') => document.querySelector<HTMLElement>(`[data-section-id="run::${runId}"]`);
    const findRunFolder = () => waitFor(() => {
      const node = runFolder();
      expect(node).not.toBeNull();
      return node as HTMLElement;
    });
    const folderMenu = (runId = 'run-7', run = 4) => within(runFolder(runId) as HTMLElement)
      .getByRole('button', { name: `pages.runFolders.actions · pages.runFolders.folder:Jeux,${run}` });
    const chooseDeleteFolder = (runId = 'run-7', run = 4) => {
      fireEvent.click(folderMenu(runId, run));
      fireEvent.click(screen.getByRole('menuitem', { name: 'pages.runFolders.deleteFolder' }));
    };

    beforeEach(() => {
      vi.mocked(pagesApi.list).mockResolvedValue([page, render1, render2]);
      vi.mocked(pagesApi.runFolders).mockResolvedValue([folder([
        link('render-main', '', 'main', 'opus'), link('render-qwen', 'qwen', 'Qwen', 'qwen3'),
      ])]);
    });

    it('groups a run\'s renders in one folder, labelled by execution and model, out of the project tree', async () => {
      render(<PagesPage />);
      const folderNode = await findRunFolder();
      expect(within(folderNode).getByText('pages.runFolders.folder:Jeux,4')).toBeInTheDocument();
      const projects = document.querySelector('[data-section-id="projects"]') as HTMLElement;
      expect(within(projects).queryByLabelText('pages.open:Jeux · jeu · main')).toBeNull();
      expect(within(projects).getByLabelText('pages.open:Adobe Signals')).toBeInTheDocument();

      fireEvent.click(within(folderNode).getByText('pages.runFolders.folder:Jeux,4'));
      const rows = within(folderNode).getAllByRole('button', { name: /^pages\.open:Jeux/ });
      // The main execution reads the localised « main » label.
      expect(rows.map(row => row.querySelector('.collection-row-title-text')?.textContent))
        .toEqual(['wf.shadow.compare.main · opus', 'qwen3 (Qwen)']);
    });

    it('deleting one Artifact of the folder deletes it and the folder no longer lists it', async () => {
      render(<PagesPage />);
      const folderNode = await findRunFolder();
      fireEvent.click(within(folderNode).getByText('pages.runFolders.folder:Jeux,4'));
      // The server drops the link with the Artifact: the next read has one left.
      vi.mocked(pagesApi.list).mockResolvedValue([page, render1]);
      vi.mocked(pagesApi.runFolders).mockResolvedValue([folder([link('render-main', '', 'main', 'opus')])]);
      fireEvent.click(within(folderNode).getByRole('button', { name: 'collection.moreActions · Jeux · jeu · Qwen' }));
      fireEvent.click(screen.getByRole('menuitem', { name: 'pages.delete' }));
      const dialog = await screen.findByRole('alertdialog', { name: 'pages.bulk.deleteTitle:1' });
      fireEvent.click(within(dialog).getByRole('button', { name: 'pages.bulk.deleteAction:1' }));
      await waitFor(() => expect(pagesApi.delete).toHaveBeenCalledWith('render-qwen'));
      await waitFor(() => expect(within(runFolder() as HTMLElement).queryByText('qwen3 (Qwen)')).toBeNull());
      expect(within(runFolder() as HTMLElement).getByText('wf.shadow.compare.main · opus')).toBeInTheDocument();
    });

    // KT-1881 — the question is a ConfirmDialog, never window.confirm.
    it('« Delete the folder » asks first, deletes the run\'s Artifacts and keeps the rest', async () => {
      const nativeConfirm = vi.fn(() => true);
      vi.stubGlobal('confirm', nativeConfirm);
      vi.mocked(pagesApi.deleteRunFolder).mockResolvedValue({ count: 2 });
      render(<PagesPage />);
      await findRunFolder();
      vi.mocked(pagesApi.list).mockResolvedValue([page]);
      vi.mocked(pagesApi.runFolders).mockResolvedValue([]);
      chooseDeleteFolder();
      const dialog = await screen.findByRole('alertdialog', {
        name: 'pages.runFolders.deleteConfirmTitle:pages.runFolders.folder:Jeux,4',
      });
      expect(within(dialog).getByText('pages.runFolders.deleteConfirm:2')).toBeInTheDocument();
      expect(pagesApi.deleteRunFolder).not.toHaveBeenCalled();
      fireEvent.click(within(dialog).getByRole('button', { name: 'pages.runFolders.deleteFolder' }));
      expect(nativeConfirm).not.toHaveBeenCalled();
      await waitFor(() => expect(pagesApi.deleteRunFolder).toHaveBeenCalledWith('run-7'));
      expect(screen.queryByRole('alertdialog')).toBeNull();
      await waitFor(() => expect(runFolder()).toBeNull());
      expect(getCanonicalPageRow('Adobe Signals')).toBeInTheDocument();
    });

    // KT-2033 — the last folder gone, its section goes with it: the focus moves
    // to the sidebar section that followed it, never to the page body.
    it('deleting the only run folder hands the focus to the Projects section toggle', async () => {
      vi.mocked(pagesApi.deleteRunFolder).mockResolvedValue({ count: 2 });
      render(<PagesPage />);
      await findRunFolder();
      vi.mocked(pagesApi.list).mockResolvedValue([page]);
      vi.mocked(pagesApi.runFolders).mockResolvedValue([]);
      chooseDeleteFolder();
      const dialog = await screen.findByRole('alertdialog');
      fireEvent.click(within(dialog).getByRole('button', { name: 'pages.runFolders.deleteFolder' }));
      await waitFor(() => expect(document.querySelector('[data-section-id="run-folders"]')).toBeNull());
      const projects = document.querySelector('[data-section-id="projects"] > .collection-section-header > .collection-section-toggle');
      expect(projects).not.toBeNull();
      await waitFor(() => expect(document.activeElement).toBe(projects));
    });

    it('« Delete the folder » cancelled in its dialog deletes nothing and keeps the folder', async () => {
      render(<PagesPage />);
      await findRunFolder();
      chooseDeleteFolder();
      const dialog = await screen.findByRole('alertdialog');
      fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
      await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
      expect(pagesApi.deleteRunFolder).not.toHaveBeenCalled();
      expect(runFolder() as HTMLElement).toBeInTheDocument();
      // KT-2033 — nothing deleted: the focus is back on the folder's « … ».
      await waitFor(() => expect(folderMenu()).toHaveFocus());
    });

    // KT-2033 — a folder gone, the focus moves to the next folder's header.
    it('deleting one of two folders hands the focus to the next folder', async () => {
      vi.mocked(pagesApi.runFolders).mockResolvedValue([
        folder([link('render-main', '', 'main', 'opus')]),
        { ...folder([{ ...link('render-qwen', 'qwen', 'Qwen', 'qwen3'), run_id: 'run-8' }]), run_id: 'run-8', run_number: 5 },
      ]);
      vi.mocked(pagesApi.deleteRunFolder).mockResolvedValue({ count: 1 });
      render(<PagesPage />);
      await findRunFolder();
      vi.mocked(pagesApi.runFolders).mockResolvedValue([
        { ...folder([{ ...link('render-qwen', 'qwen', 'Qwen', 'qwen3'), run_id: 'run-8' }]), run_id: 'run-8', run_number: 5 },
      ]);
      chooseDeleteFolder();
      fireEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: 'pages.runFolders.deleteFolder' }));
      await waitFor(() => expect(runFolder()).toBeNull());
      const next = (runFolder('run-8') as HTMLElement).querySelector(':scope > .collection-section-header > .collection-section-toggle');
      await waitFor(() => expect(document.activeElement).toBe(next));
    });

    it('opens a folder in a mosaic from its menu, in its order, and only from two Artifacts', async () => {
      const open = vi.spyOn(window, 'open').mockReturnValue(null);
      render(<PagesPage />);
      await findRunFolder();
      fireEvent.click(folderMenu());
      fireEvent.click(screen.getByRole('menuitem', { name: 'pages.runFolders.openMosaic' }));
      const url = String(open.mock.calls[0][0]);
      expect(new URLSearchParams(url.split('?')[1]).getAll('page')).toEqual(['render-main', 'render-qwen']);
      open.mockRestore();
    });

    // KT-1999 — a search opens the run folders, as it opens the project groups:
    // what it counts on the folder's badge is what it shows.
    it('opens the run folders while the search holds a query, and closes them again after', async () => {
      render(<PagesPage />);
      const folderNode = await findRunFolder();
      expect(within(folderNode).queryByText('qwen3 (Qwen)')).toBeNull();
      fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: 'Qwen' } });
      await waitFor(() => expect(within(runFolder() as HTMLElement).getByText('qwen3 (Qwen)')).toBeInTheDocument());
      fireEvent.change(screen.getByLabelText('pages.search'), { target: { value: '' } });
      await waitFor(() => expect(within(runFolder() as HTMLElement).queryByText('qwen3 (Qwen)')).toBeNull());
    });

    // KT-1999 — the library read that follows the delete reports its own failure.
    it('shows a failed read of the library after « Delete the folder »', async () => {
      vi.mocked(pagesApi.deleteRunFolder).mockResolvedValue({ count: 2 });
      render(<PagesPage />);
      await findRunFolder();
      vi.mocked(pagesApi.list).mockRejectedValue(new Error('The library is unreachable'));
      chooseDeleteFolder();
      const dialog = await screen.findByRole('alertdialog');
      fireEvent.click(within(dialog).getByRole('button', { name: 'pages.runFolders.deleteFolder' }));
      await waitFor(() => expect(pagesApi.deleteRunFolder).toHaveBeenCalledWith('run-7'));
      expect(await screen.findByText('The library is unreachable')).toBeInTheDocument();
    });
  });
});

// KT-1893 — inventory of what an Artifact row and its list offered before the
// shell drew them, and where each one is now. A feature that disappears fails here.
//
//   row "…" menu   copy ID, archive | restore, delete (last, destructive)
//   row star       add to / remove from Favorites
//   row title      the Artifact's title; in a run folder its execution · model, the title as tooltip
//   row meta       slug (run folder: the step), heavy HTML weight badge
//   sections       Favorites, Recent (10, from 20 Artifacts), Run renders (folder « … »: mosaic, delete the folder),
//                  Projects (no project, organisations, project folders), Archives; folding persisted
//   list bar       Import (page action), « … » select several / refresh; collapse
//   selection      mosaic layouts, archive, restore, delete
//   todo offer     Kronn's own todo board offer, above the shortcut hints
describe('Artifacts list row (KT-1893 inventory)', () => {
  it('keeps every row action, badge, section and list-bar entry', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const favorite: LivePage = { ...page, id: 'fav', title: 'Fav board', slug: 'fav-board', pinned: true, html_size_bytes: 5 * 1024 * 1024 };
    const archived: LivePage = { ...page, id: 'old', title: 'Old board', slug: 'old-board', archived: true };
    const inProject: LivePage = { ...page, id: 'alpha-page', title: 'Alpha board', slug: 'alpha-board', project_id: 'p-alpha' };
    const render1: LivePage = { ...page, id: 'render-main', title: 'Jeux · main', slug: 'jeux-main' };
    vi.mocked(pagesApi.list).mockResolvedValue([page, favorite, archived, inProject, render1]);
    vi.mocked(pagesApi.runFolders).mockResolvedValue([{
      run_id: 'run-7', workflow_id: 'wf', workflow_name: 'Jeux', run_number: 4, run_started_at: '2026-11-21T00:00:00Z',
      artifacts: [{ page_id: 'render-main', run_id: 'run-7', result_index: 0, step_name: 'jeu', shadow_id: '', label: 'main', model: 'opus', created_at: '2026-11-21T00:00:00Z' }],
    }]);
    // The offer re-reads its state on every list change; the next spec gets the default back.
    const installed = vi.mocked(pagesApi.defaultTodo).getMockImplementation();
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue({ state: 'removed', page_id: null, workflow_ids: [], own_page_id: null, update_available: false });
    onTestFinished(() => { vi.mocked(pagesApi.defaultTodo).mockImplementation(installed!); });
    render(<PagesPage projects={[{ id: 'p-alpha', name: 'Alpha' } as never]} />);
    await screen.findByTestId('live-page-frame');
    await waitFor(() => expect(document.querySelector('[data-section-id="run::run-7"]')).not.toBeNull());

    // Sections, and the project tree nested under Projects.
    const top = Array.from(document.querySelectorAll('.collection-shell-sections > .collection-section'), node => node.getAttribute('data-section-id'));
    expect(top).toEqual(['favorites', 'run-folders', 'projects', 'archives']);
    const projects = document.querySelector('[data-section-id="projects"]') as HTMLElement;
    expect(projects.querySelector('[data-section-id="__global__"]')).not.toBeNull();
    expect(projects.querySelector('[data-section-id="p-alpha"]')).not.toBeNull();

    // Title, meta and weight.
    const fav = document.querySelector('[data-section-id="favorites"] [data-row-id="fav"]') as HTMLElement;
    expect(fav).toHaveTextContent('fav-board');
    expect(fav.querySelector('.live-pages-weight-badge')).toHaveAttribute('data-weight', 'very-heavy');
    const runFolder = document.querySelector('[data-section-id="run::run-7"]') as HTMLElement;
    fireEvent.click(within(runFolder).getByText('pages.runFolders.folder:Jeux,4'));
    const render1Row = runFolder.querySelector('[data-row-id="render-main"]') as HTMLElement;
    expect(render1Row.querySelector('.collection-row-title-text')).toHaveAttribute('title', 'Jeux · main');
    expect(render1Row).toHaveTextContent('wf.shadow.compare.main · opus');
    expect(render1Row).toHaveTextContent('jeu');
    fireEvent.click(within(runFolder).getByRole('button', { name: 'pages.runFolders.actions · pages.runFolders.folder:Jeux,4' }));
    expect(screen.getByRole('menuitem', { name: 'pages.runFolders.openMosaic' })).toBeDisabled();
    expect(screen.getByRole('menuitem', { name: 'pages.runFolders.openMosaic' })).toHaveAttribute('title', 'pages.mosaic.minimum');
    expect(screen.getByRole('menuitem', { name: 'pages.runFolders.deleteFolder' })).toHaveAttribute('data-destructive', 'true');
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });

    // Row « … »: copy ID, archive, delete last; restore on an archived row; the star.
    const row = getCanonicalPageRow('Adobe Signals').closest('.collection-row') as HTMLElement;
    fireEvent.click(within(row).getByRole('button', { name: 'collection.moreActions · Adobe Signals' }));
    expect(Array.from(screen.getByRole('menu').querySelectorAll('[role="menuitem"]'), item => item.textContent))
      .toEqual(['disc.copyId', 'pages.archive', 'pages.delete']);
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.copyId' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(page.id));
    const old = document.querySelector('[data-section-id="archives"] [data-row-id="old"]') as HTMLElement;
    fireEvent.click(within(old).getByRole('button', { name: 'collection.moreActions · Old board' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'pages.restore' }));
    await waitFor(() => expect(pagesApi.update).toHaveBeenCalledWith('old', { archived: false }));
    fireEvent.click(within(row).getByRole('button', { name: 'pages.favorite · Adobe Signals' }));
    await waitFor(() => expect(pagesApi.update).toHaveBeenCalledWith(page.id, { pinned: true }));

    // List bar, footer offer.
    // KT-1897 — Import is the list's +.
    expect(screen.getByRole('button', { name: 'pages.import.title' })).toHaveClass('collection-shell-create');
    fireEvent.click(screen.getByRole('button', { name: 'collection.moreActions' }));
    expect(Array.from(screen.getByRole('menu').querySelectorAll('[role^="menuitem"]'), item => item.textContent))
      .toEqual(['collection.select', 'pages.refresh']);
    expect(await screen.findByTestId('default-todo-offer')).toBeInTheDocument();
  });
});
