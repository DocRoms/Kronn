import { denseProject, mockScreen } from '../fixtures/ui-captures';
import { test, expect } from '../fixtures/kronn-fixture';

test('a dense project keeps each warning readable at standard and narrow sidebar widths', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await mockScreen(page, 'dense-project');

  await page.goto('/projects');
  const sidebar = page.locator('.collection-shell-sidebar');
  const row = sidebar.locator(`[data-row-id="${denseProject.id}"]`).first();
  const labels = row.locator('.collection-row-alerts .ui-status-badge');
  await expect(labels).toHaveText(['83 dettes', '12 docs obsolètes', '7 docs à compléter']);
  await expect(row.getByTitle(denseProject.path)).toBeVisible();

  for (const width of [360, 265]) {
    await sidebar.evaluate((el, w) => {
      for (const prop of ['min-width', 'max-width', 'width', 'flex-basis']) {
        el.style.setProperty(prop, w + 'px', 'important');
      }
    }, width);
    await expect.poll(() => row.evaluate(el => {
      const rowBox = el.getBoundingClientRect();
      const title = el.querySelector('.collection-row-title-text')?.getBoundingClientRect();
      const badges = [...el.querySelectorAll('.ui-status-badge')];
      return (title?.width ?? 0) >= 60 && badges.length === 4 && badges.every(badge => {
        const rect = badge.getBoundingClientRect();
        return rect.left >= rowBox.left && rect.right <= rowBox.right && rect.bottom <= rowBox.bottom
          && badge.scrollWidth <= badge.clientWidth + 1 && badge.scrollHeight <= badge.clientHeight + 1;
      });
    })).toBe(true);
  }
});
