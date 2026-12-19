// Byte formatting and load-state type for the storage-weight indicator.
// Kept out of the component file so importing them does not disable React
// fast refresh for the component.
import type { UILocale } from './i18n';

/** Per-discussion load state.
 *
 * `ready` may only be used for an id that was actually REQUESTED: for such an
 * id an absent weight really means empty. `unmeasured` is the id that was
 * never asked for — bounding the batch does not make those rows weigh zero,
 * and rendering a 0 for them would be an invented measurement. */
export type WeightLoadState = 'loading' | 'unavailable' | 'ready' | 'unmeasured';

// Units in the UI language: French writes octets (« 420 o », « 2,5 Ko »).
const BYTE_UNITS: Record<UILocale, readonly string[]> = {
  fr: ['o', 'Ko', 'Mo', 'Go', 'To'],
  en: ['B', 'KB', 'MB', 'GB', 'TB'],
  es: ['B', 'KB', 'MB', 'GB', 'TB'],
  zh: ['B', 'KB', 'MB', 'GB', 'TB'],
};

/** A size in the UI language, with the locale's decimal separator. */
export function formatBytes(bytes: number, locale: UILocale): string {
  const units = BYTE_UNITS[locale] ?? BYTE_UNITS.en;
  if (!(bytes > 0)) return `0 ${units[0]}`;
  const exp = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  const value = bytes / 1024 ** exp;
  // Sub-unit precision only where it carries information: « 2 Ko », not « 2,0 Ko ».
  const digits = exp === 0 ? 0 : value < 10 ? 1 : 0;
  const text = new Intl.NumberFormat(locale, { maximumFractionDigits: digits, useGrouping: false }).format(value);
  return `${text} ${units[exp]}`;
}
