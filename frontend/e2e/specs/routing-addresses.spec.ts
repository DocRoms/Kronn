/**
 * Routing — every view has an address, and the address is the truth.
 *
 * Real browser, real backend: the pages, the resources open in them, Back and
 * Forward, a reload, and the links written before pages had addresses. The
 * fixtures are created through the API so the spec owns what it opens.
 */
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { test, expect } from '../fixtures/kronn-fixture';
import type { APIRequestContext, Locator, Page, Request } from '@playwright/test';
import { DashboardPage } from '../pages/DashboardPage';
import { WorkflowsPage } from '../pages/WorkflowsPage';

const stamp = Date.now();
const discA = { id: '', title: `Routing A ${stamp}` };
const discB = { id: '', title: `Routing B ${stamp}` };
let taskId = '';
const taskTitle = `Routing task ${stamp}`;
let qpId = '';
const qpName = `Routing prompt ${stamp}`;
let projectId = '';
const projectName = `Routing project ${stamp}`;
let artifactId = '';
const artifactTitle = `Routing artifact ${stamp}`;

async function created(request: APIRequestContext, path: string, data: unknown): Promise<{ id: string }> {
  const response = await request.post(path, { data });
  expect(response.ok(), `${path} answered ${response.status()}`).toBe(true);
  const body = await response.json();
  expect(body?.success, `${path}: ${JSON.stringify(body?.error)}`).toBe(true);
  return body.data;
}

test.beforeAll(async ({ request }) => {
  const discussion = (title: string) => created(request, '/api/discussions', {
    title, agent: 'Codex', language: 'fr', initial_prompt: 'Routing fixture, no agent.', no_agent: true,
  });
  discA.id = (await discussion(discA.title)).id;
  discB.id = (await discussion(discB.title)).id;
  taskId = (await created(request, '/api/planning/tasks', { title: taskTitle })).id;
  qpId = (await created(request, '/api/quick-prompts', {
    name: qpName, prompt_template: 'Say hello to {{name}}', agent: 'Codex',
  })).id;
  // An Artifact linked to a discussion, for its links to other pages.
  artifactId = (await created(request, '/api/pages', { title: artifactTitle, html: '<h1>Routing</h1>', datasets: [] })).id;
  await created(request, `/api/pages/${artifactId}/discussions`, { discussion_id: discB.id, relation: 'attached' });
  // A project needs a folder the backend may scan: only inside an owned
  // repositories directory (the sandbox launcher sets one).
  const reposBase = process.env.KRONN_REPOS_DIR ?? '';
  if (reposBase && existsSync(reposBase)) {
    const folder = mkdtempSync(join(reposBase, 'routing-'));
    mkdirSync(join(folder, '.git'));
    writeFileSync(join(folder, 'README.md'), '# routing fixture\n');
    projectId = (await created(request, '/api/projects/add-folder', { path: folder, name: projectName })).id;
  }
});

const current = (page: Page, tourId: string) => page.locator(`[data-tour-id="${tourId}"]`);
/** The open discussion's title: the h1 of its detail header (KT-1898). */
const discussionTitle = (page: Page) => page.getByTestId('disc-room-header').getByRole('heading', { level: 1 });

/**
 * Where Projects ends up, read from the backend now: other specs share it and
 * may have left projects. With a project, the page opens the first of its
 * sorted list and replaces the address; without one, `/projects` is final.
 */
async function projectsSettle(request: APIRequestContext): Promise<{ address: RegExp; view: string }> {
  const response = await request.get('/api/projects');
  expect(response.ok(), `/api/projects answered ${response.status()}`).toBe(true);
  const body = await response.json();
  return Array.isArray(body?.data) && body.data.length > 0
    ? { address: /\/projects\/[^/]+$/, view: '.project-detail-header' }
    : { address: /\/projects$/, view: '.collection-shell-detail .ui-empty-state[data-kind="nothingSelected"]' };
}

/** Waits for another tab's document request, not `waitForEvent('page')`: Playwright can
 *  leave a tab Chromium opened and loaded unreported (CI, KT-1589). This tab must stay. */
async function expectOpensInNewTab(page: Page, pathname: string, click: () => Promise<void>) {
  const here = page.url();
  const sameTab: string[] = [];
  const onRequest = (request: Request) => {
    if (request.isNavigationRequest() && request.frame() === page.mainFrame()) sameTab.push(request.url());
  };
  page.on('request', onRequest);
  try {
    await Promise.all([
      page.context().waitForEvent('request', (request) => (
        request.isNavigationRequest() && new URL(request.url()).pathname === pathname
      )),
      click(),
    ]);
  } finally {
    page.off('request', onRequest);
  }
  expect(sameTab, 'the click navigated this tab instead of opening another').toEqual([]);
  expect(page.url()).toBe(here);
}

