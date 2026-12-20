// KT-1904 — one notice slot above the thread and one in the composer: the most
// urgent notice shows, the others wait behind a "+N".
import type { ReactNode } from 'react';
import type { NoticeAction } from '../components/ui/Notice';
import type { NoticeTone } from '../components/ui/feedbackKinds';

/** error: something failed or cannot work; attention: something to look at
 *  before going on; info: something to know. */
export type NoticeSeverity = 'error' | 'attention' | 'info';

export const SEVERITY_RANK: Record<NoticeSeverity, number> = { error: 0, attention: 1, info: 2 };
export const SEVERITY_TONE: Record<NoticeSeverity, NoticeTone> = { error: 'danger', attention: 'warning', info: 'info' };

export interface NoticeSource {
  id: string;
  severity: NoticeSeverity;
}

export interface SlotNotice {
  /** An id of the slot's source table. */
  id: string;
  title?: ReactNode;
  content: ReactNode;
  action?: NoticeAction | NoticeAction[];
  onDismiss?: () => void;
  testId?: string;
  className?: string;
}

export interface RankedNotice extends SlotNotice {
  severity: NoticeSeverity;
}

/** The notices above the thread. Severity first; within a severity, this order:
 *  - error: the room did not load, then the live link is down, then its agent is off;
 *  - attention: a decision waits, the main repo is on a test branch, agents were
 *    launched unchecked, the project has no audit, Vibe runs without MCP;
 *  - info: an audit filters the MCPs for now, Kiro's output may hold tool logs. */
export const THREAD_NOTICES: readonly NoticeSource[] = [
  { id: 'loadError', severity: 'error' },
  { id: 'reconnecting', severity: 'error' },
  { id: 'agentDisabled', severity: 'error' },
  { id: 'pendingQuestions', severity: 'attention' },
  { id: 'testMode', severity: 'attention' },
  { id: 'readiness', severity: 'attention' },
  { id: 'unaudited', severity: 'attention' },
  { id: 'vibeNoMcp', severity: 'attention' },
  { id: 'auditRunning', severity: 'info' },
  { id: 'kiroToolLogs', severity: 'info' },
];

/** The transient strips of the composer. The strips that hold what is being
 *  written (quote, files, draft, delegation, targets…) never enter this slot.
 *  The workspace failed first, then the dictation in the order it happens. */
export const COMPOSER_NOTICES: readonly NoticeSource[] = [
  { id: 'workspaceError', severity: 'error' },
  { id: 'voiceCountdown', severity: 'info' },
  { id: 'recording', severity: 'info' },
  { id: 'sttLoading', severity: 'info' },
  { id: 'transcribing', severity: 'info' },
];

/** The notices from the most urgent down. An id missing from the table sorts
 *  last, as info, rather than disappear. */
export function rankNotices(notices: readonly SlotNotice[], sources: readonly NoticeSource[]): RankedNotice[] {
  const place = (id: string) => {
    const index = sources.findIndex(source => source.id === id);
    return index < 0 ? { severity: 'info' as const, index: sources.length } : { severity: sources[index].severity, index };
  };
  return notices
    .map(notice => ({ notice, ...place(notice.id) }))
    .sort((a, b) => SEVERITY_RANK[a.severity] - SEVERITY_RANK[b.severity] || a.index - b.index)
    .map(({ notice, severity }) => ({ ...notice, severity }));
}
