/**
 * KT-1449, KT-1459 — step shadows: a step re-runs beside its main execution on
 * the same input. This reads what a run recorded about them: what differs
 * between the executions of a step, what each spent, whether the outputs agree.
 */
import { labelNamesAnotherModel } from './shadowNaming';
import { AGENT_LABELS } from './constants';
import type {
  EvidenceFault, ExecutionIdentity, MergeNote, MergeRefusal, MergeStatus, ShadowExecution, ShadowMerge, ShadowMergeReport,
  ShadowStatus, StepShadow, StepShadowComparison, WorkflowRun, WorkflowStep,
} from '../types/generated';

/** The variant of a normal run; a run of the retired workflow-level shadow reads `shadow`. */
export const NORMAL_VARIANT = 'normal';

/** A run recorded by the retired workflow-level shadow (KT-1449): listed, never started again. */
export function isShadowRun(run: WorkflowRun): boolean {
  const value: unknown = run.trigger_context;
  const variant = value && typeof value === 'object' ? (value as Record<string, unknown>)['__variant__'] : undefined;
  return typeof variant === 'string' && variant !== NORMAL_VARIANT;
}

/** The steps that carry shadows, with how many each. */
export function shadowedSteps(steps: readonly WorkflowStep[] | null | undefined): { step: WorkflowStep; shadows: readonly StepShadow[] }[] {
  return (steps ?? []).filter(step => (step.shadows ?? []).length > 0).map(step => ({ step, shadows: step.shadows ?? [] }));
}

/** How many skill and Quick Prompt versions the shadows of the steps test. */
export function shadowTestedCount(steps: readonly WorkflowStep[] | null | undefined): number {
  return shadowedSteps(steps).reduce((total, { shadows }) => total + shadows.reduce((sum, shadow) => sum
    + Object.keys(shadow.skills ?? {}).length + Object.keys(shadow.quick_prompt_versions ?? {}).length
    + (shadow.prompt?.type === 'quick_prompt' ? 1 : 0), 0), 0);
}

/** Whether the shadow changes nothing of its step. */
export function isIdenticalShadow(shadow: StepShadow): boolean {
  return !shadow.agent && !shadow.prompt
    && Object.keys(shadow.skills ?? {}).length === 0
    && Object.keys(shadow.quick_prompt_versions ?? {}).length === 0;
}

/** The fields a header says may differ between the executions of a step. */
export type IdentityField = 'agent' | 'model' | 'connection' | 'prompt' | 'skills';
export const IDENTITY_FIELDS: readonly IdentityField[] = ['agent', 'model', 'connection', 'prompt', 'skills'];

/** The model an execution ran on: the one it resolved, else the one it was configured with. */
export function modelOf(execution: ShadowExecution): string {
  return execution.model ?? execution.identity.model ?? '';
}

/** What an execution loaded for one field, as text (empty when it names none). */
export function fieldValue(execution: ShadowExecution, field: IdentityField): string {
  const identity: ExecutionIdentity = execution.identity;
  switch (field) {
    case 'agent': return identity.agent;
    case 'model': return modelOf(execution);
    case 'connection': return identity.connection_id ?? '';
    case 'prompt': return identity.prompt;
    case 'skills': return [...(identity.skills ?? [])].sort().join(', ');
  }
}

/** Quick Prompt and skill names, to print an identity as a person reads it. */
export interface IdentityNames {
  quickPrompts?: readonly { id: string; name: string }[];
  skills?: readonly { id: string; name: string }[];
}

/** `custom-x@3` → « name v3 », `qp-id@8` → « name v8 »; an id nothing names stays as it is. */
function namedVersion(ref: string, known: readonly { id: string; name: string }[] | undefined): string {
  const at = ref.lastIndexOf('@');
  const [id, version] = at > 0 && /^\d+$/.test(ref.slice(at + 1)) ? [ref.slice(0, at), ref.slice(at + 1)] : [ref, ''];
  const name = known?.find(entry => entry.id === id)?.name ?? id.replace(/^custom-/, '');
  return version ? `${name} v${version}` : name;
}

