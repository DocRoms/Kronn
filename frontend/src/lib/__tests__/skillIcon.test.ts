import { describe, expect, it } from 'vitest';
import { skillIcon } from '../skillIcon';

describe('skillIcon', () => {
  it('shows a named icon as its glyph, never as the word', () => {
    expect(skillIcon('Star')).toBe('⭐');
    expect(skillIcon('book-open')).toBe('📖');
  });

  // Round 3 (NIT) — only a name Kronn knows becomes a glyph: other text is the skill's own mark.
  it('keeps a name it does not know as written', () => {
    expect(skillIcon('SQL')).toBe('SQL');
    expect(skillIcon('API')).toBe('API');
    expect(skillIcon('Hexagon')).toBe('Hexagon');
  });

  it('keeps a glyph, a short mark or no icon as it was written', () => {
    expect(skillIcon('🦀')).toBe('🦀');
    expect(skillIcon('JS')).toBe('JS');
    expect(skillIcon('')).toBe('');
    expect(skillIcon(null)).toBe('');
  });
});
