// KT-1270 — a workflow's scope is shown on the launch card, suspended once the
// workflow changed, and saving it is the human's validation. KT-2185: the
// editor lives in the « Accès » panel, opened from the header chip.
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import type { Project, WorkflowScope } from '../../types/generated';

const api = vi.hoisted(() => ({ scope: vi.fn(), setScope: vi.fn(), revokeScope: vi.fn() }));
vi.mock('../../lib/api', () => ({ workflows: api }));

const level = vi.hoisted(() => ({ view: { effective: { level: 'trusted' } } }));
vi.mock('../../hooks/useAccessLevel', () => ({
  useAccessLevel: () => level,
  accessLevelTone: () => 'neutral',
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({ t: (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key) }),
}));

import { WorkflowAccessChip, WorkflowScopeEditor, WorkflowScopeSummary } from '../WorkflowScope';

const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);
const projects = [
  { id: 'p1', name: 'front', path: '/p1' },
  { id: 'p2', name: 'api', path: '/p2' },
] as unknown as Project[];

function scope(overrides: Partial<WorkflowScope> = {}): WorkflowScope {
  return {
    workflow_id: 'wf', supported: true, all: null, fingerprint: 'fp-1', entries: [{ project_id: 'p2', project_name: 'api', access: 'plan' }],
    valid: true, validated_by: 'romu', validated_at: '2026-10-16T10:00:00Z', ...overrides,
  };
}

beforeEach(() => {
  api.scope.mockReset();
  api.setScope.mockReset();
  api.revokeScope.mockReset();
});

describe('WorkflowScopeSummary', () => {
  it('says what the run reaches, or that the scope is suspended', async () => {
    api.scope.mockResolvedValue(scope());
    const { unmount } = render(<WorkflowScopeSummary workflowId="wf" t={t} />);
    expect((await screen.findByTestId('workflow-scope-summary')).textContent).toContain('wf.scopeOpens');
    unmount();
    api.scope.mockResolvedValue(scope({ valid: false }));
    render(<WorkflowScopeSummary workflowId="wf" t={t} />);
    expect((await screen.findByTestId('workflow-scope-summary')).textContent).toContain('wf.scopeSuspended');
  });

  it('shows nothing for a workflow without a scope', async () => {
    api.scope.mockResolvedValue(scope({ entries: [], valid: false }));
    const { container } = render(<WorkflowScopeSummary workflowId="wf" t={t} />);
    await waitFor(() => expect(api.scope).toHaveBeenCalled());
    expect(container.textContent).toBe('');
  });
});

describe('WorkflowScopeEditor — the « Accès » panel section (KT-2185)', () => {
  const renderEditor = () => render(
    <WorkflowScopeEditor workflowId="wf" ownProjectId="p1" projects={projects} toast={vi.fn()} t={t} />,
  );

  it('shows its title, its status and the editor at once, with nothing to unfold', async () => {
    api.scope.mockResolvedValue(scope());
    renderEditor();
    expect(await screen.findByRole('radiogroup', { name: 'api' })).toBeTruthy();
    expect(screen.getByRole('heading', { name: 'access.projects.titleWorkflow' })).toBeTruthy();
    expect(screen.getByText('wf.scopeHint')).toBeTruthy();
    expect(screen.getByTestId('workflow-scope-editor').getAttribute('data-status')).toBe('valid');
    expect(screen.queryByTestId('workflow-scope-toggle')).toBeNull();
    expect(screen.queryByTestId('workflow-scope-chips')).toBeNull();
  });

  it('marks a scope never validated as pending', async () => {
    api.scope.mockResolvedValue(scope({ valid: false, validated_by: null, validated_at: null }));
    renderEditor();
    expect(await screen.findByText('wf.scopeStatus.pending')).toBeTruthy();
    expect(screen.getByTestId('workflow-scope-editor').getAttribute('data-status')).toBe('pending');
  });

  it('tells every reader of the scope that it changed once validated', async () => {
    api.scope.mockResolvedValue(scope({ valid: false }));
    api.setScope.mockResolvedValue(scope());
    const heard = vi.fn();
    window.addEventListener('kronn:workflow-scope-changed', heard);
    renderEditor();
    fireEvent.click(await screen.findByText('wf.scopeRevalidate'));
    await waitFor(() => expect(heard).toHaveBeenCalledTimes(1));
    expect((heard.mock.calls[0][0] as CustomEvent).detail).toBe('wf');
    window.removeEventListener('kronn:workflow-scope-changed', heard);
  });
});

