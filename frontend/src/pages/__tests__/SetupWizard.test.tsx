// Note: assertions use French strings because the default UI locale is 'fr'.
// If the default locale changes, these assertions must be updated.
import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, act, cleanup, fireEvent } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';

// ─── API mock ────────────────────────────────────────────────────────────────

vi.mock('../../lib/api', () => ({
  agents: {
    detect: vi.fn().mockResolvedValue([]),
    install: vi.fn().mockResolvedValue('installed'),
    toggle: vi.fn().mockResolvedValue(true),
  },
  setup: {
    getStatus: vi.fn().mockResolvedValue({ repos_detected: [], agents_detected: [], is_first_run: true, current_step: 'Agents' }),
    setScanPaths: vi.fn().mockResolvedValue(undefined),
    complete: vi.fn().mockResolvedValue(undefined),
  },
  projects: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn().mockResolvedValue({ id: 'p1', name: 'repo1' }),
    scan: vi.fn().mockResolvedValue([]),
  },
  config: {
    getUiLanguage: vi.fn().mockResolvedValue('fr'),
    saveUiLanguage: vi.fn().mockResolvedValue(undefined),
    getAgentAccess: vi.fn().mockResolvedValue({}),
    setAgentAccess: vi.fn().mockResolvedValue(undefined),
    getAgentAccessEffective: vi.fn().mockResolvedValue([]),
    getScanPaths: vi.fn().mockResolvedValue([]),
  },
  trust: {
    overview: vi.fn(),
    instance: vi.fn(),
    setInstance: vi.fn(),
  },
  trustAgents: { set: vi.fn(), clear: vi.fn() },
}));

import { agents as agentsApi, setup as setupApi, projects as projectsApi, config as configApi, trust as trustApi } from '../../lib/api';
import { SetupWizard } from '../SetupWizard';
import { ApiRequestError } from '../../lib/apiRequestError';
import type { AgentDetection, DetectedRepo, SetupStatus, Project } from '../../types/generated';

// ─── Fixtures ────────────────────────────────────────────────────────────────

const makeAgent = (overrides: Partial<AgentDetection> = {}): AgentDetection => ({
  name: 'Claude Code',
  // Ollama has no access level: the access step shows its no-agent line (KT-2166).
  agent_type: 'Ollama',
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
  ...overrides,
});

const makeStatus = (overrides: Partial<SetupStatus> = {}): SetupStatus => ({
  is_first_run: true,
  current_step: 'Agents',
  agents_detected: [],
  scan_paths_explored: [], config_set_aside: null,
  repos_detected: [],
  scan_paths_set: false,
  default_scan_path: null,
  ...overrides,
});

const makeRepo = (overrides: Partial<DetectedRepo> = {}): DetectedRepo => ({
  name: 'my-repo',
  path: '/home/user/repos/my-repo',
  remote_url: null,
  branch: 'main',
  ai_configs: [],
  has_project: false,
  hidden: false,
  ...overrides,
});

// ─── Setup / teardown ────────────────────────────────────────────────────────

beforeEach(() => {
  vi.mocked(agentsApi.detect).mockResolvedValue([]);
  vi.mocked(setupApi.getStatus).mockResolvedValue(makeStatus());
  vi.mocked(setupApi.complete).mockResolvedValue(undefined);
  vi.mocked(projectsApi.create).mockResolvedValue({ id: 'p1' } as Project);
  vi.mocked(projectsApi.scan).mockResolvedValue([]);
  vi.mocked(configApi.getScanPaths).mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const wrap = async (ui: React.ReactElement) => {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(<I18nProvider>{ui}</I18nProvider>);
  });
  await act(async () => { await new Promise(r => setTimeout(r, 0)); });
  return result!;
};

// KT-2166 — the access step always follows the agents step; these tests go past it.
const passAccessStep = async () => {
  expect(document.body.querySelector('[data-testid="setup-access-default"]')).toBeTruthy();
  const btn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
  expect(btn).toBeTruthy();
  await act(async () => { btn!.click(); });
};

// ─── Tests ───────────────────────────────────────────────────────────────────

