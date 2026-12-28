/**
 * KT-2721 — buttons and fields use the application fonts. A browser gives form
 * controls its own font unless the page says otherwise, which only a real
 * browser shows.
 */
import { test, expect } from '@playwright/test';

const PAGES = ['/projects', '/discussions', '/planning', '/workflows', '/pages', '/plugins', '/config'];

for (const path of PAGES) {
  test(`${path} draws no control in the browser's own font`, async ({ page }) => {
    await page.goto(path);
    await expect(page.locator('button:visible').first()).toBeVisible();
    const strays = await page.evaluate(() => {
      const first = (font: string) => (font.split(',')[0] ?? '').replace(/["']/g, '').trim();
      const root = getComputedStyle(document.documentElement);
      const ours = ['--kr-font-sans', '--kr-font-mono'].map(token => first(root.getPropertyValue(token)));
      return [...document.querySelectorAll<HTMLElement>('button, input, select, textarea')]
        .filter(el => el.checkVisibility())
        .map(el => ({ font: first(getComputedStyle(el).fontFamily), label: el.textContent?.trim().slice(0, 40) || el.className }))
        .filter(({ font }) => !ours.includes(font));
    });
    expect(strays).toEqual([]);
  });
}
