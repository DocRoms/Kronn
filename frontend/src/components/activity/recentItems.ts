// KT-2247 — what « Récemment » lists, shared by the section and the panel's chips.
import { countByCategory } from '../../lib/activityFilters';
import type {
  HistoryEntry,
  NoticeEntry,
  NotificationCategory,
  NotificationsSnapshot,
  ServerErrorEntry,
} from '../../lib/notifications';

export type RecentItem =
  | { kind: 'notice'; key: string; category: NotificationCategory; entry: NoticeEntry }
  | { kind: 'error'; key: string; category: NotificationCategory; entry: ServerErrorEntry }
  | { kind: 'history'; key: string; category: NotificationCategory; entry: HistoryEntry };

/** What « Récemment » lists: the notices, the pending errors, then what is over. */
export function recentItems({ notices, errors, history }: NotificationsSnapshot): RecentItem[] {
  return [
    ...notices.map((entry): RecentItem => ({ kind: 'notice', key: entry.id, category: entry.category, entry })),
    ...errors.map((entry): RecentItem => ({ kind: 'error', key: entry.id, category: entry.category, entry })),
    ...history.map((entry): RecentItem => ({ kind: 'history', key: entry.id, category: entry.category, entry })),
  ];
}

/** The ids not read yet: they stay first while the panel that showed them is open. */
export function unreadIds({ notices, errors }: NotificationsSnapshot): ReadonlySet<string> {
  return new Set([...notices, ...errors].filter(entry => !entry.seen).map(entry => entry.id));
}

/** The chips' counts of « Récemment »; the outage is a Kronn entry. */
export function countRecent(notifications: NotificationsSnapshot) {
  const counts = countByCategory(recentItems(notifications), item => item.category);
  if (notifications.outage) {
    counts.all += 1;
    counts.kronn += 1;
  }
  return counts;
}
