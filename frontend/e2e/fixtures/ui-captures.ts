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

const reviewRoom = {
  id: 'review', title: 'Relecture du guide', agent: 'Codex', language: 'fr', project_id: null,
  participants: [], message_count: 1, non_system_message_count: 1,
  messages: [{
    id: 'check', role: 'User', channel: 'main', content: '@claude-cli Peux-tu relire la section sur les exemples ?',
    agent_type: null, timestamp: stamp, tokens_used: 0, auth_mode: null,
  }],
  message_targets: { check: [{ kind: 'cli', agent_type: 'ClaudeCode', cli_session_id: 2 }] },
  no_agent: true, archived: false, pinned: false, workspace_mode: 'Direct', tier: 'default',
  pin_first_message: false, summary_strategy: 'Auto', introspection_call_count: 0,
  created_at: stamp, updated_at: stamp, active_agent_dispatches: [], active_workflow_steps: [], default_targets: [],
};

const reviewWorkflow = {
  id: 'review', name: 'Relecture du guide', enabled: true, trigger: { type: 'Manual' },
  steps: [{
    id: 'draft', name: 'Relire le guide', step_type: { type: 'Agent' }, agent: 'ClaudeCode',
    room_id: 'review', prompt_template: 'Relire le guide.', mode: { type: 'Normal' },
    output_format: { type: 'FreeText' }, mcp_config_ids: [], on_result: [], skill_ids: [],
    directive_ids: [], profile_ids: [], batch_chain_prompt_ids: [],
  }],
  actions: [], safety: { sandbox: false, require_approval: false }, created_at: stamp, updated_at: stamp,
};
const reviewRun = {
  id: 'paused', workflow_id: 'review', status: 'WaitingQuota', started_at: stamp,
  tokens_used: 0, produced_branches: [],
  step_results: [{
    step_name: 'Relire le guide', step_agent: 'ClaudeCode', status: 'WaitingQuota', output: '', duration_ms: 0,
    started_at: stamp, quota_wait: { id: 'limit', attempt: 1 }, tokens_used: 0,
  }],
};

const jsonRun = {
  ...reviewRun, id: 'preview', status: 'Success', completed_at: stamp,
  step_results: [{
    step_name: 'Préparer le guide', step_kind: 'JsonData', status: 'Success',
    duration_ms: 10, started_at: stamp, tokens_used: 0,
    output: '---STEP_OUTPUT---\n' + JSON.stringify({
      status: 'OK', data: { version: 1 }, summary: 'JSON data (1 object, 1 field(s))',
      summary_code: 'json_data_object', summary_params: { fields: '1' },
    }) + '\n---END_STEP_OUTPUT---',
  }],
};

const publication = {
  ...jsonRun, step_results: [{
    ...jsonRun.step_results[0], step_name: 'Publier le guide', step_kind: 'PublishPageData',
    output: '---STEP_OUTPUT---\n' + JSON.stringify({
      status: 'OK', summary: "Artifact 'guide' published at data revision 3 (1 changed, 0 unchanged, 4 point(s) added)",
      data: { page_id: 'guide', data_revision: 3, changed_datasets: ['lectures'], unchanged_datasets: [], points_added: 4 },
    }) + '\n---END_STEP_OUTPUT---\n[SIGNAL: OK]',
  }],
};

/** The detail of one workflow, with the runs given. */
const workflowPage = (runs: { id: string }[]) => ({
  '/api/workflows': [{ ...reviewWorkflow, trigger_type: 'Manual', step_count: 1 }],
  '/api/workflows/review': reviewWorkflow,
  '/api/workflows/review/runs': runs,
  '/api/workflows/review/runs/count': runs.length,
  ...Object.fromEntries(runs.map(run => ['/api/workflows/review/runs/' + run.id, run])),
  '/api/agents': ['ClaudeCode', 'Codex'].map(agent_type => ({
    name: agent_type, agent_type, installed: true, enabled: true, runtime_available: true,
  })),
});

