import { useCallback } from 'react';
import { useT } from '../lib/I18nContext';
import { formatBytes } from '../lib/weightFormat';

/** `formatBytes` bound to the UI language. */
export function useFormatBytes(): (bytes: number) => string {
  const { locale } = useT();
  return useCallback((bytes: number) => formatBytes(bytes, locale), [locale]);
}