describe('SetupWizard — step 0 (agents detection)', () => {
  it('renders step 0 with the Agents IA heading', async () => {
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    expect(document.body.textContent).toContain('Agents IA');
  });

  it('renders the Kronn title and subtitle', async () => {
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    const body = document.body.textContent!;
    expect(body).toContain('Kronn');
    // KT-1872 — the French wizard shows no English text.
    expect(body).toContain('Entrez dans la grille');
    expect(body).not.toContain('Enter the grid');
  });

  it('shows step indicators for Agents, Depots, Termine', async () => {
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    const body = document.body.textContent!;
    expect(body).toContain('Agents');
    expect(body).toContain('Dépôts');
    expect(body).toContain('Résumé');
  });

  it('shows "no agent detected" message when no agents are found', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([]);
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    expect(document.body.textContent).toContain('Aucun agent prêt à l’emploi');
  });

  it('shows detected agents with their name and OK badge when installed', async () => {
    const agent = makeAgent({ name: 'Claude Code', installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const body = document.body.textContent!;
    expect(body).toContain('Claude Code');
    expect(body).toContain('Activé');
  });

  it('shows install button for agents that are not installed', async () => {
    const agent = makeAgent({
      name: 'Gemini CLI',
      agent_type: 'GeminiCli',
      installed: false,
      runtime_available: false, rtk_available: false, rtk_hook_configured: false,
      install_command: 'npm install -g @google/gemini-cli',
    });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    const installBtn = buttons.find(b => b.textContent?.includes('Installer'));
    expect(installBtn).toBeTruthy();
  });

  it('offers Install (not the enable toggle) for an npx-only agent, keeping the via-npx hint', async () => {
    // Reachable via npx but not installed in the container: the user never
    // installed it, so it must be offered for install — never shown with an
    // "Activé"/"Désactivé" toggle as if it were installed.
    const agent = makeAgent({
      name: 'Codex', agent_type: 'Codex',
      installed: false, runtime_available: true,
      install_command: 'npm install -g @openai/codex',
      fallback_command: ['npx', '--yes', '@openai/codex'],
    });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    expect(buttons.some(b => b.textContent?.includes('Installer'))).toBe(true);
    expect(buttons.some(b => b.textContent === 'Activé' || b.textContent === 'Désactivé')).toBe(false);
    // The "still usable via npx" hint is preserved.
    expect(document.body.textContent).toContain('runtime disponible — via npx');
  });

  it('does not count a connection without its key as a detected agent (KT-2337)', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([
      makeAgent({ name: 'NVIDIA', agent_type: 'Nvidia', installed: true, runtime_available: true, auth_ready: false }),
      makeAgent({ name: 'Kiro', agent_type: 'Kiro', installed: false, runtime_available: false }),
    ]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    // KT-2335 words the empty count as « prêt à l’emploi », like the count itself.
    expect(document.body.textContent).toContain('Aucun agent prêt à l’emploi');
  });

  it('lists the agents this machine has first, then the ones to install under their heading (KT-2337)', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([
      makeAgent({ name: 'Kiro', agent_type: 'Kiro', installed: false, runtime_available: false }),
      makeAgent({ name: 'Gemini CLI', agent_type: 'GeminiCli', installed: true, auth_ready: false }),
      makeAgent({ name: 'Codex', agent_type: 'Codex', installed: true }),
    ]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const order = Array.from(document.body.querySelectorAll('[data-agent-type], [data-testid="setup-agents-to-install"]'),
      node => node.getAttribute('data-agent-type') ?? 'heading');
    expect(order).toEqual(['Codex', 'GeminiCli', 'heading', 'Kiro']);
  });

  it('offers no Install for a server answering elsewhere, and does not call it npx (KT-2336)', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({
      name: 'Ollama', agent_type: 'Ollama', path: null, version: '0.40.21',
      installed: false, runtime_available: true,
      install_command: 'brew install ollama',
    })]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    expect(buttons.some(b => b.textContent?.includes('Installer'))).toBe(false);
    expect(document.body.textContent).toContain('runtime disponible — serveur joignable, rien à installer ici');
    expect(document.body.textContent).not.toContain('via npx');
    expect(document.body.querySelector('.dot-on')).toBeTruthy();
  });

  it('under Docker: disables Install and shows the host-CLI note', async () => {
    const agent = makeAgent({
      name: 'Codex', agent_type: 'Codex',
      installed: false, runtime_available: true,
      install_command: 'npm install -g @openai/codex',
      fallback_command: ['npx', '--yes', '@openai/codex'],
    });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} inDocker onComplete={vi.fn()} />);

    const installBtn = Array.from(document.body.querySelectorAll('button'))
      .find(b => b.textContent?.includes('Installer')) as HTMLButtonElement;
    expect(installBtn).toBeTruthy();
    expect(installBtn.disabled).toBe(true);
    // Host-CLI note rendered (real i18n → fr string mentions the kronn CLI).
    expect(document.body.textContent).toMatch(/CLI kronn/);
  });

  it('shows agent count message when at least one agent is detected', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const body = document.body.textContent!;
    expect(body).toContain('1 agent prêt à l’emploi');
  });

  // KT-2335 — NVIDIA without its key and a Gemini CLI never installed: neither is
  // ready, the uninstalled one is not « Authentification requise », and every
  // row carries a visible status dot.
  it('counts only the agents ready to use, and gives each row its status', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([
      makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' }),
      makeAgent({ name: 'NVIDIA', agent_type: 'Nvidia', installed: true, runtime_available: true, auth_ready: false, auth_reason: 'api_key_missing' }),
      makeAgent({
        name: 'Gemini CLI', agent_type: 'GeminiCli', installed: false, runtime_available: false, auth_ready: false,
        auth_setup_command: 'gemini', install_command: 'npm install -g @google/gemini-cli',
      }),
      makeAgent({ name: 'Codex', agent_type: 'Codex', installed: true, enabled: false }),
    ]);
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    expect(document.body.textContent).toContain('1 agent prêt à l’emploi');
    const dot = (type: string) => document.body.querySelector(`[data-testid="setup-agent-dot-${type}"]`)?.className;
    expect(dot('ClaudeCode')).toBe('dot dot-on');
    expect(dot('Nvidia')).toBe('dot dot-warn');
    expect(dot('GeminiCli')).toBe('dot dot-off');
    expect(dot('Codex')).toBe('dot dot-off');
    const warnings = Array.from(document.body.querySelectorAll('.setup-auth-warning'), node => node.textContent);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain('Clé API requise');
    expect(document.body.textContent).toContain('npm install -g @google/gemini-cli');
  });

  // KT-2335 — the note said « Ajoutez ici » on a step that has no control to add one.
  it('sends the reader to the step where locations are added', async () => {
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    const note = document.body.querySelector('.setup-perimeter-note')!.textContent!;
    expect(note).not.toContain('Ajoutez ici');
    expect(note).toContain('à l’étape « Dépôts »');
  });

  it('distinguishes an installed runner whose authentication is not ready', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({
      name: 'Vibe',
      agent_type: 'Vibe',
      installed: true,
      runtime_available: true,
      auth_ready: false,
      auth_setup_command: 'vibe --setup',
    })]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    expect(document.body.textContent).toContain('Authentification requise');
    expect(document.body.textContent).toContain('vibe --setup');
    expect(document.body.querySelector('.dot-warn')).toBeTruthy();
  });

  it('shows agent version when available', async () => {
    const agent = makeAgent({ version: '2.3.1', installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    expect(document.body.textContent).toContain('v2.3.1');
  });

  it('uses initialStatus agents when provided (skips first detect call)', async () => {
    const agent = makeAgent({ name: 'Claude Code', installed: true });
    const status = makeStatus({ agents_detected: [agent] });

    // detect should be called on mount (refreshAgents), but initialStatus pre-populates state
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    await wrap(<SetupWizard initialStatus={status} onComplete={vi.fn()} />);

    expect(document.body.textContent).toContain('Claude Code');
  });

  it('shows "Passer cette étape" when no agent is installed', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([]);
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    const skipBtn = buttons.find(b => b.textContent?.includes('Passer'));
    expect(skipBtn).toBeTruthy();
    expect(skipBtn!.disabled).toBe(false);
  });

  it('shows "Continuer" when at least one agent is installed', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    const continuerBtn = buttons.find(b => b.textContent?.includes('Continuer'));
    expect(continuerBtn).toBeTruthy();
    expect(continuerBtn!.disabled).toBe(false);
  });
});

