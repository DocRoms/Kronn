import { createContext, useContext, type ReactNode, Fragment, useState, useRef, useEffect, useLayoutEffect, useCallback, useMemo, useDeferredValue } from 'react';
import type { MediaRetry } from '../lib/mediaRunResult';
import { workflowExecLines } from '../lib/agentExecLines';
import { projectPath, type ProjectLocation, type SettingsIntent } from '../lib/routes';
import { newTabClickProps } from '../lib/newTabNavigation';
import './DiscussionsPage.css';
import { useTurnLogs } from '../hooks/useTurnLogs';
import { MessageBubble } from '../components/MessageBubble';
import { QuestionAddressReveal } from '../components/QuestionLinks';
import { MessageCompactContext, MessageFoldContext } from '../components/messageKinds';
import {
  DebateLaunchingMessage,
  DebateStreamMessage,
  PendingAgentReplyMessage,
  QueuedMessages,
  StreamingAgentReplyMessage,
} from '../components/MessageVariants';
import { BREAKPOINTS } from '../styles/designTokens';
import { DiscussionNote } from '../components/DiscussionNote';
import { ThreadNotices } from '../components/ThreadNotices';
import { Notice } from '../components/ui/Notice';
import { WorkflowStepActivityBubble } from '../components/WorkflowStepActivityBubble';
import { ImportantMessagesBar } from '../components/ImportantMessageCard';
import { ImportantMessageForm } from '../components/ImportantMessageForm';
import { submitImportantMessage } from '../lib/submitImportantMessage';
import { refreshImportantMessages } from '../lib/importantMessages';
import { supersededActivationCards } from '../lib/activationCard';
import { useTranscriptWindow } from '../hooks/useTranscriptWindow';
import { pinScrollTarget } from '../lib/pinScrollTarget';
import { QuestionRevealContext, QuestionRoomContext, questionCardSelector, type RevealQuestion } from '../lib/questionReveal';
import { preparePublication } from '../lib/importantPublication';
import { unseenBasis } from '../lib/discussionUiUtils';
import { ToolCallsGroup } from '../components/ToolCallsGroup';
import { MessageDateSeparator } from '../components/MessageDateSeparator';
import { groupMessagesWithToolFold } from '../lib/discussionMessageGrouping';
import {
  foldOrchestrationRuns, isOrchestrationMessage, markWorkerEndNoticesSeen, nextExecutionLinksPoll,
  resolvedNotices, resolvedQuotaEscalations, type ExecutionLinksPoll,
} from '../lib/orchestrationFold';
import { OrchestrationFoldMarker } from '../components/OrchestrationFoldMarker';
import { localCalendarDayKey } from '../lib/discussionDates';
import { ChatInput } from '../components/ChatInput';
import { discussions as discussionsApi, discussionActions as discussionActionsApi, projects as projectsApi, skills as skillsApi, profiles as profilesApi, directives as directivesApi, contacts as contactsApi, workflows as workflowsApi, quickPrompts as quickPromptsApi, planning as planningApi, orchestration as orchestrationApi, externalApi as externalApiConnections, comfyui as comfyuiApi, runsApi, publicationCredentials } from '../lib/api';
import type { ExternalApiConnectionView } from '../lib/api';
import { agentLevel, someAgentFull } from '../lib/accessRows';
import { requiresFullAccessToRun, supportsAccessLevel } from '../lib/agentFullAccess';
import { useRoomAccess } from '../hooks/useRoomAccess';
import { GitPanel } from '../components/GitPanel';
import { TerminalPanel } from '../components/TerminalPanel';
import { DiscussionPlanPanel } from '../components/DiscussionPlanPanel';
import type { ExecutionDecision } from '../components/ExecutionDecisionBar';
import { DiscussionSettingsPanel } from '../components/DiscussionSettingsPanel';
import { DiscussionNotesPanel } from '../components/DiscussionNotesPanel';
import { DiscussionAssetsPanel } from '../components/DiscussionAssetsPanel';
import { InlineMediaBatch } from '../components/InlineMediaBatch';
import { mediaBatchOf, mediaRunDetails } from '../lib/mediaRunResult';
import { InlineMediaJob } from '../components/InlineMediaJob';
import { BatchComparePanel } from '../components/BatchComparePanel';
import { TestModeModal } from '../components/TestModeModal';
import type { TestModeBlocker } from '../types/extensions';
import { DetailSidePanel } from '../components/detailPanels';
import { AccessPanel } from '../components/AccessPanel';
import { DiscussionAccessPendingBadge } from '../components/DiscussionScope';
import { ChatHeader } from '../components/ChatHeader';
import { DiscussionSidebar } from '../components/DiscussionSidebar';
import { CollectionSidebarRail, type CollectionLoadState } from '../components/CollectionShell';
import { NewRoomAccessGate } from '../components/AccessLevel';
import { NewDiscussionForm } from '../components/NewDiscussionForm';
import type { NewDiscConfig } from '../components/NewDiscussionForm';
import { AgentQuestionForm } from '../components/AgentQuestionForm';
import { useCustomApiHelperIds } from '../components/assistantConversation';
import { parseAgentQuestions } from '../lib/agent-question-parse';
import { isLocalizedRefusal, localizedRefusal, storedLocaleRefusal, userError } from '../lib/userError';
import { contactAddress, type ListedContact } from '../lib/contactTransport';
import { isStrongDeclined } from '../lib/strongConfirm';
import { contactNames, isContactInvite, readableAgentName } from '../lib/sharedDiscussions';
import { launchRefusal } from '../lib/agentLaunch';
import { archiveDiscussionWithUndo } from '../lib/archiveDiscussion';
import { getDeployedVersion, setDeployedVersion } from '../lib/qp-improver-banner';
import { sanitizeQpImproverPayload } from '../lib/qp-improver-sanitize';
import type { Project, AgentDetection, AgentReadiness, Discussion, DiscussionDetail, DiscussionMessage, MessageChannel, AgentType, AgentsConfig, Skill, AgentProfile, Directive, McpConfigDisplay, McpIncompatibility, Contact, FormerRooms, WsMessage, ContextFile, BatchRunSummary, DiscussionPlan, ProposalListResponse, MessageSearchHit, MessageTarget, ParticipantView, DiscussionAction, SharedRun, QuickPrompt } from '../types/generated';
import { useWebSocket } from '../hooks/useWebSocket';
import { useStableCallback } from '../hooks/useStableCallback';
import { useQpChain } from '../hooks/useQpChain';
import { useValidationState } from '../hooks/useValidationState';
import { validationBanner } from '../lib/validationBanner';
import { useMessageQueue, type QueuedMessage, type QueuedMessageControl } from '../hooks/useMessageQueue';
import { useRafBatchedStream } from '../hooks/useRafBatchedStream';
import { buildStreamingFlush } from '../lib/stream-flush';
import { findLastAgentMessage } from '../lib/discussionHelpers';
import { DeletingDiscussions, deleteDiscussions, DiscussionsDeleteRefused } from '../lib/discussionDelete';
import { saveDraft } from '../lib/chat-drafts';
import { clearReplyDraft, loadReplyDraft, saveReplyDraft } from '../lib/chat-reply-drafts';
import { publishMessageSendSettled } from '../lib/messageSendLifecycle';
import { triggerDownload } from '../lib/downloadBlob';
import { buildBatchTriageRows, buildContinuationDraft, type BatchTriageRow } from '../lib/batchTriage';
import { useT } from '../lib/I18nContext';
import { useSustainedFlag } from '../hooks/useSustainedFlag';
import { useKeepBottomOnGrowth } from '../hooks/useKeepBottomOnGrowth';
import { useJumpArrowsResting } from '../hooks/useJumpArrowsResting';
import type { AgentIdentityModel } from '../components/ui/agentIdentityKinds';
import { discussionAgentModel } from '../lib/agentModelResolution';
import { useInContainer } from '../lib/hostContext';
import { AGENT_LABELS, isAgentRestricted as isAgentRestrictedUtil, getProjectGroup, isUsable, isRoomAgentDisabled, isBriefingDisc, isBootstrapDisc, isValidationDisc, isHiddenPath } from '../lib/constants';
import type { ToastFn } from '../hooks/useToast';
import {
  Loader2,
  MessageSquare, AlertTriangle,
  ShieldCheck, Check, Rocket, Play,
  Menu, X, ExternalLink,
  Images,
  NotebookPen,
  GitBranch,
  Terminal,
  Settings,
  ListTodo,
  Download,
  Copy,
  Plus,
} from 'lucide-react';
import { EmptyState } from '../components/ui/EmptyState';
import { useConfirm } from '../components/ui/useConfirm';
import { useIsMobile } from '../hooks/useMediaQuery';
import { useCollectionSidebarOpen } from '../hooks/usePersistentSidebarOpen';
import {
  composerMentions,
  messagesInConversationOrder,
  pendingAgentReplies,
  targetsForCurrentAgent, targetsFromComposerText, draftBelongsToTurn } from '../lib/messageTargets';
import { inertAgentMentions, inertMentionsFor } from '../lib/agentDelegation';
import {
  discussionConnectionId, externalAgentTargets, externalConnectionForDiscussion,
} from '../lib/externalAgentIdentity';
import { safeGetItem, safeSetItem } from '../lib/safeStorage';
import {
  BATCH_CHILD_RUNNING, batchDeleteRefusal, batchDeleteToast, isBatchGone, pruneLiveRuns, stopBatch, withRun,
  withoutRun, type BatchKeptDetails,
} from '../lib/batchDelete';
import { BatchKeptDialog } from '../components/BatchKeptDialog';
import { ApiRequestError } from '../lib/apiRequestError';
import { receiveRunFrame, receiveRunSnapshot, type AgentRunProgressFrame, type ReplyIds } from '../lib/agentRunProgress';

type LoadedDiscussion = Discussion
  & Partial<Pick<DiscussionDetail,
    'active_agent_dispatches'
    | 'active_workflow_steps'
    | 'workflow_step_authors'
    | 'message_targets'
    | 'partial_response'
    | 'default_targets'
    | 'peer_messages'
    | 'relayed_by'
    | 'undelivered'
    | 'not_stored'
    | 'unknown_refusal'
    | 'received_from'
    | 'unknown_origin'
    | 'share_pending'
    | 'host_unknown'
  >>;

type InterruptedStreamState = {
  text: string;
  triggerMessageId: string | null;
  agent: AgentType;
  responseMessageId?: string;
};

// Mirrors DiscussionAttachedRuns' own relist debounce: a burst of
// `shared_run_updated` events for brand-new media jobs collapses into one
// relist instead of one per event.
const MEDIA_JOBS_RELIST_DEBOUNCE_MS = 250;
// How long a WebSocket reconnect lasts before the banner says so (#220).
const REALTIME_BANNER_DELAY_MS = 3000;
// How far above its bottom the thread still counts as « at the bottom ».
const THREAD_AT_BOTTOM_PX = 80;

function newClientMessageId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    crypto.getRandomValues(bytes);
  } else {
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = Math.floor(Math.random() * 256);
    }
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/** KT-1936 — a one-off agent's reply: its mode is not known before the reply
 *  names its model. */
const ONE_OFF_REPLY_MODEL: AgentIdentityModel = { kind: 'providerDefault' };

// A live reply stays next to the turn that requested it, even when other
// turns follow. Only that slot consumes the changing stream and timer.
const StreamingReplyContext = createContext<ReactNode>(null);

function StreamingReplySlot() {
  return useContext(StreamingReplyContext);
}

interface GlobalSearchTarget {
  discussionId: string;
  messageId: string;
  /** An element inside the message to centre instead of the whole row. */
  anchorSelector?: string;
  /** Once centred, the first enabled match inside that element takes the focus. */
  focusSelectors?: readonly string[];
}

export interface DiscussionsPageProps {
  projects: Project[];
  agents: AgentDetection[];
  allDiscussions: Discussion[];
  configLanguage: string | null;
  agentAccess: AgentsConfig | null;
  /** The first read of the list: pending, failed, or absent once answered. */
  loadState?: CollectionLoadState | undefined;
  refetchDiscussions: () => void;
  refetchProjects: () => void;
  onNavigate: (page: string, opts?: { projectId?: string; projectAt?: ProjectLocation; scrollTo?: string; workflowId?: string; quickPromptId?: string; modelTier?: SettingsIntent['modelTier'] }) => void;
  prefill?: { projectId: string; title: string; prompt: string; locked?: boolean } | null;
  initialActiveDiscussionId?: string | null;
  initialMessageId?: string | null;
  /** The decision card the address names (KT-2151), renewed by `addressToken`. */
  questionKey?: string | null;
  onPrefillConsumed?: () => void;
  /** Lets a banner inside DiscussionsPage seed a NewDiscussionForm
   *  prefill on a sibling render — e.g. the post-bootstrap "Start dev
   *  on issue #1" CTA needs to open the new-disc dialog with a
   *  prefilled prompt. Symmetric with the existing path used by the
   *  Projects page audit-validation CTA. */
  onSetDiscPrefill?: (p: { projectId: string; title: string; prompt: string; locked?: boolean }) => void;
  /** Auto-open an existing discussion and trigger agent run (used after full audit) */
  autoRunDiscussionId?: string | null;
  onAutoRunConsumed?: () => void;
  /** Open a specific discussion without triggering agent (e.g. Resume Validation) */
  openDiscussionId?: string | null;
  /** The router's location, new on every navigation — even one that comes
   *  back to the same address, whose key is unchanged. Listed with the
   *  request above so it is renewed each time: the router renders in a
   *  transition, and a request that goes A → B → A may never commit B. */
  addressToken?: object;
  /** The comparison the address names (`/discussions/compare/<runId>`); the
   *  page reports one it opens or closes through `onCompareChange`. */
  compareRunId?: string | null;
  onCompareChange?: (runId: string | null) => void;
  /** Open the Git panel of the addressed discussion on this workspace (an
   *  arrival from Planning). Ack via `onGitWorkspaceConsumed`. */
  gitWorkspaceTarget?: { discussionId: string; workspaceId: string } | null;
  onGitWorkspaceConsumed?: () => void;
  /** KT-1683 — open the Plan panel of the addressed discussion on this task and
   *  its execution card (an arrival from Planning). Ack via `onPlanTaskConsumed`. */
  planTaskRequest?: { discussionId: string; taskId: string } | null;
  onPlanTaskConsumed?: () => void;
  onOpenDiscConsumed?: () => void;
  /** When clicking "📋 N conversations" on a workflow run, the parent passes
   *  the batch run id here. We auto-uncollapse the matching project + batch
   *  group in the sidebar and scroll to it, then ack via onFocusBatchConsumed
   *  so the same id doesn't re-trigger on every render. */
  focusBatchId?: string | null;
  /** A freshly launched QP comparison opens directly in the dedicated
   * comparison workspace instead of landing on only its first child. */
  focusBatchMode?: 'batch' | 'compare';
  onFocusBatchConsumed?: () => void;
  toast: ToastFn;
  // Lifted streaming state (lives in Dashboard, survives page changes)
  sendingMap: Record<string, boolean>;
  setSendingMap: React.Dispatch<React.SetStateAction<Record<string, boolean>>>;
  queuedMap: Record<string, boolean>;
  setQueuedMap: React.Dispatch<React.SetStateAction<Record<string, boolean>>>;
  sendingStartMap: Record<string, number>;
  setSendingStartMap: React.Dispatch<React.SetStateAction<Record<string, number>>>;
  streamingMap: Record<string, string>;
  setStreamingMap: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  /** Watchdog tick (TD-20260504) — call from chunk handlers so the
   *  Dashboard-side stale-stream detector knows the channel is alive. */
  noteStreamTick: (discId: string) => void;
  abortControllers: React.MutableRefObject<Record<string, AbortController>>;
  cleanupStream: (discId: string) => void;
  // Lifted unseen tracking (lives in Dashboard for cross-page visibility)
  markDiscussionSeen: (discId: string, msgCount: number) => void;
  /** 0.8.3 (#277) — bulk-seed every discussion's last-seen counter to
   *  its current `message_count`. Wired to the sidebar "Mark all as
   *  read" button so users can purge accumulated unread backlogs from
   *  pre-feature discussions / archived discs / batch children in one
   *  click. Lives in Dashboard alongside `markDiscussionSeen` so both
   *  use the same `lastSeenMsgCount` state + localStorage entry.
   *  Optional so existing tests that pre-date this feature don't need
   *  to be updated — the sidebar simply hides the button when no
   *  handler is wired. */
  markAllDiscussionsSeen?: () => void;
  onActiveDiscussionChange: (id: string | null) => void;
  lastSeenMsgCount: Record<string, number>;
  mcpConfigs?: McpConfigDisplay[];
  mcpIncompatibilities?: McpIncompatibility[];
  /** 0.8.2 — Bubbles up "open the workflow wizard with this preset
   *  pre-applied" from the validation-complete CTA. The route navigates to
   *  Automation with the preset as an arrival intent. */
  onLaunchWorkflowFromPreset?: (presetId: string, projectId: string) => void;
}

// ─── TTS imports ──
import { speakText, stopTts, pauseTts, resumeTts, isTtsPaused } from '../lib/tts-engine';
import { useListFoldedByWidePanel } from '../lib/widePanel';

// Stable empty array so messages with no attachments keep the same prop
// reference across renders (don't bust MessageBubble's memo).
const EMPTY_ATTACHMENTS: ContextFile[] = [];
const EMPTY_MESSAGES: DiscussionMessage[] = [];

function registerAbortController(
  registry: React.MutableRefObject<Record<string, AbortController>>,
  discussionId: string,
  controller: AbortController,
) {
  registry.current[discussionId] = controller;
}

let ttsWorker: Worker | null = null;
function getTtsWorker(): Worker {
  if (!ttsWorker) {
    ttsWorker = new Worker(
      new URL('../lib/tts-worker.ts', import.meta.url),
      { type: 'module' }
    );
  }
  return ttsWorker;
}

const EMPTY_ACTIONS: DiscussionAction[] = [];
const EMPTY_TARGETS: MessageTarget[] = [];
const EMPTY_NAMES: readonly string[] = [];


/** Briefing, bootstrap and validation rooms drive their own flow with their own calls to action. */
function isSystemDisc(title: string): boolean {
  return isBriefingDisc(title) || isBootstrapDisc(title) || isValidationDisc(title);
}

/** The room's project when it has no audit yet (its context is not loaded into the agent). */
function unauditedProject(discussion: Discussion, projects: Project[]): { projectId: string; hasBriefing: boolean } | null {
  if (!discussion.project_id || isSystemDisc(discussion.title)) return null;
  const project = projects.find(p => p.id === discussion.project_id);
  if (!project) return null;
  const unaudited = project.audit_status === 'NoTemplate'
    || project.audit_status === 'TemplateInstalled'
    || project.audit_status === 'Bootstrapped';
  if (!unaudited) return null;
  return { projectId: project.id, hasBriefing: (project.briefing_notes ?? '').trim().length > 0 };
}

