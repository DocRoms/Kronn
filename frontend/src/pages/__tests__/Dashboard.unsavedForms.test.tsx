// KT-1909 — the covered forms, in the real pages and through the real route
// table: a modified form asks before it is left, an untouched one does not.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { I18nProvider } from '../../lib/I18nContext';
import { hasUnsavedForm } from '../../lib/unsavedForms';
import { automationPath } from '../../lib/routes';
import { withDashboardRoutes } from '../../test/routerWrapper';
import { tourAlreadyTaken } from '../../test/tour';
import type { McpConfigDisplay, McpDefinition, McpServer, PlanningTaskDetail, QuickPrompt } from '../../types/generated';

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import * as api from '../../lib/api';
import { Dashboard } from '../Dashboard';

const DISCARD = 'Abandonner';
const KEEP = 'Continuer la saisie';
const question = () => screen.queryByRole('alertdialog', { name: 'Modifications non enregistrées' });
const answer = (name: string) => fireEvent.click(within(question()!).getByRole('button', { name }));

const server = {
  id: 'custom-crm', name: 'CRM', description: 'Our CRM', transport: 'ApiOnly', source: 'Manual',
  api_spec: { base_url: 'https://api.example.com', auth: 'None', endpoints: [{ path: '/v1/things', method: 'GET', description: '' }] },
} as unknown as McpServer;
const config = {
  id: 'cfg-crm', server_id: 'custom-crm', server_name: 'CRM', label: 'CRM', env_keys: [], env_masked: [], args_override: null,
  is_global: true, include_general: true, project_ids: [], project_names: [], secrets_broken: false, host_sync: 'None',
  preferred_interface: 'api', interfaces: ['api'], effective_kind: 'api', effective_preferred_interface: 'api',
  credential_source: 'stored', last_probes: [], token_probe: false, pinned: false,
} as unknown as McpConfigDisplay;
const customApi = {
  id: 'api-custom', name: 'Custom API', description: '', transport: 'ApiOnly', env_keys: [], tags: ['custom'],
  token_url: null, token_help: null, publisher: 'You', official: false,
} as unknown as McpDefinition;
const task = {
  id: 'task-1', reference: 'KT-1', title: 'First task', description: '', status: 'todo', priority: 'normal', tags: [], project_ids: [],
  discussion_ids: [], definition_of_done: [], links: [], blockers: [], subtasks: [], events: [], assignees: [], workspaces: [],
  total_subtasks: 0, completed_subtasks: 0, total_dod: 0, completed_dod: 0, blocked_reason: null, parent_id: null, position: 0,
  is_favorite: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
} as unknown as PlanningTaskDetail;
const quickPrompt = (id: string, name: string) => ({
  id, name, icon: '', prompt_template: 'Do it', variables: [], agent: 'ClaudeCode', project_id: null, skill_ids: [], profile_ids: [],
  directive_ids: [], tier: 'default', description: '', pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
}) as unknown as QuickPrompt;

async function open(path: string) {
  await act(async () => {
    render(<I18nProvider>{withDashboardRoutes(<Dashboard onReset={vi.fn()} />, path)}</I18nProvider>);
  });
}
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 30)); });
const type = (field: HTMLElement, value = 'Something typed') => fireEvent.change(field, { target: { value } });
const create = (label: string, root: string) => async () => {
  await open('/workflows');
  const trigger = () => document.querySelector<HTMLElement>('[data-tour-id="automation-actions"]');
  await waitFor(() => expect(trigger()).not.toBeNull());
  await settle();
  fireEvent.click(trigger()!);
  fireEvent.click(await waitFor(() => {
    const option = document.querySelector<HTMLElement>(`.automation-action-option[aria-label="${label}"]`);
    if (!option) throw new Error(`no ${label}`);
    return option;
  }));
  // Each form is loaded on demand: the first load takes seconds on a busy machine.
  await waitFor(() => expect(document.querySelector(root)).not.toBeNull(), { timeout: 10_000 });
  await settle();
};
const firstText = (root: string) => () => document.querySelector<HTMLElement>(`${root} input:not([type="checkbox"]):not([type="color"]):not([maxlength="8"]):not(:disabled), ${root} textarea`)!;

