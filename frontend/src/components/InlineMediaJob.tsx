// KT-549 — one durable media bubble at the launch's transcript position.
//
// This component owns the whole message row. Rendering a normal user bubble
// next to a run card made one generation look like two unrelated messages and
// made the card disappear on success. The root stays stable for every state;
// the completed asset opens through the canonical Assets viewer.
import { useEffect, useRef, useState } from 'react';
import { ExternalLink, Image as ImageIcon, RotateCcw, Sparkles } from 'lucide-react';
import { RunStatusCard } from './RunStatusCard';
import { Message } from './Message';
import { ModelPreview } from './ModelPreview';
import { MediaMovedNote } from './MediaMovedNote';
import { MediaPaidOffer } from './MediaPaidOffer';
import { MediaRecipeLine } from './MediaRecipeLine';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { mediaRunDetails, type MediaRetry } from '../lib/mediaRunResult';
import { VIEW_BYTES } from '../lib/glb';
import { mediaKind } from '../lib/mediaKind';
import { sharedRunStatusCardModel } from '../lib/runStatusCardModel';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import { discussions as discussionsApi, media } from '../lib/api';
import type { ContextFile, MediaJobOutput, MediaOffer, SharedRun } from '../types/generated';
import { scrollRoot } from '../lib/scrollRoot';

const FAILED_STATUSES = new Set<SharedRun['status']>(['failed', 'timeout', 'preflight_failed']);

