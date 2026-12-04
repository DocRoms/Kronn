import { useState, useRef, useEffect, memo } from 'react';
import { newTabClickProps } from '../lib/newTabNavigation';
import { discussionPath } from '../lib/routes';
import type { ReactNode } from 'react';
import {
  ShieldCheck, Zap, Rocket, GitBranch, Loader2, Users, Users2, Square,
  Link2, Download, AlertOctagon, AlertTriangle, Check, MoreHorizontal, Copy, Archive, Trash2,
} from 'lucide-react';
import type { Discussion } from '../types/generated';
import { isValidationDisc, isBriefingDisc, isBootstrapDisc } from '../lib/constants';
import { AgentIdentity } from './ui/AgentIdentity';
import { agentIdentityText, type AgentIdentityModel } from './ui/agentIdentityKinds';
import { discussionAgentModel } from '../lib/agentModelResolution';
import { formatRelativeTime } from '../lib/relativeTime';
import { sourceAgentShortLabel, unseenBasis } from '../lib/discussionUiUtils';
import { gravatarUrl } from '../lib/gravatar';
import { useT } from '../lib/I18nContext';
import { MatrixText } from './MatrixText';
import { FavoriteToggle } from './FavoriteToggle';
import type { CollectionRowProps } from './CollectionShell';
import '../pages/DiscussionsPage.css';

const SWIPE_THRESHOLD = 80;

export interface SwipeableDiscItemProps {
  /** KT-595 — `pending_question_count` rides on the list response
   *  (`DiscussionListItem`) and nowhere else, so it is read here as optional
   *  rather than retyping every synthetic row the sidebar builds. */
  disc: Discussion & { pending_question_count?: number };
  /** Human-facing provider identity. Dynamic HTTP discussions keep `Custom`
   * as their wire AgentType, so the parent resolves the named connection. */
  agentLabel?: string;
  /** KT-1936 — the model the header names for this discussion (`discussionAgentModel`:
   *  exact model, the mode's model, the last reply, else « default model »).
   *  Without it the row resolves what it has: the exact model and the last reply. */
  agentModel?: AgentIdentityModel;
  isActive: boolean;
  lastSeenCount: number;
  isSending: boolean;
  /** The disc's agent is CREATED but throttled (waiting its turn in a
   *  batch). Shows a dimmed "en file" dot instead of the active spinner, so
   *  a big batch doesn't render N identical running spinners. Ignored when
   *  `isSending` (running wins over queued). */
  isQueued?: boolean;
  onSelect: (discId: string, msgCount: number) => void;
  onArchive: (discId: string) => void;
  onDelete: (discId: string) => void;
  selectionMode?: boolean;
  isSelected?: boolean;
  onToggleSelection?: (discId: string) => void;
  /** Abort the running agent on this disc. Only rendered when `isSending`. */
  onStop?: (discId: string) => void;
  /** Toggle pin/favorite on this discussion. */
  onTogglePin?: (discId: string, pinned: boolean) => void;
  /** Project / workspace label used by cross-project shortcut sections. */
  contextLabel?: string;
  /** Rendered as-is in the actions row, OUTSIDE the card's own `<button>`:
   * an interactive node nested inside a button is invalid HTML and breaks
   * React hydration. The card holds no weight logic — the owning component
   * supplies the whole badge, and omitting it leaves the DOM unchanged. */
  weightBadge?: ReactNode;
  t: (key: string, ...args: (string | number)[]) => string;
  archiveLabel?: string;
  /** The shared collection shell contributes only its roving-focus class.
   * SwipeableDiscItem retains its own click, pointer, checkbox and current
   * semantics so selection mode and swipe gestures cannot be overwritten. */
  collectionRowClassName?: CollectionRowProps['className'];
  /**
   * 0.8.4 (#294) — cross-agent source binding: this disc is BOUND to a live
   * external CLI session, which is not the same thing as having been imported
   * from one. The badge says so ("Liée à ClaudeCode"); a real portable-bundle
   * import is a separate provenance (KT-74).
   * `diverged` flips the icon to a warning when the disc has been edited
   * inside Kronn after the last sync (a re-push would overwrite those edits).
   */
  /** KT-85 — one entry per CLI session bound to this disc. A cross-agent room
   *  has several; a single value silently showed only one of them. */
  sourceAgents?: { source_agent: string; diverged: boolean }[] | null;
  /**
   * KT-74 — this disc came from a portable bundle. `pseudo`/`avatarEmail` are
   * null when the exporting instance had no identity configured: a real import
   * by an unknown person, rendered without an author instead of a placeholder.
   */
  importedBy?: { pseudo: string | null; avatarEmail: string | null } | null;
}

