/** KT-2772 — how many revisions this Artifact keeps, what they weigh, and how to keep fewer. */
import { useCallback, useState } from 'react';
import { History, Trash2 } from 'lucide-react';
import { pages as pagesApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { localizedRefusal } from '../lib/userError';
import { useFormatBytes } from '../hooks/useFormatBytes';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import type { LivePageHistory as HistoryOf } from '../types/generated';
import { Button } from './ui/Button';
import { revisionLimits, useRevisionRemoval } from './useRevisionRemoval';
import './LivePageHistory.css';

/** From here the history is said to be large. */
const HEAVY_BYTES = 50_000_000;
const FOLLOW = 'follow';

/** In the header, only once the history weighs a lot. */
export function LivePageHistoryBadge({ history, onOpen }: { history: HistoryOf | null; onOpen: () => void }) {
  const { t, tp } = useT();
  const formatBytes = useFormatBytes();
  if (!history || history.bytes < HEAVY_BYTES) return null;
  return (
    <button type="button" className="live-page-history-badge" onClick={onOpen} title={t('pages.history.heavy')}>
      <History size={11} aria-hidden="true" />
      {tp('settings.pageHistory.revisions', history.revisions)} · {formatBytes(history.bytes)}
    </button>
  );
}

interface Props {
  pageId: string;
  history: HistoryOf;
  onChange: (history: HistoryOf) => void;
  /** Revisions went: the lists that show them are read again. */
  onRemoved: () => Promise<void> | void;
}

export function LivePageHistory({ pageId, history, onChange, onRemoved }: Props) {
  const { t, tp } = useT();
  const { ask, confirmDialog, limitLabel, formatBytes } = useRevisionRemoval();
  const [once, setOnce] = useState(10);
  const [note, setNote] = useState<{ text: string; failed: boolean } | null>(null);

  const change = useCallback(async (work: () => Promise<HistoryOf | null>) => {
    setNote(null);
    try {
      const next = await work();
      if (!next) return;
      onChange(next);
      await onRemoved();
    } catch (cause) {
      setNote({ text: localizedRefusal(cause, t), failed: true });
    }
  }, [onChange, onRemoved, t]);

  const keep = useAsyncGuard((value: string) => change(async () => {
    const kept = value === FOLLOW ? null : Number(value);
    const { removable } = await pagesApi.history(pageId, kept ?? 'follow');
    return await ask({ ...removable, always: true }) ? pagesApi.keepRevisions(pageId, kept, removable.seen) : null;
  }));

  const removeOnce = useAsyncGuard(() => change(async () => {
    const { removable } = await pagesApi.history(pageId, once);
    if (removable.revisions === 0) {
      setNote({ text: t('pages.history.nothing'), failed: false });
      return null;
    }
    return await ask(removable) ? pagesApi.removeRevisions(pageId, removable.before, removable.seen) : null;
  }));

  return (
    <section className="live-page-history" data-testid="live-page-history" aria-label={t('pages.history.kept')}>
      <header>
        <History size={13} aria-hidden="true" />
        <strong>{tp('pages.revisionHistory', history.revisions)}</strong>
        <span>{formatBytes(history.bytes)}</span>
      </header>
      <div className="live-page-history-body">
        <label>
          {t('pages.history.kept')}
          <select
            value={history.kept === null ? FOLLOW : String(history.kept)}
            onChange={event => void keep(event.target.value)}
          >
            <option value={FOLLOW}>{t('pages.history.follow', limitLabel(history.default_kept))}</option>
            <option value="0">{limitLabel(0)}</option>
            {revisionLimits(history.kept).map(kept => <option key={kept} value={kept}>{limitLabel(kept)}</option>)}
          </select>
        </label>
        <label>
          {t('pages.history.once')}
          <select value={once} onChange={event => setOnce(Number(event.target.value))}>
            {[1, ...revisionLimits(null)].map(kept => <option key={kept} value={kept}>{limitLabel(kept)}</option>)}
          </select>
        </label>
        <Button size="sm" icon={<Trash2 size={13} />} onClick={() => void removeOnce()}>{t('pages.history.remove')}</Button>
        {history.bytes >= HEAVY_BYTES && <p data-heavy="true">{t('pages.history.heavy')}</p>}
        {note && <p role={note.failed ? 'alert' : 'status'} data-failed={note.failed}>{note.text}</p>}
      </div>
      {confirmDialog}
    </section>
  );
}
