import { describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { ExportCitedDialog } from '../ExportCitedDialog';
import { notifyUrlChoices } from '../../lib/redactedFields';
import type { CitedObject, CitedPlace } from '../../types/generated';

const mockWorkflowsApi = vi.hoisted(() => ({ get: vi.fn() }));
vi.mock('../../lib/api', () => ({ workflows: mockWorkflowsApi }));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    locale: 'fr',
    t: (key: string, ...args: (string | number)[]) => args.length > 0 ? `${key}:${args.join(',')}` : key,
    tp: (key: string, count: number, ...args: (string | number)[]) => `${key}:${[count, ...args].join(',')}`,
  }),
}));

const JIRA_READ = '0ceb120c-0000-4000-8000-000000000001';
const JIRA_MOVE = 'b688c940-0000-4000-8000-000000000002';
const ONCE = ['2ce54e58', '3e92aef5', 'f8cf91ee', '7853fc6e'].map(prefix => `${prefix}-0000-4000-8000-000000000003`);

/** 73 Exec steps spread over 22 workflows, as in « Suivi de la team ». */
const manySteps: CitedPlace[] = Array.from({ length: 73 }, (_, index) => ({
  workflow_id: `wf-${index % 22}`,
  owner: `autoCode ${index % 22}`,
  step: `step ${index}`,
}));
const object = (id: string, name: string, named_in: CitedPlace[], extra: Partial<CitedObject> = {}): CitedObject => ({
  kind: 'workflow', id, name, project: 'demo_web', included: true, missing: false, named_in, ...extra,
});
/** 6 objects, 73 + 73 + 4 = 150 citations: the KT-2206 measure. */
const SUITE: CitedObject[] = [
  object(JIRA_READ, 'autoCode — lecture Jira', manySteps),
  object(JIRA_MOVE, 'autoCode — transition Jira', manySteps),
  ...ONCE.map((id, index) => object(id, `phase ${index}`, [{ workflow_id: 'wf-state', owner: 'autoCode — état de la page', step: 'cycle' }])),
];
const MISSING: CitedObject = {
  kind: 'skill', id: 'custom-gone', name: '', included: false, missing: true,
  named_in: [{ workflow_id: 'wf-1', owner: 'PR review', step: 'publish' }],
};

const open = (cited: CitedObject[], excluded: string[] = []) => {
  const onDownload = vi.fn();
  const onCancel = vi.fn();
  const onChange = vi.fn();
  const view = render(<ExportCitedDialog cited={cited} excluded={excluded} onChange={onChange}
    onDownload={onDownload} onCancel={onCancel} />);
  /** The server built the file again: the dialog shows what it sent. */
  const rebuilt = (next: CitedObject[], nextExcluded: string[]) => view.rerender(
    <ExportCitedDialog cited={next} excluded={nextExcluded} onChange={onChange}
      onDownload={onDownload} onCancel={onCancel} />);
  return { onDownload, onCancel, onChange, rebuilt };
};

