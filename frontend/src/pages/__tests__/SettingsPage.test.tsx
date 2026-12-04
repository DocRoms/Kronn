import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { I18nProvider } from '../../lib/I18nContext';
import { TourProvider } from '../../components/tour/TourProvider';

// Configuration → Artifacts (KT-1115) listens on the WebSocket; no socket here.
vi.mock('../../hooks/useWebSocket', () => ({ useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })) }));

// Mock API
vi.mock('../../lib/api', () => ({
  setAuthToken: vi.fn(),
  config: {
    // 0.10.0 — SettingsPage renders <ContinualLearningSection> which reads this.
    getContinualLearningEnabled: vi.fn().mockResolvedValue(false),
    saveContinualLearningEnabled: vi.fn().mockResolvedValue(undefined),
    getTokens: vi.fn().mockResolvedValue({ keys: [], overrides: {} }),
    dbUsage: vi.fn().mockResolvedValue({ file_bytes: 1024, wal_bytes: 0, free_bytes: 0, tables: [] }),
    dbInfo: vi.fn().mockResolvedValue({
      size_bytes: 1024,
      project_count: 5,
      discussion_count: 12,
      message_count: 150,
      mcp_count: 3,
      workflow_count: 2,
      workflow_run_count: 8,
      custom_skill_count: 4,
      custom_profile_count: 2,
      custom_directive_count: 1,
    }),
    getScanDepth: vi.fn().mockResolvedValue(4),
    getScanPaths: vi.fn().mockResolvedValue(['/home/user/repos']),
    getScanIgnore: vi.fn().mockResolvedValue(['node_modules', '.git']),
    getServerConfig: vi.fn().mockResolvedValue({ host: '127.0.0.1', port: 3140, domain: null, max_concurrent_agents: 5, agent_stall_timeout_min: 5, agent_global_timeout_min: 30, local_agent_global_timeout_min: 240, auth_enabled: true, discussion_notes_enabled: true, execution_variable_retention_days: 30 }),
    setServerConfig: vi.fn().mockResolvedValue(undefined),
    getNetworkExposure: vi.fn().mockResolvedValue({ exposed: false, restart_required: false, port: 3140, reachable_ips: [], auth_token_set: false }),
    setNetworkExposure: vi.fn().mockResolvedValue({ exposed: false, restart_required: false, port: 3140, reachable_ips: [], auth_token_set: false }),
    getRecoveryStatus: vi.fn().mockResolvedValue({ configured: false }),
    setRecovery: vi.fn().mockResolvedValue({ recovery_code: 'KRECOV1.mock.mock' }),
    restoreRecovery: vi.fn().mockResolvedValue(undefined),
    regenerateAuthToken: vi.fn().mockResolvedValue('new-token-456'),
    saveApiKey: vi.fn(),
    deleteApiKey: vi.fn(),
    activateApiKey: vi.fn(),
    syncAgentTokens: vi.fn(),
    toggleTokenOverride: vi.fn(),
    getLanguage: vi.fn(),
    saveLanguage: vi.fn(),
    getUiLanguage: vi.fn().mockResolvedValue('fr'),
    saveUiLanguage: vi.fn().mockResolvedValue(undefined),
    getSttModel: vi.fn().mockResolvedValue(null),
    saveSttModel: vi.fn().mockResolvedValue(undefined),
    getTtsVoices: vi.fn().mockResolvedValue({}),
    saveTtsVoice: vi.fn().mockResolvedValue(undefined),
    getGlobalContext: vi.fn().mockResolvedValue(''),
    saveGlobalContext: vi.fn().mockResolvedValue(undefined),
    getGlobalContextMode: vi.fn().mockResolvedValue('always'),
    saveGlobalContextMode: vi.fn().mockResolvedValue(undefined),
    getAntiHallucinationMode: vi.fn().mockResolvedValue('warn'),
    saveAntiHallucinationMode: vi.fn().mockResolvedValue(undefined),
    setScanDepth: vi.fn(),
    setScanPaths: vi.fn(),
    setScanIgnore: vi.fn(),
    getAgentAccess: vi.fn(),
    setAgentAccess: vi.fn(),
    // KT-1693 — useFallbackData (the fallback rows of the agent modes) reads the
    // fallbacks on mount.
    getAgentFallback: vi.fn().mockResolvedValue({ chains: [], cooldowns: [] }),
    getModelTiers: vi.fn().mockResolvedValue({
      claude_code: { economy: null, reasoning: null },
      codex: { economy: null, reasoning: null },
      gemini_cli: { economy: null, reasoning: null },
      kiro: { economy: null, reasoning: null },
      vibe: { economy: null, reasoning: null },
      copilot_cli: { economy: null, reasoning: null },
      ollama: { economy: null, reasoning: null },
    }),
    setModelTiers: vi.fn().mockResolvedValue(undefined),
    exportData: vi.fn(),
    importData: vi.fn(),
    discoverKeys: vi.fn().mockResolvedValue({ discovered: [], imported_count: 0 }),
  },
  // KT-337 — AgentsSection loads the NVIDIA catalogue on mount (header status +
  // model datalist). This file mocks the api module by hand, so the namespace has
  // to be here too or the mount reaches the network and the page never settles.
  comfyui: {
    status: vi.fn().mockResolvedValue({ state: 'not_found', endpoint: 'http://127.0.0.1:8188', version: null, models: [], image_model: null, video_model: null, video_blocker: null, install_command: null, download_url: 'https://www.comfy.org/download', suggestions: [], install_dir: '/home/user/ComfyUI-Installs', configured_endpoint: null, configured_install_dir: null, image_settings: {}, video_settings: {}, family_defaults: [], samplers: [], schedulers: [] }),
    setSlots: vi.fn(),
    setSettings: vi.fn(),
    setModelFamily: vi.fn(),
    source: vi.fn().mockResolvedValue(null),
    pull: vi.fn(),
  },
  nvidia: {
    models: vi.fn().mockResolvedValue({ models: [], endpoint: 'https://integrate.api.nvidia.com', has_key: false }),
    probe: vi.fn().mockResolvedValue({ model: '', verdict: 'Usable', detail: '' }),
  },
  // KT-339 — the unified External API zone lists its connections on mount, so
  // this hand-written mock needs the namespace or the mount would throw.
  externalApi: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn().mockResolvedValue({}),
    update: vi.fn().mockResolvedValue({}),
    remove: vi.fn().mockResolvedValue(null),
  },
  // KT-1693 — useFallbackData lists the model catalogue for the fallback options.
  modelCatalogApi: {
    list: vi.fn().mockResolvedValue({ targets: [] }),
  },
  agents: {
    detect: vi.fn(),
    versionCheck: vi.fn().mockResolvedValue([]),
    quotaStates: vi.fn().mockResolvedValue([]),
    rearmQuota: vi.fn().mockResolvedValue(true),
    install: vi.fn(),
    uninstall: vi.fn(),
    toggle: vi.fn(),
  },
  stats: {
    agentUsage: vi.fn().mockResolvedValue([
      { agent_type: 'ClaudeCode', total_tokens: 5000, message_count: 10, by_project: [] },
    ]),
  },
  // Release metadata is fetched even when the RTK binary is absent.
  rtk: {
    version: vi.fn().mockResolvedValue({
      available: false, installed: null, latest_known: null, checked_at: null,
      check_error: null, update_available: false, update_command: '',
      ccusage: { installed: null, latest: null, checked_at: null, check_error: null, update_available: false },
    } satisfies RtkVersionInfo),
  },
  skills: {
    list: vi.fn().mockResolvedValue([
      { id: 'rust', name: 'Rust', description: 'Systems programming', icon: 'Zap', category: 'Language', content: 'Be concise.', is_builtin: true },
      { id: 'custom-security', name: 'Security', description: 'Security auditing', icon: 'Shield', category: 'Domain', content: 'Focus on security.', is_builtin: false },
    ]),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  projects: {
    setDefaultSkills: vi.fn().mockResolvedValue(true),
    setDefaultProfile: vi.fn().mockResolvedValue(true),
  },
  mcps: {
    hostDiscovery: vi.fn().mockResolvedValue([]),
    adoptHost: vi.fn().mockResolvedValue(undefined),
  },
  profiles: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
    updatePersonaName: vi.fn(),
  },
  directives: {
    list: vi.fn().mockResolvedValue([
      { id: 'dir-terse', name: 'Terse', description: 'Short answers', icon: 'MessageSquare', category: 'Output', content: 'Be brief.', is_builtin: true, conflicts: ['dir-verbose'] },
    ]),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  autoTriggersApi: {
    listDisabled: vi.fn().mockResolvedValue([]),
    toggle: vi.fn().mockResolvedValue(false),
  },
  // AgentsSection probes /api/health to gate the Install button under Docker.
  health: {
    get: vi.fn().mockResolvedValue({ ok: true, version: 'test', host_os: 'test', in_docker: false }),
  },
  contacts: {
    networkInfo: vi.fn().mockResolvedValue({ tailscale_ip: null, advertised_host: null, detected_ips: [] }),
    list: vi.fn().mockResolvedValue([]),
    add: vi.fn(),
    delete: vi.fn(),
    inviteCode: vi.fn().mockResolvedValue('kronn:test@localhost:3456'),
    ping: vi.fn().mockResolvedValue(false),
  },
  usage: {
    get: vi.fn().mockResolvedValue({
      period_kind: 'daily',
      rows: [],
      totals: {
        input_tokens: 0, output_tokens: 0, cache_creation_tokens: 0,
        cache_read_tokens: 0, total_tokens: 0, total_cost: 0,
      },
      agents_detected: [],
    }),
  },
  telemetry: {
    coverage: vi.fn().mockResolvedValue([]),
  },
  measuredRatio: vi.fn(() => null),
  debugApi: {
    getLogs: vi.fn().mockResolvedValue({
      lines: [],
      buffered: 0,
      capacity: 1_000,
    }),
    clearLogs: vi.fn().mockResolvedValue(undefined),
  },
  userContext: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    upsert: vi.fn(),
    delete: vi.fn(),
  },
  trust: {
    overview: vi.fn().mockResolvedValue({
      instance: { scope: 'instance' },
      effects: [],
      never_covered: [],
      sandbox: { available: true, protect_vault: true, protected: true },
      proof: {
        enrolled: false, pending: false, recovery_codes_left: 0, locked_for_secs: 0,
        admin_secret_path: '/Users/romu/Library/Application Support/com.kronn.kronn/human-admin-secret',
        data_dir: '/Users/romu/Library/Application Support/com.kronn.kronn',
        in_docker: false,
      },
    }),
    audit: vi.fn().mockResolvedValue([]),
    instance: vi.fn().mockResolvedValue({
      setting: { scope: 'instance' },
      effective: { level: 'standard', source: 'instance', explicit: false },
      agents: [], instance_level_explicit: false, migration_rows: [],
    }),
  },
}));

