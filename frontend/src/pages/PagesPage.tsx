import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { discussionPath, livePagePath, workflowPath } from '../lib/routes';
import {
  Activity, Archive, CheckCircle2, ChevronDown, ChevronRight,
  Braces, Clock3, Copy, Database, Download, ExternalLink, FileCode2, Files, FileDown, FlaskConical, Folder, GitCompare,
  History, Info, LayoutGrid, Loader2, MessageSquare, Pencil, Play, RefreshCw,
  PanelsTopLeft, RotateCcw, Save, Star, Table2, Trash2, Upload, Volume2, Workflow, X,
} from 'lucide-react';
import type {
  LivePage, LivePageDatasetKind, LivePageDatasetUsage, LivePageDetail, LivePageDiscussionLink, LivePagePublication,
  LivePageRevision, LivePageRevisionSummary, LivePageWorkflowLink, Project, StepArtifactFolder, StepArtifactLink,
} from '../types/generated';
import { artifactRowLabel, folderLabel, visibleRunFolders } from '../lib/stepArtifacts';
import { docs as docsApi, pages as pagesApi, workflows as workflowsApi } from '../lib/api';
import { datasetRecords, recordsToRows } from '../lib/live-page-csv';
import { pageHtmlWeight } from '../lib/live-page-weight';
import { useFormatBytes } from '../hooks/useFormatBytes';
import { runStatusLabel } from '../lib/automationLabels';
import { replayQueue } from '../lib/live-page-replay';
import { HtmlWeightBadge } from '../components/HtmlWeightBadge';
import { DatasetWeightBadge } from '../components/DatasetWeightBadge';
import { DetailHeader } from '../components/ui/DetailHeader';
import { EmptyState } from '../components/ui/EmptyState';
import { Button } from '../components/ui/Button';
import { IconButton } from '../components/ui/IconButton';
import { StatusBadge } from '../components/ui/StatusBadge';
import {
  createLivePageOpenLinkRelay,
  type LivePageEmbedPlacement,
  PageFileUnread,
  requestRenderedPageHtml,
  runtimeData,
} from '../lib/live-page-sandbox';
import { extractActionSkin } from '../lib/live-page-action-skin';
import { formatRelativeTime } from '../lib/relativeTime';
import { ArtifactImportDialog } from '../components/ArtifactImportDialog';
import type { WorkflowSummary } from '../types/generated';
import { downloadExport } from '../lib/exportFiles';
import { exportRedactionNotice } from '../lib/redactedFields';
import { useExportFile } from '../hooks/useExportFile';
import { standaloneDiscussionMessageUrl } from '../lib/live-page-navigation';
import { AppLink } from '../components/AppLink';
import { CopyIdPill } from '../components/CopyIdPill';
import { LivePageSlugEditor } from '../components/LivePageSlugEditor';
import { LivePageDatasetControls, LivePageDatasetUsageLine } from '../components/LivePageDatasetControls';
import { RunStatusCard } from '../components/RunStatusCard';
import { LivePageActionOverlay } from '../components/LivePageActionOverlay';
import { useLivePageApprovals } from '../hooks/useLivePageApprovals';
import { LivePageTrustedActions } from '../components/LivePageTrustedActions';
import { DisabledWorkflowsReview } from '../components/workflows/DisabledWorkflowsReview';
import { LivePageHistory, LivePageHistoryBadge } from '../components/LivePageHistory';
import { useLivePageHistory } from '../hooks/useLivePageHistory';
import { LivePageResources } from '../components/LivePageResources';
import { DefaultTodoOffer } from '../components/DefaultTodoOffer';
import { LivePageEmbedOverlay } from '../components/LivePageEmbedOverlay';
import { LivePageFileNotice } from '../components/LivePageFileNotice';
import { useLivePageDocument } from '../hooks/useLivePageDocument';
import { LivePageGateConfirm } from '../components/LivePageGateConfirm';
import { LivePageRefreshConfirm } from '../components/LivePageRefreshConfirm';
import type { RunStatusCardModel } from '../lib/runStatusCardModel';
import { CollectionSidebarFooter } from '../components/CollectionSidebarFooter';
import { DetailSidePanel } from '../components/detailPanels';
import { CollectionShell, type CollectionSectionsContext } from '../components/CollectionShell';
import type { CollectionRowModel } from '../components/CollectionRow';
import type { CollectionSection } from '../components/CollectionSection';
import { useToast } from '../hooks/useToast';
import { getProjectGroup, SMART_SECTIONS_MIN_ITEMS } from '../lib/constants';
import { HtmlCodeEditor, HtmlRevisionDiff } from '../components/HtmlCodeEditor';
import { RevisionFiles } from '../components/RevisionFiles';
import { filesDiffer } from '../lib/live-page-files';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useConfirm } from '../components/ui/useConfirm';
import { ArtifactSplitPreview } from '../components/ArtifactSplitPreview';
import { useIsMobile } from '../hooks/useMediaQuery';
import { usePersistentSidebarOpen } from '../hooks/usePersistentSidebarOpen';
import {
  useActionStatesInFrame,
  useLivePageActions,
  useLivePageActionSlot,
  useLivePageTheme,
  usePublishPageDataWhenChanged,
} from '../hooks/useLivePageActions';
import { useLivePageDataPush } from '../hooks/useLivePageDataPush';
import { usePollWhileVisible } from '../hooks/usePollWhileVisible';
import { useLivePageRefresh } from '../hooks/useLivePageRefresh';
import { useLivePageRuns } from '../hooks/useLivePageRuns';
import type { LivePageGateRequest } from '../lib/live-page-runs';
import type { LivePageRefreshRequest } from '../lib/live-page-sandbox';
import { createRequestSequence, refreshLivePageDetail, replacesShown } from '../lib/live-page-refresh';
import { refusalWithFallback, userError } from '../lib/userError';
import { ApiRequestError } from '../lib/apiRequestError';
import { useCollectionView } from '../hooks/useCollectionView';
import {
  livePageMosaicLayouts,
  standaloneLivePageMosaicUrl,
  standaloneLivePageUrl,
  type LivePageMosaicLayout,
} from '../lib/live-page-navigation';
import '../components/DiscussionToolPanel.css';
import './DiscussionsPage.css';
import { configRefusalText, runFailureText, workflowLaunchRefusal } from '../lib/agentLaunch';
import './PagesPage.css';

type ArtifactPanelTab = 'sync' | 'details';

const LIBRARY_REFRESH_MS = 10_000;
const DETAIL_REFRESH_MS = 30_000;
const PAGE_NAVIGATION_STORAGE_KEY = 'kronn:pageNavigation';
const PAGE_COLLAPSED_STORAGE_KEY = 'kronn:pageCollapsedSections';

interface PageNavigationPreference {
  resourceId: string | null;
}

// The last launch of a linked workflow, from this tab: what the side panel
// shows per workflow, so "run all" reports each one on its own.
interface WorkflowRun {
  /** `lost`: the connection broke, not the run (KT-2386). */
  state: 'running' | 'success' | 'error' | 'lost';
  message?: string;
  card: RunStatusCardModel;
}

const NO_EMBEDS: LivePageEmbedPlacement[] = [];

interface HtmlConflict {
  current: string | null;
  read: 'reading' | 'ready' | 'failed';
}

/** The revision a refused HTML save says the Page has now, when the answer names one. */
const DATASET_KIND_KEYS: Record<LivePageDatasetKind, string> = {
  snapshot: 'pages.datasetKind.snapshot',
  time_series: 'pages.datasetKind.timeSeries',
  collection: 'pages.datasetKind.collection',
};

function conflictingRevision(refusal: ApiRequestError): string | null {
  const named = (refusal.body as { current_revision_id?: unknown } | undefined)?.current_revision_id;
  return typeof named === 'string' ? named : null;
}

function readPageNavigation(): PageNavigationPreference {
  try {
    const parsed = JSON.parse(localStorage.getItem(PAGE_NAVIGATION_STORAGE_KEY) ?? '{}') as {
      resourceId?: unknown;
    };
    return { resourceId: typeof parsed.resourceId === 'string' ? parsed.resourceId : null };
  } catch {
    return { resourceId: null };
  }
}

function readCollapsedPageSections(): Set<string> {
  try {
    const parsed = JSON.parse(localStorage.getItem(PAGE_COLLAPSED_STORAGE_KEY) ?? '[]') as unknown;
    if (!Array.isArray(parsed)) return new Set(['archives']);
    return new Set(parsed.filter((section): section is string => typeof section === 'string'));
  } catch {
    return new Set(['archives']);
  }
}

// Section ids of the list; the collapsed ones persist under PAGE_COLLAPSED_STORAGE_KEY.
const RUN_SECTION = 'run::';
const RUN_FOLDERS_SECTION = 'run-folders';
const NO_PROJECT_SECTION = '__global__';

function byMostRecentlyUpdated(
  left: Pick<LivePage, 'updated_at'>,
  right: Pick<LivePage, 'updated_at'>,
): number {
  return Date.parse(right.updated_at) - Date.parse(left.updated_at);
}

function channelId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `page-${Date.now()}-${Math.random()}`;
}


