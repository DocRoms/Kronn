// KT-2314 — a ConfirmDialog with a body under its message (a list of effects,
// a code field) scrolls the body only: the message keeps its height, else its
// last line is clipped by a second scroller above the body.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssRules, declarations } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const css = readFileSync(join(SRC, 'components', 'ui', 'ConfirmDialog.css'), 'utf8');

function rule(selector: string): Map<string, string> | undefined {
  const found = cssRules(css).find(r => r.selector.split(',').some(s => s.trim() === selector));
  return found ? new Map(declarations(found.body)) : undefined;
}

describe('ConfirmDialog message above a body', () => {
  it('does not shrink, so it never scrolls on its own above the body', () => {
    const message = rule('.ui-confirm-dialog > .ui-overlay-description:has(+ .ui-overlay-body:not(:empty))');
    expect(message?.get('flex-shrink')).toBe('0');
  });

  it('leaves the scrolling to the body, sized from its content', () => {
    const body = rule('.ui-confirm-dialog > .ui-overlay-description + .ui-overlay-body:not(:empty)');
    expect(body?.get('flex')).toBe('1 1 auto');
  });
});
