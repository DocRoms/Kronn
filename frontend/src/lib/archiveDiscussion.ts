import type { ToastFn } from '../hooks/toastTypes';
import { userError } from './userError';

type ArchivePatch = { archived: boolean };

export interface ArchiveWithUndoDeps {
  update: (discId: string, patch: ArchivePatch) => Promise<unknown>;
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
  onArchived: () => void;
  onRestored: () => void;
}

/** KT-1875 — archiving is reversible, so it asks nothing first and offers
 *  Undo after: a swipe past the threshold no longer hides a discussion silently. */
export async function archiveDiscussionWithUndo(discId: string, deps: ArchiveWithUndoDeps): Promise<void> {
  const { update, toast, t, onArchived, onRestored } = deps;
  await update(discId, { archived: true });
  onArchived();
  toast(t('disc.archivedToast'), 'info', {
    // Two archives in a row each keep their own Undo.
    dedup: false,
    action: {
      label: t('disc.archiveUndo'),
      onSelect: () => {
        update(discId, { archived: false }).then(onRestored, error => toast(userError(error), 'error'));
      },
    },
  });
}
