import { describe, expect, it } from 'vitest';
import type { McpConfigDisplay } from '../../../types/generated';
import { accessHealth, configHealth, diagnosticLabel, isAvailableLocally, latestPluginTest, runtimeInstallHint, shownEnvKey, visibleToPluginProject } from '../pluginHealth';

const config = (overrides: Partial<McpConfigDisplay> = {}): McpConfigDisplay => ({
  id: 'config-1',
  server_id: 'plugin-1',
  server_name: 'Plugin',
  label: 'Plugin',
  env_keys: [],
  env_masked: [],
  args_override: null,
  is_global: false,
  include_general: false,
  project_ids: ['project-1'],
  project_names: ['Project'],
  secrets_broken: false,
  host_sync: 'None',
  preferred_interface: 'mcp',
  interfaces: ['mcp', 'api'],
  effective_kind: 'hybrid',
  effective_preferred_interface: 'mcp',
  credential_source: 'stored',
  last_probes: [],
  token_probe: false,
  pinned: false,
  ...overrides,
});

describe('plugin health projection', () => {
  it('distinguishes client OAuth from an absent CLI, dropped command or unavailable glab login', () => {
    const target = config({ interfaces: ['mcp'], last_probes: [
      { access: 'mcp', ok: false, code: 'gitlab_client_auth', summary: '', tested_at: '2026-12-26T08:00:00Z' },
    ] });
    expect(configHealth(target)).toBe('warning');
    for (const code of ['gitlab_client_auth', 'gitlab_mcp_unavailable', 'gitlab_cli_auth', 'cli_missing'] as const) {
      const probe = { server_id: target.server_id, ready: false, checks: [
        { id: 'mcp', label: 'GitLab', required: true, ok: false, code, detail: '' },
      ] };
      const state = accessHealth(target, 'mcp', { liveProbe: probe });
      expect(state.state).toBe(code === 'gitlab_client_auth' ? 'warning' : 'error');
      expect(diagnosticLabel(key => key, state.code)).toBe(`mcp.probeDiagnostic.${code}`);
    }
  });

  // KT-2355 — nothing starts a launch no human approved: an older good test does not say otherwise.
  it('reads an unapproved launch as such on its MCP access only', () => {
    const target = config({
      last_probes: [
        { access: 'mcp', ok: true, code: 'ok', summary: 'ready', tested_at: '2026-09-28T08:00:00Z' },
        { access: 'api', ok: true, code: 'ok', summary: 'ready', tested_at: '2026-09-28T08:00:00Z' },
      ],
      launch_review: { command: 'sh', args: [], env: [], digest: 'd-1' },
    });

    expect(accessHealth(target, 'mcp')).toEqual({ access: 'mcp', state: 'warning', code: 'launch_unapproved', testedAt: null });
    expect(accessHealth(target, 'api')).toMatchObject({ state: 'ok', code: 'ok' });
  });

  it('keeps health separate for each access and preserves its timestamp', () => {
    const target = config({
      last_probes: [
        { access: 'mcp', ok: true, code: 'ok', summary: 'ready', tested_at: '2026-09-28T08:00:00Z' },
        { access: 'api', ok: false, code: 'unauthorized', summary: 'denied', tested_at: '2026-09-28T09:00:00Z' },
      ],
    });

    expect(accessHealth(target, 'mcp')).toMatchObject({ state: 'ok', code: 'ok' });
    expect(accessHealth(target, 'api')).toStrictEqual({
      access: 'api', state: 'error', code: 'unauthorized', testedAt: '2026-09-28T09:00:00Z',
    });
    expect(configHealth(target)).toBe('error');
    expect(latestPluginTest(target)).toBe('2026-09-28T09:00:00Z');
  });

  // KT-1524
  it('flags the API access of a connection whose token the provider refuses, over an older good probe', () => {
    const target = config({
      last_probes: [
        { access: 'api', ok: true, code: 'ok', summary: 'ready', tested_at: '2026-11-01T08:00:00Z' },
        { access: 'mcp', ok: true, code: 'ok', summary: 'ready', tested_at: '2026-11-01T08:00:00Z' },
      ],
      auth_failure: { kind: 'refused', http_status: 401, message: 'Bad credentials', failed_at: '2026-11-10T08:00:00Z' },
    });

    expect(accessHealth(target, 'api')).toEqual({
      access: 'api', state: 'error', code: 'token_refused', testedAt: '2026-11-10T08:00:00Z',
    });
    // The MCP access does not use the refused API token.
    expect(accessHealth(target, 'mcp')).toMatchObject({ state: 'ok', code: 'ok' });
    expect(configHealth(target)).toBe('error');
  });

  it('lets a passing live probe win over the recorded refusal', () => {
    const target = config({
      auth_failure: { kind: 'refused', http_status: 401, message: 'Bad credentials', failed_at: '2026-11-10T08:00:00Z' },
    });
    const liveProbe = {
      server_id: 'plugin-1',
      ready: true,
      checks: [{ id: 'api', label: 'API', ok: true, required: true, detail: 'ok', code: 'ok' as const }],
    };
    expect(accessHealth(target, 'api', { liveProbe, liveTestedAt: '2026-11-10T09:00:00Z' }))
      .toStrictEqual({ access: 'api', state: 'ok', code: 'ok', testedAt: '2026-11-10T09:00:00Z' });
  });

  it('marks untested access for verification and broken secrets as errors', () => {
    expect(accessHealth(config(), 'mcp')).toMatchObject({ state: 'warning', code: 'never_tested' });
    expect(configHealth(config({ secrets_broken: true }))).toBe('error');
  });

  it('projects global, project and no-project visibility without duplicating rules in the view', () => {
    const scoped = config();
    expect(visibleToPluginProject(scoped, 'project-1')).toBe(true);
    expect(visibleToPluginProject(scoped, '__none__')).toBe(false);
    expect(visibleToPluginProject(scoped, '__all__')).toBe(true);
    expect(visibleToPluginProject(config({ is_global: true }), '__none__')).toBe(true);
    expect(visibleToPluginProject(config({ include_general: false, project_ids: [] }), '__none__')).toBe(true);
  });

  it('counts a plugin as local when it is host-synced or reachable through a CLI', () => {
    expect(isAvailableLocally(config({ interfaces: ['mcp'], host_sync: 'None' }))).toBe(false);
    expect(isAvailableLocally(config({ interfaces: ['mcp'], host_sync: 'GlobalOnly' }))).toBe(true);
    expect(isAvailableLocally(config({ interfaces: ['mcp'], host_sync: 'MirrorAll' }))).toBe(true);
    expect(isAvailableLocally(config({ interfaces: ['cli'], host_sync: 'None' }))).toBe(true);
  });
});

