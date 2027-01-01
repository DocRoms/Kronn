import type { ActiveRunSummary, RunStatus } from '../types/generated';
import { automationPath } from './routes';

/**
 * A workflow run as an Artifact sees it through `window.KronnRuns` and the
 * `kronn:page-runs` event: what is running, on which step, and whether it is
 * stopped on a Gate. `link` opens the run in Kronn (through `window.open`),
 * where the Gate is decided.
 */
export interface LivePageRun {
  run_id: string;
  workflow_id: string;
  workflow_name: string;
  status: RunStatus;
  started_at: string | null;
  step_index: number | null;
  total_steps: number | null;
  current_step: string | null;
  awaits_decision: boolean;
  /** Which wait that is, as the list said it; a push does not say it. */
  wait_id?: string;
  link: string;
}

/** At most this many runs reach the frame; the oldest are dropped first. */
export const MAX_LIVE_PAGE_RUNS = 200;

const FINISHED: ReadonlySet<string> = new Set<RunStatus>([
  'Success', 'Partial', 'Failed', 'Cancelled', 'StoppedByGuard', 'Interrupted',
]);

export function isFinishedRunStatus(status: string): boolean {
  return FINISHED.has(status);
}

/**
 * An Artifact receives runs only if its markup asks for them with
 * `<meta name="kronn-runs">`: a Page that does not display runs costs no
 * request and learns nothing about the project's workflows.
 */
export function pageWantsRuns(html: string): boolean {
  return /<meta\s[^>]*\bname\s*=\s*["']?kronn-runs["'\s>/]/i.test(html);
}

export function runLink(workflowId: string, runId: string): string {
  return automationPath({ tab: 'workflows', resourceId: workflowId, runId });
}

export function liveRunFromSummary(summary: ActiveRunSummary): LivePageRun {
  return {
    run_id: summary.run_id,
    workflow_id: summary.workflow_id,
    workflow_name: summary.workflow_name,
    status: summary.status,
    started_at: summary.started_at,
    step_index: null,
    total_steps: null,
    // A waiting run names its Gate: a decision taken from it is pinned to that step.
    current_step: summary.waiting_step ?? null,
    awaits_decision: summary.status === 'WaitingApproval',
    ...(summary.wait_id === undefined ? {} : { wait_id: summary.wait_id }),
    link: runLink(summary.workflow_id, summary.run_id),
  };
}

/**
 * Post every unfinished run in the Page's scope, plus the run that just
 * changed (a finished run is no longer in `runs`, but still in `changed`).
 */
export function postLivePageRuns(
  target: Window,
  channelId: string,
  runs: LivePageRun[],
  changed: LivePageRun | null = null,
): void {
  target.postMessage({
    type: 'kronn:page-runs',
    version: 1,
    channel_id: channelId,
    runs: runs.slice(-MAX_LIVE_PAGE_RUNS),
    changed,
  }, '*');
}

export const LIVE_PAGE_GATE_DECISIONS = ['approve', 'request_changes', 'reject'] as const;
export type LivePageGateDecision = typeof LIVE_PAGE_GATE_DECISIONS[number];
export const MAX_LIVE_PAGE_GATE_COMMENT = 8000;

/** Why a decision was not taken, as `kronn.gates.decide` says it. */
export type LivePageGateRefusal = 'not_declared' | 'invalid_request' | 'busy' | 'not_delegated' | 'refused' | 'outcome_unknown';

/** A Gate decision the Page asked for, after a live click. */
export interface LivePageGateRequest {
  requestId: string;
  runId: string;
  decision: LivePageGateDecision;
  comment: string | null;
}

/**
 * Deciding a Gate is a second, separate opt-in:
 * `<meta name="kronn-runs" content="decide">`. A Page that only shows runs
 * cannot approve one, even through a click.
 */
export function pageDecidesGates(html: string): boolean {
  for (const match of html.matchAll(/<meta\s[^>]*>/gi)) {
    const tag = match[0];
    if (!/\bname\s*=\s*["']?kronn-runs["'\s>/]/i.test(tag)) continue;
    const content = /\bcontent\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(tag);
    const value = content ? (content[1] ?? content[2] ?? content[3] ?? '') : '';
    if (value.split(/[\s,]+/).includes('decide')) return true;
  }
  return false;
}

export function postLivePageGateResult(
  target: Window,
  channelId: string,
  result: { request_id: string; run_id: string; ok: boolean; status?: RunStatus; error?: string; code?: LivePageGateRefusal },
): void {
  target.postMessage({ type: 'kronn:page-gate-result', version: 1, channel_id: channelId, ...result }, '*');
}
