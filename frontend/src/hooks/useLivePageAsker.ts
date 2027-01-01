import { useCallback, useLayoutEffect, useMemo, useRef } from 'react';
import type { LivePageDetail } from '../types/generated';

/** The document that asked. The same page opened again is another visit, and the same visit
 * may reload its frame: neither gets an answer meant for the one before. */
export interface LivePageAsker { visit: object; document: string }

/** KT-2774 — one request at a time of what a page asks Kronn, answered only to its document. */
export function useLivePageAsker(detail: LivePageDetail | null) {
  const shown = detail ? `${detail.id}\u0000${detail.revision.id}` : null;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const visit = useMemo(() => ({}), [shown]);
  const visitRef = useRef<object>(visit);
  useLayoutEffect(() => { visitRef.current = visit; }, [visit]);
  const asking = useRef<LivePageAsker | null>(null);

  /** `null`: this document already waits for an answer. */
  const begin = useCallback((requestId: string): LivePageAsker | null => {
    const document = requestId.slice(0, requestId.lastIndexOf('-') + 1);
    if (asking.current?.visit === visit && asking.current.document === document) return null;
    asking.current = { visit, document };
    return asking.current;
  }, [visit]);
  const waits = useCallback((asker: LivePageAsker) => asking.current === asker && visitRef.current === asker.visit, []);
  /** Ends the request; whether its document is still there to be told. */
  const finish = useCallback((asker: LivePageAsker) => {
    const here = waits(asker);
    if (asking.current === asker) asking.current = null;
    return here;
  }, [waits]);
  const forget = useCallback(() => { asking.current = null; }, []);
  return { visit, begin, waits, finish, forget };
}