/**
 * KT-1946 — what an execution loaded for one field, in names: the stored value keeps
 * ids (`qp-id@8`, `custom-x@3`), which say nothing to the person comparing two runs.
 */
export function readableFieldValue(execution: ShadowExecution, field: IdentityField, names: IdentityNames, writtenPrompt: string, t?: Translate): string {
  const identity: ExecutionIdentity = execution.identity;
  if (field === 'prompt') {
    if (!identity.prompt) return '';
    return identity.prompt.startsWith('inline:') ? writtenPrompt : namedVersion(identity.prompt, names.quickPrompts);
  }
  if (field === 'skills') return [...(identity.skills ?? [])].map(skill => namedVersion(skill, names.skills)).sort().join(', ');
  const value = fieldValue(execution, field);
  if (field === 'agent') return agentName(value);
  if (field !== 'model') return value;
  // A tier is not a model name: the row says no model was resolved.
  return t && value.startsWith('tier:') ? t('wf.shadow.compare.tierUnresolved', readableModel(value, t)) : readableModel(value, t);
}

export interface IdentityDiff {
  /** The fields every execution shares, with their common value (empty ones left out). */
  identical: { field: IdentityField; value: string }[];
  /** The fields on which the executions differ. */
  differing: IdentityField[];
}

/** What differs between the executions of a step, and what they share. */
export function compareIdentities(executions: readonly ShadowExecution[]): IdentityDiff {
  const identical: IdentityDiff['identical'] = [];
  const differing: IdentityField[] = [];
  for (const field of IDENTITY_FIELDS) {
    const values = executions.map(execution => fieldValue(execution, field));
    if (values.every(value => value === values[0])) {
      if (values[0] !== '') identical.push({ field, value: values[0] });
    } else {
      differing.push(field);
    }
  }
  return { identical, differing };
}

/** Whether `execution` loaded exactly what `main` did. */
export function sameIdentity(main: ShadowExecution, execution: ShadowExecution): boolean {
  return IDENTITY_FIELDS.every(field => (field === 'model'
    ? (main.identity.model ?? '') === (execution.identity.model ?? '')
    : fieldValue(main, field) === fieldValue(execution, field)));
}

const ENVELOPE = /---STEP_OUTPUT---\s*([\s\S]*?)\s*---END_STEP_OUTPUT---/;

/** A step output as a person compares it: a JSON envelope pretty-printed one
 *  field per line (so a line diff points at the field), the signal dropped. */
/** Keys in alphabetical order at every depth: two models write the same fields in different orders. */
function withSortedKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(withSortedKeys);
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value as Record<string, unknown>)
      .sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0))
      .map(([key, v]) => [key, withSortedKeys(v)]));
  }
  return value;
}

export function readableOutput(output: string): string {
  const body = output.replace(/\n?\[SIGNAL: [A-Za-z0-9_]+\]\s*$/, '').trim();
  const envelope = ENVELOPE.exec(body);
  const candidate = envelope ? envelope[1] : body;
  try {
    const parsed: unknown = JSON.parse(candidate);
    if (parsed && typeof parsed === 'object') return JSON.stringify(withSortedKeys(parsed), null, 2);
  } catch {
    // Not JSON: compared as text.
  }
  return body;
}

/** Measurements that differ on every run: an output is not « different » for them. */
const VOLATILE_KEYS = new Set(['duration_ms', 'elapsed_ms', 'started_at', 'finished_at', 'published_at', 'observed_at', 'data_revision']);
const TIMINGS = /\b\d+(?:\.\d+)?\s?(?:ms|s)\b/g;

function withoutMeasurements(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(withoutMeasurements);
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.entries(value as Record<string, unknown>)
      .filter(([key]) => !VOLATILE_KEYS.has(key))
      .map(([key, v]) => [key, withoutMeasurements(v)]));
  }
  return typeof value === 'string' ? value.replace(TIMINGS, '…') : value;
}

