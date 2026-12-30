import { Fragment, useState, useMemo, useRef, useEffect, useCallback, useId } from 'react';
import type { ReactNode } from 'react';
import { discussionPath, workflowPath } from '../lib/routes';
import { P2pOffNotice } from './P2pOffNotice';
import '../pages/DiscussionsPage.css';
import { DiscussionWeightBadge } from './DiscussionWeightBadge';
import { DiscussionRowMeta } from './DiscussionRowMeta';
import { boundedWeightIds, useDiscussionWeights } from '../lib/useDiscussionWeights';
import { unseenBasis } from '../lib/discussionUiUtils';
import { describeDeleteRefusals, DiscussionsDeleteRefused } from '../lib/discussionDelete';
import { GlobalSearchPanel } from './GlobalSearchPanel';
import { useCollectionView } from '../hooks/useCollectionView';
import { CollectionSidebarFooter } from './CollectionSidebarFooter';
import { CollectionShell, type CollectionLoadState, type CollectionMenuAction, type CollectionSectionsContext } from './CollectionShell';
import type { CollectionRowMarker, CollectionRowModel } from './CollectionRow';
import type { CollectionSection, CollectionSectionTool } from './CollectionSection';
import type { MenuItem } from './ui/Menu';
import { useConfirm } from './ui/useConfirm';
import type { Discussion, Project, Contact, BatchRunSummary, ExecutionDiscussionLink, FormerRooms, RunStatus } from '../types/generated';
import type { MessageSearchHit } from '../types/generated';
import { assistantConversations as assistantConversationsApi, projects as projectsApi } from '../lib/api';
import { getProjectGroup, isBootstrapDisc, isBriefingDisc, isHiddenPath, isValidationDisc, SMART_SECTIONS_MIN_ITEMS } from '../lib/constants';
import { GravatarAvatar } from './GravatarAvatar';
import type { ListedContact } from '../lib/contactTransport';
import { refusalWithFallback, isLocalizedRefusal, localizedRefusal, refusalMessage } from '../lib/userError';
import { discussionMosaicUrl, MAX_MOSAIC_DISCUSSIONS } from '../lib/discussion-mosaic-navigation';
import { formatRelativeTime } from '../lib/relativeTime';
import { discussionAgentModel } from '../lib/agentModelResolution';
import { agentIdentityText } from './ui/agentIdentityKinds';
import { useT } from '../lib/I18nContext';
import type { ToastFn } from '../hooks/useToast';
import {
  Folder, Plus, X, MessageSquare, Archive, LayoutGrid, Users2, Users, Trash2, CheckCheck, Columns3, ListChecks, LogIn,
  Loader2, Upload, CircleDot, Clock3, Bot, Star, RefreshCw, Copy, Download, Square, AlertOctagon, Hourglass,
  ShieldCheck, Zap, Rocket, GitBranch, ArrowUpRight, RotateCcw,
} from 'lucide-react';
import { ASSISTANT_CONVERSATIONS_CHANGED } from './assistantConversation';
import type { AgentIdentityModel } from './ui/agentIdentityKinds';
import { isStrongDeclined } from '../lib/strongConfirm';

export interface DiscussionSidebarProps {
  discussions: Discussion[];
  loadState?: CollectionLoadState | undefined;
  onRetryLoad?: (() => void) | undefined;
  /** Human-facing agent/provider label by discussion id. */
  agentLabels?: Record<string, string>;
  /** KT-1936 — the agent's model by discussion id, resolved as the header resolves it. */
  agentModels?: Record<string, AgentIdentityModel>;
  projects: Project[];
  activeId: string | null;
  sendingMap: Record<string, boolean>;
  /** Batch children created but not yet running (throttled). Rendered
   *  as a distinct "en file" state vs the active "en cours" spinner. */
  queuedMap?: Record<string, boolean>;
  /** Durable parent/child execution lineage. Children are rendered exactly
   * once under their principal room; missing parents stay ordinary rows. */
  executionLinks?: ExecutionDiscussionLink[];
  lastSeenMsgCount: Record<string, number>;
  contacts: ListedContact[];
  contactsOnline: Record<string, boolean>;
  wsConnected: boolean;
  isMobile: boolean;
  onSelect: (discId: string, msgCount: number) => void;
  onArchive: (discId: string) => void;
  onUnarchive: (discId: string) => void;
  onDelete: (discId: string) => void;
  /** Downloads the discussion as a portable bundle, from its row menu. */
  onExport?: (discId: string) => void;
  onBulkArchive?: (discIds: string[]) => Promise<void>;
  onBulkDelete?: (discIds: string[]) => Promise<void>;
  /** Opens a durable free comparison for the selected discussions. */
  onCompareSelected?: (discIds: string[]) => Promise<void>;
  onTogglePin: (discId: string, pinned: boolean) => void;
  onNewDiscussion: () => void;
  onImportDiscussion?: (file: File) => Promise<void>;
  onClose: () => void;
  /** Called when the user clicks the ⏹ stop button inline on a disc that
   *  is currently Running (isSending). Parent calls `discussionsApi.stop`
   *  and updates sendingMap on success. */
  onStopDiscussion?: (discId: string) => void;
  onContactAdd: (code: string) => Promise<void>;
  /** Re-pair a `needs_repair` contact: returns a pairing code issued for that
   *  contact only (it cannot pair anybody else). Optional — the action is
   *  hidden when absent. */
  onContactRepair?: (contactId: string) => Promise<string>;
  /** KT-2370 — the discussions a deleted contact was a member of, offered to
   *  the contact paired again under its invite code. */
  formerRooms?: FormerRooms[];
  /** Offer `contact` its former discussions back (a share: it asks the code). */
  onGiveBack?: (contact: Contact) => void;
  /** Unified "join by code": resolves a kr-join token local OR cross-instance
   *  (mirrors the disc back over WS) and opens it. Rejects with a message on
   *  failure (expired / not found). Optional — the button is hidden when absent. */
  onJoinByCode?: (code: string) => Promise<void>;
  /** Click a contact → open (or create) a 1:1 shared discussion with them.
   *  Optional — the row is only clickable when provided. */
  onStartChat?: (contact: Contact) => void;
  onContactDelete: (id: string) => Promise<void>;
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
  /** Active Kronn locale — used for the batch group relative-time formatter. */
  lang?: string;
  /** Batch run summaries (run_id → parent workflow meta). Populated by the
   *  parent with `quickPromptsApi.listBatchRunSummaries()` so each batch group
   *  in the sidebar can show a clickable pastille pointing back to the
   *  workflow run that spawned it. */
  batchSummaries?: BatchRunSummary[];
  /** Called when the user clicks the "↗ run #N · {workflow}" pastille on a
   *  batch group. Parent is expected to switch to the workflows tab + open
   *  the detail panel for that workflow. */
  onNavigateWorkflow?: (workflowId: string) => void;
  /** Called when the user clicks "🗑" on a batch group header and confirms.
   *  Parent calls the DELETE /api/workflow-runs/:run_id endpoint, then
   *  refetches discussions + batchSummaries so the group disappears live. */
  onDeleteBatch?: (runId: string, discCount: number) => void;
  /** Called when the user clicks "↻" (retry) on a batch group header.
   *  The backend replays the durable agent+tier+connection matrix while
   *  resolving the currently configured model for each tier. The old
   *  batch stays in place; a new batch is spawned alongside it.
   *  Only enabled when `quick_prompt_id` is known on the BatchRunSummary
   *  (top-level manual batches; nested workflow batches need a different
   *  surface). Tya's audit on 2026-05-09 flagged the missing retry. */
  onRetryBatch?: (runId: string, qpId: string, discIds: string[]) => void;
  /** KT-2209 — « Stop the batch »: its running agents are stopped and no
   *  pending child is admitted afterwards. A batch delete refused while a
   *  child's agent runs names this action. */
  onStopBatch?: (runId: string) => void;
  /** KT-2209 — batches whose delete was refused because a child's work still
   *  runs (a command resume job, an agent process ending after a Stop). They
   *  may look finished here, yet the refusal sends the person to « Stop the
   *  batch »: the menu offers it for them too. */
  liveBatchRunIds?: ReadonlySet<string>;
  /** Opens the batch review cockpit. Parent loads the child messages on
   *  demand so the sidebar list stays cheap. */
  onReviewBatch?: (runId: string, label: string, discIds: string[]) => void;
  /** Opens the generic side-by-side result workspace. Unlike triage review,
   * this preserves and renders each answer as rich Markdown. */
  onCompareBatch?: (runId: string, label: string, discIds: string[]) => void;
  /** Ref-setter so parent can expand groups when navigating to a discussion */
  collapsedGroups: Set<string>;
  onToggleGroup: (key: string) => void;
  /** Batch-run expansion is intentionally separate from persisted group
   *  collapse preferences: run ids are ephemeral and would otherwise grow
   *  localStorage forever. */
  openBatchRuns?: ReadonlySet<string>;
  onToggleBatchRun?: (runId: string) => void;
  /** Desktop only: collapse sidebar into a thin rail */
  onCollapse?: () => void;
  /** 0.8.3 (#277) — bulk-seed every discussion's last-seen counter to
   *  its current `message_count`. Wired from Dashboard via
   *  DiscussionsPage. Surfaces as a "Mark all as read" button in the
   *  sidebar header, gated on a non-zero total unread count so it
   *  doesn't bait the user when nothing's unread. */
  onMarkAllRead?: () => void;
  /** KT-70 / KT-1894 — Enter in the search field also searches the messages
   *  (server side) and lists the matches above the tree. Optional: without
   *  it, Enter does nothing more than typing. */
  globalSearchAuthors?: string[];
  onOpenGlobalSearchResult?: (hit: MessageSearchHit) => void;
}

