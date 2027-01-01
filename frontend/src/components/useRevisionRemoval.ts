// KT-2772 — the same words before older revisions go, on one Artifact or on all of them.
import { useFormatBytes } from '../hooks/useFormatBytes';
import { useT } from '../lib/I18nContext';
import { useConfirm } from './ui/useConfirm';

/** The limits offered; 0 keeps every revision. */
export const REVISION_LIMITS = [5, 10, 20, 50, 100];

interface Removal {
  revisions: number;
  bytes: number;
  /** How many Artifacts lose some, when there can be several. */
  artifacts?: number;
  /** A limit that stays, not a removal done once. */
  always?: boolean;
}

/** Asks before older revisions go. Nothing to remove: no question. */
export function useRevisionRemoval() {
  const { t, tp } = useT();
  const formatBytes = useFormatBytes();
  const { confirm, dialog: confirmDialog } = useConfirm();

  const ask = async ({ revisions, bytes, artifacts, always = false }: Removal) => {
    if (revisions === 0) return true;
    const about = [
      t('pages.history.frees', formatBytes(bytes)),
      ...(artifacts === undefined ? [] : [tp('pages.history.concerned', artifacts)]),
      t('pages.history.stays'),
      ...(always ? [t('pages.history.always')] : []),
    ];
    return confirm({
      title: tp('pages.history.question', revisions),
      message: about.join('\n'),
      confirmLabel: tp('pages.history.confirm', revisions),
    });
  };

  /** What a limit is called in a list. */
  const limitLabel = (kept: number) => (kept === 0 ? t('pages.history.all') : tp('pages.history.last', kept));

  return { ask, confirmDialog, limitLabel, formatBytes };
}

/** The offered limits and the one in force, when another one was set. */
export function revisionLimits(current: number | null | undefined): number[] {
  return [...new Set([...REVISION_LIMITS, ...(current ? [current] : [])])].sort((a, b) => a - b);
}
