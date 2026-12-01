import { useCallback, useEffect, useRef, useState } from 'react';
import { activity as activityApi } from '../lib/api';
import {
  ACTIVITY_POLL_BUSY_MS,
  ACTIVITY_POLL_IDLE_MS,
  isAnythingRunning,
  sameActivity,
} from '../lib/activity';
import type { ActivityOverview, WsMessage } from '../types/generated';
import { useWebSocket } from './useWebSocket';

/** Run updates come in bursts (each step flip): one read per burst. */
export const ACTIVITY_PUSH_COALESCE_MS = 300;

/**
 * What is running in Kronn, read from the aggregation endpoint (KT-1658). It
 * polls quickly while something moves and slowly when idle; a failed poll keeps
 * the last good view and flags `failed` so the panel can say it may be stale.
 * A workflow run update pushed over the WebSocket reads it at once, so a run
 * that stops on a Gate reaches the bell without waiting for the idle poll; each
 * (re)connection reads it again for what was pushed while the socket was down.
 */
export function useActivityOverview() {
  const [overview, setOverview] = useState<ActivityOverview | null>(null);
  const [failed, setFailed] = useState(false);
  /** When the overview shown was last read: the "as of" of a view greyed by an outage. */
  const [updatedAt, setUpdatedAt] = useState<number | null>(null);
  const alive = useRef(true);

  const refetch = useCallback(async () => {
    try {
      const next = await activityApi.overview();
      if (!alive.current) return;
      // Same rows: keep the object, so a quiet poll renders nothing.
      setOverview(previous => (sameActivity(previous, next) ? previous : next));
      setFailed(false);
      setUpdatedAt(Date.now());
    } catch {
      if (alive.current) setFailed(true);
    }
  }, []);

  const busy = isAnythingRunning(overview);

  const pushTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const onPush = useCallback((message: WsMessage) => {
    if (message.type !== 'workflow_run_updated' || pushTimer.current !== undefined) return;
    pushTimer.current = setTimeout(() => {
      pushTimer.current = undefined;
      void refetch();
    }, ACTIVITY_PUSH_COALESCE_MS);
  }, [refetch]);
  const onReconnect = useCallback(() => { void refetch(); }, [refetch]);
  useWebSocket(onPush, onReconnect);
  useEffect(() => () => clearTimeout(pushTimer.current), []);

  // One read on mount, and again whenever the tab comes back to the front.
  useEffect(() => {
    alive.current = true;
    void refetch();
    const onVisibilityChange = () => {
      if (document.visibilityState === 'visible') void refetch();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      alive.current = false;
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [refetch]);

  // The pace changes with `busy`; re-arming the timer must not read again.
  useEffect(() => {
    const interval = setInterval(() => { void refetch(); }, busy ? ACTIVITY_POLL_BUSY_MS : ACTIVITY_POLL_IDLE_MS);
    return () => clearInterval(interval);
  }, [refetch, busy]);

  return { overview, failed, updatedAt, refetch };
}
