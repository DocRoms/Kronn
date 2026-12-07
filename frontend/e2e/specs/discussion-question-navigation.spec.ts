/**
 * Browser E2E — a room's pending decision cards lead to one another (KT-2287),
 * and its banner refuses them all at once (KT-2288).
 *
 * Hermetic: the room, its questions and the decline endpoint are stubbed.
 */
import type { Page } from '@playwright/test';
import { test, expect } from '../fixtures/kronn-fixture';
import type { Discussion, DiscussionMessage, DiscussionQuestion } from '../../src/types/generated';
import { DashboardPage } from '../pages/DashboardPage';

const DISC_ID = 'e2e-question-navigation';
const TITLE = 'E2E Question Navigation';
const QUESTIONS = [
  'Quel moteur de cache pour les vignettes ?',
  'Faut-il garder l’ancien format d’export ?',
  'Qui relit la migration des tarifs ?',
];
const options = [
  { id: 'a', label: 'Option A', description: null },
  { id: 'b', label: 'Option B', description: null },
];
const filler = Array.from({ length: 12 }, (_, line) =>
  `Étape ${line + 1} : le lot avance, rien à décider ici.`).join('\n\n');

const msgId = (index: number) => `e2e-nav-msg-${index}`;
const questionId = (index: number) => `question:${msgId(index)}:0`;

function question(index: number, refused: boolean): DiscussionQuestion {
  return {
    id: questionId(index), discussion_id: DISC_ID, source_message_id: msgId(index), fence_index: 0,
    key: `e2e-nav-${index}`, question: QUESTIONS[index], context: null, td_errors: null,
    options, items: [], multiple: false, recommended_option_ids: [], task_ref: null,
    requester_workflow_step: null, resume: null,
    state: refused ? 'cancelled' : 'pending',
    answer: null,
    cancellation: refused
      ? { author_pseudo: 'Romu', cancelled_at: '2026-12-07T10:00:00Z', relayed_answers: false }
      : null,
    created_at: `2026-12-07T09:0${index}:00Z`, updated_at: `2026-12-07T09:0${index}:00Z`,
  } as DiscussionQuestion;
}

function message(index: number): DiscussionMessage {
  return {
    id: msgId(index),
    role: 'Agent',
    content: [
      filler,
      '',
      '```kronn-question',
      JSON.stringify({ version: 1, key: `e2e-nav-${index}`, question: QUESTIONS[index], options }),
      '```',
    ].join('\n'),
    agent_type: 'ClaudeCode',
    timestamp: `2026-12-07T09:0${index}:00Z`,
    tokens_used: 0,
    auth_mode: null,
    author_pseudo: null,
    kind: 'standard',
    lint_report: null,
  } as DiscussionMessage;
}

function room(): Discussion {
  const messages = QUESTIONS.map((_, index) => message(index));
  return {
    id: DISC_ID, project_id: null, title: TITLE, agent: 'ClaudeCode', language: 'fr',
    participants: ['ClaudeCode'], messages, message_count: messages.length,
    non_system_message_count: messages.length, archived: false, pinned: false, workspace_mode: 'Direct',
    created_at: '2026-12-07T09:00:00Z', updated_at: '2026-12-07T09:03:00Z',
  } as Discussion;
}

const envelope = (data: unknown) => JSON.stringify({ success: true, data, error: null });

async function openRoom(page: Page, refused: Set<string>, declined: string[]) {
  await page.route('**/api/discussions', route => {
    if (route.request().method() !== 'GET') return route.continue();
    return route.fulfill({ status: 200, contentType: 'application/json', body: envelope([room()]) });
  });
  await page.route(`**/api/discussions/${DISC_ID}`, route => {
    if (route.request().method() !== 'GET') return route.continue();
    return route.fulfill({ status: 200, contentType: 'application/json', body: envelope(room()) });
  });
  await page.route(`**/api/discussions/${DISC_ID}/poll*`, route =>
    route.fulfill({ status: 200, contentType: 'application/json', body: envelope({ revision: 'r-1', detail: room() }) }));
  await page.route(`**/api/discussions/${DISC_ID}/questions`, route => {
    const list = QUESTIONS.map((_, index) => question(index, refused.has(questionId(index))));
    return route.fulfill({
      status: 200,
      contentType: 'application/json',
      body: envelope({ questions: list, pending_count: list.filter(q => q.state === 'pending').length }),
    });
  });
  await page.route(`**/api/discussions/${DISC_ID}/questions/*/decline`, route => {
    const id = decodeURIComponent(route.request().url().split('/questions/')[1].replace(/\/decline$/, ''));
    const index = QUESTIONS.findIndex((_, candidate) => questionId(candidate) === id);
    declined.push(id);
    refused.add(id);
    return route.fulfill({ status: 200, contentType: 'application/json', body: envelope(question(index, true)) });
  });

  const dashboard = new DashboardPage(page);
  await dashboard.goto();
  await dashboard.navDiscussions.click();
  await page.locator(`button.collection-row-open[aria-label^="${TITLE} —"]`).click();
}

test.describe('Discussion — pending decision cards', () => {
  test('previous and next bring the neighbouring card into view and keep the keyboard on it', async ({ page }) => {
    await openRoom(page, new Set(), []);
    const first = page.getByTestId(`disc-question-${questionId(0)}`);
    const second = page.getByTestId(`disc-question-${questionId(1)}`);
    await expect(first.getByTestId('disc-question-nav-position')).toHaveText('1 / 3');
    await expect(first.getByTestId('disc-question-nav-prev')).toBeDisabled();

    await first.getByTestId('disc-question-nav-next').click();
    await expect(second).toBeInViewport();
    await expect(second.getByTestId('disc-question-nav-position')).toHaveText('2 / 3');
    await expect(second.getByTestId('disc-question-nav-next')).toBeFocused();

    await page.keyboard.press('Enter');
    const third = page.getByTestId(`disc-question-${questionId(2)}`);
    await expect(third).toBeInViewport();
    // Next is disabled on the last card: the keyboard lands on previous.
    await expect(third.getByTestId('disc-question-nav-prev')).toBeFocused();
  });

  test('the banner refuses every pending card after counting them', async ({ page }) => {
    const declined: string[] = [];
    // No detected agent, so no « agent disabled » notice ranks above the banner.
    await page.route('**/api/agents', route =>
      route.fulfill({ status: 200, contentType: 'application/json', body: envelope([]) }));
    await openRoom(page, new Set(), declined);
    const banner = page.getByTestId('disc-question-banner');
    await banner.getByTestId('disc-question-decline-all').click();

    const dialog = page.getByRole('alertdialog');
    await expect(dialog).toContainText('Refuser les 3 arbitrages en attente ?');
    await dialog.getByRole('button', { name: 'Refuser les 3' }).click();

    await expect(banner).toHaveCount(0);
    expect(declined).toEqual(QUESTIONS.map((_, index) => questionId(index)));
    for (const index of QUESTIONS.keys()) {
      await expect(page.getByTestId(`disc-question-${questionId(index)}`)).toHaveAttribute('data-detail', 'cancelled');
    }
  });
});
