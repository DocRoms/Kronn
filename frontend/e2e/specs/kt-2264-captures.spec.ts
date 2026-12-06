/**
 * KT-2264 — captures of the plan panel's task execution card with a long title,
 * the rate-limit wait line and a pending recovery, light and dark, at 1440 px
 * and 400 px. Opt-in: it only runs when `CAPTURE_DIR` is set, so it never
 * weighs on CI.
 *
 *   CAPTURE_PHASE=after  CAPTURE_DIR=../.kronn/captures/kt-2264 pnpm exec playwright test e2e/specs/kt-2264-captures.spec.ts
 *   CAPTURE_PHASE=before ...same, with the base commit's DiscussionPlanPanel.css
 *
 * Keep `CAPTURE_DIR` outside `test-results/` (Playwright empties it at start)
 * and git-ignored (`.kronn/` is), so the captures never reach the branch.
 *
 * The whole API is mocked, so no backend is needed. Each capture also records
 * the widths it shows, so the overflow is measured, not only seen.
 */
import { test, expect } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'node:fs';

test.skip(!process.env.CAPTURE_DIR, 'captures run on demand (set CAPTURE_DIR)');

const PHASE = process.env.CAPTURE_PHASE ?? 'after';
const OUT = process.env.CAPTURE_DIR ?? '../.kronn/captures/kt-2264';

const ok = (data: unknown) => JSON.stringify({ success: true, data, error: null });
const STAMP = '2026-12-05T10:00:00Z';
const TITLE = 'Envoyer un reçu PDF par e-mail après chaque paiement réussi, avec le détail de la TVA par pays';
const restart = new Date(Date.now() + 42 * 60_000).toISOString();

