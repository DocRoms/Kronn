// KT-1330 — fold the orchestrator's own room posts behind one marker.
//
// A campaign room fills with review requests, delivery summaries, terminal
// events, bounces and timeouts. "Hide orchestration messages" collapses each
// run of consecutive ones into a single expandable marker, so nothing is
// silently lost and the conversation stays readable.
//
// Display only: the transcript, the agents' read paths and the unread basis
// are decided elsewhere (the backend never filters on this). Pure — no DOM, no
// storage — so the rules are pinned by unit tests.

import type { DiscussionMessage, ExecutionDiscussionLink } from '../types/generated';
import { localCalendarDayKey } from './discussionDates';
import type { DiscussionRenderItem } from './discussionMessageGrouping';

/** A render item once orchestration runs are folded. */
export type FoldedRenderItem =
  | DiscussionRenderItem
  | {
      kind: 'orchestration-marker';
      /** Id of the run's first message — stable across re-renders, so the
       *  expanded state survives new messages landing after the run. */
      runId: string;
      messages: DiscussionMessage[];
      expanded: boolean;
    };

/** The backend stamps `kind: 'orchestration'` (and resolves legacy rows to it
 *  on read); the field is omitted for ordinary messages. */
export function isOrchestrationMessage(message: DiscussionMessage): boolean {
  return message.kind === 'orchestration';
}

