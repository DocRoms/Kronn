import { isStrongDeclined, isStrongExhausted } from './strongConfirm';

export interface DeleteEachOutcome<T> {
  deleted: T[];
  /** The first failure that was not about the code. */
  failure?: unknown;
  /** The code tries ran out: the items from that one on were not deleted. */
  codesRanOut?: boolean;
  /** The reason some items are left: a closed code dialog, the tries run out or the failure. */
  left?: unknown;
}

/** KT-2332 — deletes the items one after the other: each one may ask its own
 *  code, so closing a code dialog, or running out of tries, stops the batch
 *  there, with no further dialog queued. A failure is reported once and the
 *  batch goes on. */
export async function deleteEach<T>(items: readonly T[], remove: (item: T) => Promise<unknown>): Promise<DeleteEachOutcome<T>> {
  const deleted: T[] = [];
  let failure: unknown;
  for (const item of items) {
    try {
      await remove(item);
      deleted.push(item);
    } catch (error) {
      if (isStrongDeclined(error)) return { deleted, failure, left: failure ?? error };
      // No more code may be asked: the rest is left, and an earlier failure is still said.
      if (isStrongExhausted(error)) return { deleted, failure, codesRanOut: true, left: failure ?? error };
      failure ??= error;
    }
  }
  return { deleted, failure, left: failure };
}