const scenarios: Record<string, Scenario> = {
  'first-shadow': {
    responses: workflowPage([]),
    ready: async page => {
      const step = page.getByText('Relire le guide', { exact: true }).first();
      await step.waitFor({ timeout: 5000 });
      await step.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
  'ai-steps': {
    responses: {
      ...workflowPage([]),
      '/api/workflows/review': { ...reviewWorkflow, steps: [
        reviewWorkflow.steps[0],
        {
          ...reviewWorkflow.steps[0], id: 'decide', name: 'Choisir la suite', step_type: { type: 'Decide' },
          decide: { model: 'clef-flash:9b', subject: 'Le guide', questions: [] },
        },
        {
          ...reviewWorkflow.steps[0], id: 'summary', name: 'Résumer le guide',
          shadows: [{ id: 'twin', label: '', enabled: true, agent: { agent: 'Codex' } }],
        },
      ] },
    },
    ready: async page => {
      const step = page.getByText('Choisir la suite', { exact: true }).first();
      await step.waitFor({ timeout: 5000 });
      await step.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
  'run-kept': {
    responses: workflowPage([jsonRun]),
    ready: async page => {
      page.on('dialog', dialog => dialog.accept());
      await page.route('**/api/workflows/review/runs/preview', (route, request) => (
        request.method() === 'DELETE' ? route.fulfill({ json: { success: true, data: {
          deleted: 0, kept_branches: [],
          kept: [{ run_id: 'preview', reason: 'docs/guide.md is modified and not committed' }],
        }, error: null } }) : route.fallback()
      ));
      await page.getByText('Succès', { exact: true }).first().click({ timeout: 5000 });
      const answer = page.waitForResponse(response => response.request().method() === 'DELETE');
      await page.getByTitle('Supprimer ce run').first().click({ timeout: 5000 });
      await answer;
      // Earlier builds say nothing here.
      await page.getByText(/run conservé/).waitFor({ timeout: 1500 }).catch(() => undefined);
    },
  },
  'artifact-summary': {
    responses: {
      '/api/workflows': [{ ...reviewWorkflow, trigger_type: 'Manual', step_count: 1 }],
      '/api/workflows/review': { ...reviewWorkflow, steps: [{
        ...reviewWorkflow.steps[0], step_type: { type: 'PublishPageData' }, name: 'Publier le guide',
        page_publish: { page_id: 'guide', writes: [{ dataset: 'lectures', operation: 'replace', value_from: 'trigger' }] },
      }] },
      '/api/workflows/review/runs': [publication],
      '/api/workflows/review/runs/count': 1,
      '/api/workflows/review/runs/preview': publication,
    },
    ready: async page => {
      await page.getByText('Succès', { exact: true }).first().click({ timeout: 5000 });
      await page.locator('.wf-step-result-btn').first().click({ timeout: 5000 });
      const output = page.locator('.wf-step-result[data-expanded="true"]').first();
      await output.waitFor({ timeout: 5000 });
      await output.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
  default: { responses: {} },
  'project-refusal': {
    responses: {
      '/api/agents': [{ agent_type: 'Codex', name: 'Codex', installed: true, enabled: true, runtime_available: true }],
    },
    ready: async page => {
      await page.route('**/api/projects/bootstrap', route => route.fulfill({ status: 422, json: {
        success: false, error: 'Invalid project name', error_code: 'project_name_invalid',
      } }));
      await page.locator('[data-tour-id="new-project-btn"]').click({ timeout: 5000 });
      await page.getByPlaceholder('my-awesome-project').fill('---');
      await page.locator('.dash-field-textarea').fill('Un guide pour notre équipe.');
      await page.locator('.dash-submit-btn').click({ timeout: 5000 });
      await page.getByText(/Ce nom ne donne aucun nom de dossier/).first().waitFor({ timeout: 5000 });
    },
  },
  'json-preview': {
    responses: {
      '/api/workflows': [{ ...reviewWorkflow, trigger_type: 'Manual', step_count: 1 }],
      '/api/workflows/review': { ...reviewWorkflow, steps: [{
        ...reviewWorkflow.steps[0], step_type: { type: 'JsonData' }, name: 'Préparer le guide',
      }] },
      '/api/workflows/review/runs': [jsonRun],
      '/api/workflows/review/runs/count': 1,
      '/api/workflows/review/runs/preview': jsonRun,
    },
    ready: async page => {
      await page.getByText('Succès', { exact: true }).first().click({ timeout: 5000 });
      const summary = page.getByText('Données JSON (1 objet, 1 champ)').first();
      await summary.waitFor({ timeout: 5000 });
      await summary.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
  'scan-incomplete': {
    responses: {
      '/api/mcps': {
        servers: [{ id: 'guide', name: 'Guide', description: 'Documentation',
          transport: { Stdio: { command: 'guide', args: [] } }, source: 'Registry' }],
        configs: [{
          id: 'guide', server_id: 'guide', server_name: 'Guide', label: 'Guide',
          env_keys: [], env_masked: [], args_override: null, is_global: false,
          include_general: true, project_ids: [], project_names: [], secrets_broken: false,
          host_sync: 'None', pinned: false, preferred_interface: 'mcp', interfaces: ['mcp'],
          effective_kind: 'mcp', effective_preferred_interface: 'mcp', credential_source: 'stored',
          last_probes: [], token_probe: false,
        }],
        customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [],
        security: [{ config_id: 'guide', report: {
          state: 'unscanned', findings: [], complete: false,
          incomplete_reasons: ['tools/list was not read completely: no answer in time'],
          incomplete_codes: [{ code: 'tools_list_incomplete', params: { detail: 'no answer in time' } }],
        } }],
      },
    },
    ready: async page => {
      await page.getByRole('button', { name: 'Guide — Voir les détails' }).first().click({ timeout: 5000 });
      const reason = page.getByTestId('scan-incomplete-reason');
      if (!(await reason.isVisible())) await page.getByText('État', { exact: true }).last().click({ timeout: 5000 });
      await reason.waitFor({ timeout: 5000 });
      await reason.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
  'missing-bridge': {
    responses: {
      '/api/mcps': {
        servers: [], configs: [], customized_contexts: [], incompatibilities: [],
        incomplete_configs: [], access_policies: [], security: [], internal_bridge_missing: true,
      },
    },
  },
  'quota-room': {
    responses: {
      '/api/workflows': [{ ...reviewWorkflow, trigger_type: 'Manual', step_count: 1 }],
      '/api/workflows/review': reviewWorkflow,
      '/api/workflows/review/runs': [reviewRun],
      '/api/workflows/review/runs/count': 1,
      '/api/workflows/review/runs/paused': reviewRun,
      '/api/workflow-runs/paused/quota-agent': {
        current: 'ClaudeCode', requires_room: true, requires_claude: false, requires_tools: false, requires_http: false,
      },
      '/api/agents': ['ClaudeCode', 'Codex', 'OpenCode'].map(agent_type => ({
        name: agent_type, agent_type, installed: true, enabled: true, runtime_available: true,
      })),
      '/api/config/agent-fallback': {
        chains: [{ agent: 'ClaudeCode', mode: 'standard', links: [{ agent: 'OpenCode' }] }],
      },
    },
    ready: async page => {
      const picker = page.getByTestId('quota-agent-switch');
      await picker.waitFor({ state: 'visible', timeout: 5000 });
      await picker.evaluate(node => node.scrollIntoView({ block: 'center' }));
    },
  },
  'pending-cli-reply': {
    responses: {
      '/api/discussions': [reviewRoom],
      '/api/discussions/review': reviewRoom,
      '/api/discussions/review/poll': { revision: 'v1', detail: reviewRoom },
      '/api/discussions/review/context-files': [],
      '/api/discussions/running': [],
      '/api/discussions/review/participants': [{
        id: 2, agent_type: 'ClaudeCode', session_id: 'reviewer', role: 'agent', status: 'active',
        wake_mode: 'external_poll', read_live: false, presence_state: 'dormant',
        pending_without_wait: true, last_seen: stamp, cli_ordinal: 1,
      }],
    },
    ready: async page => {
      await page.locator('.disc-participant-chip').first().click({ timeout: 5000 });
      await page.locator('.disc-participant-details').waitFor({ state: 'visible', timeout: 5000 });
    },
  },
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
