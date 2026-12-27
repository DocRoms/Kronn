// KT-1904 — every notice about the open room, in the one slot above its thread.
// The page says which conditions hold; the order lives in THREAD_NOTICES.
import { GitBranch, MessageSquare, Play } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { AgentReadiness, AgentType, Discussion, DiscussionQuestion } from '../types/generated';
import { useT } from '../lib/I18nContext';
import { discussions as discussionsApi } from '../lib/api';
import {
  applyAnsweredQuestion,
  refreshDiscussionQuestions,
  useDiscussionQuestions,
} from '../lib/discussionQuestions';
import { questionCardSelector } from '../lib/questionReveal';
import { refusalWithFallback, userError } from '../lib/userError';
import { THREAD_NOTICES, type SlotNotice } from '../lib/noticeSlot';
import { dismissUnauditedNotice, isUnauditedNoticeDismissed } from '../lib/unauditedNotice';
import { newTabClickProps } from '../lib/newTabNavigation';
import { PAGE_PATHS, projectPath } from '../lib/routes';
import { AgentReadinessSummary } from './AgentReadinessPanel';
import { NoticeSlot } from './NoticeSlot';
import { useConfirm } from './ui/useConfirm';
import './ThreadNotices.css';

const KIRO_TOOL_LOGS_ISSUE = 'https://github.com/kirodotdev/Kiro/issues/5006';

export interface ThreadNoticesProps {
  /** The open room; without one only the test-mode notice can show. */
  discussionId?: string | null;
  /** Re-reads the pending questions when the thread moves on. */
  messageRevision?: string;
  /** Brings a message into view and keeps it there while the thread lays out. */
  onRevealMessage?: (messageId: string, anchorSelector?: string) => void;
  agent?: AgentType;
  testMode?: { discussion: Discussion; busy: boolean; onExit: () => void } | null;
  loadError?: { message: string; onRetry: () => void } | null;
  reconnecting?: boolean;
  agentDisabled?: { agentLabel: string; onOpenSettings: () => void } | null;
  readiness?: { results: AgentReadiness[]; onDismiss: () => void } | null;
  unaudited?: { projectId: string; hasBriefing: boolean; onOpenProject: () => void } | null;
  auditRunning?: boolean;
  className?: string;
}

