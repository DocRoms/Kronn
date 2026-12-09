/**
 * KT-2115 — captures of the principal room's worker-end notices, light and
 * dark, at 1440 px and 400 px. Opt-in: it only runs when `CAPTURE_DIR` is set,
 * so it never weighs on CI.
 *
 *   CAPTURE_DIR=../.kronn/captures/kt-2115 pnpm exec playwright test e2e/specs/kt-2115-captures.spec.ts
 *
 * Keep `CAPTURE_DIR` outside `test-results/` (Playwright empties it at start)
 * and git-ignored (`.kronn/` is), so the captures never reach the branch.
 *
 * The whole API is mocked, so no backend is needed. One room per state:
 *   1-open      an open undelivered notice, its « Cause : » right under the title
 *   2-twice     two ends in a row: the first folded, the second « ne le reprenez plus »
 *   3-review    a notice folded by the review request that followed it
 *   4-variants  the stopped and the timed-out notices, both open
 *   5-resumed   a notice folded because its execution was resumed (read from the
 *               execution links: the resume is posted in the worker's room only)
 *   6-marker    orchestration messages hidden, the marker expanded on a settled
 *               notice's preview
 */
import { test, expect, type Page } from '@playwright/test';
import { mkdirSync } from 'node:fs';

test.skip(!process.env.CAPTURE_DIR, 'captures run on demand (set CAPTURE_DIR)');

const OUT = process.env.CAPTURE_DIR ?? '../.kronn/captures/kt-2115';

const ok = (data: unknown) => JSON.stringify({ success: true, data, error: null });
const STAMP = '2026-12-06T09:00:00Z';
const at = (minute: number) => `2026-12-06T09:${String(minute).padStart(2, '0')}:00Z`;

const REFUSAL = "nothing to review: «the SMTP stub refuses the PDF attachment; I could not get past it» (the worker's reason). HEAD is still the execution's base `d9bd028` and none of the 2 Definition of Done items is met: recorded as a hand-back, not a delivery. The worker's evidence per item: 1. not met: «no mail leaves the stub: 550 attachment refused»; 2. not met, no evidence given.";
const ids = (job: string, exec: string) =>
  `(dispatch \`${job}\`, tâche \`task-1\`). L'exécution \`${exec}\` est maintenant \`Interrupted\` au lieu de rester faussement \`Working\`.`;
const undelivered = (job: string, exec: string, cause: string) =>
  `**Worker terminé sans livraison durable**\n\nCause : la livraison du worker a été refusée — ${cause}\n\nLe worker s'est terminé sans appel valide à \`task_exec_deliver\` ${ids(job, exec)} Relisez le bilan du worker dans la sous-discussion, puis reprenez l'exécution une fois (\`task_exec_resume\`, le worktree est conservé), ou réaffectez-la / annulez-la explicitement.`;
const secondEnd = (job: string, exec: string) =>
  `**Worker terminé sans livraison durable**\n\nCause : la livraison du worker a été refusée — ${REFUSAL}\n\nLe worker s'est terminé sans appel valide à \`task_exec_deliver\` ${ids(job, exec)} Ce worker a fini 2 fois de suite sans livrer depuis sa dernière livraison ou réaffectation : ne le reprenez plus. Réaffectez l'exécution (\`task_exec_reassign\`, dont le champ \`reason\` dit au nouveau worker ce qui a bloqué) ou annulez-la (\`task_exec_cancel\`).`;
const stopped = (job: string, exec: string) =>
  `**Worker arrêté sans livraison durable**\n\nLe worker a été arrêté avant tout appel valide à \`task_exec_deliver\` ${ids(job, exec)} Reprenez l'exécution une fois (\`task_exec_resume\`, le worktree est conservé), réaffectez-la (\`task_exec_reassign\`) ou annulez-la (\`task_exec_cancel\`).`;
const timedOut = (job: string, exec: string) =>
  `**Worker arrêté par la limite de temps, sans livraison**\n\nKronn a arrêté le dispatch \`${job}\` de la tâche \`task-1\` après 240 min : il a atteint la durée maximale d'une exécution agent (240 min, Config > Serveur). Le worker n'a déclaré aucun échec et n'avait pas encore livré. L'exécution \`${exec}\` est maintenant \`Interrupted\`. Son travail non commité a été gardé dans le commit WIP \`7c1e0aa\`. Reprenez-la (\`task_exec_resume\`) ou réaffectez-la (\`task_exec_reassign\`, dont le champ \`reason\` est lu par le worker) : le worker repart avec la limite de son agent (240 min s'il reste le même), donc indiquez-lui quelle commande longue ne pas relancer. Sinon annulez-la (\`task_exec_cancel\`).`;
