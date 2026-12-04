// KT-1490 — a Quick Exec an agent saved that hands run values to a program
// Kronn does not model is saved inactive. A human activates it here, where
// they already are: the room that created it, a Page action, a workflow step.
// Activation is the human's only: it names the line that was read, and the
// server refuses it if the line changed since.
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { AlertTriangle, CheckCircle2, Loader2 } from 'lucide-react';
import { quickExecs as quickExecsApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { workflowPath } from '../lib/routes';
import type { ActivationCardPayload } from '../lib/activationCard';
import { commandLine } from '../lib/commandLine';
import type { QuickExec } from '../types/generated';
import './QuickExecActivation.css';

/** Activates the line read, then reports it. */
async function activate(exec: QuickExec): Promise<void> {
  await quickExecsApi.activate(exec.id, { command: exec.command, args: exec.args });
}

type Phase = 'loading' | 'waiting' | 'activated' | 'missing' | 'refused';

interface CardProps {
  card: ActivationCardPayload;
}

/** The room's card: « Activer « X » : fastly reçoit des valeurs du run ». */
export function QuickExecActivationCard({ card }: CardProps) {
  const { t } = useT();
  const [phase, setPhase] = useState<Phase>('loading');
  const [exec, setExec] = useState<QuickExec | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let cancelled = false;
    Promise.all([quickExecsApi.list(), quickExecsApi.pendingApprovals()])
      .then(([execs, pending]) => {
        if (cancelled) return;
        const found = execs.find(item => item.id === card.quick_exec_id) ?? null;
        setExec(found);
        const waiting = found ? pending.find(item => item.id === found.id) : undefined;
        if (!found) setPhase('missing');
        else if (!waiting) setPhase('activated');
        else setPhase(waiting.refused ? 'refused' : 'waiting');
      })
      .catch(() => { if (!cancelled) setPhase('missing'); });
    return () => { cancelled = true; };
  }, [card.quick_exec_id, version]);

  // A line refused because it changed since it was read is read again, so the
  // card shows the new line the human is asked about.
  const onActivate = async () => {
    if (!exec || busy) return;
    setBusy(true);
    setError(null);
    try {
      await activate(exec);
      setPhase('activated');
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setVersion(value => value + 1);
    } finally {
      setBusy(false);
    }
  };

  // The refusal is the server's to keep: a reload shows « Refusée » because
  // the server says so, not because this component remembers.
  const onRefuse = async () => {
    if (!exec || busy) return;
    setBusy(true);
    setError(null);
    try {
      await quickExecsApi.refuseActivation(exec.id, { command: exec.command, args: exec.args });
      setPhase('refused');
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setVersion(value => value + 1);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section
      className="qe-activation-card"
      data-testid="qe-activation-card"
      data-phase={phase}
      aria-label={t('qeActivation.aria', card.name)}
    >
      {phase === 'loading' && <Loader2 size={12} className="spin" aria-hidden="true" />}
      {phase === 'waiting' && exec && (
        <>
          <p className="qe-activation-card__title">
            <AlertTriangle size={12} aria-hidden="true" />
            <strong>{t('qeActivation.title', card.name, card.program)}</strong>
          </p>
          <pre className="qe-command qe-activation-card__line">{commandLine(exec.command, exec.args)}</pre>
          <p className="qe-activation-card__hint">{t('qeActivation.hint', card.program)}</p>
          <div className="qe-activation-card__actions">
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="primary"
              disabled={busy}
              onClick={() => { void onActivate(); }}
            >
              {t('qeActivation.activate')}
            </button>
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="secondary"
              disabled={busy}
              onClick={() => { void onRefuse(); }}
            >
              {t('qeActivation.refuse')}
            </button>
          </div>
          {error && <p role="alert" className="qe-activation-card__error">{error}</p>}
        </>
      )}
      {phase === 'activated' && (
        <p className="qe-activation-card__title">
          <CheckCircle2 size={12} aria-hidden="true" /> {t('qeActivation.done', card.name)}
        </p>
      )}
      {phase === 'refused' && <p className="qe-activation-card__title">{t('qeActivation.refused', card.name)}</p>}
      {phase === 'missing' && <p className="qe-activation-card__title">{t('qeActivation.missing', card.name)}</p>}
    </section>
  );
}

