/**
 * KT-2499 — a selected row whose name overflows kept a title box scrolled past
 * its ellipsis, so it painted no name. The box clips instead of hiding: nothing
 * can scroll it any more, and the start of the name stays in view.
 */

import { readFileSync } from 'node:fs';
import { type APIRequestContext, type Page } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';

const LONG_NAME = 'KT-2499 a selected row keeps the start of a name far longer than the sidebar row can show';
const cleanups: Array<(request: APIRequestContext) => Promise<unknown>> = [];

test.afterAll(async ({ request }) => {
  for (const cleanup of cleanups) await cleanup(request).catch(() => undefined);
});

async function createWorkflow(request: APIRequestContext): Promise<string> {
  const response = await request.post('/api/workflows', {
    data: {
      name: `${LONG_NAME} ${Date.now()}`,
      project_id: null,
      trigger: { type: 'Manual' },
      steps: [{
        name: 'only_step',
        step_type: { type: 'JsonData' },
        agent: 'ClaudeCode',
        prompt_template: '',
        mode: { type: 'Normal' },
        json_data_payload: { purpose: 'KT-2499 row title' },
      }],
    },
  });
  const body = await response.json();
  expect(body.success, JSON.stringify(body)).toBe(true);
  const id = body.data.id as string;
  cleanups.push(request => request.delete(`/api/workflows/${id}`));
  return id;
}

async function createTask(request: APIRequestContext): Promise<string> {
  const response = await request.post('/api/planning/tasks', { data: { title: `${LONG_NAME} ${Date.now()}`, status: 'todo' } });
  const body = await response.json();
  expect(body.success, JSON.stringify(body)).toBe(true);
  const id = body.data.id as string;
  cleanups.push(request => request.patch(`/api/planning/tasks/${id}`, { data: { status: 'archived' } }));
  return id;
}

/** Selects the row, then tries what scrolled it (a script, a focus, a find). */
async function expectSelectedTitleKeepsItsStart(page: Page, rowSelector: string) {
  const row = page.locator(rowSelector).first();
  await row.locator('.collection-row-open').click();
  await expect(row).toHaveAttribute('data-selected', 'true');
  const box = row.locator('.collection-row-title-text');
  const measure = await box.evaluate(node => {
    node.scrollLeft = node.scrollWidth;
    node.lastElementChild?.scrollIntoView({ block: 'nearest', inline: 'end' });
    return {
      scrollLeft: node.scrollLeft,
      overflowing: node.scrollWidth > node.clientWidth,
      textOverflow: getComputedStyle(node).textOverflow,
    };
  });
  expect(measure.overflowing, 'the name must overflow for the check to mean anything').toBe(true);
  expect(measure.textOverflow).toBe('ellipsis');
  expect(measure.scrollLeft).toBe(0);
}

for (const theme of ['light', 'dark'] as const) {
  test.describe(`selected collection row, ${theme} theme`, () => {
    test.beforeEach(async ({ page }) => {
      await page.addInitScript(name => localStorage.setItem('kronn:theme', name), theme);
    });

    test('a workflow row keeps the start of its long name', async ({ page, request }) => {
      const id = await createWorkflow(request);
      await page.goto('/workflows');
      await expectSelectedTitleKeepsItsStart(page, `[data-row-id="workflows:${id}"]`);
    });

    test('a task row keeps the start of its long title', async ({ page, request }) => {
      const id = await createTask(request);
      await page.goto('/planning');
      await expectSelectedTitleKeepsItsStart(page, `[data-row-id="${id}"]`);
    });
  });
}

// The same check on the shipped row markup and CSS alone, with no backend.
test('the title box of a selected row cannot be scrolled past its start', async ({ page }) => {
  const styles = ['../../src/styles/tokens.css', '../../src/components/CollectionRow.css']
    .map(path => readFileSync(new URL(path, import.meta.url), 'utf8')).join('\n');
  await page.setViewportSize({ width: 1280, height: 400 });
  await page.setContent(`<style>* { box-sizing: border-box; } ul { width: 320px; padding: 0; }</style>
    <ul><li class="collection-row" data-row-id="workflows:wf-1" data-selected="true">
      <div class="collection-row-inner">
        <button type="button" class="collection-shell-row-button collection-row-open" aria-current="true">
          <span class="collection-row-body">
            <span class="collection-row-title"><span class="collection-row-name">
              <span class="collection-row-title-text"><span class="matrix-text">${LONG_NAME}</span></span>
            </span></span>
            <span class="collection-row-meta">Manuel · 20 étapes</span>
          </span>
        </button>
      </div>
    </li></ul>`);
  await page.addStyleTag({ content: styles });
  await expectSelectedTitleKeepsItsStart(page, '[data-row-id="workflows:wf-1"]');
});
