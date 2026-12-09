// KT-1330 — the orchestration fold: which messages collapse, how runs are
// cut, and the rule that nothing needing the user's action is ever hidden.

import { describe, it, expect } from 'vitest';
import { groupMessagesWithToolFold } from '../discussionMessageGrouping';
import {
  foldOrchestrationRuns,
  isOrchestrationMessage,
  markWorkerEndNoticesSeen, nextExecutionLinksPoll, undecidedWorkerEndNotices,
  requiresUserAction, resolvedQuotaEscalations, resolvedNotices, resolvedWorkerEndNotices,
  type ExecutionLinksPoll, type ExecutionsNow, type FoldedRenderItem,
} from '../orchestrationFold';
import type { DiscussionMessage, ExecutionDiscussionLink } from '../../types/generated';

let tick = 0;
function mk(id: string, over: Partial<DiscussionMessage> = {}): DiscussionMessage {
  tick += 1;
  return {
    id,
    role: 'User',
    channel: 'main',
    content: `content of ${id}`,
    agent_type: null,
    timestamp: `2026-10-17T10:00:${String(tick % 60).padStart(2, '0')}Z`,
    tokens_used: 0,
    auth_mode: null,
    model_tier: null,
    author_pseudo: null,
    author_avatar_email: null,
    ...over,
  } as DiscussionMessage;
}

const orch = (id: string, over: Partial<DiscussionMessage> = {}) =>
  mk(id, { kind: 'orchestration', author_pseudo: 'Orchestrateur', ...over });

const fold = (
  messages: DiscussionMessage[],
  opts: Partial<Parameters<typeof foldOrchestrationRuns>[1]> = {},
) =>
  foldOrchestrationRuns(groupMessagesWithToolFold(messages), {
    hide: true,
    expandedRunIds: new Set(),
    ...opts,
  });

const shape = (items: FoldedRenderItem[]) =>
  items.map(item => {
    if (item.kind === 'orchestration-marker') return `fold(${item.messages.length}${item.expanded ? ',open' : ''})`;
    if (item.kind === 'tool-group') return 'tools';
    return item.msg.id;
  });

describe('isOrchestrationMessage', () => {
  it('trusts the typed kind and nothing else', () => {
    expect(isOrchestrationMessage(orch('a'))).toBe(true);
    expect(isOrchestrationMessage(mk('b'))).toBe(false);
    // Not text matching: the id prefix and the pseudonym alone prove nothing
    // on the client — the backend resolves legacy rows into `kind`.
    expect(isOrchestrationMessage(mk('orch-review-request:x:0', { author_pseudo: 'Orchestrateur' }))).toBe(false);
  });
});

