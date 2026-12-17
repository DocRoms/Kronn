import { useEffect, useState } from 'react';
import { holdGravatar, knownGravatar, loadGravatar } from '../lib/gravatar';

/** KT-2448 — the avatar's object URL once the backend has it, else `null`: the
 *  caller shows the initials, also while it loads. */
export function useGravatar(email: string | null | undefined, size: number): string | null {
  const address = email?.trim() ?? '';
  const [, setSettled] = useState(0);
  const known = address ? knownGravatar(address, size) : null;
  // Unknown again once a miss expires: loaded again then.
  const unknown = known === undefined;
  useEffect(() => (address ? holdGravatar(address, size) : undefined), [address, size]);
  useEffect(() => {
    if (!unknown) return;
    const asked = new AbortController();
    void loadGravatar(address, size, asked.signal).then(() => {
      if (!asked.signal.aborted) setSettled(n => n + 1);
    });
    // Another address or an unmount: the request is dropped if still queued.
    return () => asked.abort();
  }, [address, size, unknown]);
  return known ?? null;
}
