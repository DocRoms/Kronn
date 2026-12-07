// KT-2281 — a row's meta line ends with an ellipsis whatever it holds, a
// Quick Prompt card's header gives its name the room before its controls, and a
// status badge draws its icon at the label's size.
import { describe, it, expect } from 'vitest';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cssText } from '../../test/cssBlocks';
import { cssRules, declarations } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

/** The stylesheet without its at-rule blocks: the rules every width gets. */
function baseCss(file: string): string {
  const text = cssText(join(SRC, file));
  let kept = '';
  let at = 0;
  for (let start = text.indexOf('@', at); start >= 0; start = text.indexOf('@', at)) {
    kept += text.slice(at, start);
    let depth = 0;
    let end = text.indexOf('{', start);
    for (; end < text.length; end += 1) {
      if (text[end] === '{') depth += 1;
      if (text[end] === '}' && --depth === 0) break;
    }
    at = end + 1;
  }
  return kept + text.slice(at);
}

/** Every declaration the base rules give `selector`, later rules winning. */
function declared(file: string, selector: string): Map<string, string> {
  const merged = new Map<string, string>();
  for (const rule of cssRules(baseCss(file))) {
    if (rule.selector.split(',').some(s => s.trim() === selector)) {
      for (const [prop, value] of declarations(rule.body)) merged.set(prop, value);
    }
  }
  return merged;
}

describe('collection row meta line', () => {
  it('lets the line ellipsis end the agent identity, which is inline text there', () => {
    const meta = declared('components/CollectionRow.css', '.collection-row-meta');
    expect(meta.get('overflow')).toBe('hidden');
    expect(meta.get('text-overflow')).toBe('ellipsis');
    expect(meta.get('white-space')).toBe('nowrap');
    // An inline-flex box would be clipped mid-letter, with no ellipsis.
    const identity = declared('components/CollectionRow.css', '.collection-row-meta .ui-agent-identity');
    expect(identity.get('display')).toBe('inline');
  });
});

describe('Quick Prompt card header', () => {
  const file = 'pages/WorkflowsPage.css';

  it('wraps its controls under the identity instead of squeezing the name', () => {
    expect(declared(file, '.qp-card-header').get('flex-wrap')).toBe('wrap');
    const identity = declared(file, '.qp-card-identity');
    expect(identity.get('flex')).toBe('1 1 auto');
    expect(identity.get('min-width')).toMatch(/^min\(\d+rem, 100%\)$/);
  });

  it('lets its controls shrink and wrap, so the agent chip stays inside the card', () => {
    const controls = declared(file, '.qp-card-head-controls');
    expect(controls.get('flex')).toBe('0 1 auto');
    expect(controls.get('flex-wrap')).toBe('wrap');
    expect(controls.get('min-width')).toBe('0');
  });
});

describe('status badge icon', () => {
  it('is drawn at the label size, whatever size the icon was given', () => {
    const svg = declared('components/ui/StatusBadge.css', '.ui-status-badge-icon svg');
    expect(svg.get('width')).toBe('1em');
    expect(svg.get('height')).toBe('1em');
  });
});
