import { detailPanelDomId } from './useDetailPanel';
import { useState, useEffect, useMemo, useRef, type Ref } from 'react';
import '../pages/DiscussionsPage.css';
import { discussions as discussionsApi } from '../lib/api';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import type {
  AgentDetection,
  Discussion,
  AgentType,
  ModelTiersConfig,
} from '../types/generated';
import { AGENT_MENTIONS, isUsable, isValidationDisc, isBriefingDisc, isBootstrapDisc } from '../lib/constants';
import type { ToastFn } from '../hooks/useToast';
import {
  Pencil, ShieldCheck, Zap, Rocket,
  Menu, Star,
  Power,
  PowerOff,
  Loader2,
  Archive, Download, MessagesSquare, Trash2,
} from 'lucide-react';
import { MatrixText } from './MatrixText';
import { LearningsBadge } from './LearningsBadge';
import { HeaderScrollLine } from './HeaderScrollLine';
import { DiscParticipantsHeader } from './DiscParticipantsHeader';
import { DiscussionAccessChip } from './DiscussionScope';
import { DiscInviteButton } from './DiscInviteButton';
import { DiscussionIdPill } from './DiscussionIdPill';
import { DetailHeader } from './ui/DetailHeader';
import { IconButton } from './ui/IconButton';
import type { MenuItem } from './ui/Menu';
import { AgentSwitchPicker } from './AgentSwitchPicker';
import { lastReplyModel as lastReplyModelOf } from '../lib/agentModelResolution';
import type { AgentSwitchTarget } from './AgentSwitchPicker';
import { ContextHelp } from './ContextHelp';
import type { ExternalApiConnectionView } from '../lib/api';
import {
  discussionConnectionId, externalAgentTargets, externalConnectionForDiscussion,
  type DiscussionWithMessageTargets,
} from '../lib/externalAgentIdentity';

export interface ChatHeaderProps {
  discussion: Discussion;
  agents: AgentDetection[];
  modelTiers?: ModelTiersConfig | null;
  externalConnections?: ExternalApiConnectionView[];
  isMobile: boolean;
  sending: boolean;
  /** "Details" opens the side panel on its settings tab (the cost, the project
   *  and the worktree state live there), or closes whichever tab shows. */
  onOpenDetails: () => void;
  /** Whether the side panel is showing, for the button's `aria-expanded`. */
  detailsOpen?: boolean;
  /** The Details button, where the focus goes back when the panel closes. */
  detailsButtonRef?: Ref<HTMLButtonElement>;
  /** The access chip opens the panel on its « Accès » view. */
  onOpenAccess?: () => void;
  accessPanelOpen?: boolean;
  onToggleSidebar: () => void;
  /** The "…" menu: export and archive where the page offers them, Delete last. */
  onExport?: () => void;
  exporting?: boolean;
  onArchive?: () => void;
  /** Deletes the discussion, after the page's own confirmation. */
  onDelete: () => void;
  onDiscussionUpdated: () => void;
  /** Share the authoritative room mode with the composer, scoped by identity. */
  onNativeAgentModeChange?: (discussionId: string, disabled: boolean | null) => void;
  onAgentSwitch: (newAgent: AgentType) => void;
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
}

/** No exact model dropped yet (one array, so the memo below holds). */
const NO_MODELS: readonly string[] = [];

