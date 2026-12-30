// KT-2757 — several generations asked in one call, shown as one message: how many
// are done, the sheet that shows them all, and what to do about the missing ones.
import { useCallback, useEffect, useState } from 'react';
import { RotateCcw, Sparkles, X } from 'lucide-react';
import { MediaMovedNote } from './MediaMovedNote';
import { MediaPaidOffer } from './MediaPaidOffer';
import { Message } from './Message';
import { Button } from './ui/Button';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { discussions as discussionsApi, media } from '../lib/api';
import { formatStepDuration } from '../lib/agentRunProgress';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import type { MediaBatchItem, MediaBatchView } from '../types/generated';
import './InlineMediaBatch.css';

const POLL_MS = 5000;

/** A job that ended without having been sent reads as such, not as a failure. */
function state(item: MediaBatchItem): string {
  return item.last_error?.startsWith('not sent: ') && item.status !== 'pending' ? 'not_sent' : item.status;
}

/** Each way the finished results changed source, once. */
function moves(items: MediaBatchItem[]): { from: string[]; model: string }[] {
  const found = new Map<string, { from: string[]; model: string }>();
  for (const { status, moved_from: from, model } of items) {
    if (status === 'completed' && from?.length) found.set(`${from.join()} ${model}`, { from, model });
  }
  return [...found.values()];
}

export function InlineMediaBatch({ batchId, messageId, onOpenAsset }: {
  batchId: string;
  messageId: string;
  onOpenAsset: (assetId: string) => void;
}) {
  const { t } = useT();
  const [batch, setBatch] = useState<MediaBatchView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => media.batch(batchId), [batchId]);
  const running = batch?.status === 'running';
  useEffect(() => {
    let active = true;
    const read = () => {
      load()
        .then(next => { if (active) { setBatch(next); setError(null); } })
        // A read that fails keeps what is shown; only a first one has nothing to show.
        .catch(() => { if (active) setBatch(current => { if (!current) setError(t('common.error')); return current; }); });
    };
    read();
    if (batch && !running) return () => { active = false; };
    const timer = window.setInterval(read, POLL_MS);
    return () => { active = false; window.clearInterval(timer); };
    // `batch` itself would restart the timer at each answer.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load, running, t]);

  const act = useAsyncGuard(async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
      setBatch(await load());
    } catch (refused) {
      setError(isLocalizedRefusal(refused) ? localizedRefusal(refused, t) : t('common.error'));
    } finally {
      setBusy(false);
    }
  });

  const sheet = batch?.contact_sheet_file_id;
  const discussionId = batch?.discussion_id;
  const [sheetUrl, setSheetUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!sheet || !discussionId) return;
    let url: string | null = null;
    let active = true;
    discussionsApi.contextFileBlob(discussionId, sheet)
      .then((blob: Blob) => {
        if (!active) return;
        url = URL.createObjectURL(blob);
        setSheetUrl(url);
      })
      // The results stay reachable one by one from the list.
      .catch(() => undefined);
    return () => {
      active = false;
      setSheetUrl(null);
      if (url) URL.revokeObjectURL(url);
    };
  }, [sheet, discussionId]);

  return (
    <Message
      variant="media"
      bubbleClassName="disc-media-msg-bubble"
      rowProps={{ 'data-message-id': messageId, 'data-media-batch-id': batchId }}
    >
      <header className="disc-media-msg-header">
        <Sparkles size={15} aria-hidden="true" />
        <span role="status">
          {batch ? t('disc.media.batch.count', batch.done, batch.total) : t('common.loading')}
          {batch && batch.failed > 0 && ` · ${t('disc.media.batch.failed', batch.failed)}`}
          {batch && batch.not_sent > 0 && ` · ${t('disc.media.batch.notSent', batch.not_sent)}`}
        </span>
      </header>
      {running && <progress className="media-batch-progress" value={batch.done} max={batch.total} />}
      {sheet && sheetUrl && (
        <button type="button" className="media-batch-sheet" onClick={() => onOpenAsset(sheet)}>
          <img src={sheetUrl} alt={t('disc.media.batch.sheet')} />
        </button>
      )}
      {batch && (
        <ol className="media-batch-list">
          {batch.items.map(({ context_file_id: file, ...item }) => (
            <li key={item.job_id} data-status={state(item)}>
              <span className="media-batch-number">{item.index}</span>
              <span className="media-batch-text" title={item.prompt}>{item.prompt}</span>
              <span className="media-batch-detail" title={item.last_error}>
                {item.status === 'completed'
                  ? [item.seed === undefined ? null : t('disc.media.recipe.seed', item.seed),
                    item.took_ms === undefined ? null : formatStepDuration(item.took_ms)].filter(Boolean).join(' · ')
                  : t(`disc.media.batch.state.${state(item)}`)}
              </span>
              {file && (
                <button
                  type="button"
                  className="disc-media-msg-source-open"
                  aria-label={t('disc.media.openSourceImageAt', item.index)}
                  onClick={() => onOpenAsset(file)}
                >
                  {t('disc.media.batch.open')}
                </button>
              )}
            </li>
          ))}
        </ol>
      )}
      {batch && moves(batch.items).map(move => (
        <MediaMovedNote key={`${move.from.join()} ${move.model}`} {...move} />
      ))}
      {batch?.paid_offer && (
        <MediaPaidOffer
          offer={batch.paid_offer}
          // The answer is recorded: a failed read is made up for by the next one.
          onAnswered={() => void load().then(setBatch).catch(() => undefined)}
        />
      )}
      {error && <p role="alert">{error}</p>}
      {running && (
        <Button size="sm" icon={<X size={14} />} disabled={busy} onClick={() => void act(() => media.cancel(batchId))}>
          {t('disc.media.batch.cancel')}
        </Button>
      )}
      {batch?.status === 'incomplete' && batch.resumable > 0 && (
        <Button
          size="sm"
          icon={<RotateCcw size={14} />}
          disabled={busy}
          onClick={() => void act(() => media.resumeBatch(batch))}
        >
          {t('disc.media.batch.resume', batch.resumable)}
        </Button>
      )}
    </Message>
  );
}
