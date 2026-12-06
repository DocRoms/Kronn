// Bidi controls, zero-width characters and Unicode tags: invisible on screen, yet able to
// reorder or hide what an MCP server or a skill wrote.
const INVISIBLE = /[\u061C\u200B-\u200F\u202A-\u202E\u2060\u2066-\u2069\uFEFF\u{E0000}-\u{E007F}]/gu;

/** KT-2257 — untrusted scan text with each invisible code point written as `\u{XXXX}`. */
export function escapeInvisible(text: string): string {
  return text.replace(INVISIBLE, char => `\\u{${(char.codePointAt(0) ?? 0).toString(16).toUpperCase()}}`);
}
