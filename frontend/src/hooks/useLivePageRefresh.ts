import { useCallback, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import type { LivePageRefreshRequest } from '../lib/live-page-sandbox';
import type { LivePageDetail } from '../types/generated';
import { useLivePageAsker, type LivePageAsker as Asker } from './useLivePageAsker';

/** The workflow a page asked to run, until a person agrees in Kronn. */
interface Held {
  request: LivePageRefreshRequest;
  workflow: string;
  seen: string;
  alsoRuns: string[];
  /** KT-2774 — whether the card may offer not to ask again, or why not. */
  canRemember: boolean;
  alwaysAsks?: string;
}
type Answer = { ok: true; run_id: string } | { ok: false; code: string; error: string };

export interface LivePageRefreshConfirm {
  pending: Held | null;
  confirm: (remember: boolean) => void;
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
  /** What the page may do without a card may have changed. */
  onApprovals?: () => void,
): {
  refreshData: (request: LivePageRefreshRequest) => void;
  refreshConfirm: LivePageRefreshConfirm;
  /** The frame has a new document: what the one before asked for is dropped. */
  forgetRefresh: () => void;
} {
  const pageId = detail?.id ?? null;
  const { visit, begin, waits, finish, forget } = useLivePageAsker(detail);
  const [held, setHeld] = useState<(Held & { asker: Asker }) | null>(null);
  const pending = held && held.asker.visit === visit ? held : null;

  const reply = useCallback((request: LivePageRefreshRequest, asker: Asker, answer: Answer) => {
    if (!finish(asker)) return;
    iframeRef.current?.contentWindow?.postMessage({
      type: 'kronn:page-refresh-result', version: 1, channel_id: channelId, request_id: request.requestId, ...answer,
    }, '*');
  }, [channelId, finish, iframeRef]);

  const send = useCallback((request: LivePageRefreshRequest, page: string, asker: Asker, seen?: string, remember = false) => {
    pagesApi.refreshDataset(page, request.dataset, seen, remember).then(
      answer => {
        if (remember || answer.state === 'confirm') onApprovals?.();
        if (answer.state === 'launched') reply(request, asker, { ok: true, run_id: answer.run_id });
        else if (answer.state === 'refused') reply(request, asker, { ok: false, code: answer.reason, error: answer.message });
        else if (waits(asker)) {
          setHeld({
            request, workflow: answer.workflow_name, seen: answer.seen, alsoRuns: answer.also_runs, asker, canRemember: answer.can_remember,
            ...(answer.always_asks === undefined ? {} : { alwaysAsks: answer.always_asks }),
          });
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
  }, [onApprovals, reply, waits]);

  const refreshData = useCallback((request: LivePageRefreshRequest) => {
    if (!pageId) return;
    const asker = begin(request.requestId);
    if (!asker) {
      iframeRef.current?.contentWindow?.postMessage({
        type: 'kronn:page-refresh-result', version: 1, channel_id: channelId, request_id: request.requestId,
        ok: false, code: 'busy', error: 'Another refresh of this page is waiting.',
      }, '*');
      return;
    }
    setHeld(null);
    send(request, pageId, asker);
  }, [begin, channelId, iframeRef, pageId, send]);

  const confirm = useCallback((remember: boolean) => {
    if (!pending || !pageId) return;
    setHeld(null);
    send(pending.request, pageId, pending.asker, pending.seen, remember);
  }, [pageId, pending, send]);

  const cancel = useCallback(() => {
    if (!pending) return;
    setHeld(null);
    reply(pending.request, pending.asker, { ok: false, code: 'not_delegated', error: 'The refresh was not confirmed in Kronn.' });
  }, [pending, reply]);

  const forgetRefresh = useCallback(() => {
    forget();
    setHeld(null);
  }, [forget]);

  return { refreshData, refreshConfirm: { pending, confirm, cancel }, forgetRefresh };
}
