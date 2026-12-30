// KT-2103, KT-2185 — a workflow's « Accès » is a header chip that opens the
// same side panel as a room's: the level control, then the projects opened.
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, render, screen, cleanup, within, waitFor, fireEvent } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';

vi.mock('../../../lib/api', () => buildApiMock({
  workflows: { listBatchRunSummaries: vi.fn().mockResolvedValue([]) },
  trust: { get: vi.fn() },
}));

import { WorkflowDetail } from '../WorkflowDetail';
import { InContainerContext } from '../../../lib/hostContext';
import { trust as trustApi } from '../../../lib/api';
import type { TrustLevel, TrustScopeView, Workflow, WorkflowStep, WorkflowTrigger } from '../../../types/generated';

const workflow = {
  id: 'wf-1',
  name: 'Veille',
  project_id: null,
  trigger: { type: 'Manual' } as WorkflowTrigger,
  steps: [],
  actions: [],
  safety: { sandbox: false, max_files: null, max_lines: null, require_approval: false },
  workspace_config: null,
  concurrency_limit: null,
  enabled: true,
  created_at: '2026-10-01T00:00:00Z',
  updated_at: '2026-10-01T00:00:00Z',
} as unknown as Workflow;

/** Inherited workflow access, optionally with a Claude Code exception. */
const accessWith = (level?: TrustLevel): TrustScopeView => ({
  setting: { scope: 'workflow', scope_id: 'wf-1', grants: true },
  effective: { level: 'standard', source: 'instance', explicit: false },
  agents: level ? [{
    agent: 'ClaudeCode', level, source: 'workflow', source_id: 'wf-1', exception: true, migrated: false, reach_level: 'standard', grants: true,
  }] : [],
  instance_level_explicit: false,
  migration_rows: [],
});

beforeEach(() => {
  vi.mocked(trustApi.get).mockReset().mockResolvedValue(accessWith());
});
afterEach(() => cleanup());

const renderDetail = (wf: Workflow = workflow) => render(
  <WorkflowDetail
    workflow={wf}
    runs={[]}
    liveRun={null}
    onTrigger={vi.fn()}
    onRefresh={vi.fn()}
    onEdit={vi.fn()}
    onDeleteRun={vi.fn()}
    onDeleteAllRuns={vi.fn()}
    triggering={false}
  />,
);

describe('WorkflowDetail — Accès', () => {
  it('keeps the access out of the page until the header chip opens its panel', async () => {
    renderDetail();
    const chip = await screen.findByTestId('wf-access-chip');
    expect(chip.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByTestId('detail-panel-workflow')).toBeNull();
    expect(screen.queryByTestId('access-control-workflow')).toBeNull();
    expect(screen.queryByTestId('workflow-scope-editor')).toBeNull();

    fireEvent.click(chip);
    expect(chip.getAttribute('aria-expanded')).toBe('true');
    const panel = screen.getByTestId('detail-panel-workflow');
    expect(panel.id).toBe('detail-panel-workflow');
    expect(within(panel).getByTestId('access-panel').getAttribute('data-kind')).toBe('workflow');
    const control = await within(panel).findByTestId('access-control-workflow');
    expect(within(control).getByTestId('access-origin').textContent).toBe('access.origin.inherited.instance');
    expect(within(panel).getByTestId('workflow-scope-editor')).toBeInTheDocument();
    expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
    expect(screen.queryByTestId('trust-badge-workflow')).toBeNull();
  });

  it('KT-2327: « Détails » opens a panel titled « Détails », the access a section of it', async () => {
    renderDetail();
    const toggle = await screen.findByTestId('wf-details-btn');
    expect(toggle).toHaveTextContent('ui.detail.details');
    fireEvent.click(toggle);
    const panel = screen.getByTestId('detail-panel-workflow');
    expect(panel.querySelector('.side-panel-shell-view')).toHaveTextContent('ui.detail.details');
    const access = within(panel).getByTestId('access-panel');
    expect(within(access).getAllByRole('heading')[0]).toHaveTextContent('access.title');
    // The access chip opens that same panel.
    fireEvent.click(toggle);
    fireEvent.click(screen.getByTestId('wf-access-chip'));
    expect(screen.getByTestId('detail-panel-workflow').querySelector('.side-panel-shell-view')).toHaveTextContent('ui.detail.details');
  });

  it('closes the panel with the chip again or with Escape', async () => {
    renderDetail();
    const chip = await screen.findByTestId('wf-access-chip');
    fireEvent.click(chip);
    fireEvent.click(chip);
    expect(screen.queryByTestId('detail-panel-workflow')).toBeNull();
    fireEvent.click(chip);
    expect(screen.getByTestId('detail-panel-workflow')).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('detail-panel-workflow')).toBeNull();
    expect(chip.getAttribute('aria-expanded')).toBe('false');
  });
});