/** A fenced `kronn-question` card asks the human something. */
const QUESTION_FENCE = /^[ \t]*```+[ \t]*kronn-question\b/m;

/** The campaign parked on a human: `orch-campaign-gate:{run}:{exec}:awaiting:{n}`.
 *  Its release (`:resumed:`) asks nothing and folds like any other post. */
const HUMAN_GATE_ID = /^orch-campaign-gate:[^:]*:[^:]*:awaiting:/;
/** Generated notices that ask a person to decide: an escalation, an exhausted
 * provider quota, disk pressure, a refused integration, a worker that left
 * without delivering or was stopped before it did (by a person, or at the run
 * time limit), a review waiting too long. */
/** KT-2353 — the « Publier N PR » card: the human publishes, or not. */
const PUBLISH_CARD_ID = /^kronn-publish:/;
const HUMAN_DECISION_ID = /^(orch-escalation|provider-quota-escalation|orch-disk-pressure|orch-integration-refused|orch-worker-undelivered|orch-worker-stopped|orch-worker-timed-out|orch-principal-timeout):/;

/** KT-1664 — an exhausted-quota escalation (`provider-quota-escalation:{job}`)
 *  closes itself when the provider answers again: the orchestrator then posts
 *  `provider-quota-resumed:{job}` for the same refused dispatch. */
const QUOTA_ESCALATION_PREFIX = 'provider-quota-escalation:';
const QUOTA_RESUMED_PREFIX = 'provider-quota-resumed:';
const EMPTY_IDS: ReadonlySet<string> = new Set();

/** The quota escalations of `messages` that were resumed since: nobody has to
 *  act on them any more. */
export function resolvedQuotaEscalations(
  messages: readonly Pick<DiscussionMessage, 'id'>[],
): Set<string> {
  const ids = new Set(messages.map(({ id }) => id));
  const resolved = new Set<string>();
  for (const id of ids) {
    if (!id.startsWith(QUOTA_RESUMED_PREFIX)) continue;
    const escalation = `${QUOTA_ESCALATION_PREFIX}${id.slice(QUOTA_RESUMED_PREFIX.length)}`;
    if (ids.has(escalation)) resolved.add(escalation);
  }
  return resolved;
}

/** KT-2115 item 24 — a worker that ended without delivering, was stopped, or
 *  hit a time limit: `orch-worker-{undelivered|stopped|timed-out}:{exec}:{dispatch}`,
 *  one per dispatch. */
const WORKER_END_NOTICE_ID = /^orch-worker-(?:undelivered|stopped|timed-out):([^:]+):(.+)$/;
/** Any orchestrator post about an execution: `orch-{kind}:{exec}:…`. */
const EXECUTION_POST_ID = /^orch-[a-z-]+:([^:]+):/;

/** The polled execution links, on one clock (the page's counter): when the last poll that brought
 *  links, and the last that answered at all, were sent, and when each notice was first seen. */
export interface ExecutionsNow {
  byId: ReadonlyMap<string, Pick<ExecutionDiscussionLink, 'dispatch_job_id'>>;
  fetchedAt: number;
  answeredAt: number;
  seenAt: ReadonlyMap<string, number>;
}

/** The worker-end notices a later post about their execution supersedes, and each execution's
 *  latest word when it is a worker-end notice (by execution id). */
function workerEndNotices(messages: readonly Pick<DiscussionMessage, 'id'>[]) {
  const superseded = new Set<string>();
  const latest = new Map<string, string>();
  for (const { id } of messages) {
    const execution = EXECUTION_POST_ID.exec(id)?.[1];
    if (!execution) continue;
    const earlier = latest.get(execution);
    if (earlier) superseded.add(earlier);
    latest.delete(execution);
    if (WORKER_END_NOTICE_ID.test(id)) latest.set(execution, id);
  }
  return { superseded, latest };
}

/** KT-2115 item 24 — a resume or reassign is posted in the worker's room only: the
 *  execution's current dispatch, polled after the notice was seen, settles it too. */
export function resolvedWorkerEndNotices(
  messages: readonly Pick<DiscussionMessage, 'id'>[],
  executions?: ExecutionsNow,
): Set<string> {
  const { superseded: resolved, latest } = workerEndNotices(messages);
  if (!executions) return resolved;
  for (const [execution, notice] of latest) {
    const link = executions.byId.get(execution);
    const seenAt = executions.seenAt.get(notice);
    // A poll sent before the notice was seen, or a backend without the field, says nothing of it.
    if (!link || link.dispatch_job_id === undefined || seenAt === undefined) continue;
    if (!(executions.fetchedAt > seenAt)) continue;
    if (link.dispatch_job_id !== WORKER_END_NOTICE_ID.exec(notice)?.[2]) resolved.add(notice);
  }
  return resolved;
}

/** KT-2115 review round 4 — the latest notices no poll sent after they were seen has answered:
 *  shown folded meanwhile, so a notice settled before its room opened never flashes open. */
export function undecidedWorkerEndNotices(
  messages: readonly Pick<DiscussionMessage, 'id'>[],
  executions: ExecutionsNow,
): Set<string> {
  const undecided = new Set<string>();
  for (const notice of workerEndNotices(messages).latest.values()) {
    const seenAt = executions.seenAt.get(notice);
    if (seenAt === undefined || !(executions.answeredAt > seenAt)) undecided.add(notice);
  }
  return undecided;
}

/** Stamps with `now` each worker-end notice of `messages` not seen before; true when one was new. */
export function markWorkerEndNoticesSeen(
  messages: readonly Pick<DiscussionMessage, 'id'>[],
  seenAt: Map<string, number>,
  now: number,
): boolean {
  let added = false;
  for (const { id } of messages) {
    if (!WORKER_END_NOTICE_ID.test(id) || seenAt.has(id)) continue;
    seenAt.set(id, now);
    added = true;
  }
  return added;
}

/** What the page keeps of the links poll (see `ExecutionsNow`). */
export interface ExecutionLinksPoll {
  links: ExecutionDiscussionLink[];
  fetchedAt: number;
  answeredAt: number;
  seenAt: ReadonlyMap<string, number>;
}

/** The poll state once the poll sent at `sentAt` answered `next`, or failed (`null`). An unchanged
 *  answer keeps its links array, and the whole state when it decides no notice. */
export function nextExecutionLinksPoll(
  previous: ExecutionLinksPoll,
  next: ExecutionDiscussionLink[] | null,
  sentAt: number,
  seenAt: ReadonlyMap<string, number>,
): ExecutionLinksPoll {
  const seenSince = (from: number) => [...seenAt.values()].some(seen => seen >= from && seen < sentAt);
  const answeredAt = Math.max(previous.answeredAt, sentAt);
  // A failed poll still answers: a notice waiting on it opens rather than stay folded unseen.
  if (next === null) {
    return seenSince(previous.answeredAt) ? { ...previous, answeredAt, seenAt: new Map(seenAt) } : previous;
  }
  // The answer to a poll older than the links shown.
  if (sentAt < previous.fetchedAt) return previous;
  const unchanged = JSON.stringify(previous.links) === JSON.stringify(next);
  if (unchanged && !seenSince(previous.fetchedAt)) return previous;
  return { links: unchanged ? previous.links : next, fetchedAt: sentAt, answeredAt, seenAt: new Map(seenAt) };
}

/** Every notice of `messages` shown folded: nobody has to act on it any more, or no poll sent
 *  after it was seen has answered yet. */
export function resolvedNotices(
  messages: readonly Pick<DiscussionMessage, 'id'>[],
  executions?: ExecutionsNow,
): Set<string> {
  return new Set([
    ...resolvedQuotaEscalations(messages),
    ...resolvedWorkerEndNotices(messages, executions),
    ...(executions ? undecidedWorkerEndNotices(messages, executions) : []),
  ]);
}

/**
 * A message that needs the user's action is never hidden: a question card, a
 * message carrying actions the user can still take, or a human gate. Folding
 * it would leave the campaign waiting on something nobody can see. A
 * `resolved` notice (a quota escalation the worker resumed from) asks nothing.
 */
export function requiresUserAction(
  message: DiscussionMessage,
  hasActions: (messageId: string) => boolean = () => false,
  resolved: ReadonlySet<string> = EMPTY_IDS,
): boolean {
  return QUESTION_FENCE.test(message.content)
    || HUMAN_GATE_ID.test(message.id)
    || PUBLISH_CARD_ID.test(message.id)
    || (HUMAN_DECISION_ID.test(message.id) && !resolved.has(message.id))
    || hasActions(message.id);
}

export interface OrchestrationFoldOptions {
  /** The toggle: `true` folds, `false` returns the items untouched. */
  hide: boolean;
  /** Runs (by first message id) the user opened. */
  expandedRunIds: ReadonlySet<string>;
  /** Messages with an open action attached (see `requiresUserAction`). */
  hasActions?: (messageId: string) => boolean;
  /** Messages that must stay visible regardless (search hit, deep link). */
  forceVisibleIds?: ReadonlySet<string>;
  /** Notices shown folded (see `resolvedNotices`): settled, or not decided yet. */
  resolvedIds?: ReadonlySet<string>;
}

/**
 * Replace each run of consecutive hidden orchestration messages by one marker.
 * Anything else — a human or agent message, a tool group, a note, an
 * actionable orchestration message — ends the run. An expanded run keeps its
 * marker (so it can be collapsed again) followed by its messages.
 */
export function foldOrchestrationRuns(
  items: DiscussionRenderItem[],
  options: OrchestrationFoldOptions,
): FoldedRenderItem[] {
  if (!options.hide) return items;
  const { expandedRunIds, hasActions, forceVisibleIds, resolvedIds } = options;
  const folded: FoldedRenderItem[] = [];
  let run: DiscussionRenderItem[] = [];

  const flush = () => {
    if (run.length === 0) return;
    const messages = run.map(item => (item as { msg: DiscussionMessage }).msg);
    const runId = messages[0].id;
    const expanded = expandedRunIds.has(runId);
    folded.push({ kind: 'orchestration-marker', runId, messages, expanded });
    if (expanded) folded.push(...run);
    run = [];
  };

  for (const item of items) {
    const foldable = item.kind === 'message'
      && item.msg.channel !== 'note'
      && isOrchestrationMessage(item.msg)
      && !requiresUserAction(item.msg, hasActions, resolvedIds)
      && !forceVisibleIds?.has(item.msg.id);
    if (foldable) {
      // A day separator hangs off the first message of an item, so a run never
      // spans two calendar days (same rule as the tool-call fold).
      const previous = run.at(-1);
      const previousDay = previous ? localCalendarDayKey((previous as { msg: DiscussionMessage }).msg.timestamp) : null;
      const currentDay = localCalendarDayKey(item.msg.timestamp);
      if (previousDay !== null && currentDay !== null && previousDay !== currentDay) flush();
      run.push(item);
    } else {
      flush();
      folded.push(item);
    }
  }
  flush();
  return folded;
}
