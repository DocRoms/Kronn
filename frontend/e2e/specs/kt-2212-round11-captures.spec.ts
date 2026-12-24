/**
 * KT-2212 rounds 11-12 — captures of the new refusals and of the stale states,
 * light and dark, at 1440 and 400 px, against a real sandbox backend
 * (scripts/e2e-sandbox-backend.sh). Opt-in: it runs only when CAPTURE_DIR and
 * CAPTURE_BACKEND are set. Write CAPTURE_DIR outside the repository (or under
 * a git-ignored folder): nothing here is meant to be committed.
 *
 *   CAPTURE_DIR=<dir> CAPTURE_BACKEND=http://127.0.0.1:<port> \
 *   CAPTURE_DB=<sandbox data dir>/kronn.db \
 *     pnpm exec playwright test e2e/specs/kt-2212-round11-captures.spec.ts
 *
 * Round 12: every screen drives the REAL controls and fails when an expected
 * element is missing (no injected markup, no best-effort step). The workflow
 * editor cases open a valid workflow seeded through the API in the real
 * wizard, change ONE field to the refused value, save, and capture the
 * wizard's own save error.
 *
 * A stale line (a command stored before round 10: `nice curl …`) cannot be
 * created through the API any more, so the seed rewrites one saved line in
 * the sandbox database with the `sqlite3` CLI: CAPTURE_DB is required.
 *
 * Screens:
 *   1. the Quick Exec form refusing `nice` + ["curl", …], then `TIMEOUT.exe`;
 *   2. the workflow editor refusing an Exec allowlist entry `nice`, an Exec
 *      command `timeout`, a setup command `nice` and an inline CollectApiData
 *      source `nice`;
 *   3. the room activation card of a stale agent-written line;
 *   4. the workflow page's panel: the stale Quick Exec with « edit the line »,
 *      left out of « Tout activer » (which counts the two activatable lines).
 */
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';

test.skip(!process.env.CAPTURE_DIR || !process.env.CAPTURE_BACKEND, 'captures run on demand');

const OUT = process.env.CAPTURE_DIR ?? '';
const BACKEND = process.env.CAPTURE_BACKEND ?? '';
const DB = process.env.CAPTURE_DB ?? '';

/** The wrapper refusal the save rules give, in any UI language. */
const WRAPPER_REFUSAL = /wrapper|launcher/i;

interface Seed {
  room: string;
  stale: string;
  waiting: string[];
  workflow: string;
  editor: Record<EditorCase, string>;
}

type EditorCase = 'allowlist-nice' | 'exec-timeout' | 'setup-nice' | 'source-nice';

async function call(request: APIRequestContext, method: string, path: string, data?: unknown, headers: Record<string, string> = {}) {
  const response = await request.fetch(`${BACKEND}/api${path}`, { method, data, headers });
  expect(response.ok(), `${method} ${path}`).toBeTruthy();
  const body = await response.json();
  expect(body.success, `${method} ${path}: ${body.error}`).toBeTruthy();
  return body.data;
}

/** A valid workflow the editor case opens and breaks on one field. */
const EDITOR_SEEDS: Record<EditorCase, object> = {
  'allowlist-nice': {
    exec_allowlist: ['date'],
    steps: [{ name: 'stamp', step_type: { type: 'Exec' }, exec_command: 'date', exec_args: ['-u'] }],
  },
  'exec-timeout': {
    exec_allowlist: ['date'],
    steps: [{ name: 'stamp', step_type: { type: 'Exec' }, exec_command: 'date', exec_args: ['-u'] }],
  },
  'setup-nice': {
    exec_allowlist: ['date'],
    steps: [{
      name: 'stamp', step_type: { type: 'Exec' }, exec_command: 'date', exec_args: ['-u'],
      exec_setup_command: 'date', exec_setup_args: [],
    }],
  },
  'source-nice': {
    exec_allowlist: ['date'],
    steps: [{
      name: 'collect', step_type: { type: 'CollectApiData' },
      collect_api_data: { sources: [{ alias: 'now', quick_exec: { command: 'date', args: ['-u'] } }] },
    }],
  },
};