describe('foldOrchestrationRuns', () => {
  it('leaves everything untouched while the toggle is off', () => {
    const msgs = [mk('h1'), orch('o1'), orch('o2'), mk('h2')];
    expect(shape(fold(msgs, { hide: false }))).toEqual(['h1', 'o1', 'o2', 'h2']);
  });

  it('collapses one run of consecutive orchestration messages into one marker', () => {
    const msgs = [mk('h1'), orch('o1'), orch('o2'), orch('o3'), mk('h2')];
    const items = fold(msgs);
    expect(shape(items)).toEqual(['h1', 'fold(3)', 'h2']);
    const marker = items[1];
    expect(marker.kind === 'orchestration-marker' && marker.runId).toBe('o1');
  });

  it('cuts a run at every non-orchestration message', () => {
    const msgs = [orch('o1'), orch('o2'), mk('h1'), orch('o3'), mk('a1', { role: 'Agent' }), orch('o4'), orch('o5')];
    expect(shape(fold(msgs))).toEqual(['fold(2)', 'h1', 'fold(1)', 'a1', 'fold(2)']);
  });

  it('never folds a note into a run, even an orchestration-kind one', () => {
    const msgs = [orch('o1'), orch('n1', { channel: 'note' }), orch('o2')];
    expect(shape(fold(msgs))).toEqual(['fold(1)', 'n1', 'fold(1)']);
  });

  it('opens a run on demand and keeps the marker so it can be closed again', () => {
    const msgs = [orch('o1'), orch('o2'), mk('h1')];
    expect(shape(fold(msgs, { expandedRunIds: new Set(['o1']) }))).toEqual(['fold(2,open)', 'o1', 'o2', 'h1']);
  });

  it('keeps an expanded run open when more orchestration lands after it', () => {
    const msgs = [orch('o1'), orch('o2'), orch('o3')];
    expect(shape(fold(msgs, { expandedRunIds: new Set(['o1']) }))).toEqual(['fold(3,open)', 'o1', 'o2', 'o3']);
  });

  it('does not let a run span two calendar days', () => {
    const msgs = [
      orch('o1', { timestamp: '2026-10-16T12:00:00Z' }),
      orch('o2', { timestamp: '2026-10-18T12:00:00Z' }),
    ];
    expect(shape(fold(msgs))).toEqual(['fold(1)', 'fold(1)']);
  });

  it('breaks a run at a tool-call group', () => {
    const tool = mk('t1', { role: 'System', content: '[kronn-internal: qa_run] ok' });
    const items = fold([orch('o1'), tool, orch('o2')]);
    expect(shape(items)).toEqual(['fold(1)', 'tools', 'fold(1)']);
  });

  describe('never hides what needs the user', () => {
    it('keeps an orchestration message carrying a kronn-question card', () => {
      const card = orch('o2', {
        content: 'Pick one\n\n```kronn-question\n{"version":1,"key":"k","question":"Q?","options":[]}\n```',
      });
      expect(shape(fold([orch('o1'), card, orch('o3')]))).toEqual(['fold(1)', 'o2', 'fold(1)']);
    });

    it('keeps a campaign gate parked on a human, folds its release', () => {
      const gate = orch('orch-campaign-gate:run-1:exec-1:awaiting:0');
      const released = orch('orch-campaign-gate:run-1:exec-1:resumed:0');
      expect(shape(fold([gate, released]))).toEqual([gate.id, 'fold(1)']);
    });

    it('keeps a message that still has an action attached', () => {
      const msgs = [orch('o1'), orch('o2'), orch('o3')];
      const items = fold(msgs, { hasActions: id => id === 'o2' });
      expect(shape(items)).toEqual(['fold(1)', 'o2', 'fold(1)']);
    });

    it('keeps a message a search hit or deep link points at', () => {
      const items = fold([orch('o1'), orch('o2')], { forceVisibleIds: new Set(['o2']) });
      expect(shape(items)).toEqual(['fold(1)', 'o2']);
    });
  });
});

describe('requiresUserAction', () => {
  it('is false for plain orchestration chatter', () => {
    expect(requiresUserAction(orch('orch-review-request:e:0'))).toBe(false);
    expect(requiresUserAction(orch('delivery-summary:e:0', { content: 'Delivery accepted' }))).toBe(false);
  });

  it('recognises a kronn-question fence and a human gate', () => {
    expect(requiresUserAction(mk('x', { content: '```kronn-question\n{}\n```' }))).toBe(true);
    expect(requiresUserAction(mk('orch-campaign-gate:r:e:awaiting:2'))).toBe(true);
  });

  it('keeps every generated notice that asks a person to decide', () => {
    for (const id of [
      'orch-escalation:exec-1:7',
      'provider-quota-escalation:job-1',
      'orch-disk-pressure:now',
      'orch-integration-refused:exec-1:2',
      'orch-worker-undelivered:exec-1:job-1',
      // Posted before the id was per dispatch: still a decision to take.
      'orch-worker-undelivered:exec-1',
      'orch-worker-stopped:exec-1:job-1',
      'orch-worker-timed-out:exec-1:job-1',
      'orch-principal-timeout:exec-1:review_wait_timeout:job',
    ]) {
      expect(requiresUserAction(orch(id)), id).toBe(true);
    }
  });

  it('never folds an escalation into a run', () => {
    const items = groupMessagesWithToolFold([
      orch('orch-dispatch:a'), orch('orch-escalation:exec-1:7'), orch('orch-dispatch:b'),
    ]);
    const folded = foldOrchestrationRuns(items, { hide: true, expandedRunIds: new Set() });
    expect(folded.some(item => 'msg' in item && item.msg.id === 'orch-escalation:exec-1:7')).toBe(true);
  });
});

