import { describe, expect, it } from 'vitest';
import { bitLength, sha256Hex } from '../sha256';

describe('sha256Hex', () => {
  // FIPS 180-2 vectors, a multi-block text, and non-ASCII UTF-8 (digests from Python's hashlib).
  it('matches the reference digests', () => {
    expect(sha256Hex('')).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
    expect(sha256Hex('abc')).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
    expect(sha256Hex('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq'))
      .toBe('248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1');
    expect(sha256Hex('x'.repeat(1000))).toBe('44f8354494a5ba03ba1792a8d3e9c534c47a9181980fde7a3f44b06ef2ae7c7f');
    expect(sha256Hex('https://ntfy.example.test/atelier-é'))
      .toBe('a7ce1443e424dc9386d9960adbf4e883f3ca44f2052e0b4b37a1902935176165');
  });

  it('matches the one-million-a vector', () => {
    expect(sha256Hex('a'.repeat(1_000_000))).toBe('cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0');
  });

  // From 512 MiB on, the length in bits takes more than 32 bits: both halves are written.
  it('writes the length in bits on 64 bits', () => {
    expect([...bitLength(3)]).toEqual([0, 0, 0, 0, 0, 0, 0, 24]);
    expect([...bitLength(2 ** 29 - 1)]).toEqual([0, 0, 0, 0, 0xff, 0xff, 0xff, 0xf8]);
    expect([...bitLength(2 ** 29)]).toEqual([0, 0, 0, 1, 0, 0, 0, 0]);
    expect([...bitLength(2 ** 29 + 1)]).toEqual([0, 0, 0, 1, 0, 0, 0, 8]);
    expect([...bitLength(2 ** 32 + 32)]).toEqual([0, 0, 0, 8, 0, 0, 1, 0]);
  });
});