/** Opens `start`, then waits for Projects' final state: the view, then the address, with no history entry added. */
async function expectProjectsSettled(page: Page, request: APIRequestContext, start: string) {
  const settle = await projectsSettle(request);
  await page.goto(start);
  const depth = await page.evaluate(() => window.history.length);
  await expect(current(page, 'nav-projects')).toHaveAttribute('aria-current', 'page');
  await expect(page.locator(settle.view)).toBeVisible();
  await expect(page).toHaveURL(settle.address);
  // The page's own pick replaced the entry: Back leaves Projects.
  expect(await page.evaluate(() => window.history.length)).toBe(depth);
}

test.describe('Routing — addresses', () => {
  test('every page opens at its own address, and the nav says so', async ({ page, request }) => {
    await expectProjectsSettled(page, request, '/projects');
    // The others keep the address they were opened at: in a fresh browser
    // context no last visit is remembered for them to restore.
    for (const [path, nav, landed = path] of [
      ['/discussions', 'nav-discussions'], ['/planning', 'nav-planning'],
      ['/workflows', 'nav-workflows'], ['/plugins', 'nav-mcps'],
      // KT-1923 — `/config` opens the first sub-page of Settings.
      ['/config', 'nav-settings', '/config/you'],
    ] as const) {
      await page.goto(path);
      await expect(current(page, nav)).toHaveAttribute('aria-current', 'page');
      await expect.poll(() => new URL(page.url()).pathname).toBe(landed);
    }
  });

  test('the bare and unknown addresses land on Projects', async ({ page, request }) => {
    for (const start of ['/', '/nowhere/at/all']) {
      await expectProjectsSettled(page, request, start);
    }
  });

  test('the nav writes the address; Back and Forward follow it', async ({ page }) => {
    const dashboard = new DashboardPage(page);
    await page.goto('/projects');
    await current(page, 'nav-planning').click();
    await page.waitForURL(/\/planning$/);
    await dashboard.openWorkflows();
    await page.waitForURL(/\/workflows/);

    await page.goBack();
    await page.waitForURL(/\/planning$/);
    await expect(current(page, 'nav-planning')).toHaveAttribute('aria-current', 'page');

    await page.goForward();
    await page.waitForURL(/\/workflows/);
    await expect(current(page, 'nav-workflows')).toHaveAttribute('aria-current', 'page');
  });

  test('a discussion address opens the discussion, and a reload keeps it', async ({ page }) => {
    await page.goto(`/discussions/${discA.id}`);
    await expect(discussionTitle(page)).toContainText(discA.title);

    await page.reload();
    await expect(discussionTitle(page)).toContainText(discA.title);
    expect(new URL(page.url()).pathname).toBe(`/discussions/${discA.id}`);
  });

  test('picking a discussion writes its address, a step Back undoes', async ({ page }) => {
    await page.goto(`/discussions/${discA.id}`);
    await expect(discussionTitle(page)).toContainText(discA.title);

    await page.locator(`[data-row-id="${discB.id}"] .collection-row-open`).first().click();
    await page.waitForURL(new RegExp(`/discussions/${discB.id}$`));
    await expect(discussionTitle(page)).toContainText(discB.title);

    await page.goBack();
    await page.waitForURL(new RegExp(`/discussions/${discA.id}$`));
    await expect(discussionTitle(page)).toContainText(discA.title);
  });

  test('a modified or middle click opens a page or a row in a new tab, and leaves this one where it is', async ({ page }) => {
    await page.goto(`/discussions/${discA.id}`);
    await expect(discussionTitle(page)).toContainText(discA.title);

    // A nav tab is a link: Ctrl/Cmd-click is the browser's own new tab.
    await expectOpensInNewTab(page, '/planning', () => current(page, 'nav-planning').click({ modifiers: ['ControlOrMeta'] }));

    // A sidebar row keeps its element; the app opens the new tab itself.
    const row = page.locator(`[data-row-id="${discB.id}"] .collection-row-open`).first();
    await expectOpensInNewTab(page, `/discussions/${discB.id}`, () => row.click({ modifiers: ['ControlOrMeta'] }));
    await expectOpensInNewTab(page, `/discussions/${discB.id}`, () => row.click({ button: 'middle' }));

    // This tab never moved.
    expect(new URL(page.url()).pathname).toBe(`/discussions/${discA.id}`);
    await expect(discussionTitle(page)).toContainText(discA.title);
  });

  test('an Artifact\'s related discussion is a link: a plain click follows it here, a modified or middle click opens it beside', async ({ page }) => {
    await page.goto(`/pages/${artifactId}`);
    const link = page.locator(`.live-pages-workflows a[href="/discussions/${discB.id}"]`);
    await expect(link).toContainText(discB.title);

    const clicks: NonNullable<Parameters<Locator['click']>[0]>[] = [{ modifiers: ['ControlOrMeta'] }, { button: 'middle' }];
    for (const options of clicks) {
      await expectOpensInNewTab(page, `/discussions/${discB.id}`, () => link.click(options));
      // This tab never moved.
      expect(new URL(page.url()).pathname).toBe(`/pages/${artifactId}`);
    }

    await link.click();
    await page.waitForURL(new RegExp(`/discussions/${discB.id}$`));
    await expect(discussionTitle(page)).toContainText(discB.title);
    await page.goBack();
    await page.waitForURL(new RegExp(`/pages/${artifactId}$`));
    await expect(link).toContainText(discB.title);
  });

  test('a planning task address opens its detail, and a reload keeps it', async ({ page }) => {
    await page.goto(`/planning/${taskId}`);
    await expect(page.locator('.planning-detail-title')).toHaveValue(taskTitle);

    await page.reload();
    await expect(page.locator('.planning-detail-title')).toHaveValue(taskTitle);
    expect(new URL(page.url()).pathname).toBe(`/planning/${taskId}`);
  });

  test('the Automation tab and resource are in the address', async ({ page }) => {
    const workflows = new WorkflowsPage(page);
    await page.goto(`/workflows/qp/${qpId}`);
    await expect(page.locator('.automation-viewer .qp-card[data-detail="true"]')).toContainText(qpName);

    await page.reload();
    await expect(page.locator('.automation-viewer .qp-card[data-detail="true"]')).toContainText(qpName);

    // The reader's choice of a tab moves the address; Back brings the prompt back.
    await workflows.selectKind('quickApis');
    await page.waitForURL(/\/workflows\/qa$/);
    await page.goBack();
    await page.waitForURL(new RegExp(`/workflows/qp/${qpId}$`));
    await expect(page.locator('.automation-viewer .qp-card[data-detail="true"]')).toContainText(qpName);
  });

  test('a project address opens the project, and the legacy #project- link redirects there', async ({ page }) => {
    test.skip(!projectId, 'needs an owned repositories directory (KRONN_REPOS_DIR)');
    await page.goto(`/projects/${projectId}`);
    await expect(page.locator('.project-detail-header')).toContainText(projectName);

    await page.goto(`/#project-${projectId}`);
    await page.waitForURL(new RegExp(`/projects/${projectId}$`));
    expect(new URL(page.url()).hash).toBe('');
    await expect(page.locator('.project-detail-header')).toContainText(projectName);
  });

  test('the links written before pages had addresses still land right', async ({ page }) => {
    await page.goto(`/#discussion-${discA.id}`);
    await page.waitForURL(new RegExp(`/discussions/${discA.id}$`));
    expect(new URL(page.url()).hash).toBe('');
    await expect(discussionTitle(page)).toContainText(discA.title);

    await page.goto('/planning#config');
    await page.waitForURL(/\/config\/you$/);
    await expect(current(page, 'nav-settings')).toHaveAttribute('aria-current', 'page');

    await page.goto(`/#discussions/mosaic?discussion=${discA.id}&discussion=${discB.id}&layout=two-columns`);
    await page.waitForURL(/\/standalone\/discussions\/mosaic\?/);
    const url = new URL(page.url());
    expect(url.searchParams.getAll('discussion')).toEqual([discA.id, discB.id]);
    expect(url.searchParams.get('layout')).toBe('two-columns');
    await expect(page.locator('main.discussion-mosaic')).toBeVisible();
    await expect(current(page, 'nav-projects')).toHaveCount(0);
  });
});

