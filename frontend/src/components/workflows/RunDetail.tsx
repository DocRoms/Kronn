import { useState, useEffect } from 'react';
import { newTabClickProps } from '../../lib/newTabNavigation';
import { workflowPath } from '../../lib/routes';
import { useT } from '../../lib/I18nContext';
import { workflows as workflowsApi } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { localizedRefusal, refusalDetail, refusalMessage, refusalParams, runActionRefusal } from '../../lib/userError';
import type { WorkflowRun, WorkflowStep, DecideRunRequest, ProducedBranch, QuotaWait, StepShadowComparison } from '../../types/generated';
import { formatCost, runSpend } from '../../lib/shadowRuns';
import { quotaPauseLabel } from '../../lib/quotaPause';
import { QuotaAgentSwitch } from './QuotaPauseControls';
import { Trash2, ChevronRight, Square, Loader2, Plug, Send, Layers, Shield, Hand, Check, X, RotateCcw, Terminal, GitBranch, Copy, FlaskConical, AlertTriangle, CornerDownRight, Database, Shuffle, Clock, ListRestart } from 'lucide-react';
import { AGENT_LABELS, agentTextColor } from '../../lib/constants';
import { AgentProvenanceDetails, StepModelBadge } from './AgentProvenance';
import { StepTokensBadge } from './StepTokens';
import { stepTokensUnknown } from './stepTokenStatus';
import { parseForeachEnvelope, isZeroTokenItem } from '../../lib/foreach-envelope';
import { collectSourceWeights, isHeavyOutput, stepOutputBytes } from '../../lib/heavyOutput';
import { runPossibleSecrets } from '../../lib/docsPossibleSecrets';
import { PublicationNotice } from './PublicationNotice';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { formatTenthsOfSecond } from '../../lib/secondsFormat';
import { runStatusLabel, stepTypeLabel } from '../../lib/automationLabels';
import { readableStepOutput, stepDisplaySummary, stepOutputPreview } from '../../lib/stepOutputText';
import { runGuardStop } from '../../lib/guardStop';
import { useHeavyOutputThreshold } from '../../hooks/useHeavyOutputThreshold';
import { Notice } from '../ui/Notice';
import { useConfirm } from '../ui/useConfirm';
import { StatusBadge } from '../ui/StatusBadge';
import { HeavyOutputBadge, HeavyOutputNotice, SourceWeights } from './HeavyOutput';
import { CopyIdPill } from '../CopyIdPill';
import { splitStepNotices } from '../../lib/fallbackNotice';
import { routedOutcome, type RoutedOutcome } from '../../lib/routedStep';
import { liveStepName, liveStepResult } from '../../lib/liveStep';
import { FallbackNoticeLine, StepFallbackHops } from '../FallbackNoticeLine';
import { authRefusalSentence, runAuthRefusals } from '../../lib/authRefusal';
import {
  runStatusTimeline,
  tryParseTriageManifest,
  type TriageManifest,
} from '../../lib/workflowUiUtils';
import { canRelaunch, isSubWorkflowIntent, uncertainSideEffectIntent } from '../../lib/failedRunResume';
import { ResumeFailedRunButton } from './ResumeFailedRunButton';
import { RelaunchRunButton } from './RelaunchRunButton';
import '../../pages/WorkflowsPage.css';

export type GateDecisionKind = 'approve' | 'request_changes' | 'reject';

const STATUS_COLORS: Record<string, string> = {
  Pending: 'var(--kr-warning)',
  Running: 'var(--kr-cyan)',
  Success: 'var(--kr-success)',
  Partial: 'var(--kr-warning)',
  Failed: 'var(--kr-error)',
  Cancelled: 'var(--kr-cancelled)',
  WaitingApproval: 'var(--kr-accent-ink)',
  // 0.7.0 — guard-stopped runs are amber (self-protection, not failure).
  StoppedByGuard: 'var(--kr-warning)',
  // 0.8.11 — backend died mid-run (crash/restart). Neutral grey, not red:
  // the workflow didn't fail, the host went away.
  Interrupted: 'var(--kr-text-ghost)',
  // KT-811 — waiting for a provider quota reset: amber, never red.
  WaitingQuota: 'var(--kr-warning)',
  // KT-2175 — an error the step's own rule routed: neutral, not a failure.
  Routed: 'var(--kr-text-secondary)',
};

/** KT-811 — the quota wait the run is parked on: its trailing step's. */
function pendingQuotaWait(run: WorkflowRun): QuotaWait | null {
  if (run.status !== 'WaitingQuota') return null;
  const last = run.step_results[run.step_results.length - 1];
  return last?.status === 'WaitingQuota' ? last.quota_wait ?? null : null;
}

/** Why the run waits, and until when or what a human must do. */
export function QuotaWaitNotice({ wait }: { wait: QuotaWait }) {
  const { t, tp, locale } = useT();
  const at = (iso: string) => new Date(iso).toLocaleString(locale);
  // KT-1657 — always labelled paused; the parked reason says what a human must do.
  let detail: string | null = null;
  if (!wait.wake_at) {
    if (wait.parked === 'after_deadline') detail = t('wf.quota.parked.afterDeadline');
    else if (wait.parked === 'too_many_attempts') detail = tp('wf.quota.parked.tooManyAttempts', wait.attempt - 1);
    else if (wait.parked === 'not_resumable') detail = t('wf.quota.parked.notResumable', wait.detail ?? '');
    else detail = t('wf.quota.parked.noResetTime');
  }
  // The engine asks the provider on its own, except where a human must decide.
  const rechecked = !wait.parked || wait.parked === 'no_reset_time';
  return (
    <div className="wf-quota-notice" data-testid="wf-quota-notice" data-parked={wait.wake_at ? undefined : 'true'}>
      <Clock size={12} aria-hidden />
      <span data-testid="wf-quota-paused-label">{quotaPauseLabel(t, wait, locale)}</span>
      {detail && <span>{detail}</span>}
      {wait.reset_at && (
        <span className="wf-quota-notice-reset">{t('wf.quota.reset', at(wait.reset_at))}</span>
      )}
      {rechecked && <span className="wf-quota-notice-reset">{t('wf.quota.recheckHint')}</span>}
    </div>
  );
}


export function RunStatusTrail({
  run,
  timeline = runStatusTimeline(run),
}: {
  run: WorkflowRun;
  timeline?: string[];
}) {
  const { t } = useT();
  return (
    <span className="wf-run-status-trail" data-testid="wf-run-status-trail">
      {timeline.map((status, index) => (
        <span className="wf-run-status-transition" key={`${status}:${index}`}>
          {index > 0 && <ChevronRight className="wf-run-status-arrow" size={11} aria-hidden />}
          <span
            className="wf-run-status-chip"
            data-status={status}
            data-current={index === timeline.length - 1}
          >
            {runStatusLabel(t, status)}
          </span>
        </span>
      ))}
    </span>
  );
}

export interface RunDetailProps {
  run: WorkflowRun;
  workflowSteps?: WorkflowStep[];
  /** The run's steps that ran shadows: their spend is part of the run's total. */
  shadowSteps?: StepShadowComparison[];
  onDelete: () => void;
  /** Cancel a Running workflow run. Button is only rendered for Running status. */
  onCancel?: () => void;
  /** A2 — resume an Interrupted run. Button is only rendered for Interrupted
   *  status, on a run that is no sub-workflow child. */
  onResume?: (retryUncertainEffect?: boolean) => void;
  /** KT-2088 — the run started again as this new one. */
  onRelaunched?: (runId: string) => void;
  /** KT-2088 — open the root run of a sub-workflow child, which is the one
   *  that resumes it, with its own decision about effects to replay. */
  onOpenRootRun?: () => void;
  /** 0.7.0 Phase 4 — submit a gate decision (approve / request_changes / reject). */
  onDecide?: (payload: DecideRunRequest) => Promise<void> | void;
  /** 2026-06-13 — jump to a (sub-)workflow's run list, e.g. from a fan-out
   *  per-task row to the child sub-workflow that ran that task. */
  onNavigateToWorkflow?: (workflowId: string) => void;
  /** #11 — jump to a SPECIFIC child run (workflow + run id). Falls back to
   *  onNavigateToWorkflow when not provided. */
  onNavigateToRun?: (workflowId: string, runId: string) => void;
}

/** Live counter for the step that's currently running. The exact start
 *  timestamp isn't tracked in `step_results` (which only carries
 *  `duration_ms` post-completion), so we estimate: start = run.started_at
 *  + sum of completed steps' durations. Good enough to show the user
 *  "this step has been running for 23s" — way better than a static
 *  "running..." that screams "the page is frozen". Ticks every second
 *  via setInterval; effect cleaned up on unmount or status change. */

/** 2026-06-13 — live fan-out progress for a Running SubWorkflow (foreach) step.
 *  A SubWorkflow step doesn't stream agent chunks, so the parent run view used
 *  to sit on "agent starting… (no chunk received)" for the whole 2-3h fan-out —
 *  no way to tell it's alive or where it's at. This polls the child workflow's
 *  runs and shows "N items · M ✓ · running <id>". */