describe('WorkflowAccessChip (KT-2185)', () => {
  const renderChip = (open = false, onOpen = vi.fn()) => render(<WorkflowAccessChip workflowId="wf" open={open} onOpen={onOpen} />);

  it('reads the level in force and opens the panel', async () => {
    api.scope.mockResolvedValue(scope());
    const onOpen = vi.fn();
    renderChip(false, onOpen);
    const chip = await screen.findByTestId('wf-access-chip');
    expect(chip.textContent).toContain('trust.level.trusted');
    expect(chip.getAttribute('aria-expanded')).toBe('false');
    expect(chip.getAttribute('aria-controls')).toBe('detail-panel-workflow');
    expect(screen.queryByTestId('wf-access-chip-attention')).toBeNull();
    fireEvent.click(chip);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it('writes out a reach to every project', async () => {
    api.scope.mockResolvedValue(scope({ entries: [], all: 'plan' }));
    renderChip(true);
    const chip = await screen.findByTestId('wf-access-chip');
    await waitFor(() => expect(chip.getAttribute('data-wide')).toBe('true'));
    expect(chip.textContent).toContain('access.chip.labelWide');
    expect(chip.getAttribute('aria-expanded')).toBe('true');
  });

  it('flags a scope waiting for the human, and drops the flag once it is validated elsewhere', async () => {
    api.scope.mockResolvedValue(scope({ valid: false }));
    renderChip();
    expect((await screen.findByTestId('wf-access-chip-attention')).textContent).toBe('wf.scopeStatus.suspended');
    api.scope.mockResolvedValue(scope());
    window.dispatchEvent(new CustomEvent('kronn:workflow-scope-changed', { detail: 'wf' }));
    await waitFor(() => expect(screen.queryByTestId('wf-access-chip-attention')).toBeNull());
  });

  it('flags the grants an unsupported workflow still holds, not an empty one', async () => {
    api.scope.mockResolvedValue(scope({ supported: false, valid: false }));
    const { unmount } = renderChip();
    expect((await screen.findByTestId('wf-access-chip-attention')).textContent).toBe('wf.scopeStatus.unsupported');
    unmount();
    api.scope.mockResolvedValue(scope({ supported: false, valid: false, entries: [] }));
    renderChip();
    await screen.findByTestId('wf-access-chip');
    await waitFor(() => expect(api.scope).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId('wf-access-chip-attention')).toBeNull();
  });
});

// jsdom does no layout: the narrow-screen contract is pinned on the stylesheet
// (the folded line wraps instead of overflowing, chips cut long names, Details
// keeps its own room, the warning ink is mixed toward the text colour).
describe('WorkflowScope.css — level styling follows the levels the picker emits (KT-1491)', () => {
  const css = readFileSync(resolve(__dirname, '../WorkflowScope.css'), 'utf8');

  it('styles `plan` (the picker no longer emits `write`) on the picked button and on a project row', () => {
    expect(css).toContain('.wfs-level button[aria-checked="true"][data-level="plan"]');
    expect(css).toContain('.wfs-project[data-level="plan"]');
    expect(css).not.toContain('data-level="write"');
  });
});

describe('WorkflowScope.css — a row on a narrow panel (KT-2185)', () => {
  const css = readFileSync(resolve(__dirname, '../WorkflowScope.css'), 'utf8');

  it('wraps a project row instead of widening the panel', () => {
    expect(css).toMatch(/\.wfs-project,\s*\.wfs-all\s*\{[^}]*flex-wrap:\s*wrap/);
  });

  it('never sets small warning text in the bare warning colour', () => {
    expect(css).toMatch(/--wfs-warn-ink:\s*color-mix\(/);
  });
});

describe('WorkflowScopeEditor', () => {
  it('revalidates a suspended scope as it is', async () => {
    api.scope.mockResolvedValue(scope({ valid: false }));
    api.setScope.mockResolvedValue(scope());
    render(<WorkflowScopeEditor workflowId="wf" ownProjectId="p1" projects={projects} toast={vi.fn()} t={t} />);
    fireEvent.click(await screen.findByText('wf.scopeRevalidate'));
    await waitFor(() => expect(api.setScope).toHaveBeenCalledWith('wf', {
      entries: [{ project_id: 'p2', access: 'plan' }],
      all: null,
      confirm: null,
      expected_fingerprint: null,
    }));
  });

  it('keeps an unsupported workflow\'s grants visible and revocable, without offering new ones', async () => {
    api.scope.mockResolvedValue(scope({ supported: false, valid: false }));
    api.revokeScope.mockResolvedValue(scope({ supported: false, valid: false, entries: [] }));
    render(<WorkflowScopeEditor workflowId="wf" ownProjectId="p1" projects={projects} toast={vi.fn()} t={t} />);
    expect(await screen.findByText('wf.scopeUnsupported')).toBeTruthy();
    expect(screen.queryByText('disc.scopeGrant')).toBeNull();
    fireEvent.click(screen.getByText('disc.scopeRevoke'));
    await waitFor(() => expect(api.revokeScope).toHaveBeenCalledWith('wf', { project_id: 'p2', all: false }));
  });

  it('opens every project in write only after the typed confirmation, with the scope seen', async () => {
    api.scope.mockResolvedValue(scope({ entries: [], valid: false, validated_by: null, validated_at: null }));
    api.setScope.mockResolvedValue(scope({ entries: [], all: 'plan' }));
    render(<WorkflowScopeEditor workflowId="wf" ownProjectId="p1" projects={projects} toast={vi.fn()} t={t} />);
    const allGroup = await screen.findByRole('radiogroup', { name: 'disc.scopeAllProjects' });
    fireEvent.click(allGroup.querySelector('[data-level="plan"]')!);
    const validate = screen.getByText('wf.scopeValidate').closest('button')!;
    expect(validate.disabled).toBe(true);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'ALL-PROJECTS-WRITE' } });
    expect(validate.disabled).toBe(false);
    fireEvent.click(validate);
    await waitFor(() => expect(api.setScope).toHaveBeenCalledWith('wf', {
      entries: [],
      all: 'plan',
      confirm: 'ALL-PROJECTS-WRITE',
      expected_fingerprint: 'fp-1',
    }));
  });

  it('picks a project in one click and validates the whole scope at once', async () => {
    api.scope.mockResolvedValue(scope({ entries: [], valid: false, validated_by: null, validated_at: null }));
    api.setScope.mockResolvedValue(scope());
    render(<WorkflowScopeEditor workflowId="wf" ownProjectId="p1" projects={projects} toast={vi.fn()} t={t} />);
    const apiGroup = await screen.findByRole('radiogroup', { name: 'api' });
    fireEvent.click(apiGroup.querySelector('[data-level="read"]')!);
    expect(screen.queryByRole('radiogroup', { name: 'front' })).toBeNull();
    fireEvent.click(screen.getByText('wf.scopeValidate'));
    await waitFor(() => expect(api.setScope).toHaveBeenCalledWith('wf', {
      entries: [{ project_id: 'p2', access: 'read' }],
      all: null,
      confirm: null,
      expected_fingerprint: null,
    }));
  });

  it('asks the typed confirmation again to revalidate every project in write', async () => {
    api.scope.mockResolvedValue(scope({ entries: [], all: 'plan', valid: false, fingerprint: 'fp-2' }));
    api.setScope.mockResolvedValue(scope({ entries: [], all: 'plan' }));
    render(<WorkflowScopeEditor workflowId="wf" ownProjectId="p1" projects={projects} toast={vi.fn()} t={t} />);
    const revalidate = (await screen.findByText('wf.scopeRevalidate')).closest('button')!;
    expect(revalidate.disabled).toBe(true);
    fireEvent.change(screen.getByRole('textbox'), { target: { value: 'ALL-PROJECTS-WRITE' } });
    expect(revalidate.disabled).toBe(false);
    fireEvent.click(revalidate);
    await waitFor(() => expect(api.setScope).toHaveBeenCalledWith('wf', {
      entries: [],
      all: 'plan',
      confirm: 'ALL-PROJECTS-WRITE',
      expected_fingerprint: 'fp-2',
    }));
  });
});