// KT-463 — the Export and Sync popovers are native <details>/<summary>,
// uncontrolled by React. Native <details> never closes itself on an
// outside click or Escape; only clicking <summary> again toggles it. This
// mutates the DOM's own `open` property directly instead of introducing
// React state, since nothing else needs to observe or drive that state.
function useDismissibleDetails<T extends HTMLDetailsElement>() {
  const ref = useRef<T>(null);
  useEffect(() => {
    const close = () => {
      const el = ref.current;
      if (el?.open) el.open = false;
    };
    const onPointerDown = (event: MouseEvent) => {
      const el = ref.current;
      if (el?.open && !el.contains(event.target as Node)) close();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      const el = ref.current;
      if (el?.open && event.key === 'Escape') {
        close();
        // One Escape closes one thing: the sync panel behind it stays open.
        event.preventDefault();
        // Keyboard users lose their place once the popover's content
        // collapses out from under a focused element inside it.
        el.querySelector('summary')?.focus();
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, []);
  return ref;
}

interface PagesPageProps {
  projects?: Project[];
  /** The workflow list, to tell an Artifact refreshed on its own (cron, watch,
   *  tracker) from one synced by hand. */
  workflows?: WorkflowSummary[];
  /** A Page to open once the library is loaded, when the page keeps its own selection. */
  initialSelectedPageId?: string | null;
  onInitialSelectionConsumed?: () => void;
  /**
   * The open Page, when the caller owns the selection (the address does):
   * the page reports every change through `onSelectedPageChange` and opens
   * whatever it is then given. Leave undefined to let the page keep its own.
   */
  selectedPageId?: string | null;
  onSelectedPageChange?: (pageId: string | null) => void;
  onNavigateWorkflow?: (workflowId: string, runId?: string) => void;
  onNavigateDiscussion?: (discussionId: string) => void;
}

export function PagesPage({
  projects = [],
  workflows,
  initialSelectedPageId,
  onInitialSelectionConsumed,
  selectedPageId,
  onSelectedPageChange,
  onNavigateWorkflow,
  onNavigateDiscussion,
}: PagesPageProps) {
  const { locale, t, tp } = useT();
  const formatBytes = useFormatBytes();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const isMobile = useIsMobile();
  const [initialPageNavigation] = useState(readPageNavigation);
  const [pages, setPages] = useState<LivePage[]>([]);
  // KT-1990 — the Artifacts made from the executions of a run's steps, one folder per run.
  const [runFolders, setRunFolders] = useState<StepArtifactFolder[]>([]);
  // KT-2320 — on a phone an address that names no Page opens the list: neither
  // the last Page seen nor the first one is opened in its place.
  const [selectedId, setSelectedId] = useState<string | null>(
    selectedPageId ?? initialSelectedPageId ?? (isMobile ? null : initialPageNavigation.resourceId),
  );
  const isMobileRef = useRef(isMobile);
  // Read by the list refresh, which a passive effect starts: set before any of them runs.
  useLayoutEffect(() => { isMobileRef.current = isMobile; }, [isMobile]);
  const [detail, setDetail] = useState<LivePageDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [sidebarOpen, setSidebarOpen] = usePersistentSidebarOpen('kronn:pages:sidebarCollapsed', isMobile, selectedId);
  const [error, setError] = useState<string | null>(null);
  const [linkedWorkflows, setLinkedWorkflows] = useState<LivePageWorkflowLink[]>([]);
  const [recentPublications, setRecentPublications] = useState<LivePagePublication[]>([]);
  const [linkedDiscussions, setLinkedDiscussions] = useState<LivePageDiscussionLink[]>([]);
  const [revisions, setRevisions] = useState<LivePageRevisionSummary[]>([]);
  // The history list carries no HTML (#252); the compared revision is fetched alone.
  const [loadedComparison, setLoadedComparison] = useState<LivePageRevision | null>(null);
  const requestedComparisonRef = useRef<string | null>(null);
  const [query, setQuery] = useState('');
  // KT-1894 — "Favourites only" survives a reload.
  const pageView = useCollectionView('pages');
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(readCollapsedPageSections);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [editingHtml, setEditingHtml] = useState(false);
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState('');
  const [titleError, setTitleError] = useState<string | null>(null);
  const [savingTitle, setSavingTitle] = useState(false);
  const [htmlDraft, setHtmlDraft] = useState('');
  // The HTML revision the draft started from, and whether the Page moved past it.
  const draftBaseRef = useRef<string | null>(null);
  // A save the server refused: `current` is the revision it named, `read`
  // whether the HTML to compare with has reached the view.
  const [htmlConflict, setHtmlConflict] = useState<HtmlConflict | null>(null);
  const [comparisonRevisionId, setComparisonRevisionId] = useState<string | null>(null);
  // The older revision the draft was restored from: its files come back with its HTML.
  const [draftFrom, setDraftFrom] = useState<LivePageRevision | null>(null);
  const [savingHtml, setSavingHtml] = useState(false);
  const [workflowRuns, setWorkflowRuns] = useState<Record<string, WorkflowRun>>({});
  const [skippedWorkflowIds, setSkippedWorkflowIds] = useState<Set<string>>(() => new Set());
  const [runAllProgress, setRunAllProgress] = useState<{ done: number; total: number } | null>(null);
  // Synchronous per-workflow launch lock, shared by the single and run-all
  // launches. State is stale between two synchronous clicks; this is not. It
  // is independent of the selected Page, so an in-flight run stays locked
  // when the user switches Page and comes back.
  const workflowLocksRef = useRef<Set<string>>(new Set());
  // KT-1530 — one vertical side panel, two tabs: « Synchroniser » opens it on the
  // sync tab, « Détails » on the details tab (the former folded header row).
  const [sidePanel, setSidePanel] = useState<ArtifactPanelTab | null>(null);
  const sidePanelRef = useRef<HTMLElement | null>(null);
  const syncTriggerRef = useRef<HTMLButtonElement>(null);
  const detailsTriggerRef = useRef<HTMLButtonElement>(null);
  const pageHistory = useLivePageHistory(detail?.id, detail?.revision.id);
  const toggleSidePanel = useCallback((tab: ArtifactPanelTab) => {
    setSidePanel(current => (current === tab ? null : tab));
  }, []);
  const closeSidePanel = useCallback(() => {
    // Focus goes back to the control that opened the tab being closed.
    (sidePanel === 'details' ? detailsTriggerRef : syncTriggerRef).current?.focus();
    setSidePanel(null);
  }, [sidePanel]);
  const [exportBusy, setExportBusy] = useState<'pdf' | 'docx' | 'json' | null>(null);
  const [exportResult, setExportResult] = useState<{ url: string; filename: string; missing: string[] } | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [exportNotice, setExportNotice] = useState<{ pageId: string; text: string } | null>(null);
  const closeImport = useCallback(() => setImportOpen(false), []);
  const openImport = useCallback(() => setImportOpen(true), []);
  const artifactExportInFlight = useRef(false);
  const { toast, ToastContainer } = useToast();
  const { start: startExport, dialog: exportDialog } = useExportFile();
  const exportArtifact = async () => {
    if (!detail || artifactExportInFlight.current) return;
    artifactExportInFlight.current = true; setExportBusy('json'); setExportNotice(null);
    const { id: pageId, title, slug } = detail;
    try {
      await startExport({
        kind: 'page', id: pageId,
        build: async excluded => ({
          filename: `${slug}.kronn-artifact.json`,
          blob: new Blob([JSON.stringify(await pagesApi.exportArtifact(pageId, excluded))], { type: 'application/json' }),
        }),
        finish: async ({ blob }) => {
          await downloadExport(blob);
          // KT-2324 — the download says it happened, as a workflow export does.
          toast(t('pages.exportDone', title), 'success');
          const notice = await exportRedactionNotice(blob, t, tp);
          if (notice) setExportNotice({ pageId, text: notice });
        },
      });
      setError(null);
    } catch (cause) { setError(refusalWithFallback(cause, t, userError(cause))); }
    finally { artifactExportInFlight.current = false; setExportBusy(null); }
  };
  const exportMenuRef = useDismissibleDetails<HTMLDetailsElement>();
  const [selectedDatasetId, setSelectedDatasetId] = useState<string | null>(null);
  const [datasetUsage, setDatasetUsage] = useState<LivePageDatasetUsage[]>([]);
  const [datasetExportBusy, setDatasetExportBusy] = useState(false);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const linkRelayRef = useRef<ReturnType<typeof createLivePageOpenLinkRelay> | null>(null);
  const {
    activeAction: pageActiveAction,
    selectedAction: pageSelectedAction,
    selectedOffer: pageSelectedOffer,
    selectedTrust: pageSelectedTrust,
    launches: pageLaunches,
    trusts: pageActionTrusts,
    reloadTrusts: reloadPageActionTrusts,
    close: closePageAction,
    handleIntent: handlePageActionIntent,
    moveAnchor: movePageActionAnchor,
    handleChanged: handlePageActionChanged,
    reload: reloadPageActions,
    actions: pageOffers,
  } = useLivePageActions(() => setError(t('disc.action.unavailablePageAction')));
  const [bridgeChannel] = useState(channelId);
  const selectedIdRef = useRef(selectedId);
  // The ref moves with the choice, not a render later: a reload that returns
  // from the network checks it before it touches the view.
  const choosePage = useCallback((pageId: string | null) => {
    selectedIdRef.current = pageId;
    setSelectedId(pageId);
  }, []);
  const requestedPageIdRef = useRef(selectedPageId ?? initialSelectedPageId);
  const selectionConsumedRef = useRef(onInitialSelectionConsumed);

  useEffect(() => {
    try {
      localStorage.setItem(PAGE_NAVIGATION_STORAGE_KEY, JSON.stringify({ resourceId: selectedId }));
    } catch {
      // localStorage may be unavailable in private/restricted browser modes.
    }
    onSelectedPageChange?.(selectedId);
  }, [selectedId, onSelectedPageChange]);

  useEffect(() => {
    try {
      localStorage.setItem(PAGE_COLLAPSED_STORAGE_KEY, JSON.stringify([...collapsedSections]));
    } catch {
      // localStorage may be unavailable in private/restricted browser modes.
    }
  }, [collapsedSections]);

  // The snapshot a background refresh starts from: only what changed is read.
  // Written with the state, never a render later: an answer is compared
  // with the Page shown even when two arrive in the same turn.
  const detailRef = useRef<LivePageDetail | null>(null);
  const putDetail = useCallback((next: LivePageDetail | null) => {
    detailRef.current = next;
    setDetail(next);
  }, []);
  const patchDetail = useCallback((updated: LivePageDetail) => {
    if (detailRef.current?.id === updated.id) putDetail(updated);
  }, [putDetail]);

  // Answers are applied in the order their reads started, for the Page being
  // read only: one that arrives after a newer one was shown, or for a Page
  // since left, is dropped. The panels follow the same rule on their own.
  const [detailReads] = useState(createRequestSequence);
  const [pageLoads] = useState(createRequestSequence);

  // Nothing typed for one Page stays open over another.
  const closeEditors = useCallback(() => {
    setEditingHtml(false);
    setEditingTitle(false);
    setTitleError(null);
  }, []);
  const showDetail = useCallback((next: LivePageDetail) => {
    if (detailRef.current?.id !== next.id) closeEditors();
    putDetail(next);
    // The list shows its weight too, which a new revision changes.
    setPages(current => current.some(item => item.id === next.id && item.html_size_bytes !== next.html_size_bytes)
      ? current.map(item => item.id === next.id ? { ...item, html_size_bytes: next.html_size_bytes } : item)
      : current);
  }, [closeEditors, putDetail]);

  // `incremental` is for the timer: an action the user took reads the whole Page.
  // A Page the user has left is not read: its answer would take the view back.
  const loadDetail = useCallback(async (pageId: string, incremental = false) => {
    if (selectedIdRef.current !== pageId) return;
    const known = incremental && detailRef.current?.id === pageId ? detailRef.current : null;
    const read = detailReads.next(pageId);
    const load = pageLoads.next(pageId);
    const [[nextDetail, workflows, publications, discussions, pageRevisions, usage]] = await Promise.all([
      Promise.all([
        refreshLivePageDetail(pageId, known),
        pagesApi.workflows(pageId),
        pagesApi.publications(pageId),
        pagesApi.discussions(pageId),
        pagesApi.revisions(pageId),
        // Informational: a failed usage read leaves the Page usable.
        pagesApi.datasetUsage(pageId).catch((): LivePageDatasetUsage[] => []),
      ]),
      reloadPageActions(pageId),
    ]);
    if (replacesShown(detailRef.current, nextDetail) && detailReads.apply(read)) showDetail(nextDetail.detail);
    if (!pageLoads.apply(load)) return;
    setDatasetUsage(usage);
    setLinkedWorkflows(workflows);
    setRecentPublications(publications);
    setLinkedDiscussions(discussions);
    setRevisions(pageRevisions);
    setComparisonRevisionId(null);
  }, [detailReads, pageLoads, reloadPageActions, showDetail]);

  const activeRefresh = useRef<symbol | null>(null);
  const lastDetailRead = useRef(0);
  const refresh = useCallback(async (selectedOverride?: string | null, incremental = false) => {
    // A user action supersedes a poll. A poll never supersedes a pending read.
    if (incremental && activeRefresh.current !== null) return;
    const request = Symbol();
    activeRefresh.current = request;
    const selectedAtStart = selectedIdRef.current;
    try {
      const [list, folders] = await Promise.all([
        pagesApi.list(),
        // The folders only group what the list holds: a failed read shows no folder, never no library.
        Promise.resolve().then(() => pagesApi.runFolders()).then(found => found ?? [], () => []),
      ]);
      if (activeRefresh.current !== request) return;
      setPages(list);
      setRunFolders(folders);
      const requestedId = requestedPageIdRef.current;
      const requested = requestedId && list.some(page => page.id === requestedId)
        ? requestedId
        : null;
      // The user may have opened another Page while the library was read.
      const moved = selectedIdRef.current !== selectedAtStart;
      const candidate = selectedOverride === undefined || moved ? selectedIdRef.current : selectedOverride;
      const fallback = isMobileRef.current ? null : list.find(page => !page.archived)?.id ?? list[0]?.id;
      const target = requested
        ?? (candidate && list.some(page => page.id === candidate) ? candidate : null)
        ?? fallback
        ?? null;
      choosePage(target);
      if (target) {
        // The list is cheap. Keep the open frame and its panels on their
        // existing fallback cadence unless selection changed.
        if (!incremental || target !== detailRef.current?.id || Date.now() - lastDetailRead.current >= DETAIL_REFRESH_MS) {
          lastDetailRead.current = Date.now();
          await loadDetail(target, incremental);
        }
      } else {
        // A phone whose Page is gone shows the list, not an empty pane; a list the person closed stays closed.
        if (isMobileRef.current && selectedAtStart !== null) setSidebarOpen(true);
        detailReads.leave();
        pageLoads.leave();
        closeEditors();
        putDetail(null);
        setDatasetUsage([]);
        setLinkedWorkflows([]);
        setRecentPublications([]);
        setLinkedDiscussions([]);
        setRevisions([]);
        void reloadPageActions(null);
      }
      if (requested) {
        requestedPageIdRef.current = null;
        selectionConsumedRef.current?.();
      }
      if (activeRefresh.current === request) setError(null);
    } catch (cause) {
      if (activeRefresh.current === request) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (activeRefresh.current === request) {
        activeRefresh.current = null;
        setLoading(false);
      }
    }
  }, [choosePage, closeEditors, detailReads, loadDetail, pageLoads, putDetail, reloadPageActions, setSidebarOpen]);

  // The mount effect and the timer call `refresh` through a ref: depending
  // on it directly would run them again each time it is rebuilt.
  const refreshRef = useRef(refresh);
  useEffect(() => { refreshRef.current = refresh; }, [refresh]);

  // Initial remote-library synchronization; the state updates happen after
  // the request resolves, not synchronously in the effect body.
  useEffect(() => { void refreshRef.current(); }, []);

  // A Page asked for by the caller — the address, or a one-shot request —
  // is opened by the next library refresh, which also runs right away when
  // the request and the open Page disagree: the request changed under the
  // page (Back, a link, a jump from another page), or the page moved on its
  // own while the address was set again. The state updates happen after the
  // request resolves.
  useEffect(() => {
    const requested = selectedPageId ?? initialSelectedPageId ?? null;
    if (requested) requestedPageIdRef.current = requested;
    selectionConsumedRef.current = onInitialSelectionConsumed;
    if (requested && requested !== selectedId) void refreshRef.current();
  }, [selectedPageId, initialSelectedPageId, onInitialSelectionConsumed, selectedId]);
  usePollWhileVisible(() => {
    if (!editingHtml) void refreshRef.current(undefined, true);
  }, LIBRARY_REFRESH_MS);

  // A publish reaches the open Page at once; HTML edits in progress are kept.
  useLivePageDataPush(selectedId, () => {
    const pageId = selectedId;
    // The first load of a Page brings it with its panels: nothing to follow before.
    if (!pageId || detailRef.current?.id !== pageId) return;
    const read = detailReads.follow(pageId);
    if (read === null) return;
    void Promise.all([refreshLivePageDetail(pageId, detailRef.current), reloadPageActions(pageId)]).then(([next]) => {
      if (detailRef.current?.id !== next.detail.id || !replacesShown(detailRef.current, next)) return;
      if (detailReads.apply(read)) showDetail(next.detail);
    }).catch(() => { /* the poll retries */ });
  });

  const select = useCallback(async (page: LivePage) => {
    choosePage(page.id);
    // Only the finished display state goes; a run still in flight keeps being
    // tracked, or its lock and its updates would be lost.
    setWorkflowRuns(current => Object.fromEntries(
      Object.entries(current).filter(([, run]) => run.state === 'running'),
    ));
    setSkippedWorkflowIds(new Set());
    setLoading(true);
    try {
      await loadDetail(page.id);
      // The user went on to another Page: its own load speaks for the view.
      if (selectedIdRef.current !== page.id) return;
      closeEditors();
      setError(null);
    } catch (cause) {
      if (selectedIdRef.current === page.id) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (selectedIdRef.current === page.id) setLoading(false);
    }
  }, [choosePage, closeEditors, loadDetail]);

  const patchWorkflowRun = useCallback((workflowId: string, patch: (run: WorkflowRun) => WorkflowRun) => {
    setWorkflowRuns(current => current[workflowId]
      ? { ...current, [workflowId]: patch(current[workflowId]) }
      : current);
  }, []);

  // Resolves once the run is over. The lock is taken before the first await
  // and released in `finally`, so a second synchronous call is a no-op.
  const runLinkedWorkflow = useCallback(async (workflow: LivePageWorkflowLink, pageId: string | null = selectedIdRef.current) => {
    if (!workflow.enabled || workflowLocksRef.current.has(workflow.id)) return;
    workflowLocksRef.current.add(workflow.id);
    setWorkflowRuns(current => ({
      ...current,
      [workflow.id]: {
        state: 'running',
        card: { id: workflow.id, kind: 'workflow', status: 'queued', freshness: 'unavailable' },
      },
    }));
    // The Page the run was launched from, only if it is still the open one.
    const reloadLaunchPage = () => {
      if (pageId && selectedIdRef.current === pageId) void loadDetail(pageId);
    };
    try {
      await workflowsApi.triggerStream(
        workflow.id,
        () => undefined,
        () => undefined,
        result => {
          const success = result.status === 'Success';
          patchWorkflowRun(workflow.id, run => ({
            ...run,
            state: success ? 'success' : 'error',
            message: success ? t('pages.workflowRunSuccess') : t('pages.workflowRunFailed', runStatusLabel(t, result.status)),
          }));
          reloadLaunchPage();
        },
        (error, refusal, lost) => {
          if (lost) {
            // The connection broke, not the run: never shown as failed; the message says if Kronn confirmed it.
            patchWorkflowRun(workflow.id, run => ({ ...run, state: 'lost', message: error }));
            reloadLaunchPage();
            return;
          }
          const message = workflowLaunchRefusal(t, error) ?? configRefusalText(t, refusal?.code, refusal?.params)
            ?? runFailureText(t, error) ?? error;
          patchWorkflowRun(workflow.id, run => ({
            state: 'error',
            message,
            card: { ...run.card, status: 'failed', diagnostic: message },
          }));
        },
        undefined,
        undefined,
        undefined,
        runId => patchWorkflowRun(workflow.id, run => ({
          ...run,
          card: { ...run.card, id: runId, status: 'running', freshness: 'rehydrated' },
        })),
      );
    } finally {
      workflowLocksRef.current.delete(workflow.id);
    }
  }, [loadDetail, patchWorkflowRun, t]);

  // KT-2324 — the workflows an Artifact runs: those that publish to it and those its actions launch.
  const pageWorkflowIds = useMemo(() => [...new Set([
    ...linkedWorkflows.map(workflow => workflow.id),
    ...pageOffers.filter(action => action.kind === 'workflow').map(action => action.target_id),
  ])], [linkedWorkflows, pageOffers]);
  // Once enabled, the Page's buttons and approvals read the workflows again.
  const refreshPageWorkflows = (pageId: string) => {
    void reloadPageActionTrusts();
    void pagesApi.workflows(pageId)
      .then(links => { if (selectedIdRef.current === pageId) setLinkedWorkflows(links); })
      .catch(() => { /* the next reload of the Page reads them */ });
  };

  // What the button label counts and what a click replays: one definition
  // (`replayQueue`), so the count never promises a run the click skips.
  // KT-1899 — Sync takes Open's place as the solid action only for an Artifact
  // whose linked workflows all wait for a person (no cron, watch or tracker).
  const syncByHand = workflows !== undefined && linkedWorkflows.length > 0
    && !linkedWorkflows.some(link => link.enabled
      && (workflows.find(summary => summary.id === link.id)?.trigger_type ?? 'manual') !== 'manual');
  const queuedWorkflows = replayQueue(linkedWorkflows, id => workflowRuns[id]?.state === 'running');
  const anyWorkflowRunning = linkedWorkflows.some(workflow => workflowRuns[workflow.id]?.state === 'running');
  // A run-all batch is global (its guard survives a Page switch), so it blocks
  // the button on every Page until it ends.
  const runAllBusy = runAllProgress !== null;

  // Launches every enabled linked workflow that is not already running; the
  // disabled ones are left alone and flagged as skipped. Each workflow reports
  // its own state, and the button shows how many have finished.
  const runAllWorkflows = useAsyncGuard(async () => {
    const queue = replayQueue(linkedWorkflows, id => workflowLocksRef.current.has(id));
    if (queue.length === 0) return;
    setSkippedWorkflowIds(new Set(linkedWorkflows.filter(workflow => !workflow.enabled).map(workflow => workflow.id)));
    setRunAllProgress({ done: 0, total: queue.length });
    const pageId = selectedIdRef.current;
    try {
      await Promise.all(queue.map(async workflow => {
        try {
          await runLinkedWorkflow(workflow, pageId);
        } finally {
          setRunAllProgress(progress => progress && { ...progress, done: progress.done + 1 });
        }
      }));
    } finally {
      setRunAllProgress(null);
    }
  });


  // The detail alone: a panel that fails to load must not keep the HTML the
  // user is asked about out of the view.
  const readConflictingHtml = useCallback(async (pageId: string) => {
    const read = detailReads.follow(pageId);
    if (read === null) {
      // The view is not reading this Page right now: say so, the retry reads it.
      setHtmlConflict(conflict => conflict && { ...conflict, read: 'failed' });
      return;
    }
    setHtmlConflict(conflict => conflict && { ...conflict, read: 'reading' });
    try {
      const fresh = await pagesApi.get(pageId);
      if (selectedIdRef.current !== pageId) return;
      if (detailReads.apply(read)) putDetail(fresh);
      setHtmlConflict(conflict => conflict && { ...conflict, read: 'ready' });
    } catch {
      if (selectedIdRef.current !== pageId) return;
      setHtmlConflict(conflict => conflict && { ...conflict, read: 'failed' });
    }
  }, [detailReads, putDetail]);

  // `base` is the HTML revision the draft started from: the server refuses
  // the save when the Page has another one by then, whoever saved it.
  const persistHtml = useAsyncGuard(async (pageId: string, html: string, base: string | null, from: string | null) => {
    setSavingHtml(true);
    try {
      let saved: LivePageRevision;
      try {
        saved = await pagesApi.updateHtml(pageId, {
          html, created_by_agent: null,
          ...(base == null ? {} : { base_revision_id: base }),
          ...(from == null ? {} : { from_revision_id: from }),
        });
      } catch (cause) {
        if (!(cause instanceof ApiRequestError) || cause.code !== 'conflict') throw cause;
        if (selectedIdRef.current !== pageId) return;
        // The draft stays as typed; the HTML saved meanwhile is read next.
        setHtmlConflict({ current: conflictingRevision(cause), read: 'reading' });
        await readConflictingHtml(pageId);
        return;
      }
      // Saved for a Page the user has left: the view stays where it is.
      if (selectedIdRef.current !== pageId) return;
      // The draft now starts from the revision it just created.
      draftBaseRef.current = saved.id;
      await loadDetail(pageId);
      if (selectedIdRef.current !== pageId) return;
      setEditingHtml(false);
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSavingHtml(false);
    }
  });

  // The draft starts from the HTML the Page has when the editor opens, and
  // nothing but the user changes it while the editor is open.
  const toggleHtmlEditor = useCallback(() => {
    setComparisonRevisionId(null);
    setHtmlConflict(null);
    setDraftFrom(null);
    if (editingHtml || !detail) {
      setEditingHtml(false);
      return;
    }
    setHtmlDraft(detail.revision.html);
    draftBaseRef.current = detail.revision.id;
    setEditingHtml(true);
  }, [detail, editingHtml]);

  const saveHtml = useCallback(() => {
    if (!detail || !htmlDraft.trim()) return;
    // The server compares the base with the Page's HTML: it alone knows.
    void persistHtml(detail.id, htmlDraft, draftBaseRef.current, draftFrom?.id ?? null);
  }, [detail, draftFrom, htmlDraft, persistHtml]);

  const overwriteHtml = useCallback(() => {
    if (!detail || !htmlDraft.trim() || htmlConflict?.read !== 'ready') return;
    // Over the revision the server named, and only that one: a later one is refused again.
    const base = htmlConflict.current ?? detail.revision.id;
    draftBaseRef.current = base;
    setHtmlConflict(null);
    void persistHtml(detail.id, htmlDraft, base, draftFrom?.id ?? null);
  }, [detail, draftFrom, htmlConflict, htmlDraft, persistHtml]);

  const reloadHtmlDraft = useCallback(() => {
    if (!detail || htmlConflict?.read !== 'ready') return;
    setHtmlDraft(detail.revision.html);
    draftBaseRef.current = detail.revision.id;
    setDraftFrom(null);
    setHtmlConflict(null);
  }, [detail, htmlConflict]);

  const retryConflictingHtml = useCallback(() => {
    if (detail) void readConflictingHtml(detail.id);
  }, [detail, readConflictingHtml]);

  const pageDocument = useLivePageDocument(iframeRef, bridgeChannel, detail);

  const exportPage = useCallback(async (format: 'pdf' | 'docx') => {
    if (!detail) return;
    setExportBusy(format);
    setExportResult(null);
    try {
      const frame = iframeRef.current;
      if (!frame || pageDocument.loading) throw new Error(t('pages.exportPreviewUnavailable'));
      const unread = pageDocument.problems.find(problem => problem.kind === 'unreadable');
      if (unread) throw new Error(t('pages.files.exportUnread', unread.path));
      let rendered: Awaited<ReturnType<typeof requestRenderedPageHtml>>;
      try {
        rendered = await requestRenderedPageHtml(frame, bridgeChannel);
      } catch (cause) {
        throw new Error(cause instanceof PageFileUnread
          ? t('pages.files.exportUnread', cause.path)
          : t('pages.exportPreviewUnavailable'), { cause });
      }
      const filename = `${detail.slug}.${format}`;
      const result = format === 'pdf'
        ? await docsApi.generatePdf({ discussion_id: detail.id, html: rendered.html, page_images: rendered.pageImages, filename, page_size: 'A4' })
        : await docsApi.generateDocx({ discussion_id: detail.id, html: rendered.html, page_images: rendered.pageImages, filename });
      const missing = [...new Set([...pageDocument.problems.map(problem => problem.path), ...rendered.missing])];
      setExportResult({ url: result.download_url, filename: result.path.split('/').pop() ?? filename, missing });
      setError(null);
    } catch (cause) {
      setError(refusalWithFallback(cause, t));
    } finally {
      setExportBusy(null);
    }
  }, [bridgeChannel, detail, pageDocument, t]);

  const selectedDataset = detail?.datasets.find(dataset => dataset.id === selectedDatasetId) ?? null;
  const selectedDatasetAllRecords = useMemo(
    () => selectedDataset ? datasetRecords(selectedDataset) : [],
    [selectedDataset],
  );
  // A board's column markers (`sentinel: true`) are the page's bookkeeping, not its data.
  const selectedDatasetRecords = useMemo(
    () => selectedDatasetAllRecords.filter(record => record['sentinel'] !== true),
    [selectedDatasetAllRecords],
  );

  const exportDatasetCsv = useCallback(async () => {
    if (!detail || !selectedDataset) return;
    const rows = recordsToRows(selectedDatasetRecords);
    if (rows.length === 0) return;
    setDatasetExportBusy(true);
    try {
      const filename = `${detail.slug}-${selectedDataset.name}.csv`;
      const delimiter = locale === 'fr' || locale === 'es' ? ';' : ',';
      const result = await docsApi.generateCsv({
        discussion_id: detail.id,
        rows,
        delimiter,
        filename,
      });
      const anchor = window.document.createElement('a');
      anchor.href = result.download_url;
      anchor.download = result.path.split('/').pop() ?? filename;
      anchor.click();
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDatasetExportBusy(false);
    }
  }, [detail, locale, selectedDataset, selectedDatasetRecords]);

  const exportDatasetJson = useCallback(() => {
    if (!detail || !selectedDataset) return;
    const content = selectedDataset.kind === 'time_series' ? selectedDataset.points : selectedDataset.current;
    const blob = new Blob([JSON.stringify(content, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const anchor = window.document.createElement('a');
    anchor.href = url;
    anchor.download = `${detail.slug}-${selectedDataset.name}.json`;
    anchor.click();
    URL.revokeObjectURL(url);
  }, [detail, selectedDataset]);

  const updatePage = useAsyncGuard(async (page: LivePage, patch: { pinned?: boolean; archived?: boolean }) => {
    try {
      const updated = await pagesApi.update(page.id, patch);
      setPages(current => current.map(item => item.id === page.id ? updated : item));
      patchDetail(updated);
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  });

  const persistTitle = useAsyncGuard(async (pageId: string, previousTitle: string, title: string) => {
    setSavingTitle(true);
    setTitleError(null);
    try {
      const updated = await pagesApi.update(pageId, { title });
      setPages(current => current.map(page => page.id === pageId ? updated : page));
      patchDetail(updated);
      // The title editor now belongs to another Page.
      if (detailRef.current?.id !== pageId) return;
      setTitleDraft(updated.title);
      setEditingTitle(false);
      setError(null);
    } catch (cause) {
      if (detailRef.current?.id !== pageId) return;
      // Keep the persisted title as the visible source of truth. The failed
      // draft must never leak into the sidebar or masquerade as a saved name.
      setTitleDraft(previousTitle);
      setTitleError(userError(cause));
    } finally {
      setSavingTitle(false);
    }
  });

  const saveTitle = useCallback(() => {
    if (!detail) return;
    const title = titleDraft.trim();
    if (title.length === 0) {
      setTitleError(t('pages.titleRequired'));
      return;
    }
    if ([...title].length > 200) {
      setTitleError(t('pages.titleTooLong'));
      return;
    }
    void persistTitle(detail.id, detail.title, title);
  }, [detail, persistTitle, t, titleDraft]);

  const startTitleEdit = useCallback(() => {
    if (!detail) return;
    setTitleDraft(detail.title);
    setTitleError(null);
    setEditingTitle(true);
  }, [detail]);

  const cancelTitleEdit = useCallback(() => {
    setTitleDraft(detail?.title ?? '');
    setTitleError(null);
    setEditingTitle(false);
  }, [detail]);

  // Returns whether the action actually applied — the shell only leaves its
  // own selection mode when this resolves `true` (a failed request must leave
  // the selection exactly as the user left it). KT-1895 — the shell asks
  // before an archive or a delete.
  const runBulkAction = useAsyncGuard(async (action: 'archive' | 'restore' | 'delete', ids: string[]): Promise<boolean> => {
    if (ids.length === 0) return false;
    try {
      if (action === 'delete') {
        await Promise.all(ids.map(id => pagesApi.delete(id)));
      } else {
        await Promise.all(ids.map(id => pagesApi.update(id, { archived: action === 'archive' })));
      }
      await refresh(null);
      setError(null);
      return true;
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : t('pages.bulk.error'));
      return false;
    }
  });

  // KT-2076 — seen first, then done on the revision that was looked at.
  const splitIntoFiles = useAsyncGuard(async (target: { id: string; title: string }) => {
    try {
      const seen = await pagesApi.split(target.id, { apply: false });
      const moves = seen.files.length > 0 || seen.datasets.some(dataset => dataset.files > 0);
      if (!moves && seen.datasets.length === 0) {
        toast(t('pages.split.nothing'), 'info');
        return;
      }
      // With nothing else to move, agreeing is asking for it.
      const onlyData = seen.files.length === 0;
      let data = onlyData;
      const agreed = await confirm({
        title: t('pages.split.title', target.title),
        message: t(!moves ? 'pages.split.onlyRaw' : onlyData ? 'pages.split.onlyData' : 'pages.split.message'),
        body: <ArtifactSplitPreview split={seen} onData={move => { data = move; }} />,
        confirmLabel: t(moves ? 'pages.split.confirm' : 'pages.split.understood'),
        tone: 'primary',
      });
      if (!agreed || !moves) return;
      const done = await pagesApi.split(target.id, { apply: true, data, seen: seen.seen });
      toast(t(done.revision ? 'pages.split.done' : 'pages.split.nothing'), done.revision ? 'success' : 'info');
      if (selectedIdRef.current !== target.id) return;
      await loadDetail(target.id);
      setError(null);
    } catch (cause) {
      setError(refusalWithFallback(cause, t, userError(cause)));
    }
  });

  // KT-1895 — one Artifact, from its row or its header: archiving and
  // deleting ask in a ConfirmDialog that names it, as the bulk actions do.
  const runOneAction = useCallback(async (action: 'archive' | 'restore' | 'delete', target: { id: string; title: string }) => {
    if (action !== 'restore') {
      const named = t('collection.confirm.itemName', target.title);
      const confirmed = await confirm({
        title: tp(action === 'delete' ? 'pages.bulk.deleteTitle' : 'pages.bulk.archiveTitle', 1),
        message: action === 'delete' ? `${named}\n${t('collection.confirm.irreversible')}` : named,
        confirmLabel: tp(action === 'delete' ? 'pages.bulk.deleteAction' : 'pages.bulk.archiveAction', 1),
        tone: action === 'delete' ? 'danger' : 'primary',
      });
      if (!confirmed) return false;
    }
    return runBulkAction(action, [target.id]);
  }, [confirm, runBulkAction, t, tp]);

  // KT-1990 — « Delete the folder »: the run's Artifacts go, the run stays.
  const deleteRunFolder = useAsyncGuard(async (folder: StepArtifactFolder): Promise<boolean> => {
    // KT-1881 — a ConfirmDialog in place of window.confirm.
    const label = folderLabel(folder, t);
    const confirmed = await confirm({
      title: t('pages.runFolders.deleteConfirmTitle', label),
      message: tp('pages.runFolders.deleteConfirm', folder.artifacts.length),
      confirmLabel: t('pages.runFolders.deleteFolder'),
      tone: 'danger',
    });
    if (!confirmed) return false;
    try {
      await pagesApi.deleteRunFolder(folder.run_id);
      // Cleared before the read: `refresh` reports its own failure in `error`.
      setError(null);
      await refresh(null);
      return true;
    } catch (cause) {
      setError(userError(cause));
      return false;
    }
  });
  const pagesById = useMemo(() => new Map(pages.map(page => [page.id, page])), [pages]);
  const runFolderPageIds = useMemo(
    () => new Set(runFolders.flatMap(folder => folder.artifacts.map(link => link.page_id))),
    [runFolders],
  );

  const isSectionCollapsed = useCallback(
    (section: string) => !query.trim() && collapsedSections.has(section),
    [collapsedSections, query],
  );
  const toggleSection = useCallback((section: string) => {
    setCollapsedSections(current => {
      const next = new Set(current);
      if (next.has(section)) next.delete(section);
      else next.add(section);
      return next;
    });
  }, []);

  // ─── The list: row data and sections, the shell draws them (KT-1893) ───
  const [openRuns, setOpenRuns] = useState<ReadonlySet<string>>(() => new Set());
  const getPageId = useCallback((page: LivePage) => page.id, []);
  const getPagePath = useCallback((page: LivePage) => livePagePath(page.id), []);
  const getPageLabel = useCallback((page: LivePage) => page.title, []);
  const isPageFavorite = useCallback((page: LivePage) => page.pinned, []);
  const togglePageFavorite = useCallback((page: LivePage) => { void updatePage(page, { pinned: !page.pinned }); }, [updatePage]);
  const getPageSearchText = useCallback((page: LivePage) => `${page.title} ${page.slug}`, []);
  // A run's Artifact is named by its execution in the folder, by its title elsewhere.
  const runLinks = useMemo(() => new Map<string, StepArtifactLink>(runFolders.flatMap(folder => folder.artifacts.map(
    link => [`${RUN_SECTION}${folder.run_id}:${link.page_id}`, link] as const,
  ))), [runFolders]);
  const pageRow = useMemo<CollectionRowModel<LivePage>>(() => {
    const linkIn = (page: LivePage, sectionId: string | null) => (
      sectionId?.startsWith(RUN_SECTION) ? runLinks.get(`${sectionId}:${page.id}`) : undefined
    );
    const copyId = (id: string) => {
      void Promise.resolve()
        .then(() => navigator.clipboard.writeText(id))
        .then(() => toast(t('disc.idCopied'), 'success'), () => toast(t('disc.idCopyFailed'), 'error'));
    };
    return {
      getAccessibleLabel: page => t('pages.open', page.title),
      getTitle: (page, state) => {
        const link = linkIn(page, state.sectionId);
        return link ? artifactRowLabel(link, t('wf.shadow.compare.main')) : page.title;
      },
      getTitleHint: (page, state) => (linkIn(page, state.sectionId) ? page.title : undefined),
      getMeta: (page, state) => <>
        {linkIn(page, state.sectionId)?.step_name ?? page.slug}
        <HtmlWeightBadge bytes={page.html_size_bytes} variant="list" />
      </>,
      rowActions: page => [
        { id: 'copy-id', label: t('disc.copyId'), icon: <Copy />, onSelect: () => copyId(page.id) },
        page.archived
          ? { id: 'restore', label: t('pages.restore'), icon: <RotateCcw />, onSelect: () => { void runOneAction('restore', page); } }
          : { id: 'archive', label: t('pages.archive'), icon: <Archive />, onSelect: () => { void runOneAction('archive', page); } },
      ],
      destructiveRowAction: page => ({ id: 'delete', label: t('pages.delete'), icon: <Trash2 />, onSelect: () => { void runOneAction('delete', page); } }),
    };
  }, [runOneAction, runLinks, t, toast]);

  // KT-2033 — once the question closes, the focus comes back to the folders:
  // the folder's « … » when nothing was deleted, else the next or the previous
  // folder, the section that held them, the section after or before it, else
  // the search field. The sections around are read before the delete.
  const deleteFolderKeepingFocus = async (folder: StepArtifactFolder, runIds: string[]) => {
    const sectionNode = (id: string) => [...window.document.querySelectorAll<HTMLElement>('.live-pages-list .collection-section')]
      .find(node => node.dataset['sectionId'] === id) ?? null;
    const toggleIn = (node: Element | null) => node?.querySelector<HTMLElement>(':scope > .collection-section-header > .collection-section-toggle') ?? null;
    const sibling = (node: Element | null, side: 'nextElementSibling' | 'previousElementSibling') => {
      for (let next = node?.[side] ?? null; next; next = next[side]) {
        const toggle = toggleIn(next);
        if (toggle) return toggle;
      }
      return null;
    };
    const index = runIds.indexOf(folder.run_id);
    const neighbour = runIds[index + 1] ?? runIds[index - 1];
    const group = sectionNode(RUN_FOLDERS_SECTION);
    const following = sibling(group, 'nextElementSibling');
    const preceding = sibling(group, 'previousElementSibling');
    const search = group?.closest('.collection-shell-sidebar')?.querySelector<HTMLElement>('.collection-shell-search input') ?? null;
    const deleted = await deleteRunFolder(folder).catch(() => false);
    requestAnimationFrame(() => {
      const target = !deleted
        ? sectionNode(`${RUN_SECTION}${folder.run_id}`)?.querySelector<HTMLElement>(':scope > .collection-section-header [aria-haspopup="menu"]')
        : [neighbour ? toggleIn(sectionNode(`${RUN_SECTION}${neighbour}`)) : null, toggleIn(sectionNode(RUN_FOLDERS_SECTION)), following, preceding, search]
          .find(node => node?.isConnected);
      target?.focus();
    });
  };

  const pageSections = ({ visibleItems, selectionMode }: CollectionSectionsContext<LivePage>): CollectionSection<LivePage>[] => {
    // A search unfolds every section; selection unfolds the full lists it keeps.
    const searching = query.trim() !== '';
    const folded = (id: string) => isSectionCollapsed(id);
    const foldedInMode = (id: string) => !selectionMode && isSectionCollapsed(id);
    const holdsOpenRow = (items: LivePage[]) => items.some(page => page.id === selectedId);
    const active = visibleItems.filter(page => !page.archived);
    const favorites = selectionMode ? [] : active.filter(page => page.pinned);
    // KT-1990 — a run's renders live in its folder; selection mode lists them with the others.
    const visibleIds = new Set(visibleItems.map(page => page.id));
    const folders = selectionMode ? [] : visibleRunFolders(runFolders, pagesById, page => visibleIds.has(page.id));
    const loose = active.filter(page => selectionMode || !runFolderPageIds.has(page.id));
    // As in Projects and Discussions: a recent section only on a large collection (KT-2335).
    const smart = !selectionMode && pages.length >= SMART_SECTIONS_MIN_ITEMS;
    const recent = !smart ? [] : loose.filter(page => !page.pinned).sort(byMostRecentlyUpdated).slice(0, 10);
    const archived = visibleItems.filter(page => page.archived);
    const toggle = (id: string) => () => toggleSection(id);

    const runIds = folders.map(view => view.folder.run_id);
    const runSections = folders.map(({ folder, items }): CollectionSection<LivePage> => {
      const label = folderLabel(folder, t);
      const runPages = items.map(item => item.page);
      const ids = runPages.map(page => page.id);
      return {
        id: `${RUN_SECTION}${folder.run_id}`,
        label,
        hint: label,
        items: runPages,
        // A folder opens on request, or by itself while it holds the open row or a search runs.
        collapsed: !(searching || openRuns.has(folder.run_id) || holdsOpenRow(runPages)),
        onToggle: () => setOpenRuns(current => {
          const next = new Set(current);
          if (next.has(folder.run_id)) next.delete(folder.run_id); else next.add(folder.run_id);
          return next;
        }),
        actionsLabel: `${t('pages.runFolders.actions')} · ${label}`,
        actions: [{
          id: 'mosaic', label: t('pages.runFolders.openMosaic'), icon: <LayoutGrid />, disabled: ids.length < 2,
          ...(ids.length < 2 ? { hint: t('pages.mosaic.minimum') } : {}),
          onSelect: () => { window.open(standaloneLivePageMosaicUrl(ids), '_blank', 'noopener,noreferrer'); },
        }],
        destructiveAction: {
          id: 'delete-folder', label: t('pages.runFolders.deleteFolder'), icon: <Trash2 />,
          onSelect: () => { void deleteFolderKeepingFocus(folder, runIds); },
        },
      };
    });

    // The project tree: no project first, then each organisation ("Local" last), headed only when there are several.
    const treeCollapsed = (id: string) => !selectionMode && !searching && collapsedSections.has(id);
    const byProject = new Map<string | null, LivePage[]>();
    for (const page of loose) byProject.set(page.project_id, [...(byProject.get(page.project_id) ?? []), page]);
    const projectSections: CollectionSection<LivePage>[] = [];
    const noProject = byProject.get(null) ?? [];
    if (noProject.length > 0) projectSections.push({
      id: NO_PROJECT_SECTION, label: t('disc.noProject'), icon: <FileCode2 size={12} />, items: noProject,
      collapsed: treeCollapsed(NO_PROJECT_SECTION), onToggle: toggle(NO_PROJECT_SECTION),
    });
    const local = t('disc.local');
    const orgs = new Map<string, Project[]>();
    for (const project of projects) {
      if ((byProject.get(project.id) ?? []).length === 0) continue;
      const org = getProjectGroup(project, local, local);
      orgs.set(org, [...(orgs.get(org) ?? []), project]);
    }
    const orgEntries = [...orgs.entries()].sort(([a], [b]) => (a === local ? 1 : b === local ? -1 : a.localeCompare(b)));
    for (const [org, orgProjects] of orgEntries) {
      const folders = orgProjects.map((project): CollectionSection<LivePage> => {
        const items = byProject.get(project.id) ?? [];
        return {
          id: project.id, label: project.name, icon: <Folder size={12} />, items,
          collapsed: treeCollapsed(project.id) && !holdsOpenRow(items), onToggle: toggle(project.id),
        };
      });
      if (orgEntries.length === 1) projectSections.push(...folders);
      else projectSections.push({
        id: `org::${org}`, label: org, count: folders.reduce((sum, folder) => sum + (folder.items?.length ?? 0), 0),
        collapsed: treeCollapsed(`org::${org}`), onToggle: toggle(`org::${org}`), sections: folders,
      });
    }

    const out: CollectionSection<LivePage>[] = [];
    if (favorites.length > 0) out.push({ id: 'favorites', label: t('pages.filter.favorites'), icon: <Star size={12} />, items: favorites, collapsed: folded('favorites'), onToggle: toggle('favorites') });
    if (recent.length > 0) out.push({ id: 'recent', label: t('disc.recent'), icon: <Clock3 size={12} />, items: recent, collapsed: folded('recent'), onToggle: toggle('recent') });
    if (runSections.length > 0) out.push({
      id: RUN_FOLDERS_SECTION, label: t('pages.runFolders.title'), icon: <FlaskConical size={12} />,
      count: folders.reduce((sum, view) => sum + view.items.length, 0),
      collapsed: folded(RUN_FOLDERS_SECTION), onToggle: toggle(RUN_FOLDERS_SECTION), sections: runSections,
    });
    if (loose.length > 0) out.push({
      id: 'projects', label: t('projects.title'), icon: <FileCode2 size={12} />, count: loose.length,
      collapsed: foldedInMode('projects'), onToggle: toggle('projects'), sections: projectSections,
    });
    if (archived.length > 0) out.push({ id: 'archives', label: t('pages.filter.archived'), icon: <Archive size={12} />, items: archived, collapsed: foldedInMode('archives'), onToggle: toggle('archives') });
    return out;
  };

  const revisionHtml = detail?.revision.html ?? '';
  const actionSkin = useMemo(() => extractActionSkin(revisionHtml), [revisionHtml]);
  const latestPublication = recentPublications[0] ?? null;
  // A refresh that changes nothing is not journaled: the Page's own date still moves.
  const lastRefreshAt = detail?.last_published_at ?? latestPublication?.published_at ?? null;
  // KT-2425 — a standalone document has no first run to wait for.
  // Linked workflows stay accessible from Details even before one is added.
  const showSync = Boolean(lastRefreshAt || linkedWorkflows.length || detail?.datasets.length);
  const totalDatasetSize = detail?.datasets.reduce(
    (total, dataset) => total + dataset.data_size_bytes,
    0,
  ) ?? 0;
  // While another revision loads, the previous comparison stays on screen so
  // the diff keeps its code/preview mode instead of unmounting; Restore waits
  // for the selected revision itself.
  const comparisonRevision = comparisonRevisionId && loadedComparison?.page_id === detail?.id
    ? loadedComparison
    : null;
  const comparisonLoading = comparisonRevision !== null && comparisonRevision.id !== comparisonRevisionId;
  const compareWithRevision = useCallback((revisionId: string | null) => {
    requestedComparisonRef.current = revisionId;
    setComparisonRevisionId(revisionId);
    if (!revisionId || !detail) return;
    pagesApi.revision(detail.id, revisionId)
      .then(revision => {
        // A late answer for an earlier pick must not replace the current one.
        if (requestedComparisonRef.current === revisionId) setLoadedComparison(revision);
      })
      .catch(cause => {
        // Only the current pick's failure matters; it clears the pick so the
        // diff never shows a revision the picker no longer names.
        if (requestedComparisonRef.current !== revisionId) return;
        setComparisonRevisionId(null);
        setError(cause instanceof Error ? cause.message : String(cause));
      });
  }, [detail]);
  const mosaicLayoutLabel = useCallback((layout: LivePageMosaicLayout) => {
    switch (layout) {
      case 'two-columns': return t('pages.mosaic.layout.twoColumns');
      case 'two-rows': return t('pages.mosaic.layout.twoRows');
      case 'three-top': return t('pages.mosaic.layout.threeTop');
      case 'three-bottom': return t('pages.mosaic.layout.threeBottom');
      case 'three-left': return t('pages.mosaic.layout.threeLeft');
      case 'three-right': return t('pages.mosaic.layout.threeRight');
      default: return t('pages.mosaic.layout.auto');
    }
  }, [t]);
  const document = pageDocument.document;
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
  const frameDocRef = useRef(document);
  useEffect(() => { frameDocRef.current = document; }, [document]);
  const frameHeight = frameSize && frameSize.doc === document ? frameSize.height : null;
  // Where the Page placed its third-party players; like the height, it only
  // applies to the document that reported it.
  const [embedsReport, setEmbedsReport] = useState<{ doc: string; embeds: LivePageEmbedPlacement[] } | null>(null);
  const pageEmbeds = embedsReport && embedsReport.doc === document ? embedsReport.embeds : NO_EMBEDS;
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
        setError(null);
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
  const { approvals: pageApprovals, reloadApprovals } = useLivePageApprovals(detail?.id ?? null);
  const { onFrameLoad, decideGate, gateConfirm } = useLivePageRuns(iframeRef, bridgeChannel, detail, publishAllToFrame, reloadApprovals);
  useLayoutEffect(() => { decideGateRef.current = decideGate; }, [decideGate]);
  const { refreshData, refreshConfirm, forgetRefresh } = useLivePageRefresh(iframeRef, bridgeChannel, detail, reloadApprovals);
  useLayoutEffect(() => { refreshDataRef.current = refreshData; }, [refreshData]);
  // The Page keeps a collapse of exactly this height open under the row.
  const [actionCardHeight, setActionCardHeight] = useState<number | null>(null);
  useLivePageActionSlot(iframeRef, bridgeChannel, pageActiveAction, actionCardHeight);
  // La Page suit le thème de Kronn, pas celui du système.
  useLivePageTheme(iframeRef, bridgeChannel);

  // The header's Open and Sync: one of them is the solid action (syncByHand).
  const openAction = detail && (
    <a
      key="open"
      className="ui-button"
      data-variant={syncByHand ? 'neutral' : 'primary'}
      data-size="md"
      href={standaloneLivePageUrl(detail.id)}
      target="_blank"
      rel="noopener noreferrer"
      aria-label={t('pages.openInNewTab', detail.title)}
      title={t('pages.openInNewTab', detail.title)}
    >
      <span className="ui-button-icon" aria-hidden="true"><ExternalLink /></span>
      <span className="ui-button-label">{t('pages.openInNewTabLabel')}</span>
    </a>
  );
  // Sync opens the side panel's sync tab, so it stays a toggle button.
  const syncAction = showSync && (
    <Button
      key="sync"
      variant={syncByHand ? 'primary' : 'neutral'}
      icon={<RefreshCw />}
      data-testid="live-page-refresh-menu"
      data-state={lastRefreshAt ? 'synced' : 'waiting'}
      title={lastRefreshAt
        ? `${t('pages.autoRefresh')} · ${t('pages.refreshSynced')} ${formatRelativeTime(lastRefreshAt, locale)}`
        : `${t('pages.autoRefresh')} · ${t('pages.refreshWaiting')}`}
      aria-expanded={sidePanel === 'sync'}
      aria-controls="live-page-side-panel"
      onClick={() => toggleSidePanel('sync')}
      ref={syncTriggerRef}
    >
      {t('pages.syncAction')}
    </Button>
  );

  return (
    <div className="live-pages" data-testid="live-pages-page">
      <ToastContainer />
      <CollectionShell<LivePage>
        sidebarOnly
        sidebarClassName="disc-sidebar live-pages-list"
        ariaLabel={t('pages.title')}
        items={pages}
        getId={getPageId}
        getItemPath={getPagePath}
        getLabel={getPageLabel}
        // The search also reads the slug.
        getSearchText={getPageSearchText}
        isFavorite={isPageFavorite}
        onToggleFavorite={togglePageFavorite}
        persistence={{ query, onQueryChange: setQuery, favoritesOnly: pageView.view.favoritesOnly, onFavoritesOnlyChange: pageView.setFavoritesOnly }}
        selectedId={selectedId}
        onSelect={id => { const page = pages.find(item => item.id === id); if (page) void select(page); }}
        selectedIds={selectedIds}
        onSelectedIdsChange={setSelectedIds}
        globalSearchShortcut
        isMobile={isMobile}
        sidebarOpen={sidebarOpen}
        onSidebarOpenChange={setSidebarOpen}
        title={t('pages.title')}
        titleCount={pages.length}
        // KT-1897 — importing is how a person adds an Artifact: the list's +.
        createAction={{ label: t('pages.import.title'), onSelect: openImport }}
        empty={{
          firstUse: { title: t('pages.empty'), description: t('pages.emptyDescription') },
          noResult: { title: t('pages.noSearchResults') },
        }}
        loadState={pages.length > 0 ? undefined : loading ? 'loading' : error ? 'failed' : undefined}
        onRetryLoad={() => { setLoading(true); void refresh(); }}
        menuActions={[{
          id: 'refresh',
          label: t('pages.refresh'),
          icon: <RefreshCw size={14} className={loading ? 'spin' : undefined} />,
          onSelect: () => { void refresh(); },
        }]}
        row={pageRow}
        sections={pageSections}
        actions={[
          {
            // KT-1895 — a mosaic of the selection, in the layout chosen from its menu.
            id: 'mosaic',
            label: t('pages.mosaic.open', selectedIds.size),
            icon: <PanelsTopLeft size={14} />,
            disabled: items => items.length < 2,
            disabledTitle: () => t('pages.mosaic.minimum'),
            choices: items => {
              const ids = items.map(page => page.id);
              return livePageMosaicLayouts(ids.length).map(layout => ({
                id: layout,
                label: mosaicLayoutLabel(layout),
                icon: <span className="live-pages-mosaic-layout-preview" data-layout={layout}><i /><i /><i /></span>,
                onSelect: () => { window.open(standaloneLivePageMosaicUrl(ids, layout), '_blank', 'noopener,noreferrer'); },
              }));
            },
          },
          {
            id: 'archive',
            label: t('pages.archive'),
            icon: <Archive size={14} />,
            disabled: items => items.length === 0,
            confirm: items => ({
              title: tp('pages.bulk.archiveTitle', items.length),
              confirmLabel: tp('pages.bulk.archiveAction', items.length),
            }),
            onSelect: async items => {
              if (!await runBulkAction('archive', items.map(p => p.id))) throw new Error('archive not applied');
            },
          },
          {
            id: 'restore',
            label: t('pages.restore'),
            icon: <RotateCcw size={14} />,
            disabled: items => items.length === 0,
            onSelect: async items => {
              if (!await runBulkAction('restore', items.map(p => p.id))) throw new Error('restore not applied');
            },
          },
          {
            id: 'delete',
            label: t('pages.delete'),
            icon: <Trash2 size={14} />,
            danger: true,
            disabled: items => items.length === 0,
            confirm: items => ({
              title: tp('pages.bulk.deleteTitle', items.length),
              confirmLabel: tp('pages.bulk.deleteAction', items.length),
              message: t('collection.confirm.irreversible'),
            }),
            onSelect: async items => {
              if (!await runBulkAction('delete', items.map(p => p.id))) throw new Error('delete not applied');
            },
          },
        ]}
        labels={{
          search: t('pages.search'),
          favorites: t('pages.filter.favorites'),
          moreActions: t('collection.moreActions'),
          openCollection: t('collection.openCollection'),
          closeCollection: t('collection.closeCollection'),
          selectItem: t('collection.selectItem'),
          rowActions: t('collection.moreActions'),
          addFavorite: t('pages.favorite'),
          removeFavorite: t('pages.unfavorite'),
        }}
        slots={{
          // The offer of Kronn's own todo board is no row: it sits above the shortcut hints.
          sidebarFooter: <>
            <DefaultTodoOffer refreshKey={pages} onInstalled={pageId => { void refresh(pageId); }} />
            <CollectionSidebarFooter
              label={t('pages.sidebar.hint')}
              navigateLabel={t('disc.sidebar.navigate')}
              searchLabel={t('pages.sidebar.search')}
            />
          </>,
          renderDetail: () => null,
        }}
      />

      <section className="live-pages-viewer">
        {error && pages.length > 0 && <div className="live-pages-error" role="alert">{error}</div>}
        {exportNotice && exportNotice.pageId === detail?.id
          && <div className="live-pages-notice" role="status" data-testid="artifact-export-redacted">{exportNotice.text}</div>}
        {detail ? (
          <>
            {/* KT-1898 — the shared detail header: Open is the primary action, Sync and
                Export the secondary ones, the rest in « … » with Delete last. */}
            <DetailHeader
              className="live-pages-viewer-header collection-detail-header"
              icon={<PanelsTopLeft size={18} />}
              title={editingTitle ? (
                // Phrasing content only inside the h1: Enter saves, Escape cancels.
                <span className="live-pages-title-editor">
                  <input
                    value={titleDraft}
                    onChange={(event) => { setTitleDraft(event.target.value); setTitleError(null); }}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') { event.preventDefault(); saveTitle(); }
                      if (event.key === 'Escape') { event.preventDefault(); cancelTitleEdit(); }
                    }}
                    aria-label={t('pages.titleInput')}
                    maxLength={201}
                    autoFocus
                    disabled={savingTitle}
                  />
                  <button type="button" onClick={saveTitle} disabled={savingTitle} aria-label={t('pages.saveTitle')} title={t('pages.saveTitle')}>
                    {savingTitle ? <Loader2 size={14} className="spin" /> : <Save size={14} />}
                  </button>
                  <button type="button" onClick={cancelTitleEdit} disabled={savingTitle} aria-label={t('pages.cancelTitle')} title={t('pages.cancelTitle')}>
                    <X size={14} />
                  </button>
                  {titleError && <small role="alert">{titleError}</small>}
                </span>
              ) : detail.title}
              favorite={(
                <IconButton
                  label={detail.pinned ? t('pages.unfavorite') : t('pages.favorite')}
                  icon={<Star fill={detail.pinned ? 'currentColor' : 'none'} />}
                  aria-pressed={detail.pinned}
                  size="sm"
                  onClick={() => void updatePage(detail, { pinned: !detail.pinned })}
                />
              )}
              idChip={<CopyIdPill id={detail.id} title={t('pages.copyId', detail.title)} className="live-pages-id-pill" />}
              status={<>
                {showSync && (
                  <span
                    className="live-pages-sync-fresh"
                    data-testid="live-page-sync-freshness"
                    data-state={lastRefreshAt ? 'synced' : 'waiting'}
                  >
                    <StatusBadge tone={lastRefreshAt ? 'success' : 'neutral'}>
                      {lastRefreshAt
                        ? `${t('pages.refreshSynced')} · ${formatRelativeTime(lastRefreshAt, locale)}`
                        : t('pages.refreshWaiting')}
                    </StatusBadge>
                  </span>
                )}
                {detail.revision.media && (
                  <StatusBadge tone="neutral" icon={<Volume2 />} title={t('pages.mediaHint')}>{t('pages.media')}</StatusBadge>
                )}
                {detail.archived && <StatusBadge tone="neutral" icon={<Archive />}>{t('pages.archived')}</StatusBadge>}
              </>}
              description={(
                <>
                  {detail.datasets.length > 0 && (
                    <button
                      type="button"
                      className="live-pages-dataset-trigger"
                      onClick={() => setSelectedDatasetId(selectedDataset?.id ?? detail.datasets[0]?.id ?? null)}
                      title={t('pages.datasetStorageTitle', formatBytes(totalDatasetSize))}
                      aria-label={t('pages.datasetStorage')}
                    >
                      <span>{tp('pages.datasetCount', detail.datasets.length)}</span>
                      <span className="live-pages-data-size"><Database size={11} /> {formatBytes(totalDatasetSize)}</span>
                      <ChevronDown size={11} />
                    </button>
                  )}
                  {/* A heavy Page is a warning, not a figure: it stays on the row. */}
                  {pageHtmlWeight(detail.html_size_bytes) !== 'ok' && (
                    <HtmlWeightBadge bytes={detail.html_size_bytes} variant="header" />
                  )}
                  <DatasetWeightBadge bytes={totalDatasetSize} variant="header" />
                  <LivePageHistoryBadge history={pageHistory.history} onOpen={() => setSidePanel('details')} />
                </>
              )}
              primaryAction={syncByHand ? syncAction : openAction}
              secondaryActions={[
                syncByHand ? openAction : syncAction,
                <details key="export" className="live-pages-export-menu" data-testid="live-page-export-menu" ref={exportMenuRef}>
                  <summary aria-label={t('pages.export')}><Download size={13} /><span className="live-pages-action-label">{t('pages.export')}</span><ChevronDown size={12} /></summary>
                  <div className="live-pages-export-popover">
                    <button type="button" onClick={() => void exportArtifact()} disabled={exportBusy !== null}>
                      {exportBusy === 'json' ? <Loader2 size={13} className="spin" /> : <Braces size={13} />}{t('pages.exportArtifact')}
                    </button>
                    <button type="button" onClick={() => void exportPage('pdf')} disabled={exportBusy !== null}>
                      {exportBusy === 'pdf' ? <Loader2 size={13} className="spin" /> : <FileDown size={13} />} PDF
                    </button>
                    <button type="button" onClick={() => void exportPage('docx')} disabled={exportBusy !== null}>
                      {exportBusy === 'docx' ? <Loader2 size={13} className="spin" /> : <FileDown size={13} />} DOCX
                    </button>
                    {exportResult && <a href={exportResult.url} download={exportResult.filename} target="_blank" rel="noopener noreferrer"><ExternalLink size={12} />{exportResult.filename}</a>}
                    {exportResult && exportResult.missing.length > 0 && (
                      <p role="status">{t('pages.files.exportMissing', exportResult.missing.join(', '))}</p>
                    )}
                  </div>
                </details>,
              ]}
              details={{
                onToggle: () => toggleSidePanel('details'),
                expanded: sidePanel === 'details',
                controls: 'live-page-side-panel',
                testId: 'live-page-header-details-toggle',
                buttonRef: detailsTriggerRef,
              }}
              menu={{
                triggerTestId: 'live-page-header-menu',
                items: [
                  {
                    id: 'edit-html',
                    label: editingHtml ? t('pages.closeEditor') : t('pages.editHtml'),
                    icon: editingHtml ? <X size={14} /> : <FileCode2 size={14} />,
                    onSelect: toggleHtmlEditor,
                  },
                  ...(editingHtml ? [] : [{
                    id: 'split',
                    label: t('pages.split.action'),
                    icon: <Files size={14} />,
                    onSelect: () => { void splitIntoFiles(detail); },
                  }]),
                  { id: 'rename', label: t('pages.rename'), icon: <Pencil size={14} />, onSelect: startTitleEdit },
                  {
                    id: detail.archived ? 'restore' : 'archive',
                    label: t(detail.archived ? 'pages.restore' : 'pages.archive'),
                    icon: detail.archived ? <RotateCcw size={14} /> : <Archive size={14} />,
                    onSelect: () => { void runOneAction(detail.archived ? 'restore' : 'archive', detail); },
                  },
                ],
                destructiveItem: {
                  id: 'delete',
                  label: t('pages.delete'),
                  icon: <Trash2 size={14} />,
                  onSelect: () => { void runOneAction('delete', detail); },
                },
              }}
            />
            <div className="live-pages-relations">
              {/* KT-2324 — an imported Artifact's workflows arrive disabled: said before any action fails. */}
              <DisabledWorkflowsReview
                key={detail.id}
                workflowIds={pageWorkflowIds}
                banner={count => tp('pages.disabledWorkflows.banner', count)}
                onEnabled={() => refreshPageWorkflows(detail.id)}
              />
              <LivePageTrustedActions
                pageId={detail.id}
                trusts={pageActionTrusts}
                approvals={pageApprovals}
                onChanged={() => { reloadApprovals(); return reloadPageActionTrusts(); }}
              />
              <LivePageResources pageId={detail.id} {...(onNavigateWorkflow ? { onNavigateWorkflow } : {})} />
              {linkedDiscussions.length > 0 && (
                <div className="live-pages-workflows">
                  <div><MessageSquare size={13} /><strong>{t('pages.linkedDiscussions')}</strong></div>
                  {linkedDiscussions.map(discussion => (
                    discussion.source_message_id ? <a key={discussion.discussion_id}
                      href={standaloneDiscussionMessageUrl(discussion.discussion_id, discussion.source_message_id)} target="_blank" rel="noopener noreferrer">
                      {discussion.title} · {t('pages.sourceMessage')} <ExternalLink size={12} />
                    </a> : <AppLink
                      key={discussion.discussion_id}
                      to={discussionPath(discussion.discussion_id)}
                      onNavigate={onNavigateDiscussion ? () => onNavigateDiscussion(discussion.discussion_id) : undefined}
                    >
                      {discussion.title}{discussion.relation === 'created_from' ? ` · ${t('pages.createdFrom')}` : ''}
                    </AppLink>
                  ))}
                </div>
              )}
            </div>
            {selectedDataset && (
              <section className="live-pages-dataset-viewer" aria-label={t('pages.datasetView', selectedDataset.name)}>
                <header>
                  <div className="live-pages-dataset-selector">
                    <Database size={14} />
                    <select
                      value={selectedDataset.id}
                      onChange={event => setSelectedDatasetId(event.target.value)}
                      aria-label={t('pages.datasetView', selectedDataset.name)}
                    >
                      {detail.datasets.map(dataset => (
                        <option key={dataset.id} value={dataset.id}>{dataset.name} · {formatBytes(dataset.data_size_bytes)}</option>
                      ))}
                    </select>
                    <span>{t(DATASET_KIND_KEYS[selectedDataset.kind])}</span>
                  </div>
                  <div className="live-pages-dataset-actions">
                    <button type="button" onClick={() => void exportDatasetCsv()} disabled={datasetExportBusy || selectedDatasetRecords.length === 0}><Table2 size={13} />CSV</button>
                    <button type="button" onClick={exportDatasetJson}><Braces size={13} />JSON</button>
                    <button type="button" onClick={() => setSelectedDatasetId(null)} aria-label={t('pages.closeDataset')}><X size={13} /></button>
                  </div>
                </header>
                {selectedDatasetRecords.length > 0 ? (
                  <div className="live-pages-dataset-table-wrap">
                    <table>
                      <thead><tr>{recordsToRows(selectedDatasetRecords)[0]?.map(header => <th key={String(header)}>{header}</th>)}</tr></thead>
                      <tbody>{recordsToRows(selectedDatasetRecords).slice(1, 101).map((row, rowIndex) => <tr key={rowIndex}>{row.map((cell, cellIndex) => <td key={cellIndex}>{String(cell ?? '')}</td>)}</tr>)}</tbody>
                    </table>
                    {selectedDatasetRecords.length > 100 && <small>{t('pages.datasetPreviewLimit', selectedDatasetRecords.length)}</small>}
                  </div>
                ) : selectedDatasetAllRecords.length > 0
                  ? <p className="live-pages-dataset-empty">{t('pages.datasetNoRows')}</p>
                  : <pre>{JSON.stringify(selectedDataset.current, null, 2)}</pre>}
                <LivePageDatasetUsageLine dataset={selectedDataset} usage={datasetUsage.find(item => item.name === selectedDataset.name)} />
                <LivePageDatasetControls
                  key={`${selectedDataset.id}:${selectedDataset.max_points}:${selectedDataset.max_age_days ?? ''}`}
                  pageId={detail.id}
                  dataset={selectedDataset}
                  onChanged={() => loadDetail(detail.id)}
                  onDeleted={() => setSelectedDatasetId(null)}
                />
              </section>
            )}
            {editingHtml ? (
              <div className="live-pages-editor">
                <div className="live-pages-editor-head">
                  <div><strong>{t('pages.htmlTitle')}</strong><span>{t('pages.htmlRevisionHint')}</span></div>
                  <div className="live-pages-editor-actions">
                    <label className="live-pages-revision-picker">
                      <History size={13} />
                      <select
                        value={comparisonRevisionId ?? ''}
                        onChange={event => compareWithRevision(event.target.value || null)}
                        aria-label={t('pages.compareRevision')}
                      >
                        <option value="">{tp('pages.revisionHistory', revisions.length)}</option>
                        {revisions.filter(revision => revision.id !== detail.revision.id).map(revision => (
                          <option key={revision.id} value={revision.id}>
                            {t('pages.revisionShort', revision.revision)} · {new Date(revision.created_at).toLocaleString(locale)}
                          </option>
                        ))}
                      </select>
                    </label>
                    {comparisonRevision && (
                      <button
                        type="button"
                        className="live-pages-restore-revision"
                        disabled={comparisonLoading}
                        onClick={() => {
                          setHtmlDraft(comparisonRevision.html);
                          setDraftFrom(comparisonRevision);
                          setComparisonRevisionId(null);
                        }}
                      >
                        <RotateCcw size={13} /> {t('pages.restoreRevision', comparisonRevision.revision)}
                      </button>
                    )}
                    <button type="button" className="live-pages-create-revision" onClick={saveHtml} disabled={savingHtml || !htmlDraft.trim()}>
                      <Save size={13} /> {savingHtml ? t('pages.saving') : t('pages.saveRevision')}
                    </button>
                  </div>
                </div>
                {htmlConflict && (
                  <div className="live-pages-error live-pages-editor-conflict" role="alert">
                    <span>{t('pages.htmlChangedElsewhere')}</span>
                    {htmlConflict.read === 'failed' && (
                      <>
                        <span>{t('pages.htmlConflictUnread')}</span>
                        <button type="button" className="live-pages-restore-revision" onClick={retryConflictingHtml}>{t('pages.htmlConflictRetry')}</button>
                      </>
                    )}
                    <button type="button" className="live-pages-restore-revision" onClick={reloadHtmlDraft} disabled={savingHtml || htmlConflict.read !== 'ready'}>{t('pages.htmlReloadDraft')}</button>
                    <button type="button" className="live-pages-restore-revision" onClick={overwriteHtml} disabled={savingHtml || htmlConflict.read !== 'ready'}>{t('pages.htmlOverwrite')}</button>
                  </div>
                )}
                {draftFrom && filesDiffer(draftFrom.files, detail.revision.files).length > 0 && (
                  <p className="live-pages-revision-files" role="status">{t('pages.files.restored', draftFrom.revision)}</p>
                )}
                {comparisonRevision ? (
                  <div className="live-pages-editor-comparison">
                    <div><GitCompare size={14} />{t('pages.revisionComparison')}</div>
                    <RevisionFiles older={comparisonRevision.files} now={detail.revision.files} revision={comparisonRevision.revision} />
                    <HtmlRevisionDiff
                      previous={comparisonRevision.html}
                      current={htmlDraft}
                      previousLabel={`r${comparisonRevision.revision}`}
                      currentLabel={t('pages.currentDraft', detail.revision.revision)}
                      codeLabel={t('pages.code')}
                      previewLabel={t('pages.preview')}
                      previewLimitations={t('pages.previewLimitations')}
                    />
                  </div>
                ) : (
                  <HtmlCodeEditor
                    value={htmlDraft}
                    onChange={setHtmlDraft}
                    ariaLabel={t('pages.htmlTitle')}
                  />
                )}
              </div>
            ) : (
              <div
                className={frameHeight ? "live-pages-frame-shell is-content-sized" : "live-pages-frame-shell"}
                // A content-sized shell scrolls the Page, so the keyboard must be able to reach it.
                role={frameHeight ? 'region' : undefined}
                tabIndex={frameHeight ? 0 : undefined}
                aria-label={frameHeight ? t('pages.frameRegion', detail.title) : undefined}
              >
                <iframe
                  ref={iframeRef}
                  style={frameHeight ? { height: frameHeight } : undefined}
                  title={detail.title}
                  sandbox="allow-scripts"
                  srcDoc={document}
                  onLoad={() => { forgetRefresh(); onFrameLoad(); }}
                  data-testid="live-page-frame"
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
                  onOpenDiscussion={discussionId => onNavigateDiscussion?.(discussionId)}
                  onHeightChange={setActionCardHeight}
                />
              </div>
            )}
          </>
        ) : !loading && (
          <EmptyState
            kind="nothingSelected"
            title={t('pages.selectTitle')}
            description={t('pages.selectDescription')}
            action={{ label: t('pages.import.title'), icon: <Upload />, onClick: openImport }}
          />
        )}
      </section>
      {detail && sidePanel && (
        <DetailSidePanel
          kind="artifact"
          id="live-page-side-panel"
          panelRef={sidePanelRef}
          className="live-pages-sync-panel"
          testId={sidePanel === 'sync' ? 'live-page-recent-refreshes' : 'live-page-details-panel'}
          title={detail.title}
          railLabel={t('pages.sidePanelTabs')}
          activeId={sidePanel}
          onSelect={setSidePanel}
          onClose={closeSidePanel}
          closeLabel={t('pages.closeSyncPanel')}
          bodyId="live-page-panel-body"
          tabIdPrefix="live-page-panel-tab-"
          tabTestIdPrefix="live-page-panel-tab-"
          panels={{
            details: {
              label: t('pages.panelRail.info'),
              icon: <Info size={18} />,
              render: () => (
            <div className="disc-tool-panel-body live-pages-details-body">
              <section className="live-pages-details-section" aria-label={t('pages.panelRail.info')}>
                <HtmlWeightBadge bytes={detail.html_size_bytes} variant="header" />
                <div className="live-pages-revision">
                  <Activity size={13} /> {t('pages.revisionSummary', detail.data_revision, detail.revision.revision)}
                </div>
                <LivePageSlugEditor
                  key={detail.id}
                  page={detail}
                  onSaved={(updated) => {
                    setPages(current => current.map(item => item.id === updated.id ? updated : item));
                    patchDetail(updated);
                  }}
                />
                {pageHistory.history && (
                  <LivePageHistory
                    key={`history-${detail.id}`}
                    pageId={detail.id}
                    history={pageHistory.history}
                    onChange={pageHistory.change}
                    onRemoved={() => loadDetail(detail.id)}
                  />
                )}
              </section>
            </div>
              ),
            },
            sync: {
              label: t('pages.linkedWorkflows'),
              icon: <History size={18} />,
              render: () => (
          <div className="disc-tool-panel-body live-pages-sync-body">
            <section className="live-pages-sync-section" data-testid="live-page-sync-workflows" aria-label={t('pages.linkedWorkflows')}>
              <header>
                <h3><Workflow size={12} />{t('pages.linkedWorkflows')}</h3>
                <button
                  type="button"
                  className="live-pages-sync-run-all"
                  onClick={() => void runAllWorkflows()}
                  disabled={queuedWorkflows.length === 0 || anyWorkflowRunning || runAllBusy}
                  title={runAllBusy
                    ? t('pages.runAllWorkflowsBusy')
                    : anyWorkflowRunning
                      ? t('pages.runAllWorkflowsRunning')
                      : queuedWorkflows.length === 0
                        ? t('pages.runAllWorkflowsNone')
                        : t('pages.runAllWorkflowsTitle', queuedWorkflows.length)}
                >
                  {anyWorkflowRunning || runAllBusy ? <Loader2 size={12} className="spin" /> : <Play size={12} />}
                  {runAllProgress && anyWorkflowRunning
                    ? t('pages.runAllProgress', runAllProgress.done, runAllProgress.total)
                    : anyWorkflowRunning || runAllBusy
                      ? t('pages.runAllWorkflowsReplaying')
                      : queuedWorkflows.length === 0
                        ? t('pages.runAllWorkflows')
                        : tp('pages.runAllWorkflowsCount', queuedWorkflows.length)}
                </button>
              </header>
              {linkedWorkflows.length > 0 ? (
                <ul className="live-pages-sync-workflows">
                  {linkedWorkflows.map(workflow => {
                    const run = workflowRuns[workflow.id];
                    // The journal holds publications that changed data: a run that changed nothing is not there.
                    const lastPublication = recentPublications.find(publication => publication.workflow_id === workflow.id);
                    const runLabel = workflow.enabled ? t('pages.runLinkedWorkflow', workflow.name) : t('pages.runDisabledWorkflow');
                    return (
                      <li key={workflow.id} className="live-pages-sync-workflow" data-enabled={workflow.enabled}>
                        <div className="live-pages-sync-workflow-main">
                          <AppLink
                            to={workflowPath(workflow.id)}
                            className="live-pages-linked-workflow-open"
                            onNavigate={onNavigateWorkflow ? () => onNavigateWorkflow(workflow.id) : undefined}
                          >
                            {workflow.name}
                          </AppLink>
                          {!workflow.enabled && <span className="live-pages-sync-badge">{t('pages.workflowDisabled')}</span>}
                          <button
                            type="button"
                            className="live-pages-linked-workflow-run"
                            onClick={() => void runLinkedWorkflow(workflow)}
                            disabled={!workflow.enabled || run?.state === 'running'}
                            data-state={run?.state ?? 'idle'}
                            title={runLabel}
                            aria-label={runLabel}
                          >
                            {run?.state === 'running'
                              ? <Loader2 size={12} className="spin" />
                              : run?.state === 'success'
                                ? <CheckCircle2 size={12} data-testid="live-page-sync-success-icon" />
                                : run?.state === 'error'
                                  ? <X size={12} data-testid="live-page-sync-error-icon" />
                                  : <Play size={12} />}
                          </button>
                        </div>
                        <div className="live-pages-sync-workflow-status">
                          {run && run.state !== 'running' ? (
                            <small
                              data-kind={run.state}
                              role={run.state === 'error' ? 'alert' : 'status'}
                            >
                              {run.state === 'success'
                                ? <CheckCircle2 size={11} aria-hidden="true" />
                                : run.state === 'error' && <X size={11} aria-hidden="true" />}
                              {run.message}
                            </small>
                          ) : run ? (
                            <small data-kind="running">{t('pages.workflowRunning')}</small>
                          ) : skippedWorkflowIds.has(workflow.id) ? (
                            <small data-kind="skipped">{t('pages.workflowSkipped')}</small>
                          ) : lastPublication ? (
                            <small>
                              {t('pages.workflowLastChange')}{' '}
                              <time title={new Date(lastPublication.published_at).toLocaleString(locale)}>
                                {formatRelativeTime(lastPublication.published_at, locale)}
                              </time>
                            </small>
                          ) : <small>{t('pages.workflowNoRecentChange')}</small>}
                        </div>
                        {run && <RunStatusCard {...(run.card.id === workflow.id ? {} : { runId: run.card.id })} model={run.card} />}
                      </li>
                    );
                  })}
                </ul>
              ) : <small className="live-pages-sync-empty">{t('pages.noLinkedWorkflows')}</small>}
            </section>

            <section className="live-pages-sync-section" data-testid="live-page-sync-datasets" aria-label={t('pages.datasetStorage')}>
              <header>
                <h3><Database size={12} />{t('pages.datasetStorage')}</h3>
                <span className="live-pages-sync-total">{formatBytes(totalDatasetSize)}</span>
              </header>
              <ul className="live-pages-sync-datasets">
                {detail.datasets.map(dataset => (
                  <li key={dataset.id}>
                    <button type="button" onClick={() => setSelectedDatasetId(dataset.id)} title={t('pages.datasetSizeTitle', dataset.name, formatBytes(dataset.data_size_bytes))}>
                      <strong>{dataset.name}</strong>
                      <span>{formatBytes(dataset.data_size_bytes)}</span>
                      <DatasetWeightBadge bytes={dataset.data_size_bytes} name={dataset.name} variant="list" />
                      <LivePageDatasetUsageLine dataset={dataset} usage={datasetUsage.find(item => item.name === dataset.name)} />
                    </button>
                  </li>
                ))}
              </ul>
            </section>

            <section className="live-pages-sync-section" data-testid="live-page-sync-history" aria-label={t('pages.syncHistory')}>
              <header>
                <h3><History size={12} />{t('pages.syncHistory')}</h3>
                <span className="live-pages-sync-total live-pages-sync-hint" title={t('pages.recentChangesHint')}>{t('pages.recentChangesHint')}</span>
              </header>
                    <div className="live-pages-refresh-timeline">
                      {recentPublications.length > 0 ? recentPublications.map(publication => {
                        const workflowName = publication.workflow_name ?? t('pages.directPublication');
                        const workflowId = publication.workflow_id;
                        // Rolling upgrades may briefly serve the pre-delta Page
                        // response. Treat its touched datasets as changed instead
                        // of crashing or falsely claiming that they were equal.
                        const contentChanged = publication.content_changed ?? true;
                        const changedDatasets = publication.changed_datasets ?? publication.datasets_updated;
                        const unchangedDatasets = publication.unchanged_datasets ?? [];
                        const content = (
                          <>
                            <span className="live-pages-refresh-marker" data-changed={contentChanged} aria-hidden="true" />
                            <span className="live-pages-refresh-event">
                              <span className="live-pages-refresh-event-head">
                                <strong>
                                  {contentChanged
                                    ? t('pages.refreshChanged')
                                    : t('pages.refreshUnchanged')}
                                </strong>
                                <time title={new Date(publication.published_at).toLocaleString(locale)}>
                                  {formatRelativeTime(publication.published_at, locale)}
                                </time>
                              </span>
                              <span className="live-pages-refresh-event-meta">
                                <span>{workflowName}</span>
                                <span>{t('pages.dataRevision', publication.data_revision)}</span>
                                {publication.workflow_run_id && <span>{t('pages.refreshRun')}</span>}
                              </span>
                              <span className="live-pages-refresh-deltas">
                                {changedDatasets.map(dataset => (
                                  <span key={`changed-${dataset}`} data-kind="changed">{dataset}</span>
                                ))}
                                {unchangedDatasets.map(dataset => (
                                  <span key={`unchanged-${dataset}`} data-kind="unchanged">{t('pages.unchangedDataset', dataset)}</span>
                                ))}
                                {publication.points_added > 0 && (
                                  <span data-kind="points">{tp('pages.pointsAdded', publication.points_added)}</span>
                                )}
                                {publication.points_removed > 0 && (
                                  <span data-kind="retention">{tp('pages.pointsRemoved', publication.points_removed)}</span>
                                )}
                              </span>
                            </span>
                            {workflowId && <ChevronRight size={14} className="live-pages-refresh-open" />}
                          </>
                        );
                        return workflowId ? (
                          <AppLink
                            key={publication.id}
                            to={workflowPath(workflowId, publication.workflow_run_id)}
                            className="live-pages-refresh-row"
                            onNavigate={onNavigateWorkflow
                              ? () => onNavigateWorkflow(workflowId, publication.workflow_run_id ?? undefined)
                              : undefined}
                            aria-label={t('pages.openRefreshRun', workflowName)}
                          >
                            {content}
                          </AppLink>
                        ) : (
                          <div key={publication.id} className="live-pages-refresh-row">{content}</div>
                        );
                      }) : <small>{t('pages.noRecentRefreshes')}</small>}
                    </div>
            </section>
          </div>
              ),
            },
          }}
        />
      )}
      {exportDialog}
      {importOpen && <ArtifactImportDialog onClose={closeImport} onImported={page => {
        setImportOpen(false);
        setPages(previous => [...previous, page]);
        void select(page);
      }} />}
      {confirmDialog}
    </div>
  );
}
