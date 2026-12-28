import { describe, expect, it } from 'vitest';
import fr from '../i18n/locales/fr';
import { changedScopes, correctionText } from '../driftText';
import type { CorrectionCode, ProposedCorrection } from '../../types/generated';

const words = fr as Record<string, string>;
const t = (key: string, ...args: Array<string | number>) => (words[key] ?? key).replace('{0}', String(args[0] ?? ''));
const correction = (code: string): ProposedCorrection => ({
  kind: 'recheck', code: code as CorrectionCode, reference: 'src/a.rs:3', proposal: 'English text',
});

describe('driftText (KT-2722)', () => {
  it.each(['cited_content_changed', 'cited_line_removed', 'reference_missing'])('%s names the reference in the reader\'s language', code => {
    const text = correctionText(correction(code), t);
    expect(text).toContain('src/a.rs:3');
    expect(text).not.toContain('audit.correction');
  });

  it.each(['remove_section', 'proposed_work', 'check_or_anchor'])('%s is a full sentence of its own', code => {
    const text = correctionText(correction(code), t);
    expect(text).toMatch(/section/);
    expect(text).not.toContain('{0}');
  });

  it('keeps the server text for a code it does not know', () => {
    expect(correctionText(correction('later_code'), t)).toBe('English text');
  });

  it('words what changed when it is not a file', () => {
    const section = { ai_file: 'docs/a.md', audit_step: 1, changed_sources: [], missing_paths: [] };
    expect(changedScopes({ ...section, changed_scopes: ['head', 'tracked_files', 'source_tree'] }, t)).toEqual([
      'De nouveaux commits dans le dépôt', 'Des fichiers ajoutés, supprimés ou renommés', 'Des dossiers de code modifiés',
    ]);
    expect(changedScopes(section, t)).toEqual([]);
  });
});