// KT-2320, KT-2394, KT-2398. Exercise the rendered layout, including the
// measured two-row app bar and the layer actually receiving the last tap.
test.describe('phone discussion navigation', () => {
  test.use({ hasTouch: true });

  for (const [width, height] of [[360, 740], [400, 860], [640, 860]]) {
    test(`phone discussion navigation and creation at ${width}px`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      const drawer = page.locator('.disc-sidebar[data-mobile="true"]');
      await page.goto(`/discussions/${discA.id}`);
      await expect(discussionTitle(page)).toContainText(discA.title);
      await expect(drawer).toBeHidden();

      await page.goto('/discussions');
      await expect(drawer).toBeVisible();
      await expect(page.locator('.dash-nav-tabs a')).toHaveCount(7);
      const tabs = page.locator('.dash-nav a, .dash-nav button');
      await expect.poll(() => tabs.evaluateAll(items => items.every(item => {
        const rect = item.getBoundingClientRect();
        return rect.width >= 44 && rect.height >= 44 && rect.left >= 0 && rect.right <= innerWidth
          && [rect.left + 1, rect.right - 1].every(x =>
            item.contains(document.elementFromPoint(x, rect.top + rect.height / 2)));
      }))).toBe(true);

      await drawer.locator('.collection-shell-create').tap();
      const card = page.locator('.disc-new-card');
      await expect(card).toBeVisible();
      await expect.poll(() => card.evaluate(element => {
        const rect = element.getBoundingClientRect();
        const sidebar = document.querySelector('.disc-sidebar[data-mobile="true"]')?.getBoundingClientRect();
        return rect.top === sidebar?.top && rect.bottom === innerHeight
          && element.contains(document.elementFromPoint(innerWidth / 2, innerHeight - 1));
      })).toBe(true);
    });
  }
});
