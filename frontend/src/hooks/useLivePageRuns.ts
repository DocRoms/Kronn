import { useCallback, useEffect, useRef, type ReactNode } from 'react';
import { workflows as workflowsApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { useConfirm } from '../components/ui/useConfirm';
import {
  isFinishedRunStatus,
  liveRunFromSummary,
  pageDecidesGates,
  pageWantsRuns,
  postLivePageGateResult,
  postLivePageRuns,
  runLink,
  type LivePageGateRequest,
  type LivePageRun,
} from '../lib/live-page-runs';
import type { LivePageDetail, RunStatus, WsMessage } from '../types/generated';
import { useWebSocket } from './useWebSocket';

/** Run updates arrive in bursts (one per step); one read covers a burst. */
export const LIVE_PAGE_RUNS_REFRESH_MS = 300;

const DECISION_LABELS = {
  approve: 'wf.gate.approve',
  request_changes: 'wf.gate.requestChanges',
  reject: 'wf.gate.reject',
} as const;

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
 * the fresh document) and `decideGate`, for the relay's `onGate`. A decision
 * goes through only for a Page that declares `content="decide"`, on a run of
 * its list that waits for one; the Page gets `kronn:page-gate-result`.
 */
export function useLivePageRuns(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  detail: LivePageDetail | null,
  onLoad: () => void,
): { onFrameLoad: () => void; decideGate: (request: LivePageGateRequest) => void; gateDialog: ReactNode } {
  const enabled = Boolean(detail && pageWantsRuns(detail.revision.html));
  const decides = Boolean(enabled && detail && pageDecidesGates(detail.revision.html));
  const pageId = detail?.id ?? null;
  const projectId = detail?.project_id ?? null;
  const runsRef = useRef(new Map<string, LivePageRun>());
  const workflowsRef = useRef(new Map<string, KnownWorkflow>());
  const childRunsRef = useRef(new Set<string>());
  const { t } = useT();
  const { confirm, dialog: gateDialog } = useConfirm();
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
    // Like the bell: a sub-workflow child shows through its parent, so a Gate shows once.
    childRunsRef.current = new Set(active.filter(run => run.parent_run_id).map(run => run.run_id));
    runsRef.current = new Map(active
      .filter(run => inScope(run.project_id) && !run.parent_run_id)
      .map(run => {
        const fresh = liveRunFromSummary(run);
        const known = previous.get(run.run_id);
        // The list has no step: keep the one the last push gave, unless the run
        // waits on a Gate, which may be another one than the push named (a
        // reconnection can miss a decision and the next Gate). A Gate left
        // without a step is read from the run when it is decided.
        const keep = known && !fresh.awaits_decision && known.status === fresh.status;
        return [run.run_id, keep ? { ...fresh, step_index: known.step_index, total_steps: known.total_steps, current_step: known.current_step } : fresh];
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
    const status = message.status as RunStatus;
    const previous = runsRef.current.get(message.run_id);
    if (childRunsRef.current.has(message.run_id)) return;
    const workflow = workflowsRef.current.get(message.workflow_id);
    // A run not listed yet may be a sub-workflow child, which the list tells
    // from the frame; the list also names a workflow not seen yet. A finished
    // run unknown to the list has nothing to show: it costs no read.
    if (!previous && (!workflow || !isFinishedRunStatus(status))) {
      if (!isFinishedRunStatus(status)) scheduleRefresh();
      return;
    }
    if (!workflow || !inScope(workflow.projectId)) return;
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
  }, [inScope, post, scheduleRefresh]);

  useWebSocket(onMessage, scheduleRefresh, enabled);

  const onFrameLoad = useCallback(() => {
    onLoad();
    if (enabled) post();
  }, [enabled, onLoad, post]);

  const decideGate = useCallback((request: LivePageGateRequest) => {
    const reply = (result: { ok: boolean; status?: RunStatus; error?: string }) => {
      const target = iframeRef.current?.contentWindow ?? null;
      if (target) postLivePageGateResult(target, channelId, { request_id: request.requestId, run_id: request.runId, ...result });
    };
    if (!decides) {
      reply({ ok: false, error: 'This Artifact does not decide Gates: it needs <meta name="kronn-runs" content="decide">.' });
      return;
    }
    const run = runsRef.current.get(request.runId);
    if (!run || !run.awaits_decision) {
      reply({ ok: false, error: 'This run is not waiting for a decision.' });
      return;
    }
    const comment = request.comment?.trim() || null;
    if (request.decision === 'request_changes' && !comment) {
      reply({ ok: false, error: 'Requesting changes needs a comment.' });
      return;
    }
    // The Artifact HTML is written by agents, which cannot decide a Gate
    // themselves: a person confirms here, in the host, whatever the Page drew.
    void (async () => {
      try {
        const decisionLabel = t(DECISION_LABELS[request.decision]);
        const confirmed = await confirm({
          title: t('wf.gate.pageDecideTitle'),
          message: t('wf.gate.pageDecideMessage', decisionLabel, run.workflow_name),
          confirmLabel: decisionLabel,
          tone: request.decision === 'approve' ? 'primary' : 'danger',
        });
        if (!confirmed) {
          reply({ ok: false, error: 'The decision was not confirmed.' });
          return;
        }
        // Pins the decision to the Gate the Page showed: a later Gate is not decided by it.
        // A Page that never saw the step (fresh read) gets the Gate the run waits on now.
        let gateStep = run.current_step;
        if (!gateStep) {
          const detail = await workflowsApi.getRun(run.workflow_id, run.run_id);
          const waiting = [...detail.step_results].reverse().find(step => step.status === 'WaitingApproval');
          if (detail.status !== 'WaitingApproval' || !waiting) {
            reply({ ok: false, error: 'This run is not waiting for a decision.' });
            return;
          }
          gateStep = waiting.step_name;
        }
        const response = await workflowsApi.decideRun(run.workflow_id, run.run_id, {
          decision: request.decision,
          comment,
          gate_step: gateStep,
        });
        reply({ ok: true, status: response.new_status });
      } catch (error: unknown) {
        reply({ ok: false, error: error instanceof Error ? error.message : String(error) });
      }
    })();
  }, [channelId, confirm, decides, iframeRef, t]);

  return { onFrameLoad, decideGate, gateDialog };
}
