import { useCallback, useEffect, useRef } from 'react';
import { workflows as workflowsApi } from '../lib/api';
import {
  isFinishedRunStatus,
  liveRunFromSummary,
  pageWantsRuns,
  postLivePageRuns,
  runLink,
  type LivePageRun,
} from '../lib/live-page-runs';
import type { LivePageDetail, RunStatus, WsMessage } from '../types/generated';
import { useWebSocket } from './useWebSocket';

/** Run updates arrive in bursts (one per step); one read covers a burst. */
export const LIVE_PAGE_RUNS_REFRESH_MS = 300;

interface KnownWorkflow { name: string; projectId: string | null }

/**
 * Feed an Artifact that declares `<meta name="kronn-runs">` with the
 * unfinished workflow runs of its project (every project for a Page that has
 * none), Gates included, as the backend pushes them.
 *
 * The list is read from `GET /workflows/active-runs` on open and on each
 * WebSocket (re)connection; each `workflow_run_updated` frame then updates it
 * at once. A frame for a workflow not seen yet triggers one read, which tells
 * its name and project. Returns the iframe `onLoad` callback: `onLoad`, then
 * the current list for the fresh document.
 */
export function useLivePageRuns(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  detail: LivePageDetail | null,
  onLoad: () => void,
): () => void {
  const enabled = Boolean(detail && pageWantsRuns(detail.revision.html));
  const pageId = detail?.id ?? null;
  const projectId = detail?.project_id ?? null;
  const runsRef = useRef(new Map<string, LivePageRun>());
  const workflowsRef = useRef(new Map<string, KnownWorkflow>());
  const readSeq = useRef(0);
  const refreshTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const inScope = useCallback(
    (runProject: string | null) => projectId === null || runProject === projectId,
    [projectId],
  );

  const post = useCallback((changed: LivePageRun | null = null) => {
    const target = iframeRef.current?.contentWindow ?? null;
    if (target) postLivePageRuns(target, channelId, [...runsRef.current.values()], changed);
  }, [channelId, iframeRef]);

  const refresh = useCallback(async () => {
    const seq = ++readSeq.current;
    let active;
    try {
      active = await workflowsApi.activeRuns();
    } catch {
      return; // The next push or reconnection reads again.
    }
    if (seq !== readSeq.current) return;
    for (const run of active) {
      workflowsRef.current.set(run.workflow_id, { name: run.workflow_name, projectId: run.project_id });
    }
    const previous = runsRef.current;
    runsRef.current = new Map(active
      .filter(run => inScope(run.project_id))
      .map(run => {
        const fresh = liveRunFromSummary(run);
        const known = previous.get(run.run_id);
        // The list has no step: keep the one the last push gave.
        return [run.run_id, known ? { ...fresh, step_index: known.step_index, total_steps: known.total_steps, current_step: known.current_step } : fresh];
      }));
    post();
  }, [inScope, post]);

  const scheduleRefresh = useCallback(() => {
    if (refreshTimer.current !== null) return;
    refreshTimer.current = setTimeout(() => {
      refreshTimer.current = null;
      void refresh();
    }, LIVE_PAGE_RUNS_REFRESH_MS);
  }, [refresh]);

  useEffect(() => {
    if (!enabled) return undefined;
    runsRef.current = new Map();
    scheduleRefresh();
    return () => {
      readSeq.current += 1;
      if (refreshTimer.current !== null) clearTimeout(refreshTimer.current);
      refreshTimer.current = null;
    };
  }, [enabled, pageId, scheduleRefresh]);

  const onMessage = useCallback((message: WsMessage) => {
    if (message.type !== 'workflow_run_updated') return;
    const workflow = workflowsRef.current.get(message.workflow_id);
    if (!workflow) {
      scheduleRefresh();
      return;
    }
    if (!inScope(workflow.projectId)) return;
    const status = message.status as RunStatus;
    const run: LivePageRun = {
      run_id: message.run_id,
      workflow_id: message.workflow_id,
      workflow_name: workflow.name,
      status,
      started_at: runsRef.current.get(message.run_id)?.started_at ?? null,
      step_index: message.step_index < 0 ? null : message.step_index,
      total_steps: message.total_steps,
      current_step: message.current_step ?? null,
      awaits_decision: status === 'WaitingApproval',
      link: runLink(message.workflow_id, message.run_id),
    };
    if (isFinishedRunStatus(status)) runsRef.current.delete(run.run_id);
    else runsRef.current.set(run.run_id, run);
    post(run);
  }, [inScope, post, scheduleRefresh]);

  useWebSocket(onMessage, scheduleRefresh, enabled);

  return useCallback(() => {
    onLoad();
    if (enabled) post();
  }, [enabled, onLoad, post]);
}
