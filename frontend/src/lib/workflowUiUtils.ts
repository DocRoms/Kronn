import type { AgentSettings, StepTools, WorkflowRun, WorkflowStep, WorkspaceConfig } from '../types/generated';

const RUN_RESUME_HISTORY_KEY = '__kronn.resume_history';

export function appendLiveBuffer(prev: string, chunks: string, max: number): string {
  const merged = prev + chunks;
  return merged.length <= max ? merged : merged.slice(merged.length - max);
}

/** The agents an OS sandbox holds (mirrors `access_launch::sandboxed_step_access`). */
export const SANDBOXED_STEP_AGENTS: readonly string[] = ['ClaudeCode', 'Codex'];

/** Whether each run asks for its own worktree (mirrors `workflow_requests_workspace`):
 *  a starting point or a hook asks for one too, not only the isolation box. */
export function requestsRunWorktree(config: WorkspaceConfig | null | undefined): boolean {
  return !!config && (config.require_isolation || !!config.base_ref?.trim()
    || Object.values(config.hooks ?? {}).some(hook => hook != null));
}

/** KT-2528 — whether the step edits its run's own worktree below Full access. */
export function editsItsWorktree(step: WorkflowStep, isolated: boolean, inContainer: boolean): boolean {
  return isolated && !inContainer && SANDBOXED_STEP_AGENTS.includes(step.agent) && step.agent_settings?.edit_files === true;
}

export function buildBlankStep(
  existingCount: number,
  defaultTier: 'economy' | 'default' | 'reasoning' | null,
): WorkflowStep {
  const step: WorkflowStep = {
    name: `step-${existingCount + 1}`,
    step_type: { type: 'Agent' },
    agent: 'ClaudeCode',
    prompt_template: '',
    mode: { type: 'Normal' },
    output_format: { type: 'Structured' },
    // KT-2528 — said on every new step; a saved one that does not say it only reads.
    agent_settings: { edit_files: true },
  };
  if (defaultTier && defaultTier !== 'default') {
    step.agent_settings = { tier: defaultTier, edit_files: true };
  }
  return step;
}

/** Produce a useful output key from a picked JSONPath. The collector wrapper
 * (`sources`) is transport metadata, so it is intentionally omitted. */