/** The output as compared: timings and timestamps left out. */
export function comparableOutput(output: string): string {
  const text = readableOutput(output);
  try {
    return JSON.stringify(withoutMeasurements(JSON.parse(text)));
  } catch {
    return text.replace(TIMINGS, '…');
  }
}

/** Whether an execution produced an output worth comparing. */
/** The note the engine appends to an answer stopped at its output budget (`steps::ANSWER_CUT_NOTE`). */
export const ANSWER_CUT_NOTE = '[answer cut: the model reached its output budget]';

/** KT-2289 — an answer the model's output budget cut: failed, but its partial text is kept. */
export const isCutAnswer = (execution: ShadowExecution): boolean =>
  execution.status === 'failed' && execution.output.includes(ANSWER_CUT_NOTE);

export function hasOutput(execution: ShadowExecution): boolean {
  return (execution.status === 'success' || execution.status === 'over_budget' || isCutAnswer(execution))
    && execution.output.trim() !== '';
}

export interface Determinism {
  /** Executions compared: the main one and the identical shadows that produced an output. */
  total: number;
  /** How many different outputs they gave. */
  distinct: number;
  /** Identical shadows that produced none (failed, still running, skipped). */
  missing: number;
}

/** For the shadows identical to the main execution: how many distinct outputs
 *  out of N+1. `null` when the step has no identical shadow. */
export function determinism(step: StepShadowComparison): Determinism | null {
  const twins = step.shadows.filter(shadow => sameIdentity(step.main, shadow));
  if (twins.length === 0) return null;
  const compared = [step.main, ...twins].filter(hasOutput);
  return {
    total: compared.length,
    distinct: new Set(compared.map(execution => comparableOutput(execution.output))).size,
    missing: twins.length + 1 - compared.length,
  };
}

type Translate = (key: string, ...args: (string | number)[]) => string;

/** `Agent · model` of what answered: the model the run resolved, else the one asked for (a tier). */
function whoRan(execution: ShadowExecution, t?: Translate): string {
  return [agentName(execution.identity.agent), readableModel(execution.model || execution.identity.model || '', t)].filter(Boolean).join(' · ');
}

/**
 * The name of an execution: `main`'s is the caller's; a shadow's is the agent and
 * model that ran it (KT-2289), its label being only a note. The label or id stands
 * in only when the execution records no agent.
 */
export function shadowName(execution: ShadowExecution, mainLabel: string, t?: Translate): string {
  if (execution.shadow_id == null) return mainLabel;
  return whoRan(execution, t) || execution.label || execution.shadow_id;
}

/** The note beside a shadow's name: its label, or its id when the label is empty or
 *  names another model (« label X names another model » with a translator). */
export function shadowNote(execution: ShadowExecution, t?: Translate): string {
  const id = execution.shadow_id ?? '';
  const label = execution.label?.trim();
  if (!label) return id;
  const ran = { agent: execution.identity.agent, model: execution.model || execution.identity.model || '' };
  if (!labelNamesAnotherModel(label, ran)) return label;
  return t ? `${id}, ${t('wf.shadow.labelOtherModel', label)}` : id;
}

/** The agent as a person names it (« Claude Code »), never the enum (« ClaudeCode »). */
export const agentName = (agent: string): string => AGENT_LABELS[agent] ?? agent;

/** A model as shown: a tier recorded as `tier:Default` reads « niveau par défaut »
 *  (nothing without a translator); a concrete model id stays as it is. */
export function readableModel(model: string, t?: Translate): string {
  const tier = /^tier:(\w+)$/.exec(model)?.[1];
  if (!tier) return model;
  return t ? t(`wf.shadow.compare.tier.${tier.toLowerCase()}`) : '';
}

/** What a pick list or a header shows: main as `main (Agent · model)`; a shadow as
 *  `Agent · model (note)`, the note telling twin shadows apart. */
