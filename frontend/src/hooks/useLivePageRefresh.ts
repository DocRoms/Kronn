import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import type { LivePageRefreshRequest } from '../lib/live-page-sandbox';
import type { LivePageDetail } from '../types/generated';

/** The workflow a page asked to run, until a person agrees in Kronn. */
interface Held { request: LivePageRefreshRequest; workflow: string; seen: string }
/** The document that asked. The same page opened again is another visit, and the same visit
 * may reload its frame: neither gets an answer meant for the one before. */
interface Asker { visit: object; document: string }
type Answer = { ok: true; run_id: string } | { ok: false; code: string; error: string };

export interface LivePageRefreshConfirm {
  pending: Held | null;
  confirm: () => void;
  cancel: () => void;
}

/**
 * KT-2523 — `kronn.data.refresh(name)`. The server says which workflow fills the data and
 * whether an approval already given covers it; if not, Kronn's own card asks. One request at a
 * time, never sent twice, and answered only to the document that asked.
 */
export function useLivePageRefresh(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  detail: LivePageDetail | null,
): {
  refreshData: (request: LivePageRefreshRequest) => void;
  refreshConfirm: LivePageRefreshConfirm;
  /** The frame has a new document: what the one before asked for is dropped. */
  forgetRefresh: () => void;
} {
  const pageId = detail?.id ?? null;
  const shown = detail ? `${detail.id}\u0000${detail.revision.id}` : null;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const visit = useMemo(() => ({}), [shown]);
  const visitRef = useRef<object>(visit);
  useLayoutEffect(() => { visitRef.current = visit; }, [visit]);
  const asking = useRef<Asker | null>(null);
  const [held, setHeld] = useState<(Held & { asker: Asker }) | null>(null);
  const pending = held && held.asker.visit === visit ? held : null;

  const reply = useCallback((request: LivePageRefreshRequest, asker: Asker, answer: Answer) => {
    if (asking.current !== asker) return;
    asking.current = null;
    if (visitRef.current !== asker.visit) return;
    iframeRef.current?.contentWindow?.postMessage({
      type: 'kronn:page-refresh-result', version: 1, channel_id: channelId, request_id: request.requestId, ...answer,
    }, '*');
  }, [channelId, iframeRef]);

  const send = useCallback((request: LivePageRefreshRequest, page: string, asker: Asker, seen?: string) => {
    pagesApi.refreshDataset(page, request.dataset, seen).then(
      answer => {
        if (answer.state === 'launched') reply(request, asker, { ok: true, run_id: answer.run_id });
        else if (answer.state === 'refused') reply(request, asker, { ok: false, code: answer.reason, error: answer.message });
        else if (asking.current === asker && visitRef.current === asker.visit) {
          setHeld({ request, workflow: answer.workflow_name, seen: answer.seen, asker });
        }
      },
      (cause: unknown) => {
        // Without a refusal from the server, the workflow may be running.
        const said = cause instanceof ApiRequestError && cause.code && cause.code !== 'launch_outcome_unknown';
        reply(request, asker, {
          ok: false,
          code: said ? 'failed' : 'outcome_unknown',
          error: cause instanceof Error ? cause.message : String(cause),
        });
      },
    );
  }, [reply]);

  const refreshData = useCallback((request: LivePageRefreshRequest) => {
    if (!pageId || !shown) return;
    const document = request.requestId.slice(0, request.requestId.lastIndexOf('-') + 1);
    if (asking.current?.visit === visit && asking.current.document === document) {
      iframeRef.current?.contentWindow?.postMessage({
        type: 'kronn:page-refresh-result', version: 1, channel_id: channelId, request_id: request.requestId,
        ok: false, code: 'busy', error: 'Another refresh of this page is waiting.',
      }, '*');
      return;
    }
    const asker = { visit, document };
    asking.current = asker;
    setHeld(null);
    send(request, pageId, asker);
  }, [channelId, iframeRef, pageId, send, shown, visit]);

  const confirm = useCallback(() => {
    if (!pending || !pageId) return;
    setHeld(null);
    send(pending.request, pageId, pending.asker, pending.seen);
  }, [pageId, pending, send]);

  const cancel = useCallback(() => {
    if (!pending) return;
    setHeld(null);
    reply(pending.request, pending.asker, { ok: false, code: 'not_delegated', error: 'The refresh was not confirmed in Kronn.' });
  }, [pending, reply]);

  const forgetRefresh = useCallback(() => {
    asking.current = null;
    setHeld(null);
  }, []);

  return { refreshData, refreshConfirm: { pending, confirm, cancel }, forgetRefresh };
}
