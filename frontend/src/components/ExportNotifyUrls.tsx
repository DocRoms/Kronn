import { useEffect, useState } from 'react';
import { useT } from '../lib/I18nContext';
import { workflows as workflowsApi } from '../lib/api';
import { keepShown, offerOf, redactedFieldLabel, type NotifyUrlChoice } from '../lib/redactedFields';

export interface ExportNotifyUrlsProps {
  /** The notify URLs the file masks, as the server listed them. */
  urls: NotifyUrlChoice[];
  /** The entries the file is built keeping (`keepShown`). */
  kept: string[];
  /** Builds the file again keeping these entries. */
  onKeep: (kept: string[]) => void;
  busy?: boolean;
  /** The dialog lists other things too: the section has its own title. */
  titled?: boolean;
}

/**
 * KT-2329 — the notify URLs of an export, each masked by default: a URL can
 * itself be the key. A row the user ticks is written as typed; one holding a
 * credential Kronn reads stays masked and says so. A value is read from the
 * saved workflow, never from the file; a ticked row keeps showing the value
 * it was ticked on, the one its entry binds and the file holds.
 */
export function ExportNotifyUrls({ urls, kept, onKeep, busy = false, titled = false }: ExportNotifyUrlsProps) {
  const { t } = useT();
  const values = useNotifyUrlValues(urls);
  const [ticked, setTicked] = useState<ReadonlyMap<string, string>>(() => new Map());
  return (
    <section className="export-cited-urls" data-testid="export-urls">
      {titled && <h4 className="export-cited-missing-title">{t('exp.keepUrls.title')}</h4>}
      <p className="export-cited-intro" data-testid="export-urls-why">{t('exp.keepUrls.why')}</p>
      <ul className="export-cited-list">
        {urls.map((url, row) => {
          const step = url.field.name;
          const keep = url.keep;
          const entry = keep ? kept.find(candidate => offerOf(candidate) === keep) : undefined;
          const checked = entry !== undefined;
          const value = !keep ? undefined : (entry !== undefined ? ticked.get(entry) : undefined) ?? values[keep];
          return (
            <li key={url.place ?? keep ?? `row-${row}`} className="export-cited-row" data-testid="export-url-row">
              <div className="export-cited-head">
                <span className="export-cited-text">
                  <strong className="export-cited-name">{redactedFieldLabel(url.field.field, t)}</strong>
                  <span className="export-cited-meta">
                    {t(url.steps === 'on_failure' ? 'exp.keepUrls.rollbackStep' : 'exp.keepUrls.step', step)}
                  </span>
                  {keep && (
                    <code className="export-cited-id" data-testid="export-url-value">
                      {value === undefined ? '…' : value ?? t('exp.keepUrls.unreadable')}
                    </code>
                  )}
                </span>
                {keep && (
                  <label className="export-cited-keep">
                    {/* Kept only once its value is shown; a kept one can always be masked again. */}
                    <input type="checkbox" checked={checked} disabled={busy || (!checked && typeof value !== 'string')}
                      data-testid="export-url-keep" aria-label={t('exp.keepUrls.keepNamed', step)}
                      onChange={event => {
                        const others = kept.filter(candidate => offerOf(candidate) !== keep);
                        if (!event.target.checked) return onKeep(others);
                        if (typeof value !== 'string') return;
                        const shown = keepShown(keep, value);
                        setTicked(previous => new Map(previous).set(shown, value));
                        onKeep([...others, shown]);
                      }} />
                    <span aria-hidden="true">{t('exp.keepUrls.keep')}</span>
                  </label>
                )}
              </div>
              {!keep && (
                <p className="export-cited-warning" role="note" data-testid="export-url-refused">
                  {t('exp.keepUrls.refused')}
                </p>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

const NONE_READ: Record<string, string | null> = {};

/** The value of each URL that can be kept, by its entry: `null` when its
 *  workflow cannot be read; absent while it loads. Read again with each
 *  rebuild of the file (a new `urls`), whose rows wait for that read: a value
 *  read for an earlier file may no longer be the step's. */
function useNotifyUrlValues(urls: NotifyUrlChoice[]): Record<string, string | null> {
  const [last, setLast] = useState<{ urls: NotifyUrlChoice[]; values: Record<string, string | null> } | null>(null);
  useEffect(() => {
    const rows = urls.flatMap(url => (url.keep !== null && url.stepIndex !== null
      ? [{ keep: url.keep, workflowId: url.workflowId, steps: url.steps, index: url.stepIndex }]
      : []));
    const ids = [...new Set(rows.map(row => row.workflowId))];
    let live = true;
    void Promise.all(ids.map(id => workflowsApi.get(id).then(workflow => [id, workflow] as const, () => [id, null] as const)))
      .then(read => {
        if (!live) return;
        const byId = new Map(read);
        const next: Record<string, string | null> = {};
        for (const { keep, workflowId, steps, index } of rows) {
          const workflow = byId.get(workflowId);
          const url = (steps === 'on_failure' ? workflow?.on_failure : workflow?.steps)?.[index]?.notify_config?.url;
          next[keep] = typeof url === 'string' ? url : null;
        }
        setLast({ urls, values: next });
      });
    return () => { live = false; };
  }, [urls]);
  return last?.urls === urls ? last.values : NONE_READ;
}
