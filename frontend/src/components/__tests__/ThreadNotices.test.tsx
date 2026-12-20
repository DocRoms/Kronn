// KT-1904 — one notice above the thread: the most urgent shows, a toggle under
// it unfolds the others, each with its own action.
import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { AgentReadiness, Discussion } from '../../types/generated';

const { questionsMock } = vi.hoisted(() => ({ questionsMock: vi.fn() }));

vi.mock('../../lib/api', () => ({ discussions: { questions: questionsMock } }));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => [key, ...args].join(' '),
    tp: (key: string, count: number, ...args: (string | number)[]) => [`${key}.${count === 1 ? 'one' : 'other'}`, ...args].join(' '),
  }),
}));

import { ThreadNotices } from '../ThreadNotices';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';
import { UNAUDITED_NOTICE_DISMISSED_KEY } from '../../lib/unauditedNotice';

function disc(overrides: Partial<Discussion> = {}): Discussion {
  return {
    id: 'd-1', project_id: 'p-1', title: 'Switch theme tokens',
    agent: 'ClaudeCode', language: 'en',
    participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0, tier: 'default', summary_strategy: 'OnDemand', introspection_call_count: 0,
    archived: false, pinned: false, pin_first_message: false,
    workspace_mode: 'Isolated',
    worktree_branch: 'kronn/switch-theme',
    test_mode_restore_branch: 'main',
    created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
    awaiting_agent: false,
    ...overrides,
  } as Discussion;
}

const notices = () => screen.getByTestId('thread-notices').querySelectorAll('.ui-notice');

beforeEach(() => {
  vi.clearAllMocks();
  resetDiscussionQuestions();
  localStorage.removeItem(UNAUDITED_NOTICE_DISMISSED_KEY);
  questionsMock.mockResolvedValue({ questions: [], pending_count: 0 });
});
afterEach(() => cleanup());