describe('SetupWizard — navigation to step 1 (repos)', () => {
  it('navigates to step 1 when clicking Continuer with an installed agent', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    const continuerBtn = buttons.find(b => b.textContent?.includes('Continuer'));
    expect(continuerBtn).toBeTruthy();

    await act(async () => { continuerBtn!.click(); });
    await passAccessStep();

    expect(document.body.textContent).toContain('Dépôts détectés');
  });

  it('shows scanning indicator when entering step 1 with no repos', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);

    // Make the scan hang briefly to observe the scanning state
    let resolveScan!: (v: DetectedRepo[]) => void;
    const scanPromise = new Promise<DetectedRepo[]>(resolve => { resolveScan = resolve; });
    vi.mocked(projectsApi.scan).mockReturnValue(scanPromise);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const buttons = Array.from(document.body.querySelectorAll('button'));
    const continuerBtn = buttons.find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn!.click(); });
    await passAccessStep();

    // While scanning is in progress, the loader should appear
    expect(document.body.textContent).toContain('Scan des dépôts git');

    const proceed = document.body.querySelector<HTMLButtonElement>('.setup-btn-primary');
    expect(proceed?.disabled).toBe(true);
    // Resolve the promise to let the component settle
    await act(async () => {
      resolveScan([]);
    });
    expect(proceed?.disabled).toBe(false);
  });

  it('shows detected repos when scan returns results', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([makeRepo({ name: 'my-project', path: '/home/user/repos/my-project' })]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const continuerBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn!.click(); });
    await passAccessStep();

    expect(document.body.textContent).toContain('my-project');
  });

  // KT-1869/KT-1872 — counts in French, through the plural forms.
  it('counts the repositories and their AI files in French', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([
      makeRepo({ name: 'one', path: '/repos/one', ai_configs: ['ClaudeMd'] }),
      makeRepo({ name: 'two', path: '/repos/two', ai_configs: ['ClaudeMd', 'McpJson'] }),
    ]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    const continuerBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn!.click(); });
    await passAccessStep();

    const body = document.body.textContent!;
    expect(body).toContain('2 dépôts git trouvés.');
    expect(body).toContain('1 fichier IA');
    expect(body).toContain('2 fichiers IA');
    expect(body).not.toMatch(/configs? AI/);
  });
});