import { SettingsPage } from '../SettingsPage';
import { agents as agentsApi, config as configApi } from '../../lib/api';
import { dictionaries } from '../../lib/i18n/testing';
import type { AgentsConfig, AgentDetection, RtkVersionInfo } from '../../types/generated';
import type { ToastFn } from '../../hooks/useToast';
import { ApiRequestError } from '../../lib/apiRequestError';

const noop = () => {};
const toastFn: ToastFn = vi.fn();

const sampleAgent: AgentDetection = {
  name: 'Claude Code',
  agent_type: 'ClaudeCode',
  installed: true,
  enabled: true,
  path: '/usr/bin/claude',
  version: '1.0.0',
  latest_version: null,
  origin: 'host',
  install_command: null,
  host_managed: false,
  host_label: null,
  runtime_available: false, rtk_available: false, rtk_hook_configured: false,
};

// The server config is the one a spec may replace for itself; the next spec
// reads the shared default again.
const defaultServerConfig = (configApi.getServerConfig as ReturnType<typeof vi.fn>).getMockImplementation();

afterEach(() => {
  cleanup();
  localStorage.clear();
  // Reset first: `mockImplementation` alone leaves unconsumed `...Once` outcomes
  // queued for the next spec.
  const getServerConfig = configApi.getServerConfig as ReturnType<typeof vi.fn>;
  getServerConfig.mockReset();
  getServerConfig.mockImplementation(defaultServerConfig!);
});

