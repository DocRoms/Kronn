// KT-1820 — the data of an export: what each dataset expects always leaves, its values only when asked.
import { useT } from '../lib/I18nContext';
import type { ExportDataChoice, ExportedData } from '../types/generated';

export interface ExportDataChoicesProps {
  data: ExportedData[];
  choices: ExportDataChoice[];
  onChange: (choices: ExportDataChoice[]) => void;
  busy?: boolean;
  /** The dialog lists other things too: the section has its own title. */
  titled?: boolean;
}

const TYPES = ['string', 'number', 'integer', 'boolean', 'null', 'object', 'array'];

/**
 * One row per dataset. A format Kronn read from the values is shown whole before it leaves: a name
 * that is itself a value (a client, a city) is taken out of it by reading its object as a table.
 */
export function ExportDataChoices({ data, choices, onChange, busy = false, titled = false }: ExportDataChoicesProps) {
  const { t, tp, locale } = useT();
  const size = (bytes: number) => new Intl.NumberFormat(locale, { style: 'unit', maximumFractionDigits: 1,
    ...(bytes < 1000 ? { unit: 'byte', unitDisplay: 'long' } : bytes < 1e6 ? { unit: 'kilobyte' } : { unit: 'megabyte' }) })
    .format(bytes < 1000 ? bytes : bytes < 1e6 ? bytes / 1000 : bytes / 1e6);
  return (
    <section className="export-cited-urls" data-testid="export-data">
      {titled && <h4 className="export-cited-missing-title">{t('exp.data.title')}</h4>}
      <p className="export-cited-intro">{t('exp.data.why')}</p>
      <ul className="export-cited-list" aria-busy={busy || undefined}>
        {data.map(item => {
          const own = (choice: ExportDataChoice) => choice.page_id === item.page_id && choice.dataset === item.dataset;
          const choice = choices.find(own) ?? { page_id: item.page_id, dataset: item.dataset, values: false, maps: [] };
          const change = (next: Partial<ExportDataChoice>) => onChange([...choices.filter(other => !own(other)), { ...choice, ...next }]);
          const weight = !item.filled ? t('exp.data.empty')
            : item.kind === 'time_series' ? `${tp('exp.data.points', item.points)} · ${size(item.bytes)}` : size(item.bytes);
          return (
            <li key={`${item.page_id}:${item.dataset}`} className="export-cited-row" data-testid="export-data-row">
              <div className="export-cited-head">
                <span className="export-cited-text">
                  <strong className="export-cited-name">{item.dataset}</strong>
                  <span className="export-cited-meta">{item.page_title} · {weight}</span>
                </span>
                {item.filled && (
                  <label className="export-cited-keep">
                    <input type="checkbox" checked={choice.values} disabled={busy} data-testid="export-data-values"
                      aria-label={t('exp.data.includeNamed', item.dataset)} onChange={event => change({ values: event.target.checked })} />
                    <span aria-hidden="true">{t('exp.data.include')}</span>
                  </label>
                )}
              </div>
              {item.fields.length === 0 ? <p className="export-cited-hint">{t('exp.data.noFormat')}</p> : (
                <details open={!item.declared} data-testid="export-data-format">
                  <summary>{t(item.declared ? 'exp.data.declared' : 'exp.data.read')}</summary>
                  <ul className="export-data-fields">
                    {item.fields.map(field => {
                      const name = field.path ? field.path.split('/').map(part => part === '*' ? t('exp.data.each') : part).join(' › ') : t('exp.data.whole');
                      const table = choice.maps.includes(field.path);
                      return (
                        <li key={field.path}>
                          <code className="export-cited-id">{name}</code>{' '}
                          <span className="export-cited-meta">
                            {field.map ? t('exp.data.table') : field.types.map(type => TYPES.includes(type) ? t(`exp.data.type.${type}`) : type).join(', ')}
                          </span>
                          {!item.declared && field.types.includes('object') && (table || !field.map) && (
                            <button type="button" className="btn btn-ghost btn-sm" disabled={busy} data-testid="export-data-map"
                              aria-label={t(table ? 'exp.data.asFieldsNamed' : 'exp.data.asTableNamed', name)}
                              onClick={() => change({ maps: table ? choice.maps.filter(path => path !== field.path) : [...choice.maps, field.path] })}>
                              {t(table ? 'exp.data.asFields' : 'exp.data.asTable')}
                            </button>
                          )}
                        </li>
                      );
                    })}
                  </ul>
                </details>
              )}
            </li>
          );
        })}
      </ul>
      {data.some(item => item.values) && (
        <p className="export-cited-warning" role="status" data-testid="export-data-clear">{t('exp.data.inFile')}</p>
      )}
    </section>
  );
}
