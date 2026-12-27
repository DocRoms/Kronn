// KT-2323 — whether an agent can start here, and how a refused launch is said.
import { CONCURRENCY_LIMIT_REACHED } from './actionDiagnostic';
import { ApiRequestError } from './apiRequestError';
import { AGENT_LABELS, hasAgentRuntime } from './constants';
import { refusalParams } from './userError';
import type { QuickPrompt, WorkflowStep } from '../types/generated';

type T = (key: string, ...args: (string | number)[]) => string;

/** The Settings anchor where agents are installed and turned on. */
export const AGENT_SETTINGS_ANCHOR = 'settings-agent-config';

/** The code a workflow launch refused for an agent starts with (`run_preflight::AGENTS_UNAVAILABLE`). */
const AGENTS_UNAVAILABLE = 'agents_unavailable:';

// The names the wizard gives a new step: internal, so a message names such a step by its position.
export const isDefaultStepName = (name: string) => !name || name === 'main' || /^step-\d+$/.test(name);

export type AgentLaunchBlock = 'not_installed' | 'not_enabled' | 'native_not_enabled' | 'auth_required';

export interface AgentLaunchState {
  agent_type: string;
  installed: boolean;
  runtime_available: boolean;
  enabled: boolean;
  native_enabled?: boolean;
  auth_ready?: boolean;
}

/** Why `agent` cannot start, by the server's rule (installed or runnable, and enabled). What needs no
 *  binary (a connection, a LiteLLM proxy) or is not detected is left to the server. */
export function agentLaunchBlock(agent: string, detections: readonly AgentLaunchState[] | undefined): AgentLaunchBlock | null {
  if (agent === 'Custom' || agent === 'LiteLlm') return null;
  const detection = detections?.find(d => d.agent_type === agent);
  if (!detection) return null;
  if (!hasAgentRuntime(detection)) return 'not_installed';
  if (!detection.enabled) return 'not_enabled';
  if (detection.native_enabled === false) return 'native_not_enabled';
  return detection.auth_ready === false ? 'auth_required' : null;
}

/** The sentence that says why `agent` cannot start; `block` unknown reads « cannot start here ». */
export function agentBlockText(t: T, agent: string, block: AgentLaunchBlock | null): string {
  const label = AGENT_LABELS[agent] ?? agent;
  if (block === 'not_installed') return t('agentLaunch.notInstalled', label);
  if (block === 'not_enabled') return t('agentLaunch.notEnabled', label);
  if (block === 'native_not_enabled') return t('agentLaunch.nativeRequired', label);
  if (block === 'auth_required') return t('agentLaunch.authRequired', label);
  return t('agentLaunch.unavailable', label);
}

export interface UnavailableAgent {
  step: string;
  position: number;
  agent: string;
  reviewer: boolean;
  sub_workflow?: string | null;
  /** Turned off in Settings when the launch was refused. */
  turned_off?: boolean;
}

/** The steps a workflow launch was refused for, or null when `error` is another refusal. */
export function parseAgentsUnavailable(error: string): UnavailableAgent[] | null {
  if (!error.startsWith(AGENTS_UNAVAILABLE)) return null;
  try {
    const list: unknown = JSON.parse(error.slice(AGENTS_UNAVAILABLE.length));
    return Array.isArray(list) ? list as UnavailableAgent[] : null;
  } catch {
    return null;
  }
}

/** A step as a person reads it: its own name, else its position; a child's under its sub-workflow. */
export function unavailableStepLabel(t: T, item: Pick<UnavailableAgent, 'step' | 'position' | 'reviewer' | 'sub_workflow'>): string {
  const step = isDefaultStepName(item.step) ? t('wiz.stepPosition', item.position) : item.step;
  const named = item.sub_workflow ? `${item.sub_workflow} › ${step}` : step;
  return item.reviewer ? t('agentLaunch.reviewerOf', named) : named;
}