const task = {
  id: 'task-1', reference: 'KT-1', parent_id: null, parent_reference: null, parent_title: null,
  title: TITLE, status: 'in_progress', priority: 'normal', rank: 1024,
  completed_subtasks: 0, total_subtasks: 0, project_ids: [], discussion_ids: ['disc-1'], tags: [],
  blocker_count: 0, assignees: [], pinned: false, created_at: STAMP, updated_at: STAMP,
};
const dod = [
  { id: 'dod-1', sentence: 'Le reçu PDF part par e-mail dans la minute qui suit un paiement réussi', completed: true, position: 0, verification: 'worker' },
  { id: 'dod-2', sentence: 'Le reçu détaille la TVA du pays de facturation', completed: false, position: 1, verification: 'worker' },
];
const plan = {
  discussion_id: 'disc-1', primary_objective: task,
  active: [{ placement: 'active', is_primary: true, position: 0, task, active_blockers: [], actionable: false }],
  later: [], completed_active: 0, total_active: 1,
  stats: { ready: 0, blocked: 0, in_progress: 1, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
};
const taskDetail = {
  ...task, subtasks: [], description: '', blocked_reason: null, definition_of_done: dod,
  links: [], blockers: [], blocking: [], events: [],
};
const discussion = {
  id: 'disc-1', project_id: null, title: 'Reçus de paiement', agent: 'ClaudeCode', language: 'fr',
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0, pending_question_count: 0,
  archived: false, pinned: false, pin_first_message: false, tier: 'default', summary_strategy: 'Auto',
  introspection_call_count: 0, workspace_mode: 'Direct', created_at: STAMP, updated_at: STAMP, awaiting_agent: false,
};
const execution = {
  lineage: {
    execution: {
      id: 'exec-1', status: 'Queued', attempt_no: 1, review_rounds: 0, max_review_rounds: 5,
      worker_agent_type: 'ClaudeCode', worker_model: null, interrupted_from_status: null,
      child_branch: 'kronn/task/kt-1-envoyer-un-recu-pdf', base_sha: 'd9bd0286915d950d68b615729aa702723db5cdca',
    },
    task_reference: 'KT-1', task_title: TITLE, parent_discussion_id: 'disc-1', sub_discussion_id: 'disc-2',
    workspace_canonical_path: '/Users/demo/Repositories/acme-blog/.kronn/worktrees/task-kt-1-envoyer-un-recu-pdf',
  },
  target_branch: 'main', definition_of_done: dod, attempts: [], validation_runs: [],
  progress: { phase: 'queued', reason: `rate_limit_wait: redispatch at ${restart}`, warming_steps: [], warming_total_ms: null },
  recovery: { pending: true, recovery_reason: 'rate_limit_wait: the provider announced a reset; the worker resumes on the same agent at the restart above' },
  usage: {
    duration_ms: 1_260_000, in_app_tokens: 0, in_app_messages: 0, in_app_breakdown: null, in_app_cost_unknown_reasons: [],
    in_app_cost_usd: null, in_app_cost_is_partial: false, cli_traffic_tokens: 812_000, cli_billable_tokens: 96_400,
    cli_sessions: 1, cli_sessions_measured: 1, cli_sessions_unmeasured: 0,
  },
};

for (const width of [1440, 400] as const) {
  for (const theme of ['light', 'dark'] as const) {
    test(`capture ${PHASE} ${theme} ${width}`, async ({ page }) => {
      test.setTimeout(120_000);
      await page.setViewportSize({ width, height: 900 });
      await page.addInitScript(name => {
        localStorage.setItem('kronn:tour-completed', 'true');
        localStorage.setItem('kronn:theme', name);
        sessionStorage.setItem('kronn:plan-orchestration:disc-1', JSON.stringify({ selectedTaskId: 'task-1', viewMode: 'focus' }));
      }, theme);
      await page.routeWebSocket(/\/api\/ws/, () => { /* offline */ });

      const json = (data: unknown) => ({ status: 200, contentType: 'application/json', body: ok(data) });
      // Everything unknown is an empty success; specifics are registered after (they win).
      await page.route('**/api/**', route => route.fulfill(json([])));
      await page.route('**/api/setup/status', route => route.fulfill(json({ is_first_run: false, current_step: 'Complete', agents_detected: [], scan_paths_set: true, repos_detected: [], default_scan_path: null })));
      await page.route('**/api/config/ui-language', route => route.fulfill(json('fr')));
      await page.route('**/api/ui-preferences', route => route.fulfill(json({})));
      await page.route('**/api/version/check', route => route.fulfill(json({ current: '0.15.4', latest: null, up_to_date: true, release_url: null })));
      await page.route('**/api/health', route => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true, in_docker: false, version: '0.15.4' }) }));
      await page.route('**/api/trust/**', route => route.fulfill(json(null)));
      await page.route('**/api/activity', route => route.fulfill(json({ rows: [], stall_after_secs: 900, generated_at: STAMP, unavailable_sources: [] })));
      await page.route('**/api/discussions', route => route.fulfill(json([discussion])));
      await page.route(/\/api\/discussions\/disc-1(\?.*)?$/, route => route.fulfill(json(discussion)));
      await page.route(/\/api\/discussions\/disc-1\/poll(\?.*)?$/, route => route.fulfill(json({ revision: 'r1', detail: discussion })));
      await page.route('**/api/discussions/disc-1/questions', route => route.fulfill(json({ questions: [], pending_count: 0 })));
      await page.route('**/api/discussions/disc-1/important**', route => route.fulfill(json({ items: [], total: 0, total_all: 0 })));
      await page.route('**/api/discussions/disc-1/plan', route => route.fulfill(json(plan)));
      await page.route('**/api/planning/tasks/task-1', route => route.fulfill(json(taskDetail)));
      await page.route('**/api/planning/proposals**', route => route.fulfill(json({ proposals: [], pending_proposal_count: 0, pending_item_count: 0 })));
      await page.route('**/api/orchestration/discussions/disc-1/campaign', route => route.fulfill(json(null)));
      await page.route('**/api/orchestration/discussion-links', route => route.fulfill(json([{
        execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
        task_title: TITLE, parent_discussion_id: 'disc-1', sub_discussion_id: 'disc-2', status: 'Queued',
      }])));
      await page.route('**/api/orchestration/executions/exec-1', route => route.fulfill(json(execution)));

      await page.goto('/discussions/disc-1');
      await page.waitForTimeout(1500);
      // At 400 px the room list covers the room until a discussion is picked.
      const heading = page.getByRole('heading', { name: discussion.title });
      await page.waitForTimeout(1000);
      if (!(await heading.isVisible())) await page.getByText(discussion.title).first().click();
      // What a plan card's « open the plan » does, once the room is the active one.
      await expect(heading).toBeVisible({ timeout: 15_000 });
      await page.waitForTimeout(500);
      await page.evaluate(() => window.dispatchEvent(new CustomEvent('kronn:open-discussion-plan', { detail: { discussionId: 'disc-1' } })));
      const card = page.getByTestId('orch-exec-card');
      await expect(card).toBeVisible({ timeout: 15_000 });
      await expect(page.getByTestId('orch-exec-rate-limit-wait')).toBeVisible();
      await page.waitForTimeout(400);

      const widths = await page.evaluate(() => {
        const box = (selector: string) => {
          const el = document.querySelector<HTMLElement>(selector);
          return el ? { client: el.clientWidth, scroll: el.scrollWidth } : null;
        };
        const title = document.querySelector<HTMLElement>('.orch-exec-task');
        return {
          card: box('.orch-exec'),
          detail: box('.plan-detail'),
          rateLimit: box('[data-testid="orch-exec-rate-limit-wait"]'),
          recovery: box('[data-testid="orch-exec-recovery"]'),
          titleEllipsed: title ? title.scrollWidth > title.clientWidth : null,
        };
      });
      mkdirSync(OUT, { recursive: true });
      writeFileSync(`${OUT}/${PHASE}-${theme}-${width}.json`, JSON.stringify(widths, null, 2));

      const detail = page.locator('.plan-detail');
      await page.getByTestId('orch-exec-rate-limit-wait').evaluate(el => el.scrollIntoView({ block: 'center' }));
      await page.waitForTimeout(200);
      await page.screenshot({ path: `${OUT}/${PHASE}-${theme}-${width}-page.png` });
      await detail.screenshot({ path: `${OUT}/${PHASE}-${theme}-${width}-detail.png` });
      // The whole card in one image: a taller viewport and no height cap on the
      // pane. The width — what this capture is about — stays the same.
      await page.setViewportSize({ width, height: 2400 });
      await page.addStyleTag({ content: '.plan-detail { max-height: none !important; }' });
      await page.waitForTimeout(300);
      await card.scrollIntoViewIfNeeded();
      await card.screenshot({ path: `${OUT}/${PHASE}-${theme}-${width}-card.png` });
    });
  }
}
