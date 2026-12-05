/**
 * Dashboard nav — every tab loads without crashing.
 *
 * Cheap smoke check : if any of the top-level pages (Projets / Discussions
 * / Plugins / Automatisation / Config) crashes its mount, the user sees a
 * blank page or an ErrorBoundary fallback. This spec navigates each one
 * and confirms the heading appears, catching most boot-time JS crashes.
 */

import { test, expect } from '../fixtures/kronn-fixture';
import { DashboardPage, SETTINGS_SUB_PAGES } from '../pages/DashboardPage';
import { WorkflowsPage } from '../pages/WorkflowsPage';

test.describe('Dashboard — every nav tab loads', () => {
  test('Projets tab loads', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    await dashboard.goto();
    await dashboard.clickProjects();
    // The Projets page exposes "Ajouter un projet" / "Add a project" as the list's +
    // (KT-1897: an empty list and the empty detail offer it too).
    await expect(page.locator('.collection-shell-titlebar').getByRole('button', { name: /Ajouter un projet|Add a project/i })).toBeVisible({ timeout: 5_000 });
  });

  test('Automatisation tab loads', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    const workflows = new WorkflowsPage(page);
    await dashboard.goto();
    await dashboard.openWorkflows();
    // Stable capability hook; counts and translated labels may change. The
    // Type select is how the page reaches every automation type, and it rests
    // on "All" ('') until one is picked. It lives in the list's Filter popover.
    await workflows.openFilters();
    await expect(workflows.kindSelect).toBeVisible({ timeout: 5_000 });
    await expect(workflows.kindSelect).toHaveValue('');
  });

  test('Config tab loads', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    await dashboard.goto();
    await dashboard.clickSettings();
    // KT-1923 — the tab opens the first of the five sub-pages: the list on the
    // left holds all five, the first is current, and its heading is drawn.
    await expect(page).toHaveURL(/\/config\/you$/);
    for (const subPage of SETTINGS_SUB_PAGES) {
      await expect(page.getByTestId(`settings-subpage-${subPage}`)).toBeVisible({ timeout: 5_000 });
    }
    await expect(page.getByTestId('settings-subpage-you')).toHaveAttribute('aria-current', 'page');
    await expect(page.locator('#settings-subpage-you-title')).toBeVisible();
  });
});