/** Default cap on loose discs per project group in the sidebar: the rest
 *  mounts only on "+N more". On a 500-discussion seed this keeps the cold
 *  render under 500 ms. */
const PROJECT_LOOSE_LIMIT = 10;
const SMART_SECTION_LIMIT = 5;
const ARCHIVE_PAGE = 50;
const EMPTY_BATCH_RUNS: ReadonlySet<string> = new Set();
// Module constants: a fresh `{}` default per render would redraw every memoised row.
const EMPTY_LABELS: Record<string, string> = {};
const EMPTY_MODELS: Record<string, AgentIdentityModel> = {};
const EMPTY_FLAGS: Record<string, boolean> = {};
const EMPTY_LINKS: ExecutionDiscussionLink[] = [];
const EMPTY_SUMMARIES: BatchRunSummary[] = [];
const EMPTY_FORMER_ROOMS: FormerRooms[] = [];
/** KT-2270 — a batch run in one of these is not over, even with no child live this instant. */
const RUN_NOT_OVER: ReadonlySet<RunStatus> = new Set<RunStatus>(['Pending', 'Running', 'WaitingApproval', 'WaitingQuota']);
const NO_OP = () => {};

const GLOBAL_GROUP = '__global__';
const CONTACTS_GROUP = '__contacts__';
const PROJECTS_GROUP = '__projects__';
const EXEC_CHILDREN_PREFIX = '__exec_children__:';
/** The shortcut sections, whose rows also name their project. */
const SHORTCUT_SECTIONS = new Set(['__follow_up__', '__recent__', '__favorites__', '__assistants__']);

function formatBatchParent(summary: BatchRunSummary | undefined, t: (k: string, ...a: (string | number)[]) => string): string | null {
  if (!summary) return null;
  const seq = summary.parent_run_sequence;
  const name = summary.parent_workflow_name;
  if (!name) return null;
  return seq != null
    ? t('disc.batchFromWorkflowRun', seq, name)
    : t('disc.batchFromWorkflow', name);
}

