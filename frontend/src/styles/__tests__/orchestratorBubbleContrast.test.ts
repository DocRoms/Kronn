// KT-2502 — every text of an orchestrator bubble reads at WCAG AA (4.5:1) in
// every theme; KT-2561 — so does the meta text of every other bubble role. Grounds are composed as the browser paints them: the bubble's
// violet tint at its strongest stop over the thread's surface, then each pill,
// button or card tint the text sits on. A rule scoped to the orchestrator
// bubble wins over the shared one, as it does in the page.
import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  composite, contrastRatio, cssRules, declarations, loadThemes, parseColor, resolveValue,
  themeColor, type Rgba, type ThemeTokens,
} from '../themeAudit';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const THEMES = loadThemes(SRC);
const read = (...path: string[]) => cssRules(readFileSync(join(SRC, ...path), 'utf8'));
const RULES = [
  ...read('components', 'ui', 'StatusBadge.css'),
  ...read('components', 'ui', 'ThreadCard.css'),
  ...read('components', 'ImportantMessageCard.css'),
  ...read('components', 'ExecutionDecisionBar.css'),
  ...read('components', 'Message.css'),
  ...read('pages', 'DiscussionsPage.css'),
];

const BUBBLE = '.disc-msg-bubble[data-role="orchestrator"]';

/** The last `prop` declared by a rule written exactly as `selector`, with its place. */
function lastDeclared(selector: string, prop: string): { value: string; at: number } | null {
  let found: { value: string; at: number } | null = null;
  RULES.forEach((rule, at) => {
    if (!rule.selector.split(',').map(s => s.trim()).includes(selector)) return;
    for (const [name, value] of declarations(rule.body)) if (name === prop) found = { value, at };
  });
  return found;
}

function declared(selector: string, prop: string): string | null {
  return lastDeclared(selector, prop)?.value ?? null;
}

/** Inside the bubble, as the cascade decides: the bubble-scoped rule wins on
 *  specificity; a `:where()` one only when it comes after the shared rule. */
function inBubble(selector: string, prop: string, host: string = BUBBLE): string | null {
  const scoped = lastDeclared(`${host} ${selector}`, prop);
  if (scoped) return scoped.value;
  const anyBubble = lastDeclared(`.disc-msg-bubble ${selector}`, prop);
  if (anyBubble) return anyBubble.value;
  const shared = lastDeclared(selector, prop);
  const weak = [`:where(${host}) ${selector}`, `:where(.disc-msg-bubble) ${selector}`]
    .map(rule => lastDeclared(rule, prop))
    .reduce<{ value: string; at: number } | null>((a, b) => (b && (!a || b.at > a.at) ? b : a), null);
  if (weak && (!shared || weak.at > shared.at)) return weak.value;
  return shared?.value ?? null;
}

/** `color-mix(in srgb, A p%, B)`, the one form the rules use. */
function mixed(value: string): string {
  return value.replace(/color-mix\(in srgb,\s*(.+?)\s+(\d+(?:\.\d+)?)%,\s*(.+?)\)$/, (_all, a: string, p: string, b: string) => {
    const [x, y] = [parseColor(a), parseColor(b)];
    if (!x || !y) return _all;
    const w = Number(p) / 100;
    const ch = (k: 'r' | 'g' | 'b') => Math.round(x[k] * w + y[k] * (1 - w));
    return `rgb(${ch('r')}, ${ch('g')}, ${ch('b')})`;
  });
}

function colour(value: string, tokens: ThemeTokens): Rgba {
  const color = parseColor(mixed(resolveValue(value, tokens)));
  if (!color) throw new Error(`${value} is not a colour`);
  return color;
}

