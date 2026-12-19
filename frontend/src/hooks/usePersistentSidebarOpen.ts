import { useEffect, useState } from 'react';
import { safeSetItem } from '../lib/safeStorage';

function readCollapsed(storageKey: string): boolean {
  try {
    return localStorage.getItem(storageKey) === 'true';
  } catch {
    return false;
  }
}

const ALWAYS_OPEN = () => true;

/**
 * KT-2320 — a collection list's open state. On a phone the list is a drawer
 * over the item, so it opens on the item a route names and closes when the
 * selection moves to another item from outside the list (a link, Back).
 */
export function useCollectionSidebarOpen(isMobile: boolean, selectedId: string | null, desktopOpen: () => boolean = ALWAYS_OPEN) {
  const [sidebarOpen, setSidebarOpen] = useState(() => (isMobile ? selectedId == null : desktopOpen()));
  const [shownId, setShownId] = useState(selectedId);
  if (shownId !== selectedId) {
    setShownId(selectedId);
    if (isMobile && selectedId != null) setSidebarOpen(false);
  }
  return [sidebarOpen, setSidebarOpen] as const;
}

/**
 * Shared collection-sidebar collapse persistence (mirrors Discussions'
 * `kronn:sidebarCollapsed`). Only the desktop rail-collapsed state is
 * durable — a mobile session's transient drawer open/close never writes to
 * storage, so it can't leave a later desktop session starting collapsed.
 */
export function usePersistentSidebarOpen(storageKey: string, isMobile: boolean, selectedId: string | null) {
  const [sidebarOpen, setSidebarOpen] = useCollectionSidebarOpen(isMobile, selectedId, () => !readCollapsed(storageKey));

  useEffect(() => {
    if (isMobile) return;
    safeSetItem(storageKey, String(!sidebarOpen));
  }, [isMobile, sidebarOpen, storageKey]);

  return [sidebarOpen, setSidebarOpen] as const;
}
