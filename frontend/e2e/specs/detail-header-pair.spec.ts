/**
 * KT-1530 — the discussion and Artifact headers carry the same pair of buttons
 * and keep their copyable id next to the title.
 *
 *   discussion: « Inviter » (green) + « Détails » (panel icon)
 *   Artifact:   « Synchroniser » (green) + « Détails » (panel icon)
 *
 * The id is one click away at all times (people paste it to an agent), so it is
 * asserted while NO panel is open. KT-1898: both headers are the shared
 * DetailHeader — the title is the page's h1 and the id sits on its row, right
 * after it; « Détails » comes after the actions and before « … », which is
 * last, flush right. « Détails » opens the vertical side panel;
 * on an Artifact its « Infos » tab holds the metadata the third row used to
 * fold. KT-1532: that panel is ONE component on both pages — full window
 * height, about 490px wide, a vertical rail, a single close button — and its
 * captures (discussion and Artifact, light and dark) land in `test-results/`.
 */

import { type Locator, type Page } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';
import { DashboardPage } from '../pages/DashboardPage';

const stamp = Date.now();
const createdDiscussions: string[] = [];
const createdPages: string[] = [];

test.afterAll(async ({ request }) => {
  for (const id of createdDiscussions) await request.delete(`/api/discussions/${id}`).catch(() => {});
  for (const id of createdPages) await request.delete(`/api/pages/${id}`).catch(() => {});
});

async function pin(page: Page, theme: 'light' | 'dark') {
  await page.addInitScript(name => {
    try {
      window.localStorage.setItem('kronn:tour-completed', 'true');
      window.localStorage.setItem('kronn:theme', name);
    } catch { /* storage disabled: the theme assertion below fails loudly */ }
  }, theme);
  await page.routeWebSocket(/\/api\/ws/, () => { /* never connected to the server */ });
}

/** Same box, same row: the two buttons read as halves of one control. */
async function expectPair(primary: Locator, details: Locator) {
  const a = await primary.boundingBox();
  const b = await details.boundingBox();
  if (!a || !b) throw new Error('the primary action and « Détails » must both be on screen');
  expect(Math.abs(a.height - b.height), 'same height').toBeLessThanOrEqual(1);
  expect(Math.abs(a.y - b.y), 'same row').toBeLessThanOrEqual(1);
  expect(a.x + a.width, 'Détails sits to the right of the primary action').toBeLessThanOrEqual(b.x + 1);
  expect(a.height, 'not the old small toggle').toBeGreaterThanOrEqual(28);
}

/**
 * KT-1900 — the side panel is a Drawer that slides in from the end edge: its
 * box is read once that entrance animation has run, not halfway through it.
 */
async function slidIn(panel: Locator) {
  await expect(panel).toBeVisible();
  await panel.evaluate(node => Promise.all(node.getAnimations()
    .filter(animation => Number.isFinite(animation.effect?.getComputedTiming().endTime ?? Infinity))
    .map(animation => animation.finished)));
}

/** The bottom of the app's top bar, as the app publishes it (--app-bar-h). */
async function appBarBottom(page: Page): Promise<number> {
  const bar = await page.evaluate(() => parseFloat(document.documentElement.style.getPropertyValue('--app-bar-h')) || 0);
  expect(bar, 'the app publishes its top bar').toBeGreaterThan(0);
  return bar;
}

/**
 * The shared side panel: from the app's top bar to the window's bottom edge
 * (KT-2327: it never covers the navigation), flush right, about 490px wide on
 * a desktop window, a vertical rail, ONE close button, and no tab label
 * wrapped onto a second line.
 */
async function expectSharedPanel(page: Page, panel: Locator, closeName: string, maxWidth = 520) {
  const viewport = page.viewportSize();
  await slidIn(panel);
  const box = await panel.boundingBox();
  if (!viewport || !box) throw new Error('the side panel must be on screen');
  const bar = await appBarBottom(page);
  expect(box.y, 'the panel starts under the top bar').toBeCloseTo(bar, 0);
  expect(box.height, 'the panel reaches the bottom of the window').toBeCloseTo(viewport.height - bar, 0);
  expect(box.x + box.width, 'the panel is flush with the right edge').toBeCloseTo(viewport.width, 0);
  expect(box.width, 'about 490px wide').toBeGreaterThanOrEqual(480);
  expect(box.width, 'about 490px wide').toBeLessThanOrEqual(maxWidth);
  // KT-2327 — the shell sets the width: a long unbroken line in the view wraps inside it.
  await panel.locator('.side-panel-shell-body > *').first().evaluate(view => {
    const line = document.createElement('p');
    line.dataset.longLine = '';
    line.textContent = 'x'.repeat(2000);
    view.prepend(line);
  });
  expect((await panel.boundingBox())?.width, 'a long line does not widen the panel').toBeCloseTo(box.width, 0);
  await panel.locator('[data-long-line]').evaluate(line => line.remove());
  await expect(panel.getByRole('tablist')).toHaveAttribute('aria-orientation', 'vertical');
  await expect(panel.getByRole('button', { name: /ferm/i }), 'a single close button').toHaveCount(1);
  await expect(panel.getByRole('button', { name: closeName })).toHaveCount(1);
  const lines = await panel.locator('.side-panel-shell-tab-label').evaluateAll(nodes => nodes.map(node => {
    const range = document.createRange();
    range.selectNodeContents(node);
    return range.getClientRects().length;
  }));
  expect(lines.every(count => count === 1), `every tab label is one line: ${lines}`).toBe(true);
}

