import { useState, type Ref } from 'react';
import { Check, CircleAlert, CircleCheck, Copy, Loader2, RefreshCw, TriangleAlert } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { BACKEND_CHECK_NOW_EVENT } from '../../hooks/useBackendMonitor';
import { formatTimeOfDay, splitOutageDuration } from '../../lib/activity';
import type { ActivityFilter } from '../../lib/activityFilters';
import {
  acknowledgeServerError,
  clearNotificationHistory,
  dismissNotice,
  isUrgentNotice,
  serverErrorDetails,
  type HistoryEntry,
  type NoticeEntry,
  type NotificationsSnapshot,
  type ServerErrorEntry,
} from '../../lib/notifications';
import { AppLink } from '../AppLink';
import { recentItems, type RecentItem } from './recentItems';
import '../ui/visuallyHidden.css';

export interface RecentSectionProps {
  notifications: NotificationsSnapshot;
  now: number;
  filter: ActivityFilter;
  /** Read when the panel opened: shown first, with a dot. */
  unread: ReadonlySet<string>;
  /** A notice's link was followed. */
  onLinkFollowed?: () => void;
  sectionRef?: Ref<HTMLElement>;
}

/** `10 s`, `1 min 12`, `2 h 05`: worded per locale, never as a clock. */
function outageLength(t: (key: string, ...args: (string | number)[]) => string, ms: number): string {
  const { unit, first, second } = splitOutageDuration(ms);
  return t(`notif.duration.${unit}`, first, second);
}

/**
 * « Récemment » (KT-1684's Notifications tab, a section since KT-2247): the
 * outage first whatever the filter, then the notices and server errors, unread
 * first, then the session's history with its own clear action. Hidden when empty.
 */
export function RecentSection({ notifications, now, filter, unread, onLinkFollowed, sectionRef }: RecentSectionProps) {
  const { t, locale } = useT();
  const { outage, history } = notifications;
  const items = recentItems(notifications);
  const visible = filter === 'all' ? items : items.filter(item => item.category === filter);
  const isUnread = (item: RecentItem) => item.kind !== 'history' && (unread.has(item.key) || !item.entry.seen);
  const ordered = [
    ...visible.filter(isUnread),
    ...visible.filter(item => item.kind !== 'history' && !isUnread(item)),
    ...visible.filter(item => item.kind === 'history'),
  ];
  if (!outage && ordered.length === 0) return null;

  const renderItem = (item: RecentItem) =>
    item.kind === 'notice'
      ? <NoticeRow key={item.key} entry={item.entry} unread={isUnread(item)} {...(onLinkFollowed === undefined ? {} : { onLinkFollowed })} />
      : item.kind === 'error'
        ? <ServerErrorRow key={item.key} entry={item.entry} unread={isUnread(item)} />
        : <HistoryRow key={item.key} entry={item.entry} />;

  return (
    <section
      ref={sectionRef}
      className="activity-section"
      data-section="recent"
      data-testid="notifications-tab"
      aria-labelledby="activity-section-recent"
      tabIndex={-1}
    >
      <h3 id="activity-section-recent" className="activity-section-title">
        {t('activity.section.recent')}
        <span className="activity-compartment-count">{ordered.length + (outage ? 1 : 0)}</span>
      </h3>
      {outage && (
        <div className="notif-outage" role="alert" data-testid="notif-outage" aria-label={t('notif.outage.section')}>
          <CircleAlert size={14} aria-hidden="true" className="notif-outage-icon" />
          <div className="notif-body">
            <span className="notif-title" data-testid="notif-outage-title">
              {t('notif.outage.title', outageLength(t, now - outage.since))}
            </span>
            <span className="notif-meta">{t('notif.outage.since', formatTimeOfDay(outage.since, locale))}</span>
          </div>
          <button
            type="button"
            className="notif-btn"
            data-testid="notif-outage-retry"
            onClick={() => window.dispatchEvent(new Event(BACKEND_CHECK_NOW_EVENT))}
          >
            <RefreshCw size={10} aria-hidden="true" />
            {t('notif.outage.retry')}
          </button>
        </div>
      )}
      {ordered.length > 0 && <ul className="activity-list">{ordered.map(renderItem)}</ul>}
      {history.length > 0 && (
        <div className="notif-footer">
          <button type="button" className="notif-btn" data-testid="notif-clear" onClick={clearNotificationHistory}>
            {t('notif.history.clear')}
          </button>
        </div>
      )}
    </section>
  );
}

