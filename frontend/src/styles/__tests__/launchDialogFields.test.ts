// KT-2452 — the launch dialog's validations field is styled like its other
// fields: without it, the browser drew it white on the dark theme.

import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const PLAN_PANEL = readFileSync(join(__dirname, '..', '..', 'components', 'DiscussionPlanPanel.css'), 'utf8');

/** The selector list of the rule whose list holds `selector`. */
const selectorsOf = (selector: string): string => {
  const at = PLAN_PANEL.indexOf(selector);
  expect(at, `${selector} is styled`).toBeGreaterThanOrEqual(0);
  const start = PLAN_PANEL.lastIndexOf('}', at) + 1;
  return PLAN_PANEL.slice(start, PLAN_PANEL.indexOf('{', at));
};

describe('launch dialog fields', () => {
  it('styles the textarea in every state the other fields have', () => {
    expect(selectorsOf('.orch-launch-dialog input:not([type="checkbox"])')).toMatch(/\.orch-launch-dialog textarea\s*$/);
    expect(selectorsOf('.orch-launch-dialog input:not([type="checkbox"]):focus')).toContain('.orch-launch-dialog textarea:focus');
    expect(selectorsOf('.orch-launch-dialog input::placeholder')).toContain('.orch-launch-dialog textarea::placeholder');
    expect(selectorsOf('.orch-launch-dialog input:disabled')).toContain('.orch-launch-dialog textarea:disabled');
  });

  // KT-2328 — « Ollama » and its neighbours were in the body's 16px under a 10px legend.
  it('sets the allowed agents in the size of the dialog\'s other choices', () => {
    const fallback = /\n\.orch-launch-fallbacks label \{([^}]*)\}/.exec(PLAN_PANEL);
    expect(fallback?.[1]).toContain('font-size: var(--kr-fs-xs)');
    expect(PLAN_PANEL).toMatch(/\n\.orch-launch-fallbacks legend \{[^}]*font-size: var\(--kr-fs-xs\)/);
  });
});
