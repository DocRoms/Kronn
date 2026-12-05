/**
 * KT-1906 — the composer's Stop is the discussion's only one: it takes Send's
 * place while an agent works, stops the one reply in progress, or offers a
 * menu when several agents work.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ChatInput, type ComposerActiveAgent } from '../ChatInput';
import type { Discussion } from '../../types/generated';
import { autoTriggersApi, config as configApi, discussions as discussionsApi } from '../../lib/api';

vi.mock('../../lib/stt-engine', () => ({
  audioBufferToFloat32: vi.fn(),
  transcribeAudio: vi.fn().mockResolvedValue(''),
}));

const disc = {
  id: 'd-stop', title: 'Stop', project_id: null, agent: 'ClaudeCode', language: 'en',
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0,
  skill_ids: [], profile_ids: [], directive_ids: [], archived: false, pinned: false,
  workspace_mode: 'Direct', workspace_path: null, worktree_branch: null, tier: 'Default',
  pin_first_message: false, summary_cache: null, summary_up_to_msg_idx: null, shared_id: null,
  shared_with: [], workflow_run_id: null,
  created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
} as unknown as Discussion;

const t = (key: string, ...args: unknown[]) => (args.length ? `${key}(${args.join('|')})` : key);

async function mount({
  sending = false,
  activeAgents = [] as ComposerActiveAgent[],
  stopping = new Set<string>(),
} = {}) {
  const onStop = vi.fn();
  const onStopAgent = vi.fn();
  await act(async () => {
    render(
      <ChatInput
        discussion={disc} agents={[]} sending={sending} disabled={false}
        ttsEnabled={false} ttsState="idle" worktreeError={null}
        availableSkills={[]} availableDirectives={[]}
        onSend={vi.fn()} onStop={onStop} onOrchestrate={vi.fn()}
        activeAgents={activeAgents} onStopAgent={onStopAgent} stoppingAgentIds={stopping}
        onTtsToggle={vi.fn()} onWorktreeErrorDismiss={vi.fn()}
        onWorktreeRetry={vi.fn()} isAgentRestricted={() => false}
        toast={vi.fn() as never} t={t}
      />,
    );
  });
  return { onStop, onStopAgent };
}

beforeEach(() => {
  vi.spyOn(autoTriggersApi, 'listDisabled').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'participants').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'nativeAgentMode').mockResolvedValue({ disabled: false });
  vi.spyOn(configApi, 'getServerConfig').mockResolvedValue({ discussion_notes_enabled: true } as never);
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

describe('the composer Stop', () => {
  it('is absent while no agent works, and Send is there', async () => {
    await mount();
    expect(screen.queryByRole('button', { name: 'disc.stopReply' })).toBeNull();
    expect(document.querySelector('.disc-send-btn')).not.toBeNull();
  });

  it('takes Send\'s place while an agent works, as a labelled neutral button', async () => {
    await mount({ activeAgents: [{ id: 'job-1', label: 'Codex' }] });
    const stop = screen.getByRole('button', { name: 'disc.stopReply' });
    expect(stop).toHaveAttribute('data-variant', 'neutral');
    expect(document.querySelector('.disc-send-btn:not(.disc-queue-btn)')).toBeNull();
  });

  it('with one active dispatch, stops that dispatch', async () => {
    const { onStop, onStopAgent } = await mount({ activeAgents: [{ id: 'job-1', label: 'Codex' }] });
    fireEvent.click(screen.getByRole('button', { name: 'disc.stopReply' }));
    expect(onStopAgent).toHaveBeenCalledExactlyOnceWith('job-1');
    expect(onStop).not.toHaveBeenCalled();
  });

  it('with only the discussion-level run, stops the discussion', async () => {
    const { onStop, onStopAgent } = await mount({ sending: true });
    fireEvent.click(screen.getByRole('button', { name: 'disc.stopReply' }));
    expect(onStop).toHaveBeenCalledTimes(1);
    expect(onStopAgent).not.toHaveBeenCalled();
  });

  it('is disabled while its dispatch stops', async () => {
    await mount({ activeAgents: [{ id: 'job-1', label: 'Codex' }], stopping: new Set(['job-1']) });
    expect(screen.getByRole('button', { name: 'disc.stoppingReply' })).toBeDisabled();
  });

  it('with two dispatches, opens a menu whose items stop the right one, and Stop all', async () => {
    const { onStop, onStopAgent } = await mount({
      activeAgents: [{ id: 'job-lite', label: 'LiteLLM' }, { id: 'job-ollama', label: 'Ollama' }],
      stopping: new Set(['job-lite']),
    });
    const trigger = screen.getByRole('button', { name: 'disc.stopReply' });
    expect(trigger).toHaveAttribute('aria-haspopup', 'menu');
    fireEvent.click(trigger);
    const items = screen.getAllByRole('menuitem').map(item => item.textContent);
    expect(items).toEqual(['disc.stopAgentNamed(LiteLLM)', 'disc.stopAgentNamed(Ollama)', 'disc.stopAllAgents']);
    // A dispatch already stopping cannot be stopped twice.
    expect(screen.getByRole('menuitem', { name: 'disc.stopAgentNamed(LiteLLM)' })).toBeDisabled();
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.stopAgentNamed(Ollama)' }));
    expect(onStopAgent).toHaveBeenCalledExactlyOnceWith('job-ollama');

    fireEvent.click(screen.getByRole('button', { name: 'disc.stopReply' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.stopAllAgents' }));
    expect(onStop).toHaveBeenCalledTimes(1);
  });

  it('puts Add to queue before Stop when the draft has text', async () => {
    await mount({ sending: true });
    fireEvent.change(document.querySelector('.disc-composer-textarea')!, { target: { value: 'next' } });
    const queue = screen.getByRole('button', { name: 'disc.queueSend' });
    const stop = screen.getByRole('button', { name: 'disc.stopReply' });
    expect(queue.compareDocumentPosition(stop) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});
