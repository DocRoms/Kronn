/**
 * KT-1696 — the shadows of an Agent step as sub-rows under its agent, and the
 * merged result they feed. Each row picks the shadow's agent and model and
 * carries two one-click toggles: Active (the shadow runs) and Merge (its answer
 * goes into the step result, the one the next step receives). Used by the
 * workflow overview, where a change saves at once, and by the editor.
 *
 * KT-1707 — a step with shadows reads as one table. Every row has the same
 * layout, `role · agent · model [badge]`: the highlighted « Principal » row
 * first (the step's own picker, always active, the base of the merge), then the
 * « Shadow » rows indented under it.
 *
 * KT-1712 — every AI step has the Principal row, with or without shadows. A
 * Decide step has it too, and no shadows of its own yet.
 *
 * KT-2196 — a shadow's label is written on its row, and in a narrow card the
 * row takes two lines instead of cutting the agent and model.
 */
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { AlertTriangle, CircleHelp, Plus, SlidersHorizontal, X } from 'lucide-react';
import { Button } from '../ui/Button';
import { DEFAULT_MERGE_MINUTES, MAX_MERGE_MINUTES } from '../../lib/shadowRuns';
import {
  activeMergedIds, canPauseShadow, freshShadowId, withMergeAgent, withShadowAdded, withShadowChanged, withShadowEnabled,
  withShadowMerged, withShadowRemoved, type ShadowEdit,
} from '../../lib/shadowMerge';
import { MAX_SHADOWS, stepCanCarryShadows } from './shadowEditorModel';
import { agentModelLabel, shadowDifferences, shadowLabelMisleads, withShadowAgent, stepLoadLabel, stepMainAgent, type LoadNames } from './shadowRowModel';
import { AgentSwitchPicker, TransportBadge, type AgentSwitchTarget, type ExactModelSelection, type MainAgent } from '../AgentSwitchPicker';
import './StepShadowRows.css';
import type { AgentType, ModelTiersConfig, StepShadow, WorkflowStep } from '../../types/generated';
import { usePlural } from '../settings/usePlural';

type Translate = (key: string, ...args: (string | number)[]) => string;

interface Props {
  step: WorkflowStep;
  /** The step the result goes to, when there is one. */
  nextStepName?: string;
  choices?: readonly AgentSwitchTarget[];
  /** The agent families' configured models: they name the default model of an agent. */
  modelTiers?: ModelTiersConfig | null;
  /** KT-2327 — agents not enabled yet, badged in the pickers as in the step's own. */
  needsFullAccess?: (agent: AgentType) => boolean;
  /** Applies an edit; without it the rows only show. */
  onEdit?: (edit: ShadowEdit) => void;
  /** Quick Prompt and skill names: with them each row says the prompt and skills it runs. */
  names?: LoadNames;
  /** The step's own agent/model picker, or a Decide step's decision model picker: the Principal row hosts it. */
  mainPicker?: ReactNode;
  /** KT-1710 — opens the detailed settings (compare, merge prompt, versions) of a step that has shadows. */
  onOpenSettings?: () => void;
  /** Arrival on the shadows of a step that has none: focus « + Shadow », the one place to add one. */
  focusAdd?: boolean;
  onFocused?: () => void;
  t: Translate;
  testId?: string;
}

