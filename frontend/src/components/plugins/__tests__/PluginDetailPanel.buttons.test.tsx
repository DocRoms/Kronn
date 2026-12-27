/**
 * KT-1925 — the plugin detail's actions are Buttons and IconButtons with a
 * variant, Cancel is neutral, and none was lost. BEFORE is what the detail
 * showed at the base commit (acc5d7f52) for a registry plugin, the same while
 * its keys are edited, and a custom plugin without endpoints.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { mcps } from '../../../lib/api';
import { solidButtonsByScope } from '../../../lib/solidButtons';
import { customServer, openPluginDetail } from './pluginDetailFixture';

vi.mock('../../../lib/api', () => ({
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], project_links: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [] }),
    registry: vi.fn().mockResolvedValue([]), refresh: vi.fn(), createConfig: vi.fn(), updateConfig: vi.fn(), probeConfig: vi.fn(),
    testAll: vi.fn(), updateCustomSpec: vi.fn(), cleanupOrphanEnv: vi.fn(), deleteConfig: vi.fn(), setConfigProjects: vi.fn(),
    revealSecrets: vi.fn().mockResolvedValue([{ key: 'TRACKER_TOKEN', masked_value: 'tok' }]), listContexts: vi.fn(), getContext: vi.fn(), updateContext: vi.fn(),
    checkToken: vi.fn(),
  },
  config: { getUiLanguage: vi.fn().mockResolvedValue('fr'), saveUiLanguage: vi.fn() },
  apiCallLogs: { drift: vi.fn().mockResolvedValue([]) },
  discussions: { create: vi.fn() },
  assistantConversations: { list: vi.fn().mockResolvedValue([]), update: vi.fn() },
}));

import { McpPage } from '../../../pages/McpPage';

const BEFORE = {
  tracker: ['tracker-config', 'Tester', 'Plus d’actions', 'État', 'Accès', 'Identifiants', 'Avancé', 'Tester', 'Tester', 'Tester', 'Modifier les clés', 'Afficher', 'Tous les projets', 'Général', 'site', 'Éditer le contexte de Tracker pour site (par défaut)', 'Enregistrer', 'Éditer le contexte de Tracker pour site', 'Exporter'],
  trackerEditingKeys: ['tracker-config', 'Tester', 'Plus d’actions', 'État', 'Accès', 'Identifiants', 'Avancé', 'Tester', 'Tester', 'Tester', 'Afficher', 'Enregistrer', 'Annuler', 'Tous les projets', 'Général', 'site', 'Éditer le contexte de Tracker pour site (par défaut)', 'Enregistrer', 'Éditer le contexte de Tracker pour site', 'Exporter'],
  notes: ['notes-config', 'Tester', 'Modifier le plugin', 'Plus d’actions', 'État', 'Accès', 'Identifiants', 'Avancé', 'Tester', 'Tester', "Demander à l'IA d'aider", 'Afficher', 'Tous les projets', 'Général', 'site', 'Enregistrer', 'Exporter'],
} as const;

/** Not actions: the id pill, the tabs, and the scope toggles hold a state. */
const STATE_CONTROLS = ['copy-id-pill', 'mcp-project-toggle', 'mcp-toggle-label'];
const DELETED_CLASSES = ['mcp-btn-action', 'mcp-icon-btn'];

const page = McpPage as unknown as React.ComponentType<Record<string, unknown>>;
const nameOf = (el: Element) => (el.getAttribute('aria-label') || (el.textContent ?? '').replace(/\s+/g, ' ').trim() || el.getAttribute('title') || '').trim();
const buttonsOf = (root: Element) => [...root.querySelectorAll<HTMLElement>('button, [role="button"]:not(button)')];

async function editingKeys(): Promise<HTMLElement> {
  await openPluginDetail(page, 'Tracker');
  fireEvent.click(screen.getByRole('button', { name: 'Modifier les clés' }));
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  return screen.getByTestId('mcp-plugin-detail');
}

const STATES: Record<keyof typeof BEFORE, () => Promise<HTMLElement>> = {
  tracker: () => openPluginDetail(page, 'Tracker'),
  trackerEditingKeys: editingKeys,
  notes: () => openPluginDetail(page, 'Notes API'),
};

afterEach(() => cleanup());

describe('Plugin detail buttons (KT-1925)', () => {
  it.each(Object.keys(STATES) as (keyof typeof BEFORE)[])('keeps every former action (%s)', async state => {
    const detail = await STATES[state]();
    const now = buttonsOf(detail).map(nameOf);
    for (const former of BEFORE[state]) {
      const at = now.indexOf(former);
      expect(at, `"${former}" is gone`).toBeGreaterThanOrEqual(0);
      now.splice(at, 1);
    }
  });

  it.each(Object.keys(STATES) as (keyof typeof BEFORE)[])('draws each action as a Button or an IconButton, with one solid action (%s)', async state => {
    const detail = await STATES[state]();
    for (const button of buttonsOf(detail)) {
      if (button.getAttribute('role') === 'tab' || STATE_CONTROLS.some(cls => button.classList.contains(cls))) continue;
      expect(button.matches('.ui-button, .ui-icon-button'), `"${nameOf(button)}" {${button.className}}`).toBe(true);
      expect(button.dataset['variant'], nameOf(button)).toMatch(/^(primary|neutral|ghost|danger)$/);
    }
    expect(detail.querySelector(DELETED_CLASSES.map(cls => `.${cls}`).join(', '))).toBeNull();
    const solids = solidButtonsByScope(document.body).flat().filter(button => detail.contains(button));
    expect(solids.map(nameOf)).toEqual(['Tester']);
  });

  it('makes Cancel neutral next to the key save, and the eye a ghost', async () => {
    const detail = await editingKeys();
    const byName = (name: string) => buttonsOf(detail).filter(button => nameOf(button) === name);
    expect(byName('Annuler')[0]).toHaveAttribute('data-variant', 'neutral');
    expect(byName('Enregistrer')[0]).toHaveAttribute('data-variant', 'neutral');
    expect(byName('Afficher')[0]).toHaveAttribute('data-variant', 'ghost');
  });
});

it('omits the test endpoint when saving a Custom API without endpoints', async () => {
  const updateSpec = vi.mocked(mcps.updateCustomSpec);
  updateSpec.mockResolvedValueOnce({ server: customServer, orphan_env_keys: [] });
  await openPluginDetail(page, customServer.name);
  fireEvent.click(screen.getByRole('button', { name: 'Modifier le plugin' }));
  const save = await screen.findByRole('button', { name: 'Enregistrer les modifications' });
  await act(async () => { fireEvent.click(save); });

  expect(updateSpec).toHaveBeenCalledWith(customServer.id, expect.objectContaining({ endpoints: [] }));
  expect(updateSpec.mock.lastCall?.[1]).not.toHaveProperty('test_endpoint');
});