export const SwipeableDiscItem = memo(function SwipeableDiscItem({
  disc, agentLabel, agentModel: resolvedModel, isActive, lastSeenCount, isSending, isQueued = false, onSelect, onArchive, onDelete, onStop, t, archiveLabel,
  sourceAgents, importedBy, selectionMode = false, isSelected = false, onToggleSelection, onTogglePin,
  contextLabel, collectionRowClassName, weightBadge,
}: SwipeableDiscItemProps) {
  const [offsetX, setOffsetX] = useState(0);
  const [swiping, setSwiping] = useState(false);
  const startX = useRef(0);
  const currentX = useRef(0);
  const suppressNextClickRef = useRef(false);
  const actionMenuRef = useRef<HTMLDivElement>(null);
  const actionMenuButtonRef = useRef<HTMLButtonElement>(null);
  const [actionMenuOpen, setActionMenuOpen] = useState(false);
  const [actionMenuPlacement, setActionMenuPlacement] = useState<'up' | 'down'>('down');
  const [copied, setCopied] = useState(false);
  // Read the active UI locale so the relative time is rendered in the
  // right language. memo() guards against needless re-renders when the
  // locale is unchanged.
  const { locale, t: tUi } = useT();
  const relativeWhen = formatRelativeTime(disc.updated_at, locale);
  const visibleAgent = agentLabel ?? disc.agent;
  // KT-1936 — the row is read to find a discussion: the agent only on screen,
  // its model in the tooltip and the accessible name (the header shows it once
  // the discussion opens).
  const rowModel = resolvedModel ?? discussionAgentModel(disc);
  const agentText = agentIdentityText(
    { name: visibleAgent, model: rowModel },
    tUi,
  );

  const handlePointerDown = (e: React.PointerEvent) => {
    if (selectionMode) return;
    // A middle or modified press opens the discussion in a new tab (the click
    // handlers below): it must not start a swipe, whose release selects here.
    if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey) return;
    startX.current = e.clientX;
    currentX.current = e.clientX;
    setSwiping(true);
    (e.target as HTMLElement).setPointerCapture(e.pointerId);
  };

  const handlePointerMove = (e: React.PointerEvent) => {
    if (!swiping) return;
    currentX.current = e.clientX;
    const delta = currentX.current - startX.current;
    const clamped = Math.sign(delta) * Math.min(Math.abs(delta) * 0.7, 120);
    setOffsetX(clamped);
  };

  const handlePointerUp = () => {
    if (selectionMode) return;
    if (!swiping) return;
    setSwiping(false);
    // Pointer gestures are followed by a synthetic click in browsers. The
    // pointer branch owns this interaction; suppress that click so selection,
    // archive or delete never fires twice.
    suppressNextClickRef.current = true;
    if (offsetX > SWIPE_THRESHOLD) {
      onArchive(disc.id);
    } else if (offsetX < -SWIPE_THRESHOLD) {
      onDelete(disc.id);
    } else if (Math.abs(offsetX) < 5) {
      onSelect(disc.id, unseenBasis(disc));
    }
    setOffsetX(0);
  };

  useEffect(() => {
    if (!actionMenuOpen) return;
    const closeFromOutside = (event: PointerEvent) => {
      if (!actionMenuRef.current?.contains(event.target as Node)) setActionMenuOpen(false);
    };
    const closeFromKeyboard = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setActionMenuOpen(false);
    };
    window.addEventListener('pointerdown', closeFromOutside);
    window.addEventListener('keydown', closeFromKeyboard);
    return () => {
      window.removeEventListener('pointerdown', closeFromOutside);
      window.removeEventListener('keydown', closeFromKeyboard);
    };
  }, [actionMenuOpen]);

  const handleOpenClick = () => {
    if (suppressNextClickRef.current) {
      suppressNextClickRef.current = false;
      return;
    }
    if (selectionMode) onToggleSelection?.(disc.id);
    else onSelect(disc.id, msgCount);
  };

  const copyDiscussionId = async () => {
    try {
      await navigator.clipboard.writeText(disc.id);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    } catch {
      // Clipboard permission failures leave the menu open so the user can
      // retry; never show a false success state.
    }
  };

  // The unread badge AND the visible "N msg" label track USER + AGENT messages
  // only — the streaming layer persists tool calls + cached-summary lines + the
  // enforce refusal note as MessageRole::System rows, which inflate
  // `message_count`. `unseenBasis` resolves to `non_system_message_count`, so
  // "50 outils dans un message" never shows up as "50 messages" / "50 à lire".
  const msgCount = unseenBasis(disc);
  const unseen = msgCount - lastSeenCount;
  const showBadge = unseen > 0 && !isActive;
  // KT-1875 — archiving is reversible: the info tone, never the delete red.
  const bgColor = offsetX > 30 ? `rgba(var(--kr-info-rgb), ${Math.min(Math.abs(offsetX) / 120, 0.4)})`
                 : offsetX < -30 ? `rgba(var(--kr-error-rgb), ${Math.min(Math.abs(offsetX) / 120, 0.4)})`
                 : 'transparent';
  const label = offsetX > 30 ? (archiveLabel ?? t('disc.archive')) : offsetX < -30 ? t('disc.delete') : '';

  return (
    <div className="disc-swipe-wrap" data-menu-open={actionMenuOpen}>
      <div
        className="disc-swipe-bg"
        style={{
          justifyContent: offsetX > 0 ? 'flex-start' : 'flex-end',
          background: bgColor, transition: swiping ? 'none' : 'background 0.2s',
        }}
      >
        {label && <span className="disc-swipe-label">{label}</span>}
      </div>
      <div
        className="disc-item"
        data-tour-disc-id={disc.id}
        data-active={isActive}
        data-selected={selectionMode && isSelected}
        style={{
          transform: `translateX(${offsetX}px)`,
          transition: swiping ? 'none' : 'transform 0.25s ease-out',
        }}
      >
        <button
          type="button"
          className={`disc-item-open ${collectionRowClassName ?? ''}`.trim()}
          role={selectionMode ? 'checkbox' : undefined}
          aria-current={!selectionMode && isActive ? 'true' : undefined}
          aria-checked={selectionMode ? isSelected : undefined}
          aria-label={`${disc.title} — ${msgCount} messages, ${agentText}`}
          {...newTabClickProps(selectionMode ? null : discussionPath(disc.id))}
          onClick={handleOpenClick}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={() => { setSwiping(false); setOffsetX(0); }}
        >
          {selectionMode && (
            <span className="disc-item-selection-box" data-selected={isSelected} aria-hidden="true">
              {isSelected && <Check size={11} />}
            </span>
          )}
          {!selectionMode && (
            /* Queued is not idle and not running: the job is enqueued and its
               agent is at its concurrency cap. Say so — a silent dot on a batch
               that will not start for minutes reads as a dead discussion. */
            <span
              className="disc-item-status-dot"
              data-state={isSending ? 'running' : isQueued ? 'queued' : showBadge ? 'unread' : 'idle'}
              title={isQueued && !isSending ? t('disc.awaitingAgentSlot') : undefined}
              aria-hidden={isQueued && !isSending ? undefined : true}
              aria-label={isQueued && !isSending ? t('disc.awaitingAgentSlot') : undefined}
              role={isQueued && !isSending ? 'status' : undefined}
            />
          )}
          <span className="disc-item-content">
          <div className="disc-item-title">
            {isValidationDisc(disc.title) && <ShieldCheck size={10} style={{ color: 'var(--kr-accent-ink)', flexShrink: 0 }} />}
            {isBriefingDisc(disc.title) && <Zap size={10} style={{ color: 'var(--kr-info)', flexShrink: 0 }} />}
            {isBootstrapDisc(disc.title) && <Rocket size={10} style={{ color: 'var(--kr-accent-ink)', flexShrink: 0 }} />}
            {(disc.workspace_mode === 'Isolated'
              || disc.shared_id
              || (disc.participants?.length ?? 0) > 1) && (
              <span className="disc-item-state-cluster">
                {disc.workspace_mode === 'Isolated' && (
                  <span
                    className="disc-item-state-icon"
                    title={t('disc.workspaceIsolated')}
                    aria-label={t('disc.workspaceIsolated')}
                    data-kind="workspace"
                  >
                    <GitBranch size={10} aria-hidden="true" />
                  </span>
                )}
                {disc.shared_id ? (
                  <span
                    className="disc-item-state-icon"
                    title={t('disc.sidebar.sharedDiscussion')}
                    aria-label={t('disc.sidebar.sharedDiscussion')}
                    data-kind="shared"
                  >
                    <Users2 size={10} aria-hidden="true" />
                  </span>
                ) : (disc.participants?.length ?? 0) > 1 ? (
                  <span
                    className="disc-item-state-icon"
                    title={t('disc.sidebar.multiAgentDiscussion')}
                    aria-label={t('disc.sidebar.multiAgentDiscussion')}
                    data-kind="multi-agent"
                  >
                    <Users size={10} aria-hidden="true" />
                  </span>
                ) : null}
              </span>
            )}
            {/* The state cluster stays before the flexible title so it is
                discoverable without taking the title's trailing width.
                0.8.5 — `title` attr exposes the disc id on hover so an
                agent referring to `04a9c927` is one mouse-over away
                (the full UUID is visible in the tooltip + searchable
                via prefix in the sidebar filter). */}
            <span
              className="disc-item-title-text"
              title={t('disc.titleHoverTooltip', disc.title, disc.id)}
            ><MatrixText text={disc.title} /></span>
            {showBadge && <span className="disc-unseen-badge">{unseen}</span>}
            {/* KT-595 — a decision this room is waiting on, before it is
                opened. Distinct from the unread count on purpose: unread is
                "there is something to read", this is "nothing moves until you
                answer". */}
            {(disc.pending_question_count ?? 0) > 0 && (
              <span
                className="disc-question-badge"
                title={t('disc.question.bannerPending', disc.pending_question_count ?? 0)}
                data-testid="disc-question-badge"
              >
                <AlertOctagon size={10} aria-hidden="true" />
                {disc.pending_question_count}
              </span>
            )}
          </div>
          <div className="disc-item-meta">
            {/* Queued (throttled, not yet running): a static hourglass,
                NOT the active spinner. Running always wins over queued. */}
            {!isSending && isQueued && (
              <span
                className="disc-item-queued"
                role="img"
                title={t('disc.queued')}
                aria-label={t('disc.queued')}
              >
                ⏳
              </span>
            )}
            {isSending && <Loader2 size={8} style={{ animation: 'spin 1s linear infinite', color: 'var(--kr-accent-ink)' }} />}
            <span className="disc-item-meta-summary">
              {contextLabel && (
                <>
                  {contextLabel}
                  {' · '}
                </>
              )}
              {msgCount} msg · <span className="disc-item-agent" title={agentText}><AgentIdentity size="compact" name={visibleAgent} model={rowModel} /></span>
              {relativeWhen && (
                <>
                  {' · '}
                  {/* Dates relatives — évite de confondre plusieurs
                      discussions avec le même titre (quick prompts répétés). */}
                  <span className="disc-item-relative-time" title={new Date(disc.updated_at).toLocaleString(locale)}>
                    {relativeWhen}
                  </span>
                </>
              )}
            </span>
            {((sourceAgents?.length ?? 0) > 0 || importedBy) && (
              <span className="disc-source-badges" aria-label={t('disc.source.filterTooltip')}>
                {(sourceAgents ?? []).map(({ source_agent, diverged }) => {
                  const accessibleLabel = t('disc.source.boundBadge', source_agent);
                  return (
                    <span
                      key={source_agent}
                      data-testid="disc-source-badge"
                      className="disc-source-badge disc-source-badge--compact"
                      title={diverged
                        ? t('disc.source.divergedHint', source_agent)
                        : t('disc.source.boundHint', source_agent)}
                      aria-label={accessibleLabel}
                      data-diverged={diverged}
                    >
                      {diverged ? <AlertTriangle size={8} /> : <Link2 size={8} />}
                      <span aria-hidden="true">{sourceAgentShortLabel(source_agent)}</span>
                    </span>
                  );
                })}
                {importedBy && (
                  <span
                    data-testid="disc-import-badge"
                    className="disc-source-badge disc-source-badge--compact"
                    title={importedBy.pseudo
                      ? t('disc.import.byHint', importedBy.pseudo)
                      : t('disc.import.anonymousHint')}
                    aria-label={importedBy.pseudo
                      ? t('disc.import.byBadge', importedBy.pseudo)
                      : t('disc.import.anonymousBadge')}
                  >
                    {importedBy.avatarEmail
                      ? <img
                          src={gravatarUrl(importedBy.avatarEmail, 16)}
                          alt=""
                          width={10}
                          height={10}
                        />
                      : <Download size={8} />}
                    <span aria-hidden="true">IM</span>
                  </span>
                )}
              </span>
            )}
          </div>
          </span>
        </button>
        {!selectionMode && (
          <div className="disc-item-actions" ref={actionMenuRef}>
            {weightBadge}
            {isSending && onStop && (
              <button
                type="button"
                className="disc-item-stop-btn"
                onClick={() => onStop(disc.id)}
                title={t('disc.stopAgent')}
                aria-label={t('disc.stopAgent')}
              >
                <Square size={8} style={{ fill: 'currentColor' }} />
              </button>
            )}
            {onTogglePin && (
              <FavoriteToggle
                active={!!disc.pinned}
                onToggle={() => onTogglePin(disc.id, !disc.pinned)}
                activeLabel={t('disc.unpin')}
                inactiveLabel={t('disc.pin')}
                itemName={disc.title}
              />
            )}
            <button
              ref={actionMenuButtonRef}
              type="button"
              className="disc-item-more-btn"
              onClick={() => {
                if (!actionMenuOpen) {
                  const rect = actionMenuButtonRef.current?.getBoundingClientRect();
                  setActionMenuPlacement(rect && window.innerHeight - rect.bottom < 180 ? 'up' : 'down');
                }
                setActionMenuOpen(open => !open);
              }}
              aria-label={t('disc.actions')}
              aria-expanded={actionMenuOpen}
              title={t('disc.actions')}
            >
              <MoreHorizontal size={14} />
            </button>
            {actionMenuOpen && (
              <div
                className="disc-item-action-menu"
                role="menu"
                data-placement={actionMenuPlacement}
              >
                <button type="button" role="menuitem" data-copied={copied} onClick={() => void copyDiscussionId()}>
                  {copied ? <Check size={12} /> : <Copy size={12} />}
                  {t('disc.copyId')}
                </button>
                <button
                  type="button"
                  role="menuitem"
                  onClick={() => {
                    onArchive(disc.id);
                    setActionMenuOpen(false);
                  }}
                >
                  <Archive size={12} />
                  {archiveLabel ?? t('disc.archive')}
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="disc-item-action-danger"
                  onClick={() => {
                    onDelete(disc.id);
                    setActionMenuOpen(false);
                  }}
                >
                  <Trash2 size={12} />
                  {t('disc.delete')}
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
});
