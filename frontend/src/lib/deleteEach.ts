import { isStrongDeclined } from './strongConfirm';

export interface DeleteEachOutcome<T> {
  deleted: T[];
  /** The first failure that was not a closed code dialog. */
  failure?: unknown;
  /** The reason some items are left: a closed code dialog or the failure. */
  left?: unknown;
}

/** KT-2332 — deletes the items one after the other: each one may ask its own
 *  code, so closing a code dialog stops the batch there, with no further dialog
 *  queued. A failure is reported once and the batch goes on. */
export async function deleteEach<T>(items: readonly T[], remove: (item: T) => Promise<unknown>): Promise<DeleteEachOutcome<T>> {
  const deleted: T[] = [];
  let failure: unknown;
  for (const item of items) {
    try {
      await remove(item);
      deleted.push(item);
    } catch (error) {
      if (isStrongDeclined(error)) return { deleted, failure, left: failure ?? error };
      failure ??= error;
    }
  }
  return { deleted, failure, left: failure };
}