it('confirms and re-arms only the provider reported as quota-blocked', async () => {
  vi.mocked(agentsApi.quotaStates).mockResolvedValueOnce([
    { provider: 'ClaudeCode', blocked: true, reset_at: null },
    { provider: 'Codex', blocked: false, reset_at: null },
  ]);
  const originalConfirm = window.confirm;
  window.confirm = vi.fn().mockReturnValue(true);
  try {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);

    const button = await screen.findByRole('button', { name: /réarmer le fournisseur/i });
    fireEvent.click(button);
    fireEvent.click(button);
    await waitFor(() => expect(agentsApi.rearmQuota).toHaveBeenCalledWith('ClaudeCode', expect.any(String)));
    expect(agentsApi.rearmQuota).toHaveBeenCalledTimes(1);
    expect(agentsApi.rearmQuota).not.toHaveBeenCalledWith('Codex', expect.any(String));
  } finally {
    window.confirm = originalConfirm;
  }
});

const wrap = async (ui: React.ReactElement) => {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(
      <I18nProvider>
        <TourProvider setPage={noop}>{ui}</TourProvider>
      </I18nProvider>,
    );
  });
  // Wait for async data to settle (useApi hooks resolve in microtasks)
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
  return result!;
};

const defaultProps = {
  agents: [] as AgentDetection[],
  agentAccess: null as AgentsConfig | null,
  configLanguage: null as string | null,
  projects: [],
  refetchAgents: noop,
  refetchAgentAccess: noop,
  refetchLanguage: noop,
  refetchProjects: noop,
  refetchDiscussions: noop,
  onReset: noop,
  toast: toastFn,
};