function FanOutProgress({
  childWorkflowId,
  t,
}: {
  childWorkflowId: string;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const [runs, setRuns] = useState<WorkflowRun[]>([]);
  useEffect(() => {
    let alive = true;
    const fetchRuns = async () => {
      try {
        const r = await workflowsApi.listRuns(childWorkflowId);
        if (alive) setRuns(r);
      } catch { /* transient — keep last */ }
    };
    void fetchRuns();
    const id = window.setInterval(() => void fetchRuns(), 8000);
    return () => { alive = false; window.clearInterval(id); };
  }, [childWorkflowId]);

  if (runs.length === 0) return null;
  const done = runs.filter(r => r.status !== 'Running').length;
  const ok = runs.filter(r => r.status === 'Success').length;
  const running = runs.find(r => r.status === 'Running');
  return (
    <span className="wf-fanout-live" data-testid="wf-fanout-live" style={{ color: 'var(--kr-warning)' }}>
      {t('wf.fanoutProgress', done, ok)}
      {running ? ` · ${running.id.slice(0, 8)}…` : ''}
    </span>
  );
}

function LiveStepStatus({
  run,
  step,
  t,
}: {
  run: WorkflowRun;
  step: WorkflowStep;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, []);

  // 0.8.2 — Prefer the step's authoritative `started_at` (stamped by the
  // runner before each executor fires) over the legacy `runStart + sum of
  // prior durations` estimate. The estimate drifts after Goto loops or any
  // scheduling gap between steps, which produced visible disagreement
  // between this view and WorkflowDetail's live-mini-dashboard. Old runs
  // pre-dating the field stay readable via the estimate fallback.
  const currentStepResult = liveStepResult(run.step_results, step.name);
  const runStart = new Date(run.started_at).getTime();
  const completedDurationMs = run.step_results
    .filter(sr => sr !== currentStepResult)
    .reduce((acc, sr) => acc + (sr.duration_ms || 0), 0);
  const stepStart = currentStepResult?.started_at
    ? new Date(currentStepResult.started_at).getTime()
    : runStart + completedDurationMs;
  const elapsedSec = Math.max(0, Math.floor((now - stepStart) / 1000));

  // Step-type-aware activity hint. Generic "running..." was a black
  // box — telling the user *what kind* of activity is in flight (HTTP
  // call, agent reasoning, webhook, fan-out) keeps them oriented.
  const kind = step.step_type?.type ?? 'Agent';
  const activity = kind === 'ApiCall' ? t('wf.liveStep.api')
    : kind === 'Notify' ? t('wf.liveStep.notify')
    : kind === 'BatchQuickPrompt' ? t('wf.liveStep.batch')
    : kind === 'Gate' ? t('wf.liveStep.gate')
    : kind === 'Exec' ? t('wf.liveStep.exec')
    : t('wf.liveStep.agent');

  return (
    <span className="wf-live-step-status">
      <Loader2 size={10} className="spin" style={{ color: 'var(--kr-warning)' }} />
      <span className="wf-live-step-activity">{activity}</span>
      <span className="wf-live-step-elapsed">{elapsedSec}s</span>
    </span>
  );
}

/** B5 (0.7.0 UX pass) — counter showing how long a run has been paused
 *  on a Gate. The pause start = run.started_at + sum of completed step
 *  durations (same arithmetic as LiveStepStatus). Ticks every minute
 *  for &gt;1min, every second below. Returns a human "il y a 2h17". */
function PausedSince({
  run,
  t,
}: {
  run: WorkflowRun;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    // 30s tick is enough — past the first minute, sub-minute precision
    // doesn't matter to the operator.
    const id = window.setInterval(() => setNow(Date.now()), 30000);
    return () => window.clearInterval(id);
  }, []);

  const runStart = new Date(run.started_at).getTime();
  // Sum of all step durations excluding the trailing WaitingApproval one
  // (its duration_ms is the time the gate executor took to render the
  // message, ~0ms — it's NOT the pause duration).
  const completedDurationMs = run.step_results
    .slice(0, -1)
    .reduce((acc, sr) => acc + (sr.duration_ms || 0), 0);
  const pauseStart = runStart + completedDurationMs;
  const elapsedMs = Math.max(0, now - pauseStart);
  const elapsedMin = Math.floor(elapsedMs / 60000);

  let label: string;
  if (elapsedMin < 1) label = t('wf.pausedJustNow');
  else if (elapsedMin < 60) label = t('wf.pausedMinutes', elapsedMin);
  else if (elapsedMin < 60 * 24) {
    const h = Math.floor(elapsedMin / 60);
    const m = elapsedMin % 60;
    label = m > 0 ? t('wf.pausedHoursMinutes', h, m) : t('wf.pausedHours', h);
  } else {
    const d = Math.floor(elapsedMin / (60 * 24));
    label = t('wf.pausedDays', d);
  }
  return <span className="wf-paused-since">{label}</span>;
}

/** 0.8.3 — shape of a Feasibility-Gated triage manifest as emitted by
 *  the triage step and substituted into the review_triage Gate message.
 *  Mirror of `backend/src/workflows/triage.rs::triage_manifest_schema`.
 *  Fields beyond the four categories (e.g. `files_touched`) are tolerated
 *  but rendered in a collapsible summary so they don't dominate the panel.
 */
/** 0.8.3 — structured rendering of a Feasibility-Gated triage manifest.
 *  Replaces the raw-JSON dump that the user used to see in the Gate
 *  panel. Each of the four categories is a collapsible section with
 *  per-entry cards; `files_touched` lives in a separate collapsible
 *  footer so it doesn't dominate the view. */
