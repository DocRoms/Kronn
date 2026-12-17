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

// KT-2448 — a fresh module each: the queue and the cache are module state.
describe('loadGravatar limits', () => {
  beforeEach(() => {
    vi.resetModules();
    contacts.gravatar.mockReset();
    let n = 0;
    globalThis.URL.createObjectURL = vi.fn(() => `blob:avatar-${++n}`);
    globalThis.URL.revokeObjectURL = vi.fn();
  });

  it('asks the backend for two avatars at a time at most', async () => {
    const { loadGravatar: load } = await import('../gravatar');
    const answers: Array<(blob: Blob | null) => void> = [];
    contacts.gravatar.mockImplementation(
      () => new Promise<Blob | null>(resolve => answers.push(resolve)),
    );
    const all = Promise.all(['a', 'b', 'c', 'd', 'e'].map(name => load(`${name}@example.test`, 20)));
    await vi.waitFor(() => expect(contacts.gravatar).toHaveBeenCalledTimes(2));
    answers[0](null);
    await vi.waitFor(() => expect(contacts.gravatar).toHaveBeenCalledTimes(3));
    answers[1](null);
    answers[2](null);
    await vi.waitFor(() => expect(contacts.gravatar).toHaveBeenCalledTimes(5));
    answers[3](null);
    answers[4](null);
    expect(await all).toEqual([null, null, null, null, null]);
  });

  it('drops a queued request once everyone who asked for it has gone', async () => {
    const { loadGravatar: load } = await import('../gravatar');
    const answers: Array<(blob: Blob | null) => void> = [];
    contacts.gravatar.mockImplementation(
      () => new Promise<Blob | null>(resolve => answers.push(resolve)),
    );
    const typed = new AbortController();
    const kept = new AbortController();
    const loads = [
      load('a@example.test', 96),
      load('b@example.test', 96),
      load('stale@example.test', 96, typed.signal),
      load('final@example.test', 96, kept.signal),
    ];
    await vi.waitFor(() => expect(contacts.gravatar).toHaveBeenCalledTimes(2));
    typed.abort();
    answers[0](null);
    answers[1](null);
    await vi.waitFor(() => expect(contacts.gravatar).toHaveBeenCalledTimes(3));
    answers[2](null);
    await Promise.all(loads);
    expect(contacts.gravatar).toHaveBeenCalledTimes(3);
    expect(contacts.gravatar).toHaveBeenLastCalledWith(gravatarHash('final@example.test'), 96);
  });

  it('asks again after a failed call instead of keeping the initials for minutes', async () => {
    const { knownGravatar: known, loadGravatar: load } = await import('../gravatar');
    contacts.gravatar.mockRejectedValueOnce(new Error('401'));
    expect(await load('token@example.test', 20)).toBeNull();
    expect(known('token@example.test', 20)).toBeUndefined();
    contacts.gravatar.mockResolvedValueOnce(new Blob(['png'], { type: 'image/png' }));
    expect(await load('token@example.test', 20)).toBe('blob:avatar-1');
    expect(contacts.gravatar).toHaveBeenCalledTimes(2);
  });

  it('keeps the avatars read last and revokes the URL of the one it drops', async () => {
    const { knownGravatar: known, loadGravatar: load } = await import('../gravatar');
    contacts.gravatar.mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    expect(await load('first@example.test', 20)).toBe('blob:avatar-1');
    expect(await load('second@example.test', 20)).toBe('blob:avatar-2');
    for (let i = 0; i < 126; i++) await load(`fill-${i}@example.test`, 20);
    // On screen again: read last, so the second is now the oldest.
    expect(known('first@example.test', 20)).toBe('blob:avatar-1');
    expect(URL.revokeObjectURL).not.toHaveBeenCalled();
    await load('one-more@example.test', 20);
    expect(URL.revokeObjectURL).toHaveBeenCalledTimes(1);
    expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:avatar-2');
    expect(known('second@example.test', 20)).toBeUndefined();
    expect(known('first@example.test', 20)).toBe('blob:avatar-1');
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