interface Case { name: string; show: () => Promise<void>; field: () => HTMLElement; cancel?: () => HTMLElement }
const byName = (root: string, name: RegExp) => () => within(document.querySelector<HTMLElement>(root)!).getAllByRole('button', { name })[0]!;
const CASES: Case[] = [
  { name: 'workflow editor', show: create('Nouveau workflow', '.wf-wizard-card'), field: firstText('.wf-wizard-card'), cancel: byName('.wf-wizard-card', /^Annuler$/) },
  { name: 'Quick Prompt', show: create('Nouveau Quick Prompt', '.qp-editor'), field: firstText('.qp-editor'), cancel: byName('.qp-editor', /^Fermer$/) },
  { name: 'Quick API', show: create('Nouvelle action rapide API', '.qp-form'), field: firstText('.qp-form'), cancel: byName('.qp-form', /^Fermer$/) },
  { name: 'Quick Exec', show: create('Nouvelle action rapide CLI', '.qe-form'), field: firstText('.qe-form'), cancel: byName('.qe-form', /^Annuler$/) },
  { name: 'skill', show: create('Nouveau skill', '.qe-form'), field: firstText('.qe-form'), cancel: byName('.qe-form', /^Annuler$/) },
  { name: 'profile', show: create('Nouveau profil', '.qe-form'), field: firstText('.qe-form'), cancel: byName('.qe-form', /^Annuler$/) },
  { name: 'directive', show: create('Nouvelle directive', '.qe-form'), field: firstText('.qe-form'), cancel: byName('.qe-form', /^Annuler$/) },
  { name: 'task detail', show: async () => { await open('/planning/task-1'); await screen.findByDisplayValue('First task'); }, field: () => document.querySelector<HTMLElement>('.planning-detail-title')! },
  {
    name: 'plugin add', cancel: byName('.mcp-add-modal', /^Fermer$/), field: firstText('.mcp-add-modal'),
    show: async () => {
      await open('/plugins');
      fireEvent.click(await waitFor(() => document.querySelector<HTMLElement>('[data-tour-id="add-plugin-btn"]')!));
      fireEvent.click(await waitFor(() => document.querySelector<HTMLElement>('[data-tour-id="custom-api-tile"]')!));
      await settle();
    },
  },
  {
    name: 'plugin detail', cancel: byName('[data-testid="mcp-plugin-detail"]', /^Retour$/), field: firstText('.mcp-detail-body'),
    show: async () => {
      await open('/plugins/cfg-crm');
      fireEvent.click(await screen.findByRole('button', { name: 'Modifier le plugin' }));
      await settle();
    },
  },
];

beforeEach(() => {
  sessionStorage.clear();
  localStorage.clear();
  localStorage.setItem('kronn:ui-locale', 'fr');
  tourAlreadyTaken();
  vi.mocked(api.mcps.overview).mockResolvedValue({
    servers: [server], configs: [config], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
  } as never);
  vi.mocked(api.mcps.registry).mockResolvedValue([customApi]);
  vi.mocked(api.planning.list).mockResolvedValue({ items: [task], total: 1, project_totals: {}, unassigned_total: 1, next_cursor: null } as never);
  vi.mocked(api.planning.get).mockResolvedValue(task);
  vi.mocked(api.quickPrompts.list).mockResolvedValue([quickPrompt('qp-1', 'First prompt'), quickPrompt('qp-2', 'Second prompt')]);
});
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const goToDiscussions = () => fireEvent.click(document.querySelector<HTMLElement>('[data-tour-id="nav-discussions"]')!);

