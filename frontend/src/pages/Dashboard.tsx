import './Dashboard.css';
import { runningWorkflowRuns, useSharedActivity } from '../lib/activityShared';
import { isPlainLeftClick } from '../lib/newTabNavigation';
import { useState, useCallback, useRef, useEffect, useMemo } from 'react';
import { Outlet, useLocation } from 'react-router';
import { projects as projectsApi, mcps as mcpsApi, agents as agentsApi, discussions as discussionsApi, workflows as workflowsApi, pages as pagesApi, config as configApi, skills as skillsApi } from '../lib/api';
import { useApi } from '../hooks/useApi';
import { usePollWhileVisible } from '../hooks/usePollWhileVisible';
import { useToast } from '../hooks/useToast';
import { useAppBarHeight } from '../hooks/useAppBarHeight';
import type { RemoteRepo, RepoSource, DiscoverSourceError, AuditProgress, AgentType, ModelTier } from '../types/generated';
import { useT } from '../lib/I18nContext';
import { preloadPagesWhenIdle } from '../lib/lazyPage';
import { BootHold } from '../components/LoadingState';
import { useBackendHealth } from '../hooks/useBackendHealth';
import { useProjectDrift } from '../hooks/useProjectDrift';
import { unseenBasis } from '../lib/discussionUiUtils';
import { detectStaleStreams, abortStaleStreams } from '../lib/stream-watchdog';
import { useIsMobile } from '../hooks/useMediaQuery';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useWebSocket } from '../hooks/useWebSocket';
import { AGENT_LABELS, AGENT_MENTIONS, isUsable } from '../lib/constants';
import { fullAccessRequiredText } from '../lib/serverReason';
import { AgentSwitchPicker } from '../components/AgentSwitchPicker';
import { requiresFullAccessToRun } from '../lib/agentFullAccess';
import { hydrateTtsVoicesFromBackend } from '../lib/tts-models';
import { isLocalizedRefusal, localizedRefusal, projectLocationRefusal } from '../lib/userError';
import { isStrongDeclined } from '../lib/strongConfirm';
import { TourProvider } from '../components/tour/TourProvider';
import { UnsavedFormsBlocker } from '../components/UnsavedFormsBlocker';
import { KronnMark } from '../components/KronnMark';
import { FolderPicker } from '../components/setup/FolderPicker';
import { TourOverlay } from '../components/tour/TourOverlay';
import { TourHelpButton } from '../components/tour/TourHelpButton';
import { Button } from '../components/ui/Button';
import { fetchSttModelId } from '../lib/stt-models';
import { readActiveDiscussionId, writeActiveDiscussionId } from '../lib/dashboard-navigation';
import { pushNotice } from '../lib/notifications';
import { DEFAULT_PAGE, PAGE_PATHS, discussionPath, isLandingPath, pathToPage, settingsSectionOf, type DashboardPage } from '../lib/routes';
import type { CollectionLoadState } from '../components/CollectionShell';
import type { DashboardOutletContext, DiscussionPrefill } from '../lib/dashboardContext';
import { useKronnNavigate } from '../hooks/useKronnNavigate';
import { PRELOADED_ROUTES } from '../routes/lazyRoutes';
import { ActivityBell } from '../components/activity/ActivityBell';
import { openActivityLink } from '../lib/activity';
import {
  Folder, FolderOpen, Puzzle,
  Search, Zap, Settings,
  Loader2,
  MessageSquare, X,
  Rocket, Check, Workflow, FileText, ListTodo,
} from 'lucide-react';
import { safeSetItem } from '../lib/safeStorage';

interface DashboardProps {
  onReset: () => void;
}

/** Agents that can run audits/briefings (need filesystem access + CLI mode). Excludes Vibe (API-only). */
const canAudit = (a: { installed: boolean; runtime_available: boolean; enabled: boolean; agent_type: string }) => isUsable(a) && a.agent_type !== 'Vibe';

/** A nav counter shows at most "99+" so the pill stays small; the exact count is in its title. */
const navCount = (n: number) => (n > 99 ? '99+' : String(n));

/** KT-2385 — where a new project goes. A path too long for the line is cut in
 *  its middle: its end, from the separator before it, names the project's own folder. */
function NewProjectFolder({ sentence, folder }: { sentence: (path: string) => string; folder: string }) {
  const [before, after = ''] = sentence('{0}').split('{0}');
  const cut = Math.max(0, folder.lastIndexOf('/'), folder.lastIndexOf('\\'));
  return (
    <p className="dash-new-folder" data-testid="new-project-folder" title={folder}>
      <span className="dash-new-folder-text">{before}</span>
      <bdi className="dash-new-folder-path">
        <span className="dash-new-folder-head">{folder.slice(0, cut)}</span>
        <span className="dash-new-folder-tail">{folder.slice(cut)}</span>
      </bdi>
      {after && <span className="dash-new-folder-text">{after}</span>}
    </p>
  );
}

// Sort score for project readiness
const firstLoadState = (loaded: boolean, error: string | null): CollectionLoadState | undefined =>
  loaded ? undefined : error === null ? 'loading' : 'failed';

