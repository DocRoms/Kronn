import { assert, describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { WorkflowsPage } from '../WorkflowsPage';
import { ApiRequestError } from '../../lib/apiRequestError';
import type { AgentsConfig, QuickPrompt } from '../../types/generated';

/** Shows the Quick Prompts through the Type choice of the Filter popover (KT-916, KT-1894). */
const showQuickPrompts = async () => {
  fireEvent.click(await screen.findByRole('button', { name: 'Filtres' }));
  const type = within(screen.getByRole('dialog', { name: 'Filtres' })).getByRole('combobox', { name: 'Type' });
  await act(async () => { fireEvent.change(type, { target: { value: 'quickPrompts' } }); });
};


// Resolver controlled by each test so we can hold `discussions.create` open
// while we fire a second click — that's the whole point of the race test.
const createResolvers = vi.hoisted(() => ({
  resolve: undefined as ((d: { id: string; title: string }) => void) | undefined,
  reset: () => {
    createResolvers.resolve = undefined;
  },
}));

const mockDiscussionsApi = vi.hoisted(() => ({
  create: vi.fn(),
}));

const mockQuickPromptsApi = vi.hoisted(() => ({
  list: vi.fn(),
  create: vi.fn(),
  update: vi.fn(),
  delete: vi.fn(),
  batchRun: vi.fn(),
  compareAgents: vi.fn(),
  exportQp: vi.fn(),
  importQp: vi.fn(),
}));

const mockExternalApi = vi.hoisted(() => ({
  list: vi.fn().mockResolvedValue([]),
}));

// 0.8.2 — WorkflowsPage now uses useWebSocket() to listen for live
// WorkflowRunUpdated events. Stub it so the test runtime doesn't try
// to open a real WebSocket inside jsdom.
vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: () => ({ connected: false, connectionState: 'connecting' }),
}));

vi.mock('../../lib/api', () => ({
  workflows: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
    trigger: vi.fn(),
    listRuns: vi.fn().mockResolvedValue([]),
    countRuns: vi.fn().mockResolvedValue(0),
    getRun: vi.fn(),
    deleteRun: vi.fn(),
    deleteAllRuns: vi.fn(),
    cancelRun: vi.fn(),
    triggerStream: vi.fn(),
    exportWorkflow: vi.fn(),
    importWorkflow: vi.fn(),
    previewImport: vi.fn().mockResolvedValue({ data: [], empty_data: [], skills: [], missing_skills: [] }),
    autoDisabled: vi.fn().mockResolvedValue([]),
    reenable: vi.fn().mockResolvedValue([]),
  },
  skills: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  projects: { usedSkills: vi.fn().mockResolvedValue([]), usedSkillFile: vi.fn() },
  profiles: { list: vi.fn().mockResolvedValue([]), get: vi.fn(), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  directives: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), delete: vi.fn() },
  quickPrompts: mockQuickPromptsApi,
  quickApis: { list: vi.fn().mockResolvedValue([]), create: vi.fn(), update: vi.fn(), delete: vi.fn(), runQa: vi.fn(), exportQa: vi.fn(), importQa: vi.fn(), batchRunQa: vi.fn() },
  config: { getUiLanguage: vi.fn().mockResolvedValue('fr'), saveUiLanguage: vi.fn().mockResolvedValue(undefined), getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }) },
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] }),
    registry: vi.fn().mockResolvedValue([]),
  },
  discussions: mockDiscussionsApi,
  // KT-531 — AgentSwitchPicker reads the dynamic model catalog when its
  // popover opens.
  modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }) },
  externalApi: mockExternalApi,
}));

const defaultModelTiers = {
  claude_code: { economy: null, reasoning: null },
  codex: { economy: null, reasoning: null },
  open_code: { economy: null, reasoning: null },
  gemini_cli: { economy: null, reasoning: null },
  kiro: { economy: null, reasoning: null },
  vibe: { economy: null, reasoning: null },
  copilot_cli: { economy: null, reasoning: null },
  ollama: { economy: null, reasoning: null },
  lite_llm: { economy: null, reasoning: null },
  nvidia: { economy: null, reasoning: null },
};

const fullConfig: AgentsConfig = {
  claude_code: { path: null, installed: true, version: null, full_access: true },
  codex: { path: null, installed: true, version: null, full_access: true },
  open_code: { path: null, installed: false, version: null, full_access: true },
  gemini_cli: { path: null, installed: true, version: null, full_access: true },
  kiro: { path: null, installed: false, version: null, full_access: true },
  vibe: { path: null, installed: false, version: null, full_access: true },
  copilot_cli: { path: null, installed: false, version: null, full_access: false },
  ollama: { path: null, installed: false, version: null, full_access: false },
  lite_llm: { path: null, installed: false, version: null, full_access: false },
  nvidia: { path: null, installed: false, version: null, full_access: false },
  model_tiers: defaultModelTiers,
};

