// KT-1820 — the data an import brings beside the data already here, and the data it leaves empty.
import { useT } from '../lib/I18nContext';
import { dataKey as keyOf, pickOf, type DataPick, type DataPicks } from '../lib/importData';
import type { DataImportAction, EmptyImportedData, ImportedData } from '../types/generated';
import './ConnectionImportRows.css';

const ACTIONS: DataImportAction[] = ['keep', 'merge', 'replace'];

export function ImportDataChoices({ data, empty, picks, onPick, disabled }: {
  data: ImportedData[];
  empty: EmptyImportedData[];
  picks: DataPicks;
  onPick: (picks: DataPicks) => void;
  disabled: boolean;
}) {
  const { t, tp } = useT();
  return <>
    {data.map(item => {
      const pick: Partial<DataPick> = pickOf(item, picks) ?? { action: 'keep' };
      const merge = item.merges.find(way => way.key === pick.key) ?? item.merges[0];
      const change = (next: Omit<DataPick, 'seen'>) => onPick({ ...picks, [keyOf(item)]: { ...next, seen: item.seen } });
      const title = t('imp.data.title', item.dataset, item.page_title);
      return <section key={keyOf(item)} className="conn-import-followups import-copy" data-testid="import-data">
        <strong>{title}</strong>
        <fieldset disabled={disabled} aria-label={title}>
          {ACTIONS.filter(action => action !== 'merge' || merge).map(action => <label key={action}>
            <input type="radio" name={`import-data-${keyOf(item)}`} checked={pick.action === action}
              onChange={() => change({ action, ...(action === 'merge' && merge?.key ? { key: merge.key } : {}) })} />
            {t(`imp.data.${action}`)}</label>)}
        </fieldset>
        {!merge && <p className="conn-import-hint">{t('imp.data.noMerge')}</p>}
        {pick.action === 'merge' && merge && <>
          {merge.key && <label>{t('imp.data.key')}
            <select className="conn-import-select" value={merge.key} disabled={disabled}
              onChange={event => change({ action: 'merge', key: event.target.value })}>
              {item.merges.map(way => <option key={way.key} value={way.key}>{way.key}</option>)}
            </select></label>}
          <p className="conn-import-hint" data-testid="import-data-merge">
            {tp('imp.data.added', merge.added)} {tp('imp.data.replaced', merge.replaced)}
            {merge.dropped > 0 && <> {tp('imp.data.dropped', merge.dropped)}</>}</p>
        </>}
        {pick.action === 'replace' && <label>
          <input type="checkbox" checked={!!pick.confirmed} disabled={disabled}
            onChange={event => change({ action: 'replace', confirmed: event.target.checked })} />
          {t('imp.data.confirm')}</label>}
      </section>;
    })}
    {empty.length > 0 && <section className="conn-import-followups" data-testid="import-data-empty">
      <strong>{tp('imp.data.empty', empty.length)}</strong>
      <ul>{empty.map(item => <li key={keyOf(item)}>
        {item.dataset} ({item.page_title}) · {item.filled_by.length > 0
          ? t('imp.data.filledBy', item.filled_by.map(({ workflow, step }) => t('imp.data.filler', workflow, step)).join(', '))
          : t('imp.data.filledHere')}</li>)}</ul>
    </section>}
  </>;
}
