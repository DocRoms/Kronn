import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { LivePageDetail, StepArtifactLink } from '../types/generated';
import { pages as pagesApi } from '../lib/api';
import { useLivePageRefresh } from '../hooks/useLivePageRefresh';
import { useLivePageRuns } from '../hooks/useLivePageRuns';
import type { LivePageGateRequest } from '../lib/live-page-runs';
import type { LivePageRefreshRequest } from '../lib/live-page-sandbox';
import {
  createLivePageOpenLinkRelay,
  type LivePageEmbedPlacement,
  runtimeData,
} from '../lib/live-page-sandbox';
import { extractActionSkin } from '../lib/live-page-action-skin';
import type { LivePageMosaicLayout } from '../lib/live-page-navigation';
import { openStandaloneDiscussion } from '../lib/live-page-navigation';
import {
  useActionStatesInFrame,
  useLivePageActions,
  useLivePageActionSlot,
  useLivePageTheme,
  usePublishPageDataWhenChanged,
} from '../hooks/useLivePageActions';
import { LivePageActionOverlay } from '../components/LivePageActionOverlay';
import { LivePageEmbedOverlay } from '../components/LivePageEmbedOverlay';
import { LivePageFileNotice } from '../components/LivePageFileNotice';
import { useLivePageDocument } from '../hooks/useLivePageDocument';
import { LivePageGateConfirm } from '../components/LivePageGateConfirm';
import { LivePageRefreshConfirm } from '../components/LivePageRefreshConfirm';
import { artifactRowLabel } from '../lib/stepArtifacts';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import './StandaloneLivePageMosaic.css';

const NO_EMBEDS: LivePageEmbedPlacement[] = [];

function channelId(pageId: string): string {
  return globalThis.crypto?.randomUUID?.() ?? `mosaic-page-${pageId}-${Date.now()}-${Math.random()}`;
}

function MosaicLivePageFrame({ pageId, link }: { pageId: string; link?: StepArtifactLink }) {
  const { t } = useT();
  const [detail, setDetail] = useState<LivePageDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [actionUnavailable, setActionUnavailable] = useState(false);
  const [bridgeChannel] = useState(() => channelId(pageId));
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const linkRelayRef = useRef<ReturnType<typeof createLivePageOpenLinkRelay> | null>(null);
  // Each tile owns an independent hook instance keyed on its own pageId, so
  // an action loaded/activated in one tile can never leak into a sibling.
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

  useEffect(() => {
    let active = true;
    Promise.all([pagesApi.get(pageId), reloadPageActions(pageId)]).then(([page]) => {
      if (!active) return;
      setDetail(page);
      setError(null);
    }).catch(cause => {
      if (!active) return;
      setError(userError(cause));
    });
    return () => { active = false; };
  }, [pageId, reloadPageActions]);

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
      data: runtimeData(detail),
    }, '*');
  }, [bridgeChannel, detail]);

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
  usePublishPageDataWhenChanged(detail, publishToFrame);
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

  // KT-2198 — a run's execution reads as in the Artifacts list; any other Page shows its title.
  const caption = link ? artifactRowLabel(link, t('wf.shadow.compare.main')) : detail?.title;

  if (error) {
    return <section className="standalone-live-page-mosaic-state" role="alert">{t('pages.standaloneLoadError', error)}</section>;
  }
  if (!detail) {
    return <section className="standalone-live-page-mosaic-state" role="status">{t('pages.standaloneLoading')}</section>;
  }

  return (<>
    {/* KT-1990 — a tile names what it shows: the renders of a step's executions look alike. */}
    <h2 className="standalone-live-page-mosaic-caption" title={detail.title} data-testid="standalone-live-page-mosaic-caption">{caption}</h2>
    <div className={frameHeight ? "standalone-live-page-mosaic-frame-shell is-content-sized" : "standalone-live-page-mosaic-frame-shell"}>
      {actionUnavailable && (
        <p className="standalone-live-page-mosaic-action-error" role="alert">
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
        data-testid="standalone-live-page-mosaic-frame"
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
  </>);
}

export function StandaloneLivePageMosaic({
  pageIds,
  layout,
}: {
  pageIds: string[];
  layout: LivePageMosaicLayout;
}) {
  const { t } = useT();
  // Which execution each Page renders, when it was made from a run's step.
  const [links, setLinks] = useState<ReadonlyMap<string, StepArtifactLink>>(() => new Map());

  useEffect(() => {
    let active = true;
    Promise.resolve().then(() => pagesApi.runFolders()).then(folders => {
      if (!active) return;
      setLinks(new Map((folders ?? []).flatMap(folder => folder.artifacts.map(link => [link.page_id, link] as const))));
    }, () => undefined);
    return () => { active = false; };
  }, []);

  useEffect(() => {
    const previousTitle = document.title;
    document.title = `${t('pages.mosaic.documentTitle')} · Kronn`;
    return () => { document.title = previousTitle; };
  }, [t]);

  return (
    <main
      className="standalone-live-page-mosaic"
      data-layout={layout}
      data-count={pageIds.length}
      data-testid="standalone-live-page-mosaic"
    >
      {pageIds.map(pageId => {
        const link = links.get(pageId);
        return (
          <section className="standalone-live-page-mosaic-tile" key={pageId}>
            <MosaicLivePageFrame pageId={pageId} {...(link === undefined ? {} : { link })} />
          </section>
        );
      })}
    </main>
  );
}