export function DiscussionsPage({
  projects,
  agents,
  allDiscussions,
  configLanguage,
  agentAccess,
  loadState,
  refetchDiscussions,
  refetchProjects,
  onNavigate,
  prefill,
  onPrefillConsumed,
  onSetDiscPrefill,
  autoRunDiscussionId,
  onAutoRunConsumed,
  openDiscussionId,
  addressToken,
  compareRunId = null,
  onCompareChange,
  gitWorkspaceTarget = null,
  onGitWorkspaceConsumed,
  planTaskRequest = null,
  onPlanTaskConsumed,
  onOpenDiscConsumed,
  focusBatchId,
  focusBatchMode = 'batch',
  onFocusBatchConsumed,
  toast,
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
  cleanupStream: cleanupStreamBase,
  markDiscussionSeen,
  markAllDiscussionsSeen,
  onActiveDiscussionChange,
  lastSeenMsgCount,
  initialActiveDiscussionId,
  initialMessageId,
  questionKey = null,
  mcpConfigs = [],
  mcpIncompatibilities = [],
  onLaunchWorkflowFromPreset,
}: DiscussionsPageProps) {
  const { t, locale, tp } = useT();
  const isMobile = useIsMobile();
  // KT-1902 — under the first breakpoint, a message's actions go into its menu.
  const compactMessageActions = useIsMobile(BREAKPOINTS.sm);

  // ─── Internal state ──────────────────────────────────────────────────────
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(() => {
    try { return localStorage.getItem('kronn:sidebarCollapsed') === 'true'; } catch { return false; }
  });
  const [focusCollapsedSidebarRail, setFocusCollapsedSidebarRail] = useState(false);
  // KT-1895 — the deletes started from the list ask through a ConfirmDialog.
  const { confirm: askConfirm, dialog: confirmDialog } = useConfirm();
  const [activeDiscussionId, setActiveDiscussionId] = useState<string | null>(initialActiveDiscussionId ?? null);
  // KT-2343 — the description header is localized in these conversations only.
  const customApiHelperIds = useCustomApiHelperIds();
  // The mobile drawer; the desktop list folds through `sidebarCollapsed`.
  const [sidebarOpen, setSidebarOpen] = useCollectionSidebarOpen(isMobile, activeDiscussionId);
  // KT-1902 — the messages unfolded in the open thread; opening another
  // discussion (or reloading) starts folded again.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const messageFoldStore = useMemo(() => new Set<string>(), [activeDiscussionId]);
  // Async media relists can finish after the user has switched discussions.
  // Keep the current id outside callback closures so a late response can
  // never replace the visible discussion's placeholders.
  const activeDiscussionIdRef = useRef(activeDiscussionId);
  // KT-587 — synced in a layout effect, not during render. A ref written while
  // rendering is what `react-hooks/refs` catches, and it is the same pattern
  // `useWebSocket` already uses for its handlers. Every reader here is an
  // async callback, so it fires long after this has run.
  useLayoutEffect(() => { activeDiscussionIdRef.current = activeDiscussionId; }, [activeDiscussionId]);
  const [showNewDiscussion, setShowNewDiscussion] = useState(false);
  const [newRoomAccess, setNewRoomAccess] = useState<{
    id: string;
    level: NonNullable<NewDiscConfig['accessLevel']>;
    start: () => Promise<void>;
  } | null>(null);
  const [showGitPanel, setShowGitPanel] = useState(false);
  const [showTerminalPanel, setShowTerminalPanel] = useState(false);
  const [initialGitWorkspaceId, setInitialGitWorkspaceId] = useState<string | undefined>();
  const [listFoldedByPanel, showListOverPanel] = useListFoldedByWidePanel();
  const [showPlanPanel, setShowPlanPanel] = useState(false);
  const [planTaskTarget, setPlanTaskTarget] = useState<{ discussionId: string; taskId: string; sequence: number; executionAction?: ExecutionDecision }>();
  const [showSettingsPanel, setShowSettingsPanel] = useState(false);
  // KT-2185 — the room's access (level, agents, projects, requests) is its own view.
  const [showAccessPanel, setShowAccessPanel] = useState(false);
  const [showAssetsPanel, setShowAssetsPanel] = useState(false);
  // KT-580 — the sixth panel, and the one KT-581 existed to make room for.
  const [showNotesPanel, setShowNotesPanel] = useState(false);
  // Bumped when a note is written from the composer, so an open panel shows it
  // without waiting for a reopen.
  const [notesRefresh, setNotesRefresh] = useState(0);
  // KT-619 — the credential that lets THIS person publish a steering card.
  // Held for as long as the page is open and written nowhere: not
  // localStorage, not a URL. Reloading asks again, which is the point.
  const [publicationGrant, setPublicationGrant] = useState('');
  const [assetOpenRequest, setAssetOpenRequest] = useState<{ assetId: string; nonce: number } | null>(null);
  // KT-243 — carries the target run_id of the latest `shared_run_updated` WS
  // event so <DiscussionAttachedRuns> can relist only for a run_id it does
  // not already know (a known run's own card self-hydrates) — this flows
  // through the page's single existing socket subscription instead of
  // opening a second one of its own.

  const [showDiscussionNotes, setShowDiscussionNotes] = useState<boolean>(() => {
    try { return localStorage.getItem('kronn:showDiscussionNotes') !== 'false'; } catch { return true; }
  });
  const toggleDiscussionNotes = useCallback(() => {
    setShowDiscussionNotes(current => {
      const next = !current;
      try { localStorage.setItem('kronn:showDiscussionNotes', String(next)); } catch { /* non-fatal */ }
      return next;
    });
  }, []);
  // Creating a note while notes are hidden would silently drop it out of view.
  // Reveal them so the author sees what they just wrote.
  const revealDiscussionNotes = useCallback(() => {
    setShowDiscussionNotes(true);
    try { localStorage.setItem('kronn:showDiscussionNotes', 'true'); } catch { /* non-fatal */ }
  }, []);
  // KT-1330 — "hide orchestration messages", persisted exactly like "hide notes".
  const [showOrchestrationMessages, setShowOrchestrationMessages] = useState<boolean>(() => {
    try { return localStorage.getItem('kronn:showOrchestrationMessages') !== 'false'; } catch { return true; }
  });
  const toggleOrchestrationMessages = useCallback(() => {
    setShowOrchestrationMessages(current => {
      const next = !current;
      try { localStorage.setItem('kronn:showOrchestrationMessages', String(next)); } catch { /* non-fatal */ }
      return next;
    });
  }, []);
  // Runs of folded orchestration messages the user opened, by first message id.
  const [expandedOrchestrationRuns, setExpandedOrchestrationRuns] = useState<ReadonlySet<string>>(() => new Set());
  const toggleOrchestrationRun = useCallback((runId: string) => {
    setExpandedOrchestrationRuns(current => {
      const next = new Set(current);
      if (!next.delete(runId)) next.add(runId);
      return next;
    });
  }, []);
  const [globalSearchTarget, setGlobalSearchTarget] = useState<GlobalSearchTarget | null>(() =>
    initialActiveDiscussionId && initialMessageId ? { discussionId: initialActiveDiscussionId, messageId: initialMessageId } : null);
  const globalSearchTargetRef = useRef<GlobalSearchTarget | null>(globalSearchTarget);
  const [replyToMessageId, setReplyToMessageId] = useState<string | null>(null);
  // Loaded for the plan panel itself. Its completed/total pair used to be
  // shown in the header button too; the panel shows it, so the switcher does
  // not repeat it — one number, one place.
  const [discussionPlan, setDiscussionPlan] = useState<DiscussionPlan | null>(null);
  const [discussionPlanRoom, setDiscussionPlanRoom] = useState<string | null>(null);
  const [proposalInbox, setProposalInbox] = useState<ProposalListResponse | null>(null);
  const [proposalInboxDiscussionId, setProposalInboxDiscussionId] = useState<string | null>(null);
  // KT-587 — keyed by the discussion they were fetched for, so switching rooms
  // shows nothing rather than the previous room's actions for one render.
  const [loadedActions, setLoadedActions] =
    useState<{ discussionId: string; actions: DiscussionAction[] }>({ discussionId: '', actions: [] });
  // KT-2115 item 24 — the links poll, and when each worker-end notice was first seen here, on
  // one clock: a counter, so a poll sent right after a notice is seen is after it, never a tie.
  const [executionLinksPoll, setExecutionLinksPoll] =
    useState<ExecutionLinksPoll>(() => ({ links: [], fetchedAt: 0, answeredAt: 0, seenAt: new Map() }));
  const noticeSeenAtRef = useRef(new Map<string, number>());
  const pageClockRef = useRef(0);
  const executionDiscussionLinks = executionLinksPoll.links;
  const discussionActions = loadedActions.discussionId === activeDiscussionId
    ? loadedActions.actions
    : EMPTY_ACTIONS;
  const discussionActionsByMessageId = useMemo(() => {
    const byMessage = new Map<string, DiscussionAction[]>();
    discussionActions.forEach(action => {
      const current = byMessage.get(action.source_message_id) ?? [];
      current.push(action);
      byMessage.set(action.source_message_id, current);
    });
    return byMessage;
  }, [discussionActions]);
  const handleDiscussionActionChanged = useCallback((changed: DiscussionAction) => {
    setLoadedActions(current => ({
      ...current,
      actions: current.actions.map(action => action.id === changed.id ? changed : action),
    }));
  }, []);

  // KT-2115 item 24 — a resume or a reassign is posted in the worker's room:
  // the parent room reads it from where each execution stands now.
  const executionsNow = useMemo(() => ({
    byId: new Map(executionLinksPoll.links.map(link => [link.execution_id, link])),
    fetchedAt: executionLinksPoll.fetchedAt,
    answeredAt: executionLinksPoll.answeredAt,
    seenAt: executionLinksPoll.seenAt,
  }), [executionLinksPoll]);

  const refreshExecutionDiscussionLinks = useCallback(() => {
    const sentAt = ++pageClockRef.current;
    orchestrationApi.discussionLinks()
      .then(next => setExecutionLinksPoll(previous => (
        nextExecutionLinksPoll(previous, next, sentAt, noticeSeenAtRef.current)
      )))
      .catch(error => {
        console.warn('execution discussion links fetch failed', error);
        setExecutionLinksPoll(previous => nextExecutionLinksPoll(previous, null, sentAt, noticeSeenAtRef.current));
      });
  }, []);

  useEffect(() => {
    refreshExecutionDiscussionLinks();
    const interval = window.setInterval(() => {
      if (!document.hidden) refreshExecutionDiscussionLinks();
    }, 5_000);
    return () => window.clearInterval(interval);
  }, [allDiscussions.length, refreshExecutionDiscussionLinks]);

  // KT-1898 — export, archive and delete are in the header's "…" menu; export
  // stays in the side panel's menu too.
  const [exportingDiscussion, setExportingDiscussion] = useState(false);
  const exportInFlight = useRef(false);
  const exportActiveDiscussion = useCallback(async (discId: string) => {
    if (exportInFlight.current) return;
    exportInFlight.current = true;
    setExportingDiscussion(true);
    try {
      const { filename, blob } = await discussionsApi.exportDiscussion(discId);
      triggerDownload(filename, blob);
      toast(t('disc.portability.exportDone'), 'success');
    } catch (error) {
      toast(t('disc.portability.exportError', String(error)), 'error');
    } finally {
      exportInFlight.current = false;
      setExportingDiscussion(false);
    }
  }, [toast, t]);
  const exportDiscussionFromList = useCallback((discId: string) => {
    void exportActiveDiscussion(discId);
  }, [exportActiveDiscussion]);

  // One panel at a time, decided here rather than in the switcher. Escape
  // closes whichever shows, Notes included (KT-1900): the side panel owns it.
  type PanelId = 'plan' | 'assets' | 'notes' | 'git' | 'terminal' | 'settings' | 'access';
  const detailsButtonRef = useRef<HTMLButtonElement>(null);
  // KT-2103 — the room's access level per agent. A terminal is only offered
  // when some agent runs at Accès complet here, as the level resolves it.
  const roomAccess = useRoomAccess(activeDiscussionId);
  const terminalEnabled = someAgentFull(roomAccess);
  const activeSidePanel: PanelId | null = showSettingsPanel ? 'settings'
    : showAccessPanel ? 'access'
    : showPlanPanel ? 'plan'
    : showAssetsPanel ? 'assets'
    : showNotesPanel ? 'notes'
    : showGitPanel ? 'git'
    : showTerminalPanel ? 'terminal'
    : null;
  const openPanels: Record<PanelId, boolean> = {
    plan: showPlanPanel,
    assets: showAssetsPanel,
    notes: showNotesPanel,
    git: showGitPanel,
    terminal: showTerminalPanel,
    settings: showSettingsPanel,
    access: showAccessPanel,
  };
  const openOnlyPanel = useCallback((panel: PanelId | null, openState?: Record<PanelId, boolean>) => {
    // Clicking the panel already showing closes it, as the header buttons did.
    // Without this the column can only be dismissed with Escape, and a reader
    // who clicks the same icon twice watches nothing happen.
    const alreadyOpen = panel != null && openState?.[panel];
    const target = alreadyOpen ? null : panel;
    setShowGitPanel(target === 'git');
    setShowTerminalPanel(target === 'terminal');
    setShowPlanPanel(target === 'plan');
    setShowSettingsPanel(target === 'settings');
    setShowAccessPanel(target === 'access');
    setShowAssetsPanel(target === 'assets');
    setShowNotesPanel(target === 'notes');
  }, []);


  // A workspace to open the Git panel on, once its discussion is the active one:
  // handed over by the plan panel, or by an arrival from Planning.
  const [pendingGitWorkspace, setPendingGitWorkspace] = useState<{ discussionId: string; workspaceId: string } | null>(gitWorkspaceTarget);
  const [takenGitWorkspaceTarget, setTakenGitWorkspaceTarget] = useState(gitWorkspaceTarget);
  if (gitWorkspaceTarget !== takenGitWorkspaceTarget) {
    setTakenGitWorkspaceTarget(gitWorkspaceTarget);
    if (gitWorkspaceTarget) setPendingGitWorkspace(gitWorkspaceTarget);
  }
  useEffect(() => {
    if (gitWorkspaceTarget) onGitWorkspaceConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [gitWorkspaceTarget]);
  // Another discussion: its Git panel starts on no particular workspace…
  useEffect(() => {
    setInitialGitWorkspaceId(undefined);
  }, [activeDiscussionId]);
  // …unless one was handed over for it.
  useEffect(() => {
    if (!activeDiscussionId || pendingGitWorkspace?.discussionId !== activeDiscussionId) return;
    const { workspaceId } = pendingGitWorkspace;
    setPendingGitWorkspace(null);
    setInitialGitWorkspaceId(workspaceId);
    setShowPlanPanel(false);
    setShowSettingsPanel(false);
    setShowAccessPanel(false);
    setShowAssetsPanel(false);
    setShowTerminalPanel(false);
    setShowGitPanel(true);
  }, [activeDiscussionId, pendingGitWorkspace]);

  // KT-1683 — the same for a task's execution card in the Plan panel, asked from Planning.
  const [pendingPlanTask, setPendingPlanTask] = useState(planTaskRequest);
  const [takenPlanTaskRequest, setTakenPlanTaskRequest] = useState(planTaskRequest);
  if (planTaskRequest !== takenPlanTaskRequest) {
    setTakenPlanTaskRequest(planTaskRequest);
    if (planTaskRequest) setPendingPlanTask(planTaskRequest);
  }
  useEffect(() => {
    if (planTaskRequest) onPlanTaskConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [planTaskRequest]);
  useEffect(() => {
    if (!activeDiscussionId || pendingPlanTask?.discussionId !== activeDiscussionId) return;
    const { taskId } = pendingPlanTask;
    setPendingPlanTask(null);
    setPlanTaskTarget(previous => ({ discussionId: activeDiscussionId, taskId, sequence: (previous?.sequence ?? 0) + 1 }));
    openOnlyPanel('plan');
  }, [activeDiscussionId, pendingPlanTask, openOnlyPanel]);

  // 0.8.3 (#280) — flag set when an audit is running on the same
  // project as the active discussion. Drives the banner that warns
  // the user "MCPs are temporarily filtered for audit perf — re-run
  // your query after the audit if you need the full set". Polled
  // every 8 s while the discussion is open AND on a project with no
  // current audit signal yet (cheap GET; stops polling once an audit
  // is detected and again polls to confirm completion).
  const [auditRunningOnActiveProject, setAuditRunningOnActiveProject] = useState(false);
  const [pendingFilesCount, setPendingFilesCount] = useState(0);
  // Test mode (worktree swap-in-main flow). `busy` guards against
  // double-clicks on enter/exit which would race with the backend's
  // rollback logic. The blocker state drives the preflight modal that
  // lets the user pick stash-and-proceed / commit-first / cancel.
  const [testModeBusy, setTestModeBusy] = useState(false);
  const [testModeBlocker, setTestModeBlocker] = useState<TestModeBlocker | null>(null);
  const [testModePendingDiscId, setTestModePendingDiscId] = useState<string | null>(null);
  const [editingMsgId, setEditingMsgId] = useState<string | null>(null);
  const deletingMessageIdsRef = useRef(new Set<string>());
  const [deletingMessageIds, setDeletingMessageIds] = useState<Set<string>>(() => new Set());
  // Race-free guard for handleEditMessage. A fast double Ctrl+Enter on
  // the message-edit textarea (the only re-submit path) was reading
  // `sending` from a stale closure → both invocations resubmitted the turn
  // in parallel, producing duplicate user edits and parallel agent runs.
  // `handleRetry` shares it: both go through the same revise endpoint.
  const editingMsgInFlightRef = useRef(false);
  // One key per edit intent, reused after transport retries. The backend
  // dedupes the whole edit+tombstone+dispatch transaction on this key.
  const editingRevisionKeyRef = useRef<string | null>(null);
  // 0.8.4 follow-up — QP improver deploy CTA needs (a) a busy state to
  // disable the button + show "Déploiement en cours…" while the PUT
  // round-trips, and (b) a useRef guard against a fast double-click
  // (the useState is closure-stale for ~1 paint after click). Pattern
  // mirrors `editingMsgInFlightRef` above. Cf. [[feedback_race_guards]].
  const deployingQpRef = useRef(false);
  const [deployingQpDiscId, setDeployingQpDiscId] = useState<string | null>(null);
  const [editingText, setEditingText] = useState('');
  // Per-discussion override of the agent shown in the streaming placeholder.
  // Set when the user pings `@codex` (or any other agent) instead of the
  // discussion's default — the bubble must say "Codex" while it spins,
  // not the default agent. Cleared when the stream ends.
  const [streamingTargetMap, setStreamingTargetMap] = useState<Record<string, AgentType>>({});
  const [streamingTurnMap, setStreamingTurnMap] = useState<Record<string, string>>({});
  const [collapsedDiscGroups, setCollapsedDiscGroups] = useState<Set<string>>(() => {
    try {
      const saved = localStorage.getItem('kronn:discCollapsedGroups');
      const groups = saved ? new Set(JSON.parse(saved) as string[]) : new Set<string>();
      // Batch run ids are ephemeral. Older sidebar versions persisted both
      // `batch::` collapse keys and the short-lived `batch-open::` inverse
      // convention; neither belongs in durable UI preferences.
      for (const key of [...groups]) {
        if (key.startsWith('batch::') || key.startsWith('batch-open::')) groups.delete(key);
      }
      // One-shot migration for the scalable sidebar: existing installations
      // already have a collapse preference, so a plain fallback would leave
      // Contacts permanently open for exactly the large workspaces this
      // redesign targets. Apply the new default once, then respect every
      // subsequent user toggle.
      // KT-2372 — a fresh install has no preference yet: Contacts stays open.
      if (!safeGetItem('kronn:discSidebarSectionsV2')) {
        if (saved) groups.add('__contacts__');
        safeSetItem('kronn:discSidebarSectionsV2', '1');
      }
      return groups;
    } catch { return new Set<string>(); }
  });
  const [openBatchRuns, setOpenBatchRuns] = useState<Set<string>>(() => new Set());
  // KT-2209 — batches whose delete was refused while a child's work ran.
  const [liveBatchRunIds, setLiveBatchRunIds] = useState<ReadonlySet<string>>(() => new Set());
  // KT-2270 — what a batch delete kept, opened from its toast's « Details ».
  const [batchKept, setBatchKept] = useState<{ details: BatchKeptDetails; restore: () => void } | null>(null);
  const [orchState, setOrchState] = useState<Record<string, {
    active: boolean;
    round: number | string;
    totalRounds: number;
    currentAgent: string | null;
    agentStreams: { agent: string; agentType: string; round: number | string; text: string; done: boolean }[];
    systemMessages: string[];
  }>>({});
  const [availableSkills, setAvailableSkills] = useState<Skill[]>([]);
  const [availableProfiles, setAvailableProfiles] = useState<AgentProfile[]>([]);
  const [availableDirectives, setAvailableDirectives] = useState<Directive[]>([]);
  const [externalConnections, setExternalConnections] = useState<ExternalApiConnectionView[]>([]);
  // KT-1381 — the local ComfyUI, shaped like a connection, offered only where
  // media is generated (never as an agent or a mention target).
  const [localMediaSource, setLocalMediaSource] = useState<ExternalApiConnectionView | null>(null);
  const mediaConnections = useMemo(
    () => (localMediaSource ? [...externalConnections, localMediaSource] : externalConnections),
    [externalConnections, localMediaSource],
  );
  const [expandedSummaryMsgId, setExpandedSummaryMsgId] = useState<string | null>(null);
  const [worktreeError, setWorktreeError] = useState<string | null>(null);
  // KT-1107 — the agent check of each room started from this page, until dismissed.
  const [readinessByDisc, setReadinessByDisc] = useState<Record<string, AgentReadiness[]>>({});
  // A send refused because the previous run is still being recovered. Held as
  // state (not a blocking `confirm`) because recovery can take minutes: the tab
  // must stay usable. The submitted text is already back in the composer via
  // the `refused` settlement, so this only carries what a resend needs.
  const [partialPending, setPartialPending] = useState<{
    discId: string;
    message: string;
    targets: MessageTarget[];
    targetAll: boolean;
    replyTargetId?: string;
    /** KT-251 — id of the answer that is blocking, when the backend knows it.
     *  Undefined for a checkpoint predating migration 109: unknown, which is
     *  not the same as "nothing in flight". */
    blockingMessageId?: string;
  } | null>(null);
  const [partialForcing, setPartialForcing] = useState(false);
  const [interruptedStreams, setInterruptedStreams] = useState<Record<string, InterruptedStreamState>>({});
  // Cache of fully-loaded discussions (with messages and runtime detail).
  const [loadedDiscussions, setLoadedDiscussions] = useState<Record<string, LoadedDiscussion>>({});
  // Stream callbacks outlive the render that started the request. Read the
  // lifted buffers through refs so a late completion/error sees the latest
  // chunks and provenance instead of the empty snapshot captured on send.
  const streamingMapRef = useRef(streamingMap);
  const streamingTargetMapRef = useRef(streamingTargetMap);
  const streamingTurnMapRef = useRef(streamingTurnMap);
  useLayoutEffect(() => {
    streamingMapRef.current = streamingMap;
    streamingTargetMapRef.current = streamingTargetMap;
    streamingTurnMapRef.current = streamingTurnMap;
  }, [streamingMap, streamingTargetMap, streamingTurnMap]);
  const partialForcingRef = useRef(false);
  // Mirrors `partialPending` for the WebSocket handler, which reads it from a
  // closure created before the refusal happened.
  const partialPendingRef = useRef<typeof partialPending>(null);
  useLayoutEffect(() => {
    partialPendingRef.current = partialPending;
  }, [partialPending]);
  // Held in a ref because the WS handler is built earlier in this render than the
  // resend function it needs — same reason `useMessageQueue` keeps `onFire` in one.
  const resendPartialRef = useRef<
    ((pending: NonNullable<typeof partialPending>) => void) | null
  >(null);

  const [contextFilesMap, setContextFilesMap] = useState<Record<string, ContextFile[]>>({});
  const [uploadingFiles, setUploadingFiles] = useState(false);
  const loadContextFiles = useCallback(async (discId: string) => {
    try {
      const files = await discussionsApi.listContextFiles(discId);
      setContextFilesMap(prev => ({ ...prev, [discId]: files }));
    } catch { /* ignore */ }
  }, []);
  // KT-549 — media generations, keyed by the message they are anchored to
  // (each launch gets its own fresh message; see `media.generate`). Lets the
  // transcript render the live placeholder right after that exact bubble,
  // instead of a generic strip disconnected from where the launch happened.
  const [mediaJobsByMessage, setMediaJobsByMessage] = useState<Record<string, SharedRun>>({});
  // KT-2201 — one relist in flight per discussion, a request of its own: one shared with a
  // read sent before the last event drew the job as it was. An event during the relist asks
  // for one more once it settles, and the superseded answer is dropped.
  const mediaJobsLoadRef = useRef<Record<string, { controller: AbortController; again: boolean }>>({});
  const loadMediaJobs = useCallback((discId: string) => {
    const loads = mediaJobsLoadRef.current;
    const relist = () => {
      const load = { controller: new AbortController(), again: false };
      loads[discId] = load;
      // Runs are paged instead of capped: a durable transcript cannot silently
      // turn its 201st-oldest media anchor back into a generic user message.
      const listAll = async () => {
        const runs: SharedRun[] = [];
        const pageSize = 200;
        for (let offset = 0; ; offset += pageSize) {
          const page = await runsApi.list({
            discussionId: discId,
            kind: 'media',
            limit: pageSize,
            offset,
          }, load.controller.signal);
          runs.push(...page);
          if (page.length < pageSize) return runs;
        }
      };
      void listAll()
        .then(runs => {
          if (activeDiscussionIdRef.current !== discId || loads[discId] !== load || load.again) return;
          const map: Record<string, SharedRun> = {};
          for (const run of runs) {
            const messageId = (run.result as { message_id?: string } | null)?.message_id;
            // The API is newest-first. Keep the first run deterministically if a
            // legacy database contains several jobs on one anchor.
            if (messageId && !map[messageId]) map[messageId] = run;
          }
          setMediaJobsByMessage(map);
        })
        .catch(() => { /* each card self-hydrates via its own runId subscription */ })
        .finally(() => {
          if (loads[discId] !== load) return;
          delete loads[discId];
          if (load.again) relist();
        });
    };
    const inFlight = loads[discId];
    if (inFlight) inFlight.again = true;
    else relist();
  }, []);
  const openMediaAsset = useCallback((assetId: string) => {
    setShowGitPanel(false);
    setShowTerminalPanel(false);
    setShowPlanPanel(false);
    setShowSettingsPanel(false);
    setShowAccessPanel(false);
    setShowAssetsPanel(true);
    setAssetOpenRequest(current => ({ assetId, nonce: (current?.nonce ?? 0) + 1 }));
  }, []);
  // KT-1214 — a failed generation reopens the Creator with what was asked.
  const [mediaRetryRequest, setMediaRetryRequest] = useState<(MediaRetry & { nonce: number }) | null>(null);
  // Dropped when the panel closes, so reopening it does not replay the
  // retried prompt.
  const [retryPanelOpen, setRetryPanelOpen] = useState(showAssetsPanel);
  if (retryPanelOpen !== showAssetsPanel) {
    setRetryPanelOpen(showAssetsPanel);
    if (!showAssetsPanel) setMediaRetryRequest(null);
  }
  const retryMediaGeneration = useCallback((retry: MediaRetry) => {
    setShowGitPanel(false);
    setShowTerminalPanel(false);
    setShowPlanPanel(false);
    setShowSettingsPanel(false);
    setShowAccessPanel(false);
    setShowAssetsPanel(true);
    setMediaRetryRequest(current => ({ ...retry, nonce: (current?.nonce ?? 0) + 1 }));
  }, []);
  const mediaJobsRelistTimer = useRef<{ id: number; discId: string } | null>(null);
  const scheduleMediaJobsRelist = useCallback((discId: string) => {
    // Every event pushes the deadline back, so the relist always runs after
    // the LAST one. Skipping events while a timer was in flight dropped the
    // final state of a burst: a job could stay "success with no asset", and
    // its bubble offered no way to open the media it had just produced.
    if (mediaJobsRelistTimer.current) window.clearTimeout(mediaJobsRelistTimer.current.id);
    const id = window.setTimeout(() => {
      mediaJobsRelistTimer.current = null;
      loadMediaJobs(discId);
    }, MEDIA_JOBS_RELIST_DEBOUNCE_MS);
    mediaJobsRelistTimer.current = { id, discId };
  }, [loadMediaJobs]);
  useEffect(() => {
    const loads = mediaJobsLoadRef.current;
    return () => {
      if (mediaJobsRelistTimer.current) window.clearTimeout(mediaJobsRelistTimer.current.id);
      for (const load of Object.values(loads)) load.controller.abort();
    };
  }, []);
  const [contactsList, setContactsList] = useState<ListedContact[]>([]);
  // KT-2370 — a deleted contact's discussions, waiting for this side to give
  // them back to the contact paired again under its invite code.
  const [formerRooms, setFormerRooms] = useState<FormerRooms[]>([]);
  // Back-to-back frames start reads that may answer out of order: the last one started wins.
  const formerRoomsRead = useRef(0);
  const refetchFormerRooms = useCallback(() => {
    const read = ++formerRoomsRead.current;
    return contactsApi.formerRooms().then(offers => {
      if (read === formerRoomsRead.current) setFormerRooms(offers);
      return offers;
    }).catch(() => [] as FormerRooms[]);
  }, []);
  const [contactsOnline, setContactsOnline] = useState<Record<string, boolean>>({});
  // message_ids whose federated attachment is announced but not yet
  // fetched/linked (F15+) → render a "downloading…" placeholder on the bubble
  // until the file lands. Set by the `file_attached{pending}` WS events.
  const [pendingFileMsgIds, setPendingFileMsgIds] = useState<Set<string>>(() => new Set());
  // Batch run summaries — feeds the sidebar pastille that links a batch group
  // back to the workflow run that spawned it. Refetched on batch WS events
  // (see handleWsMessage below) so newly-finished batches pick up their
  // parent_run_sequence label without a full page reload.
  const [batchSummaries, setBatchSummaries] = useState<BatchRunSummary[]>([]);
  const [batchReview, setBatchReview] = useState<{ runId: string; label: string; discIds: string[] } | null>(null);
  const [batchReviewDiscs, setBatchReviewDiscs] = useState<Discussion[]>([]);
  const [batchReviewLoading, setBatchReviewLoading] = useState(false);
  const [batchReviewError, setBatchReviewError] = useState<string | null>(null);
  const [batchCompare, setBatchCompare] = useState<{ runId: string; label: string; discIds: string[] } | null>(null);
  const [batchCompareDiscs, setBatchCompareDiscs] = useState<Discussion[]>([]);
  const [batchCompareLoading, setBatchCompareLoading] = useState(false);
  const [batchCompareError, setBatchCompareError] = useState<string | null>(null);
  const refetchBatchSummaries = useCallback(() => {
    workflowsApi.listBatchRunSummaries()
      .then(setBatchSummaries)
      .catch((e) => {
        // Log so silent API/network failures stop manifesting as
        // "batch groups have no parent pastille" without any signal.
        console.warn('Failed to load batch run summaries:', e);
      });
  }, []);
  // KT-2209 — a batch that a refresh shows ended (or gone) with no child's
  // work live no longer offers « Stop the batch ».
  useEffect(() => {
    setLiveBatchRunIds(prev => pruneLiveRuns(prev, batchSummaries));
  }, [batchSummaries]);
  const reconcileLoadedDiscussion = useCallback((disc: LoadedDiscussion) => {
    setLoadedDiscussions(prev => ({ ...prev, [disc.id]: disc }));
    setInterruptedStreams(previous => {
      const held = previous[disc.id];
      if (!held) return previous;
      const durable = disc.partial_response;
      if (durable?.content) {
        const text = durable.content.length >= held.text.length ? durable.content : held.text;
        if (text === held.text && held.responseMessageId === durable.message_id) return previous;
        return {
          ...previous,
          [disc.id]: { ...held, text, responseMessageId: durable.message_id },
        };
      }
      const hasSettledReply = disc.messages.some(message => (
        message.role === 'Agent'
        && (
          (held.responseMessageId && message.id === held.responseMessageId)
          || (held.triggerMessageId && message.reply_to_message_id === held.triggerMessageId)
        )
      ));
      if (!hasSettledReply) return previous;
      const { [disc.id]: _settled, ...rest } = previous;
      return rest;
    });
  }, []);

  // The revision of the detail each loaded discussion holds, shared by every
  // refresh so the server can omit an unchanged transcript.
  const detailRevisionsRef = useRef<Record<string, string>>({});
  const detailReloadsRef = useRef<Record<string, { again: boolean; done: Promise<void> }>>({});
  // A discussion whose first load failed has no state to keep: show why.
  const [detailLoadErrors, setDetailLoadErrors] = useState<Record<string, string>>({});
  const reloadDiscussion = useCallback((discId: string): Promise<void> => {
    // A burst of events for one discussion collapses into the poll in flight
    // plus at most one more, started after the latest request.
    const inFlight = detailReloadsRef.current[discId];
    if (inFlight) {
      inFlight.again = true;
      return inFlight.done;
    }
    const reload = { again: false, done: Promise.resolve() };
    detailReloadsRef.current[discId] = reload;
    const pollUntilSettled = async () => {
      do {
        reload.again = false;
        try {
          const result = await discussionsApi.poll(discId, detailRevisionsRef.current[discId] ?? null);
          if (!result) continue;
          detailRevisionsRef.current[discId] = result.revision;
          setDetailLoadErrors(prev => {
            if (!(discId in prev)) return prev;
            const next = { ...prev };
            delete next[discId];
            return next;
          });
          /*
           * A stream interrupted by a backend reload keeps its local text until
           * this detail fetch proves either a newer durable checkpoint or a
           * settled Agent message. Network failure deliberately changes nothing.
           */
          if (result.detail) reconcileLoadedDiscussion(result.detail);
        } catch (error) {
          // A refresh failure keeps the current state; a first load has none.
          if (!detailRevisionsRef.current[discId]) {
            setDetailLoadErrors(prev => ({ ...prev, [discId]: isLocalizedRefusal(error) ? storedLocaleRefusal(error) : userError(error) }));
          }
        }
      } while (reload.again);
      delete detailReloadsRef.current[discId];
    };
    reload.done = pollUntilSettled();
    return reload.done;
  }, [reconcileLoadedDiscussion]);
  const openBatchReview = useCallback(async (runId: string, label: string, discIds: string[]) => {
    setBatchReview({ runId, label, discIds });
    setBatchReviewDiscs([]);
    setBatchReviewError(null);
    setBatchReviewLoading(true);
    try {
      const loaded = await Promise.all(discIds.map(id => discussionsApi.get(id)));
      setBatchReviewDiscs(loaded);
    } catch (e) {
      setBatchReviewError(userError(e));
    } finally {
      setBatchReviewLoading(false);
    }
  }, []);
  const refreshBatchCompare = useCallback(async (discIds: string[], showLoading = false) => {
    if (showLoading) setBatchCompareLoading(true);
    setBatchCompareError(null);
    try {
      const loaded = await Promise.all(discIds.map(id => discussionsApi.get(id)));
      setBatchCompareDiscs(loaded);
    } catch (error) {
      setBatchCompareError(userError(error));
    } finally {
      setBatchCompareLoading(false);
    }
  }, []);
  const showBatchCompare = useCallback((runId: string, label: string, discIds: string[]) => {
    setBatchCompare({ runId, label, discIds });
    setBatchCompareDiscs([]);
    void refreshBatchCompare(discIds, true);
  }, [refreshBatchCompare]);
  // A comparison the reader opens or closes has an address: report it.
  const openBatchCompare = useCallback((runId: string, label: string, discIds: string[]) => {
    showBatchCompare(runId, label, discIds);
    onCompareChange?.(runId);
  }, [showBatchCompare, onCompareChange]);
  const closeBatchCompare = useCallback(() => {
    setBatchCompare(null);
    onCompareChange?.(null);
  }, [onCompareChange]);
  const openSelectedComparison = useCallback(async (discIds: string[]) => {
    const comparison = await workflowsApi.createAdHocComparison({ discussion_ids: discIds });
    openBatchCompare(comparison.run_id, t('disc.compare.freeSelection'), discIds);
  }, [openBatchCompare, t]);
  const [copiedMsgId, setCopiedMsgId] = useState<string | null>(null);
  const [ttsEnabled, setTtsEnabled] = useState<boolean>(() => {
    try { return localStorage.getItem('kronn:ttsEnabled') === 'true'; } catch { return false; }
  });
  const [ttsState, setTtsState] = useState<'idle' | 'loading' | 'playing' | 'paused'>('idle');
  const [ttsPlayingMsgId, setTtsPlayingMsgId] = useState<string | null>(null);
  const [sendingElapsed, setSendingElapsed] = useState(0);
  const sendingTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const { logs: agentLogs, open: showLogs, beginLogs, clearLogs, toggleLogs } = useTurnLogs(activeDiscussionId);
  const [stoppingDispatchIds, setStoppingDispatchIds] = useState<Set<string>>(() => new Set());
  const chatEndRef = useRef<HTMLDivElement>(null);
  const messagesContainerRef = useRef<HTMLDivElement>(null);
  const optimisticMessageIdsRef = useRef<Set<string>>(new Set());
  // KT-2386 — a send lost before its receipt may still have been saved. Its
  // draft keeps the id, and the backend answers a resend under it as a
  // duplicate: the same message is never posted twice.
  const unconfirmedSendRef = useRef<Record<string, { send: string; id: string }>>({});
  // KT-2084 — the server cancels the agents of a discussion it deletes: the error of
  // a stream it closes waits for the delete's outcome, and is dropped once deleted.
  const deletingDiscussionsRef = useRef(new DeletingDiscussions());
  const onStreamError = useCallback((discId: string, handle: () => void) =>
    deletingDiscussionsRef.current.onStreamError(discId, handle), []);
  // True when the user is reading higher up in the message log. We freeze
  // the auto-scroll behavior so the streaming output doesn't yank the
  // scroll position back to the bottom every chunk. Re-enabled the moment
  // the user manually scrolls back near the bottom.
  const [stickToBottom, setStickToBottom] = useState(true);
  const [hasNewWhileScrolledUp, setHasNewWhileScrolledUp] = useState(false);
  // Scroll-position state for the top/bottom jump arrows. Updated by
  // `handleMessagesScroll` together with `stickToBottom`. We only render
  // an arrow when the user actually *can* go further in that direction —
  // the buttons stay out of the way on short discussions.
  const [scrolledFromTop, setScrolledFromTop] = useState(false);
  // KT-2504 — off the bottom they rest once the reader stops scrolling.
  const [jumpArrowsResting, noteJumpArrowsScroll] = useJumpArrowsResting();

  // Persist sidebar collapse state to localStorage
  useEffect(() => {
    safeSetItem('kronn:discCollapsedGroups', JSON.stringify([...collapsedDiscGroups]));
  }, [collapsedDiscGroups]);
  useEffect(() => {
    safeSetItem('kronn:sidebarCollapsed', String(sidebarCollapsed));
  }, [sidebarCollapsed]);

  // Persist TTS preference
  useEffect(() => {
    safeSetItem('kronn:ttsEnabled', String(ttsEnabled));
  }, [ttsEnabled]);

  // Stop TTS when switching conversations
  useEffect(() => {
    stopTts();
    setTtsState('idle');
    setTtsPlayingMsgId(null);
  }, [activeDiscussionId]);

  // Orchestration chunk buffer (same rAF pattern as streaming)
  const orchChunkBuffer = useRef<Record<string, string>>({});
  const orchRafId = useRef<number | null>(null);

  // Batched streaming: accumulate chunks in a ref, flush to state via rAF.
  // Extracted to hooks/useRafBatchedStream.ts — collapses dozens of SSE
  // deltas per frame into a single React state update.
  // Flush logic (merge + watchdog tick) lives in `lib/stream-flush.ts`
  // for unit-test coverage of the streaming contract.
  const appendStreamChunk = useRafBatchedStream(
    buildStreamingFlush(setStreamingMap, noteStreamTick),
  );
  // rAF batching deliberately delays the lifted state update. Keep a raw
  // synchronous copy too, otherwise a disconnect in the same frame as the
  // last chunk can still observe an empty `streamingMap`.
  const receivedStreamTextRef = useRef<Record<string, string>>({});
  const appendRememberedStreamChunk = useCallback((discId: string, text: string) => {
    receivedStreamTextRef.current[discId] = (receivedStreamTextRef.current[discId] ?? '') + text;
    appendStreamChunk(discId, text);
  }, [appendStreamChunk]);
  const latestStreamText = useCallback((discId: string) => (
    [streamingMapRef.current[discId], receivedStreamTextRef.current[discId]]
      .filter((value): value is string => !!value)
      .reduce((longest, value) => value.length > longest.length ? value : longest, '')
  ), []);

  // Fetch full discussion (with messages) when active discussion changes
  // or when sending finishes (to pick up the agent's response).
  // 0.8.6 phase 3 — also poll every 5 s so messages posted by OTHER
  // agents (via the multi-agent collab `disc_append` flow) show up
  // without the user having to switch discussions and back. Cheap :
  // a single SELECT on the indexed messages table. Will be replaced
  // by SSE when DiscMessageAppended events are plumbed through the
  // existing ws_broadcast pipeline.
  const activeSending = activeDiscussionId ? !!sendingMap[activeDiscussionId] : false;
  useEffect(() => {
    if (!activeDiscussionId) return;
    const fetchActive = () => { void reloadDiscussion(activeDiscussionId); };
    fetchActive();
    const id = setInterval(fetchActive, 5000);
    return () => clearInterval(id);
  }, [activeDiscussionId, activeSending, reloadDiscussion]);

  // Clear worktree error when switching discussions
  useEffect(() => { setWorktreeError(null); }, [activeDiscussionId]);

  // ─── Derived data ────────────────────────────────────────────────────────
  const activeDiscussion: LoadedDiscussion | null = (activeDiscussionId && loadedDiscussions[activeDiscussionId])
    ? loadedDiscussions[activeDiscussionId]
    : allDiscussions.find(d => d.id === activeDiscussionId) ?? null;
  const externalConnectionAliases = useMemo(
    () => Object.fromEntries(
      externalConnections.map(connection => [connection.id, connection.mention_alias]),
    ),
    [externalConnections],
  );
  const activeExternalConnection = activeDiscussion
    ? externalConnectionForDiscussion(activeDiscussion, externalConnections)
    : null;
  // KT-1936 — the main agent's model, resolved as the header resolves it
  // (exact model, the mode's model, the last reply, else « default model »):
  // the activity bubbles and the list row never contradict the header.
  const familyModelTiers = agentAccess?.model_tiers ?? null;
  const activeAgentModel = useMemo<AgentIdentityModel>(
    () => activeDiscussion
      ? discussionAgentModel(activeDiscussion, { familyTiers: familyModelTiers, connection: activeExternalConnection })
      : ONE_OFF_REPLY_MODEL,
    [activeDiscussion, familyModelTiers, activeExternalConnection],
  );
  const sidebarAgentModels = useMemo(() => {
    const detailedById = new Map<string, LoadedDiscussion>();
    Object.values(loadedDiscussions).forEach(discussion => detailedById.set(discussion.id, discussion));
    return Object.fromEntries(allDiscussions.map(discussion => {
      const detailed = detailedById.get(discussion.id) ?? discussion;
      return [discussion.id, discussionAgentModel(detailed, {
        familyTiers: familyModelTiers,
        connection: externalConnectionForDiscussion(detailed, externalConnections),
      })];
    }));
  }, [allDiscussions, loadedDiscussions, familyModelTiers, externalConnections]);
  const sidebarAgentLabels = useMemo(() => {
    const detailedById = new Map<string, LoadedDiscussion>();
    Object.values(loadedDiscussions).forEach(discussion => detailedById.set(discussion.id, discussion));
    batchCompareDiscs.forEach(discussion => detailedById.set(discussion.id, discussion));
    batchReviewDiscs.forEach(discussion => detailedById.set(discussion.id, discussion));
    const customConnections = externalConnections.filter(connection => (
      connection.origin_preset === 'open_router' || connection.origin_preset === 'other'
    ));

    return Object.fromEntries(allDiscussions.map(discussion => {
      const detailed = detailedById.get(discussion.id);
      const durable = externalConnectionForDiscussion(detailed ?? discussion, externalConnections);
      if (durable) return [discussion.id, durable.display_name];
      if (discussion.agent !== 'Custom') return [discussion.id, readableAgentName(discussion.agent)];

      // List rows intentionally omit messages for performance. Until the row
      // is hydrated, generated compare titles and the concrete model provide a
      // bounded rolling fallback; neither can override durable routing data.
      const titleSegments = discussion.title.split(' · ');
      const fromTitle = customConnections.find(connection => (
        titleSegments.includes(connection.display_name)
      ));
      if (fromTitle) return [discussion.id, fromTitle.display_name];
      const modelMatches = customConnections.filter(connection => (
        Boolean(discussion.model)
        && [connection.economy_model, connection.default_model, connection.reasoning_model]
          .includes(discussion.model ?? null)
      ));
      if (modelMatches.length === 1) return [discussion.id, modelMatches[0].display_name];
      if (customConnections.length === 1) return [discussion.id, customConnections[0].display_name];
      return [discussion.id, discussion.agent];
    }));
  }, [allDiscussions, batchCompareDiscs, batchReviewDiscs, externalConnections, loadedDiscussions]);
  const replyTarget = useMemo(
    () => activeDiscussion?.messages.find(message => message.id === replyToMessageId) ?? null,
    [activeDiscussion, replyToMessageId],
  );
  useEffect(() => {
    setReplyToMessageId(
      activeDiscussionId ? loadReplyDraft(activeDiscussionId)?.messageId ?? null : null,
    );
  }, [activeDiscussionId]);
  useEffect(() => {
    if (!activeDiscussionId || !activeDiscussion) return;
    const saved = loadReplyDraft(activeDiscussionId);
    if (!saved?.pendingClientMessageId) return;
    if (optimisticMessageIdsRef.current.has(saved.pendingClientMessageId)) return;
    if (!activeDiscussion.messages.some(message => message.id === saved.pendingClientMessageId)) {
      return;
    }
    if (clearReplyDraft(activeDiscussionId, saved.pendingClientMessageId)) {
      setReplyToMessageId(current => current === saved.messageId ? null : current);
    }
  }, [activeDiscussion, activeDiscussionId]);
  const globalSearchAuthors = useMemo(() => {
    const names = new Set<string>();
    agents.forEach(agent => names.add(agent.agent_type));
    contactsList.forEach(contact => names.add(contact.pseudo));
    const collect = (discussion: Discussion) => {
      discussion.messages.forEach(message => {
        if (message.agent_type) names.add(message.agent_type);
        if (message.author_pseudo) names.add(message.author_pseudo);
      });
    };
    allDiscussions.forEach(collect);
    if (activeDiscussion) collect(activeDiscussion);
    return [...names].sort((left, right) => left.localeCompare(right));
  }, [activeDiscussion, agents, allDiscussions, contactsList]);

  useEffect(() => {
    if (!globalSearchTarget || activeDiscussion?.id !== globalSearchTarget.discussionId) return;
    if ((activeDiscussion.messages?.length ?? 0) === 0) return;
    const container = messagesContainerRef.current;
    if (!container) return;
    bottomSettleStopRef.current?.();
    let clearTimer: number | null = null;
    const clearTarget = () => {
      globalSearchTargetRef.current = null;
      setGlobalSearchTarget(null);
    };
    let found: HTMLElement | null = null;
    const stop = pinScrollTarget(container, () => {
      const row = Array.from(container.querySelectorAll<HTMLElement>('[data-message-id]'))
        .find(message => message.dataset['messageId'] === globalSearchTarget.messageId);
      if (!row) return null;
      const anchor = globalSearchTarget.anchorSelector
        ? row.querySelector<HTMLElement>(globalSearchTarget.anchorSelector)
        : null;
      found = anchor ?? row;
      return found;
    }, {
      onStep: () => setStickToBottom(false),
      onSettled: () => {
        // The keyboard follows the reader to the card it was sent to.
        const focusTarget = (globalSearchTarget.focusSelectors ?? [])
          .map(selector => found?.querySelector<HTMLElement>(`${selector}:not(:disabled)`) ?? null)
          .find(element => element !== null);
        focusTarget?.focus({ preventScroll: true });
        clearTimer = window.setTimeout(clearTarget, 3_000);
      },
      onMissing: clearTarget,
      onAbort: clearTarget,
    });
    return () => {
      stop();
      if (clearTimer !== null) window.clearTimeout(clearTimer);
    };
  }, [activeDiscussion?.id, activeDiscussion?.messages.length, globalSearchTarget]);

  useEffect(() => {
    if (!activeDiscussionId) return;
    let cancelled = false;
    Promise.all([
      planningApi.discussionPlan(activeDiscussionId),
      planningApi.proposals(activeDiscussionId),
    ])
      .then(([plan, proposals]) => {
        if (!cancelled) {
          setDiscussionPlan(plan);
          setDiscussionPlanRoom(activeDiscussionId);
          setProposalInbox(proposals);
          setProposalInboxDiscussionId(activeDiscussionId);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setDiscussionPlan(null);
          setDiscussionPlanRoom(activeDiscussionId);
          setProposalInbox(null);
          setProposalInboxDiscussionId(activeDiscussionId);
        }
      });
    return () => { cancelled = true; };
  }, [activeDiscussionId, activeDiscussion?.message_count]);

  useEffect(() => {
    if (!activeDiscussionId) return;
    const discussionId = activeDiscussionId;
    let cancelled = false;
    discussionActionsApi.list(discussionId)
      .then(actions => { if (!cancelled) setLoadedActions({ discussionId, actions }); })
      .catch(() => { if (!cancelled) setLoadedActions({ discussionId, actions: [] }); });
    return () => { cancelled = true; };
  }, [activeDiscussionId, activeDiscussion?.message_count]);

  useEffect(() => {
    const refreshPlan = (event: Event) => {
      const discussionId = (event as CustomEvent<{ discussionId?: string }>).detail?.discussionId;
      if (!discussionId || discussionId !== activeDiscussionId) return;
      Promise.all([
        planningApi.discussionPlan(discussionId),
        planningApi.proposals(discussionId),
      ])
        .then(([plan, proposals]) => {
          if (activeDiscussionIdRef.current !== discussionId) return;
          setDiscussionPlan(plan);
          setDiscussionPlanRoom(discussionId);
          setProposalInbox(proposals);
          setProposalInboxDiscussionId(discussionId);
        })
        .catch(() => { /* panel will surface a fetch error when opened */ });
    };
    const openPlan = (event: Event) => {
      const detail = (event as CustomEvent<{ discussionId?: string; taskReference?: string; executionAction?: ExecutionDecision }>).detail;
      const discussionId = detail?.discussionId;
      if (!discussionId || discussionId !== activeDiscussionId) return;
      const show = () => {
        setShowGitPanel(false);
        setShowTerminalPanel(false);
        setShowSettingsPanel(false);
        setShowAccessPanel(false);
        setShowAssetsPanel(false);
        setShowPlanPanel(true);
      };
      if (!detail?.taskReference) { show(); return; }
      // A card may outlive its plan link. Resolve against a fresh room plan,
      // never select an unrelated global task or reuse the previous room.
      void planningApi.discussionPlan(discussionId).then(plan => {
        if (activeDiscussionIdRef.current !== discussionId) return;
        const task = plan.discussion_id === discussionId ? [
          plan.primary_objective,
          ...plan.active.map(relation => relation.task),
          ...plan.later.map(relation => relation.task),
        ].find(candidate => candidate?.reference === detail.taskReference) : undefined;
        if (!task) { toast(t('disc.important.taskUnavailable'), 'error'); return; }
        setPlanTaskTarget(previous => ({
          discussionId, taskId: task.id, sequence: (previous?.sequence ?? 0) + 1,
          ...(detail.executionAction ? { executionAction: detail.executionAction } : {}),
        }));
        show();
      }).catch(() => {
        if (activeDiscussionIdRef.current === discussionId) toast(t('disc.important.taskOpenFailed'), 'error');
      });
    };
    window.addEventListener('kronn:plan-changed', refreshPlan);
    window.addEventListener('kronn:plan-proposals-changed', refreshPlan);
    window.addEventListener('kronn:open-discussion-plan', openPlan);
    return () => {
      window.removeEventListener('kronn:plan-changed', refreshPlan);
      window.removeEventListener('kronn:plan-proposals-changed', refreshPlan);
      window.removeEventListener('kronn:open-discussion-plan', openPlan);
    };
  }, [activeDiscussionId, t, toast]);
  const batchReviewRows = useMemo(
    () => buildBatchTriageRows(batchReviewDiscs),
    [batchReviewDiscs],
  );

  const continueBatchTriage = useCallback((row: BatchTriageRow) => {
    const draft = buildContinuationDraft(row);
    saveDraft(row.discussion.id, draft);
    setActiveDiscussionId(row.discussion.id);
    setBatchReview(null);
    setSidebarOpen(false);
    toast(t('disc.batchReviewDraftReady'), 'success');
  }, [setSidebarOpen, toast, t]);

  const [composerNativeMode, setComposerNativeMode] = useState<{
    discussionId: string;
    disabled: boolean | null;
  } | null>(null);
  const handleNativeAgentModeChange = useCallback((discussionId: string, disabled: boolean | null) => {
    setComposerNativeMode({ discussionId, disabled });
  }, []);

  const activeAgentDisabled = useMemo(() => {
    if (!activeDiscussion || agents.length === 0) return false;
    // Human/CLI-only rooms do not require an installed native provider. Use
    // the header's authoritative, room-scoped mode, never another room's
    // previous value or a guessed mode while its request is pending.
    const nativeModeDisabled = composerNativeMode?.discussionId === activeDiscussion.id
      && composerNativeMode.disabled === true;
    return isRoomAgentDisabled(activeDiscussion.agent, agents, nativeModeDisabled);
  }, [activeDiscussion, agents, composerNativeMode]);
  // KT-2402 — the room answers by no agent: the header's mode once it read
  // it, the list's until then.
  const activeNoAgent = useMemo(() => {
    if (!activeDiscussion) return false;
    if (composerNativeMode?.discussionId === activeDiscussion.id && composerNativeMode.disabled !== null) {
      return composerNativeMode.disabled;
    }
    const listed = allDiscussions.find(discussion => discussion.id === activeDiscussion.id);
    return (listed as (Discussion & { no_agent?: boolean }) | undefined)?.no_agent === true;
  }, [activeDiscussion, allDiscussions, composerNativeMode]);

  // KT-2371 — the contacts a message written in this shared discussion goes to.
  const activeSharedWith = activeDiscussion?.shared_with;
  // A withdrawn copy keeps its host and transcript, with no active member.
  const shareWithdrawn = Boolean(activeDiscussion?.received_from && !activeDiscussion.host_unknown && !activeSharedWith?.length);
  // KT-2371 — a received room whose host still has us as an accepted contact
  // refuses our messages because it took the room back: say so, not « re-pair ».
  const activeUndeliveredHint = useMemo(() => {
    const hostId = activeDiscussion?.received_from;
    if (!hostId) return null;
    const host = contactsList.find(c => c.id === hostId);
    return host?.status === 'accepted' ? t('disc.notDeliveredHintHost', host.pseudo) : null;
  }, [activeDiscussion?.received_from, contactsList, t]);
  const activeSharedTo = useMemo(() => {
    const names = (activeSharedWith ?? []).flatMap(id => {
      const contact = contactsList.find(c => c.id === id);
      return contact ? [contact.pseudo] : [];
    });
    return names.length > 0 ? names : EMPTY_NAMES;
  }, [activeSharedWith, contactsList]);

  const activeDiscussionMessages = activeDiscussion?.messages;
  const messageRevision = activeDiscussionMessages?.at(-1)?.id;
  const loadedActiveDiscussionId = activeDiscussion?.id;
  const activeDiscussionLanguage = activeDiscussion?.language;
  const activeDiscussionUnseenBasis = activeDiscussion ? unseenBasis(activeDiscussion) : 0;

  const sending = activeDiscussionId ? !!sendingMap[activeDiscussionId] : false;
  // KT-1122 — the validation banners read the server's verdict for the
  // project's latest run (link + durable completion), not the discussion's
  // title or the text of its last message. Re-read as the discussion moves.
  const validationState = useValidationState(
    activeDiscussion?.project_id,
    `${activeDiscussionId ?? ''}:${activeDiscussion?.messages.length ?? 0}:${sending ? 1 : 0}`,
  );
  const interruptedStream =activeDiscussionId ? interruptedStreams[activeDiscussionId] : undefined;
  const durablePartial = activeDiscussion?.partial_response;
  // #220 — the local stream can drop while the server keeps running the agent;
  // only a run the server no longer reports is "interrupted".
  const serverStillRunning = !!allDiscussions.find(d => d.id === activeDiscussionId)?.agent_running;
  const streamLost = !sending && !serverStillRunning;
  const pendingReplySlots = useMemo(() => {
    if (!activeDiscussion || (
      !sending
      && !activeDiscussion.awaiting_agent
      && !activeDiscussion.partial_response
      && !interruptedStream
    )) return [];
    const durable = pendingAgentReplies(activeDiscussion);
    const checkpoint = activeDiscussion.partial_response;
    const fallbackUserMessageId = [...activeDiscussion.messages]
      .reverse()
      .find(message => message.role === 'User')?.id;
    const triggerMessageId = streamingTurnMap[activeDiscussion.id]
      ?? checkpoint?.trigger_message_id
      ?? interruptedStream?.triggerMessageId
      ?? fallbackUserMessageId;
    const streamingAgent = streamingTargetMap[activeDiscussion.id]
      ?? checkpoint?.agent_type
      ?? interruptedStream?.agent
      ?? activeDiscussion.agent;
    if ((!sending && !interruptedStream) || !triggerMessageId || durable.some(reply => (
      reply.triggerMessageId === triggerMessageId && reply.agent === streamingAgent
    ))) {
      return durable;
    }
    return [...durable, {
      id: checkpoint?.message_id ?? `optimistic:${triggerMessageId}:${streamingAgent}`,
      triggerMessageId,
      agent: streamingAgent,
      status: sending ? 'Running' : 'Pending',
    }];
  }, [activeDiscussion, interruptedStream, sending, streamingTargetMap, streamingTurnMap]);
  // The replies on screen: a run shown by one of them is never shown by another.
  const activeDispatches = activeDiscussion && 'active_agent_dispatches' in activeDiscussion
    ? activeDiscussion.active_agent_dispatches
    : undefined;
  const replyIds = useMemo<ReplyIds>(() => ({
    claimed: new Set(pendingReplySlots.map(reply => reply.id)),
    durable: new Set((activeDispatches ?? []).map(dispatch => dispatch.id)),
  }), [activeDispatches, pendingReplySlots]);
  const streamingText = activeDiscussionId ? (streamingMap[activeDiscussionId] ?? '') : '';
  // The turn that is streaming right now, when one is.
  const liveTurnId = activeDiscussionId ? streamingTurnMap[activeDiscussionId] : undefined;
  /** A recovered draft only speaks for the turn it belongs to.
   *
   *  Both fallbacks are keyed by discussion alone, so the PREVIOUS turn's
   *  finished text stayed a candidate — and since the longest wins, it beat the
   *  new turn's first deltas: the room showed the last answer as the new one's
   *  placeholder, then swapped to the real text once it grew past it. Reported
   *  as "a second message, duplicated — well, not quite".
   *
   *  With no live turn there is nothing to mismatch, and the fallbacks do their
   *  actual job: restoring a draft after a reload or a dropped stream. */
  const forTurn = (text: string | undefined, turnId: string | undefined | null) =>
    draftBelongsToTurn(liveTurnId, turnId) ? text : undefined;
  const resilientStreamingText = [
    streamingText,
    forTurn(interruptedStream?.text, interruptedStream?.triggerMessageId),
    forTurn(
      durablePartial?.content,
      durablePartial?.dispatch?.trigger_message_id ?? durablePartial?.trigger_message_id,
    ),
  ]
    .filter((value): value is string => !!value)
    .reduce((longest, value) => value.length > longest.length ? value : longest, '');
  const recoveryDispatchId = durablePartial?.dispatch?.id;
  const recoveryConnectionId = durablePartial?.dispatch?.connection_id
    ?? durablePartial?.connection_id;
  const recoveryAgentLabel = recoveryConnectionId
    ? externalConnections.find(connection => connection.id === recoveryConnectionId)?.display_name
    : undefined;
  const recoveryTriggerId = durablePartial?.dispatch?.trigger_message_id
    ?? durablePartial?.trigger_message_id
    ?? interruptedStream?.triggerMessageId
    ?? undefined;
  const visibleStreamingReply = activeDiscussion && (sending || resilientStreamingText)
    ? pendingReplySlots.find(reply => (
        recoveryDispatchId
          ? reply.id === recoveryDispatchId
          : reply.triggerMessageId === (streamingTurnMap[activeDiscussion.id] ?? recoveryTriggerId)
            && reply.agent === (streamingTargetMap[activeDiscussion.id]
              ?? durablePartial?.agent_type
              ?? interruptedStream?.agent
              ?? activeDiscussion.agent)
      ))
      ?? pendingReplySlots.find(reply => reply.status === 'Running')
      ?? pendingReplySlots[0]
    : undefined;
  // Deferred value for markdown rendering — every SSE chunk pushes a new
  // streamingText, and ReactMarkdown re-parses the whole buffer each time.
  // For long responses (5000+ chars), each parse takes 5-20 ms × 30 fps =
  // saturated main thread. useDeferredValue lets the input/scroll handlers
  // run first; the markdown re-parse happens at lower priority and may be
  // interrupted if a new chunk arrives. Visible lag is ~1 frame at worst.
  const deferredStreamingText = useDeferredValue(resilientStreamingText);

  // Auto-read new agent responses when TTS is enabled
  const prevMsgCountRef = useRef(-1);
  useEffect(() => {
    if (!activeDiscussionMessages) { prevMsgCountRef.current = -1; return; }
    const msgs = activeDiscussionMessages;
    // Skip the first render (initialize the ref) — only speak on subsequent updates
    if (prevMsgCountRef.current < 0) {
      prevMsgCountRef.current = msgs.length;
      return;
    }
    if (ttsEnabled && msgs.length > prevMsgCountRef.current) {
      const newMsgs = msgs.slice(prevMsgCountRef.current);
      const lastAgent = findLastAgentMessage(newMsgs);
      if (lastAgent && !sending) {
        const autoId = lastAgent.id;
        setTtsPlayingMsgId(autoId);
        setTtsState('loading');
        speakText(getTtsWorker, lastAgent.content, activeDiscussionLanguage || 'fr', () => setTtsState('playing'))
          .finally(() => {
            setTtsPlayingMsgId(cur => {
              if (cur === autoId && !isTtsPaused()) { setTtsState('idle'); return null; }
              return cur;
            });
          });
      }
    }
    prevMsgCountRef.current = msgs.length;
  }, [activeDiscussionLanguage, activeDiscussionMessages, ttsEnabled, sending]);

  // ─── Agent access helpers (shared from constants.ts) ─────────────────────
  // KT-2103 — held back at this room's level, as the access line reads it.
  const inContainer = useInContainer();
  const isAgentRestricted = useCallback((agentType: AgentType): boolean =>
    isAgentRestrictedUtil(agentAccess ?? undefined, agentType, roomAccess, inContainer), [agentAccess, roomAccess, inContainer]);
  const codexUnconfinedInContainer = inContainer && isAgentRestrictedUtil(agentAccess ?? undefined, 'Codex', roomAccess);
  const requiresEnable = useCallback((agentType: AgentType): boolean =>
    requiresFullAccessToRun(agentAccess, agentType), [agentAccess]);

  const roomAgentAccess = useCallback((agentType: AgentType) =>
    (supportsAccessLevel(agentType) ? agentLevel(roomAccess, agentType) : null), [roomAccess]);
  const hasFullAccess = useCallback((agentType: AgentType): boolean =>
    roomAgentAccess(agentType)?.level === 'full', [roomAgentAccess]);
  const fullAccessMigrated = useCallback((agentType: AgentType): boolean =>
    roomAgentAccess(agentType)?.migrated === true, [roomAgentAccess]);

  // ─── Effects ─────────────────────────────────────────────────────────────

  // NOTE: Do NOT abort SSE controllers on unmount.
  // The SSE callbacks use Dashboard state setters (sendingMap, streamingMap)
  // which survive page switches. Aborting here would kill in-flight agent
  // streams when the user simply switches tabs, causing the "thinking" loader
  // to disappear. Controllers are cleaned up by cleanupStream (on SSE done)
  // or by the explicit Stop button (handleStop).

  // Fetch available skills, profiles, directives, contacts and dynamic HTTP
  // agents. The connection catalogue is safe metadata: credentials never
  // cross this API boundary.
  // Re-fetch profiles on secret-code unlock so Batman shows up in
  // ChatHeader without a page reload.
  useEffect(() => {
    const refetchProfiles = () => profilesApi.list().then(setAvailableProfiles).catch(() => { /* the picker keeps what it had */ });
    skillsApi.list().then(setAvailableSkills).catch(() => { /* the picker keeps what it had */ });
    refetchProfiles();
    directivesApi.list().then(setAvailableDirectives).catch(() => { /* the picker keeps what it had */ });
    contactsApi.list().then(setContactsList).catch(() => { /* keeps the contacts already shown */ });
    void refetchFormerRooms();
    externalApiConnections.list().then(setExternalConnections).catch(() => { /* the picker keeps what it had */ });
    // Re-read when the ComfyUI card saves a change, and when the tab comes
    // back, so a model chosen elsewhere is offered without a reload.
    const refetchLocalMediaSource = () => comfyuiApi.source()
      .then(source => setLocalMediaSource(source ? { ...source, has_credential: false } : null))
      .catch(() => { /* no local source is offered then */ });
    refetchLocalMediaSource();
    refetchBatchSummaries();
    window.addEventListener('kronn:profiles-changed', refetchProfiles);
    window.addEventListener('kronn:comfyui-changed', refetchLocalMediaSource);
    window.addEventListener('focus', refetchLocalMediaSource);
    return () => {
      window.removeEventListener('kronn:profiles-changed', refetchProfiles);
      window.removeEventListener('kronn:comfyui-changed', refetchLocalMediaSource);
      window.removeEventListener('focus', refetchLocalMediaSource);
    };
  }, [refetchBatchSummaries, refetchFormerRooms]);

  // KT-1108 — frames missed while the page was closed or the socket down.
  const loadRunProgress = useCallback((discId: string) => {
    if (typeof discussionsApi.runProgress !== 'function') return;
    const requestedAt = Date.now();
    discussionsApi.runProgress(discId)
      .then(frames => receiveRunSnapshot(
        discId,
        (frames ?? []).filter((frame): frame is AgentRunProgressFrame => frame.type === 'agent_run_progress'),
        requestedAt,
      ))
      .catch(() => { /* the next live frame brings the same */ });
  }, []);
  useEffect(() => {
    if (activeDiscussionId) loadRunProgress(activeDiscussionId);
  }, [activeDiscussionId, loadRunProgress]);

  // WebSocket-based real-time events (presence, chat, invites).
  const handleWsMessage = useCallback((msg: WsMessage) => {
    // KT-1108 — lands in its own store: only the bubble showing the run re-renders.
    if (msg.type === 'agent_run_progress') {
      receiveRunFrame(msg);
      return;
    }
    // KT-1252 — a workflow step entered, left or changed what it shows in this
    // room: read the room now rather than at the next poll, and its live
    // progress, which may have published before this page could hear it.
    if (msg.type === 'workflow_step_room_changed') {
      if (activeDiscussionId && msg.discussion_id === activeDiscussionId) {
        void reloadDiscussion(activeDiscussionId);
        loadRunProgress(activeDiscussionId);
      }
      return;
    }
    if (msg.type === 'shared_run_updated') {
      // A brand-new media job (not yet in the by-message map) needs a relist
      // so its placeholder appears; a known one's own RunStatusCard
      // self-hydrates via its own scoped subscription.
      if (activeDiscussionId) {
        scheduleMediaJobsRelist(activeDiscussionId);
        // The launch may have come from MCP, the HTTP API, or another open
        // client. Only the local form callback already knows its new anchor;
        // reloading here makes every accepted launch materialize live.
        reloadDiscussion(activeDiscussionId);
      }
    }
    if (msg.type === 'presence') {
      const contact = contactsList.find(c => c.invite_code === msg.from_invite_code);
      if (contact) {
        setContactsOnline(prev => ({ ...prev, [contact.id]: msg.online }));
        // KT-2370 — a give-back is offered once this side has reached the
        // contact at its own address: its card shows the offer then.
        if (msg.online) void refetchFormerRooms();
      }
    }
    // KT-2369 — a contact refused the link: the list shows it to re-pair, and says so.
    // KT-2370 — or someone used the pairing code this side handed out.
    if (msg.type === 'contact_changed') {
      contactsApi.list().then(setContactsList).catch(() => { /* keeps the contacts already shown */ });
      if (msg.change === 'needs_repair') {
        void refetchFormerRooms();
        setContactsOnline(prev => ({ ...prev, [msg.contact_id]: false }));
        toast(t('contacts.peerRefused', msg.pseudo), 'warning');
      } else if (msg.change === 'paired') {
        toast(t('contacts.pairedWith', msg.pseudo), 'success');
        // KT-2370 — whoever redeemed the code is not asked anything here: an
        // invite code is public, so the offer waits on the contact's card.
        void refetchFormerRooms();
      } else {
        void refetchFormerRooms();
      }
    }
    // KT-2369 — a message did not reach a member: its bubble says so.
    if (msg.type === 'message_not_delivered' && activeDiscussionId === msg.discussion_id) {
      reloadDiscussion(msg.discussion_id);
    }
    // Remote peer sent a message in a shared discussion → reload it
    if (msg.type === 'chat_message' || msg.type === 'message_revised') {
      // If we're viewing this discussion, reload to show the new message
      refetchDiscussions();
      if (activeDiscussionId) {
        reloadDiscussion(activeDiscussionId);
      }
    }
    // A federated file finished landing (announced, then fetched + linked to its
    // message) → reload so the attachment renders WITHOUT waiting for the next
    // message. The file federates slightly after its ChatMessage, so the reload
    // on `chat_message` above fired before the file was ready (the "image
    // n'apparaît qu'après un 2e message" glitch).
    if (msg.type === 'file_attached') {
      if (msg.pending) {
        // Announced, binary not fetched yet → flag the message so its bubble
        // shows "📎 téléchargement…" instead of nothing, then reload so the
        // message itself is visible during the download.
        setPendingFileMsgIds(prev => {
          if (prev.has(msg.message_id)) return prev;
          const next = new Set(prev); next.add(msg.message_id); return next;
        });
      } else {
        // Binary fetched + linked → clear the placeholder; the reload below
        // surfaces the real attachment.
        setPendingFileMsgIds(prev => {
          if (!prev.has(msg.message_id)) return prev;
          const next = new Set(prev); next.delete(msg.message_id); return next;
        });
      }
      refetchDiscussions();
      if (activeDiscussionId) {
        reloadDiscussion(activeDiscussionId);
        loadContextFiles(activeDiscussionId);
      }
    }
    // A local API/MCP caller pinned files after posting its message. Messages
    // and context files are cached independently, so reloading only the chat
    // leaves the new thumbnails invisible until the user changes discussion.
    if (msg.type === 'context_files_changed' && activeDiscussionId === msg.discussion_id) {
      loadContextFiles(msg.discussion_id);
    }
    // Refresh the open copy on withdrawal and on a subsequent re-share.
    if (msg.type === 'share_withdrawn' || msg.type === 'discussion_invite') {
      if (activeDiscussionId && activeDiscussion?.shared_id === msg.shared_discussion_id) {
        reloadDiscussion(activeDiscussionId);
      }
    }
    // Remote peer shared a discussion with us → refresh list
    if (msg.type === 'discussion_invite') {
      refetchDiscussions();
      // KT-2371 — this side's own share comes back on the bus too: only a
      // contact's invite is news.
      if (isContactInvite(contactsList, msg.from_invite_code)) {
        toast(t('contacts.sharedByPeer', msg.from_pseudo, msg.title), 'info');
      }
    }
    // Batch workflow run finished — show a toast + refresh the disc list so
    // the sidebar group pill updates from "⏳ 7/12" to "✓ 12/12".
    if (msg.type === 'batch_run_finished') {
      refetchDiscussions();
      // Refresh batch summaries so the "↗ run #N" pastille picks up the
      // just-finalized parent workflow link for this run.
      refetchBatchSummaries();
      // Clear the per-disc "Agent en cours..." indicator for the child that
      // just finished. Batch children are fire-and-forget on the client side
      // (no SSE consumer → cleanupStream never runs), so the WS event is the
      // only signal we get that the agent actually finished.
      setSendingMap(prev => ({ ...prev, [msg.discussion_id]: false }));
      setQueuedMap(prev => ({ ...prev, [msg.discussion_id]: false }));
      // Invariant: sending=false ⟺ no live controller. If this disc's run had
      // been started via SSE (controller set) but ends via this WS event, an
      // orphaned controller would keep the send re-entry guard armed forever —
      // every queued follow-up would re-enqueue instead of firing (stuck queue).
      delete abortControllers.current[msg.discussion_id];
      reloadDiscussion(msg.discussion_id);
      void discussionsApi.get(msg.discussion_id).then(updated => {
        setBatchCompareDiscs(previous => previous.map(discussion =>
          discussion.id === updated.id ? updated : discussion
        ));
      }).catch(() => { /* the comparison keeps its last version */ });
      const name = msg.batch_name ?? 'Batch';
      if (msg.batch_failed === 0) {
        toast(t('qp.batch.toast.ok', name, msg.batch_completed), 'success');
      } else {
        // No 'warning' variant in useToast — use 'info' so the toast still
        // shows distinctively without crashing the type check.
        toast(tp('qp.batch.toast.partial', msg.batch_failed, name, msg.batch_completed), 'warning');
      }
    }
    // Batch child STARTED — set the per-disc "Agent en cours..." indicator on.
    // Batch children run server-side with no SSE consumer on the client, so
    // this WS event is the only signal that an agent actually began. Without
    // it, sendingMap[child] stays unset and an in-flight child shows no spinner
    // (sidebar pill + open chat view). The progress/finished events below clear
    // it. refetchDiscussions() so a child created mid-batch shows up in the list.
    // A batch child is created but throttled (waiting its turn). Mark it
    // "queued" (not "running") so the sidebar shows a distinct state instead
    // of the same spinner as an actually-running child. NO refetch here: these
    // frames arrive N-at-once for a big batch (the children already exist in
    // DB by then) and N back-to-back refetches would burst the API — the
    // started/progress/finished handlers keep the list current.
    if (msg.type === 'batch_run_child_queued') {
      setQueuedMap(prev => ({ ...prev, [msg.discussion_id]: true }));
    }
    if (msg.type === 'batch_run_child_started') {
      // Real start: leaves the queue, becomes running.
      setQueuedMap(prev => ({ ...prev, [msg.discussion_id]: false }));
      setSendingMap(prev => ({ ...prev, [msg.discussion_id]: true }));
      refetchDiscussions();
    }
    // Batch progress tick — refresh the list so the pill ticks live.
    //
    // The event carries the exact child that just settled. Clear only that
    // child's optimistic state; other running/queued siblings remain intact.
    if (msg.type === 'batch_run_progress') {
      setSendingMap(prev => ({ ...prev, [msg.discussion_id]: false }));
      setQueuedMap(prev => ({ ...prev, [msg.discussion_id]: false }));
      delete abortControllers.current[msg.discussion_id];
      void discussionsApi.get(msg.discussion_id).then(updated => {
        setBatchCompareDiscs(previous => previous.map(discussion =>
          discussion.id === updated.id ? updated : discussion
        ));
      }).catch(() => { /* the comparison keeps its last version */ });
      refetchDiscussions();
    }
    // Backend boot recovered in-flight agent partials — refresh the affected
    // discs + tell the user so they don't resend on top of the recovered run.
    if (msg.type === 'partial_response_recovered') {
      refetchDiscussions();
      for (const id of msg.discussion_ids) {
        // Synchronous cleanup FIRST (before the async reload), so a reload
        // failure can't skip it. Drop the stale "sending" indicator left over
        // from before the restart, AND the orphaned SSE controller — otherwise
        // handleSendMessage's re-entry guard stays armed and queued follow-ups
        // re-enqueue forever instead of firing (stuck queue).
        setSendingMap(prev => ({ ...prev, [id]: false }));
        delete abortControllers.current[id];
        reloadDiscussion(id);
        // Recovery is over, so the send that was refused can go through. Fire it
        // automatically — the same contract as a follow-up queued while an agent
        // is thinking. The banner's Cancel clears this entry, which is what makes
        // "auto by default" safe.
        const held = partialPendingRef.current;
        if (held?.discId === id) resendPartialRef.current?.(held);
      }
      toast(tp('disc.partialRecoveredToast', msg.discussion_ids.length), 'info');
    }
    // Backend boot found agent runs that were OWED but never started (queued
    // batch children, or auto-replies not yet spawned) — marked interrupted,
    // NOT re-spawned. Same cleanup as partial recovery: drop the stale loader,
    // refresh, and tell the user so they can relaunch if they want.
    if (msg.type === 'agent_runs_interrupted') {
      refetchDiscussions();
      // One update per map, not per id — a large interrupted batch shouldn't
      // queue 2×N state updates.
      const cleared = Object.fromEntries(msg.discussion_ids.map(id => [id, false] as const));
      setSendingMap(prev => ({ ...prev, ...cleared }));
      // A browser left open across the restart still holds the queued
      // indicator for these ids — clear it too or it sticks forever.
      setQueuedMap(prev => ({ ...prev, ...cleared }));
      for (const id of msg.discussion_ids) {
        delete abortControllers.current[id];
        reloadDiscussion(id);
      }
      toast(tp('disc.agentRunsInterruptedToast', msg.discussion_ids.length), 'info');
    }
  }, [
    abortControllers,
    activeDiscussionId,
    activeDiscussion?.shared_id,
    contactsList,
    loadContextFiles,
    loadRunProgress,
    refetchBatchSummaries,
    refetchFormerRooms,
    refetchDiscussions,
    reloadDiscussion,
    scheduleMediaJobsRelist,
    setQueuedMap,
    setSendingMap,
    t,
    toast,
    tp,
  ]);

  // Reliable presence SNAPSHOT. The `presence` WS events above are edge-triggered
  // (fired only when a peer connects/disconnects), so a frontend that subscribed
  // AFTER a peer came online — or missed the event during a backend rebuild —
  // shows the contact OFFLINE even though it's reachable (the "Romu apparaît hors
  // ligne alors qu'il est connecté" bug). Ping each contact's /health to
  // re-derive the dots; complements the instant edge events.
  const refreshContactsPresence = useCallback(async () => {
    if (contactsList.length === 0) return;
    const entries = await Promise.all(contactsList.map(async (c) => {
      try { return [c.id, await contactsApi.ping(c.id)] as const; }
      catch { return [c.id, false] as const; }
    }));
    setContactsOnline(prev => ({ ...prev, ...Object.fromEntries(entries) }));
  }, [contactsList]);

  // On every WS (re)connect, re-sync so the UI catches up on anything missed
  // while the socket was down (a backend rebuild / dropped connection drops
  // federated chat + presence events with no listener). Inline closure (not a
  // dep) — `reloadDiscussion` is declared further down; it's only *called* after
  // mount, so the temporal-dead-zone caveat that applies to dep arrays here
  // (see handleWsMessage above) doesn't apply to a deferred call.
  const { connected: wsConnected, connectionState: wsConnectionState } = useWebSocket(handleWsMessage, () => {
    refetchDiscussions();
    if (activeDiscussionId) {
      reloadDiscussion(activeDiscussionId);
      loadContextFiles(activeDiscussionId);
      loadRunProgress(activeDiscussionId);
    }
    refreshContactsPresence();
  });
  // #220 — a socket that reconnects within seconds (tab throttling, a missed
  // pong) is not worth a banner: the agent runs server-side either way.
  const realtimeReconnecting = useSustainedFlag(wsConnectionState === 'reconnecting', REALTIME_BANNER_DELAY_MS);

  // Baseline presence poll (every 30s) — edge events handle instant transitions
  // in between; this guarantees the dots converge to the truth even if an event
  // was missed. KT-2372 — and at once when the contact list arrives: the socket
  // usually connects before it loads, so its own refresh saw no contact.
  useEffect(() => {
    void refreshContactsPresence();
    const id = setInterval(refreshContactsPresence, 30000);
    return () => clearInterval(id);
  }, [refreshContactsPresence]);

  // 0.8.3 (#280) — Poll the audit-status of the active discussion's
  // project so we can show a banner when an audit is running. The
  // backend exposes `null` when no audit is in progress and an
  // `AuditProgress` object otherwise. Poll every 8 s while the
  // discussion is open + on a real project; stop when the disc is
  // closed or has no project_id. Banner reads from this state — see
  // the render section below for the JSX. Cheap call (single DB
  // read for the tracker map lookup); no impact on the audit run.
  useEffect(() => {
    const activeProjectId = activeDiscussionId
      ? allDiscussions.find(d => d.id === activeDiscussionId)?.project_id
      : null;
    if (!activeProjectId) {
      setAuditRunningOnActiveProject(false);
      return;
    }
    let cancelled = false;
    const fetchOnce = async () => {
      try {
        const progress = await projectsApi.auditStatus(activeProjectId);
        if (!cancelled) setAuditRunningOnActiveProject(progress !== null);
      } catch {
        // 404 / network → assume no audit, hide the banner. The
        // poll re-tries every 8s so a transient failure self-heals.
        if (!cancelled) setAuditRunningOnActiveProject(false);
      }
    };
    fetchOnce();
    const interval = setInterval(fetchOnce, 8_000);
    return () => {
      cancelled = true;
      clearInterval(interval);
    };
  }, [activeDiscussionId, allDiscussions]);


  // Mark active discussion as seen + sync activeDiscussionId to parent
  useEffect(() => {
    onActiveDiscussionChange(activeDiscussionId);
  }, [activeDiscussionId, onActiveDiscussionChange]);

  useEffect(() => {
    if (activeDiscussionId && activeDiscussionMessages) {
      // 0.8.3 (#277) — guard against the off-by-N+ bug where the
      // list endpoint returns `messages: []` (empty by design,
      // populated only by `discussions.get`). 0.8.7 — the badge
      // counts USER+AGENT messages only (System rows = tool / summary
      // breadcrumbs would inflate it), so we seed `lastSeen` with
      // the same basis used by `unseenBasis` — and take the max with
      // a filtered messages count to defend against the empty-array
      // first-render race from #277.
      const filtered = activeDiscussionMessages.filter(m => m.role !== 'System').length;
      const total = Math.max(filtered, activeDiscussionUnseenBasis);
      markDiscussionSeen(activeDiscussionId, total);
    }
  }, [activeDiscussionId, activeDiscussionMessages, activeDiscussionUnseenBasis, markDiscussionSeen]);

  // Timer for agent activity duration — uses lifted startMap to survive page switches
  useEffect(() => {
    if (sending && activeDiscussionId) {
      // Hoist the (truthy here) id into a const so the closures below see
      // the narrowed string instead of the original `string | null` —
      // avoids non-null assertions and keeps the React-19 lint clean.
      const did = activeDiscussionId;
      // Record start time if not already set
      if (!sendingStartMap[did]) {
        setSendingStartMap(prev => ({ ...prev, [did]: Date.now() }));
      }
      // Update elapsed every second from the persistent start time
      const tick = () => {
        const start = sendingStartMap[did] || Date.now();
        setSendingElapsed(Math.floor((Date.now() - start) / 1000));
      };
      tick();
      sendingTimerRef.current = setInterval(tick, 1000);
    } else {
      if (sendingTimerRef.current) { clearInterval(sendingTimerRef.current); sendingTimerRef.current = null; }
      setSendingElapsed(0);
    }
    return () => { if (sendingTimerRef.current) clearInterval(sendingTimerRef.current); };
  }, [sending, activeDiscussionId, sendingStartMap, setSendingStartMap]);

  // Auto-scroll on new messages, sending state, and streaming. Two rules:
  // 1. We only auto-scroll if the user is "stuck to bottom" — i.e. they
  //    haven't manually scrolled up to read older content. This is the
  //    classic "stick to bottom" pattern from chat UIs (Slack, Discord, …):
  //    if you scroll up, the stream stops yanking you back; if you scroll
  //    back near the bottom, auto-scroll re-engages.
  // 2. The streaming branch is throttled to ~250ms so we don't thrash
  //    layout at every chunk.
  //
  // CRITICAL: we read `stickToBottom` through a ref, NOT as a useEffect
  // dependency. Otherwise scrolling up flips stickToBottom → the effect
  // re-runs → it sees `!stickToBottom` → it incorrectly flags
  // hasNewWhileScrolledUp=true even though no new content has arrived.
  // The pill must only appear when fresh content shows up while the user
  // is already scrolled up — not just because they scrolled up.
  const lastScrollRef = useRef(0);
  const stickToBottomRef = useRef(stickToBottom);
  useEffect(() => { stickToBottomRef.current = stickToBottom; }, [stickToBottom]);
  useKeepBottomOnGrowth(messagesContainerRef, loadedActiveDiscussionId, THREAD_AT_BOTTOM_PX);
  // Jump to the real last message in ONE click. A single `scrollIntoView`
  // aims at the height measured when it fires; on a long discussion the list
  // is still growing under it (lazy markdown, mermaid, media, plan blocks), so
  // the animation lands short and the user has to click again — user feedback
  // 2026-07-27: "on clique 3/4 fois sur la flèche pour arriver tout en bas".
  // We instead re-assert the bottom on every frame for a short window. A
  // "stop once the height looks stable" heuristic isn't enough: late content
  // can land hundreds of ms after the click, well past a few quiet frames. Any
  // real user gesture aborts the pin so we never fight the mouse wheel.
  const bottomSettleRafRef = useRef<number | null>(null);
  const bottomSettleStopRef = useRef<(() => void) | null>(null);
  const scrollToBottomSettled = useCallback(() => {
    bottomSettleStopRef.current?.();
    const container = messagesContainerRef.current;
    if (!container) return;
    // Start the settling window on the first frame that can actually run.
    // When the main thread is busy, measuring from the click can otherwise
    // consume the whole deadline before this callback gets CPU time.
    let deadline: number | null = null;
    const stop = () => {
      if (bottomSettleRafRef.current !== null) cancelAnimationFrame(bottomSettleRafRef.current);
      bottomSettleRafRef.current = null;
      container.removeEventListener('wheel', stop);
      container.removeEventListener('touchstart', stop);
      bottomSettleStopRef.current = null;
    };
    bottomSettleStopRef.current = stop;
    container.addEventListener('wheel', stop, { passive: true });
    container.addEventListener('touchstart', stop, { passive: true });
    const step = () => {
      const el = messagesContainerRef.current;
      if (!el) { stop(); return; }
      const now = performance.now();
      deadline ??= now + 700;
      el.scrollTop = el.scrollHeight;
      if (now > deadline) { stop(); return; }
      bottomSettleRafRef.current = requestAnimationFrame(step);
    };
    bottomSettleRafRef.current = requestAnimationFrame(step);
  }, []);
  useEffect(() => () => bottomSettleStopRef.current?.(), []);
  useEffect(() => {
    if (globalSearchTargetRef.current?.discussionId === loadedActiveDiscussionId) return;
    if (!stickToBottomRef.current) {
      setHasNewWhileScrolledUp(true);
      return;
    }
    chatEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [loadedActiveDiscussionId, activeDiscussion?.messages.length, sending]);
  useEffect(() => {
    if (!streamingText) return;
    if (!stickToBottomRef.current) {
      setHasNewWhileScrolledUp(true);
      return;
    }
    const now = Date.now();
    if (now - lastScrollRef.current < 250) return;
    lastScrollRef.current = now;
    chatEndRef.current?.scrollIntoView({ behavior: 'instant' as ScrollBehavior });
  }, [streamingText]);
  // Re-engage auto-scroll when the user switches discussions: jump to the
  // bottom of the new conversation and reset the stick flag.
  //
  // The two effects below split the work in two steps so the scroll
  // actually lands on the *latest* message instead of the first:
  //   - reset state immediately on disc switch,
  //   - defer the scroll until messages are rendered (driven by the
  //     `activeDiscussion?.messages.length` effect).
  // Pre-fix the scroll fired in the same frame as the switch — the disc
  // detail fetch (`discussionsApi.get`) was still in flight, so
  // `chatEndRef` was beneath an empty container and the user landed on
  // the first message of the previous render. User feedback on
  // 2026-05-09: "quand on clique sur un message d'une discussion, on
  // arrive toujours sur le premier message".
  useEffect(() => {
    setStickToBottom(true);
    setHasNewWhileScrolledUp(false);
  }, [activeDiscussionId]);

  // Scroll to bottom once messages of the active disc are actually
  // present. Triggers on: initial mount, disc switch (after the fetch
  // settles), and every new message length change while sticky.
  // We only auto-scroll on the cold load — once the user has scrolled
  // away the regular `stickToBottom` logic above takes over.
  const lastSettledDiscIdRef = useRef<string | null>(null);
  useEffect(() => {
    if (!activeDiscussion?.id) return;
    if (globalSearchTargetRef.current?.discussionId === activeDiscussion.id) return;
    const isFirstSettle = lastSettledDiscIdRef.current !== activeDiscussion.id;
    if (!isFirstSettle) return;
    if ((activeDiscussion.messages?.length ?? 0) === 0) return;
    lastSettledDiscIdRef.current = activeDiscussion.id;
    // Same late-layout problem as the jump arrow: on a long discussion a
    // one-shot scroll lands a few thousand pixels short (measured: 2 684 px on
    // a 570-message room), so we pin the bottom until the height settles.
    scrollToBottomSettled();
  }, [activeDiscussion?.id, activeDiscussion?.messages.length, scrollToBottomSettled]);

  // Refresh the code count on every discussion. Direct rooms can contain
  // committed agent work too, and orchestrated parent rooms expose their child
  // workspaces through the same endpoint. The Code button remains available at
  // zero so a clean, integrated or unbound workspace is never silently hidden.
  useEffect(() => {
    if (!loadedActiveDiscussionId) {
      setPendingFilesCount(0);
      return;
    }
    if (sending) return; // let the stream finish before polling
    // Focused tests and a frontend hot-reloaded before the backend/client
    // bundle can temporarily expose the previous API surface. Keep the Code
    // button available and retry on the next discussion update instead of
    // crashing the whole transcript.
    if (typeof discussionsApi.gitStatus !== 'function') return;
    let cancelled = false;
    discussionsApi.gitStatus(loadedActiveDiscussionId)
      .then((res: { files?: unknown; committed_files?: unknown }) => {
        if (cancelled) return;
        const files = res?.files ?? [];
        const committed = res?.committed_files ?? [];
        setPendingFilesCount(
          (Array.isArray(files) ? files.length : 0)
          + (Array.isArray(committed) ? committed.length : 0),
        );
      })
      .catch(() => { /* keep last count on transient errors */ });
    return () => { cancelled = true; };
  }, [loadedActiveDiscussionId, activeDiscussion?.messages.length, sending]);

  // Handle prefill from parent (e.g. "validate audit" button on Projects page).
  // KT-587 — an arriving prefill is an event: opening the dialog during the
  // same render is React's own shape for that, and it saves the frame where
  // the page had the prefill but not the dialog.
  // Starts unanswered on purpose: a prefill already present at mount is the
  // common case (the Projects page navigates here with one) and must open the
  // dialog. Seeding this with `prefill` would mark it answered before it was.
  const [answeredPrefill, setAnsweredPrefill] = useState<typeof prefill>(undefined);
  if (prefill && prefill !== answeredPrefill) {
    setAnsweredPrefill(prefill);
    setShowNewDiscussion(true);
  }

  // ─── Callbacks ───────────────────────────────────────────────────────────

  const cleanupStream = useCallback((discId: string, promoteToMessage = true) => {
    // Reported scroll-jump bug: when the SSE stream finishes, the
    // streaming bubble unmounts (driven by `sending=false`) BEFORE the
    // refetch lands the persisted agent message. The DOM briefly loses
    // the bubble's height — the scroll position clamps up to the
    // previous user message — and then the refetch lands and a smooth
    // scroll animates down to the new bottom. The user perceives:
    // "ça remonte au début du message, puis ça redescend".
    //
    // Fix: before flipping `sending=false`, convert the in-memory
    // `streamingMap[discId]` buffer into an OPTIMISTIC agent message on
    // `loadedDiscussions[discId].messages`. The streaming bubble
    // unmounts at the same render where the optimistic bubble mounts
    // — same content, same position, no height delta, no scroll jump.
    // The async refetch arrives shortly after and REPLACES the
    // optimistic with the persisted message (matching content), so the
    // final state converges and no duplicate is left behind.
    const streamedText = latestStreamText(discId);
    const targetAgent = streamingTargetMapRef.current[discId];
    const triggerMessageId = streamingTurnMapRef.current[discId];
    if (promoteToMessage && streamedText.length > 0) {
      setLoadedDiscussions(prev => {
        const disc = prev[discId];
        if (!disc) return prev;
        // Bail out if the last message is already an Agent — guards
        // against double-insert if cleanupStream is called twice
        // (orchestrate cancellation, fast retry, etc.).
        const last = disc.messages[disc.messages.length - 1];
        if (last?.role === 'Agent') return prev;
        return {
          ...prev,
          [discId]: {
            ...disc,
            messages: [...disc.messages, {
              id: `optimistic-agent-${Date.now()}`,
              role: 'Agent' as const,
              channel: 'main' as const,
              content: streamedText,
              agent_type: targetAgent ?? disc.agent,
              timestamp: new Date().toISOString(),
              tokens_used: 0,
              auth_mode: null,
              reply_to_message_id: triggerMessageId ?? null,
            }],
            message_count: disc.message_count + 1,
            non_system_message_count: disc.non_system_message_count + 1,
          },
        };
      });
    }
    clearLogs(discId);
    cleanupStreamBase(discId);
    refetchDiscussions();
    refetchProjects(); // Refresh project audit_status for CTA updates
    reloadDiscussion(discId);
    // Clear the @-mention target — next message goes back to the
    // discussion's default agent unless re-pinged.
    setStreamingTargetMap(prev => {
      const { [discId]: _drop, ...rest } = prev;
      return rest;
    });
    setStreamingTurnMap(prev => {
      const { [discId]: _drop, ...rest } = prev;
      return rest;
    });
    delete receivedStreamTextRef.current[discId];
  }, [clearLogs, cleanupStreamBase, latestStreamText, refetchDiscussions, refetchProjects, reloadDiscussion]);

  // Called by ChatHeader after any inline API update (title, skills, profiles, etc.)
  const handleDiscussionUpdated = useCallback(() => {
    refetchDiscussions();
    if (activeDiscussionId) reloadDiscussion(activeDiscussionId);
  }, [refetchDiscussions, activeDiscussionId, reloadDiscussion]);

  // ChatInput dispatches `kronn:discussion-updated` after auto-activating
  // skills (or any future inline mutation that doesn't go through
  // ChatHeader). Pre-fix this event was emitted but had no listener,
  // so the sidebar + chips kept the old skill_ids until a manual
  // refresh — fixed here by mirroring the WsMessage `chat_message`
  // path: refetch the list + reload the active disc.
  useEffect(() => {
    window.addEventListener('kronn:discussion-updated', handleDiscussionUpdated);
    return () => window.removeEventListener('kronn:discussion-updated', handleDiscussionUpdated);
  }, [handleDiscussionUpdated]);

  // Agent switches stay silent. The backend attaches the handoff to the next
  // real user message, so changing provider never spends tokens by itself.
  const handleAgentSwitch = useCallback((_newAgent: AgentType) => {
    if (!activeDiscussionId) return;
    reloadDiscussion(activeDiscussionId);
    refetchDiscussions();
  }, [activeDiscussionId, reloadDiscussion, refetchDiscussions]);

  // Refetch projects when viewing a briefing/validation discussion to get fresh audit_status
  useEffect(() => {
    if (!activeDiscussionId) return;
    const disc = allDiscussions.find(d => d.id === activeDiscussionId);
    if (disc && (isBriefingDisc(disc.title) || isValidationDisc(disc.title))) {
      refetchProjects();
    }
  }, [activeDiscussionId, allDiscussions, refetchProjects]);

  // Handle auto-run: open existing discussion and trigger agent (e.g. after full audit)
  // Uses a ref to track the pending run so that re-renders (from onAutoRunConsumed/refetch)
  // don't cancel the timeout via effect cleanup.
  // Ensure the sidebar groups containing a discussion are expanded when navigating to it
  const ensureDiscussionVisible = useCallback((discId: string) => {
    const disc = allDiscussions.find(d => d.id === discId);
    if (!disc) return;
    setCollapsedDiscGroups(prev => {
      const next = new Set(prev);
      let changed = next.delete('__projects__');
      // Uncollapse the project group
      if (disc.project_id) {
        if (next.has(disc.project_id)) { next.delete(disc.project_id); changed = true; }
        if (!disc.workflow_run_id && next.delete(`conversations::${disc.project_id}`)) changed = true;
        // Uncollapse the org group
        const proj = projects.find(p => p.id === disc.project_id);
        if (proj) {
          const org = getProjectGroup(proj, t('disc.local'), t('disc.local'));
          const orgKey = `org::${org}`;
          if (next.has(orgKey)) { next.delete(orgKey); changed = true; }
        }
      } else {
        // Global discussion
        if (next.has('__global__')) { next.delete('__global__'); changed = true; }
      }
      return changed ? next : prev;
    });
  }, [allDiscussions, projects, t]);

  // Ensure the active discussion is visible in the sidebar once data is loaded
  const initialVisibilityDone = useRef(false);
  useEffect(() => {
    if (initialVisibilityDone.current) return;
    const targetId = activeDiscussionId;
    if (targetId && allDiscussions.length > 0) {
      ensureDiscussionVisible(targetId);
      initialVisibilityDone.current = true;
    }
  }, [activeDiscussionId, allDiscussions.length, ensureDiscussionVisible]);

  const pendingAutoRun = useRef<string | null>(null);
  useEffect(() => {
    if (!autoRunDiscussionId || pendingAutoRun.current === autoRunDiscussionId) return;
    const discId = autoRunDiscussionId;
    pendingAutoRun.current = discId;
    onAutoRunConsumed?.();

    // Select the discussion, uncollapse its group, and show loader immediately
    setActiveDiscussionId(discId);
    ensureDiscussionVisible(discId);
    setSendingMap(prev => ({ ...prev, [discId]: true }));
    setStreamingMap(prev => ({ ...prev, [discId]: '' }));
    refetchDiscussions();

    // Trigger agent run after a short delay to let discussion load in sidebar
    const controller = new AbortController();
    registerAbortController(abortControllers, discId, controller);
    setTimeout(async () => {
      pendingAutoRun.current = null;
      if (controller.signal.aborted) return;
      await discussionsApi.runAgent(
        discId,
        (text) => appendRememberedStreamChunk(discId, text),
        () => cleanupStream(discId),
        (error) => onStreamError(discId, () => { console.error('Agent error:', error); const e = userError(error); if (e.includes('checked out') || e.includes('worktree')) { setWorktreeError(e); } else { toast(e, 'error'); } cleanupStream(discId); }),
        controller.signal,
        beginLogs(discId),
      );
    }, 500);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoRunDiscussionId]);

  // Handle open-discussion: just select it without triggering agent (e.g. Resume Validation)
  useEffect(() => {
    if (!openDiscussionId) return;
    // Wait until allDiscussions is loaded before trying to ensure visibility
    if (allDiscussions.length === 0) return;
    setActiveDiscussionId(openDiscussionId);
    ensureDiscussionVisible(openDiscussionId);
    onOpenDiscConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openDiscussionId, addressToken, allDiscussions.length]);

  // ── Cross-page navigation: WorkflowDetail "📋 N conversations" → here ──
  // The chip click navigates here with the batch as an arrival intent, which
  // the route hands down as `focusBatchId`.
  // We expand the matching project + batch group, then scroll to it. The
  // shared collection uses the same section id for rendering and navigation.
  useEffect(() => {
    if (!focusBatchId || allDiscussions.length === 0) return;
    const childDisc = allDiscussions.find(d => d.workflow_run_id === focusBatchId);
    if (!childDisc) {
      // Batch not in the current discs list (deleted? still loading?). Ack
      // anyway so we don't loop on the same id forever.
      onFocusBatchConsumed?.();
      return;
    }
    ensureDiscussionVisible(childDisc.id);
    const batchKey = `batch::${focusBatchId}`;
    setOpenBatchRuns(prev => {
      const next = new Set(prev);
      next.add(focusBatchId);
      return next;
    });
    if (focusBatchMode === 'compare') {
      const children = allDiscussions.filter(discussion => discussion.workflow_run_id === focusBatchId);
      const summary = batchSummaries.find(item => item.run_id === focusBatchId);
      openBatchCompare(
        focusBatchId,
        summary?.batch_name || summary?.quick_prompt_name || t('disc.compare.title'),
        children.map(discussion => discussion.id),
      );
    }
    // Defer the scroll one tick so the just-uncollapsed nodes have time to render.
    requestAnimationFrame(() => {
      const el = Array.from(document.querySelectorAll<HTMLElement>('[data-section-id^="batch::"]'))
        .find(section => section.dataset['sectionId'] === batchKey);
      el?.scrollIntoView?.({ behavior: 'smooth', block: 'center' });
    });
    onFocusBatchConsumed?.();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusBatchId, focusBatchMode, allDiscussions.length, batchSummaries, openBatchCompare, t]);

  // The address names a comparison (Back, a reload, a shared link): open it
  // from its run, which knows the discussions it compares; an address without
  // one closes the comparison. What the page itself just opened or closed is
  // already in place.
  const shownCompareRunId = batchCompare?.runId ?? null;
  const shownCompareRef = useRef(shownCompareRunId);
  useEffect(() => { shownCompareRef.current = shownCompareRunId; }, [shownCompareRunId]);
  useEffect(() => {
    if (!onCompareChange || compareRunId === shownCompareRef.current) return;
    if (!compareRunId) {
      setBatchCompare(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const details = await workflowsApi.getBatchCompareDetails(compareRunId);
        if (cancelled) return;
        const summary = batchSummaries.find(item => item.run_id === compareRunId);
        showBatchCompare(
          compareRunId,
          summary?.batch_name || summary?.quick_prompt_name || t('disc.compare.title'),
          details.evaluations.map(evaluation => evaluation.discussion_id),
        );
      } catch (error) {
        if (!cancelled) toast(userError(error), 'error');
      }
    })();
    return () => { cancelled = true; };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [compareRunId, addressToken]);

  // Child answers arrive independently. Refresh the open cockpit whenever a
  // child's durable message count changes, without replacing it by N chats.
  const batchCompareVersion = batchCompare
    ? batchCompare.discIds.map(id => {
      const disc = allDiscussions.find(item => item.id === id);
      return `${id}:${disc?.message_count ?? 0}:${disc?.awaiting_agent ?? false}`;
    }).join('|')
    : '';
  useEffect(() => {
    if (!batchCompare || !batchCompareVersion) return;
    const discIds = batchCompare.discIds;
    void (async () => { await refreshBatchCompare(discIds); })();
  }, [batchCompareVersion, batchCompare, refreshBatchCompare]);

  const handleCreateDiscussion = async (config: NewDiscConfig) => {
    let disc;
    try {
      // KT-545 — the discussion's sticky connection (persisted on the
      // `discussions` row) comes from whichever initial target is the
      // primary discussion agent, so ordinary replies with no explicit
      // @mention keep resolving through the same named connection.
      const primaryConnectionId = config.initialTargets?.find(
        target => target.kind === 'discussion_agent' && target.agent_type === config.agent,
      )?.connection_id ?? null;
      disc = await discussionsApi.create({
        project_id: config.projectId,
        title: config.title,
        agent: config.agent,
        connection_id: primaryConnectionId,
        language: configLanguage ?? 'fr',
        initial_prompt: config.prompt,
        initial_targets: config.initialTargets ?? config.targetAgents.map(agent => ({
          kind: agent === config.agent ? 'discussion_agent' : 'agent',
          agent_type: agent,
          tier: config.targetTiers[agent] ?? config.tier,
        })),
        ...(config.skillIds.length > 0 ? { skill_ids: config.skillIds } : {}),
        ...(config.profileIds.length > 0 ? { profile_ids: config.profileIds } : {}),
        ...(config.directiveIds.length > 0 ? { directive_ids: config.directiveIds } : {}),
        ...(config.workspaceMode === 'Isolated' ? {
          workspace_mode: 'Isolated',
          ...(config.baseBranch.trim() ? { base_branch: config.baseBranch.trim() } : {}),
        } : {}),
        ...(config.tier !== 'default' ? { tier: config.tier } : {}),
        // KT-1994 — the picker's « Personnalisé »: an exact model that wins over the tier.
        ...(config.model ? { model: config.model } : {}),
        // A disc created as a waiting room for invited peers must not keep a
        // live discussion agent. The `agent` above is only a placeholder for a
        // NOT NULL column — left active, the first invited CLI produced a
        // DOUBLE answer (native + CLI). The header re-enables it in one click.
        ...(config.launchAgentNow ? {} : { no_agent: true }),
      });
    } catch (e) {
      // KT-2209 — a refused creation (an Isolated worktree that cannot be
      // made, a path in its reason) is shown whole; KT-2323 — one refused for
      // its agents in the interface's language.
      toast(launchRefusal(t, e, agents) ?? localizedRefusal(e, t, tp, locale), 'error');
      return;
    }
    setShowNewDiscussion(false);
    setActiveDiscussionId(disc.id);
    refetchDiscussions();
    if (config.readiness?.length) {
      const readiness = config.readiness;
      setReadinessByDisc(prev => ({ ...prev, [disc.id]: readiness }));
    }

    // Upload pending context files (from NewDiscussionForm) before running agent
    if (config.pendingFiles?.length) {
      for (const file of config.pendingFiles) {
        try {
          const resp = await discussionsApi.uploadContextFile(disc.id, file);
          setContextFilesMap(prev => ({
            ...prev,
            [disc.id]: [...(prev[disc.id] ?? []), resp.file],
          }));
        } catch (e) {
          toast(`${file.name}: ${localizedRefusal(e, t, tp, locale)}`, 'error');
        }
      }
      // Pin them to the FIRST message (the initial_prompt). Unlike the in-disc
      // composer, the popup uploads after the first message exists and runs via
      // runAgent (which doesn't link), so without this they'd stay pending and
      // get vacuumed into message #2 on the next send. create() returns the
      // initial User message, so its id is right here.
      const firstMsgId = disc.messages?.find(m => m.role === 'User')?.id ?? disc.messages?.[0]?.id;
      if (firstMsgId) {
        try {
          await discussionsApi.linkPendingContextFiles(disc.id, firstMsgId);
          await loadContextFiles(disc.id);
        } catch (e) {
          if (isLocalizedRefusal(e)) toast(localizedRefusal(e, t, tp, locale), 'error');
          else console.warn('[create] link pending files failed:', e);
        }
      }
    }

    const start = () => launchNewDiscussion(disc.id, config);
    if (config.accessLevel) {
      setNewRoomAccess({ id: disc.id, level: config.accessLevel, start });
      return;
    }
    await start();
  };

  const launchNewDiscussion = async (discId: string, config: NewDiscConfig) => {
    // 0.8.6 phase 2 — disc-first refactor. When the user explicitly
    // chose NOT to launch an agent, the disc is created empty and
    // becomes a waiting room for invited peers ([+ Inviter] in the
    // header). Skip the CLI kick-off entirely — no streaming, no
    // tokens, no worktree setup. The first message (`initial_prompt`)
    // is already stored as part of `discussions.create`.
    if (!config.launchAgentNow) {
      toast(t('disc.discFirstCreatedToast'), 'success');
      return;
    }

    const controller = new AbortController();
    registerAbortController(abortControllers, discId, controller);
    setSendingMap(prev => ({ ...prev, [discId]: true }));
    setStreamingMap(prev => ({ ...prev, [discId]: '' }));
    const firstTarget = config.targetAgents[0];
    if (firstTarget) {
      setStreamingTargetMap(prev => ({ ...prev, [discId]: firstTarget }));
    }
    await discussionsApi.runAgent(
      discId,
      (text) => appendRememberedStreamChunk(discId, text),
      () => cleanupStream(discId),
      (error) => onStreamError(discId, () => { console.error('Agent error:', error); const e = userError(error); if (e.includes('checked out') || e.includes('worktree')) { setWorktreeError(e); } else { toast(e, 'error'); } cleanupStream(discId); }),
      controller.signal,
      beginLogs(discId),
      undefined,
      () => {
        // `/run` materializes one durable dispatch per initial target before
        // opening the SSE response. Refresh immediately so every independent
        // responder gets its own placeholder, including the queued ones.
        reloadDiscussion(discId);
        refetchDiscussions();
      },
    );
  };

  const handleCreateMediaDiscussion = async (
    config: Pick<NewDiscConfig, 'title' | 'agent' | 'projectId' | 'tier'> & {
      connectionId: string | null;
    },
  ): Promise<string> => {
    const disc = await discussionsApi.create({
      project_id: config.projectId,
      title: config.title,
      agent: config.agent,
      connection_id: config.connectionId,
      language: configLanguage ?? 'fr',
      initial_prompt: '',
      initial_targets: [],
      ...(config.tier !== 'default' ? { tier: config.tier } : {}),
      no_agent: true,
    });
    setActiveDiscussionId(disc.id);
    refetchDiscussions();
    return disc.id;
  };

  const handleSendMessage = async (
    msg: string,
    targets: MessageTarget[] = [],
    targetAll = false,
    replyTargetId?: string,
    channel: MessageChannel = 'main',
  ) => {
    if (!activeDiscussionId || !msg.trim()) return;
    if (shareWithdrawn && channel !== 'note') {
      toast(t('disc.shareWithdrawn'), 'warning');
      return;
    }
    const discId = activeDiscussionId;

    if (channel === 'note') {
      stopTts();
      revealDiscussionNotes();
      // KT-580 — an open notes panel must show the note that was just written,
      // not wait to be reopened.
      setNotesRefresh(current => current + 1);
      const clientMessageId = newClientMessageId();
      optimisticMessageIdsRef.current.add(clientMessageId);
      setReplyToMessageId(null);
      setLoadedDiscussions(prev => {
        const disc = prev[discId];
        if (!disc) return prev;
        return {
          ...prev,
          [discId]: {
            ...disc,
            messages: [...disc.messages, {
              id: clientMessageId,
              role: 'User' as const,
              channel: 'note' as const,
              content: msg,
              agent_type: null,
              timestamp: new Date().toISOString(),
              tokens_used: 0,
              auth_mode: null,
              target_agent: null,
              reply_to_message_id: replyTargetId ?? null,
            }],
            message_count: disc.message_count + 1,
            non_system_message_count: disc.non_system_message_count + 1,
          },
        };
      });

      let accepted = false;
      let settled = false;
      const rollback = () => {
        if (settled) return;
        settled = true;
        optimisticMessageIdsRef.current.delete(clientMessageId);
        setLoadedDiscussions(prev => {
          const disc = prev[discId];
          if (!disc) return prev;
          return {
            ...prev,
            [discId]: {
              ...disc,
              messages: disc.messages.filter(message => message.id !== clientMessageId),
              message_count: Math.max(0, disc.message_count - 1),
              non_system_message_count: Math.max(0, disc.non_system_message_count - 1),
            },
          };
        });
        publishMessageSendSettled(discId, msg, 'refused');
      };

      try {
        await discussionsApi.sendMessageStream(
          discId,
          {
            content: msg,
            channel: 'note',
            targets: [],
            target_all: false,
            target_agents: [],
            client_message_id: clientMessageId,
            ...(replyTargetId === undefined ? {} : { reply_to_message_id: replyTargetId }),
          },
          () => undefined,
          () => {
            if (!accepted) rollback();
          },
          error => onStreamError(discId, () => {
            if (!accepted) rollback();
            toast(userError(error), 'error');
          }),
          undefined,
          undefined,
          undefined,
          () => {
            accepted = true;
            settled = true;
            optimisticMessageIdsRef.current.delete(clientMessageId);
            publishMessageSendSettled(discId, msg, 'accepted');
            refetchDiscussions();
            reloadDiscussion(discId);
            loadContextFiles(discId);
            markDiscussionSeen(discId, activeDiscussion ? unseenBasis(activeDiscussion) + 1 : 1);
          },
        );
      } catch (error) {
        if (!accepted) rollback();
        toast(userError(error), 'error');
      }
      return;
    }

    // Synchronous re-entry guard: `sending` is derived from `sendingMap`
    // which only flips true inside the SSE `onStart` callback (backend
    // round-trip ~100 ms-2 s). A fast double / triple click on Send fires
    // before that flip and runs handleSendMessage in parallel — both
    // calls see `sending=false` from the same render closure, both
    // optimistically insert a user message, and both call
    // `sendMessageStream`, producing 2-3 parallel agent runs on the same
    // disc with duplicate user messages in the transcript.
    //
    // `abortControllers.current[discId]` is set synchronously a few
    // lines below; presence here means a previous call is in-flight.
    //
    // 0.8.8 — instead of dropping a message typed mid-stream, QUEUE it
    // (CLI-style). `useMessageQueue` drains one per completion edge, so the
    // queued follow-up auto-fires when the current run finishes. The double-
    // click guard is preserved: `abortControllers.current[discId]` is set
    // synchronously, so a fast second click within the same tick enqueues
    // rather than launching a parallel run.
    if (sendingMap[discId] || abortControllers.current[discId]) {
      const queued = enqueueMessage(msg, targets, targetAll, replyTargetId);
      setReplyToMessageId(null);
      clearReplyDraft(discId);
      // `enqueueMessage` reports success only after localStorage owns the
      // stable UUID. The composer may clear at that durable client boundary;
      // the outbox keeps retrying until the backend returns an accepted (or
      // duplicate) receipt for the same identity.
      if (queued) {
        publishMessageSendSettled(discId, msg, 'accepted');
      } else {
        publishMessageSendSettled(discId, msg, 'refused');
        toast(t('disc.queuedPersistFailed'), 'error');
      }
      return;
    }
    stopTts();
    const send = JSON.stringify([msg, targets, targetAll, replyTargetId ?? null]);
    const unconfirmed = unconfirmedSendRef.current[discId];
    delete unconfirmedSendRef.current[discId];
    const clientMessageId = unconfirmed?.send === send ? unconfirmed.id : newClientMessageId();
    // A reload may already show the message the lost send saved.
    const alreadyShown = !!loadedDiscussions[discId]?.messages.some(m => m.id === clientMessageId);
    optimisticMessageIdsRef.current.add(clientMessageId);
    if (replyTargetId) saveReplyDraft(discId, replyTargetId, clientMessageId);

    // Optimistically add user message to loadedDiscussions so it appears immediately
    setLoadedDiscussions(prev => {
      const disc = prev[discId];
      if (!disc || alreadyShown) return prev;
      return {
        ...prev,
        [discId]: {
          ...disc,
          messages: [...disc.messages, {
            id: clientMessageId,
            role: 'User' as const,
            channel: 'main' as const,
            content: msg,
            agent_type: null,
            timestamp: new Date().toISOString(),
            tokens_used: 0,
            auth_mode: null,
            target_agent: targets[0]?.agent_type ?? null,
            reply_to_message_id: replyTargetId ?? null,
          }],
          message_targets: {
            ...(disc.message_targets ?? {}),
            [clientMessageId]: targets,
          },
          message_count: disc.message_count + 1,
          non_system_message_count: disc.non_system_message_count + 1,
        },
      };
    });

    const controller = new AbortController();
    setReplyToMessageId(null);
    abortControllers.current[discId] = controller;
    setStreamingTurnMap(prev => ({ ...prev, [discId]: clientMessageId }));
    setStreamingMap(prev => ({ ...prev, [discId]: '' }));
    // Track the pinged agent so the streaming placeholder ("Codex · Agent
    // running…") shows the right name and color while we wait for the first
    // chunk. Without this the placeholder always shows the discussion's
    // default agent — the user pings @codex but sees Claude Code spinning,
    // which makes the @-mention feel broken.
    const primaryTarget = targets[0]?.agent_type;
    if (primaryTarget) {
      setStreamingTargetMap(prev => ({ ...prev, [discId]: primaryTarget }));
    } else {
      setStreamingTargetMap(prev => {
        const { [discId]: _drop, ...rest } = prev;
        return rest;
      });
    }

    // The optimistic User row above carries the durable id (clientMessageId).
    // It is confirmed only by the `accepted` receipt; an error BEFORE that
    // receipt (partial_pending, invalid id) means the backend never persisted
    // it, so the row must be rolled back or the UI shows a phantom "sent"
    // message. `accepted` always precedes any post-persistence error, so
    // `!acceptedReceipt` reliably means "not persisted".
    let acceptedReceipt = false;
    let sendSettlementPublished = false;
    let sendErrorHandled = false;
    const publishSettlement = (settlement: 'accepted' | 'refused') => {
      if (sendSettlementPublished) return;
      sendSettlementPublished = true;
      publishMessageSendSettled(discId, msg, settlement);
    };
    const revertOptimisticUserRow = () => {
      if (alreadyShown) return;
      setLoadedDiscussions(prev => {
        const disc = prev[discId];
        if (!disc) return prev;
        const { [clientMessageId]: _removedTarget, ...remainingTargets } = disc.message_targets ?? {};
        return {
          ...prev,
          [discId]: {
            ...disc,
            messages: disc.messages.filter(m => m.id !== clientMessageId),
            message_targets: remainingTargets,
            message_count: Math.max(0, disc.message_count - 1),
            non_system_message_count: Math.max(0, disc.non_system_message_count - 1),
          },
        };
      });
    };
    const handleSendError = (error: string, refusal?: ApiRequestError) => {
      if (sendErrorHandled) return;
      sendErrorHandled = true;
      onStreamError(discId, () => handleHeldSendError(error, refusal));
    };
    const handleHeldSendError = (error: string, refusal?: ApiRequestError) => {
      console.error('Agent error:', error);
      if (!acceptedReceipt) {
        unconfirmedSendRef.current[discId] = { send, id: clientMessageId };
        optimisticMessageIdsRef.current.delete(clientMessageId);
        revertOptimisticUserRow();
        if (replyTargetId) {
          saveReplyDraft(discId, replyTargetId);
          setReplyToMessageId(current => current ?? replyTargetId);
        }
        publishSettlement('refused');
      }
      const errStr = refusal ? error : userError(error);
      if (!refusal && (errStr.includes('checked out') || errStr.includes('worktree'))) {
        setWorktreeError(errStr);
      } else if (!refusal && errStr.includes('partial_pending')) {
        // Backend refused: previous run still in recovery. Surface a banner with
        // a one-click force instead of a modal — `confirm()` freezes the whole
        // tab, and the user cannot even copy their text while waiting.
        // Pull the id out of the error payload so the banner can name what is
        // blocking. Without it the user reads "a previous reply" and has no way
        // to identify it — the exact complaint that opened KT-251.
        let blockingMessageId: string | undefined;
        try {
          const parsed = JSON.parse(errStr.slice(errStr.indexOf('{')));
          if (typeof parsed?.blocking_message_id === 'string') {
            blockingMessageId = parsed.blocking_message_id;
          }
        } catch {
          // Older backend, or a non-JSON error: the banner degrades to its
          // previous wording rather than failing the send path.
        }
        setPartialPending({
          discId,
          message: msg,
          targets,
          targetAll,
          ...(replyTargetId === undefined ? {} : { replyTargetId }),
          ...(blockingMessageId === undefined ? {} : { blockingMessageId }),
        });
      } else {
        toast(errStr, 'error');
      }
      // A post-acceptance transport failure (backend rebuild, network cut,
      // laptop sleep) is not proof that the durable run failed. Preserve the
      // visible text locally while the five-second detail poll reconnects and
      // reconciles it with `partial_response` or the terminal Agent message.
      const visiblePartial = latestStreamText(discId);
      if (acceptedReceipt && visiblePartial?.trim()) {
        setInterruptedStreams(previous => ({
          ...previous,
          [discId]: {
            text: visiblePartial,
            triggerMessageId: clientMessageId,
            agent: primaryTarget ?? activeDiscussion?.agent ?? 'ClaudeCode',
          },
        }));
      }
      cleanupStream(discId, false);
    };
    try {
      // KT-619 — a `kronn-important` fence in the body is a request to publish a
      // steering card. The rules, and the Stop that can land during the proof
      // round-trip, live in `preparePublication` where they can be tested.
      const prepared = await preparePublication({
        grant: publicationGrant,
        content: msg,
        discussionId: discId,
        signal: controller.signal,
        issueProof: publicationCredentials.proof,
        onRefused: () => toast(t('disc.important.proofRefused'), 'error'),
      });
      if (prepared.outcome === 'abandon') {
        // The user asked for this, so it is reverted quietly: an error toast
        // about their own Stop is noise.
        optimisticMessageIdsRef.current.delete(clientMessageId);
        revertOptimisticUserRow();
        if (replyTargetId) {
          saveReplyDraft(discId, replyTargetId);
          setReplyToMessageId(current => current ?? replyTargetId);
        }
        publishSettlement('refused');
        cleanupStream(discId, false);
        return;
      }
      const publication = prepared.fields;
      await discussionsApi.sendMessageStream(
        discId,
        {
          content: msg,
          channel: 'main',
          targets,
          target_all: targetAll,
          // Compatibility projection for older peers during rolling upgrades.
          target_agents: targets.map(target => target.agent_type),
          ...(primaryTarget ? { target_agent: primaryTarget } : {}),
          client_message_id: clientMessageId,
          ...(replyTargetId === undefined ? {} : { reply_to_message_id: replyTargetId }),
          ...publication,
        },
        (text) => appendRememberedStreamChunk(discId, text),
        () => {
          // A cleanly closed stream without an acceptance receipt must not
          // consume the draft. This is a protocol failure, equivalent to a
          // pre-persistence refusal from the composer's perspective.
          if (!acceptedReceipt) {
            handleSendError(t('stream.sendLost'));
            return;
          }
          cleanupStream(discId);
        },
        handleSendError,
        controller.signal,
        () => {
          setSendingMap(prev => ({ ...prev, [discId]: true }));
        },
        beginLogs(discId),
        () => {
          acceptedReceipt = true;
          optimisticMessageIdsRef.current.delete(clientMessageId);
          if (clearReplyDraft(discId, clientMessageId)) {
            setReplyToMessageId(current => current === replyTargetId ? null : current);
          }
          publishSettlement('accepted');
          refetchDiscussions();
          // The durable receipt is emitted only after the message commit and
          // pending-file link. Reconcile on that event rather than on HTTP
          // headers, which can also precede an SSE error.
          reloadDiscussion(discId);
          loadContextFiles(discId);
          // KT-619 — a card published by THIS send. The bar refreshes when a
          // new durable message ARRIVES, which is an agent's message coming
          // back from the server; the message we just wrote ourselves never
          // arrives, so without this the first card in a discussion stayed
          // invisible until the discussion was reopened. The receipt is
          // emitted after the commit, and the card is written in the same
          // transaction, so by here it exists or it never will.
          if (publication.publication_proof) refreshImportantMessages(discId);
          // The optimistic update above bumped both counts by 1 (the freshly
          // queued User message); seed lastSeen with the matching non-System
          // basis so the badge resolves to 0 without waiting on the next tick.
          markDiscussionSeen(discId, activeDiscussion ? unseenBasis(activeDiscussion) + 1 : 1);
        },
      );
    } catch (error) {
      handleSendError(error instanceof Error ? error.message : String(error));
    }
  };

  // QP chain — load QPs, queue one mid-stream, auto-fire on the sending
  // true→false edge. Extracted to hooks/useQpChain.ts.
  const { chainableQPs, queuedQP, queueQP, cancelQueuedQP } = useQpChain({
    sending,
    onFire: handleSendMessage,
  });

  // Persist one outbox entry without attaching its SSE lifecycle to the
  // currently rendered stream. `defer_dispatch` commits the User row and
  // Pending dispatch atomically; the backend scheduler starts it only after
  // the discussion's current runner releases its claim.
  const persistQueuedMessage = useCallback(async (
    discId: string,
    queued: QueuedMessage,
    control: QueuedMessageControl,
  ) => {
    const prepared = await preparePublication({
      grant: publicationGrant,
      content: queued.content,
      discussionId: discId,
      signal: control.signal,
      issueProof: publicationCredentials.proof,
      onRefused: () => toast(t('disc.important.proofRefused'), 'error'),
    });
    if (prepared.outcome === 'abandon' || !control.beginPersist()) return;
    // The proof exists only in this call, never in the durable queue. Every
    // retry uses its stable message id but obtains a fresh proof.
    const publication = prepared.fields;
    await new Promise<void>((resolve, reject) => {
      let accepted = false;
      const refuseBeforeReceipt = (error: string, refusal?: ApiRequestError) => {
        if (!accepted) reject(new Error(refusal ? error : userError(error)));
      };
      void discussionsApi.sendMessageStream(
        discId,
        {
          content: queued.content,
          channel: 'main',
          targets: queued.targets ?? [],
          target_all: queued.targetAll ?? false,
          target_agents: (queued.targets ?? []).map(target => target.agent_type),
          ...(queued.targets?.[0] ? { target_agent: queued.targets[0].agent_type } : {}),
          client_message_id: queued.id,
          defer_dispatch: true,
          ...(queued.replyToMessageId === undefined ? {} : { reply_to_message_id: queued.replyToMessageId }),
          ...publication,
        },
        () => undefined,
        () => {
          if (!accepted) refuseBeforeReceipt('Message stream closed before persistence receipt');
        },
        refuseBeforeReceipt,
        undefined,
        undefined,
        undefined,
        () => {
          accepted = true;
          resolve();
          refetchDiscussions();
          reloadDiscussion(discId);
          loadContextFiles(discId);
          if (publication.publication_proof) refreshImportantMessages(discId);
        },
      ).catch(error => refuseBeforeReceipt(error instanceof Error ? error.message : String(error)));
    });
  }, [loadContextFiles, publicationGrant, refetchDiscussions, reloadDiscussion, t, toast]);

  // Durable CLI-style outbox — entries are written locally before acceptance,
  // then reconciled against the backend with a stable client_message_id.
  const {
    queue: queuedMessages,
    enqueue: enqueueMessage,
    removeQueued: removeQueuedMessage,
    retryQueued: retryQueuedMessage,
    clearQueue: clearMessageQueue,
    cancelPreparing: cancelQueuedPreparation,
  } = useMessageQueue({
    discId: activeDiscussionId,
    onPersist: persistQueuedMessage,
    prepareBeforePersist: true,
  });

  // Queued follow-ups now live inside the scrollable transcript. Keep the
  // same stick-to-bottom contract as streamed chunks so a newly queued turn is
  // visible immediately, while a user reading older messages only gets the
  // non-disruptive "new content" affordance.
  useEffect(() => {
    if (queuedMessages.length === 0) return;
    const frame = requestAnimationFrame(() => {
      if (stickToBottomRef.current) {
        chatEndRef.current?.scrollIntoView({ behavior: 'smooth' });
      } else {
        setHasNewWhileScrolledUp(true);
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [queuedMessages.length]);

  const handleStop = () => {
    if (!activeDiscussionId) return;
    const discId = activeDiscussionId;
    cancelQueuedPreparation();
    // Backend cancellation FIRST — without this the agent keeps
    // running and burning tokens after the user clicked Stop.
    // Pre-fix the local abort just disconnected the SSE channel; the
    // backend's `tx.is_closed()` branch is "keep running to save
    // result in DB", so the agent finished its long thought + saved
    // a full response *despite* the user explicitly stopping.
    discussionsApi.stop(discId).catch((e) => {
      console.warn('Backend stop failed (continuing local abort):', e);
    });
    const controller = abortControllers.current[discId];
    if (controller) controller.abort();
    cleanupStream(discId);
    // Stop cancels this exact running response. Durable follow-ups remain in
    // the outbox: silently deleting already-accepted human input here would
    // recreate the data-loss bug KT-469 closes. The outbox has its own remove
    // and clear controls when the human explicitly wants to discard it.
  };

  const visibleStreamingReplyId = visibleStreamingReply?.id;
  const handleStopDispatch = useCallback(async (dispatchId: string) => {
    if (!activeDiscussionId) return;
    const discId = activeDiscussionId;
    if (visibleStreamingReplyId === dispatchId) cancelQueuedPreparation();
    setStoppingDispatchIds(current => new Set(current).add(dispatchId));
    try {
      const result = await discussionsApi.stopDispatch(discId, dispatchId);
      if (result.cancelled) {
        setLoadedDiscussions(current => {
          const discussion = current[discId];
          if (!discussion) return current;
          return {
            ...current,
            [discId]: {
              ...discussion,
              awaiting_agent: result.still_awaiting,
              ...(discussion.active_agent_dispatches ? {
                active_agent_dispatches: discussion.active_agent_dispatches.filter(dispatch => dispatch.id !== dispatchId),
              } : {}),
            },
          };
        });
        if (visibleStreamingReplyId === dispatchId) {
          abortControllers.current[discId]?.abort();
          cleanupStream(discId);
        }
        toast(t('disc.stopReplyToast'), 'success');
      } else {
        toast(t('disc.stopAgentNothing'), 'info');
      }
      reloadDiscussion(discId);
      refetchDiscussions();
    } catch (error) {
      toast(t('disc.stopAgentError', localizedRefusal(error, t)), 'error');
    } finally {
      setStoppingDispatchIds(current => {
        const next = new Set(current);
        next.delete(dispatchId);
        return next;
      });
    }
  }, [abortControllers, activeDiscussionId, cancelQueuedPreparation, cleanupStream, refetchDiscussions, reloadDiscussion,
    setLoadedDiscussions, t, toast, visibleStreamingReplyId]);

  // KT-1906 — the composer's Stop lists the replies the room shows as working.
  // A reply with no durable dispatch (legacy or optimistic) only stops with the run.
  const composerActiveAgents = useMemo(() => pendingReplySlots
    .filter(reply => reply.status !== 'Failed')
    .map(reply => ({
      id: reply.id,
      label: (reply.id === visibleStreamingReplyId ? recoveryAgentLabel : undefined)
        ?? AGENT_LABELS[reply.agent] ?? reply.agent,
    })), [pendingReplySlots, recoveryAgentLabel, visibleStreamingReplyId]);
  const handleStopAgent = (replyId: string) => {
    if (replyIds.durable.has(replyId)) void handleStopDispatch(replyId);
    else handleStop();
  };

  const handleTtsToggle = useCallback(() => {
    setTtsEnabled(prev => {
      if (prev) { stopTts(); setTtsState('idle'); setTtsPlayingMsgId(null); }
      return !prev;
    });
  }, []);

  const handleWorktreeRetry = useCallback(async () => {
    if (!activeDiscussionId) return;
    try {
      await discussionsApi.worktreeLock(activeDiscussionId);
      setWorktreeError(null);
      reloadDiscussion(activeDiscussionId);
      toast(t('disc.worktreeLock') + ' ✓', 'success');
    } catch (err) {
      setWorktreeError(isLocalizedRefusal(err) ? storedLocaleRefusal(err) : String(err));
    }
  }, [activeDiscussionId, reloadDiscussion, toast, t]);

  // Send the held message once. Clearing the entry FIRST is what makes it
  // exactly-once: the resend may be refused again and re-arm the banner, and a
  // stale entry would let the WS edge and a click both fire.
  const resendPartialPending = async (pending: NonNullable<typeof partialPending>) => {
    if (partialForcingRef.current) return;
    partialForcingRef.current = true;
    setPartialForcing(true);
    try {
      partialPendingRef.current = null;
      setPartialPending(null);
      await handleSendMessage(
        pending.message,
        pending.targets,
        pending.targetAll,
        pending.replyTargetId,
      );
    } catch (err) {
      toast(userError(err), 'error');
    } finally {
      partialForcingRef.current = false;
      setPartialForcing(false);
    }
  };

  useLayoutEffect(() => {
    resendPartialRef.current = pending => { void resendPartialPending(pending); };
  });

  // Impatience path: abandon the stuck recovery now instead of waiting for it.
  // This discards the partial answer, so it stays behind an explicit click.
  const handlePartialPendingForce = async () => {
    const pending = partialPending;
    // Synchronous guard, same reason as `abortControllers` on the send path: two
    // fast clicks both read `partialForcing === false` from one render closure.
    if (!pending || partialForcingRef.current) return;
    try {
      await discussionsApi.dismissPartial(pending.discId);
      refetchDiscussions();
      reloadDiscussion(pending.discId);
    } catch (err) {
      toast(userError(err), 'error');
      return;
    }
    await resendPartialPending(pending);
  };

  // Always refresh when a discussion becomes active. A cached empty array may
  // predate an MCP upload performed while this tab was open; treating it as a
  // permanent cache hit hides historical attachments until a full page reload.
  useEffect(() => {
    if (!activeDiscussionId) return;
    const discussionId = activeDiscussionId;
    void (async () => { await loadContextFiles(discussionId); })();
  }, [activeDiscussionId, loadContextFiles]);

  // Same rehydration guarantee for the inline media placeholders: reopening a
  // discussion (or switching to it) must show pending/failed jobs exactly as
  // they were, without waiting for a live event.
  useEffect(() => {
    if (!activeDiscussionId) {
      setMediaJobsByMessage({});
      return undefined;
    }
    const discId = activeDiscussionId;
    const loads = mediaJobsLoadRef.current;
    loadMediaJobs(discId);
    // KT-2201 — leaving a discussion drops its relists, pending or in flight: their answer would be discarded.
    return () => {
      if (mediaJobsRelistTimer.current?.discId === discId) {
        window.clearTimeout(mediaJobsRelistTimer.current.id);
        mediaJobsRelistTimer.current = null;
      }
      loads[discId]?.controller.abort();
      delete loads[discId];
    };
  }, [activeDiscussionId, loadMediaJobs]);

  const handleUploadFiles = useCallback(async (files: File[]) => {
    if (!activeDiscussionId) return;
    setUploadingFiles(true);
    for (const file of files) {
      try {
        const resp = await discussionsApi.uploadContextFile(activeDiscussionId, file);
        setContextFilesMap(prev => ({
          ...prev,
          [activeDiscussionId]: [...(prev[activeDiscussionId] ?? []), resp.file],
        }));
      } catch (e) {
        toast(localizedRefusal(e, t), 'error');
      }
    }
    setUploadingFiles(false);
  }, [activeDiscussionId, t, toast]);

  const handleDeleteContextFile = useCallback(async (fileId: string) => {
    if (!activeDiscussionId) return;
    try {
      await discussionsApi.deleteContextFile(activeDiscussionId, fileId);
      setContextFilesMap(prev => ({
        ...prev,
        [activeDiscussionId]: (prev[activeDiscussionId] ?? []).filter(f => f.id !== fileId),
      }));
    } catch (e) {
      toast(localizedRefusal(e, t), 'error');
    }
  }, [activeDiscussionId, t, toast]);

  // Split the discussion's files into "pending" (still in the composer, no
  // message_id) and "attached" (pinned to a message, grouped by message id).
  // The composer shows only pending; each message bubble shows its own (0.8.8).
  const pendingContextFiles = useMemo(
    () => (contextFilesMap[activeDiscussionId ?? ''] ?? []).filter(f => !f.message_id),
    [activeDiscussionId, contextFilesMap],
  );
  const activeContextFiles = useMemo(
    () => contextFilesMap[activeDiscussionId ?? ''] ?? [],
    [activeDiscussionId, contextFilesMap],
  );
  const attachmentsByMessageId = useMemo(() => {
    const map: Record<string, ContextFile[]> = {};
    for (const f of contextFilesMap[activeDiscussionId ?? ''] ?? []) {
      if (f.message_id) (map[f.message_id] ??= []).push(f);
    }
    return map;
  }, [activeDiscussionId, contextFilesMap]);

  const inertMentionsByMessage = useMemo(() => inertAgentMentions(
    activeDiscussion?.messages ?? EMPTY_MESSAGES,
    activeDiscussion?.message_targets ?? {},
    activeDiscussion?.agent ?? 'ClaudeCode',
  ), [activeDiscussion?.messages, activeDiscussion?.message_targets, activeDiscussion?.agent]);

  // Built once per transcript change: rebuilding these per render handed every
  // memoized bubble a new `replies` array and re-rendered the whole thread.
  const transcriptIndex = useMemo(() => {
    const messages = activeDiscussion?.messages ?? EMPTY_MESSAGES;
    const sourceMessages = showDiscussionNotes
      ? messages
      : messages.filter(message => message.channel !== 'note');
    const msgs = messagesInConversationOrder(sourceMessages);
    const messagesById = new Map(msgs.map(message => [message.id, message]));
    const repliesByTarget = new Map<string, DiscussionMessage[]>();
    for (const message of msgs) {
      if (!message.reply_to_message_id) continue;
      const replies = repliesByTarget.get(message.reply_to_message_id) ?? [];
      replies.push(message);
      repliesByTarget.set(message.reply_to_message_id, replies);
    }
    return { msgs, messagesById, repliesByTarget };
  }, [activeDiscussion?.messages, showDiscussionNotes]);

  // KT-2115 item 24 — a notice settles only on a poll sent after it was first seen: poll now.
  useEffect(() => {
    if (markWorkerEndNoticesSeen(transcriptIndex.msgs, noticeSeenAtRef.current, ++pageClockRef.current)) {
      refreshExecutionDiscussionLinks();
    }
  }, [transcriptIndex, refreshExecutionDiscussionLinks]);

  // The notices shown folded, as one Set while its ids stay the same: a poll that changes
  // another execution leaves the message list as it is.
  const foldedNoticeIds = useMemo(
    () => [...resolvedNotices(transcriptIndex.msgs, executionsNow)].sort().join('\n'),
    [transcriptIndex, executionsNow],
  );
  const settledNotices = useMemo(
    () => new Set(foldedNoticeIds ? foldedNoticeIds.split('\n') : []),
    [foldedNoticeIds],
  );

  // One key per retry intent, reused after a transport replay; cleared once
  // the server acknowledged the revision.
  const retryRevisionKeyRef = useRef<string | null>(null);
  // Retry resends the last User turn through the revise endpoint: the trailing
  // replies are tombstoned, a revision event is published for peers, and the
  // server (not this client) decides whether a local runner or a joined MCP
  // peer owns the answer.
  const handleRetry = async () => {
    if (!activeDiscussionId || !activeDiscussion || sending) return;
    if (editingMsgInFlightRef.current || abortControllers.current[activeDiscussionId]) return;
    const discId = activeDiscussionId;
    const targetMessage = [...messagesInConversationOrder(activeDiscussion.messages)]
      .reverse()
      .find(message => message.role === 'User');
    if (!targetMessage) return;
    editingMsgInFlightRef.current = true;
    const idempotencyKey = retryRevisionKeyRef.current ?? newClientMessageId();
    retryRevisionKeyRef.current = idempotencyKey;
    const targets = targetsForCurrentAgent(activeDiscussion.message_targets?.[targetMessage.id] ?? [], activeDiscussion);
    const targetAgent = targets[0]?.agent_type;
    const controller = new AbortController();
    registerAbortController(abortControllers, discId, controller);
    setSendingMap(prev => ({ ...prev, [discId]: true }));
    setStreamingMap(prev => ({ ...prev, [discId]: '' }));
    try {
      await discussionsApi.reviseMessageStream(
        discId,
        {
          message_id: targetMessage.id,
          content: targetMessage.content,
          expected_revision: targetMessage.timestamp,
          idempotency_key: idempotencyKey,
          targets,
          target_all: false,
          ...(targetAgent === undefined ? {} : { target_agent: targetAgent }),
          target_agents: targets.map(target => target.agent_type),
          // The original recipient may have left the room: drop it rather
          // than dead-ending the user's Retry on a 400.
          drop_departed_targets: true,
        },
        (text) => appendRememberedStreamChunk(discId, text),
        () => cleanupStream(discId),
        (error, refusal) => onStreamError(discId, () => {
          console.error('Agent error:', error);
          const errStr = refusal ? error : userError(error);
          if (errStr.startsWith('HTTP 409') && errStr.includes('already in progress')) {
            toast(t('disc.retry.alreadyRunning'), 'warning');
          } else if (!refusal && (errStr.includes('checked out') || errStr.includes('worktree'))) {
            setWorktreeError(errStr);
          } else {
            toast(errStr, 'error');
          }
          cleanupStream(discId);
        }),
        controller.signal,
        undefined,
        beginLogs(discId),
        (receipt) => {
          retryRevisionKeyRef.current = null;
          if ((receipt.dropped_targets ?? 0) > 0) {
            toast(t('disc.retry.targetsDropped'), 'info');
          }
          refetchDiscussions();
          reloadDiscussion(discId);
        },
      );
    } finally {
      editingMsgInFlightRef.current = false;
    }
  };

  const retryDispatchKeys = useRef(new Map<string, string>());
  const handleRetryAgentDispatch = useCallback(async (
    dispatchId: string,
    agentType: AgentType,
  ) => {
    if (!activeDiscussionId) return;
    const key = retryDispatchKeys.current.get(dispatchId) ?? crypto.randomUUID();
    retryDispatchKeys.current.set(dispatchId, key);
    try {
      await discussionsApi.retryAgentDispatch(activeDiscussionId, dispatchId, key);
      // Keep this key for the lifetime of the page. The card disappears after
      // reload, but a delayed second click or a transport replay must still
      // resolve to the exact same replacement dispatch.
      toast(t('disc.agentRetryStarted', AGENT_LABELS[agentType] ?? agentType), 'info');
      await reloadDiscussion(activeDiscussionId);
      refetchDiscussions();
    } catch (error) {
      toast(t('disc.agentRetryFailed', localizedRefusal(error, t)), 'error');
    }
  }, [activeDiscussionId, refetchDiscussions, reloadDiscussion, t, toast]);

  // Stable MessageBubble callbacks (avoid breaking memo)
  const handleMsgCopy = useCallback((msgId: string, content: string) => {
    navigator.clipboard.writeText(content);
    setCopiedMsgId(msgId);
    setTimeout(() => setCopiedMsgId(prev => prev === msgId ? null : prev), 1500);
  }, []);
  const handleMsgTts = useCallback(async (msgId: string, content: string, lang: string) => {
    const isThisMsg = ttsPlayingMsgId === msgId;
    if (isThisMsg && ttsState === 'paused') { resumeTts(); setTtsState('playing'); }
    else if (isThisMsg && (ttsState === 'playing' || ttsState === 'loading')) { pauseTts(); setTtsState('paused'); }
    else {
      setTtsPlayingMsgId(msgId); setTtsState('loading'); setTtsEnabled(true);
      await speakText(getTtsWorker, content, lang, () => setTtsState('playing'));
      setTtsPlayingMsgId(cur => { if (cur === msgId && !isTtsPaused()) { setTtsState('idle'); return null; } return cur; });
    }
  }, [ttsPlayingMsgId, ttsState]);
  const handleMsgEditStart = useCallback((msgId: string, content: string) => {
    editingRevisionKeyRef.current = newClientMessageId();
    setEditingMsgId(msgId); setEditingText(content);
  }, []);
  const handleMsgEditCancel = useCallback(() => {
    editingRevisionKeyRef.current = null;
    setEditingMsgId(null);
    setEditingText('');
  }, []);
  const handleMsgExpandSummary = useCallback((msgId: string) => {
    setExpandedSummaryMsgId(prev => prev === msgId ? null : msgId);
  }, []);
  const handleMsgReply = useCallback((message: DiscussionMessage) => {
    if (activeDiscussionId) saveReplyDraft(activeDiscussionId, message.id);
    setReplyToMessageId(message.id);
  }, [activeDiscussionId]);
  const handleMsgDelete = useCallback(async (message: DiscussionMessage) => {
    if (!activeDiscussionId || deletingMessageIdsRef.current.has(message.id)) return;
    if (!confirm(t('disc.deleteMessageConfirm'))) return;
    deletingMessageIdsRef.current.add(message.id);
    setDeletingMessageIds(previous => new Set(previous).add(message.id));
    try {
      await discussionsApi.deleteMessage(activeDiscussionId, message.id);
      if (editingMsgId === message.id) handleMsgEditCancel();
      reloadDiscussion(activeDiscussionId);
      refetchDiscussions();
      toast(t('disc.deleteMessageDone'), 'success');
    } catch (error) {
      toast(t('disc.deleteMessageError', userError(error)), 'error');
    } finally {
      deletingMessageIdsRef.current.delete(message.id);
      setDeletingMessageIds(previous => {
        const next = new Set(previous);
        next.delete(message.id);
        return next;
      });
    }
  }, [activeDiscussionId, editingMsgId, handleMsgEditCancel, refetchDiscussions, reloadDiscussion, t, toast]);
  const handleReplyNavigate = useCallback((messageId: string, anchorSelector?: string) => {
    if (!activeDiscussionId) return;
    const target = { discussionId: activeDiscussionId, messageId, ...(anchorSelector === undefined ? {} : { anchorSelector }) };
    globalSearchTargetRef.current = target;
    setGlobalSearchTarget(target);
    setStickToBottom(false);
  }, [activeDiscussionId]);
  const revealQuestion = useCallback<RevealQuestion>((question, focusSelectors) => {
    if (!activeDiscussionId) return;
    const target = {
      discussionId: activeDiscussionId,
      messageId: question.source_message_id,
      anchorSelector: questionCardSelector(question.id),
      ...(focusSelectors ? { focusSelectors } : {}),
    };
    globalSearchTargetRef.current = target;
    setGlobalSearchTarget(target);
    setStickToBottom(false);
  }, [activeDiscussionId]);

  const revealedCard = globalSearchTarget?.anchorSelector ?? null;
  const questionRoom = useMemo(
    () => ({ discussionId: activeDiscussionId, revealedCard }),
    [activeDiscussionId, revealedCard],
  );
  const noteMissingQuestion = useCallback(() => toast(t('disc.question.linkMissing'), 'info'), [t, toast]);

  // Stable sidebar callbacks (avoid breaking SwipeableDiscItem memo)
  const handleDiscSelect = useCallback((discId: string, msgCount: number) => {
    // Read through a ref: this callback must keep its identity (memoized sidebar rows).
    if (shownCompareRef.current) closeBatchCompare();
    setActiveDiscussionId(discId);
    markDiscussionSeen(discId, msgCount);
    if (isMobile) setSidebarOpen(false);
  }, [closeBatchCompare, isMobile, markDiscussionSeen, setSidebarOpen]);
  const handleDiscArchive = useCallback(async (discId: string) => {
    const wasActive = activeDiscussionIdRef.current === discId;
    await archiveDiscussionWithUndo(discId, {
      update: discussionsApi.update,
      toast,
      t,
      onArchived: () => {
        setActiveDiscussionId(prev => prev === discId ? null : prev);
        refetchDiscussions();
      },
      onRestored: () => {
        // Reopen it only if nothing else was opened meanwhile.
        if (wasActive) setActiveDiscussionId(prev => prev ?? discId);
        refetchDiscussions();
      },
    });
  }, [refetchDiscussions, t, toast]);
  const handleDiscTogglePin = useCallback(async (discId: string, pinned: boolean) => {
    try {
      await discussionsApi.update(discId, { pinned });
      refetchDiscussions();
    } catch (e) {
      toast(t('disc.pinError', localizedRefusal(e, t)), 'error');
    }
  }, [refetchDiscussions, t, toast]);
  const handleDiscStop = useCallback(async (discId: string) => {
    try {
      const res = await discussionsApi.stop(discId);
      if (res.cancelled) {
        toast(t('disc.stopAgentToast'), 'success');
        // Don't manually clear sendingMap — the backend's cancel
        // path in make_agent_stream finishes its finally-block,
        // saves the partial message, then the WS batch_run_progress
        // (or the normal done event) will tick sendingMap for us.
        // Refetch to pick up the partial response promptly.
        setTimeout(() => refetchDiscussions(), 500);
      } else {
        toast(t('disc.stopAgentNothing'), 'info');
      }
    } catch (e) {
      toast(t('disc.stopAgentError', localizedRefusal(e, t)), 'error');
    }
  }, [refetchDiscussions, t, toast]);
  // KT-2084 — the stream is cut only once the server deleted the discussion (it
  // cancels the agent itself first): a refused delete leaves it running.
  const forgetDeletedDiscussion = useCallback((discId: string, keptWorktree?: string) => {
    try { abortControllers.current[discId]?.abort(); } catch { /* noop */ }
    cleanupStreamBase(discId);
    if (keptWorktree) toast(t('disc.deleteWorktreeKept', keptWorktree), 'info');
  }, [abortControllers, cleanupStreamBase, t, toast]);
  const handleDiscDelete = useCallback(async (discId: string) => {
    const title = allDiscussions.find(disc => disc.id === discId)?.title;
    const confirmed = await askConfirm({
      title: t('disc.confirmDelete'),
      message: [title && t('collection.confirm.itemName', title), t('collection.confirm.irreversible')].filter(Boolean).join('\n'),
      confirmLabel: t('disc.deleteConfirmLabel'),
    });
    if (!confirmed) return;
    const [refusal] = await deleteDiscussions(
      [discId], discussionsApi.delete, forgetDeletedDiscussion, deletingDiscussionsRef.current,
    );
    if (refusal) {
      toast(t('disc.deleteRefused', refusal.reason), 'error');
      return;
    }
    setActiveDiscussionId(prev => prev === discId ? null : prev);
    refetchDiscussions();
  }, [allDiscussions, askConfirm, refetchDiscussions, forgetDeletedDiscussion, t, toast]);
  const handleDiscUnarchive = useCallback(async (discId: string) => {
    await discussionsApi.update(discId, { archived: false });
    refetchDiscussions();
  }, [refetchDiscussions]);
  const handleBulkArchive = useCallback(async (discIds: string[]) => {
    const results = await Promise.allSettled(
      discIds.map(discId => discussionsApi.update(discId, { archived: true })),
    );
    setActiveDiscussionId(previous => (
      previous && discIds.includes(previous) ? null : previous
    ));
    refetchDiscussions();
    if (results.some(result => result.status === 'rejected')) {
      throw new Error('bulk archive failed');
    }
  }, [refetchDiscussions]);
  const handleBulkDelete = useCallback(async (discIds: string[]) => {
    const refused = await deleteDiscussions(
      discIds, discussionsApi.delete, forgetDeletedDiscussion, deletingDiscussionsRef.current,
    );
    const kept = new Set(refused.map(refusal => refusal.id));
    setActiveDiscussionId(previous => (
      previous && discIds.includes(previous) && !kept.has(previous) ? null : previous
    ));
    refetchDiscussions();
    if (refused.length > 0) throw new DiscussionsDeleteRefused(refused);
  }, [forgetDeletedDiscussion, refetchDiscussions]);

  const handleToggleGroup = useCallback((key: string) => {
    setCollapsedDiscGroups(prev => {
      const n = new Set(prev);
      if (prev.has(key)) n.delete(key); else n.add(key);
      return n;
    });
  }, []);

  // ─── Test mode (worktree swap) ───────────────────────────────────────────
  // Enter retries with options set by the preflight modal (phase 5).
  // Initial call has no opts; a blocker response opens the modal, which
  // invokes this again with stash_dirty / force once the user acknowledges.
  const handleRequestTestMode = useCallback(async (
    discId: string,
    opts: { stash_dirty?: boolean; force?: boolean } = {},
  ) => {
    if (testModeBusy) return;
    setTestModeBusy(true);
    try {
      const res = await discussionsApi.testModeEnter(discId, opts);
      if (res.status === 'blocked') {
        // Open the preflight modal — it reads `res.kind` to pick the
        // right set of buttons (stash, commit first, proceed anyway).
        setTestModeBlocker(res);
        setTestModePendingDiscId(discId);
        return;
      }
      setTestModeBlocker(null);
      setTestModePendingDiscId(null);
      refetchDiscussions();
      toast(t('testMode.enterSuccess', res.tested_branch), 'success');
    } catch (e) {
      toast(isLocalizedRefusal(e) ? localizedRefusal(e, t) : t('testMode.enterError', userError(e)), 'error');
    } finally {
      setTestModeBusy(false);
    }
  }, [testModeBusy, refetchDiscussions, toast, t]);

  const handleExitTestMode = useCallback(async (discId: string) => {
    if (testModeBusy) return;
    setTestModeBusy(true);
    try {
      const res = await discussionsApi.testModeExit(discId);
      refetchDiscussions();
      // Success path: branch restored. If the backend surfaced a
      // post-checkout `warning` (typically a stash-pop conflict — the
      // exit itself succeeded but the user has work left in the
      // stash), show it as a warning toast so the operator can act on
      // it. Pre-fix this came back as `ApiResponse::err`, which the
      // catch arm below painted as a hard failure.
      if (res.warning) {
        toast(`${t('testMode.exitSuccess', res.restored_branch)} — ${res.warning}`, 'warning');
      } else {
        toast(t('testMode.exitSuccess', res.restored_branch), 'success');
      }
    } catch (e) {
      // Hard failure (checkout itself failed, DB error, …). The server
      // never cleared `test_mode_*` fields in that case, so the disc
      // is still considered "in test mode" — surface as error.
      toast(isLocalizedRefusal(e) ? localizedRefusal(e, t) : t('testMode.exitError', userError(e)), 'error');
    } finally {
      setTestModeBusy(false);
    }
  }, [testModeBusy, refetchDiscussions, toast, t]);

  // Find the (single) discussion currently in test mode. Only one can be
  // active at a time — the main repo can only be on one branch. If the DB
  // ever contains more than one (shouldn't happen), we show the first;
  // the `exit` call will clear its fields and `refetchDiscussions` will
  // surface the next one if any.
  const discussionInTestMode = allDiscussions.find(d => !!d.test_mode_restore_branch);
  const testModeNotice = discussionInTestMode
    ? { discussion: discussionInTestMode, busy: testModeBusy, onExit: () => { void handleExitTestMode(discussionInTestMode.id); } }
    : null;

  // KT-2370 — give a contact paired again the discussions its deleted
  // predecessor was a member of: listed, confirmed, then shared (the code is
  // asked like any share). Declining leaves them offered in the contact list.
  const offerGiveBack = useCallback(async (contactId: string, pseudo: string, offers: FormerRooms[]) => {
    const rooms = offers.find(offer => offer.contact_id === contactId)?.rooms ?? [];
    if (rooms.length === 0) return;
    // The address the rooms go to: the one this side dialled and proved.
    const address = contactAddress(contactsList.find(contact => contact.id === contactId)?.kronn_url ?? '');
    const confirmed = await askConfirm({
      title: t('contacts.giveBackTitle', pseudo),
      message: tp('contacts.giveBackMessage', rooms.length, pseudo, address),
      body: (
        <ul className="disc-giveback-list" data-testid="contact-giveback-rooms">
          {rooms.map(room => <li key={room.discussion_id}>{room.title}</li>)}
        </ul>
      ),
      tone: 'primary',
      confirmLabel: t('contacts.giveBackConfirm'),
      cancelLabel: t('contacts.giveBackLater'),
    });
    if (!confirmed) return;
    try {
      await contactsApi.giveBack(contactId);
      toast(tp('contacts.givenBack', rooms.length, pseudo), 'success');
      refetchDiscussions();
      if (activeDiscussionId) void reloadDiscussion(activeDiscussionId);
    } catch (error) {
      toast(isStrongDeclined(error)
        ? t('contacts.giveBackCancelled', pseudo)
        : isLocalizedRefusal(error)
          ? localizedRefusal(error, t, tp, locale)
          : t('contacts.giveBackFailed', userError(error)), isStrongDeclined(error) ? 'info' : 'error');
    } finally {
      void refetchFormerRooms();
    }
  }, [askConfirm, t, tp, locale, toast, contactsList, refetchDiscussions, activeDiscussionId, reloadDiscussion, refetchFormerRooms]);

  const handleContactAdd = useCallback(async (code: string) => {
    const result = await contactsApi.add(code);
    // KT-2370 — a re-pair keeps the contact's row: replace it, never add a second one.
    setContactsList(prev => (prev.some(c => c.id === result.contact.id)
      ? prev.map(c => (c.id === result.contact.id ? result.contact : c))
      : [...prev, result.contact]));
    if (result.warning) {
      const warningKey = `contacts.warn.${result.warning}`;
      const msg = t(warningKey);
      toast(msg !== warningKey ? msg : t('contacts.warnGeneric'), 'warning');
    } else {
      toast(t('contacts.added'), 'success');
    }
    // A contact deleted earlier under this invite code: offer it its rooms back.
    const offers = await refetchFormerRooms();
    void offerGiveBack(result.contact.id, result.contact.pseudo, offers);
  }, [toast, t, refetchFormerRooms, offerGiveBack]);

  // KT-2410 — the server identifies the one-to-one chat on either side.
  // A contact can also belong to ordinary shared discussions.
  const handleStartChatWithContact = useCallback(async (contact: Contact) => {
    try {
      const discussionId = await contactsApi.startChat(contact.id);
      await refetchDiscussions();
      setActiveDiscussionId(discussionId);
      if (isMobile) setSidebarOpen(false);
      if (!allDiscussions.some(d => d.id === discussionId)) {
        toast(t('contacts.chatStarted', contact.pseudo), 'success');
      }
    } catch (error) {
      if (isStrongDeclined(error)) {
        toast(t('contacts.chatCancelled', contact.pseudo), 'info');
      } else {
        toast(isLocalizedRefusal(error) ? localizedRefusal(error, t, tp, locale) : t('contacts.chatStartError'), 'error');
      }
    }
  }, [allDiscussions, refetchDiscussions, isMobile, setSidebarOpen, toast, t, tp, locale]);

  const handleJoinByCode = useCallback(async (code: string) => {
    const res = await discussionsApi.peerJoin(code);
    await refetchDiscussions();
    setActiveDiscussionId(res.disc_id);
    // Mobile: close the sidebar so the freshly-joined disc is actually shown
    // (mirrors handleDiscSelect — without this the join "succeeds" but the user
    // stays on the contact list and sees nothing happen).
    if (isMobile) setSidebarOpen(false);
    toast(t('contacts.joinSuccess', res.disc_title), 'success');
  }, [refetchDiscussions, setSidebarOpen, toast, t, isMobile]);

  const handleContactDelete = useCallback(async (id: string) => {
    // Pre-fix the X button on a contact pill in the sidebar fired
    // delete with no confirmation. Removing a contact tears down the
    // shared-discussion bridge and revokes every shared message —
    // costly to recreate. Now a confirm is required.
    const confirmed = await askConfirm({
      title: t('contacts.deleteTitle'),
      message: t('contacts.deleteConfirm'),
      confirmLabel: t('contacts.deleteConfirmLabel'),
    });
    if (!confirmed) return;
    try {
      await contactsApi.delete(id);
    } catch (error) {
      if (!isStrongDeclined(error)) {
        toast(isLocalizedRefusal(error) ? localizedRefusal(error, t) : t('contacts.deleteError'), 'error');
      }
      return;
    }
    setContactsList(prev => prev.filter(x => x.id !== id));
    void refetchFormerRooms();
    toast(t('contacts.deleted'), 'success');
  }, [askConfirm, toast, t, refetchFormerRooms]);

  const handleEditMessage = async () => {
    if (!activeDiscussionId || !activeDiscussion || !editingMsgId || !editingText.trim()) return;
    if (editingMsgInFlightRef.current) return;
    if (sending || abortControllers.current[activeDiscussionId]) return;
    const targetMessage = activeDiscussion?.messages.find(message => message.id === editingMsgId);
    if (!targetMessage || targetMessage.role !== 'User') {
      toast(t('common.error'), 'error');
      return;
    }
    editingMsgInFlightRef.current = true;
    const discId = activeDiscussionId;
    const idempotencyKey = editingRevisionKeyRef.current ?? newClientMessageId();
    editingRevisionKeyRef.current = idempotencyKey;
    const controller = new AbortController();
    registerAbortController(abortControllers, discId, controller);
    let participants: ParticipantView[] = [];
    try {
      participants = await discussionsApi.participants(discId) as ParticipantView[];
    } catch (error) {
      console.warn('[DiscussionsPage] participants fetch before revision failed:', error);
    }
    const mentionOptions = composerMentions(
      activeDiscussion.agent,
      agents.filter(isUsable).map(agent => agent.agent_type),
      participants,
      {
        discussionAgent: t('disc.targetDiscussionAgent'),
        punctualAgent: t('disc.targetPunctualAgent'),
        cli: t('disc.targetCli'),
        all: t('disc.targetAll'),
      },
      externalAgentTargets(externalConnections),
      discussionConnectionId(activeDiscussion),
    );
    const { targets, targetAll } = targetsFromComposerText(editingText, mentionOptions);
    const targetAgent = targets[0]?.agent_type;
    setStreamingTargetMap(prev => {
      if (targetAgent) return { ...prev, [discId]: targetAgent };
      const { [discId]: _drop, ...rest } = prev;
      return rest;
    });
    setSendingMap(prev => ({ ...prev, [discId]: true }));
    setStreamingMap(prev => ({ ...prev, [discId]: '' }));
    try {
      await discussionsApi.reviseMessageStream(
        discId,
        {
          message_id: editingMsgId,
          content: editingText.trim(),
          expected_revision: targetMessage.timestamp,
          idempotency_key: idempotencyKey,
          targets,
          target_all: targetAll,
          ...(targetAgent === undefined ? {} : { target_agent: targetAgent }),
          target_agents: targets.map(target => target.agent_type),
        },
        (text) => appendRememberedStreamChunk(discId, text),
        () => cleanupStream(discId),
        (error, refusal) => onStreamError(discId, () => {
          console.error('Agent error:', error);
          const e = refusal ? error : userError(error);
          if (!refusal && (e.includes('checked out') || e.includes('worktree'))) {
            setWorktreeError(e);
          } else {
            toast(e, 'error');
          }
          cleanupStream(discId);
        }),
        controller.signal,
        undefined,
        beginLogs(discId),
        () => {
          editingRevisionKeyRef.current = null;
          setEditingMsgId(null);
          setEditingText('');
          refetchDiscussions();
          reloadDiscussion(discId);
        },
      );
    } finally {
      editingMsgInFlightRef.current = false;
    }
  };

  // Stable identities for the per-message handlers: the bubbles are memoized,
  // and a recreated handler would re-render all of them on every page update.
  const stableEditMessage = useStableCallback(handleEditMessage);
  const stableRetry = useStableCallback(handleRetry);
  const stableLaunchQp = useStableCallback((qp: QuickPrompt) => handleSendMessage(qp.prompt_template));
  const stableOpenActionDiscussion = useStableCallback((discussionId: string) => {
    setActiveDiscussionId(discussionId);
    ensureDiscussionVisible(discussionId);
  });

  const handleOrchestrate = async (
    orchAgents: AgentType[],
    orchRounds: number,
    orchSkillIds: string[],
    orchDirectiveIds: string[],
    discussionId?: string,
  ) => {
    const discId = discussionId ?? activeDiscussionId;
    if (!discId || orchAgents.length < 2) return;
    const controller = new AbortController();
    abortControllers.current[discId] = controller;
    setSendingMap(prev => ({ ...prev, [discId]: true }));
    setOrchState(prev => ({
      ...prev,
      [discId]: { active: true, round: 0, totalRounds: orchRounds, currentAgent: null, agentStreams: [], systemMessages: [] },
    }));

    // KT-545: the wire shape carries a per-participant connection_id so two
    // named HTTP connections sharing AgentType::Custom stay distinguishable.
    // The debate picker only offers built-in agent types today, so it is
    // always null here — the backend will resolve each participant's
    // connection independently once the picker grows connection awareness.
    const orchParticipants = orchAgents.map(agent_type => ({ agent_type, connection_id: null }));
    await discussionsApi.orchestrate(discId, { agents: orchParticipants, max_rounds: orchRounds, skill_ids: orchSkillIds, ...(orchDirectiveIds.length > 0 ? { directive_ids: orchDirectiveIds } : {}) }, {
      onSystem: (text) => {
        setOrchState(prev => {
          const s = prev[discId];
          return s ? { ...prev, [discId]: { ...s, systemMessages: [...s.systemMessages, text] } } : prev;
        });
      },
      onRound: (round, total) => {
        setOrchState(prev => {
          const s = prev[discId];
          return s ? { ...prev, [discId]: { ...s, round, totalRounds: total } } : prev;
        });
      },
      onAgentStart: (agent, agentType, round) => {
        setOrchState(prev => {
          const s = prev[discId];
          if (!s) return prev;
          return { ...prev, [discId]: {
            ...s, currentAgent: agent,
            agentStreams: [...s.agentStreams, { agent, agentType, round, text: '', done: false }],
          }};
        });
      },
      onChunk: (text, agent, _agentType, _round) => {
        // Buffer chunks and flush via rAF (same pattern as regular streaming)
        const key = `${discId}:${agent}`;
        orchChunkBuffer.current[key] = (orchChunkBuffer.current[key] ?? '') + text;
        if (orchRafId.current === null) {
          orchRafId.current = requestAnimationFrame(() => {
            orchRafId.current = null;
            const buf = { ...orchChunkBuffer.current };
            orchChunkBuffer.current = {};
            setOrchState(prev => {
              const s = prev[discId];
              if (!s) return prev;
              const streams = s.agentStreams.map(st => {
                const buffered = buf[`${discId}:${st.agent}`];
                return buffered && !st.done ? { ...st, text: (st.text ?? '') + buffered } : st;
              });
              return { ...prev, [discId]: { ...s, agentStreams: streams } };
            });
          });
        }
      },
      onAgentDone: (agent) => {
        setOrchState(prev => {
          const s = prev[discId];
          if (!s) return prev;
          const streams = s.agentStreams.map(st =>
            st.agent === agent && !st.done ? { ...st, done: true } : st
          );
          return { ...prev, [discId]: { ...s, currentAgent: null, agentStreams: streams } };
        });
      },
      onDone: () => {
        setSendingMap(prev => ({ ...prev, [discId]: false }));
        delete abortControllers.current[discId];
        setOrchState(prev => {
          const s = prev[discId];
          return s ? { ...prev, [discId]: { ...s, active: false, currentAgent: null } } : prev;
        });
        refetchDiscussions();
      },
      onError: (error) => onStreamError(discId, () => {
        console.error('Orchestration error:', error);
        toast(userError(error), 'error');
        setSendingMap(prev => ({ ...prev, [discId]: false }));
        delete abortControllers.current[discId];
        setOrchState(prev => {
          const s = prev[discId];
          return s ? { ...prev, [discId]: { ...s, active: false } } : prev;
        });
        refetchDiscussions();
      }),
    }, controller.signal);
  };

  // ─── Render ──────────────────────────────────────────────────────────────
  // The transcript elements are reused while nothing they show changed, so an
  // unrelated page update does not rebuild and re-reconcile every bubble.
  const stableNavigate = useStableCallback(onNavigate);
  const streamingReply = activeDiscussion && visibleStreamingReply ? (
    <StreamingAgentReplyMessage
      replyId={visibleStreamingReply.id}
      discussionId={activeDiscussion.id}
      replyIds={replyIds}
      agent={visibleStreamingReply.agent}
      triggerMessageId={visibleStreamingReply.triggerMessageId}
      elapsed={sendingElapsed}
      text={deferredStreamingText}
      logs={agentLogs}
      waitingUpstream={durablePartial?.dispatch?.progress_phase === 'upstream_wait'}
      showLogs={showLogs}
      onToggleLogs={toggleLogs}
      recovering={streamLost || durablePartial?.dispatch?.last_error === 'backend_restarted'}
      recoveryLabel={
        durablePartial?.dispatch?.last_error === 'backend_restarted'
          ? t('disc.streamRestartSaved', durablePartial.dispatch.attempts ?? 1)
          : streamLost
            ? t('disc.streamDisconnectedSaved')
            : null
      }
      agentLabel={recoveryAgentLabel}
      role={visibleStreamingReply.agent === activeDiscussion.agent ? 'main' : 'oneOff'}
      model={visibleStreamingReply.agent === activeDiscussion.agent ? activeAgentModel : ONE_OFF_REPLY_MODEL}
    />
  ) : null;

  const transcriptItems = useMemo(() => {
    if (!activeDiscussion) return [];
    const { msgs } = transcriptIndex;
    // Hide the initial system prompt for automated discussions (briefing, validation, bootstrap).
    // Uses locale-aware detectors — `Briefing` is localized
    // (EN `Project Briefing`, ES `Briefing del proyecto`,
    // FR `Briefing projet`) so a `startsWith('Briefing')`
    // here missed EN and leaked the system prompt as the
    // first visible message for English users.
    const isAutoPrompt = (idx: number) => idx === 0 && msgs[0]?.role === 'User' && (
      isBriefingDisc(activeDiscussion.title) ||
      isValidationDisc(activeDiscussion.title) ||
      isBootstrapDisc(activeDiscussion.title)
    );

    // Keep calls with their answer. Unattributed records retain their own disclosure.
    // KT-1330 — then fold runs of orchestration posts behind one marker
    // each. A message the user must act on, or that a search / deep link
    // points at, is never folded away.
    const forceVisibleIds = new Set<string>();
    if (globalSearchTarget?.messageId) forceVisibleIds.add(globalSearchTarget.messageId);
    return foldOrchestrationRuns(
      groupMessagesWithToolFold(msgs, { isAutoPrompt }),
      {
        hide: !showOrchestrationMessages,
        expandedRunIds: expandedOrchestrationRuns,
        resolvedIds: settledNotices,
        hasActions: messageId => (discussionActionsByMessageId.get(messageId)?.length ?? 0) > 0,
        forceVisibleIds,
      },
    );
  }, [activeDiscussion, transcriptIndex, globalSearchTarget, showOrchestrationMessages,
    expandedOrchestrationRuns, settledNotices, discussionActionsByMessageId]);
  const transcript = useTranscriptWindow(transcriptItems, activeDiscussionId, globalSearchTarget);
  const items = transcript.rows;

  // Update stickToBottom whenever the user scrolls inside the messages
  // container. Threshold = THREAD_AT_BOTTOM_PX from bottom counts as "still at bottom".
  const handleMessagesScroll = () => {
    const el = messagesContainerRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = !transcript.hasLater && distanceFromBottom < THREAD_AT_BOTTOM_PX;
    transcript.onScroll(atBottom);
    setStickToBottom(atBottom);
    if (atBottom) setHasNewWhileScrolledUp(false);
    // Show the "jump to top" arrow once the user has scrolled past the
    // first viewport. 80 px hysteresis at the top to avoid flicker.
    setScrolledFromTop(el.scrollTop > 80 || transcript.hasEarlier);
    noteJumpArrowsScroll(distanceFromBottom);
  };
  // KT-2504 — the last message growing (details unfolded, an image loaded)
  // keeps a thread that sat at the bottom at its exact bottom.

  // An older page opens at its end, a newer one at its beginning. Cancel an
  // outstanding jump before it can move the newly mounted rows.
  const pageEdge = useRef<'top' | 'bottom' | null>(null);
  useLayoutEffect(() => {
    const edge = pageEdge.current;
    const container = messagesContainerRef.current;
    if (!edge || !container) return;
    pageEdge.current = null;
    container.scrollTop = edge === 'top' ? 0 : container.scrollHeight;
    container.focus({ preventScroll: true });
  });
  const moveTranscript = (where: 'first' | 'previous' | 'next' | 'latest') => {
    bottomSettleStopRef.current?.();
    globalSearchTargetRef.current = null;
    setGlobalSearchTarget(null);
    transcript[where]();
    const latest = where === 'latest';
    stickToBottomRef.current = latest;
    setStickToBottom(latest);
    if (latest) {
      setHasNewWhileScrolledUp(false);
      scrollToBottomSettled();
    } else {
      pageEdge.current = where === 'previous' ? 'bottom' : 'top';
    }
  };

  const transcriptElements = useMemo(() => {
    if (!activeDiscussion) return null;
        const { msgs, messagesById, repliesByTarget } = transcriptIndex;
        // Pre-compute indices and timestamps in O(n) instead of O(n²)
        let lastUserIdx = -1;
        let lastAgentIdx = -1;
        for (let i = msgs.length - 1; i >= 0; i--) {
          if (msgs[i].channel === 'note') continue;
          if (lastUserIdx < 0 && msgs[i].role === 'User') lastUserIdx = i;
          if (lastAgentIdx < 0 && msgs[i].role === 'Agent') lastAgentIdx = i;
          if (lastUserIdx >= 0 && lastAgentIdx >= 0) break;
        }
        // Pre-compute previous user timestamp per message (for response duration display)
        const prevUserTs: (string | null)[] = [];
        let lastSeenUserTs: string | null = null;
        for (let i = 0; i < msgs.length; i++) {
          prevUserTs.push(lastSeenUserTs);
          if (msgs[i].channel !== 'note' && msgs[i].role === 'User') {
            lastSeenUserTs = msgs[i].timestamp;
          }
        }
        // A resumed quota escalation and a settled worker notice show different labels.
        const resolvedEscalations = resolvedQuotaEscalations(msgs);
        const supersededCards = supersededActivationCards(msgs);
        const mainUserIds = new Set(
          msgs
            .filter(message => message.role === 'User' && message.channel === 'main')
            .map(message => message.id),
        );
        const lastMessageByTurn = new Map<string, string>();
        let currentTurnId: string | null = null;
        for (const message of msgs) {
          if (message.role === 'User' && message.channel === 'main') {
            currentTurnId = message.id;
          }
          const linkedTurn = (message.role === 'Agent' || message.role === 'System')
            && message.reply_to_message_id
            && mainUserIds.has(message.reply_to_message_id)
            ? message.reply_to_message_id
            : null;
          const turnId = linkedTurn ?? currentTurnId;
          if (!turnId) continue;
          lastMessageByTurn.set(turnId, message.id);
        }
        const pendingByAnchor = new Map<string, typeof pendingReplySlots>();
        for (const reply of pendingReplySlots) {
          const anchorId = lastMessageByTurn.get(reply.triggerMessageId)
            ?? reply.triggerMessageId;
          const replies = pendingByAnchor.get(anchorId) ?? [];
          replies.push(reply);
          pendingByAnchor.set(anchorId, replies);
        }
        const renderPendingAfter = (messageIds: string[]) => {
          if (orchState[activeDiscussion.id]?.active) return null;
          const replies = messageIds.flatMap(messageId => pendingByAnchor.get(messageId) ?? []);
          return replies.map(reply => (
            reply.id === visibleStreamingReplyId
              ? <StreamingReplySlot key={reply.id} />
              : (
                  <PendingAgentReplyMessage
                    key={reply.id}
                    replyId={reply.id}
                    discussionId={activeDiscussion.id}
                    replyIds={replyIds}
                    agent={reply.agent}
                    triggerMessageId={reply.triggerMessageId}
                    status={reply.status}
                    lastError={reply.lastError}
                    queuePosition={reply.queuePosition}
                    role={reply.agent === activeDiscussion.agent ? 'main' : 'oneOff'}
                    model={reply.agent === activeDiscussion.agent ? activeAgentModel : ONE_OFF_REPLY_MODEL}
                  />
                )
          ));
        };
        let previousDayKey: string | null = null;
        return items.map(item => {
          const firstMessage = item.kind === 'message' ? item.msg : item.messages[0];
          const linkedDayAnchor = (firstMessage.role === 'Agent' || firstMessage.role === 'System')
            && firstMessage.reply_to_message_id
            ? messagesById.get(firstMessage.reply_to_message_id)
            : null;
          const dayKey = localCalendarDayKey(
            linkedDayAnchor?.timestamp ?? firstMessage.timestamp,
          );
          const startsDay = dayKey !== null && dayKey !== previousDayKey;
          if (dayKey !== null) previousDayKey = dayKey;
          const separator = startsDay ? (
            <MessageDateSeparator
              timestamp={firstMessage.timestamp}
              locale={locale}
              t={t}
            />
          ) : null;

          if (item.kind === 'orchestration-marker') {
            // Collapsed, the marker stands in for its run, so replies pending
            // on a folded message anchor after it. Expanded, each message
            // that follows renders its own.
            const pending = item.expanded
              ? null
              : renderPendingAfter(item.messages.map(message => message.id));
            return (
              <Fragment key={`orchestration-${item.runId}`}>
                {separator}
                <OrchestrationFoldMarker
                  runId={item.runId}
                  count={item.messages.length}
                  expanded={item.expanded}
                  onToggle={toggleOrchestrationRun}
                />
                {pending}
              </Fragment>
            );
          }
          if (item.kind === 'tool-group') {
            const pending = renderPendingAfter(item.messages.map(message => message.id));
            return (
              <Fragment key={`tools-${item.messages[0].id}`}>
                {separator}
                <ToolCallsGroup
                  messages={item.messages}
                  targetMessageId={globalSearchTarget?.messageId}
                  t={t}
                />
                {pending}
              </Fragment>
            );
          }
          const { msg, idx } = item;
          if (msg.channel === 'note') {
            const pending = renderPendingAfter([msg.id]);
            return (
              <Fragment key={msg.id}>
                {separator}
                <DiscussionNote
                  message={msg}
                  discussionId={activeDiscussion.id}
                  t={t}
                />
                {pending}
              </Fragment>
            );
          }
          const pending = renderPendingAfter([msg.id, ...(item.tools?.map(tool => tool.id) ?? [])]);
          if (supersededCards.has(msg.id)) {
            // KT-1695 — one activation card per Quick Exec: the latest stays.
            return <Fragment key={msg.id}>{separator}{pending}</Fragment>;
          }
          const mediaBatch = mediaBatchOf(msg.source_msg_id);
          if (mediaBatch) {
            return (
              <Fragment key={msg.id}>
                {separator}
                <InlineMediaBatch batchId={mediaBatch} messageId={msg.id} onOpenAsset={openMediaAsset} />
                {pending}
              </Fragment>
            );
          }
          const mediaRun = mediaJobsByMessage[msg.id];
          const isDedicatedMediaAnchor = mediaRun
            && msg.source_msg_id === `kronn-media-anchor:${mediaRun.id}`;
          if (isDedicatedMediaAnchor) {
            const madeId = mediaRunDetails(mediaRun.result)?.assetId;
            return (
              <Fragment key={msg.id}>
                {separator}
                <InlineMediaJob
                  discussionId={activeDiscussion.id}
                  messageId={msg.id}
                  prompt={msg.content}
                  run={mediaRun}
                  file={activeContextFiles.find(file => file.id === madeId)}
                  onOpenAsset={openMediaAsset}
                  onRetry={retryMediaGeneration}
                />
                {pending}
              </Fragment>
            );
          }
          return (
            <Fragment key={msg.id}>
              {separator}
              <MessageBubble
                msg={msg}
                toolMessages={item.tools}
                toolSearchTarget={globalSearchTarget?.messageId}
                workflowStep={activeDiscussion.workflow_step_authors?.[msg.id]}
                targets={activeDiscussion.message_targets?.[msg.id] ?? EMPTY_TARGETS}
                inertMentions={inertMentionsFor(inertMentionsByMessage, msg.id)}
                fromPeer={activeDiscussion.peer_messages?.[msg.id] ?? null}
                relayedBy={activeDiscussion.relayed_by?.[msg.id] ?? null}
                originUnknown={activeDiscussion.unknown_origin?.includes(msg.id) ?? false}
                undeliveredTo={activeDiscussion.undelivered?.[msg.id] ?? EMPTY_NAMES}
                notStoredBy={activeDiscussion.not_stored?.[msg.id] ?? EMPTY_NAMES}
                unknownRefusalBy={activeDiscussion.unknown_refusal?.[msg.id] ?? EMPTY_NAMES}
                sharedTo={activeSharedTo}
                undeliveredHint={activeUndeliveredHint}
                defaultTargets={activeDiscussion.default_targets ?? EMPTY_TARGETS}
                idx={idx}
                attachments={attachmentsByMessageId[msg.id] ?? EMPTY_ATTACHMENTS}
                discussionMedia={activeContextFiles}
                pendingAttachment={pendingFileMsgIds.has(msg.id)}
                quotaResumed={resolvedEscalations.has(msg.id)}
                noticeSettled={settledNotices.has(msg.id)}
                isLastUser={msg.role === 'User' && idx === lastUserIdx}
                isLastAgent={msg.role === 'Agent' && idx === lastAgentIdx}
                isEditing={editingMsgId === msg.id}
                isCopied={copiedMsgId === msg.id}
                isTtsActive={ttsPlayingMsgId === msg.id}
                ttsState={ttsState}
                isExpandedSummary={expandedSummaryMsgId === msg.id}
                prevUserTs={prevUserTs[idx]}
                defaultAgent={activeDiscussion.agent}
                defaultAgentAlias={activeExternalConnection
                  ? `@${activeExternalConnection.mention_alias}`
                  : undefined}
                targetConnectionAliases={externalConnectionAliases}
                summaryCache={activeDiscussion.summary_cache ?? null}
                language={activeDiscussion.language || 'fr'}
                sending={sending}
                editingText={editingMsgId === msg.id ? editingText : ''}
                hasFullAccess={hasFullAccess(msg.agent_type ?? activeDiscussion.agent)}
                fullAccessMigrated={fullAccessMigrated(msg.agent_type ?? activeDiscussion.agent)}
                onCopy={handleMsgCopy}
                onTts={handleMsgTts}
                onEditStart={handleMsgEditStart}
                onEditCancel={handleMsgEditCancel}
                onEditSubmit={stableEditMessage}
                onEditTextChange={setEditingText}
                onRetry={stableRetry}
                onRetryAgentDispatch={handleRetryAgentDispatch}
                onExpandSummary={handleMsgExpandSummary}
                onNavigate={stableNavigate}
                discussionId={activeDiscussion.id}
                customApiHelper={customApiHelperIds.has(activeDiscussion.id)}
                projectId={activeDiscussion.project_id ?? null}
                chainableQPs={chainableQPs}
                onLaunchQp={stableLaunchQp}
                actions={discussionActionsByMessageId.get(msg.id) ?? EMPTY_ACTIONS}
                onActionChanged={handleDiscussionActionChanged}
                onOpenActionDiscussion={stableOpenActionDiscussion}
                isSearchCurrent={globalSearchTarget?.messageId === msg.id}
                replyTarget={msg.reply_to_message_id
                  ? messagesById.get(msg.reply_to_message_id) ?? null
                  : null}
                replies={repliesByTarget.get(msg.id) ?? EMPTY_MESSAGES}
                onReply={handleMsgReply}
                onReplyNavigate={handleReplyNavigate}
                onDelete={handleMsgDelete}
                isDeleting={deletingMessageIds.has(msg.id)}
                t={t}
              />
              {pending}
            </Fragment>
          );
        });
  }, [activeAgentModel, activeContextFiles, activeDiscussion, activeExternalConnection, activeSharedTo, activeUndeliveredHint, attachmentsByMessageId, inertMentionsByMessage,
    chainableQPs, copiedMsgId, customApiHelperIds, deletingMessageIds, discussionActionsByMessageId,
    editingMsgId, editingText, expandedSummaryMsgId, externalConnectionAliases,
    globalSearchTarget, handleDiscussionActionChanged, handleMsgCopy, handleMsgDelete, handleMsgEditCancel,
    handleMsgEditStart, handleMsgExpandSummary, handleMsgReply, handleMsgTts, handleReplyNavigate,
    handleRetryAgentDispatch, hasFullAccess, fullAccessMigrated, locale, mediaJobsByMessage,
    stableNavigate, openMediaAsset, retryMediaGeneration, orchState, pendingFileMsgIds,
    pendingReplySlots, replyIds, sending, stableEditMessage, stableLaunchQp, stableOpenActionDiscussion, stableRetry,
    t, transcriptIndex, ttsPlayingMsgId, ttsState, visibleStreamingReplyId,
    items, toggleOrchestrationRun, settledNotices]);

  return (
    <div className="disc-root">
      {confirmDialog}
      {batchKept && (
        <BatchKeptDialog
          details={batchKept.details}
          titleOf={id => allDiscussions.find(disc => disc.id === id)?.title}
          onClose={() => { batchKept.restore(); setBatchKept(null); }}
        />
      )}
      {/* Sidebar — collapsed mode shows a thin rail with expand button */}
      {!isMobile && (sidebarCollapsed || listFoldedByPanel) ? (
        <CollectionSidebarRail
          className="disc-sidebar-rail"
          label={t('disc.openSidebar')}
          focusOnMount={focusCollapsedSidebarRail}
          onOpen={() => {
            setFocusCollapsedSidebarRail(false);
            setSidebarCollapsed(false);
            showListOverPanel();
          }}
        />
      ) : (!isMobile || sidebarOpen) ? (
        <DiscussionSidebar
          discussions={allDiscussions}
          loadState={loadState}
          onRetryLoad={refetchDiscussions}
          agentLabels={sidebarAgentLabels}
          agentModels={sidebarAgentModels}
          projects={projects}
          activeId={activeDiscussionId}
          sendingMap={sendingMap}
          queuedMap={queuedMap}
          executionLinks={executionDiscussionLinks}
          lastSeenMsgCount={lastSeenMsgCount}
          {...(markAllDiscussionsSeen === undefined ? {} : { onMarkAllRead: markAllDiscussionsSeen })}
          globalSearchAuthors={globalSearchAuthors}
          onOpenGlobalSearchResult={(hit: MessageSearchHit) => {
            const target = { discussionId: hit.disc_id, messageId: hit.message_id };
            globalSearchTargetRef.current = target;
            setGlobalSearchTarget(target);
            setShowNewDiscussion(false);
            setActiveDiscussionId(hit.disc_id);
            ensureDiscussionVisible(hit.disc_id);
            setStickToBottom(false);
            if (isMobile) setSidebarOpen(false);
          }}
          contacts={contactsList}
          contactsOnline={contactsOnline}
          wsConnected={wsConnected}
          isMobile={isMobile}
          onSelect={handleDiscSelect}
          onArchive={handleDiscArchive}
          onUnarchive={handleDiscUnarchive}
          onBulkArchive={handleBulkArchive}
          onBulkDelete={handleBulkDelete}
          onCompareSelected={openSelectedComparison}
          onTogglePin={handleDiscTogglePin}
          onNewDiscussion={() => setShowNewDiscussion(true)}
          onImportDiscussion={async file => {
            const content = await file.text();
            const report = await discussionsApi.importDiscussion({
              content,
              project_id: null,
            });
            setShowNewDiscussion(false);
            setActiveDiscussionId(report.discussion_id);
            refetchDiscussions();
            if (report.already_imported) {
              toast(t('disc.portability.importAlready'), 'info');
            } else {
              toast(
                t(
                  'disc.portability.importDone',
                  tp('disc.portability.importDone.n0', report.imported_messages),
                  tp('disc.portability.importDone.n1', report.imported_attachments),
                  tp('disc.portability.importDone.n2', report.imported_tasks),
                ),
                report.conflicts.length > 0 ? 'warning' : 'success',
              );
            }
          }}
          onClose={() => setSidebarOpen(false)}
          onContactAdd={handleContactAdd}
          onContactRepair={(id) => contactsApi.pairingCode(id)}
          formerRooms={formerRooms}
          onGiveBack={(contact) => { void offerGiveBack(contact.id, contact.pseudo, formerRooms); }}
          onJoinByCode={handleJoinByCode}
          onStartChat={handleStartChatWithContact}
          onContactDelete={handleContactDelete}
          toast={toast}
          t={t}
          lang={configLanguage ?? 'fr'}
          onStopDiscussion={handleDiscStop}
          batchSummaries={batchSummaries}
          onNavigateWorkflow={(workflowId) => onNavigate('workflows', { workflowId })}
          liveBatchRunIds={liveBatchRunIds}
          onDeleteBatch={async (runId, count) => {
            try {
              const res = await workflowsApi.deleteBatchRun(runId);
              const done = batchDeleteToast(res, t, tp);
              const details = done.details;
              toast(done.message, done.kind, {
                persistent: done.persistent,
                ...(details && {
                  // KT-2270 — the toast steps aside for the dialog and comes back when it closes.
                  action: { label: t('disc.batchKept.details'), onSelect: restore => setBatchKept({ details, restore }), keepOpen: true },
                }),
              });
              setOpenBatchRuns(prev => {
                const next = new Set(prev);
                next.delete(runId);
                return next;
              });
              setLiveBatchRunIds(prev => withoutRun(prev, runId));
              refetchDiscussions();
              refetchBatchSummaries();
            } catch (e) {
              // KT-2209 — why, in the person's language, the server's text behind « Details »
              // (KT-2270); a running child also offers « Stop the batch », a gone batch leaves.
              const code = e instanceof ApiRequestError ? e.code : undefined;
              const refused = batchDeleteRefusal(e, t, tp, locale);
              const details = refused.details;
              toast(refused.message, 'error', details ? {
                persistent: true,
                action: { label: t('disc.batchKept.details'), onSelect: restore => setBatchKept({ details, restore }), keepOpen: true },
              } : undefined);
              if (code === BATCH_CHILD_RUNNING) {
                setLiveBatchRunIds(prev => withRun(prev, runId));
                refetchBatchSummaries();
              }
              if (isBatchGone(e)) {
                refetchDiscussions();
                refetchBatchSummaries();
              }
              // Touch `count` so the linter accepts it — useful for future
              // optimistic-UI fallbacks if we want to roll back a fake removal.
              void count;
            }
          }}
          onStopBatch={(runId) => stopBatch(runId, {
            stop: workflowsApi.stopBatchRun,
            toast: (message, kind) => toast(message, kind),
            // KT-2209 — Stop answered: the item comes back only if the next
            // summary still shows a child's work live.
            forget: (stopped) => setLiveBatchRunIds(prev => withoutRun(prev, stopped)),
            refresh: () => {
              refetchDiscussions();
              refetchBatchSummaries();
            },
            t,
          })}
          onRetryBatch={async (oldRunId, qpId, discIds) => {
            // The backend owns replay semantics: it reads every durable child
            // target (agent+tier+connection), resolves today's model for that
            // tier, then creates a sibling run. Rebuilding only title+prompt in
            // the browser used the QP's one default agent for every child.
            try {
              if (discIds.length === 0) {
                toast(t('disc.batchRetryEmpty'), 'error');
                return;
              }
              const retried = await workflowsApi.retryBatchRun(oldRunId);
              const optimistic = Object.fromEntries(
                retried.discussion_ids.map(id => [id, true] as const),
              );
              setSendingMap(previous => ({ ...previous, ...optimistic }));
              retried.discussion_ids.forEach(discussionId => {
                const controller = new AbortController();
                fetch(`/api/discussions/${discussionId}/run`, {
                  method: 'POST',
                  signal: controller.signal,
                  keepalive: true,
                }).catch(() => { /* best effort while the page closes */ });
                setTimeout(() => controller.abort(), 500);
              });
              setOpenBatchRuns(previous => new Set(previous).add(retried.run_id));
              toast(tp('disc.batchRetryToast', retried.batch_total), 'success');
              refetchDiscussions();
              refetchBatchSummaries();
              void qpId; // retained in the sidebar callback for compatibility.
            } catch (e) {
              // KT-2209 — a refused retry (its base no longer resolves), worded when coded (KT-2270).
              toast(t('disc.batchRetryError', localizedRefusal(e, t)), 'error');
            }
          }}
          onReviewBatch={openBatchReview}
          onCompareBatch={openBatchCompare}
          collapsedGroups={collapsedDiscGroups}
          onToggleGroup={handleToggleGroup}
          openBatchRuns={openBatchRuns}
          onToggleBatchRun={(runId) => setOpenBatchRuns(prev => {
            const next = new Set(prev);
            if (next.has(runId)) next.delete(runId); else next.add(runId);
            return next;
          })}
          onDelete={handleDiscDelete}
          onExport={exportDiscussionFromList}
          onCollapse={() => {
            setFocusCollapsedSidebarRail(true);
            setSidebarCollapsed(true);
          }}
        />
      ) : null}

      {/* Main area */}
      <div className="disc-chat-area">
        {/* The test mode concerns the main repo, not one room: outside a room
            its notice stays at the top; inside one it joins the room's slot. */}
        {testModeNotice && !(activeDiscussion && !showNewDiscussion && !batchCompare) && (
          <ThreadNotices testMode={testModeNotice} />
        )}
        {/* Preflight modal — opens when `test-mode/enter` responds with a
            blocker. Shows the offending files + lets the user pick the
            remediation path. */}
        {testModeBlocker && testModePendingDiscId && (
          <TestModeModal
            blocker={testModeBlocker}
            busy={testModeBusy}
            onRetry={(opts) => { void handleRequestTestMode(testModePendingDiscId, opts); }}
            onGoCommit={() => {
              setTestModeBlocker(null);
              setTestModePendingDiscId(null);
              setShowPlanPanel(false);
              setShowSettingsPanel(false);
              setShowAccessPanel(false);
              setShowAssetsPanel(false);
              setShowTerminalPanel(false);
              setShowGitPanel(true);
            }}
            onCancel={() => { setTestModeBlocker(null); setTestModePendingDiscId(null); }}
            t={t}
          />
        )}
        {newRoomAccess && (
          <NewRoomAccessGate
            key={newRoomAccess.id}
            id={newRoomAccess.id}
            level={newRoomAccess.level}
            onReady={() => {
              setNewRoomAccess(null);
              void newRoomAccess.start().catch(error => toast(userError(error), 'error'));
            }}
            onStop={reason => {
              setNewRoomAccess(null);
              toast([t('disc.accessNotApplied'), reason].filter(Boolean).join(' '), 'error');
            }}
          />
        )}
        {/* New discussion form */}
        {showNewDiscussion && (
          <NewDiscussionForm
            projects={projects}
            agents={agents}
            configLanguage={configLanguage}
            agentAccess={agentAccess}
            externalConnections={externalConnections}
            mediaConnections={mediaConnections}
            {...(prefill === undefined ? {} : { prefill })}
            onSubmit={handleCreateDiscussion}
            onCreateMediaDiscussion={handleCreateMediaDiscussion}
            onClose={() => setShowNewDiscussion(false)}
            {...(onPrefillConsumed === undefined ? {} : { onPrefillConsumed })}
            onNavigate={(page, opts) => {
              setShowNewDiscussion(false);
              onNavigate(page, opts);
            }}
            t={t}
          />
        )}

        {batchReview && (
          <div className="disc-batch-review-backdrop" role="presentation" onClick={() => setBatchReview(null)}>
            <section
              className="disc-batch-review-panel"
              role="dialog"
              aria-modal="true"
              aria-labelledby="disc-batch-review-title"
              onClick={(e) => e.stopPropagation()}
            >
              <header className="disc-batch-review-head">
                <div>
                  <h2 id="disc-batch-review-title">{t('disc.batchReviewTitle')}</h2>
                  <p>{batchReview.label} · {tp('disc.batchReviewCount', batchReview.discIds.length)}</p>
                </div>
                <button type="button" className="btn btn-ghost btn-icon" onClick={() => setBatchReview(null)} aria-label={t('common.close')}>
                  <X size={16} />
                </button>
              </header>

              {batchReviewLoading && (
                <div className="disc-batch-review-state">
                  <Loader2 size={16} className="spin" />
                  {t('disc.batchReviewLoading')}
                </div>
              )}

              {batchReviewError && (
                <div className="disc-batch-review-state" data-kind="error">
                  <AlertTriangle size={16} />
                  {t('disc.batchReviewError', batchReviewError)}
                </div>
              )}

              {!batchReviewLoading && !batchReviewError && (
                <div className="disc-batch-review-table">
                  {batchReviewRows.map((row) => {
                    const result = row.result;
                    const verdict = result?.verdict ?? t('disc.batchReviewNoJson');
                    const confidence = result?.confidence ?? 'n/a';
                    const summary = result?.human_summary ?? row.parseError ?? '';
                    const questions = result?.open_questions?.length ?? 0;
                    return (
                      <article key={row.discussion.id} className="disc-batch-review-row">
                        <div className="disc-batch-review-main">
                          <button type="button" className="disc-batch-review-ticket" onClick={() => setActiveDiscussionId(row.discussion.id)}>
                            {result?.ticket_id || row.discussion.title}
                          </button>
                          <p>{summary}</p>
                        </div>
                        <div className="disc-batch-review-meta">
                          <span className="badge">{verdict}</span>
                          <span className="badge badge-muted">{confidence}</span>
                          <span className="badge badge-muted">{tp('disc.batchReviewQuestions', questions)}</span>
                        </div>
                        <div className="disc-batch-review-actions">
                          <button type="button" className="btn btn-sm btn-ghost" onClick={() => setActiveDiscussionId(row.discussion.id)}>
                            <ExternalLink size={14} />
                            {t('disc.batchReviewOpen')}
                          </button>
                          <button type="button" className="btn btn-sm" onClick={() => continueBatchTriage(row)}>
                            <Play size={14} />
                            {t('disc.batchReviewContinue')}
                          </button>
                        </div>
                      </article>
                    );
                  })}
                </div>
              )}
            </section>
          </div>
        )}

        {/* A Compare run owns the main content area; its child discussions
            remain available from the sidebar and via each column CTA. */}
        {batchCompare && !showNewDiscussion ? (
          <BatchComparePanel
            runId={batchCompare.runId}
            label={batchCompare.label}
            discussions={batchCompareDiscs}
            loading={batchCompareLoading}
            error={batchCompareError}
            {...(agentAccess?.model_tiers === undefined ? {} : { modelTiers: agentAccess.model_tiers })}
            availableAgents={agents.filter(isUsable).map(agent => agent.agent_type)}
            externalConnections={externalConnections}
            runningIds={new Set([
              ...Object.entries(sendingMap).filter(([, running]) => running).map(([id]) => id),
              ...Object.entries(queuedMap).filter(([, queued]) => queued).map(([id]) => id),
            ])}
            onRefresh={() => { void refreshBatchCompare(batchCompare.discIds, true); }}
            onOpenDiscussion={(discussionId) => {
              closeBatchCompare();
              setActiveDiscussionId(discussionId);
              ensureDiscussionVisible(discussionId);
            }}
            onClose={closeBatchCompare}
            t={t}
          />
        ) : activeDiscussion && !showNewDiscussion ? (
          <>
            <ChatHeader
              discussion={activeDiscussion}
              agents={agents}
              {...(agentAccess?.model_tiers === undefined ? {} : { modelTiers: agentAccess.model_tiers })}
              externalConnections={externalConnections}
              isMobile={isMobile}
              sending={sending}
              detailsOpen={activeSidePanel !== null}
              detailsButtonRef={detailsButtonRef}
              onOpenDetails={() => openOnlyPanel(activeSidePanel ? null : 'settings')}
              accessPanelOpen={showAccessPanel}
              onOpenAccess={() => openOnlyPanel('access', openPanels)}
              onToggleSidebar={() => setSidebarOpen(true)}
              onExport={() => { void exportActiveDiscussion(activeDiscussion.id); }}
              exporting={exportingDiscussion}
              onArchive={() => { void handleDiscArchive(activeDiscussion.id); }}
              onDelete={() => { void handleDiscDelete(activeDiscussion.id); }}
              onDiscussionUpdated={handleDiscussionUpdated}
              onNativeAgentModeChange={handleNativeAgentModeChange}
              onAgentSwitch={handleAgentSwitch}
              toast={toast}
              t={t}
            />

            {/* Messages + one shared utility panel side by side */}
            <div className="disc-messages-git-row">
            <div className="disc-messages-col" data-replying={!!replyTarget}>
            {/* KT-2291 — the composer below carries the room id as its key:
                two siblings with one key leave the old slot in the DOM. */}
            <ThreadNotices
              key={`notices-${activeDiscussion.id}`}
              discussionId={activeDiscussion.id}
              {...(messageRevision === undefined ? {} : { messageRevision })}
              onRevealMessage={handleReplyNavigate}
              agent={activeDiscussion.agent}
              testMode={testModeNotice}
              loadError={!loadedDiscussions[activeDiscussion.id] && detailLoadErrors[activeDiscussion.id]
                ? { message: detailLoadErrors[activeDiscussion.id], onRetry: () => { void reloadDiscussion(activeDiscussion.id); } }
                : null}
              reconnecting={realtimeReconnecting}
              agentDisabled={activeAgentDisabled
                ? { agentLabel: AGENT_LABELS[activeDiscussion.agent] ?? activeDiscussion.agent, onOpenSettings: () => onNavigate('settings') }
                : null}
              readiness={readinessByDisc[activeDiscussion.id]
                ? {
                  results: readinessByDisc[activeDiscussion.id],
                  onDismiss: () => setReadinessByDisc(prev => {
                    const next = { ...prev };
                    delete next[activeDiscussion.id];
                    return next;
                  }),
                }
                : null}
              unaudited={(() => {
                const pending = unauditedProject(activeDiscussion, projects);
                return pending ? { ...pending, onOpenProject: () => onNavigate('projects', { projectId: pending.projectId }) } : null;
              })()}
              auditRunning={auditRunningOnActiveProject && !!activeDiscussion.project_id && !isSystemDisc(activeDiscussion.title)}
            />

            {/* KT-619 — find the steering cards without scrolling the whole
                thread. Sits beside the question banner because both answer
                "what do I need to know about this room", not "what was said". */}
            <ImportantMessagesBar
              discussionId={activeDiscussion.id}
              {...(messageRevision === undefined ? {} : { messageRevision })}
              onNavigate={handleReplyNavigate}
            />

            {/* Messages */}
            <div
              className="disc-messages"
              ref={messagesContainerRef}
              tabIndex={-1}
              onScroll={handleMessagesScroll}
            >
              <MessageCompactContext.Provider value={compactMessageActions}>
              <MessageFoldContext.Provider value={messageFoldStore}>
              <QuestionRoomContext.Provider value={questionRoom}>
              <QuestionRevealContext.Provider value={revealQuestion}>
              {questionKey && activeDiscussion?.id === openDiscussionId && activeDiscussion.messages.length > 0 && (
                <QuestionAddressReveal
                  discussionId={activeDiscussion.id}
                  cardKey={questionKey}
                  token={addressToken}
                  onMissing={noteMissingQuestion}
                />
              )}
              {transcript.hasEarlier && (
                <button type="button" className="disc-page-btn" onClick={() => moveTranscript('previous')}>
                  {t('disc.earlierMessages')}
                </button>
              )}
              <StreamingReplyContext.Provider value={streamingReply}>
                {transcriptElements}
              </StreamingReplyContext.Provider>
              {transcript.hasLater ? (
                <button type="button" className="disc-page-btn" onClick={() => moveTranscript('next')}>
                  {t('disc.laterMessages')}
                </button>
              ) : <>

              {(activeDiscussion.active_workflow_steps ?? []).map(step => (
                <WorkflowStepActivityBubble
                  key={`${step.run_id}:${step.step_key}`}
                  step={step}
                  discussionId={activeDiscussion.id}
                />
              ))}

              {/* Streaming: orchestration mode */}
              {orchState[activeDiscussion.id] && (() => {
                const orch = orchState[activeDiscussion.id];
                return (
                  <>
                    {/* Pre-roll placeholder. Between "Lancer le débat" and
                        the first agent's first chunk, agentStreams is
                        empty and the rest of the loop renders nothing —
                        the user sees a frozen UI for several seconds
                        (agent CLI cold-start, especially Codex). Show a
                        clear "debate launching" pulse + any system
                        messages we've already received so the user knows
                        it's actually running. The placeholder hides as
                        soon as the first agent stream lands. */}
                    {orch.active && orch.agentStreams.length === 0 && (
                      <DebateLaunchingMessage systemMessages={orch.systemMessages} />
                    )}
                    {/* When agent streams have started but new system
                        messages keep arriving (round transitions, status
                        notes), show them as a compact strip above the
                        latest stream so the user has continuous feedback. */}
                    {orch.systemMessages.length > 0 && orch.agentStreams.length > 0 && (
                      <div className="disc-orch-systems-strip" style={{ fontSize: 11, color: 'var(--kr-text-muted)', padding: '4px 0', borderLeft: '2px solid var(--kr-border-faint)', paddingLeft: 8, marginBottom: 4 }}>
                        {orch.systemMessages[orch.systemMessages.length - 1]}
                      </div>
                    )}
                    {orch.agentStreams.map((as_, i) => (
                      <DebateStreamMessage
                        key={i}
                        agent={as_.agent}
                        agentType={as_.agentType}
                        round={as_.round}
                        text={as_.text}
                        done={as_.done}
                      />
                    ))}
                  </>
                );
              })()}

              {/* Briefing complete banner — CTA adapts to project audit state */}
              {(() => {
                if (!isBriefingDisc(activeDiscussion.title) || !activeDiscussion.project_id) return null;
                // Check ONLY agent messages (not the prompt at index 0 which contains the marker text as instructions)
                const agentMsgs = activeDiscussion.messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
                const lastAgentMsg = agentMsgs.length > 0 ? agentMsgs[agentMsgs.length - 1] : null;
                const isComplete = lastAgentMsg && lastAgentMsg.content.toUpperCase().includes('KRONN:BRIEFING_COMPLETE');
                if (!isComplete) return null;

                const proj = projects.find(p => p.id === activeDiscussion.project_id);
                const projDiscs = allDiscussions.filter(d => d.project_id === activeDiscussion.project_id && d.id !== activeDiscussion.id);
                // The validation of the LATEST run (the server's link), never
                // the first discussion titled like one: an older audit's, an
                // archived one or a project already Validated has nothing to resume.
                const linkedValidation = validationState?.discussion_id
                  ? projDiscs.find(d => d.id === validationState.discussion_id)
                  : undefined;
                const auditDone = proj && proj.audit_status === 'Audited';
                const validationDisc = auditDone && linkedValidation && !linkedValidation.archived
                  ? linkedValidation
                  : undefined;
                if (proj?.audit_status === 'Validated') return null;

                // The linked validation finished and was auto-archived: what is
                // left is validating the audit, from the project.
                if (auditDone && linkedValidation?.archived && validationState?.finished) {
                  return (
                    <Notice className="disc-cta-notice" tone="success" action={{
                      label: t('audit.goToProject'),
                      icon: <Play />,
                      onClick: () => { if (activeDiscussion.project_id) onNavigate('projects', { projectId: activeDiscussion.project_id, projectAt: { view: 'audit' } }); },
                      buttonProps: newTabClickProps(activeDiscussion.project_id ? projectPath(activeDiscussion.project_id) : null),
                    }}>
                      {t('audit.validationComplete')}
                    </Notice>
                  );
                }

                // State 3: Audit done + validation discussion exists → go to validation
                if (auditDone && validationDisc) {
                  return (
                    <Notice className="disc-cta-notice" tone="success" action={{
                      label: t('audit.resumeValidation'),
                      icon: <MessageSquare />,
                      onClick: () => { setActiveDiscussionId(validationDisc.id); },
                    }}>
                      {t('audit.auditDoneResume')}
                    </Notice>
                  );
                }

                // State 2: Audit done but no validation yet (just finished, validation being created)
                if (auditDone && !validationDisc) {
                  return (
                    <Notice className="disc-cta-notice" tone="warning" action={{
                      label: t('audit.goToProject'),
                      icon: <Play />,
                      onClick: () => { if (activeDiscussion.project_id) onNavigate('projects', { projectId: activeDiscussion.project_id }); },
                      buttonProps: newTabClickProps(activeDiscussion.project_id ? projectPath(activeDiscussion.project_id) : null),
                    }}>
                      {t('audit.auditInProgress')}
                    </Notice>
                  );
                }

                // State 1: Briefing done, no audit yet → go launch audit
                return (
                  <Notice className="disc-cta-notice" tone="info" action={{
                    label: t('audit.goToProject'),
                    icon: <Play />,
                    onClick: () => { if (activeDiscussion.project_id) onNavigate('projects', { projectId: activeDiscussion.project_id }); },
                    buttonProps: newTabClickProps(activeDiscussion.project_id ? projectPath(activeDiscussion.project_id) : null),
                  }}>
                    {t('audit.briefingDone')}
                  </Notice>
                );
              })()}

              {/* KT-1497 — the agent rereads the audit for minutes before its first
                  words: without this the discussion looks empty. */}
              {isValidationDisc(activeDiscussion.title) && (sending || serverStillRunning)
                && !activeDiscussion.messages.some(message => message.role === 'Agent') && (
                <Notice className="disc-cta-notice" tone="info" testId="validation-preparing">
                  {t('audit.validationPreparing')}
                </Notice>
              )}

              {/* Validation complete banner */}
              {(() => {
                if (!isValidationDisc(activeDiscussion.title) || !activeDiscussion.project_id) return null;
                const proj = projects.find(p => p.id === activeDiscussion.project_id);
                if (!proj) return null;
                const banner = validationBanner(validationState, activeDiscussion.id, proj.audit_status);
                if (banner.kind === 'none') return null;
                // A validation of an older audit run: say so, point at the
                // one that counts, and offer nothing the server would refuse.
                if (banner.kind === 'superseded') {
                  const currentId = banner.currentDiscussionId;
                  return (
                    <Notice
                      className="disc-cta-notice"
                      tone="warning"
                      testId="validation-superseded-banner"
                      action={currentId ? {
                        label: t('audit.resumeValidation'),
                        icon: <MessageSquare />,
                        onClick: () => { setActiveDiscussionId(currentId); },
                      } : undefined}
                    >
                      {t('audit.validationSuperseded')}
                    </Notice>
                  );
                }
                // Finished, yet the server would refuse: show why, not a button.
                if (banner.kind === 'blocked') {
                  return (
                    <Notice className="disc-cta-notice" tone="warning" testId="validation-blocked-banner">
                      {banner.block ? t(`auditTimeline.validation.block.${banner.block}`, banner.unresolved.join(', ')) : t('audit.validationComplete')}
                    </Notice>
                  );
                }
                return (
                  <Notice className="disc-cta-notice" tone="success" action={{
                    label: t('audit.markValid'),
                    icon: <Check />,
                    onClick: async () => {
                        try {
                          await projectsApi.validateAudit(proj.id);
                          // This CTA confirms the audit, so it lands on the
                          // project's Audit view, where the validated state is
                          // immediately visible.
                          await Promise.all([
                            Promise.resolve(refetchProjects()),
                            Promise.resolve(refetchDiscussions()),
                          ]);
                          toast(t('audit.done'), 'success');
                          onNavigate('projects', { projectId: proj.id, projectAt: { view: 'audit' } });
                        } catch (error) {
                          toast(localizedRefusal(error, t), 'error');
                        }
                    },
                  }}>
                    {t('audit.validationComplete')}
                  </Notice>
                );
              })()}

              {/* 0.8.2 — AutoPilot CTA. Surfaces after VALIDATION_COMPLETE
                  regardless of audit_status: the user may not have hit
                  "Mark valid" yet, but the agent's already done the work.
                  Closes the loop: audit → questions → tickets → AutoPilot.
                  Always offered (no team-size gate) — solo devs are the
                  biggest beneficiaries of mobile-issue → AutoPilot. */}
              {(() => {
                if (!activeDiscussion.project_id || !validationState) return null;
                // The server's verdict for THIS discussion: it is the latest
                // run's validation and it signalled completion (durable).
                if (validationState.discussion_id !== activeDiscussion.id || !validationState.finished) return null;
                if (!onLaunchWorkflowFromPreset) return null;
                const projectId = activeDiscussion.project_id;
                return (
                  <Notice className="disc-cta-notice" tone="success" action={{
                    label: t('audit.autopilotCtaBtn'),
                    icon: <Rocket />,
                    onClick: () => {
                        // 0.8.3 — Switched from `ticket-to-pr` to
                        // `feasibility-autopilot`. The new preset adds
                        // a triage step that classifies every sub-task
                        // into doable / decided / mocked / blocked
                        // BEFORE any code is written, plus a
                        // drift_check Exec that surfaces every freedom
                        // the agent took. Required for big tickets
                        // where silent improvisation breaks the
                        // implementation (cf. EW-7247 stress test).
                        onLaunchWorkflowFromPreset('feasibility-autopilot', projectId);
                        onNavigate('workflows');
                    },
                  }}>
                    {t('audit.autopilotCtaText')}
                  </Notice>
                );
              })()}

              {/* Bootstrap complete banner */}
              {(() => {
                if (!isBootstrapDisc(activeDiscussion.title) || !activeDiscussion.project_id) return null;
                const proj = projects.find(p => p.id === activeDiscussion.project_id);
                if (!proj || proj.audit_status !== 'TemplateInstalled') return null;
                const bootAgentMsgs = activeDiscussion.messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
                const lastAgentMsg = bootAgentMsgs.length > 0 ? bootAgentMsgs[bootAgentMsgs.length - 1] : null;
                // Also check streamingMap for the signal (may not be in messages yet)
                const streamedText = streamingMap[activeDiscussion.id] ?? '';
                const isComplete = (lastAgentMsg && lastAgentMsg.content.toUpperCase().includes('KRONN:BOOTSTRAP_COMPLETE'))
                  || streamedText.toUpperCase().includes('KRONN:BOOTSTRAP_COMPLETE');
                if (!isComplete) return null;
                return (
                  <Notice className="disc-cta-notice" tone="success" action={{
                    label: t('audit.markBootstrapped'),
                    icon: <Check />,
                    onClick: async () => {
                      try {
                        await projectsApi.markBootstrapped(proj.id);
                        refetchProjects();
                        refetchDiscussions();
                      } catch (error) {
                        toast(localizedRefusal(error, t), 'error');
                      }
                    },
                  }}>
                    {t('audit.bootstrapComplete')}
                  </Notice>
                );
              })()}

              {/* 0.8.3 — Bundle ready banner (KRONN:BUNDLE_READY).
                  Atomic creation of N Quick Prompts + N Quick APIs +
                  N Custom APIs + 1 Workflow. Takes precedence over
                  the legacy WORKFLOW_READY block below — they're
                  mutually exclusive in well-formed agent outputs. */}
              {(() => {
                const agentMsgs = activeDiscussion.messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
                const wfStreamedText = streamingMap[activeDiscussion.id] ?? '';
                const readyMsg = [...agentMsgs].reverse().find(m => m.content.toUpperCase().includes('KRONN:BUNDLE_READY'))
                  || (wfStreamedText.toUpperCase().includes('KRONN:BUNDLE_READY') ? { content: wfStreamedText } : null);
                if (!readyMsg) return null;
                const jsonMatch = readyMsg.content.match(/```json\s*\n([\s\S]*?)\n```/);
                if (!jsonMatch) return null;
                let parsedPayload: unknown;
                try { parsedPayload = JSON.parse(jsonMatch[1]); } catch { return null; }
                if (!parsedPayload || typeof parsedPayload !== 'object' || !('workflow' in (parsedPayload as Record<string, unknown>))) return null;
                const payload = parsedPayload as Record<string, unknown>;
                // Inject project_id from discussion context on the
                // wrapped workflow if the agent left it null. We do
                // NOT inject on each QP/QA — those default to
                // global-scope when unspecified, which is what an
                // agent-emitted bundle typically wants.
                const inner = (payload['workflow'] ?? {}) as Record<string, unknown>;
                if (!inner['project_id'] && activeDiscussion.project_id) {
                  inner['project_id'] = activeDiscussion.project_id;
                  payload['workflow'] = inner;
                }
                const qpCount = Array.isArray(payload['quick_prompts']) ? payload['quick_prompts'].length : 0;
                const qaCount = Array.isArray(payload['quick_apis']) ? payload['quick_apis'].length : 0;
                const caCount = Array.isArray(payload['custom_apis']) ? payload['custom_apis'].length : 0;
                const extras = qpCount + qaCount + caCount;
                const execLines = [
                  ...workflowExecLines(payload['workflow']),
                  ...(Array.isArray(payload['child_workflows']) ? payload['child_workflows'] : []).flatMap(workflowExecLines),
                ];
                return (
                  <Notice className="disc-cta-notice" tone="success" action={{
                    label: tp('wf.createBundleBtn', extras),
                    icon: <Check />,
                    onClick: async () => {
                      try {
                        await workflowsApi.createBundle(payload);
                        onNavigate('workflows');
                      } catch (e) {
                        if (!isStrongDeclined(e)) toast(localizedRefusal(e, t, tp, locale), 'error');
                      }
                    },
                  }}>
                    <p>{t('wf.aiBundleReady', qpCount, qaCount, caCount)}</p>
                    <p className="text-xs" data-testid="ai-created-disabled">{t('wf.aiCreatedDisabled')}</p>
                    {execLines.length > 0 && (
                      <div className="disc-cta-exec-lines">
                        <p className="text-xs">{t('wf.aiExecLines')}</p>
                        <pre className="text-xs">{execLines.join('\n')}</pre>
                      </div>
                    )}
                  </Notice>
                );
              })()}

              {/* Workflow ready banner (legacy single-workflow path) */}
              {(() => {
                const agentMsgs = activeDiscussion.messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
                const wfStreamedText = streamingMap[activeDiscussion.id] ?? '';
                // If a BUNDLE_READY is also present, the bundle path
                // above wins — skip rendering the legacy button so
                // the user doesn't see two buttons.
                const hasBundle = [...agentMsgs].some(m => m.content.toUpperCase().includes('KRONN:BUNDLE_READY'))
                  || wfStreamedText.toUpperCase().includes('KRONN:BUNDLE_READY');
                if (hasBundle) return null;
                const readyMsg = [...agentMsgs].reverse().find(m => m.content.toUpperCase().includes('KRONN:WORKFLOW_READY'))
                  || (wfStreamedText.toUpperCase().includes('KRONN:WORKFLOW_READY') ? { content: wfStreamedText } : null);
                if (!readyMsg) return null;
                const jsonMatch = readyMsg.content.match(/```json\s*\n([\s\S]*?)\n```/);
                if (!jsonMatch) return null;
                let parsedPayload: unknown;
                try { parsedPayload = JSON.parse(jsonMatch[1]); } catch { return null; }
                if (!parsedPayload || typeof parsedPayload !== 'object' || !('steps' in (parsedPayload as Record<string, unknown>))) return null;
                // Inject project_id from discussion context if the agent left it null
                const payload = parsedPayload as Record<string, unknown>;
                if (!payload['project_id'] && activeDiscussion.project_id) {
                  payload['project_id'] = activeDiscussion.project_id;
                }
                const execLines = workflowExecLines(payload);
                return (
                  <Notice className="disc-cta-notice" tone="success" action={{
                    label: t('wf.createThisWorkflow'),
                    icon: <Check />,
                    onClick: async () => {
                      try {
                        await workflowsApi.createAgentProposal(payload);
                        onNavigate('workflows');
                      } catch (e) {
                        console.warn('Failed to create workflow:', e);
                      }
                    },
                  }}>
                    <p>{t('wf.aiWorkflowReady')}</p>
                    <p className="text-xs" data-testid="ai-created-disabled">{t('wf.aiCreatedDisabled')}</p>
                    {execLines.length > 0 && (
                      <div className="disc-cta-exec-lines">
                        <p className="text-xs">{t('wf.aiExecLines')}</p>
                        <pre className="text-xs">{execLines.join('\n')}</pre>
                      </div>
                    )}
                  </Notice>
                );
              })()}

              {/* 0.8.5 — QP AI Improver banner.
                  Triggered when the agent emits `KRONN:QP_IMPROVED`
                  inside a discussion whose title starts with the
                  `[Improve QP <id>]` prefix WorkflowsPage.handleImproveQP
                  uses. Recovers the target QP id from the title, parses
                  the JSON the agent emitted, and offers a one-click
                  PUT /api/quick-prompts/:id. We deliberately do NOT
                  trust the JSON's `id` field — the agent could hallucinate
                  it; the title is the source of truth. */}
              {(() => {
                const titleMatch = activeDiscussion.title.match(/^\[Improve QP (qp-[^\]]+|[0-9a-f-]+)\]/i);
                if (!titleMatch?.[1]) return null;
                const qpTargetId = titleMatch[1];

                // Persisted "already deployed" marker (0.8.4 follow-up).
                // Without this, the banner re-derives from the agent
                // message content on every render — and that content
                // still has the KRONN:QP_IMPROVED signal + JSON block
                // forever, so the CTA stayed active after a successful
                // deploy. Now we stash the resulting version index in
                // localStorage and render the disabled "✅ déployé"
                // state instead. Cf. [[project_qp_ai_improver]].
                const deployedVersion = getDeployedVersion(activeDiscussion.id);
                if (deployedVersion != null) {
                  return (
                    <Notice className="disc-cta-notice" tone="success">
                      {t('qp.deployedAtVersion', String(deployedVersion))}
                    </Notice>
                  );
                }

                const agentMsgs = activeDiscussion.messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
                const wfStreamedText = streamingMap[activeDiscussion.id] ?? '';
                const readyMsg = [...agentMsgs].reverse().find(m => m.content.toUpperCase().includes('KRONN:QP_IMPROVED'))
                  || (wfStreamedText.toUpperCase().includes('KRONN:QP_IMPROVED') ? { content: wfStreamedText } : null);
                if (!readyMsg) return null;
                const jsonMatch = readyMsg.content.match(/```json\s*\n([\s\S]*?)\n```/);
                if (!jsonMatch) return null;
                let parsedPayload: Record<string, unknown> | null = null;
                try {
                  const v: unknown = JSON.parse(jsonMatch[1]);
                  if (v && typeof v === 'object') parsedPayload = v as Record<string, unknown>;
                } catch { return null; }
                if (!parsedPayload) return null;
                // 0.8.6 — sanitize the agent-emitted payload before
                // the PUT. Strips `id`, coerces `null` to backend
                // defaults on non-Option fields, normalises `tier`.
                // Cf. lib/qp-improver-sanitize.ts for the full
                // contract + unit tests.
                sanitizeQpImproverPayload(parsedPayload);

                const isDeploying = deployingQpDiscId === activeDiscussion.id;

                return (
                  <Notice className="disc-cta-notice" tone="success" action={{
                    label: isDeploying ? t('qp.deployInProgress') : t('qp.deployImproved'),
                    icon: isDeploying ? <Loader2 className="spin" /> : <Check />,
                    buttonProps: { disabled: isDeploying },
                    onClick: async () => {
                        // useRef guard against a fast double-click — the
                        // `disabled` prop is closure-stale for ~1 paint
                        // after setState. Cf. [[feedback_race_guards]].
                        if (deployingQpRef.current) return;
                        deployingQpRef.current = true;
                        setDeployingQpDiscId(activeDiscussion.id);
                        try {
                          await quickPromptsApi.update(qpTargetId, parsedPayload as unknown as Parameters<typeof quickPromptsApi.update>[1]);
                          // Look up the freshly-snapshotted version index.
                          // `history` returns versions newest-first; the
                          // first entry IS the one we just wrote. If for
                          // any reason the history call fails (network
                          // flake mid-deploy), we still claim success and
                          // mark with `?` rather than blocking the nav.
                          let newVersion: number | null = null;
                          try {
                            const versions = await quickPromptsApi.history(qpTargetId);
                            if (versions.length > 0) newVersion = versions[0].version_index;
                          } catch { /* non-fatal — version display falls back */ }
                          if (newVersion != null) {
                            setDeployedVersion(activeDiscussion.id, newVersion);
                            toast(t('qp.deploySuccess', String(newVersion)), 'success');
                          }
                          // 0.8.5 follow-up — the improved QP at its own
                          // address on the Quick Prompts tab, scrolled to and
                          // flashed on arrival.
                          onNavigate('workflows', { quickPromptId: qpTargetId });
                        } catch (e) {
                          // 0.8.4 follow-up — pre-fix this was a silent
                          // `console.warn`, so a 400 from the backend
                          // (agent-emitted JSON missing required fields,
                          // invalid agent enum, etc.) looked to the user
                          // like "click does nothing".
                          //
                          // 0.8.6 — also log the FULL error to DevTools
                          // for power-user debug. userError now surfaces
                          // "Server error (HTTP 422) — …" verbatim in
                          // the toast, but the agent-emitted payload
                          // itself is worth keeping in the console too.
                          console.error('Deploy QP improver failed:', e, 'payload:', parsedPayload);
                          toast(t('qp.deployFailed', userError(e)), 'error');
                        } finally {
                          deployingQpRef.current = false;
                          setDeployingQpDiscId(null);
                        }
                    },
                  }}>
                    {t('qp.improvedReady')}
                  </Notice>
                );
              })()}

              {/* Bootstrap++ gated validation banners */}
              {(() => {
                if (!isBootstrapDisc(activeDiscussion.title)) return null;
                const bAgentMsgs = activeDiscussion.messages.filter((m, idx) => m.role === 'Agent' && idx > 0);
                const lastBMsg = bAgentMsgs.length > 0 ? bAgentMsgs[bAgentMsgs.length - 1] : null;
                const bStreamedText = streamingMap[activeDiscussion.id] ?? '';
                // While the user is waiting for the agent's NEW reply (just clicked
                // a "Validate" CTA → sendingMap is set OR streamed text starts
                // arriving), we must ignore the previous saved message — otherwise
                // the OLD signal in lastBMsg.content keeps the OLD banner visible
                // even after the user moved on. The right "lastContent" during a
                // run is the new streaming buffer alone; once the run ends and
                // sendingMap clears, the fresh message in DB takes over.
                const isAwaitingReply = !!sendingMap[activeDiscussion.id] || bStreamedText.length > 0;
                const lastContent = isAwaitingReply
                  ? bStreamedText
                  : (lastBMsg?.content ?? '');
                if (!lastContent) return null;
                const upper = lastContent.toUpperCase();

                if (upper.includes('KRONN:REPO_READY')) {
                  return (
                    <Notice className="disc-cta-notice" tone="info" action={{
                      label: t('bootstrap.analyzeArchitecture'),
                      icon: <Play />,
                      onClick: () => { handleSendMessage(t('bootstrap.repoValidated')); },
                    }}>
                      {t('bootstrap.repoReady')}
                    </Notice>
                  );
                }

                if (upper.includes('KRONN:ARCHITECTURE_READY')) {
                  return (
                    <Notice className="disc-cta-notice" tone="info" action={{
                      label: t('bootstrap.generatePlan'),
                      icon: <Play />,
                      onClick: () => { handleSendMessage(t('bootstrap.architectureValidated')); },
                    }}>
                      {t('bootstrap.architectureReady')}
                    </Notice>
                  );
                }

                // STRUCTURE_READY is treated as a PLAN_READY alias — LLM
                // hallucinates it when Stage 2 produces a structural breakdown
                // (e.g. "modules Core/Dilem/Shared, 15 chantiers") rather than
                // an explicit "plan" header. Same CTA fires the issue creation.
                if (upper.includes('KRONN:PLAN_READY') || upper.includes('KRONN:STRUCTURE_READY')) {
                  return (
                    <Notice className="disc-cta-notice" tone="success" action={{
                      label: t('bootstrap.createIssues'),
                      icon: <Play />,
                      onClick: () => { handleSendMessage(t('bootstrap.planValidated')); },
                    }}>
                      {t('bootstrap.planReady')}
                    </Notice>
                  );
                }

                // Accept both ISSUES_READY (canonical, *_READY family) and
                // ISSUES_CREATED (legacy / what older skill versions used).
                // Claude regularly hallucinates one when the skill says the
                // other — covering both gives us a stable banner regardless.
                if (upper.includes('KRONN:ISSUES_READY') || upper.includes('KRONN:ISSUES_CREATED')) {
                  const proj = projects.find(p => p.id === activeDiscussion.project_id);
                  return (
                    <Notice className="disc-cta-notice" tone="success" action={[
                      // Dev kickoff (0.7.1): a new room prefilled with "start on issue #1", left
                      // unlocked so the issue or the constraints can be changed before sending.
                      ...(proj && onSetDiscPrefill ? [{
                        label: t('bootstrap.startDev'),
                        icon: <Play />,
                        onClick: () => {
                          onSetDiscPrefill({
                            projectId: proj.id,
                            title: t('bootstrap.devKickoffTitle'),
                            prompt: t('bootstrap.devKickoffPrompt'),
                            locked: false,
                          });
                          onNavigate('discussions', { projectId: proj.id });
                        },
                      }] : []),
                      {
                        label: t('bootstrap.viewProject'),
                        icon: <Check />,
                        onClick: () => { if (proj) onNavigate('projects', { projectId: proj.id }); },
                        buttonProps: newTabClickProps(proj ? projectPath(proj.id) : null),
                      },
                    ]}>
                      {t('bootstrap.issuesCreated')}
                    </Notice>
                  );
                }

                return null;
              })()}

              {/* Queued follow-ups are part of the transcript tail, after the
                  live agent reply. Keeping this inside `.disc-messages` makes
                  the outbox visible in chronological order and lets the normal
                  bottom-scroll machinery follow it. */}
              <QueuedMessages
                messages={queuedMessages}
                copiedId={copiedMsgId}
                onCopy={handleMsgCopy}
                onRetry={retryQueuedMessage}
                onRemove={removeQueuedMessage}
                onClearAll={clearMessageQueue}
              />
              </>}
              {transcript.canExpand && (
                <button
                  type="button"
                  className="disc-page-btn"
                  onClick={() => {
                    transcript.toggleAll();
                    moveTranscript('latest');
                  }}
                >
                  {transcript.expanded ? t('disc.pagedThread') : t('disc.fullThread')}
                </button>
              )}
              </QuestionRevealContext.Provider>
              </QuestionRoomContext.Provider>
              </MessageFoldContext.Provider>
              </MessageCompactContext.Provider>

              <div ref={chatEndRef} />

              {/* The floating jumps ride a sticky anchor at the end of the
                  thread: pinned to the thread's own bottom edge, they never
                  overlap the composer, whatever its height; as tall as the
                  arrows, it keeps their room below the last message. */}
              <div className="disc-scroll-jump-anchor">
                {/* Floating "↓ New messages" pill — appears when the user is
                    scrolled up while new content (a new message OR streaming
                    chunks) is arriving. Click jumps back to the bottom and
                    re-engages auto-scroll. */}
                {!stickToBottom && hasNewWhileScrolledUp && (
                  <button
                    className="disc-jump-to-bottom"
                    onClick={() => moveTranscript('latest')}
                    aria-label={t('disc.jumpToLatest')}
                  >
                    ↓ {t('disc.newContent')}
                  </button>
                )}

                {/* Persistent jump arrows. Render as a small vertical stack in
                 *  the bottom-right of the message list. They appear only when
                 *  there's actually scroll room in that direction — short
                 *  discussions stay clean. User feedback on 2026-05-09:
                 *  "quand on est au début ou à la fin, on doit scroller à
                 *  mort pour aller à l'autre bout, pas moyen d'avoir une
                 *  petite flèche pour y aller direct". */}
                <div
                  className="disc-scroll-jump-stack"
                  aria-hidden={!scrolledFromTop && !transcript.hasEarlier && stickToBottom}
                  data-resting={jumpArrowsResting}
                >
                  {(scrolledFromTop || transcript.hasEarlier) && (
                    <button
                      type="button"
                      className="disc-scroll-jump-btn"
                      title={t('disc.scrollToTop')}
                      aria-label={t('disc.scrollToTop')}
                      onClick={() => {
                        if (transcript.hasEarlier) moveTranscript('first');
                        else messagesContainerRef.current?.scrollTo({ top: 0, behavior: 'smooth' });
                      }}
                    >
                      ↑
                    </button>
                  )}
                  {!stickToBottom && (
                    <button
                      type="button"
                      className="disc-scroll-jump-btn"
                      data-has-new={hasNewWhileScrolledUp}
                      title={t('disc.scrollToBottom')}
                      aria-label={t('disc.scrollToBottom')}
                      onClick={() => moveTranscript('latest')}
                      data-testid="disc-scroll-to-bottom"
                    >
                      ↓
                    </button>
                  )}
                </div>
              </div>
            </div>

            {/* Structured agent questions form (0.3.5) — surfaced when the
                latest agent message contains `{{var}}: question` entries.
                Hidden while the agent is still streaming (the pattern might
                not be complete yet) and while a send is in flight. */}
            {(() => {
              if (!activeDiscussion) return null;
              if (sendingMap[activeDiscussion.id]) return null;
              const streaming = streamingMap[activeDiscussion.id];
              if (streaming && streaming.length > 0) return null;
              const agentMsgs = activeDiscussion.messages.filter(m => m.role === 'Agent');
              const lastAgent = agentMsgs.length > 0 ? agentMsgs[agentMsgs.length - 1] : null;
              const lastMsg = activeDiscussion.messages[activeDiscussion.messages.length - 1];
              // Only show if the VERY last message is the agent one (user
              // hasn't replied yet — otherwise the form is stale).
              if (!lastAgent || lastMsg !== lastAgent) return null;
              const questions = parseAgentQuestions(lastAgent.content);
              if (questions.length === 0) return null;
              return (
                <AgentQuestionForm
                  questions={questions}
                  discussionId={activeDiscussion.id}
                  onSubmit={(reply) => handleSendMessage(reply)}
                  t={t}
                />
              );
            })()}

            {shareWithdrawn && (
              <Notice tone="warning" className="disc-cta-notice">{t('disc.shareWithdrawn')}</Notice>
            )}
            {/* Input — unified composer.
                `key={activeDiscussion.id}` forces a fresh mount whenever the
                user switches discussions. Without this, React re-uses the
                same ChatInput instance and the non-controlled textarea keeps
                its DOM value from the previous discussion — reported as the
                "même message dans toutes les discussions" bug on 2026-04-15.
                Remount is cheap here and also gives us a clean reset of
                mention popover / emoji popover / voice mode / draft hydration. */}
            <ChatInput
              key={activeDiscussion.id}
              discussion={activeDiscussion}
              agents={agents}
              sending={sending}
              disabled={activeAgentDisabled || shareWithdrawn}
              ttsEnabled={ttsEnabled}
              ttsState={ttsState}
              worktreeError={worktreeError}
              partialPending={partialPending?.discId === activeDiscussion.id}
              {...(partialPending?.discId === activeDiscussion.id && partialPending.blockingMessageId !== undefined
                ? { partialPendingMessageId: partialPending.blockingMessageId } : {})}
              partialForcing={partialForcing}
              onPartialPendingForce={handlePartialPendingForce}
              onPartialPendingDismiss={() => setPartialPending(null)}
              availableSkills={availableSkills}
              availableDirectives={availableDirectives}
              onSend={handleSendMessage}
              onStop={handleStop}
              activeAgents={composerActiveAgents}
              onStopAgent={handleStopAgent}
              stoppingAgentIds={stoppingDispatchIds}
              onOrchestrate={handleOrchestrate}
              onTtsToggle={handleTtsToggle}
              onWorktreeErrorDismiss={() => setWorktreeError(null)}
              onWorktreeRetry={handleWorktreeRetry}
              isAgentRestricted={isAgentRestricted}
              requiresEnable={requiresEnable}
              codexUnconfinedInContainer={codexUnconfinedInContainer}
              contextFiles={pendingContextFiles}
              onUploadFiles={handleUploadFiles}
              onDeleteContextFile={handleDeleteContextFile}
              uploadingFiles={uploadingFiles}
              chainableQPs={chainableQPs}
              queuedQP={queuedQP}
              onQueueQP={queueQP}
              onCancelQueuedQP={cancelQueuedQP}
              replyTarget={replyTarget}
              hasDiscussionNotes={activeDiscussion.messages.some(message => message.channel === 'note')}
              showDiscussionNotes={showDiscussionNotes}
              onToggleDiscussionNotes={toggleDiscussionNotes}
              hasOrchestrationMessages={activeDiscussion.messages.some(isOrchestrationMessage)}
              showOrchestrationMessages={showOrchestrationMessages}
              onToggleOrchestrationMessages={toggleOrchestrationMessages}
              onCancelReply={() => {
                clearReplyDraft(activeDiscussion.id);
                setReplyToMessageId(null);
              }}
              {...(agentAccess?.model_tiers === undefined ? {} : { modelTiers: agentAccess.model_tiers })}
              externalConnections={externalConnections}
              toast={toast}
              t={t}
            />

            {/* KT-619 — the human's own publication authority, held for as
                long as this page is open and stored nowhere. */}
            <ImportantMessageForm
              key={`important:${activeDiscussion.id}`}
              discussionId={activeDiscussion.id}
              grant={publicationGrant}
              onGrantChange={value => {
                cancelQueuedPreparation();
                setPublicationGrant(value);
              }}
              onPublish={async submission => {
                const outcome = await submitImportantMessage(submission);
                if (outcome === 'confirmed' || outcome === 'text-only' || outcome === 'uncertain') {
                  refreshImportantMessages(submission.discussionId);
                  refetchDiscussions();
                  reloadDiscussion(submission.discussionId);
                }
                return outcome;
              }}
              onOpenSettings={() => onNavigate('settings')}
              tasks={[
                ...(discussionPlanRoom === activeDiscussion.id && discussionPlan?.discussion_id === activeDiscussion.id && discussionPlan.primary_objective ? [discussionPlan.primary_objective] : []),
                ...(discussionPlanRoom === activeDiscussion.id && discussionPlan?.discussion_id === activeDiscussion.id ? discussionPlan.active.map(relation => relation.task) : []),
                ...(discussionPlanRoom === activeDiscussion.id && discussionPlan?.discussion_id === activeDiscussion.id ? discussionPlan.later.map(relation => relation.task) : []),
              ].filter((task, index, all) => all.findIndex(candidate => candidate.reference === task.reference) === index)}
              t={t}
            />

            </div>{/* end messages column */}

            {/* The mobile sidebar is a full-screen sheet above the panel: the panel
                waits (its state is kept) instead of opening hidden underneath. */}
            {activeSidePanel && !(isMobile && sidebarOpen) && (
            <DetailSidePanel
              kind="discussion"
              testId="panel-switcher"
              title={activeDiscussion.title}
              railLabel={t('disc.panelRail.group')}
              activeId={activeSidePanel}
              onSelect={(id) => {
                if (id === activeSidePanel) return;
                openOnlyPanel(id);
              }}
              onClose={() => {
                setInitialGitWorkspaceId(undefined);
                openOnlyPanel(null);
              }}
              closeLabel={t('disc.panelRail.close')}
              closeTestId="panel-open-toggle"
              returnFocusRef={detailsButtonRef}
              menuLabel={t('disc.panelRail.more')}
              menuActions={[
                {
                  id: 'export',
                  label: t('disc.portability.export'),
                  icon: exportingDiscussion
                    ? <Loader2 size={14} className="spin" />
                    : <Download size={14} />,
                  disabled: exportingDiscussion,
                  onSelect: () => { void exportActiveDiscussion(activeDiscussion.id); },
                },
                {
                  id: 'copy-id',
                  label: t('disc.panelRail.copyId'),
                  icon: <Copy size={14} />,
                  onSelect: () => {
                    void navigator.clipboard.writeText(activeDiscussion.id).then(
                      () => toast(t('disc.idCopied'), 'success'),
                      () => toast(t('disc.idCopyFailed'), 'error'),
                    );
                  },
                },
                // KT-1898 — Delete lives in the header's "…" menu only, as its last item.
              ]}
              panels={{
                settings: {
                  label: t('disc.panelRail.settings'),
                  description: t('disc.settingsPanel'),
                  icon: <Settings size={18} />,
                  render: () => (
                    <DiscussionSettingsPanel
                      discussion={activeDiscussion}
                      projects={projects}
                      availableSkills={availableSkills}
                      availableProfiles={availableProfiles}
                      availableDirectives={availableDirectives}
                      mcpConfigs={mcpConfigs}
                      mcpIncompatibilities={mcpIncompatibilities}
                      contacts={contactsList}
                      contactsOnline={contactsOnline}
                      onRequestTestMode={() => { void handleRequestTestMode(activeDiscussion.id); }}
                      onDiscussionUpdated={handleDiscussionUpdated}
                      onShare={async (contactIds) => {
                        // KT-2371 — the toast names who it was shared with.
                        const names = contactNames(contactsList, contactIds);
                        try {
                          await discussionsApi.share(activeDiscussion.id, contactIds);
                          toast(t('disc.sharedWithContact', names), 'success');
                          reloadDiscussion(activeDiscussion.id);
                          refetchDiscussions();
                        } catch (error) {
                          if (!isStrongDeclined(error)) toast(t('disc.shareFailed', localizedRefusal(error, t, tp, locale)), 'error');
                        }
                      }}
                      // KT-2371 — only a room's host takes a member's access back.
                      received={Boolean(activeDiscussion.received_from)}
                      hostUnknown={activeDiscussion.host_unknown === true}
                      sharePending={activeDiscussion.share_pending ?? EMPTY_NAMES}
                      noAgent={activeNoAgent}
                      {...(activeDiscussion.received_from ? {} : {
                        onUnshare: async (contactId, name) => {
                          try {
                            await discussionsApi.unshare(activeDiscussion.id, contactId);
                            toast(t('disc.unshared', name), 'success');
                            reloadDiscussion(activeDiscussion.id);
                            refetchDiscussions();
                          } catch (error) {
                            if (!isStrongDeclined(error)) toast(t('disc.shareFailed', localizedRefusal(error, t, tp, locale)), 'error');
                          }
                        },
                      })}
                      toast={toast}
                    />
                  ),
                },
                access: {
                  label: t('access.title'),
                  description: t('access.panel.description'),
                  icon: <ShieldCheck size={18} />,
                  badge: <DiscussionAccessPendingBadge discussionId={activeDiscussion.id} />,
                  render: () => (
                    <AccessPanel
                      subject={{ kind: 'room', discussionId: activeDiscussion.id, primaryProjectId: activeDiscussion.project_id ?? null }}
                      projects={projects.filter(project => !isHiddenPath(project.path))}
                      toast={toast}
                    />
                  ),
                },
                plan: {
                  label: t('disc.panelRail.plan'),
                  description: t('planning.openPlan'),
                  icon: <ListTodo size={18} />,
                  badge: proposalInboxDiscussionId === activeDiscussion.id
                  && (proposalInbox?.pending_item_count ?? 0) > 0
                  ? proposalInbox?.pending_item_count
                  : undefined,
                  render: () => (
                    <DiscussionPlanPanel
                      key={`${activeDiscussion.id}:${planTaskTarget?.discussionId === activeDiscussion.id ? planTaskTarget.sequence : 0}`}
                      discussionId={activeDiscussion.id}
                      {...(planTaskTarget?.discussionId === activeDiscussion.id ? {
                        initialTaskId: planTaskTarget.taskId,
                        ...(planTaskTarget.executionAction ? { initialExecutionAction: planTaskTarget.executionAction } : {}),
                      } : {})}
                      onChanged={setDiscussionPlan}
                      onNavigateDiscussion={(targetDiscussionId, options) => {
                        if (options?.gitWorkspaceId) {
                          setPendingGitWorkspace({ discussionId: targetDiscussionId, workspaceId: options.gitWorkspaceId });
                        }
                        setActiveDiscussionId(targetDiscussionId);
                        ensureDiscussionVisible(targetDiscussionId);
                        reloadDiscussion(targetDiscussionId);
                        setShowPlanPanel(false);
                      }}
                      onNavigateProject={(projectId) => {
                        setShowPlanPanel(false);
                        onNavigate('projects', { projectId });
                      }}
                      toast={toast}
                    />
                  ),
                },
                assets: {
                  label: t('disc.panelRail.assets'),
                  description: t('disc.assets.open', activeContextFiles.length),
                  icon: <Images size={18} />,
                  render: () => (
                    <DiscussionAssetsPanel
                      discussionId={activeDiscussion.id}
                      files={activeContextFiles}
                      connections={mediaConnections}
                      onMediaLaunched={(jobId) => {
                        const launchedDiscussionId = activeDiscussion.id;
                        void runsApi.get(jobId).then(run => {
                          if (activeDiscussionIdRef.current !== launchedDiscussionId) return;
                          const messageId = (run.result as { message_id?: string } | null)?.message_id;
                          // Only places the bubble: a relist already in may be newer than this read.
                          if (messageId) {
                            setMediaJobsByMessage(current => (current[messageId] ? current : { ...current, [messageId]: run }));
                          }
                        }).catch(() => { /* the scheduled relist remains authoritative */ });
                        reloadDiscussion(activeDiscussion.id);
                      }}
                      openAssetRequest={showAssetsPanel ? assetOpenRequest : null}
                      retryRequest={showAssetsPanel ? mediaRetryRequest : null}
                      onAssetDeleted={(fileId) => {
                        // Dropped from the discussion's own inventory, which every
                        // surface reads: the grid, the counters, the carousel and a
                        // message's attachments all follow from this one map.
                        const discId = activeDiscussion.id;
                        setContextFilesMap(current => ({
                          ...current,
                          [discId]: (current[discId] ?? []).filter(file => file.id !== fileId),
                        }));
                      }}
                      onAssetExtracted={(file) => {
                        // Same single inventory as a deletion, so the fresh frame is
                        // immediately offered as a starting image by the launcher.
                        const discId = activeDiscussion.id;
                        setContextFilesMap(current => ({
                          ...current,
                          [discId]: [...(current[discId] ?? []), file],
                        }));
                      }}
                      onNavigateMessage={(messageId) => {
                        setShowAssetsPanel(false);
                        handleReplyNavigate(messageId);
                        requestAnimationFrame(() => {
                          const row = [...(messagesContainerRef.current?.querySelectorAll<HTMLElement>(
                            '[data-message-id]',
                          ) ?? [])].find(item => item.dataset['messageId'] === messageId);
                          if (!row) return;
                          row.classList.add('disc-message-asset-target');
                          window.setTimeout(() => row.classList.remove('disc-message-asset-target'), 1800);
                        });
                      }}
                      t={t}
                    />
                  ),
                },
                notes: {
                  label: t('disc.panelRail.notes'),
                  description: t('disc.note.panelOpen'),
                  icon: <NotebookPen size={18} />,
                  render: () => (
                    <DiscussionNotesPanel
                      discussionId={activeDiscussion.id}
                      refreshKey={notesRefresh}
                      toast={toast}
                      t={t}
                    />
                  ),
                },
                git: {
                  label: t('disc.panelRail.git'),
                  description: pendingFilesCount > 0
                  ? tp('git.pendingFilesTooltip', pendingFilesCount)
                  : t('git.filesBtn'),
                  icon: <GitBranch size={18} />,
                  badge: pendingFilesCount > 0 ? (pendingFilesCount > 9 ? '9+' : pendingFilesCount) : undefined,
                  render: () => (
                    <GitPanel
                      {...(activeDiscussion.project_id == null ? {} : { projectId: activeDiscussion.project_id })}
                      discussionId={activeDiscussion.id}
                      {...(initialGitWorkspaceId === undefined ? {} : { initialWorkspaceId: initialGitWorkspaceId })}
                    />
                  ),
                },
                terminal: terminalEnabled ? {
                  label: t('disc.panelRail.terminal'),
                  description: t('git.terminal'),
                  icon: <Terminal size={18} />,
                  render: () => (
                    <TerminalPanel
                      key={activeDiscussion.id}
                      discussionId={activeDiscussion.id}
                    />
                  ),
                } : null,
              }}
            />
            )}
            </div>{/* end flex row (messages + utility panel) */}
          </>
        ) : !showNewDiscussion && <>
          {isMobile && (
            <button
              className="disc-placeholder-menu-btn"
              onClick={() => setSidebarOpen(true)}
              aria-label={t('collection.openCollection')}
            >
              <Menu size={20} />
            </button>
          )}
          {/* KT-1897 — with nothing open, starting a discussion is the page's one primary (KT-1899). */}
          <EmptyState
            kind="nothingSelected"
            icon={<MessageSquare />}
            title={t('disc.selectTitle')}
            description={t('disc.selectOrCreate')}
            action={{ label: t('disc.newTitle'), icon: <Plus />, onClick: () => setShowNewDiscussion(true) }}
          />
        </>}
      </div>
    </div>
  );
}
