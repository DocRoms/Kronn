import { Fragment, memo, useState, useRef, useMemo, useEffect, useCallback } from 'react';
import { RunRetentionBanner, RETENTION_FOCUS_TARGET } from '../components/settings/RunRetentionBanner';
import { type BundleImportIntent, automationPath, reviewTargetFromHash, sameAutomationSelection, SHADOW_SECTION_HASH, type AutomationSelection, type AutomationTab, type SelectionReason } from '../lib/routes';
import { writeAutomationLastVisit, type AutomationLastVisit } from '../lib/automationNavigation';
import { externalAgentTargets, unusableExternalAgentTargets } from '../lib/externalAgentIdentity';
import { appendLiveBuffer } from '../lib/workflowUiUtils';
import { AGENT_SETTINGS_ANCHOR, agentBlockText, agentLaunchBlock, quickPromptLaunchRefusal, configRefusalText, runFailureText, workflowLaunchRefusal, type AgentLaunchState } from '../lib/agentLaunch';
import type { ToastOptions } from '../hooks/toastTypes';
import { useIsMobile } from '../hooks/useMediaQuery';
import { usePersistentSidebarOpen } from '../hooks/usePersistentSidebarOpen';
import { guardOpenForms } from '../lib/unsavedForms';
import { useT } from '../lib/I18nContext';
import { isNoOpRun, isWorkflowRunning } from '../lib/runFilters';
import { workflows as workflowsApi, discussions as discussionsApi, quickPrompts as quickPromptsApi, quickApis as quickApisApi, quickExecs as quickExecsApi, mcps as mcpsApi, skills as skillsApi, projects as projectsApi, profiles as profilesApi, directives as directivesApi, externalApi as externalApiConnections, autoTriggersApi } from '../lib/api';
import { sameQuickExecVersion } from '../lib/quickExecActivation';
import { isLocalizedRefusal, localizedRefusal, userError } from '../lib/userError';
import { SaveError } from '../components/SaveError';
import { requireIsolationAndEnable } from '../lib/workflowIsolation';
import { useApi } from '../hooks/useApi';
import { WorkflowReadinessWarnings } from '../components/workflows/ReadinessWarnings';
import { usePollWhileVisible } from '../hooks/usePollWhileVisible';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import type {
  Project, WorkflowSummary, Workflow, WorkflowRun,
  AgentType, AgentsConfig, ModelTier, StepResult, QuickPrompt, CreateQuickPromptRequest,
  QuickApi, CreateQuickApiRequest, QuickExec, CreateQuickExecRequest,
  JsonValue, Skill, CreateSkillRequest, UnsafeExecStep, WorkflowStep, PendingApprovalLine,
  AgentProfile, Directive, CreateProfileRequest, CreateDirectiveRequest, PromptVariable,
} from '../types/generated';
import { DirectiveForm, DirectiveSheet, InstructionTabs, ProfileForm, ProfileSheet } from '../components/AgentInstructionSheets';
import {
  directiveOrigin,
  instructionsProjectFromSearch,
  isInstructionKind,
  readInstructionFavorites,
  writeInstructionFavorites,
  type InstructionKind,
} from '../lib/agentInstructions';
import type { BundleCopyUpdate, ConnectionImportNote, ExportedKind, ImportDropped as ImportDroppedItem, RepositoryBundleOrigin, SkillImportChoice, WorkflowImportPreview } from '../types/generated';
import { SkillImportDecisions } from '../components/SkillImportDecisions';
import { ConnectionImportFollowUps, ConnectionImportRows } from '../components/ConnectionImportRows';
import { connectionChoices, connectionsPending, type ConnectionPicks } from '../lib/connectionImport';
import type { ApiPluginOption } from '../components/workflows/ApiCallStepCard';
import {
  Play, Loader2, ChevronRight, ChevronDown,
  Clock, GitBranch, Zap, Eye, Layers, X, Square, Plus,
  ToggleLeft, ToggleRight, Star, Trash2,
  Upload, Download, AlertTriangle, Workflow as WorkflowIcon,
  PlugZap, MessageSquareText, TerminalSquare, Sparkles, History, Copy, CopyPlus, Circle,
  UserCircle, FileText,
} from 'lucide-react';
import { distinctName } from '../lib/distinctName';
import { WatchStatusLine } from '../components/workflows/WatchStatusLine';
import { QuotaPauseNotice } from '../components/workflows/QuotaPauseControls';
import { useQuotaPausedRuns } from '../hooks/useQuotaPausedRuns';
import { quotaResumeTarget } from '../lib/quotaPause';
import { useWebSocket } from '../hooks/useWebSocket';
import { WorkflowDetail } from '../components/workflows/WorkflowDetail';
import { AutoDisabledReview } from '../components/workflows/AutoDisabledReview';
import { autoDisableReasonKey, localizeAutoDisableSummary } from '../lib/autoDisableReason';
import { WorkflowWizard, type WorkflowWizardSection } from '../components/workflows/WorkflowWizard';
import { agentSettingsForSelection } from '../lib/agentSelection';
import { saveDecisionModel, type DecisionModelChoice } from '../lib/decisionModels';
import { QuickPromptForm } from '../components/workflows/QuickPromptForm';
import { QuickApiForm } from '../components/workflows/QuickApiForm';
import { PendingActivationNotice } from '../components/QuickExecActivation';
import { QuickExecForm } from '../components/workflows/QuickExecForm';
import { SkillForm } from '../components/workflows/SkillForm';
import { SkillCard, SkillSheet } from '../components/SkillSheet';
import { RepositorySkillSheet } from '../components/RepositorySkillSheet';
import { SkillSecuritySection } from '../components/security/SkillSecuritySection';
import { ProvidedVariablesPreview } from '../components/workflows/ProvidedVariablesPreview';
import { PromptVariableInput } from '../components/workflows/PromptVariableInput';
import { promptVariableEffectiveValue } from '../lib/promptVariableControl';
import { RunStatusCard } from '../components/RunStatusCard';
import { QPVersionHistory } from '../components/QPVersionHistory';
import { DetailSidePanel } from '../components/detailPanels';
import { useDetailPanel } from '../components/useDetailPanel';
import QPCardMetricsChip from '../components/QPCardMetricsChip';
import { parseBatchQAItems } from '../components/workflows/parseBatchQAItems';
import { ImportCopyChoice } from '../components/ImportCopyChoice';
import { dataChoices, dataPending, type DataPicks } from '../lib/importData';
import { ImportDataChoices } from '../components/ImportDataChoices';
import { ImportDropped } from '../components/ImportDropped';
import { ImportReadmeNote } from '../components/ImportReadmeNote';
import { ImportScriptFiles } from '../components/ImportScriptFiles';
import { ImportDropzone } from '../components/workflows/ImportDropzone';
import { downloadExport } from '../lib/exportFiles';
import { mergeDeclaredAndDetected } from '../lib/workflowVariables';
import { detectAutomationImport, type AutomationImportKind } from '../lib/automationImport';
import { directiveText, profileText } from '../lib/builtinInstructions';
import { describeRedacted, exportRedactionNotice, redactedFieldsIn } from '../lib/redactedFields';
import { useExportFile, type ExportedFile } from '../hooks/useExportFile';
import { KeptFieldsNote } from '../components/KeptFieldsNote';
import { AGENT_LABELS } from '../lib/constants';
import { AgentSwitchPicker } from '../components/AgentSwitchPicker';
import { isHeavyOutput } from '../lib/heavyOutput';
import { useFormatBytes } from '../hooks/useFormatBytes';
import { quickExecFormatLabel, runStatusLabel, triggerKindLabel } from '../lib/automationLabels';
import { useHeavyOutputThreshold } from '../hooks/useHeavyOutputThreshold';
import type { AgentSwitchTarget } from '../components/AgentSwitchPicker';
import { withOptionalField } from '../lib/withOptionalField';
import type { ShadowEdit } from '../lib/shadowMerge';
import { AgentCompareSelector } from '../components/AgentCompareSelector';
import { defaultCompareTargets, type CompareTarget } from '../lib/compareTargets';
import { CollectionSidebarFooter } from '../components/CollectionSidebarFooter';
import { ListControls } from '../components/ListControls';
import { CopyIdPill } from '../components/CopyIdPill';
import { useConfirm } from '../components/ui/useConfirm';
import { registerLayer } from '../hooks/useDialogFocus';
import { Dialog } from '../components/ui/Dialog';
import { DetailHeader } from '../components/ui/DetailHeader';
import { Button } from '../components/ui/Button';
import { EmptyState } from '../components/ui/EmptyState';
import { IconButton } from '../components/ui/IconButton';
import { deleteAllRunsConfirmation, deleteRunConfirmation, workflowDeleteImpact } from '../lib/stepArtifacts';
import { ContextHelp } from '../components/ContextHelp';
import { LoadFailedNotice } from '../components/LoadFailedNotice';
import { CollectionShell, type CollectionFilterGroup, type CollectionMenuAction, type CollectionSectionsContext } from '../components/CollectionShell';
import { useCollectionView } from '../hooks/useCollectionView';
import type { CollectionRowModel } from '../components/CollectionRow';
import type { CollectionSection } from '../components/CollectionSection';
import {
  SKILL_UPDATED_AT,
  automationSkillEntries,
  isRepositorySkillId,
  type AutomationSkillEntry,
  type RepositorySkillOrigin,
} from '../lib/automationSkills';
import { catalogSkillTraits, groupSkills, skillGroupLabelKey } from '../lib/skillGroups';
import {
  AUTOMATION_GROUP_BYS,
  AUTOMATION_KIND_FILTERS,
  AUTOMATION_KIND_LABEL_KEYS,
  AUTOMATION_NO_PROJECT,
  countAutomationKinds,
  countAutomationProjects,
  groupAutomations,
  matchesAutomationFilters,
  type AutomationFilters,
  type AutomationGroupBy,
  type AutomationKindFilter,
} from '../lib/automationFilters';
import {
  readAutomationGroupBy,
  readAutomationLastOpened,
  withAutomationOpened,
  writeAutomationGroupBy,
  writeAutomationLastOpened,
  type AutomationLastOpened,
} from '../lib/automationSidebarPrefs';
import {
  sortAutomationResources,
  sortQuickApis,
  sortQuickPrompts,
  type AutomationSort,
  type QuickApiSort,
  type QuickPromptSort,
} from '../lib/automationSort';
import './DiscussionsPage.css';
import './WorkflowsPage.css';
import { LoadingState } from '../components/LoadingState';
import { safeSetItem } from '../lib/safeStorage';
import { DEFAULT_SKILL_ICON, skillIcon } from '../lib/skillIcon';
import { isStrongDeclined } from '../lib/strongConfirm';
import { ApiRequestError } from '../lib/apiRequestError';
import { approveShownLines } from '../lib/approveShownLines';

type AutomationResource = {
  id: string;
  resourceId: string;
  kind: AutomationTab;
  name: string;
  projectId: string | null;
  /** Skills only: every project that uses the skill (empty: "No project"). */
  projectIds?: string[];
  /** Skills only: used by no project. Kept out of the list until asked for. */
  available?: boolean;
  /** Skills only: set for a skill only a project's repository holds. */
  repository?: RepositorySkillOrigin;
  pinned: boolean;
  searchText: string;
  meta: string;
  icon: string;
  updatedAt: string;
  /** Epoch ms of the last opening from this sidebar; null: not lately. */
  lastOpenedAt: number | null;
  workflow?: WorkflowSummary;
  quickApi?: QuickApi;
  quickPrompt?: QuickPrompt;
  quickExec?: QuickExec;
  skill?: Skill;
  profile?: AgentProfile;
  directive?: Directive;
};

const AUTOMATION_COLLAPSED_STORAGE_KEY = 'kronn:automationCollapsedSections';
const AVAILABLE_SKILLS_SECTION = 'skills:available';

const AUTOMATION_GROUP_BY_LABEL_KEYS = {
  kind: 'automation.groupBy.kind',
  project: 'automation.groupBy.project',
  none: 'automation.groupBy.none',
} as const satisfies Record<AutomationGroupBy, string>;

const AUTOMATION_SORT_LABEL_KEYS = [
  ['name', 'automation.sort.name'],
  ['updated', 'automation.sort.updated'],
  ['opened', 'automation.sort.opened'],
] as const satisfies ReadonlyArray<readonly [AutomationSort, string]>;

const AUTOMATION_KIND_ICONS = {
  workflows: WorkflowIcon,
  quickPrompts: MessageSquareText,
  quickApis: PlugZap,
  quickExecs: TerminalSquare,
  skills: Sparkles,
  profiles: UserCircle,
  directives: FileText,
} as const satisfies Record<AutomationTab, unknown>;

// KT-2326 — the kinds a user can leave empty (skills, profiles and directives
// ship built-ins): an empty one keeps its section and its own empty state.
const EMPTY_KIND_TEXT = {
  workflows: { title: 'automation.kindEmpty.workflows', hint: 'wf.newHint', create: 'wf.new' },
  quickPrompts: { title: 'automation.kindEmpty.quickPrompts', hint: 'qp.emptyHint', create: 'qp.new' },
  quickApis: { title: 'automation.kindEmpty.quickApis', hint: 'qa.emptyHint', create: 'qa.new' },
  quickExecs: { title: 'automation.kindEmpty.quickExecs', hint: 'qe.formHint', create: 'qe.new' },
} as const;
type EmptyableKind = keyof typeof EMPTY_KIND_TEXT;

// KT-2329 — an imported file named as an existing resource of its kind.
const IMPORT_NAME_TAKEN = {
  workflow: 'imp.nameTaken', qp: 'imp.nameTakenQp', qa: 'imp.nameTakenQa', qe: 'imp.nameTakenQe',
} as const satisfies Record<AutomationImportKind, string>;
const IMPORT_NAME_LABEL = {
  workflow: 'imp.importName', qp: 'imp.importNameQp', qa: 'imp.importNameQa', qe: 'imp.importNameQe',
} as const satisfies Record<AutomationImportKind, string>;
const isEmptyableKind = (kind: AutomationTab): kind is EmptyableKind => kind in EMPTY_KIND_TEXT;

function readCollapsedAutomationSections(): Set<string> {
  try {
    const parsed = JSON.parse(
      localStorage.getItem(AUTOMATION_COLLAPSED_STORAGE_KEY) ?? '[]',
    ) as unknown;
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((value): value is string => typeof value === 'string'));
  } catch {
    return new Set();
  }
}

/** The dot of a project group: one colour per project, kept across sessions
 *  (derived from its id, as the organisation colours of the project tree are). */
function projectDotColor(projectId: string | null): string {
  if (!projectId) return 'var(--kr-text-dim)';
  const hue = [...projectId].reduce((hash, char) => (hash * 31 + char.charCodeAt(0)) % 360, 0);
  return `hsl(${hue}, 50%, 60%)`;
}

/** What the import drawer shows of a workflow export before it is imported. */
function workflowImportPreview(parsed: unknown) {
  // The file is untrusted (a repository bundle, a download): each field is
  // read only when it has the expected shape.
  const env = (parsed ?? {}) as { workflow?: unknown; referenced_quick_prompts?: unknown };
  const workflow = (env.workflow && typeof env.workflow === 'object' ? env.workflow : {}) as {
    name?: unknown; steps?: unknown; trigger?: unknown; exec_allowlist?: unknown;
  };
  const text = (value: unknown) => (typeof value === 'string' ? value : undefined);
  const steps = Array.isArray(workflow.steps) ? workflow.steps as { step_type?: { type?: unknown } }[] : [];
  const trigger = (workflow.trigger && typeof workflow.trigger === 'object' ? workflow.trigger : {}) as { type?: unknown; schedule?: unknown };
  const triggerKind = text(trigger.type);
  const triggerSchedule = text(trigger.schedule);
  return {
    name: text(workflow.name) ?? '?',
    stepCount: steps.length,
    qpVarsCount: Array.isArray(env.referenced_quick_prompts) ? env.referenced_quick_prompts.length : 0,
    ...(triggerKind === undefined ? {} : { triggerKind }),
    ...(triggerSchedule === undefined ? {} : { triggerSchedule }),
    execSteps: steps.filter(step => step?.step_type?.type === 'Exec').length,
    execAllowlist: Array.isArray(workflow.exec_allowlist) ? workflow.exec_allowlist.filter((item): item is string => typeof item === 'string') : [],
  };
}

interface WorkflowsPageProps {
  projects: Project[];
  installedAgentTypes?: AgentType[];
  /** Each detected agent's state: a launch on one that cannot start is refused here. */
  agentStates?: readonly AgentLaunchState[];
  agentAccess?: AgentsConfig;
  configLanguage?: string;
  onNavigateDiscussion?: (discId: string) => void;
  /** Called after a batch launch — parent marks every returned disc id as
   * "sending" in the shared sendingMap so the sidebar spinner lights up for
   * all of them, not just the one we navigate to. Without this prop the
   * batch still works but only the navigated disc looks like it's running. */
  onBatchLaunched?: (discIds: string[], batchRunId: string, mode?: 'batch' | 'compare') => void;
  /**
   * The tab and the resource open in it, when the caller owns them (the
   * address does): the page reports every change through `onSelectionChange`
   * and follows whatever it is then given — a workflow with a run to reveal,
   * a Quick Prompt, a skill. The route resolves a bare `/workflows` from the
   * last visit the page saves. Leave undefined to let the page keep its own
   * selection, starting on the workflows list.
   */
  selection?: AutomationSelection;
  onSelectionChange?: (selection: AutomationSelection, reason: SelectionReason) => void;
  /** The router's location, new on every navigation — even one that comes
   *  back to the same address, whose key is unchanged. Listed with the
   *  selection above so it is renewed each time: the router renders in a
   *  transition, and a request that goes A → B → A may never commit B. */
  addressToken?: object;
  /** Reverse direction: when "📋 N conversations" is clicked on a workflow run,
   * jump to the discussions tab and focus that batch group. */
  onNavigateToBatch?: (batchRunId: string) => void;
  toast?: (msg: string, type?: 'success' | 'error' | 'info', options?: ToastOptions) => void;
  /** 0.8.2 — Deep-link from the audit-validation CTA: opens the create
   * wizard with a preset pre-applied (e.g. `ticket-to-pr` for AutoPilot)
   * and the project pre-selected. Ack via `onPendingPresetConsumed`. */
  pendingPreset?: { presetId: string; projectId: string } | null;
  onPendingPresetConsumed?: () => void;
  /** KT-2202 — a repository bundle to open in the import drawer, once. */
  pendingBundleImport?: BundleImportIntent | null;
  onPendingBundleImportConsumed?: () => void;
  /** A Quick Prompt to scroll to and flash on arrival (just improved). Ack
   *  via `onHighlightConsumed`. */
  highlightQuickPromptId?: string | null;
  onHighlightConsumed?: () => void;
  onNavigatePage?: (pageId: string) => void;
  /** Opens the Plugins page — used by the "no API plugin wired"
   *  prerequisite warning on the Quick API tab. */
  onNavigateMcp?: () => void;
  /** Opens Configuration, where a skill is edited (KT-914). */
  onNavigateSettings?: () => void;
  /** Configuration, at one of its anchors (a section or a setting). */
  onNavigateSettingsAnchor?: (anchorId: string) => void;
}

const RUN_FETCH_PAGE_SIZE = 10;
const RUN_FETCH_MAX_PAGE_SIZE = 500;

const NO_API_PLUGINS: ApiPluginOption[] = [];

