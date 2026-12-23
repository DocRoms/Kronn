import { test, expect } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { mockScreen } from '../fixtures/ui-captures';

type View = { route: string; state: string; device: 'desktop' | 'mobile' };
const planFile = process.env.UI_CAPTURE_PLAN;
const output = process.env.UI_CAPTURE_DIR;
if (!planFile || !output) throw new Error('Set UI_CAPTURE_PLAN and UI_CAPTURE_DIR.');
const plan: { views: View[] } = JSON.parse(readFileSync(planFile, 'utf8'));
const dimensions = { desktop: { width: 1440, height: 900 }, mobile: { width: 390, height: 844 } };
const ports = { before: 43171, after: 43172 };

for (const [index, view] of plan.views.entries()) {
  for (const theme of ['light', 'dark'] as const) {
    for (const side of ['before', 'after'] as const) {
      const name = `${index}-${theme}-${side}.png`;
      test(`${name} ${view.route} ${view.state} ${view.device}`, async ({ playwright }) => {
        const origin = `http://127.0.0.1:${ports[side]}`;
        const browser = await playwright.chromium.launch({
          ...(process.env.KRONN_E2E_CHROMIUM_SINGLE_PROCESS === '1'
            ? { args: ['--single-process', '--no-zygote'], executablePath: process.env.UI_CAPTURE_CHROMIUM }
            : {}),
        });
        try {
          const page = await browser.newPage({
            viewport: dimensions[view.device], deviceScaleFactor: 1, colorScheme: theme,
            serviceWorkers: 'block', timezoneId: 'UTC', locale: 'fr-FR', reducedMotion: 'reduce',
          });
          const errors: string[] = [];
          page.on('console', message => {
            if (message.type() === 'error' && message.text().startsWith('Uncaught error:')) {
              errors.push(message.text().slice(0, 200));
            }
          });
          page.on('pageerror', error => errors.push(error.message));
          await page.clock.setFixedTime(new Date('2026-01-03T10:00:00Z'));
          await page.addInitScript(mode => {
            localStorage.setItem('kronn:tour-completed', 'true');
            localStorage.setItem('kronn:theme', mode);
          }, theme);
          await page.route('**/*', route => new URL(route.request().url()).origin === origin
            ? route.continue() : route.abort());
          const scenario = await mockScreen(page, view.state);
          // Earlier project links used a fragment for the open view.
          const route = view.route.replace(/^(\/projects\/[^/#?]+)#audit$/, '$1/audit');
          await page.goto(origin + route, { waitUntil: 'networkidle' });
          await expect(page.locator('main.dash-main')).toBeVisible();
          await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
          await scenario.ready?.(page);
          await expect(page.locator('main.dash-main')).not.toContainText(/stubbed|Cannot read properties of|\.undefined\b/);
          await page.evaluate(() => document.fonts.ready.then(() => undefined));
          expect(errors).toEqual([]);
          await page.screenshot({ path: join(output, name), animations: 'disabled' });
        } finally {
          await browser.close();
        }
      });
    }
  }
}