// KT-1664 — a quota escalation closes itself when the worker resumes: the
// orchestrator's `provider-quota-resumed:<job>` line settles the notice.
describe('a resumed quota escalation', () => {
  it('is settled by the resumed line of the same refused dispatch only', () => {
    const msgs = [
      orch('provider-quota-escalation:job-1'),
      orch('provider-quota-escalation:job-2'),
      orch('provider-quota-resumed:job-1'),
      orch('provider-quota-resumed:job-3'),
    ];
    expect([...resolvedQuotaEscalations(msgs)]).toEqual(['provider-quota-escalation:job-1']);
  });

  it('no longer requires a human, and folds again like any orchestrator post', () => {
    const open = orch('provider-quota-escalation:job-1');
    const msgs = [orch('orch-dispatch:a'), open, orch('provider-quota-resumed:job-1')];
    const resolved = resolvedQuotaEscalations(msgs);
    expect(requiresUserAction(open)).toBe(true);
    expect(requiresUserAction(open, () => false, resolved)).toBe(false);

    const items = groupMessagesWithToolFold(msgs);
    const stillOpen = foldOrchestrationRuns(items, { hide: true, expandedRunIds: new Set() });
    expect(stillOpen.some(item => 'msg' in item && item.msg.id === open.id)).toBe(true);
    const settled = foldOrchestrationRuns(items, { hide: true, expandedRunIds: new Set(), resolvedIds: resolved });
    expect(settled.some(item => 'msg' in item)).toBe(false);
    expect(settled).toHaveLength(1);
  });

  it('keeps a notice open that carries an action the user can still take', () => {
    const open = orch('provider-quota-escalation:job-1');
    const resolved = resolvedQuotaEscalations([open, orch('provider-quota-resumed:job-1')]);
    expect(requiresUserAction(open, id => id === open.id, resolved)).toBe(true);
  });
});