describe('KT-1909 — leaving a form', () => {
  it.each(CASES)('$name: asks nothing while untouched', async ({ show, cancel }) => {
    await show();
    expect(hasUnsavedForm()).toBe(false);
    if (cancel) {
      fireEvent.click(cancel());
      expect(question()).toBeNull();
    }
    await act(async () => { goToDiscussions(); });
    expect(question()).toBeNull();
    expect(window.location.pathname).toBe('/discussions');
  });

  it.each(CASES)('$name: asks on Cancel and on another page, and keeps or drops the input', async ({ show, field, cancel }) => {
    await show();
    const from = window.location.pathname;
    type(field());
    if (cancel) {
      fireEvent.click(cancel());
      expect(question()).not.toBeNull();
      answer(KEEP);
      expect(field()).toHaveValue('Something typed');
    }
    await act(async () => { goToDiscussions(); });
    expect(question()).not.toBeNull();
    expect(window.location.pathname).toBe(from);
    answer(KEEP);
    expect(field()).toHaveValue('Something typed');
    await act(async () => { goToDiscussions(); });
    await act(async () => { answer(DISCARD); });
    expect(window.location.pathname).toBe('/discussions');
    expect(question()).toBeNull();
  });

  it('asks before another row replaces the prompt being edited, then opens it', async () => {
    await open(automationPath({ tab: 'quickPrompts', resourceId: 'qp-1' }));
    await waitFor(() => expect(document.querySelector('.qp-editor')).not.toBeNull());
    await settle();
    type(document.querySelector<HTMLElement>('.qp-editor textarea')!);
    const row = () => document.querySelector<HTMLElement>('[data-collection-item-id*="qp-2"]') ?? screen.getAllByRole('button', { name: /Second prompt/ })[0]!;
    fireEvent.click(row());
    answer(KEEP);
    expect(window.location.pathname).toContain('qp-1');
    fireEvent.click(row());
    await act(async () => { answer(DISCARD); });
    await waitFor(() => expect(window.location.pathname).toContain('qp-2'));
    expect(question()).toBeNull();
  });

  it('freezes the prompt being edited until its save answers', async () => {
    let answerSave: (saved: QuickPrompt) => void = () => {};
    vi.mocked(api.quickPrompts.update).mockReturnValueOnce(new Promise(resolve => { answerSave = resolve; }));
    await open(automationPath({ tab: 'quickPrompts', resourceId: 'qp-1' }));
    await waitFor(() => expect(document.querySelector('.qp-editor')).not.toBeNull());
    await settle();
    type(document.querySelector<HTMLElement>('.qp-editor textarea')!, 'first');
    fireEvent.click(byName('.qp-editor', /^Fermer$/)());
    await act(async () => { answer('Enregistrer'); });
    expect(document.querySelector('.qp-editor')).toHaveAttribute('inert');
    await act(async () => { answerSave({ ...quickPrompt('qp-1', 'First prompt'), prompt_template: 'first' }); });
    await waitFor(() => expect(document.querySelector('.qp-editor')).toBeNull());
    expect(question()).toBeNull();
  });

  it('saves from the question, then goes where the user was going', async () => {
    vi.mocked(api.planning.update).mockResolvedValue({ ...task, title: 'Something typed' });
    await open('/planning/task-1');
    type(await screen.findByDisplayValue('First task'));
    await act(async () => { goToDiscussions(); });
    await act(async () => { answer('Enregistrer'); });
    await waitFor(() => expect(window.location.pathname).toBe('/discussions'));
    expect(api.planning.update).toHaveBeenCalledWith('task-1', { title: 'Something typed' });
  });

  it('creates a task and opens it without a question, and asks on Escape and the scrim', async () => {
    vi.mocked(api.planning.create).mockResolvedValue({ ...task, id: 'task-2', title: 'Something typed' });
    await open('/planning');
    await screen.findByText('First task');
    fireEvent.click(document.querySelector<HTMLElement>('.collection-shell-create, [data-tour-id="planning-create"]') ?? screen.getAllByRole('button', { name: /tâche/i })[0]!);
    const field = await waitFor(() => document.querySelector<HTMLInputElement>('#planning-create-title')!);
    type(field);
    fireEvent.keyDown(field, { key: 'Escape' });
    answer(KEEP);
    fireEvent.mouseDown(document.querySelector('.planning-create-modal-backdrop')!);
    answer(KEEP);
    expect(field).toHaveValue('Something typed');
    await act(async () => { fireEvent.submit(field.closest('form')!); });
    await waitFor(() => expect(window.location.pathname).toBe('/planning/task-2'));
    expect(question()).toBeNull();
  });
});
