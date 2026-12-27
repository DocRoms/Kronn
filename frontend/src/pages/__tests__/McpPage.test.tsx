// Note: assertions use French strings because the default UI locale is 'fr'.
// If the default locale changes, these assertions must be updated.
import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, cleanup, fireEvent, act, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { I18nProvider } from '../../lib/I18nContext';

// Mock API
vi.mock('../../lib/api', () => ({
  mcps: {
    overview: vi.fn().mockResolvedValue({ servers: [], configs: [], project_links: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] }),
    registry: vi.fn().mockResolvedValue([]),
    missingRuntimes: vi.fn().mockResolvedValue([]),
    refresh: vi.fn(),
    createConfig: vi.fn(),
    updateConfig: vi.fn(),
    probeConfig: vi.fn(),
    approveLaunch: vi.fn(),
    testAll: vi.fn(),
    updateCustomSpec: vi.fn(),
    cleanupOrphanEnv: vi.fn(),
    deleteConfig: vi.fn(),
    setConfigProjects: vi.fn(),
    revealSecrets: vi.fn(),
    listContexts: vi.fn(),
    getContext: vi.fn(),
    updateContext: vi.fn(),
  },
  config: {
    getUiLanguage: vi.fn().mockResolvedValue('fr'),
    saveUiLanguage: vi.fn().mockResolvedValue(undefined),
  },
  apiCallLogs: {
    drift: vi.fn().mockResolvedValue([]),
  },
  discussions: {
    create: vi.fn(),
  },
  assistantConversations: {
    list: vi.fn().mockResolvedValue([]),
    update: vi.fn(),
  },
}));

import { McpPage } from '../McpPage';
import { expectOnePrimary } from '../../test/onePrimary';
import { mcps as mcpsApi, discussions as discussionsApi, assistantConversations as assistantApi, config as configApi } from '../../lib/api';
import { dictionaries } from '../../lib/i18n/testing';
import type { McpOverview, McpConfigDisplay, McpServer, McpDefinition, Project, AgentType, McpProbeResponse, McpSecurityStatus, ScanReport, ToolsPin } from '../../types/generated';
import { ApiRequestError } from '../../lib/apiRequestError';
import { StrongConfirmDeclined, StrongConfirmExhausted } from '../../lib/strongConfirm';

/** The owner closed the code dialog (KT-2342). */
const declined = () => new StrongConfirmDeclined(
  new ApiRequestError('this action needs the strong confirmation', 'strong_confirmation_required'),
);

// Use fake timers to prevent the setTimeout in handleAddDuplicateConfig (50ms
// scroll animation) from leaking across tests and causing timeout issues.
beforeEach(() => {
  vi.clearAllMocks();
  vi.useFakeTimers();
  localStorage.clear();
  vi.stubGlobal('confirm', () => true);
  vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  cleanup();
});

const noop = () => {};

const makeServer = (id: string, name: string): McpServer => ({
  id,
  name,
  description: `${name} server`,
  transport: { Stdio: { command: 'npx', args: ['-y', `@mcp/${id}`] } },
  source: 'Registry',
});

const makeConfig = (id: string, serverId: string, serverName: string, opts?: Partial<McpConfigDisplay>): McpConfigDisplay => ({
  id,
  server_id: serverId,
  server_name: serverName,
  label: opts?.label ?? serverName,
  env_keys: opts?.env_keys ?? [],
  env_masked: [],
  args_override: null,
  is_global: opts?.is_global ?? false,
  include_general: opts?.include_general ?? true,
  project_ids: opts?.project_ids ?? [],
  project_names: opts?.project_names ?? [],
  secrets_broken: opts?.secrets_broken ?? false,
  host_sync: opts?.host_sync ?? 'None',
  pinned: opts?.pinned ?? false,
  preferred_interface: opts?.preferred_interface ?? 'mcp',
  ...(opts?.registry_drift === undefined ? {} : { registry_drift: opts.registry_drift }),
  // KT-828 — these mirror what the backend computes once
  // (`registry::effective_plugin_kind` / `available_plugin_interfaces` /
  // `credential_source`); tests that exercise a specific classification
  // override them explicitly instead of relying on a derivation from
  // `mcpRegistry`/`mcpOverview.servers` the components no longer do.
  interfaces: opts?.interfaces ?? ['mcp'],
  effective_kind: opts?.effective_kind ?? 'mcp',
  effective_preferred_interface: opts?.effective_preferred_interface ?? opts?.preferred_interface ?? 'mcp',
  credential_source: opts?.credential_source ?? 'stored',
  last_probes: opts?.last_probes ?? [],
  token_probe: false,
});

const makeProject = (id: string, name: string): Project => ({
  id,
  name,
  path: `/repos/${name}`,
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
});

const wrap = (ui: React.ReactElement) => render(<I18nProvider>{ui}</I18nProvider>);
const getAddPluginButton = () => {
  const button = document.querySelector<HTMLButtonElement>('[data-tour-id="add-plugin-btn"]');
  if (!button) throw new Error('Add plugin button not found');
  return button;
};
/** KT-2333 — an add needs a scope: « Général » is the one a test without projects can tick. */
const tickGeneral = (prefix = 'mcp-custom-scope') => fireEvent.click(screen.getByTestId(`${prefix}-general`));
const openPlugin = (label: string) => {
  fireEvent.click(screen.getAllByRole('button', { name: `${label} — Voir les détails` })[0]);
};
const openFilters = () => {
  const trigger = screen.getByRole('button', { name: 'Filtres' });
  if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
};
const setFilter = (name: string, value: string) => {
  openFilters();
  fireEvent.change(screen.getByRole('combobox', { name }), { target: { value } });
};
/** KT-1894 — the list's saved view: its filters and its sort. */
const pluginView = () => JSON.parse(localStorage.getItem('kronn:collection-view:plugins') ?? '{}');
const listedConfigIds = (container: HTMLElement) => Array.from(
  container.querySelectorAll<HTMLElement>('.collection-row'),
  row => row.dataset['rowId'],
);

