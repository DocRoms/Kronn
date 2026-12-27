/**
 * KT-1925 — the plugin detail of the button inventory: two plugins that draw
 * every button of the panel between them (a registry plugin with a stored
 * key, a token help, an API spec and a linked project; a Custom plugin with
 * no endpoint and a stored key), and the editing of its keys.
 */
import { act, fireEvent, render, screen } from '@testing-library/react';
import { I18nProvider } from '../../../lib/I18nContext';
import type { McpConfigDisplay, McpDefinition, McpOverview, McpServer, Project } from '../../../types/generated';

export const pluginProject: Project = {
  id: 'p1', name: 'site', path: '/repos/site', repo_url: null, token_override: null,
  ai_config: { detected: false, configs: [] }, audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
};

const spec = (endpoints: { path: string; method: string; description: string }[]) => ({
  base_url: 'https://api.example.test', auth: 'None' as const, endpoints, docs_url: null, config_keys: [],
});

const registrySpec = spec([{ path: '/issues', method: 'GET', description: 'List issues' }]);
const registryServer: McpServer = {
  id: 'mcp-tracker', name: 'Tracker', description: 'Tracker server',
  transport: { Stdio: { command: 'npx', args: ['-y', '@mcp/tracker'] } }, source: 'Registry',
  api_spec: registrySpec,
};
export const customServer: McpServer = {
  id: 'custom-notes', name: 'Notes API', description: 'Custom notes API',
  transport: 'ApiOnly', source: 'Registry', api_spec: spec([]),
};

const registryDefinition: McpDefinition = {
  id: 'mcp-tracker', name: 'Tracker', description: 'Tracker hybrid', transport: registryServer.transport,
  env_keys: ['TRACKER_TOKEN'], tags: ['api'], token_url: 'https://tracker.example.test/tokens', token_help: 'Create a token',
  publisher: 'Vendor', official: true, api_spec: registrySpec,
};

const config = (id: string, server: McpServer, opts: Partial<McpConfigDisplay>): McpConfigDisplay => ({
  id, server_id: server.id, server_name: server.name, label: server.name, env_keys: [], env_masked: [],
  args_override: null, is_global: false, include_general: true, project_ids: [], project_names: [],
  secrets_broken: false, host_sync: 'None', pinned: false, preferred_interface: 'api', interfaces: ['api'],
  effective_kind: 'api', effective_preferred_interface: 'api', credential_source: 'stored', last_probes: [], token_probe: false,
  ...opts,
});

export const pluginOverview: McpOverview = {
  servers: [registryServer, customServer],
  configs: [
    config('tracker-config', registryServer, {
      env_keys: ['TRACKER_TOKEN'], project_ids: ['p1'], project_names: ['site'],
      interfaces: ['api', 'mcp'], effective_kind: 'hybrid', preferred_interface: 'mcp', effective_preferred_interface: 'mcp',
    }),
    config('notes-config', customServer, { env_keys: ['NOTES_KEY'] }),
  ],
  customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [], security: [],
};
export const pluginRegistry: McpDefinition[] = [registryDefinition];

const flush = () => act(async () => { await Promise.resolve(); });

/** Renders the page and opens a plugin's detail. */
export async function openPluginDetail(Page: React.ComponentType<Record<string, unknown>>, label: string): Promise<HTMLElement> {
  render(
    <I18nProvider>
      <Page projects={[pluginProject]} mcpOverview={pluginOverview} mcpRegistry={pluginRegistry} refetchMcps={() => {}} />
    </I18nProvider>,
  );
  await flush();
  fireEvent.click(screen.getAllByRole('button', { name: `${label} — Voir les détails` })[0]);
  await flush();
  return screen.getByTestId('mcp-plugin-detail');
}
