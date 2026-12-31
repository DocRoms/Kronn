import { ToolCallsGroup } from './ToolCallsGroup';
import { stripAcpToolMarkers } from '../lib/acpToolMarkers';
import { shortcutLabel } from '../lib/platformKeys';
import { PAGE_PATHS, projectPath, questionAddressOf, settingsSectionPath, type ProjectLocation, type SettingsIntent } from '../lib/routes';
import { newTabClickProps } from '../lib/newTabNavigation';
import { messageShortLabel } from '../lib/discussionUiUtils';
import { queueMarkdownUpgrade } from '../lib/markdownUpgradeQueue';
import {
  createContext,
  useContext,
  useState,
  useRef,
  useMemo,
  useCallback,
  useEffect,
  useLayoutEffect,
  memo,
  Fragment,
  type ReactNode,
} from 'react';
import ReactMarkdown, { type ExtraProps } from 'react-markdown';
import { useTheme } from '../lib/ThemeContext';
import { useT } from '../lib/I18nContext';
import { usePlural } from './settings/usePlural';
import { useLocalIdentity } from '../lib/localIdentity';
import { MatrixText } from './MatrixText';
import { DocPreview } from './DocPreview';
import { DocDataExport } from './DocDataExport';
import { PublishCard } from './PublishCard';
import { PlanningActionCard } from './PlanningActionCard';
import { requiresUserAction } from '../lib/orchestrationFold';
import { DiscussionQuestionCard } from './DiscussionQuestionCard';
import { ImportantMessageCard } from './ImportantMessageCard';
import { ExecutionDecisionBar } from './ExecutionDecisionBar';
import { decisionExecutionId } from '../lib/orch-actions';
import { SourceCitationChip } from './SourceCitationChip';
import { hasSourceCitation, isCheckoutVerified, isLaneVerified, laneOf, splitSourceCitations } from '../lib/sourceCitations';
import { DiscussionActionCard } from './DiscussionActionCard';
import { QuickExecActivationCard } from './QuickExecActivation';
import { parseActivationCard } from '../lib/activationCard';
import { parseFallbackNotice } from '../lib/fallbackNotice';
import { FallbackNoticeLine } from './FallbackNoticeLine';
import { parseScopeNote } from '../lib/scopeNote';
import { ScopeNoteLine } from './ScopeNoteLine';
import { parsePlanningProposal } from '../lib/planningProposal';
import { MermaidDiagram } from './MermaidDiagram';
import remarkGfm from 'remark-gfm';
import remarkEmoji from 'remark-emoji';
import '../pages/DiscussionsPage.css';
import type { DiscussionMessage, MessageKind, SessionContinuity, AgentType, QuickPrompt, ContextFile, SourceCheck, MessageTarget, DiscussionAction, WorkflowStepIdentity, ModelTier } from '../types/generated';
import { MessageAttachments } from './MessageAttachments';
import { Message } from './Message';
import type { MessageActionSet } from './messageKinds';
import { CodeBlock } from './CodeBlock';
import { LinkText, MessageInlineCode, QuestionAddressLink } from './QuestionLinks';
import { languageOfClass } from '../lib/diff-syntax';
import { ConfirmDialog } from './ui/ConfirmDialog';
import { CopyButton } from './ui/CopyButton';
import { AGENT_LABELS, AGENT_MENTIONS, MODEL_TIER_ICONS, USER_MENTION_TRIGGER, agentColor, agentTextColor } from '../lib/constants';
import { AgentIdentity } from './ui/AgentIdentity';
import { agentIdentityText, agentModel, type AgentIdentityRole } from './ui/agentIdentityKinds';
import { externalAgentColor } from '../lib/externalAgentIdentity';
import { GravatarAvatar } from './GravatarAvatar';
import {
  splitInjectedContext,
  splitMessageSeed,
  stripAgentHandoff,
  isDeletedMessage,
  isPublishCardMessage,
  localizePublishHeading,
} from '../lib/messageContent';
import { localizeDescriptionHeader } from './customApiAiHelperUtils';
import { parseModelErrorEvent } from '../lib/modelErrorEvent';
import { ContextRaiseControl } from './ContextRaiseControl';
import { orchestratedAgents, type InertMention } from '../lib/agentDelegation';
import { discussions as discussionsApi, executionVariables, projects as projectsApi } from '../lib/api';
import { isPreviewableAttachment } from '../lib/mediaKind';
import { attachmentForLink, fileLinkUrlTransform, linkKind, projectFileTarget, unavailableFileReason } from '../lib/localFileLinks';
import { MessageFileLinkContext, type MessageFileLinkContextValue } from '../lib/messageFileLinkContext';
import { endsWithValidationSignal } from '../lib/validationSignal';
import {
  Cpu, AlertTriangle, Zap, Loader2, Pause, Play,
  Key, Settings, Send, Pencil, RotateCcw, Check, Copy, Clock, ShieldCheck,
  ListTodo, User, Users, Trash2, Workflow,
  Reply, Eye, EyeOff, Wrench, Paperclip, FileText, ArrowUpRight, Info, GitBranch, ClipboardList, KeyRound,
} from 'lucide-react';
import { ThreadCard } from './ui/ThreadCard';
import { isStrongDeclined } from '../lib/strongConfirm';
import { localizedRefusal } from '../lib/userError';
import { Notice } from './ui/Notice';

// Hoisted regexes (avoid creating new RegExp objects per message per render)
/** Tooltip for the session-continuity marker: what happened, and why when known. */
function sessionContinuityHint(
  continuity: SessionContinuity,
  t: (key: string, ...args: (string | number)[]) => string,
): string {
  if (continuity.status === 'resumed') return t('disc.session.resumedHint');
  const reason = continuity.reason ? t(`disc.session.reason.${continuity.reason}`) : '?';
  return continuity.status === 'fallback_full_history'
    ? t('disc.session.fallbackHint', reason)
    : t('disc.session.newHint', reason);
}

const RE_AUTH_ERROR = /api.?key|invalid.*key|key.*not.*config|authenticat|unauthori|login|sign.?in/i;
/** What the backend writes when an agent process ended on an error: its raw line, or the headline it leads with. */
const RE_AGENT_EXIT_ERROR = /^\[Agent exited with error\]|^⚠️ \*\*Expired session or invalid API key/;
const RE_PARTIAL_RESPONSE = /Réponse partielle.*interrompu|Timeout d'inactivité/i;
const EDIT_TEXTAREA_MAX_HEIGHT = 160;

/** Hide the transport envelope while keeping the durable server-side card.
 * This removes presentation syntax only; validation and execution always use
 * the action registry created when the Agent message was inserted. */
function stripKronnActionFences(content: string): string {
  return content.replace(/```kronn-action\s*\n[\s\S]*?```/gi, '').trim();
}

interface ExecutionContextCard {
  run_kind: string;
  run_id: string;
  snapshot_id: string;
  resolved_at: string;
  expires_at?: string | null;
  purged: boolean;
  variables: Array<{ name: string; effective_source_ref: string; overridden: boolean }>;
}

function parseExecutionContext(content: string): ExecutionContextCard | null {
  if (!content.startsWith('execution_context:')) return null;
  try {
    return JSON.parse(content.slice('execution_context:'.length)) as ExecutionContextCard;
  } catch {
    return null;
  }
}

function resizeEditTextarea(textarea: HTMLTextAreaElement) {
  textarea.style.height = 'auto';
  textarea.style.height = `${Math.min(textarea.scrollHeight, EDIT_TEXTAREA_MAX_HEIGHT)}px`;
}

interface MentionMdNode {
  type: string;
  value?: string;
  url?: string;
  children?: MentionMdNode[];
}

const AGENT_MENTION_BY_TRIGGER = new Map(
  AGENT_MENTIONS.map(mention => [mention.trigger.toLowerCase(), mention]),
);
const AGENT_MENTION_TRIGGERS = [
  ...AGENT_MENTIONS.flatMap(({ trigger }) => {
    const escaped = trigger.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    return [escaped, `${escaped}-cli(?:-\\d+)?`];
  }),
  '@all',
  USER_MENTION_TRIGGER.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'),
].join('|');
const USER_MENTION_URL = '#kronn-user';
const MentionDiscussionAgentContext = createContext<AgentType | null>(null);

function splitAgentMentionText(value: string): MentionMdNode[] {
  const pattern = new RegExp(
    `(^|[\\s([{])(${AGENT_MENTION_TRIGGERS})(?=$|[\\s\\])},.!?;:])`,
    'gi',
  );
  const nodes: MentionMdNode[] = [];
  let last = 0;
  for (const match of value.matchAll(pattern)) {
    const leading = match[1] ?? '';
    const trigger = match[2];
    if (!trigger) continue;
    const lower = trigger.toLowerCase();
    const cliMatch = /^(@[\w-]+?)-cli(?:-(\d+))?$/.exec(lower);
    const mention = AGENT_MENTION_BY_TRIGGER.get(cliMatch?.[1] ?? lower);
    const isUser = lower === USER_MENTION_TRIGGER;
    const isAll = lower === '@all';
    if (!mention && !isUser && !isAll) continue;
    const mentionStart = (match.index ?? 0) + leading.length;
    if (mentionStart > last) {
      nodes.push({ type: 'text', value: value.slice(last, mentionStart) });
    }
    nodes.push({
      type: 'link',
      url: isUser
        ? USER_MENTION_URL
        : isAll
          ? '#kronn-all'
          : `#kronn-agent-${mention?.type ?? 'Unknown'}${cliMatch ? '-cli' : ''}`,
      children: [{
        type: 'text',
        value: isAll
          ? '@all'
          : cliMatch
          ? `${mention?.trigger ?? trigger} · CLI${cliMatch[2] ? ` ${cliMatch[2]}` : ''}`
          : trigger,
      }],
    });
    last = mentionStart + trigger.length;
  }
  if (last < value.length) nodes.push({ type: 'text', value: value.slice(last) });
  return nodes.length > 0 ? nodes : [{ type: 'text', value }];
}

function remarkAgentMentions() {
  return (tree: MentionMdNode) => {
    const walk = (node: MentionMdNode) => {
      if (!node.children) return;
      const next: MentionMdNode[] = [];
      for (const child of node.children) {
        if (child.type === 'text' && child.value) {
          next.push(...splitAgentMentionText(child.value));
        } else {
          if (
            child.type !== 'link'
            && child.type !== 'linkReference'
            && child.type !== 'inlineCode'
            && child.type !== 'code'
          ) {
            walk(child);
          }
          next.push(child);
        }
      }
      node.children = next;
    };
    walk(tree);
  };
}

// 0.8.5 (#qp-improver UX follow-up) — Kronn-emitted "seed" envelope.
// When the QP AI Improver / Workflow Architect / Bootstrap Architect
// spawn a discussion, the User message they post carries:
//   - a short visible status line ("✨ Audit en cours…")
//   - THEN the full technical seed wrapped in this marker pair.
// The agent runtime reads the entire message verbatim, so the seed
// reaches the agent. The UI parses the marker out and renders the
// seed inside a collapsed `<details>`-style toggle so the user isn't
// forced to scroll past hundreds of lines of QP JSON + catalog.
// 0.8.5 — collapsed disclosure for Kronn-internal seed payloads.
// Mirrors `<details>` semantics with kronn-styled controls. Hidden
// by default; opens on click. Pre-renders the seed inside a `<pre>`
// with whitespace-preserved formatting so JSON stays readable.
const KronnSeedToggle = memo(({ seed, t }: { seed: string; t: (key: string) => string }) => {
  const [open, setOpen] = useState(false);
  return (
    <div className="kronn-seed-toggle" data-testid="kronn-seed-toggle" style={{ marginTop: 8, fontSize: 12, color: 'var(--kr-text-dim)' }}>
      <button
        type="button"
        className="disc-icon-btn"
        style={{ padding: '3px 8px', fontSize: 11, color: 'var(--kr-text-dim)' }}
        onClick={() => setOpen(o => !o)}
        aria-expanded={open}
      >
        {open ? '▾' : '▸'} {t('disc.seed.toggle')}
      </button>
      {open && (
        <pre
          data-testid="kronn-seed-body"
          style={{
            marginTop: 6,
            padding: 8,
            borderRadius: 4,
            background: 'rgba(255, 255, 255, 0.04)',
            fontSize: 11,
            whiteSpace: 'pre-wrap',
            wordBreak: 'break-word',
            maxHeight: 320,
            overflow: 'auto',
          }}
        >
          {seed}
        </pre>
      )}
    </div>
  );
});

// ─── MessageBubble component (memo'd to avoid re-rendering all messages) ─────

