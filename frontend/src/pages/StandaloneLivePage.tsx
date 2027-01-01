import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { LivePageDetail } from '../types/generated';
import { pages as pagesApi } from '../lib/api';
import {
  createLivePageOpenLinkRelay,
  type LivePageEmbedPlacement,
  runtimeData,
} from '../lib/live-page-sandbox';
import { extractActionSkin } from '../lib/live-page-action-skin';
import { openStandaloneDiscussion } from '../lib/live-page-navigation';
import { createRequestSequence, refreshLivePageDetail, replacesShown } from '../lib/live-page-refresh';
import {
  useActionStatesInFrame,
  useLivePageActions,
  useLivePageActionSlot,
  useLivePageTheme,
  usePublishPageDataWhenChanged,
} from '../hooks/useLivePageActions';
import { useLivePageDataPush } from '../hooks/useLivePageDataPush';
import { useLivePageRefresh } from '../hooks/useLivePageRefresh';
import { useLivePageRuns } from '../hooks/useLivePageRuns';
import type { LivePageGateRequest } from '../lib/live-page-runs';
import type { LivePageRefreshRequest } from '../lib/live-page-sandbox';
import { LivePageActionOverlay } from '../components/LivePageActionOverlay';
import { LivePageEmbedOverlay } from '../components/LivePageEmbedOverlay';
import { LivePageFileNotice } from '../components/LivePageFileNotice';
import { useLivePageDocument } from '../hooks/useLivePageDocument';
import { LivePageGateConfirm } from '../components/LivePageGateConfirm';
import { LivePageRefreshConfirm } from '../components/LivePageRefreshConfirm';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import './StandaloneLivePage.css';

// Same cadence as the embedded Pages view.
const REFRESH_MS = 30_000;

const NO_EMBEDS: LivePageEmbedPlacement[] = [];

function channelId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `standalone-page-${Date.now()}-${Math.random()}`;
}