export function ChatHeader({
  discussion,
  agents,
  modelTiers = null,
  externalConnections = [],
  isMobile,
  sending,
  onOpenDetails,
  detailsOpen = false,
  detailsButtonRef,
  onOpenAccess,
  accessPanelOpen = false,
  onToggleSidebar,
  onExport,
  exporting = false,
  onArchive,
  onDelete,
  onDiscussionUpdated,
  onNativeAgentModeChange,
  onAgentSwitch,
  toast,
  t,
}: ChatHeaderProps) {
  const externalConnection = externalConnectionForDiscussion(discussion, externalConnections);
  const externalConnectionId = discussionConnectionId(discussion);
  // KT-545 DoD #4: switching mid-thread can target a named HTTP connection,
  // not just a built-in agent type — same source as New Discussion/Quick
  // Prompt, so the same connection resolves identically everywhere.
  const connectionTargets = useMemo(
    () => externalAgentTargets(externalConnections),
    [externalConnections],
  );
  // Header-only state
  const [editingTitleId, setEditingTitleId] = useState<string | null>(null);
  const [editingTitleText, setEditingTitleText] = useState('');
  const [nativeAgentMode, setNativeAgentMode] = useState<{
    discussionId: string;
    disabled: boolean;
  } | null>(null);
  const [nativeAgentModeSaving, setNativeAgentModeSaving] = useState(false);
  // An invite mints a peer; the row below has to go and look for it.
  const [participantsRefresh, setParticipantsRefresh] = useState(0);
  const nativeAgentModeInFlight = useRef(false);

  useEffect(() => {
    let current = true;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    const loadNativeAgentMode = () => {
      void discussionsApi.nativeAgentMode(discussion.id)
        .then(mode => {
          if (current) {
            setNativeAgentMode({ discussionId: discussion.id, disabled: mode.disabled });
          }
        })
        .catch(() => {
          // Never guess "enabled" after a transient backend failure: that
          // would make the header contradict the persisted no-agent routing
          // contract. Keep both actions disabled and retry the authoritative
          // backend state after reconnect.
          if (current) retryTimer = setTimeout(loadNativeAgentMode, 5_000);
        });
    };
    loadNativeAgentMode();
    return () => {
      current = false;
      if (retryTimer) clearTimeout(retryTimer);
    };
  }, [discussion.id]);

  // KT-1935 — when neither the catalogue nor the discussion override names a
  // model, the header names the one the agent last replied with, else "default
  // model of <agent>"; never the role or the tier alone.
  const currentTier = discussion.tier ?? 'default';
  // KT-2013 — the exact models this discussion held while shown: once one is
  // cleared, the replies it gave are not what the next turn runs. A reply does
  // not say it ran an exact model, so this page remembers them.
  // Known limits, waiting for a backend field (a reply records neither whether
  // it ran the discussion's exact model nor the connection of an inherited
  // turn): (a) this memory is the open page's only — after a reload, and until
  // the next reply, the header names the cleared exact model again; (b) after
  // the discussion moves to another connection, the replies of the previous
  // connection read as the new one's.
  const heldExact = discussion.model?.trim() || '';
  const [droppedExact, setDroppedExact] = useState<{ discussionId: string; models: readonly string[] }>(
    () => ({ discussionId: discussion.id, models: heldExact ? [heldExact] : [] }),
  );
  if (droppedExact.discussionId !== discussion.id) {
    setDroppedExact({ discussionId: discussion.id, models: heldExact ? [heldExact] : [] });
  } else if (heldExact && !droppedExact.models.includes(heldExact)) {
    setDroppedExact({ discussionId: discussion.id, models: [...droppedExact.models, heldExact] });
  }
  const excludedReplyModels = droppedExact.discussionId === discussion.id ? droppedExact.models : NO_MODELS;
  const messageTargets = (discussion as DiscussionWithMessageTargets).message_targets;
  const lastReplyModel = useMemo(
    () => lastReplyModelOf(discussion.messages, discussion.agent, currentTier, {
      // A reply to a mention of another connection is not this one's model.
      connectionId: externalConnectionId,
      ...(messageTargets === undefined ? {} : { messageTargets }),
      exclude: excludedReplyModels,
    }),
    [discussion.messages, discussion.agent, currentTier, externalConnectionId, messageTargets, excludedReplyModels],
  );
  // Nothing recorded: the picker writes the explicit « default model of <agent> » state.
  const headerModelFallback = lastReplyModel ?? undefined;

  const installedAgentsList = agents.filter(isUsable);
  const nativeAgentDisabled = nativeAgentMode?.discussionId === discussion.id
    ? nativeAgentMode.disabled
    : null;

  useEffect(() => {
    onNativeAgentModeChange?.(discussion.id, nativeAgentDisabled);
  }, [discussion.id, nativeAgentDisabled, onNativeAgentModeChange]);

  const updateNativeAgentMode = async (disabled: boolean) => {
    if (nativeAgentModeInFlight.current || sending) return;
    nativeAgentModeInFlight.current = true;
    setNativeAgentModeSaving(true);
    try {
      await discussionsApi.update(discussion.id, { no_agent: disabled });
      setNativeAgentMode({ discussionId: discussion.id, disabled });
      onDiscussionUpdated();
      toast(
        t(disabled ? 'disc.nativeAgentDisabledToast' : 'disc.nativeAgentEnabledToast'),
        'success',
      );
    } catch (error) {
      toast(isLocalizedRefusal(error) ? localizedRefusal(error, t) : String(error), 'error');
    } finally {
      nativeAgentModeInFlight.current = false;
      setNativeAgentModeSaving(false);
    }
  };

  const specialDisc = isValidationDisc(discussion.title) || isBootstrapDisc(discussion.title) || isBriefingDisc(discussion.title);
  const pendingTitle = useRef<string | null>(null);
  const saveTitle = async () => {
    const title = editingTitleText.trim();
    if (pendingTitle.current === discussion.id) return;
    if (!title || title === discussion.title) {
      setEditingTitleId(null);
      return;
    }
    pendingTitle.current = discussion.id;
    try {
      await discussionsApi.update(discussion.id, { title });
      setEditingTitleId(current => current === discussion.id ? null : current);
      onDiscussionUpdated();
    } catch (error) {
      toast(isLocalizedRefusal(error) ? localizedRefusal(error, t) : String(error), 'error');
    } finally {
      if (pendingTitle.current === discussion.id) pendingTitle.current = null;
    }
  };
  const startRename = () => {
    setEditingTitleId(discussion.id);
    setEditingTitleText(discussion.title);
  };
  const menuItems: MenuItem[] = [
    ...(!specialDisc ? [{ id: 'rename', label: t('disc.editTitle'), icon: <Pencil size={14} />, onSelect: startRename }] : []),
    ...(onExport ? [{
      id: 'export',
      label: t('disc.portability.export'),
      icon: exporting ? <Loader2 size={14} className="spin" /> : <Download size={14} />,
      disabled: exporting,
      onSelect: onExport,
    }] : []),
    ...(onArchive ? [{ id: 'archive', label: t('disc.archive'), icon: <Archive size={14} />, onSelect: onArchive }] : []),
  ];

  return (
    // The tour points at the whole header; DetailHeader itself takes no tour attribute.
    <div className="disc-room-header" data-tour-id="disc-header-controls">
      <DetailHeader
        testId="disc-room-header"
        onBack={isMobile ? onToggleSidebar : undefined}
        // Between 640 and 767 px the sidebar is an overlay but the back arrow is hidden.
        leading={isMobile ? (
          <IconButton
            className="disc-mobile-sidebar-btn"
            label={t('disc.openSidebar')}
            icon={<Menu />}
            onClick={onToggleSidebar}
          />
        ) : null}
        icon={isValidationDisc(discussion.title) ? <ShieldCheck />
          : isBriefingDisc(discussion.title) ? <Zap />
          : isBootstrapDisc(discussion.title) ? <Rocket />
          : <MessagesSquare />}
        title={editingTitleId === discussion.id && !specialDisc ? (
          <input
            autoFocus
            className="disc-title-input"
            aria-label={t('disc.editTitle')}
            value={editingTitleText}
            onChange={e => setEditingTitleText(e.target.value)}
            onKeyDown={e => {
              if (e.key === 'Enter' && editingTitleText.trim()) void saveTitle();
              if (e.key === 'Escape') setEditingTitleId(null);
            }}
            onBlur={() => { void saveTitle(); }}
          />
        ) : (
          <span
            className="disc-room-header-title"
            data-tour-id="disc-identity-controls"
            onDoubleClick={specialDisc ? undefined : startRename}
            title={specialDisc ? undefined : t('disc.editTitle')}
          >
            <MatrixText text={discussion.title} />
          </span>
        )}
        favorite={(
          <IconButton
            className="disc-pin-header-btn"
            size="sm"
            label={discussion.pinned ? t('disc.unpin') : t('disc.pin')}
            aria-pressed={discussion.pinned}
            icon={<Star
              style={discussion.pinned
                ? { color: 'var(--kr-warning)', fill: 'var(--kr-warning)' }
                : { color: 'var(--kr-text-ghost)' }}
            />}
            onClick={async () => {
              try {
                await discussionsApi.update(discussion.id, { pinned: !discussion.pinned });
                onDiscussionUpdated();
              } catch (error) {
                toast(isLocalizedRefusal(error) ? localizedRefusal(error, t) : String(error), 'error');
              }
            }}
          />
        )}
        idChip={<DiscussionIdPill discussionId={discussion.id} toast={toast} t={t} />}
        meta={(
          <ContextHelp title={t('contextHelp.discussion.title')}>
            <p>{t('contextHelp.discussion.intro')}</p>
            <ul>
              <li>{t('contextHelp.discussion.mainAgent')}</li>
              <li>{t('contextHelp.discussion.participants')}</li>
              <li>{t('contextHelp.discussion.messages')}</li>
              <li>{t('contextHelp.discussion.outputs')}</li>
            </ul>
            <p className="kr-context-help-agent-note">{t('contextHelp.discussion.mcp')}</p>
          </ContextHelp>
        )}
        status={<LearningsBadge t={t} toast={toast} />}
        description={<HeaderScrollLine
          className="disc-room-header-line"
          start={<DiscussionAccessChip discussionId={discussion.id} open={accessPanelOpen} onOpen={onOpenAccess ?? onOpenDetails} />}
        >
          <span className="disc-native-agent-control">
            {nativeAgentDisabled ? (
              <button
                type="button"
                className="kr-agent-switch-btn disc-native-agent-disabled"
                data-testid="disc-native-agent-disabled"
                disabled={sending || nativeAgentModeSaving}
                title={t('disc.nativeAgentEnable')}
                aria-label={t('disc.nativeAgentEnable')}
                onClick={() => void updateNativeAgentMode(false)}
              >
                {nativeAgentModeSaving
                  ? <Loader2 size={9} className="spin" />
                  : <Power size={9} />}
                <span>{t('disc.nativeAgentDisabled')}</span>
              </button>
            ) : (
              <>
                <AgentSwitchPicker
                  currentAgent={discussion.agent}
                  currentConnectionId={externalConnectionId}
                  currentTargetLabel={externalConnection?.display_name}
                  availableAgents={installedAgentsList.map(agent => agent.agent_type)}
                  availableTargets={[
                    ...installedAgentsList.map(agent => ({ agent: agent.agent_type })),
                    ...connectionTargets.map(target => ({
                      agent: target.agent,
                      connectionId: target.connectionId,
                      label: target.label,
                      modelTiers: target.modelTiers,
                    })),
                  ]}
                  disabled={sending || nativeAgentDisabled === null || nativeAgentModeSaving}
                  title={t('disc.switchAgentAndTier')}
                  ariaLabel={t('disc.switchAgentAndTier')}
                  role={t('disc.targetDiscussionAgent')}
                  currentTier={discussion.tier ?? 'default'}
                  // KT-1994 — the discussion's exact model (KT-1993): « Personnalisé ».
                  // A refusal is shown by the picker next to the entry; the choice stays.
                  customModel={{
                    ...(discussion.model === undefined ? {} : { model: discussion.model }),
                    onSelect: async (target: AgentSwitchTarget, model: string) => {
                      await discussionsApi.update(discussion.id, {
                        agent: target.agent,
                        connection_id: target.connectionId ?? null,
                        model,
                      });
                      onAgentSwitch(target.agent);
                    },
                  }}
                  currentModelFallback={headerModelFallback}
                  tierLabels={{
                    economy: t('disc.tier.economy'),
                    default: t('disc.tier.default'),
                    reasoning: t('disc.tier.reasoning'),
                  }}
                  modelTiers={modelTiers}
                  defaultModelLabel={t('config.defaultModel')}
                  displayName={
                    externalConnection
                      ? `@${externalConnection.mention_alias}`
                      : AGENT_MENTIONS.find(mention => mention.type === discussion.agent)?.trigger
                    ?? discussion.agent
                  }
                  // A mode sends its tier without a model: the server clears the exact model.
                  onTargetSelectionChange={async (target: AgentSwitchTarget, tier) => {
                    try {
                      await discussionsApi.update(discussion.id, {
                        agent: target.agent,
                        tier,
                        connection_id: target.connectionId ?? null,
                      });
                      onAgentSwitch(target.agent);
                    } catch (err) {
                      toast(isLocalizedRefusal(err) ? localizedRefusal(err, t) : String(err), 'error');
                      throw err;
                    }
                  }}
                />
                <button
                  type="button"
                  className="disc-native-agent-toggle"
                  disabled={sending || nativeAgentDisabled === null || nativeAgentModeSaving}
                  title={t('disc.nativeAgentDisable')}
                  aria-label={t('disc.nativeAgentDisable')}
                  onClick={() => void updateNativeAgentMode(true)}
                >
                  {nativeAgentModeSaving
                    ? <Loader2 size={9} className="spin" />
                    : <PowerOff size={9} />}
                </button>
              </>
            )}
          </span>
          <DiscParticipantsHeader
            discId={discussion.id}
            t={t}
            refreshKey={participantsRefresh}
            hasMainAgent={!nativeAgentDisabled}
            // KT-2402 — « Main agent disabled » already says it, first on the line.
            emptyHint={!nativeAgentDisabled}
          />
        </HeaderScrollLine>}
        secondaryActions={[
          <span key="invite" className="disc-room-header-invite" data-tour-id="disc-output-controls">
            <DiscInviteButton
              discId={discussion.id}
              toast={toast}
              t={t}
              onInvited={() => setParticipantsRefresh(n => n + 1)}
            />
          </span>,
        ]}
        details={{
          onToggle: onOpenDetails,
          expanded: detailsOpen,
          controls: detailPanelDomId('discussion'),
          ...(detailsButtonRef ? { buttonRef: detailsButtonRef } : {}),
          testId: 'disc-header-details-btn',
        }}
        menu={{
          items: menuItems,
          destructiveItem: { id: 'delete', label: t('disc.panelRail.delete'), icon: <Trash2 size={14} />, onSelect: onDelete },
          triggerTestId: 'disc-header-menu-btn',
        }}
      />
    </div>
  );
}