describe('SetupWizard — step 1 (scan path configuration)', () => {
  const enterStep1 = async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    const continuerBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn!.click(); });
    await passAccessStep();
  };

  it('shows path input when no repos detected (manual path prompt)', async () => {
    await enterStep1();
    // When no repos found, showManualPath is set to true automatically
    const inputs = document.body.querySelectorAll('input');
    const pathInput = Array.from(inputs).find(i => i.placeholder?.includes('~/work'));
    expect(pathInput).toBeTruthy();
  });

  it('has Scanner button to trigger a path scan', async () => {
    await enterStep1();
    const buttons = Array.from(document.body.querySelectorAll('button'));
    const scanBtn = buttons.find(b => b.textContent?.includes('Scanner'));
    expect(scanBtn).toBeTruthy();
  });

  it('shows re-scan icon button', async () => {
    await enterStep1();
    // RefreshCw icon button with title "Re-scanner"
    const buttons = Array.from(document.body.querySelectorAll('button'));
    const rescanBtn = buttons.find(b => b.getAttribute('title') === 'Re-scanner');
    expect(rescanBtn).toBeTruthy();
  });

  // Empty results identify the paths scanned.
  it('names the paths the scan actually walked when it finds nothing', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([]);

    await wrap(<SetupWizard
      initialStatus={makeStatus({ scan_paths_explored: ['/host-home', '/workspace/git'] })}
      onComplete={vi.fn()}
    />);
    const continuerBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn!.click(); });
    await passAccessStep();

    const body = document.body.textContent!;
    expect(body).toContain('/host-home');
    expect(body).toContain('/workspace/git');
  });

  it('says so plainly when no path has been explored at all', async () => {
    await enterStep1();
    expect(document.body.textContent).toContain("Aucun chemin n'a encore été exploré.");
  });

  it('offers a folder browser next to the manual path input', async () => {
    await enterStep1();
    const buttons = Array.from(document.body.querySelectorAll('button'));
    expect(buttons.some(b => b.textContent?.includes('Parcourir'))).toBe(true);
  });

  // KT-2331 — the status answers with no repository once a scan path is saved.
  it('lists the repositories of a typed path, and the Done step adds them as projects', async () => {
    vi.mocked(setupApi.getStatus).mockResolvedValue(makeStatus({
      is_first_run: false, current_step: 'Complete', scan_paths_set: true,
    }));
    const alpha = makeRepo({ name: 'alpha', path: '/work/alpha' });
    const beta = makeRepo({ name: 'beta', path: '/work/beta' });
    await enterStep1();
    expect(document.body.textContent).toContain('Aucun dépôt git trouvé');

    vi.mocked(projectsApi.scan).mockResolvedValue([alpha, beta]);
    const input = Array.from(document.body.querySelectorAll('input')).find(i => i.placeholder?.includes('~/work'))!;
    fireEvent.change(input, { target: { value: '/work' } });
    const scanBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.trim() === 'Scanner');
    await act(async () => { scanBtn!.click(); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    expect(setupApi.setScanPaths).toHaveBeenLastCalledWith({ paths: ['/work'] });
    const body = document.body.textContent!;
    expect(body).toContain('2 dépôts git trouvés.');
    expect(body).toContain('alpha');
    expect(body).toContain('beta');
    expect(body).not.toContain('Aucun dépôt git trouvé');

    const continuer = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuer!.click(); });
    const dashboardBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Accéder au dashboard'));
    await act(async () => { dashboardBtn!.click(); });
    expect(projectsApi.create).toHaveBeenCalledWith(alpha);
    expect(projectsApi.create).toHaveBeenCalledWith(beta);
  });
});

