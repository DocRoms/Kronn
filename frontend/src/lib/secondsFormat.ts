import type { UILocale } from './i18n';

/** Seconds to the tenth, with the UI language's decimal separator: « 1,2 ». */
export function tenthsOfSecond(ms: number, locale: UILocale | undefined): string {
  return new Intl.NumberFormat(locale, {
    minimumFractionDigits: 1, maximumFractionDigits: 1, useGrouping: false,
  }).format(Math.max(0, ms) / 1000);
}

/** A duration in tenths of a second: « 1,2 s », never split across two lines. */
export function formatTenthsOfSecond(ms: number, locale: UILocale | undefined): string {
  return `${tenthsOfSecond(ms, locale)}\u00a0s`;
}
