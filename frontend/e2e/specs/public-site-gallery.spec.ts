import path from 'node:path';
import { fileURLToPath } from 'node:url';
// Vanilla fixture is intentional: this exercises the standalone static site,
// not the Kronn SPA boot flow served by the shared E2E fixture.
import { expect, test } from '@playwright/test';

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../../site');
const origin = 'http://site.test';

const locales = [
  { file: 'fonctions.html', close: 'Fermer la visionneuse' },
  { file: 'fonctions.en.html', close: 'Close viewer' },
  { file: 'fonctions.es.html', close: 'Cerrar el visor' },
  { file: 'fonctions.zh.html', close: '关闭查看器' },
] as const;

for (const locale of locales) {
  test(`public screenshot gallery is accessible in ${locale.file}`, async ({ page }) => {
    // The page reads its scripts, styles and images from its own folder.
    await page.route(`${origin}/**`, route =>
      route.fulfill({ path: path.join(site, new URL(route.request().url()).pathname) }));
    await page.goto(`${origin}/${locale.file}`);

    // What the gallery owes the reader does not depend on how many captures
    // there are: it opens on the one clicked and moves one at a time.
    const openers = page.locator('#results button[data-gallery]');
    await expect(openers.first()).toBeVisible();
    expect(await openers.count()).toBeGreaterThanOrEqual(8);

    const dialog = page.locator('dialog.viewer');
    const dots = dialog.locator('.dots button');
    // One with several captures, to have something to move through.
    let opener = openers.first();
    for (const candidate of await openers.all()) {
      opener = candidate;
      await candidate.click();
      await expect(dialog).toBeVisible();
      if (await dots.count() > 1) break;
      await page.keyboard.press('Escape');
      await expect(dialog).toBeHidden();
    }
    const total = await dots.count();
    expect(total).toBeGreaterThan(1);

    await expect(dialog).toHaveAccessibleName(/\S/);
    await expect(dialog.locator('.picture img')).toHaveAttribute('alt', /\S/);
    await expect(dialog.getByRole('button', { name: locale.close, exact: true })).toBeFocused();

    await page.keyboard.press('Home');
    await expect(dots.first()).toHaveAttribute('aria-current', 'true');
    await expect(dialog.locator('.previous')).toBeDisabled();
    await page.keyboard.press('ArrowRight');
    await expect(dots.nth(1)).toHaveAttribute('aria-current', 'true');
    await expect(dots.first()).toHaveAttribute('aria-current', 'false');

    // Focus never lands on the page behind, in either direction.
    for (const key of ['Shift+Tab', 'Tab', 'Tab', 'Shift+Tab', 'Shift+Tab']) {
      await page.keyboard.press(key);
      expect(await dialog.evaluate(node =>
        document.activeElement === document.body || node.contains(document.activeElement))).toBe(true);
    }

    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(opener).toBeFocused();
  });
}
