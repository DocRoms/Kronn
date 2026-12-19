/**
 * 0.8.10 — per-message concrete model display.
 *
 * A discussion can switch models mid-thread (per-step/QP override, or a changed
 * OllamaCard default), so each agent message shows the CONCRETE model it ran on
 * ("Ollama · qwen3:32b"), falling back to the tier when the model wasn't
 * recorded (legacy rows / provider-default runs with no explicit flag).
 */
import { describe, it, expect, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';

vi.mock('../../lib/api', async () => {
  const real = await vi.importActual<object>('../../lib/api');
  return { ...real, config: { getUiLanguage: vi.fn().mockResolvedValue('fr') } };
});

import { MessageBubble } from '../MessageBubble';
import type { DiscussionMessage } from '../../types/generated';

function makeAgentMessage(over: Partial<DiscussionMessage>): DiscussionMessage {
  return {
    id: 'msg-test',
    role: 'Agent',
    channel: 'main',
    content: 'Some answer.',
    agent_type: 'Ollama',
    timestamp: new Date().toISOString(),
    tokens_used: 0,
    auth_mode: null,
    model_tier: null,
    model: null,
    author_pseudo: null,
    author_avatar_email: null,
    lint_report: null,
    ...over,
  };
}

const baseProps = {
  idx: 0, isLastUser: false, isLastAgent: false, isEditing: false, isCopied: false,
  isTtsActive: false, ttsState: 'idle' as const, isExpandedSummary: false, prevUserTs: null,
  defaultAgent: 'Ollama' as const, summaryCache: null, language: 'fr', sending: false,
  editingText: '', hasFullAccess: false, onCopy: () => {}, onTts: () => {}, onEditStart: () => {},
  onEditCancel: () => {}, onEditSubmit: () => {}, onEditTextChange: () => {}, onRetry: () => {},
  onExpandSummary: () => {}, discussionId: 'disc-test', projectId: null, onNavigate: () => {},
  t: (key: string) => key,
};

function renderBubble(over: Partial<DiscussionMessage>, t = baseProps.t) {
  return render(
    <I18nProvider>
      <MessageBubble {...baseProps} t={t} msg={makeAgentMessage(over)} />
    </I18nProvider>
  );
}

describe('MessageBubble — per-message model', () => {
  it('shows the concrete model when present', () => {
    renderBubble({ model: 'qwen3:32b', model_tier: null });
    expect(screen.getByText(/qwen3:32b/)).toBeTruthy();
  });

  it('prefers the concrete model over the tier', () => {
    renderBubble({ model: 'qwen3:8b', model_tier: 'reasoning' });
    // The header shows the model, not the raw tier word, as its primary label.
    expect(screen.getByText(/qwen3:8b/)).toBeTruthy();
  });

  it('falls back to the tier when no concrete model is recorded', () => {
    renderBubble({ model: null, model_tier: 'economy' });
    // No model → the tier is surfaced (economy label / badge).
    expect(screen.queryByText(/qwen3/)).toBeNull();
    expect(screen.getAllByText(/economy|disc\.tier\.economy/).length).toBeGreaterThan(0);
  });

  it('shows neither when both are absent (legacy row)', () => {
    renderBubble({ model: null, model_tier: null });
    expect(screen.queryByText(/qwen3/)).toBeNull();
  });

  it('shows the attempted agent and model on a structured System failure', () => {
    renderBubble({
      role: 'System',
      content: 'Erreur: Ollama is unavailable',
      agent_type: 'Ollama',
      model: 'qwen3:32b',
    });

    const provenance = screen.getByTestId('disc-msg-attempted-model');
    expect(provenance.textContent).toContain('Ollama');
    expect(provenance.textContent).toContain('qwen3:32b');
    expect(provenance.getAttribute('title')).toBe('disc.attemptedModel');
  });

  it('names the attempted agent as the interface does, not by its wire name', () => {
    renderBubble({ role: 'System', content: 'Erreur: refused', agent_type: 'ClaudeCode', model: null });

    const provenance = screen.getByTestId('disc-msg-attempted-model');
    expect(provenance.textContent).toBe('· Claude Code');
  });

  it('keeps legacy System failures quiet when no provenance was recorded', () => {
    renderBubble({
      role: 'System',
      content: 'Erreur: legacy failure',
      agent_type: null,
      model: null,
    });

    expect(screen.queryByTestId('disc-msg-attempted-model')).toBeNull();
  });
});

describe('MessageBubble — session continuity (KT-1202)', () => {
  const tWithArgs = (key: string, ...args: (string | number)[]) => [key, ...args].join('|');

  it('marks a resumed turn next to the model', () => {
    renderBubble({ model: 'sonnet', session_continuity: { status: 'resumed' } }, tWithArgs);
    const marker = screen.getByTestId('disc-msg-session-continuity');
    expect(marker.getAttribute('data-status')).toBe('resumed');
    expect(marker.textContent).toContain('disc.session.resumed');
    expect(marker.getAttribute('title')).toBe('disc.session.resumedHint');
  });

  it('explains why a turn started a new session', () => {
    renderBubble(
      { session_continuity: { status: 'new', reason: 'scope_changed' } },
      tWithArgs,
    );
    const marker = screen.getByTestId('disc-msg-session-continuity');
    expect(marker.textContent).toContain('disc.session.new');
    expect(marker.getAttribute('title')).toBe(
      'disc.session.newHint|disc.session.reason.scope_changed',
    );
  });

  it('explains a refused resume that fell back to the full history', () => {
    renderBubble(
      { session_continuity: { status: 'fallback_full_history', reason: 'session_expired' } },
      tWithArgs,
    );
    const marker = screen.getByTestId('disc-msg-session-continuity');
    expect(marker.textContent).toContain('disc.session.fallback_full_history');
    expect(marker.getAttribute('title')).toBe(
      'disc.session.fallbackHint|disc.session.reason.session_expired',
    );
  });

  it('stays silent when nothing was recorded', () => {
    renderBubble({ model: 'qwen3:32b' });
    expect(screen.queryByTestId('disc-msg-session-continuity')).toBeNull();
  });
});

// KT-2440 — the same "OK" can follow a write or a text-only turn.
describe('Ollama execution evidence', () => {
  const reply = { content: 'OK', reply_to_message_id: 'prompt', duration_ms: 21430 };

  it('distinguishes a completed answer with no recorded call without making it an error', () => {
    renderBubble(reply);
    expect(screen.getByText('disc.noRecordedToolCall')).toBeVisible();
    expect(screen.getByText('OK')).toBeVisible();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('keeps the recorded calls instead of a zero when the same answer followed a tool', () => {
    const tool = makeAgentMessage({
      id: 'tool', role: 'System', content: '[kronn-internal: write_file(path=note.txt) → ok]',
      reply_to_message_id: 'msg-test',
    });
    render(<I18nProvider>
      <MessageBubble {...baseProps} msg={makeAgentMessage(reply)} toolMessages={[tool]} />
    </I18nProvider>);
    expect(screen.queryByText('disc.noRecordedToolCall')).toBeNull();
  });

  it.each<Partial<DiscussionMessage>>([
    { agent_type: 'Codex' }, { role: 'User' }, { role: 'System' }, { kind: 'failure' },
    { recovered_partial: true }, { reply_to_message_id: null }, { duration_ms: null },
    { channel: 'note' }, { source_msg_id: 'external' },
  ])('does not infer an empty tool history for %o', overrides => {
    renderBubble({ ...reply, ...overrides });
    expect(screen.queryByText('disc.noRecordedToolCall')).toBeNull();
  });
});
