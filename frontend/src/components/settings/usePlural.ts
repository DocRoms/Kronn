// The disk sections receive `t` as a prop; their plurals must read the same dictionary.
import { useT } from '../../lib/I18nContext';
import { pluralForm } from '../../lib/i18n/plural';

type T = (key: string, ...args: (string | number)[]) => string;
export type TP = (key: string, count: number, ...args: (string | number)[]) => string;

/** `tp` over the `t` a section receives: `<key>.one` / `<key>.other`, count as `{0}`. */
export function usePlural(t: T): TP {
  const { locale } = useT();
  return (key, count, ...args) => t(`${key}.${pluralForm(locale, count)}`, count, ...args);
}