function WorkflowsPageView({ projects, installedAgentTypes, agentStates, agentAccess, configLanguage, onNavigateDiscussion, onBatchLaunched, selection, onSelectionChange, addressToken, onNavigateToBatch, toast: toastProp, pendingPreset, onPendingPresetConsumed, pendingBundleImport, onPendingBundleImportConsumed, highlightQuickPromptId = null, onHighlightConsumed, onNavigatePage, onNavigateMcp, onNavigateSettings, onNavigateSettingsAnchor }: WorkflowsPageProps) {
  const { t, tp, locale } = useT();
  const formatBytes = useFormatBytes();
  // KT-2323 — a refused launch links to where agents are installed and turned on.
  const manageAgents: ToastOptions | undefined = onNavigateSettingsAnchor
    ? { action: { label: t('agentLaunch.manage'), onSelect: () => onNavigateSettingsAnchor(AGENT_SETTINGS_ANCHOR) } }
    : undefined;
  /** A Quick Prompt whose agent cannot start is refused before anything is created. */
  const refuseUnstartableQp = (qp: QuickPrompt): boolean => {
    const block = qp.connection_id ? null : agentLaunchBlock(qp.agent, agentStates);
    if (!block) return false;
    toastProp?.(t('agentLaunch.quickPromptRefused', agentBlockText(t, qp.agent, block)), 'error', manageAgents);
    return true;
  };
  /** The server's own refusal of a Quick Prompt or a discussion whose agent cannot start (the source of truth). */
  const reportAgentsRefusal = (e: unknown): boolean => {
    const refusal = quickPromptLaunchRefusal(t, e, agentStates);
    if (!refusal) return false;
    toastProp?.(refusal, 'error', manageAgents);
    return true;
  };
  const heavyOutputKb = useHeavyOutputThreshold();
  // The 380px workflow list plus the detail panel needs substantially more
  // room than a phone-only breakpoint. Switch to the existing single-pane
  // navigation on tablets too, before the detail content becomes cramped.
  const isMobile = useIsMobile(1024);
  // The one-shot arrival target, taken during initial state creation so the
  // first render is already on its tab.
  const [postImprovedQpId, setPostImprovedQpId] = useState<string | null>(highlightQuickPromptId);
  const [initialAutomationNavigation] = useState<AutomationLastVisit>(() =>
    selection ? { tab: selection.tab, resourceId: selection.resourceId } : { tab: 'workflows', resourceId: null });
  const [tab, setTab] = useState<AutomationTab>(
    postImprovedQpId ? 'quickPrompts' : initialAutomationNavigation.tab,
  );
  const [automationQuery, setAutomationQuery] = useState('');
  // KT-1894 — the filters (but the type, which is the address's tab) and the
  // sort survive a reload.
  const automationView = useCollectionView('automation', {
    sort: 'name', sorts: AUTOMATION_SORT_LABEL_KEYS.map(([value]) => value),
  });
  // KT-1924 — « Gérer » on a project page arrives with `?project=<id>`: the
  // list is filtered on it while the reader stays on « Consignes des agents »,
  // without overwriting the saved filter of the other Automation tabs.
  const [arrivalProjectFilter, setArrivalProjectFilter] = useState<string | null>(
    () => instructionsProjectFromSearch(window.location.search),
  );
  // A new address may bring a project; leaving the instruction tabs lets it go.
  // Adjusted while rendering, when the address or the tab changes.
  const [arrivalSeen, setArrivalSeen] = useState({ addressToken, tab });
  if (arrivalSeen.addressToken !== addressToken || arrivalSeen.tab !== tab) {
    let next = arrivalProjectFilter;
    if (arrivalSeen.addressToken !== addressToken) {
      next = instructionsProjectFromSearch(window.location.search) ?? next;
    }
    if (arrivalSeen.tab !== tab && !isInstructionKind(tab)) next = null;
    setArrivalSeen({ addressToken, tab });
    if (next !== arrivalProjectFilter) setArrivalProjectFilter(next);
  }
  const automationProjectFilter = arrivalProjectFilter ?? automationView.view.filters['project'] ?? 'all';
  const [automationKindFilter, setAutomationKindFilter] = useState<AutomationTab | 'all'>(
    postImprovedQpId ? 'quickPrompts' : 'all',
  );
  const automationPinnedFilter = automationView.view.favoritesOnly;
  const automationActiveFilter = automationView.view.filters['state'] === 'active';
  const automationDisabledFilter = automationView.view.filters['state'] === 'disabled';
  const automationRecentFilter = automationView.view.filters['recent'] === '1';
  // "Group by" is remembered per user (this browser), the last openings feed
  // the Recent chip and the "last opened" sort.
  const [automationGroupBy, setAutomationGroupByState] = useState<AutomationGroupBy>(readAutomationGroupBy);
  const [automationLastOpened, setAutomationLastOpened] = useState<AutomationLastOpened>(readAutomationLastOpened);
  const automationSort = automationView.view.sort as AutomationSort;
  const automationSortReversed = automationView.view.sortReversed;
  const [collapsedAutomationSections, setCollapsedAutomationSections] = useState<Set<string>>(
    readCollapsedAutomationSections,
  );
  // The skills no project uses (KT-921) are folded away below the list until
  // asked for: "Voir les skills disponibles". This session only.
  const [availableSkillsOpen, setAvailableSkillsOpen] = useState(false);
  const [quickPromptSort, setQuickPromptSort] = useState<QuickPromptSort>('name');
  const [quickPromptSortReversed, setQuickPromptSortReversed] = useState(false);
  const [quickPromptAgentFilter, setQuickPromptAgentFilter] = useState<string>('all');
  const [quickApiSort, setQuickApiSort] = useState<QuickApiSort>('name');
  const [quickApiSortReversed, setQuickApiSortReversed] = useState(false);
  const [quickApiPluginFilter, setQuickApiPluginFilter] = useState('all');
  const [quickPromptUsage, setQuickPromptUsage] = useState<Record<string, number>>({});
  // 0.8.5 — post-deploy focus: when the user lands here right after
  // clicking "Deploy improved QP" in DiscussionsPage, this state holds
  // the target QP id and briefly highlights the matching card.
  const {
    data: workflowList,
    hasLoaded: workflowListLoaded,
    loading: workflowListLoading,
    error: workflowListError,
    refetch: refetchWorkflowList,
  } = useApi(() => workflowsApi.list(), []);
  const workflowListPending = !workflowListLoaded && !workflowListError;
  // KT-1037 — workflows Kronn disabled on its own, refreshed with the list.
  const { data: autoDisabledList, refetch: refetchAutoDisabled } = useApi(() => workflowsApi.autoDisabled(), []);
  const refetch = useCallback(() => {
    refetchWorkflowList();
    refetchAutoDisabled();
  }, [refetchWorkflowList, refetchAutoDisabled]);
  // KT-1657 — runs paused on a provider quota, by workflow: a paused run is
  // labelled as such on its card, with the wake time and a "Resume now".
  const { runs: quotaPausedRuns, refetch: refetchQuotaRuns } = useQuotaPausedRuns();
  const quotaPausedByWorkflow = useMemo(() => {
    const byWorkflow = new Map<string, (typeof quotaPausedRuns)[number]>();
    for (const run of quotaPausedRuns) if (!byWorkflow.has(run.workflow_id)) byWorkflow.set(run.workflow_id, run);
    return byWorkflow;
  }, [quotaPausedRuns]);
  const autoDisabled = useMemo(() => autoDisabledList ?? [], [autoDisabledList]);
  const autoDisabledById = useMemo(
    () => new Map(autoDisabled.map(item => [item.id, item])),
    [autoDisabled],
  );
  // KT-2127 — the attention center opens the review on one workflow: `#review=<id>`.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const reviewFocus = useMemo(() => reviewTargetFromHash(window.location.hash), [addressToken]);
  // KT-2152 — the lines shown are approved in one request, one code for the
  // list; the server approves them only if they are still exactly those shown.
  const approveShown = async (lines: PendingApprovalLine[], ids: string[]) => {
    try {
      if (await approveShownLines(lines, ids) === 'changed') {
        toastProp?.(t('wf.autoDisabled.changed'), 'error');
        refetch();
        return;
      }
      toastProp?.(tp('wf.autoDisabled.approvedToast', lines.length), 'success');
    } catch (e) {
      if (!isStrongDeclined(e)) toastProp?.(localizedRefusal(e, t, tp, locale), 'error');
    }
    refetch();
  };
  const { data: quickPromptList, loading: quickPromptListLoading, error: quickPromptListError, refetch: refetchQP, pollRefetch: pollQP } = useApi(() => quickPromptsApi.list(), []);
  // A Quick Prompt created by an agent or the API appears without a reload.
  usePollWhileVisible(pollQP, 10_000);
  const { data: quickApiList, loading: quickApiListLoading, error: quickApiListError, refetch: refetchQA } = useApi(() => quickApisApi.list(), []);
  const { data: quickExecList, loading: quickExecListLoading, error: quickExecListError, refetch: refetchQE } = useApi(() => quickExecsApi.list(), []);
  // KT-1398 — which Quick Execs wait for a human's approval (refreshed with the list).
  const { data: pendingQE } = useApi(() => quickExecsApi.pendingApprovals(), [quickExecList]);
  const pendingByQE = new Map((pendingQE ?? []).map(item => [item.id, item]));
  const { data: externalConnectionList } = useApi(() => externalApiConnections.list(), []);
  // 0.8.5 — catalogs for the QP form binding pickers (skills + profiles +
  // directives). Empty-array fallback keeps the form rendering during the
  // first paint before the API resolves.
  const { data: skillsCatalog, loading: skillsLoading, error: skillsError, refetch: refetchSkills } = useApi(() => skillsApi.list(), []);
  // KT-1924 — what this page just attached (default skills) or made default
  // (profile) on a project, until the project list handed by the parent follows.
  const [projectOverrides, setProjectOverrides] = useState<Record<string, Partial<Pick<Project, 'default_skill_ids' | 'default_profile_id'>>>>({});
  const liveProjects = useMemo(
    () => projects.map(project => (projectOverrides[project.id] ? { ...project, ...projectOverrides[project.id] } : project)),
    [projectOverrides, projects],
  );
  // KT-921 — the skills a project uses without listing them among its default
  // skills: native ones "Use in Kronn" pointed at, and the ones Kronn published.
  const { data: usedSkillList, hasLoaded: usedSkillsLoaded, error: usedSkillsError } = useApi(() => projectsApi.usedSkills(), []);
  const skillEntries = useMemo(
    () => automationSkillEntries(skillsCatalog ?? [], liveProjects, usedSkillList ?? []),
    [liveProjects, skillsCatalog, usedSkillList],
  );
  const skillEntryById = useMemo(() => new Map(skillEntries.map(entry => [entry.id, entry])), [skillEntries]);
  const { data: profilesCatalog, loading: profilesLoading, error: profilesError, refetch: refetchProfiles } = useApi(() => profilesApi.list(), []);
  const { data: directivesCatalog, loading: directivesLoading, error: directivesError, refetch: refetchDirectives } = useApi(() => directivesApi.list(), []);
  // KT-1890 — the lists whose first load failed: named with Retry, since the
  // others still fill the page. Quick APIs have their own notice.
  const failedLists = ([
    ['workflows', !workflowListLoaded && workflowListError, refetch],
    ['quickPrompts', !quickPromptList && quickPromptListError, refetchQP],
    ['quickExecs', !quickExecList && quickExecListError, refetchQE],
    ['skills', !skillsCatalog && skillsError, refetchSkills],
    ['profiles', !profilesCatalog && profilesError, refetchProfiles],
    ['directives', !directivesCatalog && directivesError, refetchDirectives],
  ] as const).filter(([, failed]) => failed);
  const retryFailedLists = () => { for (const [, , read] of failedLists) read(); };
  // KT-1924 — the skills declaring `auto_triggers` the operator switched off
  // (moved from Settings): toggled from the skill's sheet.
  const { data: disabledAutoSkillList, refetch: refetchDisabledAutoSkills } = useApi(() => autoTriggersApi.listDisabled(), []);
  const disabledAutoSkills = useMemo(() => new Set(disabledAutoSkillList ?? []), [disabledAutoSkillList]);
  const compareAgentChoices = useMemo<AgentSwitchTarget[]>(() => [
    ...(installedAgentTypes ?? []).map(agent => ({ agent })),
    ...externalAgentTargets(externalConnectionList ?? [])
      .map(({ agent, connectionId, label, modelTiers }) => ({ agent, connectionId, label, modelTiers })),
  ], [externalConnectionList, installedAgentTypes]);
  // Show unavailable connections with their reason instead of hiding them.
  const unusableCompareChoices = useMemo(
    () => unusableExternalAgentTargets(externalConnectionList ?? []),
    [externalConnectionList],
  );
  const recordQuickPromptUsage = useCallback((qpId: string, launches: number) => {
    setQuickPromptUsage(current =>
      current[qpId] === launches ? current : { ...current, [qpId]: launches }
    );
  }, []);
  const quickPromptUsageReady = (quickPromptList ?? [])
    .every(qp => Object.hasOwn(quickPromptUsage, qp.id));
  const [selectedId, setSelectedId] = useState<string | null>(
    initialAutomationNavigation.tab === 'workflows'
      ? initialAutomationNavigation.resourceId
      : null,
  );
  const [selectedQuickPromptId, setSelectedQuickPromptId] = useState<string | null>(
    postImprovedQpId
      ?? (initialAutomationNavigation.tab === 'quickPrompts'
        ? initialAutomationNavigation.resourceId
        : null),
  );
  // KT-1900 — the Quick Prompt detail's side panel; it closes when another QP opens.
  const qpSidePanel = useDetailPanel('quickPrompt', 'versions', 'qp-details-btn');
  const [qpPanelFor, setQpPanelFor] = useState(selectedQuickPromptId);
  if (qpPanelFor !== selectedQuickPromptId) {
    setQpPanelFor(selectedQuickPromptId);
    qpSidePanel.close();
  }
  const openQuickPromptVersions = (id: string) => {
    setSelectedQuickPromptId(id);
    setQpPanelFor(id);
    qpSidePanel.open('versions');
  };
  const [selectedQuickApiId, setSelectedQuickApiId] = useState<string | null>(
    initialAutomationNavigation.tab === 'quickApis'
      ? initialAutomationNavigation.resourceId
      : null,
  );
  const [selectedQuickExecId, setSelectedQuickExecId] = useState<string | null>(
    initialAutomationNavigation.tab === 'quickExecs'
      ? initialAutomationNavigation.resourceId
      : null,
  );
  const [showCreateSkill, setShowCreateSkill] = useState(false);
  const [editingSkill, setEditingSkill] = useState<Skill | null>(null);
  const [selectedSkillId, setSelectedSkillId] = useState<string | null>(
    initialAutomationNavigation.tab === 'skills'
      ? initialAutomationNavigation.resourceId
      : null,
  );
  // KT-1924 — the profile and directive tabs of « Consignes des agents ».
  const [selectedProfileId, setSelectedProfileId] = useState<string | null>(
    initialAutomationNavigation.tab === 'profiles' ? initialAutomationNavigation.resourceId : null,
  );
  const [selectedDirectiveId, setSelectedDirectiveId] = useState<string | null>(
    initialAutomationNavigation.tab === 'directives' ? initialAutomationNavigation.resourceId : null,
  );
  const [showCreateProfile, setShowCreateProfile] = useState(false);
  const [editingProfile, setEditingProfile] = useState<AgentProfile | null>(null);
  const [showCreateDirective, setShowCreateDirective] = useState(false);
  const [editingDirective, setEditingDirective] = useState<Directive | null>(null);
  // Pins work for the three kinds; the backend keeps none for them.
  const [instructionFavorites, setInstructionFavorites] = useState<Record<InstructionKind, ReadonlySet<string>>>(() => ({
    skills: readInstructionFavorites('skills'),
    profiles: readInstructionFavorites('profiles'),
    directives: readInstructionFavorites('directives'),
  }));
  const toggleInstructionFavorite = useCallback((kind: InstructionKind, id: string) => {
    setInstructionFavorites(current => {
      const next = new Set(current[kind]);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      writeInstructionFavorites(kind, next);
      return { ...current, [kind]: next };
    });
  }, []);
  const skillFavorites = instructionFavorites.skills;
  const toggleSkillFavorite = useCallback((skillId: string) => toggleInstructionFavorite('skills', skillId), [toggleInstructionFavorite]);
  // KT-2329 — a selection the list does not know yet is judged once its reload
  // settles: what was just created, saved or imported opens instead of being dropped.
  const invalidProfileSelection = Boolean(
    profilesCatalog && !profilesLoading && selectedProfileId && !profilesCatalog.some(item => item.id === selectedProfileId),
  );
  const invalidDirectiveSelection = Boolean(
    directivesCatalog && !directivesLoading && selectedDirectiveId && !directivesCatalog.some(item => item.id === selectedDirectiveId),
  );
  // A workflow just imported is opened before the list that holds it comes
  // back: it stays selected until that next list.
  const [justImported, setJustImported] = useState<{ id: string; list: unknown } | null>(null);
  useEffect(() => {
    if (justImported && workflowList !== justImported.list) setJustImported(null);
  }, [workflowList, justImported]);
  const invalidWorkflowSelection = Boolean(
    workflowList && !workflowListLoading && selectedId && selectedId !== justImported?.id
      && !workflowList.some(item => item.id === selectedId),
  );
  const invalidQuickPromptSelection = Boolean(
    quickPromptList && !quickPromptListLoading && selectedQuickPromptId
      && !quickPromptList.some(item => item.id === selectedQuickPromptId),
  );
  const invalidQuickApiSelection = Boolean(
    quickApiList && !quickApiListLoading && selectedQuickApiId
      && !quickApiList.some(item => item.id === selectedQuickApiId),
  );
  const invalidQuickExecSelection = Boolean(
    quickExecList && !quickExecListLoading && selectedQuickExecId
      && !quickExecList.some(item => item.id === selectedQuickExecId),
  );
  // A skill only a repository holds is known once the used-skills list came
  // back (or failed): until then it is not "gone", just not there yet.
  const invalidSkillSelection = Boolean(
    skillsCatalog && !skillsLoading && selectedSkillId
      && !skillEntryById.has(selectedSkillId)
      && (!isRepositorySkillId(selectedSkillId) || usedSkillsLoaded || usedSkillsError),
  );
  // The address can open the wizard (`/workflows/new`, `/workflows/<id>/edit`).
  const [showCreate, setShowCreate] = useState(selection?.editor === 'create');
  const [editingWorkflow, setEditingWorkflow] = useState<Workflow | null>(null);
  const [editSection, setEditSection] = useState<WorkflowWizardSection | null>(null);
  // An edit address names the workflow before its detail is loaded: the
  // wizard opens on it once it is (and the page keeps reporting the edit).
  const [pendingEditId, setPendingEditId] = useState<string | null>(
    selection?.editor === 'edit' ? selection.resourceId : null,
  );
  // #11 — when a parent run's sub-run link is clicked, remember the target
  // child run so the opened WorkflowDetail auto-expands + scrolls to it.
  const [focusRunId, setFocusRunId] = useState<string | null>(selection?.runId ?? null);
  // What the page shows right now, for the address to follow and to compare
  // against.
  const currentSelectionRef = useRef<AutomationSelection | null>(null);
  useEffect(() => {
    const resourceId = tab === 'workflows'
      ? (invalidWorkflowSelection ? null : selectedId)
      : tab === 'quickPrompts'
        ? (invalidQuickPromptSelection ? null : selectedQuickPromptId)
        : tab === 'quickApis'
          ? (invalidQuickApiSelection ? null : selectedQuickApiId)
          : tab === 'skills'
            ? (invalidSkillSelection ? null : selectedSkillId)
            : tab === 'profiles'
              ? (invalidProfileSelection ? null : selectedProfileId)
              : tab === 'directives'
                ? (invalidDirectiveSelection ? null : selectedDirectiveId)
                : (invalidQuickExecSelection ? null : selectedQuickExecId);
    writeAutomationLastVisit({ tab, resourceId });
    const editingId = tab === 'workflows' ? editingWorkflow?.id ?? pendingEditId : null;
    const editor = tab !== 'workflows' ? null : showCreate ? 'create' : editingId ? 'edit' : null;
    const current: AutomationSelection = editor
      ? { tab, resourceId: editor === 'edit' ? editingId : null, runId: null, editor }
      : { tab, resourceId, runId: tab === 'workflows' && resourceId ? focusRunId : null };
    // Dropping a resource the loaded list does not know replaces the address
    // (as the first report does), so Back does not bounce between the two.
    // Only that: a resource the reader closes — choosing the list of its
    // type — is a step Back undoes.
    const previous = currentSelectionRef.current;
    // A repeat would reach the route as the reader's choice, whatever the
    // first report said.
    if (previous !== null && sameAutomationSelection(previous, current)) return;
    const unknownToItsList = tab === 'workflows'
      ? invalidWorkflowSelection
      : tab === 'quickPrompts'
        ? invalidQuickPromptSelection
        : tab === 'quickApis'
          ? invalidQuickApiSelection
          : tab === 'skills'
            ? invalidSkillSelection
            : tab === 'profiles'
              ? invalidProfileSelection
              : tab === 'directives'
                ? invalidDirectiveSelection
                : invalidQuickExecSelection;
    const letGo = previous !== null && previous.tab === tab && previous.resourceId !== null && resourceId === null
      && !editor && unknownToItsList;
    const reason: SelectionReason = previous === null || letGo ? 'restore' : 'change';
    currentSelectionRef.current = current;
    onSelectionChange?.(current, reason);
  }, [
    editingWorkflow,
    focusRunId,
    invalidQuickApiSelection,
    invalidQuickExecSelection,
    invalidQuickPromptSelection,
    invalidSkillSelection,
    invalidProfileSelection,
    invalidDirectiveSelection,
    invalidWorkflowSelection,
    onSelectionChange,
    selectedId,
    selectedQuickApiId,
    selectedQuickExecId,
    selectedQuickPromptId,
    selectedSkillId,
    selectedProfileId,
    selectedDirectiveId,
    pendingEditId,
    showCreate,
    tab,
  ]);
  useEffect(() => {
    try {
      localStorage.setItem(
        AUTOMATION_COLLAPSED_STORAGE_KEY,
        JSON.stringify([...collapsedAutomationSections]),
      );
    } catch {
      // localStorage may be unavailable in private/restricted browser modes.
    }
  }, [collapsedAutomationSections]);
  const [showCreateQP, setShowCreateQP] = useState(false);
  const [editingQP, setEditingQP] = useState<QuickPrompt | null>(null);
  const [launchingQP, setLaunchingQP] = useState<QuickPrompt | null>(null);
  // Keep single-run and comparison drawers explicit. They used to share the
  // same form and render both CTAs side by side, so pressing Enter (or clicking
  // the visually-leading "Launch" button) after selecting six models silently
  // created one ordinary discussion instead of a comparison batch.
  const [qpLaunchMode, setQpLaunchMode] = useState<'single' | 'compare'>('single');
  const [launchVars, setLaunchVars] = useState<Record<string, string>>({});
  // KT-2326 — set by a launch refused for an empty required value: each one then says so beside its field.
  const [launchVarsChecked, setLaunchVarsChecked] = useState(false);
  const resetLaunchVars = () => {
    setLaunchVars({});
    setLaunchVarsChecked(false);
  };
  const [launching, setLaunching] = useState(false);
  // Race-free re-entry guard for handleLaunchQP. Two fast Enter presses on the
  // variable input (or two fast clicks on the inner Launch button) fire two
  // `discussions.create` calls before React re-renders the disabled state.
  // The ref reads/writes synchronously, so the second invocation bails out.
  const launchingRef = useRef(false);
  // Compare targets retain both axes that affect an answer. `null` means one
  // target per installed agent at the QP's tier. Keeping an explicit tier per
  // row also allows Codex/default vs Codex/reasoning comparisons.
  const [compareTargets, setCompareTargets] = useState<CompareTarget[] | null>(null);
  // Batch launch state — when the user clicks "Batch" on a QP, we show a
  // modal that asks for one value of the first variable per line, then
  // fans out N discussions via POST /api/quick-prompts/:id/batch.
  const [batchingQP, setBatchingQP] = useState<QuickPrompt | null>(null);
  const [batchInputLines, setBatchInputLines] = useState('');
  const [batchLaunching, setBatchLaunching] = useState(false);
  const batchLaunchingRef = useRef(false); // Race-free guard, cf launchingRef.
  const [batchIsolated, setBatchIsolated] = useState(false);
  // Quick APIs state (mirrors QP). Run drawer is deferred to v3 — for v2,
  // editing + saving + ApiCallStepCard's built-in "Test the call" cover
  // the validation loop.
  const [showCreateQA, setShowCreateQA] = useState(false);
  const [editingQA, setEditingQA] = useState<QuickApi | null>(null);
  // Direct-run drawer state. Mirror of `launchingQP` for QAs: opens a
  // modal asking for values for each declared variable, fires the
  // `/api/quick-apis/:id/run` endpoint, displays the response inline.
  const [launchingQA, setLaunchingQA] = useState<QuickApi | null>(null);
  const [launchVarsQA, setLaunchVarsQA] = useState<Record<string, string>>({});
  const [launchingQARun, setLaunchingQARun] = useState(false);
  const launchingQARunRef = useRef(false); // Race-free guard, cf launchingRef.
  const [launchQAResult, setLaunchQAResult] = useState<{ runId: string } | { error: string } | null>(null);
  // Batch state — same pattern as `batchingQP` but for QAs. Items is a
  // newline/comma/semicolon-separated string the user pastes; we parse
  // it into a JSON array (strings if one var on the QA, otherwise prompt
  // for object form) before posting to /api/quick-apis/:id/batch.
  const [batchingQA, setBatchingQA] = useState<QuickApi | null>(null);
  const [batchQAInput, setBatchQAInput] = useState('');
  const [batchQAConcurrentLimit, setBatchQAConcurrentLimit] = useState(5);
  const [batchQARunning, setBatchQARunning] = useState(false);
  const batchQARunningRef = useRef(false); // Race-free guard, cf launchingRef.
  const [batchQAResult, setBatchQAResult] = useState<{ error: string } | { status: string; items: Array<{ input: unknown; status: string; response?: unknown; error?: string; http_status?: number }>; total: number; succeeded: number; failed: number } | null>(null);
  const [showCreateQE, setShowCreateQE] = useState(false);
  const [editingQE, setEditingQE] = useState<QuickExec | null>(null);
  // KT-2212 — the open form follows the line as reloaded: after a « changed
  // meanwhile » refusal, it shows (and saves against) the row as it is now.
  const freshEditingQE = editingQE
    ? quickExecList?.find(item => item.id === editingQE.id) : undefined;
  if (editingQE && freshEditingQE && !sameQuickExecVersion(freshEditingQE, editingQE)) {
    setEditingQE(freshEditingQE);
  }
  const [showAutomationActions, setShowAutomationActions] = useState(false);
  const automationActionsRef = useRef<HTMLDivElement>(null);
  const automationActionsTriggerRef = useRef<HTMLButtonElement>(null);
  // Dismissing the chooser gives focus back to the + it was opened from.
  const dismissAutomationActions = useCallback(() => {
    setShowAutomationActions(false);
    automationActionsTriggerRef.current?.focus();
  }, []);
  useEffect(() => {
    if (!showAutomationActions) return;
    // KT-1898 — on the layer stack: its Escape does not also leave the open detail.
    const unregister = automationActionsRef.current ? registerLayer(automationActionsRef.current) : undefined;
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') dismissAutomationActions();
    };
    window.addEventListener('keydown', closeOnEscape);
    return () => {
      unregister?.();
      window.removeEventListener('keydown', closeOnEscape);
    };
  }, [dismissAutomationActions, showAutomationActions]);
  const [runningQE, setRunningQE] = useState<QuickExec | null>(null);
  const [runVarsQE, setRunVarsQE] = useState<Record<string, string>>({});
  const [runQEState, setRunQEState] = useState<{ runId: string | null; busy: boolean; data: unknown | null; error: string | null; durationMs: number | null }>({ runId: null, busy: false, data: null, error: null, durationMs: null });
  // Lignes du tableau de résultats batch dépliées (Set d'index). On garde
  // un Set plutôt qu'un single index pour permettre la comparaison de
  // plusieurs réponses côte-à-côte. Reset à chaque nouveau batch.
  const [expandedQARows, setExpandedQARows] = useState<Set<number>>(new Set());
  // Available API plugins (with `api_spec != null` and a configured
  // backend) — needed by `ApiCallStepCard` inside `QuickApiForm`. Loaded
  // lazily on tab open since not every user wires API plugins.
  // `null` until read: a list still loading does not say there is none.
  const [apiPlugins, setApiPlugins] = useState<ApiPluginOption[] | null>(null);
  const availableApiPlugins = apiPlugins ?? NO_API_PLUGINS;
  const noApiPlugin = apiPlugins?.length === 0;
  const quickPromptAgents = useMemo(
    () => Array.from(new Set((quickPromptList ?? []).map(qp => qp.agent)))
      .sort((a, b) => (AGENT_LABELS[a] ?? a).localeCompare(AGENT_LABELS[b] ?? b)),
    [quickPromptList],
  );
  const quickApiPlugins = useMemo(() => {
    const labels = new Map(
      availableApiPlugins.map(option => [option.server.id, option.server.name]),
    );
    return Array.from(new Set((quickApiList ?? []).map(qa => qa.api_plugin_slug)))
      .sort((a, b) => (labels.get(a) ?? a).localeCompare(labels.get(b) ?? b))
      .map(slug => ({ slug, label: labels.get(slug) ?? slug }));
  }, [availableApiPlugins, quickApiList]);
  const sortedQuickPrompts = useMemo(() => {
    const filtered = quickPromptAgentFilter === 'all'
      ? (quickPromptList ?? [])
      : (quickPromptList ?? []).filter(qp => qp.agent === quickPromptAgentFilter);
    return sortQuickPrompts(
      filtered,
      quickPromptSort,
      quickPromptUsage,
      quickPromptSortReversed,
    );
  }, [
    quickPromptAgentFilter,
    quickPromptList,
    quickPromptSort,
    quickPromptSortReversed,
    quickPromptUsage,
  ]);
  const sortedQuickApis = useMemo(() => {
    const filtered = quickApiPluginFilter === 'all'
      ? (quickApiList ?? [])
      : (quickApiList ?? []).filter(qa => qa.api_plugin_slug === quickApiPluginFilter);
    return sortQuickApis(filtered, quickApiSort, quickApiSortReversed);
  }, [quickApiList, quickApiPluginFilter, quickApiSort, quickApiSortReversed]);
  // 0.8.2 — Local snapshot of the pending preset, captured at the moment
  // `pendingPreset` arrives. We can't pass `pendingPreset` directly to
  // WorkflowWizard: the route consumes the arrival intent at once (it replaces
  // the entry without it), so the prop goes back to null and the wizard would
  // remount without the preset. The snapshot survives the ack.
  const [pendingPresetLocal, setPendingPresetLocal] = useState<{ presetId: string; projectId: string } | null>(null);
  // Captured during render (not in an effect) so the wizard opens in the same pass.
  const [seenPendingPreset, setSeenPendingPreset] = useState<WorkflowsPageProps['pendingPreset']>(null);
  if ((pendingPreset ?? null) !== seenPendingPreset) {
    setSeenPendingPreset(pendingPreset ?? null);
    if (pendingPreset) {
      setPendingPresetLocal(pendingPreset);
      setShowCreate(true);
    }
  }
  useEffect(() => {
    if (pendingPreset) onPendingPresetConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingPreset]);

  // Acknowledge the arrival intent once taken, so a reload or a Back never
  // flashes the card again.
  useEffect(() => {
    if (highlightQuickPromptId) onHighlightConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [highlightQuickPromptId]);

  // Scroll + flash highlight the deep-linked QP card once the list is
  // available. Uses a 1.4s CSS animation (defined in WorkflowsPage.css)
  // and clears `postImprovedQpId` after to avoid re-flashing on every
  // re-render of the page.
  useEffect(() => {
    if (!postImprovedQpId) return;
    if (!quickPromptList || quickPromptList.length === 0) return;
    // Defer to the next paint so the QP cards have mounted under the
    // active tab (we just switched tabs on mount; the cards render on
    // the next React commit).
    const raf1 = requestAnimationFrame(() => {
      const raf2 = requestAnimationFrame(() => {
        const el = document.querySelector(`[data-qp-id="${postImprovedQpId}"]`) as HTMLElement | null;
        if (el) {
          el.scrollIntoView({ behavior: 'smooth', block: 'center' });
          el.classList.add('qp-card-flash');
          window.setTimeout(() => el.classList.remove('qp-card-flash'), 1500);
        }
        setPostImprovedQpId(null);
      });
      return () => cancelAnimationFrame(raf2);
    });
    return () => cancelAnimationFrame(raf1);
  }, [postImprovedQpId, quickPromptList]);
  // 0.7.0 UX pass — import drawer state. Set when the user clicks the
  // "Importer" button on either tab. Carries the parsed JSON content +
  // a small preview snapshot so the drawer can render "tu vas importer
  // X" before confirm.
  const [importing, setImporting] = useState<{
    kind: AutomationImportKind | null;
    content: string;
    preview: { name: string; stepCount?: number; qpVarsCount?: number; triggerKind?: string; triggerSchedule?: string; execSteps?: number; execAllowlist?: string[] };
    targetProjectId: string;
    // KT-2203 — set once a workflow import left connections to configure: the
    // drawer stays open on them (a toast per note would evict the others).
    done?: ConnectionImportNote[];
    /** What the updated file no longer holds (KT-2313). */
    dropped?: ImportDroppedItem[];
    // KT-2202 — the repository bundle the content was read from, and whether
    // the import rewrites the copy that bundle was loaded as.
    bundleOrigin?: RepositoryBundleOrigin;
    updateCopy?: BundleCopyUpdate;
    /** What to do with the copy of this workflow already here: update it unless told otherwise. */
    addCopy?: boolean;
    replaceConfirmed?: boolean;
    /** KT-1820 — what becomes of the data already here. */
    dataPicks?: DataPicks;
    // KT-2329 — the name typed for a workflow or a quick resource whose name is already taken.
    importName?: string;
    failure?: { cause: unknown };
  } | null>(null);
  const [importingSubmit, setImportingSubmit] = useState(false);
  // KT-1446 — the server's view of the file's custom skills, for its project.
  const [importSkillPreview, setImportSkillPreview] = useState<{
    key: string;
    preview?: WorkflowImportPreview;
    failure?: { cause: unknown };
  } | null>(null);
  const [importSkillChoices, setImportSkillChoices] = useState<SkillImportChoice[]>([]);
  // KT-2203 — the local connection chosen for each one the file lacks.
  const [importConnectionPicks, setImportConnectionPicks] = useState<ConnectionPicks>({});
  // Bumped when the window comes back while a connection has nothing to bind
  // to: the user may have just configured its plugin in another tab.
  const [importPreviewRound, setImportPreviewRound] = useState(0);

  // KT-2202 — a bundle the Repository panel asked to import: read from the
  // repository, then shown in the drawer as a chosen file would be. Not
  // cancelled when the intent is consumed, which is what clears the prop.
  const bundleRequest = useRef(0);
  // What the drawer holds now, read when a bundle arrives late.
  const importingContent = useRef('');
  useEffect(() => { importingContent.current = importing?.content ?? ''; }, [importing]);
  useEffect(() => {
    if (!pendingBundleImport) return;
    const { update_copy: updateCopy, ...origin } = pendingBundleImport;
    const request = ++bundleRequest.current;
    onPendingBundleImportConsumed?.();
    projectsApi.repositoryBundleContent(origin.project_id, origin.path)
      .then(({ content }) => {
        // A later bundle request wins, and a file chosen meanwhile stays
        // with the choices made for it.
        if (request !== bundleRequest.current || importingContent.current) return;
        const parsed = JSON.parse(content) as Record<string, unknown>;
        const detection = detectAutomationImport(parsed);
        if (!detection.ok || detection.kind !== 'workflow') throw new Error(t('imp.errorInvalidExport'));
        setImportSkillPreview(null);
        setImportSkillChoices([]);
        setImportConnectionPicks({});
        setImporting(current => (current?.content ? current : {
          kind: 'workflow',
          content,
          preview: workflowImportPreview(parsed),
          targetProjectId: origin.project_id,
          bundleOrigin: origin,
          ...(updateCopy === undefined ? {} : { updateCopy }),
        }));
      })
      .catch(cause => {
        if (request === bundleRequest.current) toastProp?.(userError(cause), 'error');
      });
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingBundleImport]);
  const importWorkflowContent = importing?.kind === 'workflow' ? importing.content : '';
  const importTargetProject = importing?.targetProjectId ?? '';
  const importOrigin = importing?.bundleOrigin;
  // A preview answers one file for one project: an older one is never shown.
  const importSkillKey = `${importTargetProject}\n${importWorkflowContent}`;
  const currentPreview = importSkillPreview?.key === importSkillKey ? importSkillPreview : null;
  const importSkills = currentPreview?.preview;
  // A late preview must not replace the result of a submitted import.
  const importFailure = importing?.failure ?? currentPreview?.failure;
  useEffect(() => {
    if (!importWorkflowContent) return;
    let active = true;
    const key = `${importTargetProject}\n${importWorkflowContent}`;
    workflowsApi.previewImport({
      content: importWorkflowContent, project_id: importTargetProject || null,
      ...(importOrigin?.project_id === importTargetProject ? { bundle_origin: importOrigin } : {}),
    })
      .then(preview => { if (active) setImportSkillPreview({ key, preview }); })
      .catch(cause => {
        if (!active) return;
        if (!isLocalizedRefusal(cause)) {
          console.warn('Workflow import preview failed:', cause);
          setImportSkillPreview({ key });
          return;
        }
        setImportSkillPreview({ key, failure: { cause } });
      });
    return () => { active = false; };
  }, [importWorkflowContent, importTargetProject, importPreviewRound, importOrigin]);
  const importConnections = importSkills?.connections ?? [];
  // KT-2202 — the same workflow already here is updated, unless another copy is asked for.
  const importCopy = importSkills?.existing_copy;
  const importUpdates = !!importing?.updateCopy || (!!importCopy && !importing?.addCopy);
  const importToConfirm = importUpdates && !!importCopy?.to_confirm && importing?.updateCopy !== 'overwrite';
  const importMode: BundleCopyUpdate = importing?.updateCopy === 'overwrite' || importToConfirm ? 'overwrite' : 'if_unchanged';
  // Not once the import is done: the drawer then only lists what it left.
  const importAwaitsConnection = !importing?.done && importConnections.some(need => need.candidates.length === 0);
  useEffect(() => {
    if (!importAwaitsConnection) return;
    const refresh = () => setImportPreviewRound(round => round + 1);
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, [importAwaitsConnection]);
  // 0.6.0 UX pass — Launch modal state for workflows declaring variables.
  // null = no modal open. submitting=true = trigger in flight, fields disabled.
  const [launchingWorkflow, setLaunchingWorkflow] = useState<{
    workflow: Workflow;
    values: Record<string, string>;
    submitting: boolean;
    error: string | null;
  } | null>(null);
  const [detailWorkflow, setDetailWorkflow] = useState<Workflow | null>(null);
  const [detailRuns, setDetailRuns] = useState<WorkflowRun[]>([]);
  const [detailRunPageCount, setDetailRunPageCount] = useState(0);
  const [detailRunTotal, setDetailRunTotal] = useState(0);
  const [hasMoreDetailRuns, setHasMoreDetailRuns] = useState(false);
  const [loadingMoreRuns, setLoadingMoreRuns] = useState(false);
  const loadingMoreRunsRef = useRef(false);
  // KT-1100 — runs that changed nothing stay out of the list unless asked;
  // the ref keeps WebSocket refreshes on the current choice.
  const [showNoOpRuns, setShowNoOpRuns] = useState(false);
  const showNoOpRunsRef = useRef(false);
  const [detailNoOpHidden, setDetailNoOpHidden] = useState(0);
  // A run opened by its link and listed outside the page that holds it: counted with the list.
  const linkedRunRef = useRef<WorkflowRun | null>(null);
  // Throttle clock for mirroring WorkflowRunUpdated into the run list while a
  // local SSE run is streaming (see the useWebSocket handler below).
  const lastRunsRefetchRef = useRef(0);
  // The run status each workflow's list reload was asked for: one reload per change.
  const listRefetchedForRef = useRef(new Map<string, string>());
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [triggering, setTriggering] = useState<string | null>(null);
  // Race-free guard for handleTrigger / fireTrigger — `disabled={triggering===wf.id}`
  // is closure-stale between two synchronous clicks (the button re-render
  // hasn't happened yet), so a fast double-click on "Lancer" can call
  // workflowsApi.triggerStream twice in parallel and produce two runs of
  // the same workflow.
  const triggeringRef = useRef(false);
  const [cancellingRunIds, setCancellingRunIds] = useState<Set<string>>(new Set());

  // The exports of this page: what each carries and masks is said before the file leaves.
  const { start: startExport, dialog: exportDialog } = useExportFile();
  const exportItem = async (
    kind: ExportedKind, id: string, done: string, build: (excluded: string[], added: string[]) => Promise<ExportedFile>,
  ) => {
    try {
      await startExport({ kind, id, build, finish: async ({ blob }) => {
        await downloadExport(blob);
        toastProp?.(done, 'success');
        const notice = await exportRedactionNotice(blob, t, tp);
        if (notice) toastProp?.(notice, 'info');
      } });
    } catch (e) {
      toastProp?.(userError(e), 'error');
    }
  };

  // Live run state for SSE streaming
  const [liveRun, setLiveRun] = useState<{
    workflowId: string;
    runId: string | null;
    currentStep: string | null;
    stepIndex: number;
    totalSteps: number;
    completedSteps: StepResult[];
    /** Live agent output for the step currently in flight. Reset on each
     *  StepStart, accumulated on every StepProgress chunk, never moves to
     *  a completed slot (that's covered by `completedSteps[].output`). */
    currentStepText: string;
    startedAt: number;
    currentStepStartedAt: number | null;
    finished: boolean;
    status: string | null;
  } | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  // Abort the live-run SSE reader on unmount — it only stops WATCHING; the
  // backend run is unaffected. Without it the reader outlives tab switches.
  useEffect(() => () => { abortRef.current?.abort(); }, []);
  // Launch generation: abort() can't cancel an already-scheduled RAF or a
  // resolved read() microtask — callbacks must check they're still current.
  const launchGenRef = useRef(0);
  // openDetail response-ordering guard (see openDetail).
  const detailSeqRef = useRef(0);
  const detailScrollRef = useRef<HTMLDivElement>(null);

  const workflows = useMemo(() => workflowList ?? [], [workflowList]);
  // KT-561 — a step that names a deleted prompt or API fails on its next run,
  // not at deletion time; the person deleting would otherwise never learn why.
  const usageImpact = (count: number, key: 'qp.deleteImpact' | 'qa.deleteImpact') =>
    count === 0 ? t('automation.deleteImpactNone') : tp(key, count);
  // KT-1898 — Delete is the last item of each detail's menu: the impact is read
  // first, then said in the confirmation; a refusal is reported, never swallowed.
  const { confirm: askConfirm, dialog: confirmDialog } = useConfirm();
  const confirmDelete = async (name: string, impact: () => string | Promise<string>, remove: () => Promise<void>) => {
    let message: string;
    try {
      message = await impact();
    } catch {
      message = t('automation.deleteImpactUnknown');
    }
    const confirmed = await askConfirm({
      title: t('automation.deleteConfirmTitle', name),
      message,
      confirmLabel: t('automation.deleteConfirmButton'),
    });
    if (!confirmed) return;
    try {
      await remove();
    } catch (e) {
      toastProp?.(localizedRefusal(e, t, tp, locale), 'error');
    }
  };
  // Persist collapse state across reloads — same convention as the
  // discussions sidebar (`kronn:discCollapsedGroups`). Without this the
  // user re-collapses every project group on every nav back to this
  // page (UX feedback 2026-04-29). Different storage key from
  // discussions so the two lists track independently.
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>(() => {
    try {
      const saved = localStorage.getItem('kronn:wfCollapsedGroups');
      return saved ? JSON.parse(saved) as Record<string, boolean> : {};
    } catch { return {}; }
  });
  useEffect(() => {
    safeSetItem('kronn:wfCollapsedGroups', JSON.stringify(collapsedGroups));
  }, [collapsedGroups]);

  const groupedWorkflows = useMemo(() => {
    const groups: { key: string; label: string; workflows: WorkflowSummary[] }[] = [];
    const byProject = new Map<string, WorkflowSummary[]>();
    const noProject: WorkflowSummary[] = [];
    for (const wf of workflows) {
      if (wf.project_id) {
        const arr = byProject.get(wf.project_id) ?? [];
        arr.push(wf);
        byProject.set(wf.project_id, arr);
      } else {
        noProject.push(wf);
      }
    }
    // Group order mirrors the discussions sidebar: Favorites first
    // (cross-project, collapsible), then the "no project" bucket (shares
    // the `disc.general` wording — it used to be last + labelled "Sans
    // projet", which made the two panels feel like different products),
    // then one group per project. Pinned workflows also stay in their
    // project group (disc behaviour; React keys are scoped per group).
    const pinned = workflows.filter(wf => wf.pinned);
    if (pinned.length > 0) {
      groups.push({ key: '__favorites__', label: t('disc.favorites'), workflows: pinned });
    }
    if (noProject.length > 0) {
      groups.push({ key: '__global__', label: t('disc.general'), workflows: noProject });
    }
    for (const [pid, wfs] of byProject) {
      const label = wfs[0].project_name ?? pid;
      groups.push({ key: pid, label, workflows: wfs });
    }
    return groups;
  }, [workflows, t]);

  const automationResources = useMemo<AutomationResource[]>(() => {
    const resources = [
      ...workflows.map(workflow => {
        return {
          id: `workflows:${workflow.id}`, resourceId: workflow.id, kind: 'workflows' as const, name: workflow.name, projectId: workflow.project_id,
          pinned: workflow.pinned, searchText: `${workflow.name} ${workflow.project_name ?? ''} ${workflow.trigger_type}`,
          meta: [
            triggerKindLabel(t, workflow.trigger_type),
            tp('wf.card.stepCount', workflow.step_count),
            workflow.last_run ? runStatusLabel(t, workflow.last_run.status) : null,
          ].filter(Boolean).join(' · '),
          icon: workflow.enabled ? '⚡' : '○', updatedAt: workflow.created_at, workflow,
        };
      }),
      ...(quickApiList ?? []).map(quickApi => ({
        id: `quickApis:${quickApi.id}`, resourceId: quickApi.id, kind: 'quickApis' as const, name: quickApi.name, projectId: quickApi.project_id,
        pinned: quickApi.pinned, searchText: `${quickApi.name} ${quickApi.description ?? ''} ${quickApi.api_plugin_slug} ${quickApi.api_endpoint_path}`,
        meta: `${quickApi.api_method ?? 'GET'} · ${quickApi.api_endpoint_path}`, icon: quickApi.icon, updatedAt: quickApi.updated_at, quickApi,
      })),
      ...(quickPromptList ?? []).map(quickPrompt => ({
        id: `quickPrompts:${quickPrompt.id}`, resourceId: quickPrompt.id, kind: 'quickPrompts' as const, name: quickPrompt.name, projectId: quickPrompt.project_id,
        pinned: quickPrompt.pinned, searchText: `${quickPrompt.name} ${quickPrompt.description ?? ''} ${AGENT_LABELS[quickPrompt.agent] ?? quickPrompt.agent}`,
        meta: AGENT_LABELS[quickPrompt.agent] ?? quickPrompt.agent, icon: quickPrompt.icon, updatedAt: quickPrompt.updated_at, quickPrompt,
      })),
      ...(quickExecList ?? []).map(quickExec => ({
        id: `quickExecs:${quickExec.id}`, resourceId: quickExec.id, kind: 'quickExecs' as const, name: quickExec.name, projectId: quickExec.project_id,
        pinned: quickExec.pinned, searchText: `${quickExec.name} ${quickExec.description ?? ''} ${quickExec.command} ${quickExec.output_format}`,
        meta: `${quickExec.command} · ${quickExecFormatLabel(t, quickExec.output_format)}`, icon: quickExec.icon, updatedAt: quickExec.updated_at, quickExec,
      })),
      ...skillEntries.map(({ skill, projectIds, repository, used }) => ({
        // A project that no longer exists (or is hidden from this page) cannot
        // use the skill: it then reads as used by none.
        id: `skills:${skill.id}`, resourceId: skill.id, kind: 'skills' as const, name: skill.name, projectId: null, projectIds,
        available: !used, ...(repository ? { repository } : {}),
        pinned: skillFavorites.has(skill.id),
        searchText: `${skill.name} ${skill.description} ${repository?.relativePath ?? ''}`,
        meta: repository
          ? t('automation.skill.originRepository', repository.root)
          : `${t(`skills.${skill.category.toLowerCase()}`)} · ${t(skill.is_builtin ? 'skills.builtin' : 'skills.custom')}`,
        icon: skillIcon(skill.icon) || DEFAULT_SKILL_ICON, updatedAt: SKILL_UPDATED_AT, skill,
      })),
      // KT-1924 — profiles and directives have no project scope: a profile is
      // listed under the projects it is the default of.
      ...(profilesCatalog ?? []).map(profile => {
        const shown = profileText(profile, t);
        return {
          id: `profiles:${profile.id}`, resourceId: profile.id, kind: 'profiles' as const,
          name: profile.persona_name ? `${profile.persona_name} · ${shown.name}` : shown.name,
          projectId: null,
          projectIds: liveProjects.filter(project => project.default_profile_id === profile.id).map(project => project.id),
          pinned: instructionFavorites.profiles.has(profile.id),
          searchText: `${shown.name} ${shown.role} ${profile.name} ${profile.persona_name} ${profile.role}`,
          meta: `${t(`profiles.${profile.category.toLowerCase()}`)} · ${t(profile.is_builtin ? 'profiles.builtin' : 'profiles.custom')}`,
          icon: profile.avatar || '👤', updatedAt: SKILL_UPDATED_AT, profile,
        };
      }),
      ...(directivesCatalog ?? []).map(directive => {
        const shown = directiveText(directive, t);
        return {
          id: `directives:${directive.id}`, resourceId: directive.id, kind: 'directives' as const, name: shown.name,
          projectId: null,
          pinned: instructionFavorites.directives.has(directive.id),
          searchText: `${shown.name} ${shown.description} ${directive.name} ${directive.description}`,
          meta: `${t(`directives.${directive.category.toLowerCase()}`)} · ${t(directiveOrigin(directive) === 'personal' ? 'directives.custom' : 'directives.builtin')}`,
          icon: directive.icon || '📋', updatedAt: SKILL_UPDATED_AT, directive,
        };
      }),
    ].map(resource => ({ ...resource, lastOpenedAt: automationLastOpened[resource.id] ?? null }));
    // The Recent chip is a history: newest opening first, favorites not pulled up.
    return sortAutomationResources(
      resources,
      automationRecentFilter ? 'opened' : automationSort,
      automationSortReversed,
      { pinnedFirst: !automationRecentFilter },
    );
  }, [automationLastOpened, automationRecentFilter, automationSort, automationSortReversed, directivesCatalog, instructionFavorites, liveProjects, profilesCatalog, quickApiList, quickExecList, quickPromptList, skillEntries, skillFavorites, t, tp, workflows]);
  const selectedProfile = selectedProfileId ? profilesCatalog?.find(item => item.id === selectedProfileId) ?? null : null;
  const selectedDirective = selectedDirectiveId ? directivesCatalog?.find(item => item.id === selectedDirectiveId) ?? null : null;
  const selectedQuickPrompt = selectedQuickPromptId
    ? quickPromptList?.find(item => item.id === selectedQuickPromptId) ?? null
    : null;
  const visibleQuickPrompts = selectedQuickPromptId
    ? (quickPromptList ?? []).filter(item => item.id === selectedQuickPromptId)
    : sortedQuickPrompts;
  const visibleQuickApis = selectedQuickApiId
    ? (quickApiList ?? []).filter(item => item.id === selectedQuickApiId)
    : sortedQuickApis;
  const visibleQuickExecs = selectedQuickExecId
    ? (quickExecList ?? []).filter(item => item.id === selectedQuickExecId)
    : (quickExecList ?? []);
  const selectedSkillEntry = selectedSkillId ? skillEntryById.get(selectedSkillId) ?? null : null;
  const selectedSkill = selectedSkillEntry?.skill ?? null;
  // The cards of the Skills type: the skills a project uses, then — folded
  // away — the ones no project does.
  const sortedSkillEntries = useMemo(
    () => [...skillEntries].sort((a, b) => a.skill.name.localeCompare(b.skill.name, undefined, { sensitivity: 'base', numeric: true })),
    [skillEntries],
  );
  // The used skills split into Kronn's and the user's, like the project card
  // (KT-1140); the unused ones stay folded below, as there.
  const skillGroups = groupSkills(
    sortedSkillEntries.filter(entry => entry.used),
    entry => catalogSkillTraits(entry.skill, entry.repository, entry.syncStates),
  );
  const availableSkillEntries = sortedSkillEntries.filter(entry => !entry.used);
  const renderSkillCard = (entry: AutomationSkillEntry) => (
    <SkillCard
      key={entry.id}
      skill={entry.skill}
      pinned={skillFavorites.has(entry.id)}
      onTogglePinned={() => toggleSkillFavorite(entry.id)}
      projectCount={entry.projectIds.length}
      {...(entry.repository ? { repository: entry.repository } : {})}
      syncStates={entry.syncStates}
      onOpen={() => openSkill(entry.skill)}
    />
  );
  useEffect(() => {
    if (!invalidWorkflowSelection && !invalidQuickPromptSelection
      && !invalidQuickApiSelection && !invalidQuickExecSelection && !invalidSkillSelection
      && !invalidProfileSelection && !invalidDirectiveSelection) return;
    const timeoutId = window.setTimeout(() => {
      if (invalidWorkflowSelection) {
        setSelectedId(null);
        setDetailWorkflow(null);
      }
      if (invalidQuickPromptSelection) setSelectedQuickPromptId(null);
      if (invalidQuickApiSelection) setSelectedQuickApiId(null);
      if (invalidQuickExecSelection) setSelectedQuickExecId(null);
      if (invalidSkillSelection) setSelectedSkillId(null);
      if (invalidProfileSelection) setSelectedProfileId(null);
      if (invalidDirectiveSelection) setSelectedDirectiveId(null);
    }, 0);
    return () => window.clearTimeout(timeoutId);
  }, [
    invalidProfileSelection,
    invalidDirectiveSelection,
    invalidQuickApiSelection,
    invalidQuickExecSelection,
    invalidQuickPromptSelection,
    invalidSkillSelection,
    invalidWorkflowSelection,
  ]);

  const toggleGroup = (key: string) => {
    setCollapsedGroups(prev => ({ ...prev, [key]: !prev[key] }));
  };

  const fetchRunPage = async (id: string, offset: number, pageSize: number) => {
    const hideNoOp = !showNoOpRunsRef.current;
    const [runs, total, all] = await Promise.all([
      workflowsApi.listRuns(id, pageSize, offset, true, hideNoOp),
      workflowsApi.countRuns(id, hideNoOp),
      hideNoOp ? workflowsApi.countRuns(id) : Promise.resolve(null),
    ]);
    return {
      runs,
      total,
      hasMore: offset + runs.length < total,
      noOpHidden: all == null ? 0 : Math.max(0, all - total),
    };
  };

  const openDetail = async (id: string, runId?: string, runLimit = RUN_FETCH_PAGE_SIZE) => {
    // The workflow list and detail are independently scrollable on desktop.
    // Keep the user's position in a long list, but always reveal the top of
    // the newly selected workflow instead of leaving its detail scrolled down.
    if (detailScrollRef.current) detailScrollRef.current.scrollTop = 0;
    setSelectedId(id);
    setFocusRunId(runId ?? null);
    setLoadingDetail(true);
    setHasMoreDetailRuns(false);
    // Out-of-order guard: click A (slow fetch) then B (fast) — A's response
    // landing last must not repaint the panel with A while selectedId is B.
    const seq = ++detailSeqRef.current;
    try {
      const [wf, page, focusedRun] = await Promise.all([
        workflowsApi.get(id),
        fetchRunPage(id, 0, runLimit),
        runId ? workflowsApi.getRun(id, runId).catch(() => /* a deleted run: the page falls back to the list */ null) : Promise.resolve(null),
      ]);
      if (detailSeqRef.current !== seq) return;
      setDetailWorkflow(wf);
      const appended = !!focusedRun && !page.runs.some(run => run.id === focusedRun.id);
      const runs = !focusedRun ? page.runs
        : appended ? [...page.runs, focusedRun]
          : page.runs.map(run => run.id === focusedRun.id ? focusedRun : run);
      setDetailRuns(runs);
      setDetailRunPageCount(page.runs.length);
      // A run opened by its link is listed even when the page hides it (no
      // change): the counts include it, as the list does.
      const hiddenLinked = appended && !showNoOpRunsRef.current && isNoOpRun(focusedRun);
      linkedRunRef.current = hiddenLinked ? focusedRun : null;
      setDetailRunTotal(page.total + (hiddenLinked ? 1 : 0));
      setDetailNoOpHidden(Math.max(0, page.noOpHidden - (hiddenLinked ? 1 : 0)));
      setHasMoreDetailRuns(page.hasMore);
    } catch (e) {
      console.warn('Workflow action failed:', e);
    } finally {
      if (detailSeqRef.current === seq) setLoadingDetail(false);
    }
  };

  // KT-2329 — a file named as an existing workflow, Quick Prompt or quick action of its kind:
  // the drawer warns and offers a free name. An update in place of its own tracked copy is
  // not a name clash (KT-2202).
  const importTakenNames = (importing?.kind === 'workflow' ? workflows
    : importing?.kind === 'qp' ? quickPromptList
      : importing?.kind === 'qa' ? quickApiList
        : importing?.kind === 'qe' ? quickExecList : null)?.map(item => item.name) ?? [];
  const importNameTaken = !!importing?.kind
    && !importUpdates
    && importTakenNames.includes(importing.preview.name);
  const suggestedImportName = importNameTaken
    ? distinctName(importing.preview.name, importTakenNames) : '';
  // The name typed in its place is checked too: one already taken would import a duplicate.
  const typedImportName = importNameTaken ? (importing?.importName?.trim() || suggestedImportName) : '';
  const typedImportNameTaken = importNameTaken && importTakenNames.includes(typedImportName);
  // The ref guard stops two synchronous clicks from importing twice;
  // `disabled={importingSubmit}` alone reads a stale render.
  const confirmImport = useAsyncGuard(async () => {
    const current = importing;
    if (!current?.kind || typedImportNameTaken) return;
    setImportingSubmit(true);
    try {
      const projectId = current.targetProjectId || null;
      const tracked = current.bundleOrigin?.project_id === current.targetProjectId;
      // KT-2329 — a Quick Prompt or quick action whose name is taken: the name the drawer offered
      // replaces it in the file, so the import creates it under that name in one request.
      const quickName = importNameTaken ? (current.importName?.trim() || suggestedImportName) : '';
      const named = (field: 'quick_prompt' | 'quick_api' | 'quick_exec') => {
        if (!quickName) return current.content;
        const envelope = JSON.parse(current.content) as Record<string, unknown>;
        return JSON.stringify({ ...envelope, [field]: { ...(envelope[field] as object), name: quickName } });
      };
      const quickDone = quickName || current.preview.name;
      let left: ConnectionImportNote[] = [];
      if (current.kind === 'workflow') {
        const { workflow: imported, connection_notes: notes } = await workflowsApi.importWorkflow({
          content: current.content, project_id: projectId, skill_choices: importSkillChoices,
          connection_choices: connectionChoices(importConnections, importConnectionPicks),
          // A bundle is tracked in its own project only: imported elsewhere it is a plain copy.
          ...(tracked ? { bundle_origin: current.bundleOrigin } : {}),
          ...(importUpdates ? { update_copy: importMode, data_choices: dataChoices(importSkills?.data ?? [], current.dataPicks ?? {}), ...(importCopy ? { update_seen: importCopy.seen } : {}) } : {}),
        });
        // An update in place keeps the workflow it updates, name included (KT-2202).
        const updated = importUpdates;
        // KT-2329 — the import takes the file's name: a taken one is replaced by the name the drawer offered.
        // A failed rename leaves the import done, so it is reported apart and never retried as a new import.
        let name = current.preview.name;
        const wanted = importNameTaken && !updated ? (current.importName?.trim() || suggestedImportName) : null;
        if (wanted && wanted !== imported.name) {
          try {
            await workflowsApi.update(imported.id, { name: wanted });
            name = wanted;
          } catch (e) {
            if (toastProp && !isStrongDeclined(e)) toastProp(localizedRefusal(e, t, tp, locale), 'error');
          }
        }
        if (toastProp) toastProp(t(updated ? 'imp.workflowUpdated' : 'imp.workflowDone').replace('{name}', name), 'success');
        refetch();
        setTab('workflows');
        window.dispatchEvent(new Event('kronn:pages-activated'));
        setJustImported({ id: imported.id, list: workflowList });
        void openDetail(imported.id);
        // KT-2203 — what the server stored and left to configure, from its
        // notes alone: the drawer stays open on them, as the Artifact dialog.
        const dropped = updated ? importCopy?.dropped ?? [] : [];
        if ((notes && notes.length > 0) || dropped.length > 0) {
          setImporting({ ...current, done: notes ?? [], dropped });
          return;
        }
      } else if (current.kind === 'qp') {
        const imported = await quickPromptsApi.importQp({ content: named('quick_prompt'), project_id: projectId }, got => { left = got; });
        if (toastProp) toastProp(t('imp.qpDone').replace('{name}', quickDone), 'success');
        refetchQP();
        setTab('quickPrompts');
        setSelectedQuickPromptId(imported.id);
      } else if (current.kind === 'qa') {
        const imported = await quickApisApi.importQa({ content: named('quick_api'), project_id: projectId }, got => { left = got; });
        if (toastProp) toastProp(t('imp.qaDone').replace('{name}', quickDone), 'success');
        refetchQA();
        setTab('quickApis');
        setSelectedQuickApiId(imported.id);
      } else {
        const imported = await quickExecsApi.import({ content: named('quick_exec'), project_id: projectId });
        if (toastProp) toastProp(t('imp.qeDone').replace('{name}', quickDone), 'success');
        refetchQE();
        setTab('quickExecs');
        setSelectedQuickExecId(imported.id);
      }
      // The connection it is left without, said where the import was made.
      setImporting(left.length > 0 ? { ...current, done: left } : null);
    } catch (e) {
      if (isStrongDeclined(e)) return;
      if (current.kind === 'workflow' && isLocalizedRefusal(e)) {
        setImporting({ ...current, failure: { cause: e } });
        // The data here may have changed since they were shown: the next try starts from them as they are.
        if (current.dataPicks) setImportPreviewRound(round => round + 1);
      } else {
        toastProp?.(localizedRefusal(e, t, tp, locale), 'error');
      }
    } finally {
      setImportingSubmit(false);
    }
  });

  // KT-1990: the library Artifacts made from the runs go with them, so the
  // confirmation counts them, apart from the runs' own working files.
  // KT-1999: one delete of runs at a time; a click while the count is read,
  // or while a delete runs, asks nothing and deletes nothing. A refused
  // delete (a run already deleted elsewhere answers `Run not found`) says why
  // and the runs are read again, so a run that is gone leaves the list.
  const deleteRuns = useAsyncGuard(async (runId: string | null) => {
    const workflow = detailWorkflow;
    if (!workflow) return;
    const artifacts = await (runId
      ? workflowsApi.stepArtifactCount(workflow.id, runId)
      : workflowsApi.stepArtifactCount(workflow.id))
      .then(answer => answer.count, () => null);
    const confirmation = runId
      ? deleteRunConfirmation(t, tp, artifacts)
      : deleteAllRunsConfirmation(t, tp, detailRunTotal + detailNoOpHidden, artifacts);
    if (!confirm(confirmation)) return;
    try {
      // KT-1197: a run whose folder holds work stays, and the answer says why.
      const outcome = runId
        ? await workflowsApi.deleteRun(workflow.id, runId)
        : await workflowsApi.deleteAllRuns(workflow.id);
      const firstKept = outcome.kept[0];
      const notes = [
        firstKept && tp('wf.deleteRunsKept', outcome.kept.length, firstKept.reason),
        outcome.kept_branches.length > 0
          && t('wf.deleteRunsBranches', outcome.kept_branches.join(', ')),
      ].filter(Boolean);
      if (notes.length > 0) toastProp?.(notes.join(' '), 'info');
    } catch (e) {
      if (toastProp) toastProp(localizedRefusal(e, t, tp, locale), 'error');
    }
    openDetail(workflow.id);
    refetch();
  });

  // The workflow in the address when the page opened: its detail loads once
  // the list is in.
  const openedAddressedWorkflow = useRef(false);
  useEffect(() => {
    if (openedAddressedWorkflow.current || !workflowList) return;
    openedAddressedWorkflow.current = true;
    if (postImprovedQpId) return;
    if (initialAutomationNavigation.tab !== 'workflows'
      || !initialAutomationNavigation.resourceId
      || !workflowList.some(item => item.id === initialAutomationNavigation.resourceId)) return;
    const resourceId = initialAutomationNavigation.resourceId;
    const runId = focusRunId ?? undefined;
    const timeoutId = window.setTimeout(() => { void openDetail(resourceId, runId); }, 0);
    // Reads the address at mount only: later addresses must not re-run it.
    return () => window.clearTimeout(timeoutId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workflowList]);

  // KT-1017 — writes the suggested rewrite the user reviewed and accepted.
  const applyUnsafeFix = async (issue: UnsafeExecStep) => {
    const workflow = detailWorkflow;
    const fixed = issue.suggested_args;
    if (!workflow || !fixed) return;
    const rewrite = (chain: WorkflowStep[]) => chain.map(step => {
      if (step.name !== issue.step_name) return step;
      if (issue.phase === 'source') {
        const config = step.collect_api_data;
        if (!config) return step;
        return {
          ...step,
          collect_api_data: {
            ...config,
            sources: config.sources.map(source =>
              source.alias === issue.source_alias && source.quick_exec
                ? { ...source, quick_exec: { ...source.quick_exec, args: fixed } }
                : source),
          },
        };
      }
      return issue.phase === 'setup'
        ? { ...step, exec_setup_args: fixed }
        : { ...step, exec_args: fixed };
    });
    try {
      const updated = await workflowsApi.update(
        workflow.id,
        issue.on_failure ? { on_failure: rewrite(workflow.on_failure ?? []) } : { steps: rewrite(workflow.steps) },
      );
      setDetailWorkflow(current => current?.id === workflow.id ? updated : current);
      void refetch();
      toastProp?.(t('wf.unsafeApplied', issue.step_name), 'success');
    } catch (error) {
      if (!isStrongDeclined(error)) toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
    }
  };

  // KT-2713 — the server approves the lines as shown, or nothing: it never
  // saves the steps this page holds.
  const approveUnsafeStep = async (...issues: Pick<UnsafeExecStep, 'step_name' | 'on_failure' | 'approval_hash'>[]) => {
    const workflow = detailWorkflow;
    if (!workflow) return;
    const hashes = new Map(issues.flatMap(issue => (issue.approval_hash ? [[issue.approval_hash, issue] as const] : [])));
    const names = [...new Map(issues.map(issue => [`${issue.on_failure}:${issue.step_name}`, issue.step_name])).values()];
    try {
      let updated: Workflow;
      if (issues.every(issue => issue.approval_hash)) {
        const lines = [...hashes].map(([approval_hash, { step_name, on_failure }]) => (
          { workflow_id: workflow.id, step: step_name, on_failure, approval_hash }));
        const outcome = await approveShownLines(lines, []);
        updated = await workflowsApi.get(workflow.id);
        if (outcome === 'changed') toastProp?.(t('wf.unsafeChanged'), 'error');
        else toastProp?.(tp('wf.unsafeApproved', names.length, names.join(', ')), 'success');
      } else {
        // KT-2212 round 14 (N4) — on a step a trust level approved, the human's
        // approval replaces the level's: `exec_approved_by_trust: false` says so.
        // No line names it, so the save names the version this page shows.
        const [issue] = issues;
        if (!issue) return;
        const approve = (chain: WorkflowStep[]) => chain.map(step => (
          step.name === issue.step_name
            ? {
                ...step,
                exec_unmodelled_args_approved: true,
                ...(step.exec_approved_by_trust ? { exec_approved_by_trust: false } : {}),
              }
            : step
        ));
        updated = await workflowsApi.update(
          workflow.id,
          {
            ...(issue.on_failure ? { on_failure: approve(workflow.on_failure ?? []) } : { steps: approve(workflow.steps) }),
            expected_updated_at: workflow.updated_at,
          },
        );
        toastProp?.(tp('wf.unsafeApproved', 1, issue.step_name), 'success');
      }
      setDetailWorkflow(current => current?.id === workflow.id ? updated : current);
      void refetch();
    } catch (error) {
      if (isStrongDeclined(error)) return;
      if (!(error instanceof ApiRequestError && error.code === 'changed_meanwhile')) {
        toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
        return;
      }
      toastProp?.(t('wf.unsafeChanged'), 'error');
      const fresh = await workflowsApi.get(workflow.id).catch(() => /* null is handled just below */ null);
      if (fresh) setDetailWorkflow(current => current?.id === workflow.id ? fresh : current);
    }
  };

  const changeStepAgent = async (stepIndex: number, agent: AgentType, tier: ModelTier, connectionId?: string | null) => {
    const workflow = detailWorkflow;
    const step = workflow?.steps[stepIndex];
    if (!workflow || !step || (step.step_type && step.step_type.type !== 'Agent')) return;
    const currentTier = step.agent_settings?.tier ?? 'default';
    if (step.agent === agent && currentTier === tier
      && (step.agent_settings?.connection_id ?? null) === (connectionId ?? null)) return;

    // Selecting an abstract tier explicitly clears any concrete model. A
    // concrete model wins over the tier at runtime, so preserving it here
    // would make the newly selected mode look active without taking effect.
    const steps = workflow.steps.map((current, index) =>
      index === stepIndex
        ? {
            ...current,
            agent,
            agent_settings: agentSettingsForSelection(current.agent_settings, tier, connectionId),
          }
        : current
    );
    try {
      const updated = await workflowsApi.update(workflow.id, { steps });
      setDetailWorkflow(current => current?.id === workflow.id ? updated : current);
      void refetch();
      toastProp?.(
        t('wf.stepAgentChanged', step.name, AGENT_LABELS[agent] ?? agent),
        'success',
      );
    } catch (error) {
      if (!isStrongDeclined(error)) toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
      throw error;
    }
  };

  // KT-1697 — a Decide step's model, saved the moment it is picked. The card
  // shows the choice at once and goes back to the saved one if the save fails.
  const changeStepDecisionModel = async (stepIndex: number, choice: DecisionModelChoice) => {
    const workflow = detailWorkflow;
    const step = workflow?.steps[stepIndex];
    if (!workflow || !step) return;
    try {
      const saved = await saveDecisionModel(workflow, stepIndex, choice, {
        show: shown => setDetailWorkflow(current => current?.id === workflow.id ? shown : current),
        save: steps => workflowsApi.update(workflow.id, { steps }),
      });
      if (!saved) return;
      void refetch();
      toastProp?.(t('decisionPicker.changed', step.name, choice.model ?? t('decisionPicker.defaultShort')), 'success');
    } catch (error) {
      if (!isStrongDeclined(error)) toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
      throw error;
    }
  };

  // KT-1696 — a change of a step's shadows or of its merge saves at once, like
  // the main agent: shown first, put back with the reason if the save fails.
  const changeStepShadows = async (stepIndex: number, edit: ShadowEdit) => {
    const workflow = detailWorkflow;
    const step = workflow?.steps[stepIndex];
    if (!workflow || !step || (step.step_type && step.step_type.type !== 'Agent')) return;
    const next = { ...step, shadows: edit.shadows };
    const edited = edit.merge === undefined ? next : withOptionalField(next, 'shadow_merge', edit.merge ?? undefined);
    const withStep = (replacement: WorkflowStep) => (current: Workflow | null): Workflow | null =>
      (current?.id === workflow.id
        ? { ...current, steps: current.steps.map((existing, index) => (index === stepIndex ? replacement : existing)) }
        : current);
    setDetailWorkflow(withStep(edited));
    try {
      const updated = await workflowsApi.update(workflow.id, { steps: workflow.steps.map((existing, index) => (index === stepIndex ? edited : existing)) });
      setDetailWorkflow(current => current?.id === workflow.id ? updated : current);
      void refetch();
    } catch (error) {
      setDetailWorkflow(withStep(step));
      if (!isStrongDeclined(error)) toastProp?.(t('wf.shadow.rows.saveFailed', localizedRefusal(error, t, tp, locale)), 'error');
    }
  };

  // The address changed under the page — Back, a link, a jump from another
  // page: follow it. What the page itself just reported is already in place.
  const selectionTab = selection?.tab;
  const selectionResourceId = selection?.resourceId;
  const selectionRunId = selection?.runId ?? null;
  const selectionEditor = selection?.editor ?? null;
  useEffect(() => {
    if (!selectionTab) return;
    const target: AutomationSelection = {
      tab: selectionTab, resourceId: selectionResourceId ?? null, runId: selectionRunId, editor: selectionEditor,
    };
    if (currentSelectionRef.current && sameAutomationSelection(target, currentSelectionRef.current)) return;
    const timeoutId = window.setTimeout(() => {
      setTab(target.tab);
      setAutomationKindFilter(target.tab);
      // The wizard is open exactly when the address says so.
      setShowCreate(target.tab === 'workflows' && target.editor === 'create');
      if (target.editor !== 'edit') { setEditingWorkflow(null); setPendingEditId(null); }
      if (target.tab === 'workflows') {
        if (target.editor === 'create') { setSelectedId(null); setDetailWorkflow(null); }
        else if (target.resourceId) {
          if (target.editor === 'edit') setPendingEditId(target.resourceId);
          void openDetail(target.resourceId, target.runId ?? undefined);
        }
        else { setSelectedId(null); setDetailWorkflow(null); }
      } else if (target.tab === 'quickPrompts') setSelectedQuickPromptId(target.resourceId);
      else if (target.tab === 'quickApis') setSelectedQuickApiId(target.resourceId);
      else if (target.tab === 'quickExecs') setSelectedQuickExecId(target.resourceId);
      else if (target.tab === 'profiles') setSelectedProfileId(target.resourceId);
      else if (target.tab === 'directives') setSelectedDirectiveId(target.resourceId);
      else setSelectedSkillId(target.resourceId);
    }, 0);
    return () => {
      window.clearTimeout(timeoutId);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectionTab, selectionResourceId, selectionRunId, selectionEditor, addressToken]);

  // The edit address's workflow is loaded: the wizard opens on it.
  if (pendingEditId && detailWorkflow?.id === pendingEditId) {
    setPendingEditId(null);
    // `/workflows/<id>/edit#shadow` opens the wizard on the shadow settings.
    setEditSection(window.location.hash === `#${SHADOW_SECTION_HASH}` ? 'shadow' : null);
    setEditingWorkflow(detailWorkflow);
  }

  // 0.8.2 — Live workflow-run updates. The SSE stream is tab-local: if the
  // user opens the workflow detail in a *different* tab while a run is in
  // flight (or after a hard refresh on a paused Gate), liveRun is null and
  // the page never updates. WorkflowRunUpdated is broadcast on every
  // status flip + step transition; we mirror it into detailRuns so the
  // Gate appears live without the user having to F5.
  useWebSocket((msg) => {
    if (msg.type !== 'workflow_run_updated') return;
    // KT-2329 — a sidebar row shows its last run's status (« waiting for
    // approval » after a gate): a run that changed it reloads the list.
    const listed = workflowList?.find(item => item.id === msg.workflow_id);
    const rowStatus = `${msg.run_id}:${msg.status}`;
    if (listed && `${listed.last_run?.id}:${listed.last_run?.status}` !== rowStatus
      && listRefetchedForRef.current.get(msg.workflow_id) !== rowStatus) {
      listRefetchedForRef.current.set(msg.workflow_id, rowStatus);
      refetchWorkflowList();
    }
    if (!detailWorkflow || msg.workflow_id !== detailWorkflow.id) return;
    // During our own SSE-driven run, the blue live view already streams the
    // in-flight step. We STILL mirror WorkflowRunUpdated into the run list so
    // per-step statuses and the in-progress history card refresh without an
    // F5 — but THROTTLED (≤ 1×/3.5s) so the streaming <pre> never flickers.
    const activeLocalRun = liveRun && liveRun.workflowId === detailWorkflow.id && !liveRun.finished;
    if (activeLocalRun) {
      const nowTs = Date.now();
      if (nowTs - lastRunsRefetchRef.current < 3500) return;
      lastRunsRefetchRef.current = nowTs;
    }
    fetchRunPage(
      detailWorkflow.id,
      0,
      Math.max(RUN_FETCH_PAGE_SIZE, detailRunPageCount),
    ).then(page => {
      linkedRunRef.current = null;
      setDetailRuns(page.runs);
      setDetailRunPageCount(page.runs.length);
      setDetailRunTotal(page.total);
      setDetailNoOpHidden(page.noOpHidden);
      setHasMoreDetailRuns(page.hasMore);
    }).catch(() => { /* the poll reads it again */ });
  });

  const toggleNoOpRuns = async () => {
    if (!detailWorkflow) return;
    const next = !showNoOpRunsRef.current;
    showNoOpRunsRef.current = next;
    setShowNoOpRuns(next);
    try {
      const page = await fetchRunPage(detailWorkflow.id, 0, Math.max(RUN_FETCH_PAGE_SIZE, detailRunPageCount));
      linkedRunRef.current = null;
      setDetailRuns(page.runs);
      setDetailRunPageCount(page.runs.length);
      setDetailRunTotal(page.total);
      setDetailNoOpHidden(page.noOpHidden);
      setHasMoreDetailRuns(page.hasMore);
    } catch (e) {
      console.warn('Workflow run history load failed:', e);
    }
  };

  const loadMoreDetailRuns = async (amount: number | 'all') => {
    if (!detailWorkflow || loadingMoreRunsRef.current) return;
    loadingMoreRunsRef.current = true;
    setLoadingMoreRuns(true);
    try {
      let nextRuns: WorkflowRun[] = [];
      let nextOffset = detailRunPageCount;
      let total = detailRunTotal;
      if (amount === 'all') {
        const hideNoOp = !showNoOpRunsRef.current;
        total = await workflowsApi.countRuns(detailWorkflow.id, hideNoOp);
        while (nextOffset < total) {
          const page = await workflowsApi.listRuns(
            detailWorkflow.id,
            Math.min(RUN_FETCH_MAX_PAGE_SIZE, total - nextOffset),
            nextOffset,
            true,
            hideNoOp,
          );
          if (page.length === 0) break;
          nextRuns = [...nextRuns, ...page];
          nextOffset += page.length;
        }
      } else {
        const page = await fetchRunPage(detailWorkflow.id, nextOffset, amount);
        nextRuns = page.runs;
        nextOffset += page.runs.length;
        total = page.total;
      }
      setDetailRuns(current => {
        const seen = new Set(current.map(run => run.id));
        return [...current, ...nextRuns.filter(run => !seen.has(run.id))];
      });
      const linked = linkedRunRef.current;
      if (linked && nextRuns.some(run => run.id === linked.id)) linkedRunRef.current = null;
      setDetailRunPageCount(nextOffset);
      setDetailRunTotal(total + (linkedRunRef.current ? 1 : 0));
      setHasMoreDetailRuns(nextOffset < total);
    } catch (e) {
      console.warn('Workflow run history load failed:', e);
    } finally {
      loadingMoreRunsRef.current = false;
      setLoadingMoreRuns(false);
    }
  };

  /** 0.6.0 UX pass — actually fire the trigger (with optional variables).
   *  Split out so handleTrigger can intercept and show the launch modal
   *  first when a workflow declares manual variables. */
  const fireTrigger = async (id: string, variables?: Record<string, string>) => {
    setTriggering(id);
    // Re-acquire the one-launch-at-a-time guard — the modal path released it
    // so the user could cancel, and its submit calls fireTrigger directly.
    triggeringRef.current = true;

    // Stop watching any previous launch's stream before resetting liveRun.
    abortRef.current?.abort();
    const gen = ++launchGenRef.current;
    const isCurrent = () => launchGenRef.current === gen;

    // Reset live run
    setLiveRun({
      workflowId: id,
      runId: null,
      currentStep: null,
      stepIndex: 0,
      totalSteps: 0,
      completedSteps: [],
      currentStepText: '',
      startedAt: Date.now(),
      currentStepStartedAt: null,
      finished: false,
      status: null,
    });

    const abort = new AbortController();
    abortRef.current = abort;

    // 0.7.0 — bound + coalesce live-progress chunks.
    //
    // Without this fix, the workflow page lagged hard whenever an Agent
    // step ran longer than ~5 min: tool-call streaming emits chunks at
    // 10-20/s, each one triggered a setLiveRun → React re-render of the
    // full <pre>currentStepText</pre>. The buffer also grew unbounded
    // (1MB+ on heavy implements). Two compounding problems:
    //   1. setState rate (every chunk = re-render storm)
    //   2. buffer size (re-rendering 1MB of text on every chunk)
    //
    // The fix:
    //   1. Coalesce chunks within a single animation frame (~60fps cap).
    //      All chunks that arrive between two RAFs land in one setState.
    //   2. FIFO-drop oldest content past `LIVE_BUFFER_MAX` chars. Live
    //      view shows the most recent activity — older chunks are
    //      already off-screen anyway.
    const LIVE_BUFFER_MAX = 50_000;
    let pendingChunks = '';
    let rafId: number | null = null;
    const flushChunks = () => {
      rafId = null;
      const chunks = pendingChunks;
      if (!chunks || !isCurrent()) return;
      pendingChunks = '';
      setLiveRun(prev => {
        if (!prev) return prev;
        return {
          ...prev,
          currentStepText: appendLiveBuffer(prev.currentStepText, chunks, LIVE_BUFFER_MAX),
        };
      });
    };

    await workflowsApi.triggerStream(
      id,
      (data) => {
        if (!isCurrent()) return;
        // New step kicks off — wipe the live text buffer so chunks from
        // the previous step don't bleed into the new one. Stamp the
        // step's start time so the per-step elapsed badge ticks from 0
        // (and not from the workflow start).
        pendingChunks = ''; // discard any in-flight chunks from the prior step
        setLiveRun(prev => prev ? {
          ...prev,
          currentStep: data.step_name,
          stepIndex: data.step_index,
          totalSteps: data.total_steps,
          currentStepText: '',
          currentStepStartedAt: Date.now(),
        } : prev);
      },
      (stepResult) => {
        if (!isCurrent()) return;
        pendingChunks = '';
        setLiveRun(prev => prev ? {
          ...prev,
          currentStep: null,
          completedSteps: [...prev.completedSteps, stepResult],
          currentStepText: '',
          currentStepStartedAt: null,
        } : prev);
      },
      (data) => {
        if (!isCurrent()) return;
        if (rafId !== null) { cancelAnimationFrame(rafId); rafId = null; }
        pendingChunks = '';
        setLiveRun(prev => prev ? { ...prev, finished: true, status: data.status, currentStep: null } : prev);
        triggeringRef.current = false;
        setTriggering(null);
        refetch();
        if (selectedId === id) openDetail(id);
      },
      (error, refusal, lost) => {
        if (!isCurrent()) return;
        if (rafId !== null) { cancelAnimationFrame(rafId); rafId = null; }
        console.warn('Workflow trigger error:', error);
        // Toast, because the card path renders nothing for a finished-failed
        // liveRun — the failure would otherwise be invisible.
        const agentsRefusal = workflowLaunchRefusal(t, error, agentStates);
        const configRefusal = configRefusalText(t, refusal?.code, refusal?.params);
        if (lost) {
          // KT-2386 — the connection broke, not the run: the reloaded run list shows where it stands.
          // A launch Kronn never confirmed is an error; a confirmed run goes on.
          toastProp?.(error, lost.runId ? 'info' : 'error');
          setLiveRun(null);
        } else if (configRefusal) {
          // Refused before its run existed: the readiness panel holds the fix.
          toastProp?.(configRefusal, 'error');
          setLiveRun(prev => prev && !prev.runId ? null : prev);
        } else if (agentsRefusal) {
          // Refused before its run existed: no run to show as failed.
          toastProp?.(agentsRefusal, 'error', manageAgents);
          setLiveRun(prev => prev && !prev.runId ? null : prev);
        } else {
          toastProp?.(runFailureText(t, error) ?? t('wf.triggerFailed', error), 'error');
          setLiveRun(prev => prev ? { ...prev, finished: true, status: 'Failed', currentStep: null } : prev);
        }
        triggeringRef.current = false;
        setTriggering(null);
        // A run row may still have been created before the error — show it.
        // A lost launch's run is opened by its id: listed even when it is a folded no-op.
        refetch();
        if (selectedId === id) openDetail(id, lost?.runId ?? undefined);
      },
      abort.signal,
      variables,
      // Live progress — accumulate into a coalescing buffer; flush on
      // the next animation frame. The workflow live view reads
      // `currentStepText` to render the streaming agent output for the
      // in-flight step.
      (text) => {
        if (!isCurrent()) return;
        pendingChunks += text;
        if (rafId === null) {
          rafId = requestAnimationFrame(flushChunks);
        }
      },
      // run_start carries the backend-minted run_id — needed for the
      // Stop button to call cancelRun(workflowId, runId). Without it,
      // the live view can't address the run it's watching.
      (runId) => {
        if (!isCurrent()) return;
        setLiveRun(prev => prev ? { ...prev, runId } : prev);
      },
    );
  };

  /** 0.6.0 UX pass — entry point for "Lancer". 0.8.1: also auto-detects
   *  unbound `{{var}}` references in step templates (`mergeDeclaredAndDetected`)
   *  so a workflow with `{{issue}}` in its prompt but no `variables[]`
   *  declared still gets the launch modal — closes the "autoBot
   *  {{issue}} unset" bug. Declared variables (with descriptions,
   *  defaults, kinds) win over auto-detected synthetics. */
  const handleTrigger = async (id: string) => {
    if (triggeringRef.current) return;
    triggeringRef.current = true;
    let wf: Workflow;
    try {
      wf = await workflowsApi.get(id);
    } catch (e) {
      console.warn('Failed to fetch workflow before trigger:', e);
      // Fallback: launch without variables — backend rejects loudly if required vars missing.
      await fireTrigger(id);
      // `fireTrigger` clears the ref in its own finally branch.
      return;
    }
    const vars = mergeDeclaredAndDetected(wf);
    if (vars.length === 0) {
      await fireTrigger(id);
      return;
    }
    // Variables modal opens — release the guard so the user can cancel
    // and try again. The launch modal has its own `submitting` flag.
    triggeringRef.current = false;
    // Open the launch modal with empty values; user fills + submits.
    // The synthetic workflow object carries the merged variables list
    // (declared + auto-detected) so the existing modal JSX picks them
    // up without any per-variable special-casing.
    setLaunchingWorkflow({
      workflow: { ...wf, variables: vars },
      values: Object.fromEntries(vars.map(v => [v.name, ''])),
      submitting: false,
      error: null,
    });
  };

  // Race-free guard, cf launchingRef — a double-click inside the in-flight
  // window fires duplicate updates computed from the same stale summary.
  // Shared by both card toggles (enabled + pinned), keyed per workflow.
  const toggleInFlightRef = useRef<Set<string>>(new Set());
  /** The update, or null when one is already in flight for this workflow. The
   *  detail's Enable/Disable shares the lock with the list's toggles (KT-2476). */
  const updateWorkflowOnce = async (id: string, patch: { enabled?: boolean; pinned?: boolean }): Promise<Workflow | null> => {
    if (toggleInFlightRef.current.has(id)) return null;
    toggleInFlightRef.current.add(id);
    try {
      return await workflowsApi.update(id, patch);
    } finally {
      toggleInFlightRef.current.delete(id);
    }
  };
  const toggleWorkflowField = async (wf: WorkflowSummary, patch: { enabled?: boolean; pinned?: boolean }) => {
    try {
      if (await updateWorkflowOnce(wf.id, patch)) refetch();
    } catch (e) {
      if (!isStrongDeclined(e)) toastProp?.(localizedRefusal(e, t, tp, locale), 'error');
    }
  };
  const setDetailEnabled = async (id: string, enabled: boolean) => {
    try {
      const updated = await updateWorkflowOnce(id, { enabled });
      if (!updated) return;
      // The user may have opened another workflow or closed this one meanwhile:
      // only the detail still showing it takes the answer, nothing is reopened.
      setDetailWorkflow(current => current?.id === id ? updated : current);
      if (toastProp) toastProp(t(enabled ? 'wf.enabledToast' : 'wf.disabledToast'), 'success');
      refetch();
    } catch (e) {
      if (toastProp && !isStrongDeclined(e)) toastProp(localizedRefusal(e, t, tp, locale), 'error');
    }
  };
  const handleToggle = (wf: WorkflowSummary) => toggleWorkflowField(wf, { enabled: !wf.enabled });
  const handleTogglePin = (wf: WorkflowSummary) => toggleWorkflowField(wf, { pinned: !wf.pinned });

  // Favorite mutations are metadata-only PATCHes. Keeping them out of the
  // normal editors avoids rewriting a resource and, for QPs, avoids creating
  // a fake prompt revision merely because the user clicked a star.
  const quickFavoriteInFlightRef = useRef<Set<string>>(new Set());
  const toggleQuickFavorite = async (
    kind: Exclude<AutomationTab, 'workflows'>,
    id: string,
    pinned: boolean,
    mutate: (resourceId: string, nextPinned: boolean) => Promise<unknown>,
    refresh: () => void,
  ) => {
    const key = `${kind}:${id}`;
    if (quickFavoriteInFlightRef.current.has(key)) return;
    quickFavoriteInFlightRef.current.add(key);
    try {
      await mutate(id, !pinned);
      refresh();
    } catch (error) {
      toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
    } finally {
      quickFavoriteInFlightRef.current.delete(key);
    }
  };

  // Inline Stop on a workflow card. Silent refresh — the card's last_run
  // status will flip to Cancelled at the next refetch tick.
  const handleCancelRun = async (workflowId: string, runId: string) => {
    setCancellingRunIds(prev => {
      const next = new Set(prev);
      next.add(runId);
      return next;
    });
    try {
      await workflowsApi.cancelRun(workflowId, runId);
    } catch (error) {
      if (isLocalizedRefusal(error)) toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
    }
    refetch();
  };

  // KT-561 — the per-card trash lives at the bottom of a card, which is where
  // it was never found. The sidebar now offers the same power as Discussions:
  // pick several, delete them from the top.
  const [automationSelection, setAutomationSelection] = useState<ReadonlySet<string>>(() => new Set());

  const deleteAutomationResource = useCallback(async (resource: AutomationResource) => {
    switch (resource.kind) {
      case 'workflows': await workflowsApi.delete(resource.resourceId); break;
      case 'quickPrompts': await quickPromptsApi.delete(resource.resourceId); break;
      case 'quickApis': await quickApisApi.delete(resource.resourceId); break;
      case 'quickExecs': await quickExecsApi.delete(resource.resourceId); break;
      // Only a skill the user wrote is offered for deletion (see `deletable`).
      case 'skills': await skillsApi.delete(resource.resourceId); break;
      case 'profiles': await profilesApi.delete(resource.resourceId); break;
      case 'directives': await directivesApi.delete(resource.resourceId); break;
    }
  }, []);
  /** A built-in skill, profile or directive cannot be deleted, and neither can
   *  a skill that lives in a repository (nothing of it is in Kronn to delete):
   *  it gets no delete entry and no selection box, so a bulk delete never picks
   *  it up. */
  const deletable = (resource: AutomationResource) => !resource.skill?.is_builtin && !resource.repository
    && !resource.profile?.is_builtin && !resource.directive?.is_builtin;

  const handleDelete = async (id: string) => {
    // The red trash button once fired straight away — one mis-click destroyed
    // the workflow, every run and every child discussion. The confirmation now
    // lives in the button itself (`ConfirmDeleteButton`), which also means a
    // refusal reaches the operator instead of a console line nobody reads.
    await workflowsApi.delete(id);
    if (selectedId === id) {
      setSelectedId(null);
      setDetailWorkflow(null);
    }
    refetch();
  };

  // Header and editor both PUT a full prompt. Serialize writes through the
  // list refresh so neither can restore the other's previous selection.
  const [writingQP, setWritingQP] = useState<string | null>(null);
  const handleSaveQP = async (req: CreateQuickPromptRequest) => {
    const targetId = editingQP?.id ?? (!showCreateQP ? selectedQuickPromptId : null);
    if (targetId) setWritingQP(targetId);
    try {
      const saved = targetId
        ? await quickPromptsApi.update(targetId, req)
        : await quickPromptsApi.create(req);
      setShowCreateQP(false);
      setEditingQP(null);
      if (saved?.id) setSelectedQuickPromptId(saved.id);
      refetchQP();
    } finally {
      setWritingQP(null);
    }
  };

  const changeQuickPromptAgent = async (qp: QuickPrompt, target: AgentSwitchTarget, tier: ModelTier) => {
    const { agent, connectionId } = target;
    if (qp.agent === agent && qp.tier === tier && (qp.connection_id ?? null) === (connectionId ?? null)) return;
    setWritingQP(qp.id);
    try {
      await quickPromptsApi.update(qp.id, {
        name: qp.name,
        icon: qp.icon,
        prompt_template: qp.prompt_template,
        variables: qp.variables,
        agent,
        connection_id: connectionId ?? null,
        project_id: qp.project_id,
        skill_ids: qp.skill_ids,
        profile_ids: qp.profile_ids,
        directive_ids: qp.directive_ids,
        tier,
        // The explicit matrix choice must win over an expert model override.
        // Clearing it also prevents carrying a provider-specific model to a
        // different agent (for example Claude's "opus" to Codex).
        agent_settings: agentSettingsForSelection(qp.agent_settings, tier, connectionId),
        description: qp.description,
      });
      refetchQP();
      toastProp?.(
        t('qp.agentChanged', qp.name, AGENT_LABELS[agent] ?? agent),
        'success',
      );
    } catch (error) {
      toastProp?.(localizedRefusal(error, t, tp, locale), 'error');
      throw error;
    } finally {
      setWritingQP(null);
    }
  };

  const handleSaveQA = async (req: CreateQuickApiRequest) => {
    const targetId = editingQA?.id ?? (!showCreateQA ? selectedQuickApiId : null);
    const saved = targetId
      ? await quickApisApi.update(targetId, req)
      : await quickApisApi.create(req);
    setShowCreateQA(false);
    setEditingQA(null);
    if (saved?.id) setSelectedQuickApiId(saved.id);
    refetchQA();
    return saved;
  };

  const handleSaveSkill = async (request: CreateSkillRequest) => {
    const saved = editingSkill
      ? await skillsApi.update(editingSkill.id, request)
      : await skillsApi.create(request);
    setShowCreateSkill(false);
    setEditingSkill(null);
    if (saved?.id) setSelectedSkillId(saved.id);
    refetchSkills();
  };

  // KT-1924 — profiles and directives: one form for create and edit.
  const handleSaveProfile = async (request: CreateProfileRequest) => {
    let saved = editingProfile
      ? await profilesApi.update(editingProfile.id, request)
      : await profilesApi.create(request);
    // The backend lays its first-name overrides over every profile, custom ones
    // included, and `update` leaves them: a custom profile renamed through the
    // former Settings editor would keep its old first name. A changed first name
    // is written to the override too (an empty one removes it).
    const personaName = request.persona_name ?? '';
    if (editingProfile && personaName !== editingProfile.persona_name) {
      saved = await profilesApi.updatePersonaName(editingProfile.id, personaName) ?? saved;
    }
    setShowCreateProfile(false);
    setEditingProfile(null);
    if (saved?.id) setSelectedProfileId(saved.id);
    refetchProfiles();
    // Every surface listing profiles reads them again (NewDiscussionForm, …).
    window.dispatchEvent(new CustomEvent('kronn:profiles-changed'));
  };
  const handleSaveProfilePersonaName = async (personaName: string) => {
    if (!editingProfile) return;
    await profilesApi.updatePersonaName(editingProfile.id, personaName);
    setEditingProfile(null);
    refetchProfiles();
    window.dispatchEvent(new CustomEvent('kronn:profiles-changed'));
  };
  const handleSaveDirective = async (request: CreateDirectiveRequest) => {
    const saved = editingDirective
      ? await directivesApi.update(editingDirective.id, request)
      : await directivesApi.create(request);
    setShowCreateDirective(false);
    setEditingDirective(null);
    if (saved?.id) setSelectedDirectiveId(saved.id);
    refetchDirectives();
  };
  const toggleAutoActivation = async (skillId: string) => {
    try {
      await autoTriggersApi.toggle(skillId);
      // The composer reads the same list: it follows without a reload.
      window.dispatchEvent(new CustomEvent('kronn:auto-trigger-changed'));
    } catch (e) {
      toastProp?.(t('skills.autoToggleFailed'), 'error');
      console.warn('toggle auto-trigger failed:', e);
    }
    refetchDisabledAutoSkills();
  };
  const toggleSkillAttached = async (projectId: string, skillId: string, attached: boolean) => {
    const project = liveProjects.find(candidate => candidate.id === projectId);
    const current = project?.default_skill_ids ?? [];
    const next = attached ? [...new Set([...current, skillId])] : current.filter(id => id !== skillId);
    await projectsApi.setDefaultSkills(projectId, next);
    setProjectOverrides(overrides => ({ ...overrides, [projectId]: { ...overrides[projectId], default_skill_ids: next } }));
    toastProp?.(t(attached ? 'instructions.skill.attached' : 'instructions.skill.detached', project?.name ?? projectId), 'success');
  };
  const setProjectDefaultProfile = async (projectId: string, profileId: string | null) => {
    await projectsApi.setDefaultProfile(projectId, profileId);
    setProjectOverrides(overrides => ({ ...overrides, [projectId]: { ...overrides[projectId], default_profile_id: profileId } }));
  };

  const handleSaveQE = async (request: CreateQuickExecRequest) => {
    const targetId = editingQE?.id ?? (!showCreateQE ? selectedQuickExecId : null);
    const saved = targetId
      ? await quickExecsApi.update(targetId, request)
      : await quickExecsApi.create(request);
    setShowCreateQE(false);
    setEditingQE(null);
    if (saved?.id) setSelectedQuickExecId(saved.id);
    refetchQE();
    // The form activates a line too: the review and the cards read what still waits.
    refetch();
  };

  const handleRunQE = async (quickExec: QuickExec) => {
    if (runQEState.busy) return;
    setRunQEState({ runId: null, busy: true, data: null, error: null, durationMs: null });
    try {
      const response = await quickExecsApi.run(quickExec.id, { variables: runVarsQE });
        setRunQEState({
          runId: response.run_id,
        busy: false,
        data: response.data ?? null,
        error: response.success ? null : response.error ?? t('qe.runFailed'),
        durationMs: response.duration_ms,
      });
    } catch (error) {
      setRunQEState({ runId: null, busy: false, data: null, error: localizedRefusal(error, t, tp, locale), durationMs: null });
    }
  };

  // Direct-run a saved Quick API. Variables are user-supplied via the
  // launch modal; the backend builds an ephemeral ApiCall step from the
  // QA config + variables and calls the same executor a workflow uses.
  // Result panel shows envelope.data on success, the error string on fail.
  const handleLaunchQA = async (qa: QuickApi) => {
    if (launchingQARunRef.current) return;
    launchingQARunRef.current = true;
    setLaunchingQARun(true);
    setLaunchQAResult(null);
    try {
      const res = await quickApisApi.runQa(qa.id, { variables: launchVarsQA });
      setLaunchQAResult({ runId: res.run_id });
    } catch (e) {
      // A refused request has no run to look up. Never use the action ID as a run ID.
      setLaunchQAResult({ error: localizedRefusal(e, t, tp, locale) });
    } finally {
      launchingQARunRef.current = false;
      setLaunchingQARun(false);
    }
  };

  const handleBatchLaunchQA = async (qa: QuickApi) => {
    if (batchQARunningRef.current) return;
    const parsed = parseBatchQAItems({ varCount: qa.variables.length }, batchQAInput);
    if ('errorKey' in parsed) {
      const errorMsg = parsed.errorArg
        ? t(parsed.errorKey).replace('{0}', parsed.errorArg)
        : t(parsed.errorKey);
      setBatchQAResult({ error: errorMsg });
      return;
    }
    batchQARunningRef.current = true;
    setBatchQARunning(true);
    setBatchQAResult(null);
    setExpandedQARows(new Set());
    try {
      const res = await quickApisApi.batchRunQa(qa.id, {
        items: parsed.items as JsonValue[],
        concurrent_limit: batchQAConcurrentLimit,
      });
      const env = res.envelope as { data?: { items?: Array<{ input: unknown; status: string; response?: unknown; error?: string; http_status?: number }>; total?: number; succeeded?: number; failed?: number } } | null;
      const data = env?.data;
      if (res.error && !data?.items?.length) {
        setBatchQAResult({ error: res.error });
        return;
      }
      setBatchQAResult({
        status: res.status,
        items: data?.items ?? [],
        total: data?.total ?? parsed.items.length,
        succeeded: data?.succeeded ?? 0,
        failed: data?.failed ?? 0,
      });
    } catch (e) {
      setBatchQAResult({ error: localizedRefusal(e, t, tp, locale) });
    } finally {
      batchQARunningRef.current = false;
      setBatchQARunning(false);
    }
  };

  // Lazy-load API plugins when the Quick APIs tab or the creation chooser
  // needs to know whether that resource can be created.
  const apiPluginsRead = useRef<Promise<ApiPluginOption[]> | null>(null);
  const readApiPlugins = () => {
    apiPluginsRead.current ??= mcpsApi.overview()
      .then(overview => {
        const options: ApiPluginOption[] = [];
        for (const config of overview.configs) {
          const server = overview.servers.find(s => s.id === config.server_id);
          if (!server || !server.api_spec) continue;
          options.push({ server, config });
        }
        setApiPlugins(options);
        return options;
      })
      .catch(e => { console.warn('Failed to load API plugins:', e); return NO_API_PLUGINS; })
      .finally(() => { apiPluginsRead.current = null; });
    return apiPluginsRead.current;
  };
  useEffect(() => {
    if ((tab !== 'quickApis' && !showAutomationActions) || availableApiPlugins.length > 0) return;
    void readApiPlugins();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showAutomationActions, tab]);

  /**
   * 0.8.5 follow-up — validate that every variable flagged as required
   * has a non-empty value before firing a launch / compare-agents.
   * Pre-fix the buttons fired regardless, sending the agent a prompt
   * full of empty placeholders. Returns the list of missing variable
   * labels (or names if no label is set) so the caller can render a
   * single localized toast. Empty list = OK to proceed.
   */
  const missingRequiredVars = (qp: QuickPrompt, vars: Record<string, string>): PromptVariable[] => qp.variables
    // `required` defaults to true (legacy QPs); only explicitly false skips validation.
    .filter(v => (v.source ?? 'user_input') === 'user_input' && v.required !== false
      && !promptVariableEffectiveValue(v, vars[v.name])?.trim());
  const collectMissingRequiredVars = (qp: QuickPrompt, vars: Record<string, string>): string[] =>
    missingRequiredVars(qp, vars).map(v => v.label || v.name);

  const handleLaunchQP = async (qp: QuickPrompt) => {
    if (launchingRef.current) return;
    // 0.8.5 — block launches that leave required variables empty. The
    // QP form's `required` checkbox is the source of truth; this is
    // the launcher mirror so the agent never receives a half-rendered
    // template.
    const missing = collectMissingRequiredVars(qp, launchVars);
    if (missing.length > 0) {
      setLaunchVarsChecked(true);
      if (toastProp) toastProp(t('qp.launch.missingRequired', missing.join(', ')), 'error');
      return;
    }
    if (refuseUnstartableQp(qp)) return;
    launchingRef.current = true;
    setLaunching(true);
    try {
      // Build dynamic title with first non-empty variable value
      const firstVal = qp.variables.map(v => launchVars[v.name]).find(v => v?.trim());
      const title = firstVal ? `${qp.name} — ${firstVal}` : qp.name;
      const disc = await discussionsApi.create({
        project_id: qp.project_id ?? null,
        title,
        agent: qp.agent,
        // KT-2025 — a Quick Prompt saved on a named connection launches on
        // it: the connection is the discussion's own (the server refuses a
        // Custom agent without one) and, matching the Quick Prompt's, lets
        // the server hand its saved model down (KT-2023). No `model` here.
        ...(qp.connection_id ? { connection_id: qp.connection_id } : {}),
        language: configLanguage || 'fr',
        // The backend performs canonical rendering after JIT resolution so
        // project-provided values never cross this launch payload.
        initial_prompt: qp.prompt_template,
        launch_variables: launchVars,
        initial_targets: qp.connection_id ? [{
          kind: 'discussion_agent',
          agent_type: qp.agent,
          connection_id: qp.connection_id,
          tier: qp.tier,
        }] : [],
        ...(qp.skill_ids?.length ? { skill_ids: qp.skill_ids } : {}),
        // 0.8.5 — propagate QP-level persona + directive bindings to the
        // freshly spawned discussion so the agent is configured the same
        // way every time this QP is launched.
        ...(qp.profile_ids?.length ? { profile_ids: qp.profile_ids } : {}),
        ...(qp.directive_ids?.length ? { directive_ids: qp.directive_ids } : {}),
        // 0.8.5 — lineage: the QP-metrics aggregator GROUPs BY this column
        // to compute avg tokens / duration / cost per version_index.
        // Backend resolves the version itself (server-side source of truth).
        originating_qp_id: qp.id,
        ...(qp.tier !== 'default' ? { tier: qp.tier } : {}),
      });
      setLaunchingQP(null);
      setQpLaunchMode('single');
      resetLaunchVars();
      onNavigateDiscussion?.(disc.id);
    } catch (e) {
      // The form keeps its values so the user can fix and relaunch.
      console.warn('Launch failed:', e);
      if (!reportAgentsRefusal(e)) toastProp?.(t('qp.launch.failed', localizedRefusal(e, t, tp, locale)), 'error');
    } finally {
      launchingRef.current = false;
      setLaunching(false);
    }
  };

  /**
   * 0.8.5 — Spawn an AI-improver discussion for the given QP. The
   * agent receives the canonical QP body (id + name + template + vars
   * + bindings) in the initial prompt and the `qp-improver` skill in
   * its context. It audits the prompt and emits a refactored version
   * tagged with `KRONN:QP_IMPROVED` — the DiscussionsPage banner
   * parses the JSON and offers a one-click deploy back to PUT
   * `/api/quick-prompts/:id`.
   *
   * The discussion title carries the QP id under the bracketed prefix
   * `[Improve QP <id>]` so the banner can recover the target id from
   * the discussion alone (the QP id is not re-emitted by the agent).
   */
  const handleImproveQP = async (qp: QuickPrompt) => {
    try {
      const payload = {
        id: qp.id,
        name: qp.name,
        icon: qp.icon,
        prompt_template: qp.prompt_template,
        variables: qp.variables,
        agent: qp.agent,
        project_id: qp.project_id ?? null,
        skill_ids: qp.skill_ids ?? [],
        profile_ids: qp.profile_ids ?? [],
        directive_ids: qp.directive_ids ?? [],
        tier: qp.tier ?? 'default',
        description: qp.description ?? '',
      };
      // 0.8.5 follow-up — feed the agent the actual catalog of
      // skills / profiles / directives so it can RECOMMEND additions
      // (not just preserve what's already on the QP). Without this
      // section the skill's anti-hallucination rule forces empty
      // arrays, which surprised the user on the first run. The
      // catalog is rendered compact (id + short description) — ~30
      // lines total for a typical Kronn install, negligible token cost.
      const renderCatalog = <T extends { id: string; description?: string; name?: string }>(
        items: T[] | undefined | null,
        label: string,
        emptyHint: string,
      ): string => {
        if (!items || items.length === 0) return `### ${label}\n${emptyHint}\n`;
        const lines = items
          .map(it => `- \`${it.id}\` — ${(it.description || it.name || '').replace(/\s+/g, ' ').slice(0, 120)}`)
          .join('\n');
        return `### ${label} (${items.length})\n${lines}\n`;
      };
      const profileLine = (p: { id: string; persona_name?: string; role?: string }): string => {
        const desc = [p.persona_name, p.role].filter(Boolean).join(' · ').slice(0, 120);
        return `- \`${p.id}\` — ${desc || p.id}`;
      };
      const profilesBlock = !profilesCatalog || profilesCatalog.length === 0
        ? `### ${t('qp.improveCatalogProfiles')}\n${t('qp.improveCatalogEmpty')}\n`
        : `### ${t('qp.improveCatalogProfiles')} (${profilesCatalog.length})\n${profilesCatalog.map(profileLine).join('\n')}\n`;
      const catalog = [
        renderCatalog(skillsCatalog, t('qp.improveCatalogSkills'), t('qp.improveCatalogEmpty')),
        profilesBlock,
        renderCatalog(directivesCatalog, t('qp.improveCatalogDirectives'), t('qp.improveCatalogEmpty')),
      ].join('\n');
      // 0.8.5 follow-up — wrap the heavy technical seed (QP JSON +
      // catalog + audit protocol reminder) in the KRONN_SEED markers
      // so MessageBubble can collapse it behind a toggle. The user
      // sees a short status line (`✨ Audit du QP en cours…`); the
      // agent still reads the entire message verbatim.
      const visibleIntro = t('qp.improveVisibleIntro', qp.name);
      const seedBody =
        `${t('qp.improveInitialPrompt', qp.name)}\n\n` +
        '```json\n' + JSON.stringify(payload, null, 2) + '\n```\n\n' +
        `## ${t('qp.improveCatalogHeader')}\n` +
        `${t('qp.improveCatalogIntro')}\n\n` +
        catalog;
      const initialPrompt = `${visibleIntro}\n<!--KRONN_SEED_START-->\n${seedBody}\n<!--KRONN_SEED_END-->`;
      const disc = await discussionsApi.create({
        project_id: qp.project_id ?? null,
        title: `[Improve QP ${qp.id}] ${qp.name}`,
        agent: qp.agent,
        language: configLanguage || 'fr',
        initial_prompt: initialPrompt,
        // Pin the qp-improver skill so the agent reads the audit
        // protocol every time, even if no other context is wired in.
        skill_ids: ['qp-improver'],
      });
      onNavigateDiscussion?.(disc.id);
    } catch (e) {
      console.warn('QP improve failed:', e);
      if (!reportAgentsRefusal(e) && toastProp) toastProp(localizedRefusal(e, t, tp, locale), 'error');
    }
  };

  /**
   * Compare launch — fans the same rendered prompt across explicit
   * agent+model-tier targets in parallel. Reuses
   * `quickPromptsApi.compareAgents` which delegates to the
   * backend's `create_batch_run` with per-item `agent_override`.
   *
   * Side effect: the route lands on Discussions with the batch as an arrival
   * intent, where the dedicated comparison workspace opens while the durable
   * child discussions stream independently behind each column.
   */
  const handleCompareAgents = async (qp: QuickPrompt) => {
    if (launchingRef.current) return;
    // 0.8.5 — same required-vars guard as `handleLaunchQP`. Compare
    // is a worse offender than a single launch because the empty
    // template gets fanned-out across N agents (N × wasted runs).
    const missing = collectMissingRequiredVars(qp, launchVars);
    if (missing.length > 0) {
      setLaunchVarsChecked(true);
      if (toastProp) toastProp(t('qp.launch.missingRequired', missing.join(', ')), 'error');
      return;
    }
    // A fresh form compares every installed agent at the QP's configured
    // tier. Once edited, every row carries its own agent+tier selection.
    const targets = compareTargets ?? compareAgentChoices.map(target => ({
      agent: target.agent,
      tier: qp.tier ?? 'default',
      ...(target.connectionId ? { connection_id: target.connectionId } : {}),
    }));
    if (targets.length === 0) {
      console.warn('Compare needs at least 1 selected agent/model target');
      return;
    }
    launchingRef.current = true;
    setLaunching(true);
    try {
      const firstVal = qp.variables.map(v => launchVars[v.name]).find(v => v?.trim());
      const stamp = new Date().toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
      const batchName = firstVal
        ? `🤝 ${qp.name} — ${firstVal} — ${stamp}`
        : `🤝 ${qp.name} — ${stamp}`;
      const result = await quickPromptsApi.compareAgents(qp.id, {
        prompt: qp.prompt_template,
        variables: launchVars,
        batch_name: batchName,
        targets,
        ...(qp.project_id == null ? {} : { project_id: qp.project_id }),
      });
      setLaunchingQP(null);
      setQpLaunchMode('single');
      resetLaunchVars();
      setCompareTargets(null);
      // Kick off each child discussion's agent run in parallel — same
      // pattern as `handleBatchLaunch` (cf. comments there for the
      // connection-pool + tokio detached-task gotchas). Without this
      // fan-out, only the navigated disc auto-runs and the siblings
      // sit dormant forever — the user-reported bug "only the first
      // agent works" surfaces here.
      result.discussion_ids.forEach(discId => {
        const controller = new AbortController();
        fetch(`/api/discussions/${discId}/run`, {
          method: 'POST',
          signal: controller.signal,
          keepalive: true,
        }).catch(() => { /* aborted or net blip — backend run is detached */ });
        setTimeout(() => controller.abort(), 500);
      });
      // Use `onBatchLaunched` (NOT `onNavigateDiscussion`) so the
      // sibling spinners light up in the sidebar AND we don't re-fire
      // a second `/run` on top of the fan-out we just dispatched.
      onBatchLaunched?.(result.discussion_ids, result.run_id, 'compare');
      // The discussions/agent runs themselves launched fine; a warning here
      // only means the durable SharedRun projection for one or more child
      // discussions failed to persist — surface it so the user knows run
      // tracking may be incomplete, instead of silently swallowing it.
      if (result.shared_run_warnings?.length) {
        toastProp?.(t('run.persistWarning', result.shared_run_warnings.length), 'error');
      }
    } catch (e) {
      console.warn('Compare-agents launch failed:', e);
      if (!reportAgentsRefusal(e)) toastProp?.(t('qp.launch.failed', localizedRefusal(e, t)), 'error');
    } finally {
      launchingRef.current = false;
      setLaunching(false);
    }
  };

  /**
   * Fan-out launch: parse the user's list (one value per line), render the
   * QP template for each, call POST /quick-prompts/:id/batch which creates
   * N child discussions linked to a batch WorkflowRun, then kick off the
   * agent runs in parallel (backend semaphore limits concurrency to 5).
   */
  const handleBatchLaunch = async (qp: QuickPrompt) => {
    if (batchLaunchingRef.current) return;
    // Accept newline, comma AND semicolon as separators — users often paste
    // a comma-separated list from Jira/GitHub search results on a single line
    // (real-world bug report from the first batch run that shipped a single
    // disc with title "EW-7223,EW-7182,EW-6071,EW-7141").
    // Also deduplicate so accidental repeats don't create duplicate discussions.
    const rawItems = batchInputLines
      .split(/[\n,;]/)
      .map(s => s.trim())
      .filter(Boolean);
    const seen = new Set<string>();
    const lines: string[] = [];
    for (const item of rawItems) {
      if (!seen.has(item)) {
        seen.add(item);
        lines.push(item);
      }
    }
    // Fallback when `toast` prop isn't supplied (e.g. tests rendering this
     // page in isolation). `alert()` blocks the main thread, breaks E2E
     // runs, and surfaces a native modal that isn't styled — `console.warn`
     // is enough for the rare path where the parent forgot to wire the toast.
    const notify = toastProp ?? ((msg: string) => { console.warn('[Workflows]', msg); });
    if (lines.length === 0) {
      notify(t('qp.batch.emptyInput'), 'error');
      return;
    }
    if (lines.length > 50) {
      notify(t('qp.batch.tooManyItems', lines.length), 'error');
      return;
    }
    if (qp.variables.length === 0) {
      notify(t('qp.batch.needsVariable'), 'error');
      return;
    }
    if (refuseUnstartableQp(qp)) return;
    // Use the FIRST variable as the batch key. Each line becomes the value
    // of that variable for one child discussion. For now we only support
    // 1 variable per batch — multi-var comes in Phase 2 with auto-fetch.
    const keyVar = qp.variables[0];
    // Confirm before firing — N agents × ~X tokens is not cheap.
    const estimateMsg = tp('qp.batch.confirm', lines.length, qp.name);
    if (!confirm(estimateMsg)) return;

    batchLaunchingRef.current = true;
    setBatchLaunching(true);
    try {
      const items = lines.map(line => {
        const vars: Record<string, string> = { [keyVar.name]: line };
        return { title: `${qp.name} — ${line}`, variables: vars };
      });
      const now = new Date();
      const batchName = `${qp.name} — ${now.toLocaleString(configLanguage || 'fr', {
        day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit',
      })}`;
      const res = await quickPromptsApi.batchRun(qp.id, {
        items,
        batch_name: batchName,
        project_id: qp.project_id ?? null,
        workspace_mode: batchIsolated ? 'Isolated' : 'Direct',
      });
      // Kick off each child discussion's agent run in parallel.
      //
      // Two gotchas:
      // 1. The backend spawns the agent in a detached tokio task that
      //    outlives the HTTP request, so we don't need the SSE stream
      //    at all. We abort the fetch right after dispatch to release
      //    the browser's per-host HTTP/1.1 connection slot (~6 max).
      //    Without this, launching >5 discs saturates the connection
      //    pool and later POSTs queue on the client side, making the
      //    batch look sequential.
      // 2. We mark every disc as "sending" in the shared sendingMap so
      //    the sidebar spinner lights up for all of them — otherwise
      //    only the navigated disc looks like it's running.
      res.discussion_ids.forEach(discId => {
        const controller = new AbortController();
        fetch(`/api/discussions/${discId}/run`, {
          method: 'POST',
          signal: controller.signal,
          // keepalive lets the browser finish dispatching even if we
          // abort the read side almost immediately.
          keepalive: true,
        }).catch(() => {
          // Aborted or network blip — backend run is independent, so
          // we just log and move on.
        });
        // Release the connection slot after the request is definitely
        // on the wire. 500ms is enough for the browser to flush the
        // headers + body; the backend `tokio::spawn` inside
        // make_agent_stream has already captured the work.
        setTimeout(() => controller.abort(), 500);
      });
      // Tell the owner (the route) to mark all these disc ids as
      // sending AND to open the first one — this is what lights up
      // the spinner in the sidebar and routes the user to the live
      // batch view. We deliberately do NOT call onNavigateDiscussion
      // here: that path triggers an auto-run on the navigated disc,
      // which would create a second POST /run on top of the one we
      // already fired in the fan-out loop, doubling its response.
      // `onBatchLaunched` opens the first child with the batch as its
      // arrival intent, without auto-running it.
      onBatchLaunched?.(res.discussion_ids, res.run_id);
      // See the matching comment in the compare-agents handler above: this
      // only flags a partial SharedRun-tracking persistence failure, not a
      // failure of the batch launch itself.
      if (res.shared_run_warnings?.length) {
        notify(t('run.persistWarning', res.shared_run_warnings.length), 'error');
      }
      setBatchingQP(null);
      setBatchInputLines('');
    } catch (e) {
      console.warn('Batch launch failed:', e);
      // KT-2209 — a refusal (an Isolated batch on no git project…) is shown
      // whole, in the interface's language when coded (KT-2270).
      if (!reportAgentsRefusal(e)) notify(t('qp.batch.failed', localizedRefusal(e, t)), 'error');
    } finally {
      batchLaunchingRef.current = false;
      setBatchLaunching(false);
    }
  };

  // A skill, profile or directive cannot be created from here: on their tabs the
  // dialog offers what the first entry of the list offers, a workflow (KT-2326).
  const aiCreation = tab !== 'quickPrompts' && tab !== 'quickApis' && tab !== 'quickExecs'
    ? {
        title: t('wf.aiArchitectTitle'),
        prompt: t('wf.aiArchitectPrompt'),
        hint: t('wf.createWithAIHint'),
        skillIds: ['workflow-architect'],
      }
    : tab === 'quickPrompts'
      ? {
          title: t('qp.aiArchitectTitle'),
          prompt: t('qp.aiArchitectPrompt'),
          hint: t('qp.createWithAIHint'),
          skillIds: ['qp-improver'],
        }
      : tab === 'quickApis' ? {
          title: t('qa.aiArchitectTitle'),
          prompt: t('qa.aiArchitectPrompt'),
          hint: t('qa.createWithAIHint'),
          skillIds: [],
        }
      : {
          title: t('qe.aiArchitectTitle'),
          prompt: t('qe.aiArchitectPrompt'),
          hint: t('qe.createWithAIHint'),
          skillIds: ['workflow-architect'],
        };

  const handleCreateWithAI = async () => {
    if (!onNavigateDiscussion) return;
    try {
      // Compact project lookup: enough context to attach the draft without
      // spending a tool round-trip or filling the agent context needlessly.
      const shown = projects.slice(0, 20);
      const projectContext = shown.length > 0
        ? '\n\n---\nProjets[name=id]: ' + shown.map(p => `${p.name}=${p.id}`).join(' | ')
          + (projects.length > 20 ? ` (+${projects.length - 20})` : '')
        : '';
      const disc = await discussionsApi.create({
        project_id: null,
        title: aiCreation.title,
        agent: 'ClaudeCode',
        language: configLanguage || 'fr',
        initial_prompt: aiCreation.prompt + projectContext,
        skill_ids: aiCreation.skillIds,
        profile_ids: [],
        directive_ids: [],
        tier: 'reasoning',
      });
      onNavigateDiscussion(disc.id);
    } catch (e) {
      console.warn('Failed to create AI discussion:', e);
      if (!reportAgentsRefusal(e) && isLocalizedRefusal(e)) toastProp?.(localizedRefusal(e, t, tp, locale), 'error');
    }
  };

  const clearAutomationEditors = () => {
    setShowCreate(false);
    setEditingWorkflow(null);
    setShowCreateQP(false);
    setEditingQP(null);
    setShowCreateQA(false);
    setEditingQA(null);
    setShowCreateQE(false);
    setEditingQE(null);
    setShowCreateSkill(false);
    setEditingSkill(null);
    setShowCreateProfile(false);
    setEditingProfile(null);
    setShowCreateDirective(false);
    setEditingDirective(null);
  };

  const startAutomationCreation = (kind: AutomationTab) => {
    clearAutomationEditors();
    setShowAutomationActions(false);
    setSelectedId(null);
    setDetailWorkflow(null);
    setSelectedQuickPromptId(null);
    setSelectedQuickApiId(null);
    setSelectedQuickExecId(null);
    setSelectedSkillId(null);
    setSelectedProfileId(null);
    setSelectedDirectiveId(null);
    setTab(kind);
    if (kind === 'workflows') setShowCreate(true);
    else if (kind === 'quickPrompts') setShowCreateQP(true);
    else if (kind === 'quickApis') setShowCreateQA(true);
    else if (kind === 'quickExecs') setShowCreateQE(true);
    else if (kind === 'profiles') setShowCreateProfile(true);
    else if (kind === 'directives') setShowCreateDirective(true);
    else setShowCreateSkill(true);
  };

  // A Quick API needs an API plugin: without one, its section says where to set one up.
  const openAutomationCreation = (kind: AutomationTab) => guardOpenForms(() => startAutomationCreation(kind));
  const createAutomation = (kind: AutomationTab) => guardOpenForms(() => {
    if (kind !== 'quickApis' || availableApiPlugins.length > 0) {
      openAutomationCreation(kind);
      return;
    }
    // A click while the plugins load waits for them.
    if (!noApiPlugin) {
      void readApiPlugins().then(plugins => { if (plugins.length > 0) openAutomationCreation(kind); });
    }
    clearAutomationEditors();
    setShowAutomationActions(false);
    setTab('quickApis');
    setSelectedQuickApiId(null);
  });
  // Loaded and holding nothing: a list still loading is not empty.
  const kindIsEmpty = (kind: EmptyableKind) => {
    const list = kind === 'workflows' ? workflowList
      : kind === 'quickPrompts' ? quickPromptList
        : kind === 'quickApis' ? quickApiList : quickExecList;
    return list?.length === 0;
  };

  // Choosing a type on the type chip also opens its list; "All" lifts it.
  const selectAutomationKind = (kind: AutomationTab) => guardOpenForms(() => {
    clearAutomationEditors();
    setTab(kind);
    setAutomationKindFilter(kind);
    if (kind === 'workflows') {
      setSelectedId(null);
      setDetailWorkflow(null);
    } else if (kind === 'quickApis') {
      setSelectedQuickApiId(null);
    } else if (kind === 'quickPrompts') {
      setSelectedQuickPromptId(null);
    } else if (kind === 'skills') {
      setSelectedSkillId(null);
    } else if (kind === 'profiles') {
      setSelectedProfileId(null);
    } else if (kind === 'directives') {
      setSelectedDirectiveId(null);
    } else {
      setSelectedQuickExecId(null);
    }
  });

  const toggleAutomationSection = (section: string) => {
    setCollapsedAutomationSections(current => {
      const next = new Set(current);
      if (next.has(section)) next.delete(section);
      else next.add(section);
      return next;
    });
  };

  const toggleAvailableSkills = () => {
    // A search lays the section open (see `automationSections`).
    if (automationQuery.trim()) return;
    setAvailableSkillsOpen(open => !open);
  };

  const setAutomationGroupBy = (groupBy: AutomationGroupBy) => {
    setAutomationGroupByState(groupBy);
    writeAutomationGroupBy(groupBy);
  };

  const openQuickPrompt = (quickPrompt: QuickPrompt) => {
    clearAutomationEditors();
    setTab('quickPrompts');
    setSelectedQuickPromptId(quickPrompt.id);
  };
  const openQuickApi = (quickApi: QuickApi) => {
    clearAutomationEditors();
    setTab('quickApis');
    setSelectedQuickApiId(quickApi.id);
  };
  const openQuickExec = (quickExec: QuickExec) => {
    clearAutomationEditors();
    setTab('quickExecs');
    setSelectedQuickExecId(quickExec.id);
  };
  const openSkill = (skill: Skill) => {
    clearAutomationEditors();
    setTab('skills');
    setSelectedSkillId(skill.id);
  };
  const openAutomationResource = (resource: AutomationResource) => guardOpenForms(() => {
    // Feeds the Recent chip and the "last opened" sort.
    const opened = withAutomationOpened(automationLastOpened, resource.id);
    setAutomationLastOpened(opened);
    writeAutomationLastOpened(opened);
    if (resource.workflow) {
      clearAutomationEditors();
      setTab('workflows');
      void openDetail(resource.workflow.id);
    } else if (resource.quickApi) {
      openQuickApi(resource.quickApi);
    } else if (resource.quickPrompt) {
      openQuickPrompt(resource.quickPrompt);
    } else if (resource.quickExec) {
      openQuickExec(resource.quickExec);
    } else if (resource.skill) {
      openSkill(resource.skill);
    } else if (resource.profile) {
      clearAutomationEditors();
      setTab('profiles');
      setSelectedProfileId(resource.profile.id);
    } else if (resource.directive) {
      clearAutomationEditors();
      setTab('directives');
      setSelectedDirectiveId(resource.directive.id);
    }
  });

  // What the list shows on its own: the skills no project uses are counted
  // only once a search brings them in (see `automationSections`).
  const searching = Boolean(automationQuery.trim());
  const listedAutomationResources = searching
    ? automationResources
    : automationResources.filter(resource => !resource.available);
  const totalAutomationResources = listedAutomationResources.length;
  const automationHasSelection = Boolean(
    selectedId || selectedQuickApiId || selectedQuickPromptId || selectedQuickExecId || selectedSkillId
      || selectedProfileId || selectedDirectiveId
      || showCreate || editingWorkflow || showCreateQA || editingQA
      || showCreateQP || editingQP || showCreateQE || editingQE
      || showCreateProfile || editingProfile || showCreateDirective || editingDirective,
  );
  // KT-1924 — the three tabs of « Consignes des agents » head the viewer on any of them.
  const instructionKind: InstructionKind | null = isInstructionKind(tab) ? tab : null;
  const instructionCounts = {
    // Every skill, the ones no project uses included: what the tab manages.
    skills: skillEntries.length,
    profiles: (profilesCatalog ?? []).length,
    directives: (directivesCatalog ?? []).length,
  };
  const automationFilters: AutomationFilters = {
    kind: automationKindFilter,
    pinned: automationPinnedFilter,
    active: automationActiveFilter,
    disabled: automationDisabledFilter,
    projectId: automationProjectFilter,
    recent: automationRecentFilter,
    query: automationQuery,
  };
  const selectAutomationKindFilter = (kind: AutomationKindFilter) => {
    if (kind === 'all') setAutomationKindFilter('all');
    else selectAutomationKind(kind);
  };
  // KT-1894 — the list's filters. The shell draws them; the page applies
  // them (`matchesAutomationFilters`), with the counts each choice would show.
  const automationKindCounts = countAutomationKinds(listedAutomationResources, automationFilters);
  const automationProjectCounts = countAutomationProjects(listedAutomationResources, automationFilters);
  const automationFilterGroups: CollectionFilterGroup<AutomationResource>[] = [
    {
      id: 'kind', label: t('automation.filter.kind'), anyLabel: `${t('automation.allTypes')} (${automationKindCounts.all})`,
      tourId: 'automation-filter-type',
      options: AUTOMATION_KIND_FILTERS.map(kind => ({ value: kind, label: t(AUTOMATION_KIND_LABEL_KEYS[kind]), count: automationKindCounts[kind] })),
    },
    {
      id: 'project', label: t('automation.chip.project'), anyLabel: t('automation.filter.anyProject'),
      options: [{ id: AUTOMATION_NO_PROJECT, name: t('disc.noProject') }, ...projects]
        .filter(project => (automationProjectCounts[project.id] ?? 0) > 0 || project.id === automationProjectFilter)
        .map(project => ({ value: project.id, label: project.name, count: automationProjectCounts[project.id] ?? 0 })),
    },
    {
      id: 'state', label: t('automation.filter.state'), anyLabel: t('automation.filter.anyState'),
      options: [{ value: 'active', label: t('automation.chip.active') }, { value: 'disabled', label: t('automation.chip.disabled') }],
    },
    { id: 'recent', label: t('disc.recent') },
  ];
  const automationFilterValues: Record<string, string> = { ...automationView.view.filters };
  if (automationKindFilter !== 'all') automationFilterValues['kind'] = automationKindFilter;
  if (arrivalProjectFilter === 'all') delete automationFilterValues['project'];
  else if (arrivalProjectFilter) automationFilterValues['project'] = arrivalProjectFilter;
  const setAutomationFilterValue = (id: string, value: string) => {
    if (id === 'kind') selectAutomationKindFilter((value || 'all') as AutomationKindFilter);
    // While an arrival's project holds, a new project choice stays with it:
    // the saved filter of the other tabs is left as it was.
    else if (id === 'project' && arrivalProjectFilter) setArrivalProjectFilter(value || 'all');
    else automationView.setFilter(id, value);
  };
  // Project groups are listed by name; the resources are already sorted.
  const automationProjectOrder = [...projects]
    .sort((left, right) => left.name.localeCompare(right.name, undefined, { sensitivity: 'base', numeric: true }))
    .map(project => project.id);
  const openAutomationId = tab === 'workflows' && selectedId ? `workflows:${selectedId}`
    : tab === 'quickApis' && selectedQuickApiId ? `quickApis:${selectedQuickApiId}`
      : tab === 'quickPrompts' && selectedQuickPromptId ? `quickPrompts:${selectedQuickPromptId}`
        : tab === 'quickExecs' && selectedQuickExecId ? `quickExecs:${selectedQuickExecId}`
          : tab === 'skills' && selectedSkillId ? `skills:${selectedSkillId}`
            : tab === 'profiles' && selectedProfileId ? `profiles:${selectedProfileId}`
              : tab === 'directives' && selectedDirectiveId ? `directives:${selectedDirectiveId}` : null;
  const [sidebarOpen, setSidebarOpen] = usePersistentSidebarOpen('kronn:automation:sidebarCollapsed', isMobile, openAutomationId);
  const kindName = (kind: AutomationTab) => t(AUTOMATION_KIND_LABEL_KEYS[kind]);
  const refetchAutomations = () => {
    refetch();
    refetchQP();
    refetchQA();
    refetchQE();
    refetchSkills();
    refetchProfiles();
    refetchDirectives();
  };
  // KT-2325 — on a phone the list is a drawer over the viewer: the wizard opens with it closed.
  const wizardKey = tab !== 'workflows' ? null : showCreate ? 'new' : editingWorkflow?.id ?? pendingEditId;
  const [shownWizardKey, setShownWizardKey] = useState<string | null>(null);
  if (shownWizardKey !== wizardKey) {
    setShownWizardKey(wizardKey);
    if (isMobile && wizardKey) setSidebarOpen(false);
  }
  // KT-1895 — a delete asks first, from the selection bar or a row's menu.
  const automationDeleteConfirm = (items: AutomationResource[]) => ({
    title: tp('automation.bulk.deleteTitle', items.length),
    confirmLabel: tp('automation.bulk.deleteAction', items.length),
    message: t('collection.confirm.irreversible'),
  });
  const deleteOneAutomation = async (resource: AutomationResource) => {
    const request = automationDeleteConfirm([resource]);
    const confirmed = await askConfirm({ ...request, message: `${t('collection.confirm.itemName', resource.name)}\n${request.message}` });
    if (!confirmed) return;
    try {
      await deleteAutomationResource(resource);
    } catch (e) {
      // Reported where the operator is looking; the row stays until the
      // server actually removed it.
      toastProp?.(localizedRefusal(e, t, tp, locale), 'error');
      return;
    }
    refetchAutomations();
  };
  const toggleAutomationPinned = (resource: AutomationResource) => {
    if (resource.workflow) void handleTogglePin(resource.workflow);
    else if (resource.quickApi) void toggleQuickFavorite('quickApis', resource.quickApi.id, resource.quickApi.pinned, quickApisApi.setPinned, refetchQA);
    else if (resource.quickPrompt) void toggleQuickFavorite('quickPrompts', resource.quickPrompt.id, resource.quickPrompt.pinned, quickPromptsApi.setPinned, refetchQP);
    else if (resource.quickExec) void toggleQuickFavorite('quickExecs', resource.quickExec.id, resource.quickExec.pinned, quickExecsApi.setPinned, refetchQE);
    else if (resource.skill) toggleSkillFavorite(resource.skill.id);
    else if (resource.profile) toggleInstructionFavorite('profiles', resource.profile.id);
    else if (resource.directive) toggleInstructionFavorite('directives', resource.directive.id);
  };
  const copyAutomationId = (id: string) => {
    void Promise.resolve()
      .then(() => navigator.clipboard.writeText(id))
      .then(() => toastProp?.(t('disc.idCopied'), 'success'), () => toastProp?.(t('disc.idCopyFailed'), 'error'));
  };
  // KT-2329 — Duplicate makes a copy under a free « … (copie) » name and opens it:
  // a workflow through its own export (as the MCP clone), a Quick Prompt through create.
  const copyName = (name: string, taken: readonly { name: string }[]) =>
    distinctName(`${name} ${t('automation.copySuffix')}`, taken.map(item => item.name));
  const duplicateWorkflow = async (workflow: Pick<Workflow, 'id' | 'name' | 'project_id'>) => {
    try {
      const copy = await workflowsApi.clone(workflow.id, copyName(workflow.name, workflows), workflow.project_id);
      toastProp?.(t('automation.duplicateDone', copy.name), 'success');
      refetch();
      guardOpenForms(() => {
        clearAutomationEditors();
        setTab('workflows');
        void openDetail(copy.id);
      });
    } catch (e) {
      toastProp?.(userError(e), 'error');
    }
  };
  const duplicateQuickPrompt = async (qp: QuickPrompt) => {
    try {
      const copy = await quickPromptsApi.create({
        name: copyName(qp.name, quickPromptList ?? []),
        icon: qp.icon,
        prompt_template: qp.prompt_template,
        variables: qp.variables,
        agent: qp.agent,
        connection_id: qp.connection_id ?? null,
        project_id: qp.project_id,
        skill_ids: qp.skill_ids,
        profile_ids: qp.profile_ids,
        directive_ids: qp.directive_ids,
        tier: qp.tier,
        agent_settings: qp.agent_settings ?? null,
        description: qp.description,
      });
      toastProp?.(t('automation.duplicateDone', copy.name), 'success');
      refetchQP();
      guardOpenForms(() => openQuickPrompt(copy));
    } catch (e) {
      toastProp?.(userError(e), 'error');
    }
  };
  // Every former row feature: the type icon, the run in progress and the
  // disabled state as the status, the star, Copy ID, Delete when allowed.
  const automationRow: CollectionRowModel<AutomationResource> = {
    getAccessibleLabel: resource => t('automation.openResource', resource.name),
    getMarkers: resource => (resource.icon ? [{ id: 'icon', icon: resource.icon }] : []),
    // A type section already says the type: the row keeps the rest.
    getMeta: (resource, { sectionId }) => (
      sectionId?.startsWith('kind:') || sectionId === AVAILABLE_SKILLS_SECTION
        ? resource.meta
        : `${kindName(resource.kind)} · ${resource.meta}`
    ),
    getStatus: resource => {
      if (!resource.workflow) return null;
      if (isWorkflowRunning(resource.workflow.last_run?.status)) {
        return { tone: 'info', label: t('wf.rowRunning'), icon: <Loader2 size={11} className="spin" />, testId: 'automation-row-running' };
      }
      return resource.workflow.enabled ? null : { tone: 'neutral', label: t('wf.disabledChip'), testId: 'automation-row-disabled' };
    },
    rowActions: resource => {
      const { workflow, quickPrompt } = resource;
      const duplicate = workflow ? () => { void duplicateWorkflow(workflow); }
        : quickPrompt ? () => { void duplicateQuickPrompt(quickPrompt); } : null;
      return [
        ...(duplicate ? [{ id: 'duplicate', label: t('automation.duplicate'), icon: <CopyPlus />, onSelect: duplicate }] : []),
        { id: 'copy-id', label: t('disc.copyId'), icon: <Copy />, onSelect: () => copyAutomationId(resource.resourceId) },
      ];
    },
    destructiveRowAction: resource => (deletable(resource)
      ? { id: 'delete', label: t('disc.delete'), icon: <Trash2 />, onSelect: () => { void deleteOneAutomation(resource); } }
      : null),
    // Built-in and repository skills cannot be deleted, so they take no box.
    isSelectable: deletable,
  };
  const automationSections = ({ visibleItems, selectionMode }: CollectionSectionsContext<AutomationResource>) => {
    // A search or a selection shows every row; any other fold is the user's,
    // the section of the open automation included.
    const unfolded = selectionMode || searching;
    const sections: CollectionSection<AutomationResource>[] = groupAutomations(
      visibleItems.filter(resource => !resource.available),
      automationGroupBy,
      automationProjectOrder,
    ).map(group => {
      const KindIcon = group.by === 'kind' ? AUTOMATION_KIND_ICONS[group.id as AutomationTab] : Layers;
      return {
        id: group.key,
        label: group.by === 'kind' ? kindName(group.id as AutomationTab)
          : group.by === 'none' ? t('automation.allTypes')
            : group.id === null ? t('disc.noProject')
              : projects.find(project => project.id === group.id)?.name ?? group.id,
        icon: group.by === 'project'
          ? <Circle size={8} fill="currentColor" style={{ color: projectDotColor(group.id) }} />
          : <KindIcon size={12} />,
        items: group.items,
        collapsed: !unfolded && collapsedAutomationSections.has(group.key),
        onToggle: () => { if (!unfolded) toggleAutomationSection(group.key); },
      };
    });
    // KT-2326 — grouped by type, an empty type keeps its section: it says so and offers to create one.
    const narrowed = automationPinnedFilter || automationActiveFilter || automationDisabledFilter
      || automationRecentFilter || automationProjectFilter !== 'all';
    if (automationGroupBy === 'kind' && !unfolded && !narrowed) {
      for (const kind of AUTOMATION_KIND_FILTERS) {
        if (!isEmptyableKind(kind) || !kindIsEmpty(kind)) continue;
        if (automationKindFilter !== 'all' && automationKindFilter !== kind) continue;
        const key = `kind:${kind}`;
        const KindIcon = AUTOMATION_KIND_ICONS[kind];
        const order = AUTOMATION_KIND_FILTERS.indexOf(kind);
        const next = sections.findIndex(section => AUTOMATION_KIND_FILTERS.indexOf(section.id.slice('kind:'.length) as AutomationTab) > order);
        sections.splice(next < 0 ? sections.length : next, 0, {
          id: key,
          label: kindName(kind),
          icon: <KindIcon size={12} />,
          items: [],
          collapsed: collapsedAutomationSections.has(key),
          onToggle: () => toggleAutomationSection(key),
          body: (
            <div className="automation-section-empty" data-testid={`automation-empty-${kind}`}>
              <span>{t(EMPTY_KIND_TEXT[kind].title)}</span>
              <Button size="sm" variant="ghost" icon={<Plus />} onClick={() => createAutomation(kind)}>
                {t(EMPTY_KIND_TEXT[kind].create)}
              </Button>
            </div>
          ),
        });
      }
    }
    // The skills no project uses wait below the groups, folded, in the three
    // groupings; a search (which found them) lays them open.
    const available = visibleItems.filter(resource => resource.available);
    if (available.length > 0) sections.push({
      id: AVAILABLE_SKILLS_SECTION,
      label: t('automation.skill.availableToggle', available.length),
      count: '',
      icon: <Sparkles size={12} />,
      items: available,
      collapsed: !unfolded && !availableSkillsOpen,
      onToggle: () => { if (!unfolded) toggleAvailableSkills(); },
    });
    return sections;
  };
  const groupByLabel = t('automation.groupBy.label');
  const automationMenuActions: CollectionMenuAction[] = [
    ...AUTOMATION_GROUP_BYS.map(by => ({
      id: `group-${by}`, group: groupByLabel, label: t(AUTOMATION_GROUP_BY_LABEL_KEYS[by]),
      checked: automationGroupBy === by, onSelect: () => setAutomationGroupBy(by),
    })),
  ];
  const automationSorts = AUTOMATION_SORT_LABEL_KEYS.map(([value, labelKey]) => ({ value, label: t(labelKey) }));
  // KT-1899 — an open launch, batch or run form in the gallery holds the screen's one solid submit.
  const galleryFormHoldsSubmit = tab === 'quickPrompts'
    ? Boolean(batchingQP || (launchingQP && qpLaunchMode === 'single' && launchingQP.variables.length > 0))
    : tab === 'quickApis'
      ? Boolean(batchingQA || (launchingQA && launchingQA.variables.length > 0))
      : tab === 'quickExecs' && Boolean(runningQE && runningQE.variables.length > 0);
  // KT-2326 — an empty kind's own empty state, in place of « nothing open »; an empty
  // library keeps the one « Create or import », as its list does.
  const emptyKind = automationResources.length > 0 && isEmptyableKind(tab) && kindIsEmpty(tab) ? tab : null;
  const qaNeedsPlugin = emptyKind === 'quickApis' && noApiPlugin;
  const emptyKindState = !emptyKind ? null : qaNeedsPlugin && !onNavigateMcp ? (
    <EmptyState kind="nothingSelected" title={t(EMPTY_KIND_TEXT[emptyKind].title)} description={t('qa.noPluginsWarning')} />
  ) : (
    <EmptyState
      kind="firstUse"
      title={t(EMPTY_KIND_TEXT[emptyKind].title)}
      description={t(qaNeedsPlugin ? 'qa.noPluginsWarning' : EMPTY_KIND_TEXT[emptyKind].hint)}
      action={qaNeedsPlugin && onNavigateMcp
        ? { label: t('qa.noPluginsCta'), onClick: onNavigateMcp }
        : { label: t(EMPTY_KIND_TEXT[emptyKind].create), icon: <Plus />, onClick: () => createAutomation(emptyKind) }}
    />
  );
  const wizardProps = {
    projects,
    agentChoices: compareAgentChoices,
    ...(installedAgentTypes === undefined ? {} : { installedAgentTypes }),
    ...(agentAccess ? { agentAccess } : {}),
    ...(configLanguage === undefined ? {} : { configLanguage }),
    ...(onNavigatePage ? { onNavigatePage } : {}),
    ...(onNavigateSettings ? { onNavigateSettings } : {}),
    ...(agentStates ? { agentStates } : {}),
    ...(onNavigateSettingsAnchor ? { onNavigateSettingsAnchor } : {}),
  };
  const modelTiers = agentAccess?.model_tiers;
  return (
    <div className="automation-page" data-has-selection={automationHasSelection}>
      <CollectionShell<AutomationResource>
        sidebarOnly
        sidebarClassName="disc-sidebar automation-sidebar"
        ariaLabel={t('wf.title')}
        items={automationResources}
        getId={resource => resource.id}
        getItemPath={resource => automationPath({ tab: resource.kind, resourceId: resource.resourceId })}
        getLabel={resource => resource.name}
        // The search reads the description, project and endpoint too; a
        // selected row a search hides stays selected (`items` is never shrunk).
        itemFilter={resource => matchesAutomationFilters(resource, automationFilters)}
        filterQuery={false}
        isFavorite={resource => resource.pinned}
        onToggleFavorite={toggleAutomationPinned}
        filters={automationFilterGroups}
        sorts={automationSorts}
        filterTourId="automation-filters"
        persistence={{
          query: automationQuery,
          onQueryChange: setAutomationQuery,
          favoritesOnly: automationView.view.favoritesOnly,
          onFavoritesOnlyChange: automationView.setFavoritesOnly,
          filterValues: automationFilterValues,
          onFilterValueChange: setAutomationFilterValue,
          sort: automationSort,
          onSortChange: automationView.setSort,
          sortReversed: automationSortReversed,
          onSortReversedChange: automationView.setSortReversed,
        }}
        // The tour anchors on the library title, which the shell now owns.
        title={<span data-tour-id="automation-library">{t('wf.title')}</span>}
        titleCount={totalAutomationResources}
        selectedIds={automationSelection}
        onSelectedIdsChange={setAutomationSelection}
        actions={[{
          id: 'delete',
          label: t('automation.bulkDelete'),
          icon: <Trash2 size={15} />,
          danger: true,
          disabled: items => items.length === 0,
          confirm: automationDeleteConfirm,
          onSelect: async items => {
            // Each one is deleted on its own: a failure on the third must not
            // hide that the first two are gone, and the list is reloaded from
            // the server rather than guessed at.
            const failures: string[] = [];
            for (const resource of items) {
              try {
                await deleteAutomationResource(resource);
              } catch (e) {
                failures.push(`${resource.name}: ${localizedRefusal(e, t, tp, locale)}`);
              }
            }
            refetchAutomations();
            if (failures.length) {
              toastProp?.(tp('automation.bulkDeleteFailed', failures.length, failures[0]), 'error');
              // Thrown so the shell keeps the selection: the operator can see
              // what survived and retry it.
              throw new Error(failures[0]);
            }
            toastProp?.(tp('automation.bulkDeleteDone', items.length), 'success');
          },
        }]}
        selectedId={openAutomationId}
        onSelect={id => {
          const resource = automationResources.find(item => item.id === id);
          if (resource) openAutomationResource(resource);
        }}
        globalSearchShortcut
        isMobile={isMobile}
        sidebarOpen={sidebarOpen}
        onSidebarOpenChange={setSidebarOpen}
        labels={{
          search: t('automation.search'),
          favorites: t('disc.favorites'),
          moreActions: t('automation.moreActions'),
          openCollection: t('collection.openCollection'),
          closeCollection: t('collection.closeCollection'),
          selectItem: t('collection.selectItem'),
          rowActions: t('collection.moreActions'),
          addFavorite: t('wf.pin'),
          removeFavorite: t('wf.unpin'),
        }}
        createAction={{
          label: t('tour.automationActions.title'),
          tourId: 'automation-actions',
          onSelect: () => setShowAutomationActions(true),
        }}
        empty={{
          firstUse: { title: t('automation.empty.title'), description: t('automation.empty.description') },
          noResult: { title: t('automation.noSearchResults') },
        }}
        loadState={automationResources.length > 0 ? undefined : workflowListPending ? 'loading' : failedLists.length > 0 || (!quickApiList && quickApiListError) ? 'failed' : undefined}
        onRetryLoad={() => { retryFailedLists(); if (quickApiListError) refetchQA(); }}
        createActionRef={automationActionsTriggerRef}
        menuActions={automationMenuActions}
        row={automationRow}
        sections={automationSections}
        headerActions={<>
          <ContextHelp title={t('contextHelp.automation.title')}>
            <p>{t('contextHelp.automation.intro')}</p>
            <ul>
              <li>{t('contextHelp.automation.wf')}</li>
              <li>{t('contextHelp.automation.qa')}</li>
              <li>{t('contextHelp.automation.qp')}</li>
              <li>{t('contextHelp.automation.qe')}</li>
            </ul>
            <p className="kr-context-help-agent-note">{t('contextHelp.automation.mcp')}</p>
          </ContextHelp>
        </>}
        slots={{
          sidebarFooter: <CollectionSidebarFooter
            label={t('automation.sidebarHint')}
            navigateLabel={t('disc.sidebar.navigate')}
            searchLabel={t('automation.sidebarSearchHint')}
          />,
          renderDetail: () => null,
        }}
      />

      <section className="automation-viewer">
        {failedLists.length > 0 && automationResources.length > 0 && (
          <LoadFailedNotice
            className="mb-2"
            what={failedLists.map(([kind]) => t(AUTOMATION_KIND_LABEL_KEYS[kind])).join(', ')}
            onRetry={retryFailedLists}
          />
        )}
        {quickApiListError && (tab === 'quickApis' || !automationHasSelection) && (
          <div className="wf-apicall-error mb-2" role="alert">
            {t('refusal.quickApiLoadFailed')}{' '}
            <Button size="sm" onClick={() => void refetchQA()}>{t('wf.refresh')}</Button>
          </div>
        )}
      {instructionKind && (
        <InstructionTabs active={instructionKind} counts={instructionCounts} onSelect={selectAutomationKind} />
      )}
      {/* KT-1897 — with nothing open, creating is the viewer's one primary; the gallery of the kind stays under it. */}
      {!automationHasSelection && !showCreateSkill && !editingSkill && (emptyKindState ?? <EmptyState
        kind="nothingSelected"
        title={t('automation.select.title')}
        description={t('automation.select.description')}
        action={{ label: t('tour.automationActions.title'), icon: <Plus />, onClick: () => setShowAutomationActions(true), primary: !galleryFormHoldsSubmit }}
      />)}
      {showAutomationActions && (
        <div
          className="wf-import-modal-backdrop"
          onClick={dismissAutomationActions}
        >
          <div
            ref={automationActionsRef}
            className="automation-action-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="automation-action-modal-title"
            onClick={event => event.stopPropagation()}
          >
            <div className="automation-action-modal-header">
              <div>
                <h2 id="automation-action-modal-title">{t('tour.automationActions.title')}</h2>
                <p>{t('tour.automationActions.desc')}</p>
              </div>
              <button
                type="button"
                className="disc-icon-btn"
                onClick={dismissAutomationActions}
                aria-label={t('imp.cancel')}
                title={t('imp.cancel')}
              >
                <X size={14} />
              </button>
            </div>
            <div className="automation-action-grid">
              {onNavigateDiscussion && (
                <button
                  type="button"
                  className="automation-action-option automation-action-option-ai"
                  data-tour-id="automation-ai-btn"
                  aria-label={t('wf.createWithAI')}
                  title={aiCreation.hint}
                  onClick={() => {
                    setShowAutomationActions(false);
                    void handleCreateWithAI();
                  }}
                >
                  <Zap size={18} />
                  <span><strong>{t('wf.createWithAI')}</strong><small>{aiCreation.hint}</small></span>
                </button>
              )}
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('wf.new')}
                title={t('wf.newHint')}
                autoFocus
                onClick={() => openAutomationCreation('workflows')}
              >
                <WorkflowIcon size={18} />
                <span><strong>{t('wf.new')}</strong><small>{t('wf.newHint')}</small></span>
              </button>
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('qp.new')}
                onClick={() => openAutomationCreation('quickPrompts')}
              >
                <MessageSquareText size={18} />
                <span><strong>{t('qp.new')}</strong><small>{t('qp.emptyHint')}</small></span>
              </button>
              {/* KT-2326 — always offered: without an API plugin it opens the section that says how to add one. */}
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('qa.new')}
                onClick={() => createAutomation('quickApis')}
              >
                <PlugZap size={18} />
                <span><strong>{t('qa.new')}</strong><small>{t(noApiPlugin ? 'qa.needsPlugin' : 'qa.emptyHint')}</small></span>
              </button>
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('qe.new')}
                onClick={() => openAutomationCreation('quickExecs')}
              >
                <TerminalSquare size={18} />
                <span><strong>{t('qe.new')}</strong><small>{t('qe.formHint')}</small></span>
              </button>
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('skills.new')}
                onClick={() => openAutomationCreation('skills')}
              >
                <Sparkles size={18} />
                <span><strong>{t('skills.new')}</strong><small>{t('skills.newHint')}</small></span>
              </button>
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('instructions.profile.newTitle')}
                onClick={() => openAutomationCreation('profiles')}
              >
                <UserCircle size={18} />
                <span><strong>{t('instructions.profile.newTitle')}</strong><small>{t('instructions.profile.formHint')}</small></span>
              </button>
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('instructions.directive.newTitle')}
                onClick={() => openAutomationCreation('directives')}
              >
                <FileText size={18} />
                <span><strong>{t('instructions.directive.newTitle')}</strong><small>{t('instructions.directive.formHint')}</small></span>
              </button>
              <button
                type="button"
                className="automation-action-option"
                aria-label={t('wf.import')}
                title={t('imp.globalHint')}
                onClick={() => {
                  setShowAutomationActions(false);
                  setImporting({
                    kind: null,
                    content: '',
                    preview: { name: '' },
                    targetProjectId: '',
                  });
                }}
              >
                <Upload size={18} />
                <span><strong>{t('wf.import')}</strong><small>{t('imp.globalHint')}</small></span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* ═══ WORKFLOWS TAB ═══ */}
      {tab === 'workflows' && (<>

      {/* Create wizard */}
      {showCreate && (
        <WorkflowWizard
          {...wizardProps}
          {...(pendingPresetLocal ? {
            initialPresetId: pendingPresetLocal.presetId,
            initialProjectId: pendingPresetLocal.projectId,
          } : {})}
          onDone={workflowId => { setShowCreate(false); setPendingPresetLocal(null); refetch(); void openDetail(workflowId); }}
          onCancel={() => { setShowCreate(false); setPendingPresetLocal(null); }}
        />
      )}

      {/* Edit wizard */}
      {editingWorkflow && <WorkflowReadinessWarnings workflow={editingWorkflow} />}
      {editingWorkflow && (
        <WorkflowWizard
          key={editingWorkflow.id}
          {...wizardProps}
          editWorkflow={editingWorkflow}
          {...(editSection === null ? {} : { initialSection: editSection })}
          onDone={() => { setEditingWorkflow(null); refetch(); if (editingWorkflow) openDetail(editingWorkflow.id); }}
          onCancel={() => setEditingWorkflow(null)}
        />
      )}

      {!showCreate && !editingWorkflow && (
        <AutoDisabledReview
          items={autoDisabled}
          focusId={reviewFocus}
          onOpen={(id) => openDetail(id)}
          onEdit={(id) => { setPendingEditId(id); void openDetail(id); }}
          onReenable={async (ids) => {
            try {
              await workflowsApi.reenable(ids);
              if (toastProp) toastProp(tp('wf.autoDisabled.reenabled', ids.length), 'success');
            } catch (e) {
              if (toastProp) toastProp(localizedRefusal(e, t, tp, locale), 'error');
            }
            refetch();
          }}
          onRequireIsolation={async (id) => {
            try {
              await requireIsolationAndEnable(id);
              if (toastProp) toastProp(tp('wf.autoDisabled.reenabled', 1), 'success');
            } catch (e) {
              if (toastProp && !isStrongDeclined(e)) toastProp(localizedRefusal(e, t, tp, locale), 'error');
            }
            refetch();
          }}
          onApprove={approveShown}
        />
      )}

      {!showCreate && !editingWorkflow && (
        <RunRetentionBanner
          // The setting has an address: `/config#run-payload-retention`.
          onOpenSetting={() => {
            if (onNavigateSettingsAnchor) onNavigateSettingsAnchor(RETENTION_FOCUS_TARGET);
            else onNavigateSettings?.();
          }}
        />
      )}

      {/* Workflow list */}
      {!showCreate && !editingWorkflow && workflowListPending && (
        <LoadingState message={t('common.loading')} />
      )}

      {!showCreate && !editingWorkflow && workflows.length > 0 && (
        <div className="wf-workspace" data-mobile={isMobile} data-selected={Boolean(selectedId)}>
          {/* List — grouped by project */}
          {!selectedId && (
          <div className="wf-workflow-list-pane" data-testid="workflow-list-pane">
            {groupedWorkflows.map(group => (
              <div key={group.key} className="mb-6">
                {/* Group header */}
                <button
                  className="wf-group-header"
                  onClick={() => toggleGroup(group.key)}
                  aria-expanded={!collapsedGroups[group.key]}
                >
                  {collapsedGroups[group.key] ? <ChevronRight size={12} /> : <ChevronDown size={12} />}
                  {group.key === '__favorites__' && (
                    <Star size={11} style={{ color: 'var(--kr-warning)', flexShrink: 0 }} />
                  )}
                  <span className="flex-1">{group.label}</span>
                  <span className="text-xs text-secondary">{group.workflows.length}</span>
                </button>

                {/* Workflow cards */}
                {!collapsedGroups[group.key] && group.workflows.map(wf => {
                  // A workflow is "in flight" if EITHER an SSE-tracked
                  // liveRun is attached to it, OR its persisted last_run
                  // is still Running/Pending. We compute it once and use
                  // it to drive the spinner next to the name + the Stop
                  // affordance below. Showing only the Stop button (UX
                  // feedback 2026-04-29) buried the running state — the
                  // user wanted a spinner to spot active runs at a
                  // glance in long workflow lists.
                  const live = liveRun && liveRun.workflowId === wf.id && !liveRun.finished ? liveRun : null;
                  const lastStatus = wf.last_run?.status;
                  const quotaPaused = quotaPausedByWorkflow.get(wf.id);
                  const isRunning = !!live || lastStatus === 'Running' || lastStatus === 'Pending';
                  const storedRunIsActive = lastStatus === 'Running' || lastStatus === 'Pending';
                  const runIdToCancel = live?.runId
                    ?? (storedRunIsActive ? wf.last_run?.id : undefined);
                  const cancelling = runIdToCancel
                    ? cancellingRunIds.has(runIdToCancel)
                    : false;
                  return (
                  <div
                    key={wf.id}
                    className="wf-card"
                    data-active={selectedId === wf.id}
                    data-running={isRunning}
                    onClick={() => openDetail(wf.id)}
                  >
                    <div className="wf-card-head">
                      <div className="wf-card-identity">
                        {isRunning && (
                          <Loader2
                            size={14}
                            className="wf-spin"
                            aria-label={t('wf.running')}
                          />
                        )}
                        <span className="wf-card-title">{wf.name}</span>
                        {(() => {
                          const record = autoDisabledById.get(wf.id);
                          return record ? (
                            <span
                              className="wf-auto-disabled-badge"
                              data-testid="auto-disabled-badge"
                              title={localizeAutoDisableSummary(record.summary, record.disabled_by, t) ?? undefined}
                            >
                              {t(autoDisableReasonKey(record))}
                            </span>
                          ) : null;
                        })()}
                      </div>
                      <div className="wf-card-controls">
                        <button
                          className="wf-icon-btn"
                          data-active={wf.pinned}
                          onClick={(e) => { e.stopPropagation(); handleTogglePin(wf); }}
                          title={wf.pinned ? t('wf.unpin') : t('wf.pin')}
                          aria-pressed={wf.pinned}
                          aria-label={wf.pinned ? t('wf.unpin') : t('wf.pin')}
                        >
                          <Star size={14} fill={wf.pinned ? 'currentColor' : 'none'} />
                        </button>
                        <button
                          className="wf-icon-btn wf-card-enabled-btn"
                          data-enabled={wf.enabled}
                          onClick={(e) => { e.stopPropagation(); handleToggle(wf); }}
                          title={wf.enabled ? t('wf.active') : t('wf.inactive')}
                          aria-pressed={wf.enabled}
                          aria-label={wf.enabled ? t('wf.active') : t('wf.inactive')}
                        >
                          {wf.enabled ? <ToggleRight size={18} /> : <ToggleLeft size={18} />}
                        </button>
                      </div>
                    </div>

                    <div className="wf-card-meta">
                      <span className="wf-trigger-badge" data-type={wf.trigger_type}>
                        {wf.trigger_type === 'cron' && <Clock size={10} />}
                        {wf.trigger_type === 'tracker' && <GitBranch size={10} />}
                        {wf.trigger_type === 'manual' && <Zap size={10} />}
                        {wf.trigger_type === 'watch' && <Eye size={10} />}
                        {triggerKindLabel(t, wf.trigger_type)}
                      </span>
                      <span className="wf-card-step-count">
                        <Layers size={11} />
                        {tp('wf.card.stepCount', wf.step_count)}
                      </span>
                      {wf.unsafe_step_count > 0 && (
                        <span
                          className="wf-needs-config-badge wf-unsafe-badge"
                          title={t('wf.unsafeBadgeTip')}
                        >
                          <AlertTriangle size={10} />
                          {t('wf.unsafeBadge').replace('{0}', String(wf.unsafe_step_count))}
                        </span>
                      )}
                      {(wf.human_approval_count ?? 0) > 0 && (
                        <span
                          className="wf-needs-config-badge wf-pending-approval-badge"
                          data-testid="pending-approval-badge"
                          title={t('wf.pendingApprovalTip')}
                        >
                          <Clock size={10} />
                          {tp('wf.pendingApproval', wf.human_approval_count ?? 0)}
                        </span>
                      )}
                      {(wf.disabled_child_count ?? 0) > 0 && (
                        <span
                          className="wf-needs-config-badge"
                          data-testid="disabled-child-badge"
                          title={t('wf.disabledChildrenTip')}
                        >
                          <AlertTriangle size={10} />
                          {tp('wf.disabledChildren', wf.disabled_child_count ?? 0)}
                        </span>
                      )}
                      {wf.misconfigured_step_count > 0 && (
                        <span
                          className="wf-needs-config-badge"
                          title={t('wf.needsConfigTip')}
                        >
                          <AlertTriangle size={10} />
                          {t('wf.needsConfig').replace('{0}', String(wf.misconfigured_step_count))}
                        </span>
                      )}
                      {/* KT-1525 — the last run's heaviest step output, named. */}
                      {wf.last_run?.heaviest_output_step && isHeavyOutput(wf.last_run.heaviest_output_bytes, heavyOutputKb) && (
                        <span
                          className="wf-needs-config-badge wf-unsafe-badge"
                          data-testid="wf-heavy-output-card"
                          title={t('wf.heavyOutput.cardTip', wf.last_run.heaviest_output_step, formatBytes(wf.last_run.heaviest_output_bytes ?? 0))}
                        >
                          <AlertTriangle size={10} />
                          {t('wf.heavyOutput.cardBadge', wf.last_run.heaviest_output_step, formatBytes(wf.last_run.heaviest_output_bytes ?? 0))}
                        </span>
                      )}
                    </div>
                    {wf.watch && <WatchStatusLine status={wf.watch} />}

                    {(quotaPaused || lastStatus === 'WaitingQuota') && wf.last_run && (
                      <QuotaPauseNotice
                        {...(quotaPaused?.quota === undefined ? {} : { quota: quotaPaused.quota })}
                        resumeRunId={quotaPaused ? quotaResumeTarget(quotaPaused) : wf.last_run.id}
                        onResumed={() => { refetch(); refetchQuotaRuns(); }}
                      />
                    )}
                    <div className="wf-card-footer">
                      <div className="wf-card-run-summary">
                        {wf.last_run && (
                          <>
                            <span
                              className="wf-run-status-chip"
                              data-status={wf.last_run.status}
                              data-current="true"
                            >
                              {runStatusLabel(t, wf.last_run.status)}
                            </span>
                            <span className="wf-card-run-date">
                              {new Date(wf.last_run.started_at).toLocaleString(locale)}
                            </span>
                            {wf.last_run.tokens_used > 0 && (
                              <span className="wf-card-run-tokens">
                                {t('wf.tokensCount', wf.last_run.tokens_used)}
                              </span>
                            )}
                          </>
                        )}
                      </div>
                      <div className="wf-card-actions">
                        {runIdToCancel && (
                          <button
                            className="wf-card-stop-btn"
                            onClick={(e) => {
                              e.stopPropagation();
                              void handleCancelRun(wf.id, runIdToCancel);
                            }}
                            disabled={cancelling}
                            title={t('wf.cancelRun')}
                            aria-label={t('wf.cancelRun')}
                          >
                            <Square size={9} fill="currentColor" />
                            {cancelling ? t('wf.cancelling') : t('wf.cancelRun')}
                          </button>
                        )}
                        <button
                          className="wf-card-run-btn"
                          onClick={(e) => { e.stopPropagation(); handleTrigger(wf.id); }}
                          disabled={!wf.enabled || triggering === wf.id}
                          title={!wf.enabled ? t('wf.launchDisabledHint') : undefined}
                        >
                          {triggering === wf.id ? <Loader2 size={11} className="spin" /> : <Play size={11} fill="currentColor" />}
                          {t('wf.trigger')}
                        </button>
                      </div>
                    </div>
                  </div>
                  );
                })}
              </div>
            ))}
          </div>
          )}

          {/* Detail panel — the shared Automation sidebar owns navigation. */}
          {selectedId && (
          <div
            ref={detailScrollRef}
            className="wf-workflow-detail-pane"
            data-testid="workflow-detail-pane"
          >
            {selectedId && loadingDetail && (
              <LoadingState message={t('common.loading')} />
            )}

            {selectedId && !loadingDetail && detailWorkflow && (
              <WorkflowDetail
                key={detailWorkflow.id}
                workflow={detailWorkflow}
                runs={detailRuns}
                {...(installedAgentTypes === undefined ? {} : { availableAgentTypes: installedAgentTypes })}
                onChangeStepAgent={changeStepAgent}
                onChangeStepDecisionModel={changeStepDecisionModel}
                onChangeStepShadows={changeStepShadows}
                onApplyUnsafeFix={applyUnsafeFix}
                onApproveUnsafeStep={approveUnsafeStep}
                onQuickExecActivated={() => { refetch(); refetchQE(); }}
                agentChoices={compareAgentChoices}
                totalRuns={detailRunTotal}
                noOpRunsHidden={detailNoOpHidden}
                showNoOpRuns={showNoOpRuns}
                onToggleNoOpRuns={toggleNoOpRuns}
                hasMoreRuns={hasMoreDetailRuns}
                loadingMoreRuns={loadingMoreRuns}
                onLoadMoreRuns={loadMoreDetailRuns}
                liveRun={liveRun?.workflowId === detailWorkflow.id ? liveRun : null}
                onTrigger={() => handleTrigger(detailWorkflow.id)}
                onRestored={restored => {
                  setDetailWorkflow(current => current?.id === restored.id ? restored : current);
                  void refetch();
                }}
                onRefresh={() => openDetail(
                  detailWorkflow.id,
                  undefined,
                  Math.max(RUN_FETCH_PAGE_SIZE, detailRunPageCount),
                )}
                onEdit={section => guardOpenForms(() => { setEditSection(section ?? null); setEditingWorkflow(detailWorkflow); })}
                projects={projects}
                {...(configLanguage === undefined ? {} : { configLanguage })}
                {...(onNavigatePage === undefined ? {} : { onNavigatePage })}
                onDeleteRun={runId => { void deleteRuns(runId); }}
                onDeleteAllRuns={() => { void deleteRuns(null); }}
                triggering={triggering === detailWorkflow.id}
                {...(agentAccess === undefined ? {} : { agentAccess })}
                {...(onNavigateToBatch === undefined ? {} : { onNavigateToBatch })}
                onNavigateToWorkflow={(wfId) => guardOpenForms(() => { void openDetail(wfId); })}
                onNavigateToRun={(wfId, runId) => guardOpenForms(() => { void openDetail(wfId, runId); })}
                focusRunId={focusRunId}
                {...(toastProp === undefined ? {} : { toast: toastProp })}
                onToggleEnabled={enabled => { void setDetailEnabled(detailWorkflow.id, enabled); }}
                onGateDecided={() => { setLiveRun(null); refetchWorkflowList(); }}
                onBack={() => guardOpenForms(() => setSelectedId(null))}
                onClose={() => guardOpenForms(() => setSelectedId(null))}
                onDelete={() => {
                  const wf = detailWorkflow;
                  void confirmDelete(wf.name, async () => {
                    const runCount = await workflowsApi.countRuns(wf.id);
                    const artifacts = runCount === 0 ? 0 : await workflowsApi.stepArtifactCount(wf.id)
                      .then(answer => answer.count, () => null);
                    return workflowDeleteImpact(t, tp, runCount, artifacts);
                  }, () => handleDelete(wf.id));
                }}
                onDuplicate={() => { void duplicateWorkflow(detailWorkflow); }}
                onExport={() => exportItem('workflow', detailWorkflow.id,
                  t('wf.exportDone').replace('{name}', detailWorkflow.name),
                  (excluded, added) => workflowsApi.exportWorkflow(detailWorkflow.id, excluded, added))}
              />
            )}

          </div>
          )}
        </div>
      )}
      </>)}

      {/* ═══ QUICK PROMPTS TAB ═══ */}
      {tab === 'quickPrompts' && (
        <div>
          {/* Create/Edit form */}
          {(showCreateQP || editingQP) && (
            <QuickPromptForm
              {...(editingQP ? { editPrompt: editingQP } : {})}
              projects={projects}
              skills={skillsCatalog ?? []}
              profiles={profilesCatalog ?? []}
              directives={directivesCatalog ?? []}
              agentChoices={compareAgentChoices}
              {...(modelTiers ? { modelTiers } : {})}
              onSave={handleSaveQP}
              onCancel={() => { setShowCreateQP(false); setEditingQP(null); }}
            />
          )}

          {/* Quick prompt list */}
          {!showCreateQP && !editingQP && (
            <>
              {(!quickPromptList || quickPromptList.length === 0) ? null : (
                <>
                  {!selectedQuickPromptId && <div className="automation-list-toolbar">
                    <ListControls
                      filterLabel={t('automation.filter.label')}
                      filterAriaLabel={t('automation.filter.qpAgentLabel')}
                      filterValue={quickPromptAgentFilter}
                      filterOptions={[
                        { value: 'all', label: t('automation.filter.allAgents') },
                        ...quickPromptAgents.map(agent => ({
                          value: agent,
                          label: AGENT_LABELS[agent] ?? agent,
                        })),
                      ]}
                      onFilterChange={setQuickPromptAgentFilter}
                      sortLabel={t('automation.sort.label')}
                      sortAriaLabel={t('automation.sort.qpLabel')}
                      sortValue={quickPromptSort}
                      sortOptions={[
                        { value: 'name', label: t('automation.sort.name') },
                        { value: 'updated', label: t('automation.sort.updated') },
                        {
                          value: 'usage',
                          label: t(quickPromptUsageReady
                            ? 'automation.sort.usage'
                            : 'automation.sort.usageLoading'),
                          disabled: !quickPromptUsageReady,
                        },
                      ]}
                      onSortChange={setQuickPromptSort}
                      reversed={quickPromptSortReversed}
                      onToggleDirection={() => setQuickPromptSortReversed(value => !value)}
                      directionLabel={t(quickPromptSortReversed
                        ? 'automation.sort.restoreDirection'
                        : 'automation.sort.reverseDirection')}
                    />
                  </div>}
                  <div className="wf-detail-layout">
                  <div className="qp-list">
                  {visibleQuickPrompts.length === 0 && (
                    <EmptyState kind="noResult" title={t('automation.filter.empty')} clearLabel={t('collection.clearFilters')} onClear={() => setQuickPromptAgentFilter('all')} />
                  )}
                  {visibleQuickPrompts.map(qp => {
                    const isDetail = selectedQuickPromptId === qp.id;
                    const compareOpen = launchingQP?.id === qp.id && qpLaunchMode === 'compare';
                    const compareCount = (compareTargets ?? compareAgentChoices).length;
                    const launch = () => {
                      if (compareOpen) {
                        handleCompareAgents(qp);
                        return;
                      }
                      // Guard against a double click on a no-variable QP: `handleLaunchQP`
                      // creates a discussion, which is not idempotent.
                      if (qp.variables.length === 0) {
                        if (launching) return;
                        setQpLaunchMode('single');
                        setLaunchingQP(qp);
                        resetLaunchVars();
                        handleLaunchQP(qp);
                      } else {
                        const closing = launchingQP?.id === qp.id && qpLaunchMode === 'single';
                        setLaunchingQP(closing ? null : qp);
                        setQpLaunchMode('single');
                        resetLaunchVars();
                        // KT-2326 — one launch form at a time, so one solid submit.
                        if (!closing && batchingQP?.id === qp.id) setBatchingQP(null);
                      }
                    };
                    const launchDisabled = compareOpen
                      ? launching || compareCount === 0
                      : launching && qp.variables.length === 0;
                    const launchTitle = compareOpen ? t('qp.compareAgents.tooltip', compareCount) : undefined;
                    const launchLabel = compareOpen ? t('qp.compareAgents.cta', compareCount) : t('qp.launch');
                    // KT-1899 — an open launch or batch form holds the submit: the header steps back.
                    const formHoldsSubmit = batchingQP?.id === qp.id
                      || (launchingQP?.id === qp.id && qpLaunchMode === 'single' && qp.variables.length > 0);
                    const toggleCompare = () => {
                      setLaunchingQP(compareOpen ? null : qp);
                      setQpLaunchMode('compare');
                      resetLaunchVars();
                      setCompareTargets(null);
                      if (!compareOpen && batchingQP?.id === qp.id) setBatchingQP(null);
                    };
                    const toggleBatch = () => {
                      const opening = batchingQP?.id !== qp.id;
                      setBatchingQP(opening ? qp : null);
                      setBatchInputLines('');
                      if (opening && launchingQP?.id === qp.id) setLaunchingQP(null);
                    };
                    const exportQp = () => exportItem('quick_prompt', qp.id, t('qp.exportDone').replace('{name}', qp.name),
                      () => quickPromptsApi.exportQp(qp.id));
                    const pinLabel = `${qp.pinned ? t('wf.unpin') : t('wf.pin')} · ${qp.name}`;
                    const togglePin = () => { void toggleQuickFavorite('quickPrompts', qp.id, qp.pinned, quickPromptsApi.setPinned, refetchQP); };
                    const agentPicker = (
                      <AgentSwitchPicker
                        disabled={writingQP === qp.id || quickPromptListLoading}
                        currentAgent={qp.agent}
                        availableAgents={installedAgentTypes ?? []}
                        availableTargets={compareAgentChoices}
                        currentConnectionId={qp.connection_id}
                        currentTier={qp.tier ?? 'default'}
                        currentModel={qp.agent_settings?.model}
                        onTargetSelectionChange={(target, tier) => changeQuickPromptAgent(qp, target, tier)}
                        tierLabels={{
                          economy: t('disc.tier.economy'),
                          default: t('disc.tier.default'),
                          reasoning: t('disc.tier.reasoning'),
                        }}
                        {...(modelTiers ? { modelTiers } : {})}
                        defaultModelLabel={t('config.defaultModel')}
                        title={t('disc.switchAgentAndTier')}
                        ariaLabel={t('qp.agentSwitchLabel', qp.name, AGENT_LABELS[qp.agent] ?? qp.agent)}
                        staticClassName="qp-card-agent-static"
                      />
                    );
                    return (
                    <Fragment key={qp.id}>
                    <div
                      className="qp-card"
                      data-kind="prompt"
                      data-detail={isDetail}
                      data-qp-id={qp.id}
                    >
                      {isDetail ? (
                        <DetailHeader
                          icon={qp.icon}
                          title={qp.name}
                          favorite={(
                            <IconButton
                              size="sm"
                              label={pinLabel}
                              icon={<Star fill={qp.pinned ? 'currentColor' : 'none'} />}
                              aria-pressed={qp.pinned}
                              onClick={togglePin}
                            />
                          )}
                          idChip={<CopyIdPill id={qp.id} title={t('automation.copyId', qp.name)} />}
                          description={<>
                            {agentPicker}
                            {qp.variables.length > 0 && <span className="qp-card-vars">{tp('qp.vars', qp.variables.length)}</span>}
                            <QPCardMetricsChip qpId={qp.id} onUsageLoaded={recordQuickPromptUsage} />
                          </>}
                          primaryAction={(
                            <Button
                              variant={formHoldsSubmit ? 'neutral' : 'primary'}
                              icon={compareOpen ? undefined : <Play />}
                              data-testid={compareOpen ? 'qp-compare-agents-launch' : undefined}
                              onClick={launch}
                              disabled={launchDisabled}
                              title={launchTitle}
                            >
                              {launchLabel}
                            </Button>
                          )}
                          secondaryActions={[
                            <Button
                              key="compare"
                              data-testid="qp-compare-agents-btn"
                              disabled={compareAgentChoices.length === 0}
                              aria-pressed={compareOpen}
                              onClick={toggleCompare}
                              title={tp('qp.compareAgents.button', compareAgentChoices.length)}
                            >
                              {t('qp.compareAgents.short')}
                            </Button>,
                          ]}
                          details={qpSidePanel.details}
                          menu={{
                            triggerTestId: 'qp-detail-menu',
                            items: [
                              ...(qp.variables.length > 0 ? [{ id: 'batch', label: t('qp.batch.launch'), icon: <Layers />, onSelect: toggleBatch }] : []),
                              {
                                id: 'improve',
                                label: t('qp.improveWithAi'),
                                icon: <Sparkles />,
                                disabled: !installedAgentTypes || installedAgentTypes.length === 0,
                                onSelect: () => handleImproveQP(qp),
                              },
                              { id: 'duplicate', label: t('automation.duplicate'), icon: <CopyPlus />, onSelect: () => { void duplicateQuickPrompt(qp); } },
                              { id: 'export', label: t('qp.export'), icon: <Download />, onSelect: () => { void exportQp(); } },
                            ],
                            destructiveItem: {
                              id: 'delete',
                              label: t('automation.deleteMenuItem'),
                              icon: <Trash2 />,
                              onSelect: () => {
                                void confirmDelete(qp.name, async () => usageImpact(await quickPromptsApi.usage(qp.id), 'qp.deleteImpact'), async () => {
                                  await quickPromptsApi.delete(qp.id);
                                  setSelectedQuickPromptId(null);
                                  refetchQP();
                                });
                              },
                            },
                          }}
                          onClose={() => guardOpenForms(() => setSelectedQuickPromptId(null))}
                        />
                      ) : (
                      <div className="qp-card-header">
                        <div className="qp-card-identity">
                          <span className="qp-card-icon">{qp.icon}</span>
                          <span className="qp-card-name">{qp.name}</span>
                        </div>
                        <div className="qp-card-head-controls">
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            data-active={qp.pinned}
                            onClick={togglePin}
                            title={qp.pinned ? t('wf.unpin') : t('wf.pin')}
                            aria-pressed={qp.pinned}
                            aria-label={pinLabel}
                          >
                            <Star size={14} fill={qp.pinned ? 'currentColor' : 'none'} />
                          </button>
                          <CopyIdPill id={qp.id} title={t('automation.copyId', qp.name)} />
                          {agentPicker}
                        </div>
                      </div>
                      )}

                      {qp.description && (
                        <p className="qp-card-desc">{qp.description}</p>
                      )}

                      {!isDetail && <div className="qp-card-meta">
                        {qp.variables.length > 0 && (
                          <span className="qp-card-vars">{tp('qp.vars', qp.variables.length)}</span>
                        )}
                        {/* 0.8.5 — fitness chip: current-version avg tokens / duration
                            + launch count. Hidden until the QP has ≥ 1 launch. */}
                        <QPCardMetricsChip
                          qpId={qp.id}
                          onUsageLoaded={recordQuickPromptUsage}
                        />
                      </div>}

                      {/* KT-1898 — the open Quick Prompt's actions are in its header; a list card keeps its row of tools, without Delete. */}
                      {!isDetail && <div className="qp-card-footer">
                        <div className="qp-card-tools">
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            onClick={() => setEditingQP(qp)}
                            title={t('qp.edit')}
                            aria-label={`${t('qp.edit')} ${qp.name}`}
                          >
                            <Eye size={12} />
                          </button>
                          {/* 0.8.5 — "Improve with AI": a discussion seeded with the QP body
                              and the qp-improver skill, whose CTA deploys the rewrite. */}
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            data-testid="qp-improve-btn"
                            disabled={!installedAgentTypes || installedAgentTypes.length === 0}
                            onClick={() => handleImproveQP(qp)}
                            title={t('qp.improveWithAi')}
                            aria-label={`${t('qp.improveWithAi')} ${qp.name}`}
                          >
                            ✨
                          </button>
                          {/* KT-1900 — the history lives in the detail's Versions panel. */}
                          <button
                            type="button"
                            className="wf-icon-btn qp-card-tool-btn"
                            data-testid="qp-history-toggle"
                            onClick={() => openQuickPromptVersions(qp.id)}
                            title={t('qp.history.openTitle', qp.name)}
                            aria-label={t('qp.history.openTitle', qp.name)}
                          >
                            <History size={12} />
                          </button>

                          {/* 0.7.0 UX pass — export QP as JSON file. */}
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            onClick={() => { void exportQp(); }}
                            title={t('qp.export')}
                            aria-label={`${t('qp.export')} ${qp.name}`}
                          >
                            <Download size={12} />
                          </button>
                        </div>

                        <div className="qp-card-primary-actions">
                          {/* Batch: N discussions from a list of values for the first variable. */}
                          {qp.variables.length > 0 && (
                            <button
                              className="qp-card-secondary-btn"
                              onClick={toggleBatch}
                              title={t('qp.batch.launch')}
                              aria-label={`${t('qp.batch.launch')} ${qp.name}`}
                            >
                              <Layers size={12} /> {t('qp.batch.short')}
                            </button>
                          )}
                          {/* Compare agents: opens the launch form with the agent chips,
                              disabled while the catalogue is still empty (boot detection). */}
                          <button
                            className="qp-card-secondary-btn"
                            data-testid="qp-compare-agents-btn"
                            disabled={compareAgentChoices.length === 0}
                            onClick={toggleCompare}
                            title={tp('qp.compareAgents.button', compareAgentChoices.length)}
                            aria-label={`${tp('qp.compareAgents.button', compareAgentChoices.length)} — ${qp.name}`}
                          >
                            🤝 {t('qp.compareAgents.short')}
                          </button>
                          <button
                            className="qp-launch-btn"
                            data-testid={compareOpen ? 'qp-compare-agents-launch' : undefined}
                            onClick={launch}
                            disabled={launchDisabled}
                            title={launchTitle}
                          >
                            {compareOpen ? <>🤝 {launchLabel}</> : <><Play size={12} /> {launchLabel}</>}
                          </button>
                        </div>
                      </div>}
                      {/* Batch launch form — list of values, one per line,
                          each becomes the first variable for one child disc. */}
                      {batchingQP?.id === qp.id && (
                        <div className="qp-launch-form">
                          {qp.description && (
                            <p className="qp-batch-hint">{qp.description}</p>
                          )}
                          <label className="qp-launch-label">
                            {t('qp.batch.inputLabel', qp.variables[0]?.label || qp.variables[0]?.name || 'value')}
                            {qp.variables[0]?.description && (
                              <span className="qp-batch-var-desc"> — {qp.variables[0].description}</span>
                            )}
                          </label>
                          <textarea
                            aria-label={t('qp.batch.inputLabel')}
                            className="wf-textarea"
                            rows={6}
                            value={batchInputLines}
                            onChange={e => setBatchInputLines(e.target.value)}
                            placeholder={t('qp.batch.inputPlaceholder')}
                            autoFocus
                          />
                          <p className="qp-syntax-hint">
                            {/* Same multi-separator split as handleBatchLaunch
                                so the live count matches what will actually run */}
                            {tp('qp.batch.countHint', new Set(
                                batchInputLines.split(/[\n,;]/).map(s => s.trim()).filter(Boolean)
                              ).size)}
                          </p>
                          {/* Isolated-worktree toggle — only meaningful if the QP is project-linked */}
                          <label
                            className="flex-row gap-2 text-xs mt-2 mb-2"
                            style={{ alignItems: 'center', opacity: qp.project_id ? 1 : 0.5 }}
                            title={qp.project_id ? t('qp.batch.worktreeHint') : t('qp.batch.worktreeNoProject')}
                          >
                            <input
                              type="checkbox"
                              checked={batchIsolated}
                              disabled={!qp.project_id}
                              onChange={e => setBatchIsolated(e.target.checked)}
                            />
                            {t('qp.batch.worktree')}
                          </label>
                          <div className="flex-row gap-4">
                            <Button
                              variant="primary"
                              className="qp-launch-go-btn"
                              icon={batchLaunching ? <Loader2 size={14} className="spin" /> : <Layers size={14} />}
                              onClick={() => handleBatchLaunch(qp)}
                              disabled={batchLaunching || !batchInputLines.trim()}
                            >
                              {batchLaunching ? '...' : t('qp.batch.launch')}
                            </Button>
                            <button
                              className="wf-icon-btn"
                              onClick={() => { setBatchingQP(null); setBatchInputLines(''); }}
                              aria-label={t('qp.batch.cancel')}
                              title={t('qp.batch.cancel')}
                            >
                              <X size={14} />
                            </button>
                          </div>
                        </div>
                      )}

                      {/* Launch form — variables (if any) + agent chip
                          selector + the two action buttons. Opens for both
                          variable-bearing QPs (regular Launch flow) and
                          no-var QPs (so the user can pick a compare-agents
                          subset before firing). */}
                      {launchingQP?.id === qp.id && (
                        <div className="qp-launch-form">
                          <h3 className="text-xs font-medium">{t('wf.launchInputTitle')}</h3>
                          {qp.variables.filter(v => (v.source ?? 'user_input') === 'user_input').map(v => {
                            const errorId = launchVarsChecked && missingRequiredVars(qp, launchVars).includes(v)
                              ? `qp-launch-error-${qp.id}-${v.name}` : undefined;
                            return (
                              <div key={v.name} className="qp-launch-field">
                                <label className="qp-launch-label">{v.label || v.name}</label>
                                <PromptVariableInput
                                  variable={v}
                                  value={promptVariableEffectiveValue(v, launchVars[v.name])}
                                  onChange={value => setLaunchVars(prev => ({ ...prev, [v.name]: value }))}
                                  autoFocus={qp.variables.indexOf(v) === 0}
                                  {...(errorId === undefined ? {} : { errorId })}
                                  onEnter={() => {
                                    if (qpLaunchMode === 'compare') handleCompareAgents(qp);
                                    else handleLaunchQP(qp);
                                  }}
                                />
                                {errorId && <p className="wf-field-error" id={errorId}>{t('qp.launch.fieldRequired')}</p>}
                              </div>
                            );
                          })}
                          {qp.variables.some(v => (v.source ?? 'user_input') !== 'user_input') && (
                            <ProvidedVariablesPreview
                              variables={qp.variables.filter(v => (v.source ?? 'user_input') !== 'user_input')}
                              projectId={qp.project_id}
                              values={launchVars}
                              onValueChange={(name, value) => setLaunchVars(previous => {
                                const next = { ...previous };
                                if (value === undefined) delete next[name];
                                else next[name] = value;
                                return next;
                              })}
                            />
                          )}
                          {/* Compare targets use the shared agent+tier picker,
                              so this launch surface speaks the same model
                              language as discussions, QPs and workflow steps. */}
                          {qpLaunchMode === 'compare' && compareAgentChoices.length > 0 && (
                            <AgentCompareSelector
                              targets={compareTargets ?? defaultCompareTargets(compareAgentChoices, qp.tier ?? 'default')}
                              choices={compareAgentChoices}
                              unusable={unusableCompareChoices}
                              installedAgentTypes={installedAgentTypes ?? []}
                              defaultTier={qp.tier ?? 'default'}
                              addAgent={qp.agent}
                              {...(modelTiers ? { modelTiers } : {})}
                              onChange={setCompareTargets}
                            />
                          )}
                          {qpLaunchMode === 'single' && qp.variables.length > 0 && (
                            <div className="flex-row gap-3">
                              <Button
                                variant="primary"
                                className="qp-launch-go-btn"
                                icon={launching ? <Loader2 size={14} className="spin" /> : <Play size={14} />}
                                onClick={() => handleLaunchQP(qp)}
                                disabled={launching}
                              >
                                {launching ? '...' : t('qp.launch')}
                              </Button>
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                    {selectedQuickPromptId === qp.id && (
                      <div className="automation-direct-editor">
                        <QuickPromptForm
                          editPrompt={qp}
                          busy={writingQP === qp.id || quickPromptListLoading}
                          projects={projects}
                          skills={skillsCatalog ?? []}
                          profiles={profilesCatalog ?? []}
                          directives={directivesCatalog ?? []}
                          onSave={handleSaveQP}
                          onCancel={() => setSelectedQuickPromptId(null)}
                        />
                      </div>
                    )}
                    </Fragment>
                    );
                  })}
                  </div>
                  {selectedQuickPrompt && qpSidePanel.active && (
                    <DetailSidePanel
                      kind="quickPrompt"
                      title={selectedQuickPrompt.name}
                      railLabel={t('qp.panel.group')}
                      activeId={qpSidePanel.active}
                      onSelect={qpSidePanel.open}
                      onClose={qpSidePanel.close}
                      closeLabel={t('qp.panel.close')}
                      returnFocusRef={qpSidePanel.buttonRef}
                      panels={{
                        versions: {
                          label: t('qp.panel.versions'),
                          description: t('qp.history.openTitle', selectedQuickPrompt.name),
                          icon: <History size={18} />,
                          render: () => <QPVersionHistory key={selectedQuickPrompt.id} qpId={selectedQuickPrompt.id} />,
                        },
                      }}
                    />
                  )}
                  </div>
                </>
              )}
            </>
          )}
        </div>
      )}

      {/* ═══ QUICK APIS TAB ═══ */}
      {/* Mirror of the QuickPrompts tab but for HTTP call templates.
          The form embeds ApiCallStepCard which carries the AI helper —
          identical UX to editing an ApiCall step in a workflow. The
          v3 deferred bits (run drawer with variables, batch launch from
          page) live as TODO; for v2 the user prototypes via the form's
          built-in "Test the call" button. */}
      {tab === 'quickApis' && (
        <div>
          {(showCreateQA || editingQA) && (
            <QuickApiForm
              {...(editingQA ? { editApi: editingQA } : {})}
              projects={projects}
              availableApiPlugins={availableApiPlugins}
              installedAgents={installedAgentTypes ?? []}
              {...(configLanguage === undefined ? {} : { configLanguage })}
              onSave={handleSaveQA}
              onCancel={() => { setShowCreateQA(false); setEditingQA(null); }}
            />
          )}

          {!showCreateQA && !editingQA && (
            <>
              {/* Le bouton "Nouveau Quick API" vit dans le header (aligné
                  sur Workflows + Quick Prompts). On garde ici uniquement
                  la warning prerequisite quand aucun plugin API n'est
                  câblé — le bouton du header est masqué dans ce cas. */}
              {noApiPlugin && (quickApiList?.length ?? 0) > 0 && (
                <div className="wf-restricted-warning mb-4">
                  <AlertTriangle size={12} />
                  <span className="flex-1">{t('qa.noPluginsWarning')}</span>
                  {onNavigateMcp && (
                    <button
                      type="button"
                      className="wf-allowlist-cta"
                      onClick={onNavigateMcp}
                    >
                      {t('qa.noPluginsCta')}
                    </button>
                  )}
                </div>
              )}

              {(!quickApiList || quickApiList.length === 0) ? null : (
                <>
                  {!selectedQuickApiId && <div className="automation-list-toolbar">
                    <ListControls
                      filterLabel={t('automation.filter.label')}
                      filterAriaLabel={t('automation.filter.qaApiLabel')}
                      filterValue={quickApiPluginFilter}
                      filterOptions={[
                        { value: 'all', label: t('automation.filter.allApis') },
                        ...quickApiPlugins.map(plugin => ({
                          value: plugin.slug,
                          label: plugin.label,
                        })),
                      ]}
                      onFilterChange={setQuickApiPluginFilter}
                      sortLabel={t('automation.sort.label')}
                      sortAriaLabel={t('automation.sort.qaLabel')}
                      sortValue={quickApiSort}
                      sortOptions={[
                        { value: 'name', label: t('automation.sort.name') },
                        { value: 'updated', label: t('automation.sort.updated') },
                        { value: 'endpoint', label: t('automation.sort.endpoint') },
                      ]}
                      onSortChange={setQuickApiSort}
                      reversed={quickApiSortReversed}
                      onToggleDirection={() => setQuickApiSortReversed(value => !value)}
                      directionLabel={t(quickApiSortReversed
                        ? 'automation.sort.restoreDirection'
                        : 'automation.sort.reverseDirection')}
                    />
                  </div>}
                  <div className="qp-list">
                  {visibleQuickApis.length === 0 && (
                    <EmptyState kind="noResult" title={t('automation.filter.empty')} clearLabel={t('collection.clearFilters')} onClear={() => setQuickApiPluginFilter('all')} />
                  )}
                  {visibleQuickApis.map((qa, index) => {
                    const startsApiGroup = quickApiSort === 'endpoint'
                      && visibleQuickApis[index - 1]?.api_plugin_slug !== qa.api_plugin_slug;
                    const apiLabel = availableApiPlugins.find(
                      option => option.server.id === qa.api_plugin_slug,
                    )?.server.name ?? qa.api_plugin_slug;
                    const isDetail = selectedQuickApiId === qa.id;
                    const launchQa = () => {
                      if (qa.variables.length === 0) {
                        setLaunchingQA(qa);
                        setLaunchVarsQA({});
                        setLaunchQAResult(null);
                        handleLaunchQA(qa);
                      } else {
                        const same = launchingQA?.id === qa.id;
                        setLaunchingQA(same ? null : qa);
                        setLaunchVarsQA({});
                        setLaunchQAResult(null);
                        // KT-2326 — one launch form at a time, so one solid submit.
                        if (!same && batchingQA?.id === qa.id) setBatchingQA(null);
                      }
                    };
                    // KT-1899 — an open launch or batch form holds the submit: the header steps back.
                    const qaFormHoldsSubmit = batchingQA?.id === qa.id || (launchingQA?.id === qa.id && qa.variables.length > 0);
                    const toggleBatchQa = () => {
                      const opening = batchingQA?.id !== qa.id;
                      setBatchingQA(opening ? qa : null);
                      setBatchQAInput('');
                      setBatchQAResult(null);
                      if (opening && launchingQA?.id === qa.id) setLaunchingQA(null);
                    };
                    const exportQa = () => exportItem('quick_api', qa.id, t('qa.exportDone').replace('{name}', qa.name),
                      () => quickApisApi.exportQa(qa.id));
                    const pinLabel = `${qa.pinned ? t('wf.unpin') : t('wf.pin')} · ${qa.name}`;
                    const togglePin = () => { void toggleQuickFavorite('quickApis', qa.id, qa.pinned, quickApisApi.setPinned, refetchQA); };
                    const endpoint = (
                      <span className="qp-card-endpoint">
                        <span className="qp-card-method" data-method={qa.api_method ?? 'GET'}>
                          {qa.api_method ?? 'GET'}
                        </span>
                        <code>{qa.api_endpoint_path}</code>
                      </span>
                    );
                    return (
                    <Fragment key={qa.id}>
                    {startsApiGroup && (
                      <div className="quick-api-group-heading">
                        <span>{apiLabel}</span>
                        <span>{t('automation.sort.apiGroup')}</span>
                      </div>
                    )}
                    <div
                      className="qp-card"
                      data-kind="api"
                      data-detail={isDetail}
                      data-qa-id={qa.id}
                    >
                      {isDetail ? (
                        <DetailHeader
                          icon={qa.icon}
                          title={qa.name}
                          favorite={(
                            <IconButton
                              size="sm"
                              label={pinLabel}
                              icon={<Star fill={qa.pinned ? 'currentColor' : 'none'} />}
                              aria-pressed={qa.pinned}
                              onClick={togglePin}
                            />
                          )}
                          idChip={<CopyIdPill id={qa.id} title={t('automation.copyId', qa.name)} />}
                          description={<>
                            <span className="qp-card-api-plugin">{apiLabel}</span>
                            {endpoint}
                            {qa.variables.length > 0 && <span className="qp-card-vars">{tp('qa.vars', qa.variables.length)}</span>}
                          </>}
                          primaryAction={<Button variant={qaFormHoldsSubmit ? 'neutral' : 'primary'} icon={<Play />} onClick={launchQa}>{t('qa.launch')}</Button>}
                          menu={{
                            triggerTestId: 'qa-detail-menu',
                            items: [
                              ...(qa.variables.length > 0 ? [{ id: 'batch', label: t('qa.batch.launch'), icon: <Layers />, onSelect: toggleBatchQa }] : []),
                              { id: 'export', label: t('qa.export'), icon: <Download />, onSelect: () => { void exportQa(); } },
                            ],
                            destructiveItem: {
                              id: 'delete',
                              label: t('automation.deleteMenuItem'),
                              icon: <Trash2 />,
                              onSelect: () => {
                                void confirmDelete(qa.name, async () => usageImpact(await quickApisApi.usage(qa.id), 'qa.deleteImpact'), async () => {
                                  await quickApisApi.delete(qa.id);
                                  setSelectedQuickApiId(null);
                                  refetchQA();
                                });
                              },
                            },
                          }}
                          onClose={() => guardOpenForms(() => setSelectedQuickApiId(null))}
                        />
                      ) : (
                      <div className="qp-card-header">
                        <div className="qp-card-identity">
                          <span className="qp-card-icon">{qa.icon}</span>
                          <span className="qp-card-name">{qa.name}</span>
                        </div>
                        <div className="qp-card-head-controls">
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            data-active={qa.pinned}
                            onClick={togglePin}
                            title={qa.pinned ? t('wf.unpin') : t('wf.pin')}
                            aria-pressed={qa.pinned}
                            aria-label={pinLabel}
                          >
                            <Star size={14} fill={qa.pinned ? 'currentColor' : 'none'} />
                          </button>
                          <CopyIdPill id={qa.id} title={t('automation.copyId', qa.name)} />
                        </div>
                      </div>
                      )}

                      {qa.description && (
                        <p className="qp-card-desc">{qa.description}</p>
                      )}

                      {!isDetail && <div className="qp-card-meta">
                        <span className="qp-card-api-plugin">{apiLabel}</span>
                        {endpoint}
                        {qa.variables.length > 0 && (
                          <span className="qp-card-vars">{tp('qa.vars', qa.variables.length)}</span>
                        )}
                      </div>}

                      {/* KT-1898 — the open Quick API's actions are in its header; a list card keeps its tools, without Delete. */}
                      {!isDetail && <div className="qp-card-footer">
                        <div className="qp-card-tools">
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            onClick={() => setEditingQA(qa)}
                            title={t('qa.edit')}
                            aria-label={`${t('qa.edit')} ${qa.name}`}
                          >
                            <Eye size={12} />
                          </button>
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            onClick={() => { void exportQa(); }}
                            title={t('qa.export')}
                            aria-label={`${t('qa.export')} ${qa.name}`}
                          >
                            <Download size={12} />
                          </button>
                        </div>

                        <div className="qp-card-primary-actions">
                          {/* Batch: N parallel HTTP calls from a list of values; needs a variable. */}
                          {qa.variables.length > 0 && (
                            <button
                              className="qp-card-secondary-btn"
                              onClick={toggleBatchQa}
                              title={t('qa.batch.launch')}
                              aria-label={`${t('qa.batch.launch')} ${qa.name}`}
                            >
                              <Layers size={12} /> {t('qa.batch.short')}
                            </button>
                          )}
                          {/* Same shape as the QP launch: a form when there are variables, else it fires. */}
                          <button className="qp-launch-btn" onClick={launchQa}>
                            <Play size={12} /> {t('qa.launch')}
                          </button>
                        </div>
                      </div>}
                      {/* Batch form — paste list of values, fan-out parallel HTTP.
                          For 1-variable QAs: one value per line.
                          For N-variable QAs: JSON array of objects.
                          Result table appears below on submit. */}
                      {batchingQA?.id === qa.id && (
                        <div className="qp-launch-form">
                          {qa.variables.length > 1 ? (
                            <label className="qp-launch-label">
                              {t('qa.batch.jsonInputLabel')}
                              <p className="qp-batch-var-desc text-2xs text-ghost mt-1">
                                {t('qa.batch.jsonInputHint', qa.variables.map(v => v.name).join(', '))}
                              </p>
                            </label>
                          ) : (
                            <label className="qp-launch-label">
                              {t('qa.batch.inputLabel', qa.variables[0]?.label || qa.variables[0]?.name || 'value')}
                              {qa.variables[0]?.description && (
                                <span className="qp-batch-var-desc"> — {qa.variables[0].description}</span>
                              )}
                            </label>
                          )}
                          <textarea
                            aria-label={t('qa.batch.inputLabel')}
                            className="wf-textarea"
                            rows={qa.variables.length > 1 ? 8 : 6}
                            value={batchQAInput}
                            onChange={e => setBatchQAInput(e.target.value)}
                            placeholder={qa.variables.length > 1
                              ? t('qa.batch.jsonInputPlaceholder')
                              : t('qa.batch.inputPlaceholder')}
                            autoFocus
                            spellCheck={false}
                            style={qa.variables.length > 1 ? { fontFamily: 'var(--kr-font-mono)', fontSize: 12 } : undefined}
                          />
                          <p className="qp-syntax-hint">
                            {qa.variables.length > 1
                              ? tp('qa.batch.jsonCountHint', (() => {
                                    try {
                                      const arr = JSON.parse(batchQAInput);
                                      return Array.isArray(arr) ? arr.length : 0;
                                    } catch { return 0; }
                                  })())
                              : tp('qa.batch.countHint', new Set(batchQAInput.split(/[\n,;]/).map(s => s.trim()).filter(Boolean)).size)
                            }
                          </p>
                          <div className="flex-row gap-4 mb-2" style={{ alignItems: 'center' }}>
                            <label className="text-xs text-muted">{t('wiz.batchApiConcurrentLimit')}</label>
                            <input
                              aria-label={t('wiz.batchApiConcurrentLimit')}
                              type="number" min={1} max={20}
                              className="wf-input text-sm"
                              style={{ width: 70 }}
                              value={batchQAConcurrentLimit}
                              onChange={e => setBatchQAConcurrentLimit(Math.max(1, Math.min(20, parseInt(e.target.value || '5', 10))))}
                            />
                            <span className="text-2xs text-ghost">{t('wiz.batchApiConcurrentLimitHint')}</span>
                          </div>
                          <div className="flex-row gap-4">
                            <Button
                              variant="primary"
                              className="qp-launch-go-btn"
                              icon={batchQARunning ? <Loader2 size={14} className="spin" /> : <Layers size={14} />}
                              onClick={() => handleBatchLaunchQA(qa)}
                              disabled={batchQARunning || !batchQAInput.trim()}
                            >
                              {batchQARunning ? '...' : t('qa.batch.go')}
                            </Button>
                            <button
                              className="wf-icon-btn"
                              onClick={() => { setBatchingQA(null); setBatchQAInput(''); setBatchQAResult(null); }}
                              aria-label={t('qa.batch.cancel')}
                              title={t('qa.batch.cancel')}
                            >
                              <X size={14} />
                            </button>
                          </div>
                          {/* Per-item result table. Compact — shows input,
                              status pill, and either a 1-line response excerpt
                              or the error string. */}
                          {batchQAResult && ('error' in batchQAResult ? (
                            <div className="wf-apicall-error mt-2" role="alert">{batchQAResult.error}</div>
                          ) : (
                            <div style={{ marginTop: 12 }}>
                              <p className="text-xs text-muted mb-2">
                                {tp('qa.batch.resultSummary', batchQAResult.failed, batchQAResult.succeeded, batchQAResult.total)}
                                {' '}
                                <span style={{
                                  fontWeight: 600,
                                  color: batchQAResult.status === 'OK' ? 'var(--kr-success)'
                                    : batchQAResult.status === 'PARTIAL' ? 'var(--kr-warning)'
                                    : 'var(--kr-error)',
                                }}>
                                  {runStatusLabel(t, batchQAResult.status)}
                                </span>
                              </p>
                              <div style={{ maxHeight: 360, overflow: 'auto', border: '1px solid var(--kr-border-faint)', borderRadius: 6 }}>
                                <table style={{ width: '100%', fontSize: 11, borderCollapse: 'collapse' }}>
                                  <thead>
                                    <tr style={{ background: 'rgba(var(--kr-text-faint-rgb, 128, 128, 128), 0.05)', textAlign: 'left' }}>
                                      <th style={{ padding: '4px 8px', fontWeight: 600 }}>#</th>
                                      <th style={{ padding: '4px 8px', fontWeight: 600 }}>{t('qa.batch.colInput')}</th>
                                      <th style={{ padding: '4px 8px', fontWeight: 600 }}>{t('qa.batch.colStatus')}</th>
                                      <th style={{ padding: '4px 8px', fontWeight: 600 }}>{t('qa.batch.colResult')}</th>
                                    </tr>
                                  </thead>
                                  <tbody>
                                    {batchQAResult.items.map((item, idx) => {
                                      // Texte complet de la cellule Result. JSON pretty-printé à 2 espaces
                                      // pour la lecture en mode déplié — évite un mur de braces collées.
                                      const fullResult = item.status === 'OK'
                                        ? (typeof item.response === 'string'
                                            ? item.response
                                            : JSON.stringify(item.response, null, 2))
                                        : (item.error ?? '');
                                      const truncated = fullResult.length > 80;
                                      const isExpanded = expandedQARows.has(idx);
                                      const preview = truncated && !isExpanded
                                        ? fullResult.slice(0, 80) + '…'
                                        : fullResult;
                                      const toggle = () => {
                                        if (!truncated) return;
                                        setExpandedQARows(prev => {
                                          const next = new Set(prev);
                                          if (next.has(idx)) next.delete(idx); else next.add(idx);
                                          return next;
                                        });
                                      };
                                      return (
                                        <tr
                                          key={idx}
                                          onClick={toggle}
                                          style={{
                                            borderTop: '1px solid var(--kr-border-faint)',
                                            cursor: truncated ? 'pointer' : 'default',
                                          }}
                                          title={truncated ? (isExpanded ? t('qa.batch.collapseRow') : t('qa.batch.expandRow')) : undefined}
                                        >
                                          <td style={{ padding: '4px 8px', color: 'var(--kr-text-ghost)', verticalAlign: 'top' }}>{idx + 1}</td>
                                          <td style={{ padding: '4px 8px', fontFamily: 'var(--kr-font-mono)', fontSize: 10, verticalAlign: 'top' }}>
                                            {typeof item.input === 'string'
                                              ? item.input
                                              : JSON.stringify(item.input)}
                                          </td>
                                          <td style={{ padding: '4px 8px', verticalAlign: 'top' }}>
                                            <span style={{
                                              fontWeight: 600,
                                              color: item.status === 'OK' ? 'var(--kr-success)' : 'var(--kr-error)',
                                            }}>
                                              {runStatusLabel(t, item.status)}
                                              {item.http_status ? ` ${item.http_status}` : ''}
                                            </span>
                                          </td>
                                          <td style={{
                                            padding: '4px 8px',
                                            fontFamily: 'var(--kr-font-mono)',
                                            fontSize: 10,
                                            color: item.status === 'OK' ? 'var(--kr-text-secondary)' : 'var(--kr-error)',
                                            whiteSpace: isExpanded ? 'pre-wrap' : 'nowrap',
                                            wordBreak: isExpanded ? 'break-word' : 'normal',
                                            verticalAlign: 'top',
                                          }}>
                                            {preview}
                                            {truncated && (
                                              <span style={{
                                                color: 'var(--kr-text-ghost)',
                                                fontFamily: 'inherit',
                                                fontSize: 10,
                                                marginLeft: 6,
                                                userSelect: 'none',
                                              }}>
                                                [{isExpanded ? t('qa.batch.collapseRow') : t('qa.batch.expandRow')}]
                                              </span>
                                            )}
                                          </td>
                                        </tr>
                                      );
                                    })}
                                  </tbody>
                                </table>
                              </div>
                            </div>
                          ))}
                        </div>
                      )}
                      {/* Inline launch form — variables + result panel. Mirror of
                          the QP launch form. Stays expanded until the user
                          clicks Launch again or another QA's button. */}
                      {launchingQA?.id === qa.id && qa.variables.length > 0 && (
                        <div className="qp-launch-form">
                          <h3 className="text-xs font-medium">{t('wf.launchInputTitle')}</h3>
                          {qa.variables.filter(v => (v.source ?? 'user_input') === 'user_input').map(v => (
                            <div key={v.name} className="qp-launch-field">
                              <label className="qp-launch-label">
                                {v.label || v.name}
                                {(v.required ?? true) && <span className="wf-required"> *</span>}
                              </label>
                              <PromptVariableInput
                                variable={v}
                                value={promptVariableEffectiveValue(v, launchVarsQA[v.name])}
                                onChange={value => setLaunchVarsQA(prev => ({ ...prev, [v.name]: value }))}
                                autoFocus={qa.variables.indexOf(v) === 0}
                                onEnter={() => handleLaunchQA(qa)}
                              />
                            </div>
                          ))}
                          {qa.variables.some(v => (v.source ?? 'user_input') !== 'user_input') && (
                            <ProvidedVariablesPreview
                              variables={qa.variables.filter(v => (v.source ?? 'user_input') !== 'user_input')}
                              projectId={qa.project_id}
                              values={launchVarsQA}
                              onValueChange={(name, value) => setLaunchVarsQA(previous => {
                                const next = { ...previous };
                                if (value === undefined) delete next[name];
                                else next[name] = value;
                                return next;
                              })}
                            />
                          )}
                          <Button
                            variant="primary"
                            className="qp-launch-go-btn"
                            icon={launchingQARun ? <Loader2 size={14} className="spin" /> : <Play size={14} />}
                            onClick={() => handleLaunchQA(qa)}
                            disabled={launchingQARun || qa.variables.some(v => (v.source ?? 'user_input') === 'user_input' && (v.required ?? true) && !promptVariableEffectiveValue(v, launchVarsQA[v.name]).trim())}
                          >
                            {launchingQARun ? '...' : t('qa.runGo')}
                          </Button>
                        </div>
                      )}
                      {launchingQA?.id === qa.id && (
                        launchQAResult
                          ? 'error' in launchQAResult
                            ? <div className="wf-apicall-error mt-2" role="alert">{launchQAResult.error}</div>
                            : <RunStatusCard runId={launchQAResult.runId} />
                          : launchingQARun && (
                            <RunStatusCard model={{
                              id: qa.id,
                              kind: 'quick_api',
                              status: 'queued',
                              freshness: 'unavailable',
                            }} />
                          )
                      )}
                    </div>
                    {selectedQuickApiId === qa.id && (
                      <div className="automation-direct-editor">
                        <QuickApiForm
                          editApi={qa}
                          projects={projects}
                          availableApiPlugins={availableApiPlugins}
                          installedAgents={installedAgentTypes ?? []}
                          {...(configLanguage === undefined ? {} : { configLanguage })}
                          onSave={handleSaveQA}
                          onCancel={() => setSelectedQuickApiId(null)}
                        />
                      </div>
                    )}
                    </Fragment>
                    );
                  })}
                  </div>
                </>
              )}
            </>
          )}
        </div>
      )}

      {/* ═══ QUICK EXECS TAB ═══ */}
      {tab === 'quickExecs' && (
        <div>
          {(showCreateQE || editingQE) && (
            <QuickExecForm
              {...(editingQE ? { editExec: editingQE } : {})}
              projects={projects}
              onSave={handleSaveQE}
              onStale={refetchQE}
              onCancel={() => { setShowCreateQE(false); setEditingQE(null); }}
            />
          )}
          {!showCreateQE && !editingQE && (
            !quickExecList || quickExecList.length === 0 ? null : (
              <div className="qp-list">
                {visibleQuickExecs.map(quickExec => {
                  const project = projects.find(item => item.id === quickExec.project_id);
                  const isOpen = runningQE?.id === quickExec.id;
                  const waiting = pendingByQE.get(quickExec.id);
                  const commandPreview = [quickExec.command, ...quickExec.args].join(' ');
                  const isDetail = selectedQuickExecId === quickExec.id;
                  const toggleRun = () => {
                    if (isOpen) {
                      setRunningQE(null);
                      setRunQEState({ runId: null, busy: false, data: null, error: null, durationMs: null });
                    } else {
                      setRunningQE(quickExec);
                      setRunVarsQE({});
                      setRunQEState({ runId: null, busy: false, data: null, error: null, durationMs: null });
                      if (quickExec.variables.length === 0) void handleRunQE(quickExec);
                    }
                  };
                  const exportQe = () => exportItem('quick_exec', quickExec.id, t('wf.exportDone').replace('{name}', quickExec.name),
                    () => quickExecsApi.export(quickExec.id));
                  const pinLabel = `${quickExec.pinned ? t('wf.unpin') : t('wf.pin')} · ${quickExec.name}`;
                  const togglePin = () => { void toggleQuickFavorite('quickExecs', quickExec.id, quickExec.pinned, quickExecsApi.setPinned, refetchQE); };
                  // KT-2326 — the chips of the other cards: the run settings in one, the variables in the other.
                  const meta = <>
                    <span className="qp-card-metrics-chip qe-card-settings" data-testid={`qe-card-meta-${quickExec.id}`}>
                      {quickExecFormatLabel(t, quickExec.output_format)}
                      <span className="qp-card-metrics-sep"> · </span>{quickExec.timeout_secs}s
                      {project && <><span className="qp-card-metrics-sep"> · </span>{project.name}</>}
                    </span>
                    {quickExec.variables.length > 0 && <span className="qp-card-vars">{tp('qp.vars', quickExec.variables.length)}</span>}
                  </>;
                  return (
                    <Fragment key={quickExec.id}>
                    <div
                      className="qp-card qe-card"
                      data-kind="exec"
                      data-detail={isDetail}
                    >
                      {isDetail ? (
                        <DetailHeader
                          icon={quickExec.icon}
                          title={quickExec.name}
                          favorite={(
                            <IconButton
                              size="sm"
                              label={pinLabel}
                              icon={<Star fill={quickExec.pinned ? 'currentColor' : 'none'} />}
                              aria-pressed={quickExec.pinned}
                              onClick={togglePin}
                            />
                          )}
                          idChip={<CopyIdPill id={quickExec.id} title={t('automation.copyId', quickExec.name)} />}
                          description={meta}
                          primaryAction={<Button variant={waiting || (isOpen && quickExec.variables.length > 0) ? 'neutral' : 'primary'} icon={<Play />} aria-expanded={isOpen} onClick={toggleRun}>{t('qe.run')}</Button>}
                          menu={{
                            triggerTestId: 'qe-detail-menu',
                            items: [{ id: 'export', label: t('qe.export'), icon: <Download />, onSelect: () => { void exportQe(); } }],
                            destructiveItem: {
                              id: 'delete',
                              label: t('automation.deleteMenuItem'),
                              icon: <Trash2 />,
                              onSelect: () => {
                                void confirmDelete(quickExec.name, () => t('automation.deleteImpactNone'), async () => {
                                  await quickExecsApi.delete(quickExec.id);
                                  if (runningQE?.id === quickExec.id) setRunningQE(null);
                                  setSelectedQuickExecId(null);
                                  refetchQE();
                                });
                              },
                            },
                          }}
                          onClose={() => guardOpenForms(() => setSelectedQuickExecId(null))}
                        />
                      ) : (
                      <div className="qp-card-header">
                        <div className="qp-card-identity">
                          <span className="qp-card-icon">{quickExec.icon}</span>
                          <span className="qp-card-name">{quickExec.name}</span>
                        </div>
                        <div className="qp-card-head-controls">
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            data-active={quickExec.pinned}
                            onClick={togglePin}
                            title={quickExec.pinned ? t('wf.unpin') : t('wf.pin')}
                            aria-pressed={quickExec.pinned}
                            aria-label={pinLabel}
                          >
                            <Star size={14} fill={quickExec.pinned ? 'currentColor' : 'none'} />
                          </button>
                          <CopyIdPill id={quickExec.id} title={t('automation.copyId', quickExec.name)} />
                        </div>
                      </div>
                      )}
                      {quickExec.description && <p className="qp-card-desc">{quickExec.description}</p>}
                      {/* The notice shows the line of a command that waits. */}
                      {!waiting && <div className="qe-command-preview">
                        {isDetail ? (
                          <code className="qe-command-line" title={commandPreview}>{commandPreview}</code>
                        ) : (
                          <>
                            <code>{quickExec.command}</code>
                            {quickExec.args.map((argument, index) => <code key={index}>{argument}</code>)}
                          </>
                        )}
                      </div>}
                      {waiting && (
                        <PendingActivationNotice
                          items={[{
                            id: quickExec.id, name: quickExec.name, program: waiting.program,
                            command: quickExec.command, args: quickExec.args, exec: quickExec,
                            blocked: waiting.blocked ?? null, stale: waiting.stale ? waiting.message : null,
                          }]}
                          onActivated={refetchQE}
                          onRefresh={refetchQE}
                        />
                      )}
                      {!isDetail && <div className="qp-card-meta">{meta}</div>}
                      {/* KT-1898 — the open Quick Exec's actions are in its header; a list card keeps its tools, without Delete. */}
                      {!isDetail && <div className="qp-card-footer">
                        <div className="qp-card-tools">
                          <button className="wf-icon-btn qp-card-tool-btn" onClick={() => setEditingQE(quickExec)} aria-label={t('qe.edit')} title={t('qe.edit')}>
                            <Eye size={12} />
                          </button>
                          <button
                            className="wf-icon-btn qp-card-tool-btn"
                            aria-label={t('qe.export')}
                            title={t('qe.export')}
                            onClick={() => { void exportQe(); }}
                          >
                            <Download size={12} />
                          </button>
                        </div>
                        <button className="qp-launch-btn" onClick={toggleRun}>
                          <Play size={12} /> {t('qe.run')}
                        </button>
                      </div>}
                      {isOpen && (
                        <div className="qp-launch-form qe-run-form">
                          <h3 className="text-xs font-medium">{t('wf.launchInputTitle')}</h3>
                          {quickExec.variables.filter(variable => (variable.source ?? 'user_input') === 'user_input').map(variable => (
                            <div className="qp-launch-field" key={variable.name}>
                              <label className="qp-launch-label">
                                {variable.label || variable.name}{variable.required && ' *'}
                              </label>
                              <PromptVariableInput
                                variable={variable}
                                value={promptVariableEffectiveValue(variable, runVarsQE[variable.name])}
                                onChange={value => setRunVarsQE(current => ({ ...current, [variable.name]: value }))}
                              />
                            </div>
                          ))}
                          {quickExec.variables.some(variable => (variable.source ?? 'user_input') !== 'user_input') && (
                            <ProvidedVariablesPreview
                              variables={quickExec.variables.filter(variable => (variable.source ?? 'user_input') !== 'user_input')}
                              projectId={quickExec.project_id}
                              values={runVarsQE}
                              onValueChange={(name, value) => setRunVarsQE(previous => {
                                const next = { ...previous };
                                if (value === undefined) delete next[name];
                                else next[name] = value;
                                return next;
                              })}
                            />
                          )}
                          {quickExec.variables.length > 0 && (
                            <Button
                              variant="primary"
                              className="qp-launch-go-btn"
                              icon={runQEState.busy ? <Loader2 size={14} className="spin" /> : <Play size={14} />}
                              disabled={runQEState.busy || quickExec.variables.some(variable => (variable.source ?? 'user_input') === 'user_input' && variable.required && !promptVariableEffectiveValue(variable, runVarsQE[variable.name]).trim())}
                              onClick={() => void handleRunQE(quickExec)}
                            >
                              {t('qe.run')}
                            </Button>
                          )}
                          {(runQEState.busy || runQEState.error || runQEState.data !== null) && (
                            runQEState.runId ? <RunStatusCard runId={runQEState.runId} /> : (
                              <RunStatusCard model={{
                                id: quickExec.id,
                                kind: 'quick_exec',
                                status: runQEState.busy ? 'running' : runQEState.error ? 'failed' : 'success',
                                durationMs: runQEState.durationMs,
                                result: runQEState.data,
                                diagnostic: runQEState.error,
                                freshness: 'unavailable',
                              }} />
                            )
                          )}
                        </div>
                      )}
                    </div>
                    {selectedQuickExecId === quickExec.id && (
                      <div className="automation-direct-editor">
                        <QuickExecForm
                          editExec={quickExec}
                          projects={projects}
                          onSave={handleSaveQE}
                          onStale={refetchQE}
                          onCancel={() => setSelectedQuickExecId(null)}
                        />
                      </div>
                    )}
                    </Fragment>
                  );
                })}
              </div>
            )
          )}
        </div>
      )}

      {/* ═══ SKILLS TAB (KT-914) ═══
          A skill is opened, never launched. */}
      {tab === 'skills' && (
        <div>
          {showCreateSkill || editingSkill ? (
            <SkillForm
              key={editingSkill?.id ?? 'new'}
              {...(editingSkill ? { editSkill: editingSkill } : {})}
              projects={projects}
              initialProjectId={projects.some(project => project.id === automationProjectFilter) ? automationProjectFilter : null}
              onSave={handleSaveSkill}
              onCancel={() => { setShowCreateSkill(false); setEditingSkill(null); }}
            />
          ) : selectedSkill && selectedSkillEntry ? (
            selectedSkillEntry.repository ? (
              <RepositorySkillSheet
                key={selectedSkill.id}
                skill={selectedSkill}
                repository={selectedSkillEntry.repository}
                usedBy={projects.filter(project => selectedSkillEntry.projectIds.includes(project.id))}
                pinned={skillFavorites.has(selectedSkill.id)}
                onTogglePinned={() => toggleSkillFavorite(selectedSkill.id)}
              />
            ) : (
              <SkillSheet
                key={selectedSkill.id}
                skill={selectedSkill}
                projects={liveProjects}
                usedBy={liveProjects.filter(project => selectedSkillEntry.projectIds.includes(project.id))}
                pinned={skillFavorites.has(selectedSkill.id)}
                onTogglePinned={() => toggleSkillFavorite(selectedSkill.id)}
                security={<SkillSecuritySection skillId={selectedSkill.id} refreshKey={selectedSkill.content} />}
                onToggleAttached={(projectId, attached) => toggleSkillAttached(projectId, selectedSkill.id, attached)}
                autoActivation={{
                  enabled: !disabledAutoSkills.has(selectedSkill.id),
                  onToggle: () => { void toggleAutoActivation(selectedSkill.id); },
                }}
                onError={message => toastProp?.(message, 'error')}
                onRestored={() => { refetchSkills(); }}
                {...(selectedSkill.is_builtin ? {} : {
                  onEdit: () => setEditingSkill(selectedSkill),
                  onDelete: async () => {
                    await skillsApi.delete(selectedSkill.id);
                    setSelectedSkillId(null);
                    refetchSkills();
                  },
                })}
              />
            )
          ) : skillEntries.length === 0 ? null : (
            <div className="qp-list">
              {skillGroups.map(({ group, items }) => (
                <section key={group} className="skill-group" data-skill-group={group} aria-label={t(skillGroupLabelKey(group))}>
                  <h3 className="skill-group-title">
                    {t(skillGroupLabelKey(group))} <span>{items.length}</span>
                  </h3>
                  {items.map(renderSkillCard)}
                </section>
              ))}
              {availableSkillEntries.length > 0 && (
                <div className="skill-available" data-group="skills:available">
                  <button
                    type="button"
                    className="automation-group-header"
                    aria-expanded={availableSkillsOpen || searching}
                    onClick={toggleAvailableSkills}
                  >
                    <ChevronRight size={10} className="disc-chevron" data-expanded={availableSkillsOpen || searching} aria-hidden="true" />
                    <span className="automation-group-name">{t('automation.skill.availableToggle', availableSkillEntries.length)}</span>
                  </button>
                  {(availableSkillsOpen || searching) && availableSkillEntries.map(renderSkillCard)}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* ═══ PROFILES TAB (KT-1924) ═══ one detail, one form for create and edit. */}
      {tab === 'profiles' && (
        <div>
          {showCreateProfile || editingProfile ? (
            <ProfileForm
              key={editingProfile?.id ?? 'new'}
              {...(editingProfile ? { editProfile: editingProfile } : {})}
              installedAgents={installedAgentTypes ?? []}
              {...(agentStates === undefined ? {} : { agentStates })}
              onSave={handleSaveProfile}
              onSavePersonaName={handleSaveProfilePersonaName}
              onCancel={() => { setShowCreateProfile(false); setEditingProfile(null); }}
            />
          ) : selectedProfile ? (
            <ProfileSheet
              key={selectedProfile.id}
              profile={selectedProfile}
              projects={liveProjects}
              pinned={instructionFavorites.profiles.has(selectedProfile.id)}
              onTogglePinned={() => toggleInstructionFavorite('profiles', selectedProfile.id)}
              onEdit={() => setEditingProfile(selectedProfile)}
              onSetDefault={setProjectDefaultProfile}
              onError={message => toastProp?.(message, 'error')}
              {...(installedAgentTypes === undefined ? {} : { installedAgents: installedAgentTypes })}
              {...(agentStates === undefined ? {} : { agentStates })}
              {...(selectedProfile.is_builtin ? {} : {
                onDelete: async () => {
                  await profilesApi.delete(selectedProfile.id);
                  setSelectedProfileId(null);
                  refetchProfiles();
                  window.dispatchEvent(new CustomEvent('kronn:profiles-changed'));
                },
              })}
            />
          ) : null}
        </div>
      )}

      {/* ═══ DIRECTIVES TAB (KT-1924) ═══ */}
      {tab === 'directives' && (
        <div>
          {showCreateDirective || editingDirective ? (
            <DirectiveForm
              key={editingDirective?.id ?? 'new'}
              {...(editingDirective ? { editDirective: editingDirective } : {})}
              onSave={handleSaveDirective}
              onCancel={() => { setShowCreateDirective(false); setEditingDirective(null); }}
            />
          ) : selectedDirective ? (
            <DirectiveSheet
              key={selectedDirective.id}
              directive={selectedDirective}
              catalog={directivesCatalog ?? []}
              pinned={instructionFavorites.directives.has(selectedDirective.id)}
              onTogglePinned={() => toggleInstructionFavorite('directives', selectedDirective.id)}
              onError={message => toastProp?.(message, 'error')}
              {...(selectedDirective.is_builtin ? {} : {
                onEdit: () => setEditingDirective(selectedDirective),
                onDelete: async () => {
                  await directivesApi.delete(selectedDirective.id);
                  setSelectedDirectiveId(null);
                  refetchDirectives();
                },
              })}
            />
          ) : null}
        </div>
      )}

      {/* 0.6.0 UX pass — Workflow launch modal.
          Affiché quand l'user clique "Lancer" sur un workflow déclarant
          des variables manuelles. Mêmes patterns visuels que l'import
          modal pour l'unité d'expérience. Required-but-empty bloque
          submit (gardé en frontend pour feedback instant + le backend
          revalide). Supporte Enter pour valider quand 1 seule var. */}
      {launchingWorkflow && (
        <div
          className="wf-import-modal-backdrop"
          onClick={() => !launchingWorkflow.submitting && setLaunchingWorkflow(null)}
        >
          <div className="wf-import-modal" onClick={(e) => e.stopPropagation()}>
            <div className="flex-row gap-3 mb-4">
              <Play size={16} />
              <h3 className="text-lg font-semibold flex-1" style={{ margin: 0 }}>
                {t('wf.launchModalTitle').replace('{name}', launchingWorkflow.workflow.name)}
              </h3>
              <button
                aria-label={t('common.close')}
                className="wf-icon-btn"
                onClick={() => setLaunchingWorkflow(null)}
                disabled={launchingWorkflow.submitting}
              ><X size={12} /></button>
            </div>
            <p className="text-xs text-muted mb-4">{t('wf.launchModalHint')}</p>
            {(() => {
              const declared = launchingWorkflow.workflow.variables ?? [];
              const manual = declared.filter(v => (v.source ?? 'user_input') === 'user_input');
              const provided = declared.filter(v => (v.source ?? 'user_input') !== 'user_input');
              return <>
              {manual.length > 0 && <h3 className="text-xs font-medium mb-2">{t('wf.launchInputsTitle')}</h3>}
              {manual.map((v, idx) => {
              const required = v.required ?? true;
              return (
                <div key={v.name} className="qp-launch-field mb-3">
                  <label className="qp-launch-label">
                    {v.label || v.name}
                    {required && <span className="text-error" style={{ marginLeft: 4 }}>*</span>}
                  </label>
                  <PromptVariableInput
                    variable={v}
                    value={promptVariableEffectiveValue(v, launchingWorkflow.values[v.name])}
                    onChange={value => setLaunchingWorkflow(prev => prev ? {
                      ...prev,
                      values: { ...prev.values, [v.name]: value },
                      error: null,
                    } : prev)}
                    autoFocus={idx === 0}
                    disabled={launchingWorkflow.submitting}
                    onEnter={() => {
                      if (!launchingWorkflow.submitting) {
                        const submitBtn = document.querySelector<HTMLButtonElement>('.wf-import-modal .wf-launch-submit-btn');
                        submitBtn?.click();
                      }
                    }}
                  />
                  {v.description && (
                    <p className="text-2xs text-ghost mt-1" style={{ margin: '2px 0 0' }}>{v.description}</p>
                  )}
                </div>
              );
              })}
              {provided.length > 0 && (
                <ProvidedVariablesPreview
                  variables={provided}
                  projectId={launchingWorkflow.workflow.project_id}
                  values={launchingWorkflow.values}
                  disabled={launchingWorkflow.submitting}
                  onValueChange={(name, value) => setLaunchingWorkflow(previous => {
                    if (!previous) return previous;
                    const values = { ...previous.values };
                    if (value === undefined) delete values[name];
                    else values[name] = value;
                    return { ...previous, values, error: null };
                  })}
                />
              )}
              </>;
            })()}
            {launchingWorkflow.error && (
              <div className="text-xs text-error mb-3">{launchingWorkflow.error}</div>
            )}
            <div className="flex-row gap-3 mt-4">
              <span className="flex-1" />
              <button
                className="wf-small-btn"
                onClick={() => setLaunchingWorkflow(null)}
                disabled={launchingWorkflow.submitting}
              >{t('imp.cancel')}</button>
              <button
                className="wf-small-btn wf-small-btn-accent wf-launch-submit-btn"
                disabled={launchingWorkflow.submitting}
                onClick={async () => {
                  // Validate required vars are filled.
                  const vars = launchingWorkflow.workflow.variables ?? [];
                  const missing = vars
                    .filter(v => (v.source ?? 'user_input') === 'user_input'
                      && (v.required ?? true) && !promptVariableEffectiveValue(v, launchingWorkflow.values[v.name]).trim())
                    .map(v => v.label || v.name);
                  if (missing.length > 0) {
                    setLaunchingWorkflow(prev => prev ? {
                      ...prev,
                      error: tp('wf.launchModalRequired', missing.length, missing.join(', ')),
                    } : prev);
                    return;
                  }
                  // Validate declared patterns HERE — the backend enforces
                  // them at trigger time, but by then the modal has closed
                  // (0.8.5 immediate-close) and its rejection was invisible.
                  // Bounded: a pathological pattern (catastrophic backtracking)
                  // or a huge value could freeze the UI — past these sizes we
                  // skip the local check and let the backend be the authority.
                  const badPattern = vars.find(v => {
                    const val = promptVariableEffectiveValue(v, launchingWorkflow.values[v.name]).trim();
                    if (!v.pattern || !val) return false;
                    if (v.pattern.length > 200 || val.length > 512) return false;
                    try { return !new RegExp(`^(?:${v.pattern})$`).test(val); }
                    catch { return false; } // invalid regex → let the backend decide
                  });
                  if (badPattern) {
                    setLaunchingWorkflow(prev => prev ? {
                      ...prev,
                      error: t('wf.launchModalPattern')
                        .replace('{name}', badPattern.label || badPattern.name)
                        .replace('{pattern}', badPattern.pattern ?? ''),
                    } : prev);
                    return;
                  }
                  // 0.8.5 — close the modal IMMEDIATELY after validation
                  // passes. Pre-fix the modal awaited `fireTrigger(...)`
                  // which only resolves when the SSE stream completes
                  // (i.e. the whole run is done) — so the launch box
                  // stayed open for the entire workflow duration, often
                  // tens of minutes. The live progress view (`liveRun`)
                  // takes over rendering once `fireTrigger` fires.
                  const wfId = launchingWorkflow.workflow.id;
                  const vals = launchingWorkflow.values;
                  setLaunchingWorkflow(null);
                  fireTrigger(wfId, vals).catch(e => {
                    // Failure path: the live-run pane surfaces the error;
                    // we just log here so the warning still hits devtools.
                    console.warn('Launch failed:', e);
                  });
                }}
              >
                {launchingWorkflow.submitting
                  ? <Loader2 size={10} className="spin" />
                  : <Play size={10} />}
                {t('wf.launchModalGo')}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Shared Import drawer (workflow, QP, QA, or QE).
          2-step flow : (1) drop / pick file → preview rendered + project
          dropdown ; (2) confirm → POST → refetch + close.
          Modal-style overlay so the user is focused on the operation. */}
      {/* KT-2329 — the shared Dialog: named by its title, focus kept inside, Escape and the
          scrim close it, except while it imports. */}
      {importing && (
        <Dialog
          open
          onClose={() => { if (!importingSubmit) setImporting(null); }}
          title={importing.kind === null
            ? t('imp.globalTitle')
            : importing.kind === 'workflow'
            ? t(importing.updateCopy ? 'imp.updateTitle' : 'imp.workflowTitle')
            : importing.kind === 'qp'
              ? t('imp.qpTitle')
              : importing.kind === 'qa'
                ? t('imp.qaTitle')
                : t('imp.qeTitle')}
          className="wf-import-dialog"
        >

            {!importing.content ? (
              <ImportDropzone
                validateParsed={(parsed) => {
                  const detection = detectAutomationImport(parsed);
                  if (detection.ok) return null;
                  return t(detection.reason === 'ambiguous'
                    ? 'imp.errorAmbiguousExport'
                    : 'imp.errorInvalidExport');
                }}
                embedded
                onFile={(content, parsed) => {
                  const detection = detectAutomationImport(parsed);
                  if (!detection.ok) return;
                  if (detection.kind === 'workflow') {
                    setImportSkillPreview(null);
                    setImportSkillChoices([]);
                    setImportConnectionPicks({});
                    setImporting({
                      targetProjectId: importing.targetProjectId,
                      kind: detection.kind,
                      content,
                      preview: workflowImportPreview(parsed),
                    });
                  } else if (detection.kind === 'qp') {
                    const env = parsed as { quick_prompt?: { name?: string; variables?: unknown[] } };
                    setImporting({
                      targetProjectId: importing.targetProjectId,
                      kind: detection.kind,
                      content,
                      preview: {
                        name: env.quick_prompt?.name ?? '?',
                        qpVarsCount: env.quick_prompt?.variables?.length ?? 0,
                      },
                    });
                  } else if (detection.kind === 'qa') {
                    const env = parsed as { quick_api?: { name?: string; variables?: unknown[] } };
                    setImporting({
                      targetProjectId: importing.targetProjectId,
                      kind: detection.kind,
                      content,
                      preview: {
                        name: env.quick_api?.name ?? '?',
                        qpVarsCount: env.quick_api?.variables?.length ?? 0,
                      },
                    });
                  } else {
                    const env = parsed as { quick_exec?: { name?: string; variables?: unknown[] } };
                    setImporting({
                      targetProjectId: importing.targetProjectId,
                      kind: detection.kind,
                      content,
                      preview: {
                        name: env.quick_exec?.name ?? '?',
                        qpVarsCount: env.quick_exec?.variables?.length ?? 0,
                      },
                    });
                  }
                }}
              />
            ) : importing.done ? (
              <>
                {importing.done.length > 0 && <ConnectionImportFollowUps notes={importing.done} t={t} />}
                <ImportDropped items={importing.dropped ?? []} />
                <div className="flex-row gap-3 mt-6">
                  <span className="flex-1" />
                  <button className="wf-small-btn wf-small-btn-accent" onClick={() => setImporting(null)}>
                    {t('common.close')}
                  </button>
                </div>
              </>
            ) : (
              <>
                <div className="wf-import-preview">
                  <div className="text-sm">
                    <span className="text-muted">{t('imp.previewLabel', t('imp.previewName'))}</span>{' '}
                    <strong>{importing.preview.name}</strong>
                  </div>
                  {importNameTaken && (
                    <div className="wf-import-name-taken" role="note" data-testid="import-name-taken">
                      <p className="text-sm"><AlertTriangle size={12} aria-hidden="true" /> {t(IMPORT_NAME_TAKEN[importing.kind ?? 'workflow'])}</p>
                      <label className="wf-label" htmlFor="wf-import-name">{t(IMPORT_NAME_LABEL[importing.kind ?? 'workflow'])}</label>
                      <input
                        id="wf-import-name"
                        className="wf-input"
                        value={importing.importName ?? suggestedImportName}
                        onChange={event => setImporting({ ...importing, importName: event.target.value })}
                        disabled={importingSubmit}
                        aria-invalid={typedImportNameTaken || undefined}
                        aria-describedby={typedImportNameTaken ? 'wf-import-name-error' : undefined}
                      />
                      {typedImportNameTaken && (
                        <p id="wf-import-name-error" className="text-sm wf-import-name-error" role="alert" data-testid="import-name-still-taken">
                          {t('imp.importNameStillTaken')}
                        </p>
                      )}
                    </div>
                  )}
                  {importing.kind === 'workflow' && (
                    <>
                      <div className="text-sm">
                        <span className="text-muted">{t('imp.previewLabel', t('imp.previewSteps'))}</span>{' '}
                        {importing.preview.stepCount}
                      </div>
                      {(importing.preview.qpVarsCount ?? 0) > 0 && (
                        <div className="text-sm">
                          <span className="text-muted">{t('imp.previewLabel', t('imp.previewBundledQps'))}</span>{' '}
                          {importing.preview.qpVarsCount}
                        </div>
                      )}
                      {importing.preview.triggerKind && (
                        <div className="text-sm">
                          <span className="text-muted">{t('imp.previewLabel', t('imp.previewTrigger'))}</span>{' '}
                          {triggerKindLabel(t, importing.preview.triggerKind)}
                          {importing.preview.triggerSchedule && <> — <code>{importing.preview.triggerSchedule}</code></>}
                        </div>
                      )}
                      {((importing.preview.execSteps ?? 0) > 0 || (importing.preview.execAllowlist?.length ?? 0) > 0) && (
                        <div className="text-sm">
                          <span className="text-muted">{t('imp.previewLabel', t('imp.previewExec'))}</span>{' '}
                          {importing.preview.execSteps ?? 0}
                          {(importing.preview.execAllowlist?.length ?? 0) > 0 && (
                            <> — <code>{importing.preview.execAllowlist?.join(', ')}</code></>
                          )}
                        </div>
                      )}
                      {importCopy && (
                        <ImportCopyChoice
                          copy={importCopy}
                          chosen={!importing.updateCopy}
                          update={importUpdates}
                          onUpdate={update => setImporting({ ...importing, addCopy: !update, replaceConfirmed: false })}
                          confirm={importToConfirm}
                          confirmed={!!importing.replaceConfirmed}
                          onConfirm={replaceConfirmed => setImporting({ ...importing, replaceConfirmed })}
                          disabled={importingSubmit}
                        />
                      )}
                      {importSkills && (
                        <ImportDataChoices
                          data={importUpdates ? importSkills.data : []}
                          empty={importSkills.empty_data}
                          picks={importing.dataPicks ?? {}}
                          onPick={dataPicks => setImporting({ ...importing, dataPicks })}
                          disabled={importingSubmit}
                        />
                      )}
                      {importSkills?.page_runtime_left_out && <p className="conn-import-hint" role="note">{t('imp.runtimeLeftOut')}</p>}
                      {importSkills && (
                        <SkillImportDecisions
                          decisions={importSkills.skills}
                          bindings={importSkills.bindings}
                          missing={importSkills.missing_skills}
                          choices={importSkillChoices}
                          onChoose={setImportSkillChoices}
                          disabled={importingSubmit}
                          t={t}
                        />
                      )}
                      <ConnectionImportRows
                        needs={importConnections}
                        picks={importConnectionPicks}
                        onPick={setImportConnectionPicks}
                        disabled={importingSubmit}
                        t={t}
                      />
                      <ImportScriptFiles content={importing.content} projectId={importTargetProject} />
                      {(importSkills?.pasted_ids_replaced ?? 0) > 0 && (
                        <p className="text-sm text-muted mt-4" role="note" data-testid="import-pasted-ids">
                          {tp('imp.pastedIds', importSkills?.pasted_ids_replaced ?? 0)}
                        </p>
                      )}
                      <p className="text-sm text-muted mt-4" role="note" data-testid="import-disabled-note">
                        {t(importUpdates ? 'imp.workflowUpdateNote' : 'imp.workflowDisabledNote')}
                      </p>
                    </>
                  )}
                  {(importing.kind === 'qp' || importing.kind === 'qa' || importing.kind === 'qe')
                    && (importing.preview.qpVarsCount ?? 0) > 0 && (
                    <div className="text-sm">
                      <span className="text-muted">{t('imp.previewLabel', t('imp.previewVars'))}</span>{' '}
                      {importing.preview.qpVarsCount}
                    </div>
                  )}
                </div>

                <KeptFieldsNote content={importing.content} className="wf-import-redacted mt-4" />
                {(() => {
                  const masked = redactedFieldsIn(importing.content);
                  if (!masked.length) return null;
                  return (
                    <div className="wf-import-redacted mt-4" role="note" data-testid="import-redacted-fields">
                      <strong>{t('imp.redactedTitle')}</strong>
                      <p className="text-sm text-muted">{t('imp.redactedHint')}</p>
                      <ul className="text-sm">
                        {masked.map(field => (
                          <li key={`${field.kind}:${field.resource_id}:${field.field}:${field.line ?? ''}`} title={field.field}>{describeRedacted(field, t)}</li>
                        ))}
                      </ul>
                    </div>
                  );
                })()}

                {/* An update rewrites the copy in its own project, from its own file. */}
                {importing.updateCopy ? (
                  <p className="text-sm mt-4" data-testid="import-update-project">
                    <span className="text-muted">{t('imp.updateProject')}:</span>{' '}
                    <strong>{projects.find(p => p.id === importing.targetProjectId)?.name ?? importing.targetProjectId}</strong>
                  </p>
                ) : (
                  <>
                    <label className="wf-label mt-4">{t('imp.targetProject')}</label>
                    <select
                      aria-label={t('imp.targetProject')}
                      className="wf-select text-sm"
                      value={importing.targetProjectId}
                      onChange={(e) => setImporting(withOptionalField(
                        { ...importing, targetProjectId: e.target.value, addCopy: false, replaceConfirmed: false, dataPicks: {} }, 'failure', undefined))}
                      disabled={importingSubmit}
                    >
                      <option value="">— {t('imp.noProject')} —</option>
                      {projects.map((p) => (
                        <option key={p.id} value={p.id}>{p.name}</option>
                      ))}
                    </select>
                  </>
                )}

                <ImportReadmeNote content={importing.content} className="wf-field-hint mt-4" />
                {importFailure && (
                  <div className="mt-4">
                    <SaveError failure={importFailure} />
                  </div>
                )}
                <div className="flex-row gap-3 mt-6">
                  {!importing.updateCopy && (
                    <button
                      className="wf-small-btn"
                      onClick={() => setImporting({ kind: null, content: '', preview: { name: '' }, targetProjectId: importing.targetProjectId })}
                      disabled={importingSubmit}
                    >
                      {t('imp.pickAnother')}
                    </button>
                  )}
                  <span className="flex-1" />
                  <button
                    className="wf-small-btn"
                    onClick={() => setImporting(null)}
                    disabled={importingSubmit}
                  >
                    {t('imp.cancel')}
                  </button>
                  <button
                    className="wf-small-btn wf-small-btn-accent"
                    disabled={importingSubmit || typedImportNameTaken || (importing.kind === 'workflow' && !currentPreview)
                      || (importToConfirm && !importing.replaceConfirmed)
                      || (importUpdates && dataPending(importSkills?.data ?? [], importing.dataPicks ?? {}))}
                    onClick={() => { void confirmImport(); }}
                  >
                    {importingSubmit ? <Loader2 size={10} className="spin" /> : <Upload size={10} />}
                    {t(importing.kind === 'workflow' && connectionsPending(importConnections, importConnectionPicks)
                      ? 'pages.import.confirmWithSetup'
                      : importUpdates ? 'imp.updateCopy' : 'imp.confirm')}
                  </button>
                </div>
              </>
            )}
        </Dialog>
      )}
      </section>
      {confirmDialog}
      {exportDialog}
    </div>
  );
}

// Memoized so the Dashboard's polls do not re-render the whole page (KT-1148).
export const WorkflowsPage = memo(WorkflowsPageView);