/**
 * KT-1898 — « … » is the rightmost control, at the header's own right padding
 * (the same edge on both pages), and « Détails » is the control right before it.
 */
async function expectFlushRight(header: Locator, details: Locator, menu: Locator) {
  const h = await header.boundingBox();
  const d = await details.boundingBox();
  const m = await menu.boundingBox();
  if (!h || !d || !m) throw new Error('the header, « Détails » and « … » must all be on screen');
  const padding = await header.evaluate(el => parseFloat(getComputedStyle(el).paddingRight));
  expect(Math.abs(h.x + h.width - padding - (m.x + m.width)), '« … » sits on the header right padding edge').toBeLessThanOrEqual(1);
  expect(Math.abs(d.y + d.height / 2 - (m.y + m.height / 2)), '« Détails » and « … » share a row').toBeLessThanOrEqual(1);
  expect(d.x + d.width, '« Détails » sits left of « … »').toBeLessThanOrEqual(m.x + 1);
  const between = await details.evaluate((node, menuNode) => {
    const all = [...(node.closest('.ui-header-actions')?.querySelectorAll('button, a[href], summary') ?? [])]
      .filter(el => (el as HTMLElement).offsetParent !== null);
    return all.indexOf(menuNode as Element) - all.indexOf(node) - 1;
  }, await menu.elementHandle());
  expect(between, 'nothing between « Détails » and « … »').toBe(0);
}

/** The copyable id is on the title's row, right after the h1. */
async function expectIdNextToTitle(header: Locator, pill: Locator, title: string) {
  const heading = header.getByRole('heading', { level: 1 });
  await expect(heading).toHaveText(title);
  // KT-1891 — opening an object replaces the accessible list heading.
  await expect(header.page().getByRole('heading', { level: 1 })).toHaveCount(1);
  await expect(pill, 'the id is visible with no panel open').toBeVisible();
  const row = header.locator('.ui-header-title-row');
  await expect(row.locator('[data-tour-id="discussion-id-pill"], .copy-id-pill'), 'the id is on the title row').toHaveCount(1);
  const h = await heading.boundingBox();
  const p = await pill.boundingBox();
  if (!h || !p) throw new Error('the title and the id must both be on screen');
  // On the title's line, or — the title row wraps when room runs short — right under it.
  const sameLine = h.x + h.width <= p.x + 1 && Math.abs(h.y + h.height / 2 - (p.y + p.height / 2)) <= 4;
  const underIt = p.y >= h.y + h.height - 1 && p.y <= h.y + h.height + 2 * p.height;
  expect(sameLine || underIt, `the id follows the title: title ${JSON.stringify(h)}, id ${JSON.stringify(p)}`).toBe(true);
}

