import { useEffect, useId, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { Clock, Loader2, Maximize2, Minimize2, Pin, ShieldAlert, Square, TriangleAlert, RotateCcw, XCircle } from 'lucide-react';
import { newTabClickProps } from '../../lib/newTabNavigation';
import { insideLayerAbove } from '../../hooks/useDialogFocus';
import { useIsMobile } from '../../hooks/useMediaQuery';
import { BREAKPOINTS } from '../../styles/designTokens';
import { useT } from '../../lib/I18nContext';
import { localizedRefusal, runActionRefusal } from '../../lib/userError';
import { formatResourceDate } from '../../lib/formatResourceDate';
import { localizeAutoDisableSummary } from '../../lib/autoDisableReason';
import {
  ACTIVITY_ACTION_HANDLERS,
  actionLabelKey,
  activityLinkPath,
  formatDuration,
  formatTimeOfDay,
  humanizeType,
  sortRowsForPanel,
  translateOr,
  type ActivityActionHandler,
} from '../../lib/activity';
import {
  ACTIVITY_CATEGORIES,
  ACTIVITY_FILTERS,
  categoryOfRow,
  countByCategory,
  readFilter,
  writeFilter,
  type ActivityFilter,
} from '../../lib/activityFilters';
import { hasUnresolvedAlert, markNotificationsSeen, useNotifications } from '../../lib/notifications';
import { SidePanelHeaderSlot } from '../SidePanelHeaderSlot';
import { useConfirm } from '../ui/useConfirm';
import { SidePanelShell } from '../SidePanelShell';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { LoadingState } from '../ui/LoadingState';
import { ActivityFilterChips } from './ActivityFilterChips';
import { RecentSection } from './RecentSection';
import { countRecent, recentItems, unreadIds } from './recentItems';
import type { ActivityAction, ActivityLink, ActivityOverview, ActivityRow } from '../../types/generated';
import { WorkflowChangesReview } from '../workflows/WorkflowChangesReview';
import './ActivityPanel.css';
import { useWidePanel } from '../../lib/widePanel';

export interface ActivityPanelProps {
  overview: ActivityOverview | null;
  /** The last poll failed: what is shown may be out of date. */
  failed?: boolean;
  /** Opened for an alert: « Récemment » is scrolled into view (it is anyway while one is unresolved). */
  showRecent?: boolean;
  /** When the overview shown was last read (ms): the "as of" of a greyed view. */
  asOf?: number | null;
  /** Escape, the cross, a click outside when not pinned, or « Détails » taking the slot. */
  onClose: () => void;
  onOpenLink: (link: ActivityLink) => void;
  /** Called once an action has settled, whichever way, so the view refreshes. */
  onActionSettled?: () => void;
  /** The call behind each action id; the app's own by default. */
  handlers?: Readonly<Record<string, ActivityActionHandler>>;
  /** The bell: a press on it is not a press outside, and focus goes back to it. */
  triggerRef?: RefObject<HTMLButtonElement | null>;
  /** Kept open beside the page (KT-2247): a click outside does not close it. */
  pinned?: boolean;
  /** Draws the pin toggle in the header when given. */
  onTogglePin?: () => void;
}

function errorText(action: string, error: unknown, t: ReturnType<typeof useT>['t'], locale: string): string {
  return action === 'resume_workflow_run'
    ? runActionRefusal('resume', error, t, undefined, locale)
    : localizedRefusal(error, t, undefined, locale);
}

const ACTION_ICON = {
  stop: <Square size={10} style={{ fill: 'currentColor' }} aria-hidden="true" />,
  cancel: <XCircle size={11} aria-hidden="true" />,
  resume: <RotateCcw size={10} aria-hidden="true" />,
  resume_now: <RotateCcw size={10} aria-hidden="true" />,
  // Shown by the row itself, not as an action button.
  review_changes: null,
} as const;

const NO_RAIL: never[] = [];
const noSelect = () => {};

/**
 * The attention center (KT-1658) in the shared side panel (KT-2247): one
 * scroll, by urgency. « Vous attend » holds the rows that need a decision,
 * « En cours » the others, grouped by category, « Récemment » the
 * notifications (KT-1684); an empty section is hidden. The category chips
 * filter all three. Rows carry only the generic facts — title, state, elapsed
 * time, a stalled hint, a link, actions — so a new row type needs no change.
 */
export function ActivityPanel({
  overview,
  failed = false,
  showRecent = false,
  asOf = null,
  onClose,
  onOpenLink,
  onActionSettled,
  handlers = ACTIVITY_ACTION_HANDLERS,
  triggerRef,
  pinned = false,
  onTogglePin,
}: ActivityPanelProps) {
  const { t, locale } = useT();
  const [now, setNow] = useState(() => Date.now());
  // A synchronous per-action guard as well as the disabled button: two clicks
  // in one frame must not stop or resume twice.
  const pending = useRef(new Set<string>());
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<Readonly<Record<string, string>>>({});
  const panelRef = useRef<HTMLElement | null>(null);
  const recentRef = useRef<HTMLElement | null>(null);
  // Full screen under the shell's breakpoint: no pin there, it is a dialog.
  const docked = !useIsMobile(BREAKPOINTS.sm);
  const keptOpen = pinned && docked;
  // Narrow by default, like the Git panel; widening is the reader's choice.
  const [expanded, setExpanded] = useState(false);
  useWidePanel('activity', expanded && docked);

  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);

  const { confirm, dialog } = useConfirm();
  const perform = async (row: ActivityRow, action: ActivityAction) => {
    const handler = handlers[action.id];
    const key = `${row.id}|${action.id}`;
    if (!handler || pending.current.has(key)) return;
    pending.current.add(key);
    try {
      // A retry starts the turn again. Only an explicit zero rules out
      // repeating a tool action, including on an older server or a CLI turn.
      if (action.id === 'resume_agent_turn' && action.args['tool_rounds'] !== '0') {
        const accepted = await confirm({
          title: t('disc.retryAfterToolsTitle'),
          message: t(action.args['tool_rounds'] ? 'disc.retryAfterToolsWarning' : 'activity.quota.retryUncertain'),
          confirmLabel: t('disc.retryAfterToolsConfirm'),
        });
        if (!accepted) return;
      }
      setBusy(new Set(pending.current));
      setErrors(current => {
        const rest = { ...current };
        delete rest[row.id];
        return rest;
      });
      await handler(action.args);
    } catch (error) {
      setErrors(current => ({ ...current, [row.id]: t('activity.action.failed', errorText(action.id, error, t, locale)) }));
    } finally {
      pending.current.delete(key);
      setBusy(new Set(pending.current));
      onActionSettled?.();
    }
  };

  const notifications = useNotifications();
  const [unread] = useState(() => unreadIds(notifications));
  const [jumpToRecent] = useState(() => showRecent || hasUnresolvedAlert(notifications));
  const [filter, setFilter] = useState<ActivityFilter>(readFilter);
  const changeFilter = (next: ActivityFilter) => {
    writeFilter(next);
    setFilter(next);
  };

  // « Récemment » is always on screen while the panel is open: it is read.
  useEffect(() => { markNotificationsSeen(); }, [notifications]);

  useEffect(() => {
    if (jumpToRecent) recentRef.current?.scrollIntoView?.({ block: 'start' });
  }, [jumpToRecent]);

  // Not pinned, a press outside closes it; the bell toggles it on its own.
  const closeRef = useRef(onClose);
  useLayoutEffect(() => { closeRef.current = onClose; });
  useEffect(() => {
    if (keptOpen) return undefined;
    const onPointerDown = (event: PointerEvent) => {
      const panel = panelRef.current;
      const target = event.target;
      if (!panel || !(target instanceof Node) || panel.contains(target)) return;
      if (triggerRef?.current?.contains(target) || insideLayerAbove(panel, target)) return;
      closeRef.current();
    };
    document.addEventListener('pointerdown', onPointerDown);
    return () => document.removeEventListener('pointerdown', onPointerDown);
  }, [keptOpen, triggerRef]);

  const outage = notifications.outage;
  const rows = sortRowsForPanel(overview?.rows ?? []);
  const inFilter = (row: ActivityRow) => filter === 'all' || categoryOfRow(row) === filter;
  const waiting = rows.filter(row => row.compartment === 'needs_decision');
  const progress = rows.filter(row => row.compartment !== 'needs_decision');
  const visibleWaiting = waiting.filter(inFilter);
  const visibleProgress = progress.filter(inFilter);
  const rowCounts = countByCategory(rows, categoryOfRow);
  const recentCounts = countRecent(notifications);
  const counts = Object.fromEntries(
    ACTIVITY_FILTERS.map(id => [id, rowCounts[id] + recentCounts[id]]),
  ) as Record<ActivityFilter, number>;
  const unavailable = overview?.unavailable_sources ?? [];
  const lastKnown = asOf ?? (overview ? new Date(overview.generated_at).getTime() : null);
  const recentShown = outage !== null
    || recentItems(notifications).some(item => filter === 'all' || item.category === filter);
  const stale = outage !== null ? 'true' : undefined;

  const renderRow = (row: ActivityRow) => (
    <ActivityRowItem
      key={row.id}
      row={row}
      now={now}
      stallAfterSecs={overview?.stall_after_secs ?? 0}
      busy={busy}
      stale={outage !== null}
      {...(errors[row.id] === undefined ? {} : { error: errors[row.id] })}
      handlers={handlers}
      onOpenLink={onOpenLink}
      onPerform={perform}
      onReviewed={onActionSettled}
    />
  );

  return (
    <SidePanelShell
      id="activity-panel"
      testId="activity-panel"
      className={expanded ? 'activity-side-panel is-expanded' : 'activity-side-panel'}
      title={t('activity.panel.title')}
      railLabel={t('activity.panel.title')}
      items={NO_RAIL}
      activeId=""
      onSelect={noSelect}
      onClose={onClose}
      closeLabel={t('common.close')}
      closeTestId="activity-panel-close"
      panelRef={panelRef}
      {...(triggerRef === undefined ? {} : { returnFocusRef: triggerRef })}
      landmark={keptOpen}
    >
      <div className="activity-panel">
        {dialog}
        <SidePanelHeaderSlot
          standalone={null}
          actions={docked ? (
            <>
              <IconButton
                size="sm"
                label={expanded ? t('activity.collapsePanel') : t('activity.expandPanel')}
                icon={expanded ? <Minimize2 /> : <Maximize2 />}
                aria-pressed={expanded}
                data-testid="activity-expand"
                onClick={() => setExpanded(value => !value)}
              />
              {onTogglePin && (
                <IconButton
                  size="sm"
                  className="activity-pin"
                  label={t('activity.pin')}
                  icon={<Pin />}
                  aria-pressed={pinned}
                  data-testid="activity-pin"
                  onClick={onTogglePin}
                />
              )}
            </>
          ) : undefined}
        />
        <ActivityFilterChips value={filter} counts={counts} onChange={changeFilter} />
        {outage && lastKnown !== null && (
          <div className="activity-note activity-stale-note" role="status" data-testid="activity-stale">
            {t('activity.stale.asOf', formatTimeOfDay(lastKnown, locale))}
          </div>
        )}
        <div className="activity-panel-scroll">
          {visibleWaiting.length > 0 && (
            <section
              className="activity-section activity-waiting"
              data-section="waiting"
              data-testid="activity-waiting"
              data-stale={stale}
              aria-labelledby="activity-section-waiting"
            >
              <h3 id="activity-section-waiting" className="activity-section-title">
                {t('activity.section.waiting')}
                <span className="activity-compartment-count">{visibleWaiting.length}</span>
              </h3>
              <ul className="activity-list">{visibleWaiting.map(renderRow)}</ul>
            </section>
          )}
          {(visibleProgress.length > 0 || !overview) && (
            <section
              className="activity-section"
              data-section="progress"
              data-testid="progress-tab"
              data-stale={stale}
              aria-labelledby="activity-section-progress"
            >
              <h3 id="activity-section-progress" className="activity-section-title">
                {t('activity.section.progress')}
                {overview && <span className="activity-compartment-count">{visibleProgress.length}</span>}
              </h3>
              {!overview ? (
                <p className="activity-empty"><LoadingState size="sm" message={t('activity.panel.loading')} /></p>
              ) : filter === 'all' ? (
                ACTIVITY_CATEGORIES.map(category => {
                  const group = visibleProgress.filter(row => categoryOfRow(row) === category);
                  if (group.length === 0) return null;
                  const headingId = `activity-category-${category}`;
                  return (
                    <section key={category} className="activity-category" data-category={category} aria-labelledby={headingId}>
                      <h4 id={headingId} className="activity-category-title">
                        {t(`activity.filter.${category}`)}
                        <span className="activity-compartment-count">{group.length}</span>
                      </h4>
                      <ul className="activity-list">{group.map(renderRow)}</ul>
                    </section>
                  );
                })
              ) : (
                <ul className="activity-list">{visibleProgress.map(renderRow)}</ul>
              )}
            </section>
          )}
          <RecentSection
            notifications={notifications}
            now={now}
            filter={filter}
            unread={unread}
            sectionRef={recentRef}
            {...(!keptOpen ? { onLinkFollowed: onClose } : {})}
          />
          {overview && visibleWaiting.length === 0 && visibleProgress.length === 0 && !recentShown && (
            <p className="activity-empty" data-testid="activity-empty">
              {filter === 'all' || counts.all === 0 ? t('notif.empty') : t('notif.empty.filtered')}
            </p>
          )}
        </div>
        {unavailable.length > 0 && (
          <div className="activity-note" role="status">
            {t('activity.panel.unavailable', unavailable.join(', '))}
          </div>
        )}
        {failed && !outage && (
          <div className="activity-note" role="alert">{t('activity.panel.loadError')}</div>
        )}
      </div>
    </SidePanelShell>
  );
}