/** The colour a background paints; a gradient at its strongest stop. */
function fill(value: string, tokens: ThemeTokens): Rgba {
  const stops = (resolveValue(value, tokens).match(/rgba?\([^()]*\)|#[0-9a-f]{3,8}\b/gi) ?? [])
    .map(parseColor)
    .filter((stop): stop is Rgba => stop !== null);
  if (!stops.length) throw new Error(`${value} paints no colour`);
  return stops.reduce((strongest, stop) => (stop.a > strongest.a ? stop : strongest));
}

/** One layer over another as the browser paints it: each channel to a byte. */
function over(top: Rgba, under: Rgba): Rgba {
  const { r, g, b } = composite(top, under);
  return { r: Math.round(r), g: Math.round(g), b: Math.round(b), a: 1 };
}

function background(selector: string, tokens: ThemeTokens, host: string = BUBBLE): Rgba {
  const value = inBubble(selector, 'background', host) ?? inBubble(selector, 'background-color', host);
  if (!value) throw new Error(`${selector} declares no background`);
  return fill(value, tokens);
}

/** A theme with a component's own custom properties set, as its rule sets them. */
function scoped(tokens: ThemeTokens, selector: string): ThemeTokens {
  const out = new Map(tokens);
  for (const rule of RULES) {
    if (!rule.selector.split(',').map(s => s.trim()).includes(selector)) continue;
    for (const [name, value] of declarations(rule.body)) if (name.startsWith('--')) out.set(name, value);
  }
  return out;
}

type Ground = (tokens: ThemeTokens) => Rgba;

const bubble: Ground = tokens => over(fill(declared(BUBBLE, 'background') ?? '', tokens), themeColor(tokens, '--kr-bg-surface')!);
const on = (selector: string, under: Ground = bubble): Ground => tokens => over(background(selector, tokens), under(tokens));
const settledCard = on('.ui-thread-card');
const pendingCard = on('.ui-thread-card[data-state="pending"]');
const importantCard = on('.disc-important-card');

/** Each text the bubble can hold, on the ground it sits on. */
const TEXTS: Array<[string, Ground]> = [
  ['.disc-msg-author-name', bubble],
  ['.disc-msg-author-kind', bubble],
  ['.disc-msg-routing-label', bubble],
  ['.disc-msg-time', bubble],
  ['.disc-msg-orchestrator-preview', bubble],
  ['.disc-md a', bubble],
  ['.disc-md blockquote', bubble],
  ['.disc-md code', on('.disc-md code')],
  ['.orch-decision-note', bubble],
  ['.orch-decision-error', bubble],
  ['.disc-id-pill', on('.disc-id-pill')],
  ['.disc-msg-orchestrator-toggle', on('.disc-msg-orchestrator-toggle')],
  ['.disc-msg-routing-target', on('.disc-msg-routing-target')],
  ...['settled', 'pending'].flatMap((state): Array<[string, Ground]> => {
    const card = state === 'settled' ? settledCard : pendingCard;
    return [
      ['.ui-thread-card', card],
      ['.ui-thread-card-title', card],
      ['.ui-thread-card-meta', card],
      ['.ui-thread-card-disclosure', card],
      ['.ui-thread-card-note', card],
      ['.ui-status-badge', on('.ui-status-badge', card)],
    ];
  }),
  ['.disc-important-title', importantCard],
  ['.disc-important-meta', importantCard],
  ['.disc-important-label', importantCard],
  ['.disc-important-value', importantCard],
  ['.disc-important-highlight', on('.disc-important-highlight', importantCard)],
];

/** The text colour, faded by its rule's opacity; inherited from the bubble when unset. */
function ink(selector: string, tokens: ThemeTokens): Rgba {
  const value = inBubble(selector, 'color') ?? declared('.disc-msg-bubble', 'color');
  if (!value) throw new Error(`${selector} has no color`);
  const color = colour(value, tokens);
  return { ...color, a: color.a * Number(inBubble(selector, 'opacity') ?? 1) };
}

function misses(): string[] {
  const out: string[] = [];
  for (const [theme, base] of THEMES) {
    for (const [selector, ground] of TEXTS) {
      const tokens = selector === '.ui-status-badge' ? scoped(base, '.ui-status-badge') : base;
      const under = ground(tokens);
      const ratio = contrastRatio(over(ink(selector, tokens), under), under);
      if (ratio < 4.5) out.push(`${theme} ${selector}: ${ratio.toFixed(2)}`);
    }
  }
  return out;
}

describe('orchestrator bubble contrast (KT-2502)', () => {
  it('measures every theme', () => {
    expect([...THEMES.keys()].sort()).toEqual(['arcade', 'dark', 'euronews', 'gotham', 'light', 'matrix', 'sakura']);
  });

  it('measures under the bubble at its strongest violet stop', () => {
    expect(fill(declared(BUBBLE, 'background') ?? '', THEMES.get('dark')!).a).toBe(0.1);
  });

  it('reads every text of the bubble and of the cards it holds at 4.5:1', () => {
    expect(misses()).toEqual([]);
  });
});

// KT-2561 — the same method on every other bubble role: the faded kind text,
// the ghost `#id` pill, the time and the routing receipt.
interface Role { name: string; host: string; rule: string | null; peer?: boolean }
const ROLES: Role[] = [
  { name: 'user', host: '.disc-msg-bubble[data-role="user"]', rule: '.disc-msg-bubble[data-role="user"]' },
  {
    name: 'user from a peer', host: '.disc-msg-bubble[data-role="user"]', peer: true,
    rule: '.disc-msg-row[data-origin="peer"] .disc-msg-bubble[data-role="user"]',
  },
  { name: 'agent', host: '.disc-msg-bubble[data-role="agent"]', rule: '.disc-msg-bubble[data-role="agent"]' },
  { name: 'media', host: '.disc-msg-bubble[data-role="media"]', rule: '.disc-msg-bubble[data-role="media"]' },
  { name: 'system', host: '.disc-msg-bubble[data-role="system"]', rule: null },
  ...['summary', 'error', 'kronn-planning'].map((variant): Role => ({
    name: `system ${variant}`,
    host: '.disc-msg-bubble[data-role="system"]',
    rule: `.disc-msg-bubble[data-role="system"][data-variant="${variant}"]`,
  })),
];

/** Texts of a role's bubble; a chain lists the rules that style one element, most specific first. */
const ROLE_TEXTS: Array<{ chain: string[]; pill?: boolean }> = [
  { chain: ['.disc-msg-author-kind'] },
  { chain: ['.disc-msg-author-kind[data-kind="peer"]', '.disc-msg-author-kind'] },
  { chain: ['.disc-id-pill'], pill: true },
  { chain: ['.disc-msg-time'] },
  { chain: ['.disc-msg-routing-label'] },
  { chain: ['.disc-msg-agent-kind'] },
  { chain: ['.disc-msg-routing-target'], pill: true },
];

function roleMisses(): string[] {
  const out: string[] = [];
  const first = (chain: string[], prop: string, host: string) =>
    chain.map(sel => inBubble(sel, prop, host)).find(value => value !== null) ?? null;
  for (const [theme, tokens] of THEMES) {
    const surface = themeColor(tokens, '--kr-bg-surface')!;
    for (const role of ROLES) {
      if (role.peer === false) continue;
      const paint = role.rule ? declared(role.rule, 'background') : null;
      const ground = paint ? over(fill(paint, tokens), surface) : surface;
      for (const text of ROLE_TEXTS) {
        // The peer kind exists only on a peer bubble.
        if (text.chain[0].includes('data-kind="peer"') && !role.peer) continue;
        const sel = text.chain[0];
        const under = text.pill ? over(background(text.chain[0], tokens, role.host), ground) : ground;
        const value = first(text.chain, 'color', role.host) ?? declared('.disc-msg-bubble', 'color');
        if (!value) throw new Error(`${sel} has no color`);
        const color = colour(value, tokens);
        const faded = { ...color, a: color.a * Number(first(text.chain, 'opacity', role.host) ?? 1) };
        const ratio = contrastRatio(over(faded, under), under);
        if (ratio < 4.5) out.push(`${theme} ${role.name} ${sel}: ${ratio.toFixed(2)}`);
      }
    }
  }
  return out;
}

describe('every bubble role contrast (KT-2561)', () => {
  it('reads the kind, the id pill, the time and the routing receipt at 4.5:1', () => {
    expect(roleMisses()).toEqual([]);
  });
});