for (const theme of ['light', 'dark'] as const) {
  test.describe(`detail headers (${theme})`, () => {
    test.beforeEach(async ({ page }) => { await pin(page, theme); });

    test('discussion: id next to the title, Inviter + Détails side by side', async ({ request, page }) => {
      const created = await request.post('/api/discussions', {
        data: { title: `Header pair PW ${stamp} ${theme}`, agent: 'ClaudeCode', language: 'fr', initial_prompt: 'Aucun modèle ne tourne.' },
      });
      expect(created.ok()).toBe(true);
      const discId: string = (await created.json()).data.id;
      createdDiscussions.push(discId);

      const dashboard = new DashboardPage(page);
      await dashboard.goto();
      await dashboard.openDiscussion(discId);
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);

      const header = page.getByTestId('disc-room-header');
      const pill = header.locator('[data-tour-id="discussion-id-pill"]');
      await expectIdNextToTitle(header, pill, `Header pair PW ${stamp} ${theme}`);
      await expect(pill).toContainText(`#${discId.slice(0, 8)}`);
      await expect(page.getByRole('tablist', { name: 'Panneaux de la discussion' })).toHaveCount(0);

      const invite = header.locator('.disc-participants-invite-btn');
      const details = page.getByTestId('disc-header-details-btn');
      await expectPair(invite, details);
      await expectFlushRight(header, details, page.getByTestId('disc-header-menu-btn'));
      await expect(header.locator('.disc-chat-header-details')).toHaveCount(0);

      await page.screenshot({ path: `test-results/kt1530-discussion-${theme}.png` });

      await details.click();
      await expect(details).toHaveAttribute('aria-expanded', 'true');
      await expect(page.locator('#disc-settings-panel')).toBeVisible();
      // Still there, and no longer duplicated inside the panel.
      await expect(page.locator('[data-tour-id="discussion-id-pill"]')).toHaveCount(1);

      const panel = page.getByTestId('panel-switcher');
      await expectSharedPanel(page, panel, 'Fermer les panneaux');
      await expect(panel.getByRole('heading', { name: `Header pair PW ${stamp} ${theme}` })).toBeVisible();
      await page.screenshot({ path: `test-results/kt1532-discussion-panel-${theme}.png` });
    });

    test('Artifact: id next to the title, Synchroniser + Détails, metadata in Infos and a stable width for linked workflows', async ({ request, page }) => {
      const created = await request.post('/api/pages', {
        data: {
          title: `Header pair Artifact PW ${stamp} ${theme}`,
          html: '<h1>KT-1530</h1>',
          datasets: Array.from({ length: 23 }, (_, index) => ({
            name: `daily_statistics_${index}`, kind: 'snapshot', initial: { total: index },
          })),
        },
      });
      expect(created.ok()).toBe(true);
      const { id: pageId, revision, data_revision } = (await created.json()).data;
      createdPages.push(pageId);
      // A long unbroken name next to a disabled badge and a list taller than the viewport.
      const linked = Array.from({ length: 27 }, (_, index) => ({
        id: `workflow-${index}`,
        name: index === 0 ? 'W'.repeat(65) : `Daily statistics report ${index}`,
        enabled: index !== 0,
        step_names: ['Publish'],
      }));
      await page.route(`**/api/pages/${pageId}/workflows`, route =>
        route.fulfill({ json: { success: true, data: linked, error: null } }));

      await page.goto(`/pages/${encodeURIComponent(pageId)}`);
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);

      const header = page.locator('.live-pages-viewer-header');
      const pill = header.locator('.copy-id-pill');
      await expectIdNextToTitle(header, pill, `Header pair Artifact PW ${stamp} ${theme}`);
      await expect(pill).toContainText(`#${pageId.slice(0, 8)}`);
      await expect(page.locator('#live-page-side-panel')).toHaveCount(0);

      const sync = page.getByTestId('live-page-refresh-menu');
      const details = page.getByTestId('live-page-header-details-toggle');
      await expectPair(sync, details);
      await expectFlushRight(header, details, page.getByTestId('live-page-header-menu'));
      // The freshness is visible text right before « Synchroniser », not only a tooltip.
      const fresh = page.getByTestId('live-page-sync-freshness');
      await expect(fresh).toBeVisible();
      const f = await fresh.boundingBox();
      const sb = await sync.boundingBox();
      if (!f || !sb) throw new Error('freshness and sync must be on screen');
      expect(f.x + f.width, 'freshness sits left of Synchroniser').toBeLessThanOrEqual(sb.x + 1);
      // No third header row.
      await expect(header.locator('.disc-chat-header-details')).toHaveCount(0);

      await page.screenshot({ path: `test-results/kt1530-artifact-${theme}.png` });

      await details.click();
      const panel = page.locator('#live-page-side-panel');
      await expect(panel).toBeVisible();
      await expect(panel.getByRole('tab', { name: 'Infos', exact: true })).toHaveAttribute('aria-selected', 'true');
      await expect(panel).toContainText(`Version du HTML : ${revision.revision} · version des données : ${data_revision}`);
      await expect(panel.locator('.live-page-slug-pill')).toBeVisible();
      await page.screenshot({ path: `test-results/kt1530-artifact-panel-${theme}.png` });

      await expectSharedPanel(page, panel, 'Fermer le panneau latéral', 560);

      const infoBox = await panel.boundingBox();
      await panel.getByRole('tab', { name: 'Workflows liés', exact: true }).click();
      const workflows = panel.getByRole('tabpanel', { name: 'Workflows liés' });
      await expect(workflows.getByTestId('live-page-sync-workflows').getByRole('link')).toHaveCount(linked.length);
      await expect(workflows.getByTestId('live-page-sync-datasets').getByRole('listitem')).toHaveCount(23);
      await expectSharedPanel(page, panel, 'Fermer le panneau latéral', 560);
      expect((await panel.boundingBox())?.width, 'same width as Infos').toBeCloseTo(infoBox?.width ?? 0, 0);
      const body = workflows.locator('.live-pages-sync-body');
      expect(await body.evaluate(view => view.scrollWidth <= view.clientWidth), 'no horizontal overflow').toBe(true);
      const longLink = workflows.getByRole('link', { name: linked[0].name });
      expect(await longLink.evaluate(link => link.scrollWidth > link.clientWidth), 'the long name is ellipsized').toBe(true);
      await page.screenshot({ path: `test-results/kt1532-artifact-panel-sync-${theme}.png` });
    });
  });
}

