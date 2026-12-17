import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

const { contacts } = vi.hoisted(() => ({ contacts: { gravatar: vi.fn() } }));
vi.mock('../api', () => ({ contacts }));

import { gravatarHash, initialsFromPseudo, knownGravatar, loadGravatar } from '../gravatar';

describe('gravatarHash', () => {
  it('is the SHA-256 of the address (Gravatar API contract)', () => {
    // `printf %s hello@example.com | shasum -a 256`; https://docs.gravatar.com/api/avatars/hash/
    expect(gravatarHash('hello@example.com')).toBe(
      '1753bdb368271a785887ddbfb926164f2f7c6a88f609c07ff0401c5572955206',
    );
  });

  it('lowercases + trims the email before hashing', () => {
    // Two casings of the same address must hit the same gravatar.
    expect(gravatarHash('  Hello@Example.COM  ')).toBe(gravatarHash('hello@example.com'));
  });

  it('produces different hashes for different emails', () => {
    expect(gravatarHash('alice@example.com')).not.toBe(gravatarHash('bob@example.com'));
  });
});

// KT-2448 — the browser asks the backend, never gravatar.com.
describe('loadGravatar', () => {
  beforeEach(() => {
    contacts.gravatar.mockReset();
    globalThis.URL.createObjectURL = vi.fn(() => 'blob:avatar');
  });
  afterEach(() => vi.useRealTimers());

  it('asks the backend once per address and size, and caches the object URL', async () => {
    contacts.gravatar.mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    expect(knownGravatar('once@example.test', 20)).toBeUndefined();
    const [first, second] = await Promise.all([
      loadGravatar('once@example.test', 20),
      loadGravatar(' Once@Example.test ', 20),
    ]);
    expect(first).toBe('blob:avatar');
    expect(second).toBe('blob:avatar');
    expect(contacts.gravatar).toHaveBeenCalledTimes(1);
    expect(contacts.gravatar).toHaveBeenCalledWith(gravatarHash('once@example.test'), 20);
    expect(knownGravatar('once@example.test', 20)).toBe('blob:avatar');
    // Another size is another image.
    await loadGravatar('once@example.test', 96);
    expect(contacts.gravatar).toHaveBeenLastCalledWith(gravatarHash('once@example.test'), 96);
  });

  it('resolves null, for the initials, when Gravatar is unreachable or the call fails', async () => {
    contacts.gravatar.mockResolvedValueOnce(null);
    expect(await loadGravatar('offline@example.test', 20)).toBeNull();
    contacts.gravatar.mockRejectedValueOnce(new TypeError('Failed to fetch'));
    expect(await loadGravatar('broken@example.test', 20)).toBeNull();
    expect(knownGravatar('offline@example.test', 20)).toBeNull();
  });

  it('asks again for a missing avatar after a while, not on every render', async () => {
    vi.useFakeTimers({ toFake: ['Date'] });
    contacts.gravatar.mockResolvedValueOnce(null);
    expect(await loadGravatar('later@example.test', 20)).toBeNull();
    expect(await loadGravatar('later@example.test', 20)).toBeNull();
    expect(contacts.gravatar).toHaveBeenCalledTimes(1);
    vi.setSystemTime(Date.now() + 6 * 60 * 1000);
    expect(knownGravatar('later@example.test', 20)).toBeUndefined();
    contacts.gravatar.mockResolvedValueOnce(new Blob(['png'], { type: 'image/png' }));
    expect(await loadGravatar('later@example.test', 20)).toBe('blob:avatar');
    expect(contacts.gravatar).toHaveBeenCalledTimes(2);
  });
});

describe('initialsFromPseudo', () => {
  it('returns first letter of each part for two-word pseudos', () => {
    expect(initialsFromPseudo('Jane Doe')).toBe('JD');
    expect(initialsFromPseudo('Mary  Sue')).toBe('MS'); // collapses whitespace
  });

  it('takes first 2 chars for a single-word pseudo', () => {
    expect(initialsFromPseudo('priol')).toBe('PR');
    expect(initialsFromPseudo('al')).toBe('AL');
  });

  it('uppercases the result regardless of input casing', () => {
    expect(initialsFromPseudo('jane doe')).toBe('JD');
    expect(initialsFromPseudo('alice')).toBe('AL');
  });

  it('uses 3+ word pseudos by taking initials of the first two words', () => {
    expect(initialsFromPseudo('Jean Pierre Dupont')).toBe('JP');
  });

  it('does not crash on a single-character pseudo', () => {
    // `pseudo.slice(0, 2)` on a 1-char string returns the 1 char.
    expect(initialsFromPseudo('x')).toBe('X');
  });
});
