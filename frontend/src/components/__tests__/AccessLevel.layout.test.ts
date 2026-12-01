// KT-2103 — the per-agent list follows the control's width, not the viewport:
// in a 1440 side panel a viewport rule gave the origin column zero width.
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const CSS = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', 'AccessLevel.css'), 'utf8');

/** The body of the first block that starts with `prelude`. */
function block(prelude: string): string {
  const start = CSS.indexOf(prelude);
  expect(start).toBeGreaterThanOrEqual(0);
  let depth = 0;
  for (let i = CSS.indexOf('{', start); i < CSS.length; i += 1) {
    if (CSS[i] === '{') depth += 1;
    if (CSS[i] === '}' && --depth === 0) return CSS.slice(start, i + 1);
  }
  throw new Error(`unclosed block: ${prelude}`);
}

describe('AccessLevel.css layout', () => {
  it('makes the control a size container', () => {
    expect(block('.access-control {')).toMatch(/container:\s*access-control\s*\/\s*inline-size/);
  });

  it('lays the agent rows out on container queries, never a viewport media query', () => {
    const media = CSS.match(/@media[^{]*\{/g) ?? [];
    for (const query of media) {
      expect(block(query)).not.toMatch(/\.access-agent/);
    }
    expect(block('@container access-control (width >= 640px)')).toMatch(/grid-template-columns: subgrid/);
  });

  it('keeps the origin column readable and never breaks it letter by letter', () => {
    const wide = block('@container access-control (width >= 640px)');
    expect(wide).toMatch(/minmax\(12rem, 1fr\)/);
    expect(wide).not.toMatch(/max-content/);
    // Narrow: the origin takes the full width on its own line.
    expect(block('.access-agent {')).toMatch(/"origin origin origin"/);
    expect(CSS).not.toMatch(/overflow-wrap:\s*anywhere/);
  });

  it('stacks the select over the badge in a narrow control', () => {
    expect(block('@container access-control (width < 640px)')).toMatch(/flex-direction: column/);
  });
});