/** A Quick Exec waiting for a human, with the line the notice shows: the
 * activation names exactly this line, never one read later. */
export interface PendingActivation {
  id: string;
  name: string;
  program: string;
  command: string;
  args: string[];
  /** KT-1695 — the workflow steps that use it, when it is listed with them. */
  steps?: string[];
}

/** An Exec line of a workflow step waiting for a human: activated in the
 * workflow's own page, where the line is edited. */
export interface PendingStepLine {
  workflowId: string;
  step: string;
}

interface ActivateAllProps {
  items: PendingActivation[];
  /** Called once the Quick Execs are activated, so the caller refreshes what it shows. */
  onActivated?: () => void;
  /** Called when a line was refused (it changed since), so the caller reads the new line. */
  onRefresh?: () => void;
  /** The caller is already activating something: nothing else is started. */
  disabled?: boolean;
  /** The title of the surface: the button sits on its row, on the right, and
   * the confirmation opens right under it. Without one, the button heads the
   * block on a row of its own. */
  heading?: ReactNode;
}

/** KT-1695 — « Activate all (N) »: one confirmation for every Quick Exec that
 * waits. Each command is shown (collapsed), and one checkbox per distinct
 * program carries the wording of a single activation. Confirming activates
 * each line through the same human-only endpoint as the per-card button: the
 * line shown is the line sent, and a line that changed since is refused. */
export function ActivateAllQuickExecs({ items, onActivated, onRefresh, disabled = false, heading }: ActivateAllProps) {
  const { t } = useT();
  const [open, setOpen] = useState(false);
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [running, setRunning] = useState(false);
  const [errors, setErrors] = useState<string[]>([]);
  const programs = useMemo(() => [...new Set(items.map(item => item.program))], [items]);
  if (items.length < 2 && errors.length === 0 && !heading) return null;

  const allTicked = programs.every(program => ticked.has(program));
  const toggle = (program: string) => setTicked(current => {
    const next = new Set(current);
    if (next.has(program)) next.delete(program);
    else next.add(program);
    return next;
  });

  const confirm = async () => {
    if (!allTicked || running || disabled) return;
    setRunning(true);
    setErrors([]);
    const failed: string[] = [];
    let activated = 0;
    // One after the other: each line is its own human activation, and the
    // server settles each against the line that was read.
    for (const item of items) {
      try {
        await quickExecsApi.activate(item.id, { command: item.command, args: item.args });
        activated += 1;
      } catch (cause) {
        failed.push(`${item.name}: ${cause instanceof Error ? cause.message : String(cause)}`);
      }
    }
    setErrors(failed);
    setRunning(false);
    if (failed.length === 0) {
      setOpen(false);
      setTicked(new Set());
    }
    if (activated > 0) onActivated?.();
    else onRefresh?.();
  };

  return (
    <div className="qe-activate-all" data-testid="qe-activate-all" data-headed={heading ? 'true' : undefined}>
      {(heading || (!open && items.length >= 2)) && (
        <div className="qe-activate-all__head" data-testid="qe-activate-all-head">
          {heading}
          {!open && items.length >= 2 && (
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="primary"
              disabled={disabled}
              onClick={() => setOpen(true)}
            >
              {t('qeActivateAll.button', items.length)}
            </button>
          )}
        </div>
      )}
      {open && (
        <section
          className="qe-activate-all__confirm"
          data-testid="qe-activate-all-confirm"
          aria-label={t('qeActivateAll.title', items.length)}
        >
          <p className="qe-activation-card__title">
            <AlertTriangle size={12} aria-hidden="true" />
            <strong>{t('qeActivateAll.title', items.length)}</strong>
          </p>
          <ul className="qe-activate-all__list">
            {items.map(item => (
              <li key={item.id} className="qe-activate-all__item">
                <details>
                  <summary>
                    <strong>{item.name}</strong>
                    <span>{' — '}{t('qeActivation.receives', item.program)}</span>
                    {item.steps && item.steps.length > 0 && (
                      <span>{' — '}{t('qeActivation.usedBy', item.steps.join(', '))}</span>
                    )}
                  </summary>
                  <pre className="qe-command">{commandLine(item.command, item.args)}</pre>
                </details>
              </li>
            ))}
          </ul>
          {programs.map(program => (
            <label key={program} className="qe-activate-all__check">
              <input
                type="checkbox"
                checked={ticked.has(program)}
                disabled={running}
                onChange={() => toggle(program)}
              />
              <span>{t('exec.unmodelledApprove', program)}</span>
            </label>
          ))}
          <div className="qe-activation-card__actions">
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="primary"
              disabled={!allTicked || running || disabled}
              onClick={() => { void confirm(); }}
            >
              {t('qeActivateAll.confirm', items.length)}
            </button>
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="secondary"
              disabled={running}
              onClick={() => { setOpen(false); setErrors([]); }}
            >
              {t('qeActivateAll.cancel')}
            </button>
          </div>
        </section>
      )}
      {errors.map(message => (
        <p key={message} role="alert" className="qe-pending-activation__error">{message}</p>
      ))}
    </div>
  );
}

