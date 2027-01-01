import { useCallback, useEffect, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import type { LivePageHistory as HistoryOf } from '../types/generated';

/** The history of the Artifact on screen, read again at each new revision. */
export function useLivePageHistory(pageId: string | undefined, revisionId: string | undefined) {
  const [read, setRead] = useState<{ pageId: string; history: HistoryOf } | null>(null);
  useEffect(() => {
    if (!pageId) return;
    let gone = false;
    pagesApi.history(pageId)
      .then(history => { if (!gone) setRead({ pageId, history }); })
      .catch(() => { /* Nothing false is shown: the block stays away. */ });
    return () => { gone = true; };
  }, [pageId, revisionId]);
  const change = useCallback((history: HistoryOf) => { if (pageId) setRead({ pageId, history }); }, [pageId]);
  return { history: read && read.pageId === pageId ? read.history : null, change };
}