export function ThreadNotices({
  discussionId = null, messageRevision, onRevealMessage, agent, testMode, loadError, reconnecting,
  agentDisabled, readiness, unaudited, auditRunning, className,
}: ThreadNoticesProps) {
  const { t, tp } = useT();
  const { questions, pendingCount } = useDiscussionQuestions(discussionId);
  useEffect(() => {
    if (discussionId) refreshDiscussionQuestions(discussionId);
  }, [discussionId, messageRevision]);
  const declineAll = useDeclineAll(discussionId, pendingCount);
  // Closed here, or earlier for this project (remembered across reloads).
  const [closedProject, setClosedProject] = useState<string | null>(null);
  const unauditedClosed = !!unaudited
    && (closedProject === unaudited.projectId || isUnauditedNoticeDismissed(unaudited.projectId));

  const notices: SlotNotice[] = [];
  if (loadError) {
    notices.push({
      id: 'loadError',
      content: t('disc.loadFailed', loadError.message),
      action: { label: t('disc.loadRetry'), onClick: loadError.onRetry },
    });
  }
  if (reconnecting) notices.push({ id: 'reconnecting', content: t('disc.realtimeReconnecting') });
  if (agentDisabled) {
    notices.push({
      id: 'agentDisabled',
      testId: 'disc-agent-disabled-notice',
      content: t('disc.agentDisabled', agentDisabled.agentLabel),
      action: {
        label: t('disc.agentDisabledLink'),
        onClick: agentDisabled.onOpenSettings,
        buttonProps: newTabClickProps(PAGE_PATHS.settings),
      },
    });
  }
  if (discussionId && pendingCount > 0) {
    // The question itself, not just a count: often it can be answered without going anywhere.
    const pending = questions.filter(question => question.state === 'pending');
    const first = pending[0];
    notices.push({
      id: 'pendingQuestions',
      testId: 'disc-question-banner',
      title: tp('disc.question.bannerPending', pendingCount),
      content: (first || declineAll.error) ? (
        <>
          {first && <span className="thread-notice-question">{first.question}</span>}
          {declineAll.error && (
            <span className="thread-notice-error" role="alert" data-testid="disc-question-decline-all-error">
              {declineAll.error}
            </span>
          )}
        </>
      ) : null,
      action: [
        ...(first && onRevealMessage ? [{
          label: t('disc.question.bannerGo'),
          testId: 'disc-question-banner-go',
          onClick: () => onRevealMessage(first.source_message_id, questionCardSelector(first.id)),
        }] : []),
        // KT-2288 — every open card refused without a message, as « Refuser » does one by one.
        ...(pending.length > 0 ? [{
          label: declineAll.busy ? t('disc.question.declineAllBusy') : t('disc.question.declineAll'),
          testId: 'disc-question-decline-all',
          onClick: () => void declineAll.run(pending),
          buttonProps: { disabled: declineAll.busy, title: t('disc.question.declineAllHint') },
        }] : []),
      ],
    });
  }
  if (testMode) {
    const { discussion, busy, onExit } = testMode;
    notices.push({
      id: 'testMode',
      testId: 'test-mode-notice',
      title: t('testMode.bannerHeadline'),
      // The git state behind it, for whoever reads branches.
      content: (
        <span className="thread-notice-test-mode">
          <GitBranch size={10} aria-hidden="true" />
          <code>{discussion.worktree_branch ?? ''}</code>
          <span aria-hidden="true">·</span>
          <span>{t('testMode.bannerRestore', discussion.test_mode_restore_branch || '—')}</span>
          <span aria-hidden="true">·</span>
          <span>{discussion.title}</span>
        </span>
      ),
      action: {
        label: busy ? t('testMode.exiting') : t('testMode.exit'),
        onClick: onExit,
        buttonProps: { disabled: busy, title: t('testMode.exitTooltip') },
      },
    });
  }
  if (readiness && readiness.results.length > 0) {
    notices.push({
      id: 'readiness',
      testId: 'agent-readiness-notice',
      content: <AgentReadinessSummary results={readiness.results} t={t} />,
      onDismiss: readiness.onDismiss,
    });
  }
  if (unaudited && !unauditedClosed) {
    // With a briefing the audit can start; without one the briefing comes first.
    // KT-2501 — a phone gets one short line: the long text took more height than the thread.
    notices.push({
      id: 'unaudited',
      testId: 'disc-unaudited-notice',
      className: 'thread-notice-unaudited',
      onDismiss: () => {
        dismissUnauditedNotice(unaudited.projectId);
        setClosedProject(unaudited.projectId);
      },
      content: (
        <>
          <span className="thread-notice-unaudited-full">
            {unaudited.hasBriefing ? t('audit.unauditedWarningWithBriefing') : t('audit.unauditedWarning')}
          </span>
          <span className="thread-notice-unaudited-short">
            {unaudited.hasBriefing ? t('audit.unauditedShortWithBriefing') : t('audit.unauditedShort')}
          </span>
        </>
      ),
      action: {
        label: unaudited.hasBriefing ? t('audit.unauditedCtaLaunch') : t('audit.unauditedCtaBriefing'),
        icon: unaudited.hasBriefing ? <Play /> : <MessageSquare />,
        onClick: unaudited.onOpenProject,
        buttonProps: newTabClickProps(projectPath(unaudited.projectId)),
      },
    });
  }
  if (agent === 'Vibe') notices.push({ id: 'vibeNoMcp', content: t('disc.agentNotice.vibe') });
  if (auditRunning) notices.push({ id: 'auditRunning', content: t('audit.runningMcpFilterBanner') });
  if (agent === 'Kiro') {
    notices.push({
      id: 'kiroToolLogs',
      content: (
        <>
          {t('disc.agentNotice.kiro')}{' '}
          <a className="kr-inline-link" href={KIRO_TOOL_LOGS_ISSUE} target="_blank" rel="noopener noreferrer">
            {t('disc.agentNotice.kiroIssue')}
          </a>
        </>
      ),
    });
  }

  return (
    <>
      <NoticeSlot
        notices={notices}
        sources={THREAD_NOTICES}
        className={className ? `thread-notices ${className}` : 'thread-notices'}
        testId="thread-notices"
      />
      {declineAll.dialog}
    </>
  );
}

/** KT-2288 — refuses every open card of the room after one confirmation that
 *  counts them. Each is closed as « Refuser » without a message closes it
 *  (KT-1955): no agent is told, nothing is launched. */
function useDeclineAll(discussionId: string | null, pendingCount: number) {
  const { t, tp } = useT();
  const { confirm, dialog } = useConfirm();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const inFlight = useRef(false);
  // Another room's failure is not this room's, nor a failure since settled.
  useEffect(() => { setError(''); }, [discussionId]);
  useEffect(() => { if (pendingCount === 0) setError(''); }, [pendingCount]);

  const run = async (pending: readonly Pick<DiscussionQuestion, 'id' | 'revision'>[]) => {
    if (!discussionId || inFlight.current || pending.length === 0) return;
    inFlight.current = true;
    try {
      const confirmed = await confirm({
        title: tp('disc.question.declineAllTitle', pending.length),
        message: t('disc.question.declineAllMessage'),
        confirmLabel: tp('disc.question.declineAllConfirm', pending.length),
        tone: 'danger',
      });
      if (!confirmed) return;
      setBusy(true);
      setError('');
      let failed = 0;
      let firstError = '';
      for (const question of pending) {
        try {
          const updated = await discussionsApi.declineQuestion(discussionId, question.id, {
            revision: question.revision,
            reason: null,
            idempotency_key: crypto.randomUUID(),
          });
          applyAnsweredQuestion(discussionId, updated);
        } catch (cause) {
          failed += 1;
          firstError ||= refusalWithFallback(cause, undefined, userError(cause));
        }
      }
      if (failed > 0) {
        setError(tp('disc.question.declineAllFailed', failed, firstError));
        // A card settled elsewhere meanwhile: the durable rows are the truth.
        refreshDiscussionQuestions(discussionId);
      }
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  return { run, busy, error, dialog };
}
