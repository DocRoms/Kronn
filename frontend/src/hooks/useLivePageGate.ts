import { useCallback, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import {
  postLivePageGateResult, type LivePageGateRefusal, type LivePageGateRequest, type LivePageRun,
} from '../lib/live-page-runs';
import type { LivePageDetail, RunStatus } from '../types/generated';
import { useLivePageAsker, type LivePageAsker } from './useLivePageAsker';

/** A Gate decision a Page asked for, held until Kronn's own card confirms it. */
export interface LivePagePendingGate {
  request: LivePageGateRequest;
  run: LivePageRun;
  workflow: string;
  /** Named when the page decides in every project. */
  project?: string;
  /** What the card shows, which the server compares when it decides. */
  seen: string;
  /** KT-2774 — whether the card may offer not to ask again for this answer. */
  canRemember: boolean;
}

type GateResult = { ok: boolean; status?: RunStatus; error?: string; code?: LivePageGateRefusal };

/** The host card's side: the decision on hold, and its two answers. */
export interface LivePageGateConfirm {
  pending: LivePagePendingGate | null;
  confirm: (remember: boolean) => void;
  cancel: () => void;
}

/**
 * `kronn.gates.decide`: a decision goes through only for a Page that declares
 * `content="decide"`, on a run of its list that waits for one. The server
 * decides at once what a person already agreed to for this Page, this Gate and
 * this answer; for the rest Kronn's own card asks, and only its click decides:
 * the Page's markup, written by its author, never does. One Gate per gesture.
 */
export function useLivePageGate(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  detail: LivePageDetail | null,
  decides: boolean,
  runOf: (runId: string) => LivePageRun | undefined,
  onApprovals?: () => void,
): { decideGate: (request: LivePageGateRequest) => void; gateConfirm: LivePageGateConfirm; forgetGate: () => void } {
  const pageId = detail?.id ?? null;
  const revisionId = detail?.revision.id ?? null;
  const { visit, begin, waits, finish, forget } = useLivePageAsker(detail);
  const [held, setHeld] = useState<(LivePagePendingGate & { asker: LivePageAsker }) | null>(null);
  const pending = held && held.asker.visit === visit ? held : null;

  const tell = useCallback((request: LivePageGateRequest, result: GateResult) => {
    const target = iframeRef.current?.contentWindow ?? null;
    if (target) postLivePageGateResult(target, channelId, { request_id: request.requestId, run_id: request.runId, ...result });
  }, [channelId, iframeRef]);

  const send = useCallback((
    request: LivePageGateRequest, run: LivePageRun, asker: LivePageAsker, seen?: string, remember = false,
  ) => {
    if (!pageId || !revisionId || !run.current_step) return;
    const reply = (result: GateResult) => { if (finish(asker)) tell(request, result); };
    pagesApi.decideGate(pageId, {
      run_id: run.run_id,
      // Pins the decision to the Gate the Page showed: a later Gate is not decided by it.
      gate_step: run.current_step,
      page_revision_id: revisionId,
      ...(run.wait_id === undefined ? {} : { wait_id: run.wait_id }),
      decision: request.decision,
      ...(request.comment ? { comment: request.comment } : {}),
      ...(seen === undefined ? {} : { confirmed: seen, remember }),
    }).then(
      answer => {
        if (remember || answer.state === 'confirm') onApprovals?.();
        if (answer.state === 'decided') reply({ ok: true, status: answer.new_status });
        else if (waits(asker)) {
          setHeld({
            request, run, asker, workflow: answer.workflow_name, seen: answer.seen, canRemember: answer.can_remember,
            ...(answer.project_name === undefined ? {} : { project: answer.project_name }),
          });
        }
      },
      (error: unknown) => reply({
        ok: false,
        error: error instanceof Error ? error.message : String(error),
        // The server never answered: the decision may be taken.
        ...(error instanceof ApiRequestError ? {} : { code: 'outcome_unknown' as const }),
      }),
    );
  }, [finish, onApprovals, pageId, revisionId, tell, waits]);

  const decideGate = useCallback((request: LivePageGateRequest) => {
    const refuse = (error: string, code?: LivePageGateRefusal) =>
      tell(request, { ok: false, error, ...(code ? { code } : {}) });
    if (!decides) {
      refuse('This Artifact does not decide Gates: it needs <meta name="kronn-runs" content="decide">.', 'not_declared');
      return;
    }
    const run = runOf(request.runId);
    if (!run || !run.awaits_decision) {
      refuse('This run is not waiting for a decision.');
      return;
    }
    if (!run.current_step) {
      // Without its step the decision would not be pinned, and could decide a later Gate.
      refuse('This Gate is not named yet: open the run in Kronn to decide it.');
      return;
    }
    const comment = request.comment?.trim() || null;
    if (request.decision === 'request_changes' && !comment) {
      refuse('Requesting changes needs a comment.', 'invalid_request');
      return;
    }
    const asker = begin(request.requestId);
    if (!asker) {
      refuse('Another Gate decision is waiting for confirmation in Kronn.', 'busy');
      return;
    }
    setHeld(null);
    send({ ...request, comment }, run, asker);
  }, [begin, decides, runOf, send, tell]);

  const confirm = useCallback((remember: boolean) => {
    if (!pending) return;
    setHeld(null);
    send(pending.request, pending.run, pending.asker, pending.seen, remember);
  }, [pending, send]);

  const cancel = useCallback(() => {
    if (!pending) return;
    setHeld(null);
    if (finish(pending.asker)) tell(pending.request, { ok: false, error: 'The decision was cancelled in Kronn.', code: 'not_delegated' });
  }, [finish, pending, tell]);

  const forgetGate = useCallback(() => {
    forget();
    setHeld(null);
  }, [forget]);

  return { decideGate, gateConfirm: { pending, confirm, cancel }, forgetGate };
}
