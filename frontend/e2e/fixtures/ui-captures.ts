import type { Page } from '@playwright/test';
import { stubBootEndpoints } from './api-stubs';

const stamp = '2026-01-01T00:00:00Z';
const demo = {
  id: 'demo', name: 'Documentation service', path: '/demo/documentation', path_exists: true,
  audit_status: 'Validated', tech_debt_count: 0, ai_config: { detected: false, configs: [] },
  default_skill_ids: [], created_at: stamp, updated_at: stamp,
};

export const denseProject = {
  ...demo, name: 'Documentation service with a very long repository name',
  path: '/tmp/workspaces/projects/services/documentation-service', tech_debt_count: 83,
};

// A scenario can also prepare an open panel or select an item in ready().
interface Scenario {
  responses: Record<string, unknown>;
  ready?: (page: Page) => Promise<void>;
}

const scenarios: Record<string, Scenario> = {
  default: { responses: {} },
  'dense-project': {
    responses: {
      '/api/projects': [denseProject],
      '/api/projects/demo': denseProject,
      '/api/projects/demo/drift': {
        sources_state: 'needs_reverification',
        stale_sections: Array.from({ length: 12 }, (_, i) => ({ section: String(i) })),
        placeholder_docs: Array.from({ length: 7 }, (_, i) => ({ path: 'docs/' + i + '.md', step: null })),
      },
    },
  },
  'docs-edited-outside-kronn': {
    responses: {
      '/api/projects/demo/doc-provenance': { docs: [], to_reconfirm: 0, outside_kronn: ['docs/guide.md'] },
      '/api/projects/demo/audit-timeline': {
        runs: [{ id: 'demo-run', kind: 'Full', project_id: 'demo', agent_type: 'ClaudeCode',
          started_at: stamp, status: 'Completed', td_total: 0 }],
        steps: [], recorded_audits: [], recorded_validated_at: '2026-01-02',
        recorded_validated_by: 'Demo', recorded_validation_started_by: null,
        latest_validation: null, lease_orphaned: false, validation_block: null,
      },
    },
    ready: async page => {
      const banner = page.getByTestId('audit-timeline-outside-kronn');
      await banner.waitFor({ state: 'visible', timeout: 5000 });
      await banner.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
};

/** Keep all API and websocket traffic local to this page, including requests
 * a future revision adds. Both builds use these same fixtures from the PR. */
export async function mockScreen(page: Page, state: string) {
  if (!Object.hasOwn(scenarios, state)) throw new Error(`Unknown UI capture state: ${state}`);
  const scenario = scenarios[state];
  const responses: Record<string, unknown> = {
    '/api/projects': [demo],
    '/api/projects/docker-running': [],
    '/api/projects/demo/doc-provenance': { docs: [], to_reconfirm: 0, outside_kronn: [] },
    '/api/projects/demo/audit-history': [],
    '/api/projects/demo/audit-resumable': null,
    '/api/projects/demo/audit-status': null,
    '/api/projects/demo/audit-timeline': { runs: [], steps: [], recorded_audits: [] },
    '/api/projects/demo/anti-hallu/status': null,
    '/api/projects/demo/revalidation': {
      sources_state: 'clean', sections: [], agent_steps: [], reanchor_count: 0, human_count: 0,
    },
    '/api/projects/demo/agent-files': { policy: 'Default' },
    '/api/projects/demo/validations-access': [],
    '/api/projects/demo/lane-seeds': { seeds: [], adopted_seeds: [], secret_findings: [] },
    '/api/projects/demo/lane-warm/rust-roots': [],
    '/api/projects/demo/commit-policy': {
      settings: { signoff: 'auto' }, global_identity: false,
      detected: { name: 'Demo', email: 'demo@example.com', identity_source: 'repository', signoff: false, signoff_source: 'default' },
      effective: { name: 'Demo', email: 'demo@example.com', identity_source: 'repository', signoff: false, signoff_source: 'default' },
    },
    '/api/projects/demo/workspace': null,
    '/api/projects/demo/docs-location': { override_dir: null, effective_dir: 'docs', source: 'detected' },
    '/api/projects/demo/audit/tds': {
      items: [], by_severity: [], validated: true,
      counts: { pending: 0, confirmed: 83, accepted_decision: 0, deferred: 0, rejected: 0 },
      gate: { blocking_total: 0, blocking_settled: 0, met: true },
    },
    '/api/projects/demo/template-merge/plan': null,
    '/api/projects/demo/git-status': { branch: 'main', default_branch: 'main', is_default_branch: true, files: [], committed_files: [], is_git_repo: true },
    '/api/projects/demo/github': null,
    '/api/projects/demo/dependency-updates': { managers: [], total_outdated: 0, total_major: 0 },
    '/api/projects/demo/audit-evidence': null,
    '/api/projects/demo/context-audit': null,
    '/api/agents': [],
    '/api/audit-status': [],
    '/api/audit/steps': [],
    '/api/external-api/connections': [],
    '/api/planning/tasks': { items: [], total: 0 },
    '/api/config/scan-paths': [],
    '/api/config/scan-ignore': [],
    '/api/config/scan-depth': 3,
    '/api/config/global-context': '',
    '/api/config/global-context-mode': 'off',
    '/api/config/network-exposure': { exposed: false },
    '/api/profiles': [],
    '/api/directives': [],
    '/api/skills': [],
    '/api/user-context': [],
    '/api/config/db-info': null,
    '/api/contacts/network-info': null,
    '/api/mcps': {
      servers: [], configs: [], customized_contexts: [], incompatibilities: [],
      incomplete_configs: [], access_policies: [], security: [],
    },
    '/api/mcps/registry': [],
    '/api/projects/demo': demo,
    '/api/projects/demo/drift': { sources_state: 'clean', stale_sections: [], placeholder_docs: [] },
    '/api/discussions': [],
    '/api/workflows': [],
    '/api/activity': { rows: [], stall_after_secs: 900, generated_at: stamp, unavailable_sources: [] },
    ...scenario.responses,
  };
  await page.routeWebSocket(/\/api\/ws/, () => {});
  await page.route('**/api/**', route => {
    const path = new URL(route.request().url()).pathname;
    const known = Object.hasOwn(responses, path);
    return route.fulfill({ json: {
      success: known, data: known ? responses[path] : null, error: known ? null : 'stubbed',
    } });
  });
  await stubBootEndpoints(page);
  return scenario;
}
