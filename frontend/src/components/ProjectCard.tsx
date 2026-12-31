import '../pages/Dashboard.css';
import { useState, useCallback, useEffect, useMemo, useRef } from 'react';
import { planning, projects as projectsApi, externalApi, type ExternalApiConnectionView } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { isLocalizedRefusal, localizedRefusal, projectLocationRefusal, refusalWithFallback, userError } from '../lib/userError';
import { isUnverifiedAgentsRefusal } from '../lib/auditRefusal';
import { useIsMobile } from '../hooks/useMediaQuery';
import { isValidationDisc, isBriefingDisc, isBootstrapDisc, isTrackerMcp } from '../lib/constants';
import { canRunAudit } from '../lib/agentCapabilities';
import { effectiveLaunchChoice, runLaunchChoice, type ConnectionsStatus } from '../lib/auditLaunchChoice';
import { AiDocViewer } from './AiDocViewer';
import { unseenBasis } from '../lib/discussionUiUtils';
import { onActivationKey } from '../lib/keyboardActivation';
import AuditRecapPanel, { AuditRunHistory } from './AuditRecapPanel';
import { DetailSidePanel } from './detailPanels';
import { useDetailPanel } from './useDetailPanel';
import { AuditTimeline, OVERRIDE_REQUIRED_PREFIX } from './AuditTimeline';
import { TemplateMergeOfferSlot } from './TemplateMergePanel';
import { PlaceholderDocsBadge, TemplateReinstall } from './TemplateReinstall';
import { TemplateUpdateBadge, TemplateUpdateNotice } from './TemplateUpdateNotice';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useTemplateMergeOffer } from '../hooks/useTemplateMergeOffer';
import type { AuditKind } from '../types/AuditKind';
import { ProjectLinkedRepos } from './ProjectLinkedRepos';
import { SourcesBadge } from './SourcesBadge';
import { RevalidateAudit } from './RevalidateAudit';
import { DocReconfirm } from './DocReconfirm';
import { TdTasksButton } from './TdTasksButton';
import { TechDebtBlock, TechDebtTimelineEntry } from './TechDebtBlock';
import {
  saveAuditCheckpoint, loadAuditCheckpoint, clearAuditCheckpoint,
  type AuditCheckpointKind,
} from '../lib/audit-resume';
import type { Project, AgentDetection, AgentType, ModelTier, ModelTiersConfig, DriftCheckResponse, Discussion, Skill, McpConfigDisplay, WorkflowSummary, AuditEvidenceResponse, ContextAuditResponse, AuditRecentActivity, AuditRun, AuditTimelineValidation, AuditTokenBreakdown, BriefingDefaults, RevalidationPlan } from '../types/generated';
import {
  ChevronRight, ChevronDown, Cpu, Workflow,
  Plus, Trash2, Zap,
  Loader2,
  MessageSquare, AlertTriangle,
  FileCode, ShieldCheck, BookOpen, Rocket, Check, RefreshCw, Puzzle,
  FolderInput, Plug, X, FileText, DownloadCloud,
  Code2, GitBranch, Package, ListTodo,
  CircleHelp, History, RotateCcw, Info,
  Container,
  Images,
} from 'lucide-react';
import { CopyIdPill } from './CopyIdPill';
import { Button } from './ui/Button';
import { CopyButton } from './ui/CopyButton';
import { DetailHeader } from './ui/DetailHeader';
import { Dialog } from './ui/Dialog';
import { StatusBadge } from './ui/StatusBadge';
import { Tabs } from './ui/Tabs';
import { ProjectInstructionsPanel } from './ProjectInstructionsPanel';
import type { StatusTone } from './ui/statusTones';
import { ProjectCodePanel } from './ProjectCodePanel';
import { ProjectGitPanel } from './ProjectGitPanel';
import { ProjectTasksPanel } from './ProjectTasksPanel';
import { ContextHelp } from './ContextHelp';
import { ProjectDockerPanel } from './ProjectDockerPanel';
import { AssetLibrary } from './assets/AssetLibrary';
import { ProjectGitBlock } from './project/ProjectGitBlock';
import { ProjectDependenciesBlock } from './project/ProjectDependenciesBlock';
import { ProjectGithubRow } from './project/ProjectGithubRow';
import { invalidateCachedResource, projectGitCacheKey } from '../hooks/useCachedResource';
import { ProjectAgentFilesSetting } from './ProjectAgentFilesSetting';
import { ProjectValidationsAccessSetting } from './ProjectValidationsAccessSetting';
import { ProjectCommitPolicySetting } from './ProjectCommitPolicySetting';
import { ProjectLaneWarmSetting } from './ProjectLaneWarmSetting';
import { ProjectUserConfigSetting } from './ProjectUserConfigSetting';
import { ProjectLaneSeedsSetting } from './ProjectLaneSeedsSetting';
import { ProjectDocsLocationSetting } from './ProjectDocsLocationSetting';
import { ProjectRepositoryResourcesPanel } from './ProjectRepositoryResourcesPanel';
import { rememberProjectRepositoryResourcesTab } from '../lib/projectRepositoryResourcesTab';
import { DocStateSummary } from './DocStateSummary';
import { docStateNeedsAttention, type DocStateCounts, type DocStateGap } from './docState';
import { PAGE_PATHS, PROJECT_VIEWS, discussionPath, pluginsPath, projectPath, type ProjectLocation, type ProjectView } from '../lib/routes';
import { newTabClickProps } from '../lib/newTabNavigation';
import { isStrongDeclined } from '../lib/strongConfirm';

type ProjectDetailView = ProjectView;

/** What a full-audit launch is asked to do beyond resuming the run. */
interface FullAuditOptions {
  retrySteps?: number[];
  redoSteps?: number[];
  fresh?: boolean;
  /** KT-1324 — the human confirmed no agent of a previous run is still running. */
  acceptUnverifiedAgents?: boolean;
}

const PROJECT_DETAIL_VIEWS = PROJECT_VIEWS;
/** KT-1899 — the tabs whose own main action is the screen's one solid button. */
const TABS_WITH_OWN_PRIMARY: ReadonlySet<ProjectDetailView> = new Set(['discussions', 'tasks', 'audit', 'docker', 'assets']);
const PROJECT_DETAIL_VIEW_STORAGE_KEY = 'kronn:projectDetailView';

function readProjectDetailView(): ProjectDetailView {
  try {
    const saved = localStorage.getItem(PROJECT_DETAIL_VIEW_STORAGE_KEY);
    if (saved === 'automationArtifacts') return 'resources';
    return PROJECT_DETAIL_VIEWS.includes(saved as ProjectDetailView)
      ? saved as ProjectDetailView
      : 'overview';
  } catch {
    return 'overview';
  }
}

/** Format a millisecond duration as `Xs` under 60s, `MmSSs` past 60s. */
function formatElapsedShort(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return s >= 60 ? `${Math.floor(s / 60)}m${String(s % 60).padStart(2, '0')}s` : `${s}s`;
}

/** The header's audit states as StatusBadge tones. */
const HEADER_STATUS_TONES: Record<string, StatusTone> = {
  running: 'info', warning: 'warning', success: 'success', info: 'info', muted: 'neutral',
};

export interface ProjectCardProps {
  project: Project;
  /** Every project, where a file of this one can be copied. */
  projects?: Project[];
  dockerRunning?: boolean;
  onDockerRunningChange?: (projectId: string, running: boolean) => void;
  detailMode?: boolean;
  isOpen: boolean;
  onToggleOpen: () => void;
  discussions: Discussion[];
  driftStatus: DriftCheckResponse | undefined;
  /** The last drift request of this project failed. */
  driftFailed?: boolean;
  /** The Dashboard fleet poll sees a live audit for this project (possibly
   *  launched outside this card — MCP bridge, CLI). Triggers poll adoption. */
  externalAuditLive?: boolean;
  agents: AgentDetection[];
  allSkills: Skill[];
  mcpConfigs: McpConfigDisplay[];
  workflows: WorkflowSummary[];
  configLanguage: string | null;
  modelTiers?: ModelTiersConfig | null;
  toast: (msg: string, type: 'success' | 'error' | 'warning' | 'info') => void;
  onNavigate: (page: string) => void;
  onSetDiscPrefill: (prefill: { projectId: string; title: string; prompt: string; locked?: boolean }) => void;
  /** Opens the discussion and runs its agent: lands on the Discussions page. */
  onAutoRunDiscussion: (discId: string) => void;
  /** Opens the discussion: lands on the Discussions page. */
  onOpenDiscussion: (discId: string) => void;
  onRefetch: () => void;
  onRefetchDiscussions: () => void;
  onRefetchSkills: () => void;
  onRefetchDrift: (projectId: string) => void;
  /** What the address names inside this project: a view, and the code file or
   * docs folder it shows. Absent, the card keeps its own view. */
  location?: ProjectLocation | null;
  /** Reports the view the reader picks and the code file they open, so the
   * address follows. */
  onLocationChange?: (location: ProjectLocation, options?: { replace?: boolean }) => void;
}

