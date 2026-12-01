// KT-2103 — useAccessLevel for a room that may not be open yet: no target, no
// request. Read again whenever a level changes anywhere on the page.
import { useCallback, useEffect, useState } from 'react';
import { trust as trustApi } from '../lib/api';
import type { TrustScopeView } from '../types/generated';

/** The event useAccessLevel and TrustLevel.tsx listen to. */
const CHANGED = 'kronn:trust-changed';

export function useRoomAccess(roomId: string | null) {
  const [loaded, setLoaded] = useState<{ id: string; view: TrustScopeView | null } | null>(null);
  const refresh = useCallback(() => {
    if (roomId === null) return;
    Promise.resolve()
      .then(() => trustApi.get('room', roomId))
      .then(view => setLoaded({ id: roomId, view: view ?? null }))
      .catch(() => setLoaded({ id: roomId, view: null }));
  }, [roomId]);
  useEffect(() => {
    if (roomId === null) return undefined;
    refresh();
    window.addEventListener(CHANGED, refresh);
    return () => window.removeEventListener(CHANGED, refresh);
  }, [roomId, refresh]);
  return roomId !== null && loaded?.id === roomId ? loaded.view : null;
}