async function seed(request: APIRequestContext): Promise<Seed> {
  const file = `${OUT}/round12-seed.json`;
  if (existsSync(file)) return JSON.parse(readFileSync(file, 'utf8'));
  expect(DB, 'CAPTURE_DB is required to seed the stale line').not.toBe('');
  mkdirSync(OUT, { recursive: true });
  const room = await call(request, 'POST', '/discussions', {
    title: 'KT-2212 round 12', agent: 'ClaudeCode', initial_prompt: 'Lignes enregistrées avant la règle', no_agent: true,
  });
  const agent = { 'x-kronn-agent': '1', 'x-kronn-discussion': room.id };
  const line = (name: string, command: string, args: string[]) => call(request, 'POST', '/quick-execs', {
    name, icon: '⌘', description: '', command, args, variables: [], timeout_secs: 60, output_format: 'text',
  }, agent);
  const stale = await line('Purge legacy', 'curl', ['-sS', 'https://example.test/purge']);
  const first = await line('Lister les exports', 'ls', ['-la']);
  const second = await line('Date', 'date', ['-u']);
  const workflow = await call(request, 'POST', '/workflows', {
    name: 'Export legacy', trigger: { type: 'Manual' }, exec_allowlist: ['curl', 'ls', 'date'],
    steps: [{
      name: 'collect', step_type: { type: 'CollectApiData' },
      collect_api_data: { sources: [
        { alias: 'purge', quick_exec_id: stale.id },
        { alias: 'exports', quick_exec_id: first.id },
        { alias: 'date', quick_exec_id: second.id },
      ] },
    }],
  });
  // Rewrite the line as a pre-round-10 row: a wrapper as its command. After
  // the workflow is saved, since a workflow source must pass the allowlist.
  execFileSync('sqlite3', [DB, `UPDATE quick_execs SET command = 'nice', args_json = '["curl","-sS","https://example.test/purge"]' WHERE id = '${stale.id}'`]);
  const editor = {} as Record<EditorCase, string>;
  for (const [name, body] of Object.entries(EDITOR_SEEDS) as [EditorCase, object][]) {
    editor[name] = (await call(request, 'POST', '/workflows', {
      name: `r12 ${name}`, trigger: { type: 'Manual' }, ...body,
    })).id;
  }
  const ids: Seed = { room: room.id, stale: stale.id, waiting: [first.id, second.id], workflow: workflow.id, editor };
  writeFileSync(file, JSON.stringify(ids, null, 2));
  return ids;
}

async function settle(page: Page) {
  await page.waitForLoadState('networkidle');
  await page.waitForTimeout(600);
}

async function shot(page: Page, name: string) {
  await page.screenshot({ path: `${OUT}/${name}.png`, fullPage: false });
}

/** Opens a new Quick Exec form, fills it, saves, and expects the refusal. */
async function quickExecRefusal(page: Page, command: string, args: string[]) {
  await page.goto('/workflows/qe');
  await settle(page);
  await page.getByRole('button', { name: /Créer ou importer|Create or import/ }).first().click();
  await page.getByRole('button', { name: /Nouvelle action rapide CLI|New CLI quick action/ }).first().click();
  const form = page.locator('section.qe-form');
  await expect(form).toBeVisible();
  // On a phone the creation menu leaves the list over the form.
  const close = page.locator('.collection-shell-sidebar .collection-shell-collapse-button').first();
  if (page.viewportSize()?.width === 400 && await close.isVisible()) await close.click();
  await form.locator('label.qe-form-wide input').first().fill(`r12 ${command}`);
  await form.locator('label', { hasText: /Binaire|Binary/ }).locator('input').fill(command);
  await form.locator('textarea.qe-args').fill(args.join('\n'));
  await form.getByRole('button', { name: /Enregistrer|Save/ }).click();
  const alert = form.getByRole('alert');
  await expect(alert).toBeVisible();
  await expect(alert).toContainText(WRAPPER_REFUSAL);
  await alert.scrollIntoViewIfNeeded();
}

/** Opens `workflowId` in the real wizard on `tab`, lets `change` edit one
 * field, saves, and expects the wizard's own save error. */