function TriageManifestPanel({
  manifest,
  t,
}: {
  manifest: TriageManifest;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const { tp } = useT();
  const [openCat, setOpenCat] = useState({
    clear: false,
    decided: true,
    mocked: true,
    blocked: true,
  });
  const [openFiles, setOpenFiles] = useState(false);

  const counts = {
    clear: manifest.clear.length,
    decided: manifest.decided.length,
    mocked: manifest.mocked.length,
    blocked: manifest.blocked.length,
  };

  const toggle = (cat: keyof typeof openCat) => setOpenCat(s => ({ ...s, [cat]: !s[cat] }));

  return (
    <div className="wf-triage-manifest">
      {/* CLEAR — single-way items, no judgment call */}
      <details className="wf-triage-section" data-cat="clear" open={openCat.clear}>
        <summary onClick={(e) => { e.preventDefault(); toggle('clear'); }}>
          <span className="wf-triage-cat-label">{t('wf.gate.triage.clear')}</span>
          <span className="wf-triage-cat-count">{counts.clear}</span>
        </summary>
        <div className="wf-triage-list">
          {manifest.clear.map((it) => (
            <div key={it.id} className="wf-triage-entry" data-cat="clear">
              <div className="wf-triage-entry-id">{it.id}</div>
              <div className="wf-triage-entry-what">{it.what}</div>
              {it.where && <div className="wf-triage-entry-where">→ <code>{it.where}</code></div>}
            </div>
          ))}
        </div>
      </details>

      {/* DECIDED — multiple options, agent picked one. Most useful for review. */}
      <details className="wf-triage-section" data-cat="decided" open={openCat.decided}>
        <summary onClick={(e) => { e.preventDefault(); toggle('decided'); }}>
          <span className="wf-triage-cat-label">{t('wf.gate.triage.decided')}</span>
          <span className="wf-triage-cat-count">{counts.decided}</span>
        </summary>
        <div className="wf-triage-list">
          {manifest.decided.map((it) => (
            <div key={it.id} className="wf-triage-entry" data-cat="decided">
              <div className="wf-triage-entry-id">{it.id}</div>
              <div className="wf-triage-entry-what">{it.what}</div>
              <div className="wf-triage-entry-chosen">
                <span className="wf-triage-entry-label">{t('wf.gate.triage.chosen')}</span>
                <span>{it.chosen}</span>
              </div>
              <div className="wf-triage-entry-why">
                <span className="wf-triage-entry-label">{t('wf.gate.triage.why')}</span>
                <span>{it.why}</span>
              </div>
              {it.options_considered && it.options_considered.length > 0 && (
                <details className="wf-triage-entry-considered">
                  <summary>{tp('wf.gate.triage.optionsConsidered', it.options_considered.length)}</summary>
                  <ul>
                    {it.options_considered.map((o, i) => <li key={i}>{o}</li>)}
                  </ul>
                </details>
              )}
            </div>
          ))}
        </div>
      </details>

      {/* MOCKED — real value missing, safe placeholder lets the rest ship */}
      <details className="wf-triage-section" data-cat="mocked" open={openCat.mocked}>
        <summary onClick={(e) => { e.preventDefault(); toggle('mocked'); }}>
          <span className="wf-triage-cat-label">{t('wf.gate.triage.mocked')}</span>
          <span className="wf-triage-cat-count">{counts.mocked}</span>
        </summary>
        <div className="wf-triage-list">
          {manifest.mocked.map((it) => (
            <div key={it.id} className="wf-triage-entry" data-cat="mocked">
              <div className="wf-triage-entry-id">{it.id}</div>
              <div className="wf-triage-entry-what">{it.what}</div>
              <div className="wf-triage-entry-placeholder">
                <span className="wf-triage-entry-label">{t('wf.gate.triage.placeholder')}</span>
                <span>{it.placeholder}</span>
              </div>
              {it.strategy && (
                <div className="wf-triage-entry-strategy">
                  <span className="wf-triage-entry-label">{t('wf.gate.triage.strategy')}</span>
                  <span>{it.strategy}</span>
                </div>
              )}
              {it.revisit_when && (
                <div className="wf-triage-entry-revisit">
                  <span className="wf-triage-entry-label">{t('wf.gate.triage.revisitWhen')}</span>
                  <span>{it.revisit_when}</span>
                </div>
              )}
            </div>
          ))}
        </div>
      </details>

      {/* BLOCKED — cannot proceed, needs external input */}
      <details className="wf-triage-section" data-cat="blocked" open={openCat.blocked}>
        <summary onClick={(e) => { e.preventDefault(); toggle('blocked'); }}>
          <span className="wf-triage-cat-label">{t('wf.gate.triage.blocked')}</span>
          <span className="wf-triage-cat-count">{counts.blocked}</span>
        </summary>
        <div className="wf-triage-list">
          {manifest.blocked.map((it) => (
            <div key={it.id} className="wf-triage-entry" data-cat="blocked">
              <div className="wf-triage-entry-id">{it.id}</div>
              <div className="wf-triage-entry-what">{it.what}</div>
              <div className="wf-triage-entry-needed">
                <span className="wf-triage-entry-label">{t('wf.gate.triage.neededFrom')}</span>
                <span>{it.needed_from}</span>
              </div>
              <div className="wf-triage-entry-why">
                <span className="wf-triage-entry-label">{t('wf.gate.triage.why')}</span>
                <span>{it.why}</span>
              </div>
              {it.workaround && (
                <div className="wf-triage-entry-workaround">
                  <span className="wf-triage-entry-label">{t('wf.gate.triage.workaround')}</span>
                  <span>{it.workaround}</span>
                </div>
              )}
            </div>
          ))}
        </div>
      </details>

      {/* files_touched is a flat list — collapsible footer so it
          doesn't compete with the four decision categories for attention. */}
      {manifest.files_touched && manifest.files_touched.length > 0 && (
        <details
          className="wf-triage-files"
          open={openFiles}
          onToggle={(e) => setOpenFiles((e.target as HTMLDetailsElement).open)}
        >
          <summary>
            {tp('wf.gate.triage.filesTouched', manifest.files_touched.length)}
          </summary>
          <ul className="wf-triage-files-list">
            {manifest.files_touched.map((f, i) => <li key={i}><code>{f}</code></li>)}
          </ul>
        </details>
      )}
    </div>
  );
}

/** 0.7.0 Phase 4 — interactive panel rendered when the run is paused on a
 *  Gate step. Shows the operator the rendered message + 3 decision buttons.
 *  The "Request changes" path requires a non-empty comment (the agent
 *  needs feedback to act on); the other two make the comment optional.
 *
 *  0.8.3 — when the message wraps a Feasibility-Gated triage manifest
 *  (detected via `tryParseTriageManifest`), the JSON dump is replaced
 *  with a structured visualization (`TriageManifestPanel`). Non-triage
 *  Gates render the raw message verbatim as before. */
/** Result row of the approval a workflow's Security settings require before it starts. */
const SAFETY_APPROVAL_STEP = '__safety_approval__';

/** The gate's choices come from the revision the run executes, which the
 *  server reads: the workflow as edited since may offer a step the run's
 *  revision does not have. If the read fails, explain why the fallback
 *  choices may differ from what the run accepts. */
function RunGatePanel({
  run,
  gateName,
  editedTargets,
  allowRequestChanges = true,
  ...panel
}: {
  run: WorkflowRun;
  gateName: string;
  editedTargets: string[];
  message: string;
  onDecide: (payload: DecideRunRequest) => Promise<void> | void;
  t: (key: string, ...args: (string | number)[]) => string;
  allowRequestChanges?: boolean;
}) {
  // The choices belong to one waiting Gate: a reply for another one is
  // ignored instead of being cleared from inside the effect.
  const gateKey = `${run.id}\n${gateName}`;
  const [choices, setChoices] = useState<{ key: string; targets: string[]; failure?: { error: unknown } } | null>(null);
  const fallback = editedTargets.join('\n');
  useEffect(() => {
    if (!allowRequestChanges) return;
    let live = true;
    workflowsApi.runGateChoices(run.workflow_id, run.id).then(
      targets => { if (live) setChoices({ key: gateKey, targets: targets ?? [] }); },
      (error: unknown) => {
        if (live) setChoices({ key: gateKey, targets: fallback ? fallback.split('\n') : [], failure: { error } });
      },
    );
    return () => { live = false; };
  }, [run.workflow_id, run.id, gateKey, allowRequestChanges, fallback]);
  const current = choices?.key === gateKey ? choices : null;
  return (
    // Keyed on the waiting Gate, never on its choices: choices that arrive
    // late keep the feedback typed, and the next Gate starts a fresh form.
    <GatePanel
      key={gateKey}
      {...panel}
      allowRequestChanges={allowRequestChanges}
      requestChangesTargets={current?.targets ?? []}
      {...(current?.failure && { choicesFailure: current.failure })}
    />
  );
}

function GatePanel({
  message,
  onDecide,
  t,
  allowRequestChanges = true,
  requestChangesTargets = [],
  choicesFailure,
}: {
  message: string;
  onDecide: (payload: DecideRunRequest) => Promise<void> | void;
  t: (key: string, ...args: (string | number)[]) => string;
  // Nothing has run before a pre-start approval, so there is nothing to change.
  allowRequestChanges?: boolean;
  // The steps the gate offers on "Request changes", default first; a picker
  // shows when there are several.
  requestChangesTargets?: string[];
  choicesFailure?: { error: unknown };
}) {
  const [comment, setComment] = useState('');
  const [picked, setTarget] = useState('');
  // The picked target while it is still offered, else the Gate's default:
  // the choices may arrive after the panel first rendered.
  const target = requestChangesTargets.includes(picked) ? picked : (requestChangesTargets[0] ?? '');
  const [submitting, setSubmitting] = useState<GateDecisionKind | null>(null);
  const [error, setError] = useState<ApiRequestError | string | null>(null);
  const decisionError = error instanceof ApiRequestError ? runActionRefusal('decision', error, t) : error;
  const choicesError = allowRequestChanges && choicesFailure
    ? runActionRefusal('choices', choicesFailure.error, t)
    : null;
  const problem = decisionError ?? choicesError;
  const detail = refusalDetail(error ?? choicesFailure?.error);
  const triageManifest = tryParseTriageManifest(message);

  const handle = async (decision: GateDecisionKind) => {
    if (decision === 'request_changes' && comment.trim() === '') {
      setError(t('refusal.runGateComment'));
      return;
    }
    setError(null);
    setSubmitting(decision);
    try {
      await onDecide({
        decision,
        comment: comment.trim() || null,
        ...(decision === 'request_changes' && requestChangesTargets.length > 1 && target
          ? { target }
          : {}),
      });
    } catch (e) {
      setError(e instanceof ApiRequestError ? e : refusalMessage(e));
      setSubmitting(null);
    }
  };

  return (
    <div className="wf-gate-panel">
      <div className="wf-gate-header">
        <Hand size={14} style={{ color: 'var(--kr-accent-ink)' }} />
        <span className="font-semibold">{t('wf.gate.title')}</span>
      </div>
      <div className="wf-gate-message">
        {triageManifest
          ? <TriageManifestPanel manifest={triageManifest} t={t} />
          : (message || t('wf.gate.defaultMessage'))}
      </div>
      <textarea
        className="wf-gate-comment"
        placeholder={t('wf.gate.commentPlaceholder')}
        value={comment}
        onChange={(e) => setComment(e.target.value)}
        rows={3}
        disabled={submitting !== null}
      />
      {allowRequestChanges && requestChangesTargets.length > 1 && (
        <label className="wf-gate-target text-xs text-muted">
          {t('wf.gate.requestChangesTarget')}
          <select
            className="wf-select text-sm"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            disabled={submitting !== null}
            aria-label={t('wf.gate.requestChangesTarget')}
          >
            {requestChangesTargets.map(name => (
              <option key={name} value={name}>{name}</option>
            ))}
          </select>
        </label>
      )}
      {problem && (
        <Notice tone={decisionError ? 'danger' : 'warning'}>
          {problem}
          {detail && detail !== problem && (
            <details>
              <summary>{t('common.details')}</summary>
              {detail}
            </details>
          )}
        </Notice>
      )}
      <div className="wf-gate-actions">
        <button
          className="wf-gate-btn wf-gate-btn--approve"
          onClick={() => handle('approve')}
          disabled={submitting !== null}
        >
          {submitting === 'approve'
            ? <Loader2 size={12} className="spin" />
            : <Check size={12} />}
          {t('wf.gate.approve')}
        </button>
        {allowRequestChanges && (
          <button
            className="wf-gate-btn wf-gate-btn--changes"
            onClick={() => handle('request_changes')}
            disabled={submitting !== null}
          >
            {submitting === 'request_changes'
              ? <Loader2 size={12} className="spin" />
              : <RotateCcw size={12} />}
            {t('wf.gate.requestChanges')}
          </button>
        )}
        <button
          className="wf-gate-btn wf-gate-btn--reject"
          onClick={() => handle('reject')}
          disabled={submitting !== null}
        >
          {submitting === 'reject'
            ? <Loader2 size={12} className="spin" />
            : <X size={12} />}
          {t('wf.gate.reject')}
        </button>
      </div>
    </div>
  );
}

/** 0.7.0 — surfaces commits the agent produced in its worktree but that
 *  outlived the cleanup (typically because the push step failed). Without
 *  this, the operator's only recourse is `git reflog` + dangling commit
 *  archaeology — visible to none but the very-comfortable git users.
 *
 *  Each row exposes:
 *    - Branch name + short SHA + commit-count-ahead vs base
 *    - "Push status" pill (✓ pushed | ⚠ local-only)
 *    - Copy git-checkout / git-diff command (no shell required)
 *    - "Tester en worktree" button — POSTs to /test-worktree, returns a
 *      path the operator can `cd` into. Stays as a separate worktree to
 *      avoid clobbering main.
 */
function ProducedBranchesPanel({
  run,
  branches,
  t,
}: {
  run: WorkflowRun;
  branches: ProducedBranch[];
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const { tp } = useT();
  const { confirm, dialog } = useConfirm();
  // KT-2672 — the checkout belongs to the run. Only one row can show it.
  type Checkout = { path: string, mismatch?: ApiRequestError };
  type State = { index: number, checkout?: Checkout, busy?: 'creating' | 'removing', error?: ApiRequestError | string };
  const [state, setState] = useState<State>({ index: -1 });

  const asError = (e: unknown) => e instanceof ApiRequestError ? e : refusalMessage(e);
  const errorText = (error: ApiRequestError | string | undefined) => {
    if (!(error instanceof ApiRequestError)) return error;
    // These lookup codes are shared by unrelated API routes.
    if (error.code === 'not_found') return t('refusal.testWorktreeNotFound');
    if (error.code === 'internal') return t('refusal.testWorktreeInternal');
    return localizedRefusal(error, t);
  };

  const onCreate = async (i: number) => {
    setState({ index: i, busy: 'creating' });
    try {
      // `api()` unwraps the envelope and throws on error — the resolved
      // value is `{worktree_path, branch_name, head_sha}` directly.
      const res = await workflowsApi.createTestWorktree(run.workflow_id, run.id, i);
      setState({ index: i, checkout: { path: res.worktree_path } });
    } catch (e) {
      const { head, path } = refusalParams(e);
      if (e instanceof ApiRequestError && e.code === 'test_worktree_mismatch' && head && path) {
        setState({ index: i, checkout: { path, mismatch: e } });
      } else {
        setState({ index: i, error: asError(e) });
      }
    }
  };

  const onCleanup = async (checkout: Checkout) => {
    if (!(await confirm({
      title: t('wf.produced.confirmCleanupTitle'),
      message: t('wf.produced.confirmCleanup', checkout.path),
      confirmLabel: t('wf.produced.confirmCleanupAction'),
    }))) return;
    const current = { index: state.index, checkout };
    setState({ ...current, busy: 'removing' });
    try {
      await workflowsApi.deleteTestWorktree(run.workflow_id, run.id);
      setState({ index: -1 });
    } catch (e) {
      setState(isStrongDeclined(e) ? current : { ...current, error: asError(e) });
    }
  };

  const cleanupButton = (checkout: Checkout) => (
    <button
      type="button"
      className="wf-small-btn wf-small-btn-delete-all"
      disabled={!!state.busy}
      onClick={() => onCleanup(checkout)}
      title={t('wf.produced.cleanup')}
    >
      <Trash2 size={9} /> {t('wf.produced.cleanup')}
    </button>
  );

  const copy = (s: string) => navigator.clipboard?.writeText(s).catch(() => {});

  return (
    <div className="wf-produced-branches mt-3">
      {dialog}
      <div className="wf-produced-branches-title">
        <GitBranch size={11} />
        <span>{tp('wf.produced.title', branches.length)}</span>
      </div>
      {branches.map((b, i) => {
        const active = state.index === i;
        const checkout = active ? state.checkout : undefined;
        const creating = active && state.busy === 'creating';
        const error = active ? state.error : undefined;
        const detail = refusalDetail(error);
        const message = errorText(error);
        const checkoutCmd = `git checkout ${b.branch_name}`;
        const diffCmd = `git log -p ${b.head_sha}~..${b.head_sha}`;
        return (
          <div key={i} className="wf-produced-branch-row">
            <div className="wf-produced-branch-head">
              <code title={b.branch_name}>{b.branch_name}</code>
              <span className="text-xs text-faint">·</span>
              <code className="text-xs" title={b.head_sha}>{b.head_sha.slice(0, 8)}</code>
              <span className="text-xs text-faint">·</span>
              <span className="text-xs text-muted">{tp('wf.produced.aheadCount', b.ahead)}</span>
              {b.pushed_upstream ? (
                <span className="wf-produced-pill wf-produced-pill--pushed">
                  <Check size={9} /> {t('wf.produced.pushed')}
                </span>
              ) : (
                <span className="wf-produced-pill wf-produced-pill--local">
                  <AlertTriangle size={9} /> {t('wf.produced.localOnly')}
                </span>
              )}
            </div>
            <div className="wf-produced-branch-actions">
              <button
                type="button"
                className="wf-small-btn"
                onClick={() => copy(checkoutCmd)}
                title={t('wf.produced.copyCheckout')}
              >
                <Copy size={9} /> {t('wf.produced.copyCheckout')}
              </button>
              <button
                type="button"
                className="wf-small-btn"
                onClick={() => copy(diffCmd)}
                title={t('wf.produced.copyDiff')}
              >
                <Copy size={9} /> {t('wf.produced.copyDiff')}
              </button>
              {!creating && (!checkout || checkout.mismatch) && (
                <button
                  type="button"
                  className="wf-small-btn wf-produced-test-btn"
                  disabled={!!state.busy}
                  onClick={() => onCreate(i)}
                  title={t('wf.produced.testHint')}
                >
                  <FlaskConical size={9} /> {t('wf.produced.test')}
                </button>
              )}
              {creating && (
                <span className="text-xs text-muted"><Loader2 size={9} className="spin" /> {t('wf.produced.creating')}</span>
              )}
              {checkout && !checkout.mismatch && (
                <>
                  <button
                    type="button"
                    className="wf-small-btn"
                    onClick={() => copy(`cd "${checkout.path}"`)}
                    title={t('wf.produced.copyCd')}
                  >
                    <Copy size={9} /> {t('wf.produced.cdLabel')}
                  </button>
                  <code className="wf-produced-test-path" title={checkout.path}>{checkout.path}</code>
                  {cleanupButton(checkout)}
                </>
              )}
            </div>
            {checkout?.mismatch && (
              <Notice tone="danger">
                {localizedRefusal(checkout.mismatch, t)}
                <div className="wf-produced-branch-actions mt-2">
                  <code>{checkout.path}</code>
                  {cleanupButton(checkout)}
                </div>
              </Notice>
            )}
            {message && (
              <Notice tone="danger">
                {message}
                {detail && detail !== message && (
                  <details>
                    <summary>{t('common.details')}</summary>
                    {detail}
                  </details>
                )}
              </Notice>
            )}
          </div>
        );
      })}
    </div>
  );
}

export function RunDetail({ run, workflowSteps, shadowSteps, onDelete, onCancel, onResume, onRelaunched, onOpenRootRun, onDecide, onNavigateToWorkflow, onNavigateToRun }: RunDetailProps) {
  const { t, tp, locale } = useT();
  const formatBytes = useFormatBytes();
  const formatSeconds = (ms: number) => formatTenthsOfSecond(ms, locale);
  const heavyOutputKb = useHeavyOutputThreshold();
  const [expandedStep, setExpandedStep] = useState<number | null>(null);
  const statusTimeline = runStatusTimeline(run);
  const uncertainEffect = uncertainSideEffectIntent(run);
  const stopped = run.step_results.find(step => step.terminal_stop)
    ?? run.step_results.find(step => step.status === 'Interrupted');
  const stopReason = stopped?.terminal_stop;
  const retained = stopReason?.startsWith('Settled by run retention:');
  const interrupted = run.status === 'Interrupted';
  const retentionMessage = stopReason?.includes('server.interrupted_worktree_ttl_days')
    ? t('wf.run.resumeExpired') : t('wf.run.retention');
  const quotaWait = pendingQuotaWait(run);
  const spend = runSpend(run, shadowSteps ?? []);

  const CONDITION_LABELS: Record<string, string> = {
    Stop: 'Stop',
    Skip: t('wf.skipNext'),
    Guard: t('wf.run.conditionGuard'),
  };

  const conditionLabel = (cr: string): string => {
    if (cr.startsWith('Goto:')) return `Goto \u2192 ${cr.slice(5)}`;
    return CONDITION_LABELS[cr] ?? cr;
  };

  const routedLabel = ({ exitCode, target }: RoutedOutcome): string => {
    if (target) return exitCode != null ? t('wf.run.routedExitGoto', exitCode, target) : t('wf.run.routedGoto', target);
    return exitCode != null ? t('wf.run.routedExitSkip', exitCode) : t('wf.run.routedSkip');
  };

  return (
    <div className="wf-run-card">
      <div className="flex-row gap-4">
        {/* B5 (0.7.0 UX pass) \u2014 WaitingApproval gets a hand icon + a
            distinct "\u00c0 VALIDER" badge instead of the generic status dot.
            Marie + Antony + Cyndie : trois personas pour qui les runs
            en pause se noient dans la liste. Pulse animation discr\u00e8te
            pour attirer l'\u0153il sans surcharger. */}
        {run.status === 'WaitingApproval' ? (
          <Hand size={14} style={{ color: 'var(--kr-warning)' }} />
        ) : run.status === 'StoppedByGuard' ? (
          <Shield size={12} style={{ color: 'var(--kr-warning)' }} />
        ) : (
          <span
            className="wf-step-dot"
            style={{ width: 8, height: 8, background: STATUS_COLORS[run.status] ?? 'var(--kr-text-faint)' }}
          />
        )}
        {run.status === 'WaitingApproval' ? (
          <span className="wf-run-status-badge wf-run-status-badge--gate">
            {t('wf.runStatusToReview')}
          </span>
        ) : (
          <RunStatusTrail run={run} timeline={statusTimeline} />
        )}
        <span className="text-xs text-muted flex-1">
          {new Date(run.started_at).toLocaleString(locale)}
          {run.finished_at && ` \u2014 ${new Date(run.finished_at).toLocaleString(locale)}`}
          {run.status === 'WaitingApproval' && (
            <>
              {' \u2014 '}
              <PausedSince run={run} t={t} />
              {' \u00b7 '}
              <span className="wf-paused-zero-tokens" title={t('wf.pausedZeroTokensHint')}>
                {t('wf.pausedZeroTokens')}
              </span>
            </>
          )}
        </span>
        {/* Provenance \u2014 a sub-workflow run shows which parent run/WF spawned it.
            Resolved server-side (parent_workflow_name); clickable \u2192 parent WF. */}
        {run.parent_workflow_name && (
          <button
            type="button"
            className="wf-run-provenance"
            disabled={!run.parent_workflow_id || !onNavigateToWorkflow}
            {...newTabClickProps(run.parent_workflow_id && onNavigateToWorkflow ? workflowPath(run.parent_workflow_id) : null)}
            onClick={() => run.parent_workflow_id && onNavigateToWorkflow?.(run.parent_workflow_id)}
            title={t('wf.run.provenanceHint', run.parent_workflow_name)}
          >
            <CornerDownRight size={11} />
            <span className="wf-run-provenance-name">{run.parent_workflow_name}</span>
            {run.parent_run_started_at && (
              <span className="wf-run-provenance-date">
                {' \u00b7 '}{new Date(run.parent_run_started_at).toLocaleString(locale)}
              </span>
            )}
          </button>
        )}
        {([
          ['wf.relaunch.from', run.relaunched_from_run_id],
          ['wf.relaunch.as', run.relaunched_as_run_id],
        ] as const).map(([label, linked]) => linked && (
          <button
            key={label}
            type="button"
            className="wf-run-provenance"
            disabled={!onNavigateToRun}
            onClick={(e) => { e.stopPropagation(); onNavigateToRun?.(run.workflow_id, linked); }}
            title={linked}
          >
            <ListRestart size={11} />
            <span className="wf-run-provenance-name">{t(label, linked.slice(0, 8))}</span>
          </button>
        ))}
        {spend.tokens > 0 && (
          // 0.8.2 — Explicit "total" scope. Pre-fix this badge sat next to
          // the gate's `0 tokens consumed` and read as a contradiction
          // ("you said 0, then 3579?"). The two numbers are legitimate:
          // gate-step = 0 (correct, gates burn no LLM), run-total = sum
          // across all completed steps. Adding `(total)` + a tooltip
          // disambiguates without dropping the run-cost-to-date info.
          <span
            className="text-xs text-muted"
            title={spend.shadowTokens > 0
              ? `${t('wf.tokensTotalHint')} ${t('wf.tokensTotalShadows', run.tokens_used.toLocaleString(locale), spend.shadowTokens.toLocaleString(locale))}`
              : t('wf.tokensTotalHint')}
            data-testid="wf-run-total"
          >
            {spend.tokens.toLocaleString(locale)} {t('wf.tokensTotal')}
            {spend.cost != null && (
              <span title={spend.partial ? t('wf.costTotalPartialHint') : undefined}>
                {' \u00b7 '}{spend.partial ? '\u2265 ' : ''}{formatCost(spend.cost)}
              </span>
            )}
          </span>
        )}
        {(run.status === 'Running' || run.status === 'WaitingQuota') && onCancel && (
          <button
            className="wf-run-cancel-btn"
            onClick={(e) => {
              e.stopPropagation();
              if (confirm(t('wf.cancelRunConfirm'))) onCancel();
            }}
            title={t('wf.cancelRun')}
          >
            <Square size={10} style={{ fill: 'currentColor' }} />
            {t('wf.cancelRun')}
          </button>
        )}
        {(run.status === 'Interrupted' || run.status === 'WaitingQuota') && run.run_type !== 'batch' && run.parent_run_id && onOpenRootRun && (
          // KT-2088 — a sub-workflow run resumes with its root run, whose view
          // shows what that resume may replay: the decision is read there.
          <button
            className="wf-run-again-btn"
            data-testid="resume-from-root-run"
            onClick={(e) => {
              e.stopPropagation();
              onOpenRootRun();
            }}
            title={t('wf.resumeFromRootRunHint')}
          >
            <RotateCcw size={10} />
            {t('wf.resumeFromRootRun')}
          </button>
        )}
        {(run.status === 'Interrupted' || run.status === 'WaitingQuota') && run.run_type !== 'batch' && !run.parent_run_id && onResume && (
          <button
            className="wf-run-again-btn"
            onClick={(e) => {
              e.stopPropagation();
              if (uncertainEffect) {
                const subWorkflowNote = isSubWorkflowIntent(uncertainEffect)
                  ? ` ${t('wf.resumeSubWorkflowEffectNote')}`
                  : '';
                const confirmed = confirm(t(
                  'wf.resumeUncertainConfirm',
                  uncertainEffect.step_name,
                  uncertainEffect.step_type,
                ) + subWorkflowNote);
                if (confirmed) onResume(true);
              } else {
                onResume(false);
              }
            }}
            title={uncertainEffect
              ? t('wf.resumeUncertainHint', uncertainEffect.step_name)
              : quotaWait ? t('wf.quota.resumeHint') : t('wf.resumeRunHint')}
          >
            {uncertainEffect ? <AlertTriangle size={10} /> : <RotateCcw size={10} />}
            {uncertainEffect ? t('wf.resumeUncertain') : quotaWait ? t('wf.quota.resumeNow') : t('wf.resumeRun')}
          </button>
        )}
        {onResume && <ResumeFailedRunButton run={run} onResume={onResume} />}
        {onRelaunched && canRelaunch(run) && <RelaunchRunButton runId={run.id} onRelaunched={onRelaunched} />}
        <button
          className="wf-run-delete-btn"
          onClick={(e) => { e.stopPropagation(); onDelete(); }}
          title={t('wf.deleteRun')}
        >
          <Trash2 size={10} />
        </button>
      </div>

      {quotaWait && <QuotaWaitNotice wait={quotaWait} />}
      {quotaWait && (
        <QuotaAgentSwitch
          runId={run.id}
          key={JSON.stringify([run.id, quotaWait.id, run.step_results.length])}
        />
      )}

      {/* Worktree path — surfaces the actual filesystem location of the run's
          isolated git worktree. The wizard chips promise isolation; this row
          is where the promise becomes tangible: the user can cd into it,
          inspect artefacts, or clone elsewhere. Hidden when no project bound
          (workspace_path is null) — ApiCall-only / Notify-only workflows
          legitimately have no worktree. */}
      {run.workspace_path && (
        <div className="wf-run-worktree-row mt-3">
          <span title={t('wiz.worktreeIconTooltip')} style={{ cursor: 'help', display: 'inline-flex' }}>
            <GitBranch size={11} />
          </span>
          <span className="text-xs text-muted">{t('wf.runWorktreePath')}</span>
          <code className="wf-run-worktree-path" title={run.workspace_path}>
            {run.workspace_path}
          </code>
          <button
            type="button"
            className="wf-run-worktree-copy"
            onClick={(e) => {
              e.stopPropagation();
              navigator.clipboard?.writeText(run.workspace_path ?? '').catch(() => {});
            }}
            title={t('wf.runWorktreeCopy')}
            aria-label={t('wf.runWorktreeCopy')}
          >
            <Copy size={10} />
          </button>
        </div>
      )}
      {/* 0.7.0 — Produced branches panel. Surfaces commits the agent
          made in its worktree but that were preserved on cleanup
          (typically because push failed). The agent's work is otherwise
          invisible to non-git-experts. */}
      {run.produced_branches && run.produced_branches.length > 0 && (
        <ProducedBranchesPanel key={run.id} run={run} branches={run.produced_branches} t={t} />
      )}

      {(interrupted || stopReason) && (
        <Notice
          tone="warning"
          testId="wf-terminal-stop"
          title={<>{t(interrupted ? 'wf.run.interruptedTitle' : 'wf.run.stoppedTitle')}
            {stopped && <> · {stopped.step_name}</>}</>}
        >
          {interrupted ? t('wf.run.interruption') : retained ? retentionMessage : stopReason}
          {stopReason && (interrupted || retained) && (
            <details>
              <summary>{t('wf.run.stopDetails')}</summary>
              {stopReason}
            </details>
          )}
        </Notice>
      )}

      {/* Step progress — show workflow steps with completion status when running */}
      {run.status === 'Running' && workflowSteps && workflowSteps.length > 0 && (
        <div className="mt-4 py-2">
          {workflowSteps.map((ws_step, i) => {
            // KT-2359 — the runner's in-flight row names the running step;
            // the row count would point one step past it.
            const isNext = ws_step.name === liveStepName(run.step_results, workflowSteps);
            const completed = isNext ? undefined : run.step_results.find(sr => sr.step_name === ws_step.name);
            return (
              <div key={i} className="flex-row gap-3 text-sm" style={{ padding: '3px 0' }}>
                <span
                  className="wf-step-dot"
                  style={{
                    background: completed ? (STATUS_COLORS[completed.status] ?? 'var(--kr-text-faint)') : isNext ? 'var(--kr-warning)' : 'var(--kr-border-medium)',
                    animation: isNext ? 'pulse 1.5s ease-in-out infinite' : undefined,
                  }}
                />
                <span style={{
                  fontWeight: isNext ? 600 : 400,
                  color: completed ? 'var(--kr-text-secondary)' : isNext ? 'var(--kr-warning)' : 'var(--kr-text-ghost)',
                }}>
                  {ws_step.name}
                </span>
                {ws_step.id && (
                  <CopyIdPill
                    id={ws_step.id}
                    title={t('wf.copyStepId', ws_step.name)}
                    className="wf-step-id-pill"
                  />
                )}
                {ws_step.step_type && (
                  <span className="wf-step-type-badge" data-type={
                    ws_step.step_type.type === 'ApiCall' ? 'api'
                      : ws_step.step_type.type === 'BatchApiCall' ? 'api'
                      : ws_step.step_type.type === 'Notify' ? 'notify'
                      : ws_step.step_type.type === 'BatchQuickPrompt' ? 'batch'
                      : ws_step.step_type.type === 'Gate' ? 'gate'
                      : ws_step.step_type.type === 'Exec' ? 'exec'
                      : ws_step.step_type.type === 'JsonData' ? 'data'
                      : ws_step.step_type.type === 'CollectApiData' ? 'data'
                      : ws_step.step_type.type === 'TransformData' ? 'data'
                      : ws_step.step_type.type === 'PublishPageData' ? 'page'
                      : ws_step.step_type.type === 'TaskBoard' ? 'data'
                      : ws_step.step_type.type === 'Decide' ? 'gate'
                      : ws_step.step_type.type === 'SubWorkflow' ? 'subwf'
                      : ws_step.step_type.type === 'TriggerWorkflow' ? 'subwf'
                      : 'agent'
                  }>
                    {ws_step.step_type.type === 'ApiCall' ? 'API'
                      : ws_step.step_type.type === 'BatchApiCall' ? 'API'
                      : ws_step.step_type.type === 'Notify' ? 'NOTIFY'
                      : ws_step.step_type.type === 'BatchQuickPrompt' ? 'BATCH'
                      : ws_step.step_type.type === 'Gate' ? 'GATE'
                      : ws_step.step_type.type === 'Exec' ? 'EXEC'
                      : ws_step.step_type.type === 'JsonData' ? 'DATA'
                      : ws_step.step_type.type === 'CollectApiData' ? t('wf.kindBadge.collect')
                      : ws_step.step_type.type === 'TransformData' ? t('wf.kindBadge.transform')
                      : ws_step.step_type.type === 'PublishPageData' ? 'PAGE'
                      : ws_step.step_type.type === 'TaskBoard' ? 'BOARD'
                      : ws_step.step_type.type === 'Decide' ? 'DECIDE'
                      : ws_step.step_type.type === 'SubWorkflow' ? t('wf.kindBadge.subWorkflow')
                      : ws_step.step_type.type === 'TriggerWorkflow' ? t('wf.kindBadge.trigger')
                      : 'AGENT'}
                  </span>
                )}
                {ws_step.description && (
                  <span className="text-ghost text-xs" style={{ fontStyle: 'italic' }}>{ws_step.description}</span>
                )}
                {completed && completed.duration_ms > 0 && (
                  <span className="text-ghost text-xs">{formatSeconds(completed.duration_ms)}</span>
                )}
                {/* 0.8.2 — Per-step token badge. Surfaces "which step burns
                    the most tokens" at a glance so the operator can spot
                    candidates for desagentification (swap Agent → Exec /
                    ApiCall on the hot steps). Zero-token steps (Gate, Exec,
                    Notify, ApiCall, JsonData) stay clean — only steps that
                    consumed LLM tokens, or whose usage is unknown, show it. */}
                {completed && <StepTokensBadge sr={completed} t={t} className="text-ghost text-xs" />}
                {isNext && ws_step.step_type?.type === 'SubWorkflow' && ws_step.sub_workflow_id ? (
                  <FanOutProgress childWorkflowId={ws_step.sub_workflow_id} t={t} />
                ) : isNext ? (
                  <LiveStepStatus run={run} step={ws_step} t={t} />
                ) : null}
              </div>
            );
          })}
        </div>
      )}

      {/* 0.7.0 Phase 4 — Gate decision panel when paused awaiting approval.
          Rendered ABOVE the step list so the operator's eyes land on the
          decision UI first; the step history is collapsible context behind
          it. The panel is only shown when:
            - run is Waiting (server-side state)
            - the trailing step is a Gate (so we have a message to show)
            - onDecide handler is wired (caller opted in to gating) */}
      {run.status === 'WaitingApproval' && onDecide && (() => {
        const last = run.step_results[run.step_results.length - 1];
        if (!last || last.step_kind !== 'Gate') return null;
        const safetyApproval = last.step_name === SAFETY_APPROVAL_STEP;
        return (
          <RunGatePanel
            run={run}
            gateName={last.step_name}
            message={safetyApproval ? t('wf.gate.safetyApproval') : last.output}
            onDecide={onDecide}
            t={t}
            allowRequestChanges={!safetyApproval}
            editedTargets={
              workflowSteps?.find(ws => ws.name === last.step_name)?.gate_request_changes_targets ?? []
            }
          />
        );
      })()}

      {/* Step results — clickable, expandable details for every completed
          step. Only rendered for finished runs; during a Running run the
          parent (`WorkflowDetail`) shows a unified live view with the
          same expand-per-step affordance, fed by SSE events instead of
          this static `run.step_results` snapshot which would only update
          on page reload. Splitting the responsibility avoids two parallel
          step lists fighting for the user's attention. */}
      {/* A run stopped on purpose says which guard stopped it and why,
          instead of leaving it to the step list. */}
      {(() => {
        const stop = runGuardStop(run);
        if (!stop) return null;
        return (
          <div className="wf-guard-stop" role="note" data-testid="wf-guard-stop">
            <strong><Shield size={13} /> {t('wf.guards.stoppedBy.title')}</strong>
            {stop.kind === 'timeout' && <p>{t('wf.guards.stoppedBy.timeout', stop.limitSecs)}</p>}
            {stop.kind === 'maxLlmCalls' && <p>{t('wf.guards.stoppedBy.maxLlmCalls', stop.calls, stop.limit)}</p>}
            {stop.kind === 'loopDetection' && <p>{t('wf.guards.stoppedBy.loopDetection', stop.stepName, stop.visits)}</p>}
            {stop.kind === 'engine' && <p>{stop.message}</p>}
            {stop.kind === 'step' && (
              <>
                <p>{t('wf.guards.stoppedBy.step', stop.stepName)}</p>
                {stop.lines.length > 0 && <pre>{stop.lines.join('\n')}</pre>}
                {stop.moreLines > 0 && <small>{tp('wf.guards.stoppedBy.moreLines', stop.moreLines)}</small>}
              </>
            )}
          </div>
        );
      })()}

      {/* KT-1524 — run level: which connection refuses its token, in plain
          words, instead of leaving it to the raw output of the failed step. */}
      {run.status !== 'Running' && (() => {
        const refusals = runAuthRefusals(run.step_results);
        if (refusals.length === 0) return null;
        return (
          <div className="wf-auth-refused" role="alert" data-testid="wf-auth-refused">
            <strong><AlertTriangle size={13} /> {t('wf.authRefused.title')}</strong>
            {refusals.map(refusal => (
              <p key={refusal.stepName}>
                <span className="text-faint">{t('wf.authRefused.step', refusal.stepName)}</span> — {refusal.sentence}
              </p>
            ))}
            <small>{t('wf.authRefused.hint')}</small>
          </div>
        );
      })()}

      <PublicationNotice run={run} />

      {(() => {
        // KT-1796 — a possible secret fails no step: said here, never silent.
        const possible = runPossibleSecrets(run);
        if (possible.length === 0) return null;
        return (
          <div className="wf-possible-secrets" role="note" data-testid="wf-possible-secrets">
            <strong><AlertTriangle size={13} /> {t('wf.possibleSecrets.title')}</strong>
            {possible.map(step => (
              <div key={step.stepName}>
                <p className="text-faint">{t('wf.possibleSecrets.step', step.stepName)}</p>
                {step.unreadable && <p>{t('wf.possibleSecrets.unreadable')}</p>}
                <ul>
                  {step.documents.map(doc => (
                    <li key={doc.path}>
                      {t('wf.possibleSecrets.lines', doc.path, doc.lines.join(', '))}
                      {doc.moreLines > 0 && <> {tp('wf.possibleSecrets.moreLines', doc.moreLines)}</>}
                    </li>
                  ))}
                  {step.moreDocuments > 0 && <li>{tp('wf.possibleSecrets.moreDocuments', step.moreDocuments)}</li>}
                </ul>
              </div>
            ))}
            <small>{t('wf.possibleSecrets.hint')}</small>
          </div>
        );
      })()}

      {run.step_results.length > 0 && run.status !== 'Running' && (
        <div className="mt-4">
          {run.step_results.map((sr, i) => {
            const displaySummary = sr.output && !sr.output_truncated
              ? stepDisplaySummary(sr.step_kind, sr.output, { t, tp }) : null;
            const isExpanded = expandedStep === i;
            // 2026-06-10 — on_failure compensation steps are visually fenced
            // off: pre-fix a green rollback right after the failed step read
            // as "the run continued past the failure" (live confusion on the
            // Ticket→PR run). The banner marks where compensation starts.
            const isFirstRollback = !!sr.is_rollback && !(run.step_results[i - 1]?.is_rollback);
            // 2026-06-12 — fan-out aggregate (sub_workflow_foreach_file):
            // per-task table + chip. PARTIAL is Success engine-side (so the
            // run continues to pr_draft) — the warning chip is how a human
            // notices the partial without reading the raw envelope JSON.
            const foreach = sr.step_kind === 'SubWorkflow' ? parseForeachEnvelope(sr.output) : null;
            // The child workflow that ran the fan-out items — its id lives on
            // the SubWorkflow step definition. Lets each per-task row link to
            // the child sub-workflow's run list (2026-06-13 user request).
            const childWorkflowId = foreach
              ? workflowSteps?.find(ws => ws.name === sr.step_name)?.sub_workflow_id ?? null
              : null;
            // KT-1525 — what the step left in the run, and whether it is heavy.
            const outputBytes = stepOutputBytes(sr);
            const heavyOutput = isHeavyOutput(outputBytes, heavyOutputKb);
            const sourceWeights = sr.step_kind === 'CollectApiData' ? collectSourceWeights(sr.output) : [];
            const routed = routedOutcome(sr);
            return (
              <div key={i} className="wf-step-result" data-expanded={isExpanded} data-rollback={sr.is_rollback ? 'true' : undefined}>
                {isFirstRollback && (
                  <div className="wf-rollback-separator" data-testid="wf-rollback-separator">
                    ⚠ {t('wf.rollbackSection')}
                  </div>
                )}
                <button
                  className="wf-step-result-btn"
                  data-expanded={isExpanded}
                  onClick={() => setExpandedStep(isExpanded ? null : i)}
                  aria-expanded={isExpanded}
                >
                  <span
                    className="wf-step-result-dot"
                    style={{ background: STATUS_COLORS[sr.status] ?? 'var(--kr-text-faint)' }}
                  />
                  <span className="font-semibold">{sr.step_name}</span>
                  {sr.quota_wait && (
                    <span className="wf-step-kind-badge" data-kind="quota" title={t('wf.quota.stepHint')}>
                      <Clock size={9} /> {t('run.status.quota')}
                    </span>
                  )}
                  {sr.is_rollback && (
                    <span className="wf-step-kind-badge" data-kind="rollback" style={{ color: 'var(--kr-warning)', borderColor: 'rgba(var(--kr-warning-rgb), 0.4)' }}>
                      {t('wf.kindBadge.rollback')}
                    </span>
                  )}
                  {/* Snapshot of what was actually used for this step at
                      run time — frozen on the row so editing the workflow
                      afterwards (swapping agent, retargeting plugin) keeps
                      the run history honest. Null = legacy row written
                      before the field shipped — fall back to nothing. */}
                  {sr.step_kind === 'ApiCall' && (
                    <span className="wf-step-kind-badge" data-kind="api">
                      <Plug size={9} /> {stepTypeLabel(t, 'ApiCall')}
                      {(sr.step_api_plugin_slug || sr.step_api_endpoint_path) && (
                        <span className="text-xs text-ghost" style={{ fontWeight: 400, marginLeft: 4 }}>
                          {sr.step_api_plugin_slug ?? '?'}
                          {sr.step_api_endpoint_path ? ` · ${sr.step_api_endpoint_path}` : ''}
                        </span>
                      )}
                    </span>
                  )}
                  {sr.step_kind === 'Notify' && (
                    <span className="wf-step-kind-badge" data-kind="notify">
                      <Send size={9} /> {stepTypeLabel(t, 'Notify')}
                    </span>
                  )}
                  {sr.step_kind === 'BatchQuickPrompt' && (
                    <span className="wf-step-kind-badge">
                      <Layers size={9} /> {stepTypeLabel(t, 'BatchQuickPrompt')}
                    </span>
                  )}
                  {sr.step_kind === 'Gate' && (
                    <span className="wf-step-kind-badge" data-kind="gate">
                      <Hand size={9} /> {stepTypeLabel(t, 'Gate')}
                    </span>
                  )}
                  {sr.step_kind === 'Exec' && (
                    <span className="wf-step-kind-badge" data-kind="exec">
                      <Terminal size={9} /> {stepTypeLabel(t, 'Exec')}
                    </span>
                  )}
                  {sr.step_kind === 'CollectApiData' && (
                    <span className="wf-step-kind-badge" data-kind="data">
                      <Database size={9} /> {t('wf.kindBadge.collect')}
                    </span>
                  )}
                  {sr.step_kind === 'TransformData' && (
                    <span className="wf-step-kind-badge" data-kind="data">
                      <Shuffle size={9} /> {t('wf.kindBadge.transform')}
                    </span>
                  )}
                  {sr.step_kind === 'SubWorkflow' && (
                    <span className="wf-step-kind-badge" data-kind="subworkflow">
                      <GitBranch size={9} /> {t('wf.kindBadge.subWorkflow')}
                    </span>
                  )}
                  {foreach && (
                    <span
                      className="wf-step-kind-badge"
                      data-testid="wf-foreach-chip"
                      style={foreach.failed > 0
                        ? { color: 'var(--kr-warning)', borderColor: 'rgba(var(--kr-warning-rgb), 0.4)' }
                        : { color: 'var(--kr-success)', borderColor: 'rgba(var(--kr-success-rgb), 0.4)' }}
                    >
                      {foreach.failed > 0
                        ? `⚠ ${foreach.succeeded}/${foreach.total} · ${tp('wf.foreachFailedChip', foreach.failed)}`
                        : `${foreach.succeeded}/${foreach.total}`}
                    </span>
                  )}
                  {/* 2026-06-11 Phase 1c — drill indicator into the nested
                      child run. Full recursive tree view is a follow-up; this
                      surfaces that a child run exists + its id. */}
                  {sr.child_run_id && (
                    <span className="text-2xs text-ghost" title={sr.child_run_id} style={{ fontFamily: 'var(--kr-font-mono)' }}>
                      ↳ {t('wf.subRun')} {sr.child_run_id.slice(0, 8)}…
                    </span>
                  )}
                  {sr.step_kind === 'Agent' && sr.step_agent && (
                    <span className="text-xs font-semibold" style={{ color: agentTextColor(sr.step_agent) }}>
                      {AGENT_LABELS[sr.step_agent] ?? sr.step_agent}
                    </span>
                  )}
                  {/* Backend-stamped at run time; an older run without it stays
                      unknown rather than borrowing today's workflow config. */}
                  <StepModelBadge sr={sr} t={t} />
                  <span className="text-ghost">
                    {sr.duration_ms > 0 ? formatSeconds(sr.duration_ms) : ''}
                  </span>
                  {sr.output_truncated && <StatusBadge size="sm" tone="warning">{t('wf.outputPreviewOnly')}</StatusBadge>}
                  {heavyOutput && <HeavyOutputBadge bytes={outputBytes} />}
                  {routed ? (
                    <span className="wf-condition-badge" data-action="routed" title={t('wf.run.routedHint')} data-testid="wf-step-routed">
                      {routedLabel(routed)}
                    </span>
                  ) : sr.condition_result && (
                    <span className="wf-condition-badge" data-action={sr.condition_result === 'Stop' || sr.condition_result === 'Guard' ? 'stop' : 'other'}>
                      {conditionLabel(sr.condition_result)}
                    </span>
                  )}
                  {/* "→ next" only on NOMINAL continuation: never on a
                      rollback step, never when the next row is rollback
                      (the run did NOT "continue", it's compensating). */}
                  {!sr.condition_result && sr.status === 'Success' && i < run.step_results.length - 1
                    && !sr.is_rollback && !run.step_results[i + 1]?.is_rollback && (
                    <span className="text-2xs" style={{ color: 'var(--kr-success)' }}>&rarr; {t('wf.nextStepArrow')}</span>
                  )}
                  <span className="flex-1" />
                  {!isExpanded && sr.output && (
                    <span className="wf-step-output-preview">
                      {displaySummary ?? stepOutputPreview(sr.output, undefined, { t, tp })}
                    </span>
                  )}
                  <ChevronRight size={10} className={isExpanded ? 'wf-chevron-rotated text-ghost flex-shrink-0' : 'wf-chevron text-ghost flex-shrink-0'} />
                </button>

                {isExpanded && (
                  <div className="wf-step-output-full">
                    <AgentProvenanceDetails sr={sr} t={t} locale={locale} />
                    {sr.native_tool_calls && sr.native_tool_calls.length > 0 && (
                      <div className="wf-native-tools" data-testid="wf-native-tools">
                        <span className="wf-native-tools-label">{t('wf.nativeTools')}</span>
                        {sr.native_tool_calls.map((call, callIndex) => (
                          <span
                            key={`${call.name}-${callIndex}`}
                            className="wf-native-tool-chip"
                            data-ok={call.ok ? 'true' : 'false'}
                            title={call.ok ? t('wf.nativeToolSucceeded') : t('wf.nativeToolFailed')}
                          >
                            {call.ok ? '✓' : '!'} {call.name}
                          </span>
                        ))}
                        <span className="text-2xs text-ghost">{t('wf.nativeToolsSafeLog')}</span>
                      </div>
                    )}
                    {sr.step_kind === 'Agent'
                      && (sr.step_agent === 'Ollama' || sr.step_agent === 'LiteLlm')
                      && (!sr.native_tool_calls || sr.native_tool_calls.length === 0) && (
                        <div className="wf-native-tools-empty" data-testid="wf-native-tools-empty" role="note">
                          <span className="wf-native-tools-label">{t('wf.nativeToolsNone')}</span>
                          <span className="text-2xs text-ghost">{t('wf.nativeToolsNoneHint')}</span>
                        </div>
                    )}
                    {foreach && (
                      <table className="wf-foreach-table" data-testid="wf-foreach-table">
                        <thead>
                          <tr>
                            <th>#</th>
                            <th>{t('wf.foreachTaskCol')}</th>
                            <th>{t('wf.status')}</th>
                            <th style={{ textAlign: 'right' }}>{t('wf.tokens')}</th>
                            <th style={{ textAlign: 'right' }}>{t('wf.duration')}</th>
                            <th>{t('wf.subRun')}</th>
                          </tr>
                        </thead>
                        <tbody>
                          {foreach.items.map(it => (
                            <tr key={`${it.item}-${it.id}`}>
                              <td className="text-ghost">{it.item}</td>
                              <td style={{ fontFamily: 'var(--kr-font-mono)' }}>{it.id}</td>
                              {/* binary headline color (ok/failed); the 0 tk
                                  hint carries the per-type detail */}
                              <td style={{ color: it.status === 'Failed' ? (STATUS_COLORS['Failed'] ?? 'var(--kr-warning)') : (STATUS_COLORS['Success'] ?? 'var(--kr-success)') }}>
                                {runStatusLabel(t, it.status)}{isZeroTokenItem(it.status) ? ' · 0 tk' : ''}
                              </td>
                              {/* per-sub-run cost/timing — absent on runs from
                                  before the engine surfaced them, and on
                                  engine-applied items (no child run) → em dash */}
                              <td className="text-ghost" style={{ textAlign: 'right', fontFamily: 'var(--kr-font-mono)' }}>
                                {it.tokens != null ? it.tokens.toLocaleString(locale) : '—'}
                              </td>
                              <td className="text-ghost" style={{ textAlign: 'right', fontFamily: 'var(--kr-font-mono)' }}>
                                {it.duration_ms != null ? formatSeconds(it.duration_ms) : '—'}
                              </td>
                              <td className="text-ghost" style={{ fontFamily: 'var(--kr-font-mono)' }} title={it.child_run_id ?? undefined}>
                                {it.child_run_id
                                  ? (childWorkflowId && (onNavigateToRun || onNavigateToWorkflow)
                                      ? <button
                                          type="button"
                                          className="wf-subrun-link"
                                          {...newTabClickProps(it.child_run_id ? workflowPath(childWorkflowId, it.child_run_id) : workflowPath(childWorkflowId))}
                                          onClick={() => {
                                            const childRunId = it.child_run_id;
                                            if (onNavigateToRun && childRunId) {
                                              onNavigateToRun(childWorkflowId, childRunId);
                                            } else {
                                              onNavigateToWorkflow?.(childWorkflowId);
                                            }
                                          }}
                                          title={t('wf.openSubRun')}
                                        >{it.child_run_id.slice(0, 8)}… ↗</button>
                                      : `${it.child_run_id.slice(0, 8)}…`)
                                  : '—'}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    )}
                    {(() => {
                      const sentence = authRefusalSentence(sr.output);
                      return sentence && (
                        <div className="wf-auth-refused" role="note" data-testid="wf-step-auth-refused">{sentence}</div>
                      );
                    })()}
                    {heavyOutput && (
                      <HeavyOutputNotice stepName={sr.step_name} bytes={outputBytes} sources={sourceWeights} />
                    )}
                    {!heavyOutput && <SourceWeights sources={sourceWeights} />}
                    {sr.output_truncated && <Notice tone="warning">{t('wf.outputPreviewHint')}</Notice>}
                    {(() => {
                      // KT-1518 — the step moved on its agent's fallback chain.
                      const { notices, rest } = splitStepNotices(sr.output ?? '');
                      return (
                        <>
                          <StepFallbackHops hops={sr.agent_provenance?.fallbacks ?? []} served={sr.step_model} />
                          {notices.map((notice, at) => <FallbackNoticeLine key={at} notice={notice} />)}
                          {displaySummary ? (
                            <>
                              <p>{displaySummary}</p>
                              <details>
                                <summary>{t('run.originalOutput')}</summary>
                                <div className="wf-step-output-code">{readableStepOutput(sr.output ?? '')}</div>
                              </details>
                            </>
                          ) : (
                            <div className="wf-step-output-code">
                              {sr.output_truncated
                                ? sr.output_preview
                                : readableStepOutput(notices.length > 0 ? rest : sr.output ?? '') || t('wf.noOutput')}
                            </div>
                          )}
                        </>
                      );
                    })()}
                    <div className="flex-row gap-6 mt-3 text-xs text-faint">
                      <span>{t('wf.run.fieldLabel', t('wf.status'))} <span style={{ color: STATUS_COLORS[sr.status] ?? 'var(--kr-text-faint)' }}>{runStatusLabel(t, routed ? 'Routed' : sr.status)}</span></span>
                      {sr.duration_ms > 0 && <span>{t('wf.run.fieldLabel', t('wf.duration'))} {formatSeconds(sr.duration_ms)}</span>}
                      <span data-testid="wf-step-output-size">{t('wf.run.fieldLabel', t('wf.heavyOutput.size'))} {formatBytes(outputBytes)}</span>
                      {stepTokensUnknown(sr)
                        ? <span>{t('wf.run.tokensLabel')} {t('wf.stepTokensUnknown')}</span>
                        : (sr.tokens_used ?? 0) > 0 && <span>{t('wf.run.tokensLabel')} {sr.tokens_used}</span>}
                      {sr.condition_result && <span>{t('wf.run.conditionLabel')} <span className="text-warning">{conditionLabel(sr.condition_result)}</span></span>}
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