export function jsonPathToTarget(path: string): string {
  const segments: string[] = [];
  const matcher = /\.([A-Za-z_][A-Za-z0-9_-]*)|\[['"]((?:\\.|[^'"\\])*)['"]\]|\[(?:\d+|\*)\]/g;
  let match: RegExpExecArray | null;
  while ((match = matcher.exec(path)) !== null) {
    const value = (match[1] ?? match[2] ?? '').replace(/\\(['"\\])/g, '$1');
    if (value) segments.push(value);
  }
  if (segments[0] === 'sources') segments.shift();
  return segments
    .map(segment => segment.replace(/[^A-Za-z0-9_]/g, '_').replace(/^([0-9])/, '_$1'))
    .filter(Boolean)
    .join('.') || 'value';
}

export function liveStepWaitingKey(step: Pick<WorkflowStep, 'step_type'>): string {
  const isAgentLike = !step.step_type || step.step_type.type === 'Agent';
  return isAgentLike ? 'wf.live.stepStreamingWaiting' : 'wf.live.stepRunningNoStream';
}

function truncatePreview(value: string, max: number): string {
  return value.length > max ? `${value.slice(0, max)}…` : value;
}

export function previewString(value: unknown, depth = 0): string {
  if (value == null) return 'null';
  if (typeof value === 'string') {
    return `"${truncatePreview(value, depth === 0 ? 60 : 30)}"`;
  }
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  if (Array.isArray(value)) {
    if (value.length === 0) return '[]';
    if (depth >= 1) return `[${value.length}]`;
    const items = value.slice(0, 3).map(item => previewString(item, depth + 1));
    const more = value.length > 3 ? `, … (+${value.length - 3})` : '';
    return `[${items.join(', ')}${more}]`;
  }
  if (typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>);
    if (entries.length === 0) return '{}';
    if (depth >= 1) return '{…}';
    const items = entries
      .slice(0, 3)
      .map(([key, item]) => `${key}: ${previewString(item, depth + 1)}`);
    const more = entries.length > 3 ? `, … (+${entries.length - 3})` : '';
    return `{${items.join(', ')}${more}}`;
  }
  return String(value);
}

export function runStatusTimeline(run: WorkflowRun): string[] {
  const raw = run.state?.[RUN_RESUME_HISTORY_KEY];
  if (!raw) return [run.status];
  try {
    const parsed = JSON.parse(raw) as { events?: Array<{ status?: unknown }> };
    const timeline = (parsed.events ?? [])
      .map(event => event.status)
      .filter((status): status is string => typeof status === 'string' && status.length > 0);
    if (timeline[timeline.length - 1] !== run.status) timeline.push(run.status);
    return timeline.length > 0 ? timeline : [run.status];
  } catch {
    return [run.status];
  }
}

type TriageClear = { id: string; what: string; where?: string };
type TriageDecided = {
  id: string;
  what: string;
  chosen: string;
  why: string;
  options_considered?: string[];
};
type TriageMocked = {
  id: string;
  what: string;
  placeholder: string;
  strategy?: string;
  revisit_when?: string;
};
type TriageBlocked = {
  id: string;
  what: string;
  why: string;
  needed_from: string;
  workaround?: string;
};
export type TriageManifest = {
  clear: TriageClear[];
  decided: TriageDecided[];
  mocked: TriageMocked[];
  blocked: TriageBlocked[];
  files_touched?: string[];
};

export function tryParseTriageManifest(message: string): TriageManifest | null {
  if (!message) return null;
  const openIndex = message.indexOf('{');
  if (openIndex < 0) return null;
  let depth = 0;
  let endIndex = -1;
  let inString = false;
  let escaped = false;
  for (let index = openIndex; index < message.length; index++) {
    const character = message[index];
    if (inString) {
      if (escaped) escaped = false;
      else if (character === '\\') escaped = true;
      else if (character === '"') inString = false;
      continue;
    }
    if (character === '"') inString = true;
    else if (character === '{') depth++;
    else if (character === '}') {
      depth--;
      if (depth === 0) {
        endIndex = index + 1;
        break;
      }
    }
  }
  if (endIndex < 0) return null;
  try {
    const parsed = JSON.parse(message.slice(openIndex, endIndex)) as Partial<TriageManifest>;
    if (
      !parsed ||
      !Array.isArray(parsed.clear) ||
      !Array.isArray(parsed.decided) ||
      !Array.isArray(parsed.mocked) ||
      !Array.isArray(parsed.blocked)
    ) return null;
    return parsed as TriageManifest;
  } catch {
    return null;
  }
}

/** A comma-separated tool list as typed; `finished` drops the empty entries. */
export function splitToolList(value: string, finished = false): string[] {
  const names = value.split(',').map(name => name.trim());
  return finished ? names.filter(Boolean) : names;
}

/** The step's agent settings with its declared tools patched (KT-908). */
export function withStepTools(
  step: Pick<WorkflowStep, 'agent_settings'>,
  patch: Partial<StepTools>,
): AgentSettings {
  const tools = step.agent_settings?.tools ?? { cli: [], kronn_internal: [] };
  return { ...step.agent_settings, tools: { ...tools, ...patch } };
}

/** KT-909 — a DelegateSubtasks step needs a parent task and a worker; its review guidance is optional. */
export function isDelegateSubtasksIncomplete(step: WorkflowStep): boolean {
  const config = step.delegate_subtasks;
  if (!config?.parent_task?.trim()) return true;
  return Object.keys(config.worker_map ?? {}).length === 0 && !config.default_worker;
}

/** A Gate's `gate_request_changes_targets` from its default target (the select)
 *  and the extra choices (the checkboxes): `[default, ...extras]`, or `[]` when
 *  there are no extras, so a gate with one target keeps saving the single field. */
function buildGateTargets(defaultTarget: string | null | undefined, extras: string[]): string[] {
  if (extras.length === 0) return [];
  return defaultTarget ? [defaultTarget, ...extras] : extras;
}

/** The step a Gate sends the run back to by default, as the server reads it
 *  (`gate_request_changes_choices`): the head of the saved targets list, else
 *  its explicit target, else the step before it (what the runner falls back to). */
export function gateDefaultTarget(
  saved: string[] | null | undefined,
  explicit: string | null | undefined,
  previousStep: string | null | undefined,
): string | null {
  return saved?.[0] || explicit || previousStep || null;
}

/** Tick or untick `name` among a Gate's extra request-changes targets.
 *  `defaultTarget` is the effective default ([`gateDefaultTarget`]), so an
 *  implicit "previous step" default stays first once a list is saved. */
export function toggleGateTarget(
  defaultTarget: string | null | undefined,
  targets: string[],
  name: string,
  checked: boolean,
): string[] {
  const extras = targets.filter(t => t !== defaultTarget && t !== name);
  if (checked) extras.push(name);
  return buildGateTargets(defaultTarget, extras);
}

/** The Gate fields an editor writes when `name` is ticked or unticked among
 *  its extra targets. Unticking the last extra empties the list, so the
 *  default it carried moves to the single field: a list-only Gate keeps
 *  replaying the same step, never the implicit previous one. */
export function gateTargetsAfterToggle(
  saved: string[] | null | undefined,
  explicit: string | null | undefined,
  previousStep: string | null | undefined,
  name: string,
  checked: boolean,
): { gate_request_changes_targets: string[]; gate_request_changes_target: string | null } {
  const fallback = gateDefaultTarget(saved, explicit, previousStep);
  const targets = toggleGateTarget(fallback, saved ?? [], name, checked);
  const single = targets.length === 0 && fallback && (fallback !== previousStep || explicit)
    ? fallback
    : explicit ?? null;
  return { gate_request_changes_targets: targets, gate_request_changes_target: single };
}

/** A Gate's request-changes fields once the step `from` is renamed to `to`
 *  (`to` null: the step is removed). A removed target leaves the list; a list
 *  left with its default alone falls back to the single field, as the editor
 *  saves a one-target Gate. Other steps come back unchanged. */
export function gateTargetsAfterStepChange<T extends Pick<WorkflowStep, 'gate_request_changes_target' | 'gate_request_changes_targets'>>(
  step: T,
  from: string,
  to: string | null,
): T {
  const list = step.gate_request_changes_targets ?? [];
  const single = step.gate_request_changes_target ?? null;
  if (!list.includes(from) && single !== from) return step;
  const swap = (name: string) => (name === from ? to : name);
  const targets = list.map(swap).filter((name): name is string => name !== null);
  const explicit = single === null ? null : swap(single);
  if (targets.length > 1) {
    return { ...step, gate_request_changes_targets: targets, gate_request_changes_target: explicit };
  }
  return { ...step, gate_request_changes_targets: [], gate_request_changes_target: targets[0] ?? explicit };
}

/** Re-head the targets list when the default target (the select) changes. */
export function withGateDefault(
  oldDefault: string | null | undefined,
  newDefault: string | null | undefined,
  targets: string[],
): string[] {
  const extras = targets.filter(t => t !== oldDefault && t !== newDefault);
  return buildGateTargets(newDefault, extras);
}
