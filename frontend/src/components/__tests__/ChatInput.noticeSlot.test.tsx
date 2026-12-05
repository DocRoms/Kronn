/**
 * KT-1904 — the composer's transient strips share one slot: the most urgent
 * shows, a toggle under it unfolds the others. What is being written (the quoted reply, the
 * context files) is never counted away.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { ChatInput } from '../ChatInput';
import type { ContextFile, Discussion, DiscussionMessage } from '../../types/generated';
import { autoTriggersApi, config as configApi, discussions as discussionsApi } from '../../lib/api';

vi.mock('../../lib/stt-engine', () => ({
  audioBufferToFloat32: vi.fn(),
  transcribeAudio: vi.fn().mockResolvedValue(''),
}));

const disc = {
  id: 'd-slot', title: 'Slot', project_id: null, agent: 'ClaudeCode', language: 'en',
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0,
  skill_ids: [], profile_ids: [], directive_ids: [], archived: false, pinned: false,
  workspace_mode: 'Direct', workspace_path: null, worktree_branch: null, tier: 'Default',
  pin_first_message: false, summary_cache: null, summary_up_to_msg_idx: null, shared_id: null,
  shared_with: [], workflow_run_id: null,
  created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
} as unknown as Discussion;

const reply = {
  id: 'msg-quoted-1', role: 'Agent', channel: 'main', content: 'The quoted answer', agent_type: 'ClaudeCode',
  timestamp: '2026-12-01T00:00:00Z', tokens_used: 0, auth_mode: null,
} as unknown as DiscussionMessage;

const file = {
  id: 'cf-1', discussion_id: 'd-slot', filename: 'notes.md', mime_type: 'text/markdown', original_size: 2048, disk_path: null,
} as unknown as ContextFile;

const t = (key: string, ...args: unknown[]) => (args.length ? `${key}(${args.join('|')})` : key);

class FakeRecorder {
  ondataavailable: ((event: { data: Blob }) => void) | null = null;
  onstop: (() => void) | null = null;
  start = vi.fn();
  stop = vi.fn(() => { this.onstop?.(); });
}

async function mount(onWorktreeRetry = vi.fn()) {
  await act(async () => {
    render(
      <ChatInput
        discussion={disc} agents={[]} sending={false} disabled={false}
        ttsEnabled={false} ttsState="idle" worktreeError="Could not create the worktree"
        availableSkills={[]} availableDirectives={[]}
        replyTarget={reply} onCancelReply={vi.fn()}
        contextFiles={[file]} onDeleteContextFile={vi.fn()}
        onSend={vi.fn()} onStop={vi.fn()} onOrchestrate={vi.fn()}
        onTtsToggle={vi.fn()} onWorktreeErrorDismiss={vi.fn()}
        onWorktreeRetry={onWorktreeRetry} isAgentRestricted={() => false}
        toast={vi.fn() as never} t={t}
      />,
    );
  });
  return { onWorktreeRetry };
}

beforeEach(() => {
  vi.spyOn(autoTriggersApi, 'listDisabled').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'participants').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'nativeAgentMode').mockResolvedValue({ disabled: false });
  vi.spyOn(configApi, 'getServerConfig').mockResolvedValue({ discussion_notes_enabled: true } as never);
  vi.stubGlobal('MediaRecorder', FakeRecorder);
  Object.defineProperty(navigator, 'mediaDevices', {
    configurable: true,
    value: { getUserMedia: vi.fn().mockResolvedValue({ getTracks: () => [] }) },
  });
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe('the composer notice slot', () => {
  it('shows the workspace error over the recording, counts the recording, and keeps the reply and the files', async () => {
    const { onWorktreeRetry } = await mount();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'disc.micDictate' })); });

    const slot = screen.getByTestId('composer-notices');
    expect(slot.querySelectorAll('.ui-notice')).toHaveLength(1);
    expect(slot.querySelector('.ui-notice')).toHaveTextContent('Could not create the worktree');
    expect(slot.querySelector('.ui-notice')).toHaveAttribute('data-tone', 'danger');
    expect(within(slot).queryByText('disc.recording')).toBeNull();

    // The strips that hold the message being written stay out of the count.
    expect(document.querySelector('.disc-reply-composer-preview')).toHaveTextContent('msg-quo');
    expect(document.querySelector('.disc-context-files')).toHaveTextContent('notes.md');

    const more = within(slot).getByRole('button', { name: /noticeSlot\.more/ });
    expect(more).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(more);
    expect(more).toHaveAttribute('aria-expanded', 'true');
    const notices = slot.querySelectorAll('.ui-notice');
    expect(notices).toHaveLength(2);
    expect(notices[1]).toHaveTextContent('disc.recording');
    expect(within(notices[1] as HTMLElement).getByRole('button', { name: 'disc.cancelVoice' })).toBeInTheDocument();
    expect(within(notices[1] as HTMLElement).getByRole('button', { name: 'disc.stopRecording' })).toBeInTheDocument();

    fireEvent.click(within(notices[0] as HTMLElement).getByRole('button', { name: 'disc.loadRetry' }));
    expect(onWorktreeRetry).toHaveBeenCalledTimes(1);
  });

  it('cancels the recording from its own notice', async () => {
    await mount();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'disc.micDictate' })); });
    const slot = screen.getByTestId('composer-notices');
    fireEvent.click(within(slot).getByRole('button', { name: /noticeSlot\.more/ }));
    await act(async () => { fireEvent.click(within(slot).getByRole('button', { name: 'disc.cancelVoice' })); });
    expect(within(screen.getByTestId('composer-notices')).queryByText('disc.recording')).toBeNull();
    expect(screen.getByRole('button', { name: 'disc.micDictate' })).toBeInTheDocument();
  });
});
