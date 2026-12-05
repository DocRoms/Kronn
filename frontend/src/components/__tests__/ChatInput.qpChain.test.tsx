/**
 * QP Chain Phase 1 UI coverage — the picker/badge that lets the user queue
 * a Quick Prompt while the agent is still streaming. The auto-fire on
 * `sending: true → false` lives in DiscussionsPage and is not exercised
 * here; this file guards the ChatInput surface area only.
 */
import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { ChatInput } from '../ChatInput';
import type { Discussion, QuickPrompt } from '../../types/generated';

vi.mock('../../lib/stt-engine', () => ({
  audioBufferToFloat32: vi.fn(),
  transcribeAudio: vi.fn().mockResolvedValue(''),
}));

const baseDiscussion: Discussion = {
  id: 'd-qp',
  title: 'QP chain',
  project_id: null,
  agent: 'ClaudeCode',
  language: 'fr',
  participants: ['ClaudeCode'],
  messages: [],
  message_count: 0, non_system_message_count: 0,
  skill_ids: [],
  profile_ids: [],
  directive_ids: [],
  archived: false,
  pinned: false,
  workspace_mode: 'Direct',
  workspace_path: null,
  worktree_branch: null,
  tier: 'Default',
  pin_first_message: false,
  summary_cache: null,
  summary_up_to_msg_idx: null,
  shared_id: null,
  shared_with: [],
  workflow_run_id: null,
  created_at: '2026-04-17T09:00:00Z',
  updated_at: '2026-04-17T09:00:00Z',
} as unknown as Discussion;

function makeQP(overrides: Partial<QuickPrompt> = {}): QuickPrompt {
  return {
    id: 'qp-review',
    name: 'Review code',
    icon: '🔍',
    description: 'Agent review pass',
    prompt_template: 'Review the code you just wrote.',
    variables: [],
    category: null,
    ...overrides,
  } as unknown as QuickPrompt;
}

function baseProps(extra: Partial<Parameters<typeof ChatInput>[0]> = {}) {
  const t = (key: string, ...args: unknown[]) =>
    args.length ? `${key}(${args.join('|')})` : key;
  return {
    discussion: baseDiscussion,
    agents: [],
    sending: true,
    disabled: false,
    ttsEnabled: false,
    ttsState: 'idle' as const,
    worktreeError: null,
    availableSkills: [],
    availableDirectives: [],
    onSend: vi.fn(),
    onStop: vi.fn(),
    onOrchestrate: vi.fn(),
    onTtsToggle: vi.fn(),
    onWorktreeErrorDismiss: vi.fn(),
    onWorktreeRetry: vi.fn(),
    isAgentRestricted: () => false,
    contextFiles: [],
    uploadingFiles: false,
    toast: vi.fn() as never,
    t,
    ...extra,
  };
}


/** Opens the composer's More menu (if closed) and returns its item named `name`, or null. */
function moreItem(name: string): HTMLElement | null {
  const trigger = screen.getByRole('button', { name: 'disc.composerMore' });
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
  return screen.queryAllByRole('menuitem').concat(screen.queryAllByRole('menuitemcheckbox'))
    .find(item => item.textContent === name) ?? null;
}

describe('ChatInput — QP chain picker', () => {
  it('shows the chain-QP button while sending when chainable QPs are provided', () => {
    const onQueue = vi.fn();
    render(<ChatInput {...baseProps({ chainableQPs: [makeQP()], onQueueQP: onQueue })} />);
    // KT-1905 — the chain picker is opened from More.
    expect(moreItem('disc.more.chainQP')).toBeInTheDocument();
  });

  it('hides the chain button when there are no chainable QPs', () => {
    render(<ChatInput {...baseProps({ chainableQPs: [], onQueueQP: vi.fn() })} />);
    expect(moreItem('disc.more.chainQP')).toBeNull();
  });

  it('while idle (sending=false) the picker LAUNCHES the QP now instead of queueing it', () => {
    // The picker lives in both composer states: streaming → queue for after
    // the turn (onQueueQP), idle → fire immediately by sending the QP's
    // prompt into the discussion (onSend). Same button, different handler.
    const onQueue = vi.fn();
    const onSend = vi.fn();
    const qp = makeQP();
    render(<ChatInput {...baseProps({ sending: false, chainableQPs: [qp], onQueueQP: onQueue, onSend })} />);

    fireEvent.click(moreItem('disc.more.chainQP')!);
    fireEvent.click(screen.getByText('Review code'));

    expect(onSend).toHaveBeenCalledWith(qp.prompt_template);
    expect(onQueue).not.toHaveBeenCalled();
  });

  it('clicking a QP in the picker calls onQueueQP with the full QP', () => {
    const onQueue = vi.fn();
    const qp = makeQP();
    render(<ChatInput {...baseProps({ chainableQPs: [qp], onQueueQP: onQueue })} />);

    fireEvent.click(moreItem('disc.more.chainQP')!);
    // The popover item shows the QP name.
    fireEvent.click(screen.getByText('Review code'));

    expect(onQueue).toHaveBeenCalledTimes(1);
    expect(onQueue).toHaveBeenCalledWith(qp);
  });

  it('renders the queued badge instead of the picker when a QP is queued', () => {
    const onCancel = vi.fn();
    render(<ChatInput {...baseProps({
      chainableQPs: [makeQP()],
      onQueueQP: vi.fn(),
      queuedQP: makeQP(),
      onCancelQueuedQP: onCancel,
    })} />);
    // Badge shows QP name and icon; picker button is hidden (only one slot).
    expect(screen.getByTitle('disc.cancelQueuedQP')).toBeInTheDocument();
    expect(moreItem('disc.more.chainQP')).toBeNull();
  });

  it('clicking the queued badge calls onCancelQueuedQP', () => {
    const onCancel = vi.fn();
    render(<ChatInput {...baseProps({
      chainableQPs: [makeQP()],
      onQueueQP: vi.fn(),
      queuedQP: makeQP(),
      onCancelQueuedQP: onCancel,
    })} />);
    fireEvent.click(screen.getByTitle('disc.cancelQueuedQP'));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
});

describe('ChatInput — optional controls', () => {
  it('hides voice, read-aloud and debate controls where the page cannot serve them', () => {
    const { unmount } = render(<ChatInput {...baseProps({ sending: false })} />);
    for (const name of ['disc.voiceModeOn', 'disc.more.readAloud', 'disc.more.debate']) {
      expect(moreItem(name)).not.toBeNull();
    }
    unmount();
    render(<ChatInput {...baseProps({ sending: false, showVoiceControls: false, showDebate: false })} />);
    for (const name of ['disc.voiceModeOn', 'disc.more.readAloud', 'disc.more.debate']) {
      expect(moreItem(name)).toBeNull();
    }
    expect(screen.getByRole('button', { name: 'disc.micDictate' })).toBeInTheDocument();
  });
});
