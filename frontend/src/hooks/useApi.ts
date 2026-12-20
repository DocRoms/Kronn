import { useState, useEffect, useCallback, useRef } from 'react';
import { onBackendRecovered } from '../lib/backendReachability';

interface UseApiState<T> {
  data: T | null;
  loading: boolean;
  /** True only on the very first fetch (data is null). False during refetches. */
  initialLoading: boolean;
  /** True after at least one successful response, including an empty response. */
  hasLoaded: boolean;
  error: string | null;
  refetch: () => void;
  /** Refetch for a background poll: no loading flag, no error, stale data kept on failure. */
  pollRefetch: () => void;
}

/**
 * Generic hook for API calls with loading/error states.
 * Uses a request counter so only the latest fetch wins (prevents race conditions).
 *
 * Stale-while-revalidate: during a refetch, the previous data stays visible
 * and `loading` is true but `initialLoading` is false. This prevents the
 * "flash of empty state" when navigating back to a page.
 */
export function useApi<T>(
  fetcher: () => Promise<T>,
  deps: unknown[] = [],
): UseApiState<T> {
  const [data, setData] = useState<T | null>(null);
  const [loading, setLoading] = useState(true);
  const [hasLoaded, setHasLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestId = useRef(0);

  const pollInFlight = useRef(false);
  const loudInFlight = useRef(false);

  const run = useCallback(async (silent: boolean) => {
    // A poll never bumps the counter: it cannot invalidate a visible fetch or
    // an earlier poll, and a poll still waiting makes the next tick skip.
    // A visible fetch has priority: a poll started beside it could resolve
    // first and be overwritten by older data, or never clear `loading`.
    if (silent && (pollInFlight.current || loudInFlight.current)) return;
    const thisRequest = silent ? requestId.current : ++requestId.current;
    if (silent) pollInFlight.current = true;
    else {
      loudInFlight.current = true;
      setLoading(true);
      setError(null);
    }
    // Don't reset data to null — keep stale data visible during refetch
    try {
      const result = await fetcher();
      // Only apply result if no newer fetch started meanwhile
      if (thisRequest === requestId.current) {
        setData(result);
        setHasLoaded(true);
        if (silent) setError(null);
      }
    } catch (e) {
      if (thisRequest === requestId.current && !silent) {
        setError(e instanceof Error ? e.message : 'Unknown error');
        // Keep previous data on error — don't setData(null).
        // This prevents the UI from flashing empty when a transient error occurs
        // (e.g. SQLITE_BUSY during concurrent writes).
      }
    } finally {
      if (silent) pollInFlight.current = false;
      else if (thisRequest === requestId.current) {
        loudInFlight.current = false;
        setLoading(false);
      }
    }
    // The `deps` parameter is the whole point of this generic hook — each
    // caller passes its own dep array. The `react-hooks/use-memo` rule
    // (new in eslint-plugin-react-hooks v7+) wants a literal array here,
    // which defeats the hook. Suppression is correct; the contract is
    // documented at the parameter declaration.
    // eslint-disable-next-line react-hooks/use-memo, react-hooks/exhaustive-deps
  }, deps);

  const fetch = useCallback(() => run(false), [run]);
  const pollRefetch = useCallback(() => { void run(true); }, [run]);

  useEffect(() => {
    fetch();
  }, [fetch]);

  // A load that failed while the backend was restarting retries on its own
  // once it answers, instead of leaving the page empty.
  useEffect(
    () => onBackendRecovered(() => {
      if (error !== null) void fetch();
    }),
    [error, fetch],
  );

  return {
    data,
    loading,
    initialLoading: loading && !hasLoaded,
    hasLoaded,
    error,
    refetch: fetch,
    pollRefetch,
  };
}
