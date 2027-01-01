import type { Page } from '@playwright/test';
import { expect, test } from '../fixtures/kronn-fixture';
import { stubBootEndpoints } from '../fixtures/api-stubs';

type State = { load(): Promise<unknown>; save(value: unknown): Promise<unknown>; clear(): Promise<unknown> };
type Frame = Window & { kronn: { state: State } };
const inside = (page: Page) => page.frameLocator('[data-testid="standalone-live-page-frame"]').locator('h1');
const load = (page: Page) => inside(page).evaluate(() => (window as unknown as Frame).kronn.state.load());

test('one shared save per Artifact survives a new document and an independent browser', async ({ browser, launchOptions, page }) => {
  const create = async () => {
    const response = await page.request.post('/api/pages', { data: { title: 'State ' + crypto.randomUUID(), html: '<h1>One</h1>' } });
    const answer = await response.json();
    expect(answer.success, answer.error).toBe(true);
    return answer.data.id as string;
  };
  const id = await create();
  const url = '/standalone/pages/' + id;
  await page.goto(url);
  expect(await load(page)).toBeNull();
  // As JSON.stringify does: a key left undefined is left out.
  await inside(page).evaluate(() => (window as unknown as Frame).kronn.state.save({ v: 0, missing: undefined }));
  expect(await load(page)).toEqual({ v: 0 });
  const value = { v: 1, selection: 'é 🌕', progress: [0, false, null], text: 'a'.repeat(41556) };
  await inside(page).evaluate((_, data) => (window as unknown as Frame).kronn.state.save(data), value);
  const refused = await inside(page).evaluate(async () => {
    const { state } = (window as unknown as Frame).kronn;
    const circular: { self?: unknown } = {};
    circular.self = circular;
    const values = ['é'.repeat(500_000), Infinity, circular, new Date(), 1n];
    return Promise.all(values.map(bad => state.save(bad).then(() => 'accepted', error => error.code)));
  });
  expect(refused).toEqual(['too_large', 'invalid_json', 'invalid_json', 'invalid_json', 'invalid_json']);
  await page.reload();
  expect(await load(page)).toEqual(value);
  const updated = await page.request.put('/api/pages/' + id + '/html', { data: { html: '<h1>Two</h1>' } });
  expect((await updated.json()).success).toBe(true);
  // A second browser also works on hosts that run Chromium in single-process mode.
  const other = await browser.browserType().launch(launchOptions);
  try {
    const second = await other.newPage();
    await stubBootEndpoints(second);
    await second.goto(new URL(url, page.url()).href);
    await expect(inside(second)).toHaveText('Two');
    expect(await load(second)).toEqual(value);
    await page.goto('/standalone/pages/' + await create());
    expect(await load(page)).toBeNull();
    await inside(second).evaluate(() => (window as unknown as Frame).kronn.state.clear());
    await page.goto(url);
    expect(await load(page)).toBeNull();
  } finally {
    await other.close();
  }
});
