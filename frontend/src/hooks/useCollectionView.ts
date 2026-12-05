import { useCallback, useEffect, useState } from 'react';
import { safeGetItem, safeRemoveItem, safeSetItem } from '../lib/safeStorage';

/** KT-1894 — what a list keeps across reloads: its filters, "favourites only"
 *  and its sort. The search text is not kept: it belongs to the moment. */
export interface CollectionView {
  favoritesOnly: boolean;
  /** Filter id → chosen value; a filter at its default is absent. */
  filters: Readonly<Record<string, string>>;
  sort: string;
  sortReversed: boolean;
}

/** Synced with the server preferences (`lib/uiPreferences.ts`). */
export const COLLECTION_VIEW_PREFIX = 'kronn:collection-view:';

export interface CollectionViewOptions {
  /** The sort a list starts with, and the values it accepts. */
  sort?: string;
  sorts?: readonly string[];
  /** Read once when the list has no saved view yet: a former storage key. */
  migrate?: () => Partial<CollectionView> | null;
  /** Former keys, removed once the view is saved under its own. */
  legacyKeys?: readonly string[];
}

function isStringRecord(value: unknown): value is Record<string, string> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    && Object.values(value).every(entry => typeof entry === 'string');
}

function readView(key: string, options: CollectionViewOptions): CollectionView {
  const defaults: CollectionView = { favoritesOnly: false, filters: {}, sort: options.sort ?? '', sortReversed: false };
  const raw = safeGetItem(key);
  const parse = (text: string): Partial<CollectionView> | null => {
    try { return JSON.parse(text) as Partial<CollectionView>; } catch { return null; }
  };
  const saved = raw === null ? options.migrate?.() ?? null : parse(raw);
  if (!saved || typeof saved !== 'object') return defaults;
  const sort = typeof saved.sort === 'string' && (!options.sorts || options.sorts.includes(saved.sort)) ? saved.sort : defaults.sort;
  return {
    favoritesOnly: saved.favoritesOnly === true,
    filters: isStringRecord(saved.filters) ? saved.filters : {},
    sort,
    sortReversed: saved.sortReversed === true,
  };
}

/** The persisted view of one collection page, keyed by `page`. */
export function useCollectionView(page: string, options: CollectionViewOptions = {}) {
  const key = `${COLLECTION_VIEW_PREFIX}${page}`;
  const [view, setView] = useState<CollectionView>(() => readView(key, options));
  const legacyKeys = options.legacyKeys?.join('\n') ?? '';

  useEffect(() => {
    const json = JSON.stringify(view);
    if (safeGetItem(key) !== json) safeSetItem(key, json);
    // The former keys go once their value lives here.
    for (const legacy of legacyKeys ? legacyKeys.split('\n') : []) {
      if (safeGetItem(legacy) !== null) safeRemoveItem(legacy);
    }
  }, [key, legacyKeys, view]);

  const setFavoritesOnly = useCallback((favoritesOnly: boolean) => setView(current => ({ ...current, favoritesOnly })), []);
  const setFilter = useCallback((id: string, value: string) => setView(current => {
    const filters = { ...current.filters };
    if (value === '') delete filters[id];
    else filters[id] = value;
    return { ...current, filters };
  }), []);
  const clearFilters = useCallback(() => setView(current => ({ ...current, favoritesOnly: false, filters: {} })), []);
  const setSort = useCallback((sort: string) => setView(current => ({ ...current, sort })), []);
  const setSortReversed = useCallback((sortReversed: boolean) => setView(current => ({ ...current, sortReversed })), []);

  return { view, setFavoritesOnly, setFilter, clearFilters, setSort, setSortReversed };
}