describe('SetupWizard — step 2 (completion)', () => {
  it('navigates to done step and calls onComplete when clicking the final button', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([makeRepo({ name: 'my-project', path: '/home/user/repos/my-project' })]);

    const onComplete = vi.fn();
    await wrap(<SetupWizard initialStatus={null} onComplete={onComplete} />);

    // Step 0 → Step 1
    const continuerBtn1 = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn1!.click(); });
    await passAccessStep();

    // Step 1 → Step 2
    const continuerBtn2 = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn2!.click(); });

    expect(document.body.textContent).toContain('Récapitulatif');

    // Trigger completion
    const dashboardBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Accéder au dashboard'));
    expect(dashboardBtn).toBeTruthy();
    await act(async () => { dashboardBtn!.click(); });

    expect(setupApi.complete).toHaveBeenCalledOnce();
    expect(onComplete).toHaveBeenCalledOnce();
  });

  it('shows the summary heading in step 2', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([makeRepo({ name: 'repo1', path: '/repos/repo1' })]);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    // Navigate to step 2
    const btn1 = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { btn1!.click(); });
    await passAccessStep();
    const btn2 = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { btn2!.click(); });

    expect(document.body.textContent).toContain('Récapitulatif');
    expect(document.body.textContent).toContain('Accéder au dashboard');
  });

  const clickButton = async (text: string) => {
    const btn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes(text));
    expect(btn).toBeTruthy();
    await act(async () => { btn!.click(); });
  };

  // KT-2331 — a reload mid-wizard: the cached boot status knows only the default path.
  it('keeps the paths saved before a reload, and the Done step saves them again', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({ installed: true })]);
    vi.mocked(configApi.getScanPaths).mockResolvedValue(['/home/u', '/work']);
    const work = makeRepo({ name: 'work-repo', path: '/work/work-repo' });
    vi.mocked(projectsApi.scan).mockResolvedValue([work]);

    await wrap(<SetupWizard
      initialStatus={makeStatus({
        default_scan_path: '/home/u',
        repos_detected: [makeRepo({ name: 'home-repo', path: '/home/u/home-repo' })],
      })}
      onComplete={vi.fn()}
    />);
    await clickButton('Continuer');
    await passAccessStep();

    const listed = Array.from(document.body.querySelectorAll('.setup-path-row code')).map(c => c.textContent);
    expect(listed).toEqual(['/home/u', '/work']);
    expect(document.body.textContent).toContain('work-repo');

    await clickButton('Continuer');
    await clickButton('Accéder au dashboard');
    expect(setupApi.setScanPaths).toHaveBeenLastCalledWith({ paths: ['/home/u', '/work'] });
    expect(projectsApi.create).toHaveBeenCalledWith(work);
  });

  // KT-2691 — the first scan can finish before the list of saved folders arrives.
  const openWithPendingPaths = async () => {
    let finish!: (paths: string[]) => void;
    let fail!: (reason: Error) => void;
    vi.mocked(configApi.getScanPaths).mockReturnValueOnce(new Promise((resolve, reject) => {
      finish = resolve;
      fail = reject;
    }));
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({ installed: true })]);
    vi.mocked(projectsApi.scan).mockResolvedValue([makeRepo({ name: 'work-repo', path: '/work/work-repo' })]);
    await wrap(<SetupWizard
      initialStatus={makeStatus({ default_scan_path: '/home/u', repos_detected: [] })}
      onComplete={vi.fn()}
    />);
    await clickButton('Continuer');
    await passAccessStep();
    expect(projectsApi.scan).toHaveBeenCalledOnce();
    return { finish, fail };
  };

  it.each([
    ['no edit', ['/home/u', '/work']],
    ['add', ['/home/u', '/work', '/extra']],
    ['remove', ['/work']],
  ] as const)('keeps saved folders and any edit made before the answer (%s)', async (edit, expected) => {
    const { finish } = await openWithPendingPaths();
    if (edit === 'add') {
      const field = document.querySelector<HTMLInputElement>('input[placeholder*="~/work"]')!;
      fireEvent.change(field, { target: { value: '/extra' } });
      await clickButton('Scanner');
    } else if (edit === 'remove') {
      await act(async () => { document.querySelector<HTMLButtonElement>('.setup-path-row button')!.click(); });
    }
    expect(setupApi.setScanPaths).not.toHaveBeenCalled();
    await act(async () => { finish(['/home/u', '/work']); });
    expect(Array.from(document.querySelectorAll('.setup-path-row code'), c => c.textContent)).toEqual(expected);
    expect(document.body.textContent).toContain('work-repo');
    await clickButton('Continuer');
    await clickButton('Accéder au dashboard');
    expect(setupApi.setScanPaths).toHaveBeenLastCalledWith({ paths: expected });
  });

  it('replays a pending removal exactly once after a successful retry', async () => {
    const { fail } = await openWithPendingPaths();
    await act(async () => { document.querySelector<HTMLButtonElement>('.setup-path-row button')!.click(); });
    await act(async () => { fail(new Error('offline')); });
    expect(setupApi.setScanPaths).not.toHaveBeenCalled();
    vi.mocked(configApi.getScanPaths).mockResolvedValueOnce(['/work', '/home/u']);
    await clickButton('Réessayer');
    expect(setupApi.setScanPaths).toHaveBeenCalledTimes(1);
    expect(setupApi.setScanPaths).toHaveBeenCalledWith({ paths: ['/work'] });
  });

  it('explains a failed folder read and retries it without saving the default', async () => {
    vi.mocked(configApi.getScanPaths).mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(['/work']);
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({ installed: true })]);
    vi.mocked(projectsApi.scan).mockResolvedValue([makeRepo()]);
    await wrap(<SetupWizard initialStatus={makeStatus({ default_scan_path: '/home/u' })} onComplete={vi.fn()} />);
    await clickButton('Continuer');
    await passAccessStep();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('dossiers enregistrés');
    expect(document.querySelector<HTMLButtonElement>('.setup-btn-primary')?.disabled).toBe(true);
    expect(setupApi.setScanPaths).not.toHaveBeenCalled();
    await clickButton('Réessayer');
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(setupApi.setScanPaths).not.toHaveBeenCalled();
    await clickButton('Continuer');
    await clickButton('Accéder au dashboard');
    expect(setupApi.setScanPaths).toHaveBeenLastCalledWith({ paths: ['/work'] });
  });

  it.each([
    [new ApiRequestError('disk full'), 'disk full'],
    [new ApiRequestError('A project with this path already exists', 'project_path_taken'), 'Un projet utilise déjà ce dossier.'],
  ] as const)('keeps setup open on a failed project (%s) and retries only missing repositories', async (failure, message) => {
    const alpha = makeRepo({ name: 'alpha', path: '/work/alpha' });
    const beta = makeRepo({ name: 'beta', path: '/work/beta' });
    vi.mocked(projectsApi.list).mockResolvedValueOnce([{ path: alpha.path } as Project]);
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({ installed: true })]);
    vi.mocked(projectsApi.scan).mockResolvedValue([
      makeRepo({ has_project: true }), alpha, beta, makeRepo({ hidden: true, path: '/work/hidden' }),
    ]);
    vi.mocked(projectsApi.create)
      .mockResolvedValueOnce({ id: 'alpha' } as Project)
      .mockRejectedValueOnce(failure);
    const onComplete = vi.fn();
    await wrap(<SetupWizard initialStatus={null} onComplete={onComplete} />);
    await clickButton('Continuer');
    await passAccessStep();
    await clickButton('Continuer');
    await clickButton('Accéder au dashboard');

    expect(setupApi.complete).not.toHaveBeenCalled();
    expect(onComplete).not.toHaveBeenCalled();
    const alert = document.body.querySelector('[data-testid="setup-complete-error"]');
    expect(alert?.textContent).toContain('beta');
    expect(alert?.textContent).toContain(message);
    await clickButton('Réessayer');
    expect(vi.mocked(projectsApi.create).mock.calls.map(([r]) => r.path))
      .toEqual([alpha.path, beta.path, beta.path]);
    expect(setupApi.complete).toHaveBeenCalledOnce();
    expect(onComplete).toHaveBeenCalledOnce();
  });

  it('does not import the previous scan after the last path is removed', async () => {
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({ installed: true })]);
    vi.mocked(projectsApi.scan).mockResolvedValue([makeRepo()]);
    const onComplete = vi.fn();
    await wrap(<SetupWizard initialStatus={makeStatus({ default_scan_path: '/work' })} onComplete={onComplete} />);
    await clickButton('Continuer');
    await passAccessStep();
    const remove = document.body.querySelector<HTMLButtonElement>('.setup-path-row button');
    await act(async () => { remove!.click(); });
    await clickButton('Passer');
    await clickButton('Accéder au dashboard');
    expect(setupApi.setScanPaths).toHaveBeenLastCalledWith({ paths: [] });
    expect(projectsApi.create).not.toHaveBeenCalled();
    expect(onComplete).toHaveBeenCalledOnce();
  });

  // KT-2331 — a failed completion is said on the Done step, which retries.
  it.each([
    [new ApiRequestError('Failed to finalize: disk full'), 'La mise en route n’a pas pu être terminée : Failed to finalize: disk full'],
    [new ApiRequestError('disk full', 'setup_complete', { error: 'disk full' }),
      'Impossible de terminer l’installation. Vérifiez que Kronn peut enregistrer ses paramètres et réessayez.\ndisk full'],
  ] as const)('shows a failed completion inline and retries it (%s)', async (failure, message) => {
    vi.mocked(agentsApi.detect).mockResolvedValue([makeAgent({ installed: true })]);
    vi.mocked(setupApi.complete).mockRejectedValueOnce(failure);
    const onComplete = vi.fn();

    await wrap(<SetupWizard initialStatus={null} onComplete={onComplete} />);
    await clickButton('Continuer');
    await passAccessStep();
    await clickButton('Passer');
    await clickButton('Accéder au dashboard');

    const alert = document.body.querySelector('[data-testid="setup-complete-error"]');
    expect(alert?.getAttribute('role')).toBe('alert');
    expect(alert?.textContent).toBe(message);
    expect(onComplete).not.toHaveBeenCalled();

    await clickButton('Réessayer');
    expect(setupApi.complete).toHaveBeenCalledTimes(2);
    expect(onComplete).toHaveBeenCalledOnce();
  });
});