interface NoticeProps {
  items: PendingActivation[];
  steps?: PendingStepLine[];
  /** Called once an item is activated, so the caller refreshes what it shows. */
  onActivated?: () => void;
  /** Called when the server refused the line shown (it changed since), so the
   * caller reads the new line and the notice shows it. */
  onRefresh?: () => void;
}

/** « en attente d'activation » with the activate button, where a Page action or
 * a workflow step would otherwise fail on an inactive Quick Exec. */
export function PendingActivationNotice({ items, steps = [], onActivated, onRefresh }: NoticeProps) {
  const { t } = useT();
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (items.length === 0 && steps.length === 0) return null;

  const onActivate = async (item: PendingActivation) => {
    if (busy) return;
    setBusy(item.id);
    setError(null);
    try {
      // The line shown is the line sent: a line that changed since is refused
      // by the server, and the notice is refreshed to show the new one.
      await quickExecsApi.activate(item.id, { command: item.command, args: item.args });
      onActivated?.();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      onRefresh?.();
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="qe-pending-activation" data-testid="qe-pending-activation" role="status">
      <ActivateAllQuickExecs
        items={items}
        disabled={busy !== null}
        onActivated={onActivated}
        onRefresh={onRefresh}
      />
      {items.map(item => (
        <div key={item.id} className="qe-pending-activation__item">
          <AlertTriangle size={12} aria-hidden="true" />
          <strong>{t('qeActivation.pending', item.name)}</strong>
          <span>{' — '}{t('qeActivation.receives', item.program)}</span>
          {item.steps && item.steps.length > 0 && (
            <span>{' — '}{t('qeActivation.usedBy', item.steps.join(', '))}</span>
          )}
          <pre className="qe-command">{commandLine(item.command, item.args)}</pre>
          <button
            type="button"
            className="qe-activation-btn"
            data-kind="primary"
            disabled={busy !== null}
            onClick={() => { void onActivate(item); }}
          >
            {t('qeActivation.activateNamed', item.name)}
          </button>
        </div>
      ))}
      {steps.map(line => (
        <div key={`${line.workflowId}:${line.step}`} className="qe-pending-activation__item">
          <AlertTriangle size={12} aria-hidden="true" />
          <strong>{t('qeActivation.stepPending', line.step)}</strong>
          <span>{' — '}</span>
          <a href={workflowPath(line.workflowId)} target="_blank" rel="noreferrer">
            {t('qeActivation.openWorkflow')}
          </a>
        </div>
      ))}
      {error && <p role="alert" className="qe-pending-activation__error">{error}</p>}
    </div>
  );
}
