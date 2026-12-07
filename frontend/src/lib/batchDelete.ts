// KT-2209 — what the person reads after a batch delete, which also removes each
// Isolated child's worktree and branch. A refusal and each kept item come with a
// code the interface words (KT-2270); the English texts stay for agents.

import { localizedRefusal, refusalDetail, refusalMessage, refusalParams } from './userError';
import { ApiRequestError } from './apiRequestError';
import type { BatchDeleteKept, BatchDeleteKeptReason } from '../types/generated';

export interface DeletedBatch {
  discussions_deleted: number;
  kept_worktrees?: string[];
  kept_branches?: string[];
  notes?: string[];
  kept?: BatchDeleteKept[];
}

/** The code of a batch delete refused while a child's agent or command still
 *  runs (`ApiErrorCode::BatchChildRunning`): the toast names « Stop the batch ». */
export const BATCH_CHILD_RUNNING = 'batch_child_running';

/** A batch action's run is gone (`not_found`): deleted from another tab, or by an agent. */
export const isBatchGone = (e: unknown) => e instanceof ApiRequestError && e.code === 'not_found';

/** A batch action's refusal in the person's language: a batch already gone is said
 *  so, whatever the server's English (KT-2270). */
function batchRefusalText(e: unknown, t: Translate, tp?: TranslatePlural, locale?: string): string {
  return isBatchGone(e) ? t('refusal.batchGone') : localizedRefusal(e, t, tp, locale);
}

/** A refused batch delete's toast: why, the checkouts released before, the way out of a
 *  running child, and the server's whole text (paths, ids) for « Details » when it sent one. */
export function batchDeleteRefusal(
  e: unknown,
  t: Translate,
  tp: TranslatePlural,
  locale?: string,
): { message: string; details: BatchKeptDetails | null } {
  const lines = [t('disc.batchDeleteError', batchRefusalText(e, t, tp, locale))];
  const released = Number(refusalParams(e).released ?? 0);
  if (released > 0) lines.push(tp('disc.batchDeleteReleased', released));
  if (e instanceof ApiRequestError && e.code === BATCH_CHILD_RUNNING) {
    lines.push(t('disc.batchDeleteStopHint', t('disc.batchStopAction')));
  }
  // A batch already gone has nothing more to say behind « Details ».
  const refusal = isBatchGone(e) ? null : refusalDetail(e);
  return { message: lines.join('\n'), details: refusal ? { items: [], notes: [], refusal } : null };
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
    deps.toast(deps.t('disc.batchStopError', isBatchGone(e) ? deps.t('refusal.batchGone') : refusalMessage(e)), 'error');
  }
}

/** What a batch delete toast's « Details » opens, whole: what it kept, or the
 *  server's text of its refusal as received. */
export interface BatchKeptDetails {
  items: BatchDeleteKept[];
  notes: string[];
  refusal?: string;
}

export interface BatchDeleteToast {
  message: string;
  kind: 'success' | 'warning';
  /** Something was kept: it stays until the person closes it. */
  persistent: boolean;
  /** What « Details » shows; null when nothing was kept. */
  details: BatchKeptDetails | null;
}

type Translate = (key: string, ...args: (string | number)[]) => string;
type TranslatePlural = (key: string, count: number, ...args: (string | number)[]) => string;

/** At most this many kept items in the toast; the rest are counted. */
export const MAX_KEPT_LINES = 3;

/** Longer names are cut in their middle, between words: the end keeps the id suffix. */
const SHORT_NAME_MAX = 32;
const SHORT_NAME_TAIL = 12;

function cutMiddle(name: string): string {
  // By code point: a cut never splits a character outside the BMP.
  const chars = Array.from(name);
  if (chars.length <= SHORT_NAME_MAX) return name;
  const lastHyphen = chars.lastIndexOf('-');
  const last = chars.slice(lastHyphen + 1);
  const tail = last.length > 0 && last.length <= SHORT_NAME_TAIL ? last : chars.slice(-SHORT_NAME_TAIL);
  let head = chars.slice(0, SHORT_NAME_MAX - 1 - tail.length);
  const boundary = head.lastIndexOf('-');
  if (chars[head.length] !== '-' && boundary > 0) head = head.slice(0, boundary);
  return `${head.join('').replace(/-+$/, '')}…${tail.join('')}`;
}

/** A kept item as the toast names it: a worktree by its folder, a branch
 *  without `kronn/`, never a whole path. */
