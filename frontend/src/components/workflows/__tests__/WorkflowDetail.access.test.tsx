// KT-2103 — the workflow's trust row is the « Accès » setting: one label, the
// same control as a room's, reading the workflow's level.
import { describe, it, expect, vi, afterEach } from 'vitest';
import { render, screen, cleanup, within, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';

vi.mock('../../../lib/api', () => buildApiMock({
  workflows: { listBatchRunSummaries: vi.fn().mockResolvedValue([]) },
  trust: {
    get: vi.fn().mockResolvedValue({
      setting: { scope: 'workflow', scope_id: 'wf-1', grants: true },
      effective: { level: 'standard', source: 'instance', explicit: false },
    }),
  },
}));

import { WorkflowDetail } from '../WorkflowDetail';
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

afterEach(() => cleanup());

describe('WorkflowDetail — Accès', () => {
  it('labels the row « Accès » and renders the access control for this workflow', async () => {
    render(
      <WorkflowDetail
        workflow={workflow}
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
    const row = screen.getByTestId('wf-trust');
    expect(within(row).getByText('access.title')).toBeInTheDocument();
    expect(within(row).queryByText('trust.title')).toBeNull();
    const control = await within(row).findByTestId('access-control-workflow');
    expect(within(control).getByTestId('access-origin').textContent).toBe('access.origin.inherited.instance');
    expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
    // One control, no separate badge.
    expect(screen.queryByTestId('trust-badge-workflow')).toBeNull();
  });
});

/** The workflow's access, with Claude Code at `level` (an exception). */
const accessWith = (level: TrustLevel): TrustScopeView => ({
  setting: { scope: 'workflow', scope_id: 'wf-1', grants: true },
  effective: { level: 'standard', source: 'instance', explicit: false },
  agents: [{
    agent: 'ClaudeCode', level, source: 'workflow', source_id: 'wf-1', exception: true, migrated: false, reach_level: 'standard', grants: true,
  }],
  instance_level_explicit: false,
  migration_rows: [],
});

const claudeStep = {
  name: 'analyse', step_type: { type: 'Agent' }, agent: 'ClaudeCode', prompt_template: 'go',
  mode: { type: 'Normal' }, output_format: { type: 'FreeText' }, mcp_config_ids: [], on_result: [],
} as unknown as WorkflowStep;

const renderWithStep = () => render(
  <WorkflowDetail
    workflow={{ ...workflow, steps: [claudeStep] } as Workflow}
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

describe('WorkflowDetail — a Claude Code step below Accès complet', () => {
  afterEach(() => vi.mocked(trustApi.get).mockReset());

  it('warns that the step runs confined, from the workflow access', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(accessWith('trusted'));
    renderWithStep();
    expect(await screen.findByText('config.restrictedStep')).toBeInTheDocument();
    expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1');
  });

  it('says nothing once Claude Code is at Accès complet in this workflow', async () => {
    vi.mocked(trustApi.get).mockResolvedValue(accessWith('full'));
    renderWithStep();
    await waitFor(() => expect(trustApi.get).toHaveBeenCalledWith('workflow', 'wf-1'));
    await screen.findByTestId('access-control-workflow');
    expect(screen.queryByText('config.restrictedStep')).toBeNull();
  });
});