/** Not read when the panel opened: a dot, and the words for a screen reader. */
function UnreadMark() {
  const { t } = useT();
  return (
    <span className="notif-unread" data-testid="notif-unread">
      <span className="ui-visually-hidden">{t('notif.unread')}</span>
    </span>
  );
}

/** A notice of the install: what is wrong, the one place that fixes it, and
 *  a way to put it away when it is only information. */
function NoticeRow({ entry, unread, onLinkFollowed }: { entry: NoticeEntry; unread: boolean; onLinkFollowed?: () => void }) {
  const { t } = useT();
  const [first = '', second = ''] = entry.args ?? [];
  let title: string | null = null;
  let body: string;
  let linkText: string | null = null;
  const building = entry.kind === 'native_build' && (first === 'building' || first === 'restarting');
  const ready = (entry.kind === 'native_build' && first === 'ready')
    || (entry.kind === 'pull_request_ci' && first === 'green');
  switch (entry.kind) {
    case 'native_build':
      title = t(`notif.build.${first}.title`);
      body = t(`notif.build.${first}.body`);
      break;
    case 'token_refused':
      title = t('authFailure.banner.title');
      body = t('authFailure.banner.body', entry.label ?? '');
      linkText = t('authFailure.banner.fix', entry.label ?? '');
      break;
    case 'key_locked':
      body = first ? `${t('keyLocked.banner')} ${t('keyLocked.clearCredentials', first)}` : t('keyLocked.banner');
      linkText = t('keyLocked.restoreLink');
      break;
    case 'key_beside_data':
      // Plain words here; the technical detail is in Settings > Recovery.
      title = t('notif.protect.title');
      body = t('notif.protect.body');
      linkText = t('notif.protect.create');
      break;
    case 'credentials_unavailable':
      body = t('keyLocked.credentialsUnavailable', first);
      break;
    case 'pull_request_ci':
      title = t(`notif.pullRequestCi.${first}`);
      body = second;
      linkText = t('notif.pullRequestCi.open');
      break;
    case 'update_available':
      body = t('app.updateAvailable', first, second);
      linkText = t('app.updateOpenRelease');
      break;
    default:
      body = first;
  }
  return (
    <li
      className="notif-row"
      data-testid="notif-notice"
      data-kind={entry.kind}
      data-build={building ? 'active' : ready && entry.kind === 'native_build' ? 'ready' : undefined}
      data-category={entry.category}
      data-unread={unread || undefined}
      // The banners these replace were alerts: what stops work is still announced.
      role={isUrgentNotice(entry) ? 'alert' : undefined}
    >
      {unread && <UnreadMark />}
      {building ? <Loader2 size={13} aria-hidden="true" className="spin" />
        : ready ? <CircleCheck size={13} aria-hidden="true" className="notif-resolved-icon" />
        : <TriangleAlert size={13} aria-hidden="true" className="notif-error-icon" />}
      <div className="notif-body">
        {title && <span className="notif-title">{title}</span>}
        <span className={title ? 'notif-meta notif-message' : 'notif-title notif-message'}>{body}</span>
        {(entry.link || entry.dismiss) && (
          <span className="notif-actions">
            {entry.link && linkText && (entry.external ? (
              <a href={entry.link} target="_blank" rel="noreferrer" className="notif-btn" data-testid={`notif-notice-link-${entry.id}`}>
                {linkText}
              </a>
            ) : (
              <span onClick={onLinkFollowed}>
                <AppLink to={entry.link} className="notif-btn" data-testid={`notif-notice-link-${entry.id}`}>
                  {linkText}
                </AppLink>
              </span>
            ))}
            {entry.dismiss && (
              <button type="button" className="notif-btn" data-testid={`notif-notice-dismiss-${entry.id}`} onClick={() => dismissNotice(entry.id)}>
                {entry.kind !== 'key_beside_data' && <Check size={10} aria-hidden="true" />}
                {t(entry.kind === 'key_beside_data' ? 'notif.protect.later' : 'notif.error.ack')}
              </button>
            )}
          </span>
        )}
      </div>
    </li>
  );
}

