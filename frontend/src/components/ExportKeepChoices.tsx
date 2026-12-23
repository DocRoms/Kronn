import { useT } from '../lib/I18nContext';
import { redactedFieldLabel, valuePlace } from '../lib/redactedFields';
import { TRUST_PROOF_SECTION, TrustSectionLink } from './TrustLevel';
import type { ExportKeepPreview } from '../types/generated';

export interface ExportKeepChoicesProps {
  /** The values the file masks, as the server listed them, and the ones kept. */
  offer: ExportKeepPreview;
  onKeep: (kept: string[]) => void;
  busy?: boolean;
  /** The dialog lists other things too: the section has its own title. */
  titled?: boolean;
}

const REASONS = ['uncertain_bounds', 'too_large', 'not_text'];

/**
 * KT-2580 — the values an export masks, one row each, masked by default. A row
 * says where the value is and shows the masked text around it, never the value.
 * Ticked, it is written in clear in the file, for the confirmation code.
 */
export function ExportKeepChoices({ offer, onKeep, busy = false, titled = false }: ExportKeepChoicesProps) {
  const { t, tp } = useT();
  const { choices, opened, kept, not_listed: notListed, enrolled } = offer;
  return (
    <section className="export-cited-urls" data-testid="export-keep">
      {titled && <h4 className="export-cited-missing-title">{t('exp.keep.title')}</h4>}
      <p className="export-cited-intro" data-testid="export-keep-why">{t('exp.keep.why')}</p>
      {!enrolled && (
        <p className="export-cited-warning" role="note" data-testid="export-keep-unavailable">
          {t('exp.keep.needsAuthenticator')}{' '}
          <TrustSectionLink section={TRUST_PROOF_SECTION}>{t('exp.keep.enable')}</TrustSectionLink>
        </p>
      )}
      <ul className="export-cited-list" aria-busy={busy || undefined}>
        {choices.map((choice, row) => {
          const id = choice.id;
          const label = redactedFieldLabel(choice.field, t);
          const where = valuePlace(choice, t);
          // Several values of one text: it is shown once, under the last of them.
          const text = choice.opens !== undefined && choices[row + 1]?.opens !== choice.opens
            ? opened[choice.opens] : undefined;
          return (
            <li key={id ?? `row-${row}`} className="export-cited-row" data-testid="export-keep-row">
              <div className="export-cited-head">
                <span className="export-cited-text">
                  <strong className="export-cited-name">{label}</strong>
                  <span className="export-cited-meta">{where}</span>
                  {(choice.before || choice.after) && (
                    <code className="export-cited-id" data-testid="export-keep-context">
                      {choice.before}<mark className="export-keep-mark">•••</mark>{choice.after}
                    </code>
                  )}
                  {id && !choice.before && !choice.after && <span className="export-cited-meta">{t('exp.keep.whole')}</span>}
                </span>
                {id && (
                  <label className="export-cited-keep">
                    <input type="checkbox" checked={kept.includes(id)} disabled={busy || !enrolled}
                      data-testid="export-keep-tick" aria-label={t('exp.keep.keepNamed', label, where)}
                      onChange={event => onKeep(event.target.checked ? [...kept, id] : kept.filter(other => other !== id))} />
                    <span aria-hidden="true">{t('exp.keep.keep')}</span>
                  </label>
                )}
              </div>
              {text !== undefined && (
                <div data-testid="export-keep-opens">
                  <p className="export-cited-hint">{t('exp.keep.opens')}</p>
                  <details>
                    <summary>{t('exp.keep.showText')}</summary>
                    <pre className="export-keep-text" tabIndex={0}>{text}</pre>
                  </details>
                </div>
              )}
              {!id && (
                <p className="export-cited-warning" role="note" data-testid="export-keep-refused">
                  {t(`exp.keep.refused.${REASONS.includes(choice.refused ?? '') ? choice.refused : 'uncertain_bounds'}`)}
                </p>
              )}
            </li>
          );
        })}
      </ul>
      {notListed > 0 && <p className="export-cited-hint" data-testid="export-keep-not-listed">{tp('exp.keep.notListed', notListed)}</p>}
      {kept.length > 0 && (
        <p className="export-cited-warning" role="status" data-testid="export-keep-clear">{tp('exp.keep.inClear', kept.length)}</p>
      )}
    </section>
  );
}
