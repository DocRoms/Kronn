// The modifier a shortcut is drawn with: macOS and iOS label it Cmd, every
// other platform Ctrl (handlers accept both, see NewDiscussionForm).
export function primaryModifierLabel(): 'Cmd' | 'Ctrl' {
  if (typeof navigator === 'undefined') return 'Ctrl';
  const uaData = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData;
  const platform = uaData?.platform || navigator.platform || '';
  return /mac|iphone|ipad|ipod/i.test(platform) ? 'Cmd' : 'Ctrl';
}

type Translate = (key: string, ...args: (string | number)[]) => string;

/** enterSends: a composer where Enter sends and Shift+Enter breaks the line;
 *  modEnter: a form submitted with Cmd+Enter (Apple) or Ctrl+Enter. */
export type Shortcut = 'enterSends' | 'modEnter';

/** KT-1905 — every shortcut hint is written here, the key names from the locale. */
export function shortcutLabel(shortcut: Shortcut, t: Translate): string {
  const enter = t('keys.enter');
  if (shortcut === 'modEnter') return `${primaryModifierLabel()}+${enter}`;
  return t('keys.enterSends', enter, `${t('keys.shift')}+${enter}`);
}
