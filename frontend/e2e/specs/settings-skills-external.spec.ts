/**
 * Automation › « Consignes des agents » — vendored external skills.
 *
 * KT-1924: skills are no longer edited in Settings; they are read and managed
 * in Automation › « Consignes des agents ». Each vendored obra/superpowers
 * skill (`backend/src/skills/external/`) still exposes, on its sheet:
 *   1. its External origin,
 *   2. a clickable "Source" link pointing at github.com/obra/superpowers,
 *   3. the "Adapted from <url> (MIT)." attribution in its description,
 *   4. its full SKILL.md body.
 *
 * Settings only points there: its old `#settings-skills` anchor lands on
 * the Skills tab.
 */

import { test, expect } from '../fixtures/kronn-fixture';
import { DashboardPage } from '../pages/DashboardPage';
import { WorkflowsPage } from '../pages/WorkflowsPage';

// One representative vendored skill per category — not all 8 (token waste).
const VENDORED_SKILLS = [
  'test-driven-development',
  'systematic-debugging',
  'verification-before-completion',
];

test.describe('Consignes des agents — vendored external skills', () => {
  for (const skillName of VENDORED_SKILLS) {
    test(`${skillName} sheet has its External origin, Source link and attribution`, async ({ page }) => {
      const dashboard = new DashboardPage(page);
      const automation = new WorkflowsPage(page);

      await dashboard.goto();
      await automation.openInstruction('skills', skillName);

      const sheet = page.getByTestId('skill-sheet');
      await expect(sheet).toBeVisible({ timeout: 5_000 });
      await expect(sheet.getByRole('heading', { level: 2, name: skillName })).toBeVisible();

      const source = sheet.getByRole('link', { name: /Source/i });
      await expect(source).toBeVisible();
      await expect(source).toHaveAttribute('href', /github\.com\/obra\/superpowers/i);

      await expect(sheet.getByTestId('skill-description')).toContainText(
        /Adapted from github\.com\/obra\/superpowers \(MIT\)\./
      );
    });
  }

  test('the sheet shows the full SKILL.md body', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    const automation = new WorkflowsPage(page);

    await dashboard.goto();
    await automation.openInstruction('skills', 'test-driven-development');
    // The canonical "Iron Law" block of TDD: the body is rendered, not just its description.
    await expect(page.getByTestId('skill-content')).toContainText(/NO PRODUCTION CODE WITHOUT A FAILING TEST FIRST/);
  });

  test('the old Settings anchor lands on the Skills tab', async ({ page }) => {
    await page.goto('/config/agents#settings-skills');
    await page.waitForURL(/\/workflows\/skills$/);
    const automation = new WorkflowsPage(page);
    await expect(automation.instructionTabs.getByRole('tab', { name: /Skills/ })).toHaveAttribute('aria-selected', 'true');
  });
});
