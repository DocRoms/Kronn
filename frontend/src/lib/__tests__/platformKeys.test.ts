// KT-1872 — a shortcut hint names Cmd on Apple platforms and Ctrl elsewhere.
import { afterEach, describe, expect, it } from 'vitest';
import { primaryModifierLabel, shortcutLabel } from '../platformKeys';

const setPlatform = (platform: string) => {
  Object.defineProperty(navigator, 'platform', { value: platform, configurable: true });
};

afterEach(() => {
  // Drop the own property: jsdom's prototype getter answers again.
  delete (navigator as unknown as Record<string, unknown>)['platform'];
});

describe('primaryModifierLabel', () => {
  it.each(['MacIntel', 'iPhone', 'iPad'])('reads Cmd on %s', platform => {
    setPlatform(platform);
    expect(primaryModifierLabel()).toBe('Cmd');
  });

  it.each(['Win32', 'Linux x86_64', ''])('reads Ctrl on "%s"', platform => {
    setPlatform(platform);
    expect(primaryModifierLabel()).toBe('Ctrl');
  });
});

// KT-1905 — one helper writes every hint, with the locale's key names.
describe('shortcutLabel', () => {
  const t = (key: string, ...args: (string | number)[]) => ({
    'keys.enter': 'Entrée',
    'keys.shift': 'Maj',
    'keys.enterSends': `${args[0]} pour envoyer · ${args[1]} pour aller à la ligne`,
  } as Record<string, string>)[key] ?? key;

  it('names Cmd on macOS and Ctrl elsewhere', () => {
    setPlatform('MacIntel');
    expect(shortcutLabel('modEnter', t)).toBe('Cmd+Entrée');
    setPlatform('Win32');
    expect(shortcutLabel('modEnter', t)).toBe('Ctrl+Entrée');
  });

  it('writes the composer hint from the locale', () => {
    expect(shortcutLabel('enterSends', t)).toBe('Entrée pour envoyer · Maj+Entrée pour aller à la ligne');
  });
});
