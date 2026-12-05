// A side panel the reader widened folds the page's list to its rail, so the
// selection stays in view; the list comes back when the panel narrows or closes.
import { useCallback, useEffect, useState, useSyncExternalStore } from 'react';

const widePanels = new Set<string>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach(listener => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
const anyWide = () => widePanels.size > 0;

/** Declares the panel `id` widened while `expanded` is true and it is mounted. */
export function useWidePanel(id: string, expanded: boolean): void {
  useEffect(() => {
    if (!expanded) return;
    widePanels.add(id);
    notify();
    return () => {
      widePanels.delete(id);
      notify();
    };
  }, [id, expanded]);
}

/** True while any side panel is widened. */
export function useSidePanelWide(): boolean {
  return useSyncExternalStore(subscribe, anyWide, () => false);
}

/**
 * Whether the page's list is folded by a widened panel, and a way to show it
 * anyway (its rail stays clickable). The choice lasts until the panel narrows.
 */
export function useListFoldedByWidePanel(): [boolean, () => void] {
  const wide = useSidePanelWide();
  const [shownAnyway, setShownAnyway] = useState(false);
  if (!wide && shownAnyway) setShownAnyway(false);
  const showAnyway = useCallback(() => setShownAnyway(true), []);
  return [wide && !shownAnyway, showAnyway];
}