describe('ThreadNotices — one slot', () => {
  it('shows the most urgent of four notices and counts the other three, which unfold with their actions', () => {
    const onOpenSettings = vi.fn();
    const onOpenProject = vi.fn();
    render(
      <ThreadNotices
        auditRunning
        unaudited={{ projectId: 'p-1', hasBriefing: false, onOpenProject }}
        agentDisabled={{ agentLabel: 'Codex', onOpenSettings }}
        reconnecting
      />,
    );

    expect(notices()).toHaveLength(1);
    expect(notices()[0]).toHaveTextContent('disc.realtimeReconnecting');
    expect(notices()[0]).toHaveAttribute('data-tone', 'danger');
    const more = screen.getByRole('button', { name: 'noticeSlot.more.other 3' });
    expect(more).toHaveAttribute('aria-expanded', 'false');
    // A full-width row under the first notice, not a column beside it.
    expect(more.previousElementSibling).toBe(notices()[0]);
    expect(more.parentElement).toBe(screen.getByTestId('thread-notices'));

    fireEvent.click(more);
    expect(more).toHaveAttribute('aria-expanded', 'true');
    expect(more).toHaveAccessibleName('noticeSlot.less');
    expect(more.getAttribute('aria-controls')).toBe(notices()[1].parentElement?.id);
    expect([...notices()].map(n => n.getAttribute('data-tone'))).toEqual(['danger', 'danger', 'warning', 'info']);
    expect(notices()[1]).toHaveTextContent('disc.agentDisabled Codex');
    expect(notices()[2]).toHaveTextContent('audit.unauditedWarning');
    expect(notices()[3]).toHaveTextContent('audit.runningMcpFilterBanner');

    fireEvent.click(within(notices()[1] as HTMLElement).getByRole('button', { name: 'disc.agentDisabledLink' }));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    fireEvent.click(within(notices()[2] as HTMLElement).getByRole('button', { name: 'audit.unauditedCtaBriefing' }));
    expect(onOpenProject).toHaveBeenCalledTimes(1);

    fireEvent.click(more);
    expect(more).toHaveAttribute('aria-expanded', 'false');
    expect(more).toHaveAccessibleName('noticeSlot.more.other 3');
    expect(notices()).toHaveLength(1);
  });

  it('shows no toggle for a single notice, and nothing at all for none', () => {
    const { rerender } = render(<ThreadNotices auditRunning />);
    expect(notices()).toHaveLength(1);
    expect(screen.queryByRole('button', { name: /noticeSlot\.more/ })).toBeNull();
    rerender(<ThreadNotices />);
    expect(screen.queryByTestId('thread-notices')).toBeNull();
  });

  it('retries a room that did not load', () => {
    const onRetry = vi.fn();
    render(<ThreadNotices loadError={{ message: 'HTTP 500', onRetry }} />);
    expect(notices()[0]).toHaveTextContent('disc.loadFailed HTTP 500');
    fireEvent.click(screen.getByRole('button', { name: 'disc.loadRetry' }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('launches the audit when the project has a briefing', () => {
    render(<ThreadNotices unaudited={{ projectId: 'p-1', hasBriefing: true, onOpenProject: vi.fn() }} />);
    expect(notices()[0]).toHaveTextContent('audit.unauditedWarningWithBriefing');
    expect(screen.getByRole('button', { name: 'audit.unauditedCtaLaunch' })).toBeInTheDocument();
  });

  // KT-2501 — the long text took more height than the thread on a phone; the
  // stylesheet shows this one line there instead.
  it('gives the unaudited notice a one-line text for a phone, briefing or not', () => {
    const { rerender } = render(<ThreadNotices unaudited={{ projectId: 'p-1', hasBriefing: false, onOpenProject: vi.fn() }} />);
    const notice = screen.getByTestId('disc-unaudited-notice');
    expect(notice).toHaveClass('thread-notice-unaudited');
    expect(notice.querySelector('.thread-notice-unaudited-short')).toHaveTextContent(/^audit\.unauditedShort$/);
    expect(notice.querySelector('.thread-notice-unaudited-full')).toHaveTextContent(/^audit\.unauditedWarning$/);
    rerender(<ThreadNotices unaudited={{ projectId: 'p-1', hasBriefing: true, onOpenProject: vi.fn() }} />);
    expect(screen.getByTestId('disc-unaudited-notice').querySelector('.thread-notice-unaudited-short'))
      .toHaveTextContent(/^audit\.unauditedShortWithBriefing$/);
  });

  it('closes the unaudited notice, and keeps it closed for that project only after a reload', () => {
    const unaudited = (projectId: string) => ({ projectId, hasBriefing: false, onOpenProject: vi.fn() });
    const { unmount } = render(<ThreadNotices discussionId="d-1" unaudited={unaudited('p-1')} />);
    const notice = screen.getByTestId('disc-unaudited-notice');
    fireEvent.click(within(notice).getByRole('button', { name: 'ui.notice.dismiss' }));
    expect(screen.queryByTestId('disc-unaudited-notice')).toBeNull();
    expect(localStorage.getItem(UNAUDITED_NOTICE_DISMISSED_KEY)).toBe('["p-1"]');
    unmount();

    // Another room of the same project, after a reload: still closed.
    const again = render(<ThreadNotices discussionId="d-2" unaudited={unaudited('p-1')} />);
    expect(screen.queryByTestId('disc-unaudited-notice')).toBeNull();
    again.unmount();
    // Another project still says it.
    render(<ThreadNotices discussionId="d-3" unaudited={unaudited('p-2')} />);
    expect(screen.getByTestId('disc-unaudited-notice')).toHaveTextContent('audit.unauditedWarning');
  });

  it('says what Vibe and Kiro cannot do, from the locale files', () => {
    const { rerender } = render(<ThreadNotices agent="Vibe" />);
    expect(notices()[0]).toHaveTextContent('disc.agentNotice.vibe');
    expect(notices()[0]).toHaveAttribute('data-tone', 'warning');
    rerender(<ThreadNotices agent="Kiro" />);
    expect(notices()[0]).toHaveTextContent('disc.agentNotice.kiro');
    expect(screen.getByRole('link', { name: 'disc.agentNotice.kiroIssue' }))
      .toHaveAttribute('href', 'https://github.com/kirodotdev/Kiro/issues/5006');
  });

  it('lists the checked agents of a room launched anyway, and is dismissed', () => {
    const onDismiss = vi.fn();
    const results: AgentReadiness[] = [{
      agent_type: 'Codex', status: 'ready', reason: 'ready', message_key: 'readiness.reason.ready',
      servers: [], secs: null, detail: null, cached: false, checked_at: '2026-01-01T00:00:00Z',
    }];
    render(<ThreadNotices readiness={{ results, onDismiss }} />);
    const notice = screen.getByTestId('agent-readiness-notice');
    expect(notice).toHaveTextContent('readiness.notice');
    expect(notice).toHaveTextContent('Codex');
    fireEvent.click(within(notice).getByRole('button', { name: 'ui.notice.dismiss' }));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('takes the reader to the pending question', async () => {
    questionsMock.mockResolvedValue({
      questions: [{
        id: 'q-1', discussion_id: 'd-1', source_message_id: 'm-1', fence_index: 0, key: 'k',
        question: 'Which one?', state: 'pending', options: [],
      }],
      pending_count: 1,
    });
    const onRevealMessage = vi.fn();
    render(<ThreadNotices discussionId="d-1" messageRevision="m-1" onRevealMessage={onRevealMessage} />);
    const banner = await screen.findByTestId('disc-question-banner');
    expect(banner).toHaveTextContent('disc.question.bannerPending.one');
    expect(banner).toHaveTextContent('Which one?');
    // Waiting on a decision is not a failure: attention, never danger.
    expect(banner).toHaveAttribute('data-tone', 'warning');
    await act(async () => { fireEvent.click(screen.getByTestId('disc-question-banner-go')); });
    expect(onRevealMessage).toHaveBeenCalledWith('m-1', '[data-testid="disc-question-q-1"]');
  });
});

describe('ThreadNotices — test mode', () => {
  const testMode = (over: Partial<Discussion> = {}, busy = false, onExit = vi.fn()) => ({ discussion: disc(over), busy, onExit });

  it('shows the branch, the restore target and the room in its text', () => {
    render(<ThreadNotices testMode={testMode()} />);
    const notice = screen.getByTestId('test-mode-notice');
    expect(notice).toHaveTextContent('testMode.bannerHeadline');
    expect(within(notice).getByText('kronn/switch-theme')).toBeInTheDocument();
    expect(within(notice).getByText('testMode.bannerRestore main')).toBeInTheDocument();
    expect(within(notice).getByText('Switch theme tokens')).toBeInTheDocument();
  });

  it('exits on its one button', () => {
    const onExit = vi.fn();
    render(<ThreadNotices testMode={testMode({}, false, onExit)} />);
    const exit = screen.getByRole('button', { name: 'testMode.exit' });
    expect(exit).toHaveAttribute('title', 'testMode.exitTooltip');
    fireEvent.click(exit);
    expect(onExit).toHaveBeenCalledTimes(1);
  });

  it('disables the exit and says so while it runs', () => {
    render(<ThreadNotices testMode={testMode({}, true)} />);
    expect(screen.getByRole('button', { name: 'testMode.exiting' })).toBeDisabled();
  });

  it('shows an em-dash when there is no branch to restore (detached HEAD)', () => {
    render(<ThreadNotices testMode={testMode({ test_mode_restore_branch: null })} />);
    expect(screen.getByText('testMode.bannerRestore —')).toBeInTheDocument();
  });

  it('gives way to an error of the room and waits behind the toggle', () => {
    render(<ThreadNotices testMode={testMode()} loadError={{ message: 'gone', onRetry: vi.fn() }} />);
    expect(notices()).toHaveLength(1);
    expect(notices()[0]).toHaveTextContent('disc.loadFailed gone');
    fireEvent.click(screen.getByRole('button', { name: 'noticeSlot.more.one 1' }));
    expect(screen.getByTestId('test-mode-notice')).toBeInTheDocument();
  });
});
