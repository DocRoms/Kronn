import { useEffect, useState } from 'react';
import { Plus, Save, ShieldCheck, Trash2, X } from 'lucide-react';
import { useDirtyForm } from '../../hooks/useDirtyForm';
import { useT } from '../../lib/I18nContext';
import { invalidQuickName, MAX_NAME } from './quickName';
import { SaveError } from '../SaveError';
import { trust as trustApi } from '../../lib/api';
import { UnmodelledApproval } from './UnmodelledApproval';
import { ApiRequestError } from '../../lib/apiRequestError';
import { QE_CHANGED_MEANWHILE_CODE, sameQuickExecVersion } from '../../lib/quickExecActivation';
import { QUICK_EXEC_FORMATS, quickExecFormatLabel } from '../../lib/automationLabels';
import type {
  CollectQuickExecOutputFormat,
  CreateQuickExecRequest,
  Project,
  PromptVariable,
  QuickExec,
} from '../../types/generated';
import { isStrongDeclined } from '../../lib/strongConfirm';

interface QuickExecFormProps {
  editExec?: QuickExec;
  projects: Project[];
  onSave: (request: CreateQuickExecRequest) => Promise<void> | void;
  onCancel: () => void;
  /** KT-2212 — the server refused the save because the line changed since
   *  this form read it: reload it, and the form shows the line as it is now. */
  onStale?: () => void;
}

/** What a Quick Exec runs, as one comparable key: the program, its argv, its
 *  variables, project, timeout and output (the server's execution digest). */
function runKey(run: {
  command: string;
  args: string[];
  variables: PromptVariable[];
  project_id: string | null;
  timeout_secs: number;
  output_format: CollectQuickExecOutputFormat;
}): string {
  return JSON.stringify([
    run.command.trim(), run.args, run.variables, run.project_id ?? null, run.timeout_secs, run.output_format,
  ]);
}

const savedRunKey = (exec: QuickExec | undefined) => exec ? runKey(exec) : null;

const blankVariable = (): PromptVariable => ({
  name: '',
  label: '',
  placeholder: '',
  description: null,
  required: true,
  pattern: null,
  source: 'user_input',
  source_ref: null,
  allow_manual_override: false,
});