// KT-2333
describe('a program the plugin could not start', () => {
  const t = (key: string, ...args: (string | number)[]) => (
    key === 'mcp.runtimeInstall.uvx' || key.startsWith('mcp.probeDiagnostic.') || key === 'mcp.runtimeInstall.other'
      ? `${key}(${args.join(',')})`
      : key
  );

  it('is named by the stored result and by the diagnostic', () => {
    const target = config({
      last_probes: [{ access: 'mcp', ok: false, code: 'cli_missing', summary: '', tested_at: '2026-12-09T08:00:00Z', missing_tool: 'uvx' }],
    });
    const health = accessHealth(target, 'mcp');
    expect(health.missingTool).toBe('uvx');
    expect(diagnosticLabel(t, health.code, health.missingTool)).toBe('mcp.probeDiagnostic.cli_missing_named(uvx)');
    expect(diagnosticLabel(t, 'cli_missing')).toBe('mcp.probeDiagnostic.cli_missing()');
  });

  it('gets its own install line, or the generic one', () => {
    expect(runtimeInstallHint(t, 'uvx')).toBe('mcp.runtimeInstall.uvx()');
    expect(runtimeInstallHint(t, 'kronn-tool')).toBe('mcp.runtimeInstall.other(kronn-tool)');
  });
});

// Claude round 5 (S3): a stored name holding `=` may be a pasted `TOKEN=value`.
describe('shownEnvKey', () => {
  it('shows a name no launch may carry up to its equals', () => {
    const token = `ghp_${'a1'.repeat(18)}`;
    expect(shownEnvKey(`GITHUB_TOKEN=${token}`)).toBe('GITHUB_TOKEN=…');
    expect(shownEnvKey(`${token}=x`)).toBe('••••••=…');
    expect(shownEnvKey('A\0B')).toBe('A\0B');
    expect(shownEnvKey('GITHUB_TOKEN')).toBe('GITHUB_TOKEN');
  });
});
