/**
 * KT-2212 — before/after captures, light and dark, against a real sandbox
 * backend (scripts/e2e-sandbox-backend.sh). Opt-in: it runs only when
 * CAPTURE_DIR and CAPTURE_BACKEND are set.
 *
 *   CAPTURE_PHASE=after CAPTURE_DIR=<dir> CAPTURE_BACKEND=http://127.0.0.1:<port> \
 *     pnpm exec playwright test e2e/specs/kt-2212-captures.spec.ts
 *
 * The first run seeds, through the backend, a room and three Quick Execs an
 * agent saved there (the agent marker headers), plus a workflow that uses
 * them; the ids go to <dir>/seed.json, so the "before" run (the base
 * frontend, same backend) shows the same data.
 */
import { test, expect, type APIRequestContext, type Page } from '@playwright/test';
import { existsSync, readFileSync, writeFileSync, mkdirSync } from 'node:fs';

test.skip(!process.env.CAPTURE_DIR || !process.env.CAPTURE_BACKEND, 'captures run on demand');

const PHASE = process.env.CAPTURE_PHASE ?? 'after';
const OUT = process.env.CAPTURE_DIR ?? '';
const BACKEND = process.env.CAPTURE_BACKEND ?? '';

interface Seed { room: string; readKey: string; list: string; top: string; workflow: string }

async function call(request: APIRequestContext, method: string, path: string, data?: unknown, headers: Record<string, string> = {}) {
  const response = await request.fetch(`${BACKEND}/api${path}`, { method, data, headers });
  const body = await response.json();
  if (!body.success) throw new Error(`${method} ${path}: ${JSON.stringify(body)}`);
  return body.data;
}

async function seed(request: APIRequestContext): Promise<Seed> {
  const file = `${OUT}/seed.json`;
  if (existsSync(file)) return JSON.parse(readFileSync(file, 'utf8'));
  mkdirSync(OUT, { recursive: true });
  const room = await call(request, 'POST', '/discussions', {
    title: 'KT-2212 — export nocturne', agent: 'ClaudeCode', initial_prompt: 'Prépare l’export nocturne', no_agent: true,
  });
  const agent = { 'x-kronn-agent': '1', 'x-kronn-discussion': room.id };
  const line = (name: string, command: string, args: string[], variables: unknown[] = []) =>
    call(request, 'POST', '/quick-execs', {
      name, icon: '⌘', description: '', command, args, variables, timeout_secs: 60, output_format: 'text',
    }, agent);
  const readKey = await line('Lire la config', 'python3', ['-c', "import pathlib; print(pathlib.Path('~/.config/app/settings.toml').expanduser().read_text())"]);
  const list = await line('Lister les exports', 'python3', ['-c', 'import os; print(sorted(os.listdir(".")))']);
  const top = await line('Top 5xx', 'aws', ['logs', 'get-query-results', '--query-id', '{{query_id}}'], [
    { name: 'query_id', label: 'Requête', placeholder: '', required: true, source: 'user_input' },
  ]);
  const workflow = await call(request, 'POST', '/workflows', {
    name: 'Export nocturne', trigger: { type: 'Manual' }, exec_allowlist: ['python3', 'aws'],
    steps: [{
      name: 'collect', step_type: { type: 'CollectApiData' },
      collect_api_data: { sources: [
        { alias: 'config', quick_exec_id: readKey.id },
        { alias: 'exports', quick_exec_id: list.id },
        { alias: 'top', quick_exec_id: top.id },
      ] },
    }],
  });
  const ids: Seed = { room: room.id, readKey: readKey.id, list: list.id, top: top.id, workflow: workflow.id };
  writeFileSync(file, JSON.stringify(ids, null, 2));
  return ids;
}

async function settle(page: Page) {
  await page.waitForLoadState('networkidle').catch(() => {});
  await page.waitForTimeout(1500);
}

for (const theme of ['light', 'dark'] as const) {
  test(`capture ${PHASE} ${theme}`, async ({ page, request }) => {
    test.setTimeout(180_000);
    const ids = await seed(request);
    // The server's copy of the UI preferences hydrates a new origin over
    // localStorage (KT-972): set the theme there too.
    await call(request, 'PUT', '/ui-preferences', { 'kronn:theme': theme });
    await page.setViewportSize({ width: 1440, height: 1000 });
    await page.addInitScript(name => {
      localStorage.setItem('kronn:tour-completed', 'true');
      localStorage.setItem('kronn:theme', name);
    }, theme);

    // 1. The activation card in the agent's room.
    await page.goto(`/discussions/${ids.room}`);
    await settle(page);
    await page.screenshot({ path: `${OUT}/${PHASE}-${theme}-1-room-card.png`, fullPage: false });

    // 2. The workflow page: the pending lines and the batch activation.
    await page.goto(`/workflows/${ids.workflow}`);
    await settle(page);
    await page.screenshot({ path: `${OUT}/${PHASE}-${theme}-2-workflow.png`, fullPage: false });
    const all = page.getByText(/Tout activer \(\d+\)/).first();
    if (await all.isVisible().catch(() => false)) {
      await all.click();
      await page.waitForTimeout(600);
      const confirm = page.getByTestId('qe-activate-all-confirm');
      if (await confirm.isVisible().catch(() => false)) await confirm.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${OUT}/${PHASE}-${theme}-3-workflow-activate-all.png`, fullPage: false });
    }

    // 3. The Quick Exec form on an agent's static line.
    await page.goto(`/workflows/qe/${ids.readKey}`);
    await settle(page);
    const editor = page.locator('.automation-direct-editor').first();
    if (await editor.isVisible().catch(() => false)) {
      await page.waitForTimeout(800);
      await editor.scrollIntoViewIfNeeded();
      await editor.screenshot({ path: `${OUT}/${PHASE}-${theme}-4-qe-form.png` });
    } else {
      await page.screenshot({ path: `${OUT}/${PHASE}-${theme}-4-qe-form.png`, fullPage: false });
    }
    await expect(page.locator('body')).toBeVisible();
  });
}
