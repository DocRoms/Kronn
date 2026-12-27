import type {
  McpConfigDisplay,
  McpIncompleteConfig,
  McpLastProbe,
  McpProbeResponse,
  PluginInterface,
  ProbeDiagnosticCode,
} from '../../types/generated';

export type PluginHealthState = 'ok' | 'warning' | 'error';
export type PluginHealthTranslate = (key: string, ...args: (string | number)[]) => string;

export interface PluginAccessHealth {
  access: PluginInterface;
  state: PluginHealthState;
  code: ProbeDiagnosticCode | 'never_tested' | 'missing_secret' | 'token_refused';
  testedAt: string | null;
  /** The program a `cli_missing` result could not start (`uvx`, `npx`…). */
  missingTool?: string | null;
  /** KT-2355 — the env variable no launch may carry (`env_invalid`). */
  envKey?: string | null;
}

export function healthStateLabel(t: PluginHealthTranslate, state: PluginHealthState): string {
  return t(`mcp.health.${state}`);
}

export function diagnosticLabel(
  t: PluginHealthTranslate,
  code: PluginAccessHealth['code'],
  missingTool?: string | null,
  envKey?: string | null,
): string {
  if (code === 'cli_missing' && missingTool) return t('mcp.probeDiagnostic.cli_missing_named', missingTool);
  if (code === 'env_invalid' && envKey != null) return t('mcp.probeDiagnostic.env_invalid_named', envKeyLabel(envKey));
  return t(`mcp.probeDiagnostic.${code}`);
}

/** An env name as shown: quoted and escaped, so an empty name or a NUL reads. */
export function envKeyLabel(key: string): string {
  return JSON.stringify(key);
}

/** A name no launch may carry: empty, or holding `=` or a NUL. */
export function isInvalidEnvKey(key: string): boolean {
  return key === '' || key.includes('=') || key.includes('\0');
}

/** KT-2355 — a stored env name as shown: one holding `=` may be a pasted
 *  `TOKEN=value`, so it reads up to its `=`, as the server names it. */
export function shownEnvKey(key: string): string {
  if (!isInvalidEnvKey(key)) return key;
  const [head] = key.split('=');
  const opaque = (run: string) => run.split(/[-_]/).some(part => part.length >= 16 && /\d/.test(part) && /[A-Za-z]/.test(part));
  const shown = head.replace(/[A-Za-z0-9_-]+/g, run => (opaque(run) ? '••••••' : run));
  return key.includes('=') ? `${shown}=…` : shown;
}

/** How to install a program a plugin starts; a generic line for the others. */
export function runtimeInstallHint(t: PluginHealthTranslate, tool: string): string {
  const key = `mcp.runtimeInstall.${tool}`;
  const text = t(key);
  return text === key ? t('mcp.runtimeInstall.other', tool) : text;
}

interface PluginHealthContext {
  liveProbe?: McpProbeResponse;
  liveTestedAt?: string;
  incomplete?: McpIncompleteConfig;
  hasEndpointDrift?: boolean;
}

const HEALTH_RANK: Record<PluginHealthState, number> = {
  ok: 0,
  warning: 1,
  error: 2,
};

function latestStoredProbe(config: McpConfigDisplay, access: PluginInterface): McpLastProbe | undefined {
  return config.last_probes
    .filter(probe => probe.access === access)
    .sort((left, right) => right.tested_at.localeCompare(left.tested_at))[0];
}

/** The last stored result of each access, in the order the config lists them. */
export function latestStoredProbes(config: McpConfigDisplay): McpLastProbe[] {
  return config.interfaces
    .map(access => latestStoredProbe(config, access))
    .filter((probe): probe is McpLastProbe => !!probe);
}

export function accessHealth(
  config: McpConfigDisplay,
  access: PluginInterface,
  context: PluginHealthContext = {},
): PluginAccessHealth {
  // KT-2355 — an env no launch may carry starts nothing, approved or not.
  if (access === 'mcp' && config.env_invalid != null) {
    return { access, state: 'error', code: 'env_invalid', testedAt: null, envKey: config.env_invalid };
  }
  // KT-2355 — nothing starts it before a human approves it: no test says otherwise.
  if (access === 'mcp' && config.launch_review) {
    return { access, state: 'warning', code: 'launch_unapproved', testedAt: null };
  }
  if (config.secrets_broken || context.incomplete) {
    return { access, state: 'error', code: 'missing_secret', testedAt: null };
  }

  const liveCheck = context.liveProbe?.checks.find(check => check.id === access);
  if (liveCheck) {
    return {
      access,
      // OAuth belongs to the remote client. The backend cannot verify its session.
      state: liveCheck.ok ? 'ok' : liveCheck.required && liveCheck.code !== 'gitlab_client_auth' ? 'error' : 'warning',
      code: liveCheck.code,
      testedAt: context.liveTestedAt ?? null,
      ...(liveCheck.missing_tool === undefined ? {} : { missingTool: liveCheck.missing_tool }),
    };
  }

  // KT-1524 — a refused call is fresher than the last stored probe: the next
  // successful call clears it server-side, so its presence is the signal.
  if (access === 'api' && config.auth_failure) {
    return { access, state: 'error', code: 'token_refused', testedAt: config.auth_failure.failed_at };
  }

  const stored = latestStoredProbe(config, access);
  if (!stored) {
    return { access, state: 'warning', code: 'never_tested', testedAt: null };
  }
  return {
    access,
    state: stored.ok ? 'ok' : stored.code === 'gitlab_client_auth' ? 'warning' : 'error',
    code: stored.code,
    testedAt: stored.tested_at,
    ...(stored.missing_tool === undefined ? {} : { missingTool: stored.missing_tool }),
  };
}

export function configHealth(
  config: McpConfigDisplay,
  context: PluginHealthContext = {},
): PluginHealthState {
  let state: PluginHealthState = config.registry_drift || context.hasEndpointDrift ? 'warning' : 'ok';
  for (const access of config.interfaces) {
    const next = accessHealth(config, access, context).state;
    if (HEALTH_RANK[next] > HEALTH_RANK[state]) state = next;
  }
  return state;
}

export function visibleToPluginProject(config: McpConfigDisplay, projectId: string): boolean {
  if (projectId === '__all__') return true;
  if (projectId === '__none__') return config.is_global || config.include_general || config.project_ids.length === 0;
  return config.is_global || config.project_ids.includes(projectId);
}

/** Reaches the user's local CLIs: synced to their host config, or a CLI
 *  plugin itself. Shared by the "Local sync" filter and the project summary
 *  so the two count alike; the summary counts a launch to approve apart. */
export function isAvailableLocally(config: McpConfigDisplay): boolean {
  return config.host_sync !== 'None' || config.interfaces.includes('cli');
}

export function latestPluginTest(config: McpConfigDisplay): string | null {
  return config.last_probes.reduce<string | null>((latest, probe) => (
    !latest || probe.tested_at > latest ? probe.tested_at : latest
  ), null);
}
