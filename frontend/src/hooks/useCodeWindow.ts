import { useEffect, useState, useSyncExternalStore } from 'react';
import { codeWindowSnapshot, secondsLeft, subscribeCodeWindow } from '../lib/strongCodeWindow';

/** KT-2152 — seconds the code typed in this tab stays valid, 0 when none does. */
export function useCodeWindowSeconds(): number {
  const live = useSyncExternalStore(subscribeCodeWindow, codeWindowSnapshot, codeWindowSnapshot);
  const [, tick] = useState(0);
  useEffect(() => {
    if (!live) return;
    const timer = setInterval(() => tick(count => count + 1), 1000);
    return () => clearInterval(timer);
  }, [live]);
  return secondsLeft(live);
}
