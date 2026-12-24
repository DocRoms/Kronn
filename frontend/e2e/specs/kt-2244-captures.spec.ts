/**
 * KT-2244 — captures of the warm-up steps of the plan panel's task execution
 * card, with the build output relocation row: a typical seed clone (449 files,
 * 0 units), the singular forms (1 file, 1 unit), a check that found nothing
 * (0 / 0: the row stays, with its time), the Spanish label, a lane not
 * checked, one whose relocation a full disk stopped part-way (not all
 * relocated), one whose outputs were removed and
 * one whose warm marker was (never shown as relocated; the reason is worded in
 * the reader's language, the backend's English note is the tooltip), the zh
 * full-width punctuation, and an execution journalled before the relocation
 * existed (no row). Light and dark, at 1440 px and 400 px. Opt-in: it only
 * runs when `CAPTURE_DIR` is set, so it never weighs on CI.
 *
 *   CAPTURE_DIR=../.kronn/captures/kt-2244 pnpm exec playwright test e2e/specs/kt-2244-captures.spec.ts
 *
 * Keep `CAPTURE_DIR` outside `test-results/` (Playwright empties it at start)
 * and git-ignored (`.kronn/` is), so the captures never reach the branch.
 *
 * The whole API is mocked, so no backend is needed.
 */
import { test, expect } from '@playwright/test';
import { mkdirSync } from 'node:fs';

test.skip(!process.env.CAPTURE_DIR, 'captures run on demand (set CAPTURE_DIR)');

const OUT = process.env.CAPTURE_DIR ?? '../.kronn/captures/kt-2244';

const ok = (data: unknown) => JSON.stringify({ success: true, data, error: null });
const STAMP = '2026-12-06T10:00:00Z';
const TITLE = 'Envoyer un reçu PDF par e-mail après chaque paiement réussi';

type Relocation = {
  files: number;
  dropped_units: number;
  status: 'relocated' | 'nothing_to_do' | 'not_checked' | 'left_as_is' | 'removed' | 'invalidated';
  reason?: 'build_running' | 'unreadable' | 'outside_layout' | 'given_up' | 'cancelled'
    | 'out_of_space' | 'over_budget' | 'relocation_failed';
  note?: string;
} | null;
type Scenario = { name: string; language: 'fr' | 'es' | 'zh'; relocation: Relocation | 'absent' };

const relocated = (files: number, dropped_units: number): Relocation => ({
  files, dropped_units, status: files || dropped_units ? 'relocated' : 'nothing_to_do',
});

// KT-2244 round 5 — each status a warm-up's check can come to, its reason in
// the reader's language, and the zh locale's full-width punctuation.
const SCENARIOS: Scenario[] = [
  { name: 'typical', language: 'fr', relocation: relocated(449, 0) },
  { name: 'singular', language: 'fr', relocation: relocated(1, 1) },
  { name: 'empty', language: 'fr', relocation: relocated(0, 0) },
  { name: 'es', language: 'es', relocation: relocated(449, 0) },
  {
    name: 'not-checked', language: 'fr',
    relocation: {
      files: 0, dropped_units: 0, status: 'not_checked', reason: 'build_running',
      note: 'a build holds the lane target: its outputs are not checked this time',
    },
  },
  {
    name: 'left-as-is', language: 'fr',
    relocation: {
      files: 212, dropped_units: 0, status: 'left_as_is', reason: 'out_of_space',
      note: 'its build outputs cannot be relocated (No space left on device (os error 28)): relocated as far as it got (212 files, 0 units dropped); the next warm-up checks the rest',
    },
  },
  {
    name: 'removed', language: 'fr',
    relocation: {
      files: 449, dropped_units: 0, status: 'removed', reason: 'relocation_failed',
      note: "the lane target's debug/ names another target, and its build outputs cannot be relocated (Permission denied (os error 13)): removed",
    },
  },
  {
    name: 'invalidated', language: 'fr',
    relocation: {
      files: 449, dropped_units: 0, status: 'invalidated', reason: 'relocation_failed',
      note: "the lane target's debug/ names another target, and its build outputs cannot be relocated (Permission denied (os error 13)); it cannot be moved aside (Operation not permitted (os error 1)): its warm marker is removed, so its first build runs",
    },
  },
  {
    name: 'zh-not-checked', language: 'zh',
    relocation: { files: 0, dropped_units: 0, status: 'not_checked', reason: 'given_up' },
  },
  { name: 'zh', language: 'zh', relocation: relocated(449, 1) },
  { name: 'before-relocation', language: 'fr', relocation: 'absent' },
];