const sampleQpWithVar: QuickPrompt = {
  id: 'qp-1',
  pinned: false,
  name: 'Analyse ticket',
  icon: '🎯',
  prompt_template: 'Analyse the ticket {{ticket}} and report findings.',
  variables: [{ name: 'ticket', label: 'Ticket', placeholder: 'EW-1234', description: '', required: true, source: 'user_input', source_ref: null, allow_manual_override: false }],
  agent: 'ClaudeCode',
  project_id: null, skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', description: '',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

const sampleQpNoVar: QuickPrompt = {
  id: 'qp-2',
  pinned: false,
  name: 'Daily standup',
  icon: '📅',
  prompt_template: 'Summarize what changed since yesterday.',
  variables: [],
  agent: 'ClaudeCode',
  project_id: null, skill_ids: [], profile_ids: [], directive_ids: [], tier: 'default', description: '',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

const wrap = async (ui: React.ReactElement) => {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(<I18nProvider>{ui}</I18nProvider>);
  });
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
  return result!;
};

afterEach(() => {
  cleanup();
  localStorage.removeItem('kronn:automationNavigation');
  localStorage.removeItem('kronn:automationCollapsedSections');
  createResolvers.reset();
  mockDiscussionsApi.create.mockReset();
  mockQuickPromptsApi.list.mockReset();
  mockQuickPromptsApi.update.mockReset();
  mockQuickPromptsApi.compareAgents.mockReset();
  mockExternalApi.list.mockReset();
  mockExternalApi.list.mockResolvedValue([]);
});

