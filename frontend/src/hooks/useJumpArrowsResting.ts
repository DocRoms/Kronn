import { useCallback, useEffect, useRef, useState } from 'react';

/** How long the thread's jump arrows stay shown after the last scroll. */
export const JUMP_ARROWS_REST_MS = 2000;

/** At most this far from the bottom, the anchor holds the arrows' room. */
const AT_BOTTOM_PX = 2;

/**
 * KT-2504 — off the thread's bottom the jump arrows float over the messages:
 * they rest `restMs` after the last scroll, so a message's actions under them
 * can be reached. At the bottom the anchor holds their room and they stay.
 * Returns whether they rest, and the call to make on each scroll with the
 * distance left to the bottom.
 */
export function useJumpArrowsResting(
  restMs: number = JUMP_ARROWS_REST_MS,
): [boolean, (distanceFromBottom: number) => void] {
  const [resting, setResting] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const noteScroll = useCallback((distanceFromBottom: number) => {
    if (timer.current !== null) clearTimeout(timer.current);
    timer.current = null;
    setResting(false);
    if (distanceFromBottom <= AT_BOTTOM_PX) return;
    timer.current = setTimeout(() => {
      timer.current = null;
      setResting(true);
    }, restMs);
  }, [restMs]);

  useEffect(() => () => {
    if (timer.current !== null) clearTimeout(timer.current);
  }, []);

  return [resting, noteScroll];
}
