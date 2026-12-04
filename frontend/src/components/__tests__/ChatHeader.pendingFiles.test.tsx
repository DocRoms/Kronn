// Badge that nudges the user to commit uncommitted files when the agent
// finished a run in Isolated mode without a commit. Guards against silent
// regression of the UX fix added alongside the disc_prompts worktree notice.

import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import { learnings as learningsApi } from '../../lib/api';

vi.mock('../../lib/api', () => buildApiMock());
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key }),
}));

import { ChatHeader } from '../ChatHeader';
import type { Discussion } from '../../types/generated';

const noop = () => {};
// Positional-argument-aware t() so the tooltip substitution ({0}) renders the count.
const t = (key: string, ...args: (string | number)[]) => {
  if (key === 'git.pendingFilesTooltip') return `${args[0]} files pending`;
  return key;
};

function makeDiscussion(overrides: Partial<Discussion> = {}): Discussion {
  return {
    id: 'd-1',
    project_id: 'p-1',
    title: 'Test discussion',
    agent: 'ClaudeCode' as any,
    language: 'en',
    participants: ['ClaudeCode' as any],
    messages: [],
    message_count: 0, non_system_message_count: 0, tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
    archived: false,
    pinned: false, pin_first_message: false,
    workspace_mode: 'Isolated',
    worktree_branch: 'kronn/test-branch',
    workspace_path: '/tmp/worktree',
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
    awaiting_agent: false,
    ...overrides,
  };
}

function renderHeader(
  _pendingFilesCount: number,
  disc: Discussion = makeDiscussion(),
  _pendingProposalItemCount = 0,
) {
  return render(
    <ChatHeader
      discussion={disc}
      agents={[]}
      isMobile={false}
      sending={false}
      onOpenDetails={noop}
      onToggleSidebar={noop}
      onDelete={noop}
      onDiscussionUpdated={noop}
      onAgentSwitch={noop}
      toast={vi.fn()}
      t={t}
    />
  );
}

describe('ChatHeader — pending files badge', () => {
  it('exposes stable grouped tour anchors and durable discussion help', () => {
    const { container } = renderHeader(0);

    expect(container.querySelector('[data-tour-id="disc-header-controls"]')).not.toBeNull();
    expect(container.querySelector('[data-tour-id="disc-identity-controls"]')).not.toBeNull();
    expect(container.querySelector('[data-tour-id="disc-output-controls"]')).not.toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'contextHelp.discussion.title' }));
    expect(screen.getByText('contextHelp.discussion.mainAgent')).toBeInTheDocument();
    expect(screen.getByText('contextHelp.discussion.participants')).toBeInTheDocument();
    expect(screen.getByText('contextHelp.discussion.messages')).toBeInTheDocument();
    expect(screen.getByText('contextHelp.discussion.outputs')).toBeInTheDocument();
    expect(screen.getByText('contextHelp.discussion.mcp')).toBeInTheDocument();
  });

  // KT-1530 / KT-1898 — the pending-learnings badge is the header's status, on
  // the title row; « Détails » and the "…" menu end the actions.
  it('puts the pending-learnings badge in the status slot, the actions ending with Details and "…"', async () => {
    vi.mocked(learningsApi.pending).mockResolvedValue({ count: 3 });
    const { container } = renderHeader(0);
    const badge = await waitFor(() => {
      const found = container.querySelector('.learnings-badge');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(badge.closest('.ui-header-status')).not.toBeNull();
    const actions = container.querySelector('.ui-header-actions')!;
    const buttons = [...actions.querySelectorAll('button')];
    expect(buttons.slice(-2)).toEqual([screen.getByTestId('disc-header-details-btn'), screen.getByTestId('disc-header-menu-btn')]);
  });

  it('carries no panel buttons at all', () => {
    renderHeader(0);
    // Every one of them, including the control that opens the column, now
    // lives in the panel's own column: a button that opens a panel has to sit
    // against it, and here a row of counters came between the two.
    expect(screen.queryByTestId('panel-open-toggle')).toBeNull();
    expect(screen.queryByRole('button', { name: 'git.filesBtn' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'planning.openPlan' })).toBeNull();
  });

  it('acts on the discussion only through its "…" menu: export there, not as a button', () => {
    renderHeader(0);
    expect(screen.queryByRole('button', { name: 'disc.portability.export' })).toBeNull();
  });
});
