import { useState, useRef, useEffect, useCallback, useMemo } from 'react';
import type { FocusEvent } from 'react';
import { MAX_VALIDATION_CEILING_SECS } from '../../lib/validationCeiling';
import { AppLink } from '../AppLink';
import { useInContainer } from '../../lib/hostContext';
import { TRUST_SETTINGS_SECTION } from '../TrustLevel';
import { newTabClickProps } from '../../lib/newTabNavigation';
import { PAGE_PATHS, livePagePath, settingsSectionPath } from '../../lib/routes';
import { AGENT_SETTINGS_ANCHOR, agentBlockText, isDefaultStepName, stepAgentBlocks, type AgentLaunchState, type StepAgentBlock } from '../../lib/agentLaunch';
import { ArtifactImportDialog } from '../ArtifactImportDialog';
import { buildBlankStep, editsItsWorktree, isDelegateSubtasksIncomplete, jsonPathToTarget, requestsRunWorktree, splitToolList, gateDefaultTarget, gateTargetsAfterStepChange, gateTargetsAfterToggle, withGateDefault, withStepTools } from '../../lib/workflowUiUtils';
import { DelegateSubtasksSummary } from './DelegateSubtasksSummary';
import { useDirtyForm } from '../../hooks/useDirtyForm';
import { useT } from '../../lib/I18nContext';
import { offeredToProject, repositorySkillsOf } from '../../lib/automationSkills';
import { ContextPicker } from '../ContextPicker';
import { workflows as workflowsApi, projects as projectsApi, pages as pagesApi, skills as skillsApi, profiles as profilesApi, directives as directivesApi, quickPrompts as quickPromptsApi, quickApis as quickApisApi, quickExecs as quickExecsApi, mcps as mcpsApi, config as configApi } from '../../lib/api';
import { ApiCallStepCard, JsonTreeViewer, type ApiPluginOption } from './ApiCallStepCard';
import { buildStarterTemplates, cloneTemplateSteps, type StarterTemplate } from '../../lib/workflow-templates/chartbeat-top5';
import { buildV07Presets, type ChildWorkflowPreset } from '../../lib/workflow-templates/v07-presets';
import { WorkflowQuickStartPicker } from './WorkflowQuickStartPicker';
import { CopyIdPill } from '../CopyIdPill';
import { AssistantDraftStore, savedStepKey } from '../assistantConversation';
import { AgentSwitchPicker, type AgentSwitchTarget } from '../AgentSwitchPicker';
import { agentSettingsForSelection } from '../../lib/agentSelection';
import { SearchableSelect } from '../SearchableSelect';
import { ModelCatalogPicker } from '../ModelCatalogPicker';
import { FallbackOverride } from '../settings/FallbackOverride';
import { AccessLevelControl } from '../AccessLevel';
import { useAccessLevel } from '../../hooks/useAccessLevel';
import { modeOfTier } from '../../lib/fallbackChain';
import { MarkdownEditor } from '../MarkdownComposerTools';
import { buildQuickStartCatalogue, type UnifiedQuickStart } from '../../lib/workflow-quick-start';
import { parseRepoUrl, buildOldestIssueRequest, inferTrackerSlugFromRepoUrl } from '../../lib/constants';
import { isNativeAgent, requiresFullAccessToRun } from '../../lib/agentFullAccess';
import { AGENT_LABELS, ALL_AGENT_TYPES, agentTextColor, codexUnconfinedInContainer, isAgentRestricted } from '../../lib/constants';
import { agentsSettingsLinkLabel, fullAccessRequiredText } from '../../lib/serverReason';
import type {
  Project, Workflow, WorkflowTrigger,
  WorkflowStep, AgentType, WorkflowSafety,
  WorkspaceConfig, StepConditionRule,
  CreateWorkflowRequest, Skill, ProjectUsedSkill, AgentProfile, Directive,
  WorkflowSuggestion, QuickPrompt, QuickApi, WorkflowGuards, WorkflowRetention,
  PromptVariable, WorkflowSummary, LivePage, JsonValue, TestApiCallResponse, QuickExec,
  TransformDataField, WorkflowProjectScope, ResourceRef,
} from '../../types/generated';
import { SafetyWarnings } from './SafetyWarnings';
import { ExecutionLimitsCard } from './ExecutionLimitsCard';
import { RunRetentionCard } from './RunRetentionCard';
import QuickPromptVersionPin from '../QuickPromptVersionPin';
import { StepShadowsEditor } from './StepShadowsEditor';
import { StepEditFiles } from './StepEditFiles';
import { StepOwnerBrowser } from './StepOwnerBrowser';
import { StepShadowRows } from './StepShadowRows';
import { withOptionalField } from '../../lib/withOptionalField';
import type { ShadowEdit } from '../../lib/shadowMerge';
import { WorkflowRefsCard } from './WorkflowRefsCard';
import type { RefOptions } from '../../lib/workflowRefs';
import type { AgentsConfig } from '../../types/generated';
import { promptNeedsUnboundWorkspace } from '../../lib/ollamaHints';
import {
  Plus, Loader2, Check, X, ChevronLeft, ChevronRight, ChevronDown, ChevronUp,
  Clock, GitBranch, Zap, HelpCircle, Settings, Shield,
  AlertTriangle, FileText, Layers, Send,
  Info, Hand, RotateCcw, Terminal, Bot, Plug, Braces, Database, Shuffle, Play, Network, Eye, Compass, Columns3,
} from 'lucide-react';
import { DecideStepForm } from './DecideStepForm';
import { blankDecideConfig, decideConfigProblem } from '../../lib/decideStep';
import { scanUndeclaredVars } from '../../lib/scanUndeclaredVars';
import { localizedRefusalSummary, needsRefusalDetail, refusalDetail, refusalMessage, userError } from '../../lib/userError';
import { ApiRequestError } from '../../lib/apiRequestError';
import { PromptVariableControlEditor } from './PromptVariableControlEditor';
import { ChildWorkflowVariablesEditor } from './ChildWorkflowVariablesEditor';
import { ExecScriptFilesEditor } from './ExecScriptFilesEditor';
import { UnmodelledApproval } from './UnmodelledApproval';
import { WorkflowProjectScopeControl } from './WorkflowProjectScopeControl';
import { useConfirm } from '../ui/useConfirm';
import { WatchTriggerEditor, TimezoneField } from './WatchTriggerEditor';
import { watchDraftFrom, buildWatchTrigger, buildCronTrigger } from '../../lib/watchTrigger';
import '../../pages/WorkflowsPage.css';
import { isStrongDeclined } from '../../lib/strongConfirm';

type CronUnit = 'minutes' | 'hours' | 'days' | 'weeks' | 'months';
// French agrees « tous / toutes les » with the unit: one key per unit.
const CRON_EVERY_PREFIX_KEYS: Record<CronUnit, string> = {
  minutes: 'wiz.everyPrefix.minutes',
  hours: 'wiz.everyPrefix.hours',
  days: 'wiz.everyPrefix.days',
  weeks: 'wiz.everyPrefix.weeks',
  months: 'wiz.everyPrefix.months',
};
const CRON_EVERY_KEYS: Record<CronUnit, string> = {
  minutes: 'wiz.cronEvery.minutes',
  hours: 'wiz.cronEvery.hours',
  days: 'wiz.cronEvery.days',
  weeks: 'wiz.cronEvery.weeks',
  months: 'wiz.cronEvery.months',
};

/** The step types `max_duration_secs` applies to (the server refuses it elsewhere). */
const MAX_DURATION_TYPES: string[] = ['Agent', 'Exec'];


function jsonPathForSource(alias: string): string {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(alias)
    ? `$.sources.${alias}`
    : `$.sources['${alias.replace(/\\/g, '\\\\').replace(/'/g, "\\'")}']`;
}

type CollectEnvelope = {
  data: JsonValue;
  status: string;
  summary: string;
};

function readCollectEnvelope(result: TestApiCallResponse | undefined): CollectEnvelope | null {
  if (!result?.envelope || typeof result.envelope !== 'object' || Array.isArray(result.envelope)) return null;
  const envelope = result.envelope as Record<string, JsonValue>;
  if (!('data' in envelope)) return null;
  return {
    data: envelope['data'],
    status: typeof envelope['status'] === 'string' ? envelope['status'] : (result.success ? 'OK' : 'ERROR'),
    summary: typeof envelope['summary'] === 'string' ? envelope['summary'] : '',
  };
}

/** Inline help indicator — a small (?) icon with a native tooltip on hover.
 * Used to explain jargon next to labels without cluttering the form layout. */
function HelpTip({ hint }: { hint: string }) {
  return (
    <span className="wf-help-icon" title={hint} aria-label={hint} role="img">
      <HelpCircle size={11} />
    </span>
  );
}

interface StepTypeOption {
  type: string;
  dataType: string;
  labelKey: string;
  hintKey: string;
}

const STEP_TYPE_GROUPS: ReadonlyArray<{
  key: string;
  labelKey: string;
  hintKey: string;
  options: readonly StepTypeOption[];
}> = [
  {
    key: 'ai',
    labelKey: 'wiz.stepTypeGroupAi',
    hintKey: 'wiz.stepTypeGroupAiHint',
    options: [
      { type: 'Agent', dataType: 'agent', labelKey: 'wiz.stepTypeAgent', hintKey: 'wiz.stepTypeAgentHint' },
      { type: 'BatchQuickPrompt', dataType: 'batch-qp', labelKey: 'wiz.stepTypeBatchQP', hintKey: 'wiz.stepTypeBatchQPHint' },
      { type: 'SubWorkflow', dataType: 'sub-workflow', labelKey: 'wiz.stepTypeSubWorkflow', hintKey: 'wiz.stepTypeSubWorkflowHint' },
      { type: 'TriggerWorkflow', dataType: 'trigger-workflow', labelKey: 'wiz.stepTypeTriggerWorkflow', hintKey: 'wiz.stepTypeTriggerWorkflowHint' },
    ],
  },
  {
    key: 'data',
    labelKey: 'wiz.stepTypeGroupData',
    hintKey: 'wiz.stepTypeGroupDataHint',
    options: [
      { type: 'ApiCall', dataType: 'api', labelKey: 'wiz.stepTypeApiCall', hintKey: 'wiz.stepTypeApiCallHint' },
      { type: 'BatchApiCall', dataType: 'batch-api', labelKey: 'wiz.stepTypeBatchApi', hintKey: 'wiz.stepTypeBatchApiHint' },
      { type: 'CollectApiData', dataType: 'collect-data', labelKey: 'wiz.stepTypeCollectApiData', hintKey: 'wiz.stepTypeCollectApiDataHint' },
      { type: 'TransformData', dataType: 'transform-data', labelKey: 'wiz.stepTypeTransformData', hintKey: 'wiz.stepTypeTransformDataHint' },
      { type: 'JsonData', dataType: 'json-data', labelKey: 'wiz.stepTypeJsonData', hintKey: 'wiz.stepTypeJsonDataHint' },
      { type: 'PublishPageData', dataType: 'page-data', labelKey: 'wiz.stepTypePublishPage', hintKey: 'wiz.stepTypePublishPageHint' },
    ],
  },
  {
    key: 'control',
    labelKey: 'wiz.stepTypeGroupControl',
    hintKey: 'wiz.stepTypeGroupControlHint',
    options: [
      { type: 'Gate', dataType: 'gate', labelKey: 'wiz.stepTypeGate', hintKey: 'wiz.stepTypeGateHint' },
      { type: 'Decide', dataType: 'decide', labelKey: 'wiz.stepTypeDecide', hintKey: 'wiz.stepTypeDecideHint' },
      { type: 'Notify', dataType: 'notify', labelKey: 'wiz.stepTypeNotify', hintKey: 'wiz.stepTypeNotifyHint' },
      { type: 'Exec', dataType: 'exec', labelKey: 'wiz.stepTypeExec', hintKey: 'wiz.stepTypeExecHint' },
    ],
  },
];

// Shown for an existing step, never offered in the catalogue: it has no editor form (KT-909).
const DELEGATE_SUBTASKS_OPTION: StepTypeOption = {
  type: 'DelegateSubtasks',
  dataType: 'delegate-subtasks',
  labelKey: 'wiz.stepTypeDelegateSubtasks',
  hintKey: 'wiz.stepTypeDelegateSubtasksHint',
};

// KT-2222 — a TaskBoard step is named by its own card, never by the Agent option.
// Like DelegateSubtasks, it is shown for an existing step only, not offered in the catalogue.
const TASK_BOARD_OPTION: StepTypeOption = {
  type: 'TaskBoard',
  dataType: 'task-board',
  labelKey: 'wiz.stepTypeTaskBoard',
  hintKey: 'wiz.stepTypeTaskBoardHint',
};

// A step type this editor has no option for is named after its raw type, never Agent.
const UNKNOWN_STEP_TYPE_OPTION: StepTypeOption = {
  type: 'Unknown',
  dataType: 'unknown',
  labelKey: 'wiz.stepTypeUnknown',
  hintKey: 'wiz.stepTypeUnknownHint',
};

const STEP_TYPE_OPTIONS: readonly StepTypeOption[] = [
  ...STEP_TYPE_GROUPS.flatMap(group => group.options), DELEGATE_SUBTASKS_OPTION, TASK_BOARD_OPTION,
];

function stepTypeOption(type: string): StepTypeOption {
  return STEP_TYPE_OPTIONS.find(option => option.type === type) ?? UNKNOWN_STEP_TYPE_OPTION;
}

/** The name a person reads for a step type, never its raw id (KT-2325). */
function stepTypeLabel(type: string, t: (key: string, ...args: (string | number)[]) => string): string {
  const option = stepTypeOption(type);
  return option === UNKNOWN_STEP_TYPE_OPTION ? t(option.labelKey, type) : t(option.labelKey);
}

/** An Agent step with neither a prompt nor a Quick Prompt has nothing to run. */
function agentPromptMissing(step: WorkflowStep): boolean {
  return !step.prompt_template?.trim() && !step.quick_prompt_id;
}

/** The same page of the wizard in the other mode: Task ↔ Steps, Summary ↔ Summary. */
function wizardStepInMode(step: number, from: 'simple' | 'advanced', to: 'simple' | 'advanced'): number {
  if (from === to || step === 0) return step;
  if (from === 'simple') return step === 1 ? 2 : 4;
  return step === 4 ? 2 : 1;
}

// Safe, dependency-free starter used by the quick Page flow. It consumes the
// same postMessage contract as richer agent-generated templates, so replacing
// this HTML later never changes the workflow/dataset wiring.
const LIVE_PAGE_STARTER_HTML = `<!doctype html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<style>body{margin:0;padding:24px;background:#0b1020;color:#e5e7eb;font:14px system-ui}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(220px,1fr));gap:16px}.card{background:#151c30;border:1px solid #29334d;border-radius:14px;padding:18px}h1{margin:0 0 18px}pre{white-space:pre-wrap;color:#9bd7ff}svg{width:100%;height:180px}.line{fill:none;stroke:#5eead4;stroke-width:3}</style></head>
<body><h1 id="title">Artifact</h1><div class="grid"><section class="card"><h2>Résumé</h2><pre id="summary">En attente du workflow…</pre></section><section class="card"><h2>Série</h2><svg viewBox="0 0 600 180"><polyline class="line" id="line" points=""/></svg></section></div>
<script>function draw(data){document.getElementById('title').textContent=data.page.title;document.getElementById('summary').textContent=JSON.stringify(data.datasets.summary?.current??{},null,2);const values=(data.datasets.series?.points??[]).map(p=>{const v=p.value;return typeof v==='number'?v:Object.values(v??{}).find(n=>typeof n==='number')??0});const max=Math.max(1,...values);document.getElementById('line').setAttribute('points',values.map((v,i)=>((i/Math.max(1,values.length-1))*600)+','+(170-(v/max)*160)).join(' '))}addEventListener('kronn:page-data',e=>draw(e.detail));if(window.KronnPageData)draw(window.KronnPageData);</script></body></html>`;

function StepTypeGlyph({ type, size = 16 }: { type: string; size?: number }) {
  if (type === 'Agent') return <Bot size={size} />;
  if (type === 'ApiCall') return <Plug size={size} />;
  if (type === 'BatchQuickPrompt' || type === 'BatchApiCall') return <Layers size={size} />;
  if (type === 'Notify') return <Send size={size} />;
  if (type === 'Gate') return <Hand size={size} />;
  if (type === 'Exec') return <Terminal size={size} />;
  if (type === 'JsonData') return <Braces size={size} />;
  if (type === 'CollectApiData') return <Database size={size} />;
  if (type === 'TransformData') return <Shuffle size={size} />;
  if (type === 'PublishPageData') return <FileText size={size} />;
  if (type === 'TriggerWorkflow') return <Play size={size} />;
  if (type === 'DelegateSubtasks') return <Network size={size} />;
  if (type === 'TaskBoard') return <Columns3 size={size} />;
  if (type === 'Decide') return <Compass size={size} />;
  return <GitBranch size={size} />;
}

/** Whether the step spawns an agent that reads `step.agent`. A missing
 *  step_type counts as Agent (same convention as WorkflowDetail). Decide runs
 *  a decision model over the System One API and never reads `step.agent`;
 *  BatchQuickPrompt has its own form and is handled there. */
function stepRunsAgent(step: WorkflowStep): boolean {
  return !step.step_type || step.step_type.type === 'Agent' || step.step_type.type === 'DelegateSubtasks';
}

/** The server's rule for a board tag (`task_board_step::validate_tag`): one tag
 *  of 1-80 characters, without a comma. `missing` when blank, `invalid` otherwise. */
function taskBoardTagProblem(tag: string | undefined): 'missing' | 'invalid' | null {
  const value = tag?.trim() ?? '';
  if (!value) return 'missing';
  if ([...value].length > 80 || value.includes(',')) return 'invalid';
  return null;
}

function isWorkflowStepIncomplete(step: WorkflowStep): boolean {
  if (step.step_type?.type === 'BatchQuickPrompt') {
    return !step.batch_quick_prompt_id || !step.batch_items_from?.trim();
  }
  if (step.step_type?.type === 'TaskBoard') {
    // The tag scopes every task the step touches; without a valid one the step cannot run.
    return taskBoardTagProblem(step.task_board?.tag) !== null;
  }
  if (step.step_type?.type === 'ApiCall') {
    return !step.quick_api_id && (
      !step.api_plugin_slug
      || !step.api_config_id
      || !step.api_endpoint_path?.trim()
    );
  }
  if (step.step_type?.type === 'Notify') return !step.notify_config?.url;
  if (step.step_type?.type === 'Gate') return !step.gate_message?.trim();
  if (step.step_type?.type === 'Decide') return decideConfigProblem(step.decide) !== null;
  if (step.step_type?.type === 'Exec') return !step.exec_command?.trim();
  if (step.step_type?.type === 'BatchApiCall') {
    const missingApi = !step.quick_api_id && (
      !step.api_plugin_slug
      || !step.api_config_id
      || !step.api_endpoint_path?.trim()
    );
    return missingApi || !step.batch_items_from?.trim();
  }
  if (step.step_type?.type === 'JsonData') {
    return step.json_data_payload === null || step.json_data_payload === undefined;
  }
  if (step.step_type?.type === 'CollectApiData') {
    const sources = step.collect_api_data?.sources ?? [];
    const aliases = new Set(sources.map(source => source.alias.trim()).filter(Boolean));
    return sources.length === 0
      || aliases.size !== sources.length
      || sources.some(source => !source.alias.trim() || (
        source.quick_exec ? !source.quick_exec.command.trim() : !source.quick_api_id
      ));
  }
  if (step.step_type?.type === 'TransformData') {
    return !step.transform_data?.input_from.trim()
      || !step.transform_data.fields.length
      || step.transform_data.fields.some(field => !field.target.trim() || !field.source.trim());
  }
  if (step.step_type?.type === 'PublishPageData') {
    return !step.page_publish?.page_id?.trim() || !step.page_publish.writes.length;
  }
  if (step.step_type?.type === 'SubWorkflow' || step.step_type?.type === 'TriggerWorkflow') {
    return !step.sub_workflow_id?.trim();
  }
  if (step.step_type?.type === 'DelegateSubtasks') {
    return isDelegateSubtasksIncomplete(step) || (step.on_result ?? []).some(rule => !rule.contains);
  }
  if (agentPromptMissing(step)) return true;
  return (step.on_result ?? []).some(rule => !rule.contains);
}

/** Parse a cron expression back into visual builder values */
function parseCronExpr(expr: string): { every: number; unit: 'minutes' | 'hours' | 'days' | 'weeks' | 'months'; at: string; weekdays: number[]; raw?: string } {
  const parts = expr.split(' ');
  if (parts.length !== 5) return { every: 5, unit: 'minutes', at: '00:00', weekdays: [] };
  const [min, hour, dom, _mon, dow] = parts;

  // Parse a comma-separated list of integers (e.g. "1,3,5") into a sorted array.
  // Handles plain numbers only — ranges like "1-5" fall through to raw preservation.
  const parseIntList = (s: string): number[] | null => {
    if (s === '*') return [];
    if (!/^[0-9,]+$/.test(s)) return null;
    const nums = s.split(',').map(n => parseInt(n, 10)).filter(n => !isNaN(n) && n >= 0 && n <= 6);
    return nums.length > 0 ? Array.from(new Set(nums)).sort((a, b) => a - b) : null;
  };

  if (min.startsWith('*/')) return { every: parseInt(min.slice(2)) || 5, unit: 'minutes', at: '00:00', weekdays: [] };
  if (hour.startsWith('*/')) return { every: parseInt(hour.slice(2)) || 1, unit: 'hours', at: `00:${min.padStart(2, '0')}`, weekdays: [] };

  // Days-of-week variant: "m h * * 1,3,5" → specific weekdays, every=1
  if (dom === '*' && dow !== '*') {
    const parsed = parseIntList(dow);
    if (parsed !== null && parsed.length > 0 && parsed.length < 7) {
      return { every: 1, unit: 'days', at: `${hour.padStart(2, '0')}:${min.padStart(2, '0')}`, weekdays: parsed };
    }
  }

  if (dom.startsWith('*/')) return { every: parseInt(dom.slice(2)) || 1, unit: 'days', at: `${hour.padStart(2, '0')}:${min.padStart(2, '0')}`, weekdays: [] };

  // Complex expression (e.g. "0 7,10,13,16,19 * * 1-5") — preserve raw
  return { every: 1, unit: 'days', at: `${hour.padStart(2, '0')}:${min.padStart(2, '0')}`, weekdays: [], raw: expr };
}

export interface WorkflowWizardProps {
  projects: Project[];
  editWorkflow?: Workflow;
  /** Called with the saved workflow's id, so the page can open what was just created. */
  onDone: (workflowId: string) => void;
  onCancel: () => void;
  installedAgentTypes?: AgentType[];
  agentChoices?: AgentSwitchTarget[];
  agentAccess?: AgentsConfig;
  /** Backend "agent output language" (Settings → Output language). Distinct from
   *  the UI locale (`useT()`): UI labels follow the user's interface language,
   *  but agents reply in this language. Used by the ApiCall AI helper to pick
   *  both the system-prompt translation and the discussion's `language` param. */
  configLanguage?: string;
  /** 0.8.2 — Deep-link from the audit-validation CTA: pre-select a preset
   *  (e.g. `ticket-to-pr` for AutoPilot) and a project so the wizard opens
   *  ready-to-save. Both are best-effort: if the preset id is unknown or
   *  the project no longer exists, the wizard falls back to its blank state. */
  initialPresetId?: string;
  initialProjectId?: string;
  /** Open an existing advanced workflow directly on its Steps pane and focus
   *  the durable step id selected from the detail/run view. */
  initialStepId?: string;
  /** Render only the requested step editor, without the workflow-wide wizard
   *  chrome. Used by WorkflowDetail's Preview/Edit inspector. */
  focusedStepOnly?: boolean;
  /** Open an existing workflow on one of its settings, expanded and in view. */
  initialSection?: WorkflowWizardSection;
  /** Leave the wizard and open the selected Page. The Page id remains
   * copyable when navigation is not provided (embedded/test contexts). */
  onNavigatePage?: (pageId: string) => void;
  /** Leave the wizard for Settings, where an agent's access is granted. */
  onNavigateSettings?: () => void;
  /** Each detected agent's state: a step whose agent cannot start is flagged. */
  agentStates?: readonly AgentLaunchState[];
  /** Leave the wizard for one Settings anchor (where agents are turned on). */
  onNavigateSettingsAnchor?: (anchorId: string) => void;
}

/** One line of the prompt example, its `{{placeholders}}` in the accent colour. */
function renderExampleLine(text: string) {
  return text.split(/(\{\{[^}]+\}\})/).map((part, index) => (
    part.startsWith('{{') ? <span key={index} className="text-accent">{part}</span> : part
  ));
}

/** A focus this soon after a press follows the pointer, not the keyboard. */
const POINTER_FOCUS_MS = 600;

/** KT-2325 — Chrome brings only a focused field's caret line into view, so a field
 *  reached by the keyboard (a tall prompt, an input at the edge) could stay partly under
 *  the pinned actions: show the whole box, after the browser's own focus scroll so the
 *  place it chose stands. Not after a press: the box is where the pointer is, and a
 *  scroll would break the drag that selects its text. */
function revealFocusedField(event: FocusEvent<HTMLElement>, pressedAt: number) {
  const field = event.target;
  if (!(field instanceof HTMLTextAreaElement || field instanceof HTMLInputElement)) return;
  if (event.timeStamp - pressedAt < POINTER_FOCUS_MS) return;
  requestAnimationFrame(() => {
    if (document.activeElement === field) field.scrollIntoView?.({ block: 'nearest' });
  });
}

/** A workflow setting the wizard can be opened on. */
export type WorkflowWizardSection = 'shadow' | 'project';

