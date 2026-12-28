import type { DriftSection, ProposedCorrection } from '../types/generated';

type Translate = (key: string, ...args: Array<string | number>) => string;

/** The correction in the reader's language; the server's own English text only
 *  for a code this version does not know. */
export function correctionText(correction: ProposedCorrection, t: Translate): string {
  switch (correction.code) {
    case 'cited_content_changed':
    case 'cited_line_removed':
    case 'reference_missing':
    case 'remove_section':
    case 'proposed_work':
    case 'check_or_anchor':
      return t(`audit.correction.${correction.code}`, correction.reference);
    default:
      return correction.proposal;
  }
}

/** What moved behind a section that is not a file: the commit, the file list. */
export function changedScopes(section: DriftSection, t: Translate): string[] {
  return (section.changed_scopes ?? []).map(scope => t(`docState.stale.scope.${scope}`));
}
