/**
 * KT-2559 — a design warning (here: an on_result rule on a signal the Exec
 * step never emits) is shown on the workflow page, in the page's language, as
 * advice apart from the blockers. Zero tokens: nothing runs.
 */
import { test, expect } from '../fixtures/kronn-fixture';

test('the workflow page shows the readiness warnings apart from the blockers', async ({ page, request }) => {
  const created = await request.post('/api/workflows', {
    data: {
      name: `Warnings e2e ${Date.now()}`,
      project_id: null,
      trigger: { type: 'Manual' },
      exec_allowlist: ['echo'],
      steps: [{
        name: 'check',
        step_type: { type: 'Exec' },
        agent: 'ClaudeCode',
        prompt_template: '',
        mode: { type: 'Normal' },
        exec_command: 'echo',
        exec_args: ['hi'],
        on_result: [{ contains: 'DONE', action: { type: 'Stop' } }],
      }],
    },
  });
  const body = await created.json();
  expect(body.success, JSON.stringify(body)).toBe(true);
  const id = body.data.id as string;
  try {
    await page.goto(`/workflows/${id}`);
    const panel = page.getByTestId('readiness-warnings');
    await expect(panel).toBeVisible({ timeout: 15_000 });
    // French, the language of the fixture UI, and the step it names.
    await expect(panel).toContainText('Avertissements de conception');
    await expect(panel).toContainText('check');
    await expect(panel).toContainText("Ce qu'il faut changer");
    // Advice, not a refusal: the blockers' alert is not on the page.
    await expect(page.locator('.wf-unsafe-panel')).toHaveCount(0);
  } finally {
    await request.delete(`/api/workflows/${id}`);
  }
});
