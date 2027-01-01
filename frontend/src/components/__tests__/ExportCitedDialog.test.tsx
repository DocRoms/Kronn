import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { ExportCitedDialog } from '../ExportCitedDialog';
import type { CitedObject, CitedPlace } from '../../types/generated';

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
    expect(onChange).toHaveBeenLastCalledWith([JIRA_READ], []);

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
    expect(onChange).toHaveBeenLastCalledWith([], []);
    rebuilt(SUITE, []);
    expect(row()).not.toHaveAttribute('data-removed');
    expect(within(row()).queryByTestId('export-cited-warning')).toBeNull();
  });

  it('puts back a row the file was built without, whatever else is removed', () => {
    const { onChange } = open([{ ...SUITE[0], included: false }, SUITE[1]], [JIRA_READ, 'other']);
    fireEvent.click(screen.getByRole('button', { name: 'exp.cited.putBackNamed:autoCode — lecture Jira' }));
    expect(onChange).toHaveBeenLastCalledWith(['other'], []);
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
    expect(screen.getByRole('alert')).toHaveTextContent('Network down');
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
    const prompt = object('qp-1', 'Daily', manySteps.slice(0, 2), { kind: 'quick_prompt' });
    delete prompt.project;
    open([SUITE[0], prompt]);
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

// KT-2580 — the values the file masks, below what it carries.
describe('ExportCitedDialog — masked values (KT-2580)', () => {
  const choice = { kind: 'workflow_step', resource_id: 'wf-1', name: 'Nightly › ping', field: 'notify_config.url',
    step: 1, rollback: true, before: '', after: '', id: 'one' };
  const offer = { choices: [choice], opened: [] as string[], not_listed: 0, kept: [] as string[], approval: 'a', enrolled: true, filename: 'nightly.json', content: '{}', data: [] };
  const show = (over: object, onKeep = vi.fn()) => {
    render(<ExportCitedDialog cited={[]} excluded={[]} onChange={vi.fn()} onDownload={vi.fn()} onCancel={vi.fn()}
      offer={{ ...offer, ...over }} onKeep={onKeep} />);
    return onKeep;
  };

  it('names a rollback step as one, and a quick item by its kind', () => {
    show({ choices: [choice, { ...choice, id: 'two', kind: 'quick_exec', name: 'Read', step: undefined, rollback: false }] });
    const rows = screen.getAllByTestId('export-keep-row');
    expect(rows[0]).toHaveTextContent('exp.keep.rollbackStep:Nightly › ping · exp.keep.number:1');
    expect(rows[1]).toHaveTextContent('imp.redactedKind.quick_exec « Read »');
    expect(within(rows[0]).queryByTestId('export-keep-context')).toBeNull();
  });

  it('counts the values past the list as masked, and says they stay so', () => {
    show({ not_listed: 3 });
    expect(screen.getByRole('dialog', { name: 'exp.keep.dialogTitle:4' })).toBeInTheDocument();
    expect(screen.getByTestId('export-keep-not-listed')).toHaveTextContent('exp.keep.notListed:3');
  });

  it('shows once the text that keeping one of its values opens', () => {
    const inText = { ...choice, field: 'exec_args.1', before: 'login --token ', opens: 0 };
    show({ choices: [inText, { ...inText, id: 'two' }, { ...choice, id: 'three' }], opened: ['login --token •••\n--token •••'] });
    const opens = screen.getAllByTestId('export-keep-opens');
    expect(opens).toHaveLength(1);
    expect(screen.getAllByTestId('export-keep-row')[1]).toContainElement(opens[0]);
    expect(opens[0]).toHaveTextContent('login --token ••• --token •••');
  });

  it('masks a kept value again when it is unticked', () => {
    const onKeep = show({ kept: ['one'] });
    expect(screen.getByTestId('export-keep-clear')).toHaveTextContent('exp.keep.inClear:1');
    fireEvent.click(screen.getByTestId('export-keep-tick'));
    expect(onKeep).toHaveBeenCalledWith([]);
  });

  it('lists what the buttons of an Artifact run apart, left out until added (KT-2673)', () => {
    const onChange = vi.fn();
    const offered = object('wf-run', 'Relaunch', [{ owner: 'Team page' }], { included: false, reason: 'page_action' });
    const dialog = (cited: CitedObject[], added: string[]) => <ExportCitedDialog cited={cited} excluded={[]}
      added={added} onChange={onChange} onDownload={vi.fn()} onCancel={vi.fn()} />;
    const view = render(dialog([SUITE[0], offered], []));
    // The title still counts what the file carries.
    expect(screen.getByRole('dialog', { name: 'exp.cited.titleWorkflows:1' })).toBeInTheDocument();
    const section = screen.getByTestId('export-offered');
    expect(within(section).getAllByTestId('export-cited-row')).toHaveLength(1);
    expect(section).toHaveTextContent('exp.offered.why');
    expect(section).toHaveTextContent('exp.cited.namedIn:Team page');
    expect(within(section).queryByTestId('export-cited-warning')).toBeNull();
    fireEvent.click(within(section).getByRole('button', { name: 'exp.offered.addNamed:Relaunch' }));
    expect(onChange).toHaveBeenLastCalledWith([], ['wf-run']);

    const included = { ...offered, included: true };
    delete included.reason;
    view.rerender(dialog([SUITE[0], included], ['wf-run']));
    fireEvent.click(within(screen.getByTestId('export-offered')).getByRole('button', { name: 'exp.cited.removeNamed:Relaunch' }));
    expect(onChange).toHaveBeenLastCalledWith([], []);

    view.rerender(dialog([offered], []));
    expect(screen.getByRole('dialog', { name: 'exp.offered.title:1' })).toBeInTheDocument();
  });
});
