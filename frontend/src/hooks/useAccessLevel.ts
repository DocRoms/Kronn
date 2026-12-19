// KT-2103 — the access level of a scope (the stored trust level), read once
// and again whenever a level changes anywhere on the page.
import { useCallback, useEffect, useState } from 'react';
import { trust as trustApi } from '../lib/api';
import type { StatusTone } from '../components/ui/statusTones';
import type { TrustLevel, TrustScopeView } from '../types/generated';

export type AccessTarget =
  | { scope: 'instance' }
  | { scope: 'room'; id: string }
  | { scope: 'workflow'; id: string };

/** The event TrustLevel.tsx listens to as well, so both stay in step. */
export const ACCESS_LEVEL_CHANGED = 'kronn:trust-changed';

export const ACCESS_LEVELS: readonly TrustLevel[] = ['standard', 'trusted', 'full'];
export const ACCESS_RANK: Record<TrustLevel, number> = { standard: 0, trusted: 1, full: 2 };

/** The tone of a level: the higher, the louder; the text always names it. */
export function accessLevelTone(level: TrustLevel): StatusTone {
  if (level === 'full') return 'warning';
  return level === 'trusted' ? 'info' : 'neutral';
}

export const announceAccessChange = () => window.dispatchEvent(new CustomEvent(ACCESS_LEVEL_CHANGED));

function read(target: AccessTarget): Promise<TrustScopeView> {
  return target.scope === 'instance' ? trustApi.instance() : trustApi.get(target.scope, target.id);
}

/** A failed read shows nothing rather than a wrong level. */
export function useAccessLevel(target: AccessTarget) {
  const key = 'id' in target ? `${target.scope}:${target.id}` : target.scope;
  const [loaded, setLoaded] = useState<{ key: string; view: TrustScopeView | null } | null>(null);
  const refresh = useCallback(() => {
    Promise.resolve()
      .then(() => read(target))
      .then(view => setLoaded({ key, view: view ?? null }))
      .catch(() => setLoaded({ key, view: null }));
    // `target` is rebuilt every render; `key` is its identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  useEffect(() => {
    refresh();
    window.addEventListener(ACCESS_LEVEL_CHANGED, refresh);
    return () => window.removeEventListener(ACCESS_LEVEL_CHANGED, refresh);
  }, [refresh]);
  return { view: loaded?.key === key ? loaded.view : null, refresh };
}
