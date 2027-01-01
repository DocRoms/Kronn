import { useCallback, useEffect, useRef } from 'react';
import { workflows as workflowsApi } from '../lib/api';
import {
  isFinishedRunStatus,
  liveRunFromSummary,
  pageDecidesGates,
  pageWantsRuns,
  postLivePageRuns,
  runLink,
  type LivePageGateRequest,
  type LivePageRun,
} from '../lib/live-page-runs';
import type { LivePageDetail, RunStatus, WsMessage } from '../types/generated';
import { useLivePageGate, type LivePageGateConfirm } from './useLivePageGate';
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
 * its name and project.
 *
 * Returns the iframe `onLoad` callback (`onLoad`, then the current list for
 * the fresh document) and what `useLivePageGate` gives to decide their Gates.
 */
export function useLivePageRuns(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  detail: LivePageDetail | null,
  onLoad: () => void,
  onApprovals?: () => void,
): { onFrameLoad: () => void; decideGate: (request: LivePageGateRequest) => void; gateConfirm: LivePageGateConfirm } {
  const enabled = Boolean(detail && pageWantsRuns(detail.revision.html));
  const decides = Boolean(enabled && detail && pageDecidesGates(detail.revision.html));
  const pageId = detail?.id ?? null;
  const projectId = detail?.project_id ?? null;
  const runsRef = useRef(new Map<string, LivePageRun>());
  const workflowsRef = useRef(new Map<string, KnownWorkflow>());
  const childRunsRef = useRef(new Set<string>());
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
    // Like the bell: a sub-workflow child shows through its parent, so a Gate shows once.
    childRunsRef.current = new Set(active.filter(run => run.parent_run_id).map(run => run.run_id));
    const previous = runsRef.current;
    runsRef.current = new Map(active
      .filter(run => inScope(run.project_id) && !run.parent_run_id)
      .map(run => {
        const fresh = liveRunFromSummary(run);
        const known = previous.get(run.run_id);
        if (!known) return [run.run_id, fresh];
        // The list has no progress: keep the last push's. A waiting run takes its Gate from
        // the list, never from a push it may have moved past while the stream was down.
        const current_step = fresh.awaits_decision ? fresh.current_step : known.current_step;
        return [run.run_id, { ...fresh, step_index: known.step_index, total_steps: known.total_steps, current_step }];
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
    if (childRunsRef.current.has(message.run_id)) return;
    const status = message.status as RunStatus;
    const previous = runsRef.current.get(message.run_id);
    const workflow = workflowsRef.current.get(message.workflow_id);
    // Another project's run never enters the list: it costs no read.
    if (workflow && !inScope(workflow.projectId)) return;
    // A run not listed yet may be a sub-workflow child, which the list tells
    // from the frame; the list also names a workflow not seen yet. A finished
    // run unknown to the list has nothing to show: it costs no read.
    if (!previous || !workflow) {
      if (!isFinishedRunStatus(status)) scheduleRefresh();
      return;
    }
    // The Gate's own push names no step: keep the name the step's start gave.
    const currentStep = message.current_step
      ?? (previous && previous.step_index === message.step_index ? previous.current_step : null);
    const run: LivePageRun = {
      run_id: message.run_id,
      workflow_id: message.workflow_id,
      workflow_name: workflow.name,
      status,
      started_at: previous?.started_at ?? null,
      step_index: message.step_index < 0 ? null : message.step_index,
      total_steps: message.total_steps,
      current_step: currentStep,
      awaits_decision: status === 'WaitingApproval',
      link: runLink(message.workflow_id, message.run_id),
    };
    if (isFinishedRunStatus(status)) runsRef.current.delete(run.run_id);
    else runsRef.current.set(run.run_id, run);
    post(run);
    // The push does not say which wait it is: the list does.
    if (run.awaits_decision) scheduleRefresh();
  }, [inScope, post, scheduleRefresh]);

  useWebSocket(onMessage, scheduleRefresh, enabled);

  const runOf = useCallback((runId: string) => runsRef.current.get(runId), []);
  const { decideGate, gateConfirm, forgetGate } = useLivePageGate(iframeRef, channelId, detail, decides, runOf, onApprovals);

  const onFrameLoad = useCallback(() => {
    forgetGate();
    onLoad();
    if (enabled) post();
  }, [enabled, forgetGate, onLoad, post]);

  return { onFrameLoad, decideGate, gateConfirm };
}
