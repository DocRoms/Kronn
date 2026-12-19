// One label map per engine enum, so a chip, a list row and a banner never
// disagree on a run status, a step type or a trigger (KT-2328).
import type { CollectQuickExecOutputFormat, RunStatus, StepType } from '../types/generated';

type Translate = (key: string, ...args: (string | number)[]) => string;

const RUN_STATUS_KEYS: Record<RunStatus, string> = {
  Pending: 'run.status.queued',
  Running: 'run.status.running',
  Success: 'run.status.success',
  Partial: 'run.status.partial',
  Failed: 'run.status.failed',
  Cancelled: 'run.status.cancelled',
  WaitingApproval: 'run.status.waiting_approval',
  StoppedByGuard: 'run.status.stopped_by_guard',
  Interrupted: 'run.status.interrupted',
  // KT-1657 — paused, not running: it resumes by itself or by hand.
  WaitingQuota: 'wf.quota.pausedShort',
  // KT-2175 — a step's status only; never a run's.
  Routed: 'run.status.routed',
};

// A step envelope's own status (OK / PARTIAL / ERROR) reads as the run's.
const ENVELOPE_STATUS_KEYS: Record<string, string> = {
  OK: 'run.status.success',
  PARTIAL: 'run.status.partial',
  ERROR: 'run.status.failed',
};

/** The label of a run, step or envelope status; an unknown value is shown as is. */
export function runStatusLabel(t: Translate, status: string): string {
  const key = (RUN_STATUS_KEYS as Record<string, string>)[status] ?? ENVELOPE_STATUS_KEYS[status];
  return key ? t(key) : status;
}

const STEP_TYPE_KEYS: Record<StepType['type'], string> = {
  Agent: 'wiz.stepTypeAgent',
  ApiCall: 'wiz.stepTypeApiCall',
  BatchQuickPrompt: 'wiz.stepTypeBatchQP',
  Notify: 'wiz.stepTypeNotify',
  Gate: 'wiz.stepTypeGate',
  Exec: 'wiz.stepTypeExec',
  BatchApiCall: 'wiz.stepTypeBatchApi',
  JsonData: 'wiz.stepTypeJsonData',
  CollectApiData: 'wiz.stepTypeCollectApiData',
  TransformData: 'wiz.stepTypeTransformData',
  PublishPageData: 'wiz.stepTypePublishPage',
  SubWorkflow: 'wiz.stepTypeSubWorkflow',
  TriggerWorkflow: 'wiz.stepTypeTriggerWorkflow',
  DelegateSubtasks: 'wiz.stepTypeDelegateSubtasks',
  TaskBoard: 'wiz.stepTypeTaskBoard',
  Decide: 'wiz.stepTypeDecide',
};

/** The label key of a step type; a step without one is an Agent step. */
export function stepTypeLabelKey(type: string | null | undefined): string | null {
  return (STEP_TYPE_KEYS as Record<string, string>)[type ?? 'Agent'] ?? null;
}

/** The label of a step type; a type this build does not know is named as such. */
export function stepTypeLabel(t: Translate, type: string | null | undefined): string {
  const key = stepTypeLabelKey(type);
  return key ? t(key) : t('wiz.stepTypeUnknown', type ?? '');
}

const TRIGGER_KIND_KEYS: Record<string, string> = {
  manual: 'wf.manual',
  cron: 'wf.triggerKind.cron',
  tracker: 'wf.triggerKind.tracker',
  watch: 'wf.triggerKind.watch',
};

/** The label of a trigger kind, whether it is written `Cron` (a workflow) or `cron` (a summary). */
export function triggerKindLabel(t: Translate, kind: string): string {
  const key = TRIGGER_KIND_KEYS[kind.toLowerCase()];
  return key ? t(key) : kind;
}

/** The label of a Quick Exec output format. */
export const QUICK_EXEC_FORMATS: readonly CollectQuickExecOutputFormat[] = ['json', 'csv', 'text', 'lines'];

export function quickExecFormatLabel(t: Translate, format: CollectQuickExecOutputFormat): string {
  switch (format) {
    case 'json': return 'JSON';
    case 'csv': return 'CSV → JSON';
    case 'text': return t('qe.text');
    case 'lines': return t('qe.lines');
    default: return format;
  }
}
