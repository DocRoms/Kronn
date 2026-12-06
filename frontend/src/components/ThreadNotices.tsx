// KT-1904 — every notice about the open room, in the one slot above its thread.
// The page says which conditions hold; the order lives in THREAD_NOTICES.
import { GitBranch, MessageSquare, Play } from 'lucide-react';
import { useEffect } from 'react';
import type { AgentReadiness, AgentType, Discussion } from '../types/generated';
import { useT } from '../lib/I18nContext';
import { refreshDiscussionQuestions, useDiscussionQuestions } from '../lib/discussionQuestions';
import { THREAD_NOTICES, type SlotNotice } from '../lib/noticeSlot';
import { newTabClickProps } from '../lib/newTabNavigation';
import { PAGE_PATHS, projectPath } from '../lib/routes';
import { AgentReadinessSummary } from './AgentReadinessPanel';
import { NoticeSlot } from './NoticeSlot';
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
    const first = questions.find(question => question.state === 'pending');
    notices.push({
      id: 'pendingQuestions',
      testId: 'disc-question-banner',
      title: tp('disc.question.bannerPending', pendingCount),
      content: first ? <span className="thread-notice-question">{first.question}</span> : null,
      action: first && onRevealMessage ? {
        label: t('disc.question.bannerGo'),
        testId: 'disc-question-banner-go',
        onClick: () => onRevealMessage(first.source_message_id, `[data-testid="disc-question-${first.id}"]`),
      } : undefined,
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
  if (unaudited) {
    // With a briefing the audit can start; without one the briefing comes first.
    notices.push({
      id: 'unaudited',
      content: unaudited.hasBriefing ? t('audit.unauditedWarningWithBriefing') : t('audit.unauditedWarning'),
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
    <NoticeSlot
      notices={notices}
      sources={THREAD_NOTICES}
      className={className ? `thread-notices ${className}` : 'thread-notices'}
      testId="thread-notices"
    />
  );
}
