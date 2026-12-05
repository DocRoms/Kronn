import { useCallback, useEffect, useRef, useState } from 'react';

interface ObjectPinsOptions<T> {
  items: readonly T[];
  getId: (item: T) => string;
  /** The favourite as the server last sent it. */
  isPinned: (item: T) => boolean;
  /** Writes the favourite through the object's API. */
  save: (id: string, pinned: boolean) => Promise<unknown>;
  /** Called after a failed save, once the star is back where it was. */
  onError: (error: unknown) => void;
}

/** KT-1896 — a list's favourite is the object's `pinned` field. The star turns
 *  at once, the object's API is called, and a failure puts it back. The value
 *  shown ahead of the server is dropped as soon as the list says the same. */
export function useObjectPins<T>({ items, getId, isPinned, save, onError }: ObjectPinsOptions<T>) {
  const [ahead, setAhead] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const inFlight = useRef(new Set<string>());
  const latest = useRef({ items, getId, isPinned, save, onError });
  useEffect(() => {
    latest.current = { items, getId, isPinned, save, onError };
  });

  const reconcile = useCallback(() => {
    setAhead(current => {
      if (current.size === 0) return current;
      const { items: list, getId: idOf, isPinned: pinnedOf } = latest.current;
      const byId = new Map(list.map(item => [idOf(item), item]));
      const next = new Map(current);
      for (const [id, value] of current) {
        if (inFlight.current.has(id)) continue;
        const item = byId.get(id);
        if (!item || pinnedOf(item) === value) next.delete(id);
      }
      return next.size === current.size ? current : next;
    });
  }, []);

  useEffect(reconcile, [items, reconcile]);

  const isFavorite = useCallback(
    (item: T) => ahead.get(getId(item)) ?? isPinned(item),
    [ahead, getId, isPinned],
  );

  const toggle = useCallback(async (item: T) => {
    const id = latest.current.getId(item);
    // A second click before the answer would send the value the first sent.
    if (inFlight.current.has(id)) return;
    const next = !isFavorite(item);
    inFlight.current.add(id);
    setAhead(current => new Map(current).set(id, next));
    try {
      await latest.current.save(id, next);
      inFlight.current.delete(id);
      reconcile();
    } catch (error) {
      inFlight.current.delete(id);
      setAhead(current => {
        const rolledBack = new Map(current);
        rolledBack.delete(id);
        return rolledBack;
      });
      latest.current.onError(error);
    }
  }, [isFavorite, reconcile]);

  return { isFavorite, toggle };
}
