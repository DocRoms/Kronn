/**
 * KT-1877 — with a plugin's detail open, no heading wraps one word per line.
 * KT-1898 — the plugin opens in the centre like every detail: the overview
 * gives way to it, and the detail takes the whole width the overview had.
 * Every API call is stubbed, so the spec needs no backend.
 */
import type { Page, Route } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';

const config = (id: string, label: string) => ({
  id, server_id: `srv-${id}`, server_name: label, label,
  env_keys: [], env_masked: [], args_override: null, is_global: true, include_general: true,
  config_hash: id, project_ids: [], project_names: [], secrets_broken: false, host_sync: 'None',
  preferred_interface: 'mcp', interfaces: ['mcp'], effective_kind: 'mcp', effective_preferred_interface: 'mcp',
  credential_source: 'stored', last_probes: [], token_probe: false,
});
const server = (id: string, name: string) => ({
  id: `srv-${id}`, name, description: name, transport: { Stdio: { command: 'npx', args: [] } }, source: 'Registry',
});
const overview = {
  servers: [server('a', 'GitHub'), server('b', 'Slack')],
  configs: [config('a', 'GitHub'), config('b', 'Slack')],
  customized_contexts: [], incompatibilities: [], incomplete_configs: [], access_policies: [],
};

const reply = (route: Route, data: unknown, success = true) => route.fulfill({
  status: 200, contentType: 'application/json',
  body: JSON.stringify({ success, data, error: success ? null : 'stubbed' }),
});

async function stubBackend(page: Page, theme: 'light' | 'dark') {
  await page.addInitScript(name => {
    try { window.localStorage.setItem('kronn:theme', name); } catch { /* the theme check fails loudly */ }
  }, theme);
  await page.routeWebSocket(/\/api\/ws/, () => { /* never connected to the server */ });
  // The fixture's boot stubs answer their own paths; anything else unstubbed is refused, never forwarded.
  const booted = new Set(['/api/setup/status', '/api/config/ui-language', '/api/version/check', '/api/ui-preferences', '/api/health']);
  await page.route('**/api/**', route => (
    booted.has(new URL(route.request().url()).pathname) ? route.fallback() : reply(route, null, false)
  ));
  await page.route('**/api/mcps', route => reply(route, overview));
  await page.route('**/api/mcps/registry**', route => reply(route, []));
  await page.route('**/api/projects', route => reply(route, []));
}

/** Headings of the page whose words each sit on their own line. */
async function wordPerLineHeadings(page: Page) {
  return page.locator('.mcp-page').evaluate(root => [...root.querySelectorAll<HTMLElement>('h1, h2, h3')]
    .filter(heading => heading.offsetParent !== null)
    .flatMap(heading => {
      const words = (heading.textContent ?? '').trim().split(/\s+/).filter(Boolean).length;
      const range = document.createRange();
      range.selectNodeContents(heading);
      const lines = new Set([...range.getClientRects()].map(rect => Math.round(rect.top))).size;
      return words >= 3 && lines >= words ? [`${heading.textContent} (${lines} lines)`] : [];
    }));
}

for (const theme of ['light', 'dark'] as const) {
  for (const width of [1280, 1440]) {
    test(`plugin detail open at ${width}px (${theme}): no heading wraps one word per line`, async ({ page }) => {
      await stubBackend(page, theme);
      await page.setViewportSize({ width, height: 900 });
      await page.goto('/');
      await page.locator('[data-tour-id="nav-mcps"]').click();
      await expect(page.getByTestId('mcp-project-overview')).toBeVisible();
      const overviewBox = await page.getByTestId('mcp-project-overview').boundingBox();
      if (!overviewBox) throw new Error('the overview must be on screen before a plugin opens');
      await page.getByRole('button', { name: 'GitHub — Voir les détails', exact: true }).click();
      await expect(page.getByTestId('mcp-plugin-detail')).toBeVisible();
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);

      // The overview gives way; the detail is not squeezed beside it.
      await expect(page.getByTestId('mcp-project-overview')).toHaveCount(0);
      const detailBox = await page.getByTestId('mcp-plugin-detail').boundingBox();
      if (!detailBox) throw new Error('the plugin detail must be on screen');
      expect(detailBox.width, 'the detail takes the centre width').toBeGreaterThanOrEqual(overviewBox.width - 1);
      expect(await wordPerLineHeadings(page)).toEqual([]);
      await expect(page.locator('#kronn-boot')).toHaveCount(0);
      await page.screenshot({ path: `test-results/kt1877-plugin-detail-${width}-${theme}.png` });
    });
  }
}