/** Why a refused agent could not start: turned off as the server saw it, else as detected now. */
function refusedBlock(agent: string, turnedOff: boolean | undefined, detections?: readonly AgentLaunchState[]): AgentLaunchBlock | null {
  return turnedOff ? 'not_enabled' : agentLaunchBlock(agent, detections);
}

/** One line per refused step: where it is, and why its agent cannot start. */
export function unavailableAgentLines(t: T, items: readonly UnavailableAgent[], detections?: readonly AgentLaunchState[]): string[] {
  return items.map(item => t(
    'agentLaunch.stepLine',
    unavailableStepLabel(t, item),
    agentBlockText(t, item.agent, refusedBlock(item.agent, item.turned_off, detections)),
  ));
}

/** KT-2339 — a launch refused on the workflow's configuration, from its code and values (an API
 *  or trigger refusal's `error_code` and `error_params`, a card's `diagnostic_code` and
 *  `diagnostic_params`), in the interface's language; null for any other code. */
export function configRefusalText(
  t: T,
  code: string | null | undefined,
  params: Readonly<Record<string, string>> | null | undefined,
): string | null {
  if (code === CONCURRENCY_LIMIT_REACHED) return concurrencyRefusalText(t, params);
  const step = params?.['step'];
  if (step === undefined) return null;
  if (code === 'sub_workflow_foreach_needs_worktree') return t('refusal.subWorkflowForeachNeedsWorktree', step);
  if (code === 'sub_workflow_foreach_needs_project') return t('refusal.subWorkflowForeachNeedsProject', step);
  if (code === 'sub_workflow_child_disabled' && params?.['child'] !== undefined) {
    return t('refusal.subWorkflowChildDisabled', step, params['child']);
  }
  return null;
}

/** KT-1516 — a launch refused at its workflow's limit of simultaneous runs. */
function concurrencyRefusalText(t: T, params: Readonly<Record<string, string>> | null | undefined): string | null {
  const active = params?.['active'];
  const max = params?.['max'];
  if (active === undefined || max === undefined) return null;
  const refusal = params?.['key'] === undefined
    ? t('refusal.concurrencyLimitReached', active, max)
    : t('refusal.concurrencyLimitReachedForKey', active, max, params['key']);
  return params?.['run'] === undefined ? refusal : `${refusal} ${t('refusal.concurrencyLimitHeldBy', params['run'])}`;
}

/** The runner's prefix for a run stopped on an error (`settle_errored_run`). */
const RUN_ABORTED = 'Workflow run aborted: ';
/** The server's reason for a failed run that recorded none (`closing_run_event`). */
const FAILED_BEFORE_FIRST_STEP = 'The run failed before its first step.';

/** Why a launched run failed, in the interface's language, for a reason the server
 *  is known to give (its detail kept as written); null for any other error. */
export function runFailureText(t: T, error: string): string | null {
  if (error === FAILED_BEFORE_FIRST_STEP) return t('wf.runFailedBeforeFirstStep');
  if (error.startsWith(RUN_ABORTED)) return t('wf.runAborted', error.slice(RUN_ABORTED.length));
  return null;
}

/** The toast of a workflow launch refused for its agents, or null for another error. */
export function workflowLaunchRefusal(t: T, error: string, detections?: readonly AgentLaunchState[]): string | null {
  const items = parseAgentsUnavailable(error);
  if (!items || items.length === 0) return null;
  return t('agentLaunch.workflowRefused', unavailableAgentLines(t, items, detections).join(' · '));
}

/** A launch refused for its agents, from its code and values (an API refusal's `error_code` and
 *  `error_params`, a card's stored `diagnostic_code` and `diagnostic_params`), in the interface's
 *  language; null for any other code. */