export function StandaloneLivePage({ pageId, params }: { pageId: string; params?: Record<string, string> }) {
  const { t } = useT();
  // Keyed by content: a parent re-render with an equal object must not re-post data.
  const paramsKey = JSON.stringify(params ?? {});
  const viewParams = useMemo(() => JSON.parse(paramsKey) as Record<string, string>, [paramsKey]);
  const [detail, setDetail] = useState<LivePageDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [actionUnavailable, setActionUnavailable] = useState(false);
  const [bridgeChannel] = useState(channelId);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const linkRelayRef = useRef<ReturnType<typeof createLivePageOpenLinkRelay> | null>(null);
  const {
    activeAction: pageActiveAction,
    selectedAction: pageSelectedAction,
    selectedOffer: pageSelectedOffer,
    selectedTrust: pageSelectedTrust,
    reloadTrusts: reloadPageActionTrusts,
    launches: pageLaunches,
    close: closePageAction,
    handleIntent: handlePageActionIntent,
    moveAnchor: movePageActionAnchor,
    handleChanged: handlePageActionChanged,
    reload: reloadPageActions,
  } = useLivePageActions(() => setActionUnavailable(true));

  // The snapshot a refresh starts from: only what changed since is read.
  // Written with the state, never a render later.
  const detailRef = useRef<LivePageDetail | null>(null);

  // Answers are applied in the order their reads started; one that arrives
  // after a newer one was shown, or for a Page since left, is dropped.
  const [reads] = useState(createRequestSequence);

  useEffect(() => {
    const ticket = reads.next(pageId);
    Promise.all([pagesApi.get(pageId), reloadPageActions(pageId)]).then(([page]) => {
      if (!reads.apply(ticket)) return;
      detailRef.current = page;
      setDetail(page);
      setError(null);
    }).catch(cause => {
      // Not when a read started later already brought the Page.
      if (reads.wanted(ticket)) setError(userError(cause));
    });
  }, [pageId, reads, reloadPageActions]);

  // Keep following the Page while the tab is open: the poll compares the
  // revision and reads the datasets that changed. New data reaches the frame
  // by postMessage; the document is only rebuilt when the Page's HTML
  // changes, so scroll and open rows survive a refresh.
  const followPage = useCallback(() => {
    const ticket = reads.follow(pageId);
    if (ticket === null) return;
    Promise.all([refreshLivePageDetail(pageId, detailRef.current), reloadPageActions(pageId)]).then(([read]) => {
      if (!replacesShown(detailRef.current, read) || !reads.apply(ticket)) return;
      // At once: the next answer of this turn is compared with this one.
      detailRef.current = read.detail;
      setDetail(read.detail);
      setError(null);
    }).catch(() => { /* keep the last view; the next read retries */ });
  }, [pageId, reads, reloadPageActions]);

  useEffect(() => {
    const refresh = () => {
      if (document.visibilityState === 'hidden') return;
      followPage();
    };
    const timer = window.setInterval(refresh, REFRESH_MS);
    const onVisibility = () => { if (document.visibilityState === 'visible') refresh(); };
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [followPage]);

  // A publish reaches the open tab at once, without waiting for the poll.
  useLivePageDataPush(pageId, followPage);

  useEffect(() => {
    if (!detail) return undefined;
    const previousTitle = document.title;
    document.title = `${detail.title} · Kronn`;
    return () => { document.title = previousTitle; };
  }, [detail]);

  const pageDocument = useLivePageDocument(iframeRef, bridgeChannel, detail);
  const sandboxDocument = pageDocument.document;
  const actionSkin = useMemo(() => extractActionSkin(detail?.revision.html ?? ''), [detail]);
  const publishToFrame = useCallback(() => {
    if (!detail) return;
    const target = iframeRef.current?.contentWindow ?? null;
    if (!target) return;
    linkRelayRef.current?.connect(target);
    target.postMessage({
      type: 'kronn:page-data',
      version: 1,
      channel_id: bridgeChannel,
      data: runtimeData(detail, viewParams),
    }, '*');
  }, [bridgeChannel, detail, viewParams]);
  // A content-sized Page reports its height; it only applies to the document that sent it,
  // so a new revision that does not opt in never inherits the previous one's size.
  const [frameSize, setFrameSize] = useState<{ doc: string; height: number } | null>(null);
  const frameDocRef = useRef(sandboxDocument);
  useEffect(() => { frameDocRef.current = sandboxDocument; }, [sandboxDocument]);
  const frameHeight = frameSize && frameSize.doc === sandboxDocument ? frameSize.height : null;
  // Where the Page placed its third-party players; like the height, it only
  // applies to the document that reported it.
  const [embedsReport, setEmbedsReport] = useState<{ doc: string; embeds: LivePageEmbedPlacement[] } | null>(null);
  const pageEmbeds = embedsReport && embedsReport.doc === sandboxDocument ? embedsReport.embeds : NO_EMBEDS;
  // Display preferences a Page asks to keep are stored for the Page shown.
  const shownPageIdRef = useRef<string | null>(null);
  useEffect(() => { shownPageIdRef.current = detail?.id ?? null; }, [detail]);
  // Filled once the run feed below exists; the relay is created before it.
  const decideGateRef = useRef<(request: LivePageGateRequest) => void>(() => {});
  const refreshDataRef = useRef<(request: LivePageRefreshRequest) => void>(() => {});
  useEffect(() => {
    const relay = createLivePageOpenLinkRelay(bridgeChannel, {
      pageId: () => shownPageIdRef.current,
      onAction: intent => {
        setActionUnavailable(false);
        handlePageActionIntent(intent);
      },
      onAnchor: movePageActionAnchor,
      onHeight: height => setFrameSize({ doc: frameDocRef.current, height }),
      onEmbeds: embeds => setEmbedsReport({ doc: frameDocRef.current, embeds }),
      onGate: request => decideGateRef.current(request),
      onRefresh: request => refreshDataRef.current(request),
    });
    linkRelayRef.current = relay;
    return () => {
      if (linkRelayRef.current === relay) linkRelayRef.current = null;
      relay.dispose();
    };
  }, [bridgeChannel, handlePageActionIntent, movePageActionAnchor]);
  // View parameters are part of what the Page was given: a new `?scene=` must
  // reach it without a reload, an identical one must not re-post.
  usePublishPageDataWhenChanged(detail, publishToFrame, paramsKey);
  // Each button shows how its row's last run went, and keeps up while it runs.
  const publishAllToFrame = useActionStatesInFrame(iframeRef, bridgeChannel, pageLaunches, publishToFrame);
  // A Page that declares <meta name="kronn-runs"> follows its project's runs and Gates live.
  const { onFrameLoad, decideGate, gateConfirm } = useLivePageRuns(iframeRef, bridgeChannel, detail, publishAllToFrame);
  useLayoutEffect(() => { decideGateRef.current = decideGate; }, [decideGate]);
  const { refreshData, refreshConfirm, forgetRefresh } = useLivePageRefresh(iframeRef, bridgeChannel, detail);
  useLayoutEffect(() => { refreshDataRef.current = refreshData; }, [refreshData]);
  // The Page keeps a collapse of exactly this height open under the row.
  const [actionCardHeight, setActionCardHeight] = useState<number | null>(null);
  useLivePageActionSlot(iframeRef, bridgeChannel, pageActiveAction, actionCardHeight);
  // La Page suit le thème de Kronn, pas celui du système.
  useLivePageTheme(iframeRef, bridgeChannel);

  if (error) {
    return <main className="standalone-live-page-state" role="alert">{t('pages.standaloneLoadError', error)}</main>;
  }
  if (!detail) {
    return <main className="standalone-live-page-state" role="status">{t('pages.standaloneLoading')}</main>;
  }

  return (
    <main className="standalone-live-page" data-testid="standalone-live-page">
      <div className={frameHeight ? "standalone-live-page-frame-shell is-content-sized" : "standalone-live-page-frame-shell"}>
        {actionUnavailable && (
          <p className="standalone-live-page-action-error" role="alert">
            {t('disc.action.unavailablePageAction')}
          </p>
        )}
        <iframe
          ref={iframeRef}
                  style={frameHeight ? { height: frameHeight } : undefined}
          title={detail.title}
          sandbox="allow-scripts"
          srcDoc={sandboxDocument}
          onLoad={() => { forgetRefresh(); onFrameLoad(); }}
          data-testid="standalone-live-page-frame"
        />
        <LivePageFileNotice page={pageDocument} />
        <LivePageEmbedOverlay frameRef={iframeRef} embeds={pageEmbeds} />
        <LivePageGateConfirm {...gateConfirm} />
        <LivePageRefreshConfirm {...refreshConfirm} />
        <LivePageActionOverlay
          active={pageActiveAction}
          action={pageSelectedAction}
          offer={pageSelectedOffer}
          trust={pageSelectedTrust}
          onTrusted={reloadPageActionTrusts}
          skin={actionSkin}
          onClose={closePageAction}
          onChanged={handlePageActionChanged}
          onOpenDiscussion={openStandaloneDiscussion}
          onHeightChange={setActionCardHeight}
        />
      </div>
    </main>
  );
}