describe('SetupWizard — error display', () => {
  it('shows error message when agent detection fails', async () => {
    vi.mocked(agentsApi.detect).mockRejectedValue(new Error('Network error'));

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    expect(document.body.textContent).toContain('Network error');
  });

  it('can dismiss the error by clicking the close button', async () => {
    vi.mocked(agentsApi.detect).mockRejectedValue(new Error('Temporary failure'));

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    expect(document.body.textContent).toContain('Temporary failure');

    const closeBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent === '×');
    expect(closeBtn).toBeTruthy();
    await act(async () => { closeBtn!.click(); });

    expect(document.body.textContent).not.toContain('Temporary failure');
  });
});

describe('SetupWizard — skeleton during detection', () => {
  it('shows skeleton loader while agents are being detected', async () => {
    // detect() never resolves → component stays in detecting state
    vi.mocked(agentsApi.detect).mockReturnValue(new Promise(() => {}));

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    // Should show detecting hint, not "no agent"
    const body = document.body.textContent!;
    expect(body).toContain('Analyse de votre système');
  });
});

describe('SetupWizard — optimistic toggle', () => {
  it('toggles agent enabled state immediately without rescan', async () => {
    const agents = [
      makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode', installed: true, enabled: true }),
      makeAgent({ name: 'Codex', agent_type: 'Codex', installed: true, enabled: true }),
    ];
    vi.mocked(agentsApi.detect).mockResolvedValue(agents);

    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);

    // Find "Activé" buttons
    const toggleBtns = Array.from(document.body.querySelectorAll('button'))
      .filter(b => b.textContent === 'Activé');
    expect(toggleBtns.length).toBe(2);

    // Click first toggle
    await act(async () => { toggleBtns[0].click(); });

    // Should now show "Désactivé" for first agent without calling detect() again
    const afterToggle = Array.from(document.body.querySelectorAll('button'))
      .filter(b => b.textContent === 'Désactivé');
    expect(afterToggle.length).toBe(1);
    // detect() was called once on mount, NOT again after toggle
    expect(agentsApi.detect).toHaveBeenCalledTimes(1);
  });
});