export function agentsRefusalText(
  t: T,
  code: string | null | undefined,
  params: Readonly<Record<string, string>> | null | undefined,
  detections?: readonly AgentLaunchState[],
): string | null {
  if (code !== 'agents_unavailable' || !params) return null;
  const steps = params['steps'] ? parseAgentsUnavailable(AGENTS_UNAVAILABLE + params['steps']) : null;
  if (steps && steps.length > 0) {
    return t('agentLaunch.workflowRefused', unavailableAgentLines(t, steps, detections).join(' · '));
  }
  const agents = (params['agents'] ?? '').split(',').filter(Boolean);
  if (agents.length === 0) return null;
  const turnedOff = (params['turned_off'] ?? '').split(',');
  const reasons = agents.map(agent => {
    const issues: AgentLaunchBlock[] = [];
    if (turnedOff.includes(agent)) issues.push('not_enabled');
    for (const code of ['not_installed', 'native_not_enabled', 'auth_required'] as const) {
      if (params[code]?.split(',').includes(agent)) issues.push(code);
    }
    if (issues.length === 0) return agentBlockText(t, agent, agentLaunchBlock(agent, detections));
    return issues.map(issue => agentBlockText(t, agent, issue)).join(' ');
  });
  return t(params['launch'] === 'discussion' ? 'agentLaunch.discussionRefused' : 'agentLaunch.quickPromptRefused', reasons.join(' · '));
}

/** An API refusal for agents that cannot start (a Quick Prompt launch, a discussion), in the
 *  interface's language; null for any other error. */
export function launchRefusal(t: T, error: unknown, detections?: readonly AgentLaunchState[]): string | null {
  if (!(error instanceof ApiRequestError)) return null;
  return agentsRefusalText(t, error.code, refusalParams(error), detections);
}

/** A Quick Prompt launch the server refused for its agents (`agents_unavailable`, its
 *  `error_params.agents`), in the interface's language; null for any other error. */
export function quickPromptLaunchRefusal(t: T, error: unknown, detections?: readonly AgentLaunchState[]): string | null {
  if (!(error instanceof ApiRequestError) || error.code !== 'agents_unavailable') return null;
  return launchRefusal(t, error, detections) ?? t('agentLaunch.quickPromptRefused', error.message);
}

export interface StepAgentBlock {
  index: number;
  agent: string;
  reviewer: boolean;
  block: AgentLaunchBlock;
}

/** The steps whose agent, or reviewer, cannot start, read as the run preflight reads them
 *  (a Quick Prompt's agent for a step that loads one, the author before its reviewer). */
export function stepAgentBlocks(
  steps: readonly WorkflowStep[],
  quickPrompts: readonly Pick<QuickPrompt, 'id' | 'agent' | 'connection_id'>[],
  states: readonly AgentLaunchState[] | undefined,
): StepAgentBlock[] {
  return steps.flatMap((step, index): StepAgentBlock[] => {
    const type = step.step_type?.type ?? 'Agent';
    if (type !== 'Agent' && type !== 'BatchQuickPrompt') return [];
    const qpId = type === 'Agent' ? step.quick_prompt_id : step.batch_quick_prompt_id;
    const qp = qpId ? quickPrompts.find(prompt => prompt.id === qpId) : undefined;
    // A Quick Prompt not loaded yet says nothing of the agent it runs.
    if ((qpId || type === 'BatchQuickPrompt') && !qp) return [];
    const agent = qp?.agent ?? step.agent;
    const onConnection = !!(qp?.connection_id ?? step.agent_settings?.connection_id)?.trim();
    const block = onConnection ? null : agentLaunchBlock(agent, states);
    if (block) return [{ index, agent, reviewer: false, block }];
    const reviewer = type === 'Agent' ? step.multi_agent_review?.reviewer_agent : undefined;
    if (!reviewer || (reviewer === agent && onConnection)) return [];
    const reviewerBlock = agentLaunchBlock(reviewer, states);
    return reviewerBlock ? [{ index, agent: reviewer, reviewer: true, block: reviewerBlock }] : [];
  });
}
