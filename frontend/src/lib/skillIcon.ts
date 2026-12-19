/** The icon a new skill starts with, and the one a skill without an icon shows. */
export const DEFAULT_SKILL_ICON = '⭐';

// A skill written by an agent may name its icon ('Star') where the UI shows a glyph.
const NAMED: Record<string, string> = {
  star: '⭐', sparkles: '✨', zap: '⚡', rocket: '🚀', bug: '🐛', wrench: '🔧', tool: '🔧',
  code: '💻', terminal: '💻', book: '📘', bookopen: '📖', file: '📄', filetext: '📄',
  shield: '🛡️', lock: '🔒', key: '🔑', globe: '🌐', database: '🗄️', brain: '🧠',
  heart: '❤️', check: '✅', search: '🔎', chart: '📊', barchart: '📊', palette: '🎨',
  pencil: '✏️', flag: '🚩', target: '🎯', lightbulb: '💡', package: '📦', box: '📦',
};

/** A skill's icon as a glyph: a name Kronn knows becomes its glyph; anything else (a glyph,
 *  a mark such as `SQL`, no icon) stays as written. The default is the caller's, for an empty icon. */
export function skillIcon(icon: string | null | undefined): string {
  const value = icon?.trim() ?? '';
  if (!/^[A-Za-z][A-Za-z0-9_-]{2,}$/.test(value)) return value;
  return NAMED[value.toLowerCase().replace(/[-_]/g, '')] ?? value;
}
