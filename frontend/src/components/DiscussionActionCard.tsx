import { refusalWithFallback } from '../lib/userError';
import { Fragment, useEffect, useMemo, useRef, useState } from 'react';
import { newTabClickProps } from '../lib/newTabNavigation';
import { discussionPath, workflowPath } from '../lib/routes';
import { openInApp } from '../lib/live-page-navigation';
import { AlertTriangle, CheckCircle2, ExternalLink, FolderGit2, History, Loader2, Play, RotateCcw, X } from 'lucide-react';
import { ThreadCard } from './ui/ThreadCard';
import { discussionActions as discussionActionsApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { agentsRefusalText, configRefusalText } from '../lib/agentLaunch';
import { WorkflowScopeSummary } from './WorkflowScope';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import type { DiscussionAction, DiscussionActionValue, LivePageAction, PromptVariable, StepAgentOverride } from '../types/generated';
import { PromptVariableInput } from './workflows/PromptVariableInput';
import { RunStatusCard } from './RunStatusCard';
import { FailedRunResume } from './workflows/FailedRunResume';
import { RelaunchRunButton } from './workflows/RelaunchRunButton';
import { RunOutcomePanel } from './RunOutcomePanel';
import { PendingActivationNotice } from './QuickExecActivation';
import { usePendingActivations } from '../hooks/usePendingActivations';
import { WorkflowStepAgents, type StepAgentChoices } from './WorkflowStepAgents';
import { DisabledWorkflowsReview } from './workflows/DisabledWorkflowsReview';
import { actionDiagnosticCode, actionStateLabel, isLaunchOutcomeUnknown } from '../lib/actionDiagnostic';
import './DiscussionActionCard.css';

interface Props {
  action: DiscussionAction;
  onChanged: (action: DiscussionAction) => void;
  onOpenDiscussion: (discussionId: string) => void;
}

type KronnAction = DiscussionAction | LivePageAction;

export interface KronnActionOperations<T extends KronnAction> {
  get: (actionId: string) => Promise<T>;
  cancel: (actionId: string) => Promise<T>;
  launch: (actionId: string, request: {
    variables: Record<string, string>;
    bindings?: Record<string, string>;
    /** Only present when the reader changed a step's agent (KT-1025). */
    step_agents?: Record<string, StepAgentOverride>;
  }) => Promise<T>;
  /** Back to the offer once a run is over, to launch the same row again. Only
   * a Page provides it: a discussion fence is one intention, launched once. */
  relaunch?: (action: T) => Promise<T>;
}

interface KronnActionCardProps<T extends KronnAction> {
  action: T;
  operations: KronnActionOperations<T>;
  onChanged: (action: T) => void;
  onOpenDiscussion: (discussionId: string) => void;
  bindings?: Record<string, string>;
  /** Display text a Page gives its bindings; the raw selector stays visible in tooltips. */
  bindingLabels?: Record<string, string>;
  /** Starting values for editable fields, drawn from where the card was opened. */
  prefill?: Record<string, string>;
  initiallyExpanded?: boolean;
  testIdPrefix?: string;
  /** An earlier launch of this card could not be read back (KT-1516). */
  outcomeUnknown?: boolean;
}

const ACTIVE_STATES = new Set<DiscussionAction['state']>(['launching', 'running']);
const TERMINAL_STATES = new Set<DiscussionAction['state']>([
  'succeeded', 'failed', 'cancelled', 'preflight_failed',
]);

/** A `project_env`/`kronn_context` value is only ever editable when its own
 * declaration opted into an audited manual override; it then stays optional
 * — Kronn still resolves it when the launcher leaves the field blank. */
function isEditableValue(value: DiscussionActionValue): boolean {
  // KT-2307: what the button does not ask for is told, never typed.
  return !value.unlisted && (value.provenance === 'user_input' || value.provenance === 'agent_suggestion'
    || value.allow_manual_override);
}

/** Only a true human input can ever be *required*; an optional override on a
 * Kronn-resolved value must never block launch when left blank. */
function isEffectivelyRequired(value: DiscussionActionValue): boolean {
  return (value.provenance === 'user_input' || value.provenance === 'agent_suggestion') && value.required;
}

// Already phrased as an example by its author: "e.g. …", "ex. : …", "p. ej. …".
const EXAMPLE_PREFIX = /^\s*(e\.\s?g\.|eg\b|ex\.|ex\s*:|p\.\s?ej\.|par ex|例如)/i;
// "Type the source sentence…" is an instruction, not a sample value.
const INSTRUCTION_SUFFIX = /(…|\.\.\.)\s*$/;

/** A greyed placeholder reads as the field's value, while an empty field sends
 * nothing: say it is only an example. */
function examplePlaceholder(
  placeholder: string,
  t: (key: string, ...args: (string | number)[]) => string,
): string {
  const text = placeholder.trim();
  if (!text) return '';
  if (EXAMPLE_PREFIX.test(text) || INSTRUCTION_SUFFIX.test(text)) return text;
  return t('disc.action.placeholderExample', text);
}

function promptVariable(
  value: DiscussionActionValue,
  t: (key: string, ...args: (string | number)[]) => string,
): PromptVariable {
  const isEnvironmentOverride = value.provenance === 'project_env' || value.provenance === 'kronn_context';
  return {
    name: value.name,
    label: value.label,
    placeholder: examplePlaceholder(value.placeholder, t),
    description: value.description,
    required: isEnvironmentOverride ? false : value.required,
    source: 'user_input',
    allow_manual_override: value.allow_manual_override,
    ...(value.control === undefined ? {} : { control: value.control }),
  };
}

function initialValues(action: KronnAction, prefill?: Record<string, string>): Record<string, string> {
  return Object.fromEntries(action.values
    .filter(isEditableValue)
    .map(value => [value.name, prefill?.[value.name] ?? value.value ?? value.suggested_value ?? '']));
}

/** A binding as the reader knows it: the Page's label when it gives one. */
function bindingText(selector: string, label?: string): string {
  return label ? `${label} (${selector})` : selector;
}

/** The row a Page card is about, as the reader knows it: the selectors the
 * click carried (or the Page's labels for them, in the action's value order),
 * or those recorded on the launch when it was reopened. */
function boundRow(
  action: KronnAction,
  bindings?: Record<string, string>,
  labels?: Record<string, string>,
): { parts: string[]; raw: string } | null {
  const entries = Object.entries(bindings ?? {});
  if (entries.length > 0) {
    const order = action.values.map(value => value.name);
    const rank = (name: string) => {
      const index = order.indexOf(name);
      return index < 0 ? order.length : index;
    };
    entries.sort(([left], [right]) => rank(left) - rank(right));
    return {
      parts: entries.map(([name, selector]) => labels?.[name] || selector),
      raw: entries.map(([, selector]) => selector).join(' · '),
    };
  }
  const key = 'binding_key' in action ? action.binding_key : null;
  if (!key) return null;
  const raw = key.split('\u001f').map(pair => pair.slice(pair.indexOf('=') + 1)).join(' · ');
  return { parts: [raw], raw };
}

function provenanceLabel(
  value: DiscussionActionValue,
  t: (key: string, ...args: (string | number)[]) => string,
  binding?: string,
) {
  if (value.provenance === 'agent_suggestion') {
    return t('disc.action.suggestedBy', value.suggested_by ?? t('disc.action.agent'));
  }
  const reference = value.source_ref ?? value.name;
  const overridable = value.allow_manual_override && !value.unlisted;
  if (value.provenance === 'project_env') {
    return overridable
      ? t('disc.action.projectEnvOverridable', reference)
      : t('disc.action.projectEnv', reference);
  }
  if (value.provenance === 'kronn_context') {
    return overridable
      ? t('disc.action.kronnContextOverridable', reference)
      : t('disc.action.kronnContext', reference);
  }
  if (value.provenance === 'dynamic_binding') {
    return t('disc.action.dynamicBinding', binding ? `${reference} → ${binding}` : reference);
  }
  if (value.unlisted) {
    if (!value.value) return t('disc.action.unlistedEmpty');
    const option = value.control?.type === 'select'
      ? value.control.options.find(candidate => candidate.value === value.value)
      : undefined;
    return t('disc.action.unlistedDefault', option?.label || value.value);
  }
  return null;
}

/** Shared native renderer for discussion- and Live-Page-authored actions. The
 * origin supplies only its durable API adapter; state, preflight form and run
 * rendering deliberately stay in this one component. */
export function KronnActionCard<T extends KronnAction>({
  action,
  operations,
  onChanged,
  onOpenDiscussion,
  bindings,
  bindingLabels,
  prefill,
  initiallyExpanded = false,
  testIdPrefix = 'discussion-action',
  outcomeUnknown = false,
}: KronnActionCardProps<T>) {
  const { t, tp } = useT();
  const current = action;
  const [values, setValues] = useState<Record<string, string>>(() => initialValues(action, prefill));
  // Fields the reader has typed in: a prefill that arrives late never overwrites them.
  const touchedRef = useRef(new Set<string>());
  useEffect(() => {
    if (!prefill) return;
    setValues(currentValues => {
      const next = { ...currentValues };
      for (const [name, value] of Object.entries(prefill)) {
        if (name in next && !touchedRef.current.has(name)) next[name] = value;
      }
      return next;
    });
  }, [prefill]);
  const [stepAgents, setStepAgents] = useState<StepAgentChoices>({});
  const [expanded, setExpanded] = useState(initiallyExpanded);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [launchUnknown, setLaunchUnknown] = useState(false);
  // KT-1490 — a target that waits for a human's activation says so, with the
  // button, instead of failing when launched.
  const pendingActivation = usePendingActivations(current.kind, current.target_id, current.target_name);

  useEffect(() => {
    if (!ACTIVE_STATES.has(current.state)) return;
    let cancelled = false;
    const poll = window.setInterval(() => {
      void operations.get(current.id)
        .then(next => {
          if (cancelled) return;
          onChanged(next);
        })
        .catch(() => { /* RunStatusCard and the next poll keep recovery bounded. */ });
    }, 1_500);
    return () => {
      cancelled = true;
      window.clearInterval(poll);
    };
  }, [current.id, current.state, onChanged, operations]);

  const missingRequired = useMemo(() => current.values.some(value =>
    isEffectivelyRequired(value)
      && !(values[value.name] ?? '').trim(),
  ), [current.values, values]);

  const update = (next: T) => {
    onChanged(next);
  };

  // Two synchronous clicks must not launch twice: the guard is a ref, not `busy`.
  const runOnce = useAsyncGuard(async (operation: () => Promise<T>) => {
    setBusy(true);
    setError(null);
    setLaunchUnknown(false);
    try {
      const next = await operation();
      // KT-2324 — back on an offer (a retry after a failure): what the reader
      // typed is kept, the other fields restart from their suggestions.
      if (next.state === 'proposed') {
        setValues(typed => {
          const fresh = initialValues(next, prefill);
          for (const name of Object.keys(fresh)) {
            if (touchedRef.current.has(name) && name in typed) fresh[name] = typed[name];
          }
          return fresh;
        });
      }
      update(next);
    } catch (cause) {
      setLaunchUnknown(isLaunchOutcomeUnknown(cause));
      setError(isLaunchOutcomeUnknown(cause) ? t('disc.action.outcomeUnknown', current.target_name)
        : refusalWithFallback(cause, t));
    } finally {
      setBusy(false);
    }
  });

  const editableValues = current.values.filter(isEditableValue);
  const resolvedValues = current.values.filter(value => !isEditableValue(value));
  const terminal = TERMINAL_STATES.has(current.state);
  const kindLabel = t(`disc.action.kind.${current.kind}`);
  const resultDiscussionId = current.result_discussion_id;
  const stalePageSource = 'stale_source' in current && current.stale_source;
  const row = boundRow(current, bindings, bindingLabels);
  const rowText = row?.parts.join(' · ');
  const boundText = (name: string) => {
    const selector = bindings?.[name];
    return selector === undefined ? undefined : bindingText(selector, bindingLabels?.[name]);
  };
  const relaunch = operations.relaunch;
  // Once launched, what the run produced is told here — including the
  // discussion a workflow step opened, which the run itself does not carry.
  const showOutcome = current.state !== 'proposed'
    && Boolean(current.shared_run_id || resultDiscussionId);

  const launch = () => {
    // The run that follows is what the reader came for: the card stays open on it.
    setExpanded(true);
    void runOnce(() => operations.launch(current.id, {
      variables: values,
      ...(bindings === undefined ? {} : { bindings }),
      // Without a change the request stays exactly what it was before KT-1025.
      ...(Object.keys(stepAgents).length > 0 ? { step_agents: stepAgents } : {}),
    }));
  };
  const proposed = current.state === 'proposed';
  // A folded card mounts nothing that polls: the run is followed once opened.
  const open = proposed || expanded;
  const failed = current.state === 'failed' || current.state === 'preflight_failed';
  const diagnosticCode = actionDiagnosticCode(current.diagnostic);
  // KT-1516 — its run may exist: checking the runs comes first, launching stays possible.
  const runsPath = proposed && current.kind === 'workflow' && (outcomeUnknown || launchUnknown)
    ? workflowPath(current.target_id) : null;
  const launchButton = {
    label: t('disc.action.launch'),
    icon: <Play />,
    onClick: launch,
    disabled: missingRequired || stalePageSource,
    busy,
    testId: 'action-card-launch',
  };

  return (
    <ThreadCard
      kind="action"
      className="discussion-action-card"
      testId={`${testIdPrefix}-${current.id}`}
      detail={current.state}
      icon={<Play />}
      title={`${kindLabel} · ${current.target_name}`}
      state={proposed ? 'pending' : current.state === 'cancelled' ? 'refused' : 'resolved'}
      stateLabel={actionStateLabel(t, current)}
      stateIcon={ACTIVE_STATES.has(current.state) ? <Loader2 className="spin" />
        : current.state === 'succeeded' ? <CheckCircle2 />
        : failed ? <AlertTriangle />
        : current.state === 'cancelled' ? <X />
        : undefined}
      meta={(current.project_name || row) && (
        <>
          {/* KT-582 — a card may target another project's Quick Prompt now.
              Saying which one is the condition for having lifted the guard
              that used to refuse it outright. */}
          {current.project_name && (
            <span className="discussion-action-card__project" data-testid="action-card-project">
              <FolderGit2 size={10} aria-hidden />
              {current.project_name}
            </span>
          )}
          {row && (
            <span
              className="discussion-action-card__row"
              data-testid="action-card-row"
              title={t('disc.action.row', rowText === row.raw ? row.raw : `${rowText} (${row.raw})`)}
            >
              {/* Each part wraps as a unit in a narrow card. */}
              {row.parts.map((part, index) => (
                <Fragment key={index}>
                  {index > 0 && ' · '}
                  <span className="discussion-action-card__row-part">{part}</span>
                </Fragment>
              ))}
            </span>
          )}
        </>
      )}
      expanded={expanded}
      onExpandedChange={setExpanded}
      actions={[
        ...(proposed ? [{
          label: t('common.cancel'),
          onClick: () => void runOnce(() => operations.cancel(current.id)),
          disabled: busy,
          testId: 'action-card-cancel',
        }] : []),
        ...(runsPath ? [launchButton] : []),
        ...(terminal && resultDiscussionId && !showOutcome ? [{
          label: t('disc.action.openDiscussion'),
          icon: <ExternalLink />,
          onClick: () => onOpenDiscussion(resultDiscussionId),
          buttonProps: newTabClickProps(discussionPath(resultDiscussionId)),
        }] : []),
      ]}
      primary={runsPath ? {
        label: t('disc.action.viewRuns'),
        icon: <History />,
        onClick: () => openInApp(runsPath),
        buttonProps: newTabClickProps(runsPath),
        testId: 'action-card-view-runs',
      } : proposed ? launchButton
      // KT-2324 — only a failure is retried: after a success it would add a duplicate.
      : failed && relaunch ? {
        label: t('disc.action.relaunch'),
        icon: <RotateCcw />,
        onClick: () => void runOnce(() => relaunch(current)),
        disabled: busy,
        testId: 'action-card-relaunch',
      } : undefined}
    >
      {!ACTIVE_STATES.has(current.state) && (
        <PendingActivationNotice
          items={pendingActivation.items}
          steps={pendingActivation.steps}
          onActivated={pendingActivation.reload}
          onRefresh={pendingActivation.reload}
        />
      )}

      {proposed && current.values.length > 0 && (
        <div className="discussion-action-card__fields">
          {editableValues.map(value => {
            const provenance = provenanceLabel(value, t, boundText(value.name));
            return (
              <div key={value.name} className="discussion-action-card__field">
                <span className="discussion-action-card__label">
                  {value.label || value.name}{isEffectivelyRequired(value) ? ' *' : ''}
                </span>
                <PromptVariableInput
                  variable={promptVariable(value, t)}
                  value={values[value.name] ?? ''}
                  onChange={next => {
                    touchedRef.current.add(value.name);
                    setValues(currentValues => ({ ...currentValues, [value.name]: next }));
                  }}
                  disabled={busy}
                />
                {(value.description || provenance) && (
                  <small>{value.description}{value.description && provenance ? ' · ' : ''}{provenance}</small>
                )}
                {value.provenance === 'agent_suggestion' && value.suggested_value !== undefined
                  && values[value.name] !== value.suggested_value && (
                  <button
                    type="button"
                    className="discussion-action-card__reset"
                    onClick={() => setValues(currentValues => ({
                      ...currentValues,
                      [value.name]: value.suggested_value ?? '',
                    }))}
                  >
                    <RotateCcw size={11} aria-hidden /> {t('disc.action.restoreSuggestion')}
                  </button>
                )}
              </div>
            );
          })}
          {/* Values Kronn resolves itself are not fields: listed once, folded,
              so the reader sees what will be used without hunting through them. */}
          {resolvedValues.length > 0 && (
            <details className="discussion-action-card__details" data-testid="action-card-resolved">
              <summary>
                {tp('disc.action.resolvedValues', resolvedValues.length)}
              </summary>
              <ul className="discussion-action-card__resolved-list">
                {resolvedValues.map(value => {
                  const provenance = provenanceLabel(value, t, boundText(value.name));
                  return (
                    <li key={value.name}>
                      <strong>{value.label || value.name}</strong>
                      {value.description && <span>{value.description}</span>}
                      {provenance && <small>{provenance}</small>}
                    </li>
                  );
                })}
              </ul>
            </details>
          )}
        </div>
      )}

      {proposed && current.kind === 'workflow' && (
        <WorkflowScopeSummary workflowId={current.target_id} t={t} />
      )}
      {proposed && current.kind === 'workflow' && (
        <WorkflowStepAgents
          workflowId={current.target_id}
          value={stepAgents}
          onChange={setStepAgents}
          disabled={busy}
        />
      )}

      {open && current.state === 'launching' && !current.shared_run_id && (
        <p className="discussion-action-card__starting" role="status" data-testid="action-card-starting">
          <Loader2 size={13} className="spin" aria-hidden /> {t('disc.action.starting')}
        </p>
      )}
      {/* Never compact: while a run is going is exactly when its steps, the
          step in progress and the elapsed time are what the reader came for. */}
      {open && current.shared_run_id && (
        <RunStatusCard runId={current.shared_run_id} />
      )}
      {/* KT-2088 — a failed workflow run resumes from its failed step while it can. */}
      {open && current.kind === 'workflow' && failed && current.shared_run_id && (
        <FailedRunResume
          workflowId={current.target_id}
          runId={current.shared_run_id}
          onResumed={() => void operations.get(current.id).then(onChanged)}
        />
      )}
      {/* KT-2088 — a run that did not succeed starts again, and this card follows
          the new run. A Page offers its own launch again instead. */}
      {open && current.kind === 'workflow' && !relaunch && current.shared_run_id
        && (failed || current.state === 'cancelled') && (
        <div className="discussion-action-card__resume">
          <RelaunchRunButton
            runId={current.shared_run_id}
            className="discussion-action-card__resume-btn"
            onRelaunched={() => void operations.get(current.id).then(onChanged)}
          />
        </div>
      )}
      {open && showOutcome && (
        // A result discussion is the product itself (a Quick Prompt); a run
        // without one produced whatever its steps opened (a workflow).
        <RunOutcomePanel
          key={resultDiscussionId ?? current.shared_run_id ?? ''}
          runId={resultDiscussionId ? null : current.shared_run_id}
          discussionId={resultDiscussionId}
          runActive={ACTIVE_STATES.has(current.state)}
          onOpenDiscussion={onOpenDiscussion}
        />
      )}

      {stalePageSource && (
        <p className="discussion-action-card__diagnostic" role="status">
          <AlertTriangle size={13} aria-hidden /> {t(
            proposed
              ? 'disc.action.unavailablePageAction'
              : 'disc.action.stalePageSource',
          )}
        </p>
      )}
      {current.diagnostic && (
        <p className="discussion-action-card__diagnostic" role="alert" data-testid="action-card-diagnostic">
          <AlertTriangle size={13} aria-hidden />{' '}
          {agentsRefusalText(t, current.diagnostic_code, current.diagnostic_params)
            ?? configRefusalText(t, current.diagnostic_code, current.diagnostic_params)
            ?? (diagnosticCode ? t(`disc.action.diagnostic.${diagnosticCode}`) : current.diagnostic)}
        </p>
      )}
      {diagnosticCode === 'workflow_disabled' && current.kind === 'workflow' && (
        <DisabledWorkflowsReview
          workflowIds={[current.target_id]}
          banner={count => tp('disc.action.disabledWorkflows', count)}
        />
      )}
      {error && <p className="discussion-action-card__diagnostic" role="alert">{error}</p>}
    </ThreadCard>
  );
}

const discussionActionOperations: KronnActionOperations<DiscussionAction> = {
  get: actionId => discussionActionsApi.get(actionId),
  cancel: actionId => discussionActionsApi.cancel(actionId),
  launch: (actionId, request) => discussionActionsApi.launch(actionId, {
    variables: request.variables,
    ...(request.step_agents ? { step_agents: request.step_agents } : {}),
  }),
};

export function DiscussionActionCard({ action, onChanged, onOpenDiscussion }: Props) {
  return (
    <KronnActionCard
      action={action}
      operations={discussionActionOperations}
      onChanged={onChanged}
      onOpenDiscussion={onOpenDiscussion}
    />
  );
}