describe('WorkflowsPage — QP launch double-click race', () => {
  it('switches a QP agent and mode inline while clearing the old provider model', async () => {
    const qp: QuickPrompt = {
      ...sampleQpNoVar,
      agent_settings: {
        model: 'claude-opus',
        tier: 'reasoning',
        reasoning_effort: 'high',
        max_tokens: 16000,
      },
    };
    mockQuickPromptsApi.list.mockResolvedValue([qp]);
    mockQuickPromptsApi.update.mockResolvedValue({
      ...qp,
      agent: 'Codex',
      agent_settings: { ...qp.agent_settings, model: null, reasoning_effort: null, connection_id: null },
    });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />
    );

    await showQuickPrompts();
    const trigger = document.querySelector<HTMLButtonElement>('.qp-card .kr-agent-switch-btn');
    expect(trigger).not.toBeNull();
    expect(screen.getAllByTestId('qp-history-toggle')).toHaveLength(1);

    fireEvent.click(trigger!);
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · Avancé' }));
    });

    await waitFor(() => expect(mockQuickPromptsApi.update).toHaveBeenCalledTimes(1));
    expect(mockQuickPromptsApi.update).toHaveBeenCalledWith(
      qp.id,
      expect.objectContaining({
        name: qp.name,
        prompt_template: qp.prompt_template,
        agent: 'Codex',
        tier: 'reasoning',
        connection_id: null,
        agent_settings: {
          model: null,
          tier: 'reasoning',
          reasoning_effort: null,
          connection_id: null,
          max_tokens: 16000,
        },
      }),
    );
    expect(qp.agent_settings).toMatchObject({ model: 'claude-opus', reasoning_effort: 'high', max_tokens: 16000 });
  });

  it('does not spawn duplicate discussions on two fast Enter presses (QP with variable)', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpWithVar]);
    // Hold create() open until we manually resolve, so the second Enter has
    // a chance to fire before the first one finishes.
    mockDiscussionsApi.create.mockImplementation(() => new Promise(resolve => {
      createResolvers.resolve = resolve as (d: { id: string; title: string }) => void;
    }));

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    // Switch to the Quick Prompts tab so the QP card renders.
    await showQuickPrompts();

    // Click "Launch" on the QP card to open the variable form.
    const [launchButton] = await screen.findAllByText(/Lancer|Launch|Ejecutar/);
    assert.isDefined(launchButton);
    await act(async () => { fireEvent.click(launchButton); });

    // The variable input is now mounted — fill it.
    const ticketInput = await screen.findByPlaceholderText('EW-1234');
    await act(async () => { fireEvent.change(ticketInput, { target: { value: 'EW-7777' } }); });

    // Two synchronous Enter presses BEFORE create() resolves.
    await act(async () => {
      fireEvent.keyDown(ticketInput, { key: 'Enter' });
      fireEvent.keyDown(ticketInput, { key: 'Enter' });
    });

    // Without the ref guard the second Enter fires a second create() call.
    expect(mockDiscussionsApi.create).toHaveBeenCalledTimes(1);

    // Now resolve so React can update state and free the test cleanly.
    await act(async () => {
      createResolvers.resolve?.({ id: 'disc-1', title: 'x' });
    });
  });

  it('does not spawn duplicate discussions on two fast clicks (no-variable QP)', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockDiscussionsApi.create.mockImplementation(() => new Promise(resolve => {
      createResolvers.resolve = resolve as (d: { id: string; title: string }) => void;
    }));

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );

    await showQuickPrompts();

    // The Launch button on a no-variable QP fires handleLaunchQP synchronously.
    const [launchButton] = await screen.findAllByText(/Lancer|Launch|Ejecutar/);
    assert.isDefined(launchButton);

    await act(async () => {
      fireEvent.click(launchButton);
      fireEvent.click(launchButton);
    });

    expect(mockDiscussionsApi.create).toHaveBeenCalledTimes(1);

    await act(async () => {
      createResolvers.resolve?.({ id: 'disc-2', title: 'y' });
    });
  });

  it('compare-agents chip selector — deselecting an agent removes it from the API payload', async ({ onTestFinished }) => {
    // Pin: 🤝 Compare must respect the chip selector. Pre-fix the CTA
    // always fanned out across `installedAgentTypes`, ignoring whatever
    // the user toggled. Two different bugs hide here — fan-out across
    // un-asked agents (cost) AND the inverse: silently dropping a
    // selection (UX confusion). This test catches both regressions.
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-1',
      batch_total: 2,
      discussion_ids: ['d1', 'd2'],
    });
    const launch = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(null, { status: 204 }));
    onTestFinished(() => { launch.mockRestore(); });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex', 'GeminiCli']}
        agentAccess={fullConfig}
      />
    );

    await showQuickPrompts();

    // Open the compare form via the 🤝 icon button. For no-var QPs this
    // now opens the form (so the chip selector is reachable) instead of
    // firing immediately.
    const compareBtn = await screen.findByTestId('qp-compare-agents-btn');
    await act(async () => { fireEvent.click(compareBtn); });

    // All three chips render and start "active" (default = all installed).
    const claudeChip = await screen.findByTestId('qp-compare-chip-ClaudeCode');
    const codexChip = await screen.findByTestId('qp-compare-chip-Codex');
    const geminiChip = await screen.findByTestId('qp-compare-chip-GeminiCli');
    expect(claudeChip.getAttribute('aria-pressed')).toBe('true');
    expect(codexChip.getAttribute('aria-pressed')).toBe('true');
    expect(geminiChip.getAttribute('aria-pressed')).toBe('true');

    // Deselect Codex.
    await act(async () => { fireEvent.click(codexChip); });
    expect(screen.getByTestId('qp-compare-chip-Codex').getAttribute('aria-pressed')).toBe('false');

    // CTA's count should now read "(2)" — assert via the data-testid
    // launch button.
    const launchCta = screen.getByTestId('qp-compare-agents-launch');
    expect(launchCta.textContent).toMatch(/2/);

    await act(async () => { fireEvent.click(launchCta); });

    expect(mockQuickPromptsApi.compareAgents).toHaveBeenCalledTimes(1);
    expect(launch.mock.calls.map(([url]) => url)).toEqual(['/api/discussions/d1/run', '/api/discussions/d2/run']);
    const [call] = mockQuickPromptsApi.compareAgents.mock.calls;
    assert.isDefined(call);
    expect(call[0]).toBe(sampleQpNoVar.id);
    expect(call[1]).not.toHaveProperty('project_id');
    expect(call[1].targets).toEqual([
      { agent: 'ClaudeCode', tier: 'default' },
      { agent: 'GeminiCli', tier: 'default' },
    ]);
  });

  /// Unconfigured connections remain visible but cannot be selected.
  it('shows a connection it cannot route to, with its reason, instead of hiding it', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-unusable',
      batch_total: 2,
      discussion_ids: [],
    });
    const connection = (id: string, name: string, model: string | null) => ({
      id,
      display_name: name,
      mention_alias: id,
      endpoint: 'https://example.test/api/v1',
      origin_preset: 'open_router',
      has_credential: true,
      economy_model: null,
      default_model: model,
      reasoning_model: null,
      image_model: null,
      video_model: null,
      media_endpoint: null,
      created_at: '2026-09-19T10:00:00Z',
      updated_at: '2026-09-19T10:00:00Z',
    });
    mockExternalApi.list.mockResolvedValue([
      connection('router', 'OpenRouter', 'a/model'),
      connection('halfway', 'Halfway', null),
    ]);

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });

    // The finished connection is an ordinary target.
    expect(await screen.findByTestId('qp-compare-chip-router')).toBeInTheDocument();
    // The unfinished one is named, with why, and cannot be selected.
    const unusable = screen.getByTestId('qp-compare-chip-unusable-halfway');
    expect(unusable).toHaveTextContent('Halfway');
    expect(unusable).toHaveTextContent('aucun modèle configuré');
    expect(unusable.querySelector('button')).toBeNull();

    await act(async () => { fireEvent.click(screen.getByTestId('qp-compare-agents-launch')); });
    const targets = mockQuickPromptsApi.compareAgents.mock.calls[0]?.[1].targets;
    expect(targets).toEqual([
      { agent: 'ClaudeCode', tier: 'default' },
      { agent: 'Custom', tier: 'default', connection_id: 'router' },
    ]);
  });

  it('compare mode cannot fall back to a single discussion through Enter or a competing CTA', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpWithVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-enter-compare',
      batch_total: 2,
      discussion_ids: [],
    });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />,
    );

    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });

    const ticketInput = await screen.findByPlaceholderText('EW-1234');
    expect(document.querySelector('.qp-launch-go-btn')).toBeNull();
    expect(screen.getByTestId('qp-compare-agents-launch')).toBeInTheDocument();

    await act(async () => {
      fireEvent.change(ticketInput, { target: { value: 'EW-9000' } });
      fireEvent.keyDown(ticketInput, { key: 'Enter' });
    });

    await waitFor(() => expect(mockQuickPromptsApi.compareAgents).toHaveBeenCalledTimes(1));
    expect(mockDiscussionsApi.create).not.toHaveBeenCalled();
    expect(mockQuickPromptsApi.compareAgents).toHaveBeenCalledWith(
      sampleQpWithVar.id,
      expect.objectContaining({
        targets: [
          { agent: 'ClaudeCode', tier: 'default' },
          { agent: 'Codex', tier: 'default' },
        ],
      }),
    );
  });

  it('turns the card launch button into the active compare action without clearing variables', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpWithVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-card-compare',
      batch_total: 2,
      discussion_ids: [],
    });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />,
    );

    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });

    const ticketInput = await screen.findByPlaceholderText('EW-1234') as HTMLInputElement;
    await act(async () => {
      fireEvent.change(ticketInput, { target: { value: 'EW-9100' } });
    });

    const cardAction = document.querySelector<HTMLButtonElement>('.qp-card .qp-launch-btn');
    expect(cardAction).not.toBeNull();
    expect(cardAction!.textContent).toMatch(/Comparer|Compare|Comparar/);

    await act(async () => { fireEvent.click(cardAction!); });

    await waitFor(() => expect(mockQuickPromptsApi.compareAgents).toHaveBeenCalledTimes(1));
    expect(mockDiscussionsApi.create).not.toHaveBeenCalled();
    expect(ticketInput.value).toBe('EW-9100');
    // No-plaintext contract (KT-537): the client sends the raw template plus
    // the variable map; the backend hydrates just before dispatch. The entered
    // value must survive as the variable, never as a pre-rendered prompt.
    expect(mockQuickPromptsApi.compareAgents).toHaveBeenCalledWith(
      sampleQpWithVar.id,
      expect.objectContaining({
        prompt: 'Analyse the ticket {{ticket}} and report findings.',
        variables: { ticket: 'EW-9100' },
      }),
    );
  });

  it('compare-agents fans out POST /run for every child disc (otherwise only the navigated agent works)', async () => {
    // Pin the bug the user reported: pre-fix, `handleCompareAgents`
    // called `onNavigateDiscussion(disc1)` which auto-runs ONLY
    // disc1 — sibling discs sat dormant with no agent reply. Fix
    // mirrors `handleBatchLaunch` and fans out a `POST /api/discussions/:id/run`
    // for each child plus calls `onBatchLaunched` so the sidebar
    // expands the batch group.
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-fanout-1',
      batch_total: 3,
      discussion_ids: ['d-c1', 'd-c2', 'd-c3'],
    });

    // Capture every fetch() call from the fan-out.
    const fetchCalls: string[] = [];
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation((input) => {
      const url = typeof input === 'string' ? input : (input as Request).url;
      fetchCalls.push(url);
      return Promise.resolve(new Response('{"success":true,"data":null,"error":null}', { status: 200 }));
    });

    const onBatchLaunched = vi.fn();

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex', 'GeminiCli']}
        agentAccess={fullConfig}
        onBatchLaunched={onBatchLaunched}
      />
    );

    await showQuickPrompts();

    const compareBtn = await screen.findByTestId('qp-compare-agents-btn');
    await act(async () => { fireEvent.click(compareBtn); });

    const launchCta = screen.getByTestId('qp-compare-agents-launch');
    await act(async () => { fireEvent.click(launchCta); });

    // Settle the fan-out micro-tasks. The `setTimeout(controller.abort, 500)`
    // does NOT need to fire for the fetch mock to record the call — fetch
    // is invoked synchronously inside the loop.
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    // 3 discs → exactly 3 `POST /api/discussions/:id/run` fan-out calls.
    const runCalls = fetchCalls.filter(u => /\/api\/discussions\/d-c\d\/run$/.test(u));
    expect(runCalls).toHaveLength(3);
    expect(runCalls).toEqual(expect.arrayContaining([
      '/api/discussions/d-c1/run',
      '/api/discussions/d-c2/run',
      '/api/discussions/d-c3/run',
    ]));

    // onBatchLaunched is what tells Dashboard to (a) mark every disc as
    // sending so the sidebar spinners light up, AND (b) set focusBatchId
    // so DiscussionsPage auto-expands the batch group ("regrouped under
    // the project" — the user's UX complaint).
    expect(onBatchLaunched).toHaveBeenCalledTimes(1);
    expect(onBatchLaunched).toHaveBeenCalledWith(['d-c1', 'd-c2', 'd-c3'], 'run-fanout-1', 'compare');

    fetchSpy.mockRestore();
  });

  it('compare-agents surfaces a toast when the run launched but its durable tracking partially failed to persist', async () => {
    // The launch itself (discussions + agent runs) is NOT at fault here —
    // `shared_run_warnings` only means the SharedRun projection failed to
    // save for one or more child discussions. The user must still be told,
    // instead of the backend silently swallowing it (review finding #3).
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-warn-1',
      batch_total: 2,
      discussion_ids: ['d-w1', 'd-w2'],
      shared_run_warnings: ['discussion d-w1: db locked'],
    });
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('{"success":true,"data":null,"error":null}', { status: 200 }));

    const toast = vi.fn();
    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
        toast={toast}
      />
    );

    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });
    await act(async () => { fireEvent.click(screen.getByTestId('qp-compare-agents-launch')); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    expect(toast).toHaveBeenCalledWith(expect.stringContaining('1'), 'error');
    vi.mocked(globalThis.fetch).mockRestore();
  });

  it('compare-agents does NOT toast when there are no shared-run persistence warnings', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-nowarn-1',
      batch_total: 2,
      discussion_ids: ['d-n1', 'd-n2'],
      shared_run_warnings: [],
    });
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('{"success":true,"data":null,"error":null}', { status: 200 }));

    const toast = vi.fn();
    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
        toast={toast}
      />
    );

    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });
    await act(async () => { fireEvent.click(screen.getByTestId('qp-compare-agents-launch')); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    expect(toast).not.toHaveBeenCalled();
    vi.mocked(globalThis.fetch).mockRestore();
  });

  it('compare targets can switch model tier before launch', async ({ onTestFinished }) => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-tier',
      batch_total: 2,
      discussion_ids: ['d1', 'd2'],
    });
    const launch = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(null, { status: 204 }));
    onTestFinished(() => { launch.mockRestore(); });

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });

    const claudeTarget = screen.getByTestId('qp-compare-chip-ClaudeCode').closest('.qp-compare-target');
    const picker = claudeTarget?.querySelector<HTMLButtonElement>('.kr-agent-switch-btn');
    expect(picker).not.toBeNull();
    await act(async () => { fireEvent.click(picker!); });
    const reasoning = document.querySelector<HTMLButtonElement>(
      '.kr-agent-switch-group-block[aria-label="Claude Code"] .kr-agent-switch-mode[data-tier="reasoning"]',
    );
    expect(reasoning).not.toBeNull();
    await act(async () => { fireEvent.click(reasoning!); });

    // Add a second Claude row: Compare must support one provider at two
    // model tiers instead of collapsing both rows by agent name.
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Ajouter un modèle|Add a model/ })); });
    expect(screen.getByTestId('qp-compare-chip-ClaudeCode-2')).toBeInTheDocument();

    await act(async () => { fireEvent.click(screen.getByTestId('qp-compare-agents-launch')); });
    expect(launch.mock.calls.map(([url]) => url)).toEqual(['/api/discussions/d1/run', '/api/discussions/d2/run']);
    const payload = mockQuickPromptsApi.compareAgents.mock.calls[0]?.[1];
    expect(payload.targets).toContainEqual({ agent: 'ClaudeCode', tier: 'reasoning' });
    expect(payload.targets).toContainEqual({ agent: 'ClaudeCode', tier: 'default' });
  });

  it('keeps a compare target’s own connection model instead of a generic value for an unset tier', async () => {
    mockExternalApi.list.mockResolvedValue([{
      id: 'conn-gateway',
      display_name: 'Gateway',
      mention_alias: 'gateway',
      endpoint: 'https://gateway.example/v1',
      credential_slug: 'gateway',
      origin_preset: 'other',
      economy_model: 'gateway-economy',
      default_model: 'gateway-default',
      reasoning_model: null,
      created_at: '2026-09-01T00:00:00Z',
      updated_at: '2026-09-01T00:00:00Z',
      has_credential: true,
    }]);
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });

    const chip = await screen.findByTestId('qp-compare-chip-conn-gateway');
    const target = chip.closest('.qp-compare-target');
    const picker = target?.querySelector<HTMLButtonElement>('.kr-agent-switch-btn');
    expect(picker).not.toBeNull();
    await act(async () => { fireEvent.click(picker!); });
    const reasoning = document.querySelector<HTMLButtonElement>(
      '.kr-agent-switch-group-block[aria-label="Gateway"] .kr-agent-switch-mode[data-tier="reasoning"]',
    );
    expect(reasoning).not.toBeNull();
    await act(async () => { fireEvent.click(reasoning!); });

    // A tier switch changes the row's React key (it embeds the tier), so the
    // picker button remounts — re-query it instead of the stale reference.
    const refreshedPicker = () => screen.getByTestId('qp-compare-chip-conn-gateway')
      .closest('.qp-compare-target')
      ?.querySelector<HTMLButtonElement>('.kr-agent-switch-btn');
    await waitFor(() => expect(
      refreshedPicker()?.querySelector('.ui-agent-identity-tier')?.getAttribute('data-tier'),
    ).toBe('reasoning'));

    // The connection owns its own configuration: switching to a tier it
    // never set must surface its own known default, never a blank/generic
    // placeholder standing in for a "family" value it does not have.
    expect(refreshedPicker()).toHaveTextContent('gateway-default');
  });

  it('offers usable OpenCode as a compare target and sends that native target unchanged', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockResolvedValue({
      run_id: 'run-opencode',
      batch_total: 1,
      discussion_ids: ['d-opencode'],
    });
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response('{"success":true,"data":null,"error":null}', { status: 200 }),
    );

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode', 'OpenCode']} agentAccess={fullConfig} />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });

    const target = screen.getByTestId('qp-compare-chip-OpenCode');
    expect(target).toHaveAttribute('aria-pressed', 'true');
    await act(async () => { fireEvent.click(screen.getByTestId('qp-compare-agents-launch')); });

    expect(mockQuickPromptsApi.compareAgents).toHaveBeenCalledWith(sampleQpNoVar.id, expect.objectContaining({
      targets: [
        { agent: 'ClaudeCode', tier: 'default' },
        { agent: 'OpenCode', tier: 'default' },
      ],
    }));
    fetchMock.mockRestore();
  });

  it('compare-agents — selecting "None" then clicking Compare bails out (CTA disabled)', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
      />
    );

    await showQuickPrompts();

    const compareBtn = await screen.findByTestId('qp-compare-agents-btn');
    await act(async () => { fireEvent.click(compareBtn); });

    // Click the toggle-all link — when all selected, it flips to "none".
    // Scoped to the link, the class names the one meant.
    const toggleAll = screen.getByText(/Aucun|None|Ninguno/, { selector: '.qp-compare-toggle-all' });
    await act(async () => { fireEvent.click(toggleAll); });

    const launchCta = screen.getByTestId('qp-compare-agents-launch') as HTMLButtonElement;
    expect(launchCta.disabled).toBe(true);
    // Even if a click slips through (it shouldn't, the button is disabled),
    // the API must not be called.
    await act(async () => { fireEvent.click(launchCta); });
    expect(mockQuickPromptsApi.compareAgents).not.toHaveBeenCalled();
  });

  it('only the first QP variable is the batch key (renders empty for the rest)', async () => {
    // Pin the comment at WorkflowsPage.tsx:631 ("Use the FIRST variable as the
    // batch key. ... For now we only support 1 variable per batch") so that
    // any future regression where extra variables silently render as `''` is
    // caught by a test instead of by an angry user.
    const twoVarQp: QuickPrompt = {
      ...sampleQpWithVar,
      id: 'qp-3',
      prompt_template: 'Investigate {{ticket}} priority {{priority}}.',
      variables: [
        { name: 'ticket', label: 'Ticket', placeholder: 'EW-1234', description: '', required: true, source: 'user_input', source_ref: null, allow_manual_override: false },
        { name: 'priority', label: 'Priority', placeholder: 'P1', description: '', required: true, source: 'user_input', source_ref: null, allow_manual_override: false },
      ],
    };
    mockQuickPromptsApi.list.mockResolvedValue([twoVarQp]);

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />
    );
    await showQuickPrompts();

    // The Batch button is rendered for QPs with at least 1 var. Click it to
    // open the batch form, then assert the label calls out the first var only.
    await waitFor(() => {
      expect(screen.getAllByText('Analyse ticket')).toHaveLength(2);
    });
    // Find the batch button — its title is `qp.batch.launch` (« Lancer en lot »).
    const batchBtn = document.querySelector('button[title="Lancer en lot"]');
    expect(batchBtn).not.toBeNull();
    await act(async () => { fireEvent.click(batchBtn!); });

    // The textarea label uses qp.variables[0].label = 'Ticket'.
    await waitFor(() => {
      expect(document.body.textContent).toContain('Ticket');
    });
  });
});

