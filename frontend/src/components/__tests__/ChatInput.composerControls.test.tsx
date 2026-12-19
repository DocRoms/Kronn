/**
 * KT-1905 — the composer shows four commands, More and Send. Every control it
 * had before stays reachable, and a setting that changes the next send shows
 * as a chip while it is on.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { ChatInput, type ChatInputProps } from '../ChatInput';
import type { AgentDetection, Discussion, QuickPrompt } from '../../types/generated';
import { autoTriggersApi, config as configApi, discussions as discussionsApi } from '../../lib/api';
import { cssText, maxWidthBlock } from '../../test/cssBlocks';

vi.mock('../../lib/stt-engine', () => ({
  audioBufferToFloat32: vi.fn(),
  transcribeAudio: vi.fn().mockResolvedValue(''),
}));

const disc = {
  id: 'd-controls', title: 'Controls', project_id: null, agent: 'ClaudeCode', language: 'en',
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0,
  skill_ids: [], profile_ids: [], directive_ids: [], archived: false, pinned: false,
  workspace_mode: 'Direct', workspace_path: null, worktree_branch: null, tier: 'Default',
  pin_first_message: false, summary_cache: null, summary_up_to_msg_idx: null, shared_id: null,
  shared_with: [], workflow_run_id: null,
  created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
} as unknown as Discussion;

const qp = {
  id: 'qp-1', name: 'Review code', icon: 'R', prompt_template: 'Review', variables: [], description: null,
} as unknown as QuickPrompt;

const t = (key: string, ...args: unknown[]) => (args.length ? `${key}(${args.join('|')})` : key);

function props(extra: Partial<ChatInputProps> = {}): ChatInputProps {
  return {
    discussion: disc,
    agents: [{ agent_type: 'Codex', installed: true, runtime_available: false, enabled: true } as AgentDetection],
    sending: false, disabled: false, ttsEnabled: false, ttsState: 'idle', worktreeError: null,
    availableSkills: [], availableDirectives: [],
    onSend: vi.fn(), onStop: vi.fn(), onOrchestrate: vi.fn(), onTtsToggle: vi.fn(),
    onWorktreeErrorDismiss: vi.fn(), onWorktreeRetry: vi.fn(), isAgentRestricted: () => false,
    onUploadFiles: vi.fn(), contextFiles: [], uploadingFiles: false,
    chainableQPs: [qp], onQueueQP: vi.fn(),
    hasDiscussionNotes: true, showDiscussionNotes: true, onToggleDiscussionNotes: vi.fn(),
    hasOrchestrationMessages: true, showOrchestrationMessages: true, onToggleOrchestrationMessages: vi.fn(),
    toast: vi.fn() as never, t,
    ...extra,
  };
}

async function mount(extra: Partial<ChatInputProps> = {}) {
  await act(async () => { render(<ChatInput {...props(extra)} />); });
  // The note controls wait for the server setting.
  await waitFor(() => expect(moreItem('disc.note.sendAsNote')).not.toBeNull());
  closeMore();
}

const moreTrigger = () => screen.getByRole('button', { name: 'disc.composerMore' });

function moreItem(name: string): HTMLElement | null {
  if (moreTrigger().getAttribute('aria-expanded') !== 'true') fireEvent.click(moreTrigger());
  return [...screen.queryAllByRole('menuitem'), ...screen.queryAllByRole('menuitemcheckbox')]
    .find(item => item.textContent === name) ?? null;
}

function closeMore() {
  if (moreTrigger().getAttribute('aria-expanded') === 'true') fireEvent.click(moreTrigger());
}

beforeEach(() => {
  vi.spyOn(autoTriggersApi, 'listDisabled').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'participants').mockResolvedValue([]);
  vi.spyOn(discussionsApi, 'nativeAgentMode').mockResolvedValue({ disabled: false });
  vi.spyOn(configApi, 'getServerConfig').mockResolvedValue({ discussion_notes_enabled: true } as never);
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

describe('the composer commands', () => {
  it('shows Attach, Mention, Dictate, More and a labelled primary Send, in that order', async () => {
    await mount();
    const row = document.querySelector('.disc-composer-commands')!;
    expect(Array.from(row.querySelectorAll('button')).map(button => button.getAttribute('aria-label')))
      .toEqual(['disc.attachFile', 'disc.mentionAgent', 'disc.micDictate', 'disc.composerMore']);
    const send = screen.getByRole('button', { name: 'disc.send' });
    expect(send).toHaveClass('disc-send-btn');
    expect(send).toHaveAttribute('data-variant', 'primary');
    // Nothing to send: really disabled, so the disabled primary style applies in every theme.
    expect(send).toBeDisabled();
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'Hello' } });
    expect(screen.getByRole('button', { name: 'disc.send' })).toBeEnabled();
  });

  // The 13 controls the toolbar had before KT-1905, each still one click or one menu away.
  const FORMER_CONTROLS: Array<[string, () => HTMLElement | null]> = [
    ['attach', () => screen.queryByRole('button', { name: 'disc.attachFile' })],
    ['microphone', () => screen.queryByRole('button', { name: 'disc.micDictate' })],
    ['send', () => screen.queryByRole('button', { name: 'disc.send' })],
    ['voice mode', () => moreItem('disc.voiceModeOn')],
    ['read aloud', () => moreItem('disc.more.readAloud')],
    ['send as note', () => moreItem('disc.note.sendAsNote')],
    ['note visibility', () => moreItem('disc.note.show')],
    ['orchestration visibility', () => moreItem('disc.orchestration.show')],
    ['debate', () => moreItem('disc.more.debate')],
    ['chain a Quick Prompt', () => moreItem('disc.more.chainQP')],
    ['Markdown preview', () => moreItem('disc.more.markdownPreview')],
    // Edit is the preview turned off: the same checkbox item, unticked.
    ['Markdown edit', () => moreItem('disc.more.markdownPreview')],
    ['writing help', () => moreItem('disc.more.writingHelp')],
  ];

  it.each(FORMER_CONTROLS)('keeps %s reachable', async (_name, find) => {
    await mount();
    expect(find()).not.toBeNull();
  });

  it('groups More under Writing, Voice, Notes and Orchestration', async () => {
    await mount();
    fireEvent.click(moreTrigger());
    expect(screen.getAllByRole('group').map(group => group.textContent?.split('disc.')[1]))
      .toEqual(['more.writing', 'more.voice', 'more.notes', 'more.orchestration']);
    // View filters are checkbox items.
    expect(screen.getByRole('menuitemcheckbox', { name: 'disc.note.show' })).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('menuitemcheckbox', { name: 'disc.orchestration.show' })).toHaveAttribute('aria-checked', 'true');
  });

  it('respects each item\'s condition', async () => {
    await mount({
      hasDiscussionNotes: false, hasOrchestrationMessages: false, chainableQPs: [], showDebate: false,
      showVoiceControls: false,
    });
    for (const name of ['disc.note.show', 'disc.orchestration.show', 'disc.more.chainQP', 'disc.more.debate',
      'disc.voiceModeOn', 'disc.more.readAloud']) {
      expect(moreItem(name), name).toBeNull();
    }
    expect(moreItem('disc.note.sendAsNote')).not.toBeNull();
  });

  it('opens the debate popover and the Quick Prompt picker from More', async () => {
    await mount();
    fireEvent.click(moreItem('disc.more.debate')!);
    expect(document.querySelector('.disc-debate-popover')).not.toBeNull();
    fireEvent.click(moreItem('disc.more.chainQP')!);
    expect(document.querySelector('.disc-debate-popover')).toBeNull();
    expect(screen.getByRole('menu', { name: 'disc.chainQP' })).toHaveTextContent('Review code');
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('menu', { name: 'disc.chainQP' })).toBeNull();
  });
});

describe('a setting that is on', () => {
  it('shows as a chip whose cross turns it off', async () => {
    await mount();
    expect(document.querySelector('.disc-composer-chips')).toBeNull();
    fireEvent.click(moreItem('disc.note.sendAsNote')!);
    expect(screen.getByTestId('composer-chip-note')).toHaveTextContent('disc.chip.note');
    expect(moreItem('disc.note.sendAsNote')).toHaveAttribute('aria-checked', 'true');
    closeMore();
    fireEvent.click(screen.getByRole('button', { name: 'disc.chip.turnOff(disc.chip.note)' }));
    expect(screen.queryByTestId('composer-chip-note')).toBeNull();
    expect(moreItem('disc.note.sendAsNote')).toHaveAttribute('aria-checked', 'false');
  });

  it('read aloud and voice mode come from their state, a view filter never makes a chip', async () => {
    const onTtsToggle = vi.fn();
    await mount({ ttsEnabled: true, onTtsToggle, showDiscussionNotes: false });
    expect(screen.getByTestId('composer-chip-read-aloud')).toBeInTheDocument();
    expect(screen.queryByTestId('composer-chip-show-notes')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'disc.chip.turnOff(disc.chip.readAloud)' }));
    expect(onTtsToggle).toHaveBeenCalledTimes(1);
  });

  it('Markdown preview swaps the field for the preview, and its chip brings the field back', async () => {
    await mount();
    const field = document.querySelector('.disc-composer-textarea') as HTMLTextAreaElement;
    fireEvent.change(field, { target: { value: '**bold**' } });
    fireEvent.click(moreItem('disc.more.markdownPreview')!);
    expect(field.closest('[hidden]')).not.toBeNull();
    expect(screen.getByRole('region', { name: 'markdown.preview' }).querySelector('strong')).toHaveTextContent('bold');
    fireEvent.click(screen.getByRole('button', { name: 'disc.chip.turnOff(disc.chip.preview)' }));
    expect(field.closest('[hidden]')).toBeNull();
  });
});

describe('Mention', () => {
  it('inserts @ at the caret and opens the mention palette', async () => {
    await mount();
    const field = document.querySelector('.disc-composer-textarea') as HTMLTextAreaElement;
    fireEvent.change(field, { target: { value: 'Ask' } });
    field.setSelectionRange(3, 3);
    fireEvent.click(screen.getByRole('button', { name: 'disc.mentionAgent' }));
    expect(field.value).toBe('Ask @');
    expect(field.selectionStart).toBe(5);
    expect(document.querySelector('.kr-agent-switch-palette-row')).not.toBeNull();
  });
});

// KT-2451 — a native agent is never run confined: not enabled it says where to
// enable it, enabled below Accès complet it is refused.
describe('the debate warning', () => {
  it('words each held-back agent by why it is held back', async () => {
    const agent = (agent_type: string) => ({ agent_type, installed: true, runtime_available: false, enabled: true }) as AgentDetection;
    await mount({
      agents: ['ClaudeCode', 'Codex', 'OpenCode', 'GeminiCli'].map(agent),
      isAgentRestricted: type => type !== 'ClaudeCode',
      requiresEnable: type => type === 'OpenCode',
    });
    fireEvent.click(moreItem('disc.more.debate')!);
    const warning = document.querySelector('.disc-debate-popover .disc-restricted-warn-text')?.textContent ?? '';
    expect(warning).toContain('serverReason.fullAccessRequired(OpenCode|');
    expect(warning).toContain('access.restricted.nativeRefused(Gemini CLI)');
    expect(warning).toContain('access.restricted.debate');
    expect(warning).not.toContain('Gemini CLI|');
  });

  it('says Codex under Docker runs unconfined below Accès complet, and nothing at Accès complet', async () => {
    const agent = (agent_type: string) => ({ agent_type, installed: true, runtime_available: false, enabled: true }) as AgentDetection;
    await mount({
      agents: ['ClaudeCode', 'Codex'].map(agent),
      isAgentRestricted: () => false,
      codexUnconfinedInContainer: true,
    });
    fireEvent.click(moreItem('disc.more.debate')!);
    const warning = document.querySelector('.disc-debate-popover .disc-restricted-warn-text')?.textContent ?? '';
    expect(warning).toContain('access.restricted.codexContainer');
    expect(warning).not.toContain('access.restricted.debate');
    cleanup();

    await mount({ agents: ['ClaudeCode', 'Codex'].map(agent), isAgentRestricted: () => false });
    fireEvent.click(moreItem('disc.more.debate')!);
    expect(document.querySelector('.disc-debate-popover .disc-restricted-warn-text')).toBeNull();
  });
});

describe('the composer at 400 px', () => {
  const css = cssText(join(__dirname, '..', '..', 'pages', 'DiscussionsPage.css'));
  // Every 639 px block of the page stylesheet, joined.
  const narrow = css.split('@media (max-width: 639px)').slice(1)
    .map(rest => maxWidthBlock(`@media (max-width: 639px)${rest}`, 639)).join('\n');

  it('keeps the commands and Send on one row and sends the chips to the next', () => {
    expect(css).toMatch(/\.disc-composer-commands\s*\{[^}]*flex-shrink:\s*0/);
    expect(css).toMatch(/\.disc-composer-actions\s*\{[^}]*flex-shrink:\s*0/);
    expect(narrow).toMatch(/\.disc-composer-hint\s*\{\s*display:\s*none/);
    expect(narrow).toMatch(/\.disc-composer-chips\s*\{[^}]*flex-basis:\s*100%/);
  });

  it('gives every command a touch-size target on a coarse pointer', () => {
    const iconButtonCss = readFileSync(join(__dirname, '..', 'ui', 'IconButton.css'), 'utf8');
    expect(iconButtonCss).toMatch(/@media \(pointer: coarse\)[\s\S]*min-width:\s*var\(--kr-control-h-touch\)/);
  });
});
