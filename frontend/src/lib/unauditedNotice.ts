// KT-2291 — the « no validated AI audit » notice above a room can be closed; it
// stays closed for that project. The audit itself stays on the project page.
import { safeGetItem, safeSetItem } from './safeStorage';

/** Synced through the server ui-preferences store (see uiPreferences.ts). */
export const UNAUDITED_NOTICE_DISMISSED_KEY = 'kronn:unauditedNoticeDismissed';

function readDismissed(): string[] {
  try {
    const parsed: unknown = JSON.parse(safeGetItem(UNAUDITED_NOTICE_DISMISSED_KEY) ?? '[]');
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === 'string') : [];
  } catch {
    return [];
  }
}

export function isUnauditedNoticeDismissed(projectId: string): boolean {
  return readDismissed().includes(projectId);
}

export function dismissUnauditedNotice(projectId: string): void {
  const ids = readDismissed();
  if (!ids.includes(projectId)) safeSetItem(UNAUDITED_NOTICE_DISMISSED_KEY, JSON.stringify([...ids, projectId]));
}