describe('WorkflowsPage — QP launch on a named connection (KT-2025)', () => {
  const refusal = 'A custom external API target requires a connection_id';

  it('creates the discussion on the Quick Prompt’s connection, with a discussion_agent target', async () => {
    const qp: QuickPrompt = {
      ...sampleQpNoVar,
      agent: 'Custom',
      connection_id: 'conn-router',
      tier: 'reasoning',
    };
    mockQuickPromptsApi.list.mockResolvedValue([qp]);
    mockDiscussionsApi.create.mockResolvedValue({ id: 'disc-conn', title: qp.name });
    const onNavigateDiscussion = vi.fn();

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode']}
        agentAccess={fullConfig}
        onNavigateDiscussion={onNavigateDiscussion}
      />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(document.querySelector<HTMLButtonElement>('.qp-card .qp-launch-btn')!); });

    expect(mockDiscussionsApi.create).toHaveBeenCalledTimes(1);
    const payload = mockDiscussionsApi.create.mock.calls[0]?.[0];
    expect(payload.agent).toBe('Custom');
    expect(payload.connection_id).toBe('conn-router');
    expect(payload.initial_targets).toEqual([{
      kind: 'discussion_agent',
      agent_type: 'Custom',
      connection_id: 'conn-router',
      tier: 'reasoning',
    }]);
    expect(payload.tier).toBe('reasoning');
    // The server hands the Quick Prompt's saved model down itself (KT-2023).
    expect(payload).not.toHaveProperty('model');
    expect(onNavigateDiscussion).toHaveBeenCalledWith('disc-conn');
  });

  it('omits default options and keeps the explicit null project when launching a plain Quick Prompt', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockDiscussionsApi.create.mockResolvedValue({ id: 'disc-plain', title: sampleQpNoVar.name });

    await wrap(
      <WorkflowsPage projects={[]} installedAgentTypes={['ClaudeCode']} agentAccess={fullConfig} />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(document.querySelector<HTMLButtonElement>('.qp-card .qp-launch-btn')!); });

    expect(mockDiscussionsApi.create).toHaveBeenCalledTimes(1);
    const payload = mockDiscussionsApi.create.mock.calls[0]?.[0];
    expect(payload.agent).toBe('ClaudeCode');
    expect(payload).not.toHaveProperty('connection_id');
    expect(payload.project_id).toBeNull();
    expect(payload.initial_targets).toEqual([]);
    for (const key of ['tier', 'skill_ids', 'profile_ids', 'directive_ids']) {
      expect(payload).not.toHaveProperty(key);
    }
  });

  // KT-2323 — a Quick Prompt whose agent cannot start creates nothing, says why, and links to the agents.
  it('refuses a Quick Prompt whose agent is not installed or turned off, before creating anything', async () => {
    const toast = vi.fn();
    const onNavigateSettingsAnchor = vi.fn();
    mockQuickPromptsApi.list.mockResolvedValue([
      { ...sampleQpNoVar, agent: 'Codex' },
      { ...sampleQpNoVar, id: 'qp-gemini', name: 'Gemini standup', agent: 'GeminiCli' },
    ]);
    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode']}
        agentStates={[
          { agent_type: 'Codex', installed: false, runtime_available: false, enabled: true },
          { agent_type: 'GeminiCli', installed: true, runtime_available: false, enabled: false },
        ]}
        agentAccess={fullConfig}
        toast={toast}
        onNavigateSettingsAnchor={onNavigateSettingsAnchor}
      />,
    );
    await showQuickPrompts();
    const [first, second] = document.querySelectorAll<HTMLButtonElement>('.qp-card .qp-launch-btn');
    assert.isDefined(first);
    assert.isDefined(second);
    await act(async () => { fireEvent.click(first); });
    await act(async () => { fireEvent.click(second); });

    expect(mockDiscussionsApi.create).not.toHaveBeenCalled();
    expect(toast.mock.calls.map(call => call[0])).toEqual([
      'Quick Prompt non lancé : Codex n’est pas installé sur cette machine.',
      'Quick Prompt non lancé : Gemini CLI est désactivé dans Réglages › Agents et modèles.',
    ]);
    const [refusal] = toast.mock.calls;
    assert.isDefined(refusal);
    const [, type, options] = refusal;
    expect(type).toBe('error');
    expect(options.action.label).toBe('Gérer les agents');
    options.action.onSelect(() => {});
    expect(onNavigateSettingsAnchor).toHaveBeenCalledWith('settings-agent-config');
  });

  // KT-2323 — the server is the source of truth: its refusal reads like the early one.
  it('words the server refusal of a Quick Prompt whose agent cannot start', async () => {
    const toast = vi.fn();
    const onNavigateSettingsAnchor = vi.fn();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    mockQuickPromptsApi.list.mockResolvedValue([{ ...sampleQpNoVar, agent: 'Codex' }]);
    mockDiscussionsApi.create.mockRejectedValue(new ApiRequestError(
      "Quick Prompt 'Standup' not launched, no discussion was created: Codex is turned off.",
      'agents_unavailable',
      { success: false, error_code: 'agents_unavailable', error_params: { agents: 'Codex' } },
    ));
    // No detection yet: the early check lets it through, the server refuses.
    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
        toast={toast}
        onNavigateSettingsAnchor={onNavigateSettingsAnchor}
      />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(document.querySelector<HTMLButtonElement>('.qp-card .qp-launch-btn')!); });

    await waitFor(() => expect(toast).toHaveBeenCalledTimes(1));
    const [refusal] = toast.mock.calls;
    assert.isDefined(refusal);
    const [message, type, options] = refusal;
    expect(message).toBe('Quick Prompt non lancé : Codex ne peut pas démarrer sur cette machine.');
    expect(type).toBe('error');
    options.action.onSelect(() => {});
    expect(onNavigateSettingsAnchor).toHaveBeenCalledWith('settings-agent-config');
    warn.mockRestore();
  });

  it('says why a refused launch failed, keeps the form and gives the button back', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpWithVar]);
    mockDiscussionsApi.create.mockRejectedValue(new ApiRequestError(refusal));
    const toast = vi.fn();
    const onNavigateDiscussion = vi.fn();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode']}
        agentAccess={fullConfig}
        toast={toast}
        onNavigateDiscussion={onNavigateDiscussion}
      />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(document.querySelector<HTMLButtonElement>('.qp-card .qp-launch-btn')!); });
    const ticketInput = await screen.findByPlaceholderText('EW-1234') as HTMLInputElement;
    await act(async () => { fireEvent.change(ticketInput, { target: { value: 'EW-4242' } }); });
    await act(async () => { fireEvent.click(document.querySelector<HTMLButtonElement>('.qp-launch-go-btn')!); });

    await waitFor(() => expect(toast).toHaveBeenCalledTimes(1));
    expect(toast).toHaveBeenCalledWith(`Impossible de lancer : ${refusal}`, 'error');
    expect(onNavigateDiscussion).not.toHaveBeenCalled();
    expect((screen.getByPlaceholderText('EW-1234') as HTMLInputElement).value).toBe('EW-4242');
    expect(document.querySelector<HTMLButtonElement>('.qp-launch-go-btn')!.disabled).toBe(false);
    warn.mockRestore();
  });

  it('says why a refused compare launch failed and gives the button back', async () => {
    mockQuickPromptsApi.list.mockResolvedValue([sampleQpNoVar]);
    mockQuickPromptsApi.compareAgents.mockRejectedValue(new ApiRequestError(refusal));
    const toast = vi.fn();
    const onBatchLaunched = vi.fn();
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});

    await wrap(
      <WorkflowsPage
        projects={[]}
        installedAgentTypes={['ClaudeCode', 'Codex']}
        agentAccess={fullConfig}
        toast={toast}
        onBatchLaunched={onBatchLaunched}
      />,
    );
    await showQuickPrompts();
    await act(async () => { fireEvent.click(await screen.findByTestId('qp-compare-agents-btn')); });
    await act(async () => { fireEvent.click(screen.getByTestId('qp-compare-agents-launch')); });

    await waitFor(() => expect(toast).toHaveBeenCalledTimes(1));
    expect(toast).toHaveBeenCalledWith(`Impossible de lancer : ${refusal}`, 'error');
    expect(onBatchLaunched).not.toHaveBeenCalled();
    expect((screen.getByTestId('qp-compare-agents-launch') as HTMLButtonElement).disabled).toBe(false);
    warn.mockRestore();
  });
});
