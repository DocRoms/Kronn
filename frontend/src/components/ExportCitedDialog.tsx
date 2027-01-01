import { useId, useState } from 'react';
import { ChevronDown, ChevronRight, Loader2 } from 'lucide-react';
import { Dialog } from './ui/Dialog';
import { Button } from './ui/Button';
import { useT } from '../lib/I18nContext';
import { citationCounts, placeLabel } from '../lib/exportReport';
import type { CitedObject, ExportDataChoice, ExportedData, ExportKeepPreview } from '../types/generated';
import { ExportDataChoices } from './ExportDataChoices';
import { ExportKeepChoices } from './ExportKeepChoices';
import './ExportCitedDialog.css';

export interface ExportCitedDialogProps {
  /** What the file built with `excluded` says it cites, as the server sent it. */
  cited: CitedObject[];
  /** The ids the file was built without. */
  excluded: string[];
  /** What an Artifact's buttons run and the file was built with (KT-2673). */
  added?: string[];
  /** Builds the file again without the first ids and with the others. */
  onChange: (excluded: string[], added: string[]) => void;
  /** Downloads the file the summary describes. */
  onDownload: () => void;
  onCancel: () => void;
  /** The file is being built again: the summary waits for it. */
  busy?: boolean;
  /** Why the last rebuild failed; the summary still describes the file before it. */
  error?: string | null;
  /** What the last rebuild could not do, though the summary describes its file
   *  (a value to keep changed meanwhile: the file masks it). */
  notice?: string | null;
  /** KT-2580 — the values the file masks, each of which the user may keep. */
  offer?: ExportKeepPreview | null;
  /** Builds the file again keeping these entries. */
  onKeep?: (kept: string[]) => void;
  /** KT-1820 — the datasets of the file, whose values leave only when asked. */
  data?: ExportedData[];
  dataChoices?: ExportDataChoice[];
  onData?: (choices: ExportDataChoice[]) => void;
}

const NONE: string[] = [];
const KINDS = ['skill', 'directive', 'profile', 'page', 'workflow', 'quick_prompt', 'quick_api', 'quick_exec'];

/**
 * Shown before an export leaves when its texts cite objects by id outside
 * the typed fields and the declared refs (KT-2206, variant C): the file
 * carries them by default, one row per object, each one can be removed and
 * put back. Every change rebuilds the file, so the summary always describes
 * the file that downloads. What no longer exists here is listed apart and
 * cannot be added; what exists but cannot be carried says why. KT-2580 —
 * shown too when the file masks values, each of which the user may keep.
 * KT-2673 — what the buttons of a carried Artifact run is listed apart: left out
 * unless the user adds it.
 */