describe('ExportCitedDialog (KT-2206)', () => {
  it('renders 150 citations of 6 objects as 6 rows, counted in the title', () => {
    expect(SUITE.reduce((sum, item) => sum + item.named_in.length, 0)).toBe(150);
    open(SUITE);
    expect(screen.getByRole('dialog', { name: 'exp.cited.titleWorkflows:6' })).toBeInTheDocument();
    const rows = screen.getAllByTestId('export-cited-row');
    expect(rows).toHaveLength(6);
    expect(rows[0]).toHaveTextContent('autoCode — lecture Jira');
    expect(rows[0]).toHaveTextContent('exp.notCarried.kind.workflow · demo_web');
    expect(rows[0]).toHaveTextContent('exp.cited.inSteps:73 exp.cited.ofWorkflows:22');
    expect(rows[2]).toHaveTextContent('exp.cited.inSteps:1 exp.cited.ofWorkflows:1');
    // The raw id is not what a row shows.
    expect(rows[0]).not.toHaveTextContent(JIRA_READ);
    expect(screen.getByTestId('export-cited-why')).toHaveTextContent('exp.cited.why');
    expect(screen.getByTestId('export-cited-refs-hint')).toHaveTextContent('exp.cited.refsHint');
  });

  it('unfolds the steps that cite an object, from a button that controls them', () => {
    open(SUITE);
    const row = screen.getAllByTestId('export-cited-row')[2];
    const places = within(row).getByTestId('export-cited-places');
    expect(places).not.toBeVisible();
    const where = within(row).getByRole('button', { expanded: false });
    expect(where).toHaveAttribute('aria-controls', places.id);
    fireEvent.click(where);
    expect(where).toHaveAttribute('aria-expanded', 'true');
    expect(places).toBeVisible();
    expect(places).toHaveTextContent('autoCode — état de la page › cycle');
  });

  it('asks for the file without a removed row, then shows what the server built, and puts it back', () => {
    const { onChange, onDownload, rebuilt } = open(SUITE);
    fireEvent.click(screen.getByRole('button', { name: 'exp.cited.removeNamed:autoCode — lecture Jira' }));
    expect(onChange).toHaveBeenLastCalledWith([JIRA_READ]);

    // What only the removed object cited left with it: the server says so.
    const without = [{ ...SUITE[0], included: false }, ...SUITE.slice(1, 5)];
    rebuilt(without, [JIRA_READ]);
    const row = () => screen.getAllByTestId('export-cited-row')[0];
    expect(row()).toHaveAttribute('data-removed', 'true');
    expect(within(row()).getByTestId('export-cited-warning')).toHaveTextContent('exp.cited.removedWarning:73');
    expect(screen.getByRole('dialog', { name: 'exp.cited.titleWorkflows:4' })).toBeInTheDocument();
    expect(screen.getAllByTestId('export-cited-row')).toHaveLength(5);
    fireEvent.click(screen.getByTestId('export-cited-download'));
    expect(onDownload).toHaveBeenCalledTimes(1);

    fireEvent.click(within(row()).getByRole('button', { name: 'exp.cited.putBackNamed:autoCode — lecture Jira' }));
    expect(onChange).toHaveBeenLastCalledWith([]);
    rebuilt(SUITE, []);
    expect(row()).not.toHaveAttribute('data-removed');
    expect(within(row()).queryByTestId('export-cited-warning')).toBeNull();
  });

  it('puts back a row the file was built without, whatever else is removed', () => {
    const { onChange } = open([{ ...SUITE[0], included: false }, SUITE[1]], [JIRA_READ, 'other']);
    fireEvent.click(screen.getByRole('button', { name: 'exp.cited.putBackNamed:autoCode — lecture Jira' }));
    expect(onChange).toHaveBeenLastCalledWith(['other']);
  });

  it.each(['unreadable', 'too_many', 'too_large', 'out_of_scope'] as const)(
    'says in words why an object that exists cannot be carried (%s), with no button to include it',
    reason => {
      open([{ ...SUITE[2], included: false, reason }]);
      const row = screen.getByTestId('export-cited-row');
      expect(within(row).getByTestId('export-cited-reason')).toHaveTextContent(`exp.cited.reason.${reason}`);
      expect(within(row).getByTestId('export-cited-warning')).toHaveTextContent('exp.cited.removedWarning:1');
      expect(within(row).queryByTestId('export-cited-toggle')).toBeNull();
      expect(screen.getByRole('dialog', { name: 'exp.cited.titleWorkflows:0' })).toBeInTheDocument();
    },
  );

  it('offers no button on a row left out that was never removed, whatever the reason', () => {
    open([{ ...SUITE[2], included: false }]);
    expect(screen.queryByTestId('export-cited-toggle')).toBeNull();
  });

  it('keeps a removed row another one brings back, says so, and offers no button (the file is the same)', () => {
    open([
      object(JIRA_MOVE, 'B', manySteps.slice(0, 1)),
      object(JIRA_READ, 'A', manySteps.slice(0, 2), { reason: 'brought_back', brought_by: JIRA_MOVE }),
    ], [JIRA_READ]);
    const row = screen.getAllByTestId('export-cited-row')[1];
    expect(row).toHaveAttribute('data-removed', 'true');
    expect(within(row).getByTestId('export-cited-brought-back')).toHaveTextContent('exp.cited.broughtBack:B');
    expect(within(row).queryByTestId('export-cited-warning')).toBeNull();
    // Still in the file: counted.
    expect(screen.getByRole('dialog', { name: 'exp.cited.titleWorkflows:2' })).toBeInTheDocument();
    expect(within(row).queryByTestId('export-cited-toggle')).toBeNull();
    // The row that brings it back can still be removed.
    expect(within(screen.getAllByTestId('export-cited-row')[0]).getByTestId('export-cited-toggle'))
      .toHaveAccessibleName('exp.cited.removeNamed:B');
  });

  it('says the file is being built again, on the row clicked, and disables the choices', () => {
    const props = { cited: SUITE, excluded: [], onChange: vi.fn(), onDownload: vi.fn(), onCancel: vi.fn() };
    const view = render(<ExportCitedDialog {...props} />);
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
    fireEvent.click(screen.getByRole('button', { name: 'exp.cited.removeNamed:autoCode — lecture Jira' }));
    view.rerender(<ExportCitedDialog {...props} busy />);
    expect(screen.getByRole('status')).toHaveTextContent('exp.cited.updating');
    expect(screen.getByRole('status')).toHaveAttribute('aria-live', 'polite');
    const toggles = screen.getAllByTestId('export-cited-toggle');
    for (const toggle of toggles) expect(toggle).toBeDisabled();
    expect(toggles[0].querySelector('.export-cited-spinner')).not.toBeNull();
    expect(toggles[1].querySelector('.export-cited-spinner')).toBeNull();
    expect(screen.getByTestId('export-cited-download')).toBeDisabled();
    view.rerender(<ExportCitedDialog {...props} />);
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });

  it('shows a failed rebuild inside the dialog', () => {
    render(<ExportCitedDialog cited={SUITE} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()}
      onCancel={vi.fn()} error="Network down" />);
    expect(screen.getByRole('alert')).toHaveTextContent('exp.cited.failed:Network down');
  });

  it('lists an id that no longer exists here apart, says so and offers no way to include it', () => {
    open([...SUITE.slice(0, 1), MISSING]);
    expect(screen.getAllByTestId('export-cited-row')).toHaveLength(1);
    const missing = screen.getByTestId('export-cited-missing');
    expect(missing).toHaveTextContent('exp.cited.missingTitle:1');
    expect(missing).toHaveTextContent('exp.cited.missingWhy');
    const row = within(missing).getByTestId('export-cited-missing-row');
    expect(row).toHaveTextContent('exp.notCarried.kind.skill');
    expect(row).toHaveTextContent('custom-gone');
    expect(row).toHaveTextContent('exp.cited.namedIn:PR review › publish');
    expect(within(missing).queryAllByRole('button')).toHaveLength(0);
  });

  it('titles a summary of missing ids alone by their count', () => {
    open([MISSING]);
    expect(screen.getByRole('dialog', { name: 'exp.cited.titleMissing:1' })).toBeInTheDocument();
    expect(screen.queryAllByTestId('export-cited-row')).toHaveLength(0);
  });

  it('counts objects of several kinds as objects, and shows a global one as such', () => {
    open([SUITE[0], object('qp-1', 'Daily', manySteps.slice(0, 2), { kind: 'quick_prompt', project: undefined })]);
    expect(screen.getByRole('dialog', { name: 'exp.cited.title:2' })).toBeInTheDocument();
    expect(screen.getAllByTestId('export-cited-row')[1]).toHaveTextContent('exp.notCarried.kind.quick_prompt · exp.cited.global');
  });

  it('cancels from the button, the cross, the scrim and Escape, never from a click inside', () => {
    const { onDownload, onCancel } = open(SUITE);
    fireEvent.click(screen.getByTestId('export-cited'));
    expect(onCancel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }));
    fireEvent.click(screen.getByRole('button', { name: 'ui.overlay.close' }));
    fireEvent.click(document.querySelector('.ui-overlay-scrim')!);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(onCancel).toHaveBeenCalledTimes(4);
    expect(onDownload).not.toHaveBeenCalled();
  });
});