const task = {
  id: 'task-1', reference: 'KT-1', parent_id: null, parent_reference: null, parent_title: null,
  title: TITLE, status: 'in_progress', priority: 'normal', rank: 1024,
  completed_subtasks: 0, total_subtasks: 0, project_ids: [], discussion_ids: ['disc-1'], tags: [],
  blocker_count: 0, assignees: [], pinned: false, created_at: STAMP, updated_at: STAMP,
};
const dod = [
  { id: 'dod-1', sentence: 'Le reçu PDF part par e-mail dans la minute qui suit un paiement réussi', completed: false, position: 0, verification: 'worker' },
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
const discussion = (language: string) => ({
  id: 'disc-1', project_id: null, title: 'Reçus de paiement', agent: 'ClaudeCode', language,
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0, pending_question_count: 0,
  archived: false, pinned: false, pin_first_message: false, tier: 'default', summary_strategy: 'Auto',
  introspection_call_count: 0, workspace_mode: 'Direct', created_at: STAMP, updated_at: STAMP, awaiting_agent: false,
});

/** The warm-up steps as the API returns them, in run order. */
function warmingSteps(relocation: Scenario['relocation']) {
  const steps: Array<Record<string, unknown>> = [
    { step: 'worktree_creation', duration_ms: 850 },
    { step: 'seed_clone', duration_ms: relocation === 'absent' ? 14_200 : 12_400 },
  ];
  if (relocation !== 'absent') {
    steps.push({ step: 'output_relocation', duration_ms: relocation?.files ? 1_800 : 1_200, relocation });
  }
  steps.push({ step: 'first_build', duration_ms: 408_000 });
  return steps;
}

const execution = (relocation: Scenario['relocation']) => ({
  lineage: {
    execution: {
      id: 'exec-1', status: 'Working', attempt_no: 1, review_rounds: 0, max_review_rounds: 5,
      worker_agent_type: 'ClaudeCode', worker_model: null, interrupted_from_status: null,
      child_branch: 'kronn/task/kt-1-envoyer-un-recu-pdf', base_sha: 'd9bd0286915d950d68b615729aa702723db5cdca',
    },
    task_reference: 'KT-1', task_title: TITLE, parent_discussion_id: 'disc-1', sub_discussion_id: 'disc-2',
    workspace_canonical_path: '/Users/demo/Repositories/acme-blog/.kronn/worktrees/task-kt-1-envoyer-un-recu-pdf',
  },
  target_branch: 'main', definition_of_done: dod, attempts: [], validation_runs: [],
  progress: { phase: 'tool_activity', reason: null, warming_steps: warmingSteps(relocation), warming_total_ms: 440_000 },
  recovery: null,
  usage: {
    duration_ms: 1_260_000, in_app_tokens: 0, in_app_messages: 0, in_app_breakdown: null, in_app_cost_unknown_reasons: [],
    in_app_cost_usd: null, in_app_cost_is_partial: false, cli_traffic_tokens: 812_000, cli_billable_tokens: 96_400,
    cli_sessions: 1, cli_sessions_measured: 1, cli_sessions_unmeasured: 0,
  },
});

for (const scenario of SCENARIOS) {
  for (const width of [1440, 400] as const) {
    for (const theme of ['light', 'dark'] as const) {
      test(`capture ${scenario.name} ${theme} ${width}`, async ({ page }) => {
        test.setTimeout(120_000);
        const room = discussion(scenario.language);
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
        await page.route('**/api/config/ui-language', route => route.fulfill(json(scenario.language)));
        await page.route('**/api/ui-preferences', route => route.fulfill(json({})));
        await page.route('**/api/version/check', route => route.fulfill(json({ current: '0.15.4', latest: null, up_to_date: true, release_url: null })));
        await page.route('**/api/health', route => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ ok: true, in_docker: false, version: '0.15.4' }) }));
        await page.route('**/api/trust/**', route => route.fulfill(json(null)));
        await page.route('**/api/activity', route => route.fulfill(json({ rows: [], stall_after_secs: 900, generated_at: STAMP, unavailable_sources: [] })));
        await page.route('**/api/discussions', route => route.fulfill(json([room])));
        await page.route(/\/api\/discussions\/disc-1(\?.*)?$/, route => route.fulfill(json(room)));
        await page.route(/\/api\/discussions\/disc-1\/poll(\?.*)?$/, route => route.fulfill(json({ revision: 'r1', detail: room })));
        await page.route('**/api/discussions/disc-1/questions', route => route.fulfill(json({ questions: [], pending_count: 0 })));
        await page.route('**/api/discussions/disc-1/important**', route => route.fulfill(json({ items: [], total: 0, total_all: 0 })));
        await page.route('**/api/discussions/disc-1/plan', route => route.fulfill(json(plan)));
        await page.route('**/api/planning/tasks/task-1', route => route.fulfill(json(taskDetail)));
        await page.route('**/api/planning/proposals**', route => route.fulfill(json({ proposals: [], pending_proposal_count: 0, pending_item_count: 0 })));
        await page.route('**/api/orchestration/discussions/disc-1/campaigns', route => route.fulfill(json({ tasks: [], campaigns: [] })));
        await page.route('**/api/orchestration/discussion-links', route => route.fulfill(json([{
          execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
          task_title: TITLE, parent_discussion_id: 'disc-1', sub_discussion_id: 'disc-2', status: 'Working',
        }])));
        await page.route('**/api/orchestration/executions/exec-1', route => route.fulfill(json(execution(scenario.relocation))));

        await page.goto('/discussions/disc-1');
        await page.waitForTimeout(1500);
        // Below 768 px the room list is a sheet that starts open over the room,
        // and the side panels wait while it is (DiscussionsPage: `isMobile &&
        // sidebarOpen`): the room heading is in the page behind it, so pick the
        // room from the list, as a reader does.
        const heading = page.getByRole('heading', { name: room.title });
        const listed = page.locator('.disc-sidebar [data-row-id="disc-1"] .collection-row-open').first();
        await page.waitForTimeout(1000);
        if (await listed.isVisible()) await listed.click();
        await expect(page.locator('.disc-sidebar')).toHaveCount(width < 768 ? 0 : 1, { timeout: 15_000 });
        await expect(heading).toBeVisible({ timeout: 15_000 });
        await page.waitForTimeout(500);
        // What a plan card's « open the plan » does, sent again until the room
        // listens for it (at 400 px it may still be mounting).
        const warming = page.getByTestId('orch-exec-warming');
        await expect(async () => {
          await page.evaluate(() => window.dispatchEvent(new CustomEvent('kronn:open-discussion-plan', { detail: { discussionId: 'disc-1' } })));
          await expect(warming).toBeVisible({ timeout: 3_000 });
        }).toPass({ timeout: 30_000 });
        const row = page.getByTestId('orch-exec-warming-output_relocation');
        if (scenario.relocation === 'absent') await expect(row).toHaveCount(0);
        else await expect(row).toBeVisible();
        await page.waitForTimeout(300);

        mkdirSync(OUT, { recursive: true });
        const base = `${OUT}/${scenario.name}-${theme}-${width}`;
        // The steps in one image: a taller viewport and no height cap on the pane.
        await page.setViewportSize({ width, height: 2400 });
        await page.addStyleTag({ content: '.plan-detail { max-height: none !important; }' });
        await page.waitForTimeout(300);
        await warming.scrollIntoViewIfNeeded();
        await warming.screenshot({ path: `${base}-warming.png` });
        await page.getByTestId('orch-exec-card').screenshot({ path: `${base}-card.png` });
      });
    }
  }
}
