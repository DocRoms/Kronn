// KT-1519 — the "awaiting merge" chip keeps the warning tone wherever a task
// shows it. The Tasks list row draws it as a shell status since KT-1893.

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const css = (...path: string[]) => readFileSync(join(__dirname, '..', '..', ...path), 'utf8');
const PLANNING = css('pages', 'PlanningPage.css');
const PLAN_PANEL = css('components', 'DiscussionPlanPanel.css');

const rule = (source: string, selector: string): string => {
  const start = source.indexOf(`${selector} {`);
  expect(start, `${selector} rule exists`).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf('}', start));
};

describe('awaiting-merge chip layout and tone', () => {
  it('uses the warning tone on the planning page chip', () => {
    expect(rule(PLANNING, '.planning-status[data-status="awaiting_merge"]')).toMatch(/color:\s*var\(--kr-warning\)/);
  });

  it('uses the same warning tone in both discussion plan panel views', () => {
    expect(rule(PLAN_PANEL, '.plan-all-task-meta > span[data-status="awaiting_merge"]')).toMatch(/color:\s*var\(--kr-warning\)/);
    expect(rule(PLAN_PANEL, '.plan-task-meta > span[data-status="awaiting_merge"]')).toMatch(/color:\s*var\(--kr-warning\)/);
  });
});