export function shadowLabel(execution: ShadowExecution, mainLabel: string, t?: Translate): string {
  if (execution.shadow_id == null) {
    const who = whoRan(execution, t);
    return who ? `${mainLabel} (${who})` : mainLabel;
  }
  const name = shadowName(execution, mainLabel, t);
  const note = shadowNote(execution, t);
  return note && note !== name ? `${name} (${note})` : name;
}

/** A stable key for an execution inside its step. */
export const executionKey = (execution: ShadowExecution): string => execution.shadow_id ?? '';

/** `shadow.status.*` key of a stored execution. */
export function shadowStatusKey(status: ShadowStatus): string {
  return `wf.shadow.status.${status}`;
}

/** Cut on a code point, never inside a surrogate pair. */
export function clip(text: string, max: number): { text: string; clipped: boolean } {
  const chars = Array.from(text);
  return chars.length > max ? { text: chars.slice(0, max).join(''), clipped: true } : { text, clipped: false };
}

/** Stable reasons recorded by pricing::UnknownCost and workflow attempts. */
const costReasons = new Map([
  ['only a token total was reported, not the input/output split', 'split'],
  ['cache reads were not reported', 'read'],
  ['cache writes were not reported', 'write'],
  ['cache writes were reported but this model has no write rate', 'writeRate'],
  ['the serving model was not recorded', 'model'],
  ['no confirmed rate for the serving model', 'noRate'],
  ['the provider returned no cost for this model', 'provider'],
  ['several models served the attempt, so its aggregate usage cannot be priced', 'multiple'],
  ['the runtime reported no usage for this attempt', 'usage'],
  ['the attempt failed before the runtime reported its usage', 'usage'],
]);

/** A missing counter or price is not a zero. A known subtotal is a lower bound. */
export function executionCost(
  cost: number | null | undefined, reason: string | null | undefined, local: boolean, t: Translate, server?: string | null,
): string {
  if (local && (cost == null || cost === 0)) return `$0 · ${t('wf.cost.local')}`;
  if (cost != null && !reason) return formatCost(cost);
  const key = costReasons.get(reason ?? '') ?? 'unmeasured';
  // LiteLLM returns no cost for a model without a price: only its administration can set one.
  const why = t(key === 'provider' && server === 'LiteLlm' ? 'wf.cost.liteLlmPrice' : `wf.cost.${key}`);
  return cost == null ? why : `≥ ${formatCost(cost)} · ${why}`;
}

export function formatCost(cost: number | null | undefined): string {
  if (cost == null) return '—';
  return `$${cost < 0.01 ? cost.toFixed(4) : cost.toFixed(2)}`;
}

/** What a run spent, every execution counted: its steps, their shadows, their merges. */
export interface RunSpend {
  /** Steps (a merge pass is counted in its step) plus shadows. */
  tokens: number;
  shadowTokens: number;
  /** Null when no execution reported a cost. */
  cost: number | null;
  /** An execution spent tokens and gave no cost: `cost` is then a floor. */
  partial: boolean;
}

/** Steps plus shadows, as the run row and the lists show it (KT-1957). */
export function runTokens(run: Pick<WorkflowRun, 'tokens_used' | 'shadow_tokens_used'>): number {
  return run.tokens_used + (run.shadow_tokens_used ?? 0);
}

export function runSpend(
  run: Pick<WorkflowRun, 'tokens_used' | 'step_results'>,
  comparisons: readonly StepShadowComparison[],
): RunSpend {
  let cost: number | null = null;
  let partial = false;
  const add = (tokens: number | null | undefined, costs: readonly (number | null | undefined)[]) => {
    const known = costs.filter((value): value is number => typeof value === 'number');
    if (known.length > 0) cost = known.reduce((sum, value) => sum + value, cost ?? 0);
    else if ((tokens ?? 0) > 0) partial = true;
  };
  for (const result of run.step_results ?? []) {
    add(result.tokens_used, (result.agent_provenance?.attempts ?? []).map(attempt => attempt.cost_usd));
  }
  let shadowTokens = 0;
  for (const step of comparisons) {
    for (const shadow of step.shadows) {
      shadowTokens += shadow.tokens_used ?? 0;
      add(shadow.tokens_used, [shadow.cost_usd]);
    }
    if (step.merge) add(step.merge.tokens_used, [step.merge.cost_usd]);
  }
  return { tokens: run.tokens_used + shadowTokens, shadowTokens, cost, partial };
}

