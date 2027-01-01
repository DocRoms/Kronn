// KT-1820 — what leaves of the data, and what an import does with the data already here.
import { fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { ExportDataChoices } from '../ExportDataChoices';
import { dataChoices, dataPending, type DataPicks } from '../../lib/importData';
import { ImportDataChoices } from '../ImportDataChoices';
import type { ExportDataChoice, ExportedData, ImportedData } from '../../types/generated';

vi.mock('../../lib/I18nContext', () => ({ useT: () => ({
  locale: 'en',
  t: (key: string, ...args: unknown[]) => args.length ? `${key}:${args.join(',')}` : key,
  tp: (key: string, count: number) => `${key}:${count}`,
}) }));

describe('ExportDataChoices', () => {
  const sales: ExportedData = { page_id: 'p', page_title: 'Board', dataset: 'sales', kind: 'snapshot', declared: false, seen: 's',
    filled: true, points: 0, bytes: 2400, values: false,
    fields: [{ path: 'clients', types: ['object'], map: false }, { path: 'clients/Acme', types: ['integer'], map: false }] };
  const show = (item: ExportedData, choices: ExportDataChoice[] = []) => {
    const onChange = vi.fn();
    render(<ExportDataChoices data={[item]} choices={choices} onChange={onChange} />);
    return onChange;
  };

  it('leaves the values out until they are ticked, and shows every name that leaves', () => {
    const onChange = show(sales);
    expect(screen.getByTestId('export-data-values')).not.toBeChecked();
    expect(screen.getByTestId('export-data-format')).toHaveAttribute('open');
    expect(screen.getByText('clients › Acme')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('export-data-values'));
    expect(onChange).toHaveBeenCalledWith([{ page_id: 'p', dataset: 'sales', values: true, maps: [] }]);
  });

  it('takes names that are data out of the format, and puts them back', () => {
    const onChange = show(sales);
    fireEvent.click(screen.getByTestId('export-data-map'));
    expect(onChange).toHaveBeenCalledWith([{ page_id: 'p', dataset: 'sales', values: false, maps: ['clients'] }]);
  });

  it('offers no change of a declared format, and no value where there is none', () => {
    show({ ...sales, declared: true, filled: false });
    expect(screen.queryByTestId('export-data-map')).toBeNull();
    expect(screen.queryByTestId('export-data-values')).toBeNull();
    expect(screen.getByTestId('export-data-format')).not.toHaveAttribute('open');
  });
});

describe('ImportDataChoices', () => {
  const rows: ImportedData = { page_id: 'p', page_title: 'Board', dataset: 'rows', kind: 'collection', seen: 'here-1',
    merges: [{ key: 'id', added: 2, replaced: 1, dropped: 0 }, { key: 'slug', added: 3, replaced: 0, dropped: 0 }] };
  const sent: { picks: DataPicks } = { picks: {} };
  function Host({ data }: { data: ImportedData[] }) {
    const [picks, setPicks] = useState<DataPicks>({});
    return <ImportDataChoices data={data} picks={picks} disabled={false} onPick={next => { sent.picks = next; setPicks(next); }}
      empty={[{ page_id: 'p', page_title: 'Board', dataset: 'days', filled_by: [{ workflow: 'Collect', step: 'publish' }] },
        { page_id: 'p', page_title: 'Board', dataset: 'notes', filled_by: [] }]} />;
  }

  it('keeps what is here unless asked, and merges by the chosen field', () => {
    render(<Host data={[rows]} />);
    expect(screen.getByLabelText('imp.data.keep')).toBeChecked();
    expect(dataChoices([rows], {})).toEqual([]);
    fireEvent.click(screen.getByLabelText('imp.data.merge'));
    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'slug' } });
    expect(screen.getByTestId('import-data-merge')).toHaveTextContent('imp.data.added:3');
    expect(dataChoices([rows], sent.picks)).toEqual([{ page_id: 'p', dataset: 'rows', action: 'merge', seen: 'here-1', key: 'slug' }]);
  });

  it('replaces only once confirmed, and never merges what nothing tells apart', () => {
    const data = [{ ...rows, merges: [] }];
    render(<Host data={data} />);
    expect(screen.queryByLabelText('imp.data.merge')).toBeNull();
    fireEvent.click(screen.getByLabelText('imp.data.replace'));
    expect(dataPending(data, sent.picks)).toBe(true);
    fireEvent.click(screen.getByLabelText('imp.data.confirm'));
    expect(dataPending(data, sent.picks)).toBe(false);
  });

  it('names the only field, and the points the dataset will not keep', () => {
    render(<Host data={[{ ...rows, merges: [{ key: 'id', added: 2, replaced: 0, dropped: 4 }] }]} />);
    fireEvent.click(screen.getByLabelText('imp.data.merge'));
    expect(screen.getByRole('combobox')).toHaveTextContent('id');
    expect(screen.getByTestId('import-data-merge')).toHaveTextContent('imp.data.dropped:4');
  });

  it('forgets a choice made for other values, or for another copy', () => {
    const picks: DataPicks = { 'p:rows': { action: 'replace', seen: 'here-1', confirmed: true } };
    const other = [{ ...rows, seen: 'here-2' }];
    expect(dataChoices([rows], picks)).toHaveLength(1);
    expect(dataChoices(other, picks)).toEqual([]);
    render(<ImportDataChoices data={other} empty={[]} picks={picks} disabled={false} onPick={vi.fn()} />);
    expect(screen.getByLabelText('imp.data.keep')).toBeChecked();
  });

  it('says what arrives empty and what fills it', () => {
    render(<Host data={[]} />);
    expect(screen.getByTestId('import-data-empty')).toHaveTextContent('imp.data.filledBy:imp.data.filler:Collect,publish');
    expect(screen.getByTestId('import-data-empty')).toHaveTextContent('imp.data.filledHere');
  });
});