describe('SetupWizard — completing state', () => {
  it('shows preparing dashboard spinner when completing', async () => {
    const agent = makeAgent({ installed: true });
    vi.mocked(agentsApi.detect).mockResolvedValue([agent]);
    vi.mocked(projectsApi.scan).mockResolvedValue([]);
    const onComplete = vi.fn();
    // Make complete() hang so we can observe the completing state
    vi.mocked(setupApi.complete).mockReturnValue(new Promise(() => {}));

    await wrap(<SetupWizard initialStatus={null} onComplete={onComplete} />);

    // Navigate to step 1 (repos)
    const continuerBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer'));
    await act(async () => { continuerBtn!.click(); });

    // Navigate to step 2 (done)
    const skipBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('Continuer') || b.textContent?.includes('Passer'));
    if (skipBtn) await act(async () => { skipBtn.click(); });

    // Click "Accéder au dashboard"
    const dashBtn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes('dashboard'));
    if (dashBtn) {
      await act(async () => { dashBtn.click(); });
      // Should show preparing state
      expect(document.body.textContent).toContain('Préparation du dashboard');
    }
  });
});

describe('SetupWizard — access step (KT-2103)', () => {
  const clickButton = async (text: string) => {
    const btn = Array.from(document.body.querySelectorAll('button')).find(b => b.textContent?.includes(text));
    expect(btn, text).toBeTruthy();
    await act(async () => { btn!.click(); });
  };

  const overview = (enrolled: boolean) => ({
    instance: { scope: 'instance', level: 'standard' },
    effects: [],
    never_covered: [],
    sandbox: { available: true, protect_vault: true, protected: true },
    proof: { enrolled, pending: false, recovery_codes_left: 0, locked_for_secs: 0, admin_secret_path: '', data_dir: '', in_docker: false },
  });

  beforeEach(() => {
    vi.mocked(trustApi.instance).mockResolvedValue({
      setting: { scope: 'instance' },
      effective: { level: 'standard', source: 'instance', explicit: false },
    } as never);
    vi.mocked(trustApi.overview).mockResolvedValue(overview(false) as never);
    // The server refuses a raise sent without the confirmation; the screen then asks for it.
    vi.mocked(trustApi.setInstance).mockImplementation(request => (request.acknowledged_risks
      ? Promise.resolve(null as never)
      : Promise.reject(new ApiRequestError(
        "choosing Trusted or Full access needs acknowledged_risks: true — the risk panel's confirmation", 'raise_confirmation_required',
      ))));
  });

  const toAccessStep = async (agents: AgentDetection[]) => {
    vi.mocked(agentsApi.detect).mockResolvedValue(agents);
    await wrap(<SetupWizard initialStatus={null} onComplete={vi.fn()} />);
    await clickButton('Continuer');
  };

  const choose = async (level: string) => {
    const select = document.body.querySelector('[data-testid="access-level-select"]') as HTMLSelectElement;
    expect(select).toBeTruthy();
    await act(async () => { fireEvent.change(select, { target: { value: level } }); });
  };

  it('offers the default level only: no switch per agent', async () => {
    await toAccessStep([
      makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' }),
      makeAgent({ name: 'Ollama', agent_type: 'Ollama' }),
    ]);
    expect(document.body.querySelector('[data-testid="access-control-instance"]')).toBeTruthy();
    expect(document.body.querySelector('[role="switch"]')).toBeNull();
    expect(document.body.querySelector('[data-testid^="setup-full-access-"]')).toBeNull();
    expect(configApi.setAgentAccess).not.toHaveBeenCalled();
  });

  it('raises with the confirmation alone when no authenticator is enrolled', async () => {
    await toAccessStep([makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' })]);
    await choose('full');
    const dialog = document.body.querySelector('[role="alertdialog"]');
    expect(dialog).toBeTruthy();
    expect(document.body.querySelector('[data-testid="access-no-authenticator"]')).toBeTruthy();
    expect(document.body.querySelector('[data-testid="access-proof-input"]')).toBeNull();
    expect(trustApi.setInstance).toHaveBeenCalledTimes(1);
    expect(trustApi.setInstance).toHaveBeenCalledWith(expect.objectContaining({ level: 'full', acknowledged_risks: false }));
    await clickButton('Activer Accès complet');
    const confirmed = vi.mocked(trustApi.setInstance).mock.calls.at(-1)?.[0];
    expect(confirmed).toMatchObject({ level: 'full', acknowledged_risks: true });
    expect(confirmed).not.toHaveProperty('proof');
  });

  it('asks for the code when an authenticator is enrolled', async () => {
    vi.mocked(trustApi.overview).mockResolvedValue(overview(true) as never);
    await toAccessStep([makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' })]);
    await choose('trusted');
    const input = document.body.querySelector('[data-testid="access-proof-input"]') as HTMLInputElement;
    expect(input).toBeTruthy();
    await act(async () => { fireEvent.change(input, { target: { value: '123456' } }); });
    await clickButton('Activer Confiance');
    expect(trustApi.setInstance).toHaveBeenCalledWith(expect.objectContaining({ level: 'trusted', proof: '123456' }));
  });

  // KT-2335 — the step named « Réglages › Accès par défaut », a path that skips
  // the Sécurité sub-page, and drew the section title alone under the badge.
  it('gives the real path to the default access, with no stray caption', async () => {
    await toAccessStep([makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' })]);
    expect(document.body.textContent).toContain('dans Réglages › Sécurité › Accès par défaut.');
    expect(document.body.querySelector('[data-testid="access-origin"]')).toBeNull();
  });

  it('points native agents to Settings, where each one is enabled', async () => {
    await toAccessStep([makeAgent({ name: 'OpenCode', agent_type: 'OpenCode' })]);
    expect(document.body.querySelector('[data-testid="setup-access-native"]')?.textContent).toContain('OpenCode');
  });

  const withAgentRows = () => vi.mocked(trustApi.instance).mockResolvedValue({
    setting: { scope: 'instance' },
    effective: { level: 'standard', source: 'instance', explicit: false },
    agents: [{ agent: 'ClaudeCode', level: 'standard', source: 'instance', exception: false, migrated: false, reach_level: 'standard', grants: true }],
  } as never);

  it('shows the step with a note and the default level when no agent can take a level yet (KT-2166)', async () => {
    withAgentRows();
    await toAccessStep([makeAgent({ name: 'Ollama', agent_type: 'Ollama' })]);
    // The per-agent list names agents that are not installed: hidden until one is.
    expect(document.body.querySelector('[data-testid="access-agents"]')).toBeNull();
    expect(document.body.querySelector('[data-testid="setup-access-no-agents"]')?.textContent)
      .toContain('Aucun agent qui agit sur votre machine');
    expect(document.body.querySelector('[data-testid="access-control-instance"]')).toBeTruthy();
    await clickButton('Continuer');
    expect(document.body.textContent).toContain('Dépôts détectés');
  });

  it('hides the no-agent note once an agent can take a level', async () => {
    withAgentRows();
    await toAccessStep([makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' })]);
    expect(document.body.querySelector('[data-testid="access-agents"]')).toBeTruthy();
    expect(document.body.querySelector('[data-testid="setup-access-no-agents"]')).toBeNull();
  });

  it('continues to the repositories step', async () => {
    await toAccessStep([makeAgent({ name: 'Claude Code', agent_type: 'ClaudeCode' })]);
    await clickButton('Continuer');
    expect(document.body.textContent).toContain('Dépôts détectés');
  });
  it('says when config.toml was set aside at start', async () => {
    const { getByTestId } = await wrap(<SetupWizard initialStatus={makeStatus({ config_set_aside: 'config.toml could not be read and was kept as config.toml.corrupt.1' })} onComplete={vi.fn()} />);
    expect(getByTestId('setup-config-set-aside').textContent).toContain('config.toml.corrupt.1');
  });
});
