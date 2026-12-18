import type { UILocale } from './i18n';

/** A duration in tenths of a second, with the UI language's decimal separator: « 1,2 s ». */
export function formatTenthsOfSecond(ms: number, locale: UILocale | undefined): string {
  const value = new Intl.NumberFormat(locale, {
    minimumFractionDigits: 1, maximumFractionDigits: 1, useGrouping: false,
  }).format(Math.max(0, ms) / 1000);
  return `${value} s`;
}