export function WorkflowWizard({ projects, editWorkflow, onDone, onCancel, installedAgentTypes, agentChoices, agentAccess, configLanguage, initialPresetId, initialProjectId, initialStepId, focusedStepOnly = false, initialSection, onNavigatePage, onNavigateSettings, agentStates, onNavigateSettingsAnchor }: WorkflowWizardProps) {
  const { t, tp, locale } = useT();
  const { confirm: confirmAction, dialog: confirmDialog } = useConfirm();
  // The access a step runs under: the workflow's once saved, the default before.
  const inContainer = useInContainer();
  const { view: workflowAccess } = useAccessLevel(
    editWorkflow?.id ? { scope: 'workflow', id: editWorkflow.id } : { scope: 'instance' },
  );
  const availableAgents = (installedAgentTypes && installedAgentTypes.length > 0
    ? installedAgentTypes
    : ALL_AGENT_TYPES
  ).map(at => ({ type: at, label: AGENT_LABELS[at] ?? at }));
  // KT-1693 — the step's own fallback for the mode it runs in, right under the
  // agent/mode choice it depends on (not folded in the advanced settings): the
  // agent's row applies unless the step overrides or cuts it.
  const renderStepFallback = (step: WorkflowStep, index: number) => (
    <div className="wf-step-fallback" data-testid={`wiz-step-${index}-fallback-block`}>
      <label className="wf-label">{t('fallback.stepTitle')}</label>
      <small className="text-2xs">{t('fallback.stepHint')}</small>
      <FallbackOverride
        testId={`wiz-step-${index}-fallback`}
        origin={step.agent}
        mode={modeOfTier(step.agent_settings?.tier)}
        value={step.agent_settings?.fallback ?? null}
        onChange={async next => updateStep(index, {
          agent_settings: withOptionalField(step.agent_settings ?? {}, 'fallback', next ?? undefined)
        })}
      />
    </div>
  );
  const renderAgentTierPicker = (step: WorkflowStep, onUpdate: (patch: Partial<WorkflowStep>) => void, compact = false) => (
    <AgentSwitchPicker
      currentAgent={step.agent}
      availableAgents={availableAgents.map(agent => agent.type)}
      availableTargets={agentChoices?.length ? agentChoices : undefined}
      currentTier={step.agent_settings?.tier ?? 'default'}
      currentModel={step.agent_settings?.model}
      currentConnectionId={step.agent_settings?.connection_id}
      onTargetSelectionChange={async (target, tier) => {
        // A concrete expert model has higher runtime priority than the tier.
        // Clear it when the user explicitly selects an agent × mode pair so
        // the visible choice is guaranteed to be the one that executes.
        onUpdate({
          agent: target.agent,
          agent_settings: agentSettingsForSelection(step.agent_settings, tier, target.connectionId),
        });
      }}
      tierLabels={{
        economy: t('disc.tier.economy'),
        default: t('disc.tier.default'),
        reasoning: t('disc.tier.reasoning'),
      }}
      modelTiers={agentAccess?.model_tiers}
      defaultModelLabel={t('config.defaultModel')}
      compact={compact}
      title={t('disc.switchAgentAndTier')}
      ariaLabel={t('wiz.agentAndTierLabel')}
      needsFullAccess={agent => requiresFullAccessToRun(agentAccess, agent)}
    />
  );
  const isEdit = !!editWorkflow;
  // KT-1111 — assistant conversations started before the workflow exists.
  const [assistantDrafts] = useState(() => new AssistantDraftStore());
  const trackAssistantConversation = useCallback((discussionId: string, stepName: string) => {
    assistantDrafts.track(discussionId, stepName);
  }, [assistantDrafts]);
  // A draft conversation follows its step's name until the workflow exists;
  // a saved step is followed by its durable id instead.
  const followStepRename = (from: string, to: string) => assistantDrafts.renameStep(from, to);
  // Detect if an existing workflow needs advanced mode (multi-step, cron, hooks, etc.)
  // A single step that is not an Agent step (TaskBoard, ApiCall, …) has no prompt
  // for the simple wizard to edit, so it opens in advanced mode on its step.
  const soleStep = editWorkflow?.steps?.length === 1 ? editWorkflow.steps[0] : undefined;
  const needsAdvanced = isEdit && (
    !!initialStepId || focusedStepOnly ||
    (editWorkflow.steps?.length ?? 0) > 1 ||
    (!!soleStep?.step_type && soleStep.step_type.type !== 'Agent') ||
    editWorkflow.trigger?.type !== 'Manual' ||
    editWorkflow.workspace_config ||
    editWorkflow.safety?.sandbox ||
    editWorkflow.safety?.require_approval ||
    editWorkflow.safety?.max_files != null ||
    editWorkflow.safety?.max_lines != null
  );
  const [wizardMode, setWizardMode] = useState<'simple' | 'advanced'>(needsAdvanced ? 'advanced' : 'simple');
  const isSimple = wizardMode === 'simple';
  // Simple mode refused « Next » on an empty prompt: the field says why until it is filled.
  const [promptRefused, setPromptRefused] = useState(false);
  const initTrigger = editWorkflow?.trigger;
  const initCron = initTrigger?.type === 'Cron' ? parseCronExpr(initTrigger.schedule) : null;
  const initTracker = initTrigger?.type === 'Tracker' ? initTrigger : null;

  const initialStepIndex = initialStepId
    ? Math.max(0, editWorkflow?.steps.findIndex(step => step.id === initialStepId) ?? 0)
    : 0;
  const [wizardStep, setWizardStep] = useState(() => {
    if ((initialStepId || focusedStepOnly) && needsAdvanced) return 2;
    // The shadows sit on the step: in Task (simple) or in the steps (advanced).
    if (initialSection === 'shadow' && isEdit) return needsAdvanced ? 2 : 1;
    return 0;
  });
  // The step the shadow settings open on: the first one that carries shadows, else the first Agent step.
  const shadowTarget = (() => {
    const steps = editWorkflow?.steps ?? [];
    const carrying = steps.findIndex(step => (step.shadows ?? []).length > 0);
    if (carrying >= 0) return carrying;
    return Math.max(0, steps.findIndex(step => (!step.step_type || step.step_type.type === 'Agent') && !step.external_effect));
  })();
  const shadowTargetCarries = (editWorkflow?.steps[shadowTarget]?.shadows ?? []).length > 0;
  // The step whose shadows to bring into view: once on arrival, then on each « Settings » of its rows.
  const [shadowFocusStep, setShadowFocusStep] = useState<number | null>(initialSection === 'shadow' && isEdit ? shadowTarget : null);
  const [expandedStepTypePicker, setExpandedStepTypePicker] = useState<number | null>(null);
  const [name, setName] = useState(editWorkflow?.name ?? '');
  const [projectId, setProjectId] = useState<string>(editWorkflow?.project_id ?? '');
  // The project setting a foreach without a project sends the person to, once.
  const projectFieldRef = useRef<HTMLDivElement | null>(null);
  const projectFocusPending = useRef(initialSection === 'project');
  const [projectFocusRequest, setProjectFocusRequest] = useState(0);
  useEffect(() => {
    const field = projectFieldRef.current;
    if (!projectFocusPending.current || wizardStep !== 0 || !field) return;
    projectFocusPending.current = false;
    field.scrollIntoView?.({ block: 'center' });
    // The field itself, not its input: a focused picker opens its list over the hint below.
    field.focus({ preventScroll: true });
  }, [wizardStep, projectFocusRequest]);
  const openProjectSetting = () => {
    projectFocusPending.current = true;
    setProjectFocusRequest(request => request + 1);
    setWizardStep(0);
  };
  const [projectScope, setProjectScope] = useState<WorkflowProjectScope | null>(editWorkflow?.project_scope ?? null);
  const [triggerType, setTriggerType] = useState<'Cron' | 'Tracker' | 'Manual' | 'Watch'>(initTrigger?.type ?? 'Manual');
  const [cronTimezone, setCronTimezone] = useState(initTrigger?.type === 'Cron' ? initTrigger.timezone ?? '' : '');
  const [watchDraft, setWatchDraft] = useState(() => watchDraftFrom(initTrigger));
  const [cronEvery, setCronEvery] = useState(initCron?.every ?? 5);
  const [cronUnit, setCronUnit] = useState<CronUnit>(initCron?.unit ?? 'minutes');
  const [cronAt, setCronAt] = useState(initCron?.at ?? '00:00');
  // Cron day-of-week: empty array = "every day", non-empty = specific days picked
  // (values are cron DoW: 0=Sun, 1=Mon, ..., 6=Sat).
  const [cronWeekdays, setCronWeekdays] = useState<number[]>(initCron?.weekdays ?? []);
  const [cronRaw, setCronRaw] = useState(initCron?.raw ?? '');
  const cronIsRaw = !!cronRaw;
  const hasSpecificDays = cronWeekdays.length > 0 && cronWeekdays.length < 7;
  const toggleWeekday = (d: number) => {
    setCronWeekdays(prev => prev.includes(d) ? prev.filter(x => x !== d) : [...prev, d]);
  };
  const [trackerOwner, setTrackerOwner] = useState(initTracker?.source?.owner ?? '');
  const [trackerRepo, setTrackerRepo] = useState(initTracker?.source?.repo ?? '');
  const [trackerLabels, setTrackerLabels] = useState(initTracker?.labels?.join(', ') ?? '');
  const [trackerInterval, setTrackerInterval] = useState(initTracker?.interval ?? '*/5 * * * *');
  const [showVarHelp, setShowVarHelp] = useState(false);
  const [expandedStepAdvanced, setExpandedStepAdvanced] = useState<number | null>(initialSection === 'shadow' && isEdit && shadowTargetCarries ? shadowTarget : null);

  // Safety state
  const [safety, setSafety] = useState<WorkflowSafety>(editWorkflow?.safety ?? {
    sandbox: false, max_files: null, max_lines: null, require_approval: false,
  });

  // Config page: show/hide expert options (hooks, concurrency)
  const [showExpertConfig, setShowExpertConfig] = useState(false);
  // 0.8.6 phase 4 — user's saved default tier (loaded once, applied
  // to new Agent steps via blankStep). `null` = not yet loaded → fall
  // back to legacy behaviour (no tier set). Strict semantic — does NOT
  // overwrite existing steps when editing an existing workflow.
  const [defaultModelTier, setDefaultModelTier] = useState<'economy' | 'default' | 'reasoning' | null>(null);
  useEffect(() => {
    configApi.getServerConfig()
      .then(cfg => {
        if (cfg?.default_model_tier) setDefaultModelTier(cfg.default_model_tier);
      })
      .catch(() => { /* keep null — blankStep stays legacy-shaped */ });
  }, []);

  // KT-1367 — the Decide step is offered only once a decision model is set.
  // `undefined` while loading: greyed out too, never offered by mistake.
  const [decisionModel, setDecisionModel] = useState<string | null | undefined>(undefined);
  useEffect(() => {
    let active = true;
    configApi.getModelTiers()
      .then(tiers => { if (active) setDecisionModel(tiers?.ollama?.decision?.trim() || null); })
      .catch(() => { if (active) setDecisionModel(null); });
    return () => { active = false; };
  }, []);

  // Workspace config state
  const initHooks = editWorkflow?.workspace_config?.hooks;
  const [wsHookAfterCreate, setWsHookAfterCreate] = useState(initHooks?.after_create ?? '');
  const [wsHookBeforeRun, setWsHookBeforeRun] = useState(initHooks?.before_run ?? '');
  const [wsHookAfterRun, setWsHookAfterRun] = useState(initHooks?.after_run ?? '');
  const [wsHookBeforeRemove, setWsHookBeforeRemove] = useState(initHooks?.before_remove ?? '');

  // Concurrency
  const [concurrencyLimit, setConcurrencyLimit] = useState<string>(editWorkflow?.concurrency_limit?.toString() ?? '');
  const [concurrencyKey, setConcurrencyKey] = useState<string>(editWorkflow?.concurrency_key ?? '');

  // 0.7.0 — Execution limits (timeout / max LLM calls / loop detection)
  const [guards, setGuards] = useState<WorkflowGuards | null>(editWorkflow?.guards ?? null);
  const [retention, setRetention] = useState<WorkflowRetention | null>(editWorkflow?.retention ?? null);
  // KT-1448 — named refs; the whole map is sent on every save.
  const [refs, setRefs] = useState<Record<string, ResourceRef>>(
    () => Object.fromEntries(Object.entries(editWorkflow?.refs ?? {})
      .filter((entry): entry is [string, ResourceRef] => Boolean(entry[1]))),
  );

  // Build cron expression from visual inputs (or raw if complex)
  const buildCronExpr = (): string => {
    if (cronRaw) return cronRaw;
    const [hh, mm] = cronAt.split(':').map(Number);
    const h = isNaN(hh) ? 0 : hh;
    const m = isNaN(mm) ? 0 : mm;
    switch (cronUnit) {
      case 'minutes': return `*/${cronEvery} * * * *`;
      case 'hours':   return `${m} */${cronEvery} * * *`;
      case 'days':
        // If specific weekdays are picked (1-6 of them), emit a DoW-specific
        // cron pattern. 0 or 7 selected = "every day", fall back to */N.
        if (cronWeekdays.length > 0 && cronWeekdays.length < 7) {
          return `${m} ${h} * * ${[...cronWeekdays].sort((a, b) => a - b).join(',')}`;
        }
        return `${m} ${h} */${cronEvery} * *`;
      case 'weeks':   return `${m} ${h} * * 1`;
      case 'months':  return `${m} ${h} 1 */${cronEvery} *`;
      default:        return '*/5 * * * *';
    }
  };

  const cronHumanLabel = (): string => {
    const [hh, mm] = cronAt.split(':');
    const atStr = `${hh ?? '00'}:${mm ?? '00'}`;
    const every = tp(CRON_EVERY_KEYS[cronUnit], cronEvery);
    if (cronUnit === 'minutes' || cronUnit === 'hours') return every;
    // Days unit with specific weekdays: "Lundi, Mercredi à 09:00"
    if (cronUnit === 'days' && cronWeekdays.length > 0 && cronWeekdays.length < 7) {
      const names = [...cronWeekdays]
        .sort((a, b) => a - b)
        .map(d => t(`wiz.weekday.${d}`))
        .join(', ');
      return `${names} ${t('wiz.at')} ${atStr}`;
    }
    return `${every} ${t('wiz.at')} ${atStr}`;
  };

  const [steps, setSteps] = useState<WorkflowStep[]>(editWorkflow?.steps ?? [{
    name: 'main',
    step_type: { type: 'Agent' },
    description: null,
    agent: 'ClaudeCode',
    prompt_template: '',
    mode: { type: 'Normal' },
    // Structured by default — see addStep() for the rationale.
    output_format: { type: 'Structured' },
    agent_settings: { edit_files: true },
  }]);
  const [focusedStepIndex, setFocusedStepIndex] = useState(initialStepIndex);
  // 0.7.0 Phase 7 — rollback / compensation chain. Empty by default.
  // Wizard supports adding Notify-only rollback steps (the most common
  // case: "tell ops on failure"). Agent / ApiCall rollback steps can
  // be added via the API directly — keeping the wizard focused.
  const [onFailureSteps, setOnFailureSteps] = useState<WorkflowStep[]>(editWorkflow?.on_failure ?? []);
  // 0.7.0 Phase 5 — list of binaries `StepType::Exec` may invoke. Empty
  // by default = Exec disabled. Editable in the Config tab; the step
  // form's command dropdown is filled from this list.
  const [execAllowlist, setExecAllowlist] = useState<string[]>(editWorkflow?.exec_allowlist ?? []);
  // #8 — code-pushing workflows abort if their git worktree can't be created
  // (no silent main-tree fallback). Carried from the preset; persisted in
  // workspace_config.require_isolation.
  const [requireIsolation, setRequireIsolation] = useState<boolean>(editWorkflow?.workspace_config?.require_isolation ?? false);
  // Declared "never writes the checkout": its main-tree runs skip the project lock.
  const [mainTreeReadOnly, setMainTreeReadOnly] = useState<boolean>(editWorkflow?.workspace_config?.main_tree_read_only ?? false);
  // Where an isolated run's worktree starts (e.g. origin/main); empty = checkout HEAD.
  const [baseRef, setBaseRef] = useState<string>(editWorkflow?.workspace_config?.base_ref ?? '');
  // KT-2339 — a foreach reads its items in the run's worktree: without one, every run fails.
  const hasForeach = [...steps, ...onFailureSteps].some(step =>
    step.step_type?.type === 'SubWorkflow' && !!step.sub_workflow_foreach_file?.trim());
  const hasAgentExecMix =
    steps.some(step => !step.step_type || step.step_type.type === 'Agent') &&
    steps.some(step => step.step_type?.type === 'Exec');
  // 0.6.0 UX pass — workflow-level launch variables (mirrors QP variables).
  // When the user clicks "Lancer" with trigger=Manual + non-empty list,
  // a form asks for one value per variable before the run starts.
  const [wfVariables, setWfVariables] = useState<PromptVariable[]>(editWorkflow?.variables ?? []);
  // 2026-06-11 — when a DECOMPOSED preset (e.g. ticket-to-pr) is applied, its
  // child workflows ride here. On save, a non-empty list routes the create to
  // `POST /api/workflows/bundle` (children created first, parent's
  // `sub_workflow_id: "@bundle:<id>"` substituted) instead of plain create.
  const [pendingChildWorkflows, setPendingChildWorkflows] = useState<ChildWorkflowPreset[]>([]);

  // 0.8.2 — Deep-link from the audit-validation CTA: if `initialPresetId`
  // is supplied (and we're not editing an existing workflow), apply the
  // matching preset on mount so the user lands on a ready-to-save wizard
  // instead of an empty form. We also:
  //   1. Force `wizardMode='advanced'` + jump to the Steps page (step 2):
  //      simple mode hides multi-step pipelines, defeating the purpose of
  //      a 9-step AutoPilot deep-link.
  //   2. Suppress the auto-shown "Suggestions for this project" panel —
  //      the user came here for THIS preset, not for orthogonal MCP-aware
  //      suggestions.
  //   3. Transform the preset's first step from JsonData fixture to a real
  //      ApiCall when a tracker MCP (GitHub / GitLab / Jira) is wired,
  //      pointing at the oldest open issue so the user can test
  //      immediately. Mirrors the same heuristic as `isTrackerMcp` in
  //      `lib/constants.ts`.
  const presetAppliedRef = useRef(false);
  const [pluginsLoaded, setPluginsLoaded] = useState(false);
  useEffect(() => {
    if (presetAppliedRef.current || editWorkflow || !initialPresetId) return;
    // Wait for the plugins fetch to settle (one tick after mcpsApi.overview
    // resolves) so the tracker-MCP lookup is deterministic. Without this
    // guard, applying on mount races the plugins promise and the fetch_issue
    // transform silently no-ops on first render.
    if (!pluginsLoaded) return;

    const preset = buildV07Presets(t).find(p => p.id === initialPresetId);
    if (!preset) return;
    presetAppliedRef.current = true;

    // Pre-fill fetch_issue with the project's tracker MCP if available.
    // Precedence (most specific → most generic):
    //   1. `repo_url` hint  — github.com → mcp-github, gitlab.com → mcp-gitlab.
    //      This is the strongest signal: the user's project ACTUALLY lives
    //      on this host, so we pick the matching tracker even if Jira is
    //      also wired globally.
    //   2. Project-scoped plugin attachment (`!is_global` and project_ids
    //      includes this project).
    //   3. Global plugin (matches any project).
    // Without (1), a globally-wired Jira shadows a project-specific
    // GitHub config because both match the "actively wired" filter.
    const TRACKER_PLUGINS = ['mcp-github', 'mcp-gitlab', 'mcp-jira', 'mcp-atlassian'];
    const linkedProjectRepoUrl = initialProjectId
      ? projects.find(p => p.id === initialProjectId)?.repo_url ?? null
      : null;
    const repoHintedSlug = inferTrackerSlugFromRepoUrl(linkedProjectRepoUrl);

    // Both `ticket-to-pr` and 0.8.3's `feasibility-autopilot` share
    // the JsonData → ApiCall upgrade path: the first step seeds
    // ticket fixture data, and when a tracker plugin (Jira/GitHub/
    // GitLab) is wired for the project we swap it for a real fetch.
    // The transform body below assumes the step is named `fetch_issue`
    // in both presets — keep that naming consistent.
    const candidatePlugins = (preset.id === 'ticket-to-pr' || preset.id === 'feasibility-autopilot')
      ? availableApiPlugins.filter(p =>
          TRACKER_PLUGINS.includes(p.server.id)
          && (!initialProjectId
              || p.config.is_global
              || p.config.project_ids.includes(initialProjectId)),
        )
      : [];

    // Rank: (a) repo-hint match wins outright; otherwise prefer
    // project-scoped over global; ties broken by TRACKER_PLUGINS order.
    const trackerPlugin = candidatePlugins.length === 0 ? undefined :
      [...candidatePlugins].sort((a, b) => {
        const aHint = a.server.id === repoHintedSlug ? -100 : 0;
        const bHint = b.server.id === repoHintedSlug ? -100 : 0;
        if (aHint !== bHint) return aHint - bHint;
        const aScope = (initialProjectId && a.config.project_ids.includes(initialProjectId)) ? -10 : 0;
        const bScope = (initialProjectId && b.config.project_ids.includes(initialProjectId)) ? -10 : 0;
        if (aScope !== bScope) return aScope - bScope;
        return TRACKER_PLUGINS.indexOf(a.server.id) - TRACKER_PLUGINS.indexOf(b.server.id);
      })[0];

    const transformedSteps = preset.steps.map((s, idx) => {
      if (idx !== 0 || !trackerPlugin || s.name !== 'fetch_issue') return s;
      const slug = trackerPlugin.server.id;
      const linkedProject = initialProjectId
        ? projects.find(p => p.id === initialProjectId)
        : undefined;
      const parsed = parseRepoUrl(linkedProject?.repo_url);
      const req = buildOldestIssueRequest(slug, parsed);
      if (!req) return s;
      return {
        ...withOptionalField(s, 'api_path_params', req.path_params),
        step_type: { type: 'ApiCall' } as WorkflowStep['step_type'],
        api_plugin_slug: slug,
        api_config_id: trackerPlugin.config.id,
        api_endpoint_path: req.endpoint,
        api_method: 'GET',
        api_query: req.query,
        api_extract: {
          path: req.extract_path,
          fallback: null,
          fail_on_empty: false,
        },
        // Drop the JsonData fixture body — leaving it around is harmless
        // (the executor ignores it for ApiCall steps) but confuses the UI.
        json_data_payload: null,
      };
    });

    setSteps(transformedSteps);
    if (preset.onFailure) setOnFailureSteps(preset.onFailure);
    if (preset.childWorkflows) setPendingChildWorkflows(preset.childWorkflows);
    if (preset.execAllowlist) setExecAllowlist(preset.execAllowlist);
    setRequireIsolation(!!preset.requireIsolation);
    setMainTreeReadOnly(false);
    if (preset.variables) setWfVariables(preset.variables);
    if (initialProjectId && projects.some(p => p.id === initialProjectId)) {
      setProjectId(initialProjectId);
    }
    if (!name) setName(t(preset.titleKey));

    // Land the user on the Steps page in Advanced mode so the full
    // pipeline is visible.
    setWizardMode('advanced');
    setWizardStep(2);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialPresetId, initialProjectId, pluginsLoaded]);
  // KT-2325 — when the form was last pressed: a focus right after follows the pointer,
  // unless a key was pressed since (Shift+Tab right after a tap).
  const contentPressedAtRef = useRef(Number.NEGATIVE_INFINITY);
  // 0.7.0 Phase 5b — ref so the Exec form's "Configure now" button can
  // jump to the Config tab AND focus the allowlist input. Without focus
  // the user lands on a tab full of forms and has to hunt for "Allowlist
  // Exec" — defeats the purpose of the actionable warning.
  const execAllowlistInputRef = useRef<HTMLInputElement>(null);
  const goToAllowlistConfig = () => {
    setWizardStep(3); // Config tab in advanced mode
    // Wait one paint for the Config tab to mount before focusing.
    requestAnimationFrame(() => {
      execAllowlistInputRef.current?.focus();
      execAllowlistInputRef.current?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    });
  };
  const [saving, setSaving] = useState(false);
  // Race-free guard, cf QuickPromptForm. Without this, a fast double-
  // click on Create/Save would `workflowsApi.create` (or `update`) twice.
  const savingRef = useRef(false);
  // 0.7+ — Save error surfacé en bandeau rouge sous le bouton Create.
  // Avant : seul `console.warn` capturait les rejets backend, l'utilisateur
  // cliquait sans rien voir = bug "dead button". Le validator backend rend
  // souvent des messages déjà actionnables (ex: "L'étape X est en
  // FreeText, passe-la en Structured"), inutile de les masquer.
  const [saveError, setSaveError] = useState<string | ApiRequestError | null>(null);
  const saveDetail = refusalDetail(saveError);
  const saveMessage = saveError instanceof ApiRequestError
    ? localizedRefusalSummary(saveError, t, tp, locale) : saveError;
  const [availableSkills, setAvailableSkills] = useState<Skill[]>([]);
  const [usedSkills, setUsedSkills] = useState<ProjectUsedSkill[]>([]);
  // Another project's skill is never offered; one already picked stays visible so it can be removed.
  // A run reads the project's repository skills from its default branch.
  const offeredSkills = useMemo(
    () => [
      ...availableSkills.filter(skill => offeredToProject(skill, projectId || null)),
      ...(projectId ? repositorySkillsOf(usedSkills, projectId) : []),
    ],
    [availableSkills, usedSkills, projectId],
  );
  const [availableProfiles, setAvailableProfiles] = useState<AgentProfile[]>([]);
  const [availableDirectives, setAvailableDirectives] = useState<Directive[]>([]);
  const [availableQuickPrompts, setAvailableQuickPrompts] = useState<QuickPrompt[]>([]);
  const shadowLoadNames = useMemo(() => ({ quickPrompts: availableQuickPrompts, skills: availableSkills }), [availableQuickPrompts, availableSkills]);
  const [availableQuickApis, setAvailableQuickApis] = useState<QuickApi[]>([]);
  const [quickApisLoaded, setQuickApisLoaded] = useState(false);
  const [availableQuickExecs, setAvailableQuickExecs] = useState<QuickExec[]>([]);
  // 2026-06-11 (Phase 1c) — other workflows, for the SubWorkflow step picker.
  const [availableWorkflows, setAvailableWorkflows] = useState<WorkflowSummary[]>([]);
  const [availablePages, setAvailablePages] = useState<LivePage[]>([]);
  // A ref may name an object that is global or in this workflow's project.
  const refOptions = useMemo<RefOptions>(() => {
    const inScope = (owner: string | null | undefined) => !owner || owner === (projectId || null);
    const of = <T extends { id: string; project_id?: string | null }>(items: T[], label: (item: T) => string) =>
      items.filter(item => inScope(item.project_id)).map(item => ({ id: item.id, label: label(item) }));
    return {
      page: of(availablePages, page => page.title),
      workflow: of(availableWorkflows, workflow => workflow.name),
      quick_prompt: of(availableQuickPrompts, prompt => prompt.name),
      quick_api: of(availableQuickApis, api => api.name),
      quick_exec: of(availableQuickExecs, exec => exec.name),
      skill: of(availableSkills, skill => skill.name),
    };
  }, [availablePages, availableWorkflows, availableQuickPrompts, availableQuickApis, availableQuickExecs, availableSkills, projectId]);
  const [pageDraftTitles, setPageDraftTitles] = useState<Record<number, string>>({});
  const [pageCreatingIndex, setPageCreatingIndex] = useState<number | null>(null);
  const [pageImportIndex, setPageImportIndex] = useState<number | null>(null);
  const closePageImport = useCallback(() => setPageImportIndex(null), []);
  const [transformPreviewSamples, setTransformPreviewSamples] = useState<Record<number, string>>({});
  const [transformPreviewResults, setTransformPreviewResults] = useState<Record<number, { value: unknown | null; error: string | null }>>({});
  const [transformPreviewingIndex, setTransformPreviewingIndex] = useState<number | null>(null);
  const [collectPreviewResults, setCollectPreviewResults] = useState<Record<number, TestApiCallResponse>>({});
  const [collectPreviewingIndex, setCollectPreviewingIndex] = useState<number | null>(null);
  const collectPreviewingRef = useRef<number | null>(null);
  const transformPreviewTimersRef = useRef<Record<number, number>>({});
  const transformPreviewRequestSeqRef = useRef<Record<number, number>>({});
  // API plugins available on the project — filtered to those with `api_spec != null`
  // and a matching config. Consumed by ApiCallStepCard's plugin picker.
  const [availableApiPlugins, setAvailableApiPlugins] = useState<ApiPluginOption[]>([]);
  const promptTextareaRefs = useRef<Record<number, HTMLTextAreaElement | null>>({});

  /** Insert text at cursor position in the prompt textarea of step `stepIndex` */
  const insertVarAtCursor = (stepIndex: number, text: string) => {
    const el = promptTextareaRefs.current[stepIndex];
    if (!el) return;
    const start = el.selectionStart ?? el.value.length;
    const end = el.selectionEnd ?? start;
    const before = el.value.slice(0, start);
    const after = el.value.slice(end);
    const newValue = before + text + after;
    updateStep(stepIndex, { prompt_template: newValue });
    // Restore cursor position after React re-render
    requestAnimationFrame(() => {
      el.focus();
      const pos = start + text.length;
      el.setSelectionRange(pos, pos);
    });
  };

  /** B3 (0.7.0 UX pass) — append a multi-line instruction block at the
   *  end of a prompt (rather than at cursor). Used by the "écrire STATE"
   *  chip: the instruction belongs at the *end* of the agent's prompt
   *  ("À la fin, écris ---STATE:...---"), not wherever the user happens
   *  to be typing. Adds a leading blank line so the instruction stands
   *  out from whatever the user already wrote. */
  const appendPromptBlock = (stepIndex: number, block: string) => {
    const cur = steps[stepIndex]?.prompt_template ?? '';
    const sep = cur.endsWith('\n\n') ? '' : (cur.endsWith('\n') || cur === '') ? '\n' : '\n\n';
    updateStep(stepIndex, { prompt_template: cur + sep + block });
    // Focus the textarea at the end so the user sees what was inserted.
    requestAnimationFrame(() => {
      const el = promptTextareaRefs.current[stepIndex];
      if (!el) return;
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
      el.scrollTop = el.scrollHeight;
    });
  };

  // Workflow suggestions from MCP introspection (fed into the unified
  // QuickStart picker — no longer surfaced via its own toggle).
  const [suggestions, setSuggestions] = useState<WorkflowSuggestion[]>([]);
  const [suggestionsLoading, setSuggestionsLoading] = useState(false);

  useEffect(() => {
    const refetchProfiles = () => profilesApi.list()
      .then(setAvailableProfiles)
      .catch(e => console.warn('Failed to load profiles:', e));
    skillsApi.list().then(setAvailableSkills).catch(e => console.warn('Failed to load skills:', e));
    projectsApi.usedSkills().then(setUsedSkills).catch(e => console.warn('Failed to load repository skills:', e));
    refetchProfiles();
    directivesApi.list().then(setAvailableDirectives).catch(e => console.warn('Failed to load directives:', e));
    quickPromptsApi.list().then(setAvailableQuickPrompts).catch(e => console.warn('Failed to load quick prompts:', e));
    quickApisApi.list().then(items => {
      setAvailableQuickApis(items);
      setQuickApisLoaded(true);
    }).catch(e => console.warn('Failed to load quick apis:', e));
    quickExecsApi.list().then(setAvailableQuickExecs).catch(e => console.warn('Failed to load quick execs:', e));
    workflowsApi.list().then(setAvailableWorkflows).catch(e => console.warn('Failed to load workflows:', e));
    pagesApi.list().then(setAvailablePages).catch(e => console.warn('Failed to load Pages:', e));
    // Load API plugins once at mount — the list is refreshed if the user
    // comes back to the wizard, cheap call + rare delta.
    mcpsApi.overview()
      .then(overview => {
        const options: ApiPluginOption[] = [];
        for (const config of overview.configs) {
          const server = overview.servers.find(s => s.id === config.server_id);
          if (!server || !server.api_spec) continue;
          // Project scope: the wizard's `projectId` may change, so we
          // keep all configs and filter per-step-render if needed. For
          // MVP, include global configs + configs bound to any project.
          options.push({ server, config });
        }
        setAvailableApiPlugins(options);
      })
      .catch(e => console.warn('Failed to load API plugins:', e))
      .finally(() => setPluginsLoaded(true));
    window.addEventListener('kronn:profiles-changed', refetchProfiles);
    return () => window.removeEventListener('kronn:profiles-changed', refetchProfiles);
  }, []);

  // Fetch suggestions when project changes
  useEffect(() => {
    if (!projectId) { setSuggestions([]); return; }
    setSuggestionsLoading(true);
    workflowsApi.suggestions(projectId)
      .then(setSuggestions)
      .catch(() => setSuggestions([]))
      .finally(() => setSuggestionsLoading(false));
  }, [projectId]);

  const applySuggestion = (s: WorkflowSuggestion) => {
    setName(s.title);
    setSteps(s.steps);
    setTriggerType(s.trigger.type);
    if (s.trigger.type === 'Watch') setWatchDraft(watchDraftFrom(s.trigger));
    if (s.trigger.type === 'Cron') {
      setCronTimezone(s.trigger.timezone ?? '');
      const parsed = parseCronExpr(s.trigger.schedule);
      setCronEvery(parsed.every);
      setCronUnit(parsed.unit);
      setCronAt(parsed.at);
      setCronWeekdays(parsed.weekdays);
      setCronRaw(parsed.raw ?? '');
    }
    // Multi-step or advanced suggestions → force advanced mode
    if (s.steps.length > 1 || s.complexity === 'advanced') {
      setWizardMode('advanced');
      setWizardStep(2); // Jump to Steps
    } else {
      setWizardStep(isSimple ? 1 : 2); // Jump to Task (simple) or Steps (advanced)
    }
  };

  /** Load a starter template (désagentification aha moment). Picks the
   *  first matching config_id from `availableApiPlugins` for the template's
   *  primary plugin — user can still re-select in the wizard after. */
  const applyStarterTemplate = (template: StarterTemplate) => {
    const match = availableApiPlugins.find(p => p.server.id === template.primary_plugin_slug);
    const steps = cloneTemplateSteps(template, match?.config.id ?? null);
    setName(template.title);
    setSteps(steps);
    setTriggerType('Manual');
    setWizardMode('advanced');
    setWizardStep(2); // Jump straight to Steps so the user sees the chain.
  };

  /** 0.8.5 — unified entry point for the QuickStart picker.
   *  Branches on the payload kind to delegate to the existing apply
   *  functions / inline setters — keeps the three native shapes intact
   *  while presenting one consistent UI. */
  const applyQuickStart = (entry: UnifiedQuickStart) => {
    switch (entry.payload.kind) {
      case 'starter':
        applyStarterTemplate(entry.payload.template);
        break;
      case 'project-suggestion':
        applySuggestion(entry.payload.suggestion);
        break;
      case 'preset': {
        // Mirrors the previous inline preset-card click handler:
        // steps + on-failure + exec-allowlist + variables. Does NOT
        // set the name — a preset is project-agnostic, the user
        // names it. Jump to advanced step 2 so the user sees the
        // applied chain immediately (same behaviour as starters).
        const p = entry.payload.preset;
        setSteps(p.steps);
        if (p.onFailure) setOnFailureSteps(p.onFailure);
        if (p.execAllowlist) setExecAllowlist(p.execAllowlist);
        // 2026-06-11 — decomposed presets (ticket-to-pr, feasibility-autopilot)
        // ship child workflows; without this the parent's `@bundle:` SubWorkflow
        // ref would be unresolved at save (bundle 400). Mirror of the deep-link
        // preset-apply effect above.
        setPendingChildWorkflows(p.childWorkflows ?? []);
        setRequireIsolation(!!p.requireIsolation);
        setMainTreeReadOnly(false);
        if (p.variables) setWfVariables(p.variables);
        setWizardMode('advanced');
        setWizardStep(2);
        break;
      }
    }
  };

  /** Build a fresh blank step — calls the exported pure builder below
   *  so unit tests can pin the default-tier semantic without spinning
   *  up the whole wizard. */
  const blankStep = (existingCount: number): WorkflowStep =>
    buildBlankStep(existingCount, defaultModelTier);

  const addStep = () => setSteps([...steps, blankStep(steps.length)]);

  /** 0.6.0 UX pass — insert a blank step at `at`. The user can then drop
   *  a step before the first one (`at = 0`), between two existing steps,
   *  or after the last (`at = steps.length`, equivalent to addStep).
   *  Subsequent step `Goto` references stay valid because they're keyed
   *  by step name, not index. */
  const insertStep = (at: number) => {
    const fresh = blankStep(steps.length);
    setSteps([...steps.slice(0, at), fresh, ...steps.slice(at)]);
  };

  const insertDataPipelineStep = (sourceIndex: number, type: 'TransformData' | 'PublishPageData') => {
    const source = steps[sourceIndex];
    if (!source) return;
    const next = steps[sourceIndex + 1];
    if (next?.step_type?.type === type) {
      setFocusedStepIndex(sourceIndex + 1);
      requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-wizard-step-index="${sourceIndex + 1}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'center' }));
      return;
    }
    const baseName = type === 'TransformData' ? 'transform-data' : 'update-page';
    const usedNames = new Set(steps.map(item => item.name));
    let name = baseName;
    let suffix = 2;
    while (usedNames.has(name)) name = `${baseName}-${suffix++}`;
    const typedSource = `steps.${source.name}.data`;
    const inserted: WorkflowStep = type === 'TransformData'
      ? {
          ...buildBlankStep(steps.length, defaultModelTier),
          name,
          step_type: { type: 'TransformData' },
          transform_data: { input_from: typedSource, fields: [] },
        }
      : {
          ...buildBlankStep(steps.length, defaultModelTier),
          name,
          step_type: { type: 'PublishPageData' },
          page_publish: {
            page_id: '',
            writes: [{ dataset: 'summary', operation: 'replace', value_from: typedSource, observed_at: null, dedupe_key: null, key_field: null }],
          },
        };
    setSteps(current => [...current.slice(0, sourceIndex + 1), inserted, ...current.slice(sourceIndex + 1)]);
    setFocusedStepIndex(sourceIndex + 1);
    requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-wizard-step-index="${sourceIndex + 1}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'center' }));
  };

  /** 0.6.0 UX pass — move a step up or down by 1 position. No-op at the
   *  edges. Same `Goto`-by-name immunity as insertStep. */
  const moveStep = (idx: number, direction: -1 | 1) => {
    const target = idx + direction;
    if (target < 0 || target >= steps.length) return;
    setSteps(prev => {
      const copy = [...prev];
      [copy[idx], copy[target]] = [copy[target], copy[idx]];
      return copy;
    });
  };

  const editStep = (idx: number, edit: (step: WorkflowStep) => WorkflowStep) =>
    setSteps(steps.map((step, i) => i === idx ? edit(step) : step));

  const updateStep = (idx: number, patch: Partial<WorkflowStep>) => {
    if (patch.name !== undefined && steps[idx]) followStepRename(steps[idx].name, patch.name);
    editStep(idx, step => ({ ...step, ...patch }));
  };

  /** The step name when its field took the focus: a rename reaches the Gates
   *  only once typed out, so a name passed through on the way (`develop` →
   *  `dev` → `deploy`) never captures another step's target. */
  const nameAtFocusRef = useRef<{ idx: number; name: string } | null>(null);
  const commitStepRename = (idx: number) => {
    const from = nameAtFocusRef.current?.idx === idx ? nameAtFocusRef.current.name : null;
    nameAtFocusRef.current = null;
    const to = steps[idx]?.name;
    if (from === null || to === undefined || from === to) return;
    const others = steps.filter((_, i) => i !== idx).map(s => s.name);
    // A name already taken is refused: the step gets back the name it had on
    // focus, so no Gate target can later be read as the other step's.
    if (others.includes(to)) {
      followStepRename(to, from);
      setSteps(steps.map((s, i) => (i === idx ? { ...s, name: from } : s)));
      return;
    }
    // A step that shared its old name (a loaded duplicate) leaves the Gates as they are.
    if (others.includes(from)) return;
    // A Gate keeps sending the run back to a renamed step.
    setSteps(steps.map(s => gateTargetsAfterStepChange(s, from, to)));
  };

  /** KT-1696 — a change from the shadow sub-rows: the step's shadows, and its merge when the change moves it. */
  const applyShadowEdit = (idx: number, edit: ShadowEdit) =>
    editStep(idx, step => {
      const next = { ...step, shadows: edit.shadows };
      return edit.merge === undefined ? next : withOptionalField(next, 'shadow_merge', edit.merge ?? undefined);
    });
  /** KT-1710 — the rows' « Settings »: the step's detailed shadow settings, opened and in view. */
  const openShadowSettings = (idx: number) => {
    setExpandedStepAdvanced(idx);
    setShadowFocusStep(idx);
  };

  const createStarterPage = async (idx: number) => {
    const title = (pageDraftTitles[idx] ?? '').trim();
    if (!title || pageCreatingIndex !== null) return;
    setPageCreatingIndex(idx);
    try {
      const created = await pagesApi.create({
        title,
        project_id: projectId || null,
        html: LIVE_PAGE_STARTER_HTML,
        created_by_agent: null,
        datasets: [
          { name: 'summary', kind: 'snapshot', initial: { status: 'mock', requests: 1240, errors: 3 }, max_points: null, max_age_days: null },
          { name: 'series', kind: 'time_series', initial: [{ value: 36 }, { value: 52 }, { value: 44 }, { value: 71 }, { value: 63 }], max_points: 2_000, max_age_days: 90 },
        ],
      });
      setAvailablePages(prev => [created, ...prev.filter(page => page.id !== created.id)]);
      window.dispatchEvent(new Event('kronn:pages-activated'));
      const source = idx > 0 ? `steps.${steps[idx - 1].name}.data` : 'trigger';
      updateStep(idx, {
        page_publish: {
          page_id: created.id,
          writes: [{
            dataset: 'summary',
            operation: 'replace',
            value_from: source,
            observed_at: null,
            dedupe_key: null,
            key_field: null,
          }],
        },
      });
      setPageDraftTitles(prev => ({ ...prev, [idx]: '' }));
    } catch (cause) {
      setSaveError(userError(cause));
    } finally {
      setPageCreatingIndex(null);
    }
  };

  const previewTransformData = async (
    idx: number,
    sampleOverride?: JsonValue,
    fieldsOverride?: TransformDataField[],
  ) => {
    const config = steps[idx]?.transform_data;
    if (!config) return;
    let sample: JsonValue;
    if (sampleOverride !== undefined) {
      sample = sampleOverride;
    } else {
      try {
        sample = JSON.parse(transformPreviewSamples[idx] ?? '');
      } catch (cause) {
        setTransformPreviewResults(prev => ({ ...prev, [idx]: { value: null, error: userError(cause) } }));
        return;
      }
    }
    const requestSequence = (transformPreviewRequestSeqRef.current[idx] ?? 0) + 1;
    transformPreviewRequestSeqRef.current[idx] = requestSequence;
    setTransformPreviewingIndex(idx);
    try {
      const result = await workflowsApi.previewTransformData({ sample, fields: fieldsOverride ?? config.fields });
      if (transformPreviewRequestSeqRef.current[idx] === requestSequence) {
        setTransformPreviewResults(prev => ({ ...prev, [idx]: result }));
      }
    } catch (cause) {
      if (transformPreviewRequestSeqRef.current[idx] === requestSequence) {
        setTransformPreviewResults(prev => ({ ...prev, [idx]: { value: null, error: userError(cause) } }));
      }
    } finally {
      if (transformPreviewRequestSeqRef.current[idx] === requestSequence) {
        setTransformPreviewingIndex(null);
      }
    }
  };

  const scheduleTransformPreview = (idx: number, fields: TransformDataField[], sample?: JsonValue) => {
    const raw = sample === undefined ? transformPreviewSamples[idx] : JSON.stringify(sample);
    if (!raw?.trim() || fields.length === 0 || fields.some(field => !field.target.trim() || !field.source.trim())) return;
    const previousTimer = transformPreviewTimersRef.current[idx];
    if (previousTimer) window.clearTimeout(previousTimer);
    transformPreviewTimersRef.current[idx] = window.setTimeout(() => {
      delete transformPreviewTimersRef.current[idx];
      void previewTransformData(idx, sample, fields);
    }, 180);
  };

  const propagateCollectSample = (collectorIndex: number, data: JsonValue) => {
    const collectorName = steps[collectorIndex]?.name;
    if (!collectorName) return;
    const inputRef = `steps.${collectorName}.data`;
    const sample = JSON.stringify(data, null, 2);
    steps.forEach((candidate, candidateIndex) => {
      if (candidateIndex <= collectorIndex || candidate.step_type?.type !== 'TransformData') return;
      if (candidate.transform_data?.input_from !== inputRef) return;
      setTransformPreviewSamples(previous => ({ ...previous, [candidateIndex]: sample }));
      setTransformPreviewResults(previous => {
        const next = { ...previous };
        delete next[candidateIndex];
        return next;
      });
      if (candidate.transform_data.fields.length > 0) {
        scheduleTransformPreview(candidateIndex, candidate.transform_data.fields, data);
      }
    });
  };

  const testCollectApiData = async (idx: number): Promise<JsonValue | null> => {
    if (collectPreviewingRef.current !== null) return null;
    const step = steps[idx];
    if (!step) return null;
    collectPreviewingRef.current = idx;
    setCollectPreviewingIndex(idx);
    try {
      const result = await workflowsApi.testCollectApiData({
        step,
        project_id: projectId || null,
        exec_allowlist: execAllowlist,
      });
      setCollectPreviewResults(previous => ({ ...previous, [idx]: result }));
      const envelope = readCollectEnvelope(result);
      if (envelope) propagateCollectSample(idx, envelope.data);
      return envelope?.data ?? null;
    } catch (cause) {
      setCollectPreviewResults(previous => ({
        ...previous,
        [idx]: { success: false, duration_ms: 0, envelope: null, error: userError(cause) },
      }));
      return null;
    } finally {
      collectPreviewingRef.current = null;
      setCollectPreviewingIndex(null);
    }
  };

  const testPipelineToTransform = async (idx: number) => {
    const config = steps[idx]?.transform_data;
    if (!config) return;
    const match = config.input_from.match(/^steps\.([^.]+)\.data$/);
    const sourceIndex = match ? steps.findIndex(candidate => candidate.name === match[1]) : -1;
    let sample: JsonValue | undefined;
    if (sourceIndex >= 0 && steps[sourceIndex].step_type?.type === 'CollectApiData') {
      sample = (await testCollectApiData(sourceIndex)) ?? undefined;
    } else {
      try {
        sample = JSON.parse(transformPreviewSamples[idx] ?? '');
      } catch {
        sample = undefined;
      }
    }
    if (sample !== undefined && config.fields.length > 0) {
      await previewTransformData(idx, sample, config.fields);
    }
  };

  /** Switch a step to a new step_type, clearing fields that don't apply
   *  to the new type. Pre-fix the step-type buttons just merged the new
   *  step_type into the existing step, leaving Agent fields (prompt
   *  template, profile, skills, model tier) sitting next to the new
   *  type's fields — the wizard rendered both at once, which Tya's
   *  audit on 2026-05-09 flagged as "biggest UX hole". The user is
   *  also asked to confirm if they're about to lose configured
   *  Agent state (prompt template length > 0 OR a Quick Prompt is
   *  bound). For everything else (empty steps, switching JSON ↔ API),
   *  the swap is silent. Resolves true if the swap happened. */
  const swapStepType = async (idx: number, newType: string): Promise<boolean> => {
    const current = steps[idx];
    if (!current) return false;
    const currentType = current.step_type?.type ?? 'Agent';
    if (currentType === newType) return false;

    // Detect "user has invested in this step's content" — show a confirm.
    const hasAgentContent =
      currentType === 'Agent' &&
      ((current.prompt_template?.trim().length ?? 0) > 0
        || !!current.quick_prompt_id
        || (current.skill_ids?.length ?? 0) > 0
        || (current.profile_ids?.length ?? 0) > 0);
    const hasApiContent =
      (currentType === 'ApiCall' || currentType === 'BatchApiCall') &&
      (!!current.api_plugin_slug || !!current.api_endpoint_path);
    // JsonData / Notify / Gate / Exec all live on the StepType variant
    // itself rather than on flat WorkflowStep fields, so swapping out
    // the step_type effectively wipes their content. We treat the type
    // change as "always destructive" for those, but only prompt when
    // the variant has been customized — for now we conservatively prompt
    // whenever the user is leaving JsonData for a non-JsonData type.
    const hasJsonContent = currentType === 'JsonData'
      || currentType === 'Decide'
      || currentType === 'PublishPageData'
      || currentType === 'CollectApiData'
      || currentType === 'TransformData';

    if (hasAgentContent || hasApiContent || hasJsonContent) {
      const ok = await confirmAction({
        title: t('wiz.stepSwapConfirmTitle', stepTypeLabel(currentType, t), stepTypeLabel(newType, t)),
        message: t('wiz.stepSwapConfirmMessage'),
        confirmLabel: t('wiz.stepSwapConfirmAction'),
      });
      if (!ok) return false;
    }

    setSteps(prev => prev.map((s, i) => {
      if (i !== idx) return s;
      // Preserve only the fields that are universal across step types:
      // name, description, conditions/branching, on_failure, retries,
      // stall timeout. Drop everything else so the new type starts clean.
      const universal: Partial<WorkflowStep> = {
        name: s.name,
        ...(s.description !== undefined && { description: s.description }),
        ...(s.on_result !== undefined && { on_result: s.on_result }),
        ...(s.on_timeout !== undefined && { on_timeout: s.on_timeout }),
        ...(s.retry !== undefined && { retry: s.retry }),
        ...(s.stall_timeout_secs !== undefined && { stall_timeout_secs: s.stall_timeout_secs }),
        // Only Agent and Exec steps take a maximum duration: the server
        // refuses it on any other type, so it goes with the old type.
        ...(MAX_DURATION_TYPES.includes(newType)
          ? s.max_duration_secs !== undefined && { max_duration_secs: s.max_duration_secs }
          : { max_duration_secs: null }),
        ...(s.delay_after_secs !== undefined && { delay_after_secs: s.delay_after_secs }),
        ...(s.external_effect !== undefined && { external_effect: s.external_effect }),
        mode: s.mode,
        step_type: { type: newType } as WorkflowStep['step_type'],
      };
      // SubWorkflow ↔ TriggerWorkflow keep their target and variable mapping.
      const childLaunch = ['SubWorkflow', 'TriggerWorkflow'];
      if (childLaunch.includes(currentType) && childLaunch.includes(newType)) {
        if (s.sub_workflow_id !== undefined) universal.sub_workflow_id = s.sub_workflow_id;
        if (s.sub_workflow_variables !== undefined) universal.sub_workflow_variables = s.sub_workflow_variables;
      }
      // Keep `agent` field present (the type allows AgentType only) — the
      // backend ignores it for non-Agent steps but the model field is
      // non-nullable. Mirror the default the form uses on new steps.
      //
      // 0.8.6 — seed type-specific defaults so the destination renderer
      // doesn't crash on undefined fields it expects (e.g. Agent's
      // `prompt_template.trim()`). Without this, swapping Agent → other
      // → Agent left `prompt_template` undefined → render crash. Adding
      // the empty defaults here keeps optional-chaining at the UI level
      // a defense-in-depth measure rather than the sole guard.
      const typeDefaults: Partial<WorkflowStep> = newType === 'Agent'
        ? { prompt_template: '' }
        : newType === 'PublishPageData'
          ? { page_publish: { page_id: '', writes: [] } }
          : newType === 'CollectApiData'
            ? { collect_api_data: { sources: [], concurrent_limit: 5 } }
            : newType === 'TransformData'
              ? { transform_data: { input_from: idx > 0 ? `steps.${steps[idx - 1]?.name}.data` : '', fields: [] } }
              : newType === 'Decide'
                ? { decide: blankDecideConfig() }
          : {};
      return { ...universal, ...typeDefaults, agent: s.agent } as WorkflowStep;
    }));
    return true;
  };

  // Switch a step to BatchQuickPrompt and pre-configure the upstream step
  // to actually feed it: Structured output (so `batch_items_from` can read
  // `{{steps.X.data}}`) + reasoning_effort=low (so the producer doesn't
  // burn tokens on narration the batch never reads).
  // Existing user overrides on `reasoning_effort` are preserved.
  const selectBatchQpStepType = async (idx: number) => {
    // Use the shared `swapStepType` first to clear non-shared Agent/ApiCall
    // fields cleanly (and prompt for confirm if user content would be lost).
    // If the swap was rejected (user clicked Cancel), bail without patching
    // the predecessor.
    const swapped = await swapStepType(idx, 'BatchQuickPrompt');
    if (!swapped) return;
    // Now patch the immediate predecessor to feed the batch — Structured
    // output (so `batch_items_from` can read `{{steps.X.data}}`) +
    // reasoning_effort=low (so the producer doesn't burn tokens on
    // narration the batch never reads). Existing user overrides preserved.
    setSteps(prev => prev.map((s, i) => {
      if (i === idx - 1 && s.step_type?.type !== 'BatchQuickPrompt' && s.step_type?.type !== 'Notify') {
        const needsStructured = !s.output_format || s.output_format.type !== 'Structured';
        const needsLowEffort = !s.agent_settings?.reasoning_effort;
        if (!needsStructured && !needsLowEffort) return s;
        return {
          ...s,
          output_format: needsStructured ? { type: 'Structured' } : s.output_format,
          ...(needsLowEffort && { agent_settings: { ...s.agent_settings, reasoning_effort: 'low' } }),
        };
      }
      return s;
    }));
  };

  const removeStep = (idx: number) => {
    if (steps.length <= 1) return;
    const removed = steps[idx]?.name;
    // A Gate drops a removed step from its targets, or the save is refused.
    setSteps(steps.filter((_, i) => i !== idx).map(s => (removed ? gateTargetsAfterStepChange(s, removed, null) : s)));
    setFocusedStepIndex(current => {
      if (current > idx) return current - 1;
      if (current === idx) return Math.min(idx, steps.length - 2);
      return current;
    });
  };

  // --- on_result helpers ---
  const addCondition = (stepIdx: number) => {
    const step = steps[stepIdx];
    const conditions: StepConditionRule[] = [...(step.on_result ?? []), { contains: '', action: { type: 'Stop' } }];
    updateStep(stepIdx, { on_result: conditions });
  };

  const updateCondition = (stepIdx: number, condIdx: number, patch: Partial<StepConditionRule>) => {
    const step = steps[stepIdx];
    const conditions = (step.on_result ?? []).map((c, i) => i === condIdx ? { ...c, ...patch } : c);
    updateStep(stepIdx, { on_result: conditions });
  };

  const removeCondition = (stepIdx: number, condIdx: number) => {
    const step = steps[stepIdx];
    updateStep(stepIdx, { on_result: (step.on_result ?? []).filter((_, i) => i !== condIdx) });
  };

  const buildTrigger = (): WorkflowTrigger => {
    switch (triggerType) {
      case 'Cron': return buildCronTrigger(buildCronExpr(), cronTimezone);
      case 'Watch': return buildWatchTrigger(watchDraft);
      case 'Tracker': return {
        type: 'Tracker',
        source: { type: 'GitHub', owner: trackerOwner, repo: trackerRepo },
        query: '',
        labels: trackerLabels.split(',').map(l => l.trim()).filter(Boolean),
        interval: trackerInterval,
      };
      case 'Manual': return { type: 'Manual' };
    }
  };

  const buildWorkspaceConfig = (): WorkspaceConfig | null => {
    const hasHooks = wsHookAfterCreate || wsHookBeforeRun || wsHookAfterRun || wsHookBeforeRemove;
    // Emit a config when there are hooks OR isolation is required — otherwise a
    // code-pushing preset's require_isolation would be dropped (null config).
    if (!hasHooks && !requireIsolation && !mainTreeReadOnly) return null;
    // A starting point only means something for an isolated run.
    const trimmedBaseRef = requireIsolation ? baseRef.trim() : '';
    return {
      hooks: {
        after_create: wsHookAfterCreate || null,
        before_run: wsHookBeforeRun || null,
        after_run: wsHookAfterRun || null,
        before_remove: wsHookBeforeRemove || null,
      },
      require_isolation: requireIsolation,
      main_tree_read_only: mainTreeReadOnly,
      ...(trimmedBaseRef ? { base_ref: trimmedBaseRef } : {}),
    };
  };

  const ownWorktree = requestsRunWorktree(buildWorkspaceConfig());

  const handleSave = async (): Promise<boolean> => {
    if (savingRef.current) return false;
    savingRef.current = true;
    setSaving(true);
    setSaveError(null);
    try {
      const trigger = buildTrigger();
      const wsConfig = buildWorkspaceConfig();
      const concurrency = concurrencyLimit ? parseInt(concurrencyLimit) : undefined;
      const trimmedConcurrencyKey = concurrencyKey.trim();

      let savedId: string;
      if (isEdit && editWorkflow) {
        savedId = editWorkflow.id;
        await workflowsApi.update(editWorkflow.id, {
          name,
          project_id: projectId || null,
          trigger,
          steps,
          actions: [],
          // Always sent: an all-cleared panel must replace the stored settings.
          safety,
          ...(wsConfig && { workspace_config: wsConfig }),
          concurrency_limit: concurrency ?? null,
          concurrency_key: trimmedConcurrencyKey || null,
          guards,
          retention,
          on_failure: onFailureSteps,
          exec_allowlist: execAllowlist,
          variables: wfVariables,
          project_scope: projectScope,
          refs,
        });
      } else {
        const req: CreateWorkflowRequest = {
          name,
          project_id: projectId || null,
          trigger,
          steps,
          actions: [],
          safety,
          ...(wsConfig && { workspace_config: wsConfig }),
          ...(concurrency !== undefined && { concurrency_limit: concurrency }),
          ...(trimmedConcurrencyKey && { concurrency_key: trimmedConcurrencyKey }),
          ...(guards && { guards }),
          ...(retention && { retention }),
          on_failure: onFailureSteps,
          exec_allowlist: execAllowlist,
          variables: wfVariables,
          ...(projectScope && { project_scope: projectScope }),
          refs,
        };
        let created: Workflow | null = null;
        let createdId: string;
        if (pendingChildWorkflows.length > 0) {
          // Decomposed preset: create children first (they inherit the
          // parent's project_id server-side), then the parent whose
          // `sub_workflow_id: "@bundle:<id>"` is substituted. Atomic.
          const bundle = await workflowsApi.createHumanBundle({
            quick_prompts: [],
            quick_apis: [],
            custom_apis: [],
            child_workflows: pendingChildWorkflows.map(cw => ({
              bundle_id: cw.bundleId,
              name: cw.name,
              project_id: projectId || null,
              trigger: { type: 'Manual' },
              steps: cw.steps,
              actions: [],
              exec_allowlist: cw.execAllowlist ?? [],
            })),
            workflow: req,
          });
          createdId = bundle.workflow.id;
        } else {
          created = await workflowsApi.create(req);
          createdId = created.id;
        }
        savedId = createdId;
        if (assistantDrafts.size > 0) {
          // A saved step is known by its durable id, which survives renames.
          const saved = created ?? await workflowsApi.get(createdId).catch(() => null);
          // Without the saved step's id the conversation stays owed, never filed
          // under its name: the step lists it and resuming it there attaches it.
          await assistantDrafts.attach(createdId, undefined, savedStepKey(saved))
            .catch(e => console.warn('Assistant conversations not attached:', e));
        }
      }
      onDone(savedId);
      return true;
    } catch (e) {
      // A declined code saved nothing: the wizard stays as it is, with no error.
      if (isStrongDeclined(e)) return false;
      console.warn('Workflow action failed:', e);
      // A save refusal is worded for the person: shown whole (a wrapper refusal
      // names « the timeout field », which userError reads as a network timeout).
      setSaveError(e instanceof ApiRequestError && e.code ? e : refusalMessage(e, t('wiz.saveError')));
      return false;
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const WIZARD_STEPS_ADVANCED = [t('wiz.infos'), t('wiz.trigger'), t('wiz.steps'), t('wiz.config'), t('wiz.summary')];
  const WIZARD_STEPS_SIMPLE = [t('wiz.infos'), t('wiz.task'), t('wiz.summary')];
  const WIZARD_STEPS = isSimple ? WIZARD_STEPS_SIMPLE : WIZARD_STEPS_ADVANCED;
  const lastStep = WIZARD_STEPS.length - 1;
  const saveDisabled = saving || !name || steps.some(isWorkflowStepIncomplete);
  const form = useDirtyForm({
    current: {
      name, projectId, projectScope, triggerType, cronTimezone, watchDraft, cronEvery, cronUnit, cronAt, cronWeekdays, cronRaw,
      trackerOwner, trackerRepo, trackerLabels, trackerInterval, safety,
      hooks: [wsHookAfterCreate, wsHookBeforeRun, wsHookAfterRun, wsHookBeforeRemove],
      concurrencyLimit, concurrencyKey, guards, retention, refs, steps, onFailureSteps, execAllowlist,
      requireIsolation, mainTreeReadOnly, baseRef, wfVariables, pendingChildWorkflows,
    },
    save: !saveDisabled && (isEdit || wizardStep === lastStep) ? handleSave : undefined,
  });
  // Simple mode's one step is an Agent step: without a prompt it has nothing to run.
  const simpleTaskStep = isSimple && wizardStep === 1 && steps[0] && (!steps[0].step_type || steps[0].step_type.type === 'Agent')
    ? steps[0] : undefined;
  const simplePromptError = promptRefused && !!simpleTaskStep && agentPromptMissing(simpleTaskStep);
  const goNext = () => {
    if (simpleTaskStep && agentPromptMissing(simpleTaskStep)) {
      setPromptRefused(true);
      document.getElementById('wf-simple-prompt')?.focus();
      return;
    }
    setWizardStep(wizardStep + 1);
  };
  // A message names a step by the name its author gave it, else by its position (the Task page in simple mode).
  const stepDisplayName = (step: WorkflowStep, index: number) => {
    if (!isDefaultStepName(step.name)) return step.name;
    return isSimple ? t('wiz.task') : t('wiz.stepPosition', index + 1);
  };
  // KT-2323 — a step whose agent cannot start is flagged; saving stays open, the launch is refused.
  const agentBlocks = stepAgentBlocks(steps, availableQuickPrompts, agentStates);
  const agentBlockReason = (block: StepAgentBlock) => agentBlockText(t, block.agent, block.block);
  const manageAgentsLink = (
    <AppLink className="kr-inline-link" to={settingsSectionPath(AGENT_SETTINGS_ANCHOR)}
      onNavigate={onNavigateSettingsAnchor ? () => onNavigateSettingsAnchor(AGENT_SETTINGS_ANCHOR) : undefined}
    >{t('agentLaunch.manage')}</AppLink>
  );
  const renderAgentBlocks = (index: number) => agentBlocks.filter(block => block.index === index).map(block => (
    <div key={`${block.index}-${block.reviewer}`} className="wf-restricted-warning" data-testid={`wf-wiz-agent-unavailable-${index}`}>
      <AlertTriangle size={12} aria-hidden="true" />
      <span>{t('agentLaunch.wizardStep', block.reviewer ? t('agentLaunch.reviewerLine', agentBlockReason(block)) : agentBlockReason(block))} {manageAgentsLink}</span>
    </div>
  ));
  // A pending or failed catalogue request is not evidence of a missing resource.
  const quickApiIds = new Set(availableQuickApis.map(api => api.id));
  const missingQuickApis = quickApisLoaded ? [
    ...steps.map(step => ({ step, label: step.name || t('wiz.stepName') })),
    ...onFailureSteps.map(step => ({ step, label: `${t('wiz.rollbackTitle')} — ${step.name || t('wiz.stepName')}` })),
  ].flatMap(({ step, label }, index) => {
    const references = new Set([
      step.quick_api_id,
      ...(step.collect_api_data?.sources.map(source => source.quick_api_id) ?? []),
    ]);
    return [...references]
      .filter((id): id is string => !!id?.trim() && !quickApiIds.has(id))
      .map(id => ({ key: `${index}:${id}`, id, label }));
  }) : [];
  const jumpToStep = (index: number) => {
    setFocusedStepIndex(index);
    requestAnimationFrame(() => {
      document.querySelector<HTMLElement>(`[data-wizard-step-index="${index}"]`)
        ?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    });
  };
  useEffect(() => {
    if (!initialStepId || wizardStep !== 2) return;
    setFocusedStepIndex(initialStepIndex);
    const frame = requestAnimationFrame(() => {
      document.querySelector<HTMLElement>(`[data-wizard-step-index="${initialStepIndex}"]`)
        ?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    });
    return () => cancelAnimationFrame(frame);
  }, [initialStepId, initialStepIndex, wizardStep]);

  const apiCardOptions = {
    ...(installedAgentTypes !== undefined && { installedAgents: installedAgentTypes }),
    ...(configLanguage !== undefined && { configLanguage }),
    assistantOwnerId: editWorkflow?.id ?? null,
    ...(!editWorkflow && { onAssistantConversationStarted: trackAssistantConversation }),
  };

  return (
    <div {...form.track} className="wf-wizard-card" data-focused-step={focusedStepOnly}>
      {form.dialog}
      {confirmDialog}
      {pageImportIndex !== null && <ArtifactImportDialog initialProjectId={projectId} onClose={closePageImport} onImported={page => {
        setAvailablePages(previous => [page, ...previous.filter(item => item.id !== page.id)]);
        setSteps(previous => previous.map((step, index) => index === pageImportIndex ? {
          ...step,
          page_publish: { page_id: page.id, writes: step.page_publish?.writes ?? [] },
        } : step));
        closePageImport();
      }} />}
      {!focusedStepOnly && <header className="wf-wizard-header">
        <div className="wf-wizard-heading">
          <span className="wf-wizard-heading-icon" aria-hidden="true"><Layers size={19} /></span>
          <span>
            <strong>{t(isEdit ? 'wiz.editTitle' : 'wiz.createTitle')}</strong>
            <small>{t(isEdit ? 'wiz.editSubtitle' : 'wiz.createSubtitle')}</small>
          </span>
        </div>
        {!isEdit && (
          <div className="wf-wizard-mode-wrap">
            <div className="wf-wizard-mode-switch" role="group" aria-label={t('wiz.modeLabel')}>
              {(['simple', 'advanced'] as const).map(mode => (
                <button
                  key={mode}
                  type="button"
                  className="wf-wizard-mode-btn"
                  data-selected={wizardMode === mode}
                  onClick={() => { setWizardStep(wizardStepInMode(wizardStep, wizardMode, mode)); setWizardMode(mode); }}
                  title={mode === 'simple' ? t('wiz.helpModeSimple') : t('wiz.helpModeAdvanced')}
                >
                  {mode === 'simple' ? t('wiz.modeSimple') : t('wiz.modeAdvanced')}
                </button>
              ))}
            </div>
            <HelpTip hint={t('wiz.helpSimpleVsAdvanced')} />
          </div>
        )}
      </header>}

      <div className="wf-wizard-body">
        {missingQuickApis.length > 0 && (
          <div className="wf-restricted-warning" role="alert">
            <AlertTriangle size={14} aria-hidden="true" />
            <div>
              {missingQuickApis.map(reference => (
                <p key={reference.key}>
                  {t('wiz.missingQuickApiReference', reference.label, reference.id)}
                </p>
              ))}
            </div>
          </div>
        )}
        {!focusedStepOnly && <nav className="wf-wizard-progress" aria-label={t('wiz.progressLabel')}>
          <span className="wf-wizard-progress-label">
            {t('wiz.stepProgress', wizardStep + 1, WIZARD_STEPS.length)}
          </span>
          {WIZARD_STEPS.map((label, i) => (
            <div key={label} className="wf-wizard-progress-group">
              <button
                type="button"
                className="wf-wizard-progress-step"
                data-active={i === wizardStep}
                data-complete={!isEdit && i < wizardStep}
                disabled={!isEdit && i > wizardStep}
                aria-current={i === wizardStep ? 'step' : undefined}
                onClick={() => setWizardStep(i)}
              >
                <span className="wf-wizard-progress-index" aria-hidden="true">
                  {!isEdit && i < wizardStep ? <Check size={12} /> : i + 1}
                </span>
                <span className="wf-wizard-progress-name">{label}</span>
              </button>
              {!isSimple && i === 2 && wizardStep === 2 && (
                <div className="wf-wizard-step-outline" aria-label={t('wiz.steps')}>
                  {steps.map((step, stepIndex) => {
                    const stepType = step.step_type?.type ?? 'Agent';
                    return (
                      <button
                        key={step.id ?? `${step.name}-${stepIndex}`}
                        type="button"
                        data-active={focusedStepIndex === stepIndex}
                        onClick={() => jumpToStep(stepIndex)}
                        title={`${stepIndex + 1}. ${stepDisplayName(step, stepIndex)}`}
                      >
                        <span aria-hidden="true"><StepTypeGlyph type={stepType} size={12} /></span>
                        <span>{stepDisplayName(step, stepIndex)}</span>
                        <small>{stepIndex + 1}</small>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          ))}
        </nav>}

        <main
          className="wf-wizard-content"
          onPointerDown={event => { contentPressedAtRef.current = event.timeStamp; }}
          onKeyDownCapture={() => { contentPressedAtRef.current = Number.NEGATIVE_INFINITY; }}
          onFocus={event => revealFocusedField(event, contentPressedAtRef.current)}
        >

      {/* Logical step name for conditional rendering */}
      {/* Simple: 0=infos, 1=task, 2=summary */}
      {/* Advanced: 0=infos, 1=trigger, 2=steps, 3=config, 4=summary */}

      {/* Step: Name + Project (both modes) */}
      {wizardStep === 0 && (
        <div>
          <label className="wf-label">
            {t('wiz.name')} <span className="wf-required-marker" aria-hidden="true">*</span>
          </label>
          <input
            className={`wf-input${!name ? ' wf-input-required-empty' : ''}`}
            value={name}
            onChange={e => setName(e.target.value)}
            placeholder={t('wiz.namePlaceholder')}
            aria-required="true"
            aria-invalid={!name}
            aria-label={t('wiz.name')}
          />
          {!name && (
            <p className="wf-field-hint wf-field-hint-required">
              {t('wiz.nameRequired')}
            </p>
          )}

          <div ref={projectFieldRef} className="wf-project-field" tabIndex={-1} data-testid="wf-project-field">
          <label className="wf-label mt-6">{isEdit ? t('wiz.project') : t('wiz.projectOptional')}</label>
          <SearchableSelect
            value={projectId}
            options={projects.map(project => ({
              value: project.id,
              label: project.name,
              keywords: project.path,
              description: project.path,
            }))}
            onChange={pid => {
            setProjectId(pid);
            const defaults = projects.find(p => p.id === pid)?.default_skill_ids;
            if (defaults?.length) {
              setSteps(prev => prev.map(s => s.skill_ids?.length ? s : { ...s, skill_ids: defaults }));
            }
            }}
            label={t('wiz.project')}
            placeholder={t('disc.searchProjects')}
            emptyLabel={t('disc.noMatchingProjects')}
            clearLabel={t('disc.noProject')}
            testId="workflow-project-picker"
          />
          </div>
          <WorkflowProjectScopeControl
            value={projectScope}
            onChange={setProjectScope}
            projects={projects}
            homeProjectId={projectId}
          />

          {/* 0.8.5 — unified QuickStart picker. Replaces three formerly
              separate UI sections (STARTER_TEMPLATES buttons, project
              suggestions toggle/panel, v0.7 preset bandeau). Placed
              AFTER name+project so the user reads the field labels
              first (else clicking a template before naming the
              workflow bounced the wizard back to step 0 — confusing).
              Disabled while `name` is empty, with an explanatory
              tooltip; ungreys as soon as the user has typed
              something. */}
          <div className="mt-6">
            <WorkflowQuickStartPicker
              entries={buildQuickStartCatalogue({
                starters: buildStarterTemplates(t),
                suggestions,
                presets: buildV07Presets(t),
                ctx: {
                  projectSelected: !!projectId,
                  availableApiPlugins,
                },
                t,
              })}
              isEdit={isEdit}
              loading={suggestionsLoading}
              disabled={!name.trim()}
              disabledReason={t('wiz.quickstart.disabledNoName')}
              onApply={applyQuickStart}
              t={t}
            />
          </div>
        </div>
      )}

      {/* Step: Simple task (simple mode step 1) */}
      {isSimple && wizardStep === 1 && (
        <div>
          <label className="wf-label">
            {t('wiz.agentAndTierLabel')} <HelpTip hint={t('wiz.helpAgent')} />
          </label>
          <div className="wf-wizard-agent-tier mb-6">
            {steps[0] && (
              <StepShadowRows
                step={steps[0]}
                choices={agentChoices}
                modelTiers={agentAccess?.model_tiers}
                needsFullAccess={agent => requiresFullAccessToRun(agentAccess, agent)}
                names={shadowLoadNames}
                mainPicker={renderAgentTierPicker(steps[0], patch => updateStep(0, patch))}
                onEdit={edit => applyShadowEdit(0, edit)}
                onOpenSettings={() => openShadowSettings(0)}
                focusAdd={shadowFocusStep !== null && (steps[0].shadows ?? []).length === 0}
                onFocused={() => setShadowFocusStep(null)}
                t={t}
                testId="wf-wiz-shadow-rows-simple"
              />
            )}
          </div>
          {renderAgentBlocks(0)}
          {steps[0] && (!steps[0].step_type || steps[0].step_type.type === 'Agent') && (
            <div className="mb-6">{renderStepFallback(steps[0], 0)}</div>
          )}

          <label className="wf-label">
            {t('wiz.promptLabel')} <HelpTip hint={t('wiz.helpPromptSimple')} />
          </label>
          {!isEdit && !(steps[0]?.prompt_template) && (
            <div className="wf-starters">
              <span className="wf-starters-label">{t('wiz.starterLabel')} <HelpTip hint={t('wiz.helpStarters')} /></span>
              <div className="wf-starters-grid">
                {[
                  { icon: '📊', title: t('wiz.starter.codeReview'), prompt: t('wiz.starter.codeReviewPrompt') },
                  { icon: '📝', title: t('wiz.starter.changelog'), prompt: t('wiz.starter.changelogPrompt') },
                  { icon: '🔍', title: t('wiz.starter.techDebt'), prompt: t('wiz.starter.techDebtPrompt') },
                  { icon: '🧪', title: t('wiz.starter.testCoverage'), prompt: t('wiz.starter.testCoveragePrompt') },
                  { icon: '📋', title: t('wiz.starter.docUpdate'), prompt: t('wiz.starter.docUpdatePrompt') },
                  { icon: '🛡️', title: t('wiz.starter.securityScan'), prompt: t('wiz.starter.securityScanPrompt') },
                ].map(s => (
                  <button
                    key={s.title}
                    className="wf-starter-card"
                    onClick={() => {
                      setName(s.title);
                      updateStep(0, { prompt_template: s.prompt });
                    }}
                  >
                    <span className="wf-starter-icon">{s.icon}</span>
                    <span className="wf-starter-title">{s.title}</span>
                  </button>
                ))}
              </div>
            </div>
          )}
          <div className={`wf-markdown-prompt-field ${simplePromptError ? 'mb-2' : 'mb-6'}`}>
            <MarkdownEditor content={steps[0]?.prompt_template ?? ''}>
              <textarea
                id="wf-simple-prompt"
                className="wf-textarea"
                rows={6}
                value={steps[0]?.prompt_template ?? ''}
                onChange={e => updateStep(0, { prompt_template: e.target.value })}
                placeholder={t('wiz.promptSimplePlaceholder')}
                aria-label={t('wiz.promptLabel')}
                aria-invalid={simplePromptError}
                aria-describedby={simplePromptError ? 'wf-simple-prompt-error' : undefined}
              />
            </MarkdownEditor>
          </div>
          {simplePromptError && (
            <p id="wf-simple-prompt-error" className="wf-field-hint wf-field-hint-required mb-6" role="alert">
              {t('wiz.promptRequired')}
            </p>
          )}

          {/* Simple trigger: Manual or Scheduled */}
          <label className="wf-label">
            {t('wiz.triggerWhenLabel')} <HelpTip hint={t('wiz.helpTriggerSimple')} />
          </label>
          <div className="wf-trigger-row gap-4 mb-4">
            <button
              className="wf-trigger-btn"
              data-selected={triggerType === 'Manual'}
              onClick={() => setTriggerType('Manual')}
              title={t('wiz.helpTriggerManual')}
            >
              <Zap size={12} /> {t('wiz.triggerManual')}
            </button>
            <button
              className="wf-trigger-btn"
              data-selected={triggerType === 'Cron'}
              onClick={() => setTriggerType('Cron')}
              title={t('wiz.helpTriggerCron')}
            >
              <Clock size={12} /> {t('wiz.triggerScheduled')}
            </button>
          </div>

          {triggerType === 'Cron' && (cronIsRaw ? (
            <div className="mb-2">
              <label className="text-xs text-muted mb-1" style={{ display: 'block' }}>{t('wiz.cronExpression')}</label>
              <div className="flex-row gap-4" style={{ alignItems: 'center' }}>
                <input
                  className="wf-input"
                  style={{ flex: 1, fontFamily: 'var(--kr-font-mono)' }}
                  value={cronRaw}
                  onChange={e => setCronRaw(e.target.value)}
                  placeholder="0 7,10,13,16,19 * * 1-5"
                  aria-label={t('wiz.cronExpression')}
                />
                <button
                  type="button"
                  className="text-xs text-muted"
                  style={{ background: 'none', border: 'none', cursor: 'pointer', textDecoration: 'underline' }}
                  onClick={() => { setCronRaw(''); setCronEvery(5); setCronUnit('minutes'); setCronAt('00:00'); setCronWeekdays([]); }}
                >
                  {t('wiz.cronSwitchSimple')}
                </button>
              </div>
            </div>
          ) : (
            <>
              <div className="flex-row gap-4 mb-2" style={{ alignItems: 'center' }}>
                <span className="text-base text-tertiary">{t(CRON_EVERY_PREFIX_KEYS[cronUnit])}</span>
                <input
                  type="number" min={1} max={60}
                  className="wf-input"
                  style={{ width: 60, textAlign: 'center' }}
                  value={cronEvery}
                  disabled={hasSpecificDays}
                  onChange={e => setCronEvery(Math.max(1, parseInt(e.target.value) || 1))}
                  title={hasSpecificDays ? t('wiz.cronEveryDisabledHint') : undefined}
                  aria-label={t(CRON_EVERY_PREFIX_KEYS[cronUnit])}
                />
                <select
                  className="wf-select"
                  style={{ width: 130 }}
                  value={cronUnit}
                  aria-label={t('wiz.frequency')}
                  onChange={e => {
                    const u = e.target.value as typeof cronUnit;
                    setCronUnit(u);
                    // Clear day-of-week selection when leaving "days" — stale
                    // weekdays would silently restrict any non-day pattern
                    // (e.g. "every 5 minutes only on Monday" makes no sense).
                    if (u !== 'days') setCronWeekdays([]);
                  }}
                >
                  <option value="minutes">{t('wiz.minutes')}</option>
                  <option value="hours">{t('wiz.hours')}</option>
                  <option value="days">{t('wiz.days')}</option>
                </select>
                {cronUnit === 'days' && (
                  <>
                    <span className="text-base text-tertiary">{t('wiz.at')}</span>
                    <input
                      type="time"
                      className="wf-input"
                      style={{ width: 100 }}
                      value={cronAt}
                      onChange={e => setCronAt(e.target.value)}
                      aria-label={t('wiz.at')}
                    />
                  </>
                )}
              </div>
              {cronUnit === 'days' && (
                <div className="wf-cron-weekdays">
                  <span className="text-xs text-muted">{t('wiz.cronWeekdaysLabel')} <HelpTip hint={t('wiz.helpCronWeekdays')} /></span>
                  <div className="flex-row gap-2 mt-2 flex-wrap">
                    {[1, 2, 3, 4, 5, 6, 0].map(d => {
                      const active = cronWeekdays.includes(d);
                      return (
                        <button
                          key={d}
                          type="button"
                          className="wf-weekday-chip"
                          data-selected={active}
                          onClick={() => toggleWeekday(d)}
                          title={t(`wiz.weekday.${d}`)}
                          aria-pressed={active}
                        >
                          {t(`wiz.weekdayShort.${d}`)}
                        </button>
                      );
                    })}
                    {hasSpecificDays && (
                      <button
                        type="button"
                        className="text-xs text-muted"
                        style={{ background: 'none', border: 'none', cursor: 'pointer', textDecoration: 'underline' }}
                        onClick={() => setCronWeekdays([])}
                      >
                        {t('wiz.cronWeekdaysAll')}
                      </button>
                    )}
                  </div>
                  <p className="text-xs text-ghost mt-1" style={{ fontStyle: 'italic' }}>
                    {hasSpecificDays
                      ? t('wiz.cronWeekdaysPreview', [...cronWeekdays].sort((a, b) => a - b).map(d => t(`wiz.weekday.${d}`)).join(', '))
                      : t('wiz.cronWeekdaysEveryday')
                    }
                  </p>
                </div>
              )}
            </>
          ))}
          {triggerType === 'Cron' && (
            <TimezoneField id="wf-cron-timezone-simple" value={cronTimezone} onChange={setCronTimezone} schedule={buildCronExpr()} />
          )}

          {/* KT-1459 — shadows live on the step; simple mode has one, so they sit here.
              KT-1710 — only their settings: the rows by the agent add them. */}
          {steps[0] && (!steps[0].step_type || steps[0].step_type.type === 'Agent') && (steps[0].shadows ?? []).length > 0 && (
            <StepShadowsEditor
              testId="wf-step-shadows-simple"
              step={steps[0]}
              onChange={(shadows, merge) => applyShadowEdit(0, { shadows, merge })}
              projects={projects}
              skills={availableSkills}
              quickPrompts={availableQuickPrompts}
              agentChoices={agentChoices}
              modelTiers={agentAccess?.model_tiers}
              needsFullAccess={agent => requiresFullAccessToRun(agentAccess, agent)}
              t={t}
              defaultExpanded={false}
              focusOnOpen={shadowFocusStep !== null}
              onFocused={() => setShadowFocusStep(null)}
            />
          )}
          {/* Simple mode has no step « Advanced » section: the one step's flag lives here. */}
          {steps[0] && ((steps[0].shadows ?? []).length > 0 || steps[0].external_effect) && (
            <div className="wf-simple-external-effect">
              <label className="wf-checkbox-label">
                <input
                  type="checkbox"
                  data-testid="wiz-external-effect-simple"
                  checked={steps[0].external_effect ?? false}
                  aria-describedby="wiz-external-effect-hint-simple"
                  onChange={e => editStep(0, current => withOptionalField(current, 'external_effect', e.target.checked || undefined))}
                />
                {t('wiz.externalEffect')}
              </label>
              <p id="wiz-external-effect-hint-simple" className="text-xs text-muted mb-1">
                {t('wiz.externalEffectHint')}
              </p>
            </div>
          )}
        </div>
      )}

      {/* Step 1 (advanced): Trigger */}
      {!isSimple && wizardStep === 1 && (
        <div>
          <label className="wf-label">
            {t('wiz.triggerWhenLabel')} <HelpTip hint={t('wiz.helpTriggerAdvanced')} />
          </label>
          <div className="wf-trigger-row gap-4 mb-6">
            {(['Manual', 'Cron', 'Tracker', 'Watch'] as const).map(tt => {
              const tooltipKey = tt === 'Manual' ? 'wiz.helpTriggerManual'
                : tt === 'Cron' ? 'wiz.helpTriggerCron'
                : tt === 'Watch' ? 'wiz.helpTriggerWatch'
                : 'wiz.helpTriggerTracker';
              const labelKey = tt === 'Manual' ? 'wiz.triggerManual'
                : tt === 'Cron' ? 'wiz.triggerScheduled'
                : tt === 'Watch' ? 'wiz.triggerWatch'
                : 'wiz.triggerTracker';
              return (
                <button
                  key={tt}
                  className="wf-trigger-btn"
                  data-selected={triggerType === tt}
                  onClick={() => setTriggerType(tt)}
                  title={t(tooltipKey)}
                >
                  {tt === 'Manual' && <Zap size={12} />}
                  {tt === 'Cron' && <Clock size={12} />}
                  {tt === 'Tracker' && <GitBranch size={12} />}
                  {tt === 'Watch' && <Eye size={12} />}
                  {t(labelKey)}
                </button>
              );
            })}
          </div>

          {triggerType === 'Cron' && (
            <>
              <label className="wf-label">{t('wiz.frequency')}</label>
              {cronIsRaw ? (
                <div className="mb-4">
                  <div className="flex-row gap-4" style={{ alignItems: 'center' }}>
                    <input
                      className="wf-input"
                      style={{ flex: 1, fontFamily: 'var(--kr-font-mono)' }}
                      value={cronRaw}
                      onChange={e => setCronRaw(e.target.value)}
                      placeholder="0 7,10,13,16,19 * * 1-5"
                      aria-label={t('wiz.cronExpression')}
                    />
                    <button
                      type="button"
                      className="text-xs text-muted"
                      style={{ background: 'none', border: 'none', cursor: 'pointer', textDecoration: 'underline' }}
                      onClick={() => { setCronRaw(''); setCronEvery(5); setCronUnit('minutes'); setCronAt('00:00'); setCronWeekdays([]); }}
                    >
                      {t('wiz.cronSwitchSimple')}
                    </button>
                  </div>
                </div>
              ) : (
                <>
                  <div className="flex-row gap-4 mb-4">
                    <span className="text-base text-tertiary">{t(CRON_EVERY_PREFIX_KEYS[cronUnit])}</span>
                    <input
                      type="number" min={1} max={60}
                      className="wf-input"
                      style={{ width: 60, textAlign: 'center' }}
                      value={cronEvery}
                      disabled={hasSpecificDays}
                      onChange={e => setCronEvery(Math.max(1, parseInt(e.target.value) || 1))}
                      title={hasSpecificDays ? t('wiz.cronEveryDisabledHint') : undefined}
                      aria-label={t(CRON_EVERY_PREFIX_KEYS[cronUnit])}
                    />
                    <select
                      className="wf-select"
                      style={{ width: 130 }}
                      value={cronUnit}
                      aria-label={t('wiz.frequency')}
                      onChange={e => {
                    const u = e.target.value as typeof cronUnit;
                    setCronUnit(u);
                    // Clear day-of-week selection when leaving "days" — stale
                    // weekdays would silently restrict any non-day pattern
                    // (e.g. "every 5 minutes only on Monday" makes no sense).
                    if (u !== 'days') setCronWeekdays([]);
                  }}
                    >
                      <option value="minutes">{t('wiz.minutes')}</option>
                      <option value="hours">{t('wiz.hours')}</option>
                      <option value="days">{t('wiz.days')}</option>
                      <option value="weeks">{t('wiz.weeks')}</option>
                      <option value="months">{t('wiz.months')}</option>
                    </select>
                    {(cronUnit === 'days' || cronUnit === 'weeks' || cronUnit === 'months') && (
                      <>
                        <span className="text-base text-tertiary">{t('wiz.at')}</span>
                        <input
                          type="time"
                          className="wf-input"
                          style={{ width: 100 }}
                          value={cronAt}
                          onChange={e => setCronAt(e.target.value)}
                          aria-label={t('wiz.at')}
                        />
                      </>
                    )}
                  </div>
                  {cronUnit === 'days' && (
                    <div className="wf-cron-weekdays">
                      <span className="text-xs text-muted">{t('wiz.cronWeekdaysLabel')} <HelpTip hint={t('wiz.helpCronWeekdays')} /></span>
                      <div className="flex-row gap-2 mt-2 flex-wrap">
                        {[1, 2, 3, 4, 5, 6, 0].map(d => {
                          const active = cronWeekdays.includes(d);
                          return (
                            <button
                              key={d}
                              type="button"
                              className="wf-weekday-chip"
                              data-selected={active}
                              onClick={() => toggleWeekday(d)}
                              title={t(`wiz.weekday.${d}`)}
                              aria-pressed={active}
                            >
                              {t(`wiz.weekdayShort.${d}`)}
                            </button>
                          );
                        })}
                        {hasSpecificDays && (
                          <button
                            type="button"
                            className="text-xs text-muted"
                            style={{ background: 'none', border: 'none', cursor: 'pointer', textDecoration: 'underline' }}
                            onClick={() => setCronWeekdays([])}
                          >
                            {t('wiz.cronWeekdaysAll')}
                          </button>
                        )}
                      </div>
                      <p className="text-xs text-ghost mt-1" style={{ fontStyle: 'italic' }}>
                        {hasSpecificDays
                          ? t('wiz.cronWeekdaysPreview', [...cronWeekdays].sort((a, b) => a - b).map(d => t(`wiz.weekday.${d}`)).join(', '))
                          : t('wiz.cronWeekdaysEveryday')
                        }
                      </p>
                    </div>
                  )}
                </>
              )}
              <div className="wf-cron-preview">
                <Clock size={12} className="text-accent flex-shrink-0" />
                <span className="text-sm text-tertiary">{cronIsRaw ? cronRaw : cronHumanLabel()}</span>
                <span className="text-xs text-ghost mono" style={{ marginLeft: 'auto' }}>
                  {buildCronExpr()}
                </span>
              </div>
              <div className="mt-4">
                <TimezoneField id="wf-cron-timezone" value={cronTimezone} onChange={setCronTimezone} schedule={buildCronExpr()} />
              </div>
            </>
          )}

          {triggerType === 'Tracker' && (
            <>
              <div className="flex-row gap-4">
                <div className="flex-1">
                  <label className="wf-label">{t('wiz.trackerOwner')}</label>
                  <input className="wf-input" value={trackerOwner} onChange={e => setTrackerOwner(e.target.value)} placeholder={t('wiz.trackerOwnerPlaceholder')} aria-label={t('wiz.trackerOwner')} />
                </div>
                <div className="flex-1">
                  <label className="wf-label">{t('wiz.trackerRepo')}</label>
                  <input className="wf-input" value={trackerRepo} onChange={e => setTrackerRepo(e.target.value)} placeholder={t('wiz.trackerRepoPlaceholder')} aria-label={t('wiz.trackerRepo')} />
                </div>
              </div>
              <label className="wf-label mt-4">{t('wiz.labels')}</label>
              <input className="wf-input" value={trackerLabels} onChange={e => setTrackerLabels(e.target.value)} placeholder={t('wiz.trackerLabelsPlaceholder')} aria-label={t('wiz.labels')} />
              <label className="wf-label mt-4">{t('wiz.pollInterval')}</label>
              <input className="wf-input" value={trackerInterval} onChange={e => setTrackerInterval(e.target.value)} placeholder="*/5 * * * *" aria-label={t('wiz.pollInterval')} />
            </>
          )}

          {triggerType === 'Watch' && (
            <WatchTriggerEditor
              value={watchDraft}
              onChange={setWatchDraft}
              availableQuickApis={availableQuickApis}
              availableApiPlugins={availableApiPlugins}
            />
          )}
        </div>
      )}

      {/* Step 2 (advanced): Steps (with advanced per-step config) */}
      {!isSimple && wizardStep === 2 && (
        <div>
          {/* 0.8.5 — the previous "Démarrer depuis un pattern" bandeau
              that lived here was unified with the project suggestions
              and starter templates into a single QuickStart picker
              shown at the TOP of step 0. Discovery in three different
              places (and one of them buried in advanced > step 2) was
              the worst pain point of the wizard. */}

          {hasAgentExecMix && !requireIsolation && (
            <div className="wf-isolation-warning mb-5" role="status">
              <AlertTriangle size={14} />
              <span>{t('wiz.agentExecIsolationWarning')}</span>
              <button
                type="button"
                className="wf-isolation-warning-action"
                onClick={() => setRequireIsolation(true)}
              >
                {t('wiz.requireIsolationAction')}
              </button>
            </div>
          )}

          {/* A Manual workflow runs in its caller's worktree, or is refused at launch. */}
          {hasForeach && triggerType !== 'Manual' && !projectId && !projectScope && (
            <div className="wf-isolation-warning mb-5" role="status" data-testid="wf-foreach-project-warning">
              <AlertTriangle size={14} />
              <span>{t('wiz.foreachProjectWarning')}</span>
              <button type="button" className="wf-isolation-warning-action" onClick={openProjectSetting}>
                {t('wf.autoDisabled.attachProject')}
              </button>
            </div>
          )}
          {hasForeach && triggerType !== 'Manual' && (!!projectId || !!projectScope) && !requireIsolation && (
            <div className="wf-isolation-warning mb-5" role="status" data-testid="wf-foreach-isolation-warning">
              <AlertTriangle size={14} />
              <span>{t('wiz.foreachIsolationWarning')}</span>
              <button
                type="button"
                className="wf-isolation-warning-action"
                onClick={() => setRequireIsolation(true)}
              >
                {t('wiz.requireIsolationAction')}
              </button>
            </div>
          )}

          {/* Workspace mode hint — visible whenever a project is bound. */}
          {projectId && (
            <div className="wf-worktree-hint mb-5">
              <span title={t('wiz.worktreeIconTooltip')} className="flex-row" style={{ cursor: 'help' }}>
                <GitBranch size={11} />
              </span>
              <span>{t(requireIsolation ? 'wiz.worktreeHint' : 'wiz.mainTreeHint')}</span>
            </div>
          )}

          {/* Variable help toggle */}
          <button
            className="wf-small-help-btn mb-6"
            data-open={showVarHelp}
            onClick={() => setShowVarHelp(!showVarHelp)}
          >
            <HelpCircle size={12} />
            {t('wiz.availableVars')}
            <ChevronRight size={10} className={showVarHelp ? 'wf-chevron-rotated' : 'wf-chevron'} />
          </button>

          {showVarHelp && (
            <div className="wf-help-panel">
              <div className="wf-help-section">
                <div className="wf-help-title">{t('wiz.triggerVars')}</div>
                <div className="wf-help-grid">
                  {([
                    ['{{issue.title}}', t('wiz.issueTitle')],
                    ['{{issue.body}}', t('wiz.issueBody')],
                    ['{{issue.number}}', t('wiz.issueNumber')],
                    ['{{issue.url}}', t('wiz.issueUrl')],
                    ['{{issue.labels}}', t('wiz.issueLabels')],
                    ...(triggerType === 'Watch' ? [
                      ['{{trigger.body}}', t('wiz.watchVarBody')],
                      ['{{trigger.extract}}', t('wiz.watchVarExtract')],
                      ['{{trigger.status}}', t('wiz.watchVarStatus')],
                      ['{{trigger.etag}}', t('wiz.watchVarEtag')],
                      ['{{trigger.last_modified}}', t('wiz.watchVarLastModified')],
                      ['{{trigger.fingerprint}}', t('wiz.watchVarFingerprint')],
                      ['{{trigger.body_truncated}}', t('wiz.watchVarTruncated')],
                    ] : []),
                  ] as Array<[string, string]>).map(([v, d]) => (
                    <div key={v} className="wf-help-row">
                      <code
                        className="wf-help-code"
                        onClick={() => navigator.clipboard.writeText(v)}
                        title={t('wiz.clickToInsert')}
                      >{v}</code>
                      <span className="wf-help-desc">{d}</span>
                    </div>
                  ))}
                </div>
              </div>

              <div className="wf-help-section">
                <div className="wf-help-title">{t('wiz.stepChaining')}</div>
                <div className="wf-help-grid">
                  {([
                    ['{{previous_step.output}}', t('wiz.prevOutput')],
                    ['{{steps.<nom>.output}}', t('wiz.namedOutput')],
                    // 0.7.0 Phase 6 — iteration counter & durable state.
                    ['{{iter.<step>}}', t('wiz.iterHint')],
                    ['{{state.<key>}}', t('wiz.stateHint')],
                  ] as Array<[string, string]>).map(([v, d]) => (
                    <div key={v} className="wf-help-row">
                      <code
                        className="wf-help-code"
                        onClick={() => navigator.clipboard.writeText(v)}
                        title={t('wiz.clickToInsert')}
                      >{v}</code>
                      <span className="wf-help-desc">{d}</span>
                    </div>
                  ))}
                </div>
              </div>

              <div className="wf-help-section">
                <div className="wf-help-title">{t('wiz.availableSignals')}</div>
                <div className="wf-help-grid">
                  {[
                    ['[SIGNAL: NO_RESULTS]', t('wiz.signalNoResults')],
                    ['[SIGNAL: CONTINUE]', t('wiz.signalContinue')],
                  ].map(([v, d]) => (
                    <div key={v} className="wf-help-row">
                      <code className="wf-help-code-signal">{v}</code>
                      <span className="wf-help-desc">{d}</span>
                    </div>
                  ))}
                </div>
                <p className="text-2xs text-ghost mt-2" style={{ margin: '4px 0 0' }}>
                  {t('wiz.signalAutoInject')}
                </p>
              </div>

              <div className="wf-help-section">
                <div className="wf-help-title">{t('wiz.example')}</div>
                <div className="wf-help-example">
                  <div><span className="text-dim">{t('wiz.example.stepComment', 1, 'analyze')}</span></div>
                  <div>{renderExampleLine(t('wiz.example.s1a'))}</div>
                  <div>{renderExampleLine(t('wiz.example.s1b'))}</div>
                  <div style={{ height: 8 }} />
                  <div><span className="text-dim">{t('wiz.example.stepComment', 2, 'fix')}</span></div>
                  <div>{renderExampleLine(t('wiz.example.s2a'))}</div>
                  <div>{renderExampleLine(t('wiz.example.s2b'))}</div>
                  <div style={{ height: 8 }} />
                  <div><span className="text-dim">{t('wiz.example.stepComment', 3, 'verify')}</span></div>
                  <div>{renderExampleLine(t('wiz.example.s3a'))}</div>
                  <div>{renderExampleLine(t('wiz.example.s3b'))}</div>
                  <div>{renderExampleLine(t('wiz.example.s3c'))}</div>
                </div>
              </div>
            </div>
          )}

          {steps.map((step, i) => {
            const nextStepType = steps[i + 1]?.step_type;
            if (focusedStepOnly && i !== initialStepIndex) return null;
            const isAdvOpen = expandedStepAdvanced === i;
            const targetModelTiers = isAdvOpen && agentChoices?.find(target => target.agent === step.agent
              && (target.connectionId ?? null) === (step.agent_settings?.connection_id ?? null))?.modelTiers;
            const hasAdvanced = (step.on_result && step.on_result.length > 0) ||
              // Every new step says whether it edits files: that alone is no change.
              Object.entries(step.agent_settings ?? {}).some(([key, value]) => key !== 'edit_files' && value != null) ||
              step.stall_timeout_secs || step.max_duration_secs || step.retry || step.delay_after_secs || step.external_effect || step.room_id || step.read_only_repos?.length || step.shadows?.length;
            const multiAgentReview = step.multi_agent_review;
            const activeStepType = step.step_type?.type ?? 'Agent';
            const activeTypeOption = stepTypeOption(activeStepType);
            const activeTypeLabel = stepTypeLabel(activeStepType, t);
            const typePickerOpen = expandedStepTypePicker === i;

            const selectStepType = (option: StepTypeOption) => {
              if (option.type === 'BatchQuickPrompt') void selectBatchQpStepType(i);
              else void swapStepType(i, option.type);
              setExpandedStepTypePicker(null);
            };

            return (
              <div key={i}>
                {/* 0.6.0 UX pass — Insert-here divider.
                    Une fine ligne avec un bouton "+" qui apparaît au hover
                    permettant d'insérer un step à cette position. Couvre :
                      - Avant le 1er step (i === 0)
                      - Entre 2 steps existants (i > 0)
                    Le bouton final ("Add at end") reste sous la liste,
                    inchangé. Pattern similaire au "+ Add cell" de Notion. */}
                {!focusedStepOnly && <div className="wf-step-insert-divider">
                  <button
                    type="button"
                    className="wf-step-insert-btn"
                    onClick={() => insertStep(i)}
                    title={t('wiz.insertStepHere')}
                    aria-label={t('wiz.insertStepHere')}
                  >
                    <Plus size={11} />
                    <span>{t('wiz.insertStepHere')}</span>
                  </button>
                </div>}
              <div
                className="wf-step-edit-card mb-6"
                data-step-type={activeTypeOption.dataType}
                data-wizard-step-index={i}
                data-outline-active={focusedStepIndex === i}
                onFocusCapture={() => setFocusedStepIndex(i)}
                onMouseDown={() => setFocusedStepIndex(i)}
              >
                <div className="wf-step-edit-header">
                  <span className="wf-step-number">
                    {i + 1}
                  </span>
                  {/* KT-2325 — a default name shows the step's label; the stored name, which references use, changes only when typed. */}
                  <input
                    className="wf-input flex-1"
                    value={isDefaultStepName(step.name) ? '' : step.name}
                    onChange={e => updateStep(i, { name: e.target.value })}
                    onFocus={() => { nameAtFocusRef.current = { idx: i, name: step.name }; }}
                    onBlur={() => commitStepRename(i)}
                    placeholder={stepDisplayName(step, i)}
                    aria-label={t('wiz.stepName')}
                  />
                  {step.id && (
                    <CopyIdPill
                      id={step.id}
                      title={t('wf.copyStepId', step.name)}
                      className="wf-step-id-pill"
                    />
                  )}
                  {/* 0.6.0 UX pass — reorder buttons. Marie + Antony :
                      "je peux pas déplacer mes steps". On expose 2 chevrons
                      à côté du remove. Désactivés aux bornes. Le Goto par
                      nom rend la réordonnance safe (les conditions ne
                      pètent pas en swappant 2 steps). */}
                  {!focusedStepOnly && steps.length > 1 && (
                    <div className="wf-step-edit-actions">
                      <button
                        className="wf-icon-btn"
                        onClick={() => moveStep(i, -1)}
                        disabled={i === 0}
                        aria-label={t('wiz.moveStepUp')}
                        title={t('wiz.moveStepUp')}
                      ><ChevronUp size={12} /></button>
                      <button
                        className="wf-icon-btn"
                        onClick={() => moveStep(i, 1)}
                        disabled={i === steps.length - 1}
                        aria-label={t('wiz.moveStepDown')}
                        title={t('wiz.moveStepDown')}
                      ><ChevronDown size={12} /></button>
                      <button className="wf-icon-btn" onClick={() => removeStep(i)} aria-label={t('wiz.removeStep')} title={t('wiz.removeStep')}>
                        <X size={12} />
                      </button>
                    </div>
                  )}
                </div>

                <section className="wf-step-type-selector" data-open={typePickerOpen}>
                  <button
                    type="button"
                    className="wf-step-type-current"
                    data-type={activeTypeOption.dataType}
                    aria-expanded={typePickerOpen}
                    onClick={() => setExpandedStepTypePicker(typePickerOpen ? null : i)}
                  >
                    <span className="wf-step-type-current-icon" aria-hidden="true">
                      <StepTypeGlyph type={activeStepType} size={18} />
                    </span>
                    <span className="wf-step-type-current-copy">
                      <small>{t('wiz.stepType')}</small>
                      <strong>{activeTypeLabel}</strong>
                      <span>{t(activeTypeOption.hintKey)}</span>
                    </span>
                    <span className="wf-step-type-current-action">
                      {t(typePickerOpen ? 'common.close' : 'wiz.changeStepType')}
                      <ChevronDown size={13} data-open={typePickerOpen} />
                    </span>
                  </button>

                  {typePickerOpen && (
                    <div className="wf-step-type-catalog" role="group" aria-label={t('wiz.chooseStepType')}>
                      {STEP_TYPE_GROUPS.map(group => (
                        <div key={group.key} className="wf-step-type-group">
                          <div className="wf-step-type-group-heading">
                            <strong>{t(group.labelKey)}</strong>
                            <span>{t(group.hintKey)}</span>
                          </div>
                          <div className="wf-step-type-grid">
                            {group.options.map(option => {
                              const selected = option.type === activeStepType;
                              // KT-1367 — greyed out until a decision model is set.
                              const unavailable = option.type === 'Decide' && !selected && !decisionModel;
                              return (
                                <button
                                  key={option.type}
                                  type="button"
                                  className="wf-step-type-option"
                                  data-type={option.dataType}
                                  data-selected={selected}
                                  aria-pressed={selected}
                                  disabled={unavailable}
                                  title={unavailable ? t('wiz.stepTypeDecideUnavailable') : undefined}
                                  onClick={() => selectStepType(option)}
                                >
                                  <span className="wf-step-type-option-icon" aria-hidden="true">
                                    <StepTypeGlyph type={option.type} size={16} />
                                  </span>
                                  <span>
                                    <strong>{t(option.labelKey)}</strong>
                                    <small>{t(unavailable ? 'wiz.stepTypeDecideUnavailable' : option.hintKey)}</small>
                                  </span>
                                  {selected && <Check size={13} className="wf-step-type-option-check" />}
                                </button>
                              );
                            })}
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </section>

                <div className="wf-step-description-field">
                  <label className="wf-label" htmlFor={`wf-step-description-${i}`}>{t('wiz.stepDescription')}</label>
                  <input
                    id={`wf-step-description-${i}`}
                    className="wf-input flex-1 text-sm"
                    value={step.description ?? ''}
                    onChange={e => updateStep(i, { description: e.target.value || null })}
                    placeholder={t('wiz.stepDescriptionPlaceholder')}
                    aria-label={t('wiz.stepDescriptionPlaceholder')}
                  />
                </div>
                {activeStepType === 'Agent' && (
                  <div className="wf-step-agent-routing">
                    <label className="wf-label">{t('wiz.agentAndTierLabel')}</label>
                    {/* KT-1696 — the shadows sit right under the agent, not in « Advanced ».
                        KT-1707, KT-1712 — the Principal row hosts the agent picker and the
                        step fallback (KT-1693) follows the block. */}
                    <StepShadowRows
                      step={step}
                      nextStepName={steps[i + 1]?.name}
                      choices={agentChoices}
                      modelTiers={agentAccess?.model_tiers}
                      needsFullAccess={agent => requiresFullAccessToRun(agentAccess, agent)}
                      names={shadowLoadNames}
                      mainPicker={renderAgentTierPicker(step, patch => updateStep(i, patch))}
                      onEdit={edit => applyShadowEdit(i, edit)}
                      onOpenSettings={() => openShadowSettings(i)}
                      focusAdd={shadowFocusStep === i && (step.shadows ?? []).length === 0}
                      onFocused={() => setShadowFocusStep(null)}
                      t={t}
                      testId={`wf-wiz-shadow-rows-${i}`}
                    />
                    {renderStepFallback(step, i)}
                  </div>
                )}
                {stepRunsAgent(step) && ((isAgentRestricted(agentAccess, step.agent, workflowAccess, inContainer) && !editsItsWorktree(step, ownWorktree, inContainer)) || requiresFullAccessToRun(agentAccess, step.agent)) && (
                  <div className="wf-restricted-warning">
                    <AlertTriangle size={12} />
                    <span>{requiresFullAccessToRun(agentAccess, step.agent)
                      ? fullAccessRequiredText(t, AGENT_LABELS[step.agent] ?? step.agent)
                      : isNativeAgent(step.agent)
                        ? t('access.restricted.nativeRefused', AGENT_LABELS[step.agent] ?? step.agent)
                        : t('config.restrictedStep')}</span>
                    {requiresFullAccessToRun(agentAccess, step.agent) ? (
                      <AppLink className="kr-inline-link" style={{ marginLeft: 4 }} to={PAGE_PATHS.settings}
                        onNavigate={onNavigateSettings ? () => onNavigateSettings() : undefined}
                      >{agentsSettingsLinkLabel(t)}</AppLink>
                    ) : editWorkflow?.id ? (
                      // KT-2451 — a saved workflow's access is set in its summary.
                      !focusedStepOnly && (
                        <button type="button" className="kr-inline-link" style={{ marginLeft: 4 }}
                          onClick={() => setWizardStep(WIZARD_STEPS.length - 1)}
                        >{t('config.restrictedAgentLink')}</button>
                      )
                    ) : (
                      // A draft follows the default access until it is saved.
                      <AppLink className="kr-inline-link" style={{ marginLeft: 4 }} to={settingsSectionPath(TRUST_SETTINGS_SECTION)}
                        onNavigate={onNavigateSettingsAnchor
                          ? () => onNavigateSettingsAnchor(TRUST_SETTINGS_SECTION)
                          : onNavigateSettings ? () => onNavigateSettings() : undefined}
                      >{t('access.restricted.link')}</AppLink>
                    )}
                  </div>
                )}
                {stepRunsAgent(step) && codexUnconfinedInContainer(inContainer, agentAccess, step.agent, workflowAccess) && (
                  <div className="wf-restricted-warning" data-testid={`wf-wiz-codex-container-${i}`}>
                    <AlertTriangle size={12} />
                    <span>{t('access.restricted.codexContainerWorkflow')}</span>
                  </div>
                )}
                {renderAgentBlocks(i)}
                {/* ── BatchQuickPrompt form ── */}
                {step.step_type?.type === 'BatchQuickPrompt' ? (() => {
                  const selectedQp = availableQuickPrompts.find(qp => qp.id === step.batch_quick_prompt_id);
                  const qpMissing = !step.batch_quick_prompt_id;
                  const itemsFromEmpty = !step.batch_items_from || !step.batch_items_from.trim();
                  const isFirstStep = i === 0;
                  return (
                  <div className="wf-batch-qp-form">
                    <div className="wf-batch-intro">
                      <Layers size={14} />
                      <div>
                        <strong>{t('wiz.batchQPTitle')}</strong>
                        <p className="text-xs text-muted">{t('wiz.batchQPHint')}</p>
                      </div>
                    </div>

                    {isFirstStep && (
                      <div className="wf-batch-info mt-2">
                        <AlertTriangle size={12} />
                        <span>{t('wiz.batchFirstStepWarning')}</span>
                      </div>
                    )}

                    {!isFirstStep && (() => {
                      // Surface the auto-config applied to the upstream step
                      // so the user understands why its output_format /
                      // reasoning_effort changed when they selected BatchQP.
                      const prev = steps[i - 1];
                      const prevIsProducer = prev.step_type?.type !== 'BatchQuickPrompt' && prev.step_type?.type !== 'Notify';
                      const prevStructured = prev.output_format?.type === 'Structured';
                      const prevLowEffort = prev.agent_settings?.reasoning_effort === 'low';
                      if (!prevIsProducer || (!prevStructured && !prevLowEffort)) return null;
                      return (
                        <div className="wf-batch-info mt-2">
                          <Info size={12} />
                          <span>
                            {t('wiz.batchAutoPrevNotice').replace('{name}', prev.name)}
                            {prevStructured && prevLowEffort ? t('wiz.batchAuto.structuredLow')
                              : prevStructured ? t('wiz.batchAuto.structured')
                              : t('wiz.batchAuto.low')}
                          </span>
                        </div>
                      );
                    })()}

                    {availableQuickPrompts.length === 0 ? (
                      <div className="wf-restricted-warning">
                        <AlertTriangle size={12} />
                        <span>{t('wiz.batchQPNoQPs')}</span>
                      </div>
                    ) : (
                      <>
                        {/* ─── QP picker (required) ─── */}
                        <label className="text-xs text-muted mb-1">
                          {t('wiz.batchQPPicker')} <span className="wf-required">*</span>
                        </label>
                        <select
                          className="wf-input text-sm"
                          data-invalid={qpMissing}
                          value={step.batch_quick_prompt_id ?? ''}
                          onChange={e => updateStep(i, { batch_quick_prompt_id: e.target.value || null })}
                          aria-label={t('wiz.batchQPPicker')}
                        >
                          <option value="">— {t('wiz.batchQPPickerEmpty')} —</option>
                          {availableQuickPrompts.map(qp => (
                            <option key={qp.id} value={qp.id}>
                              {qp.icon} {qp.name}
                            </option>
                          ))}
                        </select>
                        {qpMissing ? (
                          <p className="wf-field-error">{t('wiz.batchQPRequired')}</p>
                        ) : selectedQp && (
                          <div className="wf-qp-preview">
                            <div className="wf-qp-preview-head">
                              <span className="wf-qp-preview-icon">{selectedQp.icon}</span>
                              <span className="font-semibold text-sm">{selectedQp.name}</span>
                              <span className="text-xs text-dim">→ {AGENT_LABELS[selectedQp.agent] ?? selectedQp.agent}</span>
                            </div>
                            {selectedQp.description && (
                              <p className="text-xs text-muted mt-1">{selectedQp.description}</p>
                            )}
                            {selectedQp.variables.length > 0 && (
                              <p className="text-xs text-ghost mt-1">
                                {t('wiz.batchQPVarSubst', selectedQp.variables[0].name)}
                              </p>
                            )}
                          </div>
                        )}

                        {/* ─── Items source (required) ─── */}
                        <label className="text-xs text-muted mb-1 mt-3">
                          {t('wiz.batchItemsFrom')} <span className="wf-required">*</span>
                        </label>
                        <textarea
                          className="wf-textarea"
                          data-invalid={itemsFromEmpty}
                          rows={2}
                          value={step.batch_items_from ?? ''}
                          onChange={e => updateStep(i, { batch_items_from: e.target.value || null })}
                          placeholder={i > 0
                            ? `{{steps.${steps[i - 1].name}.data.items}}`
                            : '{{steps.fetch.data.items}}'
                          }
                          aria-label={t('wiz.batchItemsFrom')}
                        />
                        {itemsFromEmpty && (
                          <p className="wf-field-error">{t('wiz.batchItemsFromRequired')}</p>
                        )}
                        {i > 0 && (
                          <div className="mt-2">
                            <p className="text-xs text-ghost mb-1">{t('wiz.batchItemsFromHelper')}</p>
                            <div className="flex-wrap flex-row gap-2">
                              {steps.slice(0, i).map((prev, p) => (
                                <button
                                  key={p}
                                  type="button"
                                  className="wf-batch-prev-chip"
                                  onClick={() => updateStep(i, { batch_items_from: `{{steps.${prev.name}.data}}` })}
                                  title={t('wiz.batchItemsFromPickStep', prev.name)}
                                >
                                  {t('wiz.batchItemsFromFromStep', prev.name)}
                                </button>
                              ))}
                            </div>
                          </div>
                        )}
                        <div className="flex-row gap-4 mt-3 flex-wrap">
                          <label className="flex-row gap-2 text-xs" style={{ alignItems: 'center' }}>
                            <input
                              type="checkbox"
                              checked={step.batch_wait_for_completion ?? true}
                              onChange={e => updateStep(i, { batch_wait_for_completion: e.target.checked })}
                            />
                            {t('wiz.batchWaitForCompletion')}
                          </label>
                          <label className="flex-row gap-2 text-xs" style={{ alignItems: 'center' }}>
                            {t('wiz.batchMaxItems')}
                            <input
                              type="number"
                              min={1}
                              max={50}
                              className="wf-input text-xs"
                              style={{ width: 60 }}
                              value={step.batch_max_items ?? 50}
                              onChange={e => updateStep(i, { batch_max_items: parseInt(e.target.value) || null })}
                            />
                          </label>
                        </div>
                        {/* Worktree toggle — needs a project (QP's or workflow's) to be useful */}
                        {(() => {
                          const hasProject = Boolean(selectedQp?.project_id || projectId);
                          const isIsolated = step.batch_workspace_mode === 'Isolated';
                          return (
                            <label
                              className="flex-row gap-2 text-xs mt-2"
                              style={{ alignItems: 'center', opacity: hasProject ? 1 : 0.5 }}
                              title={hasProject ? t('wiz.batchWorktreeHint') : t('wiz.batchWorktreeNoProject')}
                            >
                              <input
                                type="checkbox"
                                checked={isIsolated}
                                disabled={!hasProject}
                                onChange={e => updateStep(i, {
                                  batch_workspace_mode: e.target.checked ? 'Isolated' : 'Direct',
                                })}
                              />
                              <GitBranch size={10} /> {t('wiz.batchWorktree')}
                            </label>
                          );
                        })()}
                        {/* QP Chain (Phase 2) — run N more QPs sequentially in each child */}
                        {(() => {
                          const chain = step.batch_chain_prompt_ids ?? [];
                          // Chain candidates: at most 1 variable. The backend
                          // substitutes the batch item value (e.g. "EW-1234")
                          // into that first var when the chain QP fires —
                          // same mechanism as the primary QP. QPs with 2+ vars
                          // are excluded because we only have one value per
                          // batch item to substitute.
                          const chainCandidates = availableQuickPrompts.filter(
                            qp => qp.variables.length <= 1 && qp.id !== step.batch_quick_prompt_id && !chain.includes(qp.id),
                          );
                          return (
                            <div className="mt-3">
                              <label className="text-xs text-muted">{t('wiz.batchChain')}</label>
                              <p className="text-xs text-ghost mb-2">{t('wiz.batchChainHint')}</p>
                              {chain.length > 0 && (
                                <div
                                  className="flex-row flex-wrap gap-2 mb-2"
                                  role="list"
                                  aria-label={t('wiz.batchChain')}
                                >
                                  {chain.map((qpId, chainIdx) => {
                                    const qp = availableQuickPrompts.find(q => q.id === qpId);
                                    const label = qp ? `${qp.icon} ${qp.name}` : `⚠️ ${qpId}`;
                                    const reorder = (from: number, to: number) => {
                                      if (to < 0 || to >= chain.length || to === from) return;
                                      const next = [...chain];
                                      const [moved] = next.splice(from, 1);
                                      next.splice(to, 0, moved);
                                      updateStep(i, { batch_chain_prompt_ids: next });
                                    };
                                    return (
                                      // Native HTML5 DnD instead of pulling in
                                      // `@dnd-kit` — the list is short (a handful
                                      // of pills) and we already needed keyboard
                                      // ↑/↓ buttons for a11y, so the DnD wrapper
                                      // is just a quality-of-life shortcut on top.
                                      <span
                                        key={`${qpId}-${chainIdx}`}
                                        className="wf-chain-pill"
                                        role="listitem"
                                        draggable
                                        data-dragging-idx={chainIdx}
                                        onDragStart={e => {
                                          e.dataTransfer.setData('text/plain', String(chainIdx));
                                          e.dataTransfer.effectAllowed = 'move';
                                        }}
                                        onDragOver={e => {
                                          // Required to make a drop target — without
                                          // `preventDefault` the browser refuses the
                                          // drop event.
                                          e.preventDefault();
                                          e.dataTransfer.dropEffect = 'move';
                                        }}
                                        onDrop={e => {
                                          e.preventDefault();
                                          const from = Number(e.dataTransfer.getData('text/plain'));
                                          if (Number.isFinite(from)) reorder(from, chainIdx);
                                        }}
                                      >
                                        <span className="wf-chain-pos">{chainIdx + 1}.</span>
                                        <span>{label}</span>
                                        <button
                                          type="button"
                                          className="wf-chain-pill-arrow"
                                          title={t('wiz.batchChainMoveUp')}
                                          aria-label={t('wiz.batchChainMoveUp')}
                                          disabled={chainIdx === 0}
                                          onClick={() => reorder(chainIdx, chainIdx - 1)}
                                        >
                                          <ChevronUp size={10} />
                                        </button>
                                        <button
                                          type="button"
                                          className="wf-chain-pill-arrow"
                                          title={t('wiz.batchChainMoveDown')}
                                          aria-label={t('wiz.batchChainMoveDown')}
                                          disabled={chainIdx === chain.length - 1}
                                          onClick={() => reorder(chainIdx, chainIdx + 1)}
                                        >
                                          <ChevronDown size={10} />
                                        </button>
                                        <button
                                          type="button"
                                          className="wf-chain-pill-remove"
                                          title={t('wiz.batchChainRemove')}
                                          aria-label={t('wiz.batchChainRemove')}
                                          onClick={() => {
                                            const next = [...chain];
                                            next.splice(chainIdx, 1);
                                            updateStep(i, { batch_chain_prompt_ids: next });
                                          }}
                                        >
                                          <X size={10} />
                                        </button>
                                      </span>
                                    );
                                  })}
                                </div>
                              )}
                              {chainCandidates.length > 0 ? (
                                <select
                                  className="wf-select text-sm"
                                  value=""
                                  aria-label={t('wiz.batchChainAdd')}
                                  onChange={e => {
                                    if (!e.target.value) return;
                                    updateStep(i, { batch_chain_prompt_ids: [...chain, e.target.value] });
                                  }}
                                >
                                  <option value="">{t('wiz.batchChainAdd')}</option>
                                  {chainCandidates.map(qp => (
                                    <option key={qp.id} value={qp.id}>
                                      {qp.icon} {qp.name}
                                    </option>
                                  ))}
                                </select>
                              ) : (
                                <p className="text-xs text-ghost">{t('wiz.batchChainEmpty')}</p>
                              )}
                            </div>
                          );
                        })()}
                      </>
                    )}
                  </div>
                  );
                })() : step.step_type?.type === 'ApiCall' ? (
                  <ApiCallStepCard
                    step={step}
                    onChange={updates => updateStep(i, updates)}
                    availableApiPlugins={availableApiPlugins}
                    projectId={projectId || null}
                    {...(nextStepType === undefined ? {} : { nextStepType })}
                    {...apiCardOptions}
                    availableQuickApis={availableQuickApis}
                    allowBinaryResponse
                    t={t}
                  />
                ) : step.step_type?.type === 'Notify' ? (
                  <div className="wf-notify-form">
                    <div className="wf-batch-intro">
                      <Send size={14} />
                      <div>
                        <strong>{t('wiz.notifyTitle')}</strong>
                        <p className="text-xs text-muted">{t('wiz.notifyHint')}</p>
                      </div>
                    </div>
                    <label className="text-xs text-muted mb-1">{t('wiz.notifyUrl')} <span className="wf-required">*</span></label>
                    <input
                      className="wf-input text-sm mb-2"
                      value={step.notify_config?.url ?? ''}
                      onChange={e => updateStep(i, { notify_config: { ...step.notify_config ?? { url: '', method: 'POST', headers: {}, body_template: '' }, url: e.target.value } })}
                      placeholder={t('wiz.notifyUrlPlaceholder')}
                      aria-label={t('wiz.notifyUrl')}
                    />
                    <div className="flex-row gap-4 mb-2">
                      <div>
                        <label className="text-xs text-muted">{t('wiz.notifyMethod')}</label>
                        <select
                          className="wf-select text-sm"
                          value={step.notify_config?.method ?? 'POST'}
                          onChange={e => updateStep(i, { notify_config: { ...step.notify_config ?? { url: '', method: 'POST', headers: {}, body_template: '' }, method: e.target.value } })}
                          aria-label={t('wiz.notifyMethod')}
                        >
                          <option value="POST">POST</option>
                          <option value="PUT">PUT</option>
                          <option value="GET">GET</option>
                        </select>
                      </div>
                    </div>
                    <label className="text-xs text-muted mb-1">{t('wiz.notifyBody')}</label>
                    <textarea
                      className="wf-textarea text-sm mb-2"
                      rows={4}
                      value={step.notify_config?.body_template ?? ''}
                      onChange={e => updateStep(i, { notify_config: { ...step.notify_config ?? { url: '', method: 'POST', headers: {}, body_template: '' }, body_template: e.target.value } })}
                      placeholder={t('wiz.notifyBodyPlaceholder')}
                      aria-label={t('wiz.notifyBody')}
                    />
                    {i > 0 && (
                      <div className="mt-1 text-xs text-ghost flex-wrap flex-row gap-1">
                        <span>{t('wiz.clickToInsert')} :</span>
                        <code className="wf-var-hint-code" style={{ cursor: 'default' }}>{'{{previous_step.output}}'}</code>
                        <code className="wf-var-hint-code" style={{ cursor: 'default' }}>{'{{previous_step.summary}}'}</code>
                        {steps.slice(0, i).map((prev, p) => (
                          <code key={p} className="wf-var-hint-code" style={{ cursor: 'default' }}>
                            {`{{steps.${prev.name}.output}}`}
                          </code>
                        ))}
                      </div>
                    )}
                  </div>
                ) : step.step_type?.type === 'Decide' ? (
                  <>
                    {!decisionModel && decisionModel !== undefined && !step.decide?.model?.trim() && (
                      <div className="wf-restricted-warning" role="alert">
                        <AlertTriangle size={12} />
                        <span>{t('wiz.decideNoModel')}</span>
                      </div>
                    )}
                    <DecideStepForm
                      config={step.decide ?? blankDecideConfig()}
                      {...(decisionModel !== undefined && { defaultModel: decisionModel })}
                      previousSteps={steps.slice(0, i).map(prev => prev.name)}
                      onChange={decide => updateStep(i, { decide })}
                      t={t}
                    />
                  </>
                ) : step.step_type?.type === 'Gate' ? (
                  <div className="wf-gate-form">
                    <div className="wf-batch-intro">
                      <Hand size={14} />
                      <div>
                        <strong>{t('wiz.gateTitle')}</strong>
                        <p className="text-xs text-muted">{t('wiz.gateHint')}</p>
                      </div>
                    </div>
                    <label className="text-xs text-muted mb-1">{t('wiz.gateMessage')}</label>
                    <textarea
                      className="wf-textarea text-sm mb-2"
                      rows={4}
                      value={step.gate_message ?? ''}
                      onChange={e => updateStep(i, { gate_message: e.target.value || null })}
                      placeholder={t('wiz.gateMessagePlaceholder')}
                      aria-label={t('wiz.gateMessage')}
                    />
                    {i > 0 && (
                      <div className="mt-1 mb-2 text-xs text-ghost flex-wrap flex-row gap-1">
                        <span>{t('wiz.clickToInsert')} :</span>
                        <code className="wf-var-hint-code" style={{ cursor: 'default' }}>{'{{previous_step.output}}'}</code>
                        <code className="wf-var-hint-code" style={{ cursor: 'default' }}>{'{{previous_step.summary}}'}</code>
                        {steps.slice(0, i).map((prev, p) => (
                          <code key={p} className="wf-var-hint-code" style={{ cursor: 'default' }}>
                            {`{{steps.${prev.name}.summary}}`}
                          </code>
                        ))}
                      </div>
                    )}
                    <label className="text-xs text-muted mb-1">{t('wiz.gateRequestChangesTarget')}</label>
                    <select
                      className="wf-select text-sm mb-2"
                      value={step.gate_request_changes_targets?.[0] ?? step.gate_request_changes_target ?? ''}
                      onChange={e => updateStep(i, {
                        gate_request_changes_target: e.target.value || null,
                        gate_request_changes_targets: withGateDefault(
                          gateDefaultTarget(step.gate_request_changes_targets, step.gate_request_changes_target, steps[i - 1]?.name),
                          gateDefaultTarget(null, e.target.value || null, steps[i - 1]?.name),
                          step.gate_request_changes_targets ?? [],
                        ),
                      })}
                      aria-label={t('wiz.gateRequestChangesTarget')}
                    >
                      <option value="">{t('wiz.gateRequestChangesDefault')}</option>
                      {steps.map((s, j) => j !== i && (
                        <option key={j} value={s.name}>{s.name}</option>
                      ))}
                    </select>
                    {/* Extra choices: the operator picks among the default
                        target above and these when asking for changes. */}
                    {steps.some((s, j) => j !== i && s.name !== gateDefaultTarget(step.gate_request_changes_targets, step.gate_request_changes_target, steps[i - 1]?.name)) && (
                      <fieldset className="mb-2" style={{ border: 'none', padding: 0 }}>
                        <legend className="text-xs text-muted mb-1">{t('wiz.gateRequestChangesAlso')}</legend>
                        <div className="flex-wrap flex-row gap-2">
                          {steps.map((s, j) => j !== i && s.name !== gateDefaultTarget(step.gate_request_changes_targets, step.gate_request_changes_target, steps[i - 1]?.name) && (
                            <label key={j} className="text-xs flex-row gap-1">
                              <input
                                type="checkbox"
                                checked={(step.gate_request_changes_targets ?? []).includes(s.name)}
                                onChange={e => updateStep(i, gateTargetsAfterToggle(
                                  step.gate_request_changes_targets,
                                  step.gate_request_changes_target,
                                  steps[i - 1]?.name,
                                  s.name,
                                  e.target.checked,
                                ))}
                              />
                              {s.name}
                            </label>
                          ))}
                        </div>
                      </fieldset>
                    )}
                    {/* P1-1 (0.7.0 UX pass) — optional webhook to ping
                        ops on Gate fire. Cyndie's blocker for team
                        deployment. Templated so {{state.slack_url}}
                        type vars work. Empty = no notification. */}
                    <label className="text-xs text-muted mb-1">{t('wiz.gateNotifyUrl')}</label>
                    <input
                      className="wf-input text-sm"
                      value={step.gate_notify_url ?? ''}
                      onChange={e => updateStep(i, { gate_notify_url: e.target.value || null })}
                      placeholder={t('wiz.gateNotifyUrlPlaceholder')}
                      aria-label={t('wiz.gateNotifyUrl')}
                    />
                    <p className="text-2xs text-ghost mt-1">{t('wiz.gateNotifyUrlHint')}</p>
                  </div>
                ) : step.step_type?.type === 'Exec' ? (
                  <div className="wf-exec-form">
                    <div className="wf-batch-intro">
                      <Terminal size={14} />
                      <div>
                        <strong>{t('wiz.execTitle')}</strong>
                        <p className="text-xs text-muted">{t('wiz.execHint')}</p>
                      </div>
                    </div>
                    {/* Worktree affordance — surface here because "is this exec
                        seeing what the previous Agent step wrote?" is the most
                        common UX worry on the Exec step. 0.8.2 TD #232 — show
                        for ALL exec steps (not just `i > 0`): the first step
                        case needs a different message ("fresh worktree, no
                        prior changes") so users on a single-step workflow
                        also see where their command runs. When no project is
                        bound at all, warn that the command runs in Kronn's
                        CWD (no worktree, no isolation) — common foot-gun. */}
                    {projectId ? (
                      <div className="wf-worktree-hint mb-3">
                        <span title={t('wiz.worktreeIconTooltip')} className="flex-row" style={{ cursor: 'help' }}>
                          <GitBranch size={11} />
                        </span>
                        <span>{i > 0 ? t('wiz.execWorktreeHint') : t('wiz.execWorktreeHintFirst')}</span>
                      </div>
                    ) : (
                      <div className="wf-restricted-warning mb-3">
                        <AlertTriangle size={12} />
                        <span className="flex-1">{t('wiz.execNoProjectWarn')}</span>
                      </div>
                    )}
                    {execAllowlist.length === 0 ? (
                      <div className="wf-restricted-warning">
                        <AlertTriangle size={12} />
                        <span className="flex-1">{t('wiz.execAllowlistEmpty')}</span>
                        <button
                          type="button"
                          className="wf-allowlist-cta"
                          onClick={goToAllowlistConfig}
                        >
                          {t('wiz.execAllowlistConfigureNow')}
                        </button>
                      </div>
                    ) : (
                      <>
                        {/* 0.8.2 — Setup phase (worktree dep install). Hidden
                            behind a checkbox to keep the simple case clean.
                            Toggling ON enables the setup-command picker + a
                            preset dropdown for the common install commands.
                            See backend `exec_setup_command` / `exec_setup_args`
                            and `execute_exec_step` for the runtime contract. */}
                        <div className="mb-3" style={{ borderLeft: '2px solid var(--kr-border-soft)', paddingLeft: 8 }}>
                          <label className="text-xs flex-row gap-1" style={{ cursor: 'pointer', alignItems: 'flex-start' }}>
                            <input
                              type="checkbox"
                              checked={!!step.exec_setup_command}
                              onChange={e => {
                                if (e.target.checked) {
                                  // Default to composer install — the most
                                  // common case for the AutoPilot preset on
                                  // PHP projects. User can swap via the
                                  // preset dropdown below.
                                  updateStep(i, {
                                    exec_setup_command: 'composer',
                                    exec_setup_args: ['install', '--no-interaction', '--prefer-dist'],
                                  });
                                } else {
                                  updateStep(i, { exec_setup_command: null, exec_setup_args: [] });
                                }
                              }}
                              style={{ marginTop: 2 }}
                            />
                            <span style={{ flex: 1 }}>
                              <strong>{t('wiz.execSetupToggle')}</strong>
                              <br />
                              <span className="text-ghost">{t('wiz.execSetupHint')}</span>
                            </span>
                          </label>
                          {step.exec_setup_command && (
                            <div className="mt-2 ml-5">
                              <label className="text-xs text-muted mb-1">{t('wiz.execSetupPreset')}</label>
                              <select
                                className="wf-select text-sm mb-2"
                                value=""
                                aria-label={t('wiz.execSetupPreset')}
                                onChange={e => {
                                  const v = e.target.value;
                                  if (!v) return;
                                  const presets: Record<string, { cmd: string; args: string[] }> = {
                                    composer:  { cmd: 'composer', args: ['install', '--no-interaction', '--prefer-dist'] },
                                    'npm-ci':  { cmd: 'npm',      args: ['ci'] },
                                    pnpm:      { cmd: 'pnpm',     args: ['install', '--frozen-lockfile'] },
                                    yarn:      { cmd: 'yarn',     args: ['install', '--frozen-lockfile'] },
                                    poetry:    { cmd: 'poetry',   args: ['install', '--no-interaction'] },
                                    pip:       { cmd: 'pip',      args: ['install', '-r', 'requirements.txt'] },
                                  };
                                  const p = presets[v];
                                  if (p) updateStep(i, { exec_setup_command: p.cmd, exec_setup_args: p.args });
                                }}
                              >
                                <option value="">— {t('wiz.execSetupPresetPick')} —</option>
                                <option value="composer">{t('wiz.installer.composer')}</option>
                                <option value="npm-ci">{t('wiz.installer.npmCi')}</option>
                                <option value="pnpm">{t('wiz.installer.pnpm')}</option>
                                <option value="yarn">{t('wiz.installer.yarn')}</option>
                                <option value="poetry">{t('wiz.installer.poetry')}</option>
                                <option value="pip">{t('wiz.installer.pip')}</option>
                              </select>
                              <label className="text-xs text-muted mb-1">{t('wiz.execSetupCommand')}</label>
                              <select
                                className="wf-select text-sm mb-2"
                                value={step.exec_setup_command ?? ''}
                                onChange={e => updateStep(i, { exec_setup_command: e.target.value || null })}
                                aria-label={t('wiz.execSetupCommand')}
                              >
                                <option value="">—</option>
                                {execAllowlist.map(bin => (
                                  <option key={bin} value={bin}>{bin}</option>
                                ))}
                              </select>
                              <label className="text-xs text-muted mb-1">{t('wiz.execSetupArgs')}</label>
                              <textarea
                                className="wf-textarea text-sm"
                                rows={2}
                                value={(step.exec_setup_args ?? []).join('\n')}
                                onChange={e => updateStep(i, { exec_setup_args: e.target.value.split('\n').filter(s => s.length > 0) })}
                                placeholder={t('wiz.execSetupArgsPlaceholder')}
                                aria-label={t('wiz.execSetupArgs')}
                              />
                            </div>
                          )}
                        </div>
                        <label className="text-xs text-muted mb-1">{t('wiz.execCommand')} <span className="wf-required">*</span></label>
                        <select
                          className="wf-select text-sm mb-2"
                          value={step.exec_command ?? ''}
                          onChange={e => updateStep(i, { exec_command: e.target.value || null })}
                          aria-label={t('wiz.execCommand')}
                        >
                          <option value="">— {t('wiz.execCommandSelect')} —</option>
                          {execAllowlist.map(bin => (
                            <option key={bin} value={bin}>{bin}</option>
                          ))}
                        </select>
                        <label className="text-xs text-muted mb-1">{t('wiz.execArgs')}</label>
                        <textarea
                          className="wf-textarea text-sm mb-2"
                          rows={3}
                          value={(step.exec_args ?? []).join('\n')}
                          onChange={e => updateStep(i, { exec_args: e.target.value.split('\n').filter(s => s.length > 0) })}
                          placeholder={t('wiz.execArgsPlaceholder')}
                          aria-label={t('wiz.execArgs')}
                        />
                        <UnmodelledApproval
                          command={step.exec_command ?? ''}
                          args={step.exec_args ?? []}
                          {...(step.exec_stdin != null && { stdin: step.exec_stdin })}
                          {...(step.exec_setup_command != null && { setupCommand: step.exec_setup_command })}
                          setupArgs={step.exec_setup_args ?? []}
                          agentWritten={step.exec_agent_written === true}
                          declaredScripts={(step.exec_script_files ?? []).map(file => file.path)}
                          approved={step.exec_unmodelled_args_approved === true}
                          onChange={approved => editStep(i, current => withOptionalField(current, 'exec_unmodelled_args_approved', approved || undefined))}
                        />
                        <ExecScriptFilesEditor
                          key={step.id ?? `exec-scripts-${i}`}
                          files={step.exec_script_files ?? []}
                          projectId={projectId}
                          onChange={files => updateStep(i, { exec_script_files: files })}
                        />
                        <div className="mt-1 mb-2 text-xs text-ghost flex-wrap flex-row gap-1">
                          <span>{t('wiz.clickToInsert')} :</span>
                          {steps.slice(0, i).map((prev, p) => (
                            <code key={p} className="wf-var-hint-code" style={{ cursor: 'default' }}>
                              {`{{steps.${prev.name}.summary}}`}
                            </code>
                          ))}
                        </div>
                        <label className="text-xs text-muted mb-1">{t('wiz.execTimeoutSecs')}</label>
                        <input
                          type="number"
                          min={1}
                          max={MAX_VALIDATION_CEILING_SECS}
                          className="wf-input text-sm"
                          style={{ width: 100 }}
                          value={step.exec_timeout_secs ?? ''}
                          onChange={e => updateStep(i, { exec_timeout_secs: e.target.value ? parseInt(e.target.value) : null })}
                          placeholder="300"
                          aria-label={t('wiz.execTimeoutSecs')}
                        />
                      </>
                    )}
                  </div>
                ) : step.step_type?.type === 'BatchApiCall' ? (
                  <div className="wf-batch-api-form">
                    <div className="wf-batch-intro">
                      <Layers size={14} />
                      <div>
                        <strong>{t('wiz.batchApiTitle')}</strong>
                        <p className="text-xs text-muted">{t('wiz.batchApiHint')}</p>
                      </div>
                    </div>
                    {/* QuickApi reference — when set, the runtime loads the
                        saved Quick API and uses its config (per-field overrides
                        from the inline fields below still apply). Lets the
                        user define the call once, reuse across N workflows. */}
                    {availableQuickApis.length > 0 && (
                      <div className="mb-3">
                        <label className="text-xs text-muted mb-1">{t('wiz.batchApiQaPicker')}</label>
                        <select
                          className="wf-select text-sm"
                          value={step.quick_api_id ?? ''}
                          onChange={e => updateStep(i, { quick_api_id: e.target.value || null })}
                          aria-label={t('wiz.batchApiQaPicker')}
                        >
                          <option value="">{t('wiz.batchApiQaPickerInline')}</option>
                          {availableQuickApis.map(qa => (
                            <option key={qa.id} value={qa.id}>
                              {qa.icon} {qa.name} — {qa.api_method ?? 'GET'} {qa.api_endpoint_path}
                            </option>
                          ))}
                        </select>
                        <p className="text-2xs text-ghost mt-1">{t('wiz.batchApiQaPickerHint')}</p>
                      </div>
                    )}
                    {/* Items source — same shape as BatchQP. Accepts JSON array
                        (preferred) or `{{steps.X.data}}` envelope. Per-item
                        templating exposes `{{batch.item.<field>}}`. */}
                    <label className="text-xs text-muted mb-1">{t('wiz.batchApiItemsFrom')} <span className="wf-required">*</span></label>
                    <input
                      className="wf-input text-sm mb-1"
                      value={step.batch_items_from ?? ''}
                      onChange={e => updateStep(i, { batch_items_from: e.target.value || null })}
                      placeholder={t('wiz.batchApiItemsFromPlaceholder')}
                      aria-label={t('wiz.batchApiItemsFrom')}
                    />
                    {i > 0 && (
                      <div className="mt-1 mb-3 text-xs text-ghost flex-wrap flex-row gap-1">
                        <span>{t('wiz.clickToInsert')} :</span>
                        {steps.slice(0, i).map((prev, p) => (
                          <code key={p} className="wf-var-hint-code" style={{ cursor: 'default' }}>
                            {`{{steps.${prev.name}.data}}`}
                          </code>
                        ))}
                      </div>
                    )}
                    <div className="flex-row gap-4 mb-3">
                      <div>
                        <label className="text-xs text-muted">{t('wiz.batchApiConcurrentLimit')}</label>
                        <input
                          type="number" min={1} max={20}
                          className="wf-input text-sm"
                          style={{ width: 80 }}
                          value={step.batch_concurrent_limit ?? ''}
                          onChange={e => updateStep(i, { batch_concurrent_limit: e.target.value ? parseInt(e.target.value) : null })}
                          placeholder="5"
                          aria-label={t('wiz.batchApiConcurrentLimit')}
                        />
                        <p className="text-2xs text-ghost mt-1">{t('wiz.batchApiConcurrentLimitHint')}</p>
                      </div>
                      <div>
                        <label className="text-xs text-muted">{t('wiz.batchApiMaxItems')}</label>
                        <input
                          type="number" min={1} max={500}
                          className="wf-input text-sm"
                          style={{ width: 80 }}
                          value={step.batch_max_items ?? ''}
                          onChange={e => updateStep(i, { batch_max_items: e.target.value ? parseInt(e.target.value) : null })}
                          placeholder="50"
                          aria-label={t('wiz.batchApiMaxItems')}
                        />
                        <p className="text-2xs text-ghost mt-1">{t('wiz.batchApiMaxItemsHint')}</p>
                      </div>
                    </div>
                    {/* Reuse ApiCallStepCard for the request config. The
                        same plugin/endpoint/method/body/extract fields apply
                        — every child fan-out fires a clone of this request
                        with `{{batch.item.X}}` resolved per-item. */}
                    <ApiCallStepCard
                      step={step}
                      onChange={updates => updateStep(i, updates)}
                      availableApiPlugins={availableApiPlugins}
                      projectId={projectId || null}
                      {...apiCardOptions}
                      allowBinaryResponse
                      t={t}
                    />
                  </div>
                ) : step.step_type?.type === 'CollectApiData' ? (() => {
                  const config = step.collect_api_data ?? { sources: [], concurrent_limit: 5 };
                  const setConfig = (collect_api_data: typeof config) => updateStep(i, { collect_api_data });
                  const previewResult = collectPreviewResults[i];
                  const previewEnvelope = readCollectEnvelope(previewResult);
                  const previewData = previewEnvelope?.data;
                  const previewObject = previewData && typeof previewData === 'object' && !Array.isArray(previewData)
                    ? previewData as Record<string, JsonValue>
                    : null;
                  const previewMeta = previewObject?.['meta'] && typeof previewObject['meta'] === 'object' && !Array.isArray(previewObject['meta'])
                    ? previewObject['meta'] as Record<string, JsonValue>
                    : null;
                  const sourceStatuses = Array.isArray(previewMeta?.['sources'])
                    ? previewMeta['sources'].filter((item): item is { [key: string]: JsonValue } => !!item && typeof item === 'object' && !Array.isArray(item))
                    : [];
                  return (
                    <div className="wf-data-pipeline-form" data-testid="collect-api-data-form">
                      <div className="wf-batch-intro">
                        <Database size={14} />
                        <div>
                          <strong>{t('wiz.collectApiTitle')} <HelpTip hint={t('wiz.collectApiQuickApiInfo')} /></strong>
                          <p className="text-xs text-muted">{t('wiz.collectApiHint')}</p>
                        </div>
                      </div>
                      <div className="mb-3">
                        <label className="text-xs text-muted mb-1">{t('wiz.collectApiConcurrency')}</label>
                        <input
                          type="number"
                          min={1}
                          max={20}
                          className="wf-input text-sm"
                          style={{ width: 90 }}
                          value={config.concurrent_limit ?? 5}
                          onChange={e => setConfig({ ...config, concurrent_limit: Math.max(1, Math.min(20, Number(e.target.value) || 1)) })}
                          aria-label={t('wiz.collectApiConcurrency')}
                        />
                      </div>
                      {config.sources.map((source, sourceIndex) => {
                        const selectedQuickApi = availableQuickApis.find(api => api.id === source.quick_api_id);
                        const selectedQuickExec = availableQuickExecs.find(exec => exec.id === source.quick_exec_id);
                        const sourceKind = source.quick_exec
                          ? 'quick_exec_inline'
                          : source.quick_exec_id
                            ? 'quick_exec'
                            : 'quick_api';
                        const quickExecDraft = source.quick_exec ?? {
                          command: '', args: [], timeout_secs: 60, output_format: 'json' as const,
                        };
                        const sourceStatus = sourceStatuses.find(item => item['alias'] === source.alias);
                        const updateSource = (patch: Partial<typeof source>) => setConfig({
                          ...config,
                          sources: config.sources.map((item, index) => index === sourceIndex ? { ...item, ...patch } : item),
                        });
                        return (
                          <div className="wf-data-source-card" key={`${sourceIndex}-${source.quick_api_id}-${source.quick_exec_id}`}>
                            {sourceStatus && (
                              <div className="wf-data-source-status" data-status={String(sourceStatus['status'] ?? 'ERROR').toLowerCase()}>
                                <span>{String(sourceStatus['status'] ?? 'ERROR')}</span>
                                <span>{Number(sourceStatus['duration_ms'] ?? 0)} ms</span>
                                {sourceStatus['error'] ? <span title={String(sourceStatus['error'])}>{String(sourceStatus['summary'] ?? sourceStatus['error'])}</span> : null}
                              </div>
                            )}
                            <div className="wf-data-source-row">
                              <div>
                                <label className="text-2xs text-ghost">{t('wiz.collectSourceType')}</label>
                                <select
                                  className="wf-select text-sm"
                                  value={sourceKind}
                                  aria-label={t('wiz.collectSourceType')}
                                  onChange={event => {
                                    if (event.target.value === 'quick_exec') {
                                      updateSource({ quick_api_id: '', quick_exec_id: '', quick_exec: null });
                                    } else if (event.target.value === 'quick_exec_inline') {
                                      updateSource({
                                        quick_api_id: '',
                                        quick_exec_id: '',
                                        quick_exec: { command: '', args: [], timeout_secs: 60, output_format: 'json' },
                                      });
                                    } else {
                                      updateSource({ quick_api_id: '', quick_exec_id: '', quick_exec: null });
                                    }
                                  }}
                                >
                                  <option value="quick_api">{t('wiz.collectSourceQuickApi')}</option>
                                  <option value="quick_exec">{t('wiz.collectSourceQuickExec')}</option>
                                  <option value="quick_exec_inline">{t('wiz.collectSourceQuickExecInline')}</option>
                                </select>
                              </div>
                              <div>
                                <label className="text-2xs text-ghost">{t('wiz.collectApiAlias')}</label>
                                <input
                                  className="wf-input text-sm"
                                  value={source.alias}
                                  onChange={e => updateSource({ alias: e.target.value.replace(/[^A-Za-z0-9_-]/g, '_') })}
                                  placeholder="adobe_usage"
                                  aria-label={t('wiz.collectApiAlias')}
                                />
                              </div>
                              {sourceKind === 'quick_api' ? <div className="wf-data-source-picker">
                                <label className="text-2xs text-ghost">
                                  {t('wiz.collectApiQuickApi')} <HelpTip hint={t('wiz.collectApiQuickApiInfo')} />
                                </label>
                                <select
                                  className="wf-select text-sm"
                                  value={source.quick_api_id}
                                  aria-label={t('wiz.collectApiQuickApi')}
                                  onChange={e => {
                                    const selected = availableQuickApis.find(api => api.id === e.target.value);
                                    const generatedAlias = selected?.name
                                      .toLowerCase()
                                      .normalize('NFD')
                                      .replace(/[\u0300-\u036f]/g, '')
                                      .replace(/[^a-z0-9_-]+/g, '_')
                                      .replace(/^_+|_+$/g, '');
                                    updateSource({
                                      quick_api_id: e.target.value,
                                      alias: source.alias.trim() ? source.alias : (generatedAlias || `source_${sourceIndex + 1}`),
                                    });
                                  }}
                                >
                                  <option value="">{t('wiz.collectApiSelect')}</option>
                                  {availableQuickApis.map(api => (
                                    <option key={api.id} value={api.id}>{api.icon} {api.name}</option>
                                  ))}
                                </select>
                              </div> : sourceKind === 'quick_exec' ? <div className="wf-data-source-picker">
                                <label className="text-2xs text-ghost">
                                  {t('wiz.collectQuickExecSaved')} <HelpTip hint={t('wiz.collectQuickExecInfo')} />
                                </label>
                                <select
                                  className="wf-select text-sm"
                                  value={source.quick_exec_id}
                                  aria-label={t('wiz.collectQuickExecSaved')}
                                  onChange={event => {
                                    const selected = availableQuickExecs.find(exec => exec.id === event.target.value);
                                    const generatedAlias = selected?.name
                                      .toLowerCase()
                                      .normalize('NFD')
                                      .replace(/[\u0300-\u036f]/g, '')
                                      .replace(/[^a-z0-9_-]+/g, '_')
                                      .replace(/^_+|_+$/g, '');
                                    updateSource({
                                      quick_exec_id: event.target.value,
                                      alias: source.alias.trim() ? source.alias : (generatedAlias || `source_${sourceIndex + 1}`),
                                    });
                                    if (selected?.command) {
                                      setExecAllowlist(previous => previous.includes(selected.command)
                                        ? previous
                                        : [...previous, selected.command]);
                                    }
                                  }}
                                >
                                  <option value="">{t('wiz.collectQuickExecSelect')}</option>
                                  {availableQuickExecs
                                    .filter(exec => !exec.project_id || exec.project_id === projectId)
                                    .map(exec => (
                                    <option key={exec.id} value={exec.id}>{exec.icon} {exec.name}</option>
                                    ))}
                                </select>
                              </div> : <div className="wf-data-source-picker">
                                <label className="text-2xs text-ghost">
                                  {t('wiz.collectQuickExecCommand')} <HelpTip hint={t('wiz.collectQuickExecInfo')} />
                                </label>
                                <input
                                  className="wf-input text-sm"
                                  value={quickExecDraft.command}
                                  onChange={event => {
                                    const command = event.target.value.replace(/[^A-Za-z0-9._-]/g, '');
                                    updateSource({ quick_exec: { ...quickExecDraft, command } });
                                    if (command) setExecAllowlist(previous => previous.includes(command) ? previous : [...previous, command]);
                                  }}
                                  placeholder={t('qe.commandPlaceholder')}
                                  aria-label={t('wiz.collectQuickExecCommand')}
                                />
                              </div>}
                              <label className="wf-data-required-toggle text-xs">
                                <input
                                  type="checkbox"
                                  checked={source.required}
                                  onChange={e => updateSource({ required: e.target.checked })}
                                />
                                {t('wiz.collectApiRequired')}
                              </label>
                              <button
                                type="button"
                                className="wf-icon-btn"
                                onClick={() => setConfig({ ...config, sources: config.sources.filter((_, index) => index !== sourceIndex) })}
                                aria-label={t('common.delete')}
                              ><X size={13} /></button>
                            </div>
                            {sourceKind === 'quick_exec_inline' && source.quick_exec && (
                              <div className="wf-data-quick-exec">
                                <div>
                                  <label className="text-2xs text-ghost">{t('wiz.collectQuickExecArgs')}</label>
                                  <textarea
                                    className="wf-textarea wf-data-quick-exec-args"
                                    value={quickExecDraft.args.join('\n')}
                                    onChange={event => updateSource({
                                      quick_exec: {
                                        ...quickExecDraft,
                                        args: event.target.value.split('\n').filter(argument => argument.length > 0),
                                      },
                                    })}
                                    placeholder={t('qe.argsPlaceholder')}
                                    aria-label={t('wiz.collectQuickExecArgs')}
                                  />
                                  <small>{t('wiz.collectQuickExecArgsHint')}</small>
                                  {/* KT-1017 — the step's one approval also covers its inline sources. */}
                                  <UnmodelledApproval
                                    command={quickExecDraft.command}
                                    args={quickExecDraft.args}
                                    agentWritten={step.exec_agent_written === true}
                                    clearStale={false}
                                    approved={step.exec_unmodelled_args_approved === true}
                                    onChange={approved => editStep(i, current => withOptionalField(current, 'exec_unmodelled_args_approved', approved || undefined))}
                                  />
                                </div>
                                <label>
                                  <span className="text-2xs text-ghost">{t('wiz.collectQuickExecFormat')}</span>
                                  <select
                                    className="wf-select text-sm"
                                    value={quickExecDraft.output_format}
                                    onChange={event => updateSource({
                                      quick_exec: { ...quickExecDraft, output_format: event.target.value as 'json' | 'text' | 'lines' | 'csv' },
                                    })}
                                    aria-label={t('wiz.collectQuickExecFormat')}
                                  >
                                    <option value="json">JSON</option>
                                    <option value="text">{t('wiz.collectQuickExecText')}</option>
                                    <option value="lines">{t('wiz.collectQuickExecLines')}</option>
                                    <option value="csv">{t('wiz.collectQuickExecCsv')}</option>
                                  </select>
                                </label>
                                <label>
                                  <span className="text-2xs text-ghost">{t('wiz.collectQuickExecTimeout')}</span>
                                  <input
                                    type="number"
                                    min={1}
                                    max={1800}
                                    className="wf-input text-sm"
                                    value={quickExecDraft.timeout_secs ?? 60}
                                    onChange={event => updateSource({
                                      quick_exec: { ...quickExecDraft, timeout_secs: Math.max(1, Math.min(1800, Number(event.target.value) || 1)) },
                                    })}
                                    aria-label={t('wiz.collectQuickExecTimeout')}
                                  />
                                </label>
                              </div>
                            )}
                            {sourceKind === 'quick_api' && (selectedQuickApi?.variables?.length ?? 0) > 0 && (
                              <div className="wf-data-source-vars">
                                {selectedQuickApi?.variables?.map(variable => (
                                  <div key={variable.name}>
                                    <label className="text-2xs text-ghost">
                                      {variable.name}{variable.required ? ' *' : ''}
                                    </label>
                                    <input
                                      className="wf-input text-sm"
                                      value={(source.variables ?? {})[variable.name] ?? ''}
                                      onChange={e => updateSource({
                                        variables: { ...(source.variables ?? {}), [variable.name]: e.target.value },
                                      })}
                                      placeholder={i > 0 ? `{{steps.${steps[i - 1].name}.data}}` : variable.placeholder ?? ''}
                                      aria-label={variable.name}
                                    />
                                  </div>
                                ))}
                              </div>
                            )}
                            {sourceKind === 'quick_exec' && (selectedQuickExec?.variables?.length ?? 0) > 0 && (
                              <div className="wf-data-source-vars">
                                {selectedQuickExec?.variables.map(variable => (
                                  <div key={variable.name}>
                                    <label className="text-2xs text-ghost">
                                      {variable.name}{variable.required ? ' *' : ''}
                                    </label>
                                    <input
                                      className="wf-input text-sm"
                                      value={(source.variables ?? {})[variable.name] ?? ''}
                                      onChange={event => updateSource({
                                        variables: { ...(source.variables ?? {}), [variable.name]: event.target.value },
                                      })}
                                      placeholder={i > 0 ? `{{steps.${steps[i - 1].name}.data}}` : variable.placeholder ?? ''}
                                      aria-label={variable.name}
                                    />
                                  </div>
                                ))}
                              </div>
                            )}
                          </div>
                        );
                      })}
                      <button
                        type="button"
                        className="wf-btn-secondary mt-2"
                        onClick={() => setConfig({
                          ...config,
                          sources: [...config.sources, {
                            alias: '',
                            quick_api_id: '',
                            quick_exec_id: '',
                            quick_exec: null,
                            required: true,
                            variables: {},
                          }],
                        })}
                      ><Plus size={13} /> {t('wiz.collectApiAdd')}</button>
                      <div className="wf-data-test-actions">
                        <button
                          type="button"
                          className="wf-btn-primary"
                          disabled={collectPreviewingIndex !== null || config.sources.length === 0 || config.sources.some(source => !source.alias.trim() || (
                            source.quick_exec
                              ? !source.quick_exec.command.trim()
                              : !source.quick_api_id && !source.quick_exec_id
                          ))}
                          onClick={() => void testCollectApiData(i)}
                          aria-label={t('wiz.collectApiTest')}
                        >
                          {collectPreviewingIndex === i ? <Loader2 size={13} className="spin" /> : <Play size={13} />}
                          {collectPreviewingIndex === i ? t('wiz.collectApiTesting') : t('wiz.collectApiTest')}
                        </button>
                        <span className="text-xs text-ghost">{t('wiz.collectApiTestHint')}</span>
                      </div>
                      {previewResult && (
                        <div className="wf-data-test-result" data-status={(previewEnvelope?.status ?? 'ERROR').toLowerCase()}>
                          <div className="wf-data-test-result-head">
                            <strong>{previewEnvelope?.summary || (previewResult.error ?? t('wiz.collectApiResult'))}</strong>
                            <span>{previewResult.duration_ms} ms · {previewEnvelope?.status ?? 'ERROR'}</span>
                          </div>
                          {previewData !== undefined ? (
                            <pre>{JSON.stringify(previewData, null, 2)}</pre>
                          ) : (
                            <p className="text-xs text-danger">{previewResult.error}</p>
                          )}
                        </div>
                      )}
                      {!focusedStepOnly && (
                        <div className="wf-collect-next-steps">
                          <strong>{t('wiz.collectApiNextTitle')}</strong>
                          <p>{t('wiz.collectApiNextHint')}</p>
                          <div>
                            <button type="button" className="wf-collect-next-card" onClick={() => insertDataPipelineStep(i, 'TransformData')}>
                              <Shuffle size={16} />
                              <span><strong>{t('wiz.collectApiAddTransform')}</strong><small>{t('wiz.collectApiAddTransformHint')}</small></span>
                              <HelpTip hint={t('wiz.collectApiAddTransformInfo')} />
                            </button>
                            <button type="button" className="wf-collect-next-card" onClick={() => insertDataPipelineStep(i, 'PublishPageData')}>
                              <FileText size={16} />
                              <span><strong>{t('wiz.collectApiAddPage')}</strong><small>{t('wiz.collectApiAddPageHint')}</small></span>
                              <HelpTip hint={t('wiz.collectApiAddPageInfo')} />
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })() : step.step_type?.type === 'TransformData' ? (() => {
                  const config = step.transform_data ?? {
                    input_from: i > 0 ? `steps.${steps[i - 1].name}.data` : '',
                    fields: [],
                  };
                  const setConfig = (transform_data: typeof config) => {
                    updateStep(i, { transform_data });
                    scheduleTransformPreview(i, transform_data.fields);
                  };
                  const operations = ['copy', 'count', 'sum', 'average', 'min', 'max', 'first', 'last'] as const;
                  let sampleData: JsonValue | undefined;
                  try {
                    if (transformPreviewSamples[i]?.trim()) sampleData = JSON.parse(transformPreviewSamples[i]);
                  } catch {
                    sampleData = undefined;
                  }
                  const businessSources = sampleData && typeof sampleData === 'object' && !Array.isArray(sampleData)
                    ? (sampleData as Record<string, JsonValue>)['sources']
                    : undefined;
                  const hasBusinessSources = !!businessSources && typeof businessSources === 'object' && !Array.isArray(businessSources);
                  const sourceTreePath = (path: string) => path === '$' ? '$.sources' : `$.sources${path.slice(1)}`;
                  const addMapping = (path: string) => {
                    if (config.fields.some(field => field.source === path)) return;
                    const baseTarget = jsonPathToTarget(path);
                    let target = baseTarget;
                    let suffix = 2;
                    while (config.fields.some(field => field.target === target)) target = `${baseTarget}_${suffix++}`;
                    const fields: TransformDataField[] = [...config.fields, {
                      target,
                      source: path,
                      operation: 'copy',
                      fallback: null,
                      value_type: null,
                    }];
                    setConfig({ ...config, fields });
                  };
                  const useAllSources = () => {
                    if (!sampleData || typeof sampleData !== 'object' || Array.isArray(sampleData)) return;
                    const sources = (sampleData as Record<string, JsonValue>)['sources'];
                    if (!sources || typeof sources !== 'object' || Array.isArray(sources)) return;
                    const sourceFields = Object.keys(sources)
                      .map(jsonPathForSource)
                      .map(path => ({
                        target: jsonPathToTarget(path),
                        source: path,
                        operation: 'copy' as const,
                        fallback: null,
                        value_type: null,
                      }));
                    if (sourceFields.length > 0) setConfig({ ...config, fields: sourceFields });
                  };
                  return (
                    <div className="wf-data-pipeline-form" data-testid="transform-data-form">
                      <div className="wf-batch-intro">
                        <Shuffle size={14} />
                        <div>
                          <strong>{t('wiz.transformDataTitle')}</strong>
                          <p className="text-xs text-muted">{t('wiz.transformDataHint')}</p>
                        </div>
                      </div>
                      <label className="text-xs text-muted mb-1">{t('wiz.transformDataInput')} <span className="wf-required">*</span></label>
                      <select
                        className="wf-select text-sm"
                        value={config.input_from}
                        onChange={e => setConfig({ ...config, input_from: e.target.value })}
                        aria-label={t('wiz.transformDataInput')}
                      >
                        <option value="">{t('wiz.transformDataInputSelect')}</option>
                        {steps.slice(0, i).map((previous, p) => (
                          <option value={`steps.${previous.name}.data`} key={p}>
                            {previous.name} · {previous.step_type?.type ?? t('wiz.stepTypeAgent')}
                          </option>
                        ))}
                      </select>
                      <div className="wf-data-test-actions">
                        <button
                          type="button"
                          className="wf-btn-primary"
                          disabled={!config.input_from || collectPreviewingIndex !== null || transformPreviewingIndex !== null}
                          onClick={() => void testPipelineToTransform(i)}
                          aria-label={t('wiz.transformDataTestPipeline')}
                        >
                          {(collectPreviewingIndex !== null || transformPreviewingIndex === i) ? <Loader2 size={13} className="spin" /> : <Play size={13} />}
                          {t('wiz.transformDataTestPipeline')}
                        </button>
                        <span className="text-xs text-ghost">{t('wiz.transformDataTestHint')}</span>
                      </div>
                      {sampleData === undefined ? (
                        <div className="wf-transform-empty-sample">
                          <Database size={16} />
                          <span>{t('wiz.transformDataNoSample')}</span>
                        </div>
                      ) : (
                        <>
                        <div className="wf-transform-selection-summary">
                          <strong>{tp('wiz.transformDataMappingsActive', config.fields.length)}</strong>
                          <span>{t('wiz.transformDataMappingsExplain')}</span>
                          {config.fields.length > 0 && (
                            <>
                              <div className="wf-transform-selection-list">
                                {config.fields.map((field, fieldIndex) => (
                                  <code key={`${field.target}-${fieldIndex}`}>{field.target || '…'} ← {field.source}</code>
                                ))}
                              </div>
                              <button
                                type="button"
                                className="wf-btn-ghost wf-transform-clear-selection"
                                onClick={() => setConfig({ ...config, fields: [] })}
                              >
                                <X size={12} /> {t('wiz.transformDataClearMappings')}
                              </button>
                            </>
                          )}
                        </div>
                        <div className="wf-transform-mapper">
                          <section className="wf-transform-mapper-panel">
                            <div className="wf-transform-mapper-head">
                              <div>
                                <strong>{t('wiz.transformDataSourceTree')}</strong>
                                <p className="text-2xs text-ghost">{t('wiz.transformDataPickHint')}</p>
                              </div>
                              <button type="button" className="wf-btn-ghost" onClick={useAllSources}>
                                <Plus size={12} /> {t('wiz.transformDataAddAllSources')}
                              </button>
                            </div>
                            {hasBusinessSources ? (
                              <JsonTreeViewer data={businessSources} onPick={path => addMapping(sourceTreePath(path))} />
                            ) : (
                              <p className="text-xs text-ghost">{t('wiz.transformDataNoBusinessSources')}</p>
                            )}
                          </section>
                          <section className="wf-transform-mapper-panel">
                            <div className="wf-transform-output-head">
                              <strong>{t('wiz.transformDataOutputTitle')}</strong>
                              <span>{tp('wiz.transformDataMappingCount', config.fields.length)}</span>
                            </div>
                            <p className="text-2xs text-ghost">{t('wiz.transformDataOutputExplain')}</p>
                            {transformPreviewResults[i] ? (
                              <pre data-error={!!transformPreviewResults[i].error}>
                                {transformPreviewResults[i].error ?? JSON.stringify(transformPreviewResults[i].value, null, 2)}
                              </pre>
                            ) : (
                              <p className="text-xs text-ghost">{t('wiz.transformDataOutputWaiting')}</p>
                            )}
                          </section>
                        </div>
                        </>
                      )}
                      {config.fields.map((field, fieldIndex) => {
                        const updateField = (patch: Partial<typeof field>) => setConfig({
                          ...config,
                          fields: config.fields.map((item, index) => index === fieldIndex ? { ...item, ...patch } : item),
                        });
                        return (
                          <div className="wf-transform-field" key={fieldIndex}>
                            <input
                              className="wf-input text-sm"
                              value={field.target}
                              onChange={e => updateField({ target: e.target.value })}
                              placeholder={t('wiz.transformDataTarget')}
                              aria-label={t('wiz.transformDataTarget')}
                            />
                            <input
                              className="wf-input text-sm wf-transform-source"
                              value={field.source}
                              onChange={e => updateField({ source: e.target.value })}
                              placeholder="$.sources.adobe.total"
                              aria-label={t('wiz.transformDataSource')}
                            />
                            <select
                              className="wf-select text-sm"
                              value={field.operation}
                              onChange={e => updateField({ operation: e.target.value as typeof field.operation })}
                              aria-label={t('wiz.transformDataOperation')}
                            >
                              {operations.map(operation => <option key={operation} value={operation}>{operation}</option>)}
                            </select>
                            <select
                              className="wf-select text-sm"
                              value={field.value_type ?? ''}
                              onChange={e => {
                                const value = e.target.value;
                                updateField({ value_type: value === 'string' || value === 'number' || value === 'boolean' ? value : null });
                              }}
                              aria-label={t('wiz.transformDataType')}
                            >
                              <option value="">{t('wiz.transformDataPreserve')}</option>
                              <option value="string">{t('wiz.varType.string')}</option>
                              <option value="number">{t('wiz.varType.number')}</option>
                              <option value="boolean">{t('wiz.varType.boolean')}</option>
                            </select>
                            <button
                              type="button"
                              className="wf-icon-btn"
                              onClick={() => setConfig({ ...config, fields: config.fields.filter((_, index) => index !== fieldIndex) })}
                              aria-label={t('common.delete')}
                            ><X size={13} /></button>
                          </div>
                        );
                      })}
                      <button
                        type="button"
                        className="wf-btn-secondary mt-2"
                        onClick={() => setConfig({
                          ...config,
                          fields: [...config.fields, {
                            target: '',
                            source: '$',
                            operation: 'copy',
                            fallback: null,
                            value_type: null,
                          }],
                        })}
                      ><Plus size={13} /> {t('wiz.transformDataAdd')}</button>
                      <details className="wf-transform-preview mt-3">
                        <summary>{t('wiz.transformDataAdvancedSample')}</summary>
                        <label className="text-xs text-muted mb-1">{t('wiz.transformDataPreviewSample')}</label>
                        <textarea
                          className="wf-textarea text-sm"
                          rows={7}
                          style={{ fontFamily: 'var(--kr-font-mono)' }}
                          value={transformPreviewSamples[i] ?? ''}
                          onChange={e => {
                            const raw = e.target.value;
                            setTransformPreviewSamples(prev => ({ ...prev, [i]: raw }));
                            setTransformPreviewResults(prev => {
                              const next = { ...prev };
                              delete next[i];
                              return next;
                            });
                            try {
                              scheduleTransformPreview(i, config.fields, JSON.parse(raw));
                            } catch {
                              // Keep the editable draft visible; preview reports on explicit click.
                            }
                          }}
                          placeholder={'{"sources":{"adobe":{"total":1240}}}'}
                          aria-label={t('wiz.transformDataPreviewSample')}
                        />
                        <button
                          type="button"
                          className="wf-btn-secondary mt-2"
                          disabled={!transformPreviewSamples[i]?.trim() || !config.fields.length || transformPreviewingIndex !== null}
                          onClick={() => void previewTransformData(i)}
                        >
                          {transformPreviewingIndex === i ? <Loader2 size={13} className="spin" /> : <Zap size={13} />}
                          {t('wiz.transformDataPreviewRun')}
                        </button>
                      </details>
                    </div>
                  );
                })() : step.step_type?.type === 'JsonData' ? (() => {
                  // Source de données déterministe — payload littéral, 0 token,
                  // 0 réseau. Valide le JSON live pour signaler les erreurs avant
                  // le save. Pas de templating runtime : la valeur est retournée
                  // telle quelle, ce qui permet à un BatchQuickPrompt aval de
                  // consommer `{{steps.<name>.data}}` exactement comme s'il
                  // venait d'une vraie API.
                  const raw = step.json_data_payload === null || step.json_data_payload === undefined
                    ? ''
                    : JSON.stringify(step.json_data_payload, null, 2);
                  let parseError: string | null = null;
                  let summary: string | null = null;
                  if (raw.trim()) {
                    try {
                      const parsed = JSON.parse(raw);
                      if (Array.isArray(parsed)) {
                        summary = tp('wiz.jsonDataSummaryArray', parsed.length);
                      } else if (parsed && typeof parsed === 'object') {
                        summary = tp('wiz.jsonDataSummaryObject', Object.keys(parsed).length);
                      } else {
                        summary = t('wiz.jsonDataSummaryScalar');
                      }
                    } catch (e) {
                      parseError = (e as Error).message;
                    }
                  }
                  return (
                    <div className="wf-json-data-form">
                      <div className="wf-batch-intro">
                        <Braces size={14} />
                        <div>
                          <strong>{t('wiz.jsonDataTitle')}</strong>
                          <p className="text-xs text-muted">{t('wiz.jsonDataHint')}</p>
                        </div>
                      </div>
                      <label className="text-xs text-muted mb-1">
                        {t('wiz.jsonDataPayload')} <span className="wf-required">*</span>
                      </label>
                      <textarea
                        className="wf-textarea text-sm"
                        rows={10}
                        style={{ fontFamily: 'var(--kr-font-mono)' }}
                        value={raw}
                        data-invalid={parseError !== null || !raw.trim()}
                        onChange={e => {
                          const next = e.target.value;
                          if (!next.trim()) {
                            updateStep(i, { json_data_payload: null });
                            return;
                          }
                          // On garde la string exacte si elle ne parse pas — on
                          // la stocke quand même via le state pour que le user
                          // ne perde pas son édition. Mais comme le model est
                          // `unknown | null`, on ne peut PAS y mettre une string
                          // brute (sinon downstream batch lit du non-JSON). Solution :
                          // on tente le parse, et on stocke null si échec — le
                          // textarea garde le texte brut côté DOM tant qu'il n'a
                          // pas perdu le focus.
                          try {
                            const parsed = JSON.parse(next);
                            updateStep(i, { json_data_payload: parsed });
                          } catch {
                            // Parse échoue → on tag invalide via data-invalid,
                            // mais on n'écrase pas json_data_payload. Le user
                            // doit corriger pour que la valeur soit consommée
                            // par le runner.
                          }
                        }}
                        placeholder={t('wiz.jsonDataPlaceholder')}
                        aria-label={t('wiz.jsonDataPayload')}
                      />
                      {parseError && (
                        <div className="wf-restricted-warning" style={{ marginTop: 6 }}>
                          <AlertTriangle size={12} />
                          <span>{t('wiz.jsonDataParseError')} {parseError}</span>
                        </div>
                      )}
                      {!parseError && summary && (
                        <p className="text-2xs text-ghost mt-1">{summary}</p>
                      )}
                      <p className="text-2xs text-ghost mt-2">{t('wiz.jsonDataNoTemplating')}</p>
                    </div>
                  );
                })() : step.step_type?.type === 'TaskBoard' ? (
                  <div className="wf-json-data-form" data-testid="task-board-form">
                    <div className="wf-batch-intro">
                      <Columns3 size={14} />
                      <span>{t('wiz.stepTypeTaskBoardHint')}</span>
                    </div>
                    {(() => {
                      const tagProblem = taskBoardTagProblem(step.task_board?.tag);
                      const tagId = `wiz-step-${i}-task-board-tag`;
                      return (
                        <>
                          <label className="wf-label" htmlFor={tagId}>
                            {t('wiz.taskBoardTagLabel')} <span aria-hidden="true">*</span>
                          </label>
                          <input
                            id={tagId}
                            className="wf-input"
                            data-testid="task-board-tag"
                            aria-label={t('wiz.taskBoardTagLabel')}
                            value={step.task_board?.tag ?? ''}
                            aria-invalid={tagProblem !== null}
                            aria-describedby={`${tagId}-rule`}
                            onChange={e => updateStep(i, {
                              task_board: {
                                operation: 'read', task: '', before: '', column: '', title: '', description: '', tags: '',
                                ...step.task_board,
                                tag: e.target.value,
                              },
                            })}
                          />
                          <div id={`${tagId}-rule`} className="wf-field-hint">{t('wiz.taskBoardTagRule')}</div>
                          <div className="wf-field-hint" data-testid="task-board-operation">
                            {t('wiz.taskBoardOperation', step.task_board?.operation ?? 'read')}
                          </div>
                          {tagProblem && (
                            <div className="wf-restricted-warning wf-task-board-tag-reason" data-testid="task-board-tag-reason">
                              <AlertTriangle size={12} />
                              <span>{t(tagProblem === 'missing' ? 'wiz.taskBoardTagMissing' : 'wiz.taskBoardTagInvalid')}</span>
                            </div>
                          )}
                        </>
                      );
                    })()}
                  </div>
                ) : step.step_type?.type === 'PublishPageData' ? (() => {
                  const config = step.page_publish ?? { page_id: '', writes: [] };
                  const selectedPage = availablePages.find(page => page.id === config.page_id);
                  const setConfig = (page_publish: typeof config) => updateStep(i, { page_publish });
                  return (
                    <div className="wf-json-data-form" data-testid="publish-page-form">
                      <div className="wf-batch-intro">
                        <FileText size={14} />
                        <div>
                          <strong>{t('wiz.publishPageTitle')} <HelpTip hint={t('wiz.publishPagePickerInfo')} /></strong>
                          <p className="text-xs text-muted">{t('wiz.publishPageHint')}</p>
                        </div>
                      </div>
                      <label className="text-xs text-muted mb-1">
                        {t('wiz.publishPagePicker')} <span className="wf-required">*</span>
                        {' '}<HelpTip hint={t('wiz.publishPagePickerInfo')} />
                      </label>
                      <select
                        className="wf-select text-sm"
                        value={config.page_id}
                        onChange={e => setConfig({ ...config, page_id: e.target.value })}
                        aria-label={t('wiz.publishPagePicker')}
                      >
                        <option value="">{t('wiz.publishPagePickerEmpty')}</option>
                        {availablePages.map(page => <option key={page.id} value={page.id}>{page.title}</option>)}
                      </select>
                      {selectedPage && (
                        <div className="wf-page-selected-link">
                          <div>
                            <strong>{selectedPage.title}</strong>
                            <span>{t('wiz.publishPageSharedHint')}</span>
                          </div>
                          <CopyIdPill id={selectedPage.id} title={t('wiz.publishPageCopyId', selectedPage.title)} />
                          {onNavigatePage && (
                            <button type="button" className="wf-btn-ghost" {...newTabClickProps(livePagePath(selectedPage.id))} onClick={() => onNavigatePage(selectedPage.id)}>
                              <FileText size={12} /> {t('wiz.publishPageOpen')}
                            </button>
                          )}
                        </div>
                      )}

                      <div className="wf-batch-info mt-3">
                        <Info size={12} />
                        <span>{t('wiz.publishPageCreateHint')}</span>
                      </div>
                      <div className="flex-row gap-2 mt-2">
                        <input
                          className="wf-input flex-1 text-sm"
                          value={pageDraftTitles[i] ?? ''}
                          onChange={e => setPageDraftTitles(prev => ({ ...prev, [i]: e.target.value }))}
                          placeholder={t('wiz.publishPageCreatePlaceholder')}
                          aria-label={t('wiz.publishPageCreatePlaceholder')}
                        />
                        <button
                          type="button"
                          className="wf-btn-secondary"
                          disabled={!pageDraftTitles[i]?.trim() || pageCreatingIndex !== null}
                          onClick={() => void createStarterPage(i)}
                        >
                          {pageCreatingIndex === i ? <Loader2 size={13} className="spin" /> : <Plus size={13} />}
                          {t('wiz.publishPageCreate')}
                        </button>
                        <button type="button" className="wf-btn-secondary" onClick={() => setPageImportIndex(i)}>
                          {t('pages.import.title')}
                        </button>
                      </div>

                      {selectedPage && config.writes.map((write, writeIndex) => {
                        const updateWrite = (patch: Partial<typeof write>) => setConfig({
                          ...config,
                          writes: config.writes.map((item, index) => index === writeIndex ? { ...item, ...patch } : item),
                        });
                        return (
                          <div className="wf-page-write" key={writeIndex}>
                            <input className="wf-input text-sm" value={write.dataset} onChange={e => updateWrite({ dataset: e.target.value })} placeholder={t('wiz.pageWrite.dataset')} aria-label={t('wiz.pageWrite.dataset')} />
                            <select className="wf-select text-sm" value={write.operation} onChange={e => updateWrite({ operation: e.target.value as typeof write.operation })} aria-label={t('wiz.pageWrite.operation')}>
                              <option value="replace">{t('wiz.pageWrite.op.replace')}</option><option value="append">{t('wiz.pageWrite.op.append')}</option><option value="upsert">{t('wiz.pageWrite.op.upsert')}</option><option value="clear">{t('wiz.pageWrite.op.clear')}</option>
                            </select>
                            <input className="wf-input text-sm" disabled={write.operation === 'clear'} value={write.value_from} onChange={e => updateWrite({ value_from: e.target.value })} placeholder={i > 0 ? `steps.${steps[i - 1].name}.data` : t('wiz.pageWrite.triggerSource')} aria-label="value_from" />
                            <button aria-label={t('common.delete')} type="button" className="wf-icon-btn" onClick={() => setConfig({ ...config, writes: config.writes.filter((_, index) => index !== writeIndex) })}><X size={13} /></button>
                          </div>
                        );
                      })}
                      {selectedPage && (
                        <button type="button" className="wf-btn-secondary mt-2" onClick={() => setConfig({
                          ...config,
                          writes: [...config.writes, { dataset: 'summary', operation: 'replace', value_from: i > 0 ? `steps.${steps[i - 1].name}.data` : 'trigger', observed_at: null, dedupe_key: null, key_field: null }],
                        })}><Plus size={13} /> {t('wiz.publishPageAddWrite')}</button>
                      )}
                    </div>
                  );
                })() : step.step_type?.type === 'DelegateSubtasks' ? (
                  <DelegateSubtasksSummary step={step} />
                ) : step.step_type?.type === 'SubWorkflow' || step.step_type?.type === 'TriggerWorkflow' ? (() => {
                  // Phase 1c — pick the workflow to run as a nested child run.
                  // Self is excluded (the most obvious cycle); deeper cycles +
                  // "no Gate inside" + depth are enforced server-side at save.
                  // A TriggerWorkflow run is independent: it may loop back to itself.
                  const isTrigger = step.step_type?.type === 'TriggerWorkflow';
                  const selectableWfs = isTrigger
                    ? availableWorkflows
                    : availableWorkflows.filter(w => w.id !== editWorkflow?.id);
                  const selected = availableWorkflows.find(w => w.id === step.sub_workflow_id) ?? null;
                  // Decomposed-preset case: the child doesn't exist yet — the
                  // step carries an `@bundle:<id>` sentinel resolved at save by
                  // the bundle endpoint. Surface it as a synthetic, selected
                  // option (not "unset") matching the pending child's name.
                  const bundleRef = step.sub_workflow_id?.startsWith('@bundle:')
                    ? step.sub_workflow_id.slice('@bundle:'.length) : null;
                  const pendingChild = bundleRef
                    ? pendingChildWorkflows.find(c => c.bundleId === bundleRef) ?? null : null;
                  return (
                    <div className="wf-sub-workflow-form">
                      <div className="wf-batch-intro">
                        {isTrigger ? <Play size={14} /> : <GitBranch size={14} />}
                        <div>
                          <strong>{t(isTrigger ? 'wiz.triggerWorkflowTitle' : 'wiz.subWorkflowTitle')}</strong>
                          <p className="text-xs text-muted">{t(isTrigger ? 'wiz.triggerWorkflowHint' : 'wiz.subWorkflowHint')}</p>
                        </div>
                      </div>
                      <label className="text-xs text-muted mb-1">
                        {t('wiz.subWorkflowPicker')} <span className="wf-required">*</span>
                      </label>
                      <select
                        className="wf-select text-sm"
                        value={step.sub_workflow_id ?? ''}
                        data-invalid={!step.sub_workflow_id}
                        onChange={e => updateStep(i, { sub_workflow_id: e.target.value || null })}
                        aria-label={t('wiz.subWorkflowPicker')}
                      >
                        <option value="">{t('wiz.subWorkflowPickerPlaceholder')}</option>
                        {bundleRef && (
                          <option value={step.sub_workflow_id ?? ''}>
                            ↳ {pendingChild ? pendingChild.name : bundleRef} {t('wiz.subWorkflowBundleNew')}
                          </option>
                        )}
                        {selectableWfs.map(w => (
                          <option key={w.id} value={w.id}>{w.name}</option>
                        ))}
                      </select>
                      {selectableWfs.length === 0 && !bundleRef && (
                        <p className="text-2xs text-ghost mt-1">{t('wiz.subWorkflowNone')}</p>
                      )}
                      {pendingChild && (
                        <p className="text-2xs text-ghost mt-2">
                          {tp('wiz.subWorkflowBundleNote', pendingChild.steps.length)}
                        </p>
                      )}
                      {selected && (
                        <p className="text-2xs text-ghost mt-2">
                          {tp('wiz.subWorkflowSelected', selected.step_count, selected.name)}
                        </p>
                      )}
                      <ChildWorkflowVariablesEditor
                        targetId={step.sub_workflow_id}
                        value={step.sub_workflow_variables ?? {}}
                        onChange={next => updateStep(i, { sub_workflow_variables: next })}
                      />
                      <p className="text-2xs text-ghost mt-2">{t(isTrigger ? 'wiz.triggerWorkflowConstraints' : 'wiz.subWorkflowConstraints')}</p>
                    </div>
                  );
                })() : (() => {
                  // 0.7+ — Quick Prompt reference UX. Quand un QP est sélectionné,
                  // le textarea + les hints sont cachés derrière un <details>
                  // "Personnaliser pour ce step" pour ne pas suggérer qu'il
                  // faut TOUT remplir. Le récap du QP montre ce qui sera utilisé.
                  // Le disclosure s'ouvre auto si l'utilisateur a déjà overridé.
                  const selectedQp = step.quick_prompt_id
                    ? availableQuickPrompts.find(qp => qp.id === step.quick_prompt_id) ?? null
                    : null;
                  // 0.8.6 — defensive: `prompt_template` may be undefined
                  // right after a step-type swap (Agent → other → Agent
                  // wipes type-specific fields in `swapStepType`). Pre-fix
                  // crashed "Cannot read properties of undefined (reading
                  // 'trim')". Optional-chaining + nullish-coalesce keeps
                  // the render safe ; `swapStepType` also now seeds the
                  // default `''` when entering Agent.
                  const hasInlineOverride = !!step.prompt_template?.trim();
                  return (
                  <section className="wf-agent-prompt-config">
                    <header className="wf-agent-prompt-header">
                      <span className="wf-agent-prompt-icon" aria-hidden="true"><Bot size={15} /></span>
                      <div>
                        <strong>{t('wiz.agentPromptTitle')}</strong>
                        <p>{t('wiz.agentPromptHint')}</p>
                      </div>
                    </header>
                    <div className="wf-agent-prompt-body">
                    {(
                      <div className="wf-agent-prompt-source">
                        <label className="wf-selector-label">
                          {t('wiz.agentQpPicker')} <HelpTip hint={t('wiz.agentQpPickerInfo')} />
                        </label>
                        <select
                          className="wf-select text-sm"
                          value={step.quick_prompt_id ?? ''}
                          onChange={e => updateStep(i, { quick_prompt_id: e.target.value || null, quick_prompt_version: null })}
                          aria-label={t('wiz.agentQpPicker')}
                        >
                          <option value="">{t('wiz.agentQpPickerInline')}</option>
                          {availableQuickPrompts.map(qp => (
                            <option key={qp.id} value={qp.id}>
                              {qp.icon} {qp.name}
                            </option>
                          ))}
                        </select>
                        {availableQuickPrompts.length === 0 && (
                          <p className="text-2xs text-ghost mt-1">{t('wiz.agentQpPickerNone')}</p>
                        )}
                        {selectedQp && (
                          <QuickPromptVersionPin
                            qpId={selectedQp.id}
                            qpName={selectedQp.name}
                            value={step.quick_prompt_version}
                            onChange={version => updateStep(i, { quick_prompt_version: version })}
                          />
                        )}
                        {selectedQp && (
                          <div className="wf-qref-banner">
                            <div className="wf-qref-banner-header">
                              <strong>🔗 {t('wiz.agentQpInheritedFrom').replace('{0}', selectedQp.name)}</strong>
                              {hasInlineOverride && (
                                <span className="wf-qref-override-badge" title={t('wiz.qrefOverrideActiveHint')}>
                                  🔓 {t('wiz.qrefOverrideActive')}
                                </span>
                              )}
                            </div>
                            <div className="wf-qref-banner-body">
                              <div className="wf-qref-field">
                                <span className="wf-qref-field-label">{t('wiz.qrefPreview')}</span>
                                <code className="wf-qref-field-value">
                                  {selectedQp.prompt_template.length > 200
                                    ? selectedQp.prompt_template.slice(0, 200) + '…'
                                    : selectedQp.prompt_template || <em>{t('wiz.qrefEmpty')}</em>}
                                </code>
                              </div>
                              {selectedQp.variables.length > 0 && (
                                <div className="wf-qref-field">
                                  <span className="wf-qref-field-label">{t('wiz.qrefVars')}</span>
                                  <span className="wf-qref-field-value">
                                    {selectedQp.variables.map(v => (
                                      <code key={v.name} className="wf-qref-var-chip">{`{{${v.name}}}`}</code>
                                    ))}
                                  </span>
                                </div>
                              )}
                            </div>
                            <p className="wf-qref-hint">{t('wiz.agentQpInheritedHint')}</p>
                          </div>
                        )}
                      </div>
                    )}
                    {/* Quand un QP est référencé, on enroule le textarea +
                        ses hints dans un <details> pour cacher le bruit
                        visuel par défaut. Open auto si override actif. */}
                    {selectedQp ? (
                      <details className="wf-qref-override" open={hasInlineOverride}>
                        <summary className="wf-qref-override-summary">
                          ✏️ {t('wiz.qrefOverridePromptToggle')}
                        </summary>
                        <div className="wf-qref-override-body">
                          <MarkdownEditor content={step.prompt_template}>
                            <textarea
                              id={`wf-step-prompt-${i}`}
                              ref={el => { promptTextareaRefs.current[i] = el; }}
                              className="wf-textarea"
                              rows={3}
                              value={step.prompt_template}
                              onChange={e => updateStep(i, { prompt_template: e.target.value })}
                              placeholder={t('wiz.agentQpOverridePlaceholder')}
                              aria-label={t('wiz.promptLabel')}
                            />
                          </MarkdownEditor>
                        </div>
                      </details>
                    ) : (
                    <div className="wf-markdown-prompt-field">
                      <label className="wf-selector-label" htmlFor={`wf-step-prompt-${i}`}>
                        {t('wiz.promptLabel')}
                      </label>
                      <MarkdownEditor content={step.prompt_template}>
                        <textarea
                          id={`wf-step-prompt-${i}`}
                          ref={el => { promptTextareaRefs.current[i] = el; }}
                          className="wf-textarea"
                          rows={3}
                          value={step.prompt_template}
                          onChange={e => updateStep(i, { prompt_template: e.target.value })}
                          aria-label={t('wiz.promptLabel')}
                          placeholder={i === 0
                            ? t('wiz.promptPlaceholderFirst')
                            : t('wiz.promptPlaceholderNext')
                          }
                        />
                      </MarkdownEditor>
                    </div>
                    )}
                    {/* Hint: available variables for this step (clickable) */}
                    {i > 0 && (
                      <div className="mt-2 text-xs text-ghost flex-wrap flex-row gap-1">
                        <span>{t('wiz.clickToInsert')} :</span>
                        <code
                          className="wf-var-hint-code"
                          onClick={() => insertVarAtCursor(i, '{{previous_step.output}}')}
                          title={t('wiz.prevOutput')}
                        >{'{{previous_step.output}}'}</code>
                        {steps.slice(0, i).map((prev, p) => (
                          <code
                            key={p}
                            className="wf-var-hint-code"
                            onClick={() => insertVarAtCursor(i, `{{steps.${prev.name}.output}}`)}
                            title={`${t('wiz.namedOutput')}: ${prev.name}`}
                          >{`{{steps.${prev.name}.output}}`}</code>
                        ))}
                      </div>
                    )}
                    {/* B3 (0.7.0 UX pass) — STATE pédagogie chips.
                        Trois personas (Marie, Antony, Cyndie) ont flaggé
                        que la convention `---STATE:k=v---` est invisible.
                        On la matérialise via 2 chips conditionnelles :
                          (a) cette étape Goto vers un Agent → chip pour
                              insérer l'instruction "écris ---STATE:---"
                              dans le prompt (auto-clé `last_<this_name>`)
                          (b) cette étape est cible d'un Goto Agent → chip
                              pour insérer `{{state.last_<source_name>}}`
                              au curseur dans le prompt
                        Le user voit la convention, l'apprend, garde le
                        contrôle (transparence vs auto-magie). */}
                    {(() => {
                      const myName = step.name;
                      // Cibles Agent atteignables via Goto depuis CE step.
                      const gotoTargets = (step.on_result ?? [])
                        .filter(r => r.action.type === 'Goto')
                        .map(r => r.action.type === 'Goto' ? r.action.step_name : '')
                        .filter(name => name && name !== myName)
                        .map(name => steps.find(s => s.name === name))
                        .filter((s): s is WorkflowStep => !!s && (!s.step_type || s.step_type.type === 'Agent'));
                      // Sources Agent qui Goto vers CE step.
                      const gotoSources = steps
                        .filter(s => s.name !== myName)
                        .filter(s => !s.step_type || s.step_type.type === 'Agent')
                        .filter(s => (s.on_result ?? []).some(r =>
                          r.action.type === 'Goto' && r.action.step_name === myName));
                      if (gotoTargets.length === 0 && gotoSources.length === 0) return null;
                      return (
                        <div className="wf-state-chips mt-2">
                          {gotoTargets.length > 0 && (
                            <div className="flex-wrap flex-row gap-2 items-center">
                              <span className="text-xs text-ghost">{t('wiz.stateChipsLoopOut')}</span>
                              {gotoTargets.map(target => {
                                const stateKey = `last_${myName}`;
                                const block = t('wiz.stateInstructionBlock')
                                  .replace('{key}', stateKey)
                                  .replace('{target}', target.name);
                                return (
                                  <button
                                    key={target.name}
                                    type="button"
                                    className="wf-state-chip"
                                    onClick={() => appendPromptBlock(i, block)}
                                    title={t('wiz.stateChipWriteHint').replace('{key}', stateKey)}
                                  >
                                    + {t('wiz.stateChipWrite').replace('{key}', stateKey)}
                                  </button>
                                );
                              })}
                            </div>
                          )}
                          {gotoSources.length > 0 && (
                            <div className="flex-wrap flex-row gap-2 items-center mt-1">
                              <span className="text-xs text-ghost">{t('wiz.stateChipsLoopIn')}</span>
                              {gotoSources.map(source => {
                                const stateKey = `last_${source.name}`;
                                const varText = `{{state.${stateKey}}}`;
                                return (
                                  <button
                                    key={source.name}
                                    type="button"
                                    className="wf-state-chip"
                                    onClick={() => insertVarAtCursor(i, varText)}
                                    title={t('wiz.stateChipReadHint').replace('{key}', stateKey)}
                                  >
                                    + {varText}
                                  </button>
                                );
                              })}
                            </div>
                          )}
                        </div>
                      );
                    })()}
                    {/* P2 (0.6.0 UX pass) — Undeclared `{{var}}` warning.
                        Scans this step's prompt en live et flagge toute
                        var qui ne matche aucune source connue (steps
                        antérieurs, state, iter, artifacts, vars de
                        lancement déclarées, trigger fields). Bouton
                        "Ajouter à variables" qui pré-remplit la card
                        Variables de lancement → workflow complet en 1 clic. */}
                    {(() => {
                      const undeclared = scanUndeclaredVars(step.prompt_template, {
                        allSteps: steps,
                        currentStepIdx: i,
                        inRollback: false,
                        triggerType,
                        workflowVariables: wfVariables,
                        artifacts: {},
                      });
                      if (undeclared.length === 0) return null;
                      return (
                        <div className="wf-undeclared-warning mt-2">
                          <div className="flex-row gap-2 items-center mb-1">
                            <AlertTriangle size={11} className="text-warning" />
                            <span className="text-xs font-semibold">{t('wiz.undeclaredVarsTitle')}</span>
                          </div>
                          <p className="text-2xs text-ghost mb-2">{t('wiz.undeclaredVarsHint')}</p>
                          <div className="flex-wrap flex-row gap-2">
                            {undeclared.map(uv => {
                              // Only "unknown_bare" → actionable button to declare it.
                              // Other reasons (unknown_step, failed_step_outside_rollback)
                              // are typos / wrong context — user has to fix manually.
                              const canDeclare = uv.reason === 'unknown_bare' && !uv.name.includes('.');
                              return (
                                <span key={uv.name} className="wf-undeclared-chip">
                                  <code>{`{{${uv.name}}}`}</code>
                                  {canDeclare ? (
                                    <button
                                      type="button"
                                      className="wf-undeclared-add-btn"
                                      onClick={() => {
                                        if (wfVariables.some(v => v.name === uv.name)) return;
                                        setWfVariables(prev => [...prev, {
                                          name: uv.name,
                                          label: uv.name,
                                          placeholder: '',
                                          description: null,
                                          required: true,
                                          source: 'user_input',
                                          source_ref: null,
                                          allow_manual_override: false,
                                        }]);
                                      }}
                                      title={t('wiz.undeclaredAddVarHint').replace('{name}', uv.name)}
                                    >
                                      + {t('wiz.undeclaredAddVar')}
                                    </button>
                                  ) : (
                                    <span className="text-2xs text-ghost">
                                      {uv.reason === 'unknown_step' ? t('wiz.undeclaredUnknownStep')
                                        : t('wiz.undeclaredFailedOutsideRollback')}
                                    </span>
                                  )}
                                </span>
                              );
                            })}
                          </div>
                        </div>
                      );
                    })()}
                    </div>
                  </section>
                  );
                })()}

                {/* Skills / Profile / Directives selectors only apply to Agent
                    steps — the runner injects them into the LLM prompt. They
                    are no-ops on ApiCall (HTTP), Notify (webhook), Gate (pause),
                    Exec (shell), and BatchQuickPrompt (each item carries its
                    own QP-level config). Hiding them removes ~30vh of dead
                    real-estate on those step types. */}
                {(!step.step_type || step.step_type.type === 'Agent')
                  && (availableSkills.length > 0 || availableProfiles.length > 0 || availableDirectives.length > 0) && (
                  <details className="wf-agent-context-config">
                    <summary className="wf-agent-context-summary">
                      <span className="wf-agent-context-icon" aria-hidden="true"><Settings size={14} /></span>
                      <span className="wf-agent-context-heading">
                        <strong>{t('wiz.agentContextTitle')}</strong>
                        <small>{t('wiz.agentContextHint')}</small>
                      </span>
                      <span className="wf-agent-context-badges">
                        {(step.skill_ids?.length ?? 0) > 0 && (
                          <span>{tp('wiz.agentContextSkillsCount', step.skill_ids?.length ?? 0)}</span>
                        )}
                        {(step.profile_ids?.length ?? 0) > 0 && (
                          <span>{tp('wiz.agentContextProfilesCount', step.profile_ids?.length ?? 0)}</span>
                        )}
                        {(step.directive_ids?.length ?? 0) > 0 && (
                          <span>{tp('wiz.agentContextDirectivesCount', step.directive_ids?.length ?? 0)}</span>
                        )}
                        {(step.skill_ids?.length ?? 0) === 0
                          && (step.profile_ids?.length ?? 0) === 0
                          && (step.directive_ids?.length ?? 0) === 0 && (
                          <span className="wf-agent-context-empty">{t('wiz.agentContextEmpty')}</span>
                        )}
                      </span>
                      <ChevronDown className="wf-agent-context-chevron" size={15} aria-hidden="true" />
                    </summary>
                    <div className="wf-agent-context-body">
                {/* KT-1924 — the shared picker: the workflow's project filters
                    the skills (another project's is never offered, and one
                    already picked stays to be removed), and a picked custom
                    skill can be pinned to a version (KT-1447). */}
                <ContextPicker
                  t={t}
                  projectId={projectId || null}
                  projects={projects}
                  chipClassName="wf-chip"
                  testId={`wf-step-context-picker-${i}`}
                  skills={offeredSkills.length > 0 || (step.skill_ids?.length ?? 0) > 0 ? {
                    catalog: availableSkills,
                    usedSkills,
                    versionPins: true,
                    selectedIds: step.skill_ids ?? [],
                    onChange: ids => editStep(i, current => withOptionalField(current, 'skill_ids', ids.length ? ids : undefined)),
                  } : undefined}
                  profiles={availableProfiles.length > 0 ? {
                    catalog: availableProfiles,
                    selectedIds: step.profile_ids ?? [],
                    onChange: ids => updateStep(i, { profile_ids: ids }),
                  } : undefined}
                  directives={availableDirectives.length > 0 ? {
                    catalog: availableDirectives,
                    selectedIds: step.directive_ids ?? [],
                    onChange: ids => updateStep(i, { directive_ids: ids }),
                  } : undefined}
                />
                    </div>
                  </details>
                )}

                {/* Output format — visible at the root of the step card.
                    Moved out of the Advanced panel because a FreeText
                    producer feeding a `{{previous_step.data}}` consumer
                    used to silently break workflows at runtime. Only
                    relevant for Agent steps: ApiCall returns the JSONPath-
                    extracted value, Exec returns stdout, Notify/Gate emit
                    nothing parseable, BatchQuickPrompt's shape is set by
                    the QP itself. */}
                {(!step.step_type || step.step_type.type === 'Agent') && (
                  <div className="mb-4 mt-4">
                    <label className="wf-label">{t('wiz.outputFormat')}</label>
                    <div className="flex-row gap-3">
                      <button
                        className="wf-step-type-btn"
                        data-selected={step.output_format?.type === 'Structured'}
                        onClick={() => updateStep(i, { output_format: { type: 'Structured' } })}
                      >{t('wiz.outputStructured')}</button>
                      <button
                        className="wf-step-type-btn"
                        data-selected={!step.output_format || step.output_format.type === 'FreeText'}
                        onClick={() => updateStep(i, { output_format: { type: 'FreeText' } })}
                      >{t('wiz.outputFree')}</button>
                    </div>
                    <p className="text-2xs text-ghost mt-2">
                      {step.output_format?.type === 'Structured'
                        ? t('wiz.outputStructuredHint')
                        : t('wiz.outputFreeHint')}
                    </p>
                  </div>
                )}

                {/* Advanced toggle */}
                <button
                  className="wf-advanced-toggle"
                  style={{ color: hasAdvanced ? 'var(--kr-accent-ink)' : 'var(--kr-text-ghost)' }}
                  onClick={() => setExpandedStepAdvanced(isAdvOpen ? null : i)}
                >
                  <Settings size={10} />
                  {t('wiz.advanced')}{hasAdvanced ? ' *' : ''}
                  {isAdvOpen ? <ChevronDown size={10} /> : <ChevronRight size={10} />}
                </button>

                {isAdvOpen && (
                  <div className="wf-advanced-panel">
                    {/* Agent settings — only meaningful for Agent steps; the
                        runner ignores `agent_settings` on ApiCall/Notify/
                        Gate/Exec/BatchQuickPrompt. */}
                    {(!step.step_type || step.step_type.type === 'Agent') && (
                      <div className="mb-5">
                        {/* HTTP agents have no host shell or arbitrary MCP bridge.
                            A project-bound run receives Kronn's bounded workspace,
                            git and API tools; an unbound run cannot read files. */}
                        {(step.agent === 'Ollama' || step.agent === 'LiteLlm') && (
                          <div className="wf-ollama-note" role="note">
                            <Info size={12} />
                            <span>{t('wiz.httpAgentNoFilesNote')}</span>
                          </div>
                        )}
                        {/* Only warn when no project can back the bounded
                            workspace catalogue. With a project, reading via
                            `find_files` / `read_file` is an intended capability. */}
                        {(step.agent === 'Ollama' || step.agent === 'LiteLlm') && promptNeedsUnboundWorkspace(step.prompt_template, projectId) && (
                          <div className="wf-ollama-note wf-ollama-note--warn" role="alert">
                            <AlertTriangle size={12} />
                            <span>{t('wiz.ollamaContextLint')}</span>
                          </div>
                        )}
                        <label className="wf-label">{t('wiz.agentSettings')}</label>
                        <div className="flex-row gap-3 wf-agent-settings-fields">
                          <div className="wf-agent-settings-pickers">
                            <ModelCatalogPicker
                              agent={step.agent}
                              connectionId={step.agent_settings?.connection_id ?? null}
                              tier={step.agent_settings?.tier ?? 'default'}
                              modelTiers={agentAccess?.model_tiers ?? null}
                              {...(targetModelTiers && { targetModelTiers })}
                              value={step.agent_settings?.model ?? ''}
                              onChange={model => updateStep(i, {
                                agent_settings: { ...step.agent_settings, model: model || null }
                              })}
                              reasoningEffort={step.agent_settings?.reasoning_effort ?? ''}
                              onReasoningChange={mode => updateStep(i, {
                                agent_settings: { ...step.agent_settings, reasoning_effort: mode || null }
                              })}
                            />
                          </div>
                          <div className="flex-1">
                            <label className="wf-label text-2xs">{t('wiz.maxTokens')}</label>
                            <input
                              type="number"
                              className="wf-input"
                              value={step.agent_settings?.max_tokens ?? ''}
                              onChange={e => updateStep(i, {
                                agent_settings: { ...step.agent_settings, max_tokens: e.target.value ? parseInt(e.target.value) : null }
                              })}
                              placeholder={t('wiz.maxTokensPlaceholder')}
                              aria-label={t('wiz.maxTokens')}
                            />
                          </div>
                        </div>
                      </div>
                    )}

                    {/* Multi-agent review (2026-06-13) — debate the step's
                        output with a second agent in a shared discussion until
                        agreement, instead of a successive re-run loop. */}
                    {(!step.step_type || step.step_type.type === 'Agent') && (
                      <div className="mb-5">
                        <label className="wf-checkbox-label">
                          <input
                            type="checkbox"
                            checked={!!step.multi_agent_review}
                            onChange={e => updateStep(i, {
                              multi_agent_review: e.target.checked
                                ? (step.multi_agent_review ?? {
                                    reviewer_agent: availableAgents.find(a => a.type !== step.agent)?.type ?? 'Codex',
                                    reviewer_tier: 'reasoning',
                                    debate_prompt: t('wiz.multiReview.defaultPrompt'),
                                    max_rounds: 3,
                                  })
                                : null,
                            })}
                          />
                          <span>{t('wiz.multiReview.toggle')}</span>
                        </label>
                        {multiAgentReview && (
                          <div className="wf-subpanel mt-2" style={{ borderLeft: '2px solid var(--kr-accent-border)', paddingLeft: 'var(--kr-sp-3)' }}>
                            <p className="text-2xs text-muted" style={{ margin: '0 0 var(--kr-sp-2)' }}>
                              {t('wiz.multiReview.hint')}
                            </p>
                            <div className="flex-row gap-3">
                              <div className="flex-1">
                                <label className="wf-label text-2xs">{t('wiz.multiReview.reviewer')}</label>
                                <AgentSwitchPicker
                                  currentAgent={multiAgentReview.reviewer_agent}
                                  availableAgents={availableAgents.map(agent => agent.type)}
                                  currentTier={multiAgentReview.reviewer_tier}
                                  onTargetSelectionChange={async (target, tier) => {
                                    updateStep(i, {
                                      multi_agent_review: {
                                        ...multiAgentReview,
                                        reviewer_agent: target.agent,
                                        reviewer_tier: tier,
                                      },
                                    });
                                  }}
                                  onDefaultTierSelection={async target => {
                                    updateStep(i, {
                                      multi_agent_review: {
                                        ...multiAgentReview,
                                        reviewer_agent: target.agent,
                                        reviewer_tier: null,
                                      },
                                    });
                                  }}
                                  tierLabels={{
                                    economy: t('disc.tier.economy'),
                                    default: t('disc.tier.default'),
                                    reasoning: t('disc.tier.reasoning'),
                                  }}
                                  modelTiers={agentAccess?.model_tiers}
                                  defaultModelLabel={t('config.defaultModel')}
                                  title={t('wiz.multiReview.reviewer')}
                                  ariaLabel={t('wiz.multiReview.reviewer')}
                                />
                              </div>
                              <div style={{ width: 90 }}>
                                <label className="wf-label text-2xs">{t('wiz.multiReview.rounds')}</label>
                                <input
                                  type="number" min={1} max={5}
                                  className="wf-input"
                                  value={multiAgentReview.max_rounds ?? 3}
                                  aria-label={t('wiz.multiReview.rounds')}
                                  onChange={e => updateStep(i, {
                                    multi_agent_review: { ...multiAgentReview, max_rounds: e.target.value ? parseInt(e.target.value) : null },
                                  })}
                                />
                              </div>
                            </div>
                            <div className="mt-2">
                              <label className="wf-label text-2xs">{t('wiz.multiReview.prompt')}</label>
                              <textarea
                                className="wf-textarea"
                                rows={3}
                                value={multiAgentReview.debate_prompt}
                                aria-label={t('wiz.multiReview.prompt')}
                                onChange={e => updateStep(i, {
                                  multi_agent_review: { ...multiAgentReview, debate_prompt: e.target.value },
                                })}
                              />
                            </div>
                          </div>
                        )}
                      </div>
                    )}

                    {(!step.step_type || step.step_type.type === 'Agent') && (
                      <div className="mb-5">
                        <label className="wf-label">{t('wiz.readOnlyRepos')}</label>
                        <textarea
                          className="wf-textarea"
                          rows={3}
                          value={(step.read_only_repos ?? []).join('\n')}
                          onChange={e => updateStep(i, { read_only_repos: e.target.value.split('\n') })}
                          onBlur={e => updateStep(i, {
                            read_only_repos: e.target.value.split('\n').map(path => path.trim()).filter(Boolean),
                          })}
                          aria-label={t('wiz.readOnlyRepos')}
                        />
                        <p className="text-2xs text-muted">{t('wiz.readOnlyReposHint')}</p>
                      </div>
                    )}

                    {/* KT-908 — the tools this step may call; undeclared keeps every tool. */}
                    {(!step.step_type || step.step_type.type === 'Agent') && (
                      <div className="mb-5">
                        <label className="wf-label">{t('wiz.stepTools')}</label>
                        <select
                          className="wf-select"
                          aria-label={t('wiz.stepTools')}
                          value={step.agent_settings?.tools ? 'declared' : 'all'}
                          onChange={e => updateStep(i, {
                            agent_settings: withOptionalField(step.agent_settings ?? {}, 'tools',
                              e.target.value === 'declared' ? { cli: [], kronn_internal: [] } : undefined),
                          })}
                        >
                          <option value="all">{t('wiz.stepTools.all')}</option>
                          <option value="declared">{t('wiz.stepTools.declared')}</option>
                        </select>
                        {step.agent_settings?.tools && (
                          <div className="mt-2">
                            {step.agent === 'ClaudeCode' && (
                              <>
                                <label className="wf-label text-2xs">{t('wiz.stepTools.cli')}</label>
                                <input
                                  className="wf-input"
                                  aria-label={t('wiz.stepTools.cli')}
                                  value={step.agent_settings.tools.cli.join(', ')}
                                  onChange={e => updateStep(i, {
                                    agent_settings: withStepTools(step, { cli: splitToolList(e.target.value) }),
                                  })}
                                  onBlur={e => updateStep(i, {
                                    agent_settings: withStepTools(step, { cli: splitToolList(e.target.value, true) }),
                                  })}
                                />
                              </>
                            )}
                            <label className="wf-label text-2xs">{t('wiz.stepTools.kronn')}</label>
                            <input
                              className="wf-input"
                              aria-label={t('wiz.stepTools.kronn')}
                              value={step.agent_settings.tools.kronn_internal.join(', ')}
                              onChange={e => updateStep(i, {
                                agent_settings: withStepTools(step, { kronn_internal: splitToolList(e.target.value) }),
                              })}
                              onBlur={e => updateStep(i, {
                                agent_settings: withStepTools(step, { kronn_internal: splitToolList(e.target.value, true) }),
                              })}
                            />
                            <p className="text-2xs text-muted">{t('wiz.stepTools.hint')}</p>
                          </div>
                        )}
                      </div>
                    )}

                    {/* KT-793 — the room this step's agent joins as principal. */}
                    {(!step.step_type || step.step_type.type === 'Agent') && (
                      <div className="mb-5">
                        <label className="wf-label">{t('wiz.roomId')}</label>
                        <input
                          type="text"
                          className="wf-input"
                          value={step.room_id ?? ''}
                          onChange={e => updateStep(i, {
                            room_id: e.target.value.trim() ? e.target.value : null,
                          })}
                          placeholder="{{steps.jeton.data.room_id}}"
                          aria-label={t('wiz.roomId')}
                        />
                        <p className="text-2xs text-muted" style={{ margin: 'var(--kr-sp-1) 0 0' }}>
                          {t('wiz.roomIdHint')}
                        </p>
                      </div>
                    )}

                    {/* KT-2325 — the numbers wrap on one row; the flags and the shadows take the full width below. */}
                    <div className="wf-step-advanced-numbers mb-5">
                      <div>
                        <label className="wf-label">{t('wiz.stallTimeout')}</label>
                        <input
                          type="number" min={0}
                          className="wf-input"
                          style={{ width: 90 }}
                          value={step.stall_timeout_secs ?? ''}
                          onChange={e => updateStep(i, {
                            stall_timeout_secs: e.target.value ? parseInt(e.target.value) : null,
                          })}
                          placeholder="600"
                          aria-label={t('wiz.stallTimeout')}
                        />
                      </div>

                      {MAX_DURATION_TYPES.includes(step.step_type.type) && (
                      <div>
                        <label className="wf-label">{t('wiz.maxDuration')}</label>
                        <input
                          type="number" min={1} max={86400}
                          className="wf-input"
                          style={{ width: 90 }}
                          value={step.max_duration_secs ?? ''}
                          onChange={e => updateStep(i, {
                            max_duration_secs: e.target.value ? parseInt(e.target.value) : null,
                          })}
                          aria-label={t('wiz.maxDuration')}
                          title={t('wiz.maxDurationHint')}
                        />
                      </div>
                      )}

                      <div>
                        <label className="wf-label">{t('wiz.delayAfter')}</label>
                        <input
                          type="number" min={0}
                          className="wf-input"
                          style={{ width: 90 }}
                          value={step.delay_after_secs ?? ''}
                          onChange={e => updateStep(i, {
                            delay_after_secs: e.target.value ? parseInt(e.target.value) : null,
                          })}
                          placeholder="0"
                          aria-label={t('wiz.delayAfter')}
                        />
                      </div>

                      {/* Retry */}
                      <div>
                        <label className="wf-label">{t('wiz.retry')}</label>
                        <div className="flex-row gap-3">
                          <input
                            type="number" min={0} max={10}
                            className="wf-input"
                            style={{ width: 60 }}
                            value={step.retry?.max_retries ?? ''}
                            onChange={e => {
                              const val = e.target.value ? parseInt(e.target.value) : 0;
                              updateStep(i, {
                                retry: val > 0 ? { max_retries: val, backoff: step.retry?.backoff ?? 'exponential' } : null,
                              });
                            }}
                            placeholder="0"
                            aria-label={t('wiz.retry')}
                          />
                          <select
                            className="wf-select"
                            value={step.retry?.backoff ?? 'exponential'}
                            onChange={e => {
                              if (step.retry) {
                                updateStep(i, { retry: { ...step.retry, backoff: e.target.value } });
                              }
                            }}
                            disabled={!step.retry}
                            aria-label={t('wiz.retry')}
                          >
                            <option value="exponential">{t('wiz.backoff.exponential')}</option>
                            <option value="fixed">{t('wiz.backoff.fixed')}</option>
                          </select>
                        </div>
                      </div>
                    </div>
                    <div className="wf-step-advanced-flags mb-5">
                      <div>
                        <label className="wf-checkbox-label">
                          <input
                            type="checkbox"
                            data-testid={`wiz-external-effect-${i}`}
                            checked={step.external_effect ?? false}
                            aria-describedby={`wiz-external-effect-hint-${i}`}
                            onChange={e => editStep(i, current => withOptionalField(current, 'external_effect', e.target.checked || undefined))}
                          />
                          {t('wiz.externalEffect')}
                        </label>
                        <p id={`wiz-external-effect-hint-${i}`} className="text-xs text-muted mb-1">
                          {t('wiz.externalEffectHint')}
                        </p>
                      </div>

                      {(!step.step_type || step.step_type.type === 'Agent') && (
                        <StepEditFiles
                          testId={`wf-step-edit-files-${i}`}
                          step={step}
                          isolated={ownWorktree}
                          t={t}
                          onChange={enabled => updateStep(i, {
                            agent_settings: withOptionalField(step.agent_settings ?? {}, 'edit_files', enabled || undefined),
                          })}
                        />
                      )}

                      {/* The owner's browser: a human choice, confirmed when turned on. */}
                      {(!step.step_type || step.step_type.type === 'Agent') && (
                        <StepOwnerBrowser
                          testId={`wf-step-owner-browser-${i}`}
                          step={step}
                          t={t}
                          onChange={enabled => updateStep(i, {
                            agent_settings: withOptionalField(step.agent_settings ?? {}, 'owner_browser', enabled || undefined),
                          })}
                        />
                      )}
                    </div>

                    {/* KT-1459 — what this step re-runs beside its main execution; KT-1710 — once it has some. */}
                    {(!step.step_type || step.step_type.type === 'Agent') && (step.shadows ?? []).length > 0 && (
                      <div className="mb-5">
                        <StepShadowsEditor
                          testId={`wf-step-shadows-${i}`}
                          step={step}
                          onChange={(shadows, merge) => applyShadowEdit(i, { shadows, merge })}
                          projects={projects}
                          skills={availableSkills}
                          quickPrompts={availableQuickPrompts}
                          agentChoices={agentChoices}
                          modelTiers={agentAccess?.model_tiers}
                          needsFullAccess={agent => requiresFullAccessToRun(agentAccess, agent)}
                          t={t}
                          defaultExpanded={false}
                          focusOnOpen={shadowFocusStep === i}
                          onFocused={() => setShadowFocusStep(null)}
                        />
                      </div>
                    )}

                    {/* on_result conditions — 0.6.0 UX pass : layout 2 lignes
                        pour ne plus déborder. Avant : tout sur 1 ligne flex
                        avec un `flex-1` qui se faisait écraser par les selects
                        Goto (220+140+56+labels+X = ~500px de fixe). Maintenant :
                          ligne 1 = "Si contient [______________________]"
                          ligne 2 = "→ [Action] (si Goto: step + max N itérations)"
                        Le bouton remove vit en haut à droite, plus accessible. */}
                    <div>
                      <label className="wf-label">{t('wiz.conditions')}</label>
                      {(step.on_result ?? []).map((cond, j) => (
                        <div key={j} className="wf-condition-row mb-3">
                          <div className="wf-condition-row-line1">
                            <span className="text-xs text-dim" style={{ whiteSpace: 'nowrap' }}>{t('wiz.ifContains')}</span>
                            <input
                              className="wf-input flex-1 text-sm"
                              style={{ borderColor: !cond.contains ? 'rgba(var(--kr-error-rgb), 0.4)' : undefined }}
                              value={cond.contains}
                              onChange={e => updateCondition(i, j, { contains: e.target.value })}
                              placeholder={t('wiz.ifContainsPlaceholder')}
                              aria-label={t('wiz.ifContains')}
                            />
                            <button
                              className="wf-icon-btn"
                              onClick={() => removeCondition(i, j)}
                              aria-label={t('wiz.removeCondition')}
                              title={t('wiz.removeCondition')}
                            >
                              <X size={10} />
                            </button>
                          </div>
                          <div className="wf-condition-row-line2">
                            <span className="text-xs text-dim">&rarr;</span>
                            {/* B7 (0.7.0 UX pass) — dropdown enrichi avec
                                sous-libellés explicites pour la diff
                                Stop/Skip/Goto. */}
                            <select
                              className="wf-select text-sm wf-condition-action-select"
                              value={cond.action.type}
                              aria-label={t('wiz.conditions')}
                              onChange={e => {
                                const type = e.target.value as 'Stop' | 'Guard' | 'Skip' | 'Goto';
                                const action = type === 'Goto' ? { type: 'Goto' as const, step_name: '', max_iterations: null } : { type };
                                updateCondition(i, j, { action: action as StepConditionRule['action'] });
                              }}
                            >
                              <option value="Stop">{t('wiz.condActionStop')}</option>
                              <option value="Guard">{t('wiz.condActionGuard')}</option>
                              <option value="Skip">{t('wiz.condActionSkip')}</option>
                              <option value="Goto">{t('wiz.condActionGoto')}</option>
                            </select>
                            {cond.action.type === 'Goto' && (
                              <>
                                {/* B1 — step cible = dropdown (anti free-text). */}
                                <select
                                  className="wf-select text-sm wf-condition-goto-select"
                                  value={cond.action.type === 'Goto' ? cond.action.step_name : ''}
                                  aria-label={t('wiz.gotoTargetSelect')}
                                  onChange={e => updateCondition(i, j, { action: { type: 'Goto', step_name: e.target.value, max_iterations: cond.action.type === 'Goto' ? cond.action.max_iterations ?? null : null } })}
                                >
                                  <option value="">— {t('wiz.gotoTargetSelect')} —</option>
                                  {steps.map((s, k) => k !== i && (
                                    <option key={k} value={s.name}>{s.name}</option>
                                  ))}
                                </select>
                                <span className="text-2xs text-ghost">{t('wiz.gotoMaxIterLabel')}</span>
                                <input
                                  type="number"
                                  min={1}
                                  className="wf-input text-sm"
                                  style={{ width: 56 }}
                                  value={cond.action.type === 'Goto' && cond.action.max_iterations != null ? cond.action.max_iterations : ''}
                                  onChange={e => {
                                    const n = e.target.value ? parseInt(e.target.value) : null;
                                    if (cond.action.type === 'Goto') {
                                      updateCondition(i, j, { action: { type: 'Goto', step_name: cond.action.step_name, max_iterations: n } });
                                    }
                                  }}
                                  placeholder={t('wiz.gotoMaxIterPlaceholder')}
                                  title={t('wiz.gotoMaxIterHint')}
                                  aria-label={t('wiz.gotoMaxIterHint')}
                                />
                                <span className="text-2xs text-ghost">{t('wiz.gotoMaxIterUnit')}</span>
                              </>
                            )}
                          </div>
                        </div>
                      ))}
                      {(step.on_result ?? []).length === 0 && (
                        <div className="flex-row gap-2 mt-2 flex-wrap">
                          <button className="wf-add-step-btn wf-add-step-btn-inline" onClick={() => addCondition(i)}>
                            <Plus size={10} /> {t('wiz.conditionCustom')}
                          </button>
                          <span className="text-2xs text-ghost" style={{ alignSelf: 'center' }}>{t('wiz.or')}</span>
                          <button
                            className="wf-add-step-btn wf-add-step-btn-preset"
                            onClick={() => updateStep(i, { on_result: [{ contains: 'NO_RESULTS', action: { type: 'Stop' } }] })}
                          >{t('wiz.noResultsStop')}</button>
                        </div>
                      )}
                      <p className="text-2xs text-ghost" style={{ margin: '4px 0 0' }}>
                        {t('wiz.signalHint.before')} <code className="text-accent">[SIGNAL: {t('wiz.signalKeyword')}]</code> {t('wiz.signalHint.after')}
                      </p>
                    </div>
                  </div>
                )}
              </div>
              </div>
            );
          })}
          {!focusedStepOnly && <button className="wf-add-step-btn" onClick={addStep}>
            <Plus size={12} /> {t('wiz.addStep')}
          </button>}

          {/* 0.7.0 Phase 7 — Rollback / compensation chain (workflow-level).
              Wizard supports adding Notify-only rollback steps (most common
              "tell ops on failure" case). Agent / ApiCall rollback steps
              can be added via the API for advanced setups. */}
          {!focusedStepOnly && <div className="wf-rollback-section mt-8">
            <div className="flex-row gap-3 mb-2">
              <RotateCcw size={14} className="text-warning" />
              <span className="text-md font-semibold text-secondary">{t('wiz.rollbackTitle')}</span>
            </div>
            <p className="text-xs text-muted mb-3">{t('wiz.rollbackHint')}</p>
            {/* B6 (0.7.0 UX pass) — matrice explicite des conditions de
                fire. Marie + Antony + Cyndie : "rollback se déclenche
                quand au juste ?" → on liste ✓/✗ inline plutôt que de
                renvoyer à la doc. Le mot "rollback" est polysémique,
                on désamorce le malentendu de loin. */}
            <div className="wf-rollback-matrix mb-4">
              <div className="wf-rollback-matrix-row" data-fires="true">
                <span>✓</span><span>{t('wiz.rollbackFiresFailed')}</span>
              </div>
              <div className="wf-rollback-matrix-row">
                <span>✗</span><span>{t('wiz.rollbackSkipsCancelled')}</span>
              </div>
              <div className="wf-rollback-matrix-row">
                <span>✗</span><span>{t('wiz.rollbackSkipsGuard')}</span>
              </div>
              <div className="wf-rollback-matrix-row">
                <span>✗</span><span>{t('wiz.rollbackSkipsReject')}</span>
              </div>
            </div>

            {/* 0.7.0 UX pass — rollback steps support Agent, ApiCall, AND
                Notify in the wizard (was Notify-only). The backend already
                accepted the 3 types ; the wizard caught up so users
                don't write hand-rolled JSON for rollback agents.
                Gate is explicitly excluded (deadlock — validated server-side). */}
            {onFailureSteps.map((rb, idx) => {
              const rbKind = rb.step_type?.type ?? 'Notify';
              const updateRb = (patch: Partial<WorkflowStep>) => {
                if (patch.name !== undefined) followStepRename(rb.name, patch.name);
                setOnFailureSteps(prev => prev.map((s, i) => i === idx ? { ...s, ...patch } : s));
              };
              return (
                <div key={idx} className="wf-rollback-step mb-3">
                  <div className="flex-row gap-2 mb-2 flex-wrap">
                    <input
                      className="wf-input text-sm"
                      style={{ width: 200 }}
                      value={rb.name}
                      onChange={e => updateRb({ name: e.target.value })}
                      placeholder="notify_ops"
                      aria-label={t('wiz.stepName')}
                    />
                    {/* Step-type pills: Notify / Agent / ApiCall.
                        Switching resets type-specific config to a sane
                        default (no spurious leftovers between types). */}
                    <div className="flex-row gap-1">
                      <button
                        className="wf-step-type-btn"
                        data-type="notify"
                        data-selected={rbKind === 'Notify'}
                        onClick={() => updateRb({
                          step_type: { type: 'Notify' },
                          output_format: { type: 'FreeText' },
                          notify_config: rb.notify_config ?? { url: '', method: 'POST', headers: {}, body_template: '' },
                        })}
                      >{t('wiz.stepTypeNotify')}</button>
                      <button
                        className="wf-step-type-btn"
                        data-type="agent"
                        data-selected={rbKind === 'Agent'}
                        onClick={() => updateRb({
                          step_type: { type: 'Agent' },
                          output_format: { type: 'FreeText' },
                        })}
                      >{t('wiz.stepTypeAgent')}</button>
                      <button
                        className="wf-step-type-btn"
                        data-type="api"
                        data-selected={rbKind === 'ApiCall'}
                        onClick={() => updateRb({
                          step_type: { type: 'ApiCall' },
                          output_format: { type: 'Structured' },
                        })}
                      >{t('wiz.stepTypeApiCall')}</button>
                    </div>
                    <span className="flex-1" />
                    <button
                      className="wf-icon-btn"
                      onClick={() => setOnFailureSteps(prev => prev.filter((_, i) => i !== idx))}
                      aria-label={t('wiz.removeRollbackStep')}
                      title={t('wiz.removeRollbackStep')}
                    >
                      <X size={10} />
                    </button>
                  </div>

                  {rbKind === 'Notify' && (
                    <>
                      <input
                        className="wf-input text-sm mb-2"
                        value={rb.notify_config?.url ?? ''}
                        onChange={e => updateRb({ notify_config: { ...rb.notify_config ?? { url: '', method: 'POST', headers: {}, body_template: '' }, url: e.target.value } })}
                        placeholder="https://hooks.slack.com/services/..."
                        aria-label={t('wiz.notifyUrl')}
                      />
                      <textarea
                        className="wf-textarea text-sm"
                        rows={3}
                        value={rb.notify_config?.body_template ?? ''}
                        onChange={e => updateRb({ notify_config: { ...rb.notify_config ?? { url: '', method: 'POST', headers: {}, body_template: '' }, body_template: e.target.value } })}
                        placeholder={t('wiz.notifyFailureBodyPlaceholder', name || 'X')}
                        aria-label={t('wiz.notifyBody')}
                      />
                    </>
                  )}

                  {rbKind === 'Agent' && (
                    <>
                      <div className="flex-row gap-2 mb-2">
                        {renderAgentTierPicker(rb, updateRb)}
                      </div>
                      <div className="wf-markdown-prompt-field">
                        <MarkdownEditor content={rb.prompt_template}>
                          <textarea
                            className="wf-textarea text-sm"
                            rows={3}
                            value={rb.prompt_template}
                            onChange={e => updateRb({ prompt_template: e.target.value })}
                            placeholder={t('wiz.rollbackAgentPromptPlaceholder')}
                            aria-label={t('wiz.rollbackAgentPromptPlaceholder')}
                          />
                        </MarkdownEditor>
                      </div>
                    </>
                  )}

                  {rbKind === 'ApiCall' && (
                    <ApiCallStepCard
                      step={rb}
                      onChange={updateRb}
                      availableApiPlugins={availableApiPlugins}
                      projectId={projectId || null}
                      {...apiCardOptions}
                      availableQuickApis={availableQuickApis}
                      t={t}
                    />
                  )}

                  <div className="mt-1 text-xs text-ghost flex-wrap flex-row gap-1">
                    <span>{t('wiz.clickToInsert')} :</span>
                    <code className="wf-var-hint-code" style={{ cursor: 'default' }}>{'{{failed_step.name}}'}</code>
                    <code className="wf-var-hint-code" style={{ cursor: 'default' }}>{'{{failed_step.output}}'}</code>
                  </div>
                </div>
              );
            })}

            <button
              className="wf-add-step-btn wf-add-step-btn-inline"
              onClick={() => setOnFailureSteps(prev => [...prev, {
                name: `rollback-${prev.length + 1}`,
                step_type: { type: 'Notify' },
                description: null,
                agent: 'ClaudeCode',
                prompt_template: '',
                mode: { type: 'Normal' },
                output_format: { type: 'FreeText' },
                notify_config: { url: '', method: 'POST', headers: {}, body_template: '' },
              }])}
            >
              <Plus size={10} /> {t('wiz.addRollbackStep')}
            </button>
          </div>}
        </div>
      )}

      {/* Step 3 (advanced): Config (Safety + Workspace + Concurrency) */}
      {!isSimple && wizardStep === 3 && (
        <div>
          {/* Safety */}
          <div className="mb-8">
            <div className="flex-row gap-3 mb-4">
              <Shield size={14} className="text-muted" />
              <span className="text-md font-semibold text-secondary">{t('wiz.security')}</span>
            </div>
            <p className="text-xs text-muted mb-4">{t('wiz.securityHint')}</p>
            <SafetyWarnings request={{
              ...(editWorkflow && { workflow_id: editWorkflow.id }),
              ...(projectId && { project_id: projectId }),
              per_run_project: !!projectScope,
              safety,
            }} />

            <div className="flex-row gap-6 mb-4">
              <label className="wf-checkbox-label">
                <input type="checkbox" checked={safety.sandbox} onChange={e => setSafety({ ...safety, sandbox: e.target.checked })} />
                <span>{t('wiz.sandbox')}</span>
              </label>
              <label className="wf-checkbox-label">
                <input type="checkbox" checked={safety.require_approval} onChange={e => setSafety({ ...safety, require_approval: e.target.checked })} />
                <span>{t('wiz.requireApproval')}</span>
              </label>
            </div>

            <div className="flex-row gap-4">
              <div>
                <label className="wf-label">{t('wiz.maxFiles')}</label>
                <input
                  type="number" min={0}
                  className="wf-input wf-limit-input"
                  value={safety.max_files ?? ''}
                  onChange={e => setSafety({ ...safety, max_files: e.target.value ? parseInt(e.target.value) : null })}
                  placeholder={t('wiz.securityUnlimited')}
                  aria-label={t('wiz.maxFiles')}
                />
              </div>
              <div>
                <label className="wf-label">{t('wiz.maxLines')}</label>
                <input
                  type="number" min={0}
                  className="wf-input wf-limit-input"
                  value={safety.max_lines ?? ''}
                  onChange={e => setSafety({ ...safety, max_lines: e.target.value ? parseInt(e.target.value) : null })}
                  placeholder={t('wiz.securityUnlimited')}
                  aria-label={t('wiz.maxLines')}
                />
              </div>
            </div>
          </div>

          {/* 0.7.0 — Execution limits (Guards). Visible by default,
              placed BEFORE the Advanced toggle (Antoine UX rationale:
              not hidden, not advanced — first-class safety control). */}
          <ExecutionLimitsCard value={guards} onChange={setGuards} t={t} />
          <RunRetentionCard value={retention} onChange={setRetention} t={t} />
          <WorkflowRefsCard value={refs} onChange={setRefs} options={refOptions}
            steps={steps} onFailure={onFailureSteps} t={t} />

          {/* 0.7.0 Phase 5 — Exec allowlist. Visible by default; the
              prominent placement is intentional because Exec is a
              security-sensitive feature and the empty-default-disabled
              status is the user's safety net. Editable as a comma-separated
              list of binary names — same backend validation rules apply. */}
          <div className="wf-section mt-6">
            <div className="flex-row gap-3 mb-2">
              <Terminal size={14} className="text-warning" />
              <span className="text-md font-semibold text-secondary">{t('wiz.execAllowlistTitle')}</span>
            </div>
            <p className="text-xs text-muted mb-3">{t('wiz.execAllowlistHint')}</p>
            <input
              ref={execAllowlistInputRef}
              className="wf-input text-sm"
              value={execAllowlist.join(', ')}
              onChange={e => setExecAllowlist(
                e.target.value.split(',').map(s => s.trim()).filter(s => s.length > 0)
              )}
              placeholder={t('wiz.execAllowlistPlaceholder')}
              aria-label={t('wiz.execAllowlistTitle')}
            />
          </div>

          {/* 0.6.0 UX pass — Workflow launch variables (mirrors QP variables).
              When the user clicks "Lancer" with trigger=Manual + non-empty
              list, a form asks for one value per variable. Each variable
              renders as `{{name}}` inside any step prompt. Required check
              is enforced server-side; the UI just collects + validates that
              required ones are non-empty before sending. */}
          <div className="wf-section mt-6">
            <div className="flex-row gap-3 mb-2">
              <FileText size={14} className="text-accent" />
              <span className="text-md font-semibold text-secondary">{t('wiz.wfVariablesTitle')}</span>
            </div>
            <p className="text-xs text-muted mb-3">{t('wiz.wfVariablesHint')}</p>
            {wfVariables.map((v, idx) => (
              <div key={idx} className="qp-var-row mb-2" style={{ flexDirection: 'column', alignItems: 'stretch', gap: 6 }}>
                <div className="flex-row gap-3" style={{ alignItems: 'center' }}>
                  <input
                    className="wf-input text-sm"
                    style={{ width: 160, fontFamily: 'var(--kr-font-mono, monospace)' }}
                    value={v.name}
                    onChange={e => setWfVariables(prev => prev.map((pv, j) =>
                      j === idx ? { ...pv, name: e.target.value.replace(/[^a-zA-Z0-9_]/g, '') } : pv
                    ))}
                    placeholder="ticket_id"
                    aria-label={t('qp.varName')}
                  />
                  <input
                    className="wf-input flex-1 text-sm"
                    value={v.label}
                    onChange={e => setWfVariables(prev => prev.map((pv, j) => j === idx ? { ...pv, label: e.target.value } : pv))}
                    placeholder={t('qp.varLabel')}
                    aria-label={t('qp.varLabel')}
                  />
                  <input
                    className="wf-input flex-1 text-sm"
                    value={v.placeholder}
                    onChange={e => setWfVariables(prev => prev.map((pv, j) => j === idx ? { ...pv, placeholder: e.target.value } : pv))}
                    placeholder={t('qp.varPlaceholder')}
                    aria-label={t('qp.varPlaceholder')}
                  />
                  <label className="flex-row gap-2 text-xs" style={{ whiteSpace: 'nowrap', cursor: 'pointer' }}>
                    <input
                      type="checkbox"
                      checked={v.required ?? true}
                      onChange={e => setWfVariables(prev => prev.map((pv, j) => j === idx ? { ...pv, required: e.target.checked } : pv))}
                    />
                    {t('qp.varRequired')}
                  </label>
                  <button
                    className="wf-icon-btn"
                    onClick={() => setWfVariables(prev => prev.filter((_, j) => j !== idx))}
                    aria-label={t('wiz.removeVariable')}
                    title={t('wiz.removeVariable')}
                  ><X size={10} /></button>
                </div>
                <input
                  className="wf-input text-xs"
                  value={v.description ?? ''}
                  onChange={e => setWfVariables(prev => prev.map((pv, j) => j === idx ? { ...pv, description: e.target.value || null } : pv))}
                  placeholder={t('qp.varDescriptionPlaceholder')}
                  style={{ opacity: 0.85 }}
                  aria-label={t('qp.varDescriptionPlaceholder')}
                />
                <PromptVariableControlEditor
                  variable={v}
                  onChange={variable => setWfVariables(previous => previous.map((item, index) => index === idx ? variable : item))}
                />
              </div>
            ))}
            <button
              className="wf-add-step-btn wf-add-step-btn-inline"
              onClick={() => setWfVariables(prev => [...prev, {
                name: `var_${prev.length + 1}`,
                label: '',
                placeholder: '',
                description: null,
                required: true,
                source: 'user_input',
                source_ref: null,
                allow_manual_override: false,
              }])}
            >
              <Plus size={10} /> {t('wiz.addVariable')}
            </button>
          </div>

          {/* Expert options toggle */}
          <button
            className="wf-advanced-toggle"
            style={{ color: showExpertConfig ? 'var(--kr-accent-ink)' : 'var(--kr-text-ghost)' }}
            onClick={() => setShowExpertConfig(!showExpertConfig)}
          >
            <Settings size={10} />
            {t('wiz.advanced')}
            {showExpertConfig ? <ChevronDown size={10} /> : <ChevronRight size={10} />}
          </button>

          {showExpertConfig && (
            <div className="wf-advanced-panel">
              {/* Concurrency */}
              <div className="mb-8">
                <label className="wf-label">{t('wiz.concurrency')}</label>
                <input
                  type="number" min={1} max={20}
                  className="wf-input"
                  style={{ width: 90 }}
                  value={concurrencyLimit}
                  onChange={e => setConcurrencyLimit(e.target.value)}
                  placeholder={t('wiz.concurrencyPlaceholder')}
                  aria-label={t('wiz.concurrency')}
                />
                <label className="wf-label" style={{ marginTop: 8 }}>{t('wiz.concurrencyKey')}</label>
                <input
                  type="text"
                  className="wf-input"
                  value={concurrencyKey}
                  onChange={e => setConcurrencyKey(e.target.value)}
                  placeholder="{{ticketKey}}"
                  aria-label={t('wiz.concurrencyKey')}
                />
                <p className="text-xs text-faint" style={{ margin: '6px 0 0' }}>
                  {t('wiz.concurrencyKeyHint')}
                </p>
              </div>

              {/* Workflow-level workspace isolation. Child batch discussions
                  keep their own Direct/Isolated setting; this switch controls
                  the parent run's checkout and is deliberately opt-in. */}
              <div className="mb-8">
                <div className="flex-row gap-3 mb-4">
                  <GitBranch size={14} className="text-muted" />
                  <span className="text-md font-semibold text-secondary">{t('wiz.workflowIsolation')}</span>
                </div>
                <label className="wf-checkbox-label">
                  <input
                    type="checkbox"
                    checked={requireIsolation}
                    disabled={!projectId}
                    onChange={e => setRequireIsolation(e.target.checked)}
                  />
                  <span>{t('wiz.requireIsolationAction')}</span>
                </label>
                <p className="text-xs text-faint" style={{ margin: '6px 0 0' }}>
                  {t(projectId ? 'wiz.workflowIsolationHint' : 'wiz.workflowIsolationNoProject')}
                </p>
                {requireIsolation && (
                  <div style={{ marginTop: 10 }}>
                    <label className="wf-label text-xs" htmlFor="wf-base-ref">{t('wiz.baseRef')}</label>
                    <input
                      id="wf-base-ref"
                      className="wf-input"
                      value={baseRef}
                      onChange={e => setBaseRef(e.target.value)}
                      placeholder="origin/main"
                      aria-label={t('wiz.baseRef')}
                    />
                    <p className="text-xs text-faint" style={{ margin: '6px 0 0' }}>
                      {t('wiz.baseRefHint')}
                    </p>
                  </div>
                )}
                <label className="wf-checkbox-label" style={{ marginTop: 10 }}>
                  <input
                    type="checkbox"
                    checked={mainTreeReadOnly}
                    disabled={!projectId || requireIsolation}
                    onChange={e => setMainTreeReadOnly(e.target.checked)}
                  />
                  <span>{t('wiz.mainTreeReadOnly')}</span>
                </label>
                <p className="text-xs text-faint" style={{ margin: '6px 0 0' }}>
                  {t('wiz.mainTreeReadOnlyHint')}
                </p>
              </div>

              {/* Workspace hooks */}
              <div>
                <div className="flex-row gap-3 mb-4">
                  <GitBranch size={14} className="text-muted" />
                  <span className="text-md font-semibold text-secondary">{t('wiz.hooks')}</span>
                </div>
                <p className="text-xs text-faint" style={{ margin: '0 0 8px' }}>
                  {t('wiz.hooksHint')}
                </p>

                {([
                  ['after_create', t('wiz.hookAfterCreate'), wsHookAfterCreate, setWsHookAfterCreate, 'npm install'],
                  ['before_run', t('wiz.hookBeforeRun'), wsHookBeforeRun, setWsHookBeforeRun, 'git pull origin main'],
                  ['after_run', t('wiz.hookAfterRun'), wsHookAfterRun, setWsHookAfterRun, 'npm run lint'],
                  ['before_remove', t('wiz.hookBeforeRemove'), wsHookBeforeRemove, setWsHookBeforeRemove, 'git stash'],
                ] as [string, string, string, (v: string) => void, string][]).map(([key, label, value, setter, placeholder]) => (
                  <div key={key} className="mb-3">
                    <label className="wf-label text-xs">{label} ({key})</label>
                    <input
                      className="wf-input"
                      value={value}
                      onChange={e => setter(e.target.value)}
                      placeholder={placeholder}
                      aria-label={label}
                    />
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {/* Step: Summary (last step in both modes) */}
      {wizardStep === lastStep && (
        <div>
          {agentBlocks.length > 0 && (
            <div className="wf-restricted-warning" data-testid="wf-wiz-summary-agents-unavailable">
              <AlertTriangle size={14} aria-hidden="true" />
              <div>
                <p>{tp('agentLaunch.wizardSummary', new Set(agentBlocks.map(block => block.index)).size)} {manageAgentsLink}</p>
                <ul className="wf-agent-unavailable-list">
                  {agentBlocks.map(block => {
                    const stepName = stepDisplayName(steps[block.index], block.index);
                    return (
                      <li key={`${block.index}-${block.reviewer}`}>
                        {t('agentLaunch.stepLine', block.reviewer ? t('agentLaunch.reviewerOf', stepName) : stepName, agentBlockReason(block))}
                      </li>
                    );
                  })}
                </ul>
              </div>
            </div>
          )}
          <div className="wf-summary-row"><span className="wf-summary-label">{t('wiz.summary.name')}</span> {name}</div>
          <div className="wf-summary-row"><span className="wf-summary-label">{t('wiz.summary.project')}</span> {projects.find(p => p.id === projectId)?.name ?? t('wiz.summary.noProject')}</div>
          <div className="wf-summary-row">
            <span className="wf-summary-label">{t('wiz.summary.trigger')}</span>
            {triggerType === 'Cron' ? `${cronHumanLabel()} (${buildCronExpr()}${cronTimezone.trim() ? `, ${cronTimezone.trim()}` : `, ${t('wiz.timezoneKronn')}`})`
              : triggerType === 'Tracker' ? t('wiz.summary.tracker', trackerOwner, trackerRepo)
              : triggerType === 'Watch' ? `${t('wiz.summary.watch', watchDraft.interval)}${watchDraft.timezone.trim() ? ` (${watchDraft.timezone.trim()})` : ` (${t('wiz.timezoneKronn')})`}`
              : t('wiz.summary.manual')}
          </div>
          {concurrencyLimit && (
            <div className="wf-summary-row"><span className="wf-summary-label">{t('wiz.summary.concurrency')}</span> {tp('wiz.summary.concurrencyValue', Number(concurrencyLimit))}</div>
          )}
          {concurrencyKey.trim() && (
            <div className="wf-summary-row"><span className="wf-summary-label">{t('wiz.concurrencyKey')}</span> <code>{concurrencyKey.trim()}</code></div>
          )}
          {projectId && (
            <div className="wf-summary-row">
              <span className="wf-summary-label">{t('wiz.workflowIsolation')}</span>
              {t(requireIsolation ? 'wiz.workspaceModeIsolated' : 'wiz.workspaceModeMain')}
            </div>
          )}
          {/* KT-2103 — the same « Accès » control as the workflow's page; a new workflow sets it once saved. */}
          <div className="wf-summary-row wf-access-row" data-testid="wf-wiz-access">
            <span className="wf-summary-label">{t('access.title')}</span>
            {editWorkflow?.id
              ? <AccessLevelControl target={{ scope: 'workflow', id: editWorkflow.id }} />
              : <span>{t('access.wizard.afterSave')}</span>}
          </div>
          <div className="wf-summary-row"><span className="wf-summary-label">{t('wiz.summary.steps')}</span> {steps.length}</div>
          {steps.map((s, i) => {
            const typeKind = s.step_type?.type ?? 'Agent';
            const typeLabel = stepTypeLabel(typeKind, t);
            const typeData = typeKind === 'ApiCall' ? 'api'
              : typeKind === 'BatchQuickPrompt' ? 'batch-qp'
              : typeKind === 'Notify' ? 'notify'
              : typeKind === 'Gate' ? 'gate'
              : typeKind === 'Exec' ? 'exec'
              : typeKind === 'BatchApiCall' ? 'batch-api'
              : typeKind === 'CollectApiData' ? 'collect-data'
              : typeKind === 'TransformData' ? 'transform-data'
              : typeKind === 'JsonData' ? 'json-data'
              : typeKind === 'PublishPageData' ? 'page-data'
              : typeKind === 'TaskBoard' ? 'page-data'
              : typeKind === 'SubWorkflow' ? 'subworkflow'
              : typeKind === 'TriggerWorkflow' ? 'trigger-workflow'
              : typeKind === 'DelegateSubtasks' ? 'delegate-subtasks'
              : 'agent';
            const isBatch = typeKind === 'BatchQuickPrompt';
            const isApi = typeKind === 'ApiCall';
            const isNotify = typeKind === 'Notify';
            const isGate = typeKind === 'Gate';
            const isExec = typeKind === 'Exec';
            const isBatchApi = typeKind === 'BatchApiCall';
            const isJsonData = typeKind === 'JsonData';
            const isCollectData = typeKind === 'CollectApiData';
            const isTransformData = typeKind === 'TransformData';
            const isPublishPage = typeKind === 'PublishPageData';
            const qpName = isBatch && s.batch_quick_prompt_id
              ? availableQuickPrompts.find(qp => qp.id === s.batch_quick_prompt_id)?.name
              : null;
            // For ApiCall, show `<plugin name> — <config label> · <endpoint>`
            // — resolve the user-visible names from the catalog rather
            // than echoing internal ids (`mcp-github` slug, `cfg-abc123`
            // uuid) which don't speak to anyone. Falls back to the slug
            // only when the catalog lookup misses (offline, deleted
            // config, etc.) so the recap still tells *something*.
            // Never an agent label (the call hits an API directly, no
            // LLM in the loop). For Notify, show the webhook host so
            // the user can confirm where the ping lands. Only Agent /
            // Custom steps surface an agent label.
            const apiPlugin = isApi
              ? availableApiPlugins.find(p => p.config.id === s.api_config_id)
                ?? availableApiPlugins.find(p => p.server.id === s.api_plugin_slug)
              : null;
            const apiSubtitle = isApi
              ? [
                  apiPlugin
                    ? `${apiPlugin.server.name} — ${apiPlugin.config.label}`
                    : (s.api_plugin_slug ?? '?'),
                  s.api_endpoint_path,
                ].filter(Boolean).join(' · ')
              : null;
            const notifyHost = isNotify && s.notify_config?.url
              ? (() => {
                  try { return new URL(s.notify_config.url).host; }
                  catch { return s.notify_config.url; }
                })()
              : null;
            const nameColor = isBatch || isApi || isNotify || isGate || isExec || isBatchApi || isJsonData || isCollectData || isTransformData || isPublishPage
              ? 'var(--kr-text-faint)'
              : agentTextColor(s.agent);
            const execSubtitle = isExec && s.exec_command
              ? [s.exec_command, ...(s.exec_args ?? [])].join(' ')
              : null;
            // Pour BatchApiCall on montre le plugin + endpoint + la source des items.
            // Format compact pour rester sur une ligne dans le résumé.
            const matchingPlugin = isBatchApi
              ? availableApiPlugins.find(p => p.config.id === s.api_config_id)
              : undefined;
            const batchApiSubtitle = isBatchApi
              ? [
                  matchingPlugin ? matchingPlugin.server.name : (s.api_plugin_slug ?? '?'),
                  s.api_endpoint_path,
                  s.batch_items_from ? `× ${s.batch_items_from}` : null,
                ].filter(Boolean).join(' · ')
              : null;
            return (
            <div key={i} className="wf-summary-row" style={{ paddingLeft: 20 }}>
              {i + 1}. <span className="wf-summary-step-type" data-type={typeData}>{typeLabel}</span>
              <span className="font-semibold" style={{ color: nameColor }}>{stepDisplayName(s, i)}</span>
              {isBatch
                ? <span className="text-dim text-xs"> ({qpName ?? t('wiz.batchQPPickerEmpty')})</span>
                : isApi
                  ? <span className="text-dim text-xs"> ({apiSubtitle})</span>
                  : isNotify
                    ? <span className="text-dim text-xs"> ({notifyHost ?? t('wiz.notifyMissingUrl')})</span>
                    : isGate
                      ? null /* Gate has no per-step subtitle worth surfacing — the message is the body, not a header */
                      : isExec
                        ? <span className="text-dim text-xs"> ({execSubtitle ?? t('wiz.execCommandSelect')})</span>
                        : isBatchApi
                          ? <span className="text-dim text-xs"> ({batchApiSubtitle || t('wiz.batchApiMissingConfig')})</span>
                          : isJsonData
                            ? <span className="text-dim text-xs"> ({(() => {
                                const p = s.json_data_payload;
                                if (p === null || p === undefined) return t('wiz.jsonDataMissingPayload');
                                if (Array.isArray(p)) return tp('wiz.jsonDataSummaryArray', p.length);
                                if (typeof p === 'object') return tp('wiz.jsonDataSummaryObject', Object.keys(p as object).length);
                                return t('wiz.jsonDataSummaryScalar');
                              })()})</span>
                            : isCollectData
                              ? <span className="text-dim text-xs"> ({tp('wiz.collectApiSourcesCount', s.collect_api_data?.sources.length ?? 0)})</span>
                              : isTransformData
                                ? <span className="text-dim text-xs"> ({tp('wiz.summary.fields', s.transform_data?.fields.length ?? 0)})</span>
                            : typeKind === 'Agent' ? <> ({AGENT_LABELS[s.agent] ?? s.agent})</>
                            : isPublishPage ? <span className="text-dim text-xs"> ({availablePages.find(page => page.id === s.page_publish?.page_id)?.title ?? t('wiz.publishPagePickerEmpty')})</span>
                            : null
              }
              {s.description && <span className="text-faint text-xs" style={{ fontStyle: 'italic' }}> &mdash; {s.description}</span>}
              {s.on_result && s.on_result.length > 0 && <span className="text-dim text-xs"> [{tp('wiz.summary.conditions', s.on_result.length)}]</span>}
              {s.retry && <span className="text-dim text-xs"> [{t('wiz.summary.retry', s.retry.max_retries)}]</span>}
              {s.stall_timeout_secs && <span className="text-dim text-xs"> [{t('wiz.summary.timeout', s.stall_timeout_secs)}]</span>}
              {s.max_duration_secs && <span className="text-dim text-xs"> [{t('wiz.summary.maxDuration', s.max_duration_secs)}]</span>}
              {s.delay_after_secs && <span className="text-dim text-xs"> [{t('wiz.summary.delay', s.delay_after_secs)}]</span>}
            </div>
            );
          })}
          {(safety.sandbox || safety.require_approval || safety.max_files != null || safety.max_lines != null) && (
            <div className="wf-summary-row">
              <span className="wf-summary-label">{t('wiz.security')}</span>
              {[
                safety.sandbox && t('wiz.sandbox'),
                safety.require_approval && t('wiz.requireApproval'),
                safety.max_files != null && `${t('wiz.maxFiles')}: ${safety.max_files}`,
                safety.max_lines != null && `${t('wiz.maxLines')}: ${safety.max_lines}`,
              ].filter(Boolean).join(', ')}
            </div>
          )}
          {(wsHookAfterCreate || wsHookBeforeRun || wsHookAfterRun || wsHookBeforeRemove) && (
            <div className="wf-summary-row">
              <span className="wf-summary-label">{t('wiz.summary.hooks')}</span>
              {[
                wsHookAfterCreate && 'after_create',
                wsHookBeforeRun && 'before_run',
                wsHookAfterRun && 'after_run',
                wsHookBeforeRemove && 'before_remove',
              ].filter(Boolean).join(', ')}
            </div>
          )}
        </div>
      )}

      {/* Validation errors */}
      {wizardStep === lastStep && (() => {
        const errors: string[] = [];
        if (!name) errors.push(t('wiz.errorNoName'));
        steps.forEach((s, i) => {
          const label = stepDisplayName(s, i);
          if (s.step_type?.type === 'BatchQuickPrompt') {
            // Batch steps have no prompt_template of their own — the prompt
            // comes from the referenced Quick Prompt. We validate the batch
            // fields instead.
            if (!s.batch_quick_prompt_id) {
              errors.push(t('wiz.errorBatchNoQP', label));
            }
            if (!s.batch_items_from || !s.batch_items_from.trim()) {
              errors.push(t('wiz.errorBatchNoItemsFrom', label));
            }
          } else if (s.step_type?.type === 'ApiCall') {
            // ApiCall steps have no prompt — they hit an API directly via
            // the configured plugin. Validate the API-specific fields :
            //   - Soit `quick_api_id` est set (référence vers un QuickApi
            //     existant), auquel cas les fields api_* peuvent être
            //     vides ; le runner les hydrate au run-time depuis le QA.
            //   - Soit on tombe sur le mode inline et plugin/config/endpoint
            //     sont obligatoires.
            const hasQaRef = !!s.quick_api_id;
            if (!hasQaRef) {
              if (!s.api_plugin_slug || !s.api_config_id) {
                errors.push(t('wiz.errorApiNoPlugin', label));
              }
              if (!s.api_endpoint_path || !s.api_endpoint_path.trim()) {
                errors.push(t('wiz.errorApiNoEndpoint', label));
              }
            }
          } else if (s.step_type?.type === 'Notify') {
            // Notify steps drive a webhook URL — no prompt either.
            if (!s.notify_config?.url) {
              errors.push(t('wiz.errorNotifyNoUrl', label));
            }
          } else if (s.step_type?.type === 'Gate') {
            // Gate steps pause for a human review — they need a message
            // to show the approver, but no LLM prompt.
            if (!s.gate_message || !s.gate_message.trim()) {
              errors.push(t('wiz.errorGateNoMessage', label));
            }
          } else if (s.step_type?.type === 'Exec') {
            // Exec steps run a shell command from the allowlist — they
            // need a `exec_command`, no LLM prompt.
            if (!s.exec_command || !s.exec_command.trim()) {
              errors.push(t('wiz.errorExecNoCommand', label));
            }
          } else if (s.step_type?.type === 'BatchApiCall') {
            // BatchApiCall fans out an API call over a list — same API
            // requirements as ApiCall plus an items source. Aussi : si
            // `quick_api_id` est set, l'API config arrive du QA au run-time.
            const hasQaRef = !!s.quick_api_id;
            if (!hasQaRef) {
              if (!s.api_plugin_slug || !s.api_config_id) {
                errors.push(t('wiz.errorApiNoPlugin', label));
              }
              if (!s.api_endpoint_path || !s.api_endpoint_path.trim()) {
                errors.push(t('wiz.errorApiNoEndpoint', label));
              }
            }
            if (!s.batch_items_from || !s.batch_items_from.trim()) {
              errors.push(t('wiz.errorBatchNoItemsFrom', label));
            }
          } else if (s.step_type?.type === 'JsonData') {
            // JsonData steps émettent un payload littéral. Valider qu'il
            // est non-null et un JSON valide. Le textarea front a déjà un
            // try/catch, mais double-check au save (un user pourrait
            // bypasser via copy-paste rapide).
            if (s.json_data_payload === null || s.json_data_payload === undefined) {
              errors.push(t('wiz.errorJsonDataNoPayload', label));
            }
          } else if (s.step_type?.type === 'CollectApiData') {
            const sources = s.collect_api_data?.sources ?? [];
            const aliases = new Set(sources.map(source => source.alias.trim()).filter(Boolean));
            if (
              sources.length === 0
              || aliases.size !== sources.length
              || sources.some(source => !source.alias.trim() || (
                source.quick_exec
                  ? !source.quick_exec.command.trim() || !execAllowlist.includes(source.quick_exec.command)
                  : source.quick_exec_id
                    ? !execAllowlist.includes(availableQuickExecs.find(exec => exec.id === source.quick_exec_id)?.command ?? '')
                    : !source.quick_api_id
              ))
            ) {
              errors.push(t('wiz.errorCollectApiConfig', label));
            }
          } else if (s.step_type?.type === 'TransformData') {
            if (
              !s.transform_data?.input_from.trim()
              || !s.transform_data.fields.length
              || s.transform_data.fields.some(field => !field.target.trim() || !field.source.trim())
            ) {
              errors.push(t('wiz.errorTransformDataConfig', label));
            }
          } else if (s.step_type?.type === 'PublishPageData') {
            if (!s.page_publish?.page_id?.trim() || !s.page_publish.writes.length) {
              errors.push(t('wiz.errorPublishPageConfig', label));
            }
          } else if (s.step_type?.type === 'SubWorkflow' || s.step_type?.type === 'TriggerWorkflow') {
            // SubWorkflow steps run a child workflow — no prompt. They need a
            // `sub_workflow_id` (a saved-workflow id, or an `@bundle:<id>`
            // sentinel resolved at save when shipped as a decomposed preset).
            if (!s.sub_workflow_id || !s.sub_workflow_id.trim()) {
              errors.push(t('wiz.errorSubWorkflowNoTarget', label));
            }
          } else if (s.step_type?.type === 'DelegateSubtasks') {
            if (isDelegateSubtasksIncomplete(s)) {
              errors.push(t('wiz.errorDelegateSubtasksConfig', label));
            }
          } else if (s.step_type?.type === 'TaskBoard') {
            if (taskBoardTagProblem(s.task_board?.tag) !== null) {
              errors.push(t('wiz.errorTaskBoardTag', label));
            }
          } else if (agentPromptMissing(s)) {
            // Agent step needs SOIT un prompt_template, SOIT une référence
            // vers un QuickPrompt. Le runner hydrate le second au run-time.
            errors.push(t('wiz.errorNoPrompt', label));
          }
          (s.on_result ?? []).forEach((r, j) => {
            if (!r.contains) errors.push(t('wiz.errorNoCondition', label, j + 1));
          });
        });
        return errors.length > 0 ? (
          <div className="wf-validation-errors">
            {errors.map((err, i) => (
              <div key={i} className="wf-validation-error">&bull; {err}</div>
            ))}
          </div>
        ) : null;
      })()}

        </main>
      </div>

      {/* Navigation */}
      <div className="wf-wizard-nav flex-between">
        {/* KT-2325 — on a narrow phone only the main action keeps its words; the
            others show their icon and keep their name for assistive technology. */}
        <div className="wf-wizard-nav-left">
          <button className="wf-cancel-btn" onClick={() => form.guard(onCancel)} aria-label={t('common.cancel')}>
            <X size={14} className="wf-wizard-nav-icon" aria-hidden />
            <span className="wf-wizard-nav-label">{t('common.cancel')}</span>
          </button>
          {!focusedStepOnly && wizardStep > 0 && (
            <button className="wf-cancel-btn" onClick={() => setWizardStep(wizardStep - 1)} aria-label={t('wiz.previous')}>
              <ChevronLeft size={14} className="wf-wizard-nav-icon" aria-hidden />
              <span className="wf-wizard-nav-label">{t('wiz.previous')}</span>
            </button>
          )}
        </div>
        {saveError && (
          <div className="wf-restricted-warning wf-wizard-save-error" role="alert">
            <AlertTriangle size={12} />
            <div className="flex-1">
              {saveMessage}
              {saveDetail && saveDetail !== saveMessage && (
                <details open={needsRefusalDetail(saveError)}>
                  <summary>{t('common.details')}</summary>
                  {saveDetail}
                </details>
              )}
            </div>
            <button
              type="button"
              className="wf-icon-btn"
              onClick={() => setSaveError(null)}
              title={t('common.dismiss')}
              aria-label={t('common.dismiss')}
            ><X size={10} /></button>
          </div>
        )}
        <div className="wf-wizard-nav-actions">
        {!focusedStepOnly && wizardStep < lastStep && (
          <button
            className="wf-next-btn"
            onClick={goNext}
            disabled={wizardStep === 0 && !name}
            // Tooltip on hover when disabled — without it, the user
            // clicks Next, nothing happens, and there's zero hint that
            // the workflow name is the missing piece. Native HTML title
            // is the cheapest "why is this disabled?" affordance.
            title={wizardStep === 0 && !name ? t('wiz.nameRequired') : undefined}
            aria-label={t('wiz.next')}
          >
            <span className="wf-wizard-nav-label">{t('wiz.next')}</span> <ChevronRight size={12} aria-hidden />
          </button>
        )}
        {(isEdit || wizardStep === lastStep) && (
          <button
            className="wf-next-btn"
            onClick={() => void form.save()}
            disabled={saveDisabled}
          >
            {saving ? <Loader2 size={12} className="spin" /> : <Check size={12} />}
            {isEdit ? t('wiz.save') : t('wiz.create')}
          </button>
        )}
        </div>
      </div>
    </div>
  );
}
