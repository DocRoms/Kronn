// KT-2323 — a step whose agent is not installed or turned off is flagged on the
// step and in the summary, with a way to the agents; saving stays open.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, within } from '@testing-library/react';
import type { ComponentProps } from 'react';
import { buildApiMock } from '../../../test/apiMock';
import type { Project, Workflow, WorkflowStep } from '../../../types/generated';

vi.mock('../../../lib/api', () => buildApiMock());

vi.mock('../../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join(',')}` : key,
    locale: 'fr',
    setLocale: () => {},
  }),
}));

import { WorkflowWizard } from '../WorkflowWizard';

const project: Project = {
  id: 'proj-1',
  name: 'ProjectAlpha',
  path: '/tmp/alpha',
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'None' as Project['audit_status'],
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
};

const step = (over: Partial<WorkflowStep> = {}): WorkflowStep => ({
  id: '11111111-1111-4111-8111-111111111111',
  name: 'step-1',
  step_type: { type: 'Agent' },
  description: null,
  agent: 'Codex',
  prompt_template: 'do the thing',
  mode: { type: 'Normal' },
  output_format: { type: 'Structured' },
  ...over,
});

const workflow = (steps: WorkflowStep[]): Workflow => ({
  id: 'wf-1',
  name: 'ExistingWorkflow',
  project_id: 'proj-1',
  trigger: { type: 'Cron', schedule: '*/5 * * * *' },
  steps,
  actions: [],
  enabled: true,
  created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
} as unknown as Workflow);

const onNavigateSettingsAnchor = vi.fn();
const props: ComponentProps<typeof WorkflowWizard> = {
  projects: [project],
  onDone: vi.fn(),
  onCancel: vi.fn(),
  installedAgentTypes: ['ClaudeCode'],
  agentStates: [
    { agent_type: 'ClaudeCode', installed: true, runtime_available: false, enabled: true },
    { agent_type: 'Codex', installed: false, runtime_available: false, enabled: true },
  ],
  onNavigateSettingsAnchor,
};

beforeEach(() => {
  vi.stubGlobal('confirm', vi.fn(() => true));
  onNavigateSettingsAnchor.mockReset();
});
afterEach(cleanup);

describe('a step whose agent cannot start', () => {
  it('is flagged on the step, with a link to the agents', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow([step(), step({ id: '22222222-2222-4222-8222-222222222222', name: 'Analyse', agent: 'ClaudeCode' })])} />);
    fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
    fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps

    const warning = screen.getByTestId('wf-wiz-agent-unavailable-0');
    expect(warning.textContent).toContain('agentLaunch.wizardStep:agentLaunch.notInstalled:Codex');
    fireEvent.click(within(warning).getByText('agentLaunch.manage'));
    expect(onNavigateSettingsAnchor).toHaveBeenCalledWith('settings-agent-config');
    expect(screen.queryByTestId('wf-wiz-agent-unavailable-1')).toBeNull();
  });

  it('is listed in the summary by its position, and saving stays open', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow([step()])} />);
    for (let page = 0; page < 4; page += 1) fireEvent.click(screen.getByText('wiz.next'));

    const summary = screen.getByTestId('wf-wiz-summary-agents-unavailable');
    expect(summary.textContent).toContain('agentLaunch.wizardSummary:1');
    expect(summary.textContent).toContain('agentLaunch.stepLine:wiz.stepPosition:1,agentLaunch.notInstalled:Codex');
    expect((screen.getByText('wiz.save').closest('button') as HTMLButtonElement).disabled).toBe(false);
  });

  it('is not flagged when its agent can start', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow([step({ agent: 'ClaudeCode' })])} />);
    for (let page = 0; page < 4; page += 1) fireEvent.click(screen.getByText('wiz.next'));
    expect(screen.queryByTestId('wf-wiz-summary-agents-unavailable')).toBeNull();
  });
});
