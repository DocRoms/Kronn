// The guide link in Settings › You › Identity sits in a hint on a card: it
// takes the accent from tokens, and reads in every theme.
import { describe, it, expect } from 'vitest';
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SURFACE_TOKENS, composite, contrastRatio, cssRules, declarations, loadThemes, parseColor, resolveValue,
} from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const THEMES = loadThemes(SRC);

/** The class of every link to the guide, whatever the order or the lines of its attributes. */
function guideLinkClasses(): string[] {
  const tsx = readFileSync(join(SRC, 'components', 'settings', 'IdentitySection.tsx'), 'utf8');
  const classes: string[] = [];
  for (let at = tsx.indexOf('{CONTACTS_GUIDE_URL}'); at !== -1; at = tsx.indexOf('{CONTACTS_GUIDE_URL}', at + 1)) {
    const open = tsx.lastIndexOf('<', at);
    if (!/^<a\s/.test(tsx.slice(open, open + 3))) continue;
    const tag = tsx.slice(open, tsx.indexOf('>', at));
    classes.push(tag.match(/className=(?:"([^"]+)"|\{'([^']+)'\})/)?.slice(1).find(Boolean) ?? '');
  }
  return classes;
}

describe('Settings guide link', () => {
  it('has a class whose colour comes from a --kr- token, visited or not', () => {
    const classes = guideLinkClasses();
    expect(classes.length, 'no link to the guide').toBeGreaterThan(0);
    expect(classes.filter(name => name === ''), 'a guide link has no class').toEqual([]);
    const name = classes[0];
    expect(new Set(classes)).toEqual(new Set([name]));
    const css = readFileSync(join(SRC, 'pages', 'SettingsPage.css'), 'utf8');
    const colourOf = (selector: string) => cssRules(css)
      .filter(r => r.selector.split(',').some(s => s.trim() === selector))
      .map(r => new Map(declarations(r.body)).get('color'))
      .filter(Boolean)
      .at(-1) ?? '';
    const color = colourOf(`.${name}`);
    expect(color, `no colour for .${name} in SettingsPage.css`).toMatch(/^var\(--kr-/);
    // A visited link keeps it: the browser's purple is the second way to lose it.
    expect(colourOf(`.${name}:visited`)).toBe(color);
    const low: string[] = [];
    for (const [theme, tokens] of THEMES) {
      const text = parseColor(resolveValue(color, tokens));
      expect(text, `${theme} link colour`).not.toBeNull();
      for (const surface of SURFACE_TOKENS) {
        const under = parseColor(resolveValue(`var(${surface})`, tokens));
        if (!under || under.a < 1) continue;
        const ratio = contrastRatio(composite(text!, under), under);
        if (ratio < 4.5) low.push(`${theme} on ${surface}: ${ratio.toFixed(2)}`);
      }
    }
    expect(low).toEqual([]);
  });
});
