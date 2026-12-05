// KT-1872 — a shortcut hint names Cmd on Apple platforms and Ctrl elsewhere.
import { afterEach, describe, expect, it } from 'vitest';
import { primaryModifierLabel } from '../platformKeys';

const setPlatform = (platform: string) => {
  Object.defineProperty(navigator, 'platform', { value: platform, configurable: true });
};

describe('primaryModifierLabel', () => {
  afterEach(() => {
    // Drop the own property: jsdom's prototype getter answers again.
    delete (navigator as unknown as Record<string, unknown>).platform;
  });

  it.each(['MacIntel', 'iPhone', 'iPad'])('reads Cmd on %s', platform => {
    setPlatform(platform);
    expect(primaryModifierLabel()).toBe('Cmd');
  });

  it.each(['Win32', 'Linux x86_64', ''])('reads Ctrl on "%s"', platform => {
    setPlatform(platform);
    expect(primaryModifierLabel()).toBe('Ctrl');
  });
});
