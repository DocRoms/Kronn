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

function guideLinkClass(): string {
  const tsx = readFileSync(join(SRC, 'components', 'settings', 'IdentitySection.tsx'), 'utf8');
  const anchor = tsx.match(/<a href=\{CONTACTS_GUIDE_URL\}[^>]*>/)?.[0] ?? '';
  return anchor.match(/className="([^"]+)"/)?.[1] ?? '';
}

describe('Settings guide link', () => {
  it('has a class whose colour comes from a --kr- token', () => {
    const name = guideLinkClass();
    expect(name, 'the guide link has no class').not.toBe('');
    const css = readFileSync(join(SRC, 'pages', 'SettingsPage.css'), 'utf8');
    const rule = cssRules(css).find(r => r.selector.split(',').some(s => s.trim() === `.${name}`));
    expect(rule, `no .${name} rule in SettingsPage.css`).toBeDefined();
    const color = new Map(declarations(rule!.body)).get('color') ?? '';
    expect(color).toMatch(/^var\(--kr-/);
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
