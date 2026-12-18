import { useId, useState } from 'react';
import { ChevronDown, ChevronRight, Loader2 } from 'lucide-react';
import { Dialog } from './ui/Dialog';
import { Button } from './ui/Button';
import { useT } from '../lib/I18nContext';
import { citationCounts, placeLabel } from '../lib/exportReport';
import type { CitedObject } from '../types/generated';
import { offerOf, type NotifyUrlChoice } from '../lib/redactedFields';
import { ExportNotifyUrls } from './ExportNotifyUrls';
import './ExportCitedDialog.css';

export interface ExportCitedDialogProps {
  /** What the file built with `excluded` says it cites, as the server sent it. */
  cited: CitedObject[];
  /** The ids the file was built without. */
  excluded: string[];
  /** Builds the file again without these ids; the summary follows. */
  onChange: (excluded: string[]) => void;
  /** Downloads the file the summary describes. */
  onDownload: () => void;
  onCancel: () => void;
  /** The file is being built again: the summary waits for it. */
  busy?: boolean;
  /** Why the last rebuild failed; the summary still describes the file before it. */
  error?: string | null;
  /** What the last rebuild could not do, though the summary describes its file
   *  (a notify URL to keep changed meanwhile: the file masks it). */
  notice?: string | null;
  /** KT-2329 — the notify URLs the file masks, each of which the user may keep. */
  urls?: NotifyUrlChoice[];
  /** The entries of `urls` the file is built keeping. */
  kept?: string[];
  /** The URLs the file masks that no row offers (a Gate's): the title counts them too. */
  alsoMasked?: number;
  /** Builds the file again keeping these entries. */
  onKeep?: (kept: string[]) => void;
}

const KINDS = ['skill', 'directive', 'profile', 'page', 'workflow', 'quick_prompt', 'quick_api', 'quick_exec'];

/**
 * Shown before an export leaves when its texts cite objects by id outside
 * the typed fields and the declared refs (KT-2206, variant C): the file
 * carries them by default, one row per object, each one can be removed and
 * put back. Every change rebuilds the file, so the summary always describes
 * the file that downloads. What no longer exists here is listed apart and
 * cannot be added; what exists but cannot be carried says why. KT-2329 —
 * shown too when the file masks a notify URL, which the user may keep.
 */
