import { useId, useState, type ReactNode } from 'react';
import { Hourglass, Pause } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { formatDuration, runElapsedMs, silentMs, type LiveRun } from '../lib/agentRunProgress';
import { useSecondTicker } from '../hooks/useSecondTicker';
import { LoadingState } from './ui/LoadingState';
import { agentModelText, type AgentIdentityModel } from './ui/agentIdentityKinds';
import { ActivityToggle } from './ActivityToggle';
import { AgentRunProgressPanel } from './AgentRunProgressPanel';
import './AgentWorking.css';

/** running: the agent works; queued: it has not started; waiting: it started
 *  and waits upstream (quota, or another run holds the slot). */
export type AgentWorkingState = 'running' | 'queued' | 'waiting';

export interface AgentWorkingProps {
  state: AgentWorkingState;
  agentLabel: string;
  /** Written only when it is a concrete id: an unknown model is not news here. */
  model?: AgentIdentityModel;
  /** The run's live report: its phase in the line, its panel as the details. */
  run?: LiveRun | null;
  /** Elapsed seconds known by the caller, when there is no run report. */
  elapsedSeconds?: number | undefined;
  /** Start time, when neither a run nor elapsed seconds are known. */
  startedAt?: string;
  /** Replaces the state's sentence (a workflow step still preparing). */
  label?: string | undefined;
  /** A short muted note after the time (the agent's last log line). */
  hint?: ReactNode;
  /** Logs for this reply share the same disclosure as the run phases. */
  logs?: ReactNode;
}

/** Below it, an agent that thinks or builds is not worth a remark. */
export const SILENCE_SHOWN_AFTER_MS = 2 * 60_000;

/** KT-1906 — the one block that says an agent is working on a reply, whatever
 *  the bubble: what it does, for how long, and its phases folded under Details. */
export function AgentWorking({
  state, agentLabel, model, run = null, elapsedSeconds, startedAt, label, hint, logs,
}: AgentWorkingProps) {
  const { t } = useT();
  const detailsId = useId();
  const stopped = run?.progress.stopped ?? null;
  const abnormalStop = !!stopped && stopped !== 'finished';
  // An abnormal stop opens the details: its reason lives in the panel.
  const [open, setOpen] = useState<boolean | null>(null);
  const expanded = open ?? abnormalStop;
  const ticks = !stopped && (!!run || (elapsedSeconds === undefined && !!startedAt));
  const now = useSecondTicker(ticks);

  const elapsedMs = run
    ? runElapsedMs(run, now)
    : elapsedSeconds !== undefined
      ? elapsedSeconds * 1000
      : startedAt && !Number.isNaN(Date.parse(startedAt))
        ? Math.max(0, now - Date.parse(startedAt))
        : null;
  const phase = state === 'running' && run ? t(`runProgress.phase.${run.progress.phase}`, agentLabel) : null;
  const sentence = label
    ?? (phase ? `${agentLabel} · ${phase}` : t(`agentWorking.${state}`, agentLabel));
  const silent = state === 'running' && run && !stopped ? silentMs(run, now) : 0;
  const modelText = model?.kind === 'id' ? agentModelText(model, t) : null;

  return (
    <div className="agent-working" data-state={state} data-testid="agent-working">
      <div className="agent-working-line">
        {state === 'running' ? (
          <LoadingState size="sm" message={sentence} className="agent-working-status" />
        ) : (
          <span className="agent-working-status" role="status" aria-live="polite">
            <span className="agent-working-icon" aria-hidden="true">
              {state === 'queued' ? <Hourglass /> : <Pause />}
            </span>
            <span>{sentence}</span>
          </span>
        )}
        {modelText && <span className="agent-working-meta" data-testid="agent-working-model">{modelText}</span>}
        {elapsedMs !== null && (
          <span className="agent-working-meta agent-working-time" data-testid="agent-working-elapsed">
            {formatDuration(elapsedMs)}
          </span>
        )}
        {silent >= SILENCE_SHOWN_AFTER_MS && (
          <span className="agent-working-meta" data-testid="agent-working-silent">
            {t('agentWorking.silent', formatDuration(silent))}
          </span>
        )}
        {hint && <span className="agent-working-meta agent-working-hint">{hint}</span>}
        {run && (
          <ActivityToggle controls={detailsId} open={expanded} onToggle={() => setOpen(!expanded)}
            testId="agent-working-details-toggle">
            {t('agentWorking.details')}
          </ActivityToggle>
        )}
      </div>
      {run && (
        <div id={detailsId} className="agent-working-details" hidden={!expanded}>
          <AgentRunProgressPanel run={run} agentLabel={agentLabel} />
          {logs}
        </div>
      )}
    </div>
  );
}