export interface MessageBubbleProps {
  toolMessages?: DiscussionMessage[] | undefined;
  toolSearchTarget?: string | undefined;
  msg: DiscussionMessage;
  /** Kronn-owned workflow step that authored this message. */
  workflowStep?: WorkflowStepIdentity | undefined;
  /** Durable addressees recorded when this user message was accepted. */
  targets?: MessageTarget[];
  /** Who an ordinary turn reaches, resolved server-side. A discussion keeps
   *  its `agent` when the native responder is off, so it cannot be derived. */
  defaultTargets?: MessageTarget[];
  idx: number;
  isLastUser: boolean;
  isLastAgent: boolean;
  isEditing: boolean;
  isCopied: boolean;
  isTtsActive: boolean;
  ttsState: string;
  isExpandedSummary: boolean;
  prevUserTs: string | null;
  defaultAgent: AgentType;
  /** Provider alias for a Custom discussion agent (for example
   * `@openrouter`). The message row otherwise only knows AgentType::Custom. */
  defaultAgentAlias?: string | undefined;
  /** Dynamic aliases keyed by MessageTarget.connection_id. */
  targetConnectionAliases?: Record<string, string>;
  summaryCache: string | null;
  language: string;
  sending: boolean;
  editingText: string;
  /** KT-2103 — the agent's access level in force in this room is Accès complet.
   *  KT-2526 — read only for a message with no access record of its own. */
  hasFullAccess: boolean;
  /** That level comes from a migrated row of the old switch: it reads
   *  « sans confinement (ancien réglage) », never « Accès complet ». */
  fullAccessMigrated?: boolean | undefined;
  onCopy: (msgId: string, content: string) => void;
  onTts: (msgId: string, content: string, lang: string) => void;
  onEditStart: (msgId: string, content: string) => void;
  onEditCancel: () => void;
  onEditSubmit: () => void;
  onEditTextChange: (text: string) => void;
  onRetry: () => void;
  onRetryAgentDispatch?: (dispatchId: string, agentType: AgentType) => void;
  onExpandSummary: (msgId: string) => void;
  onNavigate: (page: string, opts?: { projectId?: string; projectAt?: ProjectLocation; scrollTo?: string; modelTier?: SettingsIntent['modelTier'] }) => void;
  /** Discussion id, threaded through to MarkdownContent so the
   *  `kronn-doc-preview` fence handler knows which generated-files
   *  directory to target when the user clicks "Export PDF". */
  discussionId?: string;
  /** KT-2343 — the discussion is a custom-API helper conversation: a user
   *  message's description header reads in the interface's language. */
  customApiHelper?: boolean;
  /** 0.8.3 — project id of the active discussion (when bound). When a
   * message contains `KRONN:VALIDATION_COMPLETE` AND we have a
   * projectId, render a "View Tech Debts" CTA under the bubble that
   * jumps the user to the project card with the docs/tech-debt
   * section pre-expanded. Saves N clicks at end-of-validation. */
  projectId?: string | null;
  /** KT-1664 — this orchestrator notice (an exhausted-quota escalation) was
   * settled: the worker resumed, so it no longer asks a human to act. */
  quotaResumed?: boolean;
  /** KT-2115 item 24 — this orchestrator notice is settled for another reason
   * (a worker-end notice whose execution moved on): it asks nothing any more
   * and folds behind its details, under its own first line. */
  noticeSettled?: boolean;
  /** Variable-free QPs a `KRONN:CHAIN_QP:<id>` agent signal can reference.
   * When an Agent message carries that signal AND the id matches one of
   * these, a "launch this QP" CTA renders under the bubble — the agent
   * proposes the hand-off, the human stays the gate. */
  chainableQPs?: QuickPrompt[];
  /** Fires the referenced QP in this discussion (sends its prompt). */
  onLaunchQp?: (qp: QuickPrompt) => void;
  /** Typed, durable action proposals attached to this exact Agent message. */
  actions?: DiscussionAction[];
  onActionChanged?: (action: DiscussionAction) => void;
  onOpenActionDiscussion?: (discussionId: string) => void;
  /** 0.8.8 — files the user attached to THIS message (pinned at send).
   * Rendered as a strip under the content: image thumbnails (fetched as
   * auth'd blobs) and filename chips for non-images. Empty for most msgs. */
  attachments?: ContextFile[];
  /// Every media file of the discussion, so the carousel opened from this
  /// message browses the whole thread rather than this bubble alone.
  discussionMedia?: ContextFile[];
  /** F15+ — a federated attachment is announced but its binary hasn't been
   *  fetched/linked yet → show a "downloading…" placeholder until it lands. */
  pendingAttachment?: boolean;
  /** The message a search result or deep link points at. */
  isSearchCurrent?: boolean;
  replyTarget?: DiscussionMessage | null;
  /** Messages that durably answer this one. Rendered as compact backlinks in
   * the footer so the original keeps visible follow-up context. */
  replies?: DiscussionMessage[];
  onReply?: (message: DiscussionMessage) => void;
  onReplyNavigate?: (messageId: string) => void;
  onDelete?: (message: DiscussionMessage) => void;
  isDeleting?: boolean;
  /** Agents this reply names in prose without launching them, with why. */
  inertMentions?: InertMention[] | undefined;
  /** KT-2369 — the contact this message came from, in a shared discussion (its
   *  author edits it, never this side), and the host that relayed it, if any. */
  fromPeer?: string | null;
  relayedBy?: string | null;
  /** KT-2369 — a message of a shared discussion older than 0.15.4: who wrote
   *  it cannot be told, so it is not offered an edit. */
  originUnknown?: boolean;
  /** KT-2369 — the members it did not reach (a refused link, a member that no
   *  longer has the discussion). */
  undeliveredTo?: readonly string[];
  /** KT-2409 — among them, those whose Kronn could not save it. */
  notStoredBy?: readonly string[];
  /** Among them, those whose Kronn gave a reason this version does not know. */
  unknownRefusalBy?: readonly string[];
  /** KT-2371 — in a shared discussion, the contacts a message written here
   *  goes to when it names no agent. */
  sharedTo?: readonly string[];
  /** KT-2371 — why a message was not delivered, when the room says more than
   *  the generic hint (a received room its host took back). */
  undeliveredHint?: string | null;
  t: (key: string, ...args: (string | number)[]) => string;
}

