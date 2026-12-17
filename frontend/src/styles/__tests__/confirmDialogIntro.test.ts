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

const MESSAGE = '.ui-confirm-dialog > .ui-overlay-description:has(+ .ui-overlay-body:not(:empty))';
const SHORT = '@media (max-height: 35rem)';

function rule(selector: string, source = css): Map<string, string> | undefined {
  const found = cssRules(source).find(r => r.selector.split(',').some(s => s.trim() === selector));
  return found ? new Map(declarations(found.body)) : undefined;
}

/** The CSS inside one at-rule block, so its rules are read apart from the top level's. */
function block(query: string): string {
  const open = css.indexOf('{', css.indexOf(query));
  let depth = 1;
  let end = open + 1;
  for (; depth > 0 && end < css.length; end += 1) {
    if (css[end] === '{') depth += 1;
    else if (css[end] === '}') depth -= 1;
  }
  return css.slice(open + 1, end - 1);
}

describe('ConfirmDialog message above a body', () => {
  it('does not shrink, so it never scrolls on its own above the body, up to half the screen', () => {
    const message = rule(MESSAGE);
    expect(message?.get('flex')).toBe('0 0 auto');
    expect(message?.get('max-height')).toBe('50dvh');
  });

  it('takes less of a short window, so the body under it keeps room', () => {
    expect(css).toContain(SHORT);
    expect(rule(MESSAGE, block(SHORT))?.get('max-height')).toBe('30dvh');
  });

  it('leaves the scrolling to the body, sized from its content', () => {
    const body = rule('.ui-confirm-dialog > .ui-overlay-description + .ui-overlay-body:not(:empty)');
    expect(body?.get('flex')).toBe('1 1 auto');
  });
});