const claudeStep = {
  name: 'analyse', step_type: { type: 'Agent' }, agent: 'ClaudeCode', prompt_template: 'go',
  mode: { type: 'Normal' }, output_format: { type: 'FreeText' }, mcp_config_ids: [], on_result: [],
} as unknown as WorkflowStep;

const renderWithStep = () => renderDetail({ ...workflow, steps: [claudeStep] } as Workflow);

describe('WorkflowDetail — a Claude Code step below Accès complet', () => {
  it('warns that the step runs confined, from the workflow access', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(accessWith('trusted'));
    renderWithStep();
    expect(await screen.findByText('config.restrictedStep')).toBeInTheDocument();
    expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
  });

  // KT-2751 — the step edits its run's worktree: « cannot edit files » would be false.
  it('does not say an isolated step that may edit files cannot edit them', async () => {
    const step = { ...claudeStep, agent_settings: { edit_files: true } } as WorkflowStep;
    const none = { hooks: {}, require_isolation: false };
    for (const [config, isolated] of [
      [{ ...none, require_isolation: true }, true],
      [{ ...none, base_ref: 'release' }, true],
      [{ ...none, hooks: { before_run: 'echo ready' } }, true],
      [none, false],
      [null, false],
    ] as const) {
      vi.mocked(trustApi.get).mockResolvedValue(accessWith('trusted'));
      const { unmount } = renderDetail({ ...workflow, steps: [step], workspace_config: config } as unknown as Workflow);
      if (isolated) {
        await screen.findByTestId('wf-access-chip');
        await act(async () => {});
        expect(screen.queryByText('config.restrictedStep')).toBeNull();
      } else {
        expect(await screen.findByText('config.restrictedStep')).toBeInTheDocument();
      }
      unmount();
    }
  });

  // KT-2451 — a native agent below Accès complet is refused, never run confined.
  it('says Kronn does not launch a Gemini CLI step below Accès complet', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(accessWith('trusted'));
    renderDetail({ ...workflow, steps: [{ ...claudeStep, agent: 'GeminiCli' }] } as Workflow);
    expect((await screen.findByTestId('step-restricted')).textContent).toContain('access.restricted.nativeRefused');
    expect(screen.queryByText('config.restrictedStep')).toBeNull();
  });

  it('says nothing once Claude Code is at Accès complet in this workflow', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(accessWith('full'));
    renderWithStep();
    await waitFor(() => expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1'));
    await screen.findByTestId('wf-access-chip');
    expect(screen.queryByText('config.restrictedStep')).toBeNull();
  });
});

describe('WorkflowDetail — a Codex step under Docker', () => {
  const codexStep = { ...claudeStep, agent: 'Codex' } as WorkflowStep;
  const renderInContainer = () => render(
    <InContainerContext.Provider value>
      <WorkflowDetail
        workflow={{ ...workflow, steps: [codexStep] } as Workflow}
        runs={[]}
        liveRun={null}
        onTrigger={vi.fn()}
        onRefresh={vi.fn()}
        onEdit={vi.fn()}
        onDeleteRun={vi.fn()}
        onDeleteAllRuns={vi.fn()}
        triggering={false}
      />
    </InContainerContext.Provider>,
  );

  it('says Codex runs unconfined below Accès complet, never that it runs confined', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(accessWith('trusted'));
    renderInContainer();
    expect((await screen.findByTestId('step-codex-container')).textContent).toBe('access.restricted.codexContainerWorkflow');
    expect(screen.queryByText('config.restrictedStep')).toBeNull();
  });

  it('says nothing at Accès complet', async () => {
    vi.mocked(trustApi.get).mockResolvedValue({
      ...accessWith('full'),
      effective: { level: 'full', source: 'workflow', explicit: true },
    });
    renderInContainer();
    await waitFor(() => expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1'));
    await screen.findByTestId('wf-access-chip');
    expect(screen.queryByTestId('step-codex-container')).toBeNull();
  });
});
