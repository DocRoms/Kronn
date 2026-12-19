// KT-2339 — a SubWorkflow foreach reads its items in the run's git worktree:
// the wizard says so while the workflow does not require isolation, and one
// click requires it.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import type { ComponentProps } from 'react';
import { buildApiMock } from '../../../test/apiMock';
import type { Workflow, WorkflowStep } from '../../../types/generated';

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

const fanOut = (foreach: string | null): WorkflowStep => ({
  id: '11111111-1111-4111-8111-111111111111',
  name: 'review_each',
  step_type: { type: 'SubWorkflow' },
  description: null,
  agent: 'ClaudeCode',
  prompt_template: '',
  mode: { type: 'Normal' },
  output_format: { type: 'Structured' },
  sub_workflow_id: 'wf-child',
  sub_workflow_foreach_file: foreach,
} as unknown as WorkflowStep);

const workflow = (
  step: WorkflowStep,
  isolated: boolean,
  { project = 'p1', trigger = { type: 'Cron', schedule: '0 3 * * *' } }: { project?: string | null; trigger?: unknown } = {},
): Workflow => ({
  id: 'wf-1',
  name: 'Nightly fan-out',
  project_id: project,
  trigger,
  steps: [step],
  actions: [],
  enabled: true,
  workspace_config: isolated ? { hooks: {}, require_isolation: true, main_tree_read_only: false, base_ref: null } : null,
  created_at: '2026-05-01T00:00:00Z',
  updated_at: '2026-05-01T00:00:00Z',
} as unknown as Workflow);

const props: ComponentProps<typeof WorkflowWizard> = {
  projects: [{ id: 'p1', name: 'Site', path: '/repos/site' } as unknown as ComponentProps<typeof WorkflowWizard>['projects'][number]],
  onDone: vi.fn(),
  onCancel: vi.fn(),
  installedAgentTypes: ['ClaudeCode'],
};

const toSteps = () => {
  fireEvent.click(screen.getByText('wiz.next')); // Infos → Trigger
  fireEvent.click(screen.getByText('wiz.next')); // Trigger → Steps
};

beforeEach(() => {
  vi.stubGlobal('confirm', vi.fn(() => true));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('a SubWorkflow foreach in the wizard (KT-2339)', () => {
  it('warns while the workflow runs in no worktree, and requires isolation in one click', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow(fanOut('.kronn/tasks.json'), false)} />);
    toSteps();
    const warning = screen.getByTestId('wf-foreach-isolation-warning');
    expect(warning).toHaveTextContent('wiz.foreachIsolationWarning');
    fireEvent.click(screen.getByText('wiz.requireIsolationAction', { selector: '[data-testid="wf-foreach-isolation-warning"] button' }));
    expect(screen.queryByTestId('wf-foreach-isolation-warning')).toBeNull();
  });

  it('says nothing when isolation is required or the step has no items file', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow(fanOut('.kronn/tasks.json'), true)} />);
    toSteps();
    expect(screen.queryByTestId('wf-foreach-isolation-warning')).toBeNull();
    cleanup();
    render(<WorkflowWizard {...props} editWorkflow={workflow(fanOut('  '), false)} />);
    toSteps();
    expect(screen.queryByTestId('wf-foreach-isolation-warning')).toBeNull();
  });

  // S1 — a Manual workflow runs in its caller's worktree, or is refused at launch.
  it('says nothing for a Manual workflow', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow(fanOut('.kronn/tasks.json'), false, { trigger: { type: 'Manual' } })} />);
    toSteps();
    expect(screen.queryByTestId('wf-foreach-isolation-warning')).toBeNull();
    expect(screen.queryByTestId('wf-foreach-project-warning')).toBeNull();
  });

  // S5 — without a project no run gets a worktree: the fix is a project, never isolation.
  it('asks for a project, not for isolation, when the workflow has none', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow(fanOut('.kronn/tasks.json'), true, { project: null })} />);
    toSteps();
    expect(screen.getByTestId('wf-foreach-project-warning')).toHaveTextContent('wiz.foreachProjectWarning');
    expect(screen.queryByTestId('wf-foreach-isolation-warning')).toBeNull();
    expect(screen.queryByText('wiz.requireIsolationAction', { selector: '[data-testid="wf-foreach-project-warning"] button' })).toBeNull();
  });

  // Round 3 (NIT) — the warning opens the project setting it asks for.
  it('opens the project setting from the project warning', () => {
    render(<WorkflowWizard {...props} editWorkflow={workflow(fanOut('.kronn/tasks.json'), true, { project: null })} />);
    toSteps();
    fireEvent.click(screen.getByText('wf.autoDisabled.attachProject', { selector: '[data-testid="wf-foreach-project-warning"] button' }));
    expect(screen.getByTestId('wf-project-field').contains(document.activeElement)).toBe(true);
    // Round 4 (NIT) — its list stays closed: open, it covers the hint below the field.
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('opens on the project setting when the editor is asked for it', () => {
    render(<WorkflowWizard {...props} initialSection="project" editWorkflow={workflow(fanOut('.kronn/tasks.json'), true, { project: null })} />);
    expect(screen.getByTestId('wf-project-field').contains(document.activeElement)).toBe(true);
    expect(screen.queryByRole('listbox')).toBeNull();
  });
});