export const MessageBubble = memo(function MessageBubble(props: MessageBubbleProps) {
  const { msg, workflowStep, isLastUser, isLastAgent, isEditing, isCopied, isTtsActive, ttsState: tts, isExpandedSummary,
    prevUserTs, defaultAgent, defaultAgentAlias, targetConnectionAliases = {}, summaryCache, language, sending, editingText, hasFullAccess, fullAccessMigrated = false,
    defaultTargets = [],
    onCopy, onTts, onEditStart, onEditCancel, onEditSubmit, onEditTextChange, onRetry, onRetryAgentDispatch, onExpandSummary, onNavigate, discussionId, customApiHelper = false, projectId, quotaResumed = false, noticeSettled = false, chainableQPs, onLaunchQp, actions = [], onActionChanged, onOpenActionDiscussion, attachments, discussionMedia, pendingAttachment, isSearchCurrent, replyTarget, replies = [], onReply, onReplyNavigate, onDelete, isDeleting = false, targets = [], inertMentions = [], fromPeer = null, relayedBy = null, originUnknown = false, undeliveredTo = [], notStoredBy = [], unknownRefusalBy = [], sharedTo = [], undeliveredHint = null, t } = props;
  // KT-2369 — another Kronn's message shows its fences as text and is never this
  // side's orchestrator, whatever it calls itself: no card acts on its behalf.
  const cardsDiscussionId = fromPeer || originUnknown ? undefined : discussionId;
  const { locale } = useT();
  const tp = usePlural(t);
  const [fileOpenRequest, setFileOpenRequest] = useState<{ assetId: string; nonce: number } | null>(null);
  const fileLinkContext = useMemo<MessageFileLinkContextValue>(() => ({
    attachments: discussionMedia ?? attachments,
    onOpenAttachment: file => setFileOpenRequest(current => ({ assetId: file.id, nonce: (current?.nonce ?? 0) + 1 })),
    onOpenProjectFile: projectId
      ? async (path, line) => {
          try { await projectsApi.readSourceFile(projectId, path); } catch { return false; }
          // The project's code view, on the file and line: an address of its own.
          onNavigate('projects', { projectId, projectAt: { view: 'code', file: path, line } });
          return true;
        }
      : undefined,
    projectFilePath: projectId
      ? (path, line) => projectPath(projectId, { view: 'code', file: path, line })
      : undefined,
  }), [attachments, discussionMedia, projectId, onNavigate]);
  // A card's Settings link stays in the app on a plain click (no page load).
  const openSettingsSection = useCallback(
    (sectionId: string) => onNavigate('settings', { scrollTo: sectionId }),
    [onNavigate],
  );
  const editTextareaRef = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    if (isEditing && editTextareaRef.current) {
      resizeEditTextarea(editTextareaRef.current);
    }
  }, [editingText, isEditing]);
  const isUser = msg.role === 'User';
  // KT-2526 — a turn shows the access it ran with; one with no record follows the room's level now.
  const turnAccess = msg.access ?? (hasFullAccess ? { level: 'full' as const, migrated: fullAccessMigrated } : null);
  const isOrchestrator = isUser && msg.author_pseudo === 'Orchestrateur' && !fromPeer && !originUnknown;
  // Named targets win; otherwise the destination the server resolved for an
  // ordinary turn. Both are MessageTarget, so one renderer covers the two and
  // a CLI session reads as a CLI session in either case.
  const effectiveTargets = targets.length > 0 ? targets : defaultTargets;
  // KT-2371 — in a shared discussion a message naming no agent goes to the
  // contacts, not to nobody.
  const toContacts = targets.length === 0 && effectiveTargets.length === 0 && sharedTo.length > 0;
  const routingTitle = targets.length > 0
    ? t('disc.routingRequested')
    : toContacts ? t('disc.routingSharedTitle') : t('disc.routingImplicit');
  const orchestrated = useMemo(() => orchestratedAgents(msg, targets), [msg, targets]);
  const triggerOf = (agent: AgentType) =>
    AGENT_MENTIONS.find(mention => mention.type === agent)?.trigger ?? `@${AGENT_LABELS[agent] ?? agent}`;
  const isDeleted = isDeletedMessage(msg.content);
  const modelError = useMemo(() => {
    if (msg.role !== 'System') return null;
    const structured = parseModelErrorEvent(msg.content);
    if (structured) return structured;
    // Upgrade already-persisted pre-0.9.4 LiteLLM failures in place. Those
    // messages contain the raw HTTP body and provenance fields but predate the
    // structured marker, so users should not need to reproduce the failure to
    // gain the compact diagnostic + settings CTA.
    if (msg.agent_type !== 'LiteLlm' || !msg.model) return null;
    const status = /LiteLLM error (\d{3})\b/i.exec(msg.content)?.[1];
    if (!status || !['400', '404', '422'].includes(status)) return null;
    const tier = ['economy', 'default', 'reasoning'].includes(msg.model_tier ?? '')
      ? msg.model_tier as 'economy' | 'default' | 'reasoning'
      : 'default';
    return {
      kind: 'model_error' as const,
      status: Number(status),
      summary: t('disc.modelErrorSummary', 'LiteLLM', status, msg.model),
      detail: msg.content,
      tier,
      retry_dispatch_id: null,
      retried: false,
      model_change: true,
    };
  }, [msg.role, msg.content, msg.agent_type, msg.model, msg.model_tier, t]);
  const rawVisibleContent = isUser
    ? stripAgentHandoff(msg.content)
    : modelError?.summary ?? msg.content;
  const fencedContent = msg.role === 'Agent'
    ? stripKronnActionFences(rawVisibleContent)
    : rawVisibleContent;
  // Replies written between 2026-08-31 and 0.13.0 carry their own tool calls
  // inside the prose — one held 93 of them. The backend no longer produces
  // that, but those messages are already written, and they are unreadable for
  // anyone who does not know what `[ClaudeCode tool: ToolSearch]` means.
  //
  // Stripped here rather than further down so every consumer gets the clean
  // text: copying a reply must not copy the markers, and text-to-speech must
  // not read them aloud.
  const stripped = useMemo(
    () => (msg.role === 'Agent' ? stripAcpToolMarkers(fencedContent) : null),
    [msg.role, fencedContent],
  );
  const strayToolList = stripped && stripped.tools.length > 0 ? stripped.tools : null;
  const visibleContent = stripped && strayToolList ? stripped.content : fencedContent;
  const isPublishCard = isPublishCardMessage(msg);
  // KT-2343: the custom-API helper's description header is written in English
  // for the model; the person reads it in their language. Editing keeps the
  // stored text.
  const shownContent = isUser && customApiHelper
    ? localizeDescriptionHeader(visibleContent, t)
    : isPublishCard
      ? localizePublishHeading(visibleContent, t)
      : visibleContent;
  const [confirmRetryId, setConfirmRetryId] = useState<string | null>(null);
  const retryDispatchId = modelError?.retry_dispatch_id ?? null;
  const errorAgentType = msg.agent_type ?? defaultAgent;
  const agentType = msg.agent_type ?? defaultAgent;
  const isTourDemo = msg.role === 'Agent'
    && msg.source_msg_id === 'kronn-guided-tour-demo-preview';
  const agentTrigger = isTourDemo
    ? t('disc.tourDemoAuthor')
    : agentType === defaultAgent && defaultAgentAlias
      ? defaultAgentAlias
    : AGENT_MENTIONS.find(mention => mention.type === agentType)?.trigger
      ?? AGENT_LABELS[agentType]
      ?? agentType;
  // Every external connection shares the `Custom` wire type, so the static
  // colour table cannot tell two of them apart. The alias already reaches this
  // component for the label; the hue is derived from it rather than stored.
  const externalAgentBorderColor = agentType === 'Custom'
    ? externalAgentColor(defaultAgentAlias)
    : null;
  // KT-1936 — the role, its own chip next to the model: a workflow step, a
  // joined CLI session, the main agent or a one-off agent.
  const messageTier: ModelTier | null = msg.model_tier && msg.model_tier in MODEL_TIER_ICONS
    ? msg.model_tier as ModelTier
    : null;
  const agentIdentityRole: AgentIdentityRole = workflowStep
    ? 'workflowStep'
    : msg.source_msg_id
      ? 'cli'
      : agentType === defaultAgent
        ? 'main'
        : 'oneOff';
  const replyAuthor = useMemo(() => {
    if (!replyTarget) return '';
    if (replyTarget.agent_type) {
      return AGENT_MENTIONS.find(mention => mention.type === replyTarget.agent_type)?.trigger
        ?? replyTarget.agent_type;
    }
    return replyTarget.author_pseudo || t('disc.humanAuthor');
  }, [replyTarget, t]);
  const { mentionColors } = useLocalIdentity();
  const [isMessageIdCopied, setIsMessageIdCopied] = useState(false);
  const messageIdResetTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  // KT-251 — a salvaged FRAGMENT: the start of an answer whose agent was killed
  // mid-sentence, then retried. Folded by default because two half-answers beside
  // a real one read as several agents replying — that is exactly what a user
  // reported ("j'ai trois réponses 😱").
  //
  // Folded, never hidden: a fragment is real history and may hold reasoning the
  // retry never repeated, so it stays one click away.
  const isFragment = msg.recovered_partial === true;
  const [fragmentOpen, setFragmentOpen] = useState(false);
  const [orchestratorDetailsOpen, setOrchestratorDetailsOpen] = useState(false);
  // A notice that asks the human to decide (a card Kronn posted) is never
  // folded behind "details": the decision would stay out of sight.
  const orchestratorAsks = isOrchestrator
    && requiresUserAction(
      msg,
      undefined,
      quotaResumed || noticeSettled ? new Set([msg.id]) : undefined,
    );
  const orchestratorOpen = orchestratorDetailsOpen || orchestratorAsks;
  const decisionExecution = isOrchestrator ? decisionExecutionId(msg.id) : null;

  const orchestratorPreview = useMemo(() => {
    if (!isOrchestrator) return '';
    // A settled escalation says so, not "human intervention required".
    if (quotaResumed) return t('disc.orchestratorQuotaResumed');
    const firstLine = shownContent
      .split('\n')
      .map(line => line.trim())
      .find(Boolean)
      ?.replace(/^#{1,6}\s+/, '')
      .replace(/^\*\*(.*?)\*\*.*$/, '$1')
      .replace(/[`*_~]/g, '')
      .trim() ?? '';
    const compact = firstLine || t('disc.orchestratorUpdate');
    return compact.length > 140 ? `${compact.slice(0, 137).trimEnd()}…` : compact;
  }, [isOrchestrator, quotaResumed, t, shownContent]);

  useEffect(() => () => {
    if (messageIdResetTimer.current) clearTimeout(messageIdResetTimer.current);
  }, []);

  const copyMessageId = async () => {
    try {
      await navigator.clipboard.writeText(msg.id);
      setIsMessageIdCopied(true);
      if (messageIdResetTimer.current) clearTimeout(messageIdResetTimer.current);
      messageIdResetTimer.current = setTimeout(() => setIsMessageIdCopied(false), 1500);
    } catch {
      setIsMessageIdCopied(false);
    }
  };

  // KRONN:CHAIN_QP:<id> — agent-proposed QP hand-off. Agent messages only:
  // the batch seed (User role) quotes the signal inside its instructions
  // ("termine par KRONN:CHAIN_QP:…"), which must not raise the CTA.
  const chainQp = useMemo(() => {
    if (msg.role !== 'Agent' || !chainableQPs?.length) return null;
    const m = msg.content.match(/KRONN:CHAIN_QP:([0-9a-fA-F-]{8,})/);
    return m ? chainableQPs.find(q => q.id === m[1]) ?? null : null;
  }, [msg.role, msg.content, chainableQPs]);

  // Matrix theme — when the discussion first loads, decode the user's
  // LAST message as plain scrambled text before swapping to the normal
  // Markdown rendering. Gives the "you are in the system" feel without
  // disturbing agent answers or older history. Only runs once per
  // MessageBubble mount, under the matrix theme, for the last user msg.
  const { theme } = useTheme();
  const [decodeDone, setDecodeDone] = useState(false);
  const isMatrixLastUser = theme === 'matrix' && isUser && isLastUser;
  useEffect(() => {
    if (!isMatrixLastUser) { setDecodeDone(true); return; }
    setDecodeDone(false);
    // Slightly longer than the title decode (28 frames) because
    // message content is longer — gives every char time to settle.
    const timer = setTimeout(() => setDecodeDone(true), 700);
    return () => clearTimeout(timer);
  }, [isMatrixLastUser, msg.id]);

  // 0.8.7 anti-hallucination — pill state + derived severity.
  const [showLint, setShowLint] = useState(false);
  const lint = msg.lint_report ?? null;
  // Three-state pill, in priority order :
  //   - 'fabricated' (red)   — at least one [src:] did not verify
  //   - 'unsourced'  (amber) — niveau-0 heuristic flagged a claim
  //   - 'verified'   (green) — every cited source verified mechanically
  //                            (or is honestly tagged unchecked: url/user/
  //                            inferred/etc.) AND no unsourced claim. Only
  //                            shown when at least ONE source has status
  //                            'verified' so a reply with only `unchecked`
  //                            citations doesn't earn a green chip for free.
  //   - null                  — nothing to surface (no sources, no flags).
  // KT-1184 — a file found only in an unmerged worktree is its own state:
  // neither the green of the checkout nor the red of "not found".
  const verifiedCount = lint?.sources?.filter(isCheckoutVerified).length ?? 0;
  const laneCount = lint?.sources?.filter(isLaneVerified).length ?? 0;
  const unverifiedCount = lint?.unverified_count ?? 0;
  // Sources that CAN'T be machine-checked (URL / user-confirmed / inferred /
  // commit / hypothesis) — distinct from the inline anchors that DID fail
  // (those carry "couldn't verify" in their detail + drive `unverified`).
  const unverifiableCount = lint?.sources?.filter(
    s => s.status === 'unchecked' && !s.detail.includes("couldn't verify"),
  ).length ?? 0;
  // Priority (worst signal wins the headline colour):
  //   fabricated (red, formal [src:] failed) > unsourced (amber, claim w/ no
  //   anchor) > unverified (soft amber, inline anchor didn't resolve) >
  //   verified (green) > unverifiable (NEUTRAL grey — cited but uncheckable;
  //   Option B: surfaced, never hidden — "warn about everything").
  const lintSeverity: 'fabricated' | 'unsourced' | 'unverified' | 'verified' | 'lane' | 'unchecked' | null = lint
    ? (lint.fabricated_count > 0
        ? 'fabricated'
        : lint.unsourced_count > 0
          ? 'unsourced'
          : unverifiedCount > 0
            ? 'unverified'
            : verifiedCount > 0
              ? 'verified'
              : laneCount > 0
                ? 'lane'
                : unverifiableCount > 0
                ? 'unchecked'
                : null)
    : null;

  // Duration calculation (O(1) — prevUserTs is pre-computed)
  const durationLabel = useMemo(() => {
    if (msg.role !== 'Agent' || !prevUserTs) return null;
    const ms = new Date(msg.timestamp).getTime() - new Date(prevUserTs).getTime();
    if (ms <= 0) return null;
    const s = Math.round(ms / 1000);
    return s >= 60 ? `${Math.floor(s / 60)}m${s % 60 ? ` ${s % 60}s` : ''}` : `${s}s`;
  }, [msg.role, msg.timestamp, prevUserTs]);

  // Memoize formatted time
  const formattedTime = useMemo(() =>
    new Date(msg.timestamp).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' }),
    [msg.timestamp, locale]
  );

  // kronn-internal tool-call trace — System messages emitted by the
  // backend (post-stream MCP capture or slash-marker resolver) so the
  // user sees "the agent looked at message #4" inline in the
  // transcript. Distinct visual treatment from regular System messages
  // (which carry summary-cache notices or errors) so the user
  // recognises tool activity at a glance.
  // KT-2542 — an access note Kronn wrote, worded in the interface's language.
  const scopeNote = parseScopeNote(msg);
  const isKronnTool = msg.role === 'System' && msg.content.startsWith('[kronn-internal:');
  const isKronnPlanning = msg.role === 'System' && msg.content.startsWith('[kronn-planning:');
  const activationCard = msg.role === 'System' ? parseActivationCard(msg.content) : null;
  // KT-1518 — the turn continued on the next agent of a fallback chain.
  const fallbackNotice = msg.role === 'System' ? parseFallbackNotice(msg.content) : null;
  const executionContext = msg.role === 'System' ? parseExecutionContext(msg.content) : null;
  const [revealedExecutionVariables, setRevealedExecutionVariables] = useState<Record<string, string>>({});
  const [revealingExecutionVariable, setRevealingExecutionVariable] = useState<string | null>(null);
  const [executionVariableError, setExecutionVariableError] = useState<{ name: string; reason: string } | null>(null);
  const revealTimers = useRef<Record<string, ReturnType<typeof setTimeout>>>({});
  useEffect(() => () => {
    Object.values(revealTimers.current).forEach(clearTimeout);
  }, []);

  const remaskExecutionVariable = (name: string) => {
    if (revealTimers.current[name]) clearTimeout(revealTimers.current[name]);
    delete revealTimers.current[name];
    setRevealedExecutionVariables(current => {
      const next = { ...current };
      delete next[name];
      return next;
    });
  };

  const revealExecutionVariable = async (name: string) => {
    if (!executionContext || revealingExecutionVariable) return;
    setRevealingExecutionVariable(name);
    setExecutionVariableError(null);
    try {
      const value = await executionVariables.reveal(executionContext.run_kind, executionContext.run_id, name);
      setRevealedExecutionVariables(current => ({ ...current, [name]: value }));
      revealTimers.current[name] = setTimeout(() => remaskExecutionVariable(name), 30_000);
    } catch (error) {
      if (!isStrongDeclined(error)) setExecutionVariableError({ name, reason: localizedRefusal(error, t, tp, locale) });
    } finally {
      setRevealingExecutionVariable(null);
    }
  };
  const kronnToolMatch = isKronnTool
    ? /^\[kronn-internal: ([a-z_]+)(?:\(([^)]*)\))?(?: → (.*))?\]$/s.exec(msg.content.trim())
    : null;

  if (isDeleted) {
    const deletedAuthor = isOrchestrator
      ? t('disc.orchestrator')
      : msg.role === 'Agent'
        ? agentTrigger
        : msg.author_pseudo || t('disc.humanAuthor');
    return (
      <Message
        variant="deleted"
        bubbleClassName="disc-msg-deleted"
        rowProps={{
          'data-former-role': isUser ? 'user' : msg.role === 'System' ? 'system' : 'agent',
          'data-message-id': msg.id,
        }}
      >
        <Trash2 size={12} aria-hidden="true" />
        <span>{t('disc.deletedMessage')}</span>
        <span className="disc-msg-deleted-meta">· {deletedAuthor} · {formattedTime}</span>
        <button
          type="button"
          className="disc-id-pill disc-message-id-pill"
          data-copied={isMessageIdCopied}
          onClick={copyMessageId}
          title={t('disc.idPillTooltip', msg.id)}
          aria-label={t('disc.idPillTooltip', msg.id)}
        >
          {isMessageIdCopied ? <Check size={8} /> : null}
          {messageShortLabel(msg.id)}
        </button>
      </Message>
    );
  }

  const tone = isOrchestrator ? 'orchestration' : msg.role === 'System' ? (
    isKronnTool ? 'kronn-tool'
    : isKronnPlanning ? 'kronn-planning'
    : activationCard ? 'kronn-activation'
    : msg.content.startsWith('summary cached') ? 'summary'
    : executionContext ? 'execution-context'
    // Only a line the backend marks as a failure is red (KT-2242).
    : msg.kind === 'failure' ? 'error'
    : 'notice'
  ) : undefined;
  const variant = isOrchestrator
    ? 'orchestrator'
    : isUser
      ? 'user'
      : msg.role === 'System'
        ? (tone === 'error' ? 'error' : 'system')
        : 'agent';
  // A card that asks the human to decide is never folded out of sight.
  const carriesCard = /```\s*kronn-(?:question|plan-action|important)\b/.test(msg.content);

  const header = (
          <>
            {isUser && (
              // Always render a clear HUMAN attribution on user messages — even with
              // no pseudo (federated from a peer whose pseudo is unset → "anonyme").
              // The "· humain" marker is what tells a reader this is a PERSON typing
              // in Kronn, not an agent reply (F11: cross-instance, both used to read
              // as a bare "Anonymous" with no human/agent distinction).
              <div className="disc-msg-author">
                {isOrchestrator ? (
                  <span className="disc-msg-author-initials" data-kind="orchestrator">
                    <Workflow size={10} aria-hidden="true" />
                  </span>
                ) : (
                  <GravatarAvatar
                    email={msg.author_avatar_email}
                    size={20}
                    className="disc-msg-author-avatar"
                    fallback={(
                      <span className="disc-msg-author-initials">
                        {(msg.author_pseudo || t('disc.authorAnonymous')).slice(0, 2).toUpperCase()}
                      </span>
                    )}
                  />
                )}
                <span className="disc-msg-author-name">
                  {isOrchestrator ? t('disc.orchestrator') : msg.author_pseudo || t('disc.authorAnonymous')}
                </span>
                {isOrchestrator ? (
                  <span className="disc-msg-author-kind" title={t('disc.orchestratorKind')}>
                    · {t('disc.orchestratorKind')}
                  </span>
                ) : fromPeer ? (
                  // KT-2371 — written on the contact's Kronn, not here.
                  <span className="disc-msg-author-kind" data-kind="peer" title={relayedBy ? t('disc.authorKindRelayedTitle', relayedBy) : t('disc.authorKindPeerTitle', fromPeer)}>
                    · {t('disc.authorKindPeer')}
                  </span>
                ) : (
                  <span className="disc-msg-author-kind" title={t('disc.authorKindHumanTitle')}>
                    · {t('disc.authorKindHuman')}
                  </span>
                )}
                {/* A message naming nobody still goes somewhere, and the header
                 *  used to say nothing about it. Where it goes cannot be read
                 *  off the discussion's `agent`: that field survives switching
                 *  the native responder off, so showing it announced a
                 *  destination receiving nothing. The server resolves the real
                 *  one with the router's own rule and sends it as
                 *  `default_targets` — empty meaning nobody is listening, which
                 *  is worth saying out loud. */}
                {/* KT-2371 — a contact's message went where its author sent it:
                 *  this side has no destination to report. */}
                {!fromPeer && (
                <span
                  className="disc-msg-routing-receipt"
                  role="group"
                  aria-label={routingTitle}
                  title={routingTitle}
                  data-testid="message-routing-receipt"
                  data-implicit={targets.length === 0}
                >
                  <span className="disc-msg-routing-label" aria-hidden="true">→</span>
                  <span className="disc-msg-routing-targets">
                    {toContacts && sharedTo.map(name => (
                      <span key={name} className="disc-msg-routing-target" data-kind="contact">{name}</span>
                    ))}
                    {targets.length === 0 && effectiveTargets.length === 0 && !toContacts && (
                      <span className="disc-msg-routing-target" data-kind="nobody">
                        {t('disc.routingNobody')}
                      </span>
                    )}
                      {effectiveTargets.map((target, index) => {
                        const dynamicAlias = target.connection_id
                          ? targetConnectionAliases[target.connection_id]
                          : null;
                        const trigger = dynamicAlias
                          ? `@${dynamicAlias}`
                          : AGENT_MENTIONS.find(mention => mention.type === target.agent_type)?.trigger
                          ?? `@${AGENT_LABELS[target.agent_type] ?? target.agent_type}`;
                        const alias = target.kind === 'cli' ? `${trigger}-cli` : trigger;
                        const tierLabel = target.tier ? t(`disc.tier.${target.tier}`) : null;
                        return (
                          <span
                            key={`${target.kind}-${target.agent_type}-${target.cli_session_id ?? index}`}
                            className="disc-msg-routing-target"
                            data-kind={target.kind}
                            title={target.kind === 'cli'
                              ? `${alias} · ${t('disc.targetCli')}`
                              : tierLabel
                                ? `${alias} · ${tierLabel}`
                                : alias}
                          >
                            <span>{alias}{' '}</span>
                            {target.kind === 'cli' ? (
                              <span className="disc-msg-routing-tier">· {t('disc.targetCli')}</span>
                            ) : target.tier && tierLabel ? (
                              <span className="disc-msg-routing-tier">
                                · <span aria-hidden="true">{MODEL_TIER_ICONS[target.tier]}</span> {tierLabel}
                              </span>
                            ) : null}
                          </span>
                        );
                      })}
                  </span>
                  {targets.length > 1 && (
                    <span className="disc-msg-routing-mode" data-testid="message-routing-parallel">
                      · {t('disc.routingParallel', targets.length)}
                    </span>
                  )}
                  {orchestrated.length > 0 && (
                    <span className="disc-msg-routing-mode" data-testid="message-routing-orchestrated">
                      · {t('disc.routingOrchestrates', orchestrated.map(triggerOf).join(', '))}
                    </span>
                  )}
                </span>
                )}
              </div>
            )}
            {msg.role === 'Agent' && (
              <div className="disc-msg-agent-label" style={{ justifyContent: 'space-between' }}>
                {/* The agent colour on the identity's line only (its workflow,
                 *  CLI and session notes), not on the whole header row. */}
                {/* KT-1902 — at 400 px the line shrinks with the header (Message.css):
                 *  the model truncates, the pieces wrap whole, and the full
                 *  identity stays in the tooltip. */}
                <span
                  className="flex-row gap-2 disc-msg-agent-identity-line"
                  style={{ color: agentTextColor(agentType, mentionColors) }}
                  title={agentIdentityText({
                    name: agentTrigger,
                    model: agentModel(msg.model?.trim() || workflowStep?.model, 'notRecorded'),
                    role: agentIdentityRole,
                    roleLabel: isTourDemo ? t('disc.tourDemoKind') : null,
                    tierLabel: messageTier ? t(`disc.tier.${messageTier}`) : null,
                  }, t)}
                >
                  {/* "<agent>[ · <model>][ · <owner>]" — answers WHO + WHAT at a
                   *  glance. model_tier is present on local agent messages; a
                   *  federated agent reply also carries its owner's pseudo
                   *  (handle_incoming_chat_message) so "ClaudeCode · reasoning · Romu"
                   *  reads as "Romu's ClaudeCode on the other instance". */}
                  {/* KT-1936 — name, model (or « model not recorded »: never the
                   *  tier name), its mode's icon and its role, one component.
                   *  KT-2009 — a step message without its own model writes the
                   *  one its run recorded for the attempt that posted it. */}
                  <AgentIdentity
                    icon={<Cpu size={12} />}
                    name={agentTrigger}
                    color={agentTextColor(agentType, mentionColors)}
                    model={agentModel(msg.model?.trim() || workflowStep?.model, 'notRecorded')}
                    role={agentIdentityRole}
                    roleLabel={isTourDemo ? t('disc.tourDemoKind') : undefined}
                    tier={messageTier}
                    tierLabel={messageTier ? t(`disc.tier.${messageTier}`) : undefined}
                  />
                  {/* KT-247 — stable per-provider CLI ordinal, so two joined
                   *  Claude Code (or two Codex) are distinguishable in the
                   *  timeline. Matches the `@claude-cli-2` room alias. */}
                  {workflowStep && (
                    <span
                      className="disc-msg-workflow-step"
                      data-testid="workflow-step-message-provenance"
                      title={t('disc.workflowRun', workflowStep.run_id)}
                    >
                      {' '}· {workflowStep.workflow_name} › {workflowStep.step_name}
                    </span>
                  )}
                  {workflowStep === undefined && msg.author_cli_ordinal != null && (
                    <span
                      className="disc-msg-agent-cli"
                      style={{ opacity: 0.75, fontWeight: 600 }}
                      title={t('disc.cliSessionTitle', agentTrigger, msg.author_cli_ordinal > 1 ? `-${msg.author_cli_ordinal}` : '')}
                    >
                      {' '}· CLI{msg.author_cli_ordinal > 1 ? ` ${msg.author_cli_ordinal}` : ''}
                    </span>
                  )}
                  {/* KT-1202 — whether this turn continued the agent's conversation. */}
                  {msg.session_continuity && (
                    <span
                      className="disc-msg-session-continuity"
                      data-testid="disc-msg-session-continuity"
                      data-status={msg.session_continuity.status}
                      style={{ opacity: 0.6, fontWeight: 400 }}
                      title={sessionContinuityHint(msg.session_continuity, t)}
                    >
                      {' '}· {t(`disc.session.${msg.session_continuity.status}`)}
                    </span>
                  )}
                  {msg.author_pseudo && (
                    <span
                      className="disc-msg-agent-peer"
                      style={{ opacity: 0.6, fontWeight: 400 }}
                      title={relayedBy ? t('disc.authorKindRelayedTitle', relayedBy) : t('disc.federatedReplyTitle', msg.author_pseudo)}
                    >
                      · {msg.author_pseudo}
                    </span>
                  )}
                </span>
              </div>
            )}
            {msg.role === 'System' && isKronnTool && (
              <div className="disc-msg-kronn-tool" data-testid="kronn-tool-badge">
                {/* Wrench icon mirrors the `🔧 N` pill in ChatHeader so the
                 *  user makes the visual connection: pill counts these
                 *  badges. The tool name + args render compactly; if the
                 *  resolver returned a payload (slash-marker path) we
                 *  render it as a collapsed snippet on hover. */}
                <span className="disc-msg-kronn-tool-icon" aria-hidden="true">🔧</span>
                <span className="disc-msg-kronn-tool-label">
                  {kronnToolMatch ? (
                    <>
                      <code className="disc-msg-kronn-tool-name">{kronnToolMatch[1]}</code>
                      {kronnToolMatch[2] && (
                        <span className="disc-msg-kronn-tool-args">({kronnToolMatch[2]})</span>
                      )}
                    </>
                  ) : (
                    <span>{msg.content}</span>
                  )}
                </span>
                {kronnToolMatch && kronnToolMatch[3] && (
                  <details className="disc-msg-kronn-tool-result">
                    <summary>{t('disc.kronnToolResult')}</summary>
                    <pre>{kronnToolMatch[3]}</pre>
                  </details>
                )}
              </div>
            )}
            {msg.role === 'System' && !isKronnTool && (
              <div
                className="disc-msg-agent-label"
                style={{
                  color: isKronnPlanning || activationCard
                    ? 'var(--kr-accent-ink)'
                    : msg.content.startsWith('summary cached')
                      ? 'var(--kr-success)'
                      : tone === 'error'
                        ? 'var(--kr-error)'
                        : 'var(--kr-text-secondary)',
                }}
              >
                {executionContext || activationCard
                  ? <ShieldCheck size={10} />
                  : isKronnPlanning
                  ? <ListTodo size={10} />
                  : msg.content.startsWith('summary cached')
                    ? <Zap size={10} />
                    : tone === 'error'
                      ? <AlertTriangle size={10} />
                      : <Info size={10} aria-hidden="true" />}
                {' '}
                {executionContext
                  ? t('disc.executionContextLabel')
                  : activationCard
                  ? t('qeActivation.header')
                  : isKronnPlanning
                  ? t('planning.receipt')
                  : msg.content.startsWith('summary cached')
                    ? t('disc.summaryCached')
                    : t('disc.system')}
                {(msg.agent_type || msg.model) && (
                  <span
                    className="disc-msg-attempted-model"
                    data-testid="disc-msg-attempted-model"
                    title={msg.model ? t('disc.attemptedModel', msg.model) : undefined}
                  >
                    · {errorAgentType === defaultAgent && defaultAgentAlias ? defaultAgentAlias : AGENT_LABELS[errorAgentType] ?? errorAgentType}
                    {msg.model ? ` · ${msg.model}` : ''}
                  </span>
                )}
                {msg.content.startsWith('summary cached') && summaryCache && (
                  <button
                    className="disc-summary-toggle"
                    aria-label={t('disc.viewSummary')}
                    onClick={() => onExpandSummary(msg.id)}
                  >
                    {isExpandedSummary ? t('disc.hideSummary') : t('disc.viewSummary')}
                  </button>
                )}
              </div>
            )}
          </>
  );
  const headerActions = (
          <>
            {isOrchestrator && !orchestratorAsks && (
              <button
                type="button"
                className="disc-msg-orchestrator-toggle"
                aria-expanded={orchestratorDetailsOpen}
                onClick={() => setOrchestratorDetailsOpen(open => !open)}
              >
                {orchestratorDetailsOpen
                  ? t('disc.orchestratorHideDetails')
                  : t('disc.orchestratorShowDetails')}
              </button>
            )}
            <button
              type="button"
              className="disc-id-pill disc-message-id-pill"
              data-tour-id="message-id-pill"
              data-copied={isMessageIdCopied}
              onClick={copyMessageId}
              title={t('disc.idPillTooltip', msg.id)}
              aria-label={t('disc.idPillTooltip', msg.id)}
            >
              {isMessageIdCopied ? <Check size={8} /> : null}
              {messageShortLabel(msg.id)}
            </button>
          </>
  );
  const lead = (
        <>
        {msg.role !== 'System' && msg.reply_to_message_id && (
          <button
            type="button"
            className="disc-reply-header"
            data-missing={!replyTarget || undefined}
            onClick={() => {
              if (replyTarget && msg.reply_to_message_id) {
                onReplyNavigate?.(msg.reply_to_message_id);
              }
            }}
            disabled={!replyTarget || !onReplyNavigate}
            title={replyTarget ? t('disc.openReplyTarget') : t('disc.replyTargetMissing')}
          >
            <Reply size={11} aria-hidden="true" />
            <span>{replyTarget ? t('disc.inReplyTo') : t('disc.replyTargetMissing')}</span>
            <code>{messageShortLabel(msg.reply_to_message_id)}</code>
            {replyTarget && <span>{t('disc.byAuthor', replyAuthor)}</span>}
          </button>
        )}
        {msg.role === 'System' && msg.content.startsWith('summary cached') && isExpandedSummary && summaryCache && (
          <div className="disc-summary-expanded">
            {summaryCache}
          </div>
        )}
        </>
  );
  const body = (
        <div data-message-search-content>
        {isEditing ? (
          <div className="disc-edit-layout">
            <textarea
              ref={editTextareaRef}
              value={editingText}
              onChange={e => {
                onEditTextChange(e.target.value);
                const textarea = e.currentTarget;
                requestAnimationFrame(() => resizeEditTextarea(textarea));
              }}
              onKeyDown={e => {
                // IME guard: pressing Enter during an active composition
                // confirms the candidate, never re-submits the edit.
                if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  onEditSubmit();
                }
              }}
              className="disc-edit-textarea"
              aria-label={t('disc.editResend')}
              rows={1}
              autoFocus
            />
            <div className="disc-edit-actions">
              <button type="button" className="disc-icon-btn" style={{ fontSize: 11, padding: '4px 10px', color: 'var(--kr-text-faint)' }} onClick={onEditCancel}>{t('disc.cancel')}</button>
              <button type="button" className="disc-scan-btn" style={{ fontSize: 11, padding: '4px 10px' }} onClick={onEditSubmit} disabled={!editingText.trim()}>
                <Send size={10} /> {t('disc.resend')}
                <span className="text-2xs opacity-50" style={{ marginLeft: 4 }}>{shortcutLabel('modEnter', t)}</span>
              </button>
            </div>
          </div>
        ) : isKronnTool ? (
          // The kronn-tool badge above is the entire content. Skip
          // the markdown render — we don't want a second copy of
          // `[kronn-internal: ...]` rendered as raw text below.
          null
        ) : scopeNote ? (
          <ScopeNoteLine note={scopeNote} />
        ) : fallbackNotice ? (
          <FallbackNoticeLine notice={fallbackNotice} />
        ) : activationCard ? (
          // KT-1490 — the one-click activation of a Quick Exec an agent saved inactive.
          <QuickExecActivationCard card={activationCard} />
        ) : executionContext ? (
          <ThreadCard
            kind="execution-context"
            className="disc-execution-context"
            icon={<KeyRound />}
            title={t('executionVariables.contextAria')}
            meta={<><strong>{executionContext.run_kind}</strong> · {new Date(executionContext.resolved_at).toLocaleString(locale)}</>}
          >
            <div>{executionContext.purged ? t('executionVariables.purged') : t('executionVariables.encryptedMasked')}</div>
            {/* KT-2326 — why the prompt above still reads {{name}}: the value is withheld from the thread, not from the agent. */}
            {!executionContext.purged && <div data-testid="execution-context-masked-note">{t('executionVariables.maskedInMessage')}</div>}
            <ul>
              {executionContext.variables.map(variable => (
                <li key={variable.name}>
                  <code>{variable.name}</code> · {variable.effective_source_ref}
                  {variable.overridden ? ` · ${t('executionVariables.manualOverride')}` : ''}
                  {' · '}
                  <code>{revealedExecutionVariables[variable.name] ?? '••••••'}</code>
                  {!executionContext.purged && (
                    <button
                      type="button"
                      className="disc-icon-btn"
                      aria-label={revealedExecutionVariables[variable.name]
                        ? t('executionVariables.remask', variable.name)
                        : t('executionVariables.revealTemporarily', variable.name)}
                      disabled={revealingExecutionVariable === variable.name}
                      onClick={() => revealedExecutionVariables[variable.name]
                        ? remaskExecutionVariable(variable.name)
                        : void revealExecutionVariable(variable.name)}
                    >
                      {revealingExecutionVariable === variable.name
                        ? <Loader2 size={12} className="spin" />
                        : revealedExecutionVariables[variable.name]
                          ? <EyeOff size={12} />
                          : <Eye size={12} />}
                    </button>
                  )}
                </li>
              ))}
            </ul>
            {executionVariableError && (
              <Notice tone="danger" title={t('executionVariables.revealFailed', executionVariableError.name)}>{executionVariableError.reason}</Notice>
            )}
          </ThreadCard>
        ) : modelError ? (
          <div className="disc-model-error-content" data-testid="disc-model-error-content">
            <p>{modelError.summary}</p>
            {msg.agent_type === 'Ollama' && modelError.kind === 'agent_error'
              && modelError.context && modelError.context.model === msg.model?.trim() && (
              <ContextRaiseControl key={msg.id} context={modelError.context} t={t} />
            )}
            <details>
              <summary>{t('disc.modelErrorDetails')}</summary>
              <pre>{modelError.detail}</pre>
            </details>
          </div>
        ) : isMatrixLastUser && !decodeDone ? (
          // Matrix: render as plain scrambled text for ~700ms before
          // flipping to Markdown. Markdown parse is skipped during
          // decode — fewer re-renders through ReactMarkdown.
          <div className="matrix-text" data-decoding="true" style={{ whiteSpace: 'pre-wrap' }}>
            <MatrixText text={shownContent} />
          </div>
        ) : (
          (() => {
            // 0.8.5 — split off the optional Kronn-internal seed payload
            // BEFORE we strip the KRONN:* signals. The seed itself may
            // contain a signal name inside instructions ("emit KRONN:QP_IMPROVED"),
            // and stripping those would corrupt the agent prompt. Splitting first
            // keeps the agent-bound full content intact in the DB while the UI
            // only renders the visible prefix.
            const { visible, seed } = splitMessageSeed(shownContent);
            const cleaned = visible.replace(/KRONN:(BRIEFING_COMPLETE|VALIDATION_COMPLETE|BOOTSTRAP_COMPLETE|WORKFLOW_READY|REPO_READY|ARCHITECTURE_READY|PLAN_READY|STRUCTURE_READY|ISSUES_READY|ISSUES_CREATED|QP_IMPROVED|BUNDLE_READY|CHAIN_QP:[0-9a-fA-F-]+)/gi, '').trim();
            if (isOrchestrator) {
              return (
                <div className="disc-msg-orchestrator-content">
                  <ImportantMessageCard
                    discussionId={cardsDiscussionId}
                    sourceMessageId={msg.id}
                    serverEventOnly
                  />
                  {!orchestratorOpen && (
                    <p className="disc-msg-orchestrator-preview">{orchestratorPreview}</p>
                  )}
                  {orchestratorOpen && (
                    <MentionDiscussionAgentContext.Provider value={defaultAgent}>
                      <MentionAwareMessageBody
                        content={cleaned}
                        discussionId={cardsDiscussionId}
                        // A card finds its durable row by this message's id.
                        sourceMessageId={msg.id}
                        sourceMessageKind={msg.kind}
                        onOpenSettingsSection={openSettingsSection}
                      />
                    </MentionDiscussionAgentContext.Provider>
                  )}
                  {/* KT-1683 — the execution's controls stay where its review is asked, folded or not. */}
                  {cardsDiscussionId && decisionExecution && (
                    <ExecutionDecisionBar discussionId={cardsDiscussionId} executionId={decisionExecution} />
                  )}
                </div>
              );
            }
            // KT-251 — a salvaged fragment is folded behind a toggle. Two
            // half-answers next to a real one read as several agents replying,
            // which is what a user reported. Folded and NOT hidden: the fragment
            // is real history and may hold reasoning the retry never repeated.
            if (isFragment && !fragmentOpen) {
              return (
                <button
                  type="button"
                  className="disc-icon-btn disc-msg-fragment-toggle"
                  onClick={() => setFragmentOpen(true)}
                  aria-expanded={false}
                >
                  ▸ {t('disc.interruptedFragment')}
                </button>
              );
            }
            return (
              <>
                {isFragment && (
                  <button
                    type="button"
                    className="disc-icon-btn disc-msg-fragment-toggle"
                    onClick={() => setFragmentOpen(false)}
                    aria-expanded
                  >
                    ▾ {t('disc.interruptedFragment')}
                  </button>
                )}
                {isUser || msg.role === 'Agent'
                  ? (
                      <MentionDiscussionAgentContext.Provider value={defaultAgent}>
                        <MentionAwareMessageBody
                          content={cleaned}
                          discussionId={cardsDiscussionId}
                          // The durable id of THIS message, whoever wrote it.
                          // It used to be handed over only for `Agent`, which
                          // was true while an agent was the only thing that
                          // could publish a durable fence. Since KT-619 a human
                          // publishes an important card from the composer — on
                          // a `User` message — and with `undefined` here the
                          // card could never find its own row: the bar counted
                          // it while the bubble right underneath said it had
                          // been refused.
                          sourceMessageId={msg.id}
                          sources={lint?.sources}
                          onOpenSettingsSection={openSettingsSection}
                        />
                      </MentionDiscussionAgentContext.Provider>
                    )
                  : (
                    <MessageBody
                      content={cleaned}
                      discussionId={cardsDiscussionId}
                      sources={lint?.sources}
                      onOpenSettingsSection={openSettingsSection}
                    />
                  )}
                {seed && <KronnSeedToggle seed={seed} t={t} />}
              </>
            );
          })()
        )}
        </div>
  );
  const named = (names: readonly string[]) => names.map(name => name || t('disc.deletedContact')).join(', ');
  // The members neither line above names, for the generic hint.
  const refusedTo = [...undeliveredTo];
  for (const name of [...notStoredBy, ...unknownRefusalBy]) {
    const at = refusedTo.indexOf(name);
    if (at >= 0) refusedTo.splice(at, 1);
  }
  const trail = (
        <>
        {undeliveredTo.length > 0 && (
          <div className="disc-msg-undelivered" role="status" data-testid="message-undelivered">
            <AlertTriangle size={11} aria-hidden="true" />
            <span>
              <strong>{t('disc.notDelivered', named(undeliveredTo))}</strong>
              {/* KT-2409 — a member whose Kronn could not save it gets it if it is sent again. */}
              {notStoredBy.length > 0 && <small>{t('disc.notDeliveredHintNotStored', named(notStoredBy))}</small>}
              {unknownRefusalBy.length > 0 && <small>{t('disc.notDeliveredHintUnknown', named(unknownRefusalBy))}</small>}
              {refusedTo.length > 0 && <small>{undeliveredHint ?? t('disc.notDeliveredHint', named(refusedTo))}</small>}
            </span>
          </div>
        )}
        {((attachments?.length ?? 0) > 0 || fileOpenRequest) && discussionId && (
          <MessageAttachments
            openRequest={fileOpenRequest}
            files={attachments ?? []}
            discussionId={discussionId}
            t={t}
            carouselScope={discussionMedia}
          />
        )}
        {/* F15+ — federated file announced but not yet fetched/linked. Shows
         *  while the peer downloads the binary, replaced by the real attachment
         *  once the `file_attached{pending:false}` event lands + reload. */}
        {pendingAttachment && (!attachments || attachments.length === 0) && (
          <div className="disc-msg-attachment-pending" style={{ opacity: 0.7, fontSize: 'var(--kr-fs-xs)', marginTop: 4 }}>
            📎 {t('disc.attachmentDownloading')}
          </div>
        )}
        {msg.role === 'Agent' && onActionChanged && onOpenActionDiscussion && actions.map(action => (
          <DiscussionActionCard
            key={action.id}
            action={action}
            onChanged={onActionChanged}
            onOpenDiscussion={onOpenActionDiscussion}
          />
        ))}
        {strayToolList && (
          // Recovered from the prose, not from a tool record: these calls were
          // never persisted as such, so this is all that is known about them —
          // the names, in order. New replies get the real tool group instead.
          <div className="disc-stray-tools" title={t('disc.strayTools')}>
            <Wrench size={9} />
            {strayToolList.map((tool, index) => (
              <span key={`${tool.name}-${index}`} className="disc-stray-tool">
                {tool.name}{tool.count > 1 ? ` ×${tool.count}` : ''}
              </span>
            ))}
          </div>
        )}
        {/* Only a failed turn: an answer that talks about a login is not a missing key. */}
        {!modelError && !isUser && (msg.kind === 'failure' || RE_AGENT_EXIT_ERROR.test(msg.content)) && RE_AUTH_ERROR.test(msg.content) && (
          <div className="disc-auth-error-cta">
            <button className="disc-scan-btn" style={{ fontSize: 11, padding: '5px 12px' }} {...newTabClickProps(PAGE_PATHS.settings)} onClick={() => onNavigate('settings')}>
              <Key size={11} /> {t('disc.overrideKey')}
            </button>
            <span className="disc-auth-error-hint">{t('disc.orCheckAgent')}</span>
          </div>
        )}
        {RE_PARTIAL_RESPONSE.test(msg.content) && (
          <div className="disc-auth-error-cta">
            <button className="disc-scan-btn" style={{ fontSize: 11, padding: '5px 12px', borderColor: 'rgba(var(--kr-warning-amber-rgb), 0.3)', background: 'rgba(var(--kr-warning-amber-rgb), 0.08)', color: 'var(--kr-warning-amber)' }} {...newTabClickProps(settingsSectionPath('settings-server'))} onClick={() => onNavigate('settings', { scrollTo: 'settings-server' })}>
              <Settings size={11} /> {t('disc.editTimeout')}
            </button>
          </div>
        )}
        {modelError && msg.agent_type && (
          <div className="disc-auth-error-cta">
            {retryDispatchId && !modelError.retried && onRetryAgentDispatch && (
              <>
                <button
                  className="disc-scan-btn"
                  data-testid="retry-agent-dispatch"
                  style={{ fontSize: 11, padding: '5px 12px' }}
                  onClick={() => {
                    if ('tool_rounds' in modelError && Number(modelError.tool_rounds) > 0) {
                      setConfirmRetryId(retryDispatchId);
                    } else {
                      onRetryAgentDispatch(retryDispatchId, errorAgentType);
                    }
                  }}
                >
                  <RotateCcw size={11} />
                  {t('disc.retryAgent', AGENT_LABELS[msg.agent_type] ?? msg.agent_type)}
                </button>
                {confirmRetryId === retryDispatchId && (
                  <ConfirmDialog
                    open
                    title={t('disc.retryAfterToolsTitle')}
                    message={t('disc.retryAfterToolsWarning')}
                    confirmLabel={t('disc.retryAfterToolsConfirm')}
                    onCancel={() => setConfirmRetryId(null)}
                    onConfirm={() => {
                      setConfirmRetryId(null);
                      onRetryAgentDispatch(retryDispatchId, errorAgentType);
                    }}
                  />
                )}
              </>
            )}
            {retryDispatchId && modelError.retried && (
              <span className="disc-auth-error-hint">{t('disc.agentRetryQueued')}</span>
            )}
            {modelError.model_change && <button
              className="disc-scan-btn"
              style={{ fontSize: 11, padding: '5px 12px' }}
              // A new tab gets the section's address; the tier to point at is
              // an arrival intent, which only this tab can carry.
              {...newTabClickProps(settingsSectionPath('settings-agent-config'))}
              onClick={() => {
                // The agent and tier travel with the navigation: Configuration
                // unfolds that agent's card and points at the tier's picker.
                onNavigate('settings', {
                  scrollTo: 'settings-agent-config',
                  modelTier: msg.agent_type ? { agentType: msg.agent_type, tier: modelError.tier } : undefined,
                });
              }}
            >
              <Settings size={11} />
              {t('disc.changeTierModel', t(`disc.tier.${modelError.tier}`))}
            </button>}
            {modelError.status !== null && (
              <span className="disc-auth-error-hint">
                {t('disc.modelErrorHint', modelError.status)}
              </span>
            )}
          </div>
        )}
        {/* 0.8.3 — End-of-validation CTA. When the agent emits
            KRONN:VALIDATION_COMPLETE in a project-bound discussion,
            surface a one-click jump to the TD index. Pattern: same
            as the auth-error / timeout CTAs above (button below the
            bubble, before the footer). `onNavigate` lands on the
            project's own address, so no extra plumbing is needed. */}
        {projectId && endsWithValidationSignal(msg.content) && (
          <div className="disc-auth-error-cta">
            <button
              className="disc-scan-btn"
              style={{ fontSize: 11, padding: '5px 12px' }}
              onClick={() => {
                // 0.8.3 (#314) — deep-link directly to the tech-debt folder.
                // Pre-fix the CTA only navigated to the project and the
                // user landed on the AI Context tab but had to manually
                // expand + click into docs/tech-debt/.
                // The project's docs view, on the tech-debt folder: a single
                // click takes the user from "validation finished" to
                // "looking at the TDs".
                onNavigate('projects', { projectId, projectAt: { view: 'docs', folder: 'docs/tech-debt' } });
              }}
            >
              <ShieldCheck size={11} /> {t('audit.viewTechDebtsAfterValidation')}
            </button>
          </div>
        )}
        {/* KRONN:CHAIN_QP:<id> — agent proposes a QP hand-off (e.g. triage →
            apply-framing). One click launches the QP in THIS discussion; the
            human click IS the gate, so no auto-fire. Disabled mid-stream so
            the launch can't race the in-flight turn. */}
        {chainQp && onLaunchQp && (
          <div className="disc-auth-error-cta">
            <button
              className="disc-scan-btn"
              style={{ fontSize: 11, padding: '5px 12px' }}
              disabled={sending}
              onClick={() => onLaunchQp(chainQp)}
            >
              <Zap size={11} /> {t('disc.launchProposedQp', `${chainQp.icon ?? '⚡'} ${chainQp.name}`)}
            </button>
          </div>
        )}
        {inertMentions.length > 0 && (
          <p className="disc-msg-inert-mentions" role="note" data-testid="message-inert-mentions">
            <Info size={10} aria-hidden="true" />
            <span>
              {inertMentions.map(mention => t(
                mention.reason === 'scheduled' ? 'disc.inertMentionScheduled' : 'disc.inertMentionProse',
                triggerOf(mention.agent),
              )).join(' · ')}
            </span>
          </p>
        )}
        </>
  );
  // KT-2440 — report only what is attached to this completed reply. An
  // acknowledgement alone proves neither execution nor failure.
  const noRecordedCall = msg.role === 'Agent' && msg.agent_type === 'Ollama'
    && msg.channel === 'main' && (msg.kind ?? 'standard') === 'standard'
    && msg.reply_to_message_id && msg.duration_ms != null && !msg.recovered_partial
    && !msg.source_msg_id && !props.toolMessages?.length && !strayToolList;
  const footerInfo = (
          <>
            {msg.tokens_used > 0 && <span className="disc-msg-token-count">{msg.tokens_used.toLocaleString(locale)} tok</span>}
            {/* KT-190 — a joined CLI's spend cannot be cut per message: between
                two room messages it also reads files, runs tests, and may answer
                in another room. So this is the SESSION's running total at this
                point, labelled as such and never rendered where a per-message
                cost goes. Kronn never spawned that CLI, so `tokens_used` above
                stays 0 for it — the two are different facts, not two formats. */}
            {typeof msg.session_tokens_at_message === 'number'
              && msg.session_tokens_at_message > 0 && (
              <span
                className="disc-msg-session-tokens"
                title={t('disc.sessionTotalTitle')}
              >
                {t('disc.sessionTotal', msg.session_tokens_at_message.toLocaleString(locale))}
              </span>
            )}
            {msg.auth_mode && <span className="disc-msg-auth-mode" data-mode={msg.auth_mode === 'override' ? 'override' : 'local'}>{msg.auth_mode === 'override' ? t('disc.authApiKey') : t('disc.authLocal')}</span>}
            {noRecordedCall && <span className="disc-msg-tool-evidence">{t('disc.noRecordedToolCall')}</span>}
            {durationLabel && <span className="disc-msg-duration"><Clock size={8} /> {durationLabel}</span>}
            {msg.role === 'Agent' && lintSeverity && lint && (
              <button
                type="button"
                className="disc-msg-lint-pill"
                data-severity={lintSeverity}
                onClick={() => setShowLint(v => !v)}
                aria-expanded={showLint}
                aria-controls={`lint-detail-${msg.id}`}
                title={t(lintSeverity === 'verified'
                  ? 'disc.lintPillHintVerified'
                  : lintSeverity === 'lane' ? 'disc.lintPillHintLane' : 'disc.lintPillHint')}
                data-testid="lint-pill"
              >
                {lintSeverity === 'verified'
                  ? <Check size={8} />
                  : lintSeverity === 'lane' ? <GitBranch size={8} /> : <AlertTriangle size={8} />}{' '}
                {lintSeverity === 'fabricated'
                  ? <>{tp('disc.lintFabricated', lint.fabricated_count)}</>
                  : lintSeverity === 'unsourced'
                    ? <>{tp('disc.lintUnsourced', lint.unsourced_count)}</>
                    : lintSeverity === 'unverified'
                      ? <>{tp('disc.lintUnverified', unverifiedCount)}</>
                      : lintSeverity === 'unchecked'
                        ? <>{tp('disc.lintUnverifiable', unverifiableCount)}</>
                        : lintSeverity === 'lane'
                          ? <>{laneCount} {t('disc.lintLane')}</>
                          : <>{tp('disc.lintVerified', verifiedCount)}</>}
              </button>
            )}
            {/* When the headline pill is a WARNING but the reply also has
                verified citations, show the verified count alongside so the
                footer never hides the good news (e.g. "1 sans source" + "14
                vérifiée(s)"). Both chips open the same detail drawer. */}
            {msg.role === 'Agent' && lint && lintSeverity && lintSeverity !== 'verified' && verifiedCount > 0 && (
              <button
                type="button"
                className="disc-msg-lint-pill"
                data-severity="verified"
                onClick={() => setShowLint(v => !v)}
                aria-expanded={showLint}
                aria-controls={`lint-detail-${msg.id}`}
                title={t('disc.lintPillHintVerified')}
                data-testid="lint-pill-verified"
              >
                <Check size={8} /> {tp('disc.lintVerified', verifiedCount)}
              </button>
            )}
            {msg.role === 'Agent' && lint && lintSeverity && lintSeverity !== 'lane' && laneCount > 0 && (
              <button
                type="button"
                className="disc-msg-lint-pill"
                data-severity="lane"
                onClick={() => setShowLint(v => !v)}
                aria-expanded={showLint}
                aria-controls={`lint-detail-${msg.id}`}
                title={t('disc.lintPillHintLane')}
                data-testid="lint-pill-lane"
              >
                <GitBranch size={8} /> {laneCount} {t('disc.lintLane')}
              </button>
            )}
            {msg.role === 'Agent' && turnAccess?.level === 'full' && (
              <span className="disc-full-access-badge" data-testid="msg-access-badge" data-migrated={turnAccess.migrated || undefined}>
                <AlertTriangle size={8} /> {turnAccess.migrated ? t('access.agent.migrated') : t('trust.level.full')}
              </span>
            )}
            {/* KT-1871 — the model is written once, in the header; the icon is
                the header's, from MODEL_TIER_ICONS. */}
            {msg.role === 'Agent' && msg.model_tier && (
              <span className="disc-model-tier-badge" data-tier={msg.model_tier}>
                {messageTier && <span aria-hidden="true">{MODEL_TIER_ICONS[messageTier]} </span>}
                {t(`disc.tier.${msg.model_tier}`)}
              </span>
            )}
            {replies.filter(reply => reply.role !== 'System').map(reply => {
              const agentMention = reply.agent_type
                ? AGENT_MENTIONS.find(mention => mention.type === reply.agent_type)?.trigger
                : null;
              const humanMention = reply.author_pseudo
                ? `@${reply.author_pseudo.replace(/^@/, '')}`
                : '@user';
              const author = agentMention ?? humanMention;
              const excerpt = stripAgentHandoff(reply.content).replace(/\s+/g, ' ').trim();
              return (
                <button
                  key={reply.id}
                  type="button"
                  className="disc-reply-backlink"
                  onClick={() => onReplyNavigate?.(reply.id)}
                  disabled={!onReplyNavigate}
                  title={t('disc.openReply', excerpt.slice(0, 120))}
                >
                  <Check size={8} aria-hidden="true" />
                  {t('disc.repliedBy', author)}
                </button>
              );
            })}
          </>
  );
  // KT-1902 — one place per action, in one order: Reply, Copy, Edit or Retry,
  // Delete (listening sits with Copy). What does not apply is left out.
  const ttsLabel = t(isTtsActive && tts === 'loading'
    ? 'disc.tts.loading'
    : isTtsActive && tts === 'playing'
      ? 'disc.tts.pause'
      : isTtsActive && tts === 'paused' ? 'disc.tts.resume' : 'disc.tts.read');
  const messageActions: MessageActionSet = isEditing ? {} : {
    reply: msg.role !== 'System' && onReply ? {
      label: t('disc.reply'),
      icon: <Reply />,
      onSelect: () => onReply(msg),
      className: 'disc-reply-action',
    } : undefined,
    copy: {
      label: t('disc.copyMessage'),
      icon: isCopied ? <Check /> : <Copy />,
      onSelect: () => onCopy(msg.id, visibleContent),
      className: 'disc-copy-btn',
      state: isCopied ? 'copied' : undefined,
    },
    listen: msg.role === 'Agent' ? {
      label: ttsLabel,
      icon: isTtsActive && tts === 'loading'
        ? <Loader2 className="spin" />
        : isTtsActive && tts === 'playing' ? <Pause /> : <Play />,
      onSelect: () => onTts(msg.id, visibleContent, language),
      className: 'disc-tts-btn',
    } : undefined,
    edit: !sending && isLastUser && !isOrchestrator && !fromPeer && !originUnknown ? {
      label: t('disc.editResend'),
      icon: <Pencil />,
      onSelect: () => onEditStart(msg.id, visibleContent),
    } : undefined,
    retry: !sending && isLastAgent ? {
      label: t('disc.retryResponse'),
      icon: <RotateCcw />,
      onSelect: onRetry,
    } : undefined,
    delete: onDelete ? {
      label: t('disc.deleteMessage'),
      icon: isDeleting ? <Loader2 className="spin" /> : <Trash2 />,
      onSelect: () => onDelete(msg),
      disabled: isDeleting || sending,
      className: 'disc-delete-message-action',
    } : undefined,
  };
  const after = (
        <>
        {/* KT-1401 — a `kronn-question` fence Kronn could not record: said
            plainly, always visible, so it is never read as a card to answer. */}
        {msg.role === 'Agent' && lint?.invalid_cards?.map((card, i) => (
          <div
            key={`invalid-card-${i}`}
            className="disc-msg-invalid-card"
            role="alert"
            data-testid="invalid-card-notice"
          >
            <AlertTriangle size={12} />{' '}
            {t('disc.invalidCard', card.key ? `${card.key} — ${card.reason}` : card.reason)}
          </div>
        ))}
        {showLint && lint && (
          <div className="disc-msg-lint-detail" data-severity={lintSeverity} id={`lint-detail-${msg.id}`} data-testid="lint-detail">
            {lint.sources.some(s => s.status !== 'verified' && s.status !== 'unchecked') && (
              <div className="disc-lint-group">
                <div className="disc-lint-group-title">{t('disc.lintSourcesTitle')}</div>
                {lint.sources
                  .filter(s => s.status !== 'verified' && s.status !== 'unchecked')
                  .map((s, i) => (
                    <div key={`src-${i}`} className="disc-lint-item" data-status={s.status}>
                      <code>{s.raw}</code> — {s.detail}
                    </div>
                  ))}
              </div>
            )}
            {/* Inline anchors the agent emitted that did NOT resolve — honest
                "couldn't verify" (typo? cross-repo? wrong line?), distinct from
                the red "fabricated" formal citations above. Status is
                'unchecked' so they stay out of the red bucket; we surface them
                by their detail marker. */}
            {lint.sources.some(s => s.status === 'unchecked' && s.detail.includes("couldn't verify")) && (
              <div className="disc-lint-group" data-testid="lint-unverified-group">
                <div className="disc-lint-group-title">{t('disc.lintUnverifiedTitle')}</div>
                {lint.sources
                  .filter(s => s.status === 'unchecked' && s.detail.includes("couldn't verify"))
                  .map((s, i) => (
                    <div key={`unv-${i}`} className="disc-lint-item" data-status="unverified">
                      <code>{s.raw}</code> — {s.detail}
                    </div>
                  ))}
              </div>
            )}
            {/* Positive list — every source that resolved on disk, so the user
                can audit *what* was verified. Shown whenever there's ≥1, even
                on a mixed (e.g. unverified-severity) report. */}
            {verifiedCount > 0 && (
              <div className="disc-lint-group" data-testid="lint-verified-group">
                <div className="disc-lint-group-title">{t('disc.lintVerifiedTitle')}</div>
                {lint.sources
                  .filter(isCheckoutVerified)
                  .map((s, i) => (
                    <div key={`vsrc-${i}`} className="disc-lint-item" data-status="verified">
                      <code>{s.raw}</code> — {s.detail}
                    </div>
                  ))}
              </div>
            )}
            {laneCount > 0 && (
              <div className="disc-lint-group" data-testid="lint-lane-group">
                <div className="disc-lint-group-title">{t('disc.lintLaneTitle')}</div>
                {lint.sources
                  .filter(isLaneVerified)
                  .map((s, i) => (
                    <div key={`lane-${i}`} className="disc-lint-item" data-status="lane">
                      <code>{s.raw}</code>{' '}
                      <span className="disc-lint-lane-tag">{t('disc.srcOrigin.laneTag', laneOf(s) ?? '')}</span>
                      {' — '}{s.detail}
                    </div>
                  ))}
              </div>
            )}
            {lint.flagged_spans.length > 0 && (
              <div className="disc-lint-group">
                <div className="disc-lint-group-title">{t('disc.lintUnsourcedTitle')}</div>
                {lint.flagged_spans.map((sp, i) => (
                  <div key={`span-${i}`} className="disc-lint-item">“{sp.text}”</div>
                ))}
              </div>
            )}
            {/* Sources that can't be machine-checked (URL / user-confirmed /
                inferred / commit / hypothesis). Listed honestly so the user
                sees "what couldn't be tested" — Option B, never hidden. */}
            {lint.sources.some(s => s.status === 'unchecked' && !s.detail.includes("couldn't verify")) && (
              <div className="disc-lint-group" data-testid="lint-unverifiable-group">
                <div className="disc-lint-group-title">{t('disc.lintUnverifiableTitle')}</div>
                {lint.sources
                  .filter(s => s.status === 'unchecked' && !s.detail.includes("couldn't verify"))
                  .map((s, i) => (
                    <div key={`unc-${i}`} className="disc-lint-item" data-status="unchecked">
                      <code>{s.raw}</code> — {s.detail}
                    </div>
                  ))}
              </div>
            )}
            <div className="disc-lint-caveat">{t('disc.lintCaveat')}</div>
          </div>
        )}
        {props.toolMessages && (
          <ToolCallsGroup messages={props.toolMessages} targetMessageId={props.toolSearchTarget} t={t} />
        )}
        </>
  );

  return (
    <MessageFileLinkContext.Provider value={fileLinkContext}>
      {/* KT-58 — `data-target-agent` carries the message's durable dispatch
       *  target, so CSS can single out the mention actually awaiting a reply
       *  instead of giving every mention the same weight. */}
      <Message
        variant={variant}
        tone={tone}
        rowProps={{
          'data-target-agent': msg.target_agent ?? undefined,
          'data-message-id': msg.id,
          'data-search-current': isSearchCurrent || undefined,
          'data-origin': fromPeer ? 'peer' : undefined,
        }}
        bubbleClassName={isOrchestrator ? 'disc-msg-bubble-full' : undefined}
        bubbleStyle={msg.role === 'Agent'
          ? { borderLeftColor: externalAgentBorderColor ?? agentColor(agentType, mentionColors) }
          : undefined}
        editing={isEditing}
        header={header}
        headerActions={headerActions}
        time={{ label: formattedTime, dateTime: msg.timestamp }}
        lead={lead}
        trail={trail}
        footerInfo={footerInfo}
        actions={messageActions}
        // A search hit or a jump to this message unfolds it; a message being
        // edited, an orchestrator notice (its own toggle) or one carrying a
        // card to decide on never folds.
        fold={{
          id: msg.id,
          reveal: isSearchCurrent === true,
          disabled: isEditing || isOrchestrator || carriesCard,
        }}
        after={after}
      >
        {body}
      </Message>
    </MessageFileLinkContext.Provider>
  );
});

/// A `[src: url: https://…]` marker is torn in three by the markdown
/// autolinker: the opener, an `<a>`, and the closing bracket. Put back
/// together it is one marker again — otherwise the only citations that stay
/// unreadable are the ones that name a source outside the code.
function joinAutolinkedMarkers(nodes: ReactNode[]): ReactNode[] {
  const OPENER = /\[src:[ \t]*[^\][\n]*$/;
  const rest = [...nodes];
  const joined: ReactNode[] = [];
  for (let index = 0; index < rest.length; index += 1) {
    const node = rest[index];
    const link = rest[index + 1] as { props?: { href?: string } } | undefined;
    const tail = rest[index + 2];
    if (
      typeof node === 'string' && OPENER.test(node)
      && typeof link?.props?.href === 'string'
      && typeof tail === 'string' && tail.startsWith(']')
    ) {
      joined.push(`${node}${link.props.href}]`);
      // The bracket is consumed with the link; the rest of that run can open
      // the next marker (one text node since mdast-util-gfm-autolink-literal 2.1).
      rest[index + 2] = tail.slice(1);
      index += 1;
      continue;
    }
    joined.push(node);
  }
  return joined;
}

/// Replace every `[src: …]` marker inside a run of rendered children with a
/// chip. Only string children are touched: anything ReactMarkdown already
/// turned into an element — a link, code, emphasis — is left exactly as it is.
function withSourceChips(children: ReactNode, sources?: SourceCheck[]): ReactNode {
  const nodes = joinAutolinkedMarkers(Array.isArray(children) ? children : [children]);
  if (!nodes.some(node => typeof node === 'string' && hasSourceCitation(node))) {
    return children;
  }
  return nodes.map((node, index) => {
    if (typeof node !== 'string' || !hasSourceCitation(node)) return node;
    return splitSourceCitations(node).map((part, partIndex) => (
      'citation' in part
        ? (
          <SourceCitationChip
            key={`${index}-${partIndex}`}
            citation={part.citation}
            sources={sources}
          />
        )
        : <Fragment key={`${index}-${partIndex}`}>{part.text}</Fragment>
    ));
  });
}

// ─── MarkdownContent component ───────────────────────────────────────────────

/** Extract plain text from a DOM node tree (for copy-to-clipboard). */
function extractText(node: HTMLElement): string {
  if (node.tagName === 'TABLE') {
    const rows = Array.from(node.querySelectorAll('tr'));
    return rows.map(row => {
      const cells = Array.from(row.querySelectorAll('th, td'));
      return cells.map(c => c.textContent?.trim() ?? '').join('\t');
    }).join('\n');
  }
  return node.textContent ?? '';
}

/** A table with a named copy button over its corner (tab-separated cells), scrolling sideways in a named region. */
function CopyableTable({ children }: { children: ReactNode }) {
  const { t } = useT();
  const ref = useRef<HTMLDivElement>(null);
  const read = () => {
    const table = ref.current?.querySelector('table');
    return table ? extractText(table) : '';
  };
  return (
    <div ref={ref} className="relative overflow-hidden">
      {/* KT-2051 — a wide table scrolls sideways in its own region instead of splitting words. */}
      <div className="disc-md-table-scroll" role="region" aria-label={t('disc.table.region')} tabIndex={0}>
        {children}
      </div>
      <CopyButton label={t('disc.table.copy')} getText={read} size="sm" className="disc-copyable-block-btn" />
    </div>
  );
}

/** The source text of react-markdown's `<code>` child of a `<pre>`. */
function fencedCode(children: ReactNode): { language: string | null; code: string } {
  const child = Array.isArray(children) ? children[0] : children;
  const props = (child as { props?: { className?: string; children?: ReactNode } } | undefined)?.props;
  const raw = props?.children;
  const code = Array.isArray(raw) ? raw.join('') : String(raw ?? '');
  return { language: languageOfClass(props?.className), code: code.replace(/\n$/, '') };
}

// react-markdown's component override prop type is essentially
// `{ children?: ReactNode; ...HTMLAttributes }` with a few extras the
// remark plugins inject (node, index, etc.). We don't need them — only
// `children`, `href` and `className` — so a narrow shape is enough and
// avoids 16 `any`s.
type MdProps = {
  children?: ReactNode;
  className?: string | undefined;
  href?: string | undefined;
};

function UserMentionChip() {
  // Show WHO is addressed: the configured Kronn pseudo and Gravatar. Falling
  // back to the canonical "@user" label keeps the chip meaningful on an
  // instance where no identity was set.
  const { pseudo, avatarEmail } = useLocalIdentity();
  return (
    <span
      className="disc-user-mention-chip"
      data-mention="user"
      title={pseudo ?? undefined}
    >
      <GravatarAvatar
        email={avatarEmail}
        size={20}
        className="disc-user-mention-avatar"
        fallback={<User size={10} aria-hidden="true" />}
      />
      {pseudo ? `@${pseudo}` : USER_MENTION_TRIGGER}
    </span>
  );
}

function MarkdownLink({ href, children: text }: MdProps) {
  const children = <LinkText>{text}</LinkText>;
  const { mentionColors } = useLocalIdentity();
  const { t } = useT();
  const discussionAgent = useContext(MentionDiscussionAgentContext);
  const fileLinks = useContext(MessageFileLinkContext);
  if (href === USER_MENTION_URL) {
    return <UserMentionChip />;
  }
  const questionAddress = questionAddressOf(href);
  if (questionAddress) return <QuestionAddressLink address={questionAddress}>{children}</QuestionAddressLink>;
  if (href === '#kronn-all') {
    return (
      <span className="disc-agent-mention-chip disc-all-mention-chip">
        <Users size={10} aria-hidden="true" />
        {children}
      </span>
    );
  }
  const encodedAgent = href?.startsWith('#kronn-agent-')
    ? href.slice('#kronn-agent-'.length)
    : null;
  const agentType = encodedAgent
    ? encodedAgent.replace(/-cli$/, '') as AgentType
    : null;
  const mention = agentType
    ? AGENT_MENTIONS.find(candidate => candidate.type === agentType)
    : null;
  if (mention) {
    const color = agentColor(mention.type, mentionColors);
    const textColor = agentTextColor(mention.type, mentionColors);
    const isCli = encodedAgent?.endsWith('-cli') ?? false;
    const identityKind = !isCli && discussionAgent
      ? t(mention.type === discussionAgent
          ? 'disc.targetDiscussionAgent'
          : 'disc.targetPunctualAgent')
      : null;
    return (
      <span
        className="disc-agent-mention-chip"
        data-agent={mention.type}
        style={{ color: textColor, borderColor: color, backgroundColor: `${color}18` }}
      >
        <Cpu size={10} aria-hidden="true" />
        {children}
        {identityKind && (
          <span className="disc-agent-mention-kind"> · {identityKind}</span>
        )}
      </span>
    );
  }
  const refusal = href ? unavailableFileReason(href) : undefined;
  if (refusal) return <span className="disc-md-file-link disc-md-file-link--unavailable" title={t(`disc.localFile.reason.${refusal}`)}>{children}</span>;
  const kind = linkKind(href);
  if (href && (kind === 'local' || kind === 'project')) {
    return (
      <FileLink
        href={href}
        kind={kind}
        attachment={attachmentForLink(href, fileLinks.attachments)}
        onOpenProjectFile={fileLinks.onOpenProjectFile}
        projectFilePath={fileLinks.projectFilePath}
        onOpenAttachment={fileLinks.onOpenAttachment}
      >
        {children}
      </FileLink>
    );
  }
  return <a href={href} target="_blank" rel="noopener noreferrer">{children}</a>;
}

// A path on the agent's machine means nothing to the browser: open the
// attachment it names, or say plainly that the file is not here.
function FileLink({ href, kind, attachment, onOpenProjectFile, projectFilePath, onOpenAttachment, children }: {
  href: string;
  kind: 'local' | 'project';
  attachment: ContextFile | undefined;
  onOpenProjectFile?: MessageFileLinkContextValue['onOpenProjectFile'];
  projectFilePath?: MessageFileLinkContextValue['projectFilePath'];
  onOpenAttachment: MessageFileLinkContextValue['onOpenAttachment'];
  children?: MdProps['children'];
}) {
  const { t } = useT();
  const [missingHref, setMissingHref] = useState<string | null>(null);
  const opening = useRef(false);
  if (missingHref === href) return <span className="disc-md-file-link disc-md-file-link--unavailable" title={t('disc.localFile.reason.missing')}>{children}</span>;
  if (!attachment && kind === 'project' && onOpenProjectFile) {
    const { path, line } = projectFileTarget(href);
    return (
      <span className="disc-md-file-link disc-md-file-link--project" data-local-path={href}>
        <FileText size={11} aria-hidden="true" />
        {children}
        <button
          type="button"
          className="disc-md-file-link-open"
          title={t('disc.localFile.openInProject')}
          aria-label={t('disc.localFile.openInProject')}
          {...newTabClickProps(projectFilePath?.(path, line))}
          onClick={() => {
            if (opening.current) return;
            opening.current = true;
            void Promise.resolve(onOpenProjectFile(path, line)).then(found => {
              if (found === false) setMissingHref(href);
            }).catch(() => setMissingHref(href)).finally(() => { opening.current = false; });
          }}
        >
          <ArrowUpRight size={11} aria-hidden="true" />
        </button>
      </span>
    );
  }
  if (!attachment) {
    const reason = kind === 'project' ? 'disc.localFile.projectPath' : 'disc.localFile.notAttached';
    return (
      <span className="disc-md-file-link disc-md-file-link--unavailable" title={t(reason, href)} data-local-path={href}>
        <FileText size={11} aria-hidden="true" />
        {children}
      </span>
    );
  }
  const open = async () => {
    if (opening.current) return;
    if (onOpenAttachment && isPreviewableAttachment(attachment)) {
      onOpenAttachment(attachment);
      return;
    }
    opening.current = true;
    try {
      const blob = await discussionsApi.contextFileBlob(attachment.discussion_id, attachment.id);
      const url = URL.createObjectURL(blob);
      if (isPreviewableAttachment(attachment)) {
        window.open(url, '_blank', 'noopener,noreferrer');
      } else {
        // An archive opened in a tab would download under a random blob name.
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = attachment.filename;
        anchor.click();
      }
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    } catch {
      setMissingHref(href);
    } finally {
      opening.current = false;
    }
  };
  return (
    <button
      type="button"
      className="disc-md-file-link"
      title={t('disc.localFile.open', attachment.filename)}
      onClick={() => { void open(); }}
    >
      <Paperclip size={11} aria-hidden="true" />
      {children}
    </button>
  );
}

function MarkdownFileImage({ src, alt }: { src?: string | undefined; alt?: string | undefined }) {
  const links = useContext(MessageFileLinkContext);
  const { t } = useT();
  const file = src ? attachmentForLink(src, links.attachments) : undefined;
  const fileId = file?.id;
  const fileDiscussionId = file?.discussion_id;
  const [loaded, setLoaded] = useState<{ id: string; url: string } | null>(null);
  useEffect(() => {
    if (!fileId || !fileDiscussionId) return;
    let cancelled = false;
    let url: string | undefined;
    void discussionsApi.contextFileBlob(fileDiscussionId, fileId).then(blob => {
      if (cancelled) return;
      url = URL.createObjectURL(blob);
      setLoaded({ id: fileId, url });
    }).catch(() => { /* Keep the unavailable chip. */ });
    return () => { cancelled = true; if (url) URL.revokeObjectURL(url); };
  }, [fileDiscussionId, fileId]);
  const refusal = src ? unavailableFileReason(src) : undefined;
  if (src && linkKind(src) === 'external') return <img src={src} alt={alt ?? ''} loading="lazy" />;
  if (!file || loaded?.id !== file.id) {
    return <span className="disc-md-file-link disc-md-file-link--unavailable" title={t(refusal ? `disc.localFile.reason.${refusal}` : 'disc.localFile.notAttached', src ?? '')}>{alt ?? t('disc.localFile.notAttached', src ?? '')}</span>;
  }
  return <button type="button" className="disc-md-file-link" onClick={() => links.onOpenAttachment?.(file)}><img src={loaded.url} alt={alt ?? file.filename} /></button>;
}

const mdComponents = {
  img: MarkdownFileImage,
  p: ({ children }: MdProps) => <p>{children}</p>,
  h1: ({ children }: MdProps) => <h1>{children}</h1>,
  h2: ({ children }: MdProps) => <h2>{children}</h2>,
  h3: ({ children }: MdProps) => <h3>{children}</h3>,
  ul: ({ children }: MdProps) => <ul>{children}</ul>,
  ol: ({ children }: MdProps) => <ol>{children}</ol>,
  li: ({ children }: MdProps) => <li>{children}</li>,
  code: ({ className, children }: MdProps) => <MessageInlineCode className={className}>{children}</MessageInlineCode>,
  pre: ({ children }: MdProps) => {
    const { language, code } = fencedCode(children);
    return <CodeBlock code={code} language={language} />;
  },
  table: ({ children }: MdProps) => (
    <CopyableTable>
      <table>{children}</table>
    </CopyableTable>
  ),
  th: ({ children }: MdProps) => <th>{children}</th>,
  td: ({ children }: MdProps) => <td>{children}</td>,
  blockquote: ({ children }: MdProps) => <blockquote>{children}</blockquote>,
  hr: () => <hr />,
  a: MarkdownLink,
  strong: ({ children }: MdProps) => <strong>{children}</strong>,
};

// `remark-emoji` transforms GitHub-style shortcodes (`:tada:`) into the
// actual Unicode character during markdown parsing. Messages are stored
// with the shortcode intact — the conversion is purely visual, so agents
// and full-text search still see `tada` in the DB. Keeps the agent prompt
// portable (some CLIs choke on raw multi-byte emoji sequences).
const remarkPluginsList = [remarkGfm, remarkEmoji];
const mentionRemarkPluginsList = [remarkGfm, remarkEmoji, remarkAgentMentions];

/** Above this, a message is NOT sent through ReactMarkdown + remark-gfm +
 *  syntax highlight: those are super-linear in input size and a multi-MB
 *  message blows up the heap and CRASHES the browser tab. (2026-06-23: a
 *  killed Codex run persisted a 2.4 MB stderr/reasoning dump as its reply;
 *  opening that discussion froze then crashed Chrome.) ~200 KB is far above
 *  any normal agent reply (triage replies are < 10 KB) so this only ever
 *  trips on pathological dumps. */
const MAX_MARKDOWN_CHARS = 200_000;
/** How much of an oversized message we render inline as plain text. The rest
 *  is reachable via "copy full message" — plain text is cheap, but we still
 *  cap the DOM so a 50 MB dump can't lag the page either. */
const LARGE_MSG_DISPLAY_CHARS = 100_000;

/** Plain-text fallback for a pathologically large message — no markdown, no
 *  highlight, so it renders instantly instead of crashing the tab. */
const LargeMessageFallback = memo(({ content }: { content: string }) => {
  const { t, locale } = useT();
  const kb = Math.round(content.length / 1024);
  const truncated = content.length > LARGE_MSG_DISPLAY_CHARS;
  const shown = truncated ? content.slice(0, LARGE_MSG_DISPLAY_CHARS) : content;
  return (
    <div className="disc-md">
      <div
        role="note"
        style={{
          display: 'flex', alignItems: 'center', gap: 6,
          fontSize: 11, color: 'var(--kr-text-secondary)',
          background: 'var(--kr-bg-subtle, rgba(128,128,128,0.08))',
          border: '1px solid var(--kr-border-faint)', borderRadius: 4,
          padding: '4px 8px', marginBottom: 6,
        }}
      >
        <AlertTriangle size={12} />
        <span>{t('disc.largeMessage', kb.toLocaleString(locale))}</span>
      </div>
      <pre style={{ whiteSpace: 'pre-wrap', wordBreak: 'break-word', margin: 0 }}>
        {shown}{truncated ? `\n\n${t('disc.largeMessageTruncated')}` : ''}
      </pre>
    </div>
  );
});

interface MessageSourceProps {
  discussionId?: string | undefined;
  sourceMessageId?: string | undefined;
  /** Only Kronn's own (orchestration) messages render its action cards. */
  sourceMessageKind?: MessageKind | undefined;
  /** The backend's citation verdicts. Refreshes must not remount forms. */
  sources?: SourceCheck[] | undefined;
  /** Opens Settings in this tab. The link keeps its address without a callback. */
  onOpenSettingsSection?: ((sectionId: string) => void) | undefined;
}

interface MessageContentProps extends MessageSourceProps {
  content: string;
  agentMentions?: boolean;
}

interface MarkdownRenderContextValue extends MessageSourceProps {
  proposalFenceLines: number[];
  questionFenceLines: number[];
}

// KT-622 — renderer functions are component TYPES, not ordinary callbacks.
// Recreating `pre` on a fresh lint array or streamed text remounts every form
// below it. Keep types stable and deliver changing values through context.
const MarkdownRenderContext = createContext<MarkdownRenderContextValue>({
  proposalFenceLines: [],
  questionFenceLines: [],
});

function MarkdownParagraph({ children }: MdProps) {
  const { sources } = useContext(MarkdownRenderContext);
  return <p>{withSourceChips(children, sources)}</p>;
}

function MarkdownListItem({ children }: MdProps) {
  const { sources } = useContext(MarkdownRenderContext);
  return <li>{withSourceChips(children, sources)}</li>;
}

function parseFenceJson(source: string): unknown {
  try {
    return JSON.parse(source);
  } catch {
    return null;
  }
}

function MarkdownPre({ children, node }: ExtraProps & { children?: ReactNode }) {
  const { discussionId, sourceMessageId, sourceMessageKind, proposalFenceLines, questionFenceLines, onOpenSettingsSection } = useContext(MarkdownRenderContext);
  if (discussionId) {
    // ReactMarkdown supplies <pre><code>…</code></pre>; inspect the child's
    // language class without treating an arbitrary ReactNode as an element.
    const childEl = Array.isArray(children) ? children[0] : children;
    const codeEl = childEl as { props?: { className?: string; children?: ReactNode } } | undefined;
    const className = codeEl?.props?.className ?? '';
    const raw = codeEl?.props?.children;
    const source = Array.isArray(raw) ? raw.join('') : String(raw ?? '');
    if (className.includes('language-mermaid')) {
      return <MermaidDiagram source={source.trim()} />;
    }
    if (className.includes('language-kronn-doc-preview')) {
      return <DocPreview html={source.trim()} discussionId={discussionId} sourceMessageId={sourceMessageId} />;
    }
    if (className.includes('language-kronn-doc-data')) {
      // Parse only data inside try/catch, never JSX. Malformed/unsupported
      // envelopes still fall through to the ordinary copyable code block.
      const parsed = parseFenceJson(source);
      if (parsed && typeof parsed === 'object' && 'format' in parsed) {
        const { format, ...payload } = parsed;
        if (format === 'csv' || format === 'xlsx' || format === 'pptx') {
          return <DocDataExport payload={payload} format={format} discussionId={discussionId} />;
        }
      }
    }
    // Cards read the durable row. A fresh context must update the same card;
    // a different message/fence must not inherit the previous human's draft.
    if (className.includes('language-kronn-question')) {
      const line = node?.position?.start?.line;
      const fenceIndex = line === undefined ? undefined : questionFenceLines.indexOf(line);
      return (
        <DiscussionQuestionCard
          key={JSON.stringify([discussionId, sourceMessageId, fenceIndex])}
          discussionId={discussionId}
          source={source.trim()}
          sourceMessageId={sourceMessageId}
          fenceIndex={fenceIndex !== undefined && fenceIndex >= 0 ? fenceIndex : undefined}
          onOpenSettingsSection={onOpenSettingsSection}
        />
      );
    }
    // KT-2353 — only on the card Kronn posts itself: an agent's fence of the
    // same name stays code.
    if (className.includes('language-kronn-publish') && sourceMessageId?.startsWith('kronn-publish:')
      && sourceMessageKind === 'orchestration') {
      return (
        <PublishCard
          key={JSON.stringify([discussionId, sourceMessageId])}
          discussionId={discussionId}
          cardFingerprint={sourceMessageId.slice(sourceMessageId.lastIndexOf(':') + 1)}
        />
      );
    }
    if (className.includes('language-kronn-important')) {
      return (
        <ImportantMessageCard
          key={JSON.stringify([discussionId, sourceMessageId])}
          discussionId={discussionId}
          sourceMessageId={sourceMessageId}
        />
      );
    }
    if (className.includes('language-kronn-plan-action')) {
      const proposal = parsePlanningProposal(parseFenceJson(source));
      if (proposal) {
        const line = node?.position?.start?.line;
        const fenceIndex = line === undefined ? undefined : proposalFenceLines.indexOf(line);
        return (
          <PlanningActionCard
            key={JSON.stringify([discussionId, sourceMessageId, fenceIndex])}
            proposal={proposal}
            discussionId={discussionId}
            sourceMessageId={sourceMessageId}
            fenceIndex={fenceIndex !== undefined && fenceIndex >= 0 ? fenceIndex : undefined}
          />
        );
      }
    }
  }
  const fence = fencedCode(children);
  return <CodeBlock code={fence.code} language={fence.language} />;
}

const discussionMdComponents = {
  ...mdComponents,
  p: MarkdownParagraph,
  li: MarkdownListItem,
  pre: MarkdownPre,
};

export const MarkdownContent = memo(({
  content,
  discussionId,
  sourceMessageId,
  sourceMessageKind,
  agentMentions = false,
  sources,
  onOpenSettingsSection,
}: MessageContentProps) => {
  const proposalFenceLines = useMemo(() => {
    const lines: number[] = [];
    content.split('\n').forEach((line, index) => {
      if (/^\s*`{3,}\s*kronn-plan-action\s*$/.test(line)) lines.push(index + 1);
    });
    return lines;
  }, [content]);

  // A durable question is addressed by its message and rank among fences.
  const questionFenceLines = useMemo(() => {
    const lines: number[] = [];
    content.split('\n').forEach((line, index) => {
      if (/^\s*`{3,}\s*kronn-question\s*$/.test(line)) lines.push(index + 1);
    });
    return lines;
  }, [content]);

  const renderContext = useMemo(() => ({
    discussionId, sourceMessageId, sourceMessageKind, sources, proposalFenceLines, questionFenceLines, onOpenSettingsSection,
  }), [discussionId, sourceMessageId, sourceMessageKind, sources, proposalFenceLines, questionFenceLines, onOpenSettingsSection]);

  // Parsing every message up front is what made a 2 170-message room freeze on
  // open. Start as text, upgrade to markdown as soon as the message is near the
  // viewport or the browser is idle — whichever comes first. Never the reverse:
  // once rendered a message stays rendered, so nothing reflows under a reader.
  //
  // Deferral requires BOTH observers; without them (jsdom, an old engine) the
  // markdown renders immediately, because degrading the page is never the
  // safer default.
  const canDefer =
    typeof IntersectionObserver === 'function' && typeof requestIdleCallback === 'function';
  const [rendered, setRendered] = useState(!canDefer);
  const hostRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (rendered) return;
    const host = hostRef.current;
    const upgrade = () => setRendered(true);

    // Generous margin: a message should finish parsing before it is scrolled
    // into view, not while it is being read.
    const observer = new IntersectionObserver(
      entries => {
        if (entries.some(entry => entry.isIntersecting)) upgrade();
      },
      { root: host?.closest('.disc-messages') ?? null, rootMargin: '1200px 0px' },
    );
    if (host) observer.observe(host);
    const cancelIdle = queueMarkdownUpgrade(upgrade);

    return () => {
      observer.disconnect();
      cancelIdle();
    };
  }, [rendered]);

  // Guard against multi-MB messages crashing the tab — see MAX_MARKDOWN_CHARS.
  // Placed AFTER all hooks (the useMemo above) to satisfy rules-of-hooks.
  if (content.length > MAX_MARKDOWN_CHARS) {
    return <LargeMessageFallback content={content} />;
  }

  if (!rendered) {
    // The text itself, not a skeleton: in-room search scans the DOM, Cmd+F
    // reads it, and a placeholder holding no text would make both miss a
    // message that is right there.
    return (
      <div className="disc-md disc-md-deferred" ref={hostRef}>
        {content}
      </div>
    );
  }

  return (
    <MarkdownRenderContext.Provider value={renderContext}>
      <div className="disc-md" ref={hostRef}>
        <ReactMarkdown
          urlTransform={fileLinkUrlTransform}
          remarkPlugins={agentMentions ? mentionRemarkPluginsList : remarkPluginsList}
          components={discussionMdComponents}
        >
          {content}
        </ReactMarkdown>
      </div>
    </MarkdownRenderContext.Provider>
  );
});

/** 2026-06-24 — a message segment: either the QP's own instructions (`text`)
 *  or a block of context Kronn injected at variable-substitution time
 *  (`context`, e.g. a ticket payload), wrapped server-side in a
 *  `<!-- kronn:context title="…" -->…<!-- /kronn:context -->` marker. */
/** Collapsible card for a block of injected context (a ticket, a file, …).
 *  Collapsed by default so the agent's instructions stay the visible signal;
 *  click to expand the (markdown-rendered) payload. */
const InjectedContextCard = memo(({ title, body, discussionId }: { title: string; body: string; discussionId?: string | undefined }) => {
  const { t, tp } = useT();
  const [open, setOpen] = useState(false);
  const lineCount = useMemo(() => body.trim().split('\n').length, [body]);
  return (
    <ThreadCard
      kind="injected-context"
      className="disc-injected-context"
      icon={<ClipboardList />}
      title={title ? `${t('disc.injectedContext')} · ${title}` : t('disc.injectedContext')}
      foldable
      summary={tp('disc.injectedContextLines', lineCount)}
      expanded={open}
      onExpandedChange={setOpen}
    >
      {/* Rendered only once opened: the payload can be long, and folded it is not read. */}
      {open && <MarkdownContent content={body} discussionId={discussionId} />}
    </ThreadCard>
  );
});

/** Render a message body: instructions as markdown, each injected-context
 *  block as a collapsible card. The fast path (no marker) is byte-identical
 *  to the previous direct `<MarkdownContent>` render. */
export const MessageBody = memo(({
  content,
  discussionId,
  sourceMessageId,
  sourceMessageKind,
  agentMentions = false,
  sources,
  onOpenSettingsSection,
}: MessageContentProps) => {
  const segs = useMemo(() => splitInjectedContext(content), [content]);
  if (segs.length === 1 && segs[0].kind === 'text') {
    return (
      <MarkdownContent
        content={content}
        discussionId={discussionId}
        sourceMessageId={sourceMessageId}
        sourceMessageKind={sourceMessageKind}
        agentMentions={agentMentions}
        sources={sources}
        onOpenSettingsSection={onOpenSettingsSection}
      />
    );
  }
  return (
    <>
      {segs.map((s, i) =>
        s.kind === 'context'
          ? <InjectedContextCard key={i} title={s.title} body={s.body} discussionId={discussionId} />
          : (s.body.trim()
              ? (
                  <MarkdownContent
                    key={i}
                    content={s.body}
                    discussionId={discussionId}
                    sourceMessageId={sourceMessageId}
                    sourceMessageKind={sourceMessageKind}
                    agentMentions={agentMentions}
                    sources={sources}
                    onOpenSettingsSection={onOpenSettingsSection}
                  />
                )
              : null),
      )}
    </>
  );
});

const MentionAwareMessageBody = memo(({
  content,
  discussionId,
  sourceMessageId,
  sourceMessageKind,
  sources,
  onOpenSettingsSection,
}: Omit<MessageContentProps, 'agentMentions'>) => {
  return (
    <MessageBody
      content={content}
      discussionId={discussionId}
      sourceMessageId={sourceMessageId}
      sourceMessageKind={sourceMessageKind}
      agentMentions
      sources={sources}
      onOpenSettingsSection={onOpenSettingsSection}
    />
  );
});

// ─── Inline style constants removed — all styles now in DiscussionsPage.css ──