/** The `?` of the merged result: hover, or tap, opens what the merge does. */
function MergeHelp({ merged, next, timeoutSecs, t, testId }: { merged: string; next: string | undefined; timeoutSecs: number | undefined; t: Translate; testId: string }) {
  const [hover, setHover] = useState(false);
  const [pinned, setPinned] = useState(false);
  const rootRef = useRef<HTMLSpanElement>(null);
  const open = hover || pinned;
  useEffect(() => {
    if (!open) return;
    const close = (event: Event) => {
      if (event instanceof KeyboardEvent ? event.key === 'Escape' : !rootRef.current?.contains(event.target as Node)) {
        setHover(false);
        setPinned(false);
      }
    };
    document.addEventListener('pointerdown', close);
    document.addEventListener('keydown', close);
    return () => {
      document.removeEventListener('pointerdown', close);
      document.removeEventListener('keydown', close);
    };
  }, [open]);
  const minutes = Math.min(MAX_MERGE_MINUTES, Math.max(1, Math.ceil((timeoutSecs ?? DEFAULT_MERGE_MINUTES * 60) / 60)));
  return (
    <span ref={rootRef} className="wf-shadow-help" onMouseEnter={() => setHover(true)} onMouseLeave={() => setHover(false)}>
      <button
        type="button"
        className="wf-shadow-help-btn"
        data-testid={`${testId}-help`}
        aria-label={t('wf.shadow.rows.helpLabel')}
        aria-expanded={open}
        onClick={() => setPinned(value => !value)}
      >
        <CircleHelp size={11} aria-hidden />
      </button>
      {open && (
        <span className="wf-shadow-help-pop" role="dialog" aria-label={t('wf.shadow.rows.helpTitle')} data-testid={`${testId}-help-pop`}>
          <strong>{t('wf.shadow.rows.helpTitle')}</strong>
          <span>{t('wf.shadow.rows.helpOne')}</span>
          <code>{t('wf.shadow.rows.helpFlow', merged, next ?? t('wf.shadow.rows.helpResult'))}</code>
          <span>{t('wf.shadow.rows.helpDedupe')}</span>
          <span>{t('wf.shadow.rows.helpCompared')}</span>
          <span>{t('wf.shadow.rows.helpWait', minutes)}</span>
        </span>
      )}
    </span>
  );
}

/** KT-1885 — the shared agent picker in its « exact model » mode: agent + model id, « = principal », main model greyed. */
function ExactModelPicker({ choices, modelTiers, needsFullAccess, disabled, ariaLabel, ...selection }: ExactModelSelection & {
  choices?: readonly AgentSwitchTarget[];
  modelTiers?: ModelTiersConfig | null;
  needsFullAccess?: (agent: AgentType) => boolean;
  disabled?: boolean;
  ariaLabel: string;
}) {
  return (
    <AgentSwitchPicker
      currentAgent={selection.main.agent}
      availableAgents={[]}
      availableTargets={choices?.length ? [...choices] : undefined}
      modelTiers={modelTiers}
      needsFullAccess={needsFullAccess}
      disabled={disabled}
      title={ariaLabel}
      ariaLabel={ariaLabel}
      exactModel={selection}
    />
  );
}

function Toggle({ kind, on, label, title, disabled, onClick, testId }: {
  kind: 'active' | 'merge'; on: boolean; label: string; title: string; disabled?: boolean; onClick: () => void; testId: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      className="wf-shadow-switch"
      data-kind={kind}
      data-on={on}
      aria-checked={on}
      aria-label={label}
      title={title}
      disabled={disabled}
      data-testid={testId}
      onClick={onClick}
    >
      <span className="wf-shadow-switch-knob" aria-hidden />
      <span>{label}</span>
    </button>
  );
}