// KT-2329 — every notify URL is masked; the user may keep one, row by row.
describe('ExportCitedDialog — notify URLs (KT-2329)', () => {
  const ENTRY = 'wf-1.steps.1.notify_config.url#0123456789abcdef';
  /** Ticked on Ada's URL: the entry and the SHA-256 of that URL. */
  const ADA_SHOWN = `${ENTRY}#0c1f2522ca975928064829a8e1ee43a9fb9206660797abf05ef2d68644547ddf`;
  /** The SHA-256 of Eve's URL. */
  const EVE_DIGEST = 'e282719797c73289409abe27191f389b9ac4fca93c8b09f0edb9c6bf3933d446';
  const URLS = notifyUrlChoices([
    { kind: 'workflow_step', resource_id: 'wf-1', name: 'Prévenir Grace › ping', field: 'notify_config.url',
      keep: 'wf-1.steps.1.notify_config.url#0123456789abcdef', place: 'wf-1.steps.1.notify_config.url' },
    { kind: 'workflow_step', resource_id: 'wf-1', name: 'Prévenir Grace › slack', field: 'notify_config.url',
      keep_refused: 'secret', place: 'wf-1.steps.2.notify_config.url' },
  ]);
  const show = (cited: CitedObject[], kept: string[] = [], alsoMasked = 0) => {
    const onKeep = vi.fn();
    mockWorkflowsApi.get.mockReset();
    mockWorkflowsApi.get.mockResolvedValue({ steps: [{}, { notify_config: { url: 'https://example.test/hooks/ada' } }] });
    render(<ExportCitedDialog cited={cited} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()}
      onCancel={vi.fn()} urls={URLS} kept={kept} alsoMasked={alsoMasked} onKeep={onKeep} />);
    return onKeep;
  };

  it('opens on the masked URLs alone, names each by its label, shows its value, keeps none by default', async () => {
    const onKeep = show([]);
    expect(screen.getByRole('dialog', { name: 'exp.keepUrls.dialogTitle:2' })).toBeInTheDocument();
    expect(screen.getByTestId('export-urls-why')).toHaveTextContent('exp.keepUrls.why');
    const rows = screen.getAllByTestId('export-url-row');
    expect(rows[0]).toHaveTextContent('imp.redactedField.notifyUrl');
    expect(rows[0]).toHaveTextContent('exp.keepUrls.step:Prévenir Grace › ping');
    expect(rows[0]).not.toHaveTextContent('notify_config');
    expect(await within(rows[0]).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    expect(mockWorkflowsApi.get).toHaveBeenCalledWith('wf-1');
    const keep = within(rows[0]).getByRole('checkbox', { name: 'exp.keepUrls.keepNamed:Prévenir Grace › ping' });
    expect(keep).not.toBeChecked();
    fireEvent.click(keep);
    expect(onKeep).toHaveBeenCalledWith([ADA_SHOWN]);
    // A URL holding a secret Kronn reads: no choice, the reason, no value.
    expect(within(rows[1]).queryByRole('checkbox')).toBeNull();
    expect(within(rows[1]).getByTestId('export-url-refused')).toHaveTextContent('exp.keepUrls.refused');
    expect(within(rows[1]).queryByTestId('export-url-value')).toBeNull();
    expect(screen.queryByTestId('export-cited-refs-hint')).toBeNull();
  });

  it('shows a kept URL ticked and puts it back masked when unticked', () => {
    const onKeep = show([], [ADA_SHOWN]);
    const keep = screen.getByRole('checkbox', { name: 'exp.keepUrls.keepNamed:Prévenir Grace › ping' });
    expect(keep).toBeChecked();
    fireEvent.click(keep);
    expect(onKeep).toHaveBeenCalledWith([]);
  });

  it('reads a rollback step URL from the rollback steps and says it is one', async () => {
    mockWorkflowsApi.get.mockReset();
    mockWorkflowsApi.get.mockResolvedValue({
      steps: [{ notify_config: { url: 'https://example.test/hooks/step' } }],
      on_failure: [{ notify_config: { url: 'https://example.test/hooks/rollback' } }],
    });
    const urls = notifyUrlChoices([{ kind: 'workflow_step', resource_id: 'wf-1', name: 'Prévenir Grace › ping',
      field: 'notify_config.url', keep: 'wf-1.on_failure.0.notify_config.url#0123456789abcdef' }]);
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()}
      onCancel={vi.fn()} urls={urls} kept={[]} onKeep={vi.fn()} />);
    const row = screen.getByTestId('export-url-row');
    expect(row).toHaveTextContent('exp.keepUrls.rollbackStep:Prévenir Grace › ping');
    expect(await within(row).findByText('https://example.test/hooks/rollback')).toBeInTheDocument();
    expect(within(row).queryByText('https://example.test/hooks/step')).toBeNull();
  });

  // A refused row says where it sits too: a rollback step is named so, and
  // two refused rows of one name are two rows.
  it('names a refused rollback row as one, and keeps two refused rows of one name apart', () => {
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
    mockWorkflowsApi.get.mockReset();
    const refused = (place: string) => ({ kind: 'workflow_step', resource_id: 'wf-1', name: 'Prévenir Grace › slack',
      field: 'notify_config.url', keep_refused: 'secret', place });
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
      urls={notifyUrlChoices([refused('wf-1.steps.2.notify_config.url'), refused('wf-1.on_failure.0.notify_config.url')])}
      kept={[]} onKeep={vi.fn()} />);
    const rows = screen.getAllByTestId('export-url-row');
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent('exp.keepUrls.step:Prévenir Grace › slack');
    expect(rows[1]).toHaveTextContent('exp.keepUrls.rollbackStep:Prévenir Grace › slack');
    expect(errors.mock.calls.flat().join(' ')).not.toMatch(/same key/);
    errors.mockRestore();
    expect(mockWorkflowsApi.get).not.toHaveBeenCalled();
  });

  // Each rebuild sends its rows again: their values are read again, whatever
  // characters a workflow id holds.
  it('reads the values again with each rebuild of the file', async () => {
    mockWorkflowsApi.get.mockReset();
    const id = 'wf\n\n1';
    const build = () => notifyUrlChoices([{ kind: 'workflow_step', resource_id: id, name: 'Nightly › ping',
      field: 'notify_config.url', keep: `${id}.steps.0.notify_config.url#0123456789abcdef`, place: `${id}.steps.0.notify_config.url` }]);
    const answer = (url: string) => ({ steps: [{ notify_config: { url } }] });
    mockWorkflowsApi.get.mockResolvedValueOnce(answer('https://example.test/hooks/ada'));
    const dialog = (urls: ReturnType<typeof build>) => (
      <ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
        urls={urls} kept={[]} onKeep={vi.fn()} />);
    const view = render(dialog(build()));
    expect(await screen.findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    expect(mockWorkflowsApi.get).toHaveBeenCalledWith(id);
    mockWorkflowsApi.get.mockResolvedValueOnce(answer('https://example.test/hooks/ada-2'));
    view.rerender(dialog(build()));
    expect(await screen.findByText('https://example.test/hooks/ada-2')).toBeInTheDocument();
    expect(mockWorkflowsApi.get).toHaveBeenCalledTimes(2);
  });

  // A Gate's URL is masked too, with no row: the title counts it, kept or not.
  it('counts in its title every URL the file masks, a Gate\'s included', () => {
    show([], [], 1);
    expect(screen.getByRole('dialog', { name: 'exp.keepUrls.dialogTitle:3' })).toBeInTheDocument();
    cleanup();
    show([], [ADA_SHOWN], 1);
    expect(screen.getByRole('dialog', { name: 'exp.keepUrls.dialogTitle:2' })).toBeInTheDocument();
    cleanup();
    mockWorkflowsApi.get.mockResolvedValue({ steps: [] });
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
      urls={URLS.slice(0, 1)} kept={[ADA_SHOWN]} alsoMasked={1} onKeep={vi.fn()} />);
    expect(screen.getByRole('dialog', { name: 'exp.keepUrls.dialogTitle:1' })).toBeInTheDocument();
  });

  // The dialog reads a value apart from the file: a later read showing
  // another URL does not change the one a ticked row keeps, and shows.
  it('keeps showing the value a row was ticked on, whatever a later read shows', async () => {
    mockWorkflowsApi.get.mockReset();
    const answer = (url: string) => ({ steps: [{}, { notify_config: { url } }] });
    mockWorkflowsApi.get.mockResolvedValueOnce(answer('https://example.test/hooks/ada'));
    const onKeep = vi.fn();
    const dialog = (urls: typeof URLS, kept: string[]) => (
      <ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
        urls={urls} kept={kept} onKeep={onKeep} />);
    const view = render(dialog(URLS, []));
    const row = screen.getAllByTestId('export-url-row')[0];
    expect(await within(row).findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    fireEvent.click(within(row).getByRole('checkbox'));
    expect(onKeep).toHaveBeenLastCalledWith([ADA_SHOWN]);
    mockWorkflowsApi.get.mockResolvedValueOnce(answer('https://example.test/hooks/eve'));
    await act(async () => { view.rerender(dialog([...URLS], [ADA_SHOWN])); });
    expect(mockWorkflowsApi.get).toHaveBeenCalledTimes(2);
    const after = screen.getAllByTestId('export-url-row')[0];
    expect(within(after).getByTestId('export-url-value')).toHaveTextContent('https://example.test/hooks/ada');
    expect(within(after).getByRole('checkbox')).toBeChecked();
  });

  // No row left to keep: the values read go, and a row offered again waits for its own read.
  it('drops the values read once no row can be kept', async () => {
    mockWorkflowsApi.get.mockReset();
    mockWorkflowsApi.get.mockResolvedValueOnce({ steps: [{}, { notify_config: { url: 'https://example.test/hooks/ada' } }] });
    const dialog = (urls: typeof URLS) => (
      <ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
        urls={urls} kept={[]} onKeep={vi.fn()} />);
    const view = render(dialog(URLS));
    expect(await screen.findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    await act(async () => { view.rerender(dialog(URLS.slice(1))); });
    mockWorkflowsApi.get.mockReturnValueOnce(new Promise(() => {}));
    view.rerender(dialog([...URLS]));
    expect(screen.getAllByTestId('export-url-value')[0]).toHaveTextContent(/^…$/);
    expect(screen.getAllByTestId('export-url-keep')[0]).toBeDisabled();
  });

  // A rebuild after a 409 finds no URL left (the step was emptied): no count in the title.
  it('titles a rebuild that finds no URL left without a count', () => {
    mockWorkflowsApi.get.mockReset();
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
      urls={[]} kept={[]} alsoMasked={0} onKeep={vi.fn()} notice="changed" />);
    expect(screen.getByRole('dialog', { name: 'exp.keepUrls.title' })).toBeInTheDocument();
    expect(screen.queryByTestId('export-urls')).toBeNull();
    expect(screen.getByTestId('export-cited-notice')).toHaveTextContent(/^changed$/);
  });

  // The Notify steps were removed while the dialog was open: its body says so, never empty.
  it('says there is nothing left to choose once a rebuild finds no URL and cites nothing', () => {
    mockWorkflowsApi.get.mockReset();
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
      urls={[]} kept={[]} alsoMasked={0} onKeep={vi.fn()} />);
    expect(screen.getByTestId('export-cited-nothing')).toHaveTextContent('exp.keepUrls.nothingLeft');
    expect(screen.getByTestId('export-cited-download')).toBeEnabled();
  });

  it('keeps the list alone while a row is left to choose', () => {
    show([]);
    expect(screen.queryByTestId('export-cited-nothing')).toBeNull();
  });

  // A rebuild after a 409 sends the same entry for a URL that changed: the
  // row waits for the new value, never offering the old one to tick.
  it('never offers a value read for an earlier file once the file is rebuilt', async () => {
    mockWorkflowsApi.get.mockReset();
    const answer = (url: string) => ({ steps: [{}, { notify_config: { url } }] });
    mockWorkflowsApi.get.mockResolvedValueOnce(answer('https://example.test/hooks/ada'));
    const onKeep = vi.fn();
    const dialog = (urls: typeof URLS) => (
      <ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
        urls={urls} kept={[]} onKeep={onKeep} />);
    const view = render(dialog(URLS));
    expect(await screen.findByText('https://example.test/hooks/ada')).toBeInTheDocument();
    let resolve: (workflow: ReturnType<typeof answer>) => void = () => {};
    mockWorkflowsApi.get.mockReturnValueOnce(new Promise(done => { resolve = done; }));
    view.rerender(dialog([...URLS]));
    const value = () => screen.getAllByTestId('export-url-value')[0];
    const keep = () => screen.getAllByTestId('export-url-keep')[0];
    expect(screen.queryByText('https://example.test/hooks/ada')).toBeNull();
    expect(value()).toHaveTextContent(/^…$/);
    expect(keep()).toBeDisabled();
    fireEvent.click(keep());
    expect(onKeep).not.toHaveBeenCalled();
    await act(async () => { resolve(answer('https://example.test/hooks/eve')); });
    expect(value()).toHaveTextContent('https://example.test/hooks/eve');
    expect(keep()).toBeEnabled();
    fireEvent.click(keep());
    expect(onKeep).toHaveBeenCalledWith([`${ENTRY}#${EVE_DIGEST}`]);
  });

  it('shows what the last rebuild could not do apart from a failure', () => {
    mockWorkflowsApi.get.mockReset();
    mockWorkflowsApi.get.mockResolvedValue({ steps: [] });
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
      urls={URLS} kept={[]} onKeep={vi.fn()} notice="changed" />);
    expect(screen.getByTestId('export-cited-notice')).toHaveTextContent(/^changed$/);
    expect(screen.queryByTestId('export-cited-error')).toBeNull();
  });

  it('lists the URLs under their own title beside the cited objects', () => {
    show(SUITE);
    expect(screen.getByRole('dialog', { name: 'exp.cited.titleWorkflows:6' })).toBeInTheDocument();
    expect(within(screen.getByTestId('export-urls')).getByRole('heading')).toHaveTextContent('exp.keepUrls.title');
    expect(screen.getByTestId('export-cited-refs-hint')).toBeInTheDocument();
  });
});
