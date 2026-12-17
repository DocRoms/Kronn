import { useEffect, useState } from 'react';
import { knownGravatar, loadGravatar } from '../lib/gravatar';

/** KT-2448 — the avatar's object URL once the backend has it, else `null`: the
 *  caller shows the initials, also while it loads. */
export function useGravatar(email: string | null | undefined, size: number): string | null {
  const address = email?.trim() ?? '';
  const [, setSettled] = useState(0);
  const known = address ? knownGravatar(address, size) : null;
  // Unknown again once evicted or once a miss expires: loaded again then.
  const unknown = known === undefined;
  useEffect(() => {
    if (!unknown) return;
    let live = true;
    void loadGravatar(address, size).then(() => {
      if (live) setSettled(n => n + 1);
    });
    return () => {
      live = false;
    };
  }, [address, size, unknown]);
  return known ?? null;
}