/** The change of `to` against `from`, as « (+12 %) », « (=) » or nothing when `from` is empty. */
export function percent(from: number | null | undefined, to: number | null | undefined): string {
  if (!from || from <= 0 || to == null) return '';
  const delta = Math.round(((to - from) / from) * 100);
  return delta === 0 ? ' (=)' : ` (${delta > 0 ? '+' : '−'}${Math.abs(delta)} %)`;
}

// ─── KT-1544 — the merge of a step's executions ────────────────────────────

/** The execution name the condense pass uses for the main execution. */
export const MERGE_MAIN = 'main';

/** Whether a merge is still going: the comparison keeps refreshing. */
export function mergeInProgress(merge: ShadowMergeReport | undefined | null): boolean {
  return merge?.status === 'waiting' || merge?.status === 'condensing';
}

/** The i18n key naming how a merge stands. */
export function mergeStatusKey(status: MergeStatus): string {
  return `wf.shadow.merge.status.${status}`;
}

/** The label of an execution named in a merge (`main`, `shadow:<id>`). */
export function mergeExecutionLabel(token: string, comparison: StepShadowComparison, mainLabel: string, t?: Translate): string {
  if (token === MERGE_MAIN) return shadowLabel(comparison.main, mainLabel, t);
  const id = token.startsWith('shadow:') ? token.slice('shadow:'.length) : token;
  const shadow = comparison.shadows.find(candidate => candidate.shadow_id === id);
  return shadow ? shadowLabel(shadow, mainLabel, t) : id;
}

/** What one execution brought to a merge. `raised` is always `inResult + dropped`. */
export interface MergeRow {
  execution: string;
  /** Distinct points it raised, kept or not. */
  raised: number;
  /** Of those, the points that stand in the result: found alone, with others, or reworded. */
  inResult: number;
  /** Of those, the points no other execution found. */
  alone: number;
  /** Raised but left out: no evidence held. */
  dropped: number;
}

export interface MergeTally {
  rows: MergeRow[];
  /** Points of the result. */
  result: number;
  /** Of those, found by a single execution. */
  alone: number;
  /** Distinct points left out. */
  dropped: number;
}

/**
 * The merge read point by point. A point of the result belongs to every
 * execution that found it, not to the first one named: a shadow that confirms
 * three points of the main execution found three points, not zero.
 */
export function mergeTally(report: ShadowMergeReport): MergeTally {
  const byId = new Map(report.points.map(point => [point.id, point]));
  // The kept point a point stands for: itself, or the one it rewords.
  const rootOf = (point: ShadowMergeReport['points'][number]) => {
    let current = point;
    for (let hop = 0; hop < report.points.length && current.verdict === 'duplicate'; hop += 1) {
      const next = current.duplicate_of ? byId.get(current.duplicate_of) : undefined;
      if (!next) return undefined;
      current = next;
    }
    return current.verdict === 'kept' ? current : undefined;
  };
  const finders = new Map<string, Set<string>>();
  const droppedBy = new Map<string, number>();
  let dropped = 0;
  for (const point of report.points) {
    const root = rootOf(point);
    if (!root) {
      dropped += 1;
      for (const execution of point.found_by) droppedBy.set(execution, (droppedBy.get(execution) ?? 0) + 1);
      continue;
    }
    const found = finders.get(root.id) ?? new Set<string>();
    point.found_by.forEach(execution => found.add(execution));
    finders.set(root.id, found);
  }
  const rows = report.contributions.map(({ execution }) => {
    // A point reworded twice by one execution is one point of the result.
    const mine = [...finders.values()].filter(found => found.has(execution));
    const left = droppedBy.get(execution) ?? 0;
    return { execution, raised: mine.length + left, inResult: mine.length, alone: mine.filter(found => found.size === 1).length, dropped: left };
  });
  return { rows, result: finders.size, alone: [...finders.values()].filter(found => found.size === 1).length, dropped };
}