// KT-2115 item 24 — a worker-end notice (undelivered, stopped, timed out) is
// posted per dispatch; once the execution moved on, it asks nothing any more.
describe('a worker-end notice the execution moved on from', () => {
  it('is settled by a later orchestrator post about the same execution only', () => {
    // What reaches the parent room: another end, a review request, a terminal event.
    const msgs = [
      orch('orch-worker-undelivered:exec-1:job-1'),
      orch('orch-worker-stopped:exec-2:job-2'),
      orch('orch-worker-timed-out:exec-3:job-3'),
      orch('orch-worker-undelivered:exec-1:job-4'),
      orch('orch-review-request:exec-3:0'),
      orch('orch-principal-terminal:exec-2:Cancelled'),
    ];
    expect([...resolvedWorkerEndNotices(msgs)].sort()).toEqual([
      'orch-worker-stopped:exec-2:job-2',
      'orch-worker-timed-out:exec-3:job-3',
      'orch-worker-undelivered:exec-1:job-1',
    ]);
  });

  // Review round 1, point 6 — a resume or a reassign is posted in the worker's
  // room, never here: the execution's current dispatch settles the notice.
  // Times on the page's clock: the notice was first seen at SEEN, polls are sent after it.
  const SEEN = 1_000;
  const polled = (
    dispatch: string | null | undefined,
    fetchedAt = SEEN + 1,
    notice = 'orch-worker-undelivered:exec-1:job-1',
  ): ExecutionsNow => ({
    byId: new Map([['exec-1', { dispatch_job_id: dispatch as string | null }]]),
    fetchedAt,
    answeredAt: fetchedAt,
    seenAt: new Map([[notice, SEEN]]),
  });

  it('is settled once its execution is on another dispatch than its own', () => {
    const notice = orch('orch-worker-undelivered:exec-1:job-1');
    const msgs = [orch('orch-review-request:exec-1:0'), notice];
    const settled = (now?: ExecutionsNow) => resolvedWorkerEndNotices(msgs, now).has(notice.id);
    // Resumed on a new dispatch (parked again on it or not), or reassigned.
    expect(settled(polled('job-2'))).toBe(true);
    expect(settled(polled(null))).toBe(true);
    // Still on this dispatch (parked, or escalated after a restart), or not known.
    expect(settled(polled('job-1'))).toBe(false);
    expect(settled({ byId: new Map(), fetchedAt: SEEN + 1, answeredAt: SEEN + 1, seenAt: new Map() })).toBe(false);
    expect(settled()).toBe(false);
  });

  // Review round 3 — the notice's server timestamp and the poll's client time are two clocks:
  // only the page's counts, from when the notice was first seen there.
  it('settles on the first poll after the notice was seen, a client clock 10 minutes behind', () => {
    const posted = new Date(Date.now() + 10 * 60_000).toISOString();
    const notice = orch('orch-worker-undelivered:exec-1:job-1', { timestamp: posted });
    const now: ExecutionsNow = {
      byId: new Map([['exec-1', { dispatch_job_id: 'job-2' }]]),
      fetchedAt: 2,
      answeredAt: 2,
      seenAt: new Map([[notice.id, 1]]),
    };
    expect(resolvedWorkerEndNotices([notice], now).has(notice.id)).toBe(true);
  });

  it('is never settled by a poll sent before the notice was seen', () => {
    // A client clock ahead of the server: by the server's clock, the poll is after the notice.
    const notice = orch('orch-worker-undelivered:exec-1:job-1', { timestamp: '2026-10-18T12:00:00Z' });
    const seen = Date.now() + 10 * 60_000;
    const before = (fetchedAt: number): ExecutionsNow => ({
      byId: new Map([['exec-1', { dispatch_job_id: 'job-0' }]]),
      fetchedAt,
      answeredAt: fetchedAt,
      seenAt: new Map([[notice.id, seen]]),
    });
    expect(resolvedWorkerEndNotices([notice], before(seen - 1)).has(notice.id)).toBe(false);
    expect(resolvedWorkerEndNotices([notice], before(seen)).has(notice.id)).toBe(false);
    // Not seen on this page at all.
    const unseen = { ...before(seen + 1), seenAt: new Map() };
    expect(resolvedWorkerEndNotices([notice], unseen).has(notice.id)).toBe(false);
  });

  // Review round 4 — until a poll sent after it was seen answers, a notice is not decided.
  it('is undecided until a poll sent after it was seen has answered', () => {
    const notice = orch('orch-worker-undelivered:exec-1:job-1');
    const undecided = (now: ExecutionsNow) => undecidedWorkerEndNotices([notice], now).has(notice.id);
    expect(undecided({ ...polled('job-1'), seenAt: new Map() })).toBe(true);
    expect(undecided(polled('job-1', SEEN))).toBe(true);
    expect(undecided(polled('job-1'))).toBe(false);
    // A superseded notice is settled, never undecided.
    const later = orch('orch-review-request:exec-1:1');
    expect(undecidedWorkerEndNotices([notice, later], polled('job-1', SEEN)).size).toBe(0);
  });

  // Review round 2, N5 — an older backend sends no dispatch_job_id at all.
  it('is not settled by a link without the dispatch field', () => {
    const notice = orch('orch-worker-undelivered:exec-1:job-1');
    expect(resolvedWorkerEndNotices([notice], polled(undefined)).has(notice.id)).toBe(false);
  });

  it('folds once its execution was resumed, through resolvedNotices', () => {
    const open = orch('orch-worker-stopped:exec-1:job-1');
    const msgs = [mk('human-1'), open];
    const resolved = resolvedNotices(msgs, polled('job-2', SEEN + 1, open.id));
    expect(resolved.has(open.id)).toBe(true);
    const shown = foldOrchestrationRuns(groupMessagesWithToolFold(msgs), {
      hide: true, expandedRunIds: new Set(), resolvedIds: resolved,
    })
      .filter(item => 'msg' in item)
      .map(item => (item as { msg: DiscussionMessage }).msg.id);
    expect(shown).toEqual(['human-1']);
  });

  it('stays open while it is the latest word on its execution', () => {
    const msgs = [
      orch('orch-review-request:exec-1:0'),
      orch('orch-worker-undelivered:exec-1:job-1'),
      orch('orch-worker-timed-out:exec-9:job-9'),
    ];
    expect(resolvedWorkerEndNotices(msgs).size).toBe(0);
  });

  it('folds again once settled, with the quota escalations settled alongside', () => {
    const open = orch('orch-worker-undelivered:exec-1:job-1');
    const msgs = [
      open,
      orch('orch-worker-undelivered:exec-1:job-2'),
      orch('provider-quota-escalation:job-5'),
      orch('provider-quota-resumed:job-5'),
    ];
    const resolved = resolvedNotices(msgs);
    expect(resolved.has(open.id)).toBe(true);
    expect(resolved.has('provider-quota-escalation:job-5')).toBe(true);
    expect(resolved.has('orch-worker-undelivered:exec-1:job-2')).toBe(false);

    const folded = foldOrchestrationRuns(groupMessagesWithToolFold(msgs), {
      hide: true, expandedRunIds: new Set(), resolvedIds: resolved,
    });
    const shown = folded
      .filter(item => 'msg' in item)
      .map(item => (item as { msg: DiscussionMessage }).msg.id);
    expect(shown).toEqual(['orch-worker-undelivered:exec-1:job-2']);
  });
});

