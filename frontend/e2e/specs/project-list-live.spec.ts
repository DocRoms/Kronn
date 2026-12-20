/**
 * KT-2557 — a project registered outside the open tab (API, agent, another
 * browser) joins the open project list within a few seconds, and leaves it
 * when deleted, with no reload. Zero tokens: no agent runs.
 */
import { mkdirSync, mkdtempSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { test, expect } from '../fixtures/kronn-fixture';
import { DashboardPage } from '../pages/DashboardPage';

const reposBase = process.env.KRONN_REPOS_DIR ?? '';

test.skip(!reposBase || !existsSync(reposBase), 'needs KRONN_REPOS_DIR: a project needs an owned folder');

// Two 10 s poll cycles (create, delete) plus setup: beyond the default 30 s.
test.setTimeout(90_000);

test('the project list follows a project created and deleted outside the tab', async ({ page, request }) => {
  const dashboard = new DashboardPage(page);
  await dashboard.goto();
  await dashboard.clickProjects();
  await expect(page.locator('[data-section-id="all"], .collection-shell-detail').first()).toBeVisible({ timeout: 15_000 });

  const name = `live-list-${Date.now()}`;
  const folder = mkdtempSync(join(reposBase, 'live-list-'));
  mkdirSync(join(folder, '.git'));
  writeFileSync(join(folder, 'README.md'), '# live list fixture\n');
  let id = '';
  try {
    const created = await request.post('/api/projects/add-folder', { data: { path: folder, name } });
    expect(created.ok()).toBe(true);
    id = (await created.json())?.data?.id ?? '';
    expect(id).toBeTruthy();

    const row = page.locator(`[data-row-id="${id}"]`);
    // The Projects page polls every 10 s: no reload.
    await expect(row.first()).toBeAttached({ timeout: 25_000 });

    expect((await request.delete(`/api/projects/${id}`)).ok()).toBe(true);
    id = '';
    await expect(row).toHaveCount(0, { timeout: 25_000 });
  } finally {
    if (id) await request.delete(`/api/projects/${id}`).catch(() => { /* idempotent */ });
    rmSync(folder, { recursive: true, force: true });
  }
});
