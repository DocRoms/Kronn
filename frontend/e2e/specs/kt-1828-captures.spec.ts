/** Opt-in visual check for #1143. All API traffic is local to this fixture. */
import { expect, test } from '@playwright/test';
import type { ActivityRow } from '../../src/types/generated';

const out = process.env.CAPTURE_DIR;
test.skip(!out, 'Set CAPTURE_DIR to capture the bell');

const iso = (minutes: number) => new Date(Date.now() + minutes * 60_000).toISOString();
const paused = {
  compartment: 'running', state: 'paused', stalled: false, started_at: iso(-10),
} as const;
const rows: ActivityRow[] = [
  {
    ...paused, id: 'w1', source: 'workflow_runs', type: 'workflow_run', title: 'Release notes',
    detail: 'Draft summary', wake_at: iso(35),
    quota: { provider: 'Claude Code', model: 'Sonnet', reset_at: iso(30), rechecking: false },
    actions: [{ id: 'resume_workflow_run', kind: 'resume_now', args: { run_id: 'w1' } }],
  },
  {
    ...paused, id: 'w2', source: 'workflow_runs', type: 'workflow_run', title: 'Nightly review',
    detail: 'Sub-workflow · Check regressions',
    quota: { provider: 'Codex', model: 'GPT-5', rechecking: true },
    actions: [{ id: 'resume_workflow_run', kind: 'resume_now', args: { run_id: 'w2' } }],
  },
  {
    ...paused, id: 'j', source: 'agent_dispatch_jobs', type: 'agent_turn', title: 'Mobile redesign',
    quota: { provider: 'Gemini CLI', model: 'Gemini Pro', rechecking: false },
    actions: [{ id: 'resume_agent_turn', kind: 'resume', args: { discussion_id: 'd', dispatch_id: 'j' } }],
  },
  {
    ...paused, id: 'e', source: 'task_executions', type: 'task_worker', title: 'KT-1828 · Activity panel',
    quota: { provider: 'Codex', model: 'GPT-5', reset_at: iso(40), rechecking: false }, wake_at: iso(40),
    actions: [{ id: 'resume_worker', kind: 'resume_now', args: { execution_id: 'e', dispatch_id: 'k' } }],
  },
  {
    ...paused, id: 'a', source: 'audit_tracker', type: 'audit', title: 'Kronn', detail: 'architecture.md',
    quota: { provider: 'Claude Code', model: 'Opus', reset_at: iso(60), rechecking: false },
    actions: [{ id: 'resume_audit', kind: 'resume', args: { project_id: 'p', run_id: 'a', agent: 'ClaudeCode' } }],
  },
];

for (const [name, theme, lang, width] of [
  ['light', 'light', 'en', 1440], ['dark', 'dark', 'en', 1440], ['fr-phone', 'dark', 'fr', 400],
] as const) {
  test('quota pauses: ' + name, async ({ page }) => {
    await page.setViewportSize({ width, height: 1280 });
    await page.addInitScript(({ theme, lang }) => {
      localStorage.setItem('kronn:tour-completed', 'true');
      localStorage.setItem('kronn:theme', theme);
      localStorage.setItem('kronn:ui-language', lang);
    }, { theme, lang });
    await page.routeWebSocket(/\/api\/ws/, () => undefined);
    const fixtures = new Map<string, unknown>([
      ['/api/setup/status', { is_first_run: false, current_step: 'Complete', agents_detected: [], scan_paths_set: true, repos_detected: [] }],
      ['/api/config/ui-language', lang],
      ['/api/ui-preferences', {}],
      ['/api/mcps', { servers: [], incompatibilities: [], configs: [] }],
      ['/api/activity', { rows, stall_after_secs: 900, generated_at: iso(0), unavailable_sources: [] }],
    ]);
    await page.route('**/api/**', route => {
      const path = new URL(route.request().url()).pathname;
      return route.fulfill({ json: path === '/api/health' ? { ok: true, in_docker: false }
        : { success: true, data: fixtures.get(path) ?? [], error: null } });
    });
    await page.goto('/');
    await page.getByTestId('activity-bell').click();
    await expect(page.getByTestId('activity-quota')).toHaveCount(rows.length);
    await expect(page.getByTestId('activity-wake').last()).toBeInViewport();
    await page.screenshot({ path: out + '/kt-1828-' + name + '.png', animations: 'disabled' });
  });
}