export function ExportCitedDialog({ cited, excluded, onChange, onDownload, onCancel, busy = false, error = null, notice = null, urls = [], kept = [], alsoMasked = 0, onKeep }: ExportCitedDialogProps) {
  const { t, tp } = useT();
  const baseId = useId();
  const available = cited.filter(object => !object.missing);
  const missing = cited.filter(object => object.missing);
  const included = available.filter(object => object.included);
  const [unfolded, setUnfolded] = useState<Set<string>>(() => new Set());
  // The row whose button started the latest rebuild: its spinner shows only
  // while that rebuild is in flight (`busy`).
  const [clicked, setClicked] = useState<string | null>(null);
  const kind = (value: string) => (KINDS.includes(value) ? t(`exp.notCarried.kind.${value}`) : value);
  const onlyWorkflows = available.length > 0 && available.every(object => object.kind === 'workflow');
  const choices = onKeep ? urls : [];
  // The file masks what is not kept: the title counts those, or the kept ones once none is left;
  // a rebuild that finds no URL left counts nothing.
  const masked = choices.filter(url => !url.keep || !kept.some(entry => offerOf(entry) === url.keep)).length
    + alsoMasked;
  const urlsTitle = masked > 0 ? tp('exp.keepUrls.dialogTitle', masked)
    : choices.length > 0 ? tp('exp.keepUrls.dialogTitleKept', choices.length) : t('exp.keepUrls.title');
  const title = cited.length === 0
    ? urlsTitle
    : available.length === 0
      ? tp('exp.cited.titleMissing', missing.length)
      : tp(onlyWorkflows ? 'exp.cited.titleWorkflows' : 'exp.cited.title', included.length);
  const nameOf = (id: string) => {
    const object = available.find(candidate => candidate.id === id);
    return object ? object.name || object.id : id;
  };

  const footer = <>
    <button type="button" className="btn btn-ghost" onClick={onCancel}>{t('common.cancel')}</button>
    <Button variant="primary" data-testid="export-cited-download" disabled={busy} onClick={onDownload}>
      {t('exp.cited.download')}
    </Button>
  </>;

  return (
    <Dialog open onClose={onCancel} title={title} footer={footer} size="md" className="export-cited" data-testid="export-cited">
      <p className="export-cited-status" role="status" aria-live="polite" data-testid="export-cited-status">
        {busy && <><Loader2 size={14} className="export-cited-spinner" aria-hidden="true" />{t('exp.cited.updating')}</>}
      </p>
      {error && (
        <p className="export-cited-warning" role="alert" data-testid="export-cited-error">{t('exp.cited.failed', error)}</p>
      )}
      {notice && (
        <p className="export-cited-warning" role="alert" data-testid="export-cited-notice">{notice}</p>
      )}
      {onKeep && choices.length > 0 && (
        <ExportNotifyUrls urls={choices} kept={kept} onKeep={onKeep} busy={busy} titled={cited.length > 0} />
      )}
      {/* A rebuild can leave nothing to choose (the Notify steps were removed meanwhile): say so. */}
      {cited.length === 0 && choices.length === 0 && (
        <p className="export-cited-intro" data-testid="export-cited-nothing">{t('exp.keepUrls.nothingLeft')}</p>
      )}
      {available.length > 0 && <>
        <p className="export-cited-intro" data-testid="export-cited-why">{t('exp.cited.why')}</p>
        <ul className="export-cited-list" aria-busy={busy || undefined}>
          {available.map(object => {
            const { steps, workflows } = citationCounts(object);
            const name = object.name || object.id;
            const isOpen = unfolded.has(object.id);
            const placesId = `${baseId}-${object.kind}-${object.id}`;
            const removed = excluded.includes(object.id);
            const broughtBack = object.reason === 'brought_back';
            // Remove what the file carries; put back only what was removed. A
            // removed row another one brings back is in the file anyway:
            // putting it back would build the same file.
            const canToggle = !broughtBack && (removed || object.included);
            const updating = busy && clicked === object.id;
            return (
              <li key={`${object.kind}:${object.id}`} className="export-cited-row" data-testid="export-cited-row"
                data-removed={removed ? 'true' : undefined}>
                <div className="export-cited-head">
                  <span className="export-cited-text">
                    <strong className="export-cited-name">{name}</strong>
                    <span className="export-cited-meta">
                      {kind(object.kind)} · {object.project ?? t('exp.cited.global')}
                    </span>
                  </span>
                  {canToggle && (
                    <button type="button" className="btn btn-ghost btn-sm" disabled={busy}
                      data-testid="export-cited-toggle"
                      aria-label={t(removed ? 'exp.cited.putBackNamed' : 'exp.cited.removeNamed', name)}
                      onClick={() => {
                        setClicked(object.id);
                        onChange(removed ? excluded.filter(id => id !== object.id) : [...excluded, object.id]);
                      }}>
                      {updating && <Loader2 size={14} className="export-cited-spinner" aria-hidden="true" />}
                      {t(removed ? 'exp.cited.putBack' : 'exp.cited.remove')}
                    </button>
                  )}
                </div>
                <button type="button" className="export-cited-where" aria-expanded={isOpen} aria-controls={placesId}
                  onClick={() => setUnfolded(previous => {
                    const next = new Set(previous);
                    if (!next.delete(object.id)) next.add(object.id);
                    return next;
                  })}>
                  {isOpen ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
                  {steps > 0
                    ? `${tp('exp.cited.inSteps', steps)} ${tp('exp.cited.ofWorkflows', workflows)}`
                    : t('exp.cited.namedIn', object.named_in.map(placeLabel).join(', '))}
                </button>
                <ul id={placesId} className="export-cited-places" data-testid="export-cited-places" hidden={!isOpen}>
                  {object.named_in.map(place => <li key={placeLabel(place) + (place.workflow_id ?? '')}>{placeLabel(place)}</li>)}
                </ul>
                {broughtBack && (
                  <p className="export-cited-warning" role="note" data-testid="export-cited-brought-back">
                    {t('exp.cited.broughtBack', nameOf(object.brought_by ?? ''))}
                  </p>
                )}
                {object.reason && !broughtBack && (
                  <p className="export-cited-warning" role="note" data-testid="export-cited-reason">
                    {t(`exp.cited.reason.${object.reason}`)}
                  </p>
                )}
                {!object.included && (
                  <p className="export-cited-warning" role="note" data-testid="export-cited-warning">
                    {tp('exp.cited.removedWarning', Math.max(steps, 1))}
                  </p>
                )}
              </li>
            );
          })}
        </ul>
      </>}
      {missing.length > 0 && (
        <section className="export-cited-missing" data-testid="export-cited-missing">
          <h4 className="export-cited-missing-title">{tp('exp.cited.missingTitle', missing.length)}</h4>
          <p className="export-cited-intro">{t('exp.cited.missingWhy')}</p>
          <ul className="export-cited-list">
            {missing.map(object => (
              <li key={`${object.kind}:${object.id}`} className="export-cited-row" data-testid="export-cited-missing-row">
                <span className="export-cited-text">
                  <span className="export-cited-meta">{kind(object.kind)}</span>
                  <code className="export-cited-id">{object.id}</code>
                  <span className="export-cited-meta">
                    {t('exp.cited.namedIn', object.named_in.map(placeLabel).join(', '))}
                  </span>
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
      {cited.length > 0 && (
        <p className="export-cited-hint" data-testid="export-cited-refs-hint">{t('exp.cited.refsHint')}</p>
      )}
    </Dialog>
  );
}
