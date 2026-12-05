/**
 * KT-1896 — a favourite on the lists is the object's `pinned`, written through
 * its API. On Tasks: the star survives a browser with nothing stored, and a set
 * an older version left in this browser is sent once at start, then forgotten.
 */

import { type APIRequestContext } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';

const LEGACY_KEY = 'kronn:collection-favorites:planning';
const created: string[] = [];

test.afterAll(async ({ request }) => {
  for (const id of created) {
    await request.patch(`/api/planning/tasks/${id}`, { data: { status: 'archived' } }).catch(() => {});
  }
});

async function createTask(request: APIRequestContext, title: string): Promise<string> {
  const response = await request.post('/api/planning/tasks', { data: { title, status: 'todo' } });
  const body = await response.json();
  expect(body.success, JSON.stringify(body)).toBe(true);
  created.push(body.data.id);
  return body.data.id as string;
}

async function pinnedOnServer(request: APIRequestContext, id: string): Promise<boolean> {
  const body = await (await request.get(`/api/planning/tasks/${id}`)).json();
  return body.data.pinned as boolean;
}

test('a task favourite is stored on the task, not in the browser', async ({ page, request }) => {
  const title = `KT-1896 favourite ${Date.now()}`;
  const id = await createTask(request, title);
  await page.goto('/planning');

  await page.getByRole('button', { name: `Ajouter aux favoris · ${title}` }).first().click();
  await expect.poll(() => pinnedOnServer(request, id)).toBe(true);
  expect(await page.evaluate(key => localStorage.getItem(key), LEGACY_KEY)).toBeNull();

  // Nothing of it is kept here: a browser with empty storage shows it too.
  await page.evaluate(() => localStorage.clear());
  await page.reload();
  const favorite = page.locator(`[data-section-id="favorites"] [data-row-id="${id}"]`);
  await expect(favorite).toBeVisible();

  await favorite.getByRole('button', { name: `Retirer des favoris · ${title}` }).click();
  await expect.poll(() => pinnedOnServer(request, id)).toBe(false);
  await expect(favorite).toHaveCount(0);
});

test('a set an older version left in this browser becomes pins once', async ({ page, request }) => {
  const id = await createTask(request, `KT-1896 legacy ${Date.now()}`);
  await page.addInitScript(([key, value]) => {
    // Seed before the first load only: the reload below must find it gone.
    if (sessionStorage.getItem('kt1896-seeded')) return;
    localStorage.setItem(key, value);
    sessionStorage.setItem('kt1896-seeded', '1');
  }, [LEGACY_KEY, JSON.stringify([id])] as const);

  await page.goto('/planning');
  await expect.poll(() => pinnedOnServer(request, id)).toBe(true);
  await expect.poll(() => page.evaluate(key => localStorage.getItem(key), LEGACY_KEY)).toBeNull();
  await expect(page.locator(`[data-section-id="favorites"] [data-row-id="${id}"]`)).toBeVisible();

  await page.reload();
  await expect(page.locator(`[data-section-id="favorites"] [data-row-id="${id}"]`)).toBeVisible();
});
