import { createContext, useContext } from 'react';

/** KT-2451 — Kronn runs in a container: Codex's sandbox does not run there, so
 *  Codex is unconfined at every level. False until the server said so. */
export const InContainerContext = createContext(false);

export function useInContainer(): boolean {
  return useContext(InContainerContext);
}
