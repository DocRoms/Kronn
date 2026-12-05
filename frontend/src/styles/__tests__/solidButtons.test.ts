// KT-1899 — one solid action per screen: only Button's primary variant
// (components/ui/Button.css) fills a button with a solid colour, and green
// marks a status, never a button.
import { describe, it, expect } from 'vitest';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { appSources, cssRules, declarations } from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');

/** A full-strength colour (accent, status) as the whole background. */
const FILL = '(?:accent|accent-fill|accent-ink|accent-text|success|status-success|info|danger|status-danger|error|warning)';
const FILL_RGB = '(?:accent|accent-fill|success|info|danger|error|warning)';
const SOLID_FILL = new RegExp(`^(?:var\\(--kr-${FILL}\\)|var\\(--[a-z0-9-]+,\\s*var\\(--kr-${FILL}\\)\\)|rgba\\(var\\(--kr-${FILL_RGB}-rgb\\),\\s*(?:0?\\.[5-9]\\d*|1(?:\\.0*)?)\\)|linear-gradient\\([^)]*var\\(--kr-${FILL}\\)\\s*,\\s*var\\(--kr-${FILL}\\)\\))(?:\\s*!important)?$`);
/** Any green in a background, tinted or not. */
const GREEN = /--kr-(?:success|status-success)/;
/** The subject of a selector names a button or an action. */
const BUTTON_SUBJECT = /(?:^|[-_.\s])(?:btn|button|action|cta|submit|send|launch|apply|exit|go|next|open|restore|accept|validate|create|primary|jump)(?:$|[-_.\s:[)])/i;
/** A count or a dot drawn on a button is a badge, not the button. */
const BADGE_SUBJECT = /-(?:badge|count|dot)\b/;

/** The last compound of a selector: what it styles. */
function subject(selector: string): string {
  const parts = selector.trim().split(/\s*[\s>+~]\s*/);
  return parts[parts.length - 1];
}

/** A pressed toggle, a checked switch or a decoration shows a state: it is
 *  not an action competing with the primary one. */
function isStateOrDecoration(selector: string): boolean {
  return /::?(?:before|after)|\[aria-(?:pressed|checked|current)|\[data-(?:selected|active|on|state|online|connected|running|changed)/.test(subject(selector));
}

type Offender = { file: string; line: number; selector: string; value: string };

/** Solid buttons kept on purpose, each with its reason. */
const ALLOWED: ReadonlyArray<{ file: string; selector: string; why: string }> = [
  // An Artifact's action card takes the skin its author gave the Artifact
  // (--kac-*): the Artifact's content, drawn in its own frame, not Kronn's chrome.
  ...['.discussion-action-card__launch', '.discussion-action-card__open'].map(name => ({
    file: join('components', 'LivePageActionSkin.css'),
    selector: `.live-page-action-skin .discussion-action-card__actions button${name}`,
    why: 'Artifact skin',
  })),
];
const allowed = (row: Offender) => ALLOWED.some(a => a.file === row.file && a.selector === row.selector);

function solidButtonRules(): { solid: Offender[]; green: Offender[] } {
  const solid: Offender[] = [];
  const green: Offender[] = [];
  for (const { file, text } of appSources(SRC)) {
    if (!file.endsWith('.css') || file === join('components', 'ui', 'Button.css')) continue;
    for (const rule of cssRules(text)) {
      for (const [prop, value] of declarations(rule.body)) {
        if (prop !== 'background' && prop !== 'background-color' && prop !== 'background-image') continue;
        for (const selector of rule.selector.split(',').map(s => s.trim())) {
          const what = subject(selector);
          if (!BUTTON_SUBJECT.test(what) || BADGE_SUBJECT.test(what) || isStateOrDecoration(selector)) continue;
          const row = { file, line: rule.line, selector, value };
          if (SOLID_FILL.test(value) && !allowed(row)) solid.push(row);
          if (GREEN.test(value)) green.push(row);
        }
      }
    }
  }
  return { solid, green };
}

const show = (rows: Offender[]) => rows.map(r => `  src/${r.file}:${r.line}  ${r.selector} { background: ${r.value} }`).join('\n');

describe('solid buttons', () => {
  const { solid, green } = solidButtonRules();

  it('fills no button but the primary variant with a solid colour', () => {
    expect(solid, `Use <Button variant="primary"> (one per screen) or a neutral look:\n${show(solid)}`).toEqual([]);
  });

  it('keeps its allowlist current: each entry still exists', () => {
    const rules = appSources(SRC).filter(s => s.file.endsWith('.css'))
      .flatMap(({ file, text }) => cssRules(text).flatMap(r => r.selector.split(',').map(sel => ({ file, selector: sel.trim() }))));
    for (const entry of ALLOWED) expect(rules, entry.why).toContainEqual({ file: entry.file, selector: entry.selector });
  });

  it('recognises a solid fill, a fallback fill and a tint', () => {
    expect(SOLID_FILL.test('var(--kr-accent)')).toBe(true);
    expect(SOLID_FILL.test('var(--kac-accent, var(--kr-accent))')).toBe(true);
    expect(SOLID_FILL.test('rgba(var(--kr-success-rgb), 0.9)')).toBe(true);
    expect(SOLID_FILL.test('rgba(var(--kr-accent-rgb), 0.08)')).toBe(false);
    expect(SOLID_FILL.test('var(--kr-accent-bg)')).toBe(false);
    expect(BUTTON_SUBJECT.test(subject('.toolbar .save-btn:hover'))).toBe(true);
    expect(BUTTON_SUBJECT.test(subject('.status-dot'))).toBe(false);
  });

  it('keeps green for statuses: no button is green', () => {
    expect(green, `Green marks a status, not a button:\n${show(green)}`).toEqual([]);
  });
});
