/**
 * KT-1896 — favourites of Projects, Tasks and Plugins used to be id sets in
 * localStorage, mirrored to the server with the UI preferences. They are now
 * the object's `pinned`. The server imported its own copy when it upgraded;
 * a browser may still hold a set it never managed to sync (server down, or a
 * snapshot over the size cap). This sends those ids once as pins, then
 * removes the keys.
 */
import { mcps, planning, projects } from './api';
import { ApiRequestError } from './apiRequestError';
import { safeGetItem, safeRemoveItem } from './safeStorage';

export const LEGACY_FAVORITE_SETS: readonly { key: string; pin: (id: string) => Promise<unknown> }[] = [
  { key: 'kronn:collection-favorites:projects', pin: id => projects.update(id, { pinned: true }) },
  { key: 'kronn:collection-favorites:planning', pin: id => planning.update(id, { pinned: true }) },
  { key: 'kronn:collection-favorites:plugins', pin: id => mcps.updateConfig(id, { pinned: true }) },
];

function storedIds(raw: string): string[] {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return [...new Set(parsed.filter((id): id is string => typeof id === 'string' && id.trim() !== ''))];
  } catch {
    return [];
  }
}

/** The server answered: an id it refuses (deleted since) is not worth keeping.
 *  No answer, or a server error, keeps the set for the next start. */
function answered(result: PromiseSettledResult<unknown>): boolean {
  if (result.status === 'fulfilled') return true;
  return result.reason instanceof ApiRequestError && result.reason.body !== undefined;
}

/** Resolves once every set is sent or kept; never throws. */
export async function importLegacyFavorites(): Promise<void> {
  await Promise.all(LEGACY_FAVORITE_SETS.map(async ({ key, pin }) => {
    const raw = safeGetItem(key);
    if (raw === null) return;
    const results = await Promise.allSettled(storedIds(raw).map(pin));
    if (results.every(answered)) safeRemoveItem(key);
  }));
}

/** Boot: waits for the import at most `ms`, so a slow server never holds the
 *  first paint; the import itself carries on. */
export function importLegacyFavoritesWithin(ms: number): Promise<void> {
  return Promise.race([
    importLegacyFavorites(),
    new Promise<void>(resolve => { setTimeout(resolve, ms); }),
  ]);
}
