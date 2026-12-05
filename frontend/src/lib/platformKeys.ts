// The modifier a shortcut is drawn with: macOS and iOS label it Cmd, every
// other platform Ctrl (handlers accept both, see NewDiscussionForm).
export function primaryModifierLabel(): 'Cmd' | 'Ctrl' {
  if (typeof navigator === 'undefined') return 'Ctrl';
  const uaData = (navigator as Navigator & { userAgentData?: { platform?: string } }).userAgentData;
  const platform = uaData?.platform || navigator.platform || '';
  return /mac|iphone|ipad|ipod/i.test(platform) ? 'Cmd' : 'Ctrl';
}