function ServerErrorRow({ entry, unread }: { entry: ServerErrorEntry; unread: boolean }) {
  const { t, locale } = useT();
  const [copied, setCopied] = useState(false);

  const copy = () => {
    navigator.clipboard.writeText(serverErrorDetails(entry)).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1000);
    }).catch(() => {
      // The clipboard can be refused on an insecure context: nothing to say.
    });
  };

  return (
    <li className="notif-row" data-testid="notif-error" data-status={entry.status} data-category={entry.category} data-unread={unread || undefined}>
      {unread && <UnreadMark />}
      <TriangleAlert size={13} aria-hidden="true" className="notif-error-icon" />
      <div className="notif-body">
        <span className="notif-title">
          {`HTTP ${entry.status} · ${entry.method} ${entry.route}`}
          {entry.count > 1 && <span className="notif-count" data-testid="notif-error-count">{` · ×${entry.count}`}</span>}
          {` · ${formatTimeOfDay(entry.lastAt, locale)}`}
        </span>
        {entry.message && <span className="notif-meta notif-message">{entry.message}</span>}
        <span className="notif-actions">
          <button type="button" className="notif-btn" data-testid="notif-error-copy" onClick={copy}>
            {copied ? <Check size={10} aria-hidden="true" /> : <Copy size={10} aria-hidden="true" />}
            {copied ? t('notif.error.copied') : t('notif.error.copy')}
          </button>
          <button
            type="button"
            className="notif-btn"
            data-testid="notif-error-ack"
            onClick={() => acknowledgeServerError(entry.id)}
          >
            <Check size={10} aria-hidden="true" />
            {t('notif.error.ack')}
          </button>
        </span>
      </div>
    </li>
  );
}

function HistoryRow({ entry }: { entry: HistoryEntry }) {
  const { t, locale } = useT();
  if (entry.kind === 'outage') {
    return (
      <li className="notif-row notif-row-resolved" data-testid="notif-history" data-kind="outage" data-category={entry.category}>
        <Check size={13} aria-hidden="true" className="notif-resolved-icon" />
        <div className="notif-body">
          <span className="notif-title">{t('notif.outage.resolved', outageLength(t, entry.resolvedAt - entry.since))}</span>
          <span className="notif-meta">{t('notif.outage.resolvedAt', formatTimeOfDay(entry.since, locale), formatTimeOfDay(entry.resolvedAt, locale))}</span>
        </div>
      </li>
    );
  }
  const { error } = entry;
  return (
    <li className="notif-row notif-row-resolved" data-testid="notif-history" data-kind="server_error" data-category={entry.category}>
      <Check size={13} aria-hidden="true" className="notif-resolved-icon" />
      <div className="notif-body">
        <span className="notif-title">
          {`HTTP ${error.status} · ${error.method} ${error.route}`}
          {error.count > 1 && ` · ×${error.count}`}
        </span>
        <span className="notif-meta">{t('notif.error.acknowledgedAt', formatTimeOfDay(entry.resolvedAt, locale))}</span>
      </div>
    </li>
  );
}
