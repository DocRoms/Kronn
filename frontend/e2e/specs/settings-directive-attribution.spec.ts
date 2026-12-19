/**
 * Automation › « Consignes des agents » — the Caveman directive's attribution.
 *
 * KT-1924: directives are read and managed in Automation › « Consignes des
 * agents », no longer in Settings. The Caveman directive, shipped with a
 * `source_url`, still exposes on its sheet:
 *   - a clickable "Source" link to its upstream project,
 *   - the "Adapté de / Adapted from <url> (<license>)." attribution in its description,
 *   - its full body, rendered or as source.
 *
 * Caveman is shipped with the backend regardless of the 0.7+ external
 * skills bundling, so this spec works against any backend version.
 */

import { test, expect } from '../fixtures/kronn-fixture';
import { DashboardPage } from '../pages/DashboardPage';
import { WorkflowsPage } from '../pages/WorkflowsPage';

test.describe('Consignes des agents — Caveman directive attribution', () => {
  test('Caveman sheet has its source link, attribution and body', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    const automation = new WorkflowsPage(page);

    await dashboard.goto();
    await automation.openInstruction('directives', /^(Ouvrir|Open) .*Caveman/i);

    const sheet = page.getByTestId('directive-sheet');
    await expect(sheet).toBeVisible({ timeout: 5_000 });

    const source = sheet.getByRole('link', { name: /Source/i });
    await expect(source).toBeVisible();
    await expect(source).toHaveAttribute('href', /github\.com\/JuliusBrussee\/caveman/i);

    await expect(sheet).toContainText(/(?:Adapté de|Adapted from) .+ \(MIT\)\./);
    // Built in: read-only, nothing to edit or delete.
    await expect(sheet.getByRole('button', { name: /^(Modifier|Edit)$/ })).toHaveCount(0);
  });

  test('the body switches between rendered and source', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    const automation = new WorkflowsPage(page);

    await dashboard.goto();
    await automation.openInstruction('directives', /^(Ouvrir|Open) .*Caveman/i);

    const content = page.getByTestId('directive-sheet').getByTestId('instruction-content');
    const source = content.getByRole('button', { name: /^(Source|Code source)$/i });
    await source.click();
    await expect(source).toHaveAttribute('aria-pressed', 'true');
  });

  test('the old Settings anchor lands on the Directives tab', async ({ page }) => {
    await page.goto('/config/agents#settings-directives');
    await page.waitForURL(/\/workflows\/directives$/);
    const automation = new WorkflowsPage(page);
    await expect(automation.instructionTabs.getByRole('tab', { name: /Directives/ })).toHaveAttribute('aria-selected', 'true');
  });
});
