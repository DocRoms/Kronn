import { useCallback, useLayoutEffect, useRef } from 'react';

/** The card's button ignores clicks this long after it opens: the second click
 *  of a double-click on the Page would otherwise land on it and confirm. */
export const CONFIRM_ARM_MS = 500;

/** `confirm` for a card a Page opened, which `shown` names: never the click that opened it. */
export function useArmedConfirm(shown: unknown, confirm: () => void): () => void {
  const openedAt = useRef(0);
  // Before paint: the button is never clickable while the opening time is stale.
  useLayoutEffect(() => { if (shown) openedAt.current = Date.now(); }, [shown]);
  return useCallback(() => {
    if (Date.now() - openedAt.current >= CONFIRM_ARM_MS) confirm();
  }, [confirm]);
}