async function editorRefusal(page: Page, workflowId: string, tab: RegExp, change: (page: Page) => Promise<void>) {
  await page.goto(`/workflows/${workflowId}/edit`);
  await settle(page);
  await expect(page.locator('.wf-wizard-progress')).toBeVisible();
  await page.locator('.wf-wizard-progress-step', { hasText: tab }).click();
  await change(page);
  await page.locator('.wf-wizard-nav-actions').getByRole('button', { name: /Enregistrer|Save/ }).click();
  const error = page.locator('.wf-wizard-save-error');
  await expect(error).toBeVisible();
  await expect(error).toContainText(WRAPPER_REFUSAL);
  await error.scrollIntoViewIfNeeded();
}

const EDITOR_CHANGES: Record<EditorCase, [RegExp, (page: Page) => Promise<void>]> = {
  'allowlist-nice': [/Réglages|Config/, async page => {
    await page.getByLabel(/Binaires autorisés pour Exec|Exec allowlist/).fill('date, nice');
  }],
  'exec-timeout': [/Steps|Étapes/, async page => {
    await page.getByRole('textbox', { name: /^(Binaire|Binary)$/ }).first().fill('timeout');
  }],
  'setup-nice': [/Steps|Étapes/, async page => {
    await page.getByRole('textbox', { name: /^Commande de préparation$/ }).fill('nice');
  }],
  'source-nice': [/Steps|Étapes/, async page => {
    await page.getByRole('textbox', { name: /^(Binaire|Binary)$/ }).first().fill('nice');
  }],
};

for (const width of [1440, 400] as const) {
  for (const theme of ['light', 'dark'] as const) {
    test(`round 12 captures ${theme} ${width}`, async ({ page, request }) => {
      test.setTimeout(300_000);
      const ids = await seed(request);
      // The server's copy of the UI preferences hydrates a new origin over
      // localStorage (KT-972): set the theme there too.
      await call(request, 'PUT', '/ui-preferences', { 'kronn:theme': theme });
      await page.setViewportSize({ width, height: width === 400 ? 860 : 1000 });
      await page.addInitScript(name => {
        localStorage.setItem('kronn:tour-completed', 'true');
        localStorage.setItem('kronn:theme', name);
      }, theme);
      const tag = `${theme}-${width}`;

      // 1. The Quick Exec form refusing a wrapper, then TIMEOUT.exe.
      await quickExecRefusal(page, 'nice', ['curl', 'https://example.test']);
      await shot(page, `r12-${tag}-1a-qe-form-nice`);
      await quickExecRefusal(page, 'TIMEOUT.exe', ['5', 'curl']);
      await shot(page, `r12-${tag}-1b-qe-form-timeout-exe`);

      // 2. The workflow editor's own refusal. Only the allowlist is free text
      // now: the wizard picks an Exec binary from the allowlist, so the other
      // cases are refused by the server alone (covered by the Rust tests).
      // At phone width the wizard folds its step list: shot at 1440 only.
      for (const name of (width === 1440 ? ['allowlist-nice'] : []) as EditorCase[]) {
        const [tab, change] = EDITOR_CHANGES[name];
        await editorRefusal(page, ids.editor[name], tab, change);
        await shot(page, `r12-${tag}-2-workflow-${name}`);
      }

      // 3. The room card of the stale agent-written line.
      await page.goto(`/discussions/${ids.room}`);
      await settle(page);
      const card = page.getByTestId('qe-activation-stale').first();
      await expect(card).toBeVisible();
      await card.scrollIntoViewIfNeeded();
      await shot(page, `r12-${tag}-3-room-card-stale`);

      // 4. The workflow page: the stale line with « edit the line », left
      //    out of « Tout activer », which counts the two activatable lines.
      await page.goto(`/workflows/${ids.workflow}`);
      await settle(page);
      const stale = page.getByTestId('readiness-quick-exec-stale').first();
      await expect(stale).toBeVisible();
      await expect(stale.getByRole('button')).toHaveCount(0);
      await expect(page.getByTestId('qe-activate-all')).toContainText(/2/);
      await stale.scrollIntoViewIfNeeded();
      await shot(page, `r12-${tag}-4-workflow-panel-stale`);
    });
  }
}
