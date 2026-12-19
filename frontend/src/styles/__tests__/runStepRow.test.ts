// KT-2328 — at 400 px « ↩ COMPENSATION » broke inside its badge when the row
// also held a Notification badge. A badge stays whole; the row wraps it.

import { describe, it, expect } from 'vitest';
import { join } from 'node:path';
import { cssText } from '../../test/cssBlocks';

const CSS = cssText(join(__dirname, '..', '..', 'pages', 'WorkflowsPage.css'));

/** The declarations of the first rule whose selector list is exactly `selector`. */
const ruleOf = (selector: string): string => {
  const match = CSS.match(new RegExp(`(?:^|\\})\\s*${selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}\\s*\\{([^}]*)\\}`, 'm'));
  expect(match, `${selector} is styled`).not.toBeNull();
  return match![1];
};

describe('a step row of the run view on a narrow screen', () => {
  it('keeps every kind badge on one line, never wider than its row', () => {
    const badge = ruleOf('.wf-step-kind-badge');
    expect(badge).toMatch(/white-space:\s*nowrap;/);
    expect(badge).toMatch(/max-width:\s*100%;/);
  });

  // A badge's detail (an endpoint path, a command) is cut with an ellipsis
  // rather than clipped mid-letter.
  it('ends a badge detail too long for the row with an ellipsis', () => {
    const detail = ruleOf('.wf-step-kind-badge > span');
    expect(detail).toMatch(/min-width:\s*0;/);
    expect(detail).toMatch(/overflow:\s*hidden;/);
    expect(detail).toMatch(/text-overflow:\s*ellipsis;/);
  });

  it('moves a badge that does not fit to the next line whole', () => {
    expect(ruleOf('.wf-step-result-btn')).toMatch(/flex-wrap:\s*wrap;/);
  });
});