/** A piece of a merge note: text, or a token (a point id, a path) shown as code. */
export type NotePart = string | { code: string };

/** `key` with each `{n}` slot filled by `slots[n]`, adjacent texts joined. */
function fill(t: Translate, key: string, ...slots: NotePart[][]): NotePart[] {
  const parts: NotePart[] = [];
  for (const piece of t(key).split(/(\{\d+\})/)) {
    const slot = /^\{(\d+)\}$/.exec(piece);
    for (const part of slot ? slots[Number(slot[1])] ?? [piece] : [piece]) {
      const last = parts[parts.length - 1];
      if (typeof part === 'string' && typeof last === 'string') parts[parts.length - 1] = last + part;
      else if (part !== '') parts.push(part);
    }
  }
  return parts;
}
const code = (text: string): NotePart[] => [{ code: text }];
const plain = (text: string | number): NotePart[] => [String(text)];

/**
 * KT-2498 — the merge's note in the interface's language, from its code; the
 * ids and paths it names are tokens. A report stored before the code, or a
 * code this interface does not word yet, shows the server's English `note`.
 */
export function mergeNoteParts(report: Pick<ShadowMergeReport, 'note' | 'note_code'>, t: Translate): NotePart[] {
  const worded = report.note_code ? noteWords(report.note_code, t) : null;
  return worded ?? (report.note ? [report.note] : []);
}

const REASON_CODES = [
  'did_not_run', 'disabled', 'still_running', 'failed', 'not_run', 'time_budget',
  'interrupted', 'empty_output', 'unproven',
] as const;

/**
 * KT-2560 — why a shadow is missing, or why a point lost its verified mark: the
 * server writes a code, then `: <detail>`. A text it did not write as a code
 * (a report stored before, a reason the merging agent wrote) is shown as it is.
 */
export function shadowReasonText(reason: string, t: Translate): string {
  const match = /^([a-z_]+)(?:: ([\s\S]*))?$/.exec(reason);
  const code = match?.[1];
  if (!code || !(REASON_CODES as readonly string[]).includes(code)) return reason;
  const detail = match?.[2];
  if (code === 'still_running') return t('wf.shadow.reason.still_running', detail ?? '');
  const text = t(`wf.shadow.reason.${code}`);
  return detail ? `${text}: ${detail}` : text;
}

/** The note as plain text, its tokens unmarked. */
export const notePartsText = (parts: NotePart[]): string =>
  parts.map(part => (typeof part === 'string' ? part : part.code)).join('');

function noteWords(note: MergeNote, t: Translate): NotePart[] | null {
  switch (note.code) {
    case 'no_shadow_output': return fill(t, 'wf.shadow.merge.note.noShadowOutput');
    case 'condense_timed_out': return fill(t, 'wf.shadow.merge.note.condenseTimedOut', plain(note.secs));
    case 'condense_failed': return fill(t, 'wf.shadow.merge.note.condenseFailed', plain(note.detail));
    case 'refused': {
      const why = refusalWords(note.refusal, t);
      return why == null ? null : fill(t, 'wf.shadow.merge.note.refused', why);
    }
    case 'agreement': return fill(t, 'wf.shadow.merge.note.agreement', plain(note.statement));
    default: return unworded(note);
  }
}