export function QuickExecForm({ editExec, projects, onSave, onCancel, onStale }: QuickExecFormProps) {
  const { t } = useT();
  const [name, setName] = useState(editExec?.name ?? '');
  const [icon, setIcon] = useState(editExec?.icon ?? '⌘');
  const [description, setDescription] = useState(editExec?.description ?? '');
  const [projectId, setProjectId] = useState(editExec?.project_id ?? '');
  const [command, setCommand] = useState(editExec?.command ?? '');
  const [args, setArgs] = useState(editExec?.args.join('\n') ?? '');
  // KT-2212 — a line a trust level approved is not one the human approved: the
  // box starts unticked, and ticking it is the human's own activation, which
  // the server asks the strong proof for. While the form runs exactly what
  // the level approved, the save keeps the level's mark (see `levelKept`).
  const levelApproved = editExec?.approved_by_trust === true;
  const agentWritten = editExec?.agent_written === true;
  const [unmodelledApproved, setUnmodelledApprovedRaw] = useState(
    editExec?.unmodelled_args_approved === true && !levelApproved,
  );
  // KT-2212 (round 5) — the run an agent's code was activated for: the saved
  // one, or the one shown when the human ticked the box. The tick covers that
  // run only, judged on the values the save would send (an argument the form
  // cannot keep, a trimmed variable…), never on which field was typed in.
  const [tickedFor, setTickedFor] = useState<string | null>(savedRunKey(editExec));
  const [timeout, setTimeoutValue] = useState(editExec?.timeout_secs ?? 60);
  const [outputFormat, setOutputFormat] = useState<CollectQuickExecOutputFormat>(
    editExec?.output_format ?? 'json',
  );
  const [variables, setVariables] = useState<PromptVariable[]>(editExec?.variables ?? []);
  const [saving, setSaving] = useState(false);
  // The save error is shown in place: a refusal carries the fix (KT-1017).
  const [failure, setFailure] = useState<{ cause: unknown } | null>(null);
  const invalidName = invalidQuickName(name);
  // KT-2212 — the version of the line this form shows. A newer one (reloaded
  // after a « changed meanwhile » refusal, or a level's withdrawal that changed
  // its approvals) replaces every field, so the human reads, and saves, the
  // line as it is now; the refusal stays shown.
  const [loaded, setLoaded] = useState(editExec);
  const [reloaded, setReloaded] = useState(false);
  if (editExec && loaded && editExec.id === loaded.id && !sameQuickExecVersion(editExec, loaded)) {
    setLoaded(editExec);
    setName(editExec.name);
    setIcon(editExec.icon);
    setDescription(editExec.description ?? '');
    setProjectId(editExec.project_id ?? '');
    setCommand(editExec.command);
    setArgs(editExec.args.join('\n'));
    setUnmodelledApprovedRaw(editExec.unmodelled_args_approved === true && editExec.approved_by_trust !== true);
    setTickedFor(savedRunKey(editExec));
    setTimeoutValue(editExec.timeout_secs);
    setOutputFormat(editExec.output_format);
    setVariables(editExec.variables);
    setReloaded(true);
  }
  // Whether the vault sandbox is active now: without it, a level's approval
  // does not run the line, which waits for a human (KT-2212). Read only for a
  // line a level approved; unknown (null) keeps the level's note.
  const [sandboxActive, setSandboxActive] = useState<boolean | null>(null);
  useEffect(() => {
    if (!levelApproved) return;
    let live = true;
    Promise.resolve()
      .then(() => trustApi.overview())
      .then(overview => { if (live) setSandboxActive(overview?.sandbox.protected ?? null); })
      .catch(() => { if (live) setSandboxActive(null); });
    return () => { live = false; };
  }, [levelApproved]);

  const argList = args.split('\n').filter(argument => argument.length > 0);
  const savedVariables = variables
    .filter(variable => variable.name.trim())
    .map(variable => ({
      ...variable,
      name: variable.name.trim(),
      label: variable.label.trim() || variable.name.trim(),
    }));
  const savedTimeout = Math.max(1, Math.min(1800, timeout));
  // What the save would run, as the server will store it.
  const shownRun = runKey({
    command,
    args: argList,
    variables: savedVariables,
    project_id: projectId || null,
    timeout_secs: savedTimeout,
    output_format: outputFormat,
  });
  // The execution the level approved, unchanged (the server's `same_execution`):
  // saving it keeps the level's approval, never turns it into the human's.
  // With no vault sandbox active the level's mark runs nothing: the box is
  // shown instead, and ticking it is the human's activation (with the proof).
  const levelKept = !!editExec && levelApproved && shownRun === savedRunKey(editExec)
    && sandboxActive !== false;
  // An agent's code stays activated only for the run the tick was given for.
  const ticked = unmodelledApproved && (!agentWritten || shownRun === tickedFor);
  const setUnmodelledApproved = (value: boolean) => {
    setUnmodelledApprovedRaw(value);
    setTickedFor(shownRun);
  };

  const save = async (): Promise<boolean> => {
    if (invalidName || !command.trim() || saving) return false;
    setSaving(true);
    setFailure(null);
    try {
      await onSave({
        name: name.trim(),
        icon: icon.trim() || '⌘',
        description: description.trim(),
        project_id: projectId || null,
        command: command.trim(),
        args: argList,
        // Only the box the human saw and ticked: a line the level approved
        // shows none, and the server keeps the level's mark on it whatever
        // this says (KT-2212) — the form never echoes an approval it did not ask.
        ...(!levelKept && ticked ? { unmodelled_args_approved: true } : {}),
        timeout_secs: savedTimeout,
        output_format: outputFormat,
        variables: savedVariables,
        // What this form read: the server refuses the save if the line changed
        // since (an agent's edit, an activation, a level's withdrawal).
        ...(editExec ? {
          read: {
            updated_at: editExec.updated_at,
            ...(editExec.unmodelled_args_approved == null ? {} : { unmodelled_args_approved: editExec.unmodelled_args_approved }),
            ...(editExec.approved_by_trust == null ? {} : { approved_by_trust: editExec.approved_by_trust }),
            ...(editExec.agent_written == null ? {} : { agent_written: editExec.agent_written }),
          },
        } : {}),
      });
      return true;
    } catch (error) {
      if (isStrongDeclined(error)) return false;
      setFailure({ cause: error });
      // The server's code for a save computed from a stale read: reload.
      if (error instanceof ApiRequestError && error.code === QE_CHANGED_MEANWHILE_CODE) onStale?.();
      return false;
    } finally {
      setSaving(false);
    }
  };

  const form = useDirtyForm({
    current: { name, icon, description, projectId, command, args, unmodelledApproved, timeout, outputFormat, variables },
    save: invalidName || !command.trim() || saving ? undefined : save,
    resetKey: loaded?.updated_at,
  });
  const cancel = () => form.guard(onCancel);

  return (
    <section {...form.track} className="qp-form qe-form" aria-label={t('qe.formTitle')}>
      {form.dialog}
      <div className="qp-form-header">
        <div>
          <h2>{editExec ? t('qe.editTitle') : t('qe.newTitle')}</h2>
          <p>{t('qe.formHint')}</p>
        </div>
        <button className="wf-icon-btn" onClick={cancel} aria-label={t('common.close')}>
          <X size={15} />
        </button>
      </div>

      <div className="qe-security-note">
        <ShieldCheck size={16} />
        <span>{t('qe.securityHint')}</span>
      </div>

      <div className="qe-form-grid">
        <label>
          <span>{t('qe.icon')}</span>
          <input className="wf-input" value={icon} onChange={event => setIcon(event.target.value)} maxLength={8} />
        </label>
        <label className="qe-form-wide">
          <span>{t('qe.name')} *</span>
          <input className="wf-input" value={name} aria-invalid={!!name && invalidName} onChange={event => setName(event.target.value)} autoFocus />
        </label>
        <label className="qe-form-wide">
          <span>{t('qe.description')}</span>
          <input className="wf-input" value={description} onChange={event => setDescription(event.target.value)} />
        </label>
        <label>
          <span>{t('qe.command')} *</span>
          <input
            className="wf-input font-mono"
            value={command}
            onChange={event => setCommand(event.target.value.replace(/[^A-Za-z0-9._-]/g, ''))}
            placeholder={t('qe.commandPlaceholder')}
          />
        </label>
        <label>
          <span>{t('qe.project')}</span>
          <select className="wf-select" value={projectId} onChange={event => setProjectId(event.target.value)}>
            <option value="">{t('qe.noProject')}</option>
            {projects.map(project => <option key={project.id} value={project.id}>{project.name}</option>)}
          </select>
        </label>
        <label className="qe-form-wide">
          <span>{t('qe.args')}</span>
          <textarea
            className="wf-textarea qe-args"
            value={args}
            onChange={event => setArgs(event.target.value)}
            placeholder={t('qe.argsPlaceholder')}
          />
          <small>{t('qe.argsHint')}</small>
          {levelKept ? (
            <p className="wf-unmodelled-block" data-approved="level" data-testid="qe-level-approved">
              <ShieldCheck size={13} aria-hidden="true" />{' '}
              {t('qe.levelApproved')}
            </p>
          ) : (
            <>
              {levelApproved && sandboxActive === false && (
                <p className="wf-unmodelled-block" data-approved="level-no-sandbox" data-testid="qe-level-no-sandbox">
                  <ShieldCheck size={13} aria-hidden="true" />{' '}
                  {t('qe.levelApprovedNoSandbox')}
                </p>
              )}
              <UnmodelledApproval
                command={command}
                args={argList}
                // A human's edit never makes an agent's line the human's: it
                // stays the agent's code, activated only by this box (KT-2212).
                agentWritten={agentWritten}
                quickExec
                approved={ticked}
                onChange={setUnmodelledApproved}
              />
            </>
          )}
        </label>
        <label>
          <span>{t('qe.outputFormat')}</span>
          <select
            className="wf-select"
            value={outputFormat}
            onChange={event => setOutputFormat(event.target.value as CollectQuickExecOutputFormat)}
          >
            {QUICK_EXEC_FORMATS.map(format => <option key={format} value={format}>{quickExecFormatLabel(t, format)}</option>)}
          </select>
        </label>
        <label>
          <span>{t('qe.timeout')}</span>
          <input
            className="wf-input"
            type="number"
            min={1}
            max={1800}
            value={timeout}
            onChange={event => setTimeoutValue(Number(event.target.value) || 1)}
          />
        </label>
      </div>

      <div className="qe-variables">
        <div className="flex-between">
          <div>
            <h3>{t('qe.variables')}</h3>
            <p>{t('qe.variablesHint')}</p>
          </div>
          <button className="wf-small-btn" type="button" onClick={() => setVariables(current => [...current, blankVariable()])}>
            <Plus size={12} /> {t('qe.addVariable')}
          </button>
        </div>
        {variables.map((variable, index) => (
          <div className="qe-variable-row" key={index}>
            <input
              className="wf-input font-mono"
              aria-label={t('qe.variableName')}
              value={variable.name}
              onChange={event => setVariables(current => current.map((item, itemIndex) => itemIndex === index
                ? { ...item, name: event.target.value.replace(/[^A-Za-z0-9_.-]/g, '') }
                : item))}
              placeholder={t('qe.varNamePlaceholder')}
            />
            <input
              className="wf-input"
              aria-label={t('qe.variableLabel')}
              value={variable.label}
              onChange={event => setVariables(current => current.map((item, itemIndex) => itemIndex === index
                ? { ...item, label: event.target.value }
                : item))}
              placeholder={t('qe.variableLabel')}
            />
            <label className="qe-variable-required">
              <input
                type="checkbox"
                checked={variable.required}
                onChange={event => setVariables(current => current.map((item, itemIndex) => itemIndex === index
                  ? { ...item, required: event.target.checked }
                  : item))}
              />
              {t('qe.required')}
            </label>
            <button
              className="wf-icon-btn"
              type="button"
              aria-label={t('common.delete')}
              onClick={() => setVariables(current => current.filter((_, itemIndex) => itemIndex !== index))}
            >
              <Trash2 size={13} />
            </button>
          </div>
        ))}
      </div>

      <SaveError {...(name && invalidName ? { message: t('refusal.quickNameInvalid', MAX_NAME) } : {})} failure={failure}>
        {reloaded && <p data-testid="qe-reloaded">{t('qe.reloaded')}</p>}
      </SaveError>

      <div className="qp-form-actions">
        <button className="wf-create-btn" type="button" disabled={invalidName || !command.trim() || saving} onClick={() => void form.save()}>
          <Save size={13} /> {saving ? t('qe.saving') : t('qe.save')}
        </button>
        <button className="wf-create-btn wf-create-btn-secondary" type="button" onClick={cancel}>{t('common.cancel')}</button>
      </div>
    </section>
  );
}