describe('SettingsPage', () => {
  it('exposes a stable deep-link target for agent collaboration settings', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);

    expect(document.getElementById('settings-agent-handoffs')).toBeTruthy();
  });

  it('persists the discussion-note composer toggle', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="system" />);
    const toggle = screen.getByRole('switch', { name: 'Notes de discussion hors contexte' });
    expect(toggle).toHaveAttribute('aria-checked', 'true');

    fireEvent.click(toggle);

    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({
      discussion_notes_enabled: false,
    }));
    expect(toggle).toHaveAttribute('aria-checked', 'false');
  });

  it('renders all main sections, each on its sub-page (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);
    fireEvent.click(screen.getByTestId('settings-subpage-agents'));
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const body = document.body.textContent!;

    // KT-1872 — the page title comes from the locale (« Réglages »), not a literal.
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Réglages');
    // Agents section
    expect(body).toContain('Agents');
    // Skills section
    expect(body).toContain('Skills');
    // Directives section
    expect(body).toContain('Directives');
    // Profiles section
    expect(body).toContain('Profils agent');
    expect(body).toContain('chaque step Agent');
    expect(body).toContain('chaque carte agent');
    // Database section: on the System sub-page, not drawn before its first visit.
    expect(document.getElementById('settings-database')).toBeNull();
    fireEvent.click(screen.getByTestId('settings-subpage-system'));
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    expect(document.getElementById('settings-database')?.textContent).toContain('Base de données');
  });

  it('keeps the page header and marks the current sub-page in the list (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);

    const nav = screen.getByRole('navigation', { name: 'Pages des réglages' });
    expect(nav).toBeTruthy();
    expect(document.querySelector('.set-layout')).toBeTruthy();
    expect(document.body.textContent).toContain('Centre de contrôle');
    expect(document.body.textContent).toContain('1/1 agents actifs');
    expect(document.body.textContent).toContain('1 racine scannée');

    const you = screen.getByTestId('settings-subpage-you');
    const system = screen.getByTestId('settings-subpage-system');
    expect(nav.querySelectorAll('[aria-current="page"]')).toHaveLength(1);
    expect(you).toHaveAttribute('aria-current', 'page');

    fireEvent.click(system);
    expect(system).toHaveAttribute('aria-current', 'page');
    expect(you).not.toHaveAttribute('aria-current');
  });

  it('places Artifacts last on the Work sub-page (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} subPage="work" />);

    const sectionIds = [...(document.querySelector('[data-subpage="work"]')?.children ?? [])].map(child => child.id).filter(Boolean);
    expect(sectionIds).toEqual([
      'settings-scan', 'settings-workers', 'settings-worktrees', 'settings-sourcing', 'settings-continual-learning', 'settings-artifacts',
    ]);
    expect(screen.getByTestId('settings-external-content')).toHaveTextContent('Contenus externes');
    expect(screen.getByTestId('settings-external-content')).toHaveTextContent('Sites autorisés');
  });

  it('opens Agents and models on the agents, then their models, usage and capabilities (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} subPage="agents" />);

    const sectionIds = [...(document.querySelector('[data-subpage="agents"]')?.children ?? [])]
      .map(child => child.id)
      .filter(Boolean);
    expect(sectionIds).toEqual([
      'settings-agent-config',
      'settings-local-models',
      'settings-media',
      'settings-compression',
      'settings-catalogue',
      'settings-usage',
      'settings-capabilities',
    ]);
  });

  it('combines appearance and both language settings in one preference card', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);

    const preferences = document.querySelector('#settings-appearance');
    expect(preferences).toBeTruthy();
    expect(preferences?.textContent).toContain('Interface & langues');
    expect(preferences?.textContent).toContain('Apparence');
    expect(preferences?.textContent).toContain("Langue de l'interface");
    expect(preferences?.textContent).toContain('Langue de sortie');
    expect(preferences?.querySelector('#settings-languages')).toBeTruthy();
    expect(document.querySelector('.set-content > #settings-languages')).toBeNull();
  });

  it('links the appearance settings to the Design system sub-page, and no longer renders the gallery (KT-1987)', async () => {
    const onOpenDesignSystem = vi.fn();
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} onOpenDesignSystem={onOpenDesignSystem} />);

    const link = document.querySelector('[data-kind="appearance"] [data-testid="design-system-link"]') as HTMLElement;
    expect(link.getAttribute('href')).toBe('/config/design-system');
    expect(link.textContent).toContain('Design system');
    fireEvent.click(link);
    expect(onOpenDesignSystem).toHaveBeenCalledTimes(1);

    expect(document.getElementById('design-system')).toBeNull();
    expect(screen.queryByTestId('design-system-page')).toBeNull();
    expect(document.querySelector('tr[data-token]')).toBeNull();
    expect(document.querySelector('.ds-index, .ds-component')).toBeNull();
    // KT-1923 — the list links it too, apart, for contributors.
    expect(document.querySelector('.set-subnav-apart a[href="/config/design-system"]')).toBeTruthy();
  });

  it('does not import the gallery: it is a chunk of its own (KT-1987)', () => {
    const source = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'SettingsPage.tsx'), 'utf8');
    expect(source).not.toMatch(/DesignSystem(Section|Page|Tokens|Components)\b/);
    expect(source).not.toMatch(/designSystemGallery/);
  });

  it('explains the output-language scope for launched agents and external CLIs', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);

    fireEvent.click(screen.getByRole('button', { name: 'Comment cette langue est-elle appliquée ?' }));
    expect(screen.getByText(/chaque exécution d’un agent lancé par l’application/)).toBeInTheDocument();
    expect(screen.getByText(/agent CLI externe déjà rattaché/)).toBeInTheDocument();
  });

  it('opens each sub-page on its name and sentence instead of the old group intros (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);

    expect(document.querySelector('.set-content-group-intro')).toBeNull();
    const head = document.querySelector('[data-subpage="you"] .set-subpage-head')!;
    expect(head.querySelector('h2')?.textContent).toBe('Vous');
    expect(head.textContent).toContain('Ce qui vous décrit et la façon dont Kronn se présente à vous.');
  });

  it('separates agent skills from MCP connections in the capabilities card', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);

    const capabilities = document.querySelector('#settings-capabilities');
    expect(capabilities).toBeTruthy();
    expect(capabilities?.textContent).toContain('Capacités des agents');

    const groups = [...(capabilities?.children ?? [])]
      .filter(child => child.classList.contains('set-capabilities-group'));
    expect(groups).toHaveLength(2);
    expect(groups[0]).toHaveAttribute('data-kind', 'agent');
    expect(groups[0].textContent).toContain('Compétences et comportements');
    expect([...groups[0].querySelectorAll('.set-accordion-section')].map(section => section.id)).toEqual([
      'settings-skills',
      'settings-profiles',
      'settings-directives',
    ]);
    expect(groups[1]).toHaveAttribute('data-kind', 'mcp');
    expect(groups[1].textContent).toContain('Connexions MCP');
    expect(groups[1].querySelector('#settings-host-mcps')).toBeTruthy();
  });

  it('explains capability types, origins and current global scope', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);
    fireEvent.click(screen.getByRole('button', { name: 'Comprendre les capacités' }));

    expect(screen.getByText(/Skill : procédure/)).toBeInTheDocument();
    expect(screen.getByText(/Profil agent : rôle/)).toBeInTheDocument();
    expect(screen.getByText(/Directive : règle/)).toBeInTheDocument();
    expect(screen.getByText(/actuellement globales/)).toBeInTheDocument();
  });

  it('filters the unified capability area by origin and type', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);
    document.querySelectorAll('.set-accordion-header').forEach(button => fireEvent.click(button));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

    const originGroup = screen.getByRole('group', { name: 'Provenance' });
    const personalButton = [...originGroup.querySelectorAll('button')]
      .find(button => button.textContent === 'Personnel');
    fireEvent.click(personalButton!);

    expect(document.body.textContent).not.toContain('Systems programming');
    expect(document.body.textContent).toContain('Security auditing');
    expect(document.body.textContent).not.toContain('Short answers');

    const typeGroup = screen.getByRole('group', { name: 'Type' });
    const directivesButton = [...typeGroup.querySelectorAll('button')]
      .find(button => button.textContent === 'Directives');
    fireEvent.click(directivesButton!);
    expect(document.querySelector('#settings-skills')).toBeNull();
    expect(document.querySelector('#settings-profiles')).toBeNull();
    expect(document.querySelector('#settings-directives')).toBeTruthy();

    const allOriginsButton = [...originGroup.querySelectorAll('button')]
      .find(button => button.textContent === 'Tous');
    fireEvent.click(allOriginsButton!);
    expect(document.body.textContent).toContain('Short answers');
  });

  it('shows the current version and local Ko-fi support card under the settings menu', async () => {
    await wrap(<SettingsPage {...defaultProps} />);

    const nav = screen.getByRole('navigation', { name: 'Pages des réglages' });
    const versionCard = nav.querySelector('[data-testid="settings-nav-version"]');
    expect(versionCard).toBeTruthy();
    expect(versionCard!.textContent).toContain('Kronn v');

    const links = [...versionCard!.querySelectorAll<HTMLAnchorElement>('a')];
    expect(links).toHaveLength(3);
    expect(links[0].href).toBe('https://github.com/DocRoms/Kronn/releases');
    expect(links[1].href).toBe('https://github.com/DocRoms/Kronn');
    expect(links[1].textContent).toBe('Source code (AGPL-3.0)');
    expect(links[2].href).toBe('https://ko-fi.com/docroms');
    expect(links[2].textContent).toBe('Soutenir Kronn');
    expect(links[2].querySelector('img')).toHaveAttribute('src', '/kofi.svg');
  });

  it('translates the Ko-fi support label in every UI locale', () => {
    expect(dictionaries.fr['config.supportKronn']).toBe('Soutenir Kronn');
    expect(dictionaries.en['config.supportKronn']).toBe('Support Kronn');
    expect(dictionaries.es['config.supportKronn']).toBe('Apoyar a Kronn');
    expect(dictionaries.zh['config.supportKronn']).toBe('支持 Kronn');
  });

  /// The bolt beside the version was a lucide icon, not a logo. The card now
  /// reads left to right: the mark, then the two lines it labels.
  it('puts the Kronn mark to the left of the version and the licence', async () => {
    await wrap(<SettingsPage {...defaultProps} />);

    const nav = screen.getByRole('navigation', { name: 'Pages des réglages' });
    const card = nav.querySelector('[data-testid="settings-nav-version"] .set-version-card');
    expect(card).toBeTruthy();
    // The mark comes first, the stacked lines second — order is the layout.
    expect(card!.children[0].tagName.toLowerCase()).toBe('svg');
    const lines = card!.children[1];
    expect(lines).toHaveClass('set-version-card-lines');
    expect(lines.querySelectorAll('a')).toHaveLength(2);
    // Two lines, so the em dash that joined them on one line is gone.
    expect(card!.textContent).not.toContain('—');
  });

  it('shows a fully-clickable guided-tour progress CTA below the version card', async () => {
    await wrap(<SettingsPage {...defaultProps} />);

    const nav = screen.getByRole('navigation', { name: 'Pages des réglages' });
    const versionCard = nav.querySelector('[data-testid="settings-nav-version"]');
    const desktopCta = versionCard?.nextElementSibling
      ?.querySelector<HTMLButtonElement>('[data-testid="settings-tour-progress"]');
    expect(desktopCta).toBeTruthy();
    expect(desktopCta?.querySelector('[role="progressbar"]')).toHaveAttribute('aria-valuenow', '0');

    fireEvent.click(desktopCta!);
    expect(screen.queryAllByTestId('settings-tour-progress')).toHaveLength(0);
  });

  it('renders skill cards after opening accordion', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);
    // Skills are behind an accordion — find and click the header
    const allButtons = document.querySelectorAll('.set-accordion-header');
    // Open ALL accordions to make content visible
    allButtons.forEach(btn => fireEvent.click(btn));
    // Wait for re-render
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const body = document.body.textContent!;

    expect(body).toContain('Rust');
    expect(body).toContain('Systems programming');
    expect(body).toContain('Security');
    expect(body).toContain('Security auditing');

    const rustCard = [...document.querySelectorAll('.set-item-card')]
      .find(card => card.textContent?.includes('Systems programming'));
    const securityCard = [...document.querySelectorAll('.set-item-card')]
      .find(card => card.textContent?.includes('Security auditing'));
    expect(rustCard).toHaveAttribute('data-origin', 'kronn');
    expect(rustCard?.textContent).toContain('Kronn');
    expect(securityCard).toHaveAttribute('data-origin', 'personal');
    expect(securityCard?.textContent).toContain('Personnel');
  });

  it('custom skill card exposes Edit + Delete; builtin only Delete', async () => {
    // Regression: before 2026-04-17, custom skills could only be deleted,
    // not edited — users had to delete+recreate for a typo fix.
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);
    const allButtons = document.querySelectorAll('.set-accordion-header');
    allButtons.forEach(btn => fireEvent.click(btn));
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    // Builtin skill (Rust) → no action buttons at all in its card header.
    const rustCard = [...document.querySelectorAll('.set-item-card')].find(
      card => card.textContent?.includes('Rust'),
    );
    expect(rustCard).toBeTruthy();
    expect(rustCard!.querySelector('button[title="Modifier ce skill"]')).toBeNull();

    // Custom skill (Security) → Edit button visible with the i18n title.
    const secCard = [...document.querySelectorAll('.set-item-card')].find(
      card => card.textContent?.includes('Security auditing'),
    );
    expect(secCard).toBeTruthy();
    const editBtn = secCard!.querySelector('button[title="Modifier ce skill"]');
    expect(editBtn).toBeTruthy();
  });

  it('renders directive cards after opening accordion', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);
    // Directives are behind an accordion — open all
    const allButtons = document.querySelectorAll('.set-accordion-header');
    allButtons.forEach(btn => fireEvent.click(btn));
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const body = document.body.textContent!;

    expect(body).toContain('Terse');
    expect(body).toContain('Short answers');
    const directiveCard = [...document.querySelectorAll('.set-item-card')]
      .find(card => card.textContent?.includes('Short answers'));
    expect(directiveCard).toHaveAttribute('data-origin', 'kronn');
  });

  it('DB info shows all counters when > 0', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="system" />);
    const body = document.body.textContent!;

    // Check counter values are rendered
    expect(body).toContain('5');   // project_count
    expect(body).toContain('12');  // discussion_count
    expect(body).toContain('150'); // message_count
    expect(body).toContain('3');   // mcp_count

    // Check labels (French default)
    expect(body).toContain('Projets');
    expect(body).toContain('Discussions');
    expect(body).toContain('Messages');
    expect(body).toContain('Plugins');
    expect(body).toContain('Workflows');
    expect(body).toContain('Skills custom');
    expect(body).toContain('Profils custom');
    expect(body).toContain('Directives custom');
  });

  it('export button exists', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="system" />);
    expect(screen.getByText('Exporter')).toBeTruthy();
  });

  it('renders scan configuration sections in the same card', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="work" />);
    const body = document.body.textContent!;
    expect(body).toContain('Profondeur de scan');
    expect(body).toContain('Dossiers à scanner');
    expect(body).toContain('Patterns à ignorer');
  });

  it('renders the Usage section in settings, folded until opened (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} subPage="agents" />);
    expect(document.querySelector('[data-testid="usage-section"]')).toBeNull();
    fireEvent.click(screen.getByTestId('fold-settings-usage'));
    // ccusage-based card with stable test id + powered-by attribution
    expect(document.querySelector('[data-testid="usage-section"]')).toBeTruthy();
    expect(document.body.textContent!).toContain('ccusage');
  });

  it('renders the auto-detect button for API keys', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);
    expect(screen.getByText('Auto-détecter')).toBeDefined();
  });

  it('renders Vibe agent with API key management section', async () => {
    const vibeAgent: AgentDetection = {
      ...sampleAgent,
      name: 'Vibe',
      agent_type: 'Vibe',
    };
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[vibeAgent]} />);
    // KT-586 — API keys live behind the agent's "Configurer" fold now.
    await act(async () => {
      fireEvent.click(screen.getByTestId('agent-configure-Vibe'));
    });
    const body = document.body.textContent!;
    expect(body).toContain('Vibe');
    expect(body).toContain('auth locale');
    expect(body).toContain('Ajouter une clé');
  });

  it('does NOT render per-project default skills section', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);
    const body = document.body.textContent!;
    expect(body).not.toContain('Skills par défaut par projet');
    expect(body).not.toContain('Default skills per project');
  });

  it('does NOT render per-project default profiles section', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} />);
    const body = document.body.textContent!;
    expect(body).not.toContain('Profil par défaut par projet');
    expect(body).not.toContain('Default profile per project');
  });

  it('lists Usage, compression, local models, media and the catalogue as sections of their own, after Agents (KT-1923)', async () => {
    await wrap(<SettingsPage {...defaultProps} agents={[sampleAgent]} subPage="agents" />);
    document.querySelectorAll<HTMLButtonElement>('[data-testid^="fold-"]').forEach(button => fireEvent.click(button));
    expect(document.querySelector('#settings-agent-config [data-testid="usage-section"]')).toBeNull();
    expect(document.querySelector('#settings-usage [data-testid="usage-section"]')).toBeTruthy();
    expect(document.querySelector('#settings-catalogue [data-testid="model-catalog-section"]')).toBeTruthy();
    expect(document.querySelector('#settings-compression .set-compression')).toBeTruthy();
    expect(document.querySelector('#settings-media [data-testid="comfyui-card"]')).toBeTruthy();
    expect(document.querySelector('.set-agent-economy-grid')).toBeNull();
    expect(document.querySelector('#settings-agent-config .set-agent-list-head')).toBeTruthy();
    expect(document.querySelector('.set-agents-section')?.lastElementChild).toHaveClass('set-best-practices');
  });

  it('shows add key form when clicking Ajouter une cle', async () => {
    // ClaudeCode has a token field (anthropic), so the "Ajouter une cle" button should appear
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[sampleAgent]} />);
    // KT-586 — API keys live behind the agent's "Configurer" fold now.
    await act(async () => {
      fireEvent.click(screen.getByTestId('agent-configure-ClaudeCode'));
    });

    // The "Ajouter une cle" button should be visible for ClaudeCode
    const addKeyBtn = screen.getByText('Ajouter une clé');
    expect(addKeyBtn).toBeTruthy();

    // Click it to show the add key form
    await act(async () => { fireEvent.click(addKeyBtn); });

    // After clicking, the input fields for name and key should appear
    const nameInput = document.querySelector('input[placeholder="Nom de la clé"]') as HTMLInputElement;
    expect(nameInput).toBeTruthy();

    const keyInput = document.querySelector('input[type="password"]') as HTMLInputElement;
    expect(keyInput).toBeTruthy();
  });

  it('renders Usage section with always-visible period toggle', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);
    fireEvent.click(screen.getByTestId('fold-settings-usage'));
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    // Daily / Weekly / Monthly period filter is in the head (always visible)
    expect(document.querySelector('[data-testid="usage-period-daily"]')).toBeTruthy();
    expect(document.querySelector('[data-testid="usage-period-weekly"]')).toBeTruthy();
    expect(document.querySelector('[data-testid="usage-period-monthly"]')).toBeTruthy();
    // No compatible logs: show the explicit empty state instead of an empty
    // details drawer.
    expect(document.querySelector('[data-testid="usage-empty"]')).toBeTruthy();
    expect(document.querySelector('[data-testid="usage-details-toggle"]')).toBeNull();
  });

  it('renders bio textarea in Identity section', async () => {
    await wrap(<SettingsPage {...defaultProps} />);
    const body = document.body.textContent!;
    expect(body).toContain('Bio');
  });

  it('renders CopilotCli agent when detected', async () => {
    const copilotAgent = {
      ...sampleAgent,
      name: 'GitHub Copilot',
      agent_type: 'CopilotCli' as const,
    };
    await wrap(<SettingsPage {...defaultProps} subPage="agents" agents={[copilotAgent]} />);
    const body = document.body.textContent!;
    expect(body).toContain('GitHub Copilot');
  });

  it('max-agents slider reverts to the previous value and toasts when the save fails', async () => {
    // Silent-error fix (2026-07): the slider was optimistic with no refetch,
    // so a failed setServerConfig left the UI at a value the backend never
    // persisted. Pin: explicit revert + visible error toast.
    const { config } = await import('../../lib/api');
    (config.setServerConfig as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error('boom'));
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);

    const slider = screen.getByLabelText('Agents locaux simultanés max') as HTMLInputElement;
    // Seeded from the getServerConfig mock (max_concurrent_agents: 5).
    expect(slider.value).toBe('5');

    await act(async () => { fireEvent.change(slider, { target: { value: '9' } }); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    expect(slider.value).toBe('5'); // reverted, not stuck at 9
    expect(toastFn).toHaveBeenCalledWith(expect.stringContaining('boom'), 'error');
  });

  it('loads and persists the absolute agent execution timeout independently', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);

    const globalSlider = screen.getByLabelText("Durée maximale d'une exécution agent") as HTMLInputElement;
    const localGlobalSlider = screen.getByLabelText('Durée maximale des agents locaux (Ollama)') as HTMLInputElement;
    const stallSlider = screen.getByLabelText("Timeout d'inactivité agent") as HTMLInputElement;
    const concurrencySlider = screen.getByLabelText('Agents locaux simultanés max') as HTMLInputElement;
    const agentsCard = document.getElementById('settings-agent-config');
    expect(agentsCard).toContainElement(concurrencySlider);
    expect(agentsCard).toContainElement(globalSlider);
    expect(agentsCard).toContainElement(localGlobalSlider);
    expect(agentsCard).toContainElement(stallSlider);
    // The server settings are on the Security sub-page (KT-1923).
    expect(document.getElementById('settings-server')).toBeNull();
    expect(globalSlider.value).toBe('30');
    expect(localGlobalSlider.value).toBe('240');
    expect(stallSlider.value).toBe('5');

    await act(async () => { fireEvent.change(globalSlider, { target: { value: '120' } }); });

    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({
      agent_global_timeout_min: 120,
    }));
    expect(globalSlider.value).toBe('120');
    expect(localGlobalSlider.value).toBe('240');
    expect(stallSlider.value).toBe('5');

    await act(async () => { fireEvent.change(localGlobalSlider, { target: { value: '180' } }); });
    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({
      local_agent_global_timeout_min: 180,
    }));
    expect(localGlobalSlider.value).toBe('180');
  });

  it('loads and persists the global execution-value retention policy', async () => {
    (configApi.setServerConfig as ReturnType<typeof vi.fn>).mockClear();
    await wrap(<SettingsPage {...defaultProps} subPage="system" />);

    const select = screen.getByLabelText('Conservation des valeurs d’exécution') as HTMLSelectElement;
    expect(select.value).toBe('30');
    expect(document.getElementById('settings-database')).toContainElement(select);
    const runPayload = screen.getByLabelText('Sorties des étapes des runs terminés');
    expect(within(runPayload).getByRole('option', { name: /suggéré|suggested/i })).toHaveValue('30');

    await act(async () => { fireEvent.change(select, { target: { value: '0' } }); });
    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({
      execution_variable_retention_days: 0,
    }));
    expect(select.value).toBe('0');
  });

  it('loads and persists how long finished runs keep their step outputs', async () => {
    // KT-984 — on by default (30 days); "keep forever" is the explicit 0.
    (configApi.setServerConfig as ReturnType<typeof vi.fn>).mockClear();
    const getServerConfig = configApi.getServerConfig as ReturnType<typeof vi.fn>;
    const defaultServerConfig = getServerConfig.getMockImplementation();
    getServerConfig.mockResolvedValue({
      host: '127.0.0.1', port: 3140, domain: null, max_concurrent_agents: 5,
      agent_stall_timeout_min: 5, agent_global_timeout_min: 30, local_agent_global_timeout_min: 240,
      auth_enabled: true, discussion_notes_enabled: true, execution_variable_retention_days: 30,
      run_payload_retention_days: 90,
    });
    await wrap(<SettingsPage {...defaultProps} subPage="system" />);

    const select = screen.getByLabelText('Sorties des étapes des runs terminés') as HTMLSelectElement;
    await waitFor(() => expect(select.value).toBe('90'));
    expect(document.getElementById('settings-database')).toContainElement(select);

    await act(async () => { fireEvent.change(select, { target: { value: '0' } }); });
    await waitFor(() => expect(configApi.setServerConfig).toHaveBeenCalledWith({
      run_payload_retention_days: 0,
    }));
    expect(select.value).toBe('0');
    // Turning retention off raises the banner; the other choices lower it.
    expect(await screen.findByTestId('run-retention-banner')).toBeInTheDocument();
    await act(async () => { fireEvent.change(select, { target: { value: '30' } }); });
    await waitFor(() => expect(screen.queryByTestId('run-retention-banner')).toBeNull());
    getServerConfig.mockImplementation(defaultServerConfig!);
  });

  describe('run retention loading (KT-984)', () => {
    const getServerConfig = configApi.getServerConfig as ReturnType<typeof vi.fn>;
    const setServerConfig = configApi.setServerConfig as ReturnType<typeof vi.fn>;
    const label = 'Sorties des étapes des runs terminés';
    const base = {
      host: '127.0.0.1', port: 3140, domain: null, max_concurrent_agents: 5,
      agent_stall_timeout_min: 5, agent_global_timeout_min: 30, local_agent_global_timeout_min: 240,
      auth_enabled: true, discussion_notes_enabled: true, execution_variable_retention_days: 30,
    };
    let original: ReturnType<typeof getServerConfig.getMockImplementation>;
    beforeEach(() => { original = getServerConfig.getMockImplementation(); setServerConfig.mockClear(); });
    afterEach(() => { getServerConfig.mockImplementation(original!); });

    it('shows no value, writes nothing, and keeps the select disabled until the server answers', async () => {
      let answer!: (cfg: unknown) => void;
      // ONE shared pending promise for every getServerConfig call: SettingsPage and
      // WorkersSection (KT-1718) each fetch the config, and a per-call promise would
      // overwrite `answer` so the retention request would never resolve.
      const pending = new Promise(resolve => { answer = resolve; });
      getServerConfig.mockImplementation(() => pending);
      await wrap(<SettingsPage {...defaultProps} subPage="system" />);
      const select = screen.getByLabelText(label) as HTMLSelectElement;
      expect(select).toBeDisabled();
      expect(select.value).toBe('');
      expect(screen.queryByTestId('run-retention-banner')).toBeNull();
      await act(async () => { answer({ ...base, run_payload_retention_days: 0 }); });
      await waitFor(() => expect(select).toBeEnabled());
      expect(select.value).toBe('0');
      expect(await screen.findByTestId('run-retention-banner')).toBeInTheDocument();
      await act(async () => { await Promise.resolve(); });
      expect(setServerConfig).not.toHaveBeenCalled();
    });

    it('reads a server without the field as off, never as 30 days', async () => {
      getServerConfig.mockResolvedValue({ ...base });
      await wrap(<SettingsPage {...defaultProps} subPage="system" />);
      const select = screen.getByLabelText(label) as HTMLSelectElement;
      await waitFor(() => expect(select).toBeEnabled());
      expect(select.value).toBe('0');
      expect(await screen.findByTestId('run-retention-banner')).toBeInTheDocument();
      await act(async () => { await Promise.resolve(); });
    });

    it('shows an error, not a guessed value, when the load fails', async () => {
      getServerConfig.mockRejectedValue(new Error('offline'));
      await wrap(<SettingsPage {...defaultProps} subPage="system" />);
      const select = screen.getByLabelText(label) as HTMLSelectElement;
      expect(await screen.findByText(/réglage de rétention n.a pas pu être chargé/)).toBeInTheDocument();
      expect(select).toBeDisabled();
      expect(select.value).not.toBe('30');
      expect(setServerConfig).not.toHaveBeenCalled();
    });

    it('writes 30 when the suggested value is chosen', async () => {
      getServerConfig.mockResolvedValue({ ...base, run_payload_retention_days: 0 });
      await wrap(<SettingsPage {...defaultProps} subPage="system" />);
      const select = screen.getByLabelText(label) as HTMLSelectElement;
      await waitFor(() => expect(select).toBeEnabled());
      await screen.findByTestId('run-retention-banner');
      await act(async () => { fireEvent.change(select, { target: { value: '30' } }); });
      await waitFor(() => expect(setServerConfig).toHaveBeenCalledWith({ run_payload_retention_days: 30 }));
      await waitFor(() => expect(screen.queryByTestId('run-retention-banner')).toBeNull());
    });
  });

  it('warns when inactivity can never outlast the absolute execution limit', async () => {
    (configApi.getServerConfig as ReturnType<typeof vi.fn>).mockResolvedValue({
      host: '127.0.0.1',
      port: 3140,
      domain: null,
      max_concurrent_agents: 5,
      agent_stall_timeout_min: 120,
      agent_global_timeout_min: 30,
      local_agent_global_timeout_min: 240,
      auth_enabled: true,
      discussion_notes_enabled: true,
    });
    await wrap(<SettingsPage {...defaultProps} subPage="agents" />);

    expect(document.body.textContent).toContain(
      "le plafond global interrompra l'agent avant le timeout d'inactivité",
    );
  });
});

