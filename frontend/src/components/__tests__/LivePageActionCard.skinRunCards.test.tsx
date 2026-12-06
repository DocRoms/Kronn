/**
 * A skinned action card keeps the run card and the outcome readable.
 *
 * `RunStatusCard` and `RunOutcomePanel` only have translucent backgrounds and
 * print Kronn's text colours: inside a card dressed with a dark Page surface,
 * in the light theme, the run state was dark text on a dark background. This
 * test mounts the real components with the real stylesheets and reads the
 * cascade happy-dom resolves for each theme, with the Page surface that breaks
 * the opposite theme.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { parseSkinColor, skinContrast } from '../../lib/live-page-action-skin';

const api = vi.hoisted(() => ({ outcome: vi.fn(), discussionOutcome: vi.fn() }));

vi.mock('../../lib/api', () => ({ runsApi: api }));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t: (key: string) => key }),
}));
vi.mock('../MessageBubble', () => ({
  MarkdownContent: ({ content }: { content: string }) => <div>{content}</div>,
}));

import { RunStatusCard } from '../RunStatusCard';
import { RunOutcomePanel } from '../RunOutcomePanel';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const SHEETS = [
  'styles/tokens.css',
  'components/DiscussionActionCard.css',
  'components/RunStatusCard.css',
  'components/RunOutcomePanel.css',
  'components/LivePageActionSkin.css',
];

beforeAll(() => {
  const style = document.createElement('style');
  style.textContent = SHEETS.map(path => readFileSync(join(SRC, path), 'utf8')).join('\n');
  document.head.appendChild(style);
});

afterEach(() => {
  cleanup();
  document.documentElement.removeAttribute('data-theme');
});

// A dark Page surface breaks the light theme, a light one breaks the dark theme.
const CASES = [
  { theme: 'light', surface: '#1a1330', text: '#f3ecff' },
  { theme: 'dark', surface: '#fff8e7', text: '#2a1d05' },
] as const;

async function renderCard(skin: Record<string, string> | null) {
  api.outcome.mockResolvedValue({
    discussion_count: 1,
    discussions: [{
      id: 'disc-1', title: 'result', agent: 'ClaudeCode', agent_status: 'answered',
      answer_excerpt: null, answer_truncated: false, answered_at: null,
      diagnostic: null, updated_at: '2026-11-30T10:00:00Z',
    }],
  });
  const { container } = render(
    <div
      className="live-page-action-skin"
      data-skinned={skin ? 'true' : undefined}
      style={skin ?? undefined}
    >
      <article className="discussion-action-card">
        <RunStatusCard model={{ id: 'run-1', kind: 'workflow', status: 'success' }} />
        <RunOutcomePanel runId="run-1" runActive={false} onOpenDiscussion={() => undefined} />
      </article>
    </div>,
  );
  await screen.findByTestId('run-outcome');
  return container;
}

const tokenOf = (name: string) =>
  getComputedStyle(document.documentElement).getPropertyValue(name).trim();

describe('skinned action card — run card and outcome', () => {
  for (const { theme, surface, text } of CASES) {
    it(`sit on Kronn's opaque surface in the ${theme} theme`, async () => {
      document.documentElement.setAttribute('data-theme', theme);
      const container = await renderCard({ '--kac-surface': surface, '--kac-text': text });
      const kronnSurface = parseSkinColor(tokenOf('--kr-bg-surface'));
      const kronnText = parseSkinColor(tokenOf('--kr-text-primary'));
      expect(kronnSurface).not.toBeNull();
      expect(kronnText).not.toBeNull();
      for (const selector of ['.run-status-card', '.run-outcome']) {
        const el = container.querySelector(selector) as HTMLElement;
        const style = getComputedStyle(el);
        const background = parseSkinColor(style.backgroundColor);
        const color = parseSkinColor(style.color);
        expect(background, `${selector} background`).toEqual(kronnSurface);
        expect(color, `${selector} colour`).toEqual(kronnText);
        expect(skinContrast(color!, background!)).toBeGreaterThanOrEqual(4.5);
      }
    });
  }

  it('leaves both untouched on a card without a skin', async () => {
    document.documentElement.setAttribute('data-theme', 'light');
    const container = await renderCard(null);
    const outcome = container.querySelector('.run-outcome') as HTMLElement;
    expect(parseSkinColor(getComputedStyle(outcome).backgroundColor)).not.toEqual(
      parseSkinColor(tokenOf('--kr-bg-surface')),
    );
    expect(getComputedStyle(outcome).paddingTop).not.toBe('10px');
  });
});
