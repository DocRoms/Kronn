// KT-1904 — the slot shows the most urgent notice: error, then attention, then
// info; within a severity, the order of its table.
import { describe, expect, it } from 'vitest';
import { COMPOSER_NOTICES, rankNotices, THREAD_NOTICES, type NoticeSource } from '../noticeSlot';

const ids = (list: { id: string }[]) => list.map(item => item.id);
const notice = (id: string) => ({ id, content: id });

describe('rankNotices', () => {
  const table: NoticeSource[] = [
    { id: 'tip', severity: 'info' },
    { id: 'look', severity: 'attention' },
    { id: 'broken', severity: 'error' },
    { id: 'look2', severity: 'attention' },
  ];

  it('puts error before attention before info, whatever the table order', () => {
    expect(ids(rankNotices([notice('tip'), notice('look'), notice('broken')], table))).toEqual(['broken', 'look', 'tip']);
  });

  it('keeps the table order within a severity, whatever the arrival order', () => {
    expect(ids(rankNotices([notice('look2'), notice('look')], table))).toEqual(['look', 'look2']);
  });

  it('carries the severity of the table, and puts an unknown id last as info', () => {
    const ranked = rankNotices([notice('stray'), notice('tip')], table);
    expect(ranked.map(item => [item.id, item.severity])).toEqual([['tip', 'info'], ['stray', 'info']]);
  });

  it('returns nothing for no notice', () => {
    expect(rankNotices([], table)).toEqual([]);
  });
});

describe('the shipped tables', () => {
  const bySeverity = (table: readonly NoticeSource[]) => ({
    error: table.filter(s => s.severity === 'error').map(s => s.id),
    attention: table.filter(s => s.severity === 'attention').map(s => s.id),
    info: table.filter(s => s.severity === 'info').map(s => s.id),
  });

  it('ranks the thread notices', () => {
    expect(bySeverity(THREAD_NOTICES)).toEqual({
      error: ['loadError', 'reconnecting', 'agentDisabled'],
      attention: ['pendingQuestions', 'testMode', 'readiness', 'unaudited', 'vibeNoMcp'],
      info: ['auditRunning', 'kiroToolLogs'],
    });
  });

  it('ranks the composer notices: the workspace error over the dictation', () => {
    expect(bySeverity(COMPOSER_NOTICES)).toEqual({
      error: ['workspaceError'],
      attention: [],
      info: ['voiceCountdown', 'recording', 'sttLoading', 'transcribing'],
    });
  });

  it('names each source once', () => {
    for (const table of [THREAD_NOTICES, COMPOSER_NOTICES]) {
      expect(new Set(ids([...table])).size).toBe(table.length);
    }
  });
});