export function StepShadowRows({
  step, nextStepName, choices, modelTiers, needsFullAccess, names, onEdit, mainPicker, onOpenSettings, focusAdd = false, onFocused, t, testId = 'wf-shadow-rows',
}: Props) {
  const tp = usePlural(t);
  const rootRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!focusAdd) return;
    const add = rootRef.current?.querySelector<HTMLElement>(`[data-testid="${testId}-add"]`);
    add?.scrollIntoView?.({ block: 'center', behavior: 'smooth' });
    add?.focus({ preventScroll: true });
    onFocused?.();
    // `onFocused` is rebuilt each render; the focus request is the trigger.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusAdd]);
  const canShadow = stepCanCarryShadows(step);
  const shadows = canShadow ? step.shadows ?? [] : [];
  const merge = step.shadow_merge;
  const decides = step.step_type?.type === 'Decide';
  if (!decides && step.step_type && step.step_type.type !== 'Agent') return null;

  const main: MainAgent = stepMainAgent(step);
  const merged = activeMergedIds(merge, shadows);
  const targets = choices ?? [];
  const mainLabel = agentModelLabel(undefined, main, targets, t, modelTiers);
  const agentName = (shadow: StepShadow) => agentModelLabel(shadow.agent, main, targets, t, modelTiers);
  const mergedNames = shadows.filter(shadow => merged.includes(shadow.id)).map(shadow => t('wf.shadow.rows.shadowNamed', agentName(shadow)));
  const editable = !!onEdit;
  const load = names && shadows.length > 0 ? stepLoadLabel(step, names, t, tp) : '';

  return (
    <div ref={rootRef} className="wf-shadow-rows" data-testid={testId} data-block={shadows.length > 0} onClick={event => event.stopPropagation()}>
      <div className="wf-shadow-subrow wf-shadow-principal" data-role="principal" data-testid={`${testId}-principal`}>
        <span className="wf-shadow-subrow-name">{t('wf.shadow.rows.principal')}</span>
        <span className="wf-shadow-subrow-agent" data-testid={`${testId}-principal-agent`}>
          {mainPicker ?? <span className="wf-shadow-static" title={mainLabel}>{mainLabel}</span>}
        </span>
        {/* The decision model picker carries its own badge. */}
        {!decides && <TransportBadge agent={step.agent} connectionId={step.agent_settings?.connection_id} t={t} />}
        <span className="wf-shadow-subrow-toggles">
          <span className="wf-shadow-chip" data-testid={`${testId}-principal-active`}>{t('wf.shadow.rows.alwaysActive')}</span>
          {merged.length > 0 && <span className="wf-shadow-base" data-testid={`${testId}-principal-base`}>{t('wf.shadow.rows.mergeBase')}</span>}
        </span>
        {load && <span className="wf-shadow-load" data-testid={`${testId}-principal-load`}>{load}</span>}
      </div>
      {shadows.map(shadow => {
        const rowId = `${testId}-${shadow.id}`;
        const isMerged = merged.includes(shadow.id);
        const active = shadow.enabled !== false;
        const name = agentName(shadow);
        // Named by what runs it (KT-2289); the label is a note, flagged when it names another model.
        const misleads = shadowLabelMisleads(shadow, main, targets, modelTiers);
        const tooltip = shadow.label ? `${name} — ${misleads ? t('wf.shadow.labelOtherModel', shadow.label) : shadow.label}` : name;
        const differences = names ? shadowDifferences(step, shadow, names, t) : [];
        const mergeTip = nextStepName ? t('wf.shadow.rows.mergeTip', name, nextStepName) : t('wf.shadow.rows.mergeTipLast', name);
        return (
          <div key={shadow.id} className="wf-shadow-subrow" data-role="shadow" data-testid={rowId} data-paused={!active} data-merged={isMerged} title={tooltip}>
            <span className="wf-shadow-subrow-name">{t('wf.shadow.rows.roleShadow')}</span>
            <span className="wf-shadow-subrow-agent">
              <ExactModelPicker
                value={shadow.agent}
                choices={choices}
                main={main}
                modelTiers={modelTiers}
                needsFullAccess={needsFullAccess}
                disabled={!editable}
                ariaLabel={t('wf.shadow.rows.pickerLabel', name)}
                testId={`${rowId}-agent`}
                onChange={agent => onEdit?.(withShadowChanged(shadows, merge, shadow.id, withShadowAgent(shadow, agent, main, targets, t, modelTiers)))}
              />
              {shadow.label && (
                <span
                  className="wf-shadow-subrow-label"
                  data-testid={`${rowId}-label`}
                  data-misleads={misleads}
                  title={misleads ? t('wf.shadow.labelOtherModel', shadow.label) : undefined}
                >
                  {misleads && <AlertTriangle size={10} aria-hidden />}
                  {shadow.label}
                </span>
              )}
            </span>
            <TransportBadge agent={shadow.agent?.agent ?? step.agent} connectionId={shadow.agent ? shadow.agent.connection_id : step.agent_settings?.connection_id} t={t} />
            <span className="wf-shadow-subrow-toggles">
              <Toggle
                kind="active"
                on={active}
                label={t('wf.shadow.rows.active')}
                title={canPauseShadow(merge, shadows, shadow.id) ? t('wf.shadow.rows.activeTip') : t('wf.shadow.rows.activeLocked')}
                disabled={!editable || (active && !canPauseShadow(merge, shadows, shadow.id))}
                testId={`${rowId}-active`}
                onClick={() => onEdit?.(withShadowEnabled(shadows, merge, shadow.id, !active))}
              />
              <Toggle
                kind="merge"
                on={isMerged}
                label={t('wf.shadow.rows.merge')}
                title={mergeTip}
                disabled={!editable}
                testId={`${rowId}-merge`}
                onClick={() => onEdit?.(withShadowMerged(shadows, merge, shadow.id, !isMerged))}
              />
              {editable && (
                <button
                  type="button"
                  className="wf-shadow-subrow-remove"
                  data-testid={`${rowId}-remove`}
                  aria-label={t('wf.shadow.remove', name)}
                  title={t('wf.shadow.remove', name)}
                  onClick={() => onEdit?.(withShadowRemoved(shadows, merge, shadow.id))}
                >
                  <X size={11} aria-hidden />
                </button>
              )}
            </span>
            {names && (
              <span className="wf-shadow-load" data-testid={`${rowId}-load`} data-same={differences.length === 0}>
                {differences.length === 0
                  ? <span className="wf-shadow-load-same">{t('wf.shadow.rows.diff.same')}</span>
                  : differences.map(text => <span key={text} className="wf-shadow-diff">{text}</span>)}
              </span>
            )}
          </div>
        );
      })}
      {editable && canShadow && shadows.length < MAX_SHADOWS && (
        <ExactModelPicker
          value={undefined}
          choices={choices}
          main={main}
          modelTiers={modelTiers}
          needsFullAccess={needsFullAccess}
          ariaLabel={t('wf.shadow.rows.addLabel')}
          testId={`${testId}-add`}
          className="wf-shadow-add"
          onChange={agent => onEdit?.(withShadowAdded(shadows, merge, { id: freshShadowId(shadows), label: '', enabled: true, ...(agent ? { agent } : {}) }))}
        >
          <Plus size={10} aria-hidden /> <span>{t('wf.shadow.rows.add')}</span>
        </ExactModelPicker>
      )}
      {onOpenSettings && shadows.length > 0 && (
        <Button
          variant="ghost"
          size="sm"
          className="wf-shadow-settings"
          icon={<SlidersHorizontal size={12} />}
          data-testid={`${testId}-settings`}
          onClick={onOpenSettings}
        >
          {t('wf.shadow.title')}
        </Button>
      )}
      {merge && merged.length > 0 && (
        <div className="wf-shadow-merged" data-testid={`${testId}-merged`}>
          <span className="wf-shadow-merged-text">
            {nextStepName
              ? t('wf.shadow.rows.summary', mergedNames.join(' + '), nextStepName)
              : t('wf.shadow.rows.summaryLast', mergedNames.join(' + '))}
          </span>
          <MergeHelp
            merged={mergedNames.join(' + ')}
            next={nextStepName}
            timeoutSecs={merge.timeout_secs}
            t={t}
            testId={testId}
          />
          <span className="wf-shadow-merged-agent" data-testid={`${testId}-merged-agent`}>
            <span className="wf-shadow-merged-by">{t('wf.shadow.rows.mergedBy')}</span>
            <ExactModelPicker
              value={merge.agent}
              choices={choices}
              main={main}
              modelTiers={modelTiers}
              needsFullAccess={needsFullAccess}
              disabled={!editable}
              ariaLabel={t('wf.shadow.rows.condenseLabel')}
              testId={`${testId}-condense`}
              onChange={agent => onEdit?.(withMergeAgent(shadows, merge, agent))}
            />
          </span>
        </div>
      )}
    </div>
  );
}
