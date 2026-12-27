import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, act, fireEvent, cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readFileSync } from 'node:fs';

vi.mock('../../lib/api', () => ({
  discussions: {
    participants: vi.fn(),
    follows: vi.fn(),
    stopFollow: vi.fn(),
    meta: vi.fn(),
  },
}));

import { DiscParticipantsHeader } from '../DiscParticipantsHeader';
import { freshnessOf, DEFAULT_AWAY_AFTER_MS } from '../../lib/discPresence';
import { discussions as discussionsApi } from '../../lib/api';
import type { AgentType } from '../../types/generated';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}(${args.join(',')})` : key;

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(discussionsApi.follows).mockResolvedValue([]);
  (discussionsApi.meta as ReturnType<typeof vi.fn>).mockResolvedValue({
    poll_policy: { max_delay_seconds: 480 },
  });
});

afterEach(() => {
  cleanup();
});

async function openParticipant(index = 0) {
  await act(async () => {
    fireEvent.click(document.querySelectorAll('.disc-participant-chip')[index] as HTMLButtonElement);
  });
}

const participantStatus = () =>
  document.querySelector('.disc-participant-details dd')?.textContent;

describe('DiscParticipantsHeader — 0.8.6 phase 2', () => {
  it('shows each watch with its CLI, tolerates a failed stop and ignores a late list', async () => {
    vi.mocked(discussionsApi.participants).mockResolvedValue([]);
    const row = {
      id: 'a', alias: '@codex-cli-2', kind: 'pr' as const, number: '12',
      url: 'https://github.com/acme/demo/pull/12', checked_at: '2026-01-02T00:00:00Z',
      unavailable: false, verdict: 'red',
    };
    const list = vi.mocked(discussionsApi.follows);
    list.mockResolvedValue([row]);
    const remove = vi.mocked(discussionsApi.stopFollow);
    remove.mockRejectedValueOnce(new Error()).mockResolvedValueOnce(true);
    const user = userEvent.setup();
    render(<DiscParticipantsHeader discId="room" t={t} />);
    const button = await screen.findByText(/disc.follows/);
    let resolve!: (rows: typeof row[]) => void;
    list.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    await user.click(button);
    expect(screen.getByRole('link', { name: 'disc.followPr(12)' }).getAttribute('href')).toBe(row.url);
    expect(screen.getByText('disc.followFailed')).toBeTruthy();
    const stop = screen.getByRole('button', { name: /disc.stopFollowFor.*@codex-cli-2/ });
    await user.click(stop);
    expect(screen.getByRole('alert').textContent).toBe('disc.followStopError');
    await user.click(stop);
    expect(remove).toHaveBeenCalledWith('room', 'a');
    await act(async () => resolve([row]));
    expect(screen.queryByText(/disc.follows/)).toBeNull();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('closes on Escape and never shows watches from the previous discussion', async () => {
    vi.mocked(discussionsApi.participants).mockResolvedValue([]);
    const list = vi.mocked(discussionsApi.follows);
    list.mockResolvedValue([{
      id: 'b', alias: '@codex-cli', kind: 'run', number: '21',
      url: 'https://gitlab.com/group/demo/-/pipelines/21', checked_at: null,
      unavailable: true, verdict: null,
    }]);
    const user = userEvent.setup();
    const view = render(<DiscParticipantsHeader discId="old" t={t} />);
    const button = await screen.findByText(/disc.follows/);
    await user.click(button);
    expect(screen.getByText('disc.followUnavailable')).toBeTruthy();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(button);
    await user.click(button);
    list.mockResolvedValue([]);
    await act(async () => view.rerender(<DiscParticipantsHeader discId="new" t={t} />));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByText(/disc.follows/)).toBeNull();
    await waitFor(() => expect(list).toHaveBeenLastCalledWith('new'));
  });

  it('marks only the stale CLI and clears its open details on refresh', async () => {
    const peer = {
      id: 8, agent_type: 'Codex', session_id: 'codex-b', role: 'agent', status: 'active',
      presence_state: 'listening', wake_mode: 'external_poll',
    };
    const first = { ...peer, id: 7, session_id: 'codex-a' };
    const fetch = discussionsApi.participants as ReturnType<typeof vi.fn>;
    fetch.mockResolvedValue([first, { ...peer, cli_ordinal: 2, stale_tools: ['agent_handover', 'review_request'] }]);
    const view = render(<DiscParticipantsHeader discId="d" t={t} />);
    const badge = await screen.findByText('disc.staleTools');
    const chips = document.querySelectorAll('.disc-participant-chip');
    expect(badge.closest('button')).toBe(chips[1]);
    expect(chips[0]?.getAttribute('aria-label')).not.toContain('disc.staleTools');
    expect(chips[1]?.getAttribute('aria-label')).toContain('disc.staleTools');
    expect(chips[1]?.getAttribute('aria-label')).toContain('@codex-cli-2');
    expect(chips[1]?.getAttribute('data-presence')).toBe('listening');
    await openParticipant(1);
    expect(screen.getByText('agent_handover, review_request')).toBeTruthy();
    expect(screen.getByText('disc.refreshToolsHint')).toBeTruthy();
    fetch.mockResolvedValue([first, peer]);
    await act(async () => { view.rerender(<DiscParticipantsHeader discId="d" t={t} refreshKey={1} />); });
    expect(screen.queryByText('disc.staleTools')).toBeNull();
    expect(screen.queryByText('disc.refreshToolsHint')).toBeNull();
    expect(screen.queryByText('agent_handover, review_request')).toBeNull();
  });

  /// KT-581 / KT-1898 — the chip strip shares the agent line, which scrolls on a
  it('shows a pending reply on the exact CLI until it resumes listening', async () => {
    const peer = {
      id: 8, agent_type: 'Codex', session_id: 'codex-b', role: 'agent', status: 'active',
      presence_state: 'offline', wake_mode: 'external_poll',
    };
    const fetch = discussionsApi.participants as ReturnType<typeof vi.fn>;
    fetch.mockResolvedValue([
      { ...peer, id: 7, session_id: 'codex-a' },
      { ...peer, pending_without_wait: true },
    ]);
    const view = render(<DiscParticipantsHeader discId="d" t={t} />);
    const badge = await screen.findByText('disc.pendingWithoutWait');
    expect(badge.closest('button')).toBe(document.querySelectorAll('.disc-participant-chip')[1]);
    await openParticipant(1);
    expect(participantStatus()).toBe('disc.pendingWithoutWait');
    expect(screen.getByText('disc.resumeWaitHint')).toBeTruthy();
    expect(screen.queryByText('disc.presenceOffline')).toBeNull();

    fetch.mockResolvedValue([{
      ...peer, presence_state: 'listening', activity: 'reading', pending_without_wait: true,
    }]);
    await act(async () => { view.rerender(<DiscParticipantsHeader discId="d" t={t} refreshKey={2} />); });
    expect(participantStatus()).toBe('disc.activityReading');
    expect(screen.getByText('disc.pendingWithoutWait')).toBeTruthy();
    expect(document.querySelector('.disc-participant-chip')?.getAttribute('data-presence')).toBe('listening');

    fetch.mockResolvedValue([{ ...peer, presence_state: 'listening' }]);
    await act(async () => { view.rerender(<DiscParticipantsHeader discId="d" t={t} refreshKey={1} />); });
    expect(screen.queryByText('disc.resumeWaitHint')).toBeNull();
    expect(screen.queryByText('disc.pendingWithoutWait')).toBeNull();
  });

  /// wide screen (the header layout itself is DetailHeader's).
  it('keeps the chip strip scrollable', () => {
    const participantCss = readFileSync('src/styles/components.css', 'utf8');
    const lineCss = readFileSync('src/components/HeaderScrollLine.css', 'utf8');
    const scroller = lineCss.match(/\.kr-header-line-scroller\s*\{([^}]*)\}/)?.[1] ?? '';
    const participantList = participantCss.match(/\.disc-participants-list\s*\{([^}]*)\}/)?.[1] ?? '';

    // KT-1936 review round 2 — in the room header the whole agent line
    // scrolls sideways (HeaderScrollLine), the strip with it.
    expect(scroller).toContain('overflow-x: auto');
    expect(participantList).toContain('flex-wrap: nowrap');
    expect(participantList).toContain('overflow-x: auto');
  });

  it('shows the empty-state copy when the disc has no participants', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-empty" t={t} />);
      await Promise.resolve();
    });
    expect(document.body.textContent).toContain('disc.participantsEmpty');
  });

  // KT-2323 — beside « @claude agent principal », « no agent attached » contradicted the header.
  it('does not say no agent is attached when the main agent answers', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-main" t={t} hasMainAgent />);
      await Promise.resolve();
    });
    expect(document.body.textContent).toContain('disc.participantsOnlyMain');
    expect(document.body.textContent).not.toContain('disc.participantsEmpty');
  });

  // KT-2402 — in a room whose agent is off, the header's first pill says so:
  // the sentence would only push the rest of the line out of view.
  it('leaves the empty state out where the line already says no agent answers', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-chat" t={t} emptyHint={false} />);
      await Promise.resolve();
    });
    const row = document.querySelector('[data-testid="disc-participants-row"]') as HTMLElement;
    expect(row.textContent).not.toContain('disc.participantsEmpty');
    expect(row.querySelector('.disc-participants-empty')).toBeNull();
  });

  it('renders one chip per active participant', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', session_id: 'sess-A', role: 'owner', status: 'active' },
      { id: 2, agent_type: 'Codex', session_id: 'sess-B', role: 'peer', status: 'active' },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-2" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chips = document.querySelectorAll('.disc-participant-chip');
    expect(chips.length).toBe(2);
    expect(chips[0].querySelector('.ui-agent-identity-name')?.textContent).toBe('@claude');
    expect(chips[1].querySelector('.ui-agent-identity-name')?.textContent).toBe('@codex');
    expect(document.querySelector('[data-testid="disc-participant-details"]')).toBeNull();
    await openParticipant();
    const details = document.querySelector<HTMLElement>('[data-testid="disc-participant-details"]');
    expect(details).not.toBeNull();
    // KT-1936 review round 2 — a floating layer in document.body, at a fixed
    // place under its chip: the header's scrolling agent line cannot clip it.
    expect(details!.parentElement).toBe(document.body);
    expect(details!.style.position).toBe('fixed');
    expect(chips[0].getAttribute('aria-controls')).toBe(details!.id);
    expect(chips[0].getAttribute('aria-expanded')).toBe('true');
    fireEvent.click(document.querySelector('.disc-participant-details header button') as HTMLButtonElement);
    expect(document.querySelector('[data-testid="disc-participant-details"]')).toBeNull();
  });

  it('presents a workflow-step session as a discussion agent with durable provenance', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([{
      id: 7,
      agent_type: 'ClaudeCode',
      session_id: 'step-session',
      role: 'agent',
      status: 'active',
      presence_state: 'running',
      wake_mode: 'native_dispatch',
      conversation_id: 'should-not-offer-resume',
      workflow_step: {
        run_id: 'run-1',
        workflow_id: 'workflow-1',
        workflow_name: 'Implementation',
        step_key: 'orchestrate',
        step_name: 'Orchestrate',
      },
    }]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-step" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(document.querySelector('[data-testid="workflow-step-participant"]'))
      .toHaveTextContent('Implementation › Orchestrate');
    await openParticipant();
    const details = document.querySelector('.disc-participant-details');
    // KT-1936 — its role chip reads « workflow step », never « discussion agent ».
    expect(details).toHaveTextContent('ui.agentIdentity.role.workflowStep');
    expect(details).not.toHaveTextContent('disc.targetDiscussionAgent');
    expect(details).toHaveTextContent('disc.workflowStepAgent');
    expect(details).toHaveTextContent('Implementation');
    expect(details).toHaveTextContent('Orchestrate');
    expect(details).not.toHaveTextContent('disc.targetCli');
    expect(details?.querySelector('.disc-participant-resume')).toBeNull();
  });

  it('writes the declared JOIN model in clear on the chip, « model not declared » otherwise (KT-1936)', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: 1, agent_type: 'ClaudeCode', model: 'claude-sonnet-4-5',
        session_id: 'sess-A', role: 'peer', status: 'active',
      },
      {
        id: 2, agent_type: 'Codex', model: null,
        session_id: 'sess-B', role: 'peer', status: 'active',
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-models" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });

    const chips = document.querySelectorAll('.disc-participant-chip');
    // State, icon, name, model, role: the model in clear, cut past 17 characters.
    const chipModel = (i: number) => chips[i].querySelector('[data-testid="agent-identity-model"]');
    expect(chips[0].querySelector('.ui-agent-identity')).not.toBeNull();
    expect(chipModel(0)).toHaveTextContent(/^claude-sonnet-4-5$/);
    expect(chipModel(0)).toHaveAttribute('data-truncate', 'true');
    expect(chipModel(1)).toHaveAttribute('data-state', 'notDeclared');
    expect(chipModel(1)).toHaveTextContent('ui.agentIdentity.model.notDeclared');
    expect(chips[1].querySelector('.ui-agent-identity-role')).toHaveTextContent('ui.agentIdentity.role.cli');
    // The full id is in the accessible name.
    expect(chips[0].getAttribute('aria-label'))
      .toBe('disc.participantDetails(@claude · claude-sonnet-4-5 · ui.agentIdentity.role.cli)');
    await openParticipant();
    const models = document.querySelectorAll('.disc-participant-model');
    expect(models).toHaveLength(1);
    expect(models[0].textContent).toContain('claude-sonnet-4-5');
    await openParticipant(1);
    expect(document.querySelector('.disc-participant-model')).toHaveTextContent('ui.agentIdentity.model.notDeclared');
    expect(document.body.textContent).not.toContain('undefined');
  });

  // KT-2015 — the model a joined session declared was captured once, at join:
  // the tooltip and the details say so, so it is not read as the model of the
  // last reply. A native agent and a workflow step declare nothing at join.
  it('says a joined session\'s model was declared at join, in its tooltip and details; not for a native agent or a workflow step', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', model: 'claude-sonnet-4-5', session_id: 'sess-A', role: 'peer', status: 'active' },
      { id: 2, agent_type: 'Codex', model: null, session_id: 'sess-B', role: 'peer', status: 'active' },
      {
        id: -1, agent_type: 'Vibe', model: 'devstral', session_id: null, role: 'native_resume',
        status: 'active', wake_mode: 'native_dispatch',
      },
      {
        id: 7, agent_type: 'Kiro', model: 'kiro-model', session_id: 'step', role: 'agent', status: 'active',
        wake_mode: 'native_dispatch',
        workflow_step: { run_id: 'r', workflow_id: 'w', workflow_name: 'Impl', step_key: 's', step_name: 'Step' },
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-join-model" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chips = document.querySelectorAll('.disc-participant-chip');
    const tooltipOf = (i: number) => {
      const anchor = chips[i].parentElement as HTMLElement;
      fireEvent.mouseEnter(anchor);
      const text = screen.getByRole('tooltip').textContent;
      fireEvent.keyDown(window, { key: 'Escape' });
      fireEvent.mouseLeave(anchor);
      return text;
    };
    // The provenance is a third part of the tooltip; the id stays said once.
    const joined = tooltipOf(0) ?? '';
    expect(joined.split(' — ')[2]).toBe('disc.modelDeclaredAtJoin');
    expect(joined.split('claude-sonnet-4-5')).toHaveLength(2);
    for (const i of [1, 2, 3]) expect(tooltipOf(i)).not.toContain('disc.modelDeclaredAtJoin');

    const modelRow = () => document.querySelector('.disc-participant-model');
    const sourceLine = () => document.querySelector('.disc-participant-model-source');
    await openParticipant(0);
    // The value is the full id alone; the provenance is a line of its own under it.
    expect(modelRow()).toHaveTextContent(/^claude-sonnet-4-5$/);
    expect(modelRow()).toHaveAttribute('data-source', 'join');
    expect(sourceLine()).toHaveTextContent(/^disc\.modelDeclaredAtJoin$/);
    expect(sourceLine()?.tagName).toBe('DD');
    expect(sourceLine()?.parentElement).toBe(modelRow()?.parentElement);
    await openParticipant(1);
    expect(modelRow()).toHaveTextContent('ui.agentIdentity.model.notDeclared');
    expect(modelRow()).not.toHaveAttribute('data-source');
    expect(sourceLine()).toBeNull();
    await openParticipant(2);
    expect(modelRow()).toHaveTextContent(/^devstral$/);
    expect(modelRow()).not.toHaveAttribute('data-source');
    expect(sourceLine()).toBeNull();
    await openParticipant(3);
    expect(modelRow()).toHaveTextContent(/^kiro-model$/);
    expect(modelRow()).not.toHaveAttribute('data-source');
    expect(sourceLine()).toBeNull();
    expect(document.body.textContent).not.toContain('disc.modelDeclaredAtJoin');
  });

  it('keeps the file\'s contract on the declared JOIN model in line with the UI, in four locales (KT-2015)', () => {
    const source = readFileSync('src/components/DiscParticipantsHeader.tsx', 'utf8');
    expect(source).toMatch(/captured at JOIN time[\s\S]*labels it explicitly as such[\s\S]*disc\.modelDeclaredAtJoin/);
    for (const locale of ['en', 'fr', 'es', 'zh']) {
      const file = readFileSync(`src/lib/i18n/locales/${locale}.ts`, 'utf8');
      // One phrase, without the id: the row and the tooltip already show it.
      const phrase = file.match(/['"]disc\.modelDeclaredAtJoin['"]:\s*(['"])([^'"\n]+)\1/)?.[2];
      expect(phrase, locale).toBeTruthy();
      expect(phrase, locale).not.toContain('{0}');
    }
  });

  it('keeps the main run on the principal state, and a native one-off agent on its own chip (KT-1936, KT-2026)', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'Codex', session_id: 'sess-B', role: 'peer', status: 'active' },
      { id: -2, agent_type: 'Vibe', session_id: null, role: 'native_resume', status: 'active', wake_mode: 'native_dispatch' },
      {
        id: -1, agent_type: 'ClaudeCode', session_id: null, role: 'native_resume', status: 'active',
        wake_mode: 'native_dispatch', presence_state: 'running', is_main_agent: true,
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-main" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    // The own agent is not a chip: its run is the principal state.
    const chips = Array.from(document.querySelectorAll('.disc-participant-chip'));
    expect(chips.map(c => c.querySelector('.ui-agent-identity-name')?.textContent)).toEqual(['@codex', '@vibe']);
    expect(chips.map(c => c.querySelector('.ui-agent-identity-role')?.textContent)).toEqual([
      'ui.agentIdentity.role.cli', 'ui.agentIdentity.role.oneOff',
    ]);
    // A one-off run that names no model: « model not recorded », never « default model ».
    expect(chips[1].querySelector('[data-testid="agent-identity-model"]')).toHaveAttribute('data-state', 'notRecorded');
    const main = document.querySelector('[data-testid="disc-main-run-state"]');
    expect(main).toHaveAttribute('data-presence', 'running');
    expect(main?.querySelector('.ui-agent-identity-name')).toBeNull();
  });

  it('shows one identity for the own agent while it runs: no second chip, no « default model » (KT-2026)', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: -1, agent_type: 'OpenCode', session_id: null, role: 'native_resume', status: 'active',
        wake_mode: 'native_dispatch', presence_state: 'running', is_main_agent: true,
        run_model: 'opencode-go/beam-free',
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-once" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const row = document.querySelector('[data-testid="disc-participants-row"]') as HTMLElement;
    expect(row.querySelectorAll('.disc-participant-chip')).toHaveLength(0);
    expect(row.querySelectorAll('[data-testid="disc-main-run-state"]')).toHaveLength(1);
    expect(row.textContent).not.toContain('disc.participantsEmpty');
    expect(row.textContent).not.toContain('ui.agentIdentity.model.providerDefault');
    // The run's state is reachable and named: a focusable button, opened by Enter, shown with its reason.
    const main = screen.getByTestId('disc-main-run-state');
    expect(main.tagName).toBe('BUTTON');
    // Inside the strip's own list, so « +N » counts it at any width.
    expect(main.closest('.kr-participants-strip-list')).not.toBeNull();
    // WCAG 2.5.3: the visible state is at the start of the name.
    expect(main.getAttribute('aria-label')).toContain(main.textContent!.trim());
    expect(main).toHaveAttribute('aria-haspopup', 'dialog');
    expect(main).toHaveAttribute('aria-expanded', 'false');
    main.focus();
    expect(main).toHaveFocus();
    fireEvent.click(main);
    expect(main).toHaveAttribute('aria-expanded', 'true');
    expect(document.querySelector('.disc-participant-details')).not.toBeNull();
  });

  it('gives every agent kind Kronn knows its own icon, never the generic one (KT-2026)', async () => {
    // Every AgentType of generated.ts, one one-off run each. The icon map is typed on
    // AgentType, so a new kind fails the type check until it has an icon here too.
    const kinds: AgentType[] = [
      'ClaudeCode', 'Codex', 'OpenCode', 'Vibe', 'GeminiCli', 'Kiro',
      'CopilotCli', 'Ollama', 'LiteLlm', 'Nvidia', 'Custom',
    ];
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue(
      kinds.map((agent_type, index) => ({
        id: -(index + 1), agent_type, session_id: null, role: 'native_resume', status: 'active',
        wake_mode: 'native_dispatch', presence_state: 'running',
      })),
    );
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-icons" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chips = Array.from(document.querySelectorAll('.disc-participant-chip'));
    expect(chips.length).toBeGreaterThan(0);
    for (const chip of chips) {
      expect(chip.textContent).not.toContain('👤');
    }
  });

  it('shows a stalled or quota-exhausted own run with its reason on the principal state (KT-2026)', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: -1, agent_type: 'ClaudeCode', session_id: null, role: 'native_resume', status: 'active',
        wake_mode: 'native_dispatch', presence_state: 'quota_exhausted', is_main_agent: true,
        resume_reason: 'quota exhausted until 18:00', resume_since: '2026-11-24T10:00:00Z',
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-quota" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const main = screen.getByTestId('disc-main-run-state');
    expect(main).toHaveAttribute('data-presence', 'quota_exhausted');
    fireEvent.click(main);
    const details = document.querySelector('.disc-participant-details') as HTMLElement;
    expect(details.textContent).toContain('quota exhausted until 18:00');
    expect(details.textContent).toContain('disc.presenceQuotaExhausted');
    // Escape closes the layer and gives the focus back to the state.
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(document.querySelector('.disc-participant-details')).toBeNull();
    expect(main).toHaveFocus();
  });

  it('counts the own run in « +N » and lists it when the strip has no room at narrow width (KT-2026)', async () => {
    // jsdom has no layout: a 0 px line, as at 400 px where the principal badge
    // takes the width. Every entry is past the edge, the own run included.
    const restore: Array<() => void> = [];
    const stub = (prop: 'offsetLeft' | 'offsetWidth' | 'clientWidth' | 'scrollWidth', get: (el: HTMLElement) => number) => {
      const original = Object.getOwnPropertyDescriptor(HTMLElement.prototype, prop);
      Object.defineProperty(HTMLElement.prototype, prop, { configurable: true, get() { return get(this as HTMLElement); } });
      restore.push(() => { if (original) Object.defineProperty(HTMLElement.prototype, prop, original); });
    };
    const isList = (el: HTMLElement) => el.classList.contains('kr-participants-strip-list');
    stub('offsetLeft', () => 0);
    stub('offsetWidth', el => (isList(el) ? 0 : 80));
    stub('clientWidth', el => (isList(el) ? 0 : 80));
    stub('scrollWidth', el => (isList(el) ? 160 : 80));
    try {
      (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
        { id: 1, agent_type: 'Codex', session_id: 'sess-N', role: 'peer', status: 'active' },
        {
          id: -1, agent_type: 'ClaudeCode', session_id: null, role: 'native_resume', status: 'active',
          wake_mode: 'native_dispatch', presence_state: 'running', is_main_agent: true,
        },
      ]);
      await act(async () => {
        render(<DiscParticipantsHeader discId="d-narrow" t={t} />);
        await Promise.resolve();
        await Promise.resolve();
      });
      const more = screen.getByTestId('participants-more');
      expect(more).toHaveTextContent('+2');
      fireEvent.click(more);
      const all = screen.getByTestId('participants-all');
      expect(all.querySelector('.disc-main-run-row')).not.toBeNull();
      expect(all.textContent).toContain('disc.presenceRunning');
      expect(all.textContent).toContain('@codex');
    } finally {
      restore.forEach(r => r());
    }
  });

  it('copies the exact native resume command only when the CLI exposes an id', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: 1, agent_type: 'ClaudeCode',
        conversation_id: '11111111-1111-4111-8111-111111111111',
        session_id: 'bridge-A', role: 'peer', status: 'active',
      },
      {
        id: 2, agent_type: 'Codex',
        conversation_id: '22222222-2222-4222-8222-222222222222',
        session_id: 'bridge-B', role: 'peer', status: 'active',
      },
      {
        id: 3, agent_type: 'GeminiCli',
        conversation_id: null,
        session_id: 'bridge-C', role: 'peer', status: 'active',
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-resume" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });

    await openParticipant();
    await act(async () => {
      fireEvent.click(document.querySelector('button.disc-participant-resume') as HTMLButtonElement);
      fireEvent.click(document.querySelectorAll('.disc-participant-chip')[1] as HTMLButtonElement);
    });
    await act(async () => {
      fireEvent.click(document.querySelector('button.disc-participant-resume') as HTMLButtonElement);
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenNthCalledWith(
      1,
      'claude --resume 11111111-1111-4111-8111-111111111111',
    );
    expect(writeText).toHaveBeenNthCalledWith(
      2,
      'codex resume 22222222-2222-4222-8222-222222222222',
    );
  });

  it('does not invent a resume button for unsupported agents or a missing id', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', conversation_id: null, session_id: 'a', role: 'peer', status: 'active' },
      { id: 2, agent_type: 'GeminiCli', conversation_id: '33333333-3333-4333-8333-333333333333', session_id: 'b', role: 'peer', status: 'active' },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-no-resume" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    for (const chip of document.querySelectorAll('.disc-participant-chip')) {
      await act(async () => { fireEvent.click(chip); });
      expect(document.querySelector('.disc-participant-resume')).toBeNull();
    }
  });

  it('renders paused participants with the paused style attribute', async () => {
    // Visual differentiation : the chip has `data-status="paused"`,
    // CSS turns it grey. The test checks the attribute rather than
    // the computed style (CSS isn't loaded in jsdom).
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', session_id: 'sA', role: 'owner', status: 'paused' },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-3" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chip = document.querySelector('.disc-participant-chip') as HTMLElement;
    expect(chip).not.toBeNull();
    expect(chip.getAttribute('data-status')).toBe('paused');
  });

  it('refetches participants when discId changes', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([]);
    const { rerender } = render(<DiscParticipantsHeader discId="d-1" t={t} />);
    await act(async () => { await Promise.resolve(); });
    expect(discussionsApi.participants).toHaveBeenCalledWith('d-1');

    rerender(<DiscParticipantsHeader discId="d-2" t={t} />);
    await act(async () => { await Promise.resolve(); });
    expect(discussionsApi.participants).toHaveBeenCalledWith('d-2');
    expect((discussionsApi.participants as ReturnType<typeof vi.fn>).mock.calls.length).toBe(2);
  });
});

describe('honest participant presence — 0.9.2 G', () => {
  it('keeps a conservative legacy fallback when the backend has no presence_state', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', session_id: 'sA', role: 'owner', status: 'active', activity: 'listening' },
      { id: 2, agent_type: 'Codex', session_id: 'sB', role: 'peer', status: 'active', activity: 'reading' },
      { id: 3, agent_type: 'GeminiCli', session_id: 'sC', role: 'peer', status: 'active', activity: null },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-act" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    for (const [index, expected] of [
      'disc.presenceListening',
      'disc.activityReading',
      'disc.presenceOffline',
    ].entries()) {
      await openParticipant(index);
      expect(participantStatus(), 'every participant exposes an honest state').toBe(expected);
    }
  });

  it('a waiting legacy participant renders dormant, not falsely listening', async () => {
    const staleHeartbeat = new Date(Date.now() - 20 * 60_000).toISOString();
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', session_id: 'sA', role: 'owner', status: 'active', activity: 'waiting', last_seen: staleHeartbeat },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-wait" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chip = document.querySelector('.disc-participant-chip');
    expect(chip?.getAttribute('data-presence')).toBe('dormant');
    expect(chip?.getAttribute('data-freshness')).toBe('idle');
    await openParticipant();
    expect(participantStatus()).toBe('disc.presenceDormant');
  });

  it('never renders a raw token for an unknown future activity value', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', session_id: 'sA', role: 'owner', status: 'active', activity: 'compiling' },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-unk" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    await openParticipant();
    expect(participantStatus()).toBe('disc.presenceOffline');
    expect(document.body.textContent).not.toContain('compiling');
  });

  it('renders server-derived listening, dormant and offline states plus write failure', async () => {
    const nextPollAt = new Date(Date.now() + 30_000).toISOString();
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: 1, agent_type: 'ClaudeCode', session_id: 'sA', role: 'owner', status: 'active',
        presence_state: 'listening', read_live: true, write_state: 'ok',
        wake_mode: 'external_poll', next_poll_at: null,
      },
      {
        id: 2, agent_type: 'Codex', session_id: 'sB', role: 'peer', status: 'active',
        presence_state: 'dormant', read_live: false, write_state: 'unknown',
        wake_mode: 'external_poll', next_poll_at: nextPollAt,
      },
      {
        id: 3, agent_type: 'GeminiCli', session_id: 'sC', role: 'peer', status: 'active',
        presence_state: 'offline', read_live: false, write_state: 'failed',
        wake_mode: 'external_poll', next_poll_at: null,
      },
      {
        id: 4, agent_type: 'Ollama', session_id: 'sD', role: 'peer', status: 'active',
        presence_state: 'running', read_live: false, write_state: 'unknown',
        wake_mode: 'native_dispatch', next_poll_at: null,
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-honest" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });

    const chips = Array.from(document.querySelectorAll('.disc-participant-chip'));
    expect(chips.map(chip => chip.getAttribute('data-presence')))
      .toEqual(['listening', 'dormant', 'offline', 'running']);
    expect(chips[0].getAttribute('data-read-live')).toBe('true');
    await openParticipant(1);
    expect(participantStatus()).toContain('disc.presenceDormantSeconds');
    await openParticipant(2);
    expect(participantStatus()).toBe('disc.presenceOffline');
    expect(document.querySelector('.disc-participant-write-failed')).not.toBeNull();
    expect(chips[3].querySelector('.disc-participant-running')).not.toBeNull();
  });

  it('projects paused participants to the explicit paused/offline state', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: 1, agent_type: 'Codex', session_id: 'sA', role: 'peer', status: 'paused',
        presence_state: 'listening', read_live: true, write_state: 'ok',
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-paused" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chip = document.querySelector('.disc-participant-chip');
    expect(chip?.getAttribute('data-presence')).toBe('offline');
    await openParticipant();
    expect(participantStatus()).toBe('disc.presencePaused');
  });

  it('labels a deferred native obligation as waiting for a runtime', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: -1, agent_type: 'Vibe', session_id: null, role: 'peer', status: 'active',
        presence_state: 'dormant', read_live: false, write_state: 'unknown',
        wake_mode: 'native_dispatch',
        next_poll_at: new Date(Date.now() + 30_000).toISOString(),
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-obligation" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chip = document.querySelector('.disc-participant-chip');
    expect(chip?.getAttribute('data-wake-mode')).toBe('native_dispatch');
    await openParticipant();
    expect(participantStatus()).toBe('disc.presenceAwaitingRuntime');
    expect(document.querySelector('.disc-participant-details')?.textContent)
      .not.toContain('disc.presenceDormantSeconds');
  });

  it('renders durable native resume reason/since and keeps stall/quota distinct', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: -1, agent_type: 'Ollama', session_id: null, role: 'native_resume', status: 'active',
        presence_state: 'resume_expected', read_live: false, write_state: 'unknown',
        wake_mode: 'native_dispatch', resume_reason: 'waiting for CI',
        resume_since: '2026-08-21T12:00:00Z',
      },
      {
        id: -2, agent_type: 'Codex', session_id: null, role: 'native_resume', status: 'active',
        presence_state: 'stalled', read_live: false, write_state: 'unknown',
        wake_mode: 'native_dispatch',
      },
      {
        id: -3, agent_type: 'ClaudeCode', session_id: null, role: 'native_resume', status: 'active',
        presence_state: 'quota_exhausted', read_live: false, write_state: 'unknown',
        wake_mode: 'native_dispatch',
      },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-resume" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });
    const chips = [...document.querySelectorAll('.disc-participant-chip')];
    expect(chips.map(chip => chip.getAttribute('data-presence'))).toEqual([
      'resume_expected', 'stalled', 'quota_exhausted',
    ]);
    fireEvent.click(chips[0] as HTMLButtonElement);
    const details = document.querySelector('.disc-participant-details')?.textContent ?? '';
    expect(details).toContain('disc.presenceResumeExpected');
    expect(details).toContain('disc.targetNative');
    expect(details).toContain('waiting for CI');
    expect(details).toContain('disc.resumeSince');
  });

  it('keeps 3 offline peers inside the scrollable chip strip', async () => {
    // Regression: with 3+ offline "reconnexion requise" peers the strip widens.
    // It must scroll rather than wrap — the row shares a line with the agent
    // control and the details toggle, and a wrap there costs a header line.
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      { id: 1, agent_type: 'ClaudeCode', session_id: 'sA', role: 'owner', status: 'active', presence_state: 'offline' },
      { id: 2, agent_type: 'Codex', session_id: 'sB', role: 'peer', status: 'active', presence_state: 'offline' },
      { id: 3, agent_type: 'GeminiCli', session_id: 'sC', role: 'peer', status: 'active', presence_state: 'offline' },
    ]);
    await act(async () => {
      render(<DiscParticipantsHeader discId="d-3offline" t={t} />);
      await Promise.resolve();
      await Promise.resolve();
    });

    const list = document.querySelector('.disc-participants-list');
    expect(list?.querySelectorAll('.disc-participant-chip')).toHaveLength(3);
    // Minting a token is an action on the discussion, not on the strip: it
    // belongs to DiscInviteButton, on the row above.
    expect(document.querySelector('.disc-participants-invite-btn')).toBeNull();
    // Every chip renders the honest "offline" state.
    document.querySelectorAll('.disc-participant-chip').forEach(chip => {
      expect(chip.getAttribute('data-presence')).toBe('offline');
    });
  });

  /// A peer invited from the row above must show up without waiting out the
  /// 5s poll.
  it('refetches when the invite button bumps refreshKey', async () => {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([]);
    const { rerender } = render(<DiscParticipantsHeader discId="d-r" t={t} refreshKey={0} />);
    await act(async () => { await Promise.resolve(); });
    const before = (discussionsApi.participants as ReturnType<typeof vi.fn>).mock.calls.length;

    await act(async () => {
      rerender(<DiscParticipantsHeader discId="d-r" t={t} refreshKey={1} />);
      await Promise.resolve();
    });
    expect((discussionsApi.participants as ReturnType<typeof vi.fn>).mock.calls.length)
      .toBeGreaterThan(before);
  });
});

describe('freshnessOf — presence thresholds aligned with PollBackoffPolicy (stab-3)', () => {
  // Timestamps are built relative to Date.now() so the assertions pin the
  // BOUNDARIES (2 min fresh/idle, awayAfterMs idle/away), not wall-clock.
  const ago = (ms: number) => new Date(Date.now() - ms).toISOString();

  it('treats a missing or unparseable last_seen as away', () => {
    expect(freshnessOf(null, DEFAULT_AWAY_AFTER_MS)).toBe('away');
    expect(freshnessOf(undefined, DEFAULT_AWAY_AFTER_MS)).toBe('away');
    expect(freshnessOf('not-a-date', DEFAULT_AWAY_AFTER_MS)).toBe('away');
  });

  it('is fresh under 2 min, idle beyond', () => {
    expect(freshnessOf(ago(60_000), DEFAULT_AWAY_AFTER_MS)).toBe('fresh');
    expect(freshnessOf(ago(2 * 60_000 + 1_000), DEFAULT_AWAY_AFTER_MS)).toBe('idle');
  });

  it('stays idle up to the away threshold, away beyond it', () => {
    // A cold-regime agent sleeping the full max_delay is "en veille" (idle),
    // not absent — grey only once it missed its own pacing contract.
    expect(freshnessOf(ago(DEFAULT_AWAY_AFTER_MS - 5_000), DEFAULT_AWAY_AFTER_MS)).toBe('idle');
    expect(freshnessOf(ago(DEFAULT_AWAY_AFTER_MS + 1_000), DEFAULT_AWAY_AFTER_MS)).toBe('away');
  });

  it('follows a server-provided threshold instead of the fallback constant', () => {
    const threeMin = 3 * 60_000;
    expect(freshnessOf(ago(2.5 * 60_000), threeMin)).toBe('idle');
    expect(freshnessOf(ago(4 * 60_000), threeMin)).toBe('away');
  });
});

// KT-1936 review round 3 — the details layer lives in document.body, so it is
// not next to its chip in the Tab order: it takes focus on open, keeps Tab
// between its controls, closes on Escape (focus back on the chip) and on a
// press outside. The same contract as the « +N » list (useAnchoredLayer).
describe('DiscParticipantsHeader — details layer keyboard and pointer', () => {
  async function renderResumable() {
    (discussionsApi.participants as ReturnType<typeof vi.fn>).mockResolvedValue([
      {
        id: 4, agent_type: 'ClaudeCode', session_id: 'sess-r', role: 'peer', status: 'active',
        conversation_id: 'conv-42', model: 'claude-fable-5-2',
      },
    ]);
    await act(async () => {
      render(
        <div>
          <button type="button">elsewhere</button>
          <DiscParticipantsHeader discId="d-keys" t={t} />
        </div>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    return document.querySelector<HTMLButtonElement>('.disc-participant-chip')!;
  }
  const layer = () => document.querySelector<HTMLElement>('[data-testid="disc-participant-details"]');

  it('opened from its chip by keyboard, moves focus into the layer and keeps Tab between its controls', async () => {
    const user = userEvent.setup();
    const chip = await renderResumable();
    chip.focus();
    await user.keyboard('{Enter}');
    expect(layer()).not.toBeNull();
    expect(layer()!.contains(document.activeElement)).toBe(true);
    const close = layer()!.querySelector<HTMLButtonElement>('header button')!;
    const resume = layer()!.querySelector<HTMLButtonElement>('.disc-participant-resume')!;
    expect(close).toHaveFocus();
    await user.tab();
    expect(resume).toHaveFocus();
    // Past the last control, Tab comes back to the first: never out of reach.
    await user.tab();
    expect(close).toHaveFocus();
    await user.tab({ shift: true });
    expect(resume).toHaveFocus();
  });

  it('closes on Escape and gives focus back to the chip that opened it', async () => {
    const user = userEvent.setup();
    const chip = await renderResumable();
    chip.focus();
    await user.keyboard('{Enter}');
    expect(layer()!.contains(document.activeElement)).toBe(true);
    await user.keyboard('{Escape}');
    expect(layer()).toBeNull();
    expect(chip).toHaveFocus();
    expect(chip).toHaveAttribute('aria-expanded', 'false');
  });

  it('closes on a press outside the chip and the layer', async () => {
    const chip = await renderResumable();
    await openParticipant();
    expect(layer()).not.toBeNull();
    // A press inside the layer keeps it open.
    fireEvent.pointerDown(layer()!.querySelector('dl')!);
    expect(layer()).not.toBeNull();
    await act(async () => {
      fireEvent.pointerDown(screen.getByRole('button', { name: 'elsewhere' }));
    });
    expect(layer()).toBeNull();
    expect(chip).toHaveAttribute('aria-expanded', 'false');
  });
});