describe('SettingsPage — security and system', () => {
  const notExposed = { exposed: false, restart_required: false, in_docker: false, kronn_bind: null, port: 3140, reachable_ips: [], auth_token_set: false, tls_terminated_by_proxy: false, tls_declared_by_env: false, public_origin: null, plain_http_blocked: false };
  // Identity reads the exposure too: every read in the spec gets the same answer.
  const exposeWithToken = () => vi.mocked(configApi.getNetworkExposure)
    .mockResolvedValue({ ...notExposed, exposed: true, auth_token_set: true });
  afterEach(() => { vi.mocked(configApi.getNetworkExposure).mockResolvedValue(notExposed); });

  it('orders the security cards recovery, authenticator, trust levels, then server, in the index and on the page', async () => {
    await wrap(<SettingsPage {...defaultProps} subPage="security" />);
    await screen.findByTestId('trust-proof-section');

    const sectionIds = [...(document.querySelector('[data-subpage="security"]')?.children ?? [])].map(child => child.id).filter(Boolean);
    const at = sectionIds.indexOf('settings-recovery');
    expect(sectionIds.slice(at, at + 4)).toEqual([
      'settings-recovery', 'settings-authenticator', 'settings-trust', 'settings-server',
    ]);
    // KT-1923 — the links to the sections, under the sub-page's name.
    const links = document.querySelector('[data-subpage="security"] .set-subpage-links')!;
    const hrefs = [...links.querySelectorAll<HTMLAnchorElement>('a')].map(link => link.getAttribute('href'));
    expect(hrefs.slice(0, 4)).toEqual([
      '/config/security#settings-recovery', '/config/security#settings-authenticator', '/config/security#settings-trust', '/config/security#settings-server',
    ]);
    expect(links.querySelector('a[href="/config/security#settings-authenticator"]')?.textContent).toContain('Authentificateur');
    // The admin secret path comes from the server, not from a guessed Linux path.
    expect(screen.getByTestId('trust-proof-admin-secret-path').textContent)
      .toBe('cat "/Users/romu/Library/Application Support/com.kronn.kronn/human-admin-secret"');
  });

  it('badges the network token from the server even when this browser holds no copy', async () => {
    exposeWithToken();
    await wrap(<SettingsPage {...defaultProps} subPage="security" />);
    const badge = await screen.findByTestId('settings-auth-badge');
    expect(badge).toHaveAttribute('data-on', 'true');
    expect(badge.textContent).toBe('actif');
    // No "create" offer that would replace the peers' token without a word.
    expect(screen.queryByTestId('settings-auth-create')).toBeNull();
    expect(screen.getByTestId('settings-auth-replace')).toBeTruthy();
  });

  it('asks before it replaces the token, and the server decides the badge, not the stored copy', async () => {
    localStorage.setItem('kronn_auth_token', 'stale-token');
    await wrap(<SettingsPage {...defaultProps} subPage="security" />);
    const badge = await screen.findByTestId('settings-auth-badge');
    expect(badge).toHaveAttribute('data-on', 'idle');
    expect(badge.textContent).toBe('non créé');
    expect(screen.getByTestId('settings-auth-create').textContent).toContain('Créer un token maintenant');
    expect(screen.getByTestId('settings-auth-token').textContent).toContain("Kronn n'écoute que cette machine");
    expect(screen.queryByTestId('settings-auth-replace')).toBeNull();
  });

  it('says nothing when the owner closes the authenticator dialog on the token', async () => {
    exposeWithToken();
    vi.mocked(toastFn).mockClear();
    vi.mocked(configApi.regenerateAuthToken).mockRejectedValueOnce(
      new ApiRequestError('needs a code', 'strong_confirmation_required'),
    );
    const originalConfirm = window.confirm;
    window.confirm = vi.fn().mockReturnValue(true);
    try {
      await wrap(<SettingsPage {...defaultProps} subPage="security" />);
      await act(async () => { fireEvent.click(await screen.findByTestId('settings-auth-replace')); });
      await waitFor(() => expect(configApi.regenerateAuthToken).toHaveBeenCalled());
      expect(toastFn).not.toHaveBeenCalledWith(expect.anything(), 'error');
    } finally {
      window.confirm = originalConfirm;
    }
  });

  it('replaces a token in force only after the confirmation', async () => {
    exposeWithToken();
    vi.mocked(configApi.regenerateAuthToken).mockClear();
    const originalConfirm = window.confirm;
    window.confirm = vi.fn().mockReturnValueOnce(false).mockReturnValueOnce(true);
    try {
      await wrap(<SettingsPage {...defaultProps} subPage="security" />);
      fireEvent.click(await screen.findByTestId('settings-auth-replace'));
      expect(window.confirm).toHaveBeenCalledWith(expect.stringContaining('Remplacer le token'));
      expect(configApi.regenerateAuthToken).not.toHaveBeenCalled();
      await act(async () => { fireEvent.click(screen.getByTestId('settings-auth-replace')); });
      await waitFor(() => expect(configApi.regenerateAuthToken).toHaveBeenCalledTimes(1));
    } finally {
      window.confirm = originalConfirm;
    }
  });
});
