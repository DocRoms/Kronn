import { useCallback, useEffect, useState } from 'react';
import { useSearchParams } from 'react-router';

const MEMORY = 'kronn:asset-search:';

const remembered = (key: string): string => {
  try {
    return sessionStorage.getItem(MEMORY + key) ?? '';
  } catch {
    return '';
  }
};

/**
 * KT-2766 — what the Assets screen shows: filters, order and page. The page keeps them
 * in its address, a project's own space in memory, since the project page owns that
 * address. Both find them again when the screen is opened later in the session.
 */
export function useAssetSearch(projectId: string | undefined) {
  const key = projectId ?? '';
  const [address, setAddress] = useSearchParams();
  const [own, setOwn] = useState(() => new URLSearchParams(remembered(key)));
  const inAddress = projectId === undefined;
  const params = inAddress ? address : own;
  const text = params.toString();

  // Opened from the menu, with a bare address: back to where the reader was.
  const [restore] = useState(() => (inAddress && !text ? remembered(key) : ''));
  useEffect(() => {
    if (restore) setAddress(new URLSearchParams(restore), { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, when the screen opens
  }, []);

  useEffect(() => {
    try {
      sessionStorage.setItem(MEMORY + key, text);
    } catch {
      // Without storage the address still holds it.
    }
  }, [key, text]);

  /** An empty value removes its entry. Anything but a page goes back to the first one. */
  const change = useCallback((values: Record<string, string>, options: { replace?: boolean } = {}) => {
    const next = new URLSearchParams(text);
    if (!('page' in values)) next.delete('page');
    for (const [name, value] of Object.entries(values)) {
      if (value) next.set(name, value);
      else next.delete(name);
    }
    if (inAddress) setAddress(next, { replace: options.replace ?? false });
    else setOwn(next);
  }, [inAddress, setAddress, text]);

  return { params, text, change };
}