const reviewRequest = (exec: string) =>
  `**Revue demandée — KT-1 : Envoyer un reçu PDF par e-mail**\n\nLe worker a livré son travail (HEAD \`5be20f4\`) dans la sous-discussion \`child-${exec}\` et soumis un DeliveryManifest. Décidez via \`task_exec_review\` :\n- \`approve\` — le travail est intégré (refusé si le HEAD a dérivé depuis la livraison — le manifeste épingle l'état exact revu) ;\n- \`request_changes\` — renvoyé au worker avec un \`comment\` actionnable.\n\nRésumé du worker : the receipt goes out through the queued mailer; the SMTP stub now accepts attachments.`;

const human = (id: string, minute: number, content: string) => ({
  id, role: 'User', channel: 'main', content, agent_type: null, timestamp: at(minute),
  tokens_used: 0, auth_mode: null, author_pseudo: 'Romu',
});
const notice = (id: string, minute: number, content: string) => ({
  id, role: 'User', channel: 'main', content, agent_type: null, timestamp: at(minute),
  tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration',
});

type Link = { exec: string; status: string; dispatch: string | null };
interface Room { id: string; title: string; hideOrchestration?: boolean; links: Link[]; messages: unknown[] }

const ROOMS: Room[] = [
  {
    id: '1-open', title: 'Reçus — notice ouverte',
    links: [{ exec: 'exec-1', status: 'Interrupted', dispatch: 'job-1' }],
    messages: [
      human('h-1', 0, 'Lance KT-1 sur un worker.'),
      notice('orch-worker-undelivered:exec-1:job-1', 1, undelivered('job-1', 'exec-1', REFUSAL)),
    ],
  },
  {
    id: '2-twice', title: 'Reçus — deux fins de suite',
    links: [{ exec: 'exec-1', status: 'Interrupted', dispatch: 'job-2' }],
    messages: [
      human('h-1', 0, 'Lance KT-1 sur un worker.'),
      notice('orch-worker-undelivered:exec-1:job-1', 1, undelivered('job-1', 'exec-1', REFUSAL)),
      notice('orch-worker-undelivered:exec-1:job-2', 2, secondEnd('job-2', 'exec-1')),
    ],
  },
  {
    id: '3-review', title: 'Reçus — repris puis livré',
    links: [{ exec: 'exec-1', status: 'AwaitingReview', dispatch: 'job-2' }],
    messages: [
      human('h-1', 0, 'Lance KT-1 sur un worker.'),
      notice('orch-worker-undelivered:exec-1:job-1', 1, undelivered('job-1', 'exec-1', REFUSAL)),
      notice('orch-review-request:exec-1:1', 2, reviewRequest('exec-1')),
    ],
  },
  {
    id: '4-variants', title: 'Reçus — arrêt et limite de temps',
    links: [
      { exec: 'exec-1', status: 'Interrupted', dispatch: 'job-1' },
      { exec: 'exec-2', status: 'Interrupted', dispatch: 'job-2' },
    ],
    messages: [
      human('h-1', 0, 'Lance KT-1 et KT-2.'),
      notice('orch-worker-stopped:exec-1:job-1', 1, stopped('job-1', 'exec-1')),
      notice('orch-worker-timed-out:exec-2:job-2', 2, timedOut('job-2', 'exec-2')),
    ],
  },
  {
    id: '5-resumed', title: 'Reçus — repris',
    links: [{ exec: 'exec-1', status: 'Working', dispatch: 'job-2' }],
    messages: [
      human('h-1', 0, 'Lance KT-1 sur un worker.'),
      notice('orch-worker-undelivered:exec-1:job-1', 1, undelivered('job-1', 'exec-1', REFUSAL)),
      human('h-2', 2, 'Repris : le stub SMTP accepte les pièces jointes maintenant.'),
    ],
  },
  {
    id: '6-marker', title: 'Reçus — marqueur déplié', hideOrchestration: true,
    links: [{ exec: 'exec-1', status: 'AwaitingReview', dispatch: 'job-2' }],
    messages: [
      human('h-1', 0, 'Lance KT-1 sur un worker.'),
      notice('orch-worker-undelivered:exec-1:job-1', 1, undelivered('job-1', 'exec-1', REFUSAL)),
      notice('orch-review-request:exec-1:1', 2, reviewRequest('exec-1')),
    ],
  },
];