export function DiscussionSidebar({
  discussions,
  loadState,
  onRetryLoad,
  agentLabels = EMPTY_LABELS,
  agentModels = EMPTY_MODELS,
  projects,
  activeId,
  sendingMap,
  queuedMap = EMPTY_FLAGS,
  executionLinks = EMPTY_LINKS,
  lastSeenMsgCount,
  contacts,
  contactsOnline,
  wsConnected,
  isMobile,
  onSelect,
  onArchive,
  onUnarchive,
  onDelete,
  onExport,
  onBulkArchive,
  onBulkDelete,
  onCompareSelected,
  onTogglePin,
  onNewDiscussion,
  onImportDiscussion,
  onClose,
  onStopDiscussion,
  onContactAdd,
  onContactRepair,
  formerRooms = EMPTY_FORMER_ROOMS,
  onGiveBack,
  onJoinByCode,
  onStartChat,
  onContactDelete,
  toast,
  t,
  lang = 'fr',
  batchSummaries = EMPTY_SUMMARIES,
  onNavigateWorkflow,
  onDeleteBatch,
  onRetryBatch,
  onStopBatch,
  liveBatchRunIds = EMPTY_BATCH_RUNS,
  onReviewBatch,
  onCompareBatch,
  collapsedGroups,
  onToggleGroup,
  openBatchRuns = EMPTY_BATCH_RUNS,
  onToggleBatchRun = NO_OP,
  onCollapse,
  onMarkAllRead,
  globalSearchAuthors = [],
  onOpenGlobalSearchResult,
}: DiscussionSidebarProps) {
  const { t: tUi, tp } = useT();
  const { confirm: askConfirm, dialog: confirmDialog } = useConfirm();
  // KT-1894 — typing filters the rows by title; Enter also runs the bounded
  // backend search over the messages, for the query it was pressed on.
  const [discSearchFilter, setDiscSearchFilter] = useState('');
  const [executionFolds, setExecutionFolds] = useState(new Map<string, { reveal?: string; collapsed: boolean }>());
  const [messageQuery, setMessageQuery] = useState<string | null>(null);
  const discQuery = discSearchFilter.trim().toLocaleLowerCase();
  const searching = discQuery !== '';
  const discView = useCollectionView('discussions');
  const favoritesOnly = discView.view.favoritesOnly;
  const sourceFilter = discView.view.filters['source'] ?? null;
  const changeSearch = useCallback((value: string) => {
    setDiscSearchFilter(value);
    // An emptied field closes the message matches.
    if (value.trim() === '') setMessageQuery(null);
  }, []);

  const batchMetaById = useMemo(() => {
    const m = new Map<string, BatchRunSummary>();
    for (const s of batchSummaries) m.set(s.run_id, s);
    return m;
  }, [batchSummaries]);
  const [showArchives, setShowArchives] = useState(false);
  const [showAddContact, setShowAddContact] = useState(false);
  // Pairing codes issued for contacts being re-paired, by contact id.
  const [repairCodes, setRepairCodes] = useState<Record<string, string>>({});
  const [addContactCode, setAddContactCode] = useState('');
  // KT-2372 — a pairing asks the other Kronn: the button says it is at work.
  const [addingContact, setAddingContact] = useState(false);
  const [showJoin, setShowJoin] = useState(false);
  const [joinCode, setJoinCode] = useState('');
  const [joining, setJoining] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const importInputId = useId();
  const importInFlightRef = useRef(false);
  const [importing, setImporting] = useState(false);

  // 0.8.4 (#294) — cross-agent source bindings, a LIST per disc (KT-85): a
  // cross-agent room carries one per joined CLI session.
  const [sourceBindings, setSourceBindings] = useState<Map<string, { source_agent: string; diverged: boolean }[]>>(() => new Map());

  // KT-74 — provenance of PORTABLE imports, kept apart from the bindings: a
  // disc can be bound, imported, or both, and the row must not merge the two.
  const [importProvenance, setImportProvenance] = useState<
    Map<string, { pseudo: string | null; avatarEmail: string | null }>
  >(() => new Map());

  const refreshImportProvenance = useCallback(() => {
    projectsApi.discImports()
      .then((rows) => {
        const m = new Map<string, { pseudo: string | null; avatarEmail: string | null }>();
        for (const row of rows ?? []) {
          // Only the portable route has a human to attribute.
          if (row.provenance_kind !== 'portable_bundle') continue;
          m.set(row.disc_id, {
            pseudo: row.imported_by_pseudo,
            avatarEmail: row.imported_by_avatar_email,
          });
        }
        setImportProvenance(m);
      })
      .catch((e) => {
        console.warn('discImports fetch failed', e);
      });
  }, []);

  useEffect(() => {
    refreshImportProvenance();
  }, [discussions.length, refreshImportProvenance]);

  // KT-1111 — configuration-assistant conversations live in their own section.
  const [assistantIds, setAssistantIds] = useState<ReadonlySet<string>>(() => new Set());
  const refreshAssistantIds = useCallback(() => {
    assistantConversationsApi.list()
      .then(rows => setAssistantIds(new Set(rows.map(row => row.discussion_id))))
      .catch(e => console.warn('assistant conversations fetch failed', e));
  }, []);
  useEffect(() => {
    refreshAssistantIds();
    window.addEventListener(ASSISTANT_CONVERSATIONS_CHANGED, refreshAssistantIds);
    return () => window.removeEventListener(ASSISTANT_CONVERSATIONS_CHANGED, refreshAssistantIds);
  }, [discussions.length, refreshAssistantIds]);

  const refreshSourceBindings = useCallback(() => {
    projectsApi.discSources()
      .then((rows) => {
        const m = new Map<string, { source_agent: string; diverged: boolean }[]>();
        for (const r of rows ?? []) {
          const entry = { source_agent: r.source_agent, diverged: r.diverged_at != null };
          const list = m.get(r.disc_id);
          // An older bridge session of the same CLI must not render two chips.
          if (!list) m.set(r.disc_id, [entry]);
          else if (!list.some(b => b.source_agent === entry.source_agent)) list.push(entry);
        }
        setSourceBindings(m);
      })
      .catch((e) => {
        // Non-fatal: the badge just doesn't render.
        console.warn('discSources fetch failed', e);
      });
  }, []);

  useEffect(() => {
    refreshSourceBindings();
    window.addEventListener('kronn:disc-source-changed', refreshSourceBindings);
    return () => {
      window.removeEventListener('kronn:disc-source-changed', refreshSourceBindings);
    };
    // discussions.length is a cheap proxy for "a disc was bound after mount".
  }, [discussions.length, refreshSourceBindings]);

  const sourceAgentsAvailable = useMemo(() => {
    const set = new Set<string>();
    for (const list of sourceBindings.values()) for (const b of list) set.add(b.source_agent);
    return Array.from(set).sort();
  }, [sourceBindings]);

  // The local filters: the title search, the bound source and "favourites only".
  const matchesFilters = (d: Discussion): boolean => {
    if (searching && !d.title.toLocaleLowerCase().includes(discQuery)) return false;
    if (favoritesOnly && !d.pinned) return false;
    if (sourceFilter) {
      const bind = sourceBindings.get(d.id);
      if (!bind || !bind.some(b => b.source_agent === sourceFilter)) return false;
    }
    return true;
  };

  // `queuedMap` is the live WS frame; `awaiting_agent` the DB truth, set for
  // the whole run, so `agent_running` tells queued from running. Running wins.
  const isQueuedDisc = useCallback((d: Discussion): boolean =>
    !sendingMap[d.id] && !d.agent_running && (!!queuedMap[d.id] || d.awaiting_agent), [queuedMap, sendingMap]);
  // A run this client never streamed leaves `sendingMap` empty: the DB knows.
  const isRunningDisc = useCallback((d: Discussion): boolean =>
    !!sendingMap[d.id] || !!d.agent_running, [sendingMap]);

  // Live discussions first: running > queued > rest, most recent inside each band.
  const byLiveThenRecent = (a: Discussion, b: Discussion): number => {
    const rank = (d: Discussion) => (isRunningDisc(d) ? 0 : isQueuedDisc(d) ? 1 : 2);
    return rank(a) - rank(b) || b.updated_at.localeCompare(a.updated_at);
  };

  const archivedDiscussions = useMemo(() => discussions.filter(d => d.archived), [discussions]);

  // 0.8.3 (#277) — unseen total across ALL discussions, archived and active
  // included: "mark all read" clears the whole backlog.
  const totalUnseenAll = useMemo(() => {
    let sum = 0;
    for (const disc of discussions) {
      const unseen = unseenBasis(disc) - (lastSeenMsgCount[disc.id] ?? 0);
      if (unseen > 0) sum += unseen;
    }
    return sum;
  }, [discussions, lastSeenMsgCount]);

  // Unseen count per group key, for the group headers: `__global__`,
  // `org::<name>` and each project id.
  const unseenByGroup = useMemo(() => {
    const map = new Map<string, number>();
    const add = (key: string, count: number) => {
      map.set(key, (map.get(key) ?? 0) + count);
    };
    for (const disc of discussions) {
      if (disc.archived) continue;
      if (disc.id === activeId) continue; // active disc is always "seen"
      const unseen = unseenBasis(disc) - (lastSeenMsgCount[disc.id] ?? 0);
      if (unseen <= 0) continue;
      if (!disc.project_id) {
        add(GLOBAL_GROUP, unseen);
        continue;
      }
      add(disc.project_id, unseen);
      const proj = projects.find(p => p.id === disc.project_id);
      if (proj) add(`org::${getProjectGroup(proj, t('disc.local'), t('disc.local'))}`, unseen);
    }
    return map;
  }, [discussions, activeId, lastSeenMsgCount, projects, t]);

  // ─── Contact handlers ─────────────────────────────────────────────────
  // Ref guard: two fast Enter presses must not add the same contact twice.
  const addContactInFlightRef = useRef(false);
  const handleContactAdd = async () => {
    if (addContactInFlightRef.current) return;
    if (!addContactCode.trim()) return;
    addContactInFlightRef.current = true;
    setAddingContact(true);
    try {
      await onContactAdd(addContactCode.trim());
      setAddContactCode('');
      setShowAddContact(false);
    } catch (error) {
      // A declined code added nothing: the typed code stays, nothing to report (KT-2332).
      if (isStrongDeclined(error)) return;
      // KT-2370 — a known refusal is worded here, with what to do; any other
      // keeps the backend's words after a localized lead.
      toast(isLocalizedRefusal(error)
        ? localizedRefusal(error, t, tp, lang)
        : `${t('contacts.addError')}: ${refusalMessage(error)}`, 'error');
    } finally {
      addContactInFlightRef.current = false;
      setAddingContact(false);
    }
  };

  const handleContactRepair = async (contactId: string) => {
    if (!onContactRepair) return;
    try {
      const code = await onContactRepair(contactId);
      setRepairCodes(prev => ({ ...prev, [contactId]: code }));
    } catch (error) {
      if (isStrongDeclined(error)) return;
      if (isLocalizedRefusal(error)) {
        toast(localizedRefusal(error, t, tp, lang), 'error');
        return;
      }
      const reason = error instanceof Error && error.message ? `: ${error.message}` : '';
      toast(`${t('contacts.repairError')}${reason}`, 'error');
    }
  };

  // Unified "join by code", local or cross-instance (mirrored back over WS in
  // up to ~8 s): `joining` holds for the whole await, a ref blocks a re-entry.
  const joinInFlightRef = useRef(false);
  const handleJoin = async () => {
    if (joinInFlightRef.current || !joinCode.trim() || !onJoinByCode) return;
    joinInFlightRef.current = true;
    setJoining(true);
    try {
      await onJoinByCode(joinCode.trim());
      setJoinCode('');
      setShowJoin(false);
    } catch (e) {
      // KT-2369 — a known refusal (the host did not share the room) is worded
      // here, with what to do.
      toast(isLocalizedRefusal(e)
        ? localizedRefusal(e, t, tp, lang)
        : (e as Error)?.message || t('contacts.joinError'), 'error');
    } finally {
      setJoining(false);
      joinInFlightRef.current = false;
    }
  };

  const discussionById = useMemo(() => new Map(discussions.map(discussion => [discussion.id, discussion])), [discussions]);
  const projectNameById = useMemo(() => new Map(projects.map(project => [project.id, project.name])), [projects]);

  // Storage weight: bounded to a screenful, and one element per row until the
  // weights change, so the row memo holds.
  const weightIds = useMemo(() => boundedWeightIds(discussions), [discussions]);
  const { enabled: weightEnabled, weights, stateFor: weightStateFor } = useDiscussionWeights(weightIds);
  const weightBadgeFor = useMemo(() => {
    const badges = new Map<string, ReactNode>();
    return (id: string) => {
      if (!weightEnabled) return undefined;
      let badge = badges.get(id);
      if (!badge) {
        const weight = weights[id];
        badge = <DiscussionWeightBadge {...(weight === undefined ? {} : { weight })} state={weightStateFor(id)} t={t} />;
        badges.set(id, badge);
      }
      return badge;
    };
  }, [weightEnabled, weights, weightStateFor, t]);

  // Durable parent/child lineage: a child renders once, under its parent.
  const executionChildrenByParent = new Map<string, ExecutionDiscussionLink[]>();
  const nestedExecutionChildIds = new Set<string>();
  for (const link of executionLinks) {
    const parent = discussionById.get(link.parent_discussion_id);
    const child = discussionById.get(link.sub_discussion_id);
    // An absent/archived parent leaves the child an ordinary row: lineage
    // damage never makes work disappear.
    if (!parent || !child || parent.archived || child.archived || !matchesFilters(parent)) continue;
    const siblings = executionChildrenByParent.get(parent.id) ?? [];
    if (!siblings.some(candidate => candidate.sub_discussion_id === child.id)) {
      siblings.push(link);
      executionChildrenByParent.set(parent.id, siblings);
      nestedExecutionChildIds.add(child.id);
    }
  }
  const execLinkByChildId = useMemo(
    () => new Map(executionLinks.map(link => [link.sub_discussion_id, link])),
    [executionLinks],
  );

  const copyId = useCallback((value: string) => {
    void Promise.resolve()
      .then(() => navigator.clipboard.writeText(value))
      .then(() => toast(t('disc.idCopied'), 'success'), () => toast(t('disc.idCopyFailed'), 'error'));
  }, [t, toast]);

  // ─── Row model: data only, the shell draws the row ─────────────────────
  const row = useMemo<CollectionRowModel<Discussion>>(() => {
    const agentNameOf = (disc: Discussion) => agentLabels[disc.id] ?? disc.agent;
    const agentModelOf = (disc: Discussion) => agentModels[disc.id] ?? discussionAgentModel(disc);
    // KT-2371 — a room whose native agent is off (the list's `no_agent`) names none.
    const noAgentOf = (disc: Discussion) => (disc as Discussion & { no_agent?: boolean }).no_agent === true;
    const agentTextOf = (disc: Discussion) => (noAgentOf(disc)
      ? t('disc.sidebar.noAgent')
      : agentIdentityText({ name: agentNameOf(disc), model: agentModelOf(disc) }, tUi));
    return {
      getAccessibleLabel: disc => `${disc.title} — ${tp('disc.row.messageCount', unseenBasis(disc))}, ${agentTextOf(disc)}`,
      getTitleHint: disc => t('disc.titleHoverTooltip', disc.title, disc.id),
      getMarkers: disc => {
        const markers: CollectionRowMarker[] = [];
        if (isValidationDisc(disc.title)) markers.push({ id: 'validation', icon: <ShieldCheck size={11} /> });
        if (isBriefingDisc(disc.title)) markers.push({ id: 'briefing', icon: <Zap size={11} /> });
        if (isBootstrapDisc(disc.title)) markers.push({ id: 'bootstrap', icon: <Rocket size={11} /> });
        if (disc.workspace_mode === 'Isolated') markers.push({ id: 'workspace', icon: <GitBranch size={11} />, label: t('disc.workspaceIsolated') });
        if (disc.shared_id) markers.push({ id: 'shared', icon: <Users2 size={11} />, label: t('disc.sidebar.sharedDiscussion') });
        else if ((disc.participants?.length ?? 0) > 1) markers.push({ id: 'multi-agent', icon: <Users size={11} />, label: t('disc.sidebar.multiAgentDiscussion') });
        return markers;
      },
      getBadges: (disc, state) => {
        const unseen = unseenBasis(disc) - (lastSeenMsgCount[disc.id] ?? 0);
        return unseen > 0 && !state.selected
          ? [{ id: 'unread', kind: 'count', text: String(unseen), label: tp('disc.row.unread', unseen), testId: 'disc-unread-badge' }]
          : [];
      },
      getMeta: (disc, state) => {
        const link = state.sectionId?.startsWith(EXEC_CHILDREN_PREFIX) ? execLinkByChildId.get(disc.id) : undefined;
        if (link) return <span className="disc-row-meta-text" data-status={link.status}>{[link.task_reference, link.task_title, link.status].join(' · ')}</span>;
        const contextLabel = state.sectionId && SHORTCUT_SECTIONS.has(state.sectionId)
          ? (disc.project_id ? projectNameById.get(disc.project_id) : t('disc.noProject'))
          : undefined;
        const sourceAgents = sourceBindings.get(disc.id);
        return <DiscussionRowMeta
          disc={disc}
          agentName={agentNameOf(disc)}
          agentModel={agentModelOf(disc)}
          agentText={agentTextOf(disc)}
          noAgent={noAgentOf(disc)}
          {...(contextLabel === undefined ? {} : { contextLabel })}
          {...(sourceAgents === undefined ? {} : { sourceAgents })}
          importedBy={importProvenance.get(disc.id) ?? null}
          t={t}
        />;
      },
      getStatus: disc => {
        if (isRunningDisc(disc)) return { tone: 'info', label: t('disc.row.running'), hint: t('disc.running'), icon: <Loader2 className="spin" />, testId: 'disc-running-status' };
        // KT-595 — a decision this room waits on: nothing moves until it is answered.
        const questions = (disc as Discussion & { pending_question_count?: number }).pending_question_count ?? 0;
        if (questions > 0) return { tone: 'warning', label: t('disc.question.pendingTitle'), hint: tp('disc.question.bannerPending', questions), icon: <AlertOctagon />, testId: 'disc-question-badge' };
        // Queued: the job waits for an agent slot. Silent, it reads as a dead room.
        if (isQueuedDisc(disc)) return { tone: 'neutral', label: t('disc.row.queued'), hint: t('disc.queued'), icon: <Hourglass />, testId: 'disc-queued-status' };
        return null;
      },
      getAccessory: disc => weightBadgeFor(disc.id),
      rowActions: disc => {
        const actions: MenuItem[] = [];
        if (isRunningDisc(disc) && onStopDiscussion && !disc.archived) {
          actions.push({ id: 'stop', label: t('disc.stopAgent'), icon: <Square fill="currentColor" />, onSelect: () => onStopDiscussion(disc.id) });
        }
        actions.push({ id: 'copy-id', label: t('disc.copyId'), icon: <Copy />, onSelect: () => copyId(disc.id) });
        if (onExport) actions.push({ id: 'export', label: t('disc.portability.export'), icon: <Download />, onSelect: () => onExport(disc.id) });
        actions.push(disc.archived
          ? { id: 'unarchive', label: t('disc.unarchive'), icon: <Archive />, onSelect: () => onUnarchive(disc.id) }
          : { id: 'archive', label: t('disc.archive'), icon: <Archive />, onSelect: () => onArchive(disc.id) });
        return actions;
      },
      destructiveRowAction: disc => ({ id: 'delete', label: t('disc.delete'), icon: <Trash2 />, onSelect: () => onDelete(disc.id) }),
      swipe: {
        // KT-1875 — archiving is reversible: the info tone, never the delete red.
        right: {
          tone: 'info',
          label: disc => (disc.archived ? t('disc.unarchive') : t('disc.archive')),
          onSwipe: disc => (disc.archived ? onUnarchive(disc.id) : onArchive(disc.id)),
        },
        left: { tone: 'danger', label: () => t('disc.delete'), onSwipe: disc => onDelete(disc.id) },
      },
    };
  }, [
    agentLabels, agentModels, copyId, execLinkByChildId, importProvenance, isQueuedDisc, isRunningDisc,
    lastSeenMsgCount, onArchive, onDelete, onExport, onStopDiscussion, onUnarchive, projectNameById,
    sourceBindings, t, tUi, tp, weightBadgeFor,
  ]);

  const getId = useCallback((disc: Discussion) => disc.id, []);
  const getLabel = useCallback((disc: Discussion) => disc.title, []);
  const getItemPath = useCallback((disc: Discussion) => discussionPath(disc.id), []);
  const isFavorite = useCallback((disc: Discussion) => !!disc.pinned, []);
  const toggleFavorite = useCallback((disc: Discussion) => onTogglePin(disc.id, !disc.pinned), [onTogglePin]);
  // The page counts the message as seen from the non-System basis.
  const selectDiscussion = useCallback((id: string) => {
    const disc = discussionById.get(id);
    onSelect(id, disc ? unseenBasis(disc) : 0);
  }, [discussionById, onSelect]);
  // The shell draws the collapse control after its "…" menu, like every list bar.
  const closeSidebar = useCallback((open: boolean) => {
    if (open) return;
    if (isMobile) onClose();
    else onCollapse?.();
  }, [isMobile, onClose, onCollapse]);

  // ─── Sections ─────────────────────────────────────────────────────────
  const containsSelection = (disc: Discussion) => disc.id === activeId
    || !!executionChildrenByParent.get(disc.id)?.some(link => link.sub_discussion_id === activeId);
  // A new selection, deep link or live run can reveal a group. Its chevron
  // still works while that same target remains selected.
  const executionFold = (id: string, reveal?: string) => {
    const fold = executionFolds.get(id);
    const collapsed = !searching && (fold && fold.reveal === reveal ? fold.collapsed : !reveal);
    return {
      collapsed,
      onToggle: () => setExecutionFolds(prev => new Map(prev).set(id, { ...(reveal === undefined ? {} : { reveal }), collapsed: !collapsed })),
    };
  };
  const visibleChildren = (disc: Discussion) => (executionChildrenByParent.get(disc.id) ?? [])
    .map(link => discussionById.get(link.sub_discussion_id))
    .filter((child): child is Discussion => !!child && matchesFilters(child));
  const live = (disc: Discussion) => isRunningDisc(disc) || isQueuedDisc(disc);
  const revealTarget = (rows: Discussion[]) => rows.find(containsSelection)?.id
    ?? rows.find(disc => live(disc) || visibleChildren(disc).some(live))?.id;
  const branchCounts = (rows: Discussion[]) => {
    const delegated = rows.reduce((total, row) => total + visibleChildren(row).length, 0);
    const breakdown = delegated > 0
      ? `${tp('disc.batchCampaignStats.n1', rows.length)} · ${t('orch.sidebar.executions')} (${delegated})`
      : undefined;
    return { count: rows.length + delegated, ...(breakdown ? { countLabel: breakdown, hint: breakdown } : {}) };
  };
  const execChildrenSection = (disc: Discussion): CollectionSection<Discussion> | null => {
    const children = visibleChildren(disc);
    if (children.length === 0) return null;
    const id = `${EXEC_CHILDREN_PREFIX}${disc.id}`;
    const finished = children.length > 1 && children.every(child => {
      const status = execLinkByChildId.get(child.id)?.status;
      return (status === 'Done' || status === 'Cancelled') && !isRunningDisc(child) && !isQueuedDisc(child);
    });
    return {
      id,
      ...(finished ? executionFold(id, children.find(containsSelection)?.id) : {}),
      label: t('orch.sidebar.executions'),
      icon: <ListChecks size={12} />,
      collapsible: children.length > 1,
      items: children,
    };
  };
  const withExecChildren = (rows: Discussion[]) => {
    const map = new Map<string, CollectionSection<Discussion>>();
    for (const disc of rows) {
      const section = execChildrenSection(disc);
      if (section) map.set(disc.id, section);
    }
    return map;
  };

  const batchSections = (projDiscs: Discussion[]): CollectionSection<Discussion>[] => {
    const batchMap = new Map<string, Discussion[]>();
    for (const d of projDiscs) {
      if (!d.workflow_run_id) continue;
      const arr = batchMap.get(d.workflow_run_id) ?? [];
      arr.push(d);
      batchMap.set(d.workflow_run_id, arr);
    }
    const batchGroups = Array.from(batchMap.entries())
      .map(([runId, discs]) => {
        const anySending = discs.some(isRunningDisc);
        // "Done" = not running, not queued, and answered (2+ messages). A
        // throttled child of a retry already has 2 messages: queued excludes it.
        const done = discs.filter(d => !isRunningDisc(d) && !isQueuedDisc(d) && d.message_count >= 2).length;
        const running = discs.filter(d => !!sendingMap[d.id]).length;
        const queued = discs.filter(isQueuedDisc).length;
        return { runId, discs, reveal: revealTarget(discs), anySending, total: discs.length, done, running, queued };
      })
      .sort((a, b) => {
        const rank = (g: { anySending: boolean; queued: number }) => (g.anySending ? 0 : g.queued > 0 ? 1 : 2);
        return rank(a) - rank(b) || b.discs[0].updated_at.localeCompare(a.discs[0].updated_at);
      });
    // Runs of one Quick Prompt share one campaign heading; a run without a
    // summary stays alone (merging on a fallback title mixes unrelated runs).
    const campaignMap = new Map<string, { key: string; label: string; icon: string; runs: typeof batchGroups }>();
    for (const batch of batchGroups) {
      const summary = batchMetaById.get(batch.runId);
      const qpId = summary?.quick_prompt_id;
      const key = qpId ? `qp-batches::${qpId}` : `batch-only::${batch.runId}`;
      const existing = campaignMap.get(key);
      if (existing) existing.runs.push(batch);
      else campaignMap.set(key, {
        key,
        label: summary?.quick_prompt_name ?? batch.discs[0].title.split('—')[0].trim(),
        icon: summary?.quick_prompt_icon || '📦',
        runs: [batch],
      });
    }
    const campaigns = Array.from(campaignMap.values()).sort((a, b) => {
      const rank = (campaign: typeof a) => campaign.runs.some(run => run.anySending)
        ? 0
        : campaign.runs.some(run => run.queued > 0) ? 1 : 2;
      return rank(a) - rank(b)
        || b.runs[0].discs[0].updated_at.localeCompare(a.runs[0].discs[0].updated_at);
    });
    return campaigns.map(campaign => {
      const campaignTotal = campaign.runs.reduce((sum, run) => sum + run.total, 0);
      const runSections = campaign.runs.map((bg): CollectionSection<Discussion> => {
        // A run opens on request, or by itself while live or holding the
        // active discussion (else "only one agent ran" is what the user sees).
        const isLive = bg.anySending || bg.queued > 0;
        const summary = batchMetaById.get(bg.runId);
        const batchStartIso = bg.discs.map(d => d.created_at).sort()[0] ?? bg.discs[0].created_at;
        const batchWhenAbs = (() => {
          try { return new Date(batchStartIso).toLocaleString(lang); } catch { return batchStartIso; }
        })();
        const terminalStatus = summary?.status;
        const summaryCompleted = summary?.batch_completed ?? bg.done;
        const summaryTotal = summary?.batch_total ?? bg.total;
        const explicitFailures = Math.max(0, (summary?.batch_failed ?? 0) - (summary?.batch_no_response ?? 0));
        const terminalBreakdown = [
          explicitFailures > 0 ? `${explicitFailures}✕` : null,
          (summary?.batch_no_response ?? 0) > 0 ? `${summary?.batch_no_response}∅` : null,
        ].filter(Boolean).join(' · ');
        // While live, "running" and "queued" are told apart ("⏳ 3/23 · 5 ▶ · 15 ⏸").
        // KT-2270 — a run not over yet stays "running"; one stopped before its end
        // (by a person, a guard or a restart) is neither a success nor a failure.
        const notOver = isLive || (terminalStatus !== undefined && RUN_NOT_OVER.has(terminalStatus));
        const succeeded = terminalStatus === 'Success';
        const stoppedAs = notOver ? null
          : terminalStatus === 'Cancelled' ? t('disc.batchStopped')
            : terminalStatus === 'StoppedByGuard' ? t('disc.batchGuardStopped')
              : terminalStatus === 'Interrupted' ? t('disc.batchInterrupted') : null;
        const statusPill = notOver
          ? `⏳ ${bg.done}/${bg.total}` + (bg.running > 0 ? ` · ${bg.running}\u202f▶` : '') + (bg.queued > 0 ? ` · ${bg.queued}\u202f⏸` : '')
          : stoppedAs
            ? `■ ${summaryCompleted}/${summaryTotal} · ${stoppedAs}`
            : terminalStatus === 'Partial'
              ? `⚠ ${summaryCompleted}/${summaryTotal}` + (terminalBreakdown ? ` · ${terminalBreakdown}` : '')
              : terminalStatus === 'Failed'
                ? `✕ 0/${summaryTotal}` + (terminalBreakdown ? ` · ${terminalBreakdown}` : '')
                : succeeded && bg.done === bg.total ? `✓ ${bg.total}/${bg.total}` : `${bg.done}/${bg.total}`;
        // A guard's stop is amber, as in a run's detail; a person's or a restart's is grey,
        // and so is a status not known yet (no summary, or one this page does not word).
        const metaTone = notOver ? 'info'
          : terminalStatus === 'StoppedByGuard' ? 'warning'
            : stoppedAs ? 'neutral'
              : terminalStatus === 'Partial' ? 'warning' : terminalStatus === 'Failed' ? 'danger'
                : succeeded ? 'success' : 'neutral';
        const parentLabel = formatBatchParent(summary, t);
        const parentWorkflowId = summary?.parent_workflow_id ?? null;
        const discIds = bg.discs.map(d => d.id);
        // KT-2209 — running, a child's work still live (a command after its
        // agent's turn ended), or refused a delete for that until the next refresh.
        const working = isLive || summary?.live_work === true || liveBatchRunIds.has(bg.runId);
        const actions: MenuItem[] = [];
        if (parentLabel && parentWorkflowId && onNavigateWorkflow) {
          actions.push({ id: 'workflow', label: parentLabel, icon: <ArrowUpRight />, newTabPath: workflowPath(parentWorkflowId), onSelect: () => onNavigateWorkflow(parentWorkflowId) });
        }
        if (onReviewBatch) actions.push({ id: 'review', label: t('disc.batchReviewAction'), icon: <ListChecks />, onSelect: () => onReviewBatch(bg.runId, campaign.label, discIds) });
        if (onCompareBatch) actions.push({ id: 'compare', label: t('disc.compare.action'), icon: <Columns3 />, onSelect: () => onCompareBatch(bg.runId, campaign.label, discIds) });
        const qpId = summary?.quick_prompt_id;
        // KT-2271 — a batch still at work is stopped first, never doubled.
        if (onRetryBatch && qpId && !working && !notOver) {
          actions.push({
            id: 'retry', label: t('disc.batchRetryAction'), icon: <RotateCcw />,
            onSelect: () => {
              void askConfirm({
                title: t('disc.batchRetryTitle'),
                message: tp('disc.batchRetryConfirm', bg.total, campaign.label),
                confirmLabel: t('disc.batchRetryConfirmLabel'),
                tone: 'primary',
              }).then(ok => { if (ok) onRetryBatch(bg.runId, qpId, discIds); });
            },
          });
        }
        // A finished batch has nothing to stop.
        if (onStopBatch && working) {
          actions.push({
            // KT-2270 — the filled square the composer's Stop uses: an empty one reads as a checkbox.
            id: 'stop', label: t('disc.batchStopAction'), icon: <Square fill="currentColor" />,
            onSelect: () => {
              void askConfirm({
                title: t('disc.batchStopConfirmTitle', campaign.label),
                message: t('disc.batchStopConfirm'),
                confirmLabel: t('disc.batchStopAction'),
                cancelLabel: t('common.cancel'),
                tone: 'danger',
              }).then(ok => { if (ok) onStopBatch(bg.runId); });
            },
          });
        }
        actions.push({ id: 'copy-run-id', label: t('disc.batchCopyRunId', bg.runId), icon: <Copy />, onSelect: () => copyId(bg.runId) });
        return {
          id: `batch::${bg.runId}`,
          // The short run id tells apart two runs started the same minute.
          label: `${formatRelativeTime(batchStartIso, lang) || t('disc.batchRun')} · ${t('disc.batchRunId', bg.runId.replaceAll('-', '').slice(0, 8))}`,
          icon: <Clock3 size={12} />,
          hint: batchWhenAbs,
          count: '',  // the progress in `meta` already counts the run
          meta: statusPill,
          metaTone,
          ...(bg.reveal ? executionFold(`batch::${bg.runId}`, bg.reveal) : {
            collapsed: !searching && !openBatchRuns.has(bg.runId),
            onToggle: () => onToggleBatchRun(bg.runId),
          }),
          items: [...bg.discs].sort(byLiveThenRecent),
          rowSections: withExecChildren(bg.discs),
          actionsLabel: t('disc.batchMoreActions'),
          actions,
          ...(onDeleteBatch ? {
            destructiveAction: {
              id: 'delete', label: t('disc.batchDeleteAction'), icon: <Trash2 />,
              onSelect: () => {
                void askConfirm({
                  title: tp('disc.batchDeleteTitle', bg.total),
                  message: t('disc.batchDeleteConfirm', bg.total, campaign.label),
                  confirmLabel: t('disc.batchDeleteConfirmLabel'),
                }).then(ok => { if (ok) onDeleteBatch(bg.runId, bg.total); });
              },
            },
          } : {}),
        };
      });
      const reveal = campaign.runs.find(run => run.reveal)?.reveal
        ?? campaign.runs.find(run => openBatchRuns.has(run.runId))?.runId;
      return {
        id: campaign.key,
        label: campaign.label,
        icon: campaign.icon,
        hint: campaign.label,
        count: campaignTotal,
        countLabel: t('disc.batchCampaignStats', tp('disc.batchCampaignStats.n0', campaign.runs.length), tp('disc.batchCampaignStats.n1', campaignTotal)),
        ...(reveal ? executionFold(campaign.key, reveal) : {
          collapsed: !searching && collapsedGroups.has(campaign.key),
          onToggle: () => onToggleGroup(campaign.key),
        }),
        sections: runSections,
      };
    });
  };

  const projectSection = (proj: Project, projDiscs: Discussion[]): CollectionSection<Discussion> => {
    const filtered = projDiscs.filter(matchesFilters).filter(disc => !nestedExecutionChildIds.has(disc.id));
    const loose = filtered.filter(d => !d.workflow_run_id);
    // Live first BEFORE the cap: a running disc is never behind "show more".
    const treeLiveRank = (disc: Discussion) => {
      const children = visibleChildren(disc);
      if (disc.id === activeId || children.some(child => child.id === activeId)) return -1;
      if (children.some(isRunningDisc)) return 0;
      if (children.some(isQueuedDisc)) return 1;
      return isRunningDisc(disc) ? 0 : isQueuedDisc(disc) ? 1 : 2;
    };
    const orderedLoose = [...loose].sort((a, b) => treeLiveRank(a) - treeLiveRank(b) || b.updated_at.localeCompare(a.updated_at));
    const containsActive = projDiscs.some(containsSelection);
    const conversations = {
      items: orderedLoose,
      limit: PROJECT_LOOSE_LIMIT,
      rowSections: withExecChildren(orderedLoose),
    };
    const runs = filtered.filter(disc => !!disc.workflow_run_id);
    const mixed = runs.length > 0 && orderedLoose.length > 0;
    // A project containing only runs already opens straight onto its campaigns.
    // In a mixed project each branch owns its rows, including the reveal button.
    const chatId = `conversations::${proj.id}`;
    const runId = `executions::${proj.id}`;
    const reveal = revealTarget(runs)
      ?? runs.find(disc => disc.workflow_run_id && openBatchRuns.has(disc.workflow_run_id))?.id;
    const sections: CollectionSection<Discussion>[] = mixed ? [
      {
        id: chatId,
        label: t('nav.discussions'),
        icon: <MessageSquare size={12} />,
        ...branchCounts(orderedLoose),
        collapsed: !searching && collapsedGroups.has(chatId),
        ...conversations,
      },
      {
        id: runId,
        label: t('disc.projectExecutions'),
        icon: <Zap size={12} />,
        ...branchCounts(runs),
        ...executionFold(runId, reveal),
        sections: batchSections(runs),
      },
    ] : batchSections(runs);
    const unseen = unseenByGroup.get(proj.id) ?? 0;
    return {
      id: proj.id,
      label: proj.name,
      icon: <Folder size={12} />,
      count: projDiscs.length,
      badge: unseen,
      badgeLabel: tp('disc.row.unread', unseen),
      // The folder holding the open discussion stays open.
      collapsed: !searching && collapsedGroups.has(proj.id) && !containsActive,
      onToggle: () => onToggleGroup(proj.id),
      sections,
      ...(!mixed && conversations),
    };
  };

  const treeSections = (candidates: Discussion[]): CollectionSection<Discussion>[] => {
    const byProject = new Map<string | null, Discussion[]>();
    for (const disc of candidates) {
      const key = disc.project_id ?? null;
      const list = byProject.get(key);
      if (list) list.push(disc);
      else byProject.set(key, [disc]);
    }
    const out: CollectionSection<Discussion>[] = [];
    const noProject = byProject.get(null) ?? [];
    if (noProject.length > 0) {
      const rows = noProject.filter(disc => !nestedExecutionChildIds.has(disc.id)).sort(byLiveThenRecent);
      const unseen = unseenByGroup.get(GLOBAL_GROUP) ?? 0;
      out.push({
        id: GLOBAL_GROUP,
        label: t('disc.noProject'),
        icon: <MessageSquare size={12} />,
        count: noProject.length,
        badge: unseen,
        badgeLabel: tp('disc.row.unread', unseen),
        items: rows,
        rowSections: withExecChildren(rows),
      });
    }
    const local = t('disc.local');
    const orgs = new Map<string, Project[]>();
    for (const project of projects) {
      if (isHiddenPath(project.path) || (byProject.get(project.id) ?? []).length === 0) continue;
      const org = getProjectGroup(project, local, local);
      const list = orgs.get(org);
      if (list) list.push(project);
      else orgs.set(org, [project]);
    }
    const orgEntries = [...orgs.entries()].sort(([a], [b]) => (a === local ? 1 : b === local ? -1 : a.localeCompare(b)));
    for (const [org, orgProjects] of orgEntries) {
      const projectSections = orgProjects.map(project => projectSection(project, byProject.get(project.id) ?? []));
      // One organisation needs no heading of its own.
      if (orgEntries.length === 1) {
        out.push(...projectSections);
        continue;
      }
      const unseen = unseenByGroup.get(`org::${org}`) ?? 0;
      out.push({
        id: `org::${org}`,
        label: org,
        count: orgProjects.reduce((sum, project) => sum + (byProject.get(project.id)?.length ?? 0), 0),
        badge: unseen,
        badgeLabel: tp('disc.row.unread', unseen),
        sections: projectSections,
      });
    }
    return out;
  };

  const contactsSection = (): CollectionSection<Discussion> => {
    const onlineCount = contacts.filter(contact => contactsOnline[contact.id]).length;
    const tools: CollectionSectionTool[] = [];
    if (onJoinByCode) tools.push({ id: 'join', label: t('contacts.joinByCode'), icon: <LogIn />, expanded: showJoin, onSelect: () => { setShowJoin(p => !p); setShowAddContact(false); } });
    tools.push({ id: 'add', label: t('contacts.add'), icon: <Plus />, expanded: showAddContact, onSelect: () => { setShowAddContact(p => !p); setShowJoin(false); } });
    return {
      id: CONTACTS_GROUP,
      label: t('contacts.title'),
      icon: <Users2 size={12} />,
      // A form being filled keeps the section open.
      collapsed: collapsedGroups.has(CONTACTS_GROUP) && !showJoin && !showAddContact,
      onToggle: () => onToggleGroup(CONTACTS_GROUP),
      ...(contacts.length > 0 ? {
        count: `${onlineCount}/${contacts.length}`,
        status: { tone: wsConnected ? 'success' : 'danger', label: wsConnected ? t('contacts.wsConnected') : t('contacts.wsDisconnected') },
      } : {}),
      tools,
      body: contactsBody,
    };
  };

  const sections = ({ selectionMode }: CollectionSectionsContext<Discussion>): CollectionSection<Discussion>[] => {
    const active = discussions.filter(disc => !disc.archived);
    const smartCandidates = active.filter(disc => !nestedExecutionChildIds.has(disc.id) && !assistantIds.has(disc.id) && matchesFilters(disc));
    // Execution children render under their parent but count in the tree.
    const canonicalCandidates = active.filter(disc => !assistantIds.has(disc.id) && (nestedExecutionChildIds.has(disc.id) || matchesFilters(disc)));
    const assistantDiscussions = active
      .filter(disc => assistantIds.has(disc.id) && matchesFilters(disc))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at));
    // Shortcuts earn their duplication on a large workspace only, and
    // selection stays on the tree so one discussion maps to one checkbox.
    const smart = !selectionMode && active.length >= SMART_SECTIONS_MIN_ITEMS;
    const followUp = (smart ? smartCandidates : [])
      .filter(disc => {
        // A favourite stays in Favoris whatever its state.
        if (disc.pinned) return false;
        if (isRunningDisc(disc) || isQueuedDisc(disc)) return true;
        if (disc.id === activeId) return false;
        return unseenBasis(disc) > (lastSeenMsgCount[disc.id] ?? 0);
      })
      .sort(byLiveThenRecent);
    const followUpIds = new Set(followUp.map(disc => disc.id));
    // Favoris keeps pinned execution children: pinning one asks for a direct route.
    const favorites = selectionMode ? [] : active.filter(disc => disc.pinned && matchesFilters(disc)).sort(byLiveThenRecent);
    const favoriteIds = new Set(favorites.map(disc => disc.id));
    const recent = (smart ? smartCandidates : [])
      .filter(disc => !followUpIds.has(disc.id) && !favoriteIds.has(disc.id))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at))
      .slice(0, 10);
    const canonicalUnseen = canonicalCandidates.reduce((sum, disc) => (
      disc.id === activeId ? sum : sum + Math.max(0, unseenBasis(disc) - (lastSeenMsgCount[disc.id] ?? 0))
    ), 0);
    const archives = archivedDiscussions.filter(matchesFilters).sort((a, b) => b.updated_at.localeCompare(a.updated_at));

    const out: CollectionSection<Discussion>[] = [];
    if (followUp.length > 0) out.push({ id: '__follow_up__', label: t('disc.followUp'), icon: <CircleDot size={12} />, items: followUp, limit: SMART_SECTION_LIMIT });
    if (recent.length > 0) out.push({ id: '__recent__', label: t('disc.recent'), icon: <Clock3 size={12} />, items: recent, limit: SMART_SECTION_LIMIT });
    out.push(contactsSection());
    if (favorites.length > 0) out.push({ id: '__favorites__', label: t('disc.favorites'), icon: <Star size={12} />, items: favorites, limit: SMART_SECTION_LIMIT });
    if (assistantDiscussions.length > 0) out.push({ id: '__assistants__', label: t('disc.assistants'), icon: <Bot size={12} />, hint: t('disc.assistantsHint'), items: assistantDiscussions, limit: SMART_SECTION_LIMIT });
    // The canonical tree: the shortcuts above never replace it.
    if (canonicalCandidates.length > 0) out.push({
      id: PROJECTS_GROUP,
      label: t('projects.title'),
      icon: <Folder size={12} />,
      count: canonicalCandidates.length,
      badge: canonicalUnseen,
      badgeLabel: tp('disc.row.unread', canonicalUnseen),
      sections: treeSections(canonicalCandidates),
    });
    if (archivedDiscussions.length > 0) out.push({
      id: '__archives__',
      label: t('disc.archived'),
      icon: <Archive size={12} />,
      count: archivedDiscussions.length,
      collapsed: !searching && !showArchives,
      onToggle: () => setShowArchives(open => !open),
      items: archives,
      limit: ARCHIVE_PAGE,
      limitStep: ARCHIVE_PAGE,
    });
    return out;
  };

  // Contact rows and the join/add forms: not discussions, so a section body.
  const contactsBody = <>
    {showJoin && (
      <div className="disc-contact-add-form">
        <input
          type="text"
          className="disc-contact-add-input"
          value={joinCode}
          onChange={e => setJoinCode(e.target.value)}
          placeholder={t('contacts.joinPlaceholder')}
          aria-label={t('contacts.joinPlaceholder')}
          disabled={joining}
          onKeyDown={e => {
            if (e.key === 'Enter' && joinCode.trim()) handleJoin();
          }}
        />
        <button className="disc-contact-add-submit" onClick={handleJoin} disabled={joining || !joinCode.trim()}>
          {joining
            ? <span className="disc-join-resolving"><Loader2 size={11} className="disc-join-spin" /> {t('contacts.joinResolving')}</span>
            : t('contacts.joinByCode')}
        </button>
      </div>
    )}
    {showAddContact && (
      <div className="disc-contact-add-form">
        <input
          type="text"
          className="disc-contact-add-input"
          value={addContactCode}
          onChange={e => setAddContactCode(e.target.value)}
          placeholder={t('contacts.addPlaceholder')}
          aria-label={t('contacts.addPlaceholder')}
          onKeyDown={e => {
            if (e.key === 'Enter' && addContactCode.trim()) handleContactAdd();
          }}
        />
        <button
          className="disc-contact-add-submit"
          onClick={handleContactAdd}
          disabled={addingContact || !addContactCode.trim()}
          aria-busy={addingContact}
          data-testid="contact-add-submit"
        >
          {addingContact
            ? <span className="disc-join-resolving"><Loader2 size={11} className="disc-join-spin" /> {t('contacts.adding')}</span>
            : t('contacts.add')}
        </button>
      </div>
    )}
    <P2pOffNotice contactCount={contacts.length} t={t} />
    {/* The identity is its own button: the delete button must not sit inside
        an interactive ancestor (axe `nested-interactive`). */}
    {contacts.map(c => {
      const identity = (
        <>
          {/* KT-2369 — only an accepted contact with a live, authenticated link is green. */}
          <span className="disc-contact-dot" data-online={c.status === 'accepted' && (contactsOnline[c.id] ?? false)} />
          <GravatarAvatar
            email={c.avatar_email}
            size={20}
            className="disc-contact-avatar"
            fallback={<span className="disc-contact-initials">{c.pseudo.slice(0, 2).toUpperCase()}</span>}
          />
          <span className="disc-contact-name">{c.pseudo}</span>
          {c.status === 'pending' && !contactsOnline[c.id] && (
            <span className="disc-contact-pending" title={tUi('contacts.unreachableHint')}>{t('contacts.pending')}</span>
          )}
          {c.status === 'needs_repair' && (
            <span className="disc-contact-pending" title={t('contacts.needsRepairHint')}>{t('contacts.needsRepair')}</span>
          )}
          {c.status === 'requested' && (
            <span className="disc-contact-pending" title={t('contacts.requestedHint')}>{t('contacts.requested')}</span>
          )}
          {c.status === 'accepted' && !contactsOnline[c.id] && (
            <span className="disc-contact-offline">{tUi('contacts.offline')}</span>
          )}
          {/* KT-2369 — a plain kronn: link beyond this machine: never dialled,
              or dialled on the owner's opt-in, readable and forgeable. */}
          {c.transport === 'plain_allowed' && (
            <span
              className="disc-contact-pending disc-contact-insecure"
              data-testid={`contact-insecure-${c.id}`}
              title={t('contacts.transport.plainAllowedHint')}
            >
              {t('contacts.transport.plainAllowed')}
            </span>
          )}
          {c.transport === 'plain_refused' && (
            <span
              className="disc-contact-pending"
              data-testid={`contact-plain-refused-${c.id}`}
              title={t('contacts.transport.plainRefusedHint')}
            >
              {t('contacts.transport.plainRefused')}
            </span>
          )}
        </>
      );
      return (
        <Fragment key={c.id}>
          <div className="disc-contact-row">
            {onStartChat ? (
              <button
                type="button"
                className="disc-contact-open"
                title={t('contacts.startChat', c.pseudo)}
                onClick={() => onStartChat(c)}
              >
                {identity}
              </button>
            ) : (
              <span className="disc-contact-open">{identity}</span>
            )}
            {/* KT-2370 — any contact but a refused one can be re-paired: the other
                side may have lost the pairing while this one still lists it. */}
            {c.status !== 'refused' && onContactRepair && (
              <button
                type="button"
                onClick={() => handleContactRepair(c.id)}
                className="disc-contact-del-btn"
                title={t('contacts.repair')}
                aria-label={t('contacts.repair')}
                data-testid={`contact-repair-${c.id}`}
              >
                <RefreshCw size={10} />
              </button>
            )}
            <button
              onClick={() => onContactDelete(c.id)}
              className="disc-contact-del-btn"
              aria-label={t('contacts.delete')}
              title={t('contacts.delete')}
            >
              <X size={10} />
            </button>
          </div>
          {repairCodes[c.id] && (
            <div className="disc-contact-row" data-testid={`contact-repair-code-${c.id}`}>
              <code className="set-invite-code">{repairCodes[c.id]}</code>
              <button
                type="button"
                className="disc-contact-del-btn"
                title={t('disc.copy')}
                aria-label={t('disc.copy')}
                onClick={() => {
                  navigator.clipboard.writeText(repairCodes[c.id]);
                  toast(t('disc.copied'), 'success');
                }}
              >
                <Copy size={10} />
              </button>
            </div>
          )}
          {repairCodes[c.id] && (
            <div className="disc-contact-hint">{t('contacts.repairHint')}</div>
          )}
          {c.status === 'needs_repair' && !repairCodes[c.id] && (
            <div className="disc-contact-hint" data-testid={`contact-repair-hint-${c.id}`}>{t('contacts.needsRepairHint')}</div>
          )}
          {c.transport === 'plain_allowed' && (
            <div className="disc-contact-hint disc-contact-insecure-hint">{t('contacts.transport.plainAllowedHint')}</div>
          )}
          {c.transport === 'plain_refused' && (
            <div className="disc-contact-hint">{t('contacts.transport.plainRefusedHint')}</div>
          )}
          {(() => {
            const offer = formerRooms.find(entry => entry.contact_id === c.id);
            return offer && offer.rooms.length > 0 && onGiveBack ? (
              <div className="disc-contact-hint">
                <button
                  type="button"
                  className="disc-contact-giveback"
                  data-testid={`contact-giveback-${c.id}`}
                  onClick={() => onGiveBack(c)}
                >
                  <Users2 size={10} aria-hidden="true" />
                  {tp('contacts.giveBackOffer', offer.rooms.length, c.pseudo)}
                </button>
              </div>
            ) : null;
          })()}
        </Fragment>
      );
    })}
  </>;

  // By id, not by ref: the menu entry is built during render.
  const openImportPicker = () => document.getElementById(importInputId)?.click();
  const menuActions: CollectionMenuAction[] = [];
  if (onImportDiscussion) menuActions.push({
    id: 'import',
    label: t('disc.portability.import'),
    icon: importing ? <Loader2 size={14} className="spin" /> : <Upload size={14} />,
    disabled: importing,
    onSelect: openImportPicker,
  });
  if (onMarkAllRead && totalUnseenAll > 0) menuActions.push({
    id: 'mark-all-read',
    label: t('disc.markAllRead'),
    icon: <CheckCheck size={14} />,
    hint: tp('disc.markAllReadTooltip', totalUnseenAll),
    count: totalUnseenAll,
    onSelect: onMarkAllRead,
  });

  return (
    <>
      {onImportDiscussion && (
        <input
          id={importInputId}
          type="file"
          accept=".json,.kronn-discussion.json,application/json"
          className="disc-sidebar-visually-hidden"
          tabIndex={-1}
          aria-hidden="true"
          onChange={async event => {
            const file = event.target.files?.[0];
            event.target.value = '';
            if (!file || importInFlightRef.current) return;
            importInFlightRef.current = true;
            setImporting(true);
            try {
              await onImportDiscussion(file);
            } catch (error) {
              toast(t('disc.portability.importError', refusalWithFallback(error, t, String(error))), 'error');
            } finally {
              importInFlightRef.current = false;
              setImporting(false);
            }
          }}
        />
      )}
      <CollectionShell<Discussion>
        ariaLabel={t('nav.discussions')}
        items={discussions}
        getId={getId}
        getLabel={getLabel}
        getItemPath={getItemPath}
        isFavorite={isFavorite}
        onToggleFavorite={toggleFavorite}
        // The source filter only exists once a discussion is bound to a CLI.
        filters={sourceAgentsAvailable.length > 0 || sourceFilter ? [{
          id: 'source',
          label: t('disc.source.filterLabel'),
          anyLabel: t('disc.source.filterAll'),
          options: sourceAgentsAvailable.map(agent => ({ value: agent, label: agent })),
          matches: (disc, agent) => (sourceBindings.get(disc.id) ?? []).some(b => b.source_agent === agent),
        }] : undefined}
        persistence={{
          query: discSearchFilter,
          onQueryChange: changeSearch,
          favoritesOnly,
          onFavoritesOnlyChange: discView.setFavoritesOnly,
          filterValues: discView.view.filters,
          onFilterValueChange: discView.setFilter,
          collapsedSections: collapsedGroups,
          onToggleSection: onToggleGroup,
        }}
        selectedId={activeId}
        onSelect={selectDiscussion}
        selectedIds={selectedIds}
        onSelectedIdsChange={setSelectedIds}
        sidebarOnly
        foldsBesideWidePanel={false}
        sidebarClassName="disc-sidebar"
        isMobile={isMobile}
        globalSearchShortcut
        searchHint={onOpenGlobalSearchResult ? t('disc.globalSearch.hint') : undefined}
        onSearchSubmit={onOpenGlobalSearchResult ? () => { if (searching) setMessageQuery(discSearchFilter.trim()); } : undefined}
        title={t('nav.discussions')}
        titleCount={discussions.length}
        createAction={{ label: t('disc.newTitle'), onSelect: onNewDiscussion, tourId: 'new-disc-btn' }}
        empty={{
          firstUse: { title: t('disc.empty.title'), description: t('disc.empty.description') },
          // The messages found are listed above: only the names have no match.
          noResult: { title: t(messageQuery ? 'disc.noResultByName' : 'disc.noResult') },
        }}
        loadState={loadState}
        onRetryLoad={onRetryLoad}
        menuActions={menuActions}
        searchResults={messageQuery && onOpenGlobalSearchResult ? (
          <GlobalSearchPanel
            projects={projects}
            authors={globalSearchAuthors}
            query={messageQuery}
            onOpenResult={onOpenGlobalSearchResult}
            onClose={() => setMessageQuery(null)}
            t={t}
            lang={lang}
          />
        ) : undefined}
        onSidebarOpenChange={isMobile || onCollapse ? closeSidebar : undefined}
        row={row}
        sections={sections}
        actions={[
          {
            id: 'mosaic',
            label: t('disc.mosaic.open'),
            icon: <LayoutGrid size={14} />,
            disabled: items => items.length < 2 || items.length > MAX_MOSAIC_DISCUSSIONS,
            disabledTitle: () => t('disc.mosaic.selection', MAX_MOSAIC_DISCUSSIONS),
            href: items => discussionMosaicUrl(items.map(disc => disc.id)),
          },
          {
            id: 'compare',
            label: t('disc.bulk.compare'),
            icon: <Columns3 size={14} />,
            disabled: items => items.length < 2 || !onCompareSelected,
            disabledTitle: items => items.length < 2 ? t('disc.compare.selectAtLeastTwo') : t('disc.bulk.compare'),
            onSelect: async items => {
              try {
                await onCompareSelected?.(items.map(disc => disc.id));
              } catch (error) {
                toast(isLocalizedRefusal(error) ? localizedRefusal(error, t) : t('disc.compare.selectionError'), 'error');
                throw new Error('compare failed', { cause: error });
              }
            },
          },
          {
            id: 'archive',
            label: t('disc.bulk.archive'),
            icon: <Archive size={14} />,
            disabled: items => items.length === 0 || !onBulkArchive,
            confirm: items => ({
              title: tp('disc.bulk.archiveTitle', items.length),
              confirmLabel: tp('disc.bulk.archiveAction', items.length),
            }),
            onSelect: async items => {
              try {
                await onBulkArchive?.(items.map(disc => disc.id));
              } catch {
                toast(t('disc.bulk.error'), 'error');
                throw new Error('archive failed');
              }
            },
          },
          {
            id: 'delete',
            label: t('disc.bulk.delete'),
            icon: <Trash2 size={14} />,
            danger: true,
            disabled: items => items.length === 0 || !onBulkDelete,
            confirm: items => ({
              title: tp('disc.bulk.deleteTitle', items.length),
              confirmLabel: tp('disc.bulk.deleteAction', items.length),
              message: t('collection.confirm.irreversible'),
            }),
            onSelect: async items => {
              try {
                await onBulkDelete?.(items.map(disc => disc.id));
              } catch (error) {
                if (error instanceof DiscussionsDeleteRefused) {
                  const titleOf = (id: string) => items.find(disc => disc.id === id)?.title;
                  toast(tp('disc.bulk.deleteRefused', error.refused.length), 'error', {
                    copyable: describeDeleteRefusals(error.refused, titleOf),
                  });
                } else {
                  toast(t('disc.bulk.error'), 'error');
                }
                throw error;
              }
            },
          },
        ]}
        labels={{
          search: t('disc.globalSearch.placeholder'),
          favorites: t('disc.favorites'),
          moreActions: t('disc.sidebar.moreActions'),
          openCollection: t('disc.openSidebar'),
          closeCollection: t('disc.closeSidebar'),
          selectItem: t('disc.select'),
          rowActions: t('disc.actions'),
          addFavorite: t('disc.pin'),
          removeFavorite: t('disc.unpin'),
          showMore: count => `+ ${count} ${t('disc.showMore')}`,
        }}
        slots={{
          renderDetail: () => null,
          sidebarFooter: <CollectionSidebarFooter
            label={t('disc.sidebar.compact')}
            navigateLabel={t('disc.sidebar.navigate')}
            searchLabel={t('disc.sidebar.searchShortcut')}
          />,
        }}
      />
      {confirmDialog}
    </>
  );
}
