import { useEffect, useRef } from 'react';

/**
 * Calls `poll` every `intervalMs` while the tab is visible, and once when it
 * becomes visible again: a collection changed elsewhere (API, agent, another
 * browser) shows up without a reload.
 */
export function usePollWhileVisible(poll: () => void, intervalMs: number): void {
  const pollRef = useRef(poll);
  useEffect(() => { pollRef.current = poll; });
  useEffect(() => {
    const tick = () => {
      if (document.visibilityState === 'visible') pollRef.current();
    };
    const timer = window.setInterval(tick, intervalMs);
    document.addEventListener('visibilitychange', tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', tick);
    };
  }, [intervalMs]);
}
