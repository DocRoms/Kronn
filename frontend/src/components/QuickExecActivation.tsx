// KT-1490 — a Quick Exec an agent saved waits inactive (KT-2212: whatever its
// arguments). A human activates it here, where they already are: the room
// that created it, a Page action, a workflow step. Activation is the human's
// only: it names the execution that was read (line, variables and their
// sources), and the server refuses it if any of it changed since.
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { AlertTriangle, CheckCircle2, Loader2 } from 'lucide-react';
import { quickExecs as quickExecsApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import { workflowPath } from '../lib/routes';
import type { ActivationCardPayload } from '../lib/activationCard';
import { commandLine } from '../lib/commandLine';
import { activationRequest, isAgentCode } from '../lib/quickExecActivation';
import { ApiRequestError } from '../lib/apiRequestError';
import type { PromptVariable, QuickExec, QuickExecBinaryBlock } from '../types/generated';
import { QuickExecBlockNote } from './QuickExecBlockNote';
import { ThreadCard } from './ui/ThreadCard';
import './QuickExecActivation.css';
import { isStrongDeclined } from '../lib/strongConfirm';

/** Activates the execution read, then reports it. */
async function activate(exec: QuickExec): Promise<void> {
  await quickExecsApi.activate(exec.id, activationRequest(exec));
}

/** KT-2212 — the variables a line receives, with where each value comes from:
 * a project secret is named, with the program it is passed to. A line bound to
 * no project reads the secret of whichever project it is run in: the card says
 * so, since that project is not known when it is activated. */
export function ReadVariables({ variables, program, projectId }: {
  variables: PromptVariable[];
  program: string;
  projectId?: string | null;
}) {
  const { t } = useT();
  if (variables.length === 0) return null;
  const source = (variable: PromptVariable) => {
    switch (variable.source) {
      case 'project_env':
        return projectId
          ? t('qeActivation.varSecret', variable.source_ref ?? '', program)
          : t('qeActivation.varSecretGlobal', variable.source_ref ?? '', program);
      case 'kronn_context':
        return t('qeActivation.varContext', variable.source_ref ?? '');
      default:
        return t('qeActivation.varInput');
    }
  };
  return (
    <div className="qe-activation-vars" data-testid="qe-activation-vars">
      <p className="qe-activation-card__hint">{t('qeActivation.vars')}</p>
      <ul>
        {variables.map(variable => (
          <li key={variable.name} data-source={variable.source ?? 'user_input'}>
            <code>{`{{${variable.name}}}`}</code>
            {' — '}
            {variable.source === 'project_env'
              ? <strong role="note">{source(variable)}</strong>
              : source(variable)}
          </li>
        ))}
      </ul>
    </div>
  );
}

type Phase = 'loading' | 'waiting' | 'activated' | 'missing' | 'refused' | 'stale';

/** The most lines one « Tout activer » sends (the server's `MAX_BATCH_ACTIVATION`). */
export const MAX_BATCH_ACTIVATION = 200;

interface CardProps {
  card: ActivationCardPayload;
}

/** The room's card: « Activer « X » : fastly reçoit des valeurs du run », or,
 * for code an agent wrote, « Activer « X » : code écrit par un agent ». */
export function QuickExecActivationCard({ card }: CardProps) {
  const { t } = useT();
  const [phase, setPhase] = useState<Phase>('loading');
  const [exec, setExec] = useState<QuickExec | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  // KT-2212 — a human refused this command from an agent in the project: the
  // level no longer approves it there, and the card says why.
  const [blocked, setBlocked] = useState<QuickExecBinaryBlock | null>(null);
  // The binary a refusal would block, as the server names it (the command's
  // binary: a wrapper is never a command); none for a global or stale line.
  const [refusalBlocks, setRefusalBlocks] = useState<string | null>(null);
  // KT-2212 round 11 — why a stale line never runs (its stored command no
  // longer passes the save rules): no Activer/Refuser, only « edit the line ».
  const [staleWhy, setStaleWhy] = useState<string | null>(null);
  // A refused card folds, but one whose refusal blocks a command stays open on
  // the block and its « lift » until the human folds it.
  const [unfolded, setUnfolded] = useState<boolean | undefined>(undefined);

  useEffect(() => {
    let cancelled = false;
    Promise.all([quickExecsApi.list(), quickExecsApi.pendingApprovals()])
      .then(([execs, pending]) => {
        if (cancelled) return;
        const found = execs.find(item => item.id === card.quick_exec_id) ?? null;
        setExec(found);
        const waiting = found ? pending.find(item => item.id === found.id) : undefined;
        setBlocked(waiting?.blocked ?? null);
        setRefusalBlocks(waiting?.refusal_blocks ?? null);
        setStaleWhy(waiting?.stale ? waiting.message : null);
        if (!found) setPhase('missing');
        else if (!waiting) setPhase('activated');
        else if (waiting.stale) setPhase('stale');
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
      // KT-2332: a closed code dialog activates nothing and reports nothing.
      if (isStrongDeclined(cause)) return;
      setError(localizedRefusal(cause, t));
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
      await quickExecsApi.refuseActivation(exec.id, activationRequest(exec));
      setPhase('refused');
      // Read again, so the block the refusal set shows at once (round 8).
      setVersion(value => value + 1);
    } catch (cause) {
      setError(localizedRefusal(cause, t));
      setVersion(value => value + 1);
    } finally {
      setBusy(false);
    }
  };

  const waiting = phase === 'waiting' && exec !== null;
  const code = exec ? isAgentCode(exec) : false;
  const line = exec && <pre className="qe-command qe-activation-card__line">{commandLine(exec.command, exec.args)}</pre>;
  const blockNote = blocked && <QuickExecBlockNote block={blocked} onLifted={() => setVersion(value => value + 1)} />;
  return (
    <ThreadCard
      kind="activation"
      testId="qe-activation-card"
      detail={phase}
      icon={phase === 'activated' ? <CheckCircle2 /> : <AlertTriangle />}
      title={phase === 'stale' ? t('qeActivation.staleTitle', card.name)
        : code ? t('qeActivation.titleCode', card.name, card.program)
        : t('qeActivation.title', card.name, card.program)}
      state={phase === 'waiting' ? 'pending' : phase === 'activated' ? 'resolved' : phase === 'refused' ? 'refused' : undefined}
      summary={phase === 'activated' ? t('qeActivation.done', card.name)
        : phase === 'refused' ? t('qeActivation.refused', card.name)
        : undefined}
      footerNote={error && <p role="alert" className="qe-activation-card__error">{error}</p>}
      actions={waiting ? [{ label: t('qeActivation.refuse'), onClick: () => { void onRefuse(); }, disabled: busy }] : []}
      primary={waiting ? { label: t('qeActivation.activate'), onClick: () => { void onActivate(); }, busy } : undefined}
      expanded={unfolded ?? (phase === 'refused' && blocked ? true : undefined)}
      onExpandedChange={setUnfolded}
    >
      {phase === 'loading' && <Loader2 size={12} className="spin" aria-hidden="true" />}
      {phase === 'missing' && <p className="qe-activation-card__hint">{t('qeActivation.missing', card.name)}</p>}
      {phase === 'stale' ? (
        <div data-testid="qe-activation-stale">
          {line}
          {staleWhy && <p className="qe-activation-card__hint">{staleWhy}</p>}
          <p className="qe-activation-card__hint">{t('qeActivation.staleHint', card.name)}</p>
        </div>
      ) : line}
      {waiting && <ReadVariables variables={exec.variables} program={card.program} projectId={exec.project_id} />}
      {waiting && (
        <p className="qe-activation-card__hint">
          {code ? t('qeActivation.hintCode') : t('qeActivation.hint', card.program)}
        </p>
      )}
      {waiting && refusalBlocks && !blocked && (
        <p className="qe-activation-card__hint" data-testid="qe-refuse-blocks">
          {t('qeActivation.refuseBlocks', refusalBlocks)}
        </p>
      )}
      {(waiting || phase === 'refused') && blockNote}
    </ThreadCard>
  );
}

/** A Quick Exec waiting for a human, with the execution the notice shows: the
 * activation names exactly this one, never one read later. */
export interface PendingActivation {
  id: string;
  name: string;
  program: string;
  command: string;
  args: string[];
  /** The Quick Exec as it was read (KT-2212): its variables and their
   *  sources, its writer, and everything the activation is bound to. */
  exec: QuickExec;
  /** KT-1695 — the workflow steps that use it, when it is listed with them. */
  steps?: string[];
  /** KT-2212 — the block a human's refusal set on its command in its project:
   *  the level no longer approves it there. */
  blocked?: QuickExecBinaryBlock | null;
  /** KT-2212 round 11 — why the stored command no longer passes the save
   *  rules: the line never runs, can be neither activated nor refused, and
   *  only an edit of it helps. */
  stale?: string | null;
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

/** What one checkbox of « Activate all » confirms: one per distinct program
 * for lines that pass run values to it, one per line for code an agent wrote
 * (KT-2212: each piece of code is read and accepted on its own). */
type Confirmation = { key: string; label: string };

/** KT-1695 — « Activate all (N) »: one confirmation for every Quick Exec that
 * waits. Each command is shown (collapsed, except code an agent wrote, shown in
 * full), with its variables. Confirming activates each line through the same
 * human-only endpoint as the per-card button: the execution shown is the one
 * sent, and one that changed since is refused. */
export function ActivateAllQuickExecs({ items: listed, onActivated, onRefresh, disabled = false, heading }: ActivateAllProps) {
  const { t, tp } = useT();
  // KT-2212 round 11 — a stale line is never activated (the server refuses it,
  // and would refuse the whole batch with it): it is left out and counted.
  const items = useMemo(() => listed.filter(item => !item.stale), [listed]);
  const skipped = listed.length - items.length;
  const [open, setOpen] = useState(false);
  const [ticked, setTicked] = useState<Set<string>>(new Set());
  const [running, setRunning] = useState(false);
  const [errors, setErrors] = useState<string[]>([]);
  const confirmations = useMemo<Confirmation[]>(() => {
    const byProgram = [...new Set(items.filter(item => !isAgentCode(item.exec)).map(item => item.program))]
      .map(program => ({ key: `program:${program}`, label: t('exec.unmodelledApprove', program) }));
    const byLine = items
      .filter(item => isAgentCode(item.exec))
      .map(item => ({ key: `line:${item.id}`, label: t('qeActivateAll.codeCheck', item.name, item.program) }));
    return [...byLine, ...byProgram];
  }, [items, t]);
  if (items.length < 2 && errors.length === 0 && !heading) return null;

  // KT-2212 — the server takes MAX_BATCH_ACTIVATION lines at most: said before
  // the code is asked, never after.
  const tooMany = items.length > MAX_BATCH_ACTIVATION;
  const allTicked = confirmations.every(confirmation => ticked.has(confirmation.key));
  const toggle = (key: string) => setTicked(current => {
    const next = new Set(current);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    return next;
  });

  const confirm = async () => {
    if (!allTicked || running || disabled || tooMany) return;
    setRunning(true);
    setErrors([]);
    // KT-2212 — one request for every line shown, so one strong proof (one
    // authenticator code) covers the whole list. The server settles each line
    // against the execution read here, and activates all of them or none.
    try {
      await quickExecsApi.activateBatch(
        items.map(item => ({ id: item.id, execution: activationRequest(item.exec) })),
      );
    } catch (cause) {
      if (isStrongDeclined(cause)) {
        setRunning(false);
        return;
      }
      // KT-2212 — the line is named as the human saw it: the server gives its
      // id apart (`error_subject`), never its stored name, which an agent may
      // have changed since.
      const message = localizedRefusal(cause, t);
      const subject = cause instanceof ApiRequestError
        ? (cause.body as { error_subject?: string } | undefined)?.error_subject
        : undefined;
      const named = subject ? items.find(item => item.id === subject) : undefined;
      const reason = named ? t('qeActivateAll.refusedLine', named.name, message) : message;
      setErrors([subject && isLocalizedRefusal(cause) ? t('qeActivateAll.noneActivated', reason) : reason]);
      setRunning(false);
      onRefresh?.();
      return;
    }
    setErrors([]);
    setRunning(false);
    setOpen(false);
    setTicked(new Set());
    onActivated?.();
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
            {items.map(item => {
              const code = isAgentCode(item.exec);
              return (
                <li key={item.id} className="qe-activate-all__item" data-agent-code={code ? 'true' : undefined}>
                  <details open={code}>
                    <summary>
                      <strong>{item.name}</strong>
                      <span>
                        {' — '}
                        {code ? t('qeActivation.receivesCode', item.program) : t('qeActivation.receives', item.program)}
                      </span>
                      {item.steps && item.steps.length > 0 && (
                        <span>{' — '}{t('qeActivation.usedBy', item.steps.join(', '))}</span>
                      )}
                    </summary>
                    <pre className="qe-command">{commandLine(item.exec.command, item.exec.args)}</pre>
                    <ReadVariables variables={item.exec.variables} program={item.program} projectId={item.exec.project_id} />
                  </details>
                </li>
              );
            })}
          </ul>
          {confirmations.map(confirmation => (
            <label key={confirmation.key} className="qe-activate-all__check">
              <input
                type="checkbox"
                checked={ticked.has(confirmation.key)}
                disabled={running}
                onChange={() => toggle(confirmation.key)}
              />
              <span>{confirmation.label}</span>
            </label>
          ))}
          {skipped > 0 && (
            <p className="qe-activation-card__hint" data-testid="qe-activate-all-skipped">
              {tp('qeActivateAll.skippedStale', skipped, skipped)}
            </p>
          )}
          {tooMany && (
            <p role="alert" className="qe-pending-activation__error" data-testid="qe-activate-all-too-many">
              {t('qeActivateAll.overLimit', items.length, MAX_BATCH_ACTIVATION)}
            </p>
          )}
          <div className="qe-activation-card__actions">
            <button
              type="button"
              className="qe-activation-btn"
              data-kind="primary"
              disabled={!allTicked || running || disabled || tooMany}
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
      // The execution shown is the one sent: one that changed since is
      // refused by the server, and the notice is refreshed to show the new one.
      await quickExecsApi.activate(item.id, activationRequest(item.exec));
      onActivated?.();
    } catch (cause) {
      if (isStrongDeclined(cause)) return;
      setError(localizedRefusal(cause, t));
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
        {...(onActivated === undefined ? {} : { onActivated })}
        {...(onRefresh === undefined ? {} : { onRefresh })}
      />
      {items.map(item => {
        const code = isAgentCode(item.exec);
        if (item.stale) {
          return (
            <div key={item.id} className="qe-pending-activation__item" data-stale="true" data-testid="qe-pending-stale">
              <AlertTriangle size={12} aria-hidden="true" />
              <strong>{t('qeActivation.staleTitle', item.name)}</strong>
              <pre className="qe-command">{commandLine(item.exec.command, item.exec.args)}</pre>
              <p className="qe-activation-card__hint">{item.stale}</p>
              <p className="qe-activation-card__hint">{t('qeActivation.staleHint', item.name)}</p>
            </div>
          );
        }
        return (
          <div key={item.id} className="qe-pending-activation__item" data-agent-code={code ? 'true' : undefined}>
            <AlertTriangle size={12} aria-hidden="true" />
            <strong>{t('qeActivation.pending', item.name)}</strong>
            <span>
              {' — '}
              {code ? t('qeActivation.receivesCode', item.program) : t('qeActivation.receives', item.program)}
            </span>
            {item.steps && item.steps.length > 0 && (
              <span>{' — '}{t('qeActivation.usedBy', item.steps.join(', '))}</span>
            )}
            <pre className="qe-command">{commandLine(item.exec.command, item.exec.args)}</pre>
            <ReadVariables variables={item.exec.variables} program={item.program} projectId={item.exec.project_id} />
            {item.blocked && <QuickExecBlockNote block={item.blocked} {...(onRefresh === undefined ? {} : { onLifted: onRefresh })} />}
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
        );
      })}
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