export function ExportCitedDialog({ cited, excluded, added = NONE, onChange, onDownload, onCancel, busy = false, error = null, notice = null, offer = null, onKeep, data = [], dataChoices = [], onData }: ExportCitedDialogProps) {
  const { t, tp } = useT();
  const baseId = useId();
  const available = cited.filter(object => !object.missing);
  const missing = cited.filter(object => object.missing);
  const isOffered = (object: CitedObject) => object.reason === 'page_action' || added.includes(object.id);
  const offered = available.filter(isOffered);
  const followed = available.filter(object => !isOffered(object));
  const included = followed.filter(object => object.included);
  const [unfolded, setUnfolded] = useState<Set<string>>(() => new Set());
  // The row whose button started the latest rebuild: its spinner shows only
  // while that rebuild is in flight (`busy`).
  const [clicked, setClicked] = useState<string | null>(null);
  const kind = (value: string) => (KINDS.includes(value) ? t(`exp.notCarried.kind.${value}`) : value);
  const onlyWorkflows = followed.length > 0 && followed.every(object => object.kind === 'workflow');
  const kept = offer?.kept.length ?? 0;
  // The file masks what is not kept: the title counts those, or the kept ones once none is left.
  const masked = offer ? offer.choices.length + offer.not_listed - kept : 0;
  const keepTitle = masked > 0 ? tp('exp.keep.dialogTitle', masked)
    : kept > 0 ? tp('exp.keep.dialogTitleKept', kept) : t('exp.keep.title');
  const title = cited.length === 0
    ? offer || data.length === 0 ? keepTitle : t('exp.data.title')
    : followed.length === 0
      ? offered.length > 0
        ? tp('exp.offered.title', offered.length)
        : tp('exp.cited.titleMissing', missing.length)
      : tp(onlyWorkflows ? 'exp.cited.titleWorkflows' : 'exp.cited.title', included.length);
  const nameOf = (id: string) => {
    const object = available.find(candidate => candidate.id === id);
    return object ? object.name || object.id : id;
  };

  const row = (object: CitedObject) => {
    const { steps, workflows } = citationCounts(object);
    const name = object.name || object.id;
    const isOpen = unfolded.has(object.id);
    const placesId = `${baseId}-${object.kind}-${object.id}`;
    const removed = excluded.includes(object.id);
    const broughtBack = object.reason === 'brought_back';
    // Remove what the file carries; put back only what was removed. A
    // removed row another one brings back is in the file anyway:
    // putting it back would build the same file.
    const offer = isOffered(object);
    const canToggle = !broughtBack && (offer || removed || object.included);
    const isAdd = offer && !added.includes(object.id);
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
              aria-label={t(isAdd ? 'exp.offered.addNamed' : removed ? 'exp.cited.putBackNamed' : 'exp.cited.removeNamed', name)}
              onClick={() => {
                setClicked(object.id);
                if (isAdd) onChange(excluded, [...added, object.id]);
                else if (offer) onChange(excluded, added.filter(id => id !== object.id));
                else onChange(removed ? excluded.filter(id => id !== object.id) : [...excluded, object.id], added);
              }}>
              {updating && <Loader2 size={14} className="export-cited-spinner" aria-hidden="true" />}
              {t(isAdd ? 'exp.offered.add' : removed ? 'exp.cited.putBack' : 'exp.cited.remove')}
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
        {object.reason && !broughtBack && object.reason !== 'page_action' && (
          <p className="export-cited-warning" role="note" data-testid="export-cited-reason">
            {t(`exp.cited.reason.${object.reason}`)}
          </p>
        )}
        {!object.included && !offer && (
          <p className="export-cited-warning" role="note" data-testid="export-cited-warning">
            {tp('exp.cited.removedWarning', Math.max(steps, 1))}
          </p>
        )}
      </li>
    );
  };

  const footer = <>
    <button type="button" className="btn btn-ghost" onClick={onCancel}>{t('common.cancel')}</button>
    <Button variant="primary" data-testid="export-cited-download" disabled={busy} onClick={onDownload}>
      {t(kept > 0 ? 'exp.keep.download' : 'exp.cited.download')}
    </Button>
  </>;

  return (
    <Dialog open onClose={onCancel} title={title} footer={footer} size="md" className="export-cited" data-testid="export-cited">
      <p className="export-cited-status" role="status" aria-live="polite" data-testid="export-cited-status">
        {busy && <><Loader2 size={14} className="export-cited-spinner" aria-hidden="true" />{t('exp.cited.updating')}</>}
      </p>
      {error && (
        <p className="export-cited-warning" role="alert" data-testid="export-cited-error">{error}</p>
      )}
      {notice && (
        <p className="export-cited-warning" role="alert" data-testid="export-cited-notice">{notice}</p>
      )}
      {data.length > 0 && onData && (
        <ExportDataChoices data={data} choices={dataChoices} onChange={onData} busy={busy} titled={cited.length > 0 || !!offer} />
      )}
      {offer && onKeep && (
        <ExportKeepChoices offer={offer} onKeep={onKeep} busy={busy} titled={cited.length > 0 || data.length > 0} />
      )}
      {followed.length > 0 && <>
        <p className="export-cited-intro" data-testid="export-cited-why">{t('exp.cited.why')}</p>
        <ul className="export-cited-list" aria-busy={busy || undefined}>
          {followed.map(row)}
        </ul>
      </>}
      {offered.length > 0 && (
        <section className="export-cited-missing" data-testid="export-offered">
          {followed.length > 0 && (
            <h4 className="export-cited-missing-title">{tp('exp.offered.title', offered.length)}</h4>
          )}
          <p className="export-cited-intro">{t('exp.offered.why')}</p>
          <ul className="export-cited-list" aria-busy={busy || undefined}>{offered.map(row)}</ul>
        </section>
      )}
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
      {cited.length > offered.length && (
        <p className="export-cited-hint" data-testid="export-cited-refs-hint">{t('exp.cited.refsHint')}</p>
      )}
    </Dialog>
  );
}