export function Dashboard({ onReset }: DashboardProps) {
  const { t, tp, locale } = useT();
  // The complete desktop nav is wider than a tablet viewport once every
  // collection route is enabled. Switch to its compact rendering before it
  // can widen the document and push a page sidebar outside the viewport.
  const isMobile = useIsMobile(1100);
  const { toast, ToastContainer } = useToast();
  // KT-1883 — under --kr-bp-md the toast stack sits just under this bar.
  const navRef = useRef<HTMLElement>(null);
  useAppBarHeight(navRef);
  // The address names the page: back, forward and reload all follow it.
  const { pathname } = useLocation();
  // Sticky: Projects opens its first project on its own, which replaces the landing address.
  const [landingReached, setLandingReached] = useState(() => isLandingPath(pathname));
  if (!landingReached && isLandingPath(pathname)) setLandingReached(true);
  const nav = useKronnNavigate();
  // KT-1923 — a tour step on Settings names the section it shows: the tour
  // opens its sub-page, without the section's anchor. The anchor would start
  // Settings' own arrival scroll and take the focus, racing the tour, which
  // scrolls its target into view itself and keeps the focus on its card.
  const openTourPage = useCallback((page: DashboardPage, settingsSection?: string) => {
    const subPage = settingsSectionOf(settingsSection)?.page;
    if (subPage) nav.toSettingsSubPage(subPage);
    else nav.toPage(page);
  }, [nav]);
  const page: DashboardPage = pathToPage(pathname) ?? DEFAULT_PAGE;
  const mainRef = useRef<HTMLElement>(null);
  const navigation: [DashboardPage, typeof Folder, string][] = [
    ['projects', Folder, t('nav.projects')],
    ['discussions', MessageSquare, t('nav.discussions')],
    ['planning', ListTodo, t('nav.planning')],
    ['workflows', Workflow, t('nav.workflows')],
    ['pages', FileText, t('nav.pages')],
    ['mcps', Puzzle, t('nav.mcps')],
    ['settings', Settings, t('nav.config')],
  ];
  const pageTitle = navigation.find(([id]) => id === page)?.[2];
  // Cross-page prefill for discussion creation (e.g. "validate audit" from Projects)
  const [discPrefill, setDiscPrefill] = useState<DiscussionPrefill | null>(null);
  // Unseen message tracking (persisted in localStorage, computed in Dashboard)
  const [lastSeenMsgCount, setLastSeenMsgCount] = useState<Record<string, number>>(() => {
    try { return JSON.parse(localStorage.getItem('kronn:lastSeenMsgCount') ?? '{}'); } catch { return {}; }
  });
  const [activeDiscussionId, setActiveDiscussionId] = useState<string | null>(readActiveDiscussionId);
  // 0.8.2 — Deep-link from the validation-discussion CTA: opens the
  // workflow wizard pre-loaded with a preset (e.g. `ticket-to-pr` for

  // ─── Drift detection state ──────────

  // ─── Lifted discussion streaming state (survives page changes) ──────────
  const [sendingMap, setSendingMap] = useState<Record<string, boolean>>({});
  // Batch children created but not yet running (throttled by the batch
  // semaphore). Distinct from sendingMap ("agent actually running") so the
  // sidebar shows "en file" vs "en cours" instead of N identical spinners.
  const [queuedMap, setQueuedMap] = useState<Record<string, boolean>>({});
  const [sendingStartMap, setSendingStartMap] = useState<Record<string, number>>({});
  const [streamingMap, setStreamingMap] = useState<Record<string, string>>({});
  // 2026-06-24 — server-side truth of which discs have an in-flight agent run
  // RIGHT NOW (incl. background/batch children). Polled, so it stays correct
  // after you navigate away. Only the stale-stream watchdog reads it now: the
  // header's view of what runs is the activity bell (KT-1658). A ref, so the
  // watchdog can read it without listing it as a dependency: doing so would
  // rebuild its 30 s interval on every 5 s poll, and the countdown would never
  // complete.
  const runningDiscIdsRef = useRef<string[]>([]);
  const abortControllers = useRef<Record<string, AbortController>>({});
  // ─── Stale-stream watchdog (TD-20260504) ──────────────────────────────────
  // Tracks the last time we observed activity on a streaming discussion
  // (initial start OR an incoming chunk). When a backend/Docker restart
  // kills the WS channel mid-stream, the spinner used to spin forever —
  // F5 was the only recovery. The watchdog clears the spinner after
  // STALE_MS without progress and refetches the persisted messages.
  const streamingLastTickRef = useRef<Record<string, number>>({});
  const noteStreamTick = useCallback((discId: string) => {
    streamingLastTickRef.current[discId] = Date.now();
  }, []);

  const cleanupStream = useCallback((discId: string) => {
    setSendingMap(prev => ({ ...prev, [discId]: false }));
    setSendingStartMap(prev => { const n = { ...prev }; delete n[discId]; return n; });
    setStreamingMap(prev => { const n = { ...prev }; delete n[discId]; return n; });
    delete streamingLastTickRef.current[discId];
    delete abortControllers.current[discId];
  }, []);

  const { data: projectList, initialLoading: projectsLoading, hasLoaded: projectsLoaded, error: projectsError, refetch, pollRefetch: pollProjects } = useApi(() => projectsApi.list(), []);

  const { data: registry } = useApi(() => mcpsApi.registry(), []);
  const { data: mcpOverviewData, hasLoaded: mcpOverviewLoaded, error: mcpOverviewError, refetch: refetchMcps } = useApi(() => mcpsApi.overview(), []);
  const { data: agentList, refetch: refetchAgents } = useApi(() => agentsApi.detect(), []);
  const { data: discussionList, hasLoaded: discussionsLoaded, error: discussionsError, refetch: refetchDiscussions } = useApi(() => discussionsApi.list(), []);
  const { data: configLanguage, refetch: refetchLanguage } = useApi(() => configApi.getLanguage(), []);
  const { data: agentAccess, refetch: refetchAgentAccess } = useApi(() => configApi.getAgentAccess(), []);
  const { data: workflowList, refetch: refetchWorkflows } = useApi(() => workflowsApi.list(), []);
  const { data: pagesCapability, refetch: refetchPagesCapability } = useApi(() => pagesApi.capability(), []);
  const { data: skillList, refetch: refetchSkills } = useApi(() => skillsApi.list(), []);

  useEffect(() => {
    const activated = () => refetchPagesCapability();
    window.addEventListener('kronn:pages-activated', activated);
    return () => window.removeEventListener('kronn:pages-activated', activated);
  }, [refetchPagesCapability]);

  useEffect(() => {
    writeActiveDiscussionId(activeDiscussionId);
  }, [activeDiscussionId]);

  // Validate a restored id against backend truth before handing it to the
  // Discussions page. A deleted/inaccessible discussion falls back to the
  // list and clears the checkpoint instead of opening a broken detail pane.
  useEffect(() => {
    if (!discussionList || !activeDiscussionId) return;
    if (!discussionList.some(discussion => discussion.id === activeDiscussionId)) {
      setActiveDiscussionId(null);
    }
  }, [activeDiscussionId, discussionList]);

  // The session checkpoint is filtered against the loaded list: it points at
  // wherever the previous visit left off, which may since have been deleted.
  // An address is NOT filtered — the list loads asynchronously and is
  // paginated, so filtering it would refuse to open a discussion that is
  // merely absent from the first page, or one created a second ago. The page
  // fetches the target by id anyway.
  const restorableDiscussionId = useMemo(() => {
    if (!activeDiscussionId || !discussionList) return null;
    return discussionList.some(discussion => discussion.id === activeDiscussionId)
      ? activeDiscussionId
      : null;
  }, [activeDiscussionId, discussionList]);

  // Hydrate user-preference caches from backend once at mount.
  // Tauri WebView2 can wipe localStorage across app updates, so the backend
  // is the durable source of truth for these settings. The calls are
  // best-effort — failure falls back silently to whatever localStorage holds.
  useEffect(() => {
    void fetchSttModelId();
    void hydrateTtsVoicesFromBackend();
  }, []);

  // Poll discussions for notifications — faster when on discussions page, slower otherwise
  useEffect(() => {
    const pollInterval = page === 'discussions' ? 15000 : 30000;
    const interval = setInterval(() => { refetchDiscussions(); }, pollInterval);
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') refetchDiscussions();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => { clearInterval(interval); document.removeEventListener('visibilitychange', onVisibilityChange); };
  }, [refetchDiscussions, page]);

  // ─── Stale-stream watchdog (TD-20260504) ──────────────────────────────
  // Every 30 s, scan `sendingMap` for in-flight streams that haven't
  // received a chunk in STALE_MS. Recover by clearing the spinner +
  // refetching the latest discussion state. Visible on laptop suspend
  // / Docker restart / network blip — without this, the spinner could
  // spin "forever" until a manual F5. Decision logic lives in the
  // pure helper `detectStaleStreams` (unit-tested separately).
  useEffect(() => {
    const interval = setInterval(() => {
      const stale = detectStaleStreams({
        sendingMap,
        lastTickMap: streamingLastTickRef.current,
        sendingStartMap,
        now: Date.now(),
        serverRunningIds: runningDiscIdsRef.current,
      });
      if (stale.length === 0) return;
      abortStaleStreams(stale, abortControllers.current, cleanupStream);
      toast(t('discussions.streamRecovered'), 'warning');
      refetchDiscussions();
    }, 30_000);
    return () => clearInterval(interval);
  }, [cleanupStream, refetchDiscussions, toast, t, sendingMap, sendingStartMap]);

  // ─── Running-agents poll (2026-06-24) ─────────────────────────────────
  // Server-side truth of in-flight runs, every 5 s, for the stale-stream
  // watchdog above. Deliberately kept out of `sendingMap`: feeding the poll
  // into it would trip the watchdog (background children have no local chunks
  // → falsely "stale"). It holds no state, so a poll re-renders nothing.
  useEffect(() => {
    let cancelled = false;
    const tick = async () => {
      try {
        const ids = await discussionsApi.getRunning();
        if (!cancelled) runningDiscIdsRef.current = ids;
      } catch { /* transient (backend blip) — keep last known */ }
    };
    void tick();
    const interval = setInterval(tick, 5000);
    return () => { cancelled = true; clearInterval(interval); };
  }, []);

  // A project registered outside this tab (API, agent, another browser) joins the list.
  usePollWhileVisible(pollProjects, page === 'projects' ? 10_000 : 30_000);

  // Poll workflows — fast when running, slow otherwise
  const runningWorkflows = useMemo(() =>
    (workflowList ?? []).filter(w => w.last_run?.status === 'Running' || w.last_run?.status === 'Pending').length,
    [workflowList],
  );

  // The badge counts what the bell lists (a sub-workflow shows through its parent).
  const runningRuns = runningWorkflowRuns(useSharedActivity(), runningWorkflows);

  useEffect(() => {
    const pollInterval = runningWorkflows > 0 ? 3000 : page === 'workflows' ? 10000 : 60000;
    const interval = setInterval(() => { refetchWorkflows(); }, pollInterval);
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') refetchWorkflows();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => { clearInterval(interval); document.removeEventListener('visibilitychange', onVisibilityChange); };
  }, [refetchWorkflows, page, runningWorkflows]);

  // 0.8.3 (#288) — fleet-wide active-audits state. Mirror of
  // `runningWorkflows` above: fast poll (3 s) when at least one
  // audit is live, slow poll (10 s on projets page, 60 s elsewhere)
  // when idle. Drives the Projets nav badge + the activity bell audits.
  const [activeAudits, setActiveAudits] = useState<AuditProgress[]>([]);
  const projects = useMemo(() => projectList ?? [], [projectList]);

  // Audit completion notification — page-independent. The audit may have
  // been launched from any page or from the MCP bridge; without this the
  // UI goes quiet at the end and "finished clean" is indistinguishable
  // from "finished, needs attention" (warned step → validation skipped).
  // Adds a second loopback socket while a child page holds its own —
  // accepted until WS is centralized behind a single provider.
  useWebSocket((msg) => {
    if (msg.type === 'pull_request_ci_changed') {
      pushNotice('pull-request-ci', {
        id: `${msg.discussion_id}:${msg.repository}#${msg.number}`,
        kind: 'pull_request_ci',
        args: [msg.ci, [`${msg.repository}#${msg.number}`, msg.reviews].filter(Boolean).join('\n')],
        link: discussionPath(msg.discussion_id),
        category: 'discussions',
        dismiss: () => {},
      });
      return;
    }
    if (msg.type !== 'audit_finished') return;
    const projName = projects.find(pr => pr.id === msg.project_id)?.name ?? msg.project_id.slice(0, 8);
    if (msg.status === 'complete') {
      toast(t('audit.finishedToast', projName), 'success');
    } else {
      // Stream-end interruptions have no warned step — show how many steps
      // succeeded instead of an unactionable '?'.
      const warned = msg.warned_steps.length > 0
        ? msg.warned_steps.join(', ')
        : `${msg.last_completed_step}/${msg.total_steps}`;
      // KT-931 — an interrupted run that still carries a validation
      // discussion had steps succeed: those are being validated, only the
      // failed ones are left to resume. Without one, validation was skipped.
      toast(
        tp(msg.discussion_id ? 'audit.finishedPartialToast' : 'audit.finishedWarnToast', msg.warned_steps.length, projName, warned),
        'warning',
      );
    }
    refetch();
    // The completed audit just created a validation discussion (and its
    // agent is already running) — without this the sidebar doesn't know
    // the disc exists and opening it from the card shows an empty thread.
    refetchDiscussions();
  }, () => {
    // The agent list is otherwise fetched only on dashboard mount or manual
    // refresh. A backend restart can detect a CLI installed while Kronn was
    // running (for example a freshly reinstalled Vibe), but the open Settings
    // page would keep rendering its stale "not installed" snapshot.
    refetchAgents();
  });
  useEffect(() => {
    let cancelled = false;
    const fetchAudits = async () => {
      try {
        const list = await projectsApi.auditStatusAll();
        if (!cancelled) setActiveAudits(list);
      } catch {
        if (!cancelled) setActiveAudits([]);
      }
    };
    fetchAudits();
    const auditPollInterval = activeAudits.length > 0
      ? 3000
      : page === 'projects' ? 10000 : 60000;
    const interval = setInterval(fetchAudits, auditPollInterval);
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') fetchAudits();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      cancelled = true;
      clearInterval(interval);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [page, activeAudits.length]);

  const { driftByProject, failedDrift, refetchDrift: handleRefetchDrift } = useProjectDrift(page === 'projects', projects);

  const mcpRegistry = registry ?? [];
  // KT-2257 — a failed refetch keeps the list, never a scan that may no longer hold: each plugin reads
  // "unavailable" until a fetch succeeds, also while a retry is in flight (its error reads null again).
  const [failedOverview, setFailedOverview] = useState<typeof mcpOverviewData>(null);
  if (mcpOverviewError && mcpOverviewData && failedOverview !== mcpOverviewData) setFailedOverview(mcpOverviewData);
  const scanStale = failedOverview !== null && failedOverview === mcpOverviewData;
  const mcpOverview = useMemo(() => {
    const kept = mcpOverviewData ?? { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    return scanStale ? { ...kept, security: [] } : kept;
  }, [scanStale, mcpOverviewData]);
  const agents = agentList ?? [];
  const allDiscussions = useMemo(() => discussionList ?? [], [discussionList]);
  const allSkills = skillList ?? [];

  // ─── Unseen count (computed here so it works across all pages) ─────────
  const markDiscussionSeen = useCallback((discId: string, msgCount: number) => {
    setLastSeenMsgCount(prev => {
      const next = { ...prev, [discId]: msgCount };
      safeSetItem('kronn:lastSeenMsgCount', JSON.stringify(next));
      return next;
    });
  }, []);

  /** 0.8.3 (#277) — bulk-seed the per-discussion "last seen" counter
   *  to the current `message_count` for EVERY discussion in
   *  `allDiscussions` (active, archived, batch children — all of
   *  them). Wipes accumulated unread backlogs that historical users
   *  rack up because:
   *    - Discussions that pre-date this feature have no entry in
   *      `lastSeenMsgCount` → entire `message_count` counts as unread.
   *    - Archived discs / batch children are rarely opened individually,
   *      so the per-disc seed on open never fires for them.
   *  One click resolves the count without changing per-disc semantics
   *  (re-opening a disc still updates its individual entry on the next
   *  `markDiscussionSeen` call). */
  const markAllDiscussionsSeen = useCallback(() => {
    setLastSeenMsgCount(prev => {
      const next = { ...prev };
      for (const d of allDiscussions) {
        // 0.8.7 — seed lastSeen with the SAME basis the badge uses so
        // "mark all read" reliably drops `totalUnseen` to 0. Before, the
        // seed used `message_count` (incl. System) while the badge math
        // was about to switch — keeping them aligned to the non-System
        // basis is the invariant.
        const total = unseenBasis(d);
        // Only bump UP — never lower an existing seed. Defensive against
        // an `allDiscussions` snapshot that lags behind the cache.
        if ((next[d.id] ?? 0) < total) next[d.id] = total;
      }
      safeSetItem('kronn:lastSeenMsgCount', JSON.stringify(next));
      return next;
    });
  }, [allDiscussions]);

  const totalUnseen = useMemo(() => allDiscussions.reduce((acc, disc) => {
    // An archived discussion is listed apart: its messages are not « to read » (KT-2335).
    if (disc.archived) return acc;
    // 0.8.7 — basis excludes System messages so tool-call breadcrumbs +
    // cached-summary lines don't inflate the top-level "to read" counter.
    const unseen = unseenBasis(disc) - (lastSeenMsgCount[disc.id] ?? 0);
    return acc + (unseen > 0 && disc.id !== activeDiscussionId ? unseen : 0);
  }, 0), [allDiscussions, lastSeenMsgCount, activeDiscussionId]);

  // O(N) group-by map — avoids O(N×M) inline filter per project in the render loop
  const discussionsByProject = useMemo(() => {
    const map: Record<string, typeof allDiscussions> = {};
    for (const d of allDiscussions) {
      if (d.project_id) {
        (map[d.project_id] ??= []).push(d);
      }
    }
    return map;
  }, [allDiscussions]);

  useEffect(() => {
    document.title = totalUnseen > 0 ? `(${totalUnseen}) Kronn` : 'Kronn';
  }, [totalUnseen]);


  // Bootstrap new project state
  const [showBootstrap, setShowBootstrap] = useState(false);
  const [bootstrapName, setBootstrapName] = useState('');
  const [bootstrapDesc, setBootstrapDesc] = useState('');
  const [bootstrapLoading, setBootstrapLoading] = useState(false);
  const [bootstrapMcpIds, setBootstrapMcpIds] = useState<string[]>([]);
  const [bootstrapFiles, setBootstrapFiles] = useState<File[]>([]);
  const [bootstrapRepoMcp, setBootstrapRepoMcp] = useState('');       // MCP config ID for repo creation
  const [bootstrapTrackerMcp, setBootstrapTrackerMcp] = useState(''); // MCP config ID for issue tracker
  const [bootstrapAgent, setBootstrapAgent] = useState<AgentType | ''>('');
  // Bootstrap++ runs gated architecture work, so it keeps its historical Reasoning default.
  const [bootstrapTier, setBootstrapTier] = useState<ModelTier>('reasoning');

  // When the bootstrap modal opens, pre-select the first available repo MCP
  // and tracker MCP so the user doesn't have to remember to pick them. They
  // can still opt out via the empty option in each dropdown.
  //
  // The one-shot ref guards against a regression where the user's explicit
  // choice of "no repo creation" (value="") was silently overridden: the
  // effect's deps included `bootstrapRepoMcp`, so picking the empty option
  // re-fired the effect, the `!bootstrapRepoMcp` check passed again, and
  // the dropdown snapped back to the first MCP. Now the auto-pick only
  // 0.8.7 — reset the discover-repos state whenever the "Add project" modal
  // closes. Without this, a previously-toggled `selectedSourceIds = [perso]`
  // would leak into the next open and the next Discover request would filter
  // server-side to just that source — the user would see "only my personal
  // GitHub" repos and think the multi-provider detection is broken. Same for
  // `repoSearch` (an old query would hide newly-fetched results).
  useEffect(() => {
    if (showBootstrap) return;
    setDiscoveredRepos([]);
    setDiscoverSources([]);
    setAvailableSources([]);
    setSelectedSourceIds([]);
    setDiscoverError('');
    setDiscoverSourceErrors([]);
    setRepoSearch('');
  }, [showBootstrap]);

  // fires once per modal-open, on the false→true transition of `showBootstrap`.
  const autoPickedBootstrapMcps = useRef(false);
  useEffect(() => {
    if (!showBootstrap) {
      autoPickedBootstrapMcps.current = false;
      return;
    }
    if (autoPickedBootstrapMcps.current) return;
    if (mcpOverview.configs.length === 0) return; // wait for configs to load
    autoPickedBootstrapMcps.current = true;
    const repoMcps = mcpOverview.configs.filter(c =>
      c.server_id === 'mcp-github' || c.server_id === 'mcp-gitlab'
    );
    const trackerMcps = mcpOverview.configs.filter(c =>
      c.server_id === 'mcp-github' || c.server_id === 'mcp-atlassian' || c.server_id === 'mcp-linear'
    );
    if (repoMcps.length > 0) setBootstrapRepoMcp(repoMcps[0].id);
    if (trackerMcps.length > 0) setBootstrapTrackerMcp(trackerMcps[0].id);
  }, [showBootstrap, mcpOverview.configs]);
  const [newProjectMode, setNewProjectMode] = useState<'bootstrap' | 'clone' | 'folder'>('bootstrap');
  // KT-2385 — the folder a created or cloned project goes in, read again as its name is typed.
  const [newProjectFolder, setNewProjectFolder] = useState<string | null>(null);
  const [folderPath, setFolderPath] = useState('');
  const [folderName, setFolderName] = useState('');
  const [folderLoading, setFolderLoading] = useState(false);
  const [pickingFolder, setPickingFolder] = useState(false);
  const [cloneUrl, setCloneUrl] = useState('');
  const [cloneName, setCloneName] = useState('');
  const [cloneLoading, setCloneLoading] = useState(false);
  useEffect(() => {
    if (!showBootstrap || newProjectMode === 'folder') return;
    const typed = newProjectMode === 'clone' ? { url: cloneUrl, name: cloneName } : { name: bootstrapName };
    let cancelled = false;
    // Typing reads the folder once the name settles; an empty form reads it at once.
    const timer = setTimeout(() => {
      Promise.resolve()
        .then(() => projectsApi.newFolder(typed))
        .then(folder => { if (!cancelled) setNewProjectFolder(folder ?? null); })
        .catch(() => { if (!cancelled) setNewProjectFolder(null); });
    }, typed.name?.trim() || typed.url?.trim() ? 250 : 0);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [showBootstrap, newProjectMode, bootstrapName, cloneUrl, cloneName]);
  const [discoveredRepos, setDiscoveredRepos] = useState<RemoteRepo[]>([]);
  const [discoverLoading, setDiscoverLoading] = useState(false);
  const [discoverSources, setDiscoverSources] = useState<string[]>([]);
  const [discoverError, setDiscoverError] = useState('');
  const [availableSources, setAvailableSources] = useState<RepoSource[]>([]);
  const [selectedSourceIds, setSelectedSourceIds] = useState<string[]>([]);
  const [discoverSourceErrors, setDiscoverSourceErrors] = useState<DiscoverSourceError[]>([]);
  const [repoSearch, setRepoSearch] = useState('');

  // Same order as the new-discussion picker, which defaults to its first available agent.
  const bootstrapAgents = useMemo(() => {
    const rank = (type: AgentType) => {
      const index = AGENT_MENTIONS.findIndex(mention => mention.type === type);
      return index < 0 ? AGENT_MENTIONS.length : index;
    };
    return (agentList ?? []).filter(canAudit).map(a => a.agent_type).sort((a, b) => rank(a) - rank(b));
  }, [agentList]);
  const selectedBootstrapAgent: AgentType | null = bootstrapAgent && bootstrapAgents.includes(bootstrapAgent)
    ? bootstrapAgent
    : bootstrapAgents[0] ?? null;
  const bootstrapNeedsFullAccess = selectedBootstrapAgent !== null
    && requiresFullAccessToRun(agentAccess, selectedBootstrapAgent);
  const bootstrapReady = selectedBootstrapAgent !== null && !bootstrapNeedsFullAccess;

  const handleBootstrap = useAsyncGuard(async () => {
    if (!bootstrapName.trim() || !bootstrapDesc.trim() || !bootstrapReady) return;
    const agent = selectedBootstrapAgent;
    if (!agent) return;
    setBootstrapLoading(true);
    try {
      // Build description with bootstrap++ instructions
      let desc = bootstrapDesc.trim();
      const instructions: string[] = [];
      const repoMcpLabel = bootstrapRepoMcp ? mcpOverview.configs.find(c => c.id === bootstrapRepoMcp)?.label : null;
      const trackerMcpLabel = bootstrapTrackerMcp ? mcpOverview.configs.find(c => c.id === bootstrapTrackerMcp)?.label : null;
      if (repoMcpLabel) instructions.push(`Create a Git repository for this project via "${repoMcpLabel}" MCP.`);
      if (trackerMcpLabel) instructions.push(`After architecture validation, generate a full project plan and create issues via "${trackerMcpLabel}" MCP.`);
      if (bootstrapFiles.length > 0) instructions.push(`${bootstrapFiles.length} document(s) uploaded as context — read them carefully before starting.`);
      if (instructions.length > 0) desc += '\n\n---\nBootstrap instructions:\n' + instructions.map(i => `- ${i}`).join('\n');

      // Include selected MCPs in the config
      const allMcpIds = [...bootstrapMcpIds];
      if (bootstrapRepoMcp && !allMcpIds.includes(bootstrapRepoMcp)) allMcpIds.push(bootstrapRepoMcp);
      if (bootstrapTrackerMcp && !allMcpIds.includes(bootstrapTrackerMcp)) allMcpIds.push(bootstrapTrackerMcp);

      const res = await projectsApi.bootstrap({ name: bootstrapName.trim(), description: desc, agent, tier: bootstrapTier, mcp_config_ids: allMcpIds, skill_ids: ['bootstrap-architect'] });
      // Upload context files to the bootstrap discussion
      for (const file of bootstrapFiles) {
        try {
          await discussionsApi.uploadContextFile(res.discussion_id, file);
        } catch (e) {
          if (isLocalizedRefusal(e)) toast(file.name + ' — ' + localizedRefusal(e, t, tp, locale), 'error');
          else console.warn('Failed to upload context file:', e);
        }
      }
      setShowBootstrap(false);
      setBootstrapName('');
      setBootstrapDesc('');
      setBootstrapMcpIds([]);
      setBootstrapFiles([]);
      setBootstrapRepoMcp('');
      setBootstrapTrackerMcp('');
      await refetch();
      // Navigate to discussions with auto-run on the bootstrap discussion
      nav.toDiscussion(res.discussion_id, { autoRun: true });
      toast(t('projects.bootstrap.created', bootstrapName.trim()), 'success');
    } catch (e) {
      // A declined code created nothing: the form stays as it was (KT-2342).
      if (!isStrongDeclined(e)) toast(localizedRefusal(e, t, tp, locale), 'error');
    } finally {
      setBootstrapLoading(false);
    }
  });

  const handleClone = useAsyncGuard(async () => {
    if (!cloneUrl.trim()) return;
    setCloneLoading(true);
    try {
      // A clone is a git clone and a scan: it needs no agent (KT-2335).
      await projectsApi.clone({ url: cloneUrl.trim(), name: cloneName.trim() || null });
      setShowBootstrap(false);
      setCloneUrl('');
      setCloneName('');
      await refetch();
      toast(t('projects.clone.success'), 'success');
    } catch (e) {
      toast(projectLocationRefusal(e, t), 'error');
    } finally {
      setCloneLoading(false);
    }
  });

  const handleAddFolder = useAsyncGuard(async () => {
    if (!folderPath.trim()) return;
    setFolderLoading(true);
    try {
      const name = folderName.trim();
      const project = await projectsApi.addFolder({ path: folderPath.trim(), ...(name ? { name } : {}) });
      toast(t('projects.folder.success'), 'success');
      if (project.mcp_sync_report?.status === 'MissingBridge') {
        toast(`${t('mcp.missingBridge.title')}. ${t('mcp.missingBridge.hint')}`, 'warning');
      }
      setShowBootstrap(false);
      setFolderPath('');
      setFolderName('');
      refetch();
    } catch (err) {
      toast(projectLocationRefusal(err, t), 'error');
    } finally {
      setFolderLoading(false);
    }
  });

  const handleDiscoverRepos = async (sourceIds?: string[]) => {
    setDiscoverLoading(true);
    setDiscoverError('');
    try {
      const res = await projectsApi.discoverRepos({ source_ids: sourceIds ?? selectedSourceIds });
      setDiscoveredRepos(res.repos);
      setDiscoverSources(res.sources);
      setAvailableSources(res.available_sources);
      setDiscoverSourceErrors(res.errors ?? []);
      // On first call, auto-select all sources
      if (selectedSourceIds.length === 0 && res.available_sources.length > 0) {
        setSelectedSourceIds(res.available_sources.map(s => s.id));
      }
    } catch (e) {
      setDiscoverError(isLocalizedRefusal(e) ? localizedRefusal(e, t) : String(e));
    } finally {
      setDiscoverLoading(false);
    }
  };

  const toggleSource = (id: string) => {
    const next = selectedSourceIds.includes(id)
      ? selectedSourceIds.filter(x => x !== id)
      : [...selectedSourceIds, id];
    setSelectedSourceIds(next);
    if (next.length > 0) {
      handleDiscoverRepos(next);
    } else {
      // All chips unchecked — clear the list so the user doesn't see stale
      // repos hanging on while no source is selected (perceived as "the
      // filter is broken because the list doesn't react to my clicks").
      setDiscoveredRepos([]);
      setDiscoverSources([]);
    }
  };

  const handleCloneDiscovered = useAsyncGuard(async (repo: RemoteRepo) => {
    setCloneLoading(true);
    try {
      await projectsApi.clone({ url: repo.clone_url, name: repo.name });
      // Mark as cloned in local state
      setDiscoveredRepos(prev => prev.map(r => r.full_name === repo.full_name ? { ...r, already_cloned: true } : r));
      await refetch();
      toast(t('projects.clone.success'), 'success');
    } catch (e) {
      toast(projectLocationRefusal(e, t), 'error');
    } finally {
      setCloneLoading(false);
    }
  });

  // The start-up screen stays until the first projects and discussions are
  // in (or failed, so the page can say so); then every tab is fetched in the
  // background so switching never waits on a chunk.
  // An error settles a load only once the backend is known to answer: while
  // it restarts, failed loads retry on their own and the screen stays up.
  const backendHealth = useBackendHealth();
  const settled = (loaded: boolean, error: string | null) =>
    loaded || (error !== null && backendHealth === 'up');
  const firstDataSettled = settled(projectsLoaded, projectsError) && settled(discussionsLoaded, discussionsError);
  useEffect(() => preloadPagesWhenIdle(PRELOADED_ROUTES), []);

  // The shell owns `sendingMap`; the Workflows page only lives on its route.
  const markBatchSending = useCallback((discussionIds: string[]) => {
    setSendingMap(prev => {
      const next = { ...prev };
      for (const id of discussionIds) next[id] = true;
      return next;
    });
    setSendingStartMap(prev => {
      const next = { ...prev };
      const now = Date.now();
      for (const id of discussionIds) next[id] = now;
      return next;
    });
  }, []);
  // Only Bootstrap runs an agent: with none usable, the modal opens on the local folder (KT-2335).
  const openAddProject = () => {
    if (bootstrapAgents.length === 0) setNewProjectMode('folder');
    setShowBootstrap(true);
  };

  const outletContext: DashboardOutletContext = {
    projects,
    projectsLoading,
    projectsLoaded,
    projectsLoadState: firstLoadState(projectsLoaded, projectsError),
    discussionsLoadState: firstLoadState(discussionsLoaded, discussionsError),
    mcpOverviewLoadState: firstLoadState(mcpOverviewLoaded, mcpOverviewError),
    agents,
    allDiscussions,
    discussionsByProject,
    allSkills,
    workflowList: workflowList ?? [],
    activeAudits,
    driftByProject,
    failedDrift,
    configLanguage: configLanguage ?? null,
    agentAccess: agentAccess ?? null,
    mcpOverview,
    mcpOverviewLoaded: mcpOverviewData !== null,
    mcpRegistry,
    pagesCapability: pagesCapability ?? null,
    refetchProjects: refetch,
    refetchDiscussions,
    refetchSkills,
    refetchAgents,
    refetchAgentAccess,
    refetchLanguage,
    refetchMcps,
    refetchDrift: handleRefetchDrift,
    toast,
    onReset,
    openAddProject,
    markBatchSending,
    sendingMap,
    setSendingMap,
    queuedMap,
    setQueuedMap,
    sendingStartMap,
    setSendingStartMap,
    streamingMap,
    setStreamingMap,
    noteStreamTick,
    abortControllers,
    cleanupStream,
    lastSeenMsgCount,
    markDiscussionSeen,
    markAllDiscussionsSeen,
    discPrefill,
    setDiscPrefill,
    restorableDiscussionId,
    setActiveDiscussionId,
  };

  return (
    <div className="dash-app">
      <a
        className="dash-skip"
        href="#dashboard-content"
        onClick={event => {
          event.preventDefault();
          mainRef.current?.focus();
        }}
      >
        {t('nav.skipToContent')}
      </a>
      <UnsavedFormsBlocker />
      <BootHold active={!firstDataSettled} phase={backendHealth === 'down' ? 'slow' : 'opening'} />
      <ToastContainer />
      <TourProvider setPage={openTourPage} landingReached={landingReached}>
      {/* Nav */}
      <nav className="dash-nav" ref={navRef}>
        <div className="dash-nav-brand" data-mobile={isMobile}>
          <KronnMark size={20} className="dash-nav-mark" />
          {!isMobile && <span className="dash-nav-title">Kronn</span>}
          {isMobile && <span className="dash-nav-title-mobile">K</span>}
          {runningWorkflows > 0 && (
            <span
              className="dash-nav-live"
              title={tp('workflows.runningTooltip', runningWorkflows)}
              aria-label={tp('workflows.runningTooltip', runningWorkflows)}
            >
              <span className="dash-nav-live-dot" />
              {!isMobile && 'LIVE'}
            </span>
          )}
        </div>
        <div className="dash-nav-tabs" data-mobile={isMobile}>
        {navigation.map(([id, Icon, label]) => {
          if (id === 'pages' && !pagesCapability?.activated) return null;
          // A link to the page's address: a plain click stays in the app,
          // Ctrl/Cmd/Shift-click, a middle click or the context menu open
          // the page in a new tab or window, as the browser does for links.
          const btn = (
            <a
              key={id}
              href={PAGE_PATHS[id]}
              className="dash-nav-btn"
              data-active={page === id}
              data-mobile={isMobile}
              data-tour-id={`nav-${id}`}
              // a11y: `aria-current="page"` is the canonical
              // marker for "this nav item points at the current
              // page" and lets screen readers announce the
              // active tab. Pairs with the `data-active` styling
              // hook for sighted users.
              aria-current={page === id ? 'page' : undefined}
              aria-label={isMobile ? label : undefined}
              onClick={event => {
                if (!isPlainLeftClick(event)) return;
                event.preventDefault();
                // The tab of the page already open does nothing: the page
                // and its address stay as they are.
                if (page !== id) nav.toPage(id);
              }}
              title={label}
            >
              <Icon size={isMobile ? 16 : 14} />
              {!isMobile && <>{' '}{label}</>}
              {id === 'discussions' && totalUnseen > 0 && (
                /* Tooltip + aria-label pin the meaning so the badge isn't
                 * misread as the discussion count (Alicia's audit on
                 * 2026-05-09 noted "badge says 42 but sidebar 'Général'
                 * says 78 — counts disagree"; they're different metrics:
                 * unread messages vs total discs). */
                <span
                  className="dash-nav-badge"
                  title={tp('disc.unseenMessagesTooltip', totalUnseen)}
                  aria-label={tp('disc.unseenMessagesTooltip', totalUnseen)}
                >
                  {navCount(totalUnseen)}
                </span>
              )}
              {id === 'workflows' && runningRuns > 0 && (
                <span
                  className="dash-nav-badge"
                  title={tp('workflows.runningTooltip', runningRuns)}
                  aria-label={tp('workflows.runningTooltip', runningRuns)}
                >
                  {navCount(runningRuns)}
                </span>
              )}
              {id === 'projects' && activeAudits.length > 0 && (
                <span
                  className="dash-nav-badge"
                  title={tp('audit.runningTooltip', activeAudits.length)}
                  aria-label={tp('audit.runningTooltip', activeAudits.length)}
                >
                  {navCount(activeAudits.length)}
                </span>
              )}
            </a>
          );
          return btn;
        })}
        </div>
        <div className="dash-nav-spacer" data-mobile={isMobile} />
        <div className="dash-nav-activity-group" data-mobile={isMobile}>
          {/* KT-1658 — the one permanent entry to everything running in Kronn:
              it replaces the per-kind spinners, their popovers and the
              "N en cours" text. KT-1684 — it sits at the right, next to the
              help button, and also carries the outage and server errors. */}
          <ActivityBell
            onOpenLink={link => openActivityLink(nav, link)}
            locationKey={pathname}
            onActionSettled={() => {
              // The nav badges read the workflow list and the audit tracker.
              refetchWorkflows();
              projectsApi.auditStatusAll().then(setActiveAudits, () => { /* next poll */ });
              refetch();
            }}
          />
        </div>
        <TourHelpButton />
      </nav>

      {/* Bootstrap modal */}
      {showBootstrap && (
        <div className="dash-modal-overlay" onClick={() => !bootstrapLoading && !cloneLoading && setShowBootstrap(false)}>
          <div
            className="dash-modal"
            data-mobile={isMobile}
            onClick={e => e.stopPropagation()}
            role="dialog"
            aria-modal="true"
            aria-labelledby="bootstrap-modal-title"
            onKeyDown={e => {
              if (e.key !== 'Escape' || bootstrapLoading || cloneLoading) return;
              // Handled: the phone project list would also close on it.
              e.preventDefault();
              setShowBootstrap(false);
            }}
          >
            <div className="dash-modal-header">
              <h3 id="bootstrap-modal-title" className="dash-modal-title">{t('projects.bootstrap')}</h3>
              <button onClick={() => setShowBootstrap(false)} className="dash-modal-close" aria-label={t('common.close')}>
                <X size={16} />
              </button>
            </div>
            <div className="dash-tab-bar">
              <button
                onClick={() => setNewProjectMode('bootstrap')}
                className="dash-tab"
                data-active={newProjectMode === 'bootstrap'}
                data-tour-id="tab-bootstrap"
              >
                <Rocket size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                {t('projects.bootstrapTab')}
              </button>
              <button
                onClick={() => setNewProjectMode('clone')}
                className="dash-tab"
                data-active={newProjectMode === 'clone'}
                data-tour-id="tab-clone"
              >
                <Folder size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                {t('projects.clone')}
              </button>
              <button
                onClick={() => setNewProjectMode('folder')}
                className="dash-tab"
                data-active={newProjectMode === 'folder'}
                data-tour-id="tab-folder"
              >
                <FolderOpen size={14} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                {t('projects.addFolder')}
              </button>
            </div>
            {newProjectMode === 'bootstrap' && (
              <div onKeyDown={e => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && bootstrapName.trim() && bootstrapDesc.trim() && bootstrapReady && !bootstrapLoading) handleBootstrap(); }}>
                <label className="dash-field">
                  <span className="dash-field-label">{t('projects.bootstrap.name')}</span>
                  <input
                    value={bootstrapName} onChange={e => setBootstrapName(e.target.value)}
                    className="dash-field-input"
                    placeholder="my-awesome-project"
                    autoFocus
                  />
                </label>
                {newProjectFolder && (
                  <NewProjectFolder sentence={path => t('projects.bootstrap.folder', path)} folder={newProjectFolder} />
                )}
                <label className="dash-field" style={{ marginBottom: 16 }}>
                  <span className="dash-field-label">{t('projects.bootstrap.desc')}</span>
                  <textarea
                    value={bootstrapDesc} onChange={e => setBootstrapDesc(e.target.value)}
                    rows={5}
                    className="dash-field-textarea"
                    placeholder={t('projects.bootstrap.descPlaceholder')}
                  />
                </label>

                <div className="dash-field dash-agent-field">
                  <span className="dash-field-label">{t('projects.bootstrap.agent')}</span>
                  {selectedBootstrapAgent ? (
                    <div className="dash-agent-picker" data-testid="bootstrap-agent-picker">
                      <AgentSwitchPicker
                        currentAgent={selectedBootstrapAgent}
                        currentTier={bootstrapTier}
                        availableAgents={bootstrapAgents}
                        modelTiers={agentAccess?.model_tiers}
                        defaultModelLabel={t('disc.defaultAgentModel')}
                        tierLabels={{
                          economy: t('disc.tier.economy'),
                          default: t('disc.tier.default'),
                          reasoning: t('disc.tier.reasoning'),
                        }}
                        title={t('disc.agentAndMode')}
                        ariaLabel={t('disc.agentAndMode')}
                        needsFullAccess={agent => requiresFullAccessToRun(agentAccess, agent)}
                        disabled={bootstrapLoading}
                        onSelectionChange={async (agent, tier) => {
                          setBootstrapAgent(agent);
                          setBootstrapTier(tier);
                        }}
                      />
                    </div>
                  ) : (
                    <p className="dash-field-warn" role="alert" data-testid="bootstrap-no-agent">
                      {t('projects.bootstrap.noAgent')}
                    </p>
                  )}
                  {bootstrapNeedsFullAccess && (
                    <p className="dash-field-warn" role="alert" data-testid="bootstrap-full-access-required">
                      {fullAccessRequiredText(t, AGENT_LABELS[selectedBootstrapAgent] ?? selectedBootstrapAgent)}
                    </p>
                  )}
                </div>

                {/* MCP selector (collapsible) */}
                {mcpOverview.configs.length > 0 && (
                  <div className="dash-mcp-selector">
                    <div className="dash-mcp-label">
                      <Puzzle size={12} className="text-muted" />
                      <span className="text-base text-secondary">{t('projects.bootstrap.mcps')}</span>
                      {bootstrapMcpIds.length > 0 && (
                        <span className="dash-mcp-count">({bootstrapMcpIds.length})</span>
                      )}
                    </div>
                    <div className="flex-wrap gap-2" style={{ display: 'flex' }}>
                      {mcpOverview.configs.map(cfg => {
                        const selected = bootstrapMcpIds.includes(cfg.id);
                        return (
                          <button
                            key={cfg.id}
                            type="button"
                            onClick={() => setBootstrapMcpIds(prev =>
                              selected ? prev.filter(id => id !== cfg.id) : [...prev, cfg.id]
                            )}
                            className="dash-mcp-chip"
                            data-selected={selected}
                          >
                            {selected && <Check size={9} />}
                            {cfg.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}

                {/* Document upload */}
                <div className="dash-file-upload" style={{ marginBottom: 16 }}>
                  <span className="dash-field-label">{t('projects.bootstrap.docs')}</span>
                  <div
                    className="dash-drop-zone"
                    onDragOver={e => { e.preventDefault(); e.currentTarget.dataset['dragover'] = 'true'; }}
                    onDragLeave={e => { e.currentTarget.dataset['dragover'] = 'false'; }}
                    onDrop={e => {
                      e.preventDefault();
                      e.currentTarget.dataset['dragover'] = 'false';
                      const files = Array.from(e.dataTransfer.files);
                      setBootstrapFiles(prev => [...prev, ...files]);
                    }}
                    onClick={() => {
                      const input = document.createElement('input');
                      input.type = 'file';
                      input.multiple = true;
                      input.accept = '.md,.txt,.pdf,.json,.yaml,.yml,.toml,.csv,.docx,.pptx';
                      input.onchange = () => {
                        const files = input.files;
                        if (files) setBootstrapFiles(prev => [...prev, ...Array.from(files)]);
                      };
                      input.click();
                    }}
                  >
                    <FileText size={16} className="text-muted" />
                    <span className="text-sm text-muted">{t('projects.bootstrap.docsHint')}</span>
                  </div>
                  {bootstrapFiles.length > 0 && (
                    <div className="dash-file-list">
                      {bootstrapFiles.map((f, i) => (
                        <div key={i} className="dash-file-chip">
                          <FileText size={10} />
                          <span>{f.name}</span>
                          <button type="button" onClick={() => setBootstrapFiles(prev => prev.filter((_, j) => j !== i))} className="dash-file-remove" aria-label={t('contextPicker.remove', f.name)}>&times;</button>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                {/* Bootstrap++ options (MCP-aware) */}
                {(() => {
                  const gitMcps = mcpOverview.configs.filter(c =>
                    c.server_id === 'mcp-github' || c.server_id === 'mcp-gitlab'
                  );
                  const trackerMcps = mcpOverview.configs.filter(c =>
                    c.server_id === 'mcp-github' || c.server_id === 'mcp-atlassian' || c.server_id === 'mcp-linear'
                  );
                  if (!gitMcps.length && !trackerMcps.length) return null;
                  return (
                    <div className="dash-bootstrap-options" style={{ marginBottom: 16 }}>
                      <span className="dash-field-label">{t('projects.bootstrap.options')}</span>
                      {gitMcps.length > 0 && (
                        <div className="dash-bootstrap-option">
                          <select
                            aria-label={t('projects.bootstrap.createRepoVia')}
                            className="dash-field-input"
                            value={bootstrapRepoMcp}
                            onChange={e => setBootstrapRepoMcp(e.target.value)}
                            style={{ flex: 1 }}
                          >
                            <option value="">{t('projects.bootstrap.noCreateRepo')}</option>
                            {gitMcps.map(c => (
                              <option key={c.id} value={c.id}>{t('projects.bootstrap.createRepoVia')} {c.label}</option>
                            ))}
                          </select>
                        </div>
                      )}
                      {trackerMcps.length > 0 && (
                        <div className="dash-bootstrap-option">
                          <select
                            aria-label={t('projects.bootstrap.generatePlanVia')}
                            className="dash-field-input"
                            value={bootstrapTrackerMcp}
                            onChange={e => setBootstrapTrackerMcp(e.target.value)}
                            style={{ flex: 1 }}
                          >
                            <option value="">{t('projects.bootstrap.noGeneratePlan')}</option>
                            {trackerMcps.map(c => (
                              <option key={c.id} value={c.id}>{t('projects.bootstrap.generatePlanVia')} {c.label}</option>
                            ))}
                          </select>
                        </div>
                      )}
                    </div>
                  );
                })()}

                <Button
                  variant="primary"
                  size="lg"
                  onClick={handleBootstrap}
                  disabled={bootstrapLoading || !bootstrapReady || !bootstrapName.trim() || !bootstrapDesc.trim()}
                  className="dash-submit-btn"
                  icon={bootstrapLoading ? <Loader2 size={16} className="spin" /> : <Zap size={16} />}
                >
                  {bootstrapLoading ? t('projects.bootstrap.creating') : t('projects.bootstrap.start')}
                </Button>
              </div>
            )}
            {newProjectMode === 'clone' && (
              <div onKeyDown={e => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && cloneUrl.trim() && !cloneLoading) handleClone(); }}>
                <label className="dash-field">
                  <span className="dash-field-label">{t('projects.clone.url')}</span>
                  <input
                    value={cloneUrl} onChange={e => setCloneUrl(e.target.value)}
                    className="dash-field-input"
                    placeholder={t('projects.clone.urlPlaceholder')}
                    autoFocus
                  />
                </label>
                <label className="dash-field" style={{ marginBottom: 16 }}>
                  <span className="dash-field-label">{t('projects.clone.name')}</span>
                  <input
                    value={cloneName} onChange={e => setCloneName(e.target.value)}
                    className="dash-field-input"
                    placeholder="my-project"
                  />
                </label>
                {newProjectFolder && (
                  <NewProjectFolder sentence={path => t('projects.clone.folder', path)} folder={newProjectFolder} />
                )}
                <div className="flex-row gap-4 mb-8">
                  <Button
                    variant="primary"
                    size="lg"
                    onClick={handleClone}
                    disabled={cloneLoading || !cloneUrl.trim()}
                    className="dash-submit-btn flex-1"
                    icon={cloneLoading ? <Loader2 size={16} className="spin" /> : <Folder size={16} />}
                  >
                    {cloneLoading ? t('projects.clone.cloning') : t('projects.clone.start')}
                  </Button>
                  <button
                    onClick={() => handleDiscoverRepos()}
                    disabled={discoverLoading}
                    className="dash-discover-btn"
                  >
                    {discoverLoading ? <Loader2 size={14} style={{ animation: 'spin 1s linear infinite' }} /> : <Search size={14} />}
                    {discoverLoading ? t('projects.clone.discovering') : t('projects.clone.discover')}
                  </button>
                </div>

                {availableSources.length > 1 && (
                  <div className="mb-6">
                    <div className="dash-source-label">{t('projects.clone.selectSources')}</div>
                    <div className="flex-wrap gap-3" style={{ display: 'flex' }}>
                      {availableSources.map(src => (
                        <button
                          key={src.id}
                          onClick={() => toggleSource(src.id)}
                          className="dash-source-chip"
                          data-active={selectedSourceIds.includes(src.id)}
                        >
                          {src.provider === 'github' ? '🐙' : '🦊'} {src.label}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {discoverError && (
                  <div className="dash-discover-error">
                    {discoverError}
                  </div>
                )}

                {/* 0.8.7 — per-source failures (e.g. GitLab token expired,
                    GitHub scopes missing). Surfaced so the user knows WHY
                    a configured source returned 0 repos instead of guessing
                    the integration is broken. */}
                {discoverSourceErrors.length > 0 && (
                  <div className="dash-discover-source-errors" data-testid="discover-source-errors">
                    {discoverSourceErrors.map(err => (
                      <div key={err.source_id} className="dash-discover-source-error" data-provider={err.provider}>
                        <span className="dash-discover-source-error-label">
                          {err.provider === 'github' ? '🐙' : '🦊'} {err.source_label}
                        </span>
                        <span className="dash-discover-source-error-msg">{err.message}</span>
                      </div>
                    ))}
                  </div>
                )}

                {discoverSources.length > 0 && (
                  <div className="dash-discover-summary">
                    {tp('projects.clone.discovered', discoveredRepos.length, discoverSources.join(', '))}
                  </div>
                )}

                {discoveredRepos.length > 0 && (
                  <div>
                    {discoveredRepos.length > 10 && (
                      <div className="mb-4">
                        <input
                          type="text"
                          value={repoSearch}
                          onChange={e => setRepoSearch(e.target.value)}
                          aria-label={t('projects.clone.searchRepos')}
                          placeholder={t('projects.clone.searchRepos')}
                          className="dash-repo-search"
                        />
                      </div>
                    )}
                  <div className="dash-repo-list">
                    {discoveredRepos
                      .filter(repo => {
                        if (!repoSearch.trim()) return true;
                        const q = repoSearch.toLowerCase();
                        return repo.full_name.toLowerCase().includes(q)
                          || (repo.description ?? '').toLowerCase().includes(q)
                          || (repo.language ?? '').toLowerCase().includes(q);
                      })
                      .map(repo => (
                      <div
                        key={repo.full_name}
                        className="dash-repo-item"
                        style={{ opacity: repo.already_cloned ? 0.5 : 1 }}
                      >
                        <div className="flex-1 min-w-0">
                          <div className="dash-repo-name">
                            {repo.full_name}
                            {repo.language && (
                              <span className="dash-repo-lang">{repo.language}</span>
                            )}
                            {repo.stargazers_count > 0 && (
                              <span className="dash-repo-stars">&#9733; {repo.stargazers_count}</span>
                            )}
                          </div>
                          {repo.description && (
                            <div className="dash-repo-desc">
                              {repo.description}
                            </div>
                          )}
                        </div>
                        {repo.already_cloned ? (
                          <span className="dash-repo-cloned">
                            {t('projects.clone.alreadyCloned')}
                          </span>
                        ) : (
                          <button
                            onClick={() => handleCloneDiscovered(repo)}
                            disabled={cloneLoading}
                            className="dash-repo-clone-btn"
                          >
                            {t('projects.clone.start')}
                          </button>
                        )}
                      </div>
                    ))}
                  </div>
                  </div>
                )}
              </div>
            )}
            {newProjectMode === 'folder' && (
              // A form: Enter in either field adds the folder (KT-2335).
              <form
                data-testid="add-folder-form"
                onSubmit={e => { e.preventDefault(); void handleAddFolder(); }}
              >
                <p className="text-sm text-muted mb-4">{t('projects.folder.hint')}</p>
                <div className="dash-field">
                  <label className="dash-field-label" htmlFor="add-folder-path">{t('projects.folder.path')}</label>
                  <div className="dash-field-row">
                    <input
                      id="add-folder-path"
                      value={folderPath} onChange={e => setFolderPath(e.target.value)}
                      className="dash-field-input"
                      placeholder="/home/user/my-docs"
                      autoFocus
                      data-testid="add-folder-path"
                    />
                    <Button
                      size="lg"
                      onClick={() => setPickingFolder(true)}
                      icon={<FolderOpen size={14} />}
                      data-testid="add-folder-browse"
                    >
                      {t('setup.browse')}
                    </Button>
                  </div>
                </div>
                <label className="dash-field" style={{ marginBottom: 16 }}>
                  <span className="dash-field-label">{t('projects.folder.name')}</span>
                  <input
                    value={folderName} onChange={e => setFolderName(e.target.value)}
                    className="dash-field-input"
                    placeholder={t('projects.folder.namePlaceholder')}
                  />
                </label>
                <Button
                  type="submit"
                  variant="primary"
                  size="lg"
                  disabled={folderLoading || !folderPath.trim()}
                  className="dash-submit-btn"
                  icon={folderLoading ? <Loader2 size={16} className="spin" /> : <FolderOpen size={16} />}
                  data-testid="add-folder-submit"
                >
                  {folderLoading ? '...' : t('projects.folder.add')}
                </Button>
              </form>
            )}
          </div>
        </div>
      )}
      {/* Beside the modal, not in it: its Escape closes the picker alone. */}
      {showBootstrap && pickingFolder && (
        <FolderPicker
          single
          selected={folderPath.trim() ? [folderPath.trim()] : []}
          onConfirm={paths => {
            if (paths[0]) setFolderPath(paths[0]);
            setPickingFolder(false);
          }}
          onClose={() => setPickingFolder(false)}
        />
      )}

      {/* Content */}
      <main id="dashboard-content" className="dash-main" tabIndex={-1} ref={mainRef}>
        {page !== 'settings' && <h1 className="dash-sr-only dash-fallback-title">{pageTitle}</h1>}
        <Outlet context={outletContext} />
      </main>
      <TourOverlay />
      </TourProvider>
    </div>
  );
}