// KT-2115 review round 3 — the links poll and the notices, on the client's clock only.
describe('the execution links poll', () => {
  const link = (dispatch: string) => ({ execution_id: 'exec-1', dispatch_job_id: dispatch }) as ExecutionDiscussionLink;
  const shown: ExecutionLinksPoll = { links: [link('job-2')], fetchedAt: 1_000, answeredAt: 1_000, seenAt: new Map() };

  it('advances on an unchanged answer, keeping the same links array', () => {
    const seen = new Map([['orch-worker-undelivered:exec-1:job-1', 2_000]]);
    const next = nextExecutionLinksPoll(shown, [link('job-2')], 3_000, seen);
    expect(next.fetchedAt).toBe(3_000);
    expect(next.links).toBe(shown.links);
    expect(next.seenAt.get('orch-worker-undelivered:exec-1:job-1')).toBe(2_000);
  });

  it('keeps the whole state on an unchanged answer when no notice was seen since', () => {
    const seen = new Map([['orch-worker-undelivered:exec-1:job-1', 500]]);
    expect(nextExecutionLinksPoll(shown, [link('job-2')], 3_000, seen)).toBe(shown);
  });

  it('takes a changed answer, and drops the answer to an older poll', () => {
    const next = nextExecutionLinksPoll(shown, [link('job-3')], 3_000, new Map());
    expect(next.links.map(item => item.dispatch_job_id)).toEqual(['job-3']);
    expect(nextExecutionLinksPoll(next, [link('job-2')], 2_000, new Map())).toBe(next);
  });

  it('answers a failed poll without links: a notice waiting on it is decided, not settled', () => {
    const notice = 'orch-worker-undelivered:exec-1:job-1';
    const seen = new Map([[notice, 2_000]]);
    const next = nextExecutionLinksPoll(shown, null, 3_000, seen);
    expect([next.links, next.fetchedAt, next.answeredAt]).toEqual([shown.links, 1_000, 3_000]);
    expect(nextExecutionLinksPoll(next, null, 4_000, seen)).toBe(next);
  });

  // Review round 4 — a notice that arrives live is folded until its poll answers, then opens once.
  it('opens a live notice once, and keeps it open until its execution moves on', () => {
    const notice = orch('orch-worker-undelivered:exec-1:job-1');
    const msgs = [orch('orch-review-request:exec-1:0'), notice];
    const seen = new Map<string, number>();
    let poll: ExecutionLinksPoll = { links: [link('job-1')], fetchedAt: 1, answeredAt: 1, seenAt: new Map() };
    const folded = () => resolvedNotices(msgs, {
      byId: new Map(poll.links.map(item => [item.execution_id, item])),
      fetchedAt: poll.fetchedAt,
      answeredAt: poll.answeredAt,
      seenAt: poll.seenAt,
    }).has(notice.id);
    const states = [folded()];
    markWorkerEndNoticesSeen(msgs, seen, 2);
    states.push(folded());
    for (const [dispatch, sentAt] of [['job-1', 3], ['job-1', 4], ['job-1', 5], ['job-2', 6]] as const) {
      poll = nextExecutionLinksPoll(poll, [link(dispatch)], sentAt, seen);
      states.push(folded());
    }
    // Not seen yet, then its poll in flight, then open on its own dispatch, then settled.
    expect(states).toEqual([true, true, false, false, false, true]);
  });

  it('stamps a worker-end notice when it is first seen only', () => {
    const seen = new Map<string, number>();
    const msgs = [orch('orch-worker-stopped:exec-1:job-1'), orch('orch-review-request:exec-1:0')];
    expect(markWorkerEndNoticesSeen(msgs, seen, 10)).toBe(true);
    expect(markWorkerEndNoticesSeen(msgs, seen, 20)).toBe(false);
    expect([...seen]).toEqual([['orch-worker-stopped:exec-1:job-1', 10]]);
  });
});