/** Every point sampled on the panel hits the panel itself, not the mobile sidebar or the page. */
async function expectPanelOnTop(panel: Locator) {
  const covered = await panel.evaluate(node => {
    const box = node.getBoundingClientRect();
    return [[0.5, 0.05], [0.5, 0.5], [0.5, 0.95], [0.05, 0.5], [0.95, 0.5]]
      .filter(([fx, fy]) => !node.contains(document.elementFromPoint(box.x + box.width * fx, box.y + box.height * fy)))
      .length;
  });
  expect(covered, 'the panel is on top of the page and of the mobile sidebar').toBe(0);
}

test.describe('side panel in a narrow window (KT-1532)', () => {
  test.beforeEach(async ({ page }) => {
    await pin(page, 'light');
    await page.setViewportSize({ width: 400, height: 760 });
  });

  test('discussion: the panel fills the window under the top bar, above the mobile sidebar, and closes once', async ({ request, page }) => {
    const created = await request.post('/api/discussions', {
      data: { title: `Narrow panel PW ${stamp}`, agent: 'ClaudeCode', language: 'fr', initial_prompt: 'Aucun modèle ne tourne.' },
    });
    expect(created.ok()).toBe(true);
    const discId: string = (await created.json()).data.id;
    createdDiscussions.push(discId);

    const dashboard = new DashboardPage(page);
    await dashboard.goto();
    await dashboard.openDiscussion(discId);
    await page.getByTestId('disc-header-details-btn').click();

    const panel = page.getByTestId('panel-switcher');
    await expect(panel).toBeVisible();
    await slidIn(panel);
    const bar = await appBarBottom(page);
    expect(await panel.boundingBox()).toMatchObject({ x: 0, y: bar, width: 400, height: 760 - bar });
    await expectPanelOnTop(panel);
    await expect(panel.getByRole('button', { name: /ferm/i })).toHaveCount(1);
    await page.screenshot({ path: 'test-results/kt1532-discussion-panel-narrow.png' });

    await page.getByTestId('panel-open-toggle').click();
    await expect(panel).toHaveCount(0);
    // The sidebar is reachable again, and opening it leaves no panel under it.
    // KT-1898 — under 640 px the header's back arrow is the way to the list.
    await page.getByTestId('disc-room-header').getByRole('button', { name: 'Retour à la liste' }).click();
    await expect(page.locator('.disc-sidebar')).toBeVisible();
    await expect(page.getByTestId('panel-switcher')).toHaveCount(0);
  });

  test('Artifact: the panel fills the window under the top bar', async ({ request, page }) => {
    const created = await request.post('/api/pages', {
      data: { title: `Narrow Artifact PW ${stamp}`, html: '<h1>KT-1532</h1>' },
    });
    expect(created.ok()).toBe(true);
    const pageId: string = (await created.json()).data.id;
    createdPages.push(pageId);

    await page.goto(`/pages/${encodeURIComponent(pageId)}`);
    // A narrow window starts on the full-screen Artifact list: pick the Artifact.
    const details = page.getByTestId('live-page-header-details-toggle');
    if (!await details.isVisible()) await page.getByText(`Narrow Artifact PW ${stamp}`).first().click();
    await details.click();
    const panel = page.locator('#live-page-side-panel');
    await expect(panel).toBeVisible();
    await slidIn(panel);
    const bar = await appBarBottom(page);
    expect(await panel.boundingBox()).toMatchObject({ x: 0, y: bar, width: 400, height: 760 - bar });
    await expectPanelOnTop(panel);
    await expect(panel.getByRole('button', { name: /ferm/i })).toHaveCount(1);
  });
});
