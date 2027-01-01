import { useCallback, useEffect, useRef, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import type { LivePageApproval } from '../types/generated';

/** KT-2774 — what a page does without a card besides its buttons, for its details. */
export function useLivePageApprovals(pageId: string | null): { approvals: LivePageApproval[]; reloadApprovals: () => void } {
  const [found, setFound] = useState<{ pageId: string; approvals: LivePageApproval[] } | null>(null);
  const latest = useRef(0);
  const reloadApprovals = useCallback(() => {
    const read = ++latest.current;
    if (!pageId) return;
    void Promise.resolve().then(() => pagesApi.approvals(pageId)).then(
      approvals => { if (read === latest.current) setFound({ pageId, approvals }); },
      () => { /* the list keeps its last state: the server checks each one anyway */ },
    );
  }, [pageId]);
  useEffect(() => { reloadApprovals(); }, [reloadApprovals]);
  return { approvals: found && found.pageId === pageId ? found.approvals : [], reloadApprovals };
}