const discussionOf = (room: Room, withMessages: boolean) => ({
  id: room.id, project_id: null, title: room.title, agent: 'ClaudeCode', language: 'fr',
  participants: ['ClaudeCode'], messages: withMessages ? room.messages : [],
  message_count: room.messages.length, non_system_message_count: room.messages.length, pending_question_count: 0,
  archived: false, pinned: false, pin_first_message: false, tier: 'default', summary_strategy: 'Auto',
  introspection_call_count: 0, workspace_mode: 'Direct', created_at: STAMP, updated_at: STAMP, awaiting_agent: false,
});

async function mockApi(page: Page, room: Room) {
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
  await page.route('**/api/discussions', route => route.fulfill(json([discussionOf(room, false)])));
  await page.route(new RegExp(`/api/discussions/${room.id}(\\?.*)?$`), route => route.fulfill(json(discussionOf(room, true))));
  await page.route(new RegExp(`/api/discussions/${room.id}/poll(\\?.*)?$`), route => route.fulfill(json({ revision: 'r1', detail: discussionOf(room, true) })));
  await page.route(`**/api/discussions/${room.id}/questions`, route => route.fulfill(json({ questions: [], pending_count: 0 })));
  await page.route(`**/api/discussions/${room.id}/important**`, route => route.fulfill(json({ items: [], total: 0, total_all: 0 })));
  await page.route(`**/api/discussions/${room.id}/plan`, route => route.fulfill(json({
    discussion_id: room.id, primary_objective: null, active: [], later: [], completed_active: 0, total_active: 0,
    stats: { ready: 0, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
  })));
  await page.route('**/api/planning/proposals**', route => route.fulfill(json({ proposals: [], pending_proposal_count: 0, pending_item_count: 0 })));
  await page.route(`**/api/orchestration/discussions/${room.id}/campaign`, route => route.fulfill(json(null)));
  // The review request's decision bar reads its execution (KT-2301): only the
  // lineage fields it reads.
  for (const link of room.links) {
    await page.route(`**/api/orchestration/executions/${link.exec}`, route => route.fulfill(json({
      lineage: {
        execution: { id: link.exec, status: link.status, interrupted_from_status: null },
        task_reference: 'KT-1', sub_discussion_id: `child-${link.exec}`,
      },
    })));
  }
  await page.route('**/api/orchestration/discussion-links', route => route.fulfill(json(room.links.map(link => ({
    execution_id: link.exec, orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
    task_title: 'Envoyer un reçu PDF par e-mail', parent_discussion_id: room.id, sub_discussion_id: `child-${link.exec}`,
    status: link.status, dispatch_job_id: link.dispatch,
  })))));
}

for (const width of [1440, 400] as const) {
  for (const theme of ['light', 'dark'] as const) {
    for (const room of ROOMS) {
      test(`capture ${room.id} ${theme} ${width}`, async ({ page }) => {
        test.setTimeout(120_000);
        await page.setViewportSize({ width, height: 900 });
        await page.addInitScript(({ name, hide }) => {
          localStorage.setItem('kronn:tour-completed', 'true');
          localStorage.setItem('kronn:theme', name);
          if (hide) localStorage.setItem('kronn:showOrchestrationMessages', 'false');
          else localStorage.removeItem('kronn:showOrchestrationMessages');
        }, { name: theme, hide: room.hideOrchestration === true });
        await page.routeWebSocket(/\/api\/ws/, () => { /* offline */ });
        await mockApi(page, room);

        await page.goto(`/discussions/${room.id}`);
        await page.waitForTimeout(1500);
        // At 400 px the room list opens over the room (KT-2320): pick the room in it.
        const drawer = page.locator('aside.collection-shell-sidebar[data-mobile="true"]');
        if (await drawer.isVisible()) {
          await drawer.getByText(room.title).first().click();
          await expect(drawer).toBeHidden();
        }
        const heading = page.getByRole('heading', { name: room.title });
        await expect(heading).toBeVisible({ timeout: 15_000 });
        // The execution links are polled: let the first answer land.
        await page.waitForTimeout(1200);

        if (room.hideOrchestration) {
          const marker = page.getByTestId('orchestration-fold-marker').first();
          await expect(marker).toBeVisible({ timeout: 15_000 });
          await marker.click();
          await expect(marker).toHaveAttribute('data-expanded', 'true');
          await page.waitForTimeout(300);
        }

        mkdirSync(OUT, { recursive: true });
        const list = page.locator('.disc-messages');
        await expect(list).toBeVisible();
        await page.screenshot({ path: `${OUT}/${room.id}-${theme}-${width}-page.png` });
        await list.screenshot({ path: `${OUT}/${room.id}-${theme}-${width}-messages.png` });
      });
    }
  }
}