export function InlineMediaJob({
  discussionId,
  messageId,
  prompt,
  run,
  file,
  onOpenAsset,
  onRetry,
}: {
  discussionId: string;
  messageId: string;
  prompt: string;
  run: SharedRun;
  /** The produced file, once the discussion lists it: its type and size say what to show. */
  file?: ContextFile | undefined;
  onOpenAsset: (assetId: string) => void;
  /** KT-1214 — reopen the Creator with this prompt and modality. */
  onRetry?: (retry: MediaRetry) => void;
}) {
  const { t } = useT();
  const details = mediaRunDetails(run.result);
  const assetId = details?.assetId;
  const modality = details?.modality === 'file' ? undefined : details?.modality;
  // The Creator cannot fill a saved workflow: an agent runs it again.
  const saved = !!details?.model?.startsWith('workflow:');
  const source = details?.referenceAssetIds.length && details.referenceMode
    ? { assetIds: details.referenceAssetIds, mode: details.referenceMode }
    : null;
  const model = sharedRunStatusCardModel(run, 'live');
  const [loadingRetry, setLoadingRetry] = useState(false);
  const [retryError, setRetryError] = useState<string | null>(null);
  const prepareRetry = useAsyncGuard(async (button: HTMLButtonElement) => {
    if (!onRetry || !modality) return;
    const isCurrentJob = () => button.isConnected && button.dataset['job'] === run.id;
    setLoadingRetry(true);
    setRetryError(null);
    try {
      // Read the original request, including for failures saved before this UI.
      const job = await media.job(run.id);
      if (!isCurrentJob()) return;
      if (job.discussion_id !== discussionId || job.modality !== modality) {
        setRetryError(t('common.error'));
        return;
      }
      onRetry({
        prompt, modality, slotKey: `${run.source_id}:${modality}`, model: job.model,
        ...(job.requested ? { requested: job.requested } : {}),
        ...(source ? { reference: source } : {}),
      });
    } catch (error) {
      if (!isCurrentJob()) return;
      setRetryError(isLocalizedRefusal(error) ? localizedRefusal(error, t) : t('common.error'));
    } finally {
      setLoadingRetry(false);
    }
  });
  const failed = FAILED_STATUSES.has(run.status);
  const [offer, setOffer] = useState<MediaOffer | null>(null);
  useEffect(() => {
    if (!failed) return;
    let active = true;
    media.offer(run.id)
      .then(next => { if (active) setOffer(next); })
      // The card still says why it failed, and offers to try again.
      .catch(() => undefined);
    return () => { active = false; setOffer(null); };
  }, [failed, run.id]);
  const [files, setFiles] = useState<MediaJobOutput[]>([]);
  const made = saved && run.status === 'success';
  useEffect(() => {
    if (!made) return;
    let active = true;
    media.job(run.id)
      .then(job => { if (active) setFiles(job.outputs ?? []); })
      // The first file keeps its own button.
      .catch(() => undefined);
    return () => { active = false; setFiles([]); };
  }, [made, run.id]);
  // The produced file, shown where it was asked for. `<img src>` cannot carry
  // the auth header, so the bytes come through the API and live as an object
  // URL for as long as this bubble is mounted.
  // A saved workflow may make anything: a sound or a file too large keeps its button.
  const kind = modality ?? (file && file.original_size <= VIEW_BYTES ? mediaKind(file) : 'other');
  const mark = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(false);
  const waits = !modality && kind !== 'other' && !near;
  useEffect(() => {
    if (!waits || !mark.current) return;
    // The margin counts from the thread that scrolls, not from the window around it.
    const watch = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) setNear(true);
    }, { root: scrollRoot(mark.current), rootMargin: '600px' });
    watch.observe(mark.current);
    return () => watch.disconnect();
  }, [waits]);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [lost, setLost] = useState(false);
  useEffect(() => {
    if (!assetId || kind === 'other' || waits) return;
    let objectUrl: string | null = null;
    let cancelled = false;
    discussionsApi.contextFileBlob(discussionId, assetId)
      .then((blob: Blob) => {
        if (cancelled) return;
        objectUrl = URL.createObjectURL(blob);
        setPreviewUrl(objectUrl);
      })
      // The bubble keeps its "open the media" button, which reaches the same
      // asset through the viewer: a preview that failed to load is a missing
      // convenience, never a lost result.
      .catch(() => { if (!cancelled) setLost(true); });
    return () => {
      cancelled = true;
      setPreviewUrl(null);
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [assetId, discussionId, kind, waits]);

  return (
    <Message
      variant="media"
      bubbleClassName="disc-media-msg-bubble"
      rowProps={{
        'data-message-id': messageId,
        'data-media-run-id': run.id,
        'data-media-asset-id': assetId ?? undefined,
      }}
    >
        <header className="disc-media-msg-header">
          <Sparkles size={15} aria-hidden="true" />
          <span>{prompt}</span>
        </header>
        {/* The bubble's own button opens the asset; the card's generic link
            would point at the run page, which answers nothing here. */}
        <RunStatusCard model={model} runId={run.id} hideRunLink />
        {source && (
          // What the clip was built on, said where the clip is. The id is
          // resolved through the discussion's own files: no path reaches here.
          <p className="disc-media-msg-source" data-testid="media-bubble-source">
            <ImageIcon size={13} aria-hidden="true" />
            <span>{t(`disc.media.startedFrom.${source.mode}`)}</span>
            {source.assetIds.map((assetId, index) => (
              <button
                key={assetId}
                type="button"
                className="disc-media-msg-source-open"
                onClick={() => onOpenAsset(assetId)}
                data-testid={source.assetIds.length > 1 ? `media-bubble-source-open-${index}` : 'media-bubble-source-open'}
              >
                {source.assetIds.length > 1
                  ? t('disc.media.openSourceImageAt', index + 1)
                  : t('disc.media.openSourceImage')}
              </button>
            ))}
          </p>
        )}
        {!modality && kind !== 'other' && !previewUrl && !lost && <div ref={mark} className="disc-media-msg-waiting" />}
        {previewUrl && (
          <div className="disc-media-msg-preview" data-testid="media-bubble-preview">
            {kind === 'model' && <ModelPreview url={previewUrl} name={prompt} />}
            {kind === 'video' && <video src={previewUrl} controls aria-label={t('disc.media.playerLabel', prompt)} />}
            {kind === 'image' && <img src={previewUrl} alt={prompt} />}
          </div>
        )}
        <MediaRecipeLine recipe={details?.recipe} t={t} />
        {run.status === 'success' && details?.movedFrom && details.model && (
          <MediaMovedNote from={details.movedFrom} model={details.model} />
        )}
        {offer && (
          <MediaPaidOffer offer={offer} onAnswered={() => setOffer(null)} />
        )}
        {failed && (
          // The card already states why; this says with what, and offers the
          // way out: the Creator, prefilled, where another source can be chosen.
          <div className="disc-media-msg-failure" data-testid="media-bubble-failure">
            {details?.model && (
              <p className="disc-media-msg-source">
                <span>{t('disc.media.failedModel')}</span> <code>{details.model}</code>
              </p>
            )}
            {retryError && <p role="alert">{retryError}</p>}
            {onRetry && modality && !saved && (
              <button
                type="button"
                className="btn btn-sm disc-media-msg-open"
                data-job={run.id}
                disabled={loadingRetry}
                aria-busy={loadingRetry}
                onClick={event => void prepareRetry(event.currentTarget)}
                data-testid="media-bubble-retry"
              >
                <RotateCcw size={14} aria-hidden="true" />
                <span>{t('disc.media.retry')}</span>
              </button>
            )}
          </div>
        )}
        {files.length > 1 && (
          <p className="disc-media-msg-source" data-testid="media-bubble-files">
            <span>{t('comfyui.workflows.outputs')}</span>
            {files.map(file => (
              <button
                key={file.name}
                type="button"
                className="disc-media-msg-source-open"
                onClick={() => onOpenAsset(file.context_file_id)}
              >
                {file.name}
              </button>
            ))}
          </p>
        )}
        {run.status === 'success' && assetId && files.length < 2 && (
          <button
            type="button"
            className="btn btn-sm disc-media-msg-open"
            onClick={() => onOpenAsset(assetId)}
            data-testid="media-bubble-open-asset"
          >
            <ExternalLink size={14} aria-hidden="true" />
            <span>{t('run.media.open')}</span>
          </button>
        )}
    </Message>
  );
}
