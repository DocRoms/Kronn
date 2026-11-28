import { test, expect } from '../fixtures/kronn-fixture';

test.describe('Plugins sidebar viewport containment', () => {
  for (const width of [400, 767, 900]) {
    test(`keeps its header inside the page frame at ${width}px`, async ({ page }) => {
      await page.setViewportSize({ width, height: 800 });
      await page.addInitScript(() => {
        localStorage.setItem('kronn:layoutDensity', 'medium');
      });

      await page.goto('/');
      const pluginsNav = page.locator('[data-tour-id="nav-mcps"]');
      await expect(pluginsNav).toHaveAttribute('data-mobile', 'true');
      await pluginsNav.click();

      const header = page.locator('.mcp-page .collection-shell-titlebar');
      await expect(header).toBeVisible();
      const geometry = await page.evaluate(() => {
        const nav = document.querySelector('.dash-nav')?.getBoundingClientRect();
        const titlebar = document.querySelector('.mcp-page .collection-shell-titlebar')?.getBoundingClientRect();
        const actionBoxes = [...document.querySelectorAll<HTMLElement>(
          '.mcp-page .collection-shell-titlebar button, .mcp-page .mcp-collection-toolbar button',
        )].map(element => {
          const box = element.getBoundingClientRect();
          return { left: box.left, right: box.right, top: box.top, bottom: box.bottom };
        });
        return {
          viewportWidth: window.innerWidth,
          bodyWidth: document.body.scrollWidth,
          navBottom: nav?.bottom ?? -1,
          titlebarX: titlebar?.x ?? -1,
          titlebarY: titlebar?.y ?? -1,
          titlebarRight: titlebar?.right ?? Number.POSITIVE_INFINITY,
          actionBoxes,
        };
      });

      expect(geometry.bodyWidth).toBe(geometry.viewportWidth);
      expect(geometry.titlebarX).toBeGreaterThanOrEqual(0);
      expect(geometry.titlebarRight).toBeLessThanOrEqual(geometry.viewportWidth);
      expect(geometry.titlebarY).toBeGreaterThanOrEqual(geometry.navBottom);
      expect(geometry.actionBoxes.length).toBeGreaterThan(0);
      expect(geometry.actionBoxes.every(box => (
        box.left >= 0
        && box.right <= geometry.viewportWidth
        && box.top >= 0
        && box.bottom <= 800
      ))).toBe(true);
    });
  }

  // KT-1888 — the list covers the page at phone width: the dialog its "+" opens must show above it.
  test('shows the add-plugin dialog above the open list at 400px', async ({ page }) => {
    await page.setViewportSize({ width: 400, height: 860 });
    await page.goto('/');
    await page.locator('[data-tour-id="nav-mcps"]').click();

    const list = page.locator('.mcp-page aside.collection-shell-sidebar[data-mobile="true"]');
    await expect(list).toBeVisible();
    await list.locator('[data-tour-id="add-plugin-btn"]').click();

    const dialog = page.getByTestId('mcp-add-modal-backdrop').getByRole('dialog');
    await expect(dialog).toBeVisible();
    const topmostIsDialog = await dialog.evaluate(element => {
      const box = element.getBoundingClientRect();
      const hit = document.elementFromPoint(box.left + box.width / 2, box.top + Math.min(box.height / 2, 40));
      return hit !== null && element.contains(hit);
    });
    expect(topmostIsDialog).toBe(true);
  });
});
