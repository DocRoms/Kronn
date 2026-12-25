import { useState, type FormEvent } from 'react';
import { ListRestart, Loader2 } from 'lucide-react';
import type { PromptVariable, RelaunchPlan } from '../../types/generated';
import { workflows as workflowsApi } from '../../lib/api';
import { stepTypeLabel } from '../../lib/automationLabels';
import { useT } from '../../lib/I18nContext';
import { promptVariableEffectiveValue } from '../../lib/promptVariableControl';
import { localizedRefusal } from '../../lib/userError';
import { mergeDeclaredAndDetected } from '../../lib/workflowVariables';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import { Button } from '../ui/Button';
import { Dialog } from '../ui/Dialog';
import { Notice } from '../ui/Notice';
import { PromptVariableInput } from './PromptVariableInput';
import './RelaunchRunButton.css';

interface Props {
  runId: string;
  /** Called with the new run once it exists. */
  onRelaunched: (runId: string) => void;
  className?: string;
}

/** The item a manual launch gave to a workflow that loops: declared by no one. */
const CURRENT_TASK: PromptVariable = {
  name: 'current_task', label: 'current_task', placeholder: '{"number": 42}', description: null, required: true,
  source: 'user_input', allow_manual_override: false,
};

interface Opened {
  plan: RelaunchPlan;
  /** What the reader may edit: the launch inputs, and a value they had replaced. */
  fields: PromptVariable[];
}

/** KT-2088 — « Start again from the beginning »: the dialog shows the values
 *  the run had, to edit, and names the steps that may repeat an external
 *  effect; launching from it is the human's confirmation. */
export function RelaunchRunButton({ runId, onRelaunched, className = 'wf-run-again-btn' }: Props) {
  const { t, tp, locale } = useT();
  const [opened, setOpened] = useState<Opened | null>(null);
  const [values, setValues] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const guarded = useAsyncGuard(async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (cause) {
      setError(localizedRefusal(cause, t, tp, locale));
    } finally {
      setBusy(false);
    }
  });

  const open = () => guarded(async () => {
    const plan = await workflowsApi.relaunchPlan(runId);
    const workflow = await workflowsApi.get(plan.workflow_id);
    const known = new Set([...Object.keys(plan.values), ...plan.hidden, ...plan.gone]);
    const fields = mergeDeclaredAndDetected(workflow)
      .filter(variable => !variable.name.startsWith(`${CURRENT_TASK.name}.`))
      .filter(variable => (variable.source ?? 'user_input') === 'user_input' || known.has(variable.name));
    if (known.has(CURRENT_TASK.name) && !fields.some(variable => variable.name === CURRENT_TASK.name)) {
      fields.push(CURRENT_TASK);
    }
    setValues(Object.fromEntries(fields.map(variable => [
      variable.name,
      plan.hidden.includes(variable.name) ? ''
        : plan.values[variable.name] ?? promptVariableEffectiveValue(variable),
    ])));
    setOpened({ plan, fields });
  });

  const launch = ({ plan, fields }: Opened) => guarded(async () => {
    const hidden = new Set(plan.hidden);
    const missing = fields.filter(variable => (variable.required ?? true)
      && (variable.source ?? 'user_input') === 'user_input'
      && !hidden.has(variable.name) && !(values[variable.name] ?? '').trim());
    if (missing.length > 0) {
      setError(tp('wf.launchModalRequired', missing.length, missing.map(v => v.label || v.name).join(', ')));
      return;
    }
    // A hidden value left empty is not sent: Kronn gives the run its own again.
    const variables = Object.fromEntries(fields
      .map(variable => [variable.name, values[variable.name] ?? ''] as const)
      .filter(([name, value]) => !hidden.has(name) || value !== ''));
    const made = await workflowsApi.relaunchRun(runId, {
      variables,
      effects_confirmed: plan.effects.length > 0,
    });
    setOpened(null);
    onRelaunched(made.run_id);
  });

  const hint = (name: string, plan: RelaunchPlan) => {
    if (plan.hidden.includes(name)) return t('wf.relaunch.hiddenValue');
    return plan.gone.includes(name) ? t('wf.relaunch.goneValue') : null;
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (opened) void launch(opened);
  };

  const formId = `relaunch-run-${runId}`;
  return (
    // The dialog is portalled, but its clicks still reach the run row.
    <span onClick={event => event.stopPropagation()}>
      <button
        type="button"
        className={className}
        data-testid="relaunch-run"
        disabled={busy}
        onClick={() => void open()}
        title={t('wf.relaunch.hint')}
      >
        {busy && !opened ? <Loader2 size={10} className="spin" /> : <ListRestart size={10} />}
        {t('wf.relaunch.action')}
      </button>
      {error && !opened && <Notice tone="danger" onDismiss={() => setError(null)}>{error}</Notice>}
      {opened && (
        <Dialog
          open
          title={t('wf.relaunch.title')}
          description={t('wf.relaunch.description')}
          onClose={() => { if (!busy) setOpened(null); }}
          data-testid="relaunch-run-dialog"
          footer={(
            <>
              <Button variant="neutral" onClick={() => setOpened(null)} disabled={busy}>{t('common.cancel')}</Button>
              <Button
                type="submit"
                form={formId}
                variant={opened.plan.effects.length > 0 ? 'danger' : 'primary'}
                disabled={busy}
              >
                {opened.plan.effects.length > 0 ? t('wf.relaunch.confirmEffects') : t('wf.relaunch.confirm')}
              </Button>
            </>
          )}
        >
          <form id={formId} onSubmit={submit}>
            {opened.plan.effects.length > 0 && (
              <Notice tone="warning" title={t('wf.relaunch.effectsTitle')} testId="relaunch-run-effects">
                {t('wf.relaunch.effects')}
                <ul className="relaunch-run-steps">
                  {opened.plan.effects.map(effect => (
                    <li key={effect.step_name}>
                      <strong>{effect.step_name}</strong>
                      {effect.step_type !== '?' && ` (${stepTypeLabel(t, effect.step_type)})`}
                    </li>
                  ))}
                </ul>
              </Notice>
            )}
            <div className="relaunch-run-fields">
              {opened.fields.map(variable => {
                const note = hint(variable.name, opened.plan);
                return (
                  <div key={variable.name} className="relaunch-run-field">
                    <span className="relaunch-run-label">
                      {variable.label || variable.name}
                      {(variable.required ?? true) && !opened.plan.hidden.includes(variable.name) && ' *'}
                    </span>
                    <PromptVariableInput
                      variable={variable}
                      value={values[variable.name] ?? ''}
                      onChange={next => setValues(current => ({ ...current, [variable.name]: next }))}
                      disabled={busy}
                    />
                    {note && <p className="relaunch-run-hint">{note}</p>}
                  </div>
                );
              })}
              {opened.fields.length === 0 && <p className="relaunch-run-hint">{t('wf.relaunch.noValue')}</p>}
              {opened.plan.trigger_fields.length > 0 && (
                <p className="relaunch-run-hint">{t('wf.relaunch.triggerFields', opened.plan.trigger_fields.join(', '))}</p>
              )}
            </div>
            {error && <Notice tone="danger">{error}</Notice>}
          </form>
        </Dialog>
      )}
    </span>
  );
}
