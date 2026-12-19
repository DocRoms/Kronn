import type { Page } from '@playwright/test';
import { expect, test } from '../fixtures/kronn-fixture';
import { DashboardPage } from '../pages/DashboardPage';

// Letters only: a long digit run is token-shaped, and the safe export withholds it.
const suffix = String(Date.now()).replace(/\d/g, digit => 'abcdefghij'[Number(digit)]);
const label = `Portable Context7 PW ${suffix}`;
const createdConfigIds = new Set<string>();

async function openPluginMenuEntry(page: Page, name: string) {
  const list = page.getByRole('complementary', { name: 'Plugins' });
  await list.getByRole('button', { name: 'Plus d’actions', exact: true }).click();
  await page.getByRole('menuitem', { name, exact: true }).click();
}

test.afterAll(async ({ request }) => {
  for (const id of createdConfigIds) {
    await request.delete(`/api/mcps/configs/${id}`).catch(() => {});
  }
});

test('exports a selection and imports it again through the Plugins UI', async ({ page, request }) => {
  const created = await request.post('/api/mcps/configs', {
    data: {
      server_id: 'mcp-context7',
      label,
      env: {},
      args_override: [`--portable-e2e-${suffix}`],
      is_global: false,
      project_ids: [],
    },
  });
  expect(created.ok()).toBe(true);
  const createdBody = await created.json();
  expect(createdBody?.success, JSON.stringify(createdBody)).toBe(true);
  const sourceConfigId = createdBody.data.id as string;
  createdConfigIds.add(sourceConfigId);

  const dashboard = new DashboardPage(page);
  await dashboard.goto();
  await dashboard.navMcps.click();
  // Export and Import are entries of the list's "…" menu (KT-1893).
  await openPluginMenuEntry(page, 'Exporter des plugins');

  const exportDialog = page.getByRole('dialog', { name: 'Exporter des plugins' });
  const pluginRow = exportDialog.locator('label').filter({ hasText: label });
  await pluginRow.getByRole('checkbox').check();
  await exportDialog.getByRole('button', { name: 'Vérifier la sélection' }).click();
  await expect(exportDialog.getByText(/Export sûr/)).toBeVisible();
  const downloadPromise = page.waitForEvent('download');
  await exportDialog.getByRole('button', { name: /Télécharger le bundle/ }).click();
  const download = await downloadPromise;
  expect(download.suggestedFilename()).toMatch(/\.kronn-plugins\.json$/);
  const bundlePath = await download.path();
  if (!bundlePath) throw new Error('The plugin bundle download has no local path');

  await request.delete(`/api/mcps/configs/${sourceConfigId}`);
  createdConfigIds.delete(sourceConfigId);
  await page.reload();
  await dashboard.navMcps.click();
  await openPluginMenuEntry(page, 'Importer des plugins');

  const importDialog = page.getByRole('dialog', { name: 'Importer des plugins' });
  await importDialog.locator('input[type="file"]').setInputFiles(bundlePath);
  // The label shows in the bundle summary and again in the per-plugin review
  // (0.14.3); the review is the one the import decision is made on.
  await expect(importDialog.getByTestId('mcp-import-review').getByText(label)).toBeVisible();
  // Capture the durable id directly from the creation response. Previously it
  // was registered for teardown only after the scope modal closed. Any failure
  // between those points leaked a global fixture into the operator database;
  // later runs resynchronised every project for each orphan and slowed down.
  const importResponsePromise = page.waitForResponse(response =>
    response.request().method() === 'POST'
    && response.url().includes('/api/mcps/bundles/import'),
  );
  await importDialog.getByRole('button', { name: 'Importer le bundle' }).click();
  const importResponse = await importResponsePromise;
  expect(importResponse.ok()).toBe(true);
  const importBody = await importResponse.json();
  for (const id of importBody?.data?.imported_config_ids ?? []) {
    createdConfigIds.add(id as string);
  }
  await expect(importDialog.getByText(/1 configuration créée/)).toBeVisible();
  expect(createdConfigIds.size).toBe(1);

  // Newly imported plugins stay unassigned until the operator chooses a scope.
  const allProjects = importDialog.getByRole('button', { name: 'Tous les projets', exact: true });
  await expect(allProjects).toHaveAttribute('aria-pressed', 'false');
  await allProjects.click();
  await expect(allProjects).toHaveAttribute('aria-pressed', 'true');
  await importDialog.getByRole('button', {
    name: /Appliquer la portée et terminer/,
  }).click();

  // A Playwright click resolves once the event is dispatched, not once the
  // async handler has persisted both scope writes. The modal closes only
  // after updateConfig + setConfigProjects have completed, so use that
  // user-visible transition as the durable write receipt before reading the
  // overview. Without it, the assertion raced the PATCH and was flaky.
  // A global scope change rewrites the derived MCP files for every registered
  // project before acknowledging completion. On a real operator database this
  // is intentionally proportional to the project count, so keep a bounded but
  // realistic receipt window instead of the generic 5 s assertion timeout.
  await expect(importDialog).not.toBeVisible({ timeout: 30_000 });

  const overview = await request.get('/api/mcps');
  const overviewBody = await overview.json();
  const imported = (overviewBody?.data?.configs ?? []).filter(
    (config: { id: string; label: string; is_global: boolean }) => config.label === label,
  );
  expect(imported).toHaveLength(1);
  expect(imported[0].is_global).toBe(true);
});