export function keptShortName(item: BatchDeleteKept, t: Translate): string {
  if (item.kind === 'worktree' && item.path) {
    const folder = item.path.replace(/[\\/]+$/, '').split(/[\\/]/).pop();
    if (folder) return cutMiddle(folder);
  }
  if (item.kind === 'branch' && item.branch) return cutMiddle(item.branch.replace(/^kronn\//, ''));
  return item.kind === 'worktree' ? t('disc.batchKept.kind.worktree') : t('disc.batchKept.kind.branch');
}

/** The first characters of a commit id, as git shows a short one. */
export const shortCommit = (commit: string) => commit.slice(0, 7);

/** Why an item stayed, in a few words; null when Kronn did not word it (`other`,
 *  or a code this interface does not know yet): its English `detail` is quoted.
 *  `commit` is how a commit id is shown. */
export function keptReasonWords(
  reason: BatchDeleteKeptReason,
  t: Translate,
  tp: TranslatePlural,
  commit: (id: string) => string = shortCommit,
): string | null {
  switch (reason.code) {
    case 'shared_worktree': return tp('disc.batchKept.reason.shared', reason.discussions.length);
    case 'unregistered_worktree': return t('disc.batchKept.reason.unregistered');
    case 'unmanaged_worktree': return t('disc.batchKept.reason.unmanaged');
    case 'unsaved_work': return t('disc.batchKept.reason.unsaved');
    case 'unreadable_worktree': return t('disc.batchKept.reason.unreadable');
    case 'nested_repository': return t('disc.batchKept.reason.nested');
    case 'partly_removed': return t('disc.batchKept.reason.partly');
    case 'unmerged_commit': return t('disc.batchKept.reason.unmerged', commit(reason.commit));
    case 'branch_in_use': return t('disc.batchKept.reason.branchInUse');
    case 'not_the_discussion_branch': return t('disc.batchKept.reason.otherBranch');
    case 'no_own_branch': return t('disc.batchKept.reason.noOwnBranch');
    case 'other': return null;
    default: return unknownReason(reason);
  }
}

/** A code a newer server sent: tsc fails here when a Rust variant is not worded above. */
function unknownReason(reason: never): null {
  void reason;
  return null;
}

/** The kept items, from `kept`, else (an older server) from the English lists. */
function keptItems(res: DeletedBatch): BatchDeleteKept[] {
  if (res.kept) return res.kept;
  const uncoded = (kind: BatchDeleteKept['kind']) => (detail: string): BatchDeleteKept => ({
    kind, path: null, branch: null, reason: { code: 'other' }, detail,
  });
  return [
    ...(res.kept_worktrees ?? []).map(uncoded('worktree')),
    ...(res.kept_branches ?? []).map(uncoded('branch')),
  ];
}

/**
 * KT-2270 — the toast after a batch delete: how many worktrees and branches
 * stayed, the first few by a short name with their reason in a few words,
 * and how many more; the whole of it is behind « Details ».
 */
export function batchDeleteToast(
  res: DeletedBatch,
  t: Translate,
  tp: TranslatePlural,
): BatchDeleteToast {
  const items = keptItems(res);
  const notes = res.notes ?? [];
  const parts = [tp('disc.batchDeletedToast', res.discussions_deleted)];
  const worktrees = items.filter(item => item.kind === 'worktree').length;
  // A worktree on another branch keeps that branch and the discussion's own.
  const branches = items.filter(item => item.kind === 'branch').length
    + items.filter(item => item.reason.code === 'not_the_discussion_branch').length;
  const counted = [
    worktrees > 0 ? tp('disc.batchKept.worktrees', worktrees) : null,
    branches > 0 ? tp('disc.batchKept.branches', branches) : null,
  ].filter((part): part is string => part !== null);
  if (counted.length > 0) {
    const lines = [counted.length === 2
      ? t('disc.batchKept.leadBoth', counted[0], counted[1])
      : t('disc.batchKept.lead', counted[0])];
    for (const item of items.slice(0, MAX_KEPT_LINES)) {
      const words = keptReasonWords(item.reason, t, tp)
        ?? t('disc.batchKept.reason.other', t('disc.batchKept.details'));
      lines.push(t('disc.batchKept.line', keptShortName(item, t), words));
    }
    if (items.length > MAX_KEPT_LINES) {
      lines.push(tp('disc.batchKept.more', items.length - MAX_KEPT_LINES, t('disc.batchKept.details')));
    }
    parts.push(lines.join('\n'));
  }
  if (notes.length > 0) {
    parts.push(tp('disc.batchKept.notes', notes.length, t('disc.batchKept.details')));
  }
  const kept = items.length + notes.length > 0;
  return {
    message: parts.join('\n\n'),
    kind: worktrees > 0 ? 'warning' : 'success',
    persistent: kept,
    details: kept ? { items, notes } : null,
  };
}

/** What « Copy » in the details gives: one worktree path or branch per line, or a
 *  refusal's whole text. */
export function keptCopyText(details: BatchKeptDetails): string {
  if (details.refusal) return details.refusal;
  return details.items
    .flatMap(item => [
      (item.kind === 'worktree' ? item.path : item.branch) ?? item.detail,
      ...(item.reason.code === 'not_the_discussion_branch' ? [item.reason.expected] : []),
    ])
    .join('\n');
}