function refusalWords(refusal: MergeRefusal, t: Translate): NotePart[] | null {
  const unresolved = (key: string, point: string, fault: EvidenceFault) => {
    const why = faultWords(fault, t);
    return why == null ? null : fill(t, key, code(point), why);
  };
  switch (refusal.code) {
    case 'no_provenance': return fill(t, 'wf.shadow.merge.refusal.noProvenance');
    case 'provenance_not_closed': return fill(t, 'wf.shadow.merge.refusal.provenanceNotClosed');
    case 'invalid_provenance': return fill(t, 'wf.shadow.merge.refusal.invalidProvenance', plain(refusal.detail));
    case 'no_result': return fill(t, 'wf.shadow.merge.refusal.noResult');
    case 'no_finder': return fill(t, 'wf.shadow.merge.refusal.noFinder', code(refusal.point));
    case 'verified_on_execution_only': return fill(t, 'wf.shadow.merge.refusal.verifiedOnExecutionOnly', code(refusal.point));
    case 'verified_unresolved': return unresolved('wf.shadow.merge.refusal.verifiedUnresolved', refusal.point, refusal.fault);
    case 'shadow_only_unverified': return fill(t, 'wf.shadow.merge.refusal.shadowOnlyUnverified', code(refusal.point));
    case 'kept_unresolved': return unresolved('wf.shadow.merge.refusal.keptUnresolved', refusal.point, refusal.fault);
    case 'dropped_in_result': return fill(t, 'wf.shadow.merge.refusal.droppedInResult', code(refusal.point));
    case 'no_point_listed': return fill(t, 'wf.shadow.merge.refusal.noPointListed');
    case 'no_point_kept': return fill(t, 'wf.shadow.merge.refusal.noPointKept');
    default: return unworded(refusal);
  }
}

function faultWords(fault: EvidenceFault, t: Translate): NotePart[] | null {
  switch (fault.code) {
    case 'no_evidence': return fill(t, 'wf.shadow.merge.fault.noEvidence');
    case 'prose_only': return fill(t, 'wf.shadow.merge.fault.proseOnly');
    case 'missing_step_output': return fill(t, 'wf.shadow.merge.fault.missingStepOutput', code(fault.reference));
    case 'outside_tree': return fill(t, 'wf.shadow.merge.fault.outsideTree', code(fault.path));
    case 'missing_file': return fill(t, 'wf.shadow.merge.fault.missingFile', code(fault.path));
    case 'may_hold_secrets': return fill(t, 'wf.shadow.merge.fault.mayHoldSecrets', code(fault.path));
    case 'not_a_file': return fill(t, 'wf.shadow.merge.fault.notAFile', code(fault.path));
    case 'too_large': return fill(t, 'wf.shadow.merge.fault.tooLarge', code(fault.path));
    case 'unreadable': return fill(t, 'wf.shadow.merge.fault.unreadable', code(fault.path));
    case 'line_outside': return fill(t, 'wf.shadow.merge.fault.lineOutside', code(`${fault.path}:${fault.line}`), plain(fault.lines));
    default: return unworded(fault);
  }
}

/** A code a newer server sent: tsc fails here when a Rust variant is not worded above. */
function unworded(code: never): null {
  void code;
  return null;
}

/** The longest wait the backend accepts, in minutes. */
export const MAX_MERGE_MINUTES = 60;
/** The wait when the step sets none, in minutes. */
export const DEFAULT_MERGE_MINUTES = 10;

/** The shadows a merge selects: none named means every shadow of the step. */
export function mergedShadowIds(merge: ShadowMerge | undefined, shadows: readonly StepShadow[]): string[] {
  const named = merge?.shadows ?? [];
  return named.length > 0 ? named : shadows.map(shadow => shadow.id);
}

/** The merge once a shadow was renamed or removed: it names only shadows the step still carries. */
export function pruneMerge(
  merge: ShadowMerge | undefined, before: readonly StepShadow[], after: readonly StepShadow[],
): ShadowMerge | null | undefined {
  if (!merge) return undefined;
  if (after.length === 0) return null;
  const named = merge.shadows ?? [];
  if (named.length === 0) return undefined;
  const renamed = named.map(id => {
    const index = before.findIndex(shadow => shadow.id === id);
    return index >= 0 && after.length === before.length && after[index] ? after[index].id : id;
  });
  const kept = renamed.filter(id => after.some(shadow => shadow.id === id));
  if (kept.length === named.length && kept.every((id, i) => id === named[i])) return undefined;
  return { ...merge, shadows: kept.length === after.length ? [] : kept };
}