interface RowItemProps {
  row: ActivityRow;
  now: number;
  stallAfterSecs: number;
  busy: ReadonlySet<string>;
  /** The backend is unreachable: the row is the last known state and cannot be acted on. */
  stale?: boolean;
  error?: string;
  handlers: Readonly<Record<string, ActivityActionHandler>>;
  onOpenLink: (link: ActivityLink) => void;
  onPerform: (row: ActivityRow, action: ActivityAction) => void;
  onReviewed: (() => void) | undefined;
}

function ActivityRowItem({ row, now, busy, stale = false, error, handlers, onOpenLink, onPerform, onReviewed }: RowItemProps) {
  const { t, tp, locale } = useT();
  const [reviewing, setReviewing] = useState(false);
  const reviewId = useId();
  // KT-2089 — a workflow an agent's edit turned off is reviewed inside its row.
  const changedWorkflow = row.actions.find(action => action.kind === 'review_changes')?.args['workflow_id'];
  const started = new Date(row.started_at).getTime();
  const elapsed = formatDuration(now - started);
  const typeLabel = translateOr(t, `activity.type.${row.type}`, humanizeType(row.type));
  const stateLabel = translateOr(t, `activity.state.${row.state}`, humanizeType(row.state));
  const link = row.link ?? null;
  // A workflow awaiting approval carries its line count as data (KT-2127).
  const lineCount = row.type === 'workflow_approval' ? Number(row.detail) : 0;
  const cause = row.cause ? localizeAutoDisableSummary(row.cause, '', t) : null;
  const detail = cause && lineCount === 0 ? cause : row.type === 'workflow_approval' && row.detail
    ? (Number(row.detail) > 0 ? tp('activity.detail.workflowApproval', Number(row.detail)) : t('activity.detail.workflowApprovalNone'))
    // KT-2339 — a paused schedule carries the stored summary: worded here.
    : row.type === 'workflow_paused' && row.detail
    ? localizeAutoDisableSummary(row.detail, '', t)
    // A finished audit counts the questions waiting in its validation discussion.
    : row.type === 'audit_validation'
    ? (!row.detail ? t('activity.detail.auditReady')
      : Number(row.detail) > 0 ? tp('activity.detail.auditQuestions', Number(row.detail)) : t('activity.detail.auditDiscussion'))
    : row.detail;
  const reviewed = cause && lineCount > 0 ? cause : null;
  const silentFor = row.last_activity_at ? formatDuration(now - new Date(row.last_activity_at).getTime()) : null;

  // A row that needs a decision (a workflow awaiting approval, a run stopped
  // on a Gate) waits for a person: no generic pause wording.
  const awaitingApproval = row.compartment === 'needs_decision';
  const wake = row.state === 'paused' && !awaitingApproval
    ? (row.wake_at
      ? t('activity.resumesAt', formatResourceDate(row.wake_at, locale))
      : t(row.quota?.rechecking ? 'activity.quota.rechecking' : 'activity.pausedParked'))
    : null;

  const body = (
    <>
      {awaitingApproval
        ? <ShieldAlert size={12} className="text-warning" aria-hidden="true" />
        : row.state === 'paused'
        ? <Clock size={12} className="text-warning" aria-hidden="true" />
        : row.state === 'queued'
          ? <Clock size={12} className="text-muted" aria-hidden="true" />
          : <Loader2 size={12} className={row.state === 'running' ? 'spin text-accent' : 'text-accent'} aria-hidden="true" />}
      <span className="activity-row-text">
        <span className="activity-row-name">{row.title}</span>
        <span className="activity-row-meta">
          {/* « Vous attend » already says a decision is needed. */}
          {row.compartment === 'unseen_done' && (
            <>
              <span className="activity-row-compartment" data-testid="activity-row-compartment">
                {t(`activity.compartment.${row.compartment}`)}
              </span>
              <span className="activity-row-sep" aria-hidden="true">·</span>
            </>
          )}
          <span>{typeLabel}</span>
          {!awaitingApproval && (
            <>
              <span className="activity-row-sep" aria-hidden="true">·</span>
              <span data-testid="activity-row-state">{stateLabel}</span>
            </>
          )}
          {row.project_name && (
            <>
              <span className="activity-row-sep" aria-hidden="true">·</span>
              <span>{row.project_name}</span>
            </>
          )}
          {detail && (
            <>
              <span className="activity-row-sep" aria-hidden="true">·</span>
              <span className="activity-row-detail" data-testid="activity-row-detail" title={detail}>{detail}</span>
            </>
          )}
          {reviewed && (
            <>
              <span className="activity-row-sep" aria-hidden="true">·</span>
              <span className="activity-row-detail" title={reviewed}>{reviewed}</span>
            </>
          )}
        </span>
      </span>
      <span
        className="activity-row-elapsed"
        data-testid="activity-row-elapsed"
        aria-label={t('activity.elapsedLabel', elapsed)}
      >
        {t('activity.elapsed', elapsed)}
      </span>
    </>
  );

  return (
    <li
      className="activity-row"
      data-testid="activity-row"
      data-row-type={row.type}
      data-state={row.state}
      data-decision={awaitingApproval ? 'true' : undefined}
      data-stalled={row.stalled ? 'true' : undefined}
    >
      <div className="activity-row-main">
        {link ? (
          <button
            type="button"
            className="activity-row-link"
            aria-label={t('activity.open', row.title)}
            {...newTabClickProps(activityLinkPath(link))}
            onClick={() => onOpenLink(link)}
          >
            {body}
          </button>
        ) : (
          <div className="activity-row-link">{body}</div>
        )}
        {/* The decision is taken where the row points: that is its main action. */}
        {awaitingApproval && link && (!changedWorkflow || lineCount > 0) && (
          <Button
            size="sm"
            variant="primary"
            className="activity-decision-btn"
            data-testid="activity-decision-review"
            aria-label={t('activity.action.on', t('activity.decision.review'), row.title)}
            {...newTabClickProps(activityLinkPath(link))}
            onClick={() => onOpenLink(link)}
          >
            {t('activity.decision.review')}
          </Button>
        )}
      </div>

      {(row.stalled || wake) && (
        <div className="activity-row-flags">
          {row.stalled && (
            <span className="activity-stalled" data-testid="activity-stalled" title={t('activity.stalledHint')}>
              <TriangleAlert size={11} aria-hidden="true" />
              {t('activity.stalled', silentFor ?? '')}
            </span>
          )}
          {wake && row.quota && (
            <span className="activity-quota" data-testid="activity-quota">
              <strong>{[row.quota.provider, row.quota.model].filter(Boolean).join(' · ') || t('activity.quota.provider')}</strong>
              {' · '}
              {row.quota.reset_at
                ? t('activity.quota.reset', formatResourceDate(row.quota.reset_at, locale))
                : t('activity.quota.unknown')}
            </span>
          )}
          {wake && <span className="activity-wake" data-testid="activity-wake">{wake}</span>}
        </div>
      )}

      {row.actions.some(action => handlers[action.id]) && (
        <div className="activity-row-actions">
          {row.actions.filter(action => handlers[action.id]).map(action => {
            const working = busy.has(`${row.id}|${action.id}`);
            const label = translateOr(t, actionLabelKey(action), humanizeType(action.kind));
            return (
              <button
                key={action.id}
                type="button"
                className="activity-action-btn"
                data-kind={action.kind}
                data-testid={`activity-action-${action.id}`}
                disabled={working || stale}
                aria-label={t('activity.action.on', label, row.title)}
                onClick={() => onPerform(row, action)}
              >
                {working ? <Loader2 size={10} className="spin" aria-hidden="true" /> : ACTION_ICON[action.kind]}
                {working ? t('activity.action.busy') : label}
              </button>
            );
          })}
        </div>
      )}

      {changedWorkflow && (
        <div className="activity-row-actions">
          <Button
            size="sm"
            variant={reviewing || lineCount > 0 ? 'neutral' : 'primary'}
            data-testid="activity-review-changes"
            aria-expanded={reviewing}
            aria-controls={reviewId}
            aria-label={t('activity.action.on', t(reviewing ? 'wf.changes.hide' : 'activity.action.review_changes'), row.title)}
            disabled={stale}
            onClick={() => setReviewing(value => !value)}
          >
            {t(reviewing ? 'wf.changes.hide' : 'activity.action.review_changes')}
          </Button>
        </div>
      )}
      {changedWorkflow && (
        <div id={reviewId} hidden={!reviewing}>
          {reviewing && (
            <WorkflowChangesReview
              workflowId={changedWorkflow}
              onReenabled={() => onReviewed?.()}
              onOpen={() => onOpenLink({ target: 'workflow', id: changedWorkflow })}
            />
          )}
        </div>
      )}

      {error && <div className="activity-row-error" role="alert">{error}</div>}
    </li>
  );
}
