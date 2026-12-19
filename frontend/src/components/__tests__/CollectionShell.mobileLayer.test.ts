// KT-1888 — at phone width the collection list covers the page. A dialog one of
// its actions opens (Plugins "+", Automation "+", Tasks "+", Artifacts import,
// Projects scan) must show above it, not under it. CSS is not loaded under
// vitest, so the layers are read from the stylesheets on disk.
import { describe, it, expect } from 'vitest';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { appSources, cssRules, declarations } from '../../styles/themeAudit';
import { classZIndex, evalZIndex, loadBaseTokens } from '../../styles/zIndexAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const TOKENS = loadBaseTokens(SRC);

/** Every z-index set on a mobile collection list, with where it is set. */
function mobileListLayers(): Array<{ where: string; z: number }> {
  const out: Array<{ where: string; z: number }> = [];
  for (const source of appSources(SRC).filter(s => s.file.endsWith('.css'))) {
    for (const rule of cssRules(source.text)) {
      const mobileList = rule.selector.split(',').some(s => s.includes('[data-mobile="true"]')
        && /(collection-shell-sidebar|disc-sidebar)(?![\w-])/.test(s));
      if (!mobileList) continue;
      for (const [prop, value] of declarations(rule.body)) {
        const z = prop === 'z-index' ? evalZIndex(value, TOKENS) : null;
        if (z !== null) out.push({ where: `src/${source.file}:${rule.line} ${rule.selector.trim()}`, z });
      }
    }
  }
  return out;
}

describe('mobile collection list layer', () => {
  const modal = evalZIndex('var(--kr-z-modal)', TOKENS)!;

  it('finds both mobile lists: the shell one and the Discussions-style one', () => {
    const where = mobileListLayers().map(l => l.where).join('\n');
    expect(where).toContain('.collection-shell[data-mobile="true"] .collection-shell-sidebar');
    expect(where).toContain('.disc-sidebar[data-mobile="true"]');
  });

  it('keeps every mobile list below the modal layer', () => {
    const above = mobileListLayers().filter(l => l.z >= modal).map(l => `${l.where} → ${l.z}`);
    expect(above, 'a mobile list on the modal layer covers the dialogs its actions open').toEqual([]);
  });

  // KT-2320 — Discussions, Automation and Artifacts draw the list themselves: on a
  // phone it is one drawer from under the app bar to the bottom of the screen.
  it('runs the sidebar-only drawer from under the app bar to the bottom, never cut short', () => {
    const drawer: Array<[string, string]> = [];
    const caps: string[] = [];
    for (const source of appSources(SRC).filter(s => s.file.endsWith('.css'))) {
      for (const rule of cssRules(source.text)) {
        if (!/\.(disc-sidebar|automation-sidebar|live-pages-list)(?![\w-])/.test(rule.selector)) continue;
        if (rule.selector.trim() === '.disc-sidebar[data-mobile="true"]') drawer.push(...declarations(rule.body));
        for (const [prop] of declarations(rule.body)) {
          if (/^(height|max-height|top|bottom|inset)$/.test(prop) && rule.selector.trim() !== '.disc-sidebar[data-mobile="true"]') {
            caps.push(`src/${source.file}:${rule.line} ${rule.selector.trim()} { ${prop} }`);
          }
        }
      }
    }
    expect(drawer).toContainEqual(['position', 'fixed']);
    expect(drawer).toContainEqual(['inset', 'var(--app-bar-h, 0px) 0 0']);
    expect(caps, 'a page rule that sizes or moves the drawer cuts it short').toEqual([]);
  });

  it('shows the dialogs opened from a mobile list above it', () => {
    const list = Math.max(...mobileListLayers().map(l => l.z));
    for (const backdrop of [
      'mcp-add-modal-backdrop',
      'wf-import-modal-backdrop',
      'planning-create-modal-backdrop',
      'dash-modal-overlay',
      'artifact-import-backdrop',
    ]) {
      const z = classZIndex(backdrop, SRC);
      expect(z, backdrop).not.toBeNull();
      expect(z!, backdrop).toBeGreaterThan(list);
    }
  });
});
