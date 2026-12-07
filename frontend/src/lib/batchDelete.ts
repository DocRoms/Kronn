// KT-2209 — what the person reads after a batch delete. Deleting a batch also
// removes each Isolated child's worktree and branch. The backend refuses the
// whole delete while a child holds unsaved work or its agent still runs; what
// it still keeps once the rows are gone, it says, with the reason for each:
// `kept_worktrees` (another discussion shares it, or it was written to during
// the delete) and `kept_branches` (a commit no other branch reaches, or
// another discussion names it).

import { refusalMessage } from './userError';

export interface DeletedBatch {
  discussions_deleted: number;
  kept_worktrees?: string[];
  kept_branches?: string[];
  notes?: string[];
}

/**
 * The error code of a batch delete refused while a child's agent or command
 * still runs (`ApiErrorCode::BatchChildRunning` in backend/src/models/mod.rs).
 * The refusal is shown whole, then the batch menu's « Stop the batch » is
 * named in the person's language.
 */
export const BATCH_CHILD_RUNNING = 'batch_child_running';

/** The toast text of a refused batch delete, whole, with the way out. */
export function batchDeleteRefusal(refusal: string, code: string | undefined, t: Translate): string {
  const message = t('disc.batchDeleteError', refusal);
  return code === BATCH_CHILD_RUNNING
    ? `${message}\n${t('disc.batchDeleteStopHint')}`
    : message;
}

/** `runs` with `runId` added (a batch whose delete found a child's work live). */
export function withRun(runs: ReadonlySet<string>, runId: string): ReadonlySet<string> {
  if (runs.has(runId)) return runs;
  const next = new Set(runs);
  next.add(runId);
  return next;
}

/** `runs` without `runId` (the batch is deleted). */
export function withoutRun(runs: ReadonlySet<string>, runId: string): ReadonlySet<string> {
  if (!runs.has(runId)) return runs;
  const next = new Set(runs);
  next.delete(runId);
  return next;
}

/** A batch run's state, as the batch summaries report it. */
export interface BatchLiveness {
  run_id: string;
  status: string;
  live_work?: boolean;
}

/** The run states « Stop the batch » still has something to stop in. */
const ACTIVE_RUN_STATUSES = new Set(['Pending', 'Running', 'WaitingApproval', 'WaitingQuota']);

/**
 * `runs` kept only for the batches a fresh summary list still shows active or
 * with a child's work live (KT-2209): a batch that ended, or was deleted, no
 * longer offers « Stop the batch » until the page reloads.
 */
export function pruneLiveRuns(
  runs: ReadonlySet<string>,
  summaries: readonly BatchLiveness[],
): ReadonlySet<string> {
  if (runs.size === 0) return runs;
  const live = new Set(
    summaries
      .filter(summary => summary.live_work === true || ACTIVE_RUN_STATUSES.has(summary.status))
      .map(summary => summary.run_id),
  );
  const next = new Set([...runs].filter(runId => live.has(runId)));
  return next.size === runs.size ? runs : next;
}

/** The toast after « Stop the batch »: when nothing ran any more, it says so. */
export function batchStopToast(
  res: { run_cancelled: boolean; child_discs_cancelled: number },
  t: Translate,
): { message: string; kind: 'success' | 'info' } {
  return res.run_cancelled || res.child_discs_cancelled > 0
    ? { message: t('disc.batchStopToast'), kind: 'success' }
    : { message: t('disc.batchStopNothing'), kind: 'info' };
}

/**
 * « Stop the batch » `runId` (KT-2209): the toast says what was stopped, and a
 * Stop that answered forgets the batch from the ones offering Stop after a
 * refused delete; the next summary offers it again only if a child's work is
 * still live. A failed Stop keeps it, with the reason shown.
 */
export async function stopBatch(
  runId: string,
  deps: {
    stop: (runId: string) => Promise<{ run_cancelled: boolean; child_discs_cancelled: number }>;
    toast: (message: string, kind: 'success' | 'info' | 'error') => void;
    forget: (runId: string) => void;
    refresh: () => void;
    t: Translate;
  },
): Promise<void> {
  try {
    const stopped = batchStopToast(await deps.stop(runId), deps.t);
    deps.toast(stopped.message, stopped.kind);
    deps.forget(runId);
    deps.refresh();
  } catch (e) {
    deps.toast(deps.t('disc.batchStopError', refusalMessage(e)), 'error');
  }
}

export interface BatchDeleteToast {
  message: string;
  kind: 'success' | 'warning';
  /** A list of paths to read: it stays until the person closes it. */
  persistent: boolean;
}

type Translate = (key: string, ...args: (string | number)[]) => string;
type TranslatePlural = (key: string, count: number, ...args: (string | number)[]) => string;

export function batchDeleteToast(
  res: DeletedBatch,
  _t: Translate,
  tp: TranslatePlural,
): BatchDeleteToast {
  const worktrees = res.kept_worktrees ?? [];
  const branches = res.kept_branches ?? [];
  const parts = [tp('disc.batchDeletedToast', res.discussions_deleted)];
  if (worktrees.length > 0) {
    parts.push(tp('disc.batchDeleteKeptWorktrees', worktrees.length, worktrees.join('\n')));
  }
  if (branches.length > 0) {
    parts.push(tp('disc.batchDeleteKeptBranches', branches.length, branches.join('\n')));
  }
  const notes = res.notes ?? [];
  if (notes.length > 0) {
    parts.push(notes.join('\n'));
  }
  const kept = worktrees.length + branches.length + notes.length > 0;
  return {
    message: parts.join('\n\n'),
    kind: worktrees.length > 0 ? 'warning' : 'success',
    persistent: kept,
  };
}