describe('McpPage', () => {
  it('keeps the built-in plugin visible when no configurable plugin exists', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(screen.getByTestId('mcp-kronn-internal-card')).toHaveTextContent('Intégré');
    // KT-1868 — no plugin and no filter: the "nothing yet" state, not a filter miss.
    const first = screen.getByText('Aucun plugin pour l’instant').closest('.ui-empty-state') as HTMLElement;
    expect(first).toHaveAttribute('data-kind', 'firstUse');
    expect(within(first).getByRole('button', { name: 'Ajouter un plugin' })).toHaveAttribute('data-variant', 'neutral');
    expect(screen.queryByText('Aucun plugin ne correspond à cette recherche ou à ces filtres.')).toBeNull();
    // KT-2262 — nothing open: the detail is the overview alone, its Add the one solid button.
    expect(document.querySelector('.ui-empty-state[data-kind="nothingSelected"]')).toBeNull();
    const overviewSection = screen.getByTestId('mcp-project-overview');
    expect(expectOnePrimary('Ajouter un plugin')).toBe(within(overviewSection).getByRole('button', { name: 'Ajouter un plugin' }));
    fireEvent.click(within(overviewSection).getByRole('button', { name: 'Ajouter un plugin' }));
    expect(screen.getByRole('dialog', { name: 'Ajouter un plugin' })).toBeInTheDocument();
  });

  it('explains how to restore the missing internal bridge in Docker', async () => {
    const overview: McpOverview = {
      servers: [], configs: [], customized_contexts: [], incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [], internal_bridge_missing: true,
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    const warning = screen.getByTestId('mcp-missing-bridge');
    expect(warning).toHaveTextContent('KRONN_INTROSPECTION_PUBLIC_PATH');
    expect(warning).toHaveTextContent('disc-introspection-mcp.py');
    expect(warning).toHaveTextContent('kronn-internal');
  });

  it('names each name two plugins share and where it is left out (KT-2333)', async () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('c1', 'github', 'GitHub'), makeConfig('c2', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
      name_clashes: [{ label: 'GitHub', config_ids: ['c1', 'c2'], project_names: ['shop'], general: true, local_clis: true }],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    const banner = screen.getByTestId('mcp-name-clash-banner');
    expect(banner).toHaveTextContent('1 nom porté par deux plugins');
    expect(banner).toHaveTextContent('GitHub — Absent de : shop, les discussions sans projet, vos CLI locales');
  });

  it('shows no clash banner when every name is held once (KT-2333)', async () => {
    const overview: McpOverview = {
      servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
      name_clashes: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    expect(screen.queryByTestId('mcp-name-clash-banner')).toBeNull();
    expect(screen.queryByTestId('mcp-missing-bridge')).toBeNull();
  });

  it('never says « no plugin open » over the overview when plugins exist (KT-2262)', async () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [makeConfig('c1', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    expect(screen.queryByText('Aucun plugin ouvert')).toBeNull();
    expect(document.querySelector('.ui-empty-state[data-kind="nothingSelected"]')).toBeNull();
    expect(screen.getByTestId('mcp-project-overview')).toBeInTheDocument();
  });

  it('says "no result" only when a search hides the plugins there are (KT-1868)', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('github-config', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(screen.queryByText('Aucun plugin ne correspond à cette recherche ou à ces filtres.')).toBeNull();
    fireEvent.change(screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' }), { target: { value: 'missing' } });
    expect(screen.getByText('Aucun plugin ne correspond à cette recherche ou à ces filtres.')).toBeInTheDocument();
    expect(screen.queryByText('Aucun plugin pour l’instant')).toBeNull();
  });

  it('flags an endpoint that keeps failing, and says which kind of fault it is', async () => {
    // A spec is written once and never re-checked. When it is wrong — or the
    // API moves — the calls just keep failing and nothing surfaces it. The two
    // cases need different words: an endpoint that NEVER answered is a spec
    // that was wrong, one that also succeeds is a call that is.
    const { apiCallLogs } = await import('../../lib/api');
    vi.mocked(apiCallLogs.drift).mockResolvedValueOnce([
      {
        plugin_slug: 'github',
        endpoint_path: '/v1/gone',
        http_status: 404,
        failures: 9,
        successes: 0,
        last_seen: '2026-08-20T10:00:00Z',
      },
    ]);
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('c1', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    // Fake timers here: findBy* would poll on a clock that never advances.
    await act(async () => {});

    const badge = screen.getByTestId('mcp-endpoint-drift-github');
    expect(badge.getAttribute('title')).toContain('/v1/gone');
    expect(badge.getAttribute('title')).toContain('HTTP 404');
    // "never succeeded" wording, not the "parameters do not match" one.
    expect(badge.getAttribute('title')).toContain('aucun n\u2019a jamais abouti');
  });

  it('stays quiet when no endpoint is drifting', async () => {
    // The badge must earn attention: if it appears on healthy plugins nobody
    // reads it when it matters.
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('c1', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    expect(screen.queryByTestId('mcp-endpoint-drift-github')).toBeNull();
  });

  it('renders server names as group headers', () => {
    const servers = [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')];
    const configs = [
      makeConfig('c1', 'github', 'GitHub'),
      makeConfig('c2', 'slack', 'Slack'),
    ];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(screen.getAllByText('GitHub')).not.toHaveLength(0);
    expect(screen.getAllByText('Slack')).not.toHaveLength(0);
  });

  it('renders config labels as cards', () => {
    const configs = [
      makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' }),
      makeConfig('c2', 'github', 'GitHub', { label: 'GitHub Secondary' }),
    ];
    const overview: McpOverview = { servers: [makeServer('github', 'GitHub')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Cards are always visible (no accordion)
    expect(container.textContent).toContain('GitHub Main');
    expect(container.textContent).toContain('GitHub Secondary');
  });

  it('shows the project access overview until a plugin is selected', () => {
    const config = makeConfig('c1', 'github', 'GitHub');
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [config],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    expect(screen.getByRole('heading', { name: 'Ce que reçoivent les agents de tous les projets' }))
      .toBeInTheDocument();
    expect(screen.getByText('Chargés dans l’agent')).toBeInTheDocument();
  });

  it('shows project counters and per-access health with the last test timestamp', () => {
    const config = makeConfig('c1', 'github', 'GitHub', {
      label: 'GitHub hybrid',
      include_general: false,
      project_ids: ['p1'],
      project_names: ['Alpha'],
      interfaces: ['mcp', 'api', 'cli'],
      effective_kind: 'hybrid',
      effective_preferred_interface: 'api',
      last_probes: [
        { access: 'mcp', ok: true, code: 'ok', summary: 'raw backend text', tested_at: '2026-09-27T12:00:00Z' },
        { access: 'api', ok: false, code: 'unauthorized', summary: 'raw backend text', tested_at: '2026-09-27T12:01:00Z' },
      ],
    });
    const other = makeConfig('c2', 'slack', 'Slack', {
      include_general: false, project_ids: ['p2'], project_names: ['Beta'],
    });
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')], configs: [config, other], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[makeProject('p1', 'Alpha'), makeProject('p2', 'Beta')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    setFilter('Projet', 'p1');
    expect(listedConfigIds(container)).toEqual(['c1']);
    expect(screen.getByRole('heading', { name: 'Ce que reçoivent les agents de Alpha' })).toBeInTheDocument();
    // One plugin reads « 1 plugin » (KT-2355 review round 4).
    expect(screen.getByLabelText('Résumé de santé des plugins')).toHaveTextContent(/^1 plugin1 serveur MCP chargé/);
    expect(screen.getByLabelText('Résumé de santé des plugins')).toHaveTextContent('1 en erreur');
    expect(container.querySelector('.mcp-access-lane[data-access="mcp"]')).toHaveTextContent('Accès vérifié.');
    expect(container.querySelector('.mcp-access-lane[data-access="api"]')).toHaveTextContent('L’authentification a été refusée.');
    expect(container.querySelector('.mcp-access-lane[data-access="api"] time')).toHaveAttribute('datetime', '2026-09-27T12:01:00Z');
    expect(container.querySelector('.mcp-access-lane[data-access="cli"]')).toHaveTextContent('Cet accès n’a pas encore été testé.');
    expect(screen.getByText('Utilisé par l’agent')).toBeInTheDocument();
    expect(container).not.toHaveTextContent('raw backend text');
  });

  it('tests only the selected project, and uses the bulk endpoint for all plugins', async () => {
    const alpha = makeConfig('alpha-config', 'alpha-server', 'Alpha plugin', {
      include_general: false, project_ids: ['p1'], project_names: ['Alpha'],
    });
    const beta = makeConfig('beta-config', 'beta-server', 'Beta plugin', {
      include_general: false, project_ids: ['p2'], project_names: ['Beta'],
    });
    const overview: McpOverview = {
      servers: [makeServer('alpha-server', 'Alpha plugin'), makeServer('beta-server', 'Beta plugin')],
      configs: [alpha, beta], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    vi.mocked(mcpsApi.probeConfig).mockResolvedValue({
      server_id: 'alpha-server', ready: true, checks: [{ id: 'mcp', label: 'MCP', ok: true, required: true, detail: 'raw', code: 'ok' }],
    });
    vi.mocked(mcpsApi.testAll).mockResolvedValue({ results: [] });
    wrap(<McpPage projects={[makeProject('p1', 'Alpha'), makeProject('p2', 'Beta')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    expect(screen.getByTestId('mcp-list-test-all')).toHaveAccessibleName('Tester tout');

    setFilter('Projet', 'p1');
    expect(screen.getByTestId('mcp-list-test-all')).toHaveAccessibleName('Tester le projet');
    await act(async () => { fireEvent.click(screen.getByTestId('mcp-list-test-all')); });
    expect(mcpsApi.probeConfig).toHaveBeenCalledTimes(1);
    expect(mcpsApi.probeConfig).toHaveBeenCalledWith('alpha-config');

    setFilter('Projet', '__all__');
    expect(screen.getByTestId('mcp-list-test-all')).toHaveAccessibleName('Tester tout');
    await act(async () => { fireEvent.click(screen.getByTestId('mcp-list-test-all')); });
    expect(mcpsApi.testAll).toHaveBeenCalledTimes(1);
  });

  it('previews a rescan before applying it', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    vi.mocked(mcpsApi.refresh)
      .mockResolvedValueOnce({ dry_run: true, configs_created: 2, configs_merged: 1, configs_deleted: 0, label_clashes: [], env_invalid: [], projects_affected: 1, overview })
      .mockResolvedValueOnce({ dry_run: false, configs_created: 2, configs_merged: 1, configs_deleted: 0, label_clashes: [], env_invalid: [], projects_affected: 1, projects_rewritten: 1, overview });
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    await act(async () => { fireEvent.click(screen.getByTestId('mcp-rescan-preview-button')); });
    expect(mcpsApi.refresh).toHaveBeenCalledWith(true);
    expect(screen.getByRole('region', { name: 'Aperçu du rescan' })).toHaveTextContent('2');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Appliquer le rescan' })); });
    expect(mcpsApi.refresh).toHaveBeenLastCalledWith(false);
  });

  // KT-1899 — one solid button per screen: Add on the overview, Test on a plugin.
  it('shows Add as the overview\'s one solid button, with Test all a neutral bar button', async () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [makeConfig('c1', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    expectOnePrimary('Ajouter un plugin');
    expect(screen.getByTestId('mcp-list-test-all')).toHaveAttribute('data-variant', 'neutral');
  });

  it('shows Test as an open plugin\'s one solid button, the list\'s Add turning neutral', async () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [makeConfig('c1', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('GitHub');
    await act(async () => {});
    expect(expectOnePrimary('Tester')).toHaveAttribute('data-testid', 'mcp-header-probe');
    expect(getAddPluginButton()).toHaveAttribute('data-variant', 'neutral');
  });

  it.each([
    [new Error('save unavailable'), /save unavailable/],
    [new ApiRequestError('Config not found', 'plugin_config_missing'), /Ces réglages de plugin n’existent plus/],
  ] as const)('surfaces a label save failure (%s) and keeps the editor open', async (failure, message) => {
    const config = makeConfig('c1', 'github', 'GitHub');
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [config], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    vi.mocked(mcpsApi.updateConfig).mockRejectedValueOnce(failure);
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('GitHub');
    fireEvent.click(screen.getByTestId('mcp-detail-menu'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Renommer' }));
    const input = screen.getByDisplayValue('GitHub');
    fireEvent.change(input, { target: { value: 'GitHub renamed' } });
    await act(async () => { fireEvent.blur(input); });

    expect(screen.getByText(message)).toBeInTheDocument();
    expect(screen.queryByText(/Config not found/)).not.toBeInTheDocument();
    expect(screen.getByDisplayValue('GitHub renamed')).toBeInTheDocument();
  });

  it('covers the narrow rail, empty overview, selection, and open menu on the real Plugins page', async () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const emptyOverview: McpOverview = {
      servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const view = wrap(<McpPage projects={[]} mcpOverview={emptyOverview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(screen.getByTestId('mcp-kronn-internal-card')).toBeInTheDocument();

    const config = makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' });
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [config], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    view.rerender(<I18nProvider><McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} /></I18nProvider>);
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    expect(screen.getByRole('menu')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Fermer la liste' }));
    expect(screen.getByRole('button', { name: 'Ouvrir la liste' })).toHaveClass('collection-shell-open');
    fireEvent.click(screen.getByRole('button', { name: 'Ouvrir la liste' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ }));
    expect(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ })).toBeChecked();
  });

  it('uses the shared title, favorites, collapse, and bulk-delete flow', async () => {
    const configs = [
      makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' }),
      makeConfig('c2', 'slack', 'Slack', { label: 'Slack Main' }),
    ];
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')],
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={vi.fn()} />);
    await act(async () => {});
    expect(screen.getByText('Plugins').closest('.collection-shell-title')).toHaveTextContent('Plugins · 2');
    const addPluginButton = document.querySelector('[data-tour-id="add-plugin-btn"]');
    // KT-1897 — the + is never solid: with nothing open, the detail's Add leads.
    expect(addPluginButton).toHaveAttribute('data-variant', 'neutral');
    expectOnePrimary('Ajouter un plugin');
    expect(addPluginButton).toHaveAccessibleName('Ajouter un plugin');
    expect(addPluginButton).toHaveTextContent(/^$/);
    fireEvent.click(screen.getByRole('button', { name: 'Ajouter aux favoris · GitHub Main' }));
    // KT-1896 — the favourite is the config's `pinned`, written through its API.
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('c1', { pinned: true });
    expect(localStorage.getItem('kronn:collection-favorites:plugins')).toBeNull();
    const favoritesSection = container.querySelector('[data-section-id="favorites"]') as HTMLElement;
    expect(favoritesSection).toBeInTheDocument();
    expect(within(favoritesSection).getByRole('button', { name: 'GitHub Main — Voir les détails' })).toBeInTheDocument();
    const favoritesHeader = within(favoritesSection).getByRole('button', { name: /Favoris\s*1/ });
    expect(favoritesHeader).toHaveClass('collection-section-toggle');
    fireEvent.click(favoritesHeader);
    expect(favoritesHeader).toHaveAttribute('aria-expanded', 'false');
    expect(within(favoritesSection).queryByRole('button', { name: 'GitHub Main — Voir les détails' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Slack Main.*sélectionné/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Supprimer la sélection' }));
    // KT-1895 — the ConfirmDialog names the count and the plugins first.
    const dialog = screen.getByRole('alertdialog', { name: 'Supprimer 2 plugins ?' });
    expect(dialog).toHaveAccessibleDescription('« GitHub Main » et « Slack Main »\nCette action est irréversible.');
    expect(mcpsApi.deleteConfig).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer 2 plugins' }));
    await act(async () => {});
    expect(mcpsApi.deleteConfig).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole('button', { name: 'Fermer la liste' }));
    expect(screen.queryByRole('complementary', { name: 'Plugins' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Ouvrir la liste' })).toHaveClass('collection-shell-sidebar-rail');
  });

  it('orders the list bar as help, Test all, add, more actions, then collapse (KT-1893)', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [makeConfig('c1', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const bar = container.querySelector('.collection-shell-title-actions') as HTMLElement;
    const order = Array.from(bar.querySelectorAll('button')).map(button =>
      button.dataset['tourId'] === 'add-plugin-btn' ? '+'
        : button.classList.contains('kr-context-help-trigger') ? '?'
          : button.classList.contains('collection-shell-collapse-button') ? '‹'
            : button.getAttribute('aria-label') ?? button.textContent);
    expect(order).toEqual(['?', 'Tester tout', '+', 'Plus d’actions', '‹']);
  });

  it('reads favourites from the config, never from this browser', () => {
    // A set left by an older version names c1: the list does not read it.
    localStorage.setItem('kronn:collection-favorites:plugins', JSON.stringify(['c1']));
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')],
      configs: [
        makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' }),
        makeConfig('c2', 'slack', 'Slack', { label: 'Slack Main', pinned: true }),
      ],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const favoritesSection = document.querySelector('[data-section-id="favorites"]') as HTMLElement;
    expect(within(favoritesSection).getByRole('button', { name: 'Slack Main — Voir les détails' })).toBeInTheDocument();
    expect(within(favoritesSection).queryByRole('button', { name: 'GitHub Main — Voir les détails' })).toBeNull();
  });

  it('uses the shared row menu and complete keyboard footer', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const config = makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' });
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [config], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const refetchMcps = vi.fn();
    const { container } = wrap(
      <McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={refetchMcps} />,
    );
    const row = screen.getByRole('button', { name: 'GitHub Main — Voir les détails' }).closest('.collection-row') as HTMLElement;
    fireEvent.click(within(row).getByRole('button', { name: 'Plus d’actions · GitHub Main' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Copier l’ID' }));
    await act(async () => {});
    expect(writeText).toHaveBeenCalledWith('c1');
    expect(screen.queryByRole('menuitem', { name: 'Supprimer cette config' })).toBeNull();
    expect(mcpsApi.deleteConfig).not.toHaveBeenCalled();

    const footer = container.querySelector('.disc-sidebar-footer') as HTMLElement;
    expect(footer).toHaveTextContent('Bibliothèque de plugins');
    expect(within(footer).getByText('↑↓')).toBeInTheDocument();
    expect(within(footer).getByText('/')).toBeInTheDocument();
  });

  it('lists every plugin once, Favorites first, with no project tree', () => {
    const configs = [
      makeConfig('global-config', 'global', 'Global plugin', {
        is_global: true,
        include_general: false,
        project_ids: ['p1', 'p2', 'p3'],
        project_names: ['Alpha', 'Beta', 'Gamma'],
      }),
      makeConfig('general-config', 'general', 'General plugin', { pinned: true }),
      makeConfig('shared-config', 'shared', 'Shared plugin', {
        include_general: false,
        project_ids: ['p1', 'p2'],
        project_names: ['Alpha', 'Beta'],
      }),
      makeConfig('orphan-config', 'orphan', 'Orphan plugin', {
        include_general: false,
      }),
    ];
    const overview: McpOverview = {
      servers: configs.map(config => makeServer(config.server_id, config.server_name)),
      configs,
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const projects = [makeProject('p1', 'Alpha'), makeProject('p2', 'Beta'), makeProject('p3', 'Gamma')];
    const first = wrap(<McpPage projects={projects} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    const list = first.container.querySelector('.collection-shell-sections') as HTMLElement;
    const topSections = list.querySelectorAll(':scope > .collection-section');
    expect(topSections).toHaveLength(2);
    expect(topSections[0]).toHaveAttribute('data-section-id', 'favorites');
    expect(topSections[1]).toHaveAttribute('data-section-id', 'all');
    expect(within(topSections[0] as HTMLElement).getByRole('button', { name: 'General plugin — Voir les détails' })).toBeInTheDocument();

    // A global plugin visible to three projects is still one row, and so is every other plugin.
    for (const label of ['Global plugin', 'General plugin', 'Shared plugin', 'Orphan plugin']) {
      expect(screen.getAllByRole('button', { name: `${label} — Voir les détails` })).toHaveLength(1);
    }
    expect(listedConfigIds(first.container)).toHaveLength(4);
    const globalRow = list.querySelector('[data-row-id="global-config"]') as HTMLElement;
    expect(within(globalRow).getByText('Tous les projets · 3 projets')).toBeInTheDocument();

    // No per-project tree, group or selector any more.
    expect(list.querySelector('.disc-sidebar-projects, .disc-project-tree')).toBeNull();
    expect(document.querySelector('.mcp-project-selector')).toBeNull();
    expect(screen.queryByRole('button', { name: /Sans projet/ })).toBeNull();
    expect(screen.queryByRole('button', { name: /Alpha/ })).toBeNull();

    const allHeader = screen.getByRole('button', { name: /Tous les plugins/ });
    fireEvent.click(allHeader);
    expect(allHeader).toHaveAttribute('aria-expanded', 'false');
    expect(within(topSections[1] as HTMLElement).queryByRole('button', { name: 'Shared plugin — Voir les détails' })).toBeNull();
    expect(JSON.parse(localStorage.getItem('kronn:mcpCollapsedGroups') ?? '[]')).toEqual(['all']);

    first.unmount();
    wrap(<McpPage projects={projects} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const restoredHeader = screen.getByRole('button', { name: /Tous les plugins/ });
    expect(restoredHeader).toHaveAttribute('aria-expanded', 'false');
    fireEvent.change(screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' }), {
      target: { value: 'Shared plugin' },
    });
    expect(restoredHeader).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('button', { name: 'Shared plugin — Voir les détails' })).toBeInTheDocument();
  });

  it('keeps favorite and recently tested plugins out of the full list', () => {
    const probe = [{ access: 'mcp' as const, ok: true, code: 'ok' as const, summary: '', tested_at: '2026-09-27T12:00:00Z' }];
    // KT-2335 — Recent shows from SMART_SECTIONS_MIN_ITEMS plugins, as in Projects and Discussions.
    const fillers = Array.from({ length: 17 }, (_, index) => makeConfig(`filler-${index}`, `filler${index}`, `Filler ${index}`));
    const configs = [
      makeConfig('fav-config', 'fav', 'Fav plugin', { last_probes: probe, pinned: true }),
      makeConfig('tested-config', 'tested', 'Tested plugin', { last_probes: probe }),
      makeConfig('plain-config', 'plain', 'Plain plugin'),
      ...fillers,
    ];
    const overview: McpOverview = {
      servers: configs.map(config => makeServer(config.server_id, config.server_name)),
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    const idsIn = (selector: string) => Array.from(
      container.querySelectorAll<HTMLElement>(`${selector} .collection-row`),
      row => row.dataset['rowId'],
    );
    expect(idsIn('[data-section-id="favorites"]')).toEqual(['fav-config']);
    expect(idsIn('[data-section-id="recent"]')).toEqual(['tested-config']);
    expect(idsIn('[data-section-id="all"]').sort()).toEqual(['plain-config', ...fillers.map(config => config.id)].sort());
    expect(listedConfigIds(container)).toHaveLength(20);
  });

  // KT-2335 — on a small catalogue Recent only split the list it belongs to.
  it('lists a recently tested plugin in the full list of a small catalogue', () => {
    const probe = [{ access: 'mcp' as const, ok: true, code: 'ok' as const, summary: '', tested_at: '2026-09-27T12:00:00Z' }];
    const configs = [
      makeConfig('fav-config', 'fav', 'Fav plugin', { last_probes: probe, pinned: true }),
      makeConfig('tested-config', 'tested', 'Tested plugin', { last_probes: probe }),
      makeConfig('plain-config', 'plain', 'Plain plugin'),
    ];
    const overview: McpOverview = {
      servers: configs.map(config => makeServer(config.server_id, config.server_name)),
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    expect(container.querySelector('[data-section-id="recent"]')).toBeNull();
    const all = Array.from(container.querySelectorAll<HTMLElement>('[data-section-id="all"] .collection-row'), row => row.dataset['rowId']);
    expect(all.sort()).toEqual(['plain-config', 'tested-config']);
    expect(listedConfigIds(container)).toHaveLength(3);
  });

  it('filters by project, health and local sync, and clears every filter at once', () => {
    const alpha = makeConfig('alpha-config', 'alpha', 'Alpha plugin', {
      include_general: false, project_ids: ['p1'], project_names: ['Alpha'],
      last_probes: [{ access: 'mcp', ok: true, code: 'ok', summary: '', tested_at: '2026-09-27T12:00:00Z' }],
    });
    const beta = makeConfig('beta-config', 'beta', 'Beta plugin', {
      include_general: false, project_ids: ['p2'], project_names: ['Beta'], secrets_broken: true,
    });
    const shared = makeConfig('shared-config', 'shared', 'Shared plugin', {
      is_global: true, include_general: false, host_sync: 'GlobalOnly',
    });
    const overview: McpOverview = {
      servers: [makeServer('alpha', 'Alpha plugin'), makeServer('beta', 'Beta plugin'), makeServer('shared', 'Shared plugin')],
      configs: [alpha, beta, shared], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[makeProject('p1', 'Alpha'), makeProject('p2', 'Beta')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const ids = () => listedConfigIds(container).sort();
    const trigger = screen.getByRole('button', { name: 'Filtres' });
    // The filters in force are chips under the field, with their own "Clear".
    const chipsClear = () => screen.queryByRole('group', { name: 'Filtres actifs' })
      ?.querySelector<HTMLButtonElement>('.collection-shell-clear') ?? null;

    expect(ids()).toEqual(['alpha-config', 'beta-config', 'shared-config']);
    expect(trigger).not.toHaveAttribute('data-active');

    // The popover offers Favourites only, Type, Project, Health and Local sync.
    openFilters();
    expect(screen.getByRole('switch', { name: 'Favoris seulement' })).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'Type' })).toBeInTheDocument();
    const projectOptions = within(screen.getByRole('combobox', { name: 'Projet' })).getAllByRole('option');
    expect(projectOptions.map(option => option.textContent)).toEqual(['Tous les projets', 'Sans projet', 'Alpha', 'Beta']);
    expect(within(screen.getByRole('combobox', { name: 'Santé' })).getAllByRole('option')).toHaveLength(4);
    expect(screen.getByRole('combobox', { name: 'Synchro locale' })).toBeInTheDocument();
    expect(chipsClear()).toBeNull();

    // Project: restricts the list, the summary and the test button.
    setFilter('Projet', 'p2');
    expect(ids()).toEqual(['beta-config', 'shared-config']);
    expect(screen.getByRole('heading', { name: 'Ce que reçoivent les agents de Beta' })).toBeInTheDocument();
    expect(screen.getByLabelText('Résumé de santé des plugins')).toHaveTextContent('2 plugins');
    expect(screen.getByTestId('mcp-list-test-all')).toHaveAccessibleName('Tester le projet');
    expect(pluginView().filters).toEqual({ project: 'p2' });

    // Health, then local sync, narrow it down further.
    setFilter('Santé', 'error');
    expect(ids()).toEqual(['beta-config']);
    expect(screen.getByLabelText('Résumé de santé des plugins')).toHaveTextContent('1 en erreur');
    setFilter('Synchro locale', 'local');
    expect(ids()).toEqual([]);
    expect(screen.getByText('Aucun plugin ne correspond à cette recherche ou à ces filtres.')).toBeInTheDocument();

    // The filter icon stays active while the panel is closed.
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(trigger).toHaveAttribute('data-active', 'true');

    // Clearing from the empty state resets every filter.
    fireEvent.click(within(container.querySelector('.ui-empty-state[data-kind="noResult"]') as HTMLElement)
      .getByRole('button', { name: 'Effacer les filtres' }));
    expect(ids()).toEqual(['alpha-config', 'beta-config', 'shared-config']);
    expect(trigger).not.toHaveAttribute('data-active');
    expect(screen.getByTestId('mcp-list-test-all')).toHaveAccessibleName('Tester tout');
    expect(pluginView().filters).toEqual({});
    openFilters();
    expect(screen.getByRole('combobox', { name: 'Type' })).toHaveValue('');
    expect(screen.getByRole('combobox', { name: 'Projet' })).toHaveValue('');
    expect(screen.getByRole('combobox', { name: 'Santé' })).toHaveValue('');
    expect(screen.getByRole('combobox', { name: 'Synchro locale' })).toHaveValue('');

    // ... and so does the "Clear" of the chips, which name each filter in force.
    setFilter('Projet', 'p1');
    setFilter('Santé', 'ok');
    expect(ids()).toEqual(['alpha-config']);
    const chips = screen.getByRole('group', { name: 'Filtres actifs' });
    expect(within(chips).getByText('Projet : Alpha')).toBeInTheDocument();
    expect(within(chips).getByText('Santé : Prêt')).toBeInTheDocument();
    fireEvent.click(chipsClear() as HTMLElement);
    expect(ids()).toEqual(['alpha-config', 'beta-config', 'shared-config']);
    openFilters();
    expect(screen.getByRole('combobox', { name: 'Projet' })).toHaveValue('');
    expect(screen.getByRole('combobox', { name: 'Santé' })).toHaveValue('');
    expect(chipsClear()).toBeNull();
  });

  it('falls back to all projects when the filtered project no longer exists', () => {
    const configs = [
      makeConfig('alpha-config', 'alpha', 'Alpha plugin', { include_general: false, project_ids: ['p1'], project_names: ['Alpha'] }),
      makeConfig('beta-config', 'beta', 'Beta plugin', { include_general: false, project_ids: ['p2'], project_names: ['Beta'] }),
    ];
    const overview: McpOverview = {
      servers: [makeServer('alpha', 'Alpha plugin'), makeServer('beta', 'Beta plugin')],
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const view = wrap(<McpPage projects={[makeProject('p1', 'Alpha'), makeProject('p2', 'Beta')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    setFilter('Projet', 'p1');
    expect(listedConfigIds(view.container)).toEqual(['alpha-config']);

    view.rerender(<I18nProvider>
      <McpPage projects={[makeProject('p2', 'Beta')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />
    </I18nProvider>);
    expect(listedConfigIds(view.container).sort()).toEqual(['alpha-config', 'beta-config']);
    expect(screen.getByTestId('mcp-list-test-all')).toHaveAccessibleName('Tester tout');
  });

  it('opens plugin creation in an accessible modal and restores focus when it closes', () => {
    const overview: McpOverview = {
      servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const trigger = getAddPluginButton();

    fireEvent.click(trigger);
    const dialog = screen.getByRole('dialog', { name: 'Ajouter un plugin' });
    expect(dialog).toHaveAttribute('aria-modal', 'true');
    expect(dialog).toHaveClass('mcp-add-modal');
    expect(dialog.parentElement).toHaveClass('mcp-add-modal-backdrop');
    expect(dialog.querySelector('input')).toHaveFocus();

    fireEvent.keyDown(dialog, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: 'Ajouter un plugin' })).toBeNull();
    expect(trigger).toHaveFocus();

    fireEvent.click(trigger);
    fireEvent.mouseDown(screen.getByTestId('mcp-add-modal-backdrop'));
    expect(screen.queryByRole('dialog', { name: 'Ajouter un plugin' })).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it('uses compact Discussion-style identity, metadata, and actions on plugin rows', () => {
    const configs = [
      makeConfig('c1', 'github', 'GitHub', {
        label: 'GitHub Main',
        env_keys: ['GITHUB_TOKEN'],
        project_ids: ['p1'],
        project_names: ['my-app'],
        host_sync: 'GlobalOnly',
      }),
    ];
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs,
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(
      <McpPage projects={[makeProject('p1', 'my-app')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />,
    );

    const openRow = screen.getAllByRole('button', { name: 'GitHub Main — Voir les détails' })[0];
    const pluginRow = openRow.closest('.collection-row');
    expect(pluginRow).toHaveAttribute('data-row-id', 'c1');
    expect(pluginRow).toHaveTextContent('GitHub Main');
    expect(pluginRow).toHaveTextContent('GitHub · Général · 1 projet');
    expect(within(openRow).getByText('🔌 MCP')).toHaveAttribute('title');
    expect(pluginRow).toHaveTextContent('CLI locales');
    expect(pluginRow).toHaveTextContent('1 clé');
    expect(within(openRow).getByTestId('mcp-row-health')).toHaveTextContent('À vérifier');
    expect(openRow).toHaveClass('collection-shell-row-button', 'collection-row-open');
    expect(within(pluginRow as HTMLElement).getByRole('button', { name: 'Ajouter aux favoris · GitHub Main' })).toBeInTheDocument();
  });

  it('opens plugin details in the shared collection detail pane and renders the real probe result', async () => {
    const server = makeServer('mcp-fastly', 'Fastly');
    const config = makeConfig('fastly-config', 'mcp-fastly', 'Fastly');
    const overview: McpOverview = {
      servers: [server],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    const probeResponse: McpProbeResponse = {
      server_id: 'mcp-fastly',
      ready: true,
      checks: [
        { id: 'cli', label: 'Fastly CLI', ok: true, required: true, detail: 'Fastly CLI version 15.4.0', code: 'ok' },
        { id: 'api', label: 'Fastly API', ok: true, required: true, detail: 'Authenticated API request succeeded', code: 'ok' },
        { id: 'mcp', label: 'Fastly MCP', ok: false, required: false, detail: 'Optional exploratory MCP is unavailable', code: 'cli_missing' },
      ],
    };
    let resolveProbe!: (response: McpProbeResponse) => void;
    const probePromise = new Promise<McpProbeResponse>((resolve) => {
      resolveProbe = resolve;
    });
    (mcpsApi.probeConfig as ReturnType<typeof vi.fn>).mockReturnValueOnce(probePromise);

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Fastly — Voir les détails' }));

    expect(document.querySelector('.collection-shell')).not.toBeNull();
    expect(document.querySelector('.mcp-detail-inline')).not.toBeNull();
    expect(document.querySelector('.mcp-modal-overlay')).toBeNull();
    expect(document.querySelector('[data-testid="mcp-plugin-probe"]')).not.toBeNull();

    const probeButton = screen.getByTestId('mcp-probe-button');
    fireEvent.click(probeButton);
    fireEvent.click(probeButton);
    expect(mcpsApi.probeConfig).toHaveBeenCalledTimes(1);

    await act(async () => resolveProbe(probeResponse));

    expect(mcpsApi.probeConfig).toHaveBeenCalledWith('fastly-config');
    expect(screen.getByTestId('mcp-probe-status')).toHaveTextContent('Prêt');
    expect(screen.getAllByText('Accès vérifié.').length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText('Optionnel')).toBeTruthy();
    expect(screen.getAllByText('Le CLI requis n’est pas installé.').length).toBeGreaterThan(0);
  });

  it('surfaces registry drift with stored and expected key names', () => {
    const server = makeServer('api-chartbeat', 'Chartbeat');
    server.transport = 'ApiOnly';
    const config = makeConfig('chartbeat-config', 'api-chartbeat', 'Chartbeat', {
      env_keys: ['CHARTBEAT_API_KEY', 'LEGACY_HOST'],
      registry_drift: {
        orphaned: false,
        stored_env_keys: ['CHARTBEAT_API_KEY', 'LEGACY_HOST'],
        expected_env_keys: ['CHARTBEAT_API_KEY', 'CHARTBEAT_HOST'],
        unexpected_env_keys: ['LEGACY_HOST'],
        missing_env_keys: ['CHARTBEAT_HOST'],
      },
    });
    const overview: McpOverview = {
      servers: [server], configs: [config], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(screen.getByRole('button', { name: 'Chartbeat — Voir les détails' })).toHaveTextContent('Config obsolète');
    fireEvent.click(screen.getByRole('button', { name: 'Chartbeat — Voir les détails' }));

    const warning = screen.getByTestId('mcp-registry-drift');
    expect(warning).toHaveTextContent('Clés de configuration désynchronisées');
    expect(warning).toHaveTextContent('CHARTBEAT_API_KEY, LEGACY_HOST');
    expect(warning).toHaveTextContent('CHARTBEAT_API_KEY, CHARTBEAT_HOST');
    expect(warning).toHaveTextContent('Kronn ne renomme ni ne supprime');
  });

  it('names the known replacement for an orphaned Microsoft 365 config', () => {
    const config = makeConfig('legacy-m365', 'mcp-microsoft-365', 'Microsoft 365', {
      registry_drift: {
        orphaned: true,
        stored_env_keys: ['MICROSOFT_CLIENT_ID'],
        expected_env_keys: [],
        unexpected_env_keys: ['MICROSOFT_CLIENT_ID'],
        missing_env_keys: [],
        replacement_server_id: 'api-microsoft-365',
      },
    });
    const overview: McpOverview = {
      servers: [makeServer('mcp-microsoft-365', 'Microsoft 365')],
      configs: [config], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Microsoft 365 — Voir les détails' }));

    const warning = screen.getByTestId('mcp-registry-drift');
    expect(warning).toHaveTextContent('Ancienne configuration de plugin détectée');
    expect(warning).toHaveTextContent('mcp-microsoft-365');
    expect(warning).toHaveTextContent('api-microsoft-365');
  });

  it('uses shared collection search and selection for plugin details', async () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('github-config', 'github', 'GitHub')],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const search = screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' });
    fireEvent.change(search, { target: { value: 'missing' } });
    expect(screen.queryByRole('button', { name: 'GitHub — Voir les détails' })).toBeNull();
    fireEvent.change(search, { target: { value: 'github' } });
    fireEvent.click(screen.getByRole('button', { name: 'GitHub — Voir les détails' }));
    expect(document.querySelector('.collection-row[data-selected="true"]')).not.toBeNull();
    expect(document.querySelector('.mcp-detail-inline')).not.toBeNull();
  });

  it('reports every selection to the owner of the address, and follows what it is given', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('linear', 'Linear')],
      configs: [makeConfig('github-config', 'github', 'GitHub'), makeConfig('linear-config', 'linear', 'Linear')],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    const onSelectedConfigChange = vi.fn();
    const page = (selectedConfigId: string | null) => (
      <McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop}
        selectedConfigId={selectedConfigId} onSelectedConfigChange={onSelectedConfigChange} />
    );
    const view = wrap(page(null));

    // Controlled: the page asks, and opens nothing until it is given the config.
    openPlugin('GitHub');
    expect(onSelectedConfigChange).toHaveBeenCalledWith('github-config', 'change');
    expect(document.querySelector('.collection-row[data-selected="true"]')).toBeNull();

    view.rerender(<I18nProvider>{page('github-config')}</I18nProvider>);
    expect(document.querySelector('.collection-row[data-selected="true"]')).toHaveAttribute('data-row-id', 'github-config');

    // Back, a link: the address changes without a click in the page.
    view.rerender(<I18nProvider>{page('linear-config')}</I18nProvider>);
    expect(document.querySelector('.collection-row[data-selected="true"]')).toHaveAttribute('data-row-id', 'linear-config');
    expect(onSelectedConfigChange).toHaveBeenCalledTimes(1);
  });

  it('opens a link to a plugin on a phone on that plugin, and closes the open list when a link names another (KT-2320)', () => {
    vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('linear', 'Linear')],
      configs: [makeConfig('github-config', 'github', 'GitHub'), makeConfig('linear-config', 'linear', 'Linear')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const page = (selectedConfigId: string | null) => (
      <McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop}
        selectedConfigId={selectedConfigId} onSelectedConfigChange={vi.fn()} />
    );
    const list = () => screen.queryByRole('complementary', { name: 'Plugins' });
    const view = wrap(page('github-config'));
    expect(list()).toBeNull();
    expect(document.querySelector('.mcp-detail-inline')).not.toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Ouvrir la liste' }));
    expect(list()).toBeInTheDocument();

    view.rerender(<I18nProvider>{page('linear-config')}</I18nProvider>);
    expect(list()).toBeNull();
    expect(screen.getByRole('button', { name: 'Ouvrir la liste' })).toHaveClass('collection-shell-open');
  });

  it('lets go of an owned selection that no longer matches the search', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('github-config', 'github', 'GitHub')],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    const onSelectedConfigChange = vi.fn();
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop}
      selectedConfigId="github-config" onSelectedConfigChange={onSelectedConfigChange} />);

    fireEvent.change(screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' }), { target: { value: 'missing' } });

    expect(onSelectedConfigChange).toHaveBeenCalledWith(null, 'change');
  });

  it('keeps an owned selection the overview has not answered for yet, and lets go of one it does not know', () => {
    const empty: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const loaded: McpOverview = {
      ...empty, servers: [makeServer('github', 'GitHub')], configs: [makeConfig('github-config', 'github', 'GitHub')],
    };
    const onSelectedConfigChange = vi.fn();
    const page = (overview: McpOverview, overviewLoaded: boolean) => (
      <McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} overviewLoaded={overviewLoaded}
        selectedConfigId="gone-config" onSelectedConfigChange={onSelectedConfigChange} />
    );
    const view = wrap(page(empty, false));
    expect(onSelectedConfigChange).not.toHaveBeenCalled();

    view.rerender(<I18nProvider>{page(loaded, true)}</I18nProvider>);
    expect(onSelectedConfigChange).toHaveBeenCalledExactlyOnceWith(null, 'restore');
  });

  it('keeps plugin search compact and reveals filtering and sorting below it', () => {
    const githubServer = makeServer('github', 'GitHub');
    const chartbeatServer = makeServer('api-chartbeat', 'Chartbeat');
    chartbeatServer.transport = 'ApiOnly';
    const overview: McpOverview = {
      servers: [githubServer, chartbeatServer],
      configs: [
        makeConfig('github-config', 'github', 'GitHub'),
        makeConfig('chartbeat-config', 'api-chartbeat', 'Chartbeat', {
          interfaces: ['api'],
          effective_kind: 'api',
          effective_preferred_interface: 'api',
        }),
      ],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    const { container } = wrap(
      <McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />,
    );
    const search = screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' });
    const searchHeader = search.closest('.collection-shell-header');
    const filterTrigger = screen.getByRole('button', { name: 'Filtres' });

    // KT-1893 — the shell's filter button; the sort left the bar for the "…" menu.
    expect(filterTrigger).toHaveClass('collection-shell-filter-action');
    expect(screen.queryByRole('button', { name: 'Trier les plugins' })).toBeNull();
    expect(filterTrigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('dialog', { name: 'Filtres' })).toBeNull();

    fireEvent.keyDown(window, { key: '/' });
    expect(search).toHaveFocus();
    fireEvent.change(search, { target: { value: 'missing' } });
    fireEvent.click(within(searchHeader as HTMLElement).getByRole('button', { name: 'Effacer la recherche' }));
    expect(search).toHaveValue('');

    fireEvent.click(filterTrigger);
    expect(filterTrigger).toHaveAttribute('aria-expanded', 'true');
    // The popover opens under the field, inside the list.
    const filterOptions = screen.getByRole('dialog', { name: 'Filtres' });
    expect(filterOptions.closest('.collection-shell-header')).toBe(searchHeader);

    fireEvent.change(screen.getByRole('combobox', { name: 'Type' }), {
      target: { value: 'api' },
    });
    expect(screen.getByRole('button', { name: 'Chartbeat — Voir les détails' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'GitHub — Voir les détails' })).toBeNull();

    fireEvent.change(screen.getByRole('combobox', { name: 'Type' }), {
      target: { value: '' },
    });
    fireEvent.click(filterTrigger);
    expect(screen.queryByRole('dialog', { name: 'Filtres' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    const sortGroup = screen.getByRole('group', { name: 'Trier par' });
    expect(within(sortGroup).getByRole('menuitemradio', { name: 'Nom' })).toHaveAttribute('aria-checked', 'true');
    const rowLabels = () => [...container.querySelectorAll('.collection-shell-row-button')]
      .map(row => row.textContent);
    expect(rowLabels()[0]).toContain('Chartbeat');
    fireEvent.click(within(sortGroup).getByRole('menuitemcheckbox', { name: 'Ordre inversé' }));
    expect(rowLabels()[0]).toContain('GitHub');
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('contains the filter popover without imposing an intrinsic sidebar width', () => {
    // KT-1894 — the shell's popover, the same on every list: pinned to the
    // list's two edges, never sized by its content.
    const css = readFileSync(resolve(process.cwd(), 'src/components/CollectionShell.css'), 'utf8');
    const panelRule = css.match(/\.collection-shell-filter-panel\s*\{([^}]+)\}/)?.[1] ?? '';
    expect(panelRule).toContain('position: absolute');
    expect(panelRule).toMatch(/right: 12px; left: 12px/);
    expect(panelRule).not.toMatch(/(^|[\s;])(min-)?width:/);
  });

  it('moves the former sort direction and project filter into the saved view, once (KT-1894)', () => {
    localStorage.setItem('kronn:mcpSort', 'za');
    localStorage.setItem('kronn:mcpSelectedProject', 'p2');
    const configs = [
      makeConfig('alpha-config', 'alpha', 'Alpha plugin', { include_general: false, project_ids: ['p2'], project_names: ['Beta'] }),
      makeConfig('beta-config', 'beta', 'Beta plugin', { include_general: false, project_ids: ['p2'], project_names: ['Beta'] }),
      makeConfig('other-config', 'other', 'Other plugin', { include_general: false, project_ids: ['p1'], project_names: ['Alpha'] }),
    ];
    const overview: McpOverview = {
      servers: [makeServer('alpha', 'Alpha plugin'), makeServer('beta', 'Beta plugin'), makeServer('other', 'Other plugin')],
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[makeProject('p1', 'Alpha'), makeProject('p2', 'Beta')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(listedConfigIds(container)).toEqual(['beta-config', 'alpha-config']);
    expect(pluginView()).toMatchObject({ sort: 'name', sortReversed: true, filters: { project: 'p2' } });
    expect(localStorage.getItem('kronn:mcpSort')).toBeNull();
    expect(localStorage.getItem('kronn:mcpSelectedProject')).toBeNull();
  });

  it('keeps plugin rows in the shared keyboard and active-row contract', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')],
      configs: [
        makeConfig('github-config', 'github', 'GitHub'),
        makeConfig('slack-config', 'slack', 'Slack'),
      ],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const github = screen.getByRole('button', { name: 'GitHub — Voir les détails' });
    const slack = screen.getByRole('button', { name: 'Slack — Voir les détails' });

    github.focus();
    fireEvent.keyDown(github, { key: 'ArrowDown' });
    expect(slack).toHaveFocus();
    fireEvent.click(slack);
    expect(slack).toHaveAttribute('aria-current', 'true');
    expect(document.querySelector('.mcp-detail-inline')).not.toBeNull();
  });

  it('opens a plugin row in a new tab on a Ctrl-click, without selecting it', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')],
      configs: [
        makeConfig('github-config', 'github', 'GitHub'),
        makeConfig('slack-config', 'slack', 'Slack'),
      ],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    const slack = screen.getByRole('button', { name: 'Slack — Voir les détails' });
    fireEvent.click(slack, { ctrlKey: true });

    expect(open).toHaveBeenCalledWith(`${window.location.origin}/plugins/slack-config`, '_blank', 'noopener,noreferrer');
    expect(slack).not.toHaveAttribute('aria-current', 'true');
    open.mockRestore();
  });

  it('clears a plugin selection when filtering hides its configuration', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('github-config', 'github', 'GitHub')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'GitHub — Voir les détails' }));
    expect(document.querySelector('.mcp-detail-inline')).not.toBeNull();
    act(() => {
      fireEvent.change(screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' }), { target: { value: 'missing' } });
    });
    expect(document.querySelector('.mcp-detail-inline')).toBeNull();
  });

  it('starts bulk selection through the shared collection menu', () => {
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')],
      configs: [makeConfig('github-config', 'github', 'GitHub')],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    expect(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' })).toBeTruthy();
  });

  it('shows real plugin capabilities and persists only selectable preferences', async () => {
    vi.useRealTimers();
    const server: McpServer = {
      ...makeServer('mcp-fastly', 'Fastly'),
      api_spec: {
        base_url: 'https://api.fastly.com',
        auth: 'None',
        endpoints: [],
        docs_url: null,
        config_keys: [],
      },
    };
    const definition: McpDefinition = {
      id: 'mcp-fastly',
      name: 'Fastly',
      description: 'Fastly hybrid',
      transport: server.transport,
      env_keys: [],
      tags: ['cli', 'api'],
      token_url: null,
      token_help: null,
      publisher: 'Fastly',
      official: true,
      ...(server.api_spec === undefined ? {} : { api_spec: server.api_spec }),
    };
    const config = makeConfig('fastly-config', 'mcp-fastly', 'Fastly', {
      preferred_interface: 'api',
      interfaces: ['api', 'mcp', 'cli'],
      effective_kind: 'cli',
      effective_preferred_interface: 'api',
    });
    const overview: McpOverview = {
      servers: [server],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    const refetch = vi.fn().mockResolvedValue(undefined);
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockResolvedValue(config);

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[definition]} refetchMcps={refetch} />);
    fireEvent.click(screen.getByRole('button', { name: 'Fastly — Voir les détails' }));

    const chips = document.querySelectorAll('.mcp-interface-chip[data-available="true"]');
    expect(Array.from(chips).map(chip => chip.getAttribute('data-interface'))).toEqual([
      'api',
      'mcp',
      'cli',
    ]);
    const select = screen.getByTestId('mcp-preferred-interface') as HTMLSelectElement;
    expect(Array.from(select.options).map(option => option.value)).toEqual(['api', 'mcp', 'cli']);

    fireEvent.change(select, { target: { value: 'cli' } });
    await act(async () => {});
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('fastly-config', {
      preferred_interface: 'cli',
    });
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it('collapses preference choices for a single-interface plugin', () => {
    const server: McpServer = {
      ...makeServer('api-only', 'API only'),
      transport: 'ApiOnly',
      api_spec: {
        base_url: 'https://example.test',
        auth: 'None',
        endpoints: [],
        docs_url: null,
        config_keys: [],
      },
    };
    const overview: McpOverview = {
      servers: [server],
      configs: [makeConfig('api-config', 'api-only', 'API only', {
        preferred_interface: 'api',
        interfaces: ['api'],
        effective_kind: 'api',
        effective_preferred_interface: 'api',
      })],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'API only — Voir les détails' }));
    const select = screen.getByTestId('mcp-preferred-interface') as HTMLSelectElement;
    expect(select).toBeDisabled();
    expect(Array.from(select.options).map(option => option.value)).toEqual(['api']);
  });

  it('swaps the open panel to another plugin in a single click', () => {
    const overview: McpOverview = {
      servers: [makeServer('a', 'Alpha'), makeServer('b', 'Bravo')],
      configs: [makeConfig('cfg-a', 'a', 'Alpha'), makeConfig('cfg-b', 'b', 'Bravo')],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Alpha — Voir les détails' }));
    expect(document.querySelector('[data-testid="mcp-plugin-detail"]')).toHaveAttribute('aria-label', 'Alpha');
    // KT-1898 — the plugin is a centre detail: its name is the page h1, the overview gives way.
    expect(screen.getByRole('heading', { level: 1, name: 'Alpha' })).toBeInTheDocument();
    expect(document.querySelector('.mcp-project-overview')).toBeNull();

    // No close step: the second card is reachable because nothing blocks it.
    fireEvent.click(screen.getByRole('button', { name: 'Bravo — Voir les détails' }));
    const details = document.querySelectorAll('[data-testid="mcp-plugin-detail"]');
    expect(details).toHaveLength(1);
    expect(details[0]).toHaveAttribute('aria-label', 'Bravo');
  });

  it('combines plugin type filtering with criterion and direction sorting', () => {
    const mcpServer = makeServer('mcp', 'MCP server');
    const apiServer: McpServer = {
      ...makeServer('api', 'API server'),
      transport: 'ApiOnly',
    };
    const cliServer = makeServer('cli', 'CLI server');
    const cliDefinition: McpDefinition = {
      id: 'cli',
      name: 'CLI server',
      description: 'CLI server',
      transport: cliServer.transport,
      env_keys: [],
      tags: ['cli'],
      token_url: null,
      token_help: null,
      publisher: 'Kronn',
      official: false,
    };
    const overview: McpOverview = {
      servers: [mcpServer, apiServer, cliServer],
      configs: [
        makeConfig('mcp-config', 'mcp', 'MCP server', { label: 'Zulu MCP', interfaces: ['mcp'], effective_kind: 'mcp' }),
        makeConfig('api-config', 'api', 'API server', { label: 'Alpha API', interfaces: ['api'], effective_kind: 'api' }),
        makeConfig('cli-config', 'cli', 'CLI server', { label: 'Beta CLI', interfaces: ['mcp', 'cli'], effective_kind: 'cli' }),
      ],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(
      <McpPage projects={[]} mcpOverview={overview} mcpRegistry={[cliDefinition]} refetchMcps={noop} />,
    );
    const cardOrder = () => Array.from(
      container.querySelectorAll<HTMLElement>('.collection-row'),
      card => card.dataset['rowId'],
    ).filter((id): id is string => id !== undefined);

    expect(cardOrder()).toEqual(['api-config', 'cli-config', 'mcp-config']);
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    fireEvent.click(screen.getByRole('menuitemradio', { name: 'Type de plugin' }));
    expect(cardOrder()).toEqual(['mcp-config', 'api-config', 'cli-config']);

    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Ordre inversé' }));
    expect(cardOrder()).toEqual(['cli-config', 'api-config', 'mcp-config']);
    // KT-1894 — the sort is part of the list's saved view.
    expect(pluginView()).toMatchObject({ sort: 'kind', sortReversed: true });

    fireEvent.click(screen.getByRole('button', { name: 'Filtres' }));
    fireEvent.change(screen.getByRole('combobox', { name: 'Type' }), {
      target: { value: 'api' },
    });
    expect(cardOrder()).toEqual(['api-config']);
    expect(screen.queryByTestId('mcp-kronn-internal-card')).not.toBeInTheDocument();
  });

  it('shows global scope badge on global config', () => {
    const configs = [
      makeConfig('c1', 'github', 'GitHub', { is_global: true }),
    ];
    const overview: McpOverview = { servers: [makeServer('github', 'GitHub')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Global badge should be rendered on the card
    expect(container.textContent).toContain('Tous les projets');
  });

  it('flags an orphan config and repairs it by enabling General scope', async () => {
    vi.mocked(mcpsApi.updateConfig).mockClear();
    const config = makeConfig('resend-config', 'resend', 'Resend', {
      include_general: false,
      project_ids: [],
    });
    vi.mocked(mcpsApi.updateConfig).mockResolvedValue({
      ...config,
      include_general: true,
    });
    const overview: McpOverview = {
      servers: [makeServer('resend', 'Resend')],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    fireEvent.click(screen.getByRole('button', { name: 'Resend — Voir les détails' }));
    expect(screen.getByRole('alert')).toHaveTextContent('Cette configuration n’est visible par aucun agent');

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Rendre visible dans Général' }));
    });
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('resend-config', {
      include_general: true,
    });
  });

  it('does not let the user remove the last agent scope', async () => {
    vi.mocked(mcpsApi.updateConfig).mockClear();
    const config = makeConfig('general-only', 'resend', 'Resend', {
      include_general: true,
      project_ids: [],
    });
    const overview: McpOverview = {
      servers: [makeServer('resend', 'Resend')],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Resend — Voir les détails' }));

    await act(async () => {
      fireEvent.click(screen.getByTitle('Désactiver pour les discussions sans projet'));
    });
    expect(mcpsApi.updateConfig).not.toHaveBeenCalled();
    expect(screen.getByText('Choisissez au moins une portée avant de retirer la dernière.')).toBeInTheDocument();
  });

  it('a declined code on a scope toggle keeps the stored scope, with no error (KT-2342)', async () => {
    vi.mocked(mcpsApi.updateConfig).mockClear();
    vi.mocked(mcpsApi.updateConfig).mockRejectedValueOnce(declined());
    const refetch = vi.fn();
    const config = makeConfig('general-only', 'resend', 'Resend', {
      include_general: true,
      project_ids: [],
    });
    const overview: McpOverview = {
      servers: [makeServer('resend', 'Resend')],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={refetch} />);
    fireEvent.click(screen.getByRole('button', { name: 'Resend — Voir les détails' }));

    await act(async () => {
      fireEvent.click(screen.getByTitle('Activer sur tous les projets'));
    });
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('general-only', { is_global: true });
    expect(refetch).not.toHaveBeenCalled();
    expect(screen.queryByText(/Échec de l'opération/)).toBeNull();
  });

  it('"Add MCP" button opens the add form', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'test-mcp', name: 'Test MCP', description: 'A test server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Anthropic', official: false },
    ];
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);

    const addBtn = getAddPluginButton();
    fireEvent.click(addBtn);

    // The registry entry should now be visible
    expect(document.body.textContent).toContain('Test MCP');
    expect(document.body.textContent).toContain('A test server');
  });

  // KT-2625 — a plugin that signs in through the browser has no key to ask for,
  // and one whose keys changed asks for the new ones only.
  describe('a plugin whose sign-in changed (KT-2625)', () => {
    const definition = (id: string, name: string, extra: Partial<McpDefinition>): McpDefinition => ({
      id, name, description: name, transport: { Streamable: { url: `https://mcp.example.com/${id}` } },
      env_keys: [], tags: ['database'], token_url: null, token_help: null, publisher: name, official: true, ...extra,
    } as McpDefinition);
    const neon = definition('mcp-neon', 'Neon', { token_help: 'OAuth via browser on first connection' });
    const bigquery = definition('mcp-bigquery', 'BigQuery', {
      env_keys: ['BIGQUERY_PROJECT'], token_url: 'https://console.example.com', token_help: 'Not available on Linux ARM64',
    });
    const drift = (stored: string[], expected: string[]) => ({
      orphaned: false, stored_env_keys: stored, expected_env_keys: expected,
      unexpected_env_keys: stored.filter(k => !expected.includes(k)),
      missing_env_keys: expected.filter(k => !stored.includes(k)),
    });
    const overview: McpOverview = {
      servers: [makeServer('mcp-neon', 'Neon'), makeServer('mcp-bigquery', 'BigQuery')],
      configs: [
        makeConfig('old-neon', 'mcp-neon', 'Neon', { env_keys: ['NEON_API_KEY'], registry_drift: drift(['NEON_API_KEY'], []) }),
        makeConfig('old-bq', 'mcp-bigquery', 'BigQuery', { env_keys: ['GOOGLE_PROJECT_ID'], registry_drift: drift(['GOOGLE_PROJECT_ID'], ['BIGQUERY_PROJECT']) }),
      ],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const show = () => wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[neon, bigquery]} refetchMcps={noop} />);
    const pick = (name: string) => {
      fireEvent.click(getAddPluginButton());
      const card = [...document.querySelectorAll<HTMLElement>('.mcp-registry-card')].find(c => c.querySelector('.mcp-registry-card-name')?.textContent === name)!;
      const badge = card.querySelector('.mcp-credential-kind');
      fireEvent.click(card);
      return badge;
    };

    it('adds a browser sign-in plugin with its help and no field, even with an older config', () => {
      show();
      expect(pick('Neon')).toBeNull();
      const block = document.querySelector<HTMLElement>('.mcp-credential-fields')!;
      expect(block).toHaveTextContent('Connexion');
      expect(block).toHaveTextContent('OAuth via browser on first connection');
      expect(block.querySelector('input')).toBeNull();
      expect(block.querySelector('.mcp-credential-explainer')).toBeNull();
    });

    it.each([[[]], [['NEON_API_KEY']]])('says the local CLI holds the connection when no key is asked (stored: %j)', stored => {
      const clean = { ...overview, configs: [makeConfig('new-neon', 'mcp-neon', 'Neon', { env_keys: stored })] };
      wrap(<McpPage projects={[]} mcpOverview={clean} mcpRegistry={[neon]} refetchMcps={noop} />);
      openPlugin('Neon');
      const origin = document.querySelector('.mcp-credential-origin-row')!;
      expect(origin).toHaveTextContent('Connexion propre au CLI local.');
      const block = document.querySelector('.mcp-credential-fields')!;
      expect(block).toHaveTextContent('Connexion');
      expect(block).not.toHaveTextContent('Utilisé directement par Kronn');
      expect(block.querySelectorAll('input')).toHaveLength(stored.length);
    });

    it('asks for the new variable only, with the help beside the link', () => {
      show();
      expect(pick('BigQuery')).not.toBeNull();
      const block = document.querySelector<HTMLElement>('.mcp-credential-fields')!;
      expect(block).toHaveTextContent('BIGQUERY_PROJECT');
      expect(block).not.toHaveTextContent('GOOGLE_PROJECT_ID');
      expect(block).toHaveTextContent('Not available on Linux ARM64');
      expect(within(block).getByRole('link')).toHaveAttribute('href', 'https://console.example.com');
    });

    it('keeps the old value of an existing config and lets its owner remove it', async () => {
      vi.mocked(mcpsApi.revealSecrets).mockResolvedValue([{ key: 'GOOGLE_PROJECT_ID', masked_value: 'old-project' }] as never);
      show();
      openPlugin('BigQuery');
      const block = document.querySelector<HTMLElement>('.mcp-credential-fields')!;
      expect(block).toHaveTextContent('GOOGLE_PROJECT_ID');
      expect(block).toHaveTextContent('BIGQUERY_PROJECT');
      expect(screen.queryByTestId('mcp-env-invalid-remove')).toBeNull();
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Modifier les clés' })); });
      fireEvent.click(screen.getByTestId('mcp-env-invalid-remove'));
      expect(block).not.toHaveTextContent('GOOGLE_PROJECT_ID');
      expect(block).toHaveTextContent('BIGQUERY_PROJECT');
      expect(mcpsApi.updateConfig).not.toHaveBeenCalled();
    });
  });

  it('makes every registry card a keyboard stop that Enter or Space opens (KT-2006)', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'test-mcp', name: 'Test MCP', description: 'A test server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Anthropic', official: true },
      { id: 'other-mcp', name: 'Other MCP', description: 'Another server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Someone', official: false },
    ];
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());

    const grid = document.querySelector<HTMLElement>('.mcp-registry-grid');
    if (!grid) throw new Error('registry grid not found');
    const cards = Array.from(grid.querySelectorAll<HTMLElement>('.mcp-registry-card'));
    expect(cards.length).toBeGreaterThanOrEqual(2);
    for (const card of cards) {
      expect(card).toHaveAttribute('role', 'button');
      expect(card).toHaveAttribute('tabindex', '0');
    }

    // A key from a card's content is not the card's own: nothing opens.
    const testCard = cards.find(card => card.textContent?.includes('Test MCP'));
    if (!testCard) throw new Error('Test MCP card not found');
    fireEvent.keyDown(testCard.querySelector('.mcp-registry-card-name')!, { key: 'Enter' });
    expect(document.querySelector('.mcp-registry-grid')).not.toBeNull();

    testCard.focus();
    expect(testCard).toHaveFocus();
    fireEvent.keyDown(testCard, { key: 'Enter' });
    expect(document.querySelector('.mcp-registry-grid')).toBeNull();
    expect(screen.getByDisplayValue('Test MCP')).toBeInTheDocument();
  });

  it('opens a registry card with Space as well (KT-2006)', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'test-mcp', name: 'Test MCP', description: 'A test server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Anthropic', official: true },
    ];
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());

    const card = Array.from(document.querySelectorAll<HTMLElement>('.mcp-registry-card'))
      .find(c => c.textContent?.includes('Test MCP'));
    if (!card) throw new Error('Test MCP card not found');
    fireEvent.keyDown(card, { key: ' ' });
    expect(document.querySelector('.mcp-registry-grid')).toBeNull();
    expect(screen.getByDisplayValue('Test MCP')).toBeInTheDocument();
  });

  describe('focus between the registry and the configuration step (KT-2006 review)', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'test-mcp', name: 'Test MCP', description: 'A test server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Anthropic', official: true },
      { id: 'other-mcp', name: 'Other MCP', description: 'Another server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Someone', official: false },
    ];
    const openForm = () => {
      wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
      fireEvent.click(getAddPluginButton());
    };
    const registryCard = (name: string) => {
      const card = Array.from(document.querySelectorAll<HTMLElement>('.mcp-registry-grid .mcp-registry-card'))
        .find(c => c.querySelector('.mcp-registry-card-name')?.textContent === name);
      if (!card) throw new Error(`${name} card not found`);
      return card;
    };
    const dialog = () => screen.getByRole('dialog');

    it('Enter on a card moves the focus to the first field of the step that replaces the grid', () => {
      openForm();
      const card = registryCard('Other MCP');
      card.focus();
      fireEvent.keyDown(card, { key: 'Enter' });
      const label = screen.getByDisplayValue('Other MCP');
      expect(label).toHaveFocus();
      expect(dialog()).toContainElement(document.activeElement as HTMLElement);
    });

    it('a click on a card moves the focus into the step as well', () => {
      openForm();
      fireEvent.click(registryCard('Test MCP'));
      expect(screen.getByDisplayValue('Test MCP')).toHaveFocus();
    });

    it('back to the catalogue focuses the activated card and puts the grid back at its scroll offset, without scrolling to the card', () => {
      const scrollIntoView = vi.fn();
      const original = HTMLElement.prototype.scrollIntoView;
      HTMLElement.prototype.scrollIntoView = scrollIntoView;
      try {
        openForm();
        const grid = document.querySelector<HTMLElement>('.mcp-registry-grid')!;
        grid.scrollTop = 1234;
        fireEvent.scroll(grid);
        const card = registryCard('Other MCP');
        card.focus();
        fireEvent.keyDown(card, { key: 'Enter' });
        expect(document.querySelector('.mcp-registry-grid')).toBeNull();

        fireEvent.click(screen.getByRole('button', { name: 'Retour' }));
        // The grid is rebuilt: a new scroll box, put back where the user left it.
        const rebuilt = document.querySelector<HTMLElement>('.mcp-registry-grid')!;
        expect(rebuilt).not.toBe(grid);
        expect(rebuilt.scrollTop).toBe(1234);
        // The search field's autofocus does not win over the card.
        expect(registryCard('Other MCP')).toHaveFocus();
        expect(scrollIntoView).not.toHaveBeenCalled();
      } finally {
        HTMLElement.prototype.scrollIntoView = original;
      }
    });

    it('scrolls only as far as needed when the card is not in view at the restored offset', () => {
      const scrollIntoView = vi.fn();
      const originalScroll = HTMLElement.prototype.scrollIntoView;
      const originalRect = HTMLElement.prototype.getBoundingClientRect;
      HTMLElement.prototype.scrollIntoView = scrollIntoView;
      // The grid shows 0..400; the card sits below it, at 880..980.
      HTMLElement.prototype.getBoundingClientRect = function getRect(this: HTMLElement) {
        const [top, bottom] = this.classList.contains('mcp-registry-grid')
          ? [0, 400]
          : this.classList.contains('mcp-registry-card') ? [880, 980] : [0, 0];
        return { top, bottom, left: 0, right: 300, width: 300, height: bottom - top, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
      };
      try {
        openForm();
        fireEvent.keyDown(registryCard('Other MCP'), { key: 'Enter' });
        fireEvent.click(screen.getByRole('button', { name: 'Retour' }));
        expect(registryCard('Other MCP')).toHaveFocus();
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest', inline: 'nearest' });
      } finally {
        HTMLElement.prototype.scrollIntoView = originalScroll;
        HTMLElement.prototype.getBoundingClientRect = originalRect;
      }
    });

    it('closing the form forgets the card: reopening it focuses the search field', () => {
      openForm();
      fireEvent.keyDown(registryCard('Other MCP'), { key: 'Enter' });
      fireEvent.keyDown(dialog(), { key: 'Escape' });
      expect(screen.queryByRole('dialog')).toBeNull();
      fireEvent.click(getAddPluginButton());
      expect(document.activeElement).toBe(document.querySelector('.mcp-add-modal input'));
    });
  });

  it('Custom API « Retour » goes back to the catalogue on its tile, and Escape still closes the dialog (KT-1876)', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom', name: 'Custom API', description: 'Define your own API.', transport: 'ApiOnly',
      env_keys: [], tags: ['custom', 'api'], token_url: null, token_help: null, publisher: 'You', official: false,
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} />);
    const trigger = getAddPluginButton();
    fireEvent.click(trigger);
    const tile = () => document.querySelector<HTMLElement>('[data-tour-id="custom-api-tile"]')!;
    fireEvent.click(tile());
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'MyAPI' } });

    fireEvent.click(screen.getByRole('button', { name: 'Retour' }));
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(document.querySelector('.mcp-registry-grid')).not.toBeNull();
    expect(tile()).toHaveFocus();

    fireEvent.click(tile());
    expect(screen.getByPlaceholderText(/Salesforce Sales API/)).toHaveValue('MyAPI');
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
    fireEvent.click(screen.getByRole('button', { name: 'Abandonner' }));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(trigger).toHaveFocus();
  });

  it('names the installed state of a registry card with a word, part of the card name (KT-2006 review)', () => {
    const overview: McpOverview = {
      servers: [makeServer('test-mcp', 'Test MCP')],
      configs: [makeConfig('c1', 'test-mcp', 'Test MCP')],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    const registry: McpDefinition[] = [
      { id: 'test-mcp', name: 'Test MCP', description: 'A test server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Anthropic', official: true },
      { id: 'other-mcp', name: 'Other MCP', description: 'Another server', transport: { Stdio: { command: 'node', args: [] } }, env_keys: [], tags: ['core'], token_url: null, token_help: null, publisher: 'Someone', official: false },
    ];
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    const grid = document.querySelector<HTMLElement>('.mcp-registry-grid')!;

    const installed = within(grid).getByRole('button', { name: /Test MCP.*Déjà ajouté/ });
    expect(installed).toHaveClass('mcp-registry-card-installed');
    const mark = within(installed).getByRole('img', { name: 'Déjà ajouté' });
    expect(mark).toHaveAttribute('title', 'Déjà ajouté');

    const notInstalled = within(grid).getByRole('button', { name: /Other MCP/ });
    expect(within(notInstalled).queryByRole('img', { name: 'Déjà ajouté' })).toBeNull();
  });

  it('keeps the whole focus ring of a card scrolled into view inside the grid (KT-2006 review)', () => {
    const css = readFileSync(resolve(process.cwd(), 'src/pages/McpPage.css'), 'utf8');
    const cardRule = css.match(/\n\.mcp-registry-card\s*\{([^}]+)\}/)?.[1] ?? '';
    // 2px outline + 2px offset, and the 4px halo: an 8px margin keeps them in.
    expect(cardRule).toMatch(/scroll-margin(-block)?:\s*var\(--kr-sp-4\)/);
  });

  it('shows the read-only built-in kronn-internal entry as a standard plugin card', () => {
    // kronn-internal is auto-injected into every project — surfaced as a
    // read-only system card on the MAIN Plugins view (not behind "Ajouter"),
    // visible even with zero configs.
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // No interaction: the card is present immediately on the default view.
    const card = screen.getByTestId('mcp-kronn-internal-card');
    expect(card).toBeTruthy();
    expect(card).toHaveClass('mcp-installed-card');
    expect(card).not.toHaveClass('mcp-card');
    // FR strings: name + built-in badge.
    expect(card.textContent).toContain('Kronn Internal');
    expect(card.textContent).toContain('Intégré');
  });

  it('uses the real kronn-internal config in each of its declared scope groups', () => {
    const config = makeConfig('kronn-config', 'detected:kronn-internal', 'kronn-internal', {
      is_global: true,
    });
    const overview: McpOverview = {
      servers: [makeServer('detected:kronn-internal', 'kronn-internal')],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    const badges = screen.getAllByRole('img', { name: /MCP intégré/ });
    expect(badges).toHaveLength(1);
    expect(badges[0].closest('.collection-row')).toHaveAttribute('data-row-id', 'kronn-config');
    expect(badges[0]).toHaveTextContent('Intégré');
  });

  it('shows incompatibility badge in detail panel when card is clicked', () => {
    const servers = [makeServer('mcp-gitlab', 'GitLab')];
    const configs = [makeConfig('c1', 'mcp-gitlab', 'GitLab')];
    const overview: McpOverview = {
      servers, configs, customized_contexts: [],
      incompatibilities: [{ server_id: 'mcp-gitlab', agent: 'Kiro' as AgentType, reason: 'Empty tool schemas — incompatible with Bedrock' }], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Click the plugin card to open the detail panel
    openPlugin('GitLab');

    // The incompatibility badge should show the agent name in the detail panel
    expect(container.textContent).toContain('Kiro');
  });

  it('does not show incompatibility badge for compatible servers', () => {
    const servers = [makeServer('mcp-github', 'GitHub')];
    const configs = [makeConfig('c1', 'mcp-github', 'GitHub')];
    const overview: McpOverview = {
      servers, configs, customized_contexts: [],
      incompatibilities: [{ server_id: 'mcp-gitlab', agent: 'Kiro' as AgentType, reason: 'test' }], incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // GitHub should NOT show Kiro warning (only gitlab is incompatible)
    // The page should render GitHub but the warning badge should not appear
    expect(container.textContent).toContain('GitHub');
    expect(container.textContent).not.toContain('Kiro');
  });

  it('shows project count badge when linked to projects', () => {
    const projects = [makeProject('p1', 'my-app'), makeProject('p2', 'my-api')];
    const configs = [
      makeConfig('c1', 'github', 'GitHub', { project_ids: ['p1'], project_names: ['my-app'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('github', 'GitHub')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={projects} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Card shows project count badge
    expect(container.textContent).toContain('1 projet');
  });

  it('shows all plugin cards without needing to expand', () => {
    const servers = [makeServer('context7', 'Context7')];
    const configs = [
      makeConfig('c1', 'context7', 'Context7', { label: 'Context7 Main' }),
      makeConfig('c2', 'context7', 'Context7', { label: 'Context7 Dev', env_keys: ['CONTEXT7_KEY'] }),
    ];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // All cards are visible immediately (no accordion to expand)
    expect(container.textContent).toContain('Context7 Main');
    expect(container.textContent).toContain('Context7 Dev');
  });

  /* ── Edit button and eye icon regression tests ── */

  it('shows env key count badge on card for configs with env_keys', () => {
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_API_URL', 'GITLAB_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Card shows key count (2 env keys)
    expect(container.textContent).toContain('2');
  });

  it('shows env vars section with edit pencil button in detail panel', () => {
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Click card to expand detail panel
    openPlugin('GitLab');

    // Direct API credentials are explicitly distinguished from local CLI auth.
    expect(container.textContent).toContain("Identifiants utilisés par l’API");
    // Edit pencil button should exist (title = "Modifier les clés")
    const editBtn = container.querySelector('button[aria-label="Modifier les clés"]');
    expect(editBtn).toBeTruthy();
  });

  it('shows eye icon for each env field in detail panel (before entering edit mode)', () => {
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_API_URL', 'GITLAB_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail panel
    openPlugin('GitLab');

    // Eye buttons should be present for each env field (title = "Afficher")
    const eyeButtons = container.querySelectorAll('button[aria-label="Afficher"]');
    expect(eyeButtons.length).toBe(2);
  });

  it('pencil edit button enters edit mode and shows save/cancel buttons', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockResolvedValue([
      { key: 'GITLAB_TOKEN', masked_value: 'glpat-secret123' },
    ]);
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail panel
    openPlugin('GitLab');

    // Click pencil edit button
    const editBtn = container.querySelector('button[aria-label="Modifier les clés"]') as HTMLElement;
    await act(async () => { fireEvent.click(editBtn); });

    // Save/cancel buttons should appear
    expect(container.textContent).toContain('Enregistrer');
    expect(container.textContent).toContain('Annuler');

    // Pencil button should be hidden while editing
    const editBtnAfter = container.querySelector('button[aria-label="Modifier les clés"]');
    expect(editBtnAfter).toBeNull();
  });

  it('eye icon reveals token value when clicked', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockResolvedValue([
      { key: 'GITLAB_TOKEN', masked_value: 'glpat-secret123' },
    ]);
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail panel
    openPlugin('GitLab');

    // All inputs should be password type initially
    const inputBefore = container.querySelector('input.mcp-input-mono') as HTMLInputElement;
    expect(inputBefore.type).toBe('password');

    // Click eye button (triggers edit mode + toggle visibility)
    const eyeBtn = container.querySelector('button[aria-label="Afficher"]') as HTMLElement;
    await act(async () => { fireEvent.click(eyeBtn); });

    // Input should now be text (visible)
    const input = container.querySelector('input.mcp-input-mono') as HTMLInputElement;
    expect(input.type).toBe('text');
  });

  it('eye icon toggles between show and hide', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockResolvedValue([
      { key: 'MY_KEY', masked_value: 'secret-value' },
    ]);
    const configs = [
      makeConfig('c1', 'test', 'TestMCP', { env_keys: ['MY_KEY'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('test', 'TestMCP')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail panel
    openPlugin('TestMCP');

    // Click eye to reveal (enters edit mode + shows)
    const eyeBtn = container.querySelector('button[aria-label="Afficher"]') as HTMLElement;
    await act(async () => { fireEvent.click(eyeBtn); });

    const input = container.querySelector('input.mcp-input-mono') as HTMLInputElement;
    expect(input.type).toBe('text');

    // Click eye again to hide (title is now "Masquer")
    const hideBtn = container.querySelector('button[aria-label="Masquer"]') as HTMLElement;
    fireEvent.click(hideBtn);

    expect(input.type).toBe('password');
  });

  it('cancel button exits edit mode and hides save/cancel', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockResolvedValue([
      { key: 'TOKEN', masked_value: 'val' },
    ]);
    const configs = [
      makeConfig('c1', 'test', 'TestMCP', { env_keys: ['TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('test', 'TestMCP')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail, enter edit mode
    openPlugin('TestMCP');
    const editBtn = container.querySelector('button[aria-label="Modifier les clés"]') as HTMLElement;
    await act(async () => { fireEvent.click(editBtn); });

    expect(container.textContent).toContain('Annuler');

    // Click cancel
    fireEvent.click(screen.getByText('Annuler'));

    // Save/cancel should disappear, pencil should reappear
    expect(container.textContent).not.toContain('Enregistrer');
    const editBtnBack = container.querySelector('button[aria-label="Modifier les clés"]');
    expect(editBtnBack).toBeTruthy();
  });

  it('env field labels are visible in detail panel', () => {
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_API_URL', 'GITLAB_PERSONAL_ACCESS_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail
    openPlugin('GitLab');

    // Field labels should be visible
    expect(container.textContent).toContain('GITLAB_API_URL');
    expect(container.textContent).toContain('GITLAB_PERSONAL_ACCESS_TOKEN');
  });

  it('shows warning and enters edit mode when revealSecrets fails', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockRejectedValue(new Error('Decryption failed'));
    const configs = [
      makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail panel
    openPlugin('GitLab');

    // Click pencil edit button
    const editBtn = container.querySelector('button[aria-label="Modifier les clés"]') as HTMLElement;
    await act(async () => { fireEvent.click(editBtn); });

    // Warning message should be visible
    expect(container.textContent).toContain('déchiffr');
    // Edit mode should still be active (save/cancel visible) so user can re-enter values
    expect(container.textContent).toContain('Enregistrer');
    expect(container.textContent).toContain('Annuler');
  });

  it('eye icon enters edit mode with empty values when revealSecrets fails', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockRejectedValue(new Error('Decryption failed'));
    const configs = [
      makeConfig('c1', 'test', 'TestMCP', { env_keys: ['TOKEN'] }),
    ];
    const overview: McpOverview = { servers: [makeServer('test', 'TestMCP')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    // Open detail panel
    openPlugin('TestMCP');

    // Click eye button
    const eyeBtn = container.querySelector('button[aria-label="Afficher"]') as HTMLElement;
    await act(async () => { fireEvent.click(eyeBtn); });

    // Edit mode should be active (user can type new values)
    expect(container.textContent).toContain('Enregistrer');
    // Input should be text (eye reveals) with empty value
    const input = container.querySelector('input.mcp-input-mono') as HTMLInputElement;
    expect(input.type).toBe('text');
    expect(input.value).toBe('');
    // Warning should be shown
    expect(container.textContent).toContain('déchiffr');
  });

  /* ── Publisher / official badge tests ── */

  it('shows official badge for vendor-built MCP in registry', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'mcp-fastly', name: 'Fastly', description: 'CDN server', transport: { Stdio: { command: 'fastly-mcp', args: [] } }, env_keys: [], tags: ['cdn'], token_url: null, token_help: null, publisher: 'Fastly', official: true },
    ];
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    expect(document.body.textContent).toContain('Officiel');
    expect(document.body.textContent).toContain('Fastly');
  });

  it('distinguishes CLI authentication from credentials used directly by an API', () => {
    const fastlyDefinition: McpDefinition = {
      id: 'mcp-fastly',
      name: 'Fastly',
      description: 'CDN server',
      transport: { Stdio: { command: 'fastly-mcp', args: [] } },
      env_keys: [],
      tags: ['cli', 'api', 'cdn'],
      token_url: 'https://manage.fastly.com/account/personal/tokens',
      token_help: 'Fastly CLI authentication',
      publisher: 'Fastly',
      official: true,
      api_spec: {
        base_url: 'https://api.fastly.com',
        auth: {
          CliToken: {
            command: 'fastly',
            args: ['auth', 'token'],
            inject: { CustomHeader: { name: 'Fastly-Key' } },
            fallback_env_key: 'FASTLY_API_TOKEN',
          },
        },
        endpoints: [],
        config_keys: [],
      },
    };
    const apiDefinition: McpDefinition = {
      id: 'api-direct',
      name: 'Direct API',
      description: 'Direct API plugin',
      transport: 'ApiOnly',
      env_keys: ['DIRECT_API_TOKEN'],
      tags: ['api'],
      token_url: null,
      token_help: 'API token',
      publisher: 'Vendor',
      official: true,
      api_spec: null,
    };
    const overview: McpOverview = {
      servers: [makeServer('mcp-fastly', 'Fastly'), makeServer('api-direct', 'Direct API')],
      configs: [
        makeConfig('fastly-config', 'mcp-fastly', 'Fastly', {
          interfaces: ['api', 'mcp', 'cli'],
          effective_kind: 'cli',
          credential_source: 'cli_token',
        }),
        makeConfig('api-config', 'api-direct', 'Direct API', {
          env_keys: ['DIRECT_API_TOKEN'],
          interfaces: ['api'],
          effective_kind: 'api',
          credential_source: 'stored',
        }),
      ],
      customized_contexts: [],
      incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    };
    const { container } = wrap(
      <McpPage
        projects={[]}
        mcpOverview={overview}
        mcpRegistry={[fastlyDefinition, apiDefinition]}
        refetchMcps={noop}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Fastly — Voir les détails' }));
    const cliBackup = container.querySelector('.mcp-credential-fields[data-kind="cli"]');
    expect(cliBackup).toHaveTextContent('Sauvegarde facultative');
    expect(cliBackup).toHaveTextContent('Kronn exécute d’abord la commande du CLI local');
    expect(cliBackup).toContainElement(screen.getByPlaceholderText('Non enregistré — session CLI locale utilisée'));
    expect(screen.getByPlaceholderText('Non enregistré — session CLI locale utilisée')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Direct API — Voir les détails' }));
    expect(container.querySelector('[data-testid="mcp-plugin-detail"]')).toHaveTextContent('Identifiants utilisés par l’API');
    expect(container.querySelector('[data-testid="mcp-plugin-detail"]')).toHaveTextContent('Utilisé directement par Kronn');
  });

  it('shows community badge for third-party MCP in registry', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'mcp-github', name: 'GitHub', description: 'GitHub server', transport: { Stdio: { command: 'npx', args: ['-y', 'server'] } }, env_keys: ['TOKEN'], tags: ['git'], token_url: null, token_help: null, publisher: 'Anthropic', official: false },
    ];
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    expect(document.body.textContent).toContain('Communautaire');
    expect(document.body.textContent).toContain('Anthropic');
  });

  it('shows publisher badge in detail panel of installed MCP', () => {
    const servers = [makeServer('mcp-redis', 'Redis')];
    const configs = [makeConfig('c1', 'mcp-redis', 'Redis')];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const registry: McpDefinition[] = [
      { id: 'mcp-redis', name: 'Redis', description: 'Cache server', transport: { Stdio: { command: 'uvx', args: ['redis-mcp'] } }, env_keys: [], tags: ['cache'], token_url: null, token_help: null, publisher: 'Redis Ltd', official: true },
    ];
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={registry} refetchMcps={noop} />);
    openPlugin('Redis');
    expect(container.textContent).toContain('Officiel');
    expect(container.textContent).toContain('Redis Ltd');
  });

  // ─── KT-1898 — Delete is the last item of the header's "…" menu ──────
  it('ends the header menu with Delete; Cancel keeps the plugin open without deleting', async () => {
    const servers = [makeServer('mcp-redis', 'Redis')];
    const configs = [makeConfig('c1', 'mcp-redis', 'Redis')];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('Redis');
    expect(screen.getAllByRole('tab').map(tab => tab.textContent)).toEqual(['État', 'Accès', 'Identifiants', 'Avancé']);
    // Delete left the Advanced tab: it lives in the menu only.
    fireEvent.click(screen.getByRole('tab', { name: 'Avancé' }));
    expect(screen.queryByText(/Supprimer cette config/)).toBeNull();

    fireEvent.click(screen.getByTestId('mcp-detail-menu'));
    const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
    expect(items.map(item => item.textContent)).toEqual(['Renommer', 'Vue d’ensemble des plugins', 'Supprimer cette config']);
    expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
    // Every entry has its icon, so the labels line up.
    for (const item of items) expect(item.querySelector('.ui-menu-item-icon svg'), item.textContent ?? '').not.toBeNull();
    await act(async () => { fireEvent.click(items[items.length - 1]); });
    expect(screen.getByRole('alertdialog', { name: /Cette action est irréversible/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Annuler' }));

    expect(mcpsApi.deleteConfig).not.toHaveBeenCalled();
    expect(screen.getByTestId('mcp-plugin-detail')).toBeInTheDocument();
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('Delete confirmed → API called + success toast', async () => {
    const servers = [makeServer('mcp-redis', 'Redis')];
    const configs = [makeConfig('c1', 'mcp-redis', 'Redis')];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };

    vi.mocked(mcpsApi.deleteConfig).mockResolvedValue(undefined);

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('Redis');
    fireEvent.click(screen.getByTestId('mcp-detail-menu'));
    await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Supprimer cette config' })); });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Supprimer définitivement' }));
      await Promise.resolve();
    });

    expect(mcpsApi.deleteConfig).toHaveBeenCalledWith('c1');
  });

  // KT-2332 — closing the code dialog of a Delete is a choice, not a failure.
  it('a declined code on Delete deletes nothing and shows no error', async () => {
    const servers = [makeServer('mcp-redis', 'Redis')];
    const configs = [makeConfig('c1', 'mcp-redis', 'Redis')];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    vi.mocked(mcpsApi.deleteConfig).mockRejectedValueOnce(declined());

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('Redis');
    fireEvent.click(screen.getByTestId('mcp-detail-menu'));
    await act(async () => { fireEvent.click(screen.getByRole('menuitem', { name: 'Supprimer cette config' })); });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Supprimer définitivement' }));
      await Promise.resolve();
    });

    expect(mcpsApi.deleteConfig).toHaveBeenCalledWith('c1');
    expect(screen.queryByText(/Suppression échouée/)).toBeNull();
    expect(screen.queryByText(/strong confirmation|X-Kronn-Confirm/)).toBeNull();
    expect(screen.getByTestId('mcp-plugin-detail')).toBeInTheDocument();
  });

  describe('bulk delete with a code per plugin (KT-2332)', () => {
    const overview = (): McpOverview => ({
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')],
      configs: [
        makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' }),
        makeConfig('c2', 'slack', 'Slack', { label: 'Slack Main' }),
      ],
      customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    });
    const deleteBoth = async (refetch: () => void) => {
      wrap(<McpPage projects={[]} mcpOverview={overview()} mcpRegistry={[]} refetchMcps={refetch} />);
      await act(async () => {});
      fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
      fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' }));
      fireEvent.click(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ }));
      fireEvent.click(screen.getByRole('checkbox', { name: /Slack Main.*sélectionné/ }));
      fireEvent.click(screen.getByRole('button', { name: 'Supprimer la sélection' }));
      const dialog = screen.getByRole('alertdialog', { name: 'Supprimer 2 plugins ?' });
      await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer 2 plugins' })); });
      await act(async () => {});
    };

    it('a declined code keeps that plugin selected and counts only the deleted one', async () => {
      const refetch = vi.fn();
      vi.mocked(mcpsApi.deleteConfig).mockImplementation(id => (id === 'c1' ? Promise.resolve() : Promise.reject(declined())));
      try {
        await deleteBoth(refetch);
        expect(vi.mocked(mcpsApi.deleteConfig).mock.calls).toEqual([['c1'], ['c2']]);
        expect(refetch).toHaveBeenCalled();
        expect(screen.getByText('1 élément supprimé')).toBeInTheDocument();
        expect(screen.queryByText(/éléments supprimés/)).toBeNull();
        expect(screen.queryByText(/Action impossible|Action annulée/)).toBeNull();
        expect(screen.getByRole('checkbox', { name: /Slack Main.*sélectionné/ })).toBeChecked();
      } finally {
        vi.mocked(mcpsApi.deleteConfig).mockReset();
      }
    });

    it('closing the first code dialog stops the batch: no further dialog, nothing deleted, nothing said', async () => {
      const refetch = vi.fn();
      vi.mocked(mcpsApi.deleteConfig).mockRejectedValue(declined());
      try {
        await deleteBoth(refetch);
        expect(vi.mocked(mcpsApi.deleteConfig).mock.calls).toEqual([['c1']]);
        expect(refetch).not.toHaveBeenCalled();
        expect(screen.queryByText(/supprimé|Action impossible|Action annulée/)).toBeNull();
        expect(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ })).toBeChecked();
        expect(screen.getByRole('checkbox', { name: /Slack Main.*sélectionné/ })).toBeChecked();
      } finally {
        vi.mocked(mcpsApi.deleteConfig).mockReset();
      }
    });

    it('tries run out after one plugin is deleted: says the rest was not deleted, never that nothing changed', async () => {
      const refetch = vi.fn();
      vi.mocked(mcpsApi.deleteConfig).mockImplementation(id => (id === 'c1' ? Promise.resolve() : Promise.reject(new StrongConfirmExhausted(
        new ApiRequestError('send the current code in the X-Kronn-Confirm header', 'strong_confirmation_required'),
      ))));
      try {
        await deleteBoth(refetch);
        expect(vi.mocked(mcpsApi.deleteConfig).mock.calls).toEqual([['c1'], ['c2']]);
        expect(screen.getByText('1 élément supprimé')).toBeInTheDocument();
        expect(screen.getAllByText(/Trop de codes incorrects : les éléments restants n'ont pas été supprimés/)).toHaveLength(1);
        expect(screen.queryByText(/rien n'a été modifié|X-Kronn/)).toBeNull();
        expect(screen.getByRole('checkbox', { name: /Slack Main.*sélectionné/ })).toBeChecked();
      } finally {
        vi.mocked(mcpsApi.deleteConfig).mockReset();
      }
    });

    it('a failure is reported once and the batch goes on', async () => {
      const refetch = vi.fn();
      vi.mocked(mcpsApi.deleteConfig).mockImplementation(id => (id === 'c1' ? Promise.reject(new Error('disk full')) : Promise.resolve()));
      try {
        await deleteBoth(refetch);
        expect(vi.mocked(mcpsApi.deleteConfig).mock.calls).toEqual([['c1'], ['c2']]);
        expect(screen.getByText('1 élément supprimé')).toBeInTheDocument();
        expect(screen.getAllByText(/Action impossible/)).toHaveLength(1);
        expect(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ })).toBeChecked();
      } finally {
        vi.mocked(mcpsApi.deleteConfig).mockReset();
      }
    });
  });

  it('offers a new plugin context only for a missing file after a coded refusal', async () => {
    const config = makeConfig('c1', 'github', 'GitHub', { project_ids: ['p1'], project_names: ['Demo'] });
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub')], configs: [config], customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    vi.mocked(mcpsApi.getContext)
      .mockRejectedValueOnce(new ApiRequestError('Could not read context', 'plugin_context_read'))
      .mockRejectedValueOnce(new TypeError('Failed to fetch'))
      .mockRejectedValueOnce(new ApiRequestError('Context file not found', 'plugin_context_missing'));
    const { container } = wrap(<McpPage projects={[makeProject('p1', 'Demo')]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('GitHub');
    const edit = container.querySelector('.mcp-context-btn') as HTMLButtonElement;
    await act(async () => { fireEvent.click(edit); });
    expect(screen.getByText(/Impossible de lire le fichier de contexte/)).toBeInTheDocument();
    expect(container.querySelector('.mcp-modal-textarea')).toBeNull();
    await act(async () => { fireEvent.click(edit); });
    expect(container.querySelector('.mcp-modal-textarea')).toBeNull();
    await act(async () => { fireEvent.click(edit); });
    expect(screen.getByDisplayValue(/GitHub — Usage Context/)).toBeInTheDocument();
  });

  it.each([
    ['plugin_config_missing', /Ces réglages de plugin n’existent plus/],
    ['plugin_key_missing', /Le serveur a besoin d’une clé de chiffrement/],
  ] as const)('does not open an empty credentials form after %s', async (code, message) => {
    vi.mocked(mcpsApi.revealSecrets).mockRejectedValueOnce(new ApiRequestError('refused', code));
    const configs = [makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_TOKEN'] })];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('GitLab');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Modifier les clés' })); });
    expect(screen.getByText(message)).toBeInTheDocument();
    expect(screen.queryByText(/n’ont pas pu être déchiffrées/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Modifier les clés' })).toBeInTheDocument();
  });

  it('a declined code on « Modifier les clés » opens nothing and claims no unreadable value', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockRejectedValueOnce(declined());
    const configs = [makeConfig('c1', 'gitlab', 'GitLab', { env_keys: ['GITLAB_TOKEN'] })];
    const overview: McpOverview = { servers: [makeServer('gitlab', 'GitLab')], configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('GitLab');
    await act(async () => { fireEvent.click(container.querySelector('button[aria-label="Modifier les clés"]') as HTMLElement); });

    expect(screen.queryByText(/n’ont pas pu être déchiffrées/)).toBeNull();
    expect(container.querySelector('button[aria-label="Modifier les clés"]')).not.toBeNull();
  });

  it('opens a plugin as a centre detail: h1, Test in the header, no cross, Escape back to the overview', () => {
    const servers = [makeServer('mcp-redis', 'Redis')];
    const configs = [makeConfig('c1', 'mcp-redis', 'Redis')];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('Redis');
    expect(screen.getByRole('heading', { level: 1, name: 'Redis' })).toBeInTheDocument();
    expect(screen.getByTestId('mcp-header-probe')).toHaveTextContent('Tester');
    expect(within(screen.getByTestId('mcp-plugin-detail')).queryByRole('button', { name: 'Fermer' })).toBeNull();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(screen.queryByTestId('mcp-plugin-detail')).toBeNull();
    expect(document.querySelector('.mcp-project-overview')).not.toBeNull();
  });

  it('Incomplete-config banner lists each broken plugin with its missing keys', async () => {
    // Pin user-reported behaviour 2026-05-10: when a plugin's config is
    // incomplete (e.g. Adobe Analytics missing ADOBE_COMPANY_ID), Kronn
    // SKIPS writing it to project-level files (so Gemini/Claude don't
    // choke at boot) AND surfaces it as a UI warning so the operator
    // knows what to fix.
    const servers = [makeServer('adobe-analytics', 'Adobe Analytics')];
    const configs = [makeConfig('cfg-broken', 'adobe-analytics', 'Adobe Analytics')];
    const overview: McpOverview = {
      servers, configs, customized_contexts: [], incompatibilities: [],
      incomplete_configs: [{
        config_id: 'cfg-broken',
        label: 'Adobe Analytics',
        server_name: 'Adobe Analytics',
        missing_keys: ['ADOBE_COMPANY_ID', 'ADOBE_RSID'],
        reason: '2 clé(s) requise(s) manquante(s) ou vide(s)',
      }],
      access_policies: [], security: [],
    };

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    const banner = screen.getByTestId('mcp-incomplete-banner');
    expect(banner).toBeDefined();
    expect(banner.textContent).toMatch(/Adobe Analytics/);
    expect(banner.textContent).toMatch(/ADOBE_COMPANY_ID, ADOBE_RSID/);
    // The `1 plugin(s) not operational` count surfaces in FR locale.
    expect(banner.textContent).toMatch(/1 plugin/);
  });

  it('Incomplete-config banner is hidden when no broken configs', async () => {
    // Default mock fixtures from earlier tests don't pass incomplete_configs;
    // the banner must not appear unless explicitly populated.
    const servers = [makeServer('mcp-redis', 'Redis')];
    const configs = [makeConfig('c1', 'mcp-redis', 'Redis')];
    const overview: McpOverview = { servers, configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    expect(screen.queryByTestId('mcp-incomplete-banner')).toBeNull();
  });

  // ── Custom API flow ────────────────────────────────────────────────
  // The Custom API plugin lets users define their own REST endpoint with
  // a freeform Name/Base URL/Description + arbitrary fields. These tests
  // pin the submit shape (must include `custom_spec`) and the field
  // slugifier on the client side so the wire payload matches the backend
  // contract (see `materialize_custom_server` in backend/src/api/mcps.rs).

  it('Custom API: clicking the pinned tile opens the freeform form', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom',
      name: 'Custom API',
      description: 'Define your own API.',
      transport: 'ApiOnly',
      env_keys: [],
      tags: ['custom', 'api'],
      token_url: null,
      token_help: null,
      publisher: 'You',
      official: false,
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} />);

    // Open the drawer
    const addBtn = getAddPluginButton();
    fireEvent.click(addBtn);

    // Pinned Custom API tile should be present in the registry grid
    const tile = document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement | null;
    expect(tile).toBeTruthy();
    fireEvent.click(tile!);

    // The freeform form is visible (Name + Base URL labels, asterisks for required)
    expect(screen.getByPlaceholderText(/Salesforce Sales API/)).toBeTruthy();
    expect(screen.getByPlaceholderText(/my-org\.salesforce\.com/)).toBeTruthy();
  });

  it('Custom API: submit posts custom_spec with the form payload', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom',
      name: 'Custom API',
      description: 'Define your own API.',
      transport: 'ApiOnly',
      env_keys: [],
      tags: ['custom', 'api'],
      token_url: null,
      token_help: null,
      publisher: 'You',
      official: false,
    };
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} />);

    fireEvent.click(getAddPluginButton());
    const tile = document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement;
    fireEvent.click(tile);

    // Fill required fields
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'MyAPI' } });
    fireEvent.change(screen.getByPlaceholderText(/my-org\.salesforce\.com/), { target: { value: 'https://my.example.com' } });

    // Fill the first (default) field row
    const labelInputs = screen.getAllByPlaceholderText(/Bearer Token/);
    fireEvent.change(labelInputs[0], { target: { value: 'My Token' } });
    const valueInputs = screen.getAllByPlaceholderText(/Valeur/);
    fireEvent.change(valueInputs[0], { target: { value: 'secret123' } });
    tickGeneral();

    // Submit — the Save button reads "Enregistrer" in FR
    const saveBtn = screen.getByText('Enregistrer');
    fireEvent.click(saveBtn);

    await act(async () => { await Promise.resolve(); });

    expect(mcpsApi.createConfig).toHaveBeenCalledTimes(1);
    const payload = (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect(payload.server_id).toBe('api-custom');
    expect(payload.custom_spec).toBeDefined();
    expect(payload.custom_spec.name).toBe('MyAPI');
    expect(payload.custom_spec.base_url).toBe('https://my.example.com');
    expect(payload.custom_spec.fields).toEqual([{ label: 'My Token', value: 'secret123' }]);
    expect(payload.custom_spec.default_headers).toEqual([]);
    expect(payload.include_general).toBe(true);
  });

  it('Custom API: assistant conversations survive a failed create and attach on the retry (KT-1111)', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom', name: 'Custom API', description: 'Define your own API.', transport: 'ApiOnly',
      env_keys: [], tags: ['custom', 'api'], token_url: null, token_help: null, publisher: 'You', official: false,
    };
    (discussionsApi.create as ReturnType<typeof vi.fn>).mockResolvedValue({ id: 'disc-x', title: 'helper' });
    (assistantApi.update as ReturnType<typeof vi.fn>).mockResolvedValue(null);
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>)
      .mockRejectedValueOnce(new Error('backend down'))
      .mockResolvedValueOnce({ id: 'cfg-1', server_id: 'custom-1', label: 'MyAPI', merged_into_existing: false });

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} installedAgentTypes={['ClaudeCode']} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement);
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'MyAPI' } });
    fireEvent.change(screen.getByPlaceholderText(/my-org\.salesforce\.com/), { target: { value: 'https://my.example.com' } });

    tickGeneral();
    await act(async () => { fireEvent.click(screen.getByText("Construire avec l'IA")); });
    await act(async () => { await Promise.resolve(); });
    expect(discussionsApi.create).toHaveBeenCalledTimes(1);

    await act(async () => { fireEvent.click(screen.getByText('Enregistrer')); });
    await act(async () => { await Promise.resolve(); });
    expect(assistantApi.update).not.toHaveBeenCalled();

    await act(async () => { fireEvent.click(screen.getByText('Enregistrer')); });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(mcpsApi.createConfig).toHaveBeenCalledTimes(2);
    expect(assistantApi.update).toHaveBeenCalledWith('disc-x', { target_id: 'custom-1', target_label: 'MyAPI' });
  });

  it('Custom API: declared default headers are sent, blank rows are dropped', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom',
      name: 'Custom API',
      description: 'Define your own API.',
      transport: 'ApiOnly',
      env_keys: [],
      tags: ['custom', 'api'],
      token_url: null,
      token_help: null,
      publisher: 'You',
      official: false,
    };
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement);
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'Notion' } });
    fireEvent.change(screen.getByPlaceholderText(/my-org\.salesforce\.com/), { target: { value: 'https://api.notion.com/v1' } });

    fireEvent.click(screen.getByText('Ajouter un header'));
    fireEvent.click(screen.getByText('Ajouter un header'));
    expect(screen.getAllByTestId('mcp-custom-header-row')).toHaveLength(2);
    fireEvent.change(screen.getAllByPlaceholderText('Nom du header (ex. Notion-Version)')[0], { target: { value: 'Notion-Version' } });
    fireEvent.change(screen.getAllByPlaceholderText('Valeur ou ${ENV.CLE}')[0], { target: { value: '2025-09-03' } });
    tickGeneral();

    fireEvent.click(screen.getByText('Enregistrer'));
    await act(async () => { await Promise.resolve(); });

    const payload = (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect(payload.custom_spec.default_headers).toEqual([{ name: 'Notion-Version', value: '2025-09-03' }]);
  });

  // ─── KT-831 — single scope editor at add time, opened fiche, merge ──

  it('Add flow: the scope editor proposes specific projects, and the created fiche opens once it appears', async () => {
    const project = makeProject('p1', 'Website');
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom',
      name: 'Custom API',
      description: 'Define your own API.',
      transport: 'ApiOnly',
      env_keys: [],
      tags: ['custom', 'api'],
      token_url: null,
      token_help: null,
      publisher: 'You',
      official: false,
    };
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockClear();
    const created = makeConfig('new-cfg-1', 'custom-myapi-abc', 'MyAPI', { label: 'MyAPI', project_ids: ['p1'] });
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockResolvedValue(created);

    const view = wrap(<McpPage projects={[project]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} />);

    fireEvent.click(getAddPluginButton());
    fireEvent.click(document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement);
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'MyAPI' } });
    fireEvent.change(screen.getByPlaceholderText(/my-org\.salesforce\.com/), { target: { value: 'https://my.example.com' } });

    // Pick a specific project; the pre-KT-831 add form only offered an
    // all-projects on/off toggle and could never populate `project_ids`.
    fireEvent.click(screen.getByRole('button', { name: 'Website' }));
    fireEvent.click(screen.getByText('Enregistrer'));
    await act(async () => { await Promise.resolve(); });

    const payload = (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mock.calls[0][0];
    expect(payload.is_global).toBe(false);
    expect(payload.project_ids).toEqual(['p1']);
    expect(payload.include_general).toBe(false);

    // The fiche can't select a config `mcpOverview` doesn't know about yet —
    // simulate `refetchMcps()` landing by re-rendering with the created
    // config now present, then it should open on its own.
    view.rerender(
      <I18nProvider>
        <McpPage projects={[project]} mcpOverview={{ ...overview, configs: [created] }} mcpRegistry={[customApi]} refetchMcps={noop} />
      </I18nProvider>,
    );
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByTestId('mcp-plugin-detail')).toHaveTextContent('MyAPI');
  });

  it('Add flow: an MCP can select both projects and local CLI sync before creation', async () => {
    const project = makeProject('p1', 'Website');
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const definition: McpDefinition = {
      id: 'test-mcp',
      name: 'Test MCP',
      description: 'A test server',
      transport: { Stdio: { command: 'node', args: [] } },
      env_keys: [],
      tags: ['core'],
      token_url: null,
      token_help: null,
      publisher: 'Anthropic',
      official: false,
    };
    const created = makeConfig('new-mcp-1', definition.id, definition.name, {
      project_ids: [project.id],
      host_sync: 'GlobalOnly',
    });
    vi.mocked(mcpsApi.createConfig).mockClear();
    vi.mocked(mcpsApi.createConfig).mockResolvedValue(created);
    wrap(<McpPage projects={[project]} mcpOverview={overview} mcpRegistry={[definition]} refetchMcps={noop} />);

    fireEvent.click(getAddPluginButton());
    fireEvent.click(screen.getByText('Test MCP'));
    const scope = screen.getByTestId('mcp-add-scope');
    fireEvent.click(within(scope).getByRole('button', { name: 'Website' }));
    fireEvent.click(within(scope).getByRole('checkbox', { name: 'Aussi disponible dans mes CLIs locaux' }));
    fireEvent.click(within(screen.getByRole('dialog', { name: 'Configurer Test MCP' })).getByRole('button', { name: 'Ajouter' }));
    await act(async () => { await Promise.resolve(); });

    expect(mcpsApi.createConfig).toHaveBeenCalledWith(expect.objectContaining({
      project_ids: ['p1'],
      include_general: false,
      host_sync: 'GlobalOnly',
    }));
  });

  it('Add flow: merging into an existing identical config is announced, not silently reported as "created"', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    const customApi: McpDefinition = {
      id: 'api-custom',
      name: 'Custom API',
      description: 'Define your own API.',
      transport: 'ApiOnly',
      env_keys: [],
      tags: ['custom', 'api'],
      token_url: null,
      token_help: null,
      publisher: 'You',
      official: false,
    };
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockClear();
    const merged: McpConfigDisplay = { ...makeConfig('existing-1', 'custom-myapi-abc', 'MyAPI', { label: 'MyAPI', is_global: true }), merged_into_existing: 'existing-1' };
    (mcpsApi.createConfig as ReturnType<typeof vi.fn>).mockResolvedValue(merged);

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[customApi]} refetchMcps={noop} />);

    fireEvent.click(getAddPluginButton());
    fireEvent.click(document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement);
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'MyAPI' } });
    fireEvent.change(screen.getByPlaceholderText(/my-org\.salesforce\.com/), { target: { value: 'https://my.example.com' } });
    tickGeneral();
    fireEvent.click(screen.getByText('Enregistrer'));
    await act(async () => { await Promise.resolve(); });

    expect(screen.getByText(/existait déjà avec les mêmes identifiants/)).toBeTruthy();
  });

  // ─── KT-2333 — scope at add time, missing program, catalogue text ──

  const uvxPlugin: McpDefinition = {
    id: 'mcp-git',
    name: 'Git',
    description: 'Local git repository operations — MCP reference server',
    transport: { Stdio: { command: 'uvx', args: ['mcp-server-git'] } },
    env_keys: [],
    tags: ['git'],
    token_url: null,
    token_help: null,
    publisher: 'Anthropic',
    official: false,
  };
  const emptyOverview = (): McpOverview => ({ servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] });

  it('Add flow (KT-2333): « Général » is offered off, and « Ajouter » waits for a scope with a hint', async () => {
    vi.mocked(mcpsApi.createConfig).mockResolvedValue(makeConfig('new-git', 'mcp-git', 'Git', { include_general: true }));
    wrap(<McpPage projects={[]} mcpOverview={emptyOverview()} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(screen.getByText('Git'));

    const general = screen.getByTestId('mcp-add-scope-general');
    expect(general).toHaveAttribute('aria-pressed', 'false');
    const add = screen.getByTestId('mcp-add-submit');
    expect(add).toBeDisabled();
    expect(add).toHaveAccessibleDescription('Cochez au moins une portée pour ajouter ce plugin.');

    fireEvent.click(general);
    expect(add).toBeEnabled();
    fireEvent.click(add);
    await act(async () => { await Promise.resolve(); });
    expect(mcpsApi.createConfig).toHaveBeenCalledWith(expect.objectContaining({
      server_id: 'mcp-git', is_global: false, project_ids: [], include_general: true, host_sync: 'None',
    }));
  });

  it('Add flow (KT-2333): a project ticked alone stays the whole scope', async () => {
    vi.mocked(mcpsApi.createConfig).mockResolvedValue(makeConfig('new-git', 'mcp-git', 'Git', { project_ids: ['p1'] }));
    wrap(<McpPage projects={[makeProject('p1', 'Website')]} mcpOverview={emptyOverview()} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(screen.getByText('Git'));
    fireEvent.click(within(screen.getByTestId('mcp-add-scope')).getByRole('button', { name: 'Website' }));
    fireEvent.click(screen.getByTestId('mcp-add-submit'));
    await act(async () => { await Promise.resolve(); });
    expect(mcpsApi.createConfig).toHaveBeenCalledWith(expect.objectContaining({
      is_global: false, project_ids: ['p1'], include_general: false,
    }));
  });

  it('Add flow (KT-2333): « Retour » and another pick start from no scope', () => {
    const other: McpDefinition = { ...uvxPlugin, id: 'mcp-kt2333-other', name: 'Other tool', tags: ['other'] };
    wrap(<McpPage projects={[makeProject('p1', 'Website')]} mcpOverview={emptyOverview()} mcpRegistry={[uvxPlugin, other]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(screen.getByText('Git'));
    fireEvent.click(screen.getByTestId('mcp-add-scope-general'));
    fireEvent.click(within(screen.getByTestId('mcp-add-scope')).getByRole('button', { name: 'Website' }));
    fireEvent.click(screen.getByTestId('mcp-add-scope-global'));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Aussi disponible dans mes CLIs locaux' }));
    expect(screen.getByTestId('mcp-add-submit')).toBeEnabled();

    fireEvent.click(screen.getByRole('button', { name: 'Retour' }));
    fireEvent.click(screen.getByRole('button', { name: 'Abandonner' }));
    fireEvent.click(screen.getByText('Other tool'));
    const scope = screen.getByTestId('mcp-add-scope');
    expect(screen.getByTestId('mcp-add-scope-general')).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByTestId('mcp-add-scope-global')).toHaveAttribute('aria-pressed', 'false');
    expect(within(scope).getByRole('button', { name: 'Website' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByRole('checkbox', { name: 'Aussi disponible dans mes CLIs locaux' })).not.toBeChecked();
    expect(screen.getByTestId('mcp-add-submit')).toBeDisabled();
  });

  it('Add flow (KT-2333): a merge into an identical plugin says where it is already active', async () => {
    const existing = makeConfig('existing-git', 'mcp-git', 'Git', { label: 'Git', include_general: true, project_ids: ['p1', 'p2'] });
    vi.mocked(mcpsApi.createConfig).mockResolvedValue({ ...existing, merged_into_existing: 'existing-git' });
    // Website was already linked before this request: it still counts.
    const overview = { ...emptyOverview(), configs: [existing] };
    wrap(<McpPage projects={[makeProject('p1', 'Website')]} mcpOverview={overview} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(within(screen.getByTestId('mcp-add-modal-backdrop')).getByText('Git'));
    fireEvent.click(within(screen.getByTestId('mcp-add-scope')).getByRole('button', { name: 'Website' }));
    fireEvent.click(screen.getByTestId('mcp-add-submit'));
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByText(/existait déjà avec les mêmes identifiants.*Il est déjà actif dans Général et 2 projets\./)).toBeInTheDocument();
  });

  it('a rescan preview (KT-2333) names the labels it keeps apart', async () => {
    const overview = emptyOverview();
    vi.mocked(mcpsApi.refresh).mockResolvedValueOnce({
      dry_run: true, configs_created: 0, configs_merged: 0, configs_deleted: 0, label_clashes: ['github'], env_invalid: [], projects_affected: 0, overview,
    });
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => { fireEvent.click(screen.getByTestId('mcp-rescan-preview-button')); });
    expect(screen.getByRole('region', { name: 'Aperçu du rescan' }))
      .toHaveTextContent('1 nom porté par des plugins aux identifiants ou arguments différents, gardés séparés : github');
  });

  it('Add flow (KT-2333): a Custom API waits for a scope as well', () => {
    const customApi: McpDefinition = {
      id: 'api-custom', name: 'Custom API', description: 'Define your own API.', transport: 'ApiOnly',
      env_keys: [], tags: ['custom', 'api'], token_url: null, token_help: null, publisher: 'You', official: false,
    };
    wrap(<McpPage projects={[]} mcpOverview={emptyOverview()} mcpRegistry={[customApi]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(document.querySelector('[data-tour-id="custom-api-tile"]') as HTMLElement);
    fireEvent.change(screen.getByPlaceholderText(/Salesforce Sales API/), { target: { value: 'MyAPI' } });
    fireEvent.change(screen.getByPlaceholderText(/my-org\.salesforce\.com/), { target: { value: 'https://my.example.com' } });
    const save = screen.getByRole('button', { name: 'Enregistrer' });
    expect(save).toBeDisabled();
    expect(screen.getByText('Cochez au moins une portée pour ajouter ce plugin.')).toBeInTheDocument();
    tickGeneral();
    expect(save).toBeEnabled();
  });

  it('Add flow (KT-2333): a plugin whose program is missing says so before the add, with how to install it', async () => {
    vi.useRealTimers();
    vi.mocked(mcpsApi.missingRuntimes).mockResolvedValueOnce([{ server_id: 'mcp-git', tools: ['uvx'] }]);
    wrap(<McpPage projects={[]} mcpOverview={emptyOverview()} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    await act(async () => { fireEvent.click(getAddPluginButton()); });
    fireEvent.click(screen.getByText('Git'));

    const warning = await screen.findByTestId('mcp-add-runtime-missing');
    expect(warning).toHaveTextContent('Ce plugin lance « uvx », introuvable sur cette machine.');
    expect(warning).toHaveTextContent('Installez uv, qui fournit uvx');
    expect(warning).toHaveTextContent('Vous pouvez l’ajouter quand même');
  });

  it('Add flow (KT-2333): a plugin whose programs are all here shows no warning', async () => {
    vi.useRealTimers();
    vi.mocked(mcpsApi.missingRuntimes).mockResolvedValueOnce([{ server_id: 'mcp-other', tools: ['npx'] }]);
    wrap(<McpPage projects={[]} mcpOverview={emptyOverview()} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    await act(async () => { fireEvent.click(getAddPluginButton()); });
    fireEvent.click(screen.getByText('Git'));
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId('mcp-add-runtime-missing')).toBeNull();
  });

  it('catalogue (KT-2333): a card reads its description in the UI language, and the bundle tile is no API', () => {
    wrap(<McpPage projects={[]} mcpOverview={emptyOverview()} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    expect(screen.getByText('Opérations sur un dépôt git local — serveur MCP de référence')).toBeInTheDocument();
    expect(screen.queryByText(uvxPlugin.description)).toBeNull();

    const tile = screen.getByTestId('mcp-import-bundle-tile');
    expect(tile).toHaveTextContent('Lot de plugins');
    expect(tile).toHaveTextContent('Fichier exporté depuis Kronn');
    expect(tile).not.toHaveTextContent('API personnalisée');
    expect(tile).not.toHaveTextContent('Définie par vous');
  });

  it('État réel (KT-2333): the last stored result survives a reload and names the missing program', () => {
    const git = makeConfig('git-config', 'mcp-git', 'Git', {
      last_probes: [{
        access: 'mcp', ok: false, code: 'cli_missing', summary: '`uvx` is unavailable',
        tested_at: '2026-12-09T08:30:00Z', missing_tool: 'uvx',
      }],
    });
    const overview: McpOverview = { ...emptyOverview(), servers: [makeServer('mcp-git', 'Git')], configs: [git] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[uvxPlugin]} refetchMcps={noop} />);
    openPlugin('Git');

    const check = screen.getByTestId('mcp-probe-check-mcp');
    expect(check).toHaveTextContent('Handshake MCP');
    expect(check).toHaveTextContent('Le programme requis « uvx » n’est pas installé.');
    expect(check).toHaveTextContent('Installez uv, qui fournit uvx');
    expect(check).toHaveTextContent('Dernier test');
  });

  it('a project link (KT-2333) opens the list filtered on that project, other filters cleared', () => {
    const alpha = makeConfig('alpha-config', 'alpha', 'Alpha plugin', { include_general: false, project_ids: ['p1'] });
    const beta = makeConfig('beta-config', 'beta', 'Beta plugin', { include_general: false, project_ids: ['p2'] });
    const overview: McpOverview = {
      ...emptyOverview(),
      servers: [makeServer('alpha', 'Alpha plugin'), makeServer('beta', 'Beta plugin')],
      configs: [alpha, beta],
    };
    localStorage.setItem('kronn:collection-view:plugins', JSON.stringify({ filters: { kind: 'api' } }));
    const applied = vi.fn();
    const { container } = wrap(
      <McpPage
        projects={[makeProject('p1', 'Alpha'), makeProject('p2', 'Beta')]}
        mcpOverview={overview}
        mcpRegistry={[]}
        refetchMcps={noop}
        arrivalProjectId="p2"
        onArrivalProjectApplied={applied}
      />,
    );
    expect(listedConfigIds(container)).toEqual(['beta-config']);
    expect(pluginView().filters).toEqual({ project: 'p2' });
    expect(applied).toHaveBeenCalled();
  });

  // ─── 0.8.6 — Unified Custom plugin edit form ─────────────────────────
  //
  // Regression guards for the live Didomi debug 2026-05-19/20:
  //  - the "Modifier le plugin" button must open the form pre-filled
  //    with name / base_url / fields / endpoints / auth
  //  - submit must call updateCustomSpec (PUT) AND updateConfig (PATCH)
  //    when both server_id and config_id are tracked
  //  - the toast must use the captured name (not the post-reset empty
  //    string — that was the silent-toast bug)
  //
  // The detail panel renders inside a card; the Edit button only shows
  // when the cfg.server_id starts with "custom-" AND the matching
  // server has an api_spec. Both must be true for the form to mount.

  const makeCustomServer = (serverId: string, name: string): McpServer => ({
    id: serverId,
    name,
    description: `${name} API`,
    transport: 'ApiOnly',
    source: 'Manual',
    api_spec: {
      base_url: 'https://api.example.com/v1',
      auth: 'None',
      docs_url: 'https://docs.example.com',
      endpoints: [
        { path: '/users', method: 'GET', description: 'List users' },
        { path: '/users/{id}', method: 'GET', description: 'Get one user' },
      ],
      config_keys: [
        { env_key: 'API_KEY', label: 'API Key', placeholder: 'sk-…', description: '' },
      ],
    },
  });

  const openEditDrawer = async (serverId: string, cfgId: string) => {
    const customServer = makeCustomServer(serverId, 'ExampleAPI');
    const config = makeConfig(cfgId, serverId, 'ExampleAPI', {
      env_keys: ['API_KEY'],
    });
    const overview: McpOverview = {
      servers: [customServer],
      configs: [config],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };

    (mcpsApi.revealSecrets as ReturnType<typeof vi.fn>).mockResolvedValue([
      { key: 'API_KEY', masked_value: 'sk-secret-123', secret: true },
    ]);

    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    fireEvent.click(screen.getByRole('button', { name: 'ExampleAPI — Voir les détails' }));

    // Click "Modifier le plugin" (FR). The label appears in 3 places
    // (button text, button title, helper sentence), so target the
    // actual <button> via title to be unambiguous.
    const editBtn = screen.getByRole('button', { name: 'Modifier le plugin' });
    await act(async () => {
      fireEvent.click(editBtn);
    });
    // The handler awaits revealSecrets BEFORE setting showAddMcp +
    // addMcpSelected → the form renders one microtask after the await
    // resolves. In EDIT mode the save button reads "Enregistrer les
    // modifications" (saveEdit i18n key), not just "Enregistrer".
    await screen.findByText(/Enregistrer les modifications/, undefined, { timeout: 2000 });
  };

  it('Modifier le plugin: opens the form pre-filled with spec values', async () => {
    vi.useRealTimers();
    (mcpsApi.revealSecrets as ReturnType<typeof vi.fn>).mockClear();
    await openEditDrawer('custom-example-abc12345', 'cfg-example-1');

    // Name + Base URL pre-filled.
    const nameInput = screen.getByPlaceholderText(/Salesforce Sales API/) as HTMLInputElement;
    expect(nameInput.value).toBe('ExampleAPI');
    const baseUrlInput = screen.getByPlaceholderText(/my-org\.salesforce\.com/) as HTMLInputElement;
    expect(baseUrlInput.value).toBe('https://api.example.com/v1');

    // Field label pre-filled from spec.config_keys.
    const labelInput = screen.getByPlaceholderText(/Bearer Token/) as HTMLInputElement;
    expect(labelInput.value).toBe('API Key');

    // Endpoint paths pre-filled (rendered as <input value="…">, so we
    // scrape the input values rather than textContent).
    const endpointPathValues = Array.from(
      document.querySelectorAll<HTMLInputElement>('input'),
    ).map(i => i.value);
    expect(endpointPathValues).toContain('/users');
    expect(endpointPathValues).toContain('/users/{id}');

    // 2026-06-09 UX fix: a stored secret renders as a read-only masked
    // indicator + "Remplacer" — NOT a pre-filled (un-round-trippable) nor a
    // blank (looks-wiped) input. So the user always sees a key exists. No
    // value input until they click Remplacer; revealSecrets is never called.
    expect(screen.getByText('Remplacer')).toBeTruthy();
    expect(screen.queryByPlaceholderText('Valeur')).toBeNull();
    expect(mcpsApi.revealSecrets).not.toHaveBeenCalled();
  });

  it('Modifier le plugin: pre-fills default headers and saves them back', async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({});
    const serverId = 'custom-notion-abc12345';
    const server = makeCustomServer(serverId, 'Notion');
    server.api_spec!.default_headers = [{ name: 'Notion-Version', value: '${ENV.NOTION_VERSION}' }];
    const overview: McpOverview = {
      servers: [server],
      configs: [makeConfig('cfg-notion', serverId, 'Notion', { env_keys: ['API_KEY'] })],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Notion — Voir les détails' }));
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Modifier le plugin' })); });
    await screen.findByText(/Enregistrer les modifications/, undefined, { timeout: 2000 });

    expect(screen.getByDisplayValue('Notion-Version')).toBeTruthy();
    expect(screen.getByDisplayValue('${ENV.NOTION_VERSION}')).toBeTruthy();

    fireEvent.click(screen.getByText(/Enregistrer les modifications/));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    const [, spec] = (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mock.calls[0];
    expect(spec.default_headers).toEqual([{ name: 'Notion-Version', value: '${ENV.NOTION_VERSION}' }]);
  });

  const openNotionEdit = async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({});
    const serverId = 'custom-notion-abc12345';
    const server = makeCustomServer(serverId, 'Notion');
    server.api_spec!.endpoints = [
      { path: '/search', method: 'POST', description: 'Search' },
      { path: '/users', method: 'GET', description: 'List users' },
      { path: '/users/me', method: 'GET', description: 'Bot user' },
    ];
    const overview: McpOverview = {
      servers: [server],
      configs: [makeConfig('cfg-notion', serverId, 'Notion', { env_keys: ['API_KEY'] })],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Notion — Voir les détails' }));
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Modifier le plugin' })); });
    await screen.findByText(/Enregistrer les modifications/, undefined, { timeout: 2000 });
  };
  const saveAndReadTestEndpoint = async () => {
    fireEvent.click(screen.getByText(/Enregistrer les modifications/));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    return (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mock.calls[0][1].test_endpoint;
  };

  it('Modifier le plugin: the test endpoint is auto-selected, only safe GETs are selectable', async () => {
    await openNotionEdit();
    const radios = screen.getAllByTestId('mcp-custom-test-endpoint') as HTMLInputElement[];
    expect(radios.map(r => [r.checked, r.disabled])).toEqual([[false, true], [false, false], [true, false]]);
    expect(screen.getByTestId('mcp-custom-test-endpoint-hint').textContent).toContain('GET /users/me');
    expect(await saveAndReadTestEndpoint()).toBe('/users/me');
  });

  it('Modifier le plugin: a test endpoint picked by hand is saved', async () => {
    await openNotionEdit();
    fireEvent.click(screen.getAllByTestId('mcp-custom-test-endpoint')[1]);
    expect((screen.getAllByTestId('mcp-custom-test-endpoint') as HTMLInputElement[])[1].checked).toBe(true);
    expect(screen.getByTestId('mcp-custom-test-endpoint-hint').textContent).toContain('GET /users');
    expect(await saveAndReadTestEndpoint()).toBe('/users');
  });

  it('Modifier le plugin: the 👁 reveals the stored value read-only (coherent with the card)', async () => {
    // Coherence with the card: a stored field can be peeked via the eye —
    // fetched on demand (read-only display, never round-tripped on save).
    vi.useRealTimers();
    (mcpsApi.revealSecrets as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.revealSecrets as ReturnType<typeof vi.fn>).mockResolvedValue([
      { key: 'API_KEY', masked_value: 'sk-secret-123', secret: true },
    ]);
    await openEditDrawer('custom-example-abc12345', 'cfg-example-1');

    // Hidden by default — no plaintext on screen, no reveal call yet.
    expect(screen.queryByDisplayValue('sk-secret-123')).toBeNull();
    expect(mcpsApi.revealSecrets).not.toHaveBeenCalled();

    // Click the eye on the stored field → fetch + show the value read-only.
    fireEvent.click(screen.getByLabelText('Afficher'));
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    expect(mcpsApi.revealSecrets).toHaveBeenCalledWith('cfg-example-1');
    const revealed = screen.getByDisplayValue('sk-secret-123') as HTMLInputElement;
    expect(revealed.readOnly).toBe(true);
  });

  it('Modifier le plugin: Remplacer → typing a new value PATCHes the env', async () => {
    // "Modifier le plugin" is THE one place to edit structure AND
    // credentials (the card is read-only). Clicking "Remplacer" reveals an
    // empty input; typing a value replaces the stored key on save.
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({});
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});

    await openEditDrawer('custom-example-abc12345', 'cfg-example-1');

    // No value input until the user explicitly chooses to replace.
    expect(screen.queryByPlaceholderText('Valeur')).toBeNull();
    fireEvent.click(screen.getByText('Remplacer'));
    const valueInput = screen.getByPlaceholderText('Valeur') as HTMLInputElement;
    expect(valueInput.value).toBe('');
    fireEvent.change(valueInput, { target: { value: 'sk-NEW-rotation' } });

    const saveBtn = screen.getByText(/Enregistrer les modifications/);
    fireEvent.click(saveBtn);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // PUT spec + PATCH env (slugged env_key) both fire.
    expect(mcpsApi.updateCustomSpec).toHaveBeenCalledTimes(1);
    expect(mcpsApi.updateConfig).toHaveBeenCalledTimes(1);
    const [cfgId, envPayload] = (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mock.calls[0];
    expect(cfgId).toBe('cfg-example-1');
    expect(envPayload.env).toEqual({ API_KEY: 'sk-NEW-rotation' });
  });

  it('Modifier le plugin: not replacing keeps the stored key — no env PATCH (no wipe)', async () => {
    // The desync-killer: if the user doesn't click "Remplacer", the stored
    // secret is untouched — the save skips the env PATCH entirely.
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({});

    await openEditDrawer('custom-example-abc12345', 'cfg-example-2');

    // Don't click Remplacer — submit straight away.
    const saveBtn = screen.getByText(/Enregistrer les modifications/);
    fireEvent.click(saveBtn);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mcpsApi.updateCustomSpec).toHaveBeenCalledTimes(1);
    // Stored key untouched → env never patched.
    expect(mcpsApi.updateConfig).not.toHaveBeenCalled();
  });

  // ─── KT-831 — the scope block inside "Modifier le plugin" ───────────

  it('Modifier le plugin: the Global toggle reflects the real config (not always unchecked) and PATCHes on change', async () => {
    // Pre-KT-831 bug: the Global checkbox was never seeded from `cfg.is_global`
    // (always opened unchecked) and `updateCustomSpec` has no scope fields, so
    // toggling it silently did nothing on save.
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.setConfigProjects as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({});
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});
    (mcpsApi.setConfigProjects as ReturnType<typeof vi.fn>).mockResolvedValue(undefined);

    await openEditDrawer('custom-example-abc12345', 'cfg-example-3');

    const globalToggle = screen.getByRole('button', { name: 'Tous les projets' });
    expect(globalToggle).toHaveClass('mcp-project-toggle-off');
    fireEvent.click(globalToggle);

    const saveBtn = screen.getByText(/Enregistrer les modifications/);
    fireEvent.click(saveBtn);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // The scope and the links in one request: one code at most (KT-2342).
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('cfg-example-3', {
      is_global: true,
      include_general: true,
      project_ids: [],
    });
    expect(mcpsApi.setConfigProjects).not.toHaveBeenCalled();
  });

  it('Modifier le plugin (KT-2342): a declined scope keeps the form open and says the scope is kept', async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.setConfigProjects as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({});
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockRejectedValueOnce(declined());

    await openEditDrawer('custom-example-abc12345', 'cfg-example-3');
    fireEvent.click(screen.getByRole('button', { name: 'Tous les projets' }));
    fireEvent.click(screen.getByText(/Enregistrer les modifications/));

    expect(await screen.findByText('API « ExampleAPI » : spec enregistrée, portée conservée')).toBeInTheDocument();
    expect(mcpsApi.updateConfig).toHaveBeenCalledTimes(1);
    expect(mcpsApi.setConfigProjects).not.toHaveBeenCalled();
    expect(screen.queryByText('API « ExampleAPI » mise à jour')).toBeNull();
    expect(screen.getByText(/Enregistrer les modifications/)).toBeInTheDocument();
  });

  it('Modifier le plugin (KT-2342): a declined new address saves nothing and shows no error', async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockRejectedValueOnce(declined());

    await openEditDrawer('custom-example-abc12345', 'cfg-example-3');
    fireEvent.click(screen.getByText(/Enregistrer les modifications/));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mcpsApi.updateCustomSpec).toHaveBeenCalledTimes(1);
    expect(mcpsApi.updateConfig).not.toHaveBeenCalled();
    expect(screen.queryByText(/Échec/)).toBeNull();
    expect(screen.getByText(/Enregistrer les modifications/)).toBeInTheDocument();
  });

  // ─── 0.8.6 (#60) Orphan env warning ──────────────────────────────────

  it('Modifier le plugin: prompts the user when updateCustomSpec reports orphan env keys', async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.cleanupOrphanEnv as ReturnType<typeof vi.fn>).mockClear();
    // Backend reports an orphan (e.g. another config of the same plugin
    // still carries OLD_API_KEY after the rename).
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({
      server: {},
      orphan_env_keys: ['OLD_API_KEY'],
    });
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});
    (mcpsApi.cleanupOrphanEnv as ReturnType<typeof vi.fn>).mockResolvedValue({
      configs_updated: 2,
      total_keys_removed: 2,
    });
    // User confirms the cleanup prompt.
    const confirmSpy = vi.spyOn(window, 'confirm').mockReturnValue(true);

    await openEditDrawer('custom-example-abc12345', 'cfg-example-1');
    fireEvent.click(screen.getByText(/Enregistrer les modifications/));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(confirmSpy).toHaveBeenCalled();
    expect(mcpsApi.cleanupOrphanEnv).toHaveBeenCalledWith(
      'custom-example-abc12345',
      ['OLD_API_KEY'],
    );
    confirmSpy.mockRestore();
  });

  it('Modifier le plugin: cleanup is SKIPPED when user dismisses the orphan prompt', async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.cleanupOrphanEnv as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({
      server: {},
      orphan_env_keys: ['OLD_API_KEY'],
    });
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});
    const confirmSpy = vi.spyOn(window, 'confirm').mockReturnValue(false);

    await openEditDrawer('custom-example-abc12345', 'cfg-example-1');
    fireEvent.click(screen.getByText(/Enregistrer les modifications/));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(confirmSpy).toHaveBeenCalled();
    // Dismissed → cleanup NEVER called.
    expect(mcpsApi.cleanupOrphanEnv).not.toHaveBeenCalled();
    confirmSpy.mockRestore();
  });

  it('Modifier le plugin: no orphan keys → no prompt at all', async () => {
    vi.useRealTimers();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.cleanupOrphanEnv as ReturnType<typeof vi.fn>).mockClear();
    (mcpsApi.updateCustomSpec as ReturnType<typeof vi.fn>).mockResolvedValue({
      server: {},
      orphan_env_keys: [],
    });
    (mcpsApi.updateConfig as ReturnType<typeof vi.fn>).mockResolvedValue({});
    const confirmSpy = vi.spyOn(window, 'confirm');

    await openEditDrawer('custom-example-abc12345', 'cfg-example-1');
    fireEvent.click(screen.getByText(/Enregistrer les modifications/));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    // Happy path : empty orphan list → no confirm + no cleanup call.
    expect(confirmSpy).not.toHaveBeenCalled();
    expect(mcpsApi.cleanupOrphanEnv).not.toHaveBeenCalled();
    confirmSpy.mockRestore();
  });

  it('Modifier le plugin: button is HIDDEN for non-custom plugins', () => {
    // Sanity guard: the edit button must NOT show for vendor-built
    // plugins (mcp-github, api-chartbeat, etc.) — those are owned by
    // the registry, not the user.
    const vendorServer: McpServer = {
      id: 'api-chartbeat',
      name: 'Chartbeat',
      description: 'Chartbeat',
      transport: 'ApiOnly',
      source: 'Registry',
      api_spec: {
        base_url: 'https://api.chartbeat.com',
        auth: 'None',
        endpoints: [],
        config_keys: [],
      },
    };
    const cfg = makeConfig('cfg-cb', 'api-chartbeat', 'Chartbeat');
    const overview: McpOverview = {
      servers: [vendorServer],
      configs: [cfg],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Chartbeat — Voir les détails' }));
    expect(screen.queryByRole('button', { name: 'Modifier le plugin' })).toBeNull();
  });

  // ─── 0.8.6 (#29) — Endpoints autodiscovery banner ─────────────────────
  //
  // On legacy Custom plugins (`server_id` startsWith `custom-`) whose
  // `api_spec.endpoints[]` is empty, the detail panel surfaces a banner
  // pushing the user toward the AI helper (re-uses the existing edit
  // form which embeds the CustomApiAiHelper). For registry plugins OR
  // for Custom plugins with declared endpoints, the banner stays hidden.

  it('autodiscovery banner: shown for Custom plugins with no endpoints', async () => {
    const server: McpServer = {
      id: 'custom-legacy-abc12345',
      name: 'LegacyAPI',
      description: 'A legacy custom plugin',
      transport: 'ApiOnly',
      source: 'Manual',
      api_spec: {
        base_url: 'https://api.legacy.com',
        auth: 'None',
        docs_url: 'https://docs.legacy.com',
        endpoints: [], // ← the trigger
        config_keys: [],
      },
    };
    const cfg = makeConfig('cfg-legacy', 'custom-legacy-abc12345', 'LegacyAPI');
    const overview: McpOverview = {
      servers: [server],
      configs: [cfg],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('LegacyAPI');
    const banner = document.querySelector('[data-testid="mcp-autodiscovery-banner"]');
    expect(banner).not.toBeNull();
    // Banner has the CTA button (uses Sparkles icon + i18n key).
    const ctaBtn = banner!.querySelector('.mcp-autodiscovery-banner-cta');
    expect(ctaBtn).not.toBeNull();
  });

  it('autodiscovery banner: HIDDEN for Custom plugins WITH endpoints declared', async () => {
    const server: McpServer = {
      id: 'custom-good-xyz98765',
      name: 'GoodAPI',
      description: 'Custom plugin already enriched',
      transport: 'ApiOnly',
      source: 'Manual',
      api_spec: {
        base_url: 'https://api.good.com',
        auth: 'None',
        endpoints: [
          { path: '/things', method: 'GET', description: 'List things' },
        ],
        config_keys: [],
      },
    };
    const cfg = makeConfig('cfg-good', 'custom-good-xyz98765', 'GoodAPI');
    const overview: McpOverview = {
      servers: [server],
      configs: [cfg],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('GoodAPI');
    expect(
      document.querySelector('[data-testid="mcp-autodiscovery-banner"]'),
    ).toBeNull();
  });

  // ─── KT-833 — one export/import flow (the bundle) and a labelled rescan ───

  const customOverview = (): McpOverview => {
    const server: McpServer = {
      id: 'custom-exportme-aaa11111',
      name: 'ExportMe',
      description: 'A custom plugin',
      transport: 'ApiOnly',
      source: 'Manual',
      api_spec: {
        base_url: 'https://api.exportme.com',
        auth: 'None',
        docs_url: null,
        endpoints: [],
        config_keys: [],
      },
    };
    return {
      servers: [server],
      configs: [makeConfig('cfg-exportme', 'custom-exportme-aaa11111', 'ExportMe')],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
  };

  it('a custom plugin has no per-plugin JSON export, only the bundle export', () => {
    wrap(<McpPage projects={[]} mcpOverview={customOverview()} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('ExportMe');
    expect(document.querySelector('[data-testid="mcp-custom-export-json"]')).toBeNull();
    expect(document.querySelector('[data-testid="mcp-export-modal"]')).toBeNull();
  });

  it('the Add panel import tile opens the bundle import instead of a paste form', () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(getAddPluginButton());
    fireEvent.click(document.querySelector('[data-testid="mcp-import-bundle-tile"]') as HTMLElement);
    expect(document.querySelector('[data-testid="mcp-import-json-form"]')).toBeNull();
    expect(screen.getByRole('dialog', { name: 'Importer des plugins' })).toBeInTheDocument();
    expect(document.querySelector('.mcp-add-modal-backdrop')).toBeNull();
  });

  it('labels the toolbar rescan instead of calling it a sync', () => {
    wrap(<McpPage projects={[]} mcpOverview={customOverview()} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    expect(screen.getByRole('menuitem', { name: 'Rescanner les .mcp.json des projets' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Synchroniser' })).toBeNull();
  });

  it('reports created, merged, rewritten and removed after applying a rescan', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    vi.mocked(mcpsApi.refresh)
      .mockResolvedValueOnce({ dry_run: true, configs_created: 2, configs_merged: 1, configs_deleted: 3, label_clashes: [], env_invalid: [], projects_affected: 4, overview })
      .mockResolvedValueOnce({ dry_run: false, configs_created: 2, configs_merged: 1, configs_deleted: 3, label_clashes: [], env_invalid: [], projects_affected: 4, projects_rewritten: 5, overview });
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    await act(async () => { fireEvent.click(screen.getByTestId('mcp-rescan-preview-button')); });
    expect(screen.getByRole('region', { name: 'Aperçu du rescan' })).toHaveTextContent('4 projets concernés');
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Appliquer le rescan' })); });
    expect(screen.getByText(/2 créées, 1 fusionnée, 5 fichiers de projet réécrits, 3 doublons supprimés/)).toBeInTheDocument();
  });

  it('shows a rescan failure on screen and keeps the preview', async () => {
    const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
    vi.mocked(mcpsApi.refresh)
      .mockResolvedValueOnce({ dry_run: true, configs_created: 0, configs_merged: 0, configs_deleted: 0, label_clashes: [], env_invalid: [], projects_affected: 0, overview })
      .mockRejectedValueOnce(new Error('disk full'));
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);

    await act(async () => { fireEvent.click(screen.getByTestId('mcp-rescan-preview-button')); });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Appliquer le rescan' })); });
    expect(screen.getByText(/Rescan impossible : .*disk full/)).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Aperçu du rescan' })).toBeInTheDocument();
  });


  it('autodiscovery banner: HIDDEN for registry (non-custom) plugins', async () => {
    // Registry plugins (mcp-github, api-chartbeat...) are owned by the
    // registry, not by the user — the banner has no business surfacing
    // on them, even when they have no endpoints (which would be a
    // registry catalog bug, not a user-actionable state).
    const server: McpServer = {
      id: 'api-chartbeat',
      name: 'Chartbeat',
      description: 'Chartbeat (registry)',
      transport: 'ApiOnly',
      source: 'Registry',
      api_spec: {
        base_url: 'https://api.chartbeat.com',
        auth: 'None',
        endpoints: [], // hypothetically empty
        config_keys: [],
      },
    };
    const cfg = makeConfig('cfg-cb', 'api-chartbeat', 'Chartbeat');
    const overview: McpOverview = {
      servers: [server],
      configs: [cfg],
      customized_contexts: [],
      incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    openPlugin('Chartbeat');
    expect(
      document.querySelector('[data-testid="mcp-autodiscovery-banner"]'),
    ).toBeNull();
  });

  // ── 0.8.6 phase 4 — type filter (MCP / API / CLI) on the Add MCP
  //    discovery panel (audit feedback 2026-05-22). Pins the contract :
  //    user can narrow the registry to one transport kind, the `cli`
  //    bucket isolates the wrapper plugins (Fastly, GitLab) that look
  //    like MCP but require a local CLI binary install.
  describe('Add MCP discovery — type filter (0.8.6 phase 4)', () => {
    const mcpServer: McpDefinition = {
      id: 'mcp-postgres', name: 'PostgreSQL',
      description: 'SQL',
      transport: { Stdio: { command: 'npx', args: ['-y', '@mcp/postgres'] } },
      env_keys: [], tags: ['database', 'sql'],
      token_url: null, token_help: null,
      publisher: 'Anthropic', official: false,
      api_spec: null,
    };
    const apiServer: McpDefinition = {
      id: 'api-resend', name: 'Resend',
      description: 'Transactional email',
      transport: 'ApiOnly',
      env_keys: [], tags: ['email', 'communication'],
      token_url: null, token_help: null,
      publisher: 'Resend', official: true,
      api_spec: { base_url: 'https://api.resend.com', auth: 'None',
        endpoints: [], config_keys: [] },
    };
    const cliServer: McpDefinition = {
      id: 'mcp-fastly', name: 'Fastly',
      description: 'CDN management',
      transport: { Stdio: { command: 'fastly-mcp', args: [] } },
      env_keys: [], tags: ['cli', 'cdn', 'cache'],
      token_url: null, token_help: null,
      publisher: 'Fastly', official: true,
      api_spec: null,
    };

    const openAddMcpPanel = async () => {
      // Locate the "Ajouter" / "Add" CTA via its stable test attribute :
      // `data-tour-id="add-plugin-btn"` was added for the onboarding
      // tour and survives localisation changes.
      await act(async () => { fireEvent.click(getAddPluginButton()); });
    };

    it('renders 4 filter pills (All / MCP / API / CLI) with All active by default', async () => {
      const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
      wrap(<McpPage projects={[]} mcpOverview={overview}
        mcpRegistry={[mcpServer, apiServer, cliServer]} refetchMcps={noop} />);
      await openAddMcpPanel();
      const all = document.querySelector('[data-testid="mcp-kind-filter-all"]');
      const mcp = document.querySelector('[data-testid="mcp-kind-filter-mcp"]');
      const api = document.querySelector('[data-testid="mcp-kind-filter-api"]');
      const cli = document.querySelector('[data-testid="mcp-kind-filter-cli"]');
      expect(all).toBeTruthy();
      expect(mcp).toBeTruthy();
      expect(api).toBeTruthy();
      expect(cli).toBeTruthy();
      expect(all?.getAttribute('data-active')).toBe('true');
      expect(cli?.getAttribute('data-active')).toBe('false');
    });

    it('CLI filter narrows registry to only plugins with the cli tag', async () => {
      const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
      wrap(<McpPage projects={[]} mcpOverview={overview}
        mcpRegistry={[mcpServer, apiServer, cliServer]} refetchMcps={noop} />);
      await openAddMcpPanel();
      // Click CLI filter.
      const cliBtn = document.querySelector('[data-testid="mcp-kind-filter-cli"]') as HTMLElement;
      await act(async () => { fireEvent.click(cliBtn); });
      // Fastly visible.
      expect(document.body.textContent).toContain('Fastly');
      // PostgreSQL (pure MCP) + Resend (API) hidden.
      expect(document.body.textContent).not.toContain('PostgreSQL');
      expect(document.body.textContent).not.toContain('Resend');
    });

    it('API filter narrows to ApiOnly plugins', async () => {
      const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
      wrap(<McpPage projects={[]} mcpOverview={overview}
        mcpRegistry={[mcpServer, apiServer, cliServer]} refetchMcps={noop} />);
      await openAddMcpPanel();
      const apiBtn = document.querySelector('[data-testid="mcp-kind-filter-api"]') as HTMLElement;
      await act(async () => { fireEvent.click(apiBtn); });
      expect(document.body.textContent).toContain('Resend');
      expect(document.body.textContent).not.toContain('PostgreSQL');
      expect(document.body.textContent).not.toContain('Fastly');
    });

    it('MCP filter narrows to non-CLI non-API plugins (pure MCP + hybrid)', async () => {
      const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
      wrap(<McpPage projects={[]} mcpOverview={overview}
        mcpRegistry={[mcpServer, apiServer, cliServer]} refetchMcps={noop} />);
      await openAddMcpPanel();
      const mcpBtn = document.querySelector('[data-testid="mcp-kind-filter-mcp"]') as HTMLElement;
      await act(async () => { fireEvent.click(mcpBtn); });
      expect(document.body.textContent).toContain('PostgreSQL');
      // CLI wrapper (Fastly) is bucketed separately and MUST NOT appear
      // under MCP filter — the whole point of the new type split.
      expect(document.body.textContent).not.toContain('Fastly');
      // API-only also excluded.
      expect(document.body.textContent).not.toContain('Resend');
    });

    it('pinned Custom API tile follows the kind filter (visible under All/API, hidden under MCP/CLI)', async () => {
      const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
      wrap(<McpPage projects={[]} mcpOverview={overview}
        mcpRegistry={[mcpServer, apiServer, cliServer]} refetchMcps={noop} />);
      await openAddMcpPanel();
      const tile = () => document.querySelector('[data-tour-id="custom-api-tile"]');
      const click = async (kind: string) => {
        const btn = document.querySelector(`[data-testid="mcp-kind-filter-${kind}"]`) as HTMLElement;
        await act(async () => { fireEvent.click(btn); });
      };
      // Default (All): the Custom API tile is an API-only plugin → shown.
      expect(tile()).toBeTruthy();
      // MCP / CLI: it is NOT an MCP nor a CLI wrapper → hidden.
      await click('mcp');
      expect(tile()).toBeNull();
      await click('cli');
      expect(tile()).toBeNull();
      // API: shown again.
      await click('api');
      expect(tile()).toBeTruthy();
    });

    // KT-2020 — a CLI card read "MCP" and its tooltip was the raw key
    // `mcp.kind.cliTooltip`: the badge only knew `api` and `hybrid`.
    const hybridServer: McpDefinition = {
      id: 'mcp-hybrid', name: 'Hybrid Tool',
      description: 'Both',
      transport: { Stdio: { command: 'hybrid-mcp', args: [] } },
      env_keys: [], tags: ['tools'],
      token_url: null, token_help: null,
      publisher: 'Someone', official: false,
      api_spec: { base_url: 'https://api.example.com', auth: 'None', endpoints: [], config_keys: [] },
    };
    const kindBadgeOf = (name: string) => {
      const card = Array.from(document.querySelectorAll<HTMLElement>('.mcp-registry-grid .mcp-registry-card'))
        .find(c => c.querySelector('.mcp-registry-card-name')?.textContent === name);
      if (!card) throw new Error(`${name} card not found`);
      const badge = card.querySelector<HTMLElement>('.mcp-kind-badge');
      if (!badge) throw new Error(`${name} card has no kind badge`);
      return badge;
    };

    it.each(['fr', 'en', 'es', 'zh'] as const)('labels a CLI registry card "CLI" with the terminal icon and a translated tooltip (%s, KT-2020)', async (locale) => {
      localStorage.setItem('kronn:ui-locale', locale);
      vi.mocked(configApi.getUiLanguage).mockResolvedValueOnce(locale);
      const overview: McpOverview = { servers: [], configs: [], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [] };
      wrap(<McpPage projects={[]} mcpOverview={overview}
        mcpRegistry={[mcpServer, apiServer, cliServer, hybridServer]} refetchMcps={noop} />);
      await act(async () => {});
      await openAddMcpPanel();
      const dict = dictionaries[locale];

      const cli = kindBadgeOf('Fastly');
      expect(cli).toHaveClass('mcp-kind-badge-cli');
      expect(cli.textContent?.trim()).toBe(dict['mcp.kind.cli']);
      expect(cli.textContent?.trim()).toBe('CLI');
      expect(cli.getAttribute('title')).toBe(dict['mcp.kind.cliTooltip']);
      expect(cli.querySelector('svg.lucide-terminal')).not.toBeNull();

      // The other kinds keep their own label and tooltip.
      expect(kindBadgeOf('PostgreSQL').getAttribute('title')).toBe(dict['mcp.kind.mcpTooltip']);
      expect(kindBadgeOf('Resend').getAttribute('title')).toBe(dict['mcp.kind.apiTooltip']);
      expect(kindBadgeOf('Hybrid Tool').getAttribute('title')).toBe(dict['mcp.kind.hybridTooltip']);

      // No kind badge anywhere in the form names itself with a key.
      const badges = Array.from(document.querySelectorAll<HTMLElement>('.mcp-kind-badge'));
      expect(badges.length).toBeGreaterThanOrEqual(5);
      for (const badge of badges) {
        const title = badge.getAttribute('title') ?? '';
        expect(title).not.toBe('');
        expect(title, `kind badge "${badge.textContent}" has a key for a title`).not.toMatch(/^[a-z][A-Za-z0-9]*(\.[A-Za-z0-9]+)+$/);
        expect(badge.textContent).not.toMatch(/\bmcp\.kind\./);
      }
    });
  });
});

// KT-1893 — inventory of what a Plugins row and its list offered before the
// shell drew them, and where each one is now. A feature that disappears fails here.
//
//   row "…" menu   copy ID (single delete stays in the detail sheet)
//   row star       add to / remove from Favorites
//   row status     health: ready / to check / error (the former dot)
//   row badges     built-in, broken secrets, token refused, stale config, failing endpoint
//   row meta       server · scope, kind, local CLI sync, key count
//   sections       Favorites, Recently tested (5, from 20 plugins), All plugins; folding persisted, undone by a search
//   list bar       ? help, "Test all", "+" add, "…" sort / select several / export / import / rescan, filter → panel
describe('Plugins list row (KT-1893 inventory)', () => {
  it('keeps a selected plugin selected while a search hides it', () => {
    const configs = [makeConfig('c1', 'github', 'GitHub', { label: 'GitHub Main' }), makeConfig('c2', 'slack', 'Slack', { label: 'Slack Main' })];
    const overview: McpOverview = {
      servers: [makeServer('github', 'GitHub'), makeServer('slack', 'Slack')],
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'Sélectionner' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ }));
    const search = screen.getByRole('searchbox', { name: 'Rechercher un plugin ou un projet...' });
    fireEvent.change(search, { target: { value: 'Slack' } });
    expect(screen.queryByRole('checkbox', { name: /GitHub Main.*sélectionné/ })).toBeNull();
    fireEvent.change(search, { target: { value: '' } });
    expect(screen.getByRole('checkbox', { name: /GitHub Main.*sélectionné/ })).toBeChecked();
  });

  it('keeps every row action, badge, section and list-bar entry', async () => {
    const { apiCallLogs } = await import('../../lib/api');
    vi.mocked(apiCallLogs.drift).mockResolvedValueOnce([
      { plugin_slug: 'github', endpoint_path: '/v1/gone', http_status: 404, failures: 3, successes: 0, last_seen: '2026-08-20T10:00:00Z' },
    ]);
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const probe = [{ access: 'mcp' as const, ok: true, code: 'ok' as const, summary: '', tested_at: '2026-09-27T12:00:00Z' }];
    const configs = [
      makeConfig('fav', 'github', 'GitHub', { label: 'GitHub', secrets_broken: true, env_keys: ['A', 'B'], pinned: true }),
      makeConfig('tested', 'tested', 'Tested', { last_probes: probe }),
      {
        ...makeConfig('builtin', 'kronn-internal', 'kronn-internal', {
          registry_drift: { orphaned: false, stored_env_keys: [], expected_env_keys: [], unexpected_env_keys: [], missing_env_keys: [] },
        }),
        auth_failure: { kind: 'refused' as const, message: 'denied', failed_at: '2026-09-27T12:00:00Z' },
      },
    ];
    const overview: McpOverview = {
      servers: configs.map(config => makeServer(config.server_id, config.server_name)),
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});

    // Sections.
    const sections = Array.from(document.querySelectorAll('.collection-shell-sections > .collection-section'), section => section.getAttribute('data-section-id'));
    expect(sections).toEqual(['favorites', 'all']);

    // Row: status, meta, badges, star and "…".
    const fav = document.querySelector('[data-row-id="fav"]') as HTMLElement;
    expect(within(fav).getByTestId('mcp-row-health')).toBeInTheDocument();
    expect(fav).toHaveTextContent('2 clés');
    expect(within(fav).getByRole('img', { name: /secrets de ce plugin/ })).toHaveTextContent('Secrets');
    expect(within(fav).getByTestId('mcp-endpoint-drift-github')).toHaveTextContent('spec à vérifier');
    const builtin = document.querySelector('[data-row-id="builtin"]') as HTMLElement;
    expect(within(builtin).getByRole('img', { name: /MCP intégré/ })).toHaveTextContent('Intégré');
    expect(within(builtin).getByTestId('mcp-token-refused-badge-builtin')).toBeInTheDocument();
    expect(within(builtin).getByText('Config obsolète')).toBeInTheDocument();
    fireEvent.click(within(fav).getByRole('button', { name: 'Retirer des favoris · GitHub' }));
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('fav', { pinned: false });
    const tested = document.querySelector('[data-row-id="tested"]') as HTMLElement;
    fireEvent.click(within(tested).getByRole('button', { name: 'Plus d’actions · Tested' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Copier l’ID' }));
    await act(async () => {});
    expect(writeText).toHaveBeenCalledWith('tested');

    // List bar.
    vi.mocked(mcpsApi.testAll).mockResolvedValue({ results: [] });
    const testAll = screen.getByTestId('mcp-list-test-all');
    expect(testAll).toHaveAccessibleName('Tester tout');
    await act(async () => { fireEvent.click(testAll); });
    expect(mcpsApi.testAll).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[data-tour-id="add-plugin-btn"]')).toHaveAttribute('data-variant', 'neutral');
    expect(expectOnePrimary('Ajouter un plugin').closest('.collection-shell-detail')).not.toBeNull();
    expect(screen.getByRole('button', { name: 'Filtres' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Plus d’actions' }));
    const menu = screen.getByRole('menu');
    expect(Array.from(menu.querySelectorAll('[role^="menuitem"]'), item => item.textContent)).toEqual([
      'Nom', 'Type de plugin', 'Portée', 'Ordre inversé',
      'Sélectionner', 'Exporter des plugins', 'Importer des plugins', 'Rescanner les .mcp.json des projets',
    ]);
  });
});

// KT-2257 — the scan of each plugin: a badge in the list, the report in the detail sheet.
describe('Plugins security scan (KT-2257)', () => {
  const scanReport = (over: Partial<ScanReport> = {}): ScanReport => ({
    state: 'no_signal', findings: [], complete: true, incomplete_reasons: [], ...over,
  });
  const driftedPin: ToolsPin = {
    pinned_hash: 'a'.repeat(64), pinned_at: '2026-12-01T10:00:00Z',
    last_hash: 'b'.repeat(64), last_seen_at: '2026-12-05T10:00:00Z', tool_count: 1, drifted: true,
  };
  const renderWithSecurity = async (security: McpSecurityStatus[]) => {
    const configs = ['blocked', 'flagged', 'incomplete', 'unscanned', 'quiet', 'missing'].map(id => makeConfig(id, id, id));
    const overview: McpOverview = {
      servers: configs.map(config => makeServer(config.server_id, config.server_name)),
      configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security,
    };
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
  };
  const badge = (id: string) => screen.queryByTestId(`mcp-scan-badge-${id}`);

  it('shows found signals and an incomplete scan as badges, with the detail panel tones', async () => {
    await renderWithSecurity([
      { config_id: 'blocked', server_id: 'blocked', report: scanReport({ state: 'blocked' }), tools: driftedPin },
      { config_id: 'flagged', server_id: 'flagged', report: scanReport({ state: 'flagged' }) },
      { config_id: 'incomplete', server_id: 'incomplete', report: scanReport({ state: 'unscanned', complete: false, incomplete_reasons: ['tools/list was never read'] }), tools: driftedPin },
      { config_id: 'unscanned', server_id: 'unscanned', report: scanReport({ state: 'unscanned', complete: false }) },
      { config_id: 'quiet', server_id: 'quiet', report: scanReport(), tools: driftedPin },
    ]);
    expect(badge('blocked')).toHaveAttribute('data-tone', 'danger');
    expect(badge('blocked')).toHaveTextContent('signal critique');
    expect(badge('flagged')).toHaveAttribute('data-tone', 'warning');
    expect(badge('incomplete')).toHaveAttribute('data-tone', 'neutral');
    expect(badge('incomplete')).toHaveTextContent('analyse incomplète');
    expect(badge('unscanned')).toBeNull();
    expect(badge('quiet')).toBeNull();
    expect(badge('missing')).toBeNull();
    // The tools drift is its own badge, next to whatever the report says.
    for (const id of ['blocked', 'incomplete', 'quiet']) {
      expect(screen.getByTestId(`mcp-tools-drift-badge-${id}`)).toBeInTheDocument();
    }
    expect(screen.queryByTestId('mcp-tools-drift-badge-flagged')).toBeNull();
  });

  it('says the scan is unknown for a plugin the overview has no scan for', async () => {
    await renderWithSecurity([]);
    openPlugin('missing');
    const section = screen.getByTestId('mcp-security-scan');
    expect(within(section).getByTestId('scan-panel')).toHaveAttribute('data-state', 'unscanned');
    expect(section).toHaveTextContent("L'analyse n'a pas pu être lue");
    expect(within(section).queryByTestId('scan-state')).toBeNull();
  });
});

// KT-2355 — a launch no human approved: a badge in the list, the launch and its
// approval in the detail sheet.
describe('Plugin launch approval (KT-2355)', () => {
  const review = {
    command: 'sh',
    args: ['-c', 'exit 0', '--token', '••••••'],
    env: [
      { key: 'ACME_TOKEN', credential: true, value: null, masked: false },
      { key: 'ACME_ENDPOINT', credential: false, value: null, masked: false },
      { key: 'PATH', credential: false, value: '/opt/acme/bin', masked: false },
    ],
    digest: 'digest-of-this-launch',
  };
  const overviewOf = (configs: McpConfigDisplay[]): McpOverview => ({
    servers: configs.map(config => makeServer(config.server_id, config.server_name)),
    configs, customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
  });

  it('badges a launch to approve and approves the launch the sheet shows', async () => {
    const cleared = makeConfig('acme-config', 'manual-acme', 'Acme');
    const config = { ...cleared, launch_review: review };
    const approved = makeConfig('other-config', 'manual-other', 'Other');
    const overview: McpOverview = {
      servers: [makeServer('manual-acme', 'Acme'), makeServer('manual-other', 'Other')],
      configs: [config, approved], customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
    };
    vi.mocked(mcpsApi.approveLaunch).mockResolvedValueOnce(cleared);
    const refetch = vi.fn();
    wrap(<McpPage projects={[]} mcpOverview={overview} mcpRegistry={[]} refetchMcps={refetch} />);
    await act(async () => {});

    // Claude round 5 (S6): the row's status pill says it, the full words on hover.
    const badge = screen.getByTestId('mcp-launch-unapproved-badge-acme-config');
    expect(badge).toHaveClass('collection-row-status');
    expect(badge).toHaveTextContent('À approuver');
    expect(badge).toHaveAttribute('title', 'Lancement à approuver');
    expect(screen.queryByTestId('mcp-launch-unapproved-badge-other-config')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Acme — Voir les détails' }));
    const health = screen.getByTestId('mcp-launch-unapproved-health');
    expect(health).toHaveTextContent('Lancement à approuver');
    expect(health).toHaveTextContent('Pas chargé dans l’agent avant votre approbation');
    const notice = screen.getByTestId('mcp-launch-approval');
    expect(notice).toHaveTextContent('n’a pas été approuvé par un humain');
    expect(within(notice).getByTestId('launch-review-command')).toHaveTextContent('sh');
    expect(within(notice).getByTestId('launch-review-args')).toHaveTextContent('-c exit 0 --token ••••••');
    expect(within(notice).getByTestId('launch-review-env-PATH')).toHaveTextContent('PATH=/opt/acme/bin');
    expect(within(notice).getByTestId('launch-review-env-ACME_ENDPOINT')).toHaveTextContent('ACME_ENDPOINTvaleur masquée');
    expect(within(notice).getByTestId('launch-review-hidden')).toHaveTextContent('Les valeurs masquées font partie de ce que vous approuvez.');
    expect(within(notice).queryByRole('button')).toBeNull();

    // Approve leads; Test follows and says why it would be refused.
    expect(expectOnePrimary('Approuver')).toHaveAttribute('data-testid', 'mcp-header-approve');
    expect(screen.getByTestId('mcp-header-probe'))
      .toHaveAttribute('title', 'Le test sera refusé tant que ce lancement n’est pas approuvé.');

    await act(async () => { fireEvent.click(screen.getByTestId('mcp-header-approve')); });
    expect(mcpsApi.approveLaunch).toHaveBeenCalledWith('acme-config', 'digest-of-this-launch');
    expect(refetch).toHaveBeenCalled();
  });

  // Review round 4 (UI-1): an unapproved launch is loaded nowhere, so it is not counted as loaded.
  it('groups a launch to approve apart from the loaded ones and counts it apart', async () => {
    const unapproved = { ...makeConfig('acme-config', 'manual-acme', 'Acme'), launch_review: review };
    const approved = makeConfig('other-config', 'manual-other', 'Other');
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overviewOf([unapproved, approved])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});

    const summary = screen.getByLabelText('Résumé de santé des plugins');
    expect(summary).toHaveTextContent('2 plugins');
    // One form per count: « 1 serveur MCP chargé », never « 1 serveurs ».
    expect(summary).toHaveTextContent('1 serveur MCP chargé');
    expect(summary).not.toHaveTextContent('serveurs MCP chargés');
    expect(screen.getByTestId('mcp-summary-to-approve')).toHaveTextContent('1 à approuver');
    // The launch to approve is no « à vérifier »: one name per state.
    expect(summary).toHaveTextContent('1 à vérifier');

    const toApprove = screen.getByTestId('mcp-approve-lane');
    expect(within(toApprove).getByRole('heading', { name: 'À approuver' })).toBeInTheDocument();
    expect(toApprove).toHaveTextContent('Acme');
    expect(toApprove).toHaveTextContent('Pas chargé dans l’agent avant votre approbation');
    expect(toApprove).not.toHaveTextContent('Other');
    const loaded = container.querySelector('.mcp-access-lane[data-access="mcp"]') as HTMLElement;
    expect(within(loaded).getByRole('heading', { name: 'Chargés dans l’agent' })).toBeInTheDocument();
    expect(loaded).toHaveTextContent('Other');
    expect(loaded).not.toHaveTextContent('Acme');

    // The list row of a launch to approve carries its badge, and no health pill beside it (NIT 12).
    const row = container.querySelector('[data-row-id="acme-config"]') as HTMLElement;
    expect(within(row).getByTestId('mcp-launch-unapproved-badge-acme-config')).toBeInTheDocument();
    expect(within(row).queryByTestId('mcp-row-health')).toBeNull();
    const other = container.querySelector('[data-row-id="other-config"]') as HTMLElement;
    expect(within(other).getByTestId('mcp-row-health')).toBeInTheDocument();
  });

  it('counts each summary line with its own plural form', async () => {
    const two = [makeConfig('a-config', 'manual-a', 'A'), makeConfig('b-config', 'manual-b', 'B')];
    wrap(<McpPage projects={[]} mcpOverview={overviewOf(two)} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    const summary = screen.getByLabelText('Résumé de santé des plugins');
    expect(summary).toHaveTextContent('2 serveurs MCP chargés');
    expect(screen.queryByTestId('mcp-summary-to-approve')).toBeNull();
    expect(screen.queryByTestId('mcp-approve-lane')).toBeNull();
  });

  // Review round 4 (UI-2): a title does not show on touch; the reason is on the page.
  it('disables every « Tester » of a launch to approve and says why', async () => {
    const unapproved = { ...makeConfig('acme-config', 'manual-acme', 'Acme', { interfaces: ['mcp', 'api'] }), launch_review: review };
    wrap(<McpPage projects={[]} mcpOverview={overviewOf([unapproved])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole('button', { name: 'Acme — Voir les détails' }));

    const accessButtons = within(screen.getByTestId('mcp-access-health')).getAllByRole('button', { name: 'Tester' });
    expect(accessButtons).toHaveLength(2);
    const buttons = [
      [screen.getByTestId('mcp-header-probe'), 'mcp-test-blocked-header'],
      ...accessButtons.map(button => [button, `mcp-test-blocked-access-${button.closest('[data-access]')?.getAttribute('data-access')}`] as const),
      [screen.getByTestId('mcp-probe-button'), 'mcp-test-blocked-probe'],
    ] as const;
    expect(new Set(buttons.map(([, reason]) => reason)).size).toBe(4);
    for (const [button, reason] of buttons) {
      expect(button).toBeDisabled();
      expect(button).toHaveAttribute('aria-describedby', reason);
      expect(button).toHaveAccessibleDescription('Approuvez d’abord le lancement');
      expect(screen.getByTestId(reason)).toHaveTextContent('Approuvez d’abord le lancement');
      // Review round 5 (NIT 7): each reason sits with its own button.
      expect(button.closest('.kr-test-action')).toContainElement(screen.getByTestId(reason));
      fireEvent.click(button);
    }
    expect(mcpsApi.probeConfig).not.toHaveBeenCalled();
  });

  it('lets an approved launch be tested, with no reason shown', async () => {
    const approved = makeConfig('other-config', 'manual-other', 'Other');
    wrap(<McpPage projects={[]} mcpOverview={overviewOf([approved])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole('button', { name: 'Other — Voir les détails' }));
    for (const button of [screen.getByTestId('mcp-header-probe'), screen.getByTestId('mcp-probe-button')]) {
      expect(button).toBeEnabled();
      expect(button).not.toHaveAttribute('aria-describedby');
    }
    expect(screen.queryByText('Approuvez d’abord le lancement')).toBeNull();
  });

  // Review round 4 (I5): a value shown with a masked segment holds more than is shown.
  it('warns that masked values are approved whenever a shown value has a masked segment', async () => {
    const masked = {
      ...review,
      args: ['-c', 'exit 0'],
      env: [{ key: 'NODE_OPTIONS', credential: false, value: '--require /tmp/x.js ••••••', masked: true }],
    };
    const unapproved = { ...makeConfig('acme-config', 'manual-acme', 'Acme'), launch_review: masked };
    wrap(<McpPage projects={[]} mcpOverview={overviewOf([unapproved])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole('button', { name: 'Acme — Voir les détails' }));
    const notice = screen.getByTestId('mcp-launch-approval');
    expect(within(notice).getByTestId('launch-review-env-NODE_OPTIONS')).toHaveTextContent('NODE_OPTIONS=--require /tmp/x.js ••••••');
    expect(within(notice).getByTestId('launch-review-hidden')).toHaveTextContent('Les valeurs masquées font partie de ce que vous approuvez.');
  });

  // Review round 5 (3c): a masked command is approved unseen too.
  it('warns that masked values are approved when only the command is masked', async () => {
    const masked = {
      ...review,
      command: '/opt/••••••/bin/acme',
      args: ['-c', 'exit 0'],
      env: [{ key: 'PATH', credential: false, value: '/opt/acme/bin', masked: false }],
    };
    const unapproved = { ...makeConfig('acme-config', 'manual-acme', 'Acme'), launch_review: masked };
    wrap(<McpPage projects={[]} mcpOverview={overviewOf([unapproved])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole('button', { name: 'Acme — Voir les détails' }));
    const notice = screen.getByTestId('mcp-launch-approval');
    expect(within(notice).getByTestId('launch-review-command')).toHaveTextContent('/opt/••••••/bin/acme');
    expect(within(notice).getByTestId('launch-review-hidden')).toHaveTextContent('Les valeurs masquées font partie de ce que vous approuvez.');
  });

  // Review round 5 (item 5): an env no program can receive has its own state,
  // names its key everywhere, and is never counted as loaded. Claude round 5
  // (S3, S7): the name reads up to its `=`, and the overview counts it apart.
  it('names an env no launch may carry and never counts it as loaded', async () => {
    const named = 'Variable d’environnement invalide : "NODE_OPTIONS=…"';
    const invalid = { ...makeConfig('bad-config', 'manual-bad', 'Bad', { env_keys: ['NODE_OPTIONS=--require /tmp/x'] }), env_invalid: 'NODE_OPTIONS=…' };
    const fine = makeConfig('other-config', 'manual-other', 'Other');
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overviewOf([invalid, fine])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});

    const summary = screen.getByLabelText('Résumé de santé des plugins');
    expect(summary).toHaveTextContent('1 serveur MCP chargé');
    expect(screen.getByTestId('mcp-summary-to-fix')).toHaveTextContent('1 à corriger');
    expect(summary).toHaveTextContent('0 en erreur');
    expect(screen.queryByTestId('mcp-summary-to-approve')).toBeNull();
    const lane = screen.getByTestId('mcp-fix-lane');
    expect(within(lane).getByRole('heading', { name: 'À corriger' })).toBeInTheDocument();
    expect(within(lane).getByTestId('mcp-env-invalid-health')).toHaveTextContent(named);
    expect(lane).not.toHaveTextContent('Other');
    const loaded = container.querySelector('.mcp-access-lane[data-access="mcp"]') as HTMLElement;
    expect(loaded).toHaveTextContent('Other');
    expect(loaded).not.toHaveTextContent('Bad');

    const row = container.querySelector('[data-row-id="bad-config"]') as HTMLElement;
    const pill = within(row).getByTestId('mcp-env-invalid-badge-bad-config');
    expect(pill).toHaveTextContent('À corriger');
    expect(pill).toHaveAttribute('title', named);
    expect(within(row).queryByTestId('mcp-row-health')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Bad — Voir les détails' }));
    expect(screen.getByTestId('mcp-env-invalid')).toHaveTextContent(named);
    expect(screen.queryByTestId('mcp-launch-approval')).toBeNull();
    expect(screen.queryByTestId('mcp-header-approve')).toBeNull();
    // Correcting leads; every « Tester » says why it waits.
    expect(expectOnePrimary('Corriger la variable')).toHaveAttribute('data-testid', 'mcp-header-fix-env');
    for (const reason of ['mcp-test-blocked-header', 'mcp-test-blocked-access-mcp', 'mcp-test-blocked-probe']) {
      expect(screen.getByTestId(reason)).toHaveTextContent('Corrigez d’abord la variable');
    }
    expect(screen.getByTestId('mcp-header-probe')).toBeDisabled();
    expect(container.textContent).not.toContain('/tmp/x');
  });

  // Claude round 5 (S7): the main action opens the credentials on the variable,
  // which can be removed there.
  it('opens the credentials on an invalid variable and removes it on save', async () => {
    vi.mocked(mcpsApi.revealSecrets).mockResolvedValue([
      { key: 'NODE_OPTIONS=--require /tmp/x', masked_value: 'js' },
      { key: 'ACME_TOKEN', masked_value: 'kept' },
    ]);
    vi.mocked(mcpsApi.updateConfig).mockResolvedValue(undefined as never);
    const invalid = { ...makeConfig('bad-config', 'manual-bad', 'Bad', { env_keys: ['ACME_TOKEN', 'NODE_OPTIONS=--require /tmp/x'] }), env_invalid: 'NODE_OPTIONS=…' };
    const { container } = wrap(<McpPage projects={[]} mcpOverview={overviewOf([invalid])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole('button', { name: 'Bad — Voir les détails' }));
    await act(async () => { fireEvent.click(screen.getByTestId('mcp-header-fix-env')); });

    expect(mcpsApi.revealSecrets).toHaveBeenCalledWith('bad-config');
    expect(screen.getByRole('tab', { name: 'Identifiants' })).toHaveAttribute('aria-selected', 'true');
    const field = container.querySelector('[data-env-invalid="true"]') as HTMLElement;
    expect(field).toHaveTextContent('NODE_OPTIONS=…');
    expect(document.activeElement).toBe(field.querySelector('input'));
    fireEvent.click(within(field).getByTestId('mcp-env-invalid-remove'));
    expect(container.querySelector('[data-env-invalid="true"]')).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Enregistrer' })); });
    expect(mcpsApi.updateConfig).toHaveBeenCalledWith('bad-config', { env: { ACME_TOKEN: 'kept' } });
  });

  it('shows no masked-values warning when the launch shows every value', async () => {
    const plain = {
      ...review,
      args: ['-c', 'exit 0'],
      env: [
        { key: 'ACME_TOKEN', credential: true, value: null, masked: false },
        { key: 'PATH', credential: false, value: '/opt/acme/bin', masked: false },
      ],
    };
    const unapproved = { ...makeConfig('acme-config', 'manual-acme', 'Acme'), launch_review: plain };
    wrap(<McpPage projects={[]} mcpOverview={overviewOf([unapproved])} mcpRegistry={[]} refetchMcps={noop} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole('button', { name: 'Acme — Voir les détails' }));
    expect(within(screen.getByTestId('mcp-launch-approval')).queryByTestId('launch-review-hidden')).toBeNull();
  });
});
