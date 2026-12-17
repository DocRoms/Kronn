import { isStrongDeclined, isStrongExhausted } from './strongConfirm';

export interface DeleteEachOutcome<T> {
  deleted: T[];
  /** The first failure that was not a closed code dialog; tries run out, when they did. */
  failure?: unknown;
  /** The reason some items are left: a closed code dialog or the failure. */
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
      // No more code may be asked: it is the reason the rest is left, said over any earlier failure.
      if (isStrongExhausted(error)) return { deleted, failure: error, left: error };
      failure ??= error;
    }
  }
  return { deleted, failure, left: failure };
}