export function ProjectCard({
  externalAuditLive = false,
  detailMode = false,
  project: proj,
  projects: allProjects = [],
  dockerRunning = false,
  onDockerRunningChange,
  isOpen,
  onToggleOpen,
  discussions: projDiscussions,
  driftStatus,
  driftFailed = false,
  agents,
  mcpConfigs,
  workflows,
  modelTiers,
  toast,
  onNavigate,
  onSetDiscPrefill,
  onAutoRunDiscussion,
  onOpenDiscussion,
  onRefetch,
  onRefetchDiscussions,
  onRefetchDrift,
  location = null,
  onLocationChange,
}: ProjectCardProps) {
  const { t, locale, tp } = useT();
  const isMobile = useIsMobile();
  // The address owns the view when it names one (`/projects/<id>/<view>`);
  // a bare project address opens on the view the reader used last.
  const [ownDetailView, setOwnDetailView] = useState<ProjectDetailView>(readProjectDetailView);
  // KT-1924 — AI & automation: what applies to the project, or its repository's
  // sync. Until the reader picks one, it opens where something needs handling
  // (see `resourcesView` below).
  // The pick holds for the project it was made on; on another project the tab
  // opens again where something needs handling.
  const [chosenResources, setChosenResources] = useState<{ projectId: string; view: 'applying' | 'repository' } | null>(null);
  const chooseResourcesView = (view: 'applying' | 'repository') => setChosenResources({ projectId: proj.id, view });
  const chosenResourcesView = chosenResources?.projectId === proj.id ? chosenResources.view : null;
  const detailView = location?.view ?? ownDetailView;
  // The code file and line to open: named by the address when it names a
  // view, else the one this card was asked to open.
  const [ownCodeFile, setOwnCodeFile] = useState<{ path: string; line: number | null } | null>(null);
  const codeFile = location?.view
    ? (location.view === 'code' && location.file ? { path: location.file, line: location.line ?? null } : null)
    : ownCodeFile;
  const codeInitialPath = codeFile?.path ?? null;
  const codeInitialLine = codeFile?.line ?? null;
  const [verifyDocsOpen, setVerifyDocsOpen] = useState(false);
  const [reconfirmOpen, setReconfirmOpen] = useState(false);
  const [docProvenanceCount, setDocProvenanceCount] = useState<number | null>(null);
  const [docProvenanceFailed, setDocProvenanceFailed] = useState(false);
  const [headerRevalidationPlan, setHeaderRevalidationPlan] = useState<RevalidationPlan | null>(null);
  const [headerRevalidationPlanFailed, setHeaderRevalidationPlanFailed] = useState(false);
  const [docStateReload, setDocStateReload] = useState(0);
  const [headerTimeline, setHeaderTimeline] = useState<{
    latest: AuditRun | null;
    latestCompleted: AuditRun | null;
    validation: AuditTimelineValidation | null;
  } | null>(null);
  const [headerTimelineFailed, setHeaderTimelineFailed] = useState(false);
  const [briefingDefaultsState, setBriefingDefaultsState] = useState<BriefingDefaults | null>(null);
  const [briefingDefaultsFailed, setBriefingDefaultsFailed] = useState(false);
  const [expandedTab, setExpandedTab] = useState<string | undefined>(undefined);
  const selectDetailView = useCallback((view: ProjectDetailView) => {
    setOwnDetailView(view);
    try {
      localStorage.setItem(PROJECT_DETAIL_VIEW_STORAGE_KEY, view);
    } catch {
      // localStorage may be unavailable in private/restricted browser modes.
    }
    onLocationChange?.({ view });
  }, [onLocationChange]);
  const openCodeFile = useCallback((path: string, line: number | null = null) => {
    setOwnCodeFile({ path, line });
    setOwnDetailView('code');
    try {
      localStorage.setItem(PROJECT_DETAIL_VIEW_STORAGE_KEY, 'code');
    } catch {
      // localStorage may be unavailable in private/restricted browser modes.
    }
    onLocationChange?.({ view: 'code', file: path, line });
  }, [onLocationChange]);
  // The reader opened another file in the code view: the address points to it,
  // without the line of the link that brought them here. The default file
  // the view opened on its own is named in place, and only by an address of
  // the code view: a bare project address stays as it is.
  const addressedView = location?.view ?? null;
  const followCodeFile = useCallback((path: string, options?: { replace?: boolean }) => {
    if (options?.replace) {
      if (addressedView === 'code') onLocationChange?.({ view: 'code', file: path, line: null }, { replace: true });
      return;
    }
    setOwnCodeFile({ path, line: null });
    onLocationChange?.({ view: 'code', file: path, line: null });
  }, [addressedView, onLocationChange]);
  const reportDockerRunning = useCallback(
    (running: boolean) => onDockerRunningChange?.(proj.id, running),
    [onDockerRunningChange, proj.id],
  );
  const [gitRevision, setGitRevision] = useState(0);
  const [projectTaskCount, setProjectTaskCount] = useState<number | null>(null);
  const [resourcesAttention, setResourcesAttention] = useState<{ projectId: string; count: number } | null>(null);
  const reportResourcesAttention = useCallback(
    (count: number) => setResourcesAttention({ projectId: proj.id, count }),
    [proj.id],
  );
  const resourcesAttentionCount = resourcesAttention?.projectId === proj.id ? resourcesAttention.count : 0;
  // The tab's badge counts what « Dans le dépôt » holds: a badged tab opens on it.
  const resourcesView = chosenResourcesView ?? (resourcesAttentionCount > 0 ? 'repository' : 'applying');
  const [visibleDiscussionCount, setVisibleDiscussionCount] = useState(10);
  const [discussionLoadAmount, setDiscussionLoadAmount] = useState<'10' | '50' | 'all'>('10');
  const [auditEvidence, setAuditEvidence] = useState<AuditEvidenceResponse | null>(null);
  const [contextAudit, setContextAudit] = useState<ContextAuditResponse | null>(null);
  const [contextAuditLoading, setContextAuditLoading] = useState(false);
  const [contextAuditError, setContextAuditError] = useState<{ cause: unknown } | null>(null);
  const [contextAuditDetailsOpen, setContextAuditDetailsOpen] = useState(false);
  const [contextAuditWhyOpen, setContextAuditWhyOpen] = useState(false);
  const [attestingDocumentation, setAttestingDocumentation] = useState(false);
  const [acceptingContextBaseline, setAcceptingContextBaseline] = useState(false);
  const attestationGuardRef = useRef(false);
  const recentProjectDiscussions = useMemo(
    () => [...projDiscussions].sort(
      (left, right) => Date.parse(right.updated_at) - Date.parse(left.updated_at),
    ),
    [projDiscussions],
  );

  useEffect(() => {
    if (!detailMode || !isOpen) return;
    let alive = true;
    planning.list({ projectId: proj.id, limit: 1, withCounts: false })
      .then(response => {
        if (alive) setProjectTaskCount(response.total);
      })
      .catch(() => {
        if (alive) setProjectTaskCount(null);
      });
    return () => { alive = false; };
  }, [detailMode, isOpen, proj.id]);

  const refreshContextAudit = useCallback(async () => {
    if (contextAuditLoading || proj.path_exists === false) return;
    setContextAuditLoading(true);
    setContextAuditError(null);
    try {
      const [evidence, audit] = await Promise.all([
        projectsApi.auditEvidence(proj.id),
        projectsApi.contextAudit(proj.id),
      ]);
      setAuditEvidence(evidence);
      setContextAudit(audit);
    } catch (cause) {
      setContextAuditError({ cause });
    } finally {
      setContextAuditLoading(false);
    }
  }, [contextAuditLoading, proj.id, proj.path_exists]);

  useEffect(() => {
    if (!detailMode || !isOpen || detailView !== 'overview' || proj.path_exists === false) return;
    let alive = true;
    void Promise.all([
      projectsApi.auditEvidence(proj.id),
      projectsApi.contextAudit(proj.id),
    ]).then(([evidence, audit]) => {
      if (!alive) return;
      setAuditEvidence(evidence);
      setContextAudit(audit);
      setContextAuditError(null);
    }).catch(cause => {
      if (alive) setContextAuditError({ cause });
    });
    return () => { alive = false; };
  }, [detailMode, detailView, isOpen, proj.id, proj.path_exists]);

  const attestExistingDocumentation = useCallback(async () => {
    if (attestationGuardRef.current) return;
    if (!window.confirm(t('projects.contextAudit.attestConfirm'))) return;
    attestationGuardRef.current = true;
    setAttestingDocumentation(true);
    try {
      setAuditEvidence(await projectsApi.attestDocumentation(proj.id));
      onRefetch();
      toast(t('projects.contextAudit.attested'), 'success');
    } catch (error) {
      toast(refusalWithFallback(error, t, t('projects.contextAudit.attestFailed')), 'error');
    } finally {
      attestationGuardRef.current = false;
      setAttestingDocumentation(false);
    }
  }, [onRefetch, proj.id, t, toast]);

  const [restoringAuditState, setRestoringAuditState] = useState(false);
  const restoreGuardRef = useRef(false);
  const restoreAuditStateFromHistory = useCallback(async () => {
    const found = auditEvidence?.state_in_history;
    if (!found || restoreGuardRef.current) return;
    if (!window.confirm(t('projects.contextAudit.history.restoreConfirm', found.path, found.commit.slice(0, 10)))) return;
    restoreGuardRef.current = true;
    setRestoringAuditState(true);
    try {
      setAuditEvidence(await projectsApi.restoreAuditState(proj.id, found.commit));
      onRefetch();
      toast(t('projects.contextAudit.history.restored'), 'success');
    } catch (error) {
      toast(refusalWithFallback(error, t, t('projects.contextAudit.history.restoreFailed')), 'error');
    } finally {
      restoreGuardRef.current = false;
      setRestoringAuditState(false);
    }
  }, [auditEvidence, onRefetch, proj.id, t, toast]);

  const acceptCurrentContextBaseline = useCallback(async () => {
    if (acceptingContextBaseline) return;
    setAcceptingContextBaseline(true);
    try {
      setContextAudit(await projectsApi.acceptContextBaseline(proj.id));
      toast(t('projects.contextAudit.baselineAccepted'), 'success');
    } catch (error) {
      toast(refusalWithFallback(error, t, t('projects.contextAudit.baselineFailed')), 'error');
    } finally {
      setAcceptingContextBaseline(false);
    }
  }, [acceptingContextBaseline, proj.id, t, toast]);

  // ── Collapsible sections ──
  // 0.8.4 (#323 / F3) — on `Validated` and `Audited`, `aiContext` is
  // the action zone (relaunch the complete audit, validate). The
  // pre-fix default sent the user to `discussions` which forced 2
  // clicks to reach the launcher (and was discovered confusing in
  // the Marc persona Playwright pass). Bootstrapped keeps
  // `discussions` because the briefing disc is the natural focus
  // before audit; NoTemplate / TemplateInstalled also use `aiContext`
  // since that's where the briefing form CTA lives.
  const defaultSection = (auditStatus: string) =>
    auditStatus === 'Bootstrapped' ? 'discussions' : 'aiContext';
  const isSectionOpen = (section: string) => {
    if (expandedTab === undefined) return section === defaultSection(proj.audit_status);
    return expandedTab === section;
  };
  const toggleSection = (section: string) => {
    setExpandedTab(prev => (prev === section ? '' : section));
  };
  // When the user clicks the TD badge on the header, we deep-link the
  // docs viewer to expand the `docs/tech-debt/` folder and preselect the
  // first item inside it. The state is consumed by the `AiDocViewer`
  // `initialExpandFolder` prop; we clear it after one render via a
  // useEffect-less pattern (the prop only matters at mount time of the
  // viewer because of the dep on `projectId, initialExpandFolder` in
  // the load effect — see AiDocViewer L37).
  const [ownDocDeepLink, setDocDeepLink] = useState<string | undefined>(undefined);
  // A docs folder named by the address (`/projects/<id>/docs?folder=…`) wins.
  const docDeepLink = (location?.view === 'docs' ? location.folder : null) ?? ownDocDeepLink;

  // 0.8.7 — anti-hallu section status. Lazily fetched at mount + after every
  // explicit inject so the badge reflects current state. `null` = not yet
  // loaded (no badge displayed), `{present: false}` = legacy project that
  // needs migration → CTA shown, `{present: true}` = section is canonical.
  const [antiHalluStatus, setAntiHalluStatus] = useState<{
    present: boolean;
    audit_date?: string | null;
    file_exists: boolean;
  } | null>(null);
  const [antiHalluBusy, setAntiHalluBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    projectsApi
      .antiHalluStatus(proj.id)
      .then(s => {
        if (alive) setAntiHalluStatus(s);
      })
      .catch(() => { /* no badge until it is read */ });
    return () => {
      alive = false;
    };
  }, [proj.id]);

  const handleInjectAntiHallu = useCallback(async () => {
    if (antiHalluBusy) return;
    setAntiHalluBusy(true);
    try {
      await projectsApi.injectAntiHallu(proj.id);
      // Refetch status to reflect the new state.
      const s = await projectsApi.antiHalluStatus(proj.id);
      setAntiHalluStatus(s);
    } catch (error) {
      toast(refusalWithFallback(error, t, userError(error)), 'error');
    } finally {
      setAntiHalluBusy(false);
    }
  }, [proj.id, antiHalluBusy, t, toast]);

  // ── Audit state ──
  const [auditActive, setAuditActive] = useState(false);
  // Who runs the live audit, from the server: whichever client launched it.
  const [auditAuditor, setAuditAuditor] = useState<{ agent: AgentType; tier: ModelTier; connectionId: string | null; model: string | null } | null>(null);
  // 0.8.4 (#298) — bump on every audit completion so the recap panel
  // refetches the latest run + per-step metrics without manual reload.
  const [auditCompletedTick, setAuditCompletedTick] = useState(0);
  const [auditStep, setAuditStep] = useState(0);
  const [auditTotalSteps, setAuditTotalSteps] = useState(0);
  const [auditCurrentFile, setAuditCurrentFile] = useState('');
  // 0.8.2 TD #233 — wall-clock elapsed for the live audit. The server-side
  // `AuditProgress` carries `started_at`; we just hold it in state and
  // drive a per-second re-render via `auditTick` so the displayed value
  // updates without re-polling the network. Cleared when the audit ends.
  const [auditStartedAt, setAuditStartedAt] = useState<number | null>(null);
  const [auditNow, setAuditNow] = useState(() => Date.now());
  // 0.8.3 TD #274 — per-step + cumulative token counters surfaced live.
  // Backend's enriched `step_done` SSE event carries:
  //   - tokens: max(input+output) for the step just finished (Claude
  //     reports cumulative per-call, so `.max()` over the stream is
  //     the correct aggregation, NOT a sum).
  //   - total_tokens: running sum across all completed steps.
  // Both are `null` until the first `step_done` lands; the UI hides
  // the chips until then so we don't show misleading "0 tk" on a
  // fresh audit that hasn't burned anything yet.
  const [auditLastStepTokens, setAuditLastStepTokens] = useState<number | null>(null);
  const [auditTotalTokens, setAuditTotalTokens] = useState<number | null>(null);
  // 0.8.3 (#281) — currently-active tool the agent is calling (Read,
  // Glob, mcp__..., …). Surfaced as a chip so the user knows what
  // the agent is busy with during the step. Cleared on step_done.
  const [auditCurrentTool, setAuditCurrentTool] = useState<string | null>(null);
  // 0.8.4 (#319 / B3) — running count of tool calls in the current
  // step. Surfaced after the tool name (`🔧 Write (14)`) so the user
  // sees forward motion even when the agent goes through a long
  // tool-only phase without `Usage` events to refresh tokens.
  const [auditToolCallCount, setAuditToolCallCount] = useState<number | null>(null);
  // The running step's latest actions, for the timeline's details panel.
  const [auditRecent, setAuditRecent] = useState<AuditRecentActivity | null>(null);
  const [auditStepBreakdown, setAuditStepBreakdown] = useState<AuditTokenBreakdown | null>(null);
  const [auditAbortController, setAuditAbortController] = useState<AbortController | null>(null);
  // KT-1134 — a cancel the backend has not acknowledged: the run may still go on.
  const [cancelPending, setCancelPending] = useState(false);
  // KT-1169 — the last launch that stopped on an error, and how to replay it.
  const [auditLaunchError, setAuditLaunchError] = useState<{ message: string; retry: () => void; confirmUnverified?: () => void } | null>(null);
  // A "Reprendre" replays the launch with the state of the moment it is clicked.
  const handleFullAuditRef = useRef<(options?: FullAuditOptions) => Promise<void>>(async () => {});
  const startPartialAuditRef = useRef<(steps: number[], acceptUnverifiedAgents?: boolean) => Promise<void>>(async () => {});
  // Re-arms the status poll: an external launch, or a cancel left pending.
  const [externalAdoptTick, setExternalAdoptTick] = useState(0);
  const [auditAgentChoice, setAuditAgentChoice] = useState<AgentType | undefined>(undefined);
  const [auditTierChoice, setAuditTierChoice] = useState<ModelTier>('reasoning');
  // KT-1320 — set once the human picks in the panel: until then a retry or a
  // resume runs on the agent, tier and connection of the run it continues.
  const [auditPickTouched, setAuditPickTouched] = useState(false);
  // KT-980 — the named external API connection picked for an HTTP agent.
  const [auditConnectionId, setAuditConnectionId] = useState<string | null>(null);
  // The exact model picked instead of the tier's.
  const [auditModelChoice, setAuditModelChoice] = useState<string | null>(null);
  // The named connections the picker lists (the panel loads the same list).
  // Loading and failed are told apart from an empty list: a run's connection is
  // only known to be deleted once the list loaded without it.
  const [auditConnections, setAuditConnections] = useState<ExternalApiConnectionView[]>([]);
  const [auditConnectionsStatus, setAuditConnectionsStatus] = useState<ConnectionsStatus>('loading');
  useEffect(() => {
    let alive = true;
    externalApi.list()
      .then(list => {
        if (!alive) return;
        setAuditConnections(list ?? []);
        setAuditConnectionsStatus('ready');
      })
      .catch(() => { if (alive) setAuditConnectionsStatus('error'); });
    return () => { alive = false; };
  }, []);
  /// Companion ref for `auditActive` — keeps `handleFullAudit` and
  /// `startPartialAudit` race-free against a double-click that fires
  /// before React re-renders.
  const auditActiveRef = useRef(false);
  // KT-1207 — « Vérifié, inchangé » on the stale sections, one request at a time.
  const driftAckRef = useRef(false);
  const [driftAcking, setDriftAcking] = useState(false);
  /// Handle to the polling interval so we can clear it on unmount / done.
  const auditPollRef = useRef<ReturnType<typeof setInterval> | null>(null);
  /// `true` once the mount-time resume effect has run — avoids racing a
  /// fresh handleFullAudit() that also calls saveAuditCheckpoint.
  const resumeSettledRef = useRef(false);

  // ── Delete state ──
  const [deleteConfirmId, setDeleteConfirmId] = useState<string | null>(null);
  const [deleteConfirmInput, setDeleteConfirmInput] = useState('');
  // KT-1900 — « Details » opens the side panel: the project's state, then its past audits.
  const sidePanel = useDetailPanel('project', 'properties', 'project-details-toggle');

  // ── Docs migration (legacy ai/ → docs/) state ──
  // Defaults to symlink ON because most projects have CLI tooling, scripts,
  // CI configs that still reference `ai/`. The opt-out checkbox is one
  // click away for users who want a hard cut.
  const [migrating, setMigrating] = useState(false);
  const [migrationCreateSymlink, setMigrationCreateSymlink] = useState(true);
  const [migrationError, setMigrationError] = useState<string | null>(null);
  /** Set after a successful migration — keeps the banner visible briefly
   *  with a green confirmation row so the operator gets unmistakable
   *  feedback before the refetch removes the banner entirely. */
  const [migrationSuccess, setMigrationSuccess] = useState<{ filesMoved: number } | null>(null);

  // Remap state — shown when the project directory no longer resolves on disk
  // (typically after a cross-OS DB import where absolute paths don't translate).
  const [remapValue, setRemapValue] = useState('');
  const [remapping, setRemapping] = useState(false);
  const [remapError, setRemapError] = useState<string | null>(null);
  // useRef guard alongside the disabled state: React's state update is async, so
  // two fast clicks would otherwise both read `remapping === false` and fire
  // twice. See feedback_race_guards.
  const remapGuard = useRef(false);
  // Clone-and-remap state — alternative to manual remap when the project has a
  // known repo_url: re-clone it locally (via linked Git credentials) and
  // re-point the project at the clone in one click.
  const [cloning, setCloning] = useState(false);
  const cloneGuard = useRef(false);

  // 0.8.3 (#311) — resumable audit detection. Polled at mount + after
  // each audit completion/error so the "Lancer l'audit" button can
  // flip to the dynamic resume CTA when an Interrupted run is on file
  // for this project. `null` = no resumable run; otherwise the row.
  const [resumableAudit, setResumableAudit] = useState<{ id: string; kind: AuditKind; last_completed_step: number; steps_to_redo?: number[]; started_at: string; agent_type?: string; tier?: string; connection_id?: string; from_repository?: boolean } | null>(null);
  // Unknown is not "nothing to resume": launching waits until it is known (KT-1169).
  const [resumableUnknown, setResumableUnknown] = useState(false);
  const [resumableReload, setResumableReload] = useState(0);
  useEffect(() => {
    let cancelled = false;
    projectsApi.auditResumable(proj.id).then(row => {
      if (cancelled) return;
      setResumableAudit(row);
      setResumableUnknown(false);
    }).catch(() => { if (!cancelled) setResumableUnknown(true); });
    return () => { cancelled = true; };
  }, [proj.id, proj.audit_status, auditActive, auditCompletedTick, resumableReload]);
  // KT-1320 — a pick belongs to the run it was made for: another project, or
  // another run to continue, starts again from that run's own footing.
  useEffect(() => { setAuditPickTouched(false); }, [proj.id, resumableAudit?.id]);

  // KT-1181 — a documented repo never merged gets the template v2 merge before its audit.
  const templateMerge = useTemplateMergeOffer(
    proj.id,
    proj.audit_status,
    !auditActive && (detailMode ? detailView === 'audit' : isSectionOpen('aiContext')),
  );
  const gateTemplateLaunch = templateMerge.gateLaunch;

  // Keep the latest terminal result visible on an opened project card. The
  // live tracker owns the in-progress state; history owns the durable result
  // once the tracker clears (including Failed and Interrupted runs).
  const [latestAuditOutcome, setLatestAuditOutcome] = useState<{ id: string; status: string } | null>(null);
  const [selectedAuditRunId, setSelectedAuditRunId] = useState<string | null>(null);
  useEffect(() => {
    if (!detailMode && !isOpen) return;
    // Some narrow consumers (including older test doubles) expose only the
    // audit APIs they need. Treat an absent history reader as no recap rather
    // than throwing from this effect and taking the whole dashboard down.
    if (typeof projectsApi.auditHistory !== 'function') return;
    let cancelled = false;
    projectsApi.auditHistory(proj.id).then(rows => {
      if (cancelled) return;
      const latestTerminal = (rows ?? []).find(row => row.status !== 'Running');
      setLatestAuditOutcome(latestTerminal
        ? { id: latestTerminal.id, status: latestTerminal.status }
        : null);
    }).catch(() => {
      if (!cancelled) setLatestAuditOutcome(null);
    });
    return () => { cancelled = true; };
  }, [proj.id, isOpen, detailMode, auditCompletedTick]);

  useEffect(() => {
    let live = true;
    setHeaderTimeline(null);
    setHeaderTimelineFailed(false);
    projectsApi.auditTimeline(proj.id).then(data => {
      if (!live) return;
      setHeaderTimeline({
        latest: data.runs[0] ?? null,
        latestCompleted: data.runs.find(run => run.status === 'Completed') ?? null,
        validation: data.latest_validation ?? null,
      });
    }).catch(() => {
      if (!live) return;
      setHeaderTimeline(null);
      setHeaderTimelineFailed(true);
    });
    return () => { live = false; };
  }, [proj.id, proj.audit_status, auditActive, auditCompletedTick]);

  useEffect(() => {
    if (proj.audit_status !== 'Audited' && proj.audit_status !== 'Validated') {
      setHeaderRevalidationPlan(null);
      setHeaderRevalidationPlanFailed(false);
      return;
    }
    let live = true;
    setHeaderRevalidationPlan(null);
    setHeaderRevalidationPlanFailed(false);
    projectsApi.revalidationPlan(proj.id).then(plan => {
      if (live) setHeaderRevalidationPlan(plan);
    }).catch(() => {
      if (!live) return;
      setHeaderRevalidationPlan(null);
      setHeaderRevalidationPlanFailed(true);
    });
    return () => { live = false; };
  }, [proj.id, proj.audit_status, auditActive, auditCompletedTick, docStateReload]);

  useEffect(() => {
    let live = true;
    setDocProvenanceCount(null);
    setDocProvenanceFailed(false);
    projectsApi.docProvenance(proj.id).then(report => {
      if (live) setDocProvenanceCount(report.to_reconfirm);
    }).catch(() => {
      if (!live) return;
      setDocProvenanceCount(null);
      setDocProvenanceFailed(true);
    });
    return () => { live = false; };
  }, [proj.id, auditActive, auditCompletedTick, docStateReload]);

  useEffect(() => {
    if (proj.audit_status !== 'TemplateInstalled') {
      setBriefingDefaultsState(null);
      setBriefingDefaultsFailed(false);
      return;
    }
    let live = true;
    setBriefingDefaultsState(null);
    setBriefingDefaultsFailed(false);
    projectsApi.briefingDefaults(proj.id).then(value => {
      if (live) setBriefingDefaultsState(value);
    }).catch(() => {
      if (!live) return;
      setBriefingDefaultsState(null);
      setBriefingDefaultsFailed(true);
    });
    return () => { live = false; };
  }, [proj.id, proj.audit_status]);

  const auditAgents = useMemo(() => agents.filter(canRunAudit), [agents]);
  // A named connection is its own target: its agent need not be a detection.
  const pickedAuditAgent = auditAgentChoice
    && (auditConnectionId !== null || auditAgents.some(a => a.agent_type === auditAgentChoice))
    ? auditAgentChoice
    : (auditAgents[0]?.agent_type ?? 'ClaudeCode');
  // KT-1320 — what a launch runs on is what the panel shows: the run being
  // retried or resumed, unless the human picked something else.
  // The run's agent and tier are kept whatever the connections or the detections
  // say; only its named connection follows the list (see `runLaunchChoice`).
  const runChoice = useMemo(
    () => runLaunchChoice(resumableAudit, { status: auditConnectionsStatus, list: auditConnections }),
    [resumableAudit, auditConnectionsStatus, auditConnections],
  );
  const {
    choice: launchChoice, fromRun: launchFromRun, connectionGone: launchConnectionGone,
  } = effectiveLaunchChoice(
    { agent: pickedAuditAgent, tier: auditTierChoice, connectionId: auditConnectionId, model: auditModelChoice },
    auditPickTouched,
    runChoice,
  );
  // The panel, the full / partial audit and the revalidation all read this one
  // choice: what is shown is what is launched.
  const selectedAuditAgent = launchChoice.agent;
  const selectedAuditTier = launchChoice.tier;
  const selectedAuditConnectionId = launchChoice.connectionId;
  const selectedAuditModel = launchChoice.model;

  // ── Computed ──
  const validationInProgress = headerTimeline?.latest?.status === 'Completed'
    && headerTimeline.validation !== null
    && !headerTimeline.validation.finished
    && !resumableAudit
    && !auditActive;
  const bootstrapDisc = projDiscussions.find(d => isBootstrapDisc(d.title) && !d.archived);
  const bootstrapInProgress = !!bootstrapDisc && proj.audit_status === 'TemplateInstalled';
  // Use the locale-aware detector — the backend's `start_briefing` emits
  // a localized title (`Project Briefing` in EN, `Briefing del proyecto`
  // in ES, `Briefing projet` in FR). Pre-fix a startsWith('Briefing')
  // here missed EN, leaving English users without the "Reprendre le
  // briefing" button after they navigated away mid-briefing.
  // 0.8.4 (#329 / F9) — only consider non-archived briefing discs.
  // Otherwise "Reprendre le briefing" stays visible forever once a
  // briefing has been auto-archived on `KRONN:BRIEFING_COMPLETE`,
  // blocking the new "Définir le briefing" CTA. Same for validation
  // + bootstrap below.
  const briefingDisc = projDiscussions.find(d => isBriefingDisc(d.title) && !d.archived);
  // KT-1192 — what the backend's gate checks: a saved briefing.
  const briefingDone = !!proj.briefing_notes?.trim();
  const briefingDefaults = !!proj.briefing_notes?.includes('kronn:briefing-defaults');
  const projMcps = mcpConfigs.filter(c => c.is_global || c.project_ids.includes(proj.id));
  const projWorkflows = workflows.filter(w => w.project_id === proj.id);
  const skillCount = (proj.default_skill_ids ?? []).length;
  const techDebtCount = proj.tech_debt_count ?? 0;
  // Drift exists only once audited (useProjectDrift): until it answers, the tile names the docs instead of claiming none.
  const staleCount = driftStatus
    ? driftStatus.stale_sections.length
    : (proj.audit_status === 'Audited' || proj.audit_status === 'Validated') ? null : 0;
  const contextDrift = contextAudit?.drift;
  const contextGrowthCount = contextDrift?.paid_agent_growth.length ?? 0;
  const contextBrokenRouteCount = contextDrift?.newly_broken_routes.length ?? 0;
  const contextUnusedFileCount = contextDrift?.unused_files.length ?? 0;
  const hasContextDriftSignals = contextGrowthCount > 0
    || contextBrokenRouteCount > 0
    || contextUnusedFileCount > 0;
  const contextSignalSummaries = [
    contextGrowthCount > 0 ? tp('projects.contextAudit.growthSummary', contextGrowthCount) : null,
    contextBrokenRouteCount > 0 ? t('projects.contextAudit.brokenSummary', contextBrokenRouteCount) : null,
    contextUnusedFileCount > 0 ? t('projects.contextAudit.orphanSummary', contextUnusedFileCount) : null,
  ].filter((summary): summary is string => summary !== null);
  const contextAuditDetailsId = `project-context-audit-details-${proj.id}`;
  const contextAuditWhyId = `project-context-audit-why-${proj.id}`;
  const projectReadOnly = proj.write_access?.status === 'ReadOnly';
  const primaryWritableRoot = proj.write_access?.writable_roots?.[0] ?? '';
  const projectParent = proj.path.replace(/[\\/][^\\/]+[\\/]?$/, '');
  const mcpSyncTone = proj.mcp_sync_report?.status === 'Written' || proj.mcp_sync_report?.status === 'Unchanged'
    ? 'success'
    : proj.mcp_sync_report?.status === 'ReadOnly' || proj.mcp_sync_report?.status === 'MissingSecrets'
      || proj.mcp_sync_report?.status === 'NameClash' || proj.mcp_sync_report?.status === 'MissingBridge'
      ? 'warning'
      : 'error';
  // 0.8.2 — Tracker-MCP hint. The audit Phase 3 + AutoPilot workflow get
  // dramatically more useful when a GitHub/GitLab/Jira/Linear MCP is
  // wired (real ticket creation, real issue context, "fetch_issue" step
  // pointing at a real plugin). `isTrackerMcp` mirrors the backend's
  // detection (`detect_issue_tracker_mcp` in helpers.rs:325).
  const trackerMcps = projMcps.filter(c =>
    isTrackerMcp(c.server_name) || isTrackerMcp(c.server_id ?? ''),
  );
  // Dismissible per project so users who genuinely don't want a tracker
  // (perso projects with no issue queue) can hide the hint forever.
  const trackerHintDismissKey = `kronn:trackerHintDismissed:${proj.id}`;
  const [trackerHintDismissed, setTrackerHintDismissed] = useState<boolean>(() => {
    try { return localStorage.getItem(trackerHintDismissKey) === '1'; } catch { return false; }
  });
  const dismissTrackerHint = () => {
    try { localStorage.setItem(trackerHintDismissKey, '1'); } catch { /* swallow quota / private-mode */ }
    setTrackerHintDismissed(true);
  };
  // Show this preparation step before the briefing whenever no tracker is
  // wired. It remains optional and dismissible for projects without an issue
  // queue, but a fresh project must not hide it behind the template install.
  const shouldShowTrackerHint = !trackerHintDismissed
    && trackerMcps.length === 0;

  const closeDeleteDialog = () => { setDeleteConfirmId(null); setDeleteConfirmInput(''); };

  const handleDeleteProject = useAsyncGuard(async (id: string, hard: boolean) => {
    try {
      await projectsApi.delete(id, hard);
    } catch (e) {
      // A declined code deletes nothing: the dialog stays open, with no error.
      if (!isStrongDeclined(e)) toast(isLocalizedRefusal(e) ? localizedRefusal(e, t) : t('collection.deleteError', userError(e)), 'error');
      return;
    }
    setDeleteConfirmId(null);
    setDeleteConfirmInput('');
    onRefetch();
  });

  // Trigger the ai/ → docs/ migration. Backend handles git mv + ref
  // rewriting + optional symlink. On success we hold the banner in
  // a "✓ Migré" state for ~1.6s, THEN refetch so the operator sees
  // confirmation before the banner disappears entirely (without the
  // dwell, the banner vanishes faster than a toast registers).
  const handleMigrateDocs = useAsyncGuard(async () => {
    setMigrating(true);
    setMigrationError(null);
    setMigrationSuccess(null);
    try {
      const res = await projectsApi.migrateDocs(proj.id, { create_symlink: migrationCreateSymlink });
      if (res.status === 'migrated') {
        const filesMoved = res.files_moved ?? 0;
        setMigrationSuccess({ filesMoved });
        toast(tp('migration.successToast', filesMoved), 'success');
        // Hold the green confirmation row, then refetch.
        window.setTimeout(() => onRefetch(), 1600);
      } else if (res.status === 'already_migrated') {
        toast(t('migration.alreadyToast'), 'info');
        onRefetch();
      } else {
        // NotApplicable — also refetch so the stale banner goes away.
        onRefetch();
      }
    } catch (e) {
      setMigrationError(refusalWithFallback(e, t));
      toast(t('migration.failedToast', proj.name), 'error');
    } finally {
      setMigrating(false);
    }
  });

  // Point the project at a new directory. The backend validates the path
  // exists (and rejects `..` traversal) before updating the row, so a bad
  // value comes back as a thrown error we surface inline. On success we
  // refetch — `enrich_audit_status` re-checks the path and the banner clears.
  const handleRemap = useCallback(async () => {
    const newPath = remapValue.trim();
    if (!newPath || remapGuard.current) return;
    remapGuard.current = true;
    setRemapping(true);
    setRemapError(null);
    try {
      await projectsApi.remapPath(proj.id, newPath);
      toast(t('projects.remap.successToast', proj.name), 'success');
      onRefetch();
    } catch (e) {
      setRemapError(projectLocationRefusal(e, t));
    } finally {
      setRemapping(false);
      remapGuard.current = false;
    }
  }, [remapValue, proj.id, proj.name, onRefetch, toast, t]);

  // Clone the project's repo_url afresh and re-point the project at it. Uses
  // the optional remap input as the target parent directory when the user
  // typed one; otherwise the server picks an existing location. On success the
  // backend also re-syncs the project's plugins (MCP) + skills to the new path.
  const handleCloneRemap = useCallback(async () => {
    if (cloneGuard.current) return;
    cloneGuard.current = true;
    setCloning(true);
    setRemapError(null);
    try {
      const parentDir = remapValue.trim() || null;
      const res = await projectsApi.cloneAndRemap(proj.id, { parent_dir: parentDir });
      toast(t('projects.remap.cloneSuccessToast', proj.name, res.new_path), 'success');
      onRefetch();
    } catch (e) {
      setRemapError(projectLocationRefusal(e, t));
    } finally {
      setCloning(false);
      cloneGuard.current = false;
    }
  }, [remapValue, proj.id, proj.name, onRefetch, toast, t]);

  // Stop polling the audit-status endpoint and drop the local checkpoint.
  // Called on done, error, cancel, and unmount — anywhere we know the
  // audit is no longer in-flight or we're leaving this card.
  const stopAuditPolling = useCallback(() => {
    if (auditPollRef.current) {
      clearInterval(auditPollRef.current);
      auditPollRef.current = null;
    }
  }, []);

  const handleCancelAudit = useCallback(async () => {
    auditAbortController?.abort();
    try {
      await projectsApi.cancelAudit(proj.id);
      toast(t('audit.cancelled'), 'success');
    } catch (e) {
      // Not acknowledged: the run may still go on. Keep showing it, pending,
      // and let the status poll say when it really stops.
      console.warn('Cancel audit failed:', e);
      setCancelPending(true);
      setAuditAbortController(null);
      toast(refusalWithFallback(e, t, t('audit.cancelPending')), 'warning');
      resumeSettledRef.current = false;
      if (auditPollRef.current) {
        clearInterval(auditPollRef.current);
        auditPollRef.current = null;
      }
      setExternalAdoptTick(n => n + 1);
      return;
    }
    setCancelPending(false);
    auditActiveRef.current = false;
    setAuditActive(false);
    setAuditAbortController(null);
    stopAuditPolling();
    clearAuditCheckpoint(proj.id);
    setAuditCompletedTick((tick) => tick + 1);
    onRefetch();
    onRefetchDiscussions();
  }, [auditAbortController, proj.id, toast, t, onRefetch, onRefetchDiscussions, stopAuditPolling]);

  const handleFullAudit = useCallback(async (options: FullAuditOptions = {}) => {
    // Guard against double-click — `setAuditActive(true)` flips the UI to
    // the progress panel synchronously, but a fast double-click can call
    // this handler twice before React re-renders, spawning two concurrent
    // SSE streams against the same project (template install races,
    // duplicate validation discs, …). The closure read of `auditActive`
    // is stale between two synchronous clicks, so a ref is the only
    // race-free guard — the second click reads the just-written ref and
    // bails out before the second SSE is dispatched.
    if (auditActiveRef.current) return;
    // Resume support. When a resumable interrupted run exists we resume it
    // by id — the server derives the kind AND the checkpoint from that row,
    // so client state can never graft onto the wrong pipeline (Codex #3).
    // A fresh full audit ignores the resumable run on purpose (confirmed).
    const resumeRunId = options.fresh ? null : resumableAudit?.id ?? null;
    // KT-1324 — the human's word that no agent runs covers the one launch it
    // was given for: a retry never carries it, whatever launch it follows.
    const { acceptUnverifiedAgents: _spent, ...retryOptions } = options;
    const retry = () => { void handleFullAuditRef.current(retryOptions); };
    // A step retried alone needs its run: never fall back to a whole audit.
    if (options.retrySteps && !resumeRunId) {
      setAuditLaunchError({ message: t('audit.retryNeedsRun'), retry: () => setResumableReload(n => n + 1) });
      return;
    }
    auditActiveRef.current = true;
    setAuditLaunchError(null);
    // Progress-bar total: the UI now exposes the complete chained audit only;
    // a resumed legacy targeted run still keeps the kind stored by the server.
    const effectiveKind = resumeRunId ? resumableAudit?.kind : 'Full';
    const controller = new AbortController();
    setAuditAbortController(controller);
    setAuditActive(true);
    setAuditStep(0);
    // Legacy targeted audits run a single step. Without this fallback the
    // progress bar would show 1/16 forever — visually
    // freezing as if the audit hung.
    const isSubAudit = effectiveKind !== undefined && effectiveKind !== 'Full';
    setAuditTotalSteps(isSubAudit ? 1 : 16);
    setAuditCurrentFile(t('audit.templateStep'));
    // 0.8.3 TD #274 — fallback wallclock seed so the elapsed chip
    // ticks during Phase 1 (template install + legacy migration)
    // BEFORE the `start` SSE event lands. Replaced by the backend's
    // authoritative value once `onAuditStart` fires.
    setAuditStartedAt(Date.now());
    setAuditLastStepTokens(null);
    setAuditTotalTokens(null);
    setAuditCurrentTool(null);
    setAuditToolCallCount(null);
    setAuditRecent(null);
    setAuditStepBreakdown(null);
    // Seed the resume checkpoint immediately so a tab-away during phase 1
    // (template install) still leaves a breadcrumb to poll against.
    const startedAt = new Date().toISOString();
    saveAuditCheckpoint({
      projectId: proj.id, kind: 'full_audit', startedAt,
      stepIndex: 0, totalSteps: 16, currentFile: null,
    });
    try {
      // KT-1320 — every launch runs on the choice the panel shows: the run's
      // while the picker is untouched, else the human's.
      const onRun = resumeRunId !== null;
      await projectsApi.fullAuditStream(proj.id, {
        agent: selectedAuditAgent,
        tier: selectedAuditTier,
        // A fresh launch always runs the complete 16-step chain. Resume sends
        // only the run id so the server remains authoritative for legacy runs.
        kind: resumeRunId ? null : 'Full',
        resume_run_id: resumeRunId,
        // KT-1131 — retry only these failed steps of the resumed run.
        ...(resumeRunId && options.retrySteps ? { retry_steps: options.retrySteps } : {}),
        // KT-1211 — also redo inherited steps the sources moved under.
        ...(resumeRunId && options.redoSteps ? { redo_steps: options.redoSteps } : {}),
        // KT-1169 — the confirmed choice to replay the whole audit.
        ...(options.fresh ? { fresh: true } : {}),
        // KT-1324 — the human's word that no agent runs, after a refusal for a
        // process table Kronn could not read.
        ...(options.acceptUnverifiedAgents ? { accept_unverified_agents: true } : {}),
        // The run's own connection is the server's to inherit when it resumes
        // that run (it falls back to the agent's default if that connection was
        // deleted since); any other launch sends the connection the panel shows.
        ...(!(onRun && launchFromRun) && selectedAuditConnectionId != null
          ? { connection_id: selectedAuditConnectionId } : {}),
        ...(selectedAuditModel ? { model: selectedAuditModel } : {}),
      }, {
        onTemplateInstalled: () => {},
        // 0.8.3 TD #274 — backend-authoritative wallclock for the
        // live elapsed counter. Overrides the local fallback so the
        // displayed value matches what the server uses internally
        // (avoids local-clock drift on long audits).
        onAuditStart: (_totalSteps, startedAtIso) => {
          const ms = Date.parse(startedAtIso);
          if (!Number.isNaN(ms)) setAuditStartedAt(ms);
        },
        onStepStart: (step, total, file) => {
          setAuditStep(step);
          setAuditTotalSteps(total);
          setAuditCurrentFile(file);
          // Mirror each step_start into localStorage so a remount can
          // pick up exactly where the server is.
          saveAuditCheckpoint({
            projectId: proj.id, kind: 'full_audit', startedAt,
            stepIndex: step, totalSteps: total, currentFile: file || null,
          });
        },
        onChunk: () => {},
        onStepDone: (_step, _success, tokens, _durationMs, totalTokens) => {
          // 0.8.3 TD #274 — surface per-step + cumulative tokens so
          // the operator sees `4,521 tk · 23,890 tk total` chips
          // live during the audit. `tokens` is the last step's
          // cost (max of input+output, NOT a sum); `totalTokens`
          // is the running sum maintained server-side. Both stay
          // null when the agent doesn't speak stream-json (Vibe,
          // Ollama direct) — the chips hide rather than show 0.
          // KT-927 — `null` is an agent that reported no usage (an ACP agent
          // whose runtime gives none): unknown, not 0, so the previous step's
          // figure must not stay on screen as if it were this one's.
          if (typeof tokens === 'number') setAuditLastStepTokens(tokens);
          else if (tokens === null) setAuditLastStepTokens(null);
          if (typeof totalTokens === 'number') setAuditTotalTokens(totalTokens);
          // 0.8.3 (#281) — clear current tool when step finishes so
          // the chip doesn't show stale "🔧 Read" on the next step.
          setAuditCurrentTool(null);
          // 0.8.4 (#319 / B3) — reset the per-step tool-call counter.
          setAuditToolCallCount(null);
          setAuditRecent(null);
          setAuditStepBreakdown(null);
        },
        // 0.8.3 (#281) — live token tick during a step. Backend
        // emits this every time it sees a `Usage` event in the
        // stream-json. Updates the same chip as `onStepDone` so
        // the counter ticks DURING the step instead of jumping at
        // the end.
        onStepProgress: (_step, stepTokens, totalTokensSoFar, breakdown) => {
          setAuditLastStepTokens(stepTokens);
          setAuditStepBreakdown(breakdown ?? null);
          if (totalTokensSoFar > 0) setAuditTotalTokens(totalTokensSoFar);
        },
        // 0.8.3 (#281) — name of the tool the agent just started
        // calling (Read, Glob, mcp__atlassian__..., …). Display
        // briefly as a chip — last-write-wins is fine; the user
        // mostly cares about "is something happening?".
        onToolCall: (_step, tool, calls) => {
          setAuditCurrentTool(tool);
          // KT-950 — an HTTP or ACP agent's tool activity is read off its run,
          // which counts every call, even those between two reads.
          if (typeof calls === 'number') { setAuditToolCallCount(calls); return; }
          // 0.8.4 (#319 / B3) — bump the per-step tool-call counter so
          // the chip reads `🔧 Tool (N)`. Increments on every tool
          // call regardless of name change — even Read → Read → Read
          // makes the count climb, which is what we want (user sees
          // forward motion in a tool-only phase).
          setAuditToolCallCount(prev => (prev ?? 0) + 1);
        },
        onActivity: (_step, recent) => setAuditRecent(recent),
        // 0.8.3 root-cause fix — the CLI exited 0, but validation
        // FAILED the step (target_file empty / truncated: agent crashed
        // mid-Write, or the sandbox blocked the write without the CLI
        // propagating it). The backend never rewrites the file
        // (re-running the step is the only repair path) and the run
        // will end non-green; this per-step toast tells the user which
        // step is the culprit.
        onStepWarning: (_step, file, reason) => {
          console.warn(`[audit] step warning on ${file}: ${reason}`);
          toast(t('audit.stepWarning', file, reason), 'error');
        },
        // KT-1130 — already up to date: a neutral note, never an error.
        onStepUnchanged: (_step, file) => { toast(t('audit.stepUnchanged', file), 'info'); },
        // NON-terminal: the step closed with its own step_done and the run
        // continues — the done/interrupted terminal owns the cleanup UX.
        onStepError: (error) => {
          // The Full done has no interrupted toast (unlike the partial
          // flow), so this non-terminal toast is the user's only visible
          // signal for a failed step — no cleanup here.
          console.warn('Full audit step failed:', error);
          toast(t('audit.streamWarning', error), 'error');
        },
        // NON-terminal (e.g. drift baseline write failed): surface it, no
        // cleanup — a coherent done still follows.
        onWarning: (message) => { toast(t('audit.streamWarning', message), 'error'); },
        onValidationCreated: () => {},
        onDone: (discussionId, _templateWasInstalled, status) => {
          auditActiveRef.current = false;
          setAuditActive(false);
          setAuditAbortController(null);
          setAuditCompletedTick((t) => t + 1);
          clearAuditCheckpoint(proj.id);
          onRefetch();
          onRefetchDiscussions();
          if (discussionId) {
            // KT-931 — an interrupted run carries a discussion too (the
            // validation of its successful steps): not "Audit complete!",
            // the failed-steps toast already told the user what is left.
            if (status !== 'interrupted') toast(t('audit.fullAuditDone'), 'success');
            onAutoRunDiscussion(discussionId);
          }
        },
        onError: (error, errorCode) => {
          // SSE `event: error` from the backend (agent crash, install
          // failure, etc.). Pre-fix this only logged + cleared the
          // checkpoint, leaving `auditActive=true` so the spinner
          // span forever and the cancel button stayed armed against
          // a run that wasn't going anywhere. Surface the failure +
          // refetch so the project card flips back to the right CTA.
          console.warn('Full audit error:', error);
          auditActiveRef.current = false;
          setAuditActive(false);
          setAuditAbortController(null);
          clearAuditCheckpoint(proj.id);
          toast(t('audit.streamError', error || 'unknown error'), 'error');
          setAuditLaunchError({
            message: t('audit.streamError', error || 'unknown error'),
            retry,
            ...(isUnverifiedAgentsRefusal(errorCode) ? {
              confirmUnverified: () => { void handleFullAuditRef.current({ ...retryOptions, acceptUnverifiedAgents: true }); },
            } : {}),
          });
          setAuditCompletedTick((t) => t + 1);
          onRefetch();
        },
      }, controller.signal);
    } catch (e) {
      if (e instanceof DOMException && e.name === 'AbortError') return;
      console.warn('Full audit failed:', e);
      auditActiveRef.current = false;
      setAuditActive(false);
      clearAuditCheckpoint(proj.id);
      setAuditLaunchError({ message: t('audit.streamError', userError(e)), retry });
      setAuditCompletedTick((t) => t + 1);
    } finally {
      setAuditAbortController(null);
    }
  }, [selectedAuditAgent, selectedAuditTier, selectedAuditConnectionId, selectedAuditModel, launchFromRun, proj.id, t, toast, onRefetch, onRefetchDiscussions, onAutoRunDiscussion, resumableAudit]);

  const launchPartialAudit = useCallback(async (steps: number[], acceptUnverifiedAgents = false) => {
    if (auditActiveRef.current) return;
    auditActiveRef.current = true;
    setAuditLaunchError(null);
    const retry = () => { void startPartialAuditRef.current(steps); };
    const controller = new AbortController();
    setAuditAbortController(controller);
    setAuditActive(true);
    setAuditStep(0);
    setAuditTotalSteps(steps.length);
    setAuditCurrentFile('');
    const startedAt = new Date().toISOString();
    saveAuditCheckpoint({
      projectId: proj.id, kind: 'partial', startedAt,
      stepIndex: 0, totalSteps: steps.length, currentFile: null,
    });
    try {
      await projectsApi.partialAuditStream(proj.id, {
        agent: selectedAuditAgent, tier: selectedAuditTier, steps,
        ...(selectedAuditConnectionId != null ? { connection_id: selectedAuditConnectionId } : {}),
        ...(selectedAuditModel ? { model: selectedAuditModel } : {}),
        ...(acceptUnverifiedAgents ? { accept_unverified_agents: true } : {}),
      }, {
        onStepStart: (step, total, file) => {
          setAuditStep(step);
          setAuditTotalSteps(total);
          setAuditCurrentFile(file);
          saveAuditCheckpoint({
            projectId: proj.id, kind: 'partial', startedAt,
            stepIndex: step, totalSteps: total, currentFile: file || null,
          });
        },
        onChunk: () => {},
        onStepDone: () => { setAuditRecent(null); setAuditStepBreakdown(null); },
        onActivity: (_step, recent) => setAuditRecent(recent),
        // NON-terminal: the step closes with its own step_done and the loop
        // continues — the `done interrupted` toast owns the terminal UX.
        onStepError: (error) => { console.warn('Partial audit step failed:', error); },
        // NON-terminal (post-commit baseline failure): surface it, no cleanup
        // — the `done complete` that follows stays the terminal signal.
        onWarning: (message) => { toast(t('audit.streamWarning', message), 'error'); },
        onSingleAgent: () => { toast(t('audit.partialSingleAgent'), 'info'); },
        onDone: (info) => {
          // A user cancel aborts the fetch and the parser reports a clean
          // done with no payload — the cancel handler already owns that UX
          // (its own toast + cleanup via cancelAudit): never fall into the
          // interrupted branch on an abort.
          if (controller.signal.aborted) return;
          auditActiveRef.current = false;
          setAuditActive(false);
          setAuditAbortController(null);
          clearAuditCheckpoint(proj.id);
          setAuditCompletedTick((t) => t + 1);
          onRefetch();
          onRefetchDrift(proj.id);
          // A5 — a fully-successful partial created a SCOPED validation
          // discussion (the backend already spawned its agent — no auto-run
          // here or it would double-spawn): surface it like the Full flow.
          onRefetchDiscussions();
          // The runtime validator guarantees complete ⇒ discussionId — the
          // second condition only narrows the type, a payload without an id
          // never reaches here (refused as malformed, no legacy fallback).
          if (info?.status === 'complete' && info.discussionId) {
            toast(tp('audit.partialValidationCreated', info.succeededSteps.length), 'success');
            // Open — same UX as the Full validation flow; no auto-run (the
            // backend already spawned the agent post-commit).
            onOpenDiscussion(info.discussionId);
          } else if (info?.status === 'no_change') {
            // KT-1207 — re-verified unchanged: the run completed and the
            // sections are fresh. A validation opens only when none came back.
            if (info.discussionId) {
              toast(tp('audit.partialReverifiedValidation', info.unchangedSteps.length), 'success');
              onOpenDiscussion(info.discussionId);
            } else {
              toast(tp('audit.partialReverified', info.unchangedSteps.length), 'success');
            }
          } else if (info?.discussionId) {
            // Interrupted, but its done steps got their validation discussion.
            toast(tp('audit.partialInterruptedValidation', info.succeededSteps.length + info.unchangedSteps.length), 'error');
          } else {
            // Interrupted: some sections stayed stale — never a green toast.
            toast(t('audit.partialInterrupted'), 'error');
          }
        },
        onError: (error, errorCode) => {
          // Same fix as `handleFullAudit.onError` — without resetting
          // `auditActive`, the spinner stays on a dead run.
          console.warn('Partial audit error:', error);
          auditActiveRef.current = false;
          setAuditActive(false);
          setAuditAbortController(null);
          clearAuditCheckpoint(proj.id);
          toast(t('audit.partialStreamError', error || 'unknown error'), 'error');
          setAuditLaunchError({
            message: t('audit.partialStreamError', error || 'unknown error'),
            retry,
            ...(isUnverifiedAgentsRefusal(errorCode) ? {
              confirmUnverified: () => { void startPartialAuditRef.current(steps, true); },
            } : {}),
          });
          setAuditCompletedTick((t) => t + 1);
          onRefetch();
        },
      }, controller.signal);
    } catch (e) {
      if (e instanceof DOMException && e.name === 'AbortError') return;
      console.warn('Partial audit failed:', e);
      auditActiveRef.current = false;
      setAuditActive(false);
      clearAuditCheckpoint(proj.id);
      setAuditLaunchError({ message: t('audit.partialStreamError', userError(e)), retry });
      setAuditCompletedTick((t) => t + 1);
    } finally {
      setAuditAbortController(null);
    }
  }, [selectedAuditAgent, selectedAuditTier, selectedAuditConnectionId, selectedAuditModel, proj.id, t, tp, toast, onRefetch, onRefetchDrift, onRefetchDiscussions, onOpenDiscussion]);

  const startPartialAudit = useCallback(async (steps: number[], acceptUnverifiedAgents = false) => {
    await gateTemplateLaunch(() => void launchPartialAudit(steps, acceptUnverifiedAgents));
  }, [gateTemplateLaunch, launchPartialAudit]);

  const acknowledgeDrift = useCallback(async (drift: DriftCheckResponse) => {
    if (driftAckRef.current || auditActiveRef.current) return;
    driftAckRef.current = true;
    setDriftAcking(true);
    const sections = [...new Set(drift.stale_sections.map(s => s.ai_file))];
    // KT-1168 — only the gone paths the stale block displayed are accepted,
    // as listed here, not as they are at the click.
    const shownPaths = drift.stale_sections.flatMap(s =>
      (s.missing_paths ?? []).flatMap(m => m.paths.map(path => ({ doc: s.ai_file, section: m.section, path }))));
    try {
      await projectsApi.acknowledgeDrift(proj.id, sections, shownPaths);
      toast(tp('audit.driftAckDone', sections.length), 'success');
      onRefetchDrift(proj.id);
    } catch (e) {
      toast(t('audit.driftAckFailed', refusalWithFallback(e, t, userError(e))), 'error');
    } finally {
      driftAckRef.current = false;
      setDriftAcking(false);
    }
  }, [proj.id, t, tp, toast, onRefetchDrift]);

  useEffect(() => {
    handleFullAuditRef.current = handleFullAudit;
    startPartialAuditRef.current = startPartialAudit;
  }, [handleFullAudit, startPartialAudit]);

  // ─── Audit resume on mount ───────────────────────────────────────────────
  // When a local checkpoint indicates an audit was in-flight (tab switch, page
  // navigation, browser reload), fetch the server-side status and paint the
  // progress bar without restarting the audit. Polls every 2 s until the
  // server reports `null` (done/cancelled/error) — then clear the checkpoint
  // and refetch the project so `audit_status` catches up.
  // Adopt an audit launched OUTSIDE this card (MCP bridge, CLI). The mount
  // poll below stops itself on idle cards, so an external launch that came
  // AFTER mount was invisible — the card even offered to start an audit
  // while one was running. The Dashboard fleet poll tells us one is live:
  // re-arm the same adoption poll and every existing badge/chip/CTA works.
  useEffect(() => {
    if (!externalAuditLive) return;
    if (auditActiveRef.current || auditPollRef.current) return; // already tracking
    resumeSettledRef.current = false;
    setExternalAdoptTick(t => t + 1);
  }, [externalAuditLive]);

  useEffect(() => {
    if (resumeSettledRef.current) return;
    resumeSettledRef.current = true;
    // 0.8.3 — fix: do NOT gate on `cp` presence. Pre-fix, a missing
    // localStorage checkpoint (storage cleared, cross-domain navigation,
    // dev-mode HMR wipe, page-refresh on a tab that never wrote one)
    // would skip the backend poll entirely → the user saw "Start audit"
    // even when an audit was actively running server-side. Now we ALWAYS
    // ask the backend once at mount; the checkpoint stays as a UX
    // optimization (seeds the panel before the network round-trip
    // completes) but is no longer a precondition.
    const cp = loadAuditCheckpoint(proj.id);

    let cancelled = false;

    const poll = async () => {
      try {
        // `api<T>()` unwraps ApiResponse and returns `T` directly (throws on
        // failure), so the data is an `AuditProgress | null`.
        const p = await projectsApi.auditStatus(proj.id);
        if (cancelled) return;
        if (p) {
          auditActiveRef.current = true;
          setAuditActive(true);
          setAuditStep(p.step_index);
          setAuditTotalSteps(p.total_steps);
          setAuditCurrentFile(p.current_file ?? '');
          if (p.agent && p.tier) {
            const auditor = { agent: p.agent, tier: p.tier, connectionId: p.connection_id ?? null, model: p.model ?? null };
            setAuditAuditor(prev => (prev && prev.agent === auditor.agent && prev.tier === auditor.tier
              && prev.connectionId === auditor.connectionId && prev.model === auditor.model ? prev : auditor));
          }
          // 0.8.2 TD #233 — surface elapsed for the live counter. Parse
          // once per poll; the per-second tick effect drives re-render.
          const startedMs = Date.parse(p.started_at);
          if (!Number.isNaN(startedMs)) {
            setAuditStartedAt(prev => (prev === startedMs ? prev : startedMs));
          }
          // Refresh the checkpoint so its age stays within the 1 h TTL.
          saveAuditCheckpoint({
            projectId: p.project_id,
            kind: (p.kind === 'partial' || p.kind === 'full' || p.kind === 'full_audit')
              ? (p.kind as AuditCheckpointKind)
              : 'full_audit',
            startedAt: p.started_at,
            stepIndex: p.step_index,
            totalSteps: p.total_steps,
            currentFile: p.current_file ?? null,
          });
          // 0.8.3 hotfix — re-seed the live chips from the poll so
          // they survive SSE buffer stalls AND page re-mounts.
          // Only overwrite when the backend has a value; otherwise
          // keep whatever the SSE stream last set (avoids flashing
          // null while the tracker resets between steps).
          if (typeof p.step_tokens === 'number') setAuditLastStepTokens(p.step_tokens);
          else if (p.step_tokens === null) setAuditLastStepTokens(null);
          if (typeof p.total_tokens_so_far === 'number') setAuditTotalTokens(p.total_tokens_so_far);
          if (typeof p.current_tool === 'string') setAuditCurrentTool(p.current_tool);
          else if (p.current_tool === null) setAuditCurrentTool(null);
          // 0.8.4 (#319 / B3) — re-seed the tool-call counter from
          // the poll snapshot. The SSE-driven counter survives buffer
          // stalls because the backend tracker holds the running
          // count; the frontend just mirrors it.
          if (typeof p.current_tool_call_count === 'number') setAuditToolCallCount(p.current_tool_call_count);
          else if (p.current_tool_call_count === null) setAuditToolCallCount(null);
          setAuditRecent(p.recent_activity ?? null);
          setAuditStepBreakdown(p.step_breakdown ?? null);
        } else {
          // Server reports nothing → either the audit wrapped up while we
          // were away, the checkpoint is orphaned (server restart, etc.),
          // or this card is just idle (no audit, never had one).
          // Drop the checkpoint defensively, stop polling, and reset
          // local state IF it was active. Don't refetch on every idle
          // poll — that would spam the projects list endpoint when
          // every ProjectCard sits idle. Only refetch when we were
          // ACTIVELY showing an audit bar that just disappeared.
          clearAuditCheckpoint(proj.id);
          const wasActive = auditActiveRef.current;
          auditActiveRef.current = false;
          setAuditActive(false);
          setCancelPending(false);
          setAuditAuditor(null);
          setAuditStartedAt(null);
          // 0.8.3 (#274) — clear token chips when the audit wraps so
          // the next run starts from a clean slate instead of
          // briefly flashing the stale "23,890 tk total" from the
          // previous audit before the first step_done lands.
          setAuditLastStepTokens(null);
          setAuditTotalTokens(null);
          setAuditCurrentTool(null);
          setAuditToolCallCount(null);
          setAuditRecent(null);
          setAuditStepBreakdown(null);
          if (wasActive) setAuditCompletedTick((t) => t + 1);
          if (auditPollRef.current) {
            clearInterval(auditPollRef.current);
            auditPollRef.current = null;
          }
          if (wasActive) onRefetch();
        }
      } catch (err) {
        // Network hiccup — keep the checkpoint, keep polling. If the backend
        // is permanently gone the 1 h TTL will eventually retire the entry.
        console.warn('audit-status poll failed:', err);
      }
    };

    // 0.8.3 — when a checkpoint exists, seed the UI immediately so
    // the resume bar shows up without waiting for the first network
    // round-trip. When it doesn't, the first `poll()` below decides
    // whether to mount the bar based on what the backend actually
    // says — which is the authoritative source.
    if (cp) {
      auditActiveRef.current = true;
      queueMicrotask(() => {
        if (cancelled) return;
        setAuditActive(true);
        setAuditStep(cp.stepIndex);
        setAuditTotalSteps(cp.totalSteps);
        setAuditCurrentFile(cp.currentFile ?? '');
      });
    }

    // Fire one immediate poll. Whatever the local checkpoint says,
    // the BACKEND is the source of truth — if it has a live audit
    // for this project, the poll inside will flip `auditActive=true`
    // even without a local checkpoint. Then keep polling every 2 s
    // ONLY when an audit is actually live (the interval is stopped
    // by the `else` branch of `poll()` when the server reports
    // `null`, so idle cards don't burn network).
    poll();
    auditPollRef.current = setInterval(poll, 2000);

    return () => {
      cancelled = true;
      // This run's poll is cancelled, so it settled nothing: let the re-run
      // (adoption tick, project change) poll again instead of bailing.
      resumeSettledRef.current = false;
      if (auditPollRef.current) {
        clearInterval(auditPollRef.current);
        auditPollRef.current = null;
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [proj.id, externalAdoptTick]);

  // Defensive cleanup: stop any lingering polling when the card unmounts.
  useEffect(() => {
    return () => {
      if (auditPollRef.current) {
        clearInterval(auditPollRef.current);
        auditPollRef.current = null;
      }
    };
  }, []);

  // 0.8.2 TD #233 — drive the elapsed counter. Only ticks while the audit
  // is active to avoid a useless 1s re-render loop on idle cards. The
  // interval triggers re-renders; the displayed value is computed inline
  // from `auditStartedAt` so the counter stays a real wall-clock value
  // (no skew if the tick misses by a few ms).
  useEffect(() => {
    if (!auditActive || auditStartedAt === null) return;
    const id = setInterval(() => setAuditNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [auditActive, auditStartedAt]);

  const auditOutcomeLabel = latestAuditOutcome?.status === 'Completed'
    ? t('projects.docAi.auditRecap.status.completed')
    : latestAuditOutcome?.status === 'Interrupted'
      ? t('projects.docAi.auditRecap.status.interrupted')
      : latestAuditOutcome?.status === 'Failed'
        ? t('projects.docAi.auditRecap.status.failed')
        : latestAuditOutcome?.status === 'Cancelled'
          ? t('projects.docAi.auditRecap.status.cancelled')
          : latestAuditOutcome?.status ?? '';
  const auditOutcomeFailed = latestAuditOutcome !== null
    && latestAuditOutcome.status !== 'Completed';
  const openAuditOutcome = () => {
    if (!latestAuditOutcome) return;
    setSelectedAuditRunId(latestAuditOutcome.id);
    if (detailMode) {
      selectDetailView('audit');
      return;
    }
    if (!isOpen) onToggleOpen();
    setExpandedTab('aiContext');
  };

  const auditedProject = proj.audit_status === 'Audited' || proj.audit_status === 'Validated';
  const docStateGap: DocStateGap | null = !auditedProject
    ? 'never'
    : docProvenanceFailed || driftFailed || headerRevalidationPlanFailed
      ? 'failed'
      : driftStatus?.sources_state === 'unknown' || headerRevalidationPlan?.sources_state === 'unknown'
        ? 'never'
        : docProvenanceCount === null || !driftStatus || headerRevalidationPlan === null
          ? 'computing'
          : null;
  const docStateCounts: DocStateCounts | null = docStateGap !== null || !driftStatus || docProvenanceCount === null
    ? null
    : {
      broken: (driftStatus.broken_citations ?? 0) + (driftStatus.missing_paths ?? 0),
      reanchor: headerRevalidationPlan?.reanchor_count ?? 0,
      stale: (driftStatus.stale_sections ?? []).length,
      reconfirm: docProvenanceCount,
    };
  const validatedModified = proj.audit_status === 'Validated'
    && docStateNeedsAttention(docStateCounts)
    && ((driftStatus?.stale_sections.length ?? 0) > 0
      || (driftStatus?.broken_citations ?? 0) > 0
      || (driftStatus?.missing_paths ?? 0) > 0
      || (headerRevalidationPlan?.reanchor_count ?? 0) > 0
      || (docProvenanceCount ?? 0) > 0
      || driftStatus?.sources_state === 'needs_reverification');
  const humanDocsDetected = proj.audit_status === 'TemplateInstalled'
    && briefingDefaultsState?.folder.kind === 'human_docs';
  const cancelledFirstAudit = headerTimeline?.latest?.status === 'Cancelled'
    && headerTimeline.latestCompleted === null;
  const auditTruthUnknown = auditedProject && (headerTimeline === null || headerTimelineFailed);
  const templateTruthUnknown = proj.audit_status === 'TemplateInstalled'
    && (briefingDefaultsState === null || briefingDefaultsFailed || headerTimeline === null || headerTimelineFailed);

  const auditHeaderStatus = auditActive
    ? { tone: 'running', label: t('projects.master.status.auditRunning'), icon: <Loader2 size={10} className="spin" /> }
    : proj.needs_docs_migration
      ? { tone: 'warning', label: t('docState.status.legacy'), icon: <AlertTriangle size={10} /> }
      : humanDocsDetected
        ? { tone: 'warning', label: t('docState.status.humanDocs'), icon: <AlertTriangle size={10} /> }
        : cancelledFirstAudit
          ? {
            tone: 'warning',
            label: t('docState.status.cancelled', new Date(headerTimeline?.latest?.ended_at ?? headerTimeline?.latest?.started_at ?? '').toLocaleDateString(locale)),
            icon: <AlertTriangle size={10} />,
          }
          : auditTruthUnknown || templateTruthUnknown
            ? headerTimelineFailed || (templateTruthUnknown && briefingDefaultsFailed)
              ? { tone: 'warning', label: t('docState.status.unknown'), icon: <AlertTriangle size={10} /> }
              : { tone: 'muted', label: t('docState.status.reading'), icon: <Loader2 size={10} className="spin" /> }
            : validationInProgress
              ? { tone: 'running', label: t('projects.status.validating'), icon: <Loader2 size={10} className="spin" /> }
              : validatedModified
                ? { tone: 'warning', label: t('docState.status.validatedModified'), icon: <AlertTriangle size={10} /> }
                : proj.audit_status === 'Validated'
                  ? { tone: 'success', label: t('projects.master.status.validated'), icon: <ShieldCheck size={10} /> }
                  : proj.audit_status === 'Audited'
                    ? { tone: 'warning', label: t('projects.master.status.toValidate'), icon: <ShieldCheck size={10} /> }
                    : proj.audit_status === 'Bootstrapped'
                      ? { tone: 'info', label: t('projects.status.bootstrapped'), icon: <FileCode size={10} /> }
                      : { tone: 'muted', label: t('projects.master.status.toPrepare'), icon: <FileCode size={10} /> };

  const openAuditView = () => {
    if (!isOpen) onToggleOpen();
    if (detailMode) selectDetailView('audit');
    setExpandedTab('aiContext');
  };
  const primaryAuditAction = auditActive
    ? { label: t('docState.action.viewProgress'), run: openAuditView }
    : proj.needs_docs_migration
    ? { label: t('docState.action.migrate'), run: () => { if (!isOpen) onToggleOpen(); if (detailMode) selectDetailView('docs'); } }
    : humanDocsDetected
      ? { label: t('docState.action.chooseFolder'), run: openAuditView }
      : cancelledFirstAudit
        ? { label: t('docState.action.relaunch'), run: () => void templateMerge.gateLaunch(() => void handleFullAudit({ fresh: true })) }
        : resumableAudit
          ? { label: t('audit.resumeFromStep', resumableAudit.last_completed_step + 1), run: () => void templateMerge.gateLaunch(() => void handleFullAudit()) }
          : proj.audit_status === 'Audited' || proj.audit_status === 'Validated'
            ? { label: t('audit.revalidate.button'), run: () => setVerifyDocsOpen(true) }
            : { label: t('docState.action.openAudit'), run: openAuditView };

  // KT-1899 — the next audit step is the project's solid action, except on a
  // tab whose own main action takes that place.
  const headerAuditSolid = !TABS_WITH_OWN_PRIMARY.has(detailView);

  const headerStatuses = (
    <>
      <StatusBadge
        className="project-detail-status"
        data-testid={auditActive ? 'project-audit-progress' : undefined}
        tone={HEADER_STATUS_TONES[auditHeaderStatus.tone]}
        icon={auditHeaderStatus.icon}
      >
        {auditHeaderStatus.label}
        {auditActive && ` ${auditStep}/${auditTotalSteps}`}
      </StatusBadge>
      <DocStateSummary
        counts={docStateCounts}
        gap={docStateGap ?? 'computing'}
        onOpen={() => (proj.audit_status === 'Audited' || proj.audit_status === 'Validated') ? setVerifyDocsOpen(true) : openAuditView()}
      />
    </>
  );

  const auditHeaderDetails = (
    <div className="project-audit-details-content">
      {dockerRunning && (
        <span className="project-status-chip" data-tone="success"><Container size={10} /> {t('projects.master.dockerUp')}</span>
      )}
      {projectReadOnly && (
        <span className="project-status-chip" data-tone="warning"><AlertTriangle size={10} /> {t('projects.writeAccess.readOnlyShort')}</span>
      )}
      {proj.mcp_sync_report && (
        <span className="project-status-chip" data-tone={mcpSyncTone} title={
          proj.mcp_sync_report.status === 'MissingBridge' ? t('mcp.missingBridge.hint') : proj.mcp_sync_report.detail ?? undefined
        }>
          <Plug size={10} /> {t(`projects.mcpSync.${proj.mcp_sync_report.status}`)}
        </span>
      )}
      {!auditActive && latestAuditOutcome && (
        <button type="button" className="project-alert-chip" data-tone={auditOutcomeFailed ? 'error' : 'success'} data-testid="project-audit-outcome" onClick={openAuditOutcome}>
          {auditOutcomeFailed ? <AlertTriangle size={10} /> : <ShieldCheck size={10} />} {auditOutcomeLabel}
        </button>
      )}
      {!auditActive && <SourcesBadge drift={driftStatus} />}
      <TdTasksButton project={proj} auditActive={auditActive} toast={toast} />
      {!auditActive && !resumableAudit && driftStatus && (
        <>
          <TemplateUpdateBadge {...(driftStatus.template_update === undefined ? {} : { update: driftStatus.template_update })} />
          <PlaceholderDocsBadge docs={driftStatus.placeholder_docs ?? []} onRun={steps => { void startPartialAudit(steps); }} />
        </>
      )}
      {!auditActive && driftStatus?.audit_date && (
        <span className="dash-audit-date">{t('audit.auditDate', new Date(driftStatus.audit_date).toLocaleDateString(locale, { day: '2-digit', month: 'short', year: 'numeric' }))}</span>
      )}
    </div>
  );

  return (
    <div
      id={detailMode ? `project-detail-${proj.id}` : `project-${proj.id}`}
      className={`dash-card${detailMode ? ' project-detail-card' : ''}`}
      data-active={isOpen || auditActive}
    >
      {detailMode && (
        <>
          <DetailHeader
            className="project-detail-header collection-detail-header"
            icon={<FileCode size={18} />}
            title={proj.name}
            idChip={<CopyIdPill id={proj.id} title={t('projects.master.copyId', proj.name)} />}
            meta={<>
              <ContextHelp title={t('contextHelp.project.title')}>
                <p>{t('contextHelp.project.intro')}</p>
                <ul>
                  <li>{t('contextHelp.project.code')}</li>
                  <li>{t('contextHelp.project.work')}</li>
                  <li>{t('contextHelp.project.resources')}</li>
                </ul>
                <p className="kr-context-help-agent-note">{t('contextHelp.project.mcp')}</p>
              </ContextHelp>
              {(auditActive || validationInProgress) && (
                <Loader2 size={13} className="spin text-accent" aria-label={t('audit.activityInProgress')} />
              )}
            </>}
            status={headerStatuses}
            description={(
              <span className="project-detail-path">
                {/* The isolated LTR run keeps the path's slashes in place inside the RTL box that cuts it from the start. */}
                <span className="project-detail-path-text" title={proj.path} data-testid="project-detail-path">
                  <span dir="ltr">{proj.path}</span>
                </span>
                <CopyButton text={proj.path} label={t('projects.master.copyPath')} size="sm" />
              </span>
            )}
            primaryAction={(
              <Button
                variant={headerAuditSolid ? 'primary' : 'neutral'}
                icon={<ShieldCheck size={14} />}
                data-testid={(proj.audit_status === 'Audited' || proj.audit_status === 'Validated') ? 'project-revalidate' : 'project-audit-next-action'}
                onClick={primaryAuditAction.run}
              >
                {primaryAuditAction.label}
              </Button>
            )}
            details={sidePanel.details}
            menu={{
              items: [{
                id: 'new-discussion',
                label: t('disc.newTitle'),
                icon: <Plus size={14} />,
                onSelect: () => { onSetDiscPrefill({ projectId: proj.id, title: '', prompt: '' }); onNavigate('discussions'); },
              }],
              // KT-1898 — Delete leaves the bottom of the overview tab: the menu's last item, everywhere.
              destructiveItem: {
                id: 'delete',
                label: t('projects.master.deleteMenu'),
                icon: <Trash2 size={14} />,
                onSelect: () => setDeleteConfirmId(proj.id),
              },
              triggerTestId: 'project-detail-menu',
            }}
          />
          {sidePanel.active && (
            <DetailSidePanel
              kind="project"
              title={proj.name}
              railLabel={t('projects.panel.group')}
              activeId={sidePanel.active}
              onSelect={sidePanel.open}
              onClose={sidePanel.close}
              closeLabel={t('projects.panel.close')}
              returnFocusRef={sidePanel.buttonRef}
              panels={{
                properties: {
                  label: t('projects.panel.properties'),
                  icon: <Info size={18} />,
                  render: () => <div className="project-detail-properties">{auditHeaderDetails}</div>,
                },
                audits: {
                  label: t('projects.panel.audits'),
                  icon: <History size={18} />,
                  render: () => <AuditRunHistory projectId={proj.id} refreshTrigger={auditCompletedTick} />,
                },
              }}
            />
          )}
          {/* The confirmation the overview's delete zone held: remove from Kronn, or delete the files after typing the name. */}
          <Dialog
            open={deleteConfirmId === proj.id}
            onClose={closeDeleteDialog}
            title={t('projects.master.deleteTitle', proj.name)}
            role="alertdialog"
            size="sm"
            data-testid="project-delete-dialog"
            footer={<Button onClick={closeDeleteDialog}>{t('audit.cancelAudit')}</Button>}
          >
            <div className="dash-delete-zone">
              <div className="flex-row gap-4 mb-4">
                <button
                  className="dash-soft-delete-btn"
                  onClick={() => handleDeleteProject(proj.id, false)}
                >
                  {t('projects.deleteSoft')}
                </button>
              </div>
              <div className="dash-delete-panel">
                <div className="dash-delete-warn">
                  <AlertTriangle size={12} style={{ verticalAlign: 'middle', marginRight: 4 }} />
                  {t('projects.deleteHardWarn')}
                </div>
                <div className="dash-delete-label">{t('projects.deleteHardConfirmLabel')}</div>
                <input
                  value={deleteConfirmInput}
                  onChange={e => setDeleteConfirmInput(e.target.value)}
                  placeholder={proj.name}
                  aria-label={t('projects.deleteHardConfirmLabel')}
                  className="dash-delete-input"
                />
                <div className="flex-row gap-4">
                  <button
                    className="dash-danger-btn"
                    style={{ opacity: deleteConfirmInput === proj.name ? 1 : 0.4, pointerEvents: deleteConfirmInput === proj.name ? 'auto' : 'none' }}
                    onClick={() => handleDeleteProject(proj.id, true)}
                    disabled={deleteConfirmInput !== proj.name}
                  >
                    <Trash2 size={12} /> {t('projects.deleteHard')}
                  </button>
                </div>
              </div>
            </div>
          </Dialog>
          <nav className="project-detail-tabs" aria-label={t('projects.master.detailNav')}>
            {([
              ['overview', t('projects.master.tab.overview'), FileCode, undefined],
              ['discussions', t('projects.master.tab.discussions'), MessageSquare, projDiscussions.length],
              ['tasks', t('projects.master.tab.tasks'), ListTodo, projectTaskCount],
              ['audit', t('projects.master.tab.audit'), Cpu, undefined],
              ['docs', t('projects.master.tab.docs'), BookOpen, undefined],
              ['code', t('projects.master.tab.code'), Code2, undefined],
              ['docker', t('projects.master.tab.docker'), Container, undefined],
              ['git', t('projects.master.tab.git'), GitBranch, undefined],
              ['assets', t('projects.master.tab.assets'), Images, undefined],
              ['resources', t('projects.master.tab.resources'), Package, resourcesAttentionCount > 0 ? resourcesAttentionCount : undefined],
            ] as const).map(([view, label, Icon, count]) => (
              <button
                key={view}
                type="button"
                data-active={detailView === view}
                {...newTabClickProps(projectPath(proj.id, { view }))}
                onClick={() => selectDetailView(view)}
              >
                <Icon size={13} /> {label}
                {count !== undefined && (
                  <span className="project-detail-tab-count">{count ?? '…'}</span>
                )}
              </button>
            ))}
          </nav>
        </>
      )}
      {/* The header used to be a <button>, but it contains a nested <button>
          (the interactive audit controls), which is invalid HTML and produces a React
          warning in dev. We keep the same a11y semantics via role="button"
          + Enter/Space keyboard handling, and the inner button keeps its
          stopPropagation guard so a click on it doesn't toggle the card. */}
      {!detailMode && <div
        className="dash-card-header"
        role="button"
        tabIndex={0}
        onClick={onToggleOpen}
        onKeyDown={onActivationKey(onToggleOpen)}
        aria-expanded={isOpen}
      >
        <ChevronRight size={14} style={{ color: 'var(--kr-accent-ink)', transform: isOpen ? 'rotate(90deg)' : 'none', transition: 'transform 0.2s' }} />
        <div className="flex-1">
          <div className="flex-row gap-3 flex-wrap">
            <span className="dash-proj-name">
              {proj.name}
              {/* 0.8.3 UX — spinner sur le titre quand une activité longue
                  (audit ou validation) tourne. Visible d'un coup d'œil sans
                  déplier la card ni lire les badges, surtout utile quand
                  l'user a 10+ projets et veut savoir lesquels mouline. Le
                  title prop permet le hover-info ("Audit en cours" / "Validation
                  en cours") pour la a11y / clarification. */}
              {(auditActive || validationInProgress) && (
                <Loader2
                  size={12}
                  className="dash-proj-name-spinner"
                  style={{ animation: 'spin 1s linear infinite' }}
                  aria-label={t('audit.activityInProgress')}
                />
              )}
            </span>
            {headerStatuses}
            <Button
              variant="primary"
              size="sm"
              className="project-audit-primary"
              icon={<ShieldCheck size={12} />}
              data-testid={(proj.audit_status === 'Audited' || proj.audit_status === 'Validated') ? 'project-revalidate' : 'project-audit-next-action'}
              onClick={(event) => { event.stopPropagation(); primaryAuditAction.run(); }}
            >
              {primaryAuditAction.label}
            </Button>
            <details
              className="project-audit-details"
              onClick={event => event.stopPropagation()}
              onKeyDown={event => event.stopPropagation()}
            >
              <summary>{t('common.details')} <ChevronDown size={11} /></summary>
              <div className="project-audit-details-content">
            {/* Project docs badge */}
            {proj.audit_status === 'NoTemplate' ? (
              <span className="dash-badge-gray"><FileCode size={9} /> {t('projects.badge.projectDocs')}</span>
            ) : (
              <span className="dash-badge-green"><FileCode size={9} /> {t('projects.badge.projectDocs')}</span>
            )}
            {dockerRunning && (
              <span className="dash-badge-green" title={t('projects.master.dockerUp')}>
                <Container size={9} /> {t('projects.master.dockerUp')}
              </span>
            )}
            {projectReadOnly && (
              <span className="dash-badge-orange" title={t('projects.writeAccess.readOnlyDesc', proj.path)}>
                <AlertTriangle size={9} /> {t('projects.writeAccess.readOnlyShort')}
              </span>
            )}
            {/* AI audit badge */}
            {auditActive ? (
              <span className="dash-badge-orange">
                <Loader2 size={9} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.badge.aiAudit')} {auditStep}/{auditTotalSteps}
              </span>
            ) : (proj.audit_status === 'Bootstrapped' || proj.audit_status === 'Audited' || proj.audit_status === 'Validated') ? (
              <span className="dash-badge-green"><Cpu size={9} /> {t('projects.badge.aiAudit')}</span>
            ) : proj.audit_status === 'TemplateInstalled' ? (
              <span className="dash-badge-orange"><Cpu size={9} /> {t('projects.badge.aiAudit')}</span>
            ) : (
              <span className="dash-badge-gray"><Cpu size={9} /> {t('projects.badge.aiAudit')}</span>
            )}
            {/* Validated badge — hidden during an active audit (#326 / F6).
               When `auditActive=true`, the previous "Validated" / TD
               count / audit-date badges describe a stale state and
               confuse the user ("Validated but in progress?"). The
               "AI audit X/16" orange badge above is the only truth
               while a run is in flight. */}
            {!auditActive && proj.audit_status === 'Validated' ? (
              <span className="dash-badge-green"><ShieldCheck size={9} /> {t('projects.badge.validated')}</span>
            ) : !auditActive && validationInProgress ? (
              <button type="button" className="dash-badge-orange cursor-pointer" data-testid="project-validation-badge" {...newTabClickProps(headerTimeline?.validation ? discussionPath(headerTimeline.validation.discussion_id) : PAGE_PATHS.discussions)} onClick={(e) => { e.stopPropagation(); if (headerTimeline?.validation) onOpenDiscussion(headerTimeline.validation.discussion_id); else onNavigate('discussions'); }}>
                <Loader2 size={9} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.badge.validation')}
              </button>
            ) : !auditActive && (proj.audit_status === 'Audited' || proj.audit_status === 'TemplateInstalled') ? (
              <span className="dash-badge-gray"><ShieldCheck size={9} /> {t('projects.badge.validated')}</span>
            ) : null}
            {!auditActive && <SourcesBadge drift={driftStatus} />}
            <TdTasksButton project={proj} auditActive={auditActive} toast={toast} />
            {!auditActive && latestAuditOutcome && (
              <button
                type="button"
                className={auditOutcomeFailed ? 'dash-badge-orange' : 'dash-badge-green'}
                data-testid="project-audit-outcome"
                onClick={(e) => { e.stopPropagation(); openAuditOutcome(); }}
              >
                {auditOutcomeFailed ? <AlertTriangle size={9} /> : <ShieldCheck size={9} />}
                {auditOutcomeLabel}
              </button>
            )}
            {/* Tech-debt count badge. 0.8.1: surfaced so users can spot
                projects with known issues at a glance. Counts both
                detail files under `docs/tech-debt/` and table rows
                in `docs/inconsistencies-tech-debt.md`. Click jumps to
                the docs viewer with the tech-debt section open. */}
            {/* 0.8.7 — Anti-hallu canonical section badge. Green check
                when present in docs/AGENTS.md, amber inject CTA when
                missing. Hidden during audit (the audit itself will
                refresh the section via STEP 0). i18n FR/EN/ES. */}
            {!auditActive && antiHalluStatus !== null && (
              antiHalluStatus.present ? (
                <span
                  className="dash-badge-green"
                  title={antiHalluStatus.audit_date
                    ? t('projects.antiHallu.refreshed', antiHalluStatus.audit_date)
                    : t('projects.antiHallu.present')}
                >
                  <ShieldCheck size={9} /> {t('projects.antiHallu.present')}
                </span>
              ) : antiHalluStatus.file_exists ? (
                <button
                  type="button"
                  className="dash-badge-orange cursor-pointer"
                  data-testid="project-anti-hallu-inject"
                  onClick={(e) => { e.stopPropagation(); handleInjectAntiHallu(); }}
                  title={t('projects.antiHallu.injectTooltip')}
                >
                  {antiHalluBusy
                    ? <><Loader2 size={9} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.antiHallu.injecting')}</>
                    : <><AlertTriangle size={9} /> {t('projects.antiHallu.missing')}</>
                  }
                </button>
              ) : null
            )}
            {briefingDefaults && (
              <span className="dash-badge-briefing-defaults" data-testid="project-briefing-defaults">
                <AlertTriangle size={9} /> {t('projects.briefingDefaultsBadge')}
              </span>
            )}
            {!auditActive && (proj.tech_debt_count ?? 0) > 0 && (
              <button
                type="button"
                className="dash-badge-tech-debt"
                data-testid="project-tech-debt-badge"
                title={tp('projects.techDebtBadge', proj.tech_debt_count ?? 0)}
                onClick={(e) => {
                  e.stopPropagation();
                  // 0.8.1 UX fix: also expand the card itself if it's
                  // collapsed. Without this, the badge sets the docAi
                  // tab but the user sees nothing because the card body
                  // is gated on `isOpen` — looked like a broken button.
                  if (!isOpen) onToggleOpen();
                  // Open the docs section and deep-link the viewer to the
                  // tech-debt folder so the user lands one click away from
                  // the items. The viewer auto-selects the first file
                  // under `docs/tech-debt/` on mount.
                  selectDetailView('docs');
                  setExpandedTab('docAi');
                  setDocDeepLink('docs/tech-debt');
                }}
              >
                <AlertTriangle size={9} /> {proj.tech_debt_count} TD
              </button>
            )}
            {/* Audit date — hidden during active audit (#326 / F6) */}
            {!auditActive && driftStatus?.audit_date && (
              <span className="dash-audit-date">
                {/* 0.8.4 (#324 / F4) — locale-aware format so the FR
                   user reads "15 mai 2026" and the EN user reads
                   "May 15, 2026" — pre-fix this used the browser's
                   raw `toLocaleDateString()` (no locale arg) which
                   produced US "5/15/2026" inside a FR app. */}
                {t('audit.auditDate', new Date(driftStatus.audit_date).toLocaleDateString(locale, { day: '2-digit', month: 'short', year: 'numeric' }))}
              </span>
            )}
              </div>
            </details>
          </div>
          <div className="dash-proj-path">{proj.path}</div>
        </div>
        <div className={`dash-proj-meta${isMobile ? ' flex-wrap' : ''}`}>
          <span className={`dash-meta-item ${projMcps.length <= 5 ? 'mcp-load-ok' : projMcps.length <= 10 ? 'mcp-load-warn' : 'mcp-load-danger'}`} title={projMcps.length <= 5 ? t('mcp.mcpLoadOk') : projMcps.length <= 10 ? t('mcp.mcpLoadWarn') : t('mcp.mcpLoadDanger')}><Puzzle size={12} /> {projMcps.length}</span>
          <span className="dash-meta-item"><MessageSquare size={12} /> {projDiscussions.length}</span>
        </div>
      </div>}

      <RevalidateAudit
        gateLaunch={templateMerge.gateLaunch}
        project={proj}
        auditActive={auditActive}
        agent={selectedAuditAgent}
        tier={selectedAuditTier}
        connectionId={selectedAuditConnectionId}
        model={selectedAuditModel}
        toast={toast}
        onRefetch={() => { onRefetch(); setDocStateReload(value => value + 1); }}
        onRefetchDrift={(projectId) => { onRefetchDrift(projectId); setDocStateReload(value => value + 1); }}
        onOpenDiscussion={onOpenDiscussion}
        open={verifyDocsOpen}
        onOpenChange={setVerifyDocsOpen}
        hideTrigger
        {...(driftStatus === undefined ? {} : { drift: driftStatus })}
        reconfirmCount={docProvenanceCount}
        docStateGap={docStateGap}
        onUpdateStale={(steps) => { setVerifyDocsOpen(false); void startPartialAudit(steps); }}
        onAcknowledgeStale={() => { if (driftStatus) void acknowledgeDrift(driftStatus); }}
        driftAcking={driftAcking}
        onFillPlaceholders={(steps) => { setVerifyDocsOpen(false); void startPartialAudit(steps); }}
        onReconfirm={() => { setVerifyDocsOpen(false); setReconfirmOpen(true); }}
        onFullAudit={() => {
          setVerifyDocsOpen(false);
          void templateMerge.gateLaunch(() => void handleFullAudit({ fresh: true }));
        }}
      />

      <DocReconfirm
        project={proj}
        auditActive={auditActive}
        toast={toast}
        open={reconfirmOpen}
        onOpenChange={setReconfirmOpen}
        hideTrigger
        onChanged={() => setDocStateReload(value => value + 1)}
      />

      {/* Remap banner — always visible (even on a collapsed card) when the
          project directory no longer resolves on disk. Lets the operator
          re-point the project after a cross-OS import without expanding it. */}
      {proj.path_exists === false && (
        <div
          className="dash-remap-banner"
          data-testid={`remap-banner-${proj.id}`}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="dash-remap-icon" aria-hidden="true"><AlertTriangle size={16} /></div>
          <div className="dash-remap-content">
            <div className="dash-remap-title">{t('projects.remap.title')}</div>
            <div className="dash-remap-desc">{t('projects.remap.desc', proj.path)}</div>
            <div className="dash-remap-form">
              <input
                className="dash-remap-input"
                type="text"
                value={remapValue}
                placeholder={proj.repo_url ? t('projects.remap.placeholderWithClone') : t('projects.remap.placeholder')}
                onChange={(e) => { setRemapValue(e.target.value); if (remapError) setRemapError(null); }}
                onKeyDown={(e) => { if (e.key === 'Enter') handleRemap(); }}
                disabled={remapping || cloning}
                aria-label={t('projects.remap.title')}
              />
              <button
                type="button"
                className="dash-remap-btn"
                onClick={handleRemap}
                disabled={remapping || cloning || !remapValue.trim()}
              >
                {remapping
                  ? <><Loader2 size={12} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.remap.busy')}</>
                  : t('projects.remap.cta')}
              </button>
            </div>
            {/* Clone-and-remap — only when the project has a known repo URL.
                Re-clones the repo locally (using the linked Git credentials)
                and re-points the project at the clone, then re-syncs its
                plugins + skills. The remap input above doubles as an optional
                target parent directory. */}
            {proj.repo_url && (
              <div className="dash-remap-clone">
                <button
                  type="button"
                  className="dash-remap-clone-btn"
                  onClick={handleCloneRemap}
                  disabled={remapping || cloning}
                  title={t('projects.remap.cloneHint', proj.repo_url)}
                >
                  {cloning
                    ? <><Loader2 size={12} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.remap.cloneBusy')}</>
                    : <><DownloadCloud size={12} /> {t('projects.remap.cloneCta')}</>}
                </button>
                <span className="dash-remap-clone-from">{proj.repo_url}</span>
              </div>
            )}
            {remapError && (
              <div className="dash-remap-error" role="alert">
                <AlertTriangle size={11} /> {remapError}
              </div>
            )}
          </div>
        </div>
      )}

      {proj.path_exists !== false && projectReadOnly && (
        <div
          className="dash-write-access-banner"
          data-testid={`write-access-banner-${proj.id}`}
          onClick={(event) => event.stopPropagation()}
        >
          <div className="dash-remap-icon" aria-hidden="true"><AlertTriangle size={16} /></div>
          <div className="dash-remap-content">
            <div className="dash-remap-title">{t('projects.writeAccess.readOnlyTitle')}</div>
            <div className="dash-remap-desc">{t('projects.writeAccess.readOnlyDesc', proj.path)}</div>
            <div className="dash-write-access-actions">
              {primaryWritableRoot && (
                <CopyButton
                  form="text"
                  size="sm"
                  label={t('projects.writeAccess.copyMove')}
                  text={`mv "${proj.path}" "${primaryWritableRoot}/"`}
                />
              )}
              <CopyButton
                form="text"
                size="sm"
                label={t('projects.writeAccess.copyExtra')}
                text={`KRONN_EXTRA_REPOS=${projectParent}`}
              />
            </div>
            <div className="dash-write-access-restart">{t('projects.writeAccess.restart')}</div>
          </div>
        </div>
      )}

      {isOpen && (
        <div
          className="dash-card-body"
          data-detail-mode={detailMode}
          data-detail-view={detailView}
          onClick={(e) => e.stopPropagation()}
        >
          {detailMode && (
            <section className="project-detail-overview" data-testid="project-detail-overview">
              <div className="project-overview-context">
                <div>
                  <span>{t('projects.master.overview.updated')}</span>
                  <strong>{new Date(proj.updated_at).toLocaleDateString(locale, { day: '2-digit', month: 'short', year: 'numeric' })}</strong>
                </div>
                <div>
                  <span>{t('projects.master.overview.audit')}</span>
                  <strong>{driftStatus?.audit_date
                    ? new Date(driftStatus.audit_date).toLocaleDateString(locale, { day: '2-digit', month: 'short', year: 'numeric' })
                    : t('projects.master.overview.never')}</strong>
                </div>
                <div>
                  <span>{t('projects.master.overview.repository')}</span>
                  <strong>{proj.repo_url ? t('projects.master.overview.linked') : t('projects.master.overview.local')}</strong>
                </div>
              </div>
              <section className="project-context-audit" data-testid="project-context-audit">
                <header>
                  <div>
                    <span className="project-overview-repository-icon" aria-hidden="true">
                      <Cpu size={17} />
                    </span>
                    <div>
                      <strong>{t('projects.contextAudit.title')}</strong>
                      <small>{t('projects.contextAudit.subtitle')}</small>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="project-context-audit-refresh"
                    onClick={() => void refreshContextAudit()}
                    disabled={contextAuditLoading}
                    aria-label={t('projects.contextAudit.refresh')}
                    title={t('projects.contextAudit.refresh')}
                  >
                    <RefreshCw size={14} className={contextAuditLoading ? 'spin' : undefined} />
                  </button>
                </header>
                {contextAuditError ? (
                  <p className="project-context-audit-error">
                    <AlertTriangle size={13} /> {refusalWithFallback(contextAuditError.cause, t, t('projects.contextAudit.unavailable'))}
                  </p>
                ) : auditEvidence && contextAudit ? (
                  <>
                    <div className="project-context-audit-evidence" data-kind={auditEvidence.kind}>
                      <div>
                        {auditEvidence.kind === 'kronn_audit' || auditEvidence.kind === 'legacy_evidence'
                          || auditEvidence.kind === 'recorded_run'
                          ? <ShieldCheck size={15} />
                          : auditEvidence.kind === 'human_attestation'
                            ? <Check size={15} />
                            : <AlertTriangle size={15} />}
                        <p>
                          <strong>{t(`projects.contextAudit.evidence.${auditEvidence.kind}`)}</strong>
                          <span>{t(`projects.contextAudit.evidence.${auditEvidence.kind}.help`)}</span>
                        </p>
                      </div>
                      {auditEvidence.kind === 'missing_evidence' && (
                        <button
                          type="button"
                          className="project-context-audit-attest"
                          onClick={() => void attestExistingDocumentation()}
                          disabled={attestingDocumentation}
                        >
                          {attestingDocumentation
                            ? <Loader2 size={12} className="spin" />
                            : <Check size={12} aria-hidden="true" />}
                          {t('projects.contextAudit.attest')}
                        </button>
                      )}
                    </div>
                    {auditEvidence.state_in_history && (
                      <div className="project-context-audit-evidence" data-kind="state_in_history" data-testid="project-audit-state-history">
                        <div>
                          <History size={15} />
                          <p>
                            <strong>{t('projects.contextAudit.history.found')}</strong>
                            <span>
                              <code>{auditEvidence.state_in_history.commit.slice(0, 10)}</code>
                              {' · '}{auditEvidence.state_in_history.committed_at.slice(0, 10)}
                              {' · '}{auditEvidence.state_in_history.branches.join(', ') || t('projects.contextAudit.history.noBranch')}
                            </span>
                          </p>
                        </div>
                        <button
                          type="button"
                          className="project-context-audit-attest"
                          onClick={() => void restoreAuditStateFromHistory()}
                          disabled={restoringAuditState}
                        >
                          {restoringAuditState
                            ? <Loader2 size={12} className="spin" />
                            : <RotateCcw size={12} aria-hidden="true" />}
                          {t('projects.contextAudit.history.restore')}
                        </button>
                      </div>
                    )}
                    <div
                      className="project-context-audit-summary"
                      data-tone={hasContextDriftSignals ? 'warning' : 'success'}
                    >
                      {hasContextDriftSignals
                        ? <AlertTriangle size={15} />
                        : <Check size={15} />}
                      <p>
                        {contextAudit.drift === null ? (
                          <>
                            <strong>{t('projects.contextAudit.baselineCreatedTitle')}</strong>
                            <span>{t('projects.contextAudit.baselineCreated')}</span>
                          </>
                        ) : hasContextDriftSignals ? (
                          <>
                            <span className="project-context-audit-summary-title">
                              <strong>{contextSignalSummaries[0]}</strong>
                              {contextGrowthCount > 0 && (
                                <button
                                  type="button"
                                  className="project-context-audit-why-toggle"
                                  aria-label={t('projects.contextAudit.whyTitle')}
                                  title={t('projects.contextAudit.whyTitle')}
                                  aria-expanded={contextAuditWhyOpen}
                                  aria-controls={contextAuditWhyId}
                                  onClick={() => setContextAuditWhyOpen(open => !open)}
                                >
                                  <CircleHelp size={13} aria-hidden="true" />
                                </button>
                              )}
                            </span>
                            {contextGrowthCount > 0 && contextAuditWhyOpen && (
                              <span id={contextAuditWhyId} className="project-context-audit-why">
                                {t('projects.contextAudit.whyHelp')}
                              </span>
                            )}
                            {contextGrowthCount > 0 && (
                              <span>{t('projects.contextAudit.growthHelp')}</span>
                            )}
                            {contextSignalSummaries.slice(1).map(summary => (
                              <span key={summary}>{summary}</span>
                            ))}
                          </>
                        ) : (
                          <>
                            <strong>{t('projects.contextAudit.stableTitle')}</strong>
                            <span>{t('projects.contextAudit.stable')}</span>
                          </>
                        )}
                      </p>
                      <button
                        type="button"
                        className="project-context-audit-details-toggle"
                        aria-expanded={contextAuditDetailsOpen}
                        aria-controls={contextAuditDetailsId}
                        onClick={() => setContextAuditDetailsOpen(open => !open)}
                      >
                        {t(contextAuditDetailsOpen
                          ? 'projects.contextAudit.hideDetails'
                          : 'projects.contextAudit.showDetails')}
                        <ChevronDown size={13} aria-hidden="true" />
                      </button>
                    </div>
                    {contextAuditDetailsOpen && (
                      <div id={contextAuditDetailsId} className="project-context-audit-details">
                        <p className="project-context-audit-paths">
                          {t('projects.contextAudit.paths', auditEvidence.state_file, auditEvidence.runtime_workspace)}
                        </p>
                        {auditEvidence.audit_runs > 0 && (
                          <div className="project-context-audit-reliability">
                            <span>{tp('projects.contextAudit.runs', auditEvidence.audit_runs)}</span>
                            <span data-warning={auditEvidence.interrupted_runs > 0}>
                              {tp('projects.contextAudit.interruptions', auditEvidence.interrupted_runs, auditEvidence.interruption_rate_percent.toFixed(1))}
                            </span>
                            {auditEvidence.resumable_after_step !== null && (
                              <span data-tone="success">
                                {t('projects.contextAudit.resume', auditEvidence.resumable_after_step + 1)}
                              </span>
                            )}
                          </div>
                        )}
                        {contextAudit.drift && hasContextDriftSignals && (
                          <div className="project-context-audit-signals">
                            {contextAudit.drift.paid_agent_growth.map(growth => (
                              <div key={growth.agent} data-tone="warning">
                                <AlertTriangle size={13} />
                                <span>
                                  {t(
                                    'projects.contextAudit.paidGrowth',
                                    growth.agent,
                                    growth.delta_bytes,
                                    growth.current_bytes,
                                  )}
                                </span>
                              </div>
                            ))}
                            {contextAudit.drift.newly_broken_routes.map(route => (
                              <div key={`broken-${route}`} data-tone="error">
                                <AlertTriangle size={13} />
                                <span>{t('projects.contextAudit.brokenRoute', route)}</span>
                              </div>
                            ))}
                            {contextAudit.drift.unused_files.map(path => (
                              <div key={`unused-${path}`} data-tone="warning">
                                <FileText size={13} />
                                <span>{t('projects.contextAudit.orphanFile', path)}</span>
                              </div>
                            ))}
                            <button
                              type="button"
                              className="project-context-audit-accept"
                              onClick={() => void acceptCurrentContextBaseline()}
                              disabled={acceptingContextBaseline}
                              title={t('projects.contextAudit.acceptBaselineHelp')}
                            >
                              {acceptingContextBaseline
                                ? <Loader2 size={12} className="spin" />
                                : <Check size={12} aria-hidden="true" />}
                              {t('projects.contextAudit.acceptBaseline')}
                            </button>
                          </div>
                        )}
                      </div>
                    )}
                  </>
                ) : (
                  <p className="project-context-audit-loading">
                    <Loader2 size={13} className="spin" /> {t('projects.contextAudit.loading')}
                  </p>
                )}
              </section>
              <ProjectGitBlock
                projectId={proj.id}
                repoUrl={proj.repo_url ?? null}
                enabled={detailMode && isOpen && detailView === 'overview' && proj.path_exists !== false}
              />
              <ProjectGithubRow
                projectId={proj.id}
                enabled={detailMode && isOpen && detailView === 'overview'}
              />
              <ProjectDependenciesBlock
                projectId={proj.id}
                enabled={detailMode && isOpen && detailView === 'overview' && proj.path_exists !== false}
              />
              {/* KT-2321 — every tile is a count and its noun (« Aucune … » at zero). The views
                  with nothing to count (audit, docs, code) are the tab bar's: no tile repeats them. */}
              <div className="project-overview-grid" data-testid="project-overview-tiles">
                <button type="button" {...newTabClickProps(projectPath(proj.id, { view: 'discussions' }))} onClick={() => selectDetailView('discussions')}>
                  <MessageSquare size={16} />
                  <strong>
                    {projDiscussions.length === 0
                      ? t('projects.master.overview.tile.discussions.none')
                      : tp('projects.master.overview.tile.discussions', projDiscussions.length)}
                  </strong>
                </button>
                <button type="button" {...newTabClickProps(projectPath(proj.id, { view: 'tasks' }))} onClick={() => selectDetailView('tasks')}>
                  <ListTodo size={16} />
                  <strong>
                    {projectTaskCount === null
                      ? t('projects.master.tab.tasks')
                      : projectTaskCount === 0
                        ? t('projects.master.overview.tile.tasks.none')
                        : tp('projects.master.overview.tile.tasks', projectTaskCount)}
                  </strong>
                </button>
                <button
                  type="button"
                  {...newTabClickProps(pluginsPath(proj.id))}
                  onClick={() => onNavigate(`mcps-project:${proj.id}`)}
                  data-testid="project-linked-mcps"
                >
                  <Puzzle size={16} />
                  <strong>
                    {projMcps.length === 0
                      ? t('projects.master.overview.tile.plugins.none')
                      : tp('projects.master.overview.tile.plugins', projMcps.length)}
                  </strong>
                </button>
                <button type="button" onClick={() => {
                  rememberProjectRepositoryResourcesTab('automation');
                  chooseResourcesView('repository');
                  selectDetailView('resources');
                }}>
                  <Workflow size={16} />
                  <strong>
                    {projWorkflows.length === 0
                      ? t('projects.master.overview.tile.workflows.none')
                      : tp('projects.master.overview.tile.workflows', projWorkflows.length)}
                  </strong>
                </button>
                <button type="button" onClick={() => {
                  // The skills that apply, with their origin (KT-1924).
                  rememberProjectRepositoryResourcesTab('skills');
                  chooseResourcesView('applying');
                  selectDetailView('resources');
                }}>
                  <Zap size={16} />
                  <strong>
                    {skillCount === 0
                      ? t('projects.master.overview.tile.skills.none')
                      : tp('projects.master.overview.tile.skills', skillCount)}
                  </strong>
                </button>
                <button
                  type="button"
                  data-tone={techDebtCount > 0 ? 'warning' : undefined}
                  onClick={() => {
                    selectDetailView('docs');
                    setExpandedTab('docAi');
                    if (techDebtCount > 0) setDocDeepLink('docs/tech-debt');
                  }}
                >
                  <AlertTriangle size={16} />
                  <strong>
                    {techDebtCount === 0
                      ? t('projects.master.overview.tile.techDebt.none')
                      : tp('projects.master.overview.tile.techDebt', techDebtCount)}
                  </strong>
                </button>
                <button
                  type="button"
                  data-tone={(staleCount ?? 0) > 0 ? 'warning' : undefined}
                  {...newTabClickProps(projectPath(proj.id, { view: 'audit' }))}
                  onClick={() => selectDetailView('audit')}
                >
                  <RefreshCw size={16} />
                  <strong>
                    {staleCount === null
                      ? t('projects.master.overview.stale')
                      : staleCount === 0
                        ? t('projects.master.overview.tile.stale.none')
                        : tp('projects.master.overview.tile.stale', staleCount)}
                  </strong>
                </button>
              </div>
              <TechDebtBlock
                project={proj}
                auditActive={auditActive}
                agents={agents}
                {...(modelTiers === undefined ? {} : { modelTiers })}
                toast={toast}
                onOpenDiscussion={onOpenDiscussion}
                onNavigate={onNavigate}
                onRefetch={onRefetch}
              />
              <section
                id={`project-linked-repos-${proj.id}`}
                className="project-overview-linked-repos"
                data-testid="project-overview-linked-repos"
              >
                <div className="project-overview-linked-repos-title">
                  <FolderInput size={15} />
                  <strong>{t('linkedRepos.title')}</strong>
                  <span>{(proj.linked_repos ?? []).length}</span>
                </div>
                <ProjectLinkedRepos
                  projectId={proj.id}
                  currentRepos={proj.linked_repos ?? []}
                  onUpdate={onRefetch}
                />
              </section>
              <ProjectAgentFilesSetting projectId={proj.id} t={t} />
              <ProjectValidationsAccessSetting projectId={proj.id} t={t} />
              <ProjectCommitPolicySetting projectId={proj.id} t={t} />
              <ProjectLaneSeedsSetting projectId={proj.id} t={t} />
              <ProjectLaneWarmSetting projectId={proj.id} t={t} />
              <ProjectUserConfigSetting projectId={proj.id} t={t} />
              <ProjectDocsLocationSetting projectId={proj.id} t={t} />
            </section>
          )}
          {detailMode && detailView === 'code' && (
            <section className="project-detail-section project-detail-source" data-project-view="code">
              <ProjectCodePanel
                key={`${proj.id}:${gitRevision}`}
                projectId={proj.id}
                initialPath={codeInitialPath}
                initialLine={codeInitialLine}
                onPathChange={followCodeFile}
              />
            </section>
          )}
          {detailMode && detailView === 'docker' && (
            <section className="project-detail-section project-detail-docker" data-project-view="docker">
              <ProjectDockerPanel
                projectId={proj.id}
                toast={toast}
                onRunningChange={reportDockerRunning}
                onOpenConfig={(path) => openCodeFile(path)}
              />
            </section>
          )}
          {detailMode && detailView === 'git' && (
            <section className="project-detail-section project-detail-git" data-project-view="git">
              <ProjectGitPanel
                projectId={proj.id}
                onBranchChanged={() => {
                  setGitRevision(revision => revision + 1);
                  invalidateCachedResource(projectGitCacheKey(proj.id));
                  onRefetch();
                }}
              />
            </section>
          )}
          {detailMode && detailView === 'assets' && (
            <section className="project-detail-section" data-project-view="assets">
              <AssetLibrary projectId={proj.id} projects={allProjects} toast={toast} />
            </section>
          )}
          {detailMode && detailView === 'resources' && (
            <>
              {/* KT-1924 — the instructions that apply, read-only (managed in
                  Automation › « Consignes des agents »), then the repository's
                  own resources and their sync. The repository panel stays
                  mounted: it reports what needs attention on the tab. */}
              <Tabs
                className="project-instructions-views"
                label={t('projects.master.tab.resources')}
                size="sm"
                value={resourcesView}
                onChange={id => chooseResourcesView(id === 'repository' ? 'repository' : 'applying')}
                tabs={[
                  { id: 'applying', label: t('projects.instructions.applying') },
                  { id: 'repository', label: t('projects.instructions.inRepository') },
                ]}
              />
              {resourcesView === 'applying' && (
                <ProjectInstructionsPanel project={proj} onManage={() => onNavigate(`instructions:${proj.id}`)} />
              )}
              <div hidden={resourcesView !== 'repository'}>
                <ProjectRepositoryResourcesPanel
                  projectId={proj.id}
                  onImportWorkflowBundle={origin => onNavigate(`import-workflow-bundle:${JSON.stringify(origin)}`)}
                  onOpenBundleCopy={bundle => {
                    if (bundle.target_id) onNavigate(`${bundle.kind === 'workflow' ? 'workflow' : 'live-page'}:${bundle.target_id}`);
                  }}
                  onAttentionChange={reportResourcesAttention}
                  onOpenGit={() => selectDetailView('git')}
                  onAddKey={() => onNavigate('mcps')}
                />
              </div>
            </>
          )}
          {detailMode && detailView === 'tasks' && (
            <section className="project-detail-section" data-project-view="tasks">
              <ProjectTasksPanel
                projectId={proj.id}
                onOpenPlanning={(taskId) =>
                  onNavigate(taskId ? `planning:${taskId}` : 'planning')
                }
                onCountChange={setProjectTaskCount}
                toast={toast}
              />
            </section>
          )}
          {/* Docs migration banner — shown only on projects still using
              the legacy `ai/index.md` layout. Disappears the next time
              the project list is fetched after a successful migration. */}
          {proj.needs_docs_migration && (
            <div
              className="dash-migration-banner"
              data-testid={`migration-banner-${proj.id}`}
              data-state={migrationSuccess ? 'success' : migrating ? 'pending' : 'idle'}
            >
              <div className="dash-migration-icon" aria-hidden="true">
                {migrationSuccess
                  ? <Check size={16} />
                  : <FolderInput size={16} />}
              </div>
              <div className="dash-migration-content">
                <div className="dash-migration-title">{t('migration.title')}</div>
                <div className="dash-migration-desc">{t('migration.desc')}</div>
                <label className="dash-migration-checkbox">
                  <input
                    type="checkbox"
                    checked={migrationCreateSymlink}
                    onChange={e => setMigrationCreateSymlink(e.target.checked)}
                    disabled={migrating || !!migrationSuccess}
                  />
                  <span>{t('migration.symlink')}</span>
                </label>
                {migrationError && (
                  <div className="dash-migration-error" role="alert">
                    <AlertTriangle size={11} /> {migrationError}
                  </div>
                )}
                {migrating && (
                  <div className="dash-migration-progress" role="status">
                    <Loader2 size={11} style={{ animation: 'spin 1s linear infinite' }} />
                    {t('migration.inProgress')}
                  </div>
                )}
                {migrationSuccess && (
                  <div className="dash-migration-success" role="status">
                    <Check size={11} />
                    {tp('migration.successInline', migrationSuccess.filesMoved)}
                  </div>
                )}
              </div>
              <button
                type="button"
                className="dash-migration-btn"
                onClick={handleMigrateDocs}
                disabled={migrating || !!migrationSuccess}
                data-testid={`migrate-docs-btn-${proj.id}`}
              >
                {migrating
                  ? <Loader2 size={11} style={{ animation: 'spin 1s linear infinite' }} />
                  : <Check size={11} />}
                {migrating
                  ? t('migration.ctaPending')
                  : migrationSuccess
                  ? t('migration.ctaDone')
                  : t('migration.cta')}
              </button>
            </div>
          )}

          {/* -- 1. Discussions -- */}
          <div className="dash-section project-detail-section" data-project-view="discussions">
            {recentProjectDiscussions.slice(0, visibleDiscussionCount).map(disc => (
              <div key={disc.id} className="dash-row">
                <div className="relative">
                  <div aria-hidden="true" className="dash-dot" data-on="true" />
                  <span className="dash-sr-only">
                    {t('config.enabled')}
                  </span>
                </div>
                <div className="flex-1 cursor-pointer" {...newTabClickProps(discussionPath(disc.id))} onClick={() => onOpenDiscussion(disc.id)}>
                  <span className="dash-row-disc-title">
                    {isValidationDisc(disc.title) && <ShieldCheck size={10} className="text-accent" />}
                    {disc.title}
                  </span>
                  <span className="dash-row-disc-meta">
                    {unseenBasis(disc)} {t('projects.badge.messages')} · {disc.agent}
                  </span>
                </div>
                <button className="dash-icon-btn" {...newTabClickProps(discussionPath(disc.id))} onClick={() => onOpenDiscussion(disc.id)} aria-label={t('projects.openDiscussion')}>
                  <ChevronRight size={12} />
                </button>
              </div>
            ))}
            {recentProjectDiscussions.length === 0 && (
              <div className="dash-empty">{t('projects.master.discussions.empty')}</div>
            )}
            <div className="project-discussion-actions">
              {visibleDiscussionCount < recentProjectDiscussions.length && (
                <div
                  className="project-discussions-load-more"
                  onClick={event => {
                    if ((event.target as HTMLElement).closest('select')) return;
                    setVisibleDiscussionCount(count => (
                      discussionLoadAmount === 'all'
                        ? recentProjectDiscussions.length
                        : Math.min(
                          recentProjectDiscussions.length,
                          count + Number(discussionLoadAmount),
                        )
                    ));
                  }}
                >
                  <button type="button" className="project-discussions-load-action">
                    <ChevronDown size={12} />
                    {t('projects.master.discussions.loadPrefix')}
                  </button>
                  <select
                    className="project-discussions-load-select"
                    value={discussionLoadAmount}
                    onChange={event => {
                      setDiscussionLoadAmount(event.target.value as typeof discussionLoadAmount);
                    }}
                    aria-label={t('projects.master.discussions.loadAmountLabel')}
                  >
                    <option value="10">10</option>
                    <option value="50">50</option>
                    <option value="all">{t('projects.master.discussions.loadAll')}</option>
                  </select>
                  <span>{t('projects.master.discussions.loadSuffix')}</span>
                </div>
              )}
              <Button
                variant="primary"
                className="project-new-discussion"
                icon={<Plus size={14} />}
                onClick={() => { onSetDiscPrefill({ projectId: proj.id, title: '', prompt: '' }); onNavigate('discussions'); }}
              >
                {t('disc.newTitle')}
              </Button>
            </div>
          </div>

          {/* -- 2. Project documentation --
              0.8.1 UX: shown at every audit_status (not just Validated)
              so users can browse the partial doc, get oriented, and see
              the next step via the contextual banner below. Empty
              projects (NoTemplate) show just the banner with a CTA. */}
          {(() => {
            // Build the state-aware banner. Drives the user from the
            // current audit_status to the next action without leaving
            // the docs context.
            let banner: React.ReactNode = null;
            const status = proj.audit_status;
            // 0.8.3 UX — when an audit is RUNNING, override the static
            // CTA banners with a live "building in progress" notice so
            // the user understands why they're seeing template
            // placeholders instead of filled docs. Without this, the
            // banner would still say "Lance un audit IA pour…" which
            // is contradictory mid-audit. Takes priority over the
            // status-based branches below.
            if (auditActive) {
              banner = (
                <div className="dash-doc-banner dash-doc-banner-info">
                  <Loader2 size={11} style={{ animation: 'spin 1s linear infinite' }} />
                  <span>{t('projects.docAi.banner.auditRunning')}</span>
                </div>
              );
            } else if (status === 'NoTemplate' || status === 'TemplateInstalled') {
              banner = (
                <div className="dash-doc-banner dash-doc-banner-info">
                  <Cpu size={11} />
                  <span>{t('projects.docAi.banner.runAudit')}</span>
                </div>
              );
            } else if (status === 'Bootstrapped') {
              banner = (
                <div className="dash-doc-banner dash-doc-banner-info">
                  <Cpu size={11} />
                  <span>{t('projects.docAi.banner.bootstrapDone')}</span>
                </div>
              );
            } else if (status === 'Audited') {
              banner = (
                <div className="dash-doc-banner dash-doc-banner-warn">
                  <ShieldCheck size={11} />
                  <span>{t('projects.docAi.banner.validate')}</span>
                </div>
              );
            }
            return (
              <div className="dash-section project-detail-section" data-project-view="docs">
                {!detailMode && (
                  <button className="dash-collapsible-header" onClick={() => toggleSection('docAi')} aria-expanded={isSectionOpen('docAi')}>
                    {isSectionOpen('docAi') ? <ChevronDown size={12} className="flex-shrink-0" /> : <ChevronRight size={12} className="flex-shrink-0" />}
                    <BookOpen size={14} /> <span className="dash-section-title">{t('projects.docAi')}</span>
                  </button>
                )}
                {(detailMode ? detailView === 'docs' : isSectionOpen('docAi')) && (
                  <>
                  <AiDocViewer
                    projectId={proj.id}
                    {...(docDeepLink === undefined ? {} : { initialExpandFolder: docDeepLink })}
                    banner={banner}
                    staleSections={driftStatus?.stale_sections ?? []}
                    onOpenDocState={() => setVerifyDocsOpen(true)}
                    onDiscussFile={(filePath) => {
                    // Tech-debt files get a resolution-oriented prompt
                    // (asks the agent to plan + execute the fix + update
                    // the TD entry) instead of the generic discuss
                    // template. Keeps both paths in one handler so the
                    // viewer doesn't need to know about the conditional.
                    const isTechDebt =
                      /\/tech-debt\//.test(filePath) &&
                      /\/TD-[^/]+\.md$/.test(filePath);
                    onSetDiscPrefill({
                      projectId: proj.id,
                      title: isTechDebt
                        ? `Fix: ${filePath.split('/').pop()?.replace('.md', '') ?? filePath}`
                        : `Doc: ${filePath.replace('docs/', '').replace('ai/', '')}`,
                      prompt: isTechDebt
                        ? t('projects.docAi.fixThisPrompt', filePath)
                        : t('projects.docAi.discussPrompt', filePath),
                    });
                    onNavigate('discussions');
                  }}
                />
                  </>
              )}
              </div>
            );
          })()}

          {/* -- 6. Audit -- */}
          <div className="dash-section project-detail-section" data-project-view="audit">
            {!detailMode && (
              <button className="dash-collapsible-header" onClick={() => toggleSection('aiContext')} aria-expanded={isSectionOpen('aiContext')}>
                {isSectionOpen('aiContext') ? <ChevronDown size={12} className="flex-shrink-0" /> : <ChevronRight size={12} className="flex-shrink-0" />}
                <FileCode size={14} /> <span className="dash-section-title">{t('projects.aiContext')}</span>
                <span className="dash-count">
                  {proj.audit_status === 'Validated' ? t('projects.status.valid') : validationInProgress ? t('projects.status.validating') : proj.audit_status === 'Audited' ? t('projects.status.auditOk') : proj.audit_status === 'Bootstrapped' ? t('projects.status.bootstrapped') : bootstrapInProgress ? t('projects.status.bootstrapping') : proj.audit_status === 'TemplateInstalled' ? t('projects.status.template') : t('projects.status.none')}
                </span>
              </button>
            )}
            {(detailMode ? detailView === 'audit' : isSectionOpen('aiContext')) && (
              <>
                {bootstrapInProgress && bootstrapDisc && !auditActive && (
                  <div className="dash-audit-pad">
                    <p className="dash-audit-warning">
                      <Loader2 size={11} style={{ animation: 'spin 1s linear infinite' }} /> {t('audit.bootstrapInProgress')}
                    </p>
                    <button
                      className="dash-icon-btn dash-btn-accent-border"
                      {...newTabClickProps(discussionPath(bootstrapDisc.id))}
                      onClick={() => onOpenDiscussion(bootstrapDisc.id)}
                    >
                      <MessageSquare size={12} /> {t('audit.resumeBootstrap')}
                    </button>
                  </div>
                )}

                {proj.audit_status === 'Bootstrapped' && !auditActive && (
                  <div className="dash-audit-pad">
                    <p className="dash-audit-hint-accent">
                      <Rocket size={11} /> {t('audit.bootstrapDone')}
                    </p>
                  </div>
                )}

                {shouldShowTrackerHint && !briefingDone && !auditActive && (
                  <div className="dash-tracker-hint" data-testid="audit-tracker-prerequisite">
                    <span className="dash-tracker-hint-text">
                      💡 {t('audit.trackerHint')}
                    </span>
                    <div className="dash-tracker-hint-actions">
                      <button className="dash-icon-btn" {...newTabClickProps(PAGE_PATHS.mcps)} onClick={() => onNavigate('mcps')}>
                        <Plug size={12} /> {t('audit.trackerHintConfigure')}
                      </button>
                      <button
                        className="dash-icon-btn dash-tracker-hint-dismiss"
                        onClick={dismissTrackerHint}
                        aria-label={t('audit.trackerHintDismiss')}
                        title={t('audit.trackerHintDismiss')}
                      >
                        <X size={12} />
                      </button>
                    </div>
                  </div>
                )}
                {!bootstrapInProgress && !auditActive && (
                  <TemplateMergeOfferSlot offer={templateMerge} projectId={proj.id} />
                )}
                {!bootstrapInProgress && (
                  <AuditTimeline
                    projectId={proj.id}
                    auditStatus={proj.audit_status}
                    agents={agents}
                    selectedAgent={selectedAuditAgent}
                    selectedTier={selectedAuditTier}
                    modelTiers={modelTiers}
                    selectedConnectionId={selectedAuditConnectionId}
                    selectedModel={selectedAuditModel}
                    selectionFromRun={launchFromRun}
                    selectionConnectionGone={launchConnectionGone}
                    onSelect={(agent, tier, connectionId, model) => {
                      setAuditPickTouched(true);
                      setAuditAgentChoice(agent);
                      setAuditTierChoice(tier);
                      setAuditConnectionId(connectionId);
                      setAuditModelChoice(model);
                    }}
                    briefingDone={briefingDone}
                    onBriefingSaved={onRefetch}
                    linkedRepos={proj.linked_repos ?? []}
                    onLinkedReposChange={onRefetch}
                    auditActive={auditActive}
                    liveStep={auditStep}
                    liveTotal={auditTotalSteps}
                    liveFile={auditCurrentFile}
                    liveElapsed={auditStartedAt !== null ? t('audit.elapsed', formatElapsedShort(Math.max(0, auditNow - auditStartedAt))) : null}
                    liveTool={auditCurrentTool}
                    liveStartedAt={auditStartedAt}
                    liveAuditor={auditAuditor}
                    liveToolCalls={auditToolCallCount ?? null}
                    liveActivity={auditRecent}
                    liveStepTokens={auditLastStepTokens}
                    liveStepBreakdown={auditStepBreakdown}
                    liveTotalTokens={auditTotalTokens}
                    onResumeBriefingDiscussion={briefingDisc && !briefingDone
                      ? () => onOpenDiscussion(briefingDisc.id)
                      : null}
                    onCancel={handleCancelAudit}
                    cancelPending={cancelPending}
                    resumable={resumableAudit}
                    resumableUnknown={resumableUnknown}
                    onReloadResumable={() => setResumableReload(n => n + 1)}
                    launchError={auditLaunchError}
                    onDismissLaunchError={() => setAuditLaunchError(null)}
                    onLaunch={() => void templateMerge.gateLaunch(() => void handleFullAudit())}
                    onRetryStep={(step) => void templateMerge.gateLaunch(() => void handleFullAudit({ retrySteps: [step] }))}
                    onRedoSteps={(steps) => void templateMerge.gateLaunch(() => void handleFullAudit({ redoSteps: steps }))}
                    onRelaunchFull={() => void templateMerge.gateLaunch(() => void handleFullAudit({ fresh: true }))}
                    onAcceptStep={async (step, reason, overrideUnsound) => {
                      if (!resumableAudit) return;
                      try {
                        if (overrideUnsound) {
                          await projectsApi.acceptAuditStep(proj.id, resumableAudit.id, step, reason, true);
                        } else {
                          await projectsApi.acceptAuditStep(proj.id, resumableAudit.id, step, reason);
                        }
                        toast(t('audit.stepAccepted', step), 'success');
                        setAuditCompletedTick(n => n + 1);
                      } catch (error) {
                        // The override ask carries a diff the timeline shows
                        // itself: no toast for it (KT-1211).
                        if (!userError(error).includes(OVERRIDE_REQUIRED_PREFIX)) {
                          toast(refusalWithFallback(error, t, userError(error)), 'error');
                        }
                        // The form stays open on its error, with its reason.
                        throw error;
                      }
                    }}
                    onCleanupLease={async () => {
                      try {
                        await projectsApi.auditRunsCleanup();
                        toast(t('auditTimeline.lease.released'), 'success');
                        setAuditCompletedTick(n => n + 1);
                      } catch (error) {
                        toast(refusalWithFallback(error, t, userError(error)), 'error');
                      }
                    }}
                    onReviewDocs={() => setReconfirmOpen(true)}
                    docStateReload={docStateReload}
                    validationInProgress={validationInProgress}
                    onMarkValid={async () => {
                      try {
                        await projectsApi.validateAudit(proj.id);
                        await Promise.all([
                          Promise.resolve(onRefetch()),
                          Promise.resolve(onRefetchDiscussions()),
                        ]);
                        setAuditCompletedTick(n => n + 1);
                        toast(t('audit.done'), 'success');
                        if (detailMode) selectDetailView('audit');
                      } catch (error) {
                        toast(refusalWithFallback(error, t, userError(error)), 'error');
                      }
                    }}
                    onOpenValidation={onOpenDiscussion}
                    techDebtEntry={(
                      <TechDebtTimelineEntry
                        project={proj}
                        auditActive={auditActive}
                        agents={agents}
                        {...(modelTiers === undefined ? {} : { modelTiers })}
                        toast={toast}
                        onOpenDiscussion={onOpenDiscussion}
                        onNavigate={onNavigate}
                        onRefetch={onRefetch}
                        onOpenFile={() => {
                          if (!isOpen) onToggleOpen();
                          selectDetailView('docs');
                          setExpandedTab('docAi');
                          setDocDeepLink('docs/inconsistencies-tech-debt.md');
                        }}
                      />
                    )}
                    onVerifyDocs={() => setVerifyDocsOpen(true)}
                    onVersionValidated={() => {
                      onRefetch();
                      onRefetchDrift(proj.id);
                      setDocStateReload(n => n + 1);
                    }}
                    docStateCounts={docStateCounts}
                    docStateGap={docStateGap ?? 'computing'}
                    refreshTrigger={auditCompletedTick}
                    toast={toast}
                  />
                )}
                {!bootstrapInProgress && !auditActive && (
                  <TemplateUpdateNotice
                    key={proj.id}
                    projectId={proj.id}
                    {...(driftStatus?.template_update === undefined ? {} : { update: driftStatus?.template_update })}
                    onRunSteps={steps => { void startPartialAudit(steps); }}
                    onChanged={() => { onRefetch(); onRefetchDrift(proj.id); }}
                  />
                )}
                {!bootstrapInProgress && !auditActive && proj.audit_status !== 'NoTemplate' && (
                  <details className="audit-tl-fold" data-testid="audit-maintenance">
                    <summary>{t('auditTimeline.maintenance')}</summary>
                    <div className="audit-tl-fold-body">
                  <TemplateReinstall
                    projectId={proj.id}
                    onRunSteps={steps => { void startPartialAudit(steps); }}
                    onChanged={() => { onRefetch(); onRefetchDrift(proj.id); }}
                  />
                    </div>
                  </details>
                )}
                {/* Past runs and their per-step timings, below the current one. */}
                <details className="audit-tl-fold" data-testid="audit-history" open={selectedAuditRunId !== null || undefined}>
                  <summary>{t('auditTimeline.history')}</summary>
                  <div className="audit-tl-fold-body">
                    <AuditRecapPanel
                      projectId={proj.id}
                      refreshTrigger={auditCompletedTick}
                      selectedRunId={selectedAuditRunId}
                      {...(detailMode ? { onOpenHistory: () => sidePanel.open('audits') } : {})}
                    />
                  </div>
                </details>
              </>
            )}
          </div>

        </div>
      )}
    </div>
  );
}
