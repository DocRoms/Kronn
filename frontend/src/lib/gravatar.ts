/**
 * Gravatar avatars by SHA-256 (Gravatar migrated from MD5 to SHA-256), loaded
 * through the backend's `/api/gravatar` route.
 */
import { contacts } from './api';

function sha256Sync(input: string): string {
  // Use a synchronous SHA-256 implementation for Gravatar hashing.
  // SubtleCrypto is async-only, so we use a minimal pure-JS SHA-256.
  const K = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
  ];

  function rotr(x: number, n: number) { return (x >>> n) | (x << (32 - n)); }
  function ch(x: number, y: number, z: number) { return (x & y) ^ (~x & z); }
  function maj(x: number, y: number, z: number) { return (x & y) ^ (x & z) ^ (y & z); }
  function sigma0(x: number) { return rotr(x, 2) ^ rotr(x, 13) ^ rotr(x, 22); }
  function sigma1(x: number) { return rotr(x, 6) ^ rotr(x, 11) ^ rotr(x, 25); }
  function gamma0(x: number) { return rotr(x, 7) ^ rotr(x, 18) ^ (x >>> 3); }
  function gamma1(x: number) { return rotr(x, 17) ^ rotr(x, 19) ^ (x >>> 10); }

  const bytes = new TextEncoder().encode(input);
  const bitLen = bytes.length * 8;

  // Padding
  const padLen = ((bytes.length + 8 >> 6) + 1) << 6;
  const padded = new Uint8Array(padLen);
  padded.set(bytes);
  padded[bytes.length] = 0x80;
  const view = new DataView(padded.buffer);
  view.setUint32(padLen - 4, bitLen, false);

  let h0 = 0x6a09e667, h1 = 0xbb67ae85, h2 = 0x3c6ef372, h3 = 0xa54ff53a;
  let h4 = 0x510e527f, h5 = 0x9b05688c, h6 = 0x1f83d9ab, h7 = 0x5be0cd19;

  const w = new Int32Array(64);

  for (let offset = 0; offset < padLen; offset += 64) {
    const block = new DataView(padded.buffer, offset, 64);
    for (let i = 0; i < 16; i++) w[i] = block.getInt32(i * 4, false);
    for (let i = 16; i < 64; i++) w[i] = (gamma1(w[i - 2]) + w[i - 7] + gamma0(w[i - 15]) + w[i - 16]) | 0;

    let a = h0, b = h1, c = h2, d = h3, e = h4, f = h5, g = h6, h = h7;

    for (let i = 0; i < 64; i++) {
      const t1 = (h + sigma1(e) + ch(e, f, g) + K[i] + w[i]) | 0;
      const t2 = (sigma0(a) + maj(a, b, c)) | 0;
      h = g; g = f; f = e; e = (d + t1) | 0;
      d = c; c = b; b = a; a = (t1 + t2) | 0;
    }

    h0 = (h0 + a) | 0; h1 = (h1 + b) | 0; h2 = (h2 + c) | 0; h3 = (h3 + d) | 0;
    h4 = (h4 + e) | 0; h5 = (h5 + f) | 0; h6 = (h6 + g) | 0; h7 = (h7 + h) | 0;
  }

  const hex = (n: number) => (n >>> 0).toString(16).padStart(8, '0');
  return hex(h0) + hex(h1) + hex(h2) + hex(h3) + hex(h4) + hex(h5) + hex(h6) + hex(h7);
}

/** SHA-256 of the trimmed, lowercased address: Gravatar's avatar key. */
export function gravatarHash(email: string): string {
  return sha256Sync(email.trim().toLowerCase());
}

/** A missing avatar is asked again after this, so a machine back online gets it. */
const MISS_RETRY_MS = 5 * 60 * 1000;
/** Avatars kept, least recently read first out (its object URL revoked). */
const MAX_SETTLED = 128;
/** Avatar requests at once: a slow network must leave the browser's few
 *  connections to Kronn free for the rest of the UI. */
const MAX_IN_FLIGHT = 2;
type Pending = { promise: Promise<string | null>; callers: number; unbound: boolean };
const settled = new Map<string, { url: string | null; at: number }>();
const inFlight = new Map<string, Pending>();
/** Avatars on screen: never evicted, so a mounted `<img>` keeps a live URL. */
const holds = new Map<string, number>();
const waiting: Array<() => void> = [];
let running = 0;

const cacheKey = (email: string, size: number) => `${gravatarHash(email)}:${size}`;

function remember(key: string, url: string | null) {
  const previous = settled.get(key);
  if (previous?.url && previous.url !== url) URL.revokeObjectURL(previous.url);
  settled.delete(key);
  settled.set(key, { url, at: Date.now() });
  trim();
}

function trim() {
  let excess = settled.size - MAX_SETTLED;
  for (const [key, entry] of settled) {
    if (excess <= 0) break;
    if (holds.has(key)) continue;
    settled.delete(key);
    if (entry.url) URL.revokeObjectURL(entry.url);
    excess -= 1;
  }
}

function queued<T>(task: () => Promise<T>): Promise<T> {
  return new Promise<void>(start => {
    if (running < MAX_IN_FLIGHT) {
      running += 1;
      start();
    } else {
      waiting.push(start);
    }
  })
    .then(task)
    .finally(() => {
      // The slot passes to the next request, or frees up.
      const next = waiting.shift();
      if (next) next();
      else running -= 1;
    });
}

/** The avatar's object URL, `null` when it cannot load, `undefined` when not known yet. */
export function knownGravatar(email: string, size: number): string | null | undefined {
  const key = cacheKey(email, size);
  const hit = settled.get(key);
  if (!hit || (hit.url === null && Date.now() - hit.at > MISS_RETRY_MS)) return undefined;
  // Read last, evicted last.
  settled.delete(key);
  settled.set(key, hit);
  return hit.url;
}

/** Keeps the avatar's URL while it is on screen; call the result on unmount. */
export function holdGravatar(email: string, size: number): () => void {
  const key = cacheKey(email, size);
  holds.set(key, (holds.get(key) ?? 0) + 1);
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    const count = (holds.get(key) ?? 1) - 1;
    if (count > 0) holds.set(key, count);
    else holds.delete(key);
    trim();
  };
}

/** KT-2448 — through the backend: an `<img>` on gravatar.com logs an error whenever the
 *  browser cannot reach it. Resolves to an object URL, or `null` for the initials.
 *  Once every caller's `signal` is aborted, a request still queued is not sent. */
export function loadGravatar(email: string, size: number, signal?: AbortSignal): Promise<string | null> {
  const key = cacheKey(email, size);
  const known = knownGravatar(email, size);
  if (known !== undefined) return Promise.resolve(known);
  let pending = inFlight.get(key);
  if (!pending) {
    const hash = gravatarHash(email);
    const entry: Pending = { promise: Promise.resolve(null), callers: 0, unbound: false };
    entry.promise = queued(async () => {
      if (!entry.unbound && entry.callers === 0) return { url: null, keep: false };
      const blob = await contacts.gravatar(hash, size);
      return { url: blob ? URL.createObjectURL(blob) : null, keep: true };
    })
      // A 401, a 5xx or Kronn out of reach says nothing about the avatar: asked again next time.
      .catch(() => ({ url: null, keep: false }))
      .then(({ url, keep }) => {
        if (keep) remember(key, url);
        inFlight.delete(key);
        return url;
      });
    inFlight.set(key, entry);
    pending = entry;
  }
  if (!signal) {
    pending.unbound = true;
  } else if (!signal.aborted) {
    const entry = pending;
    entry.callers += 1;
    signal.addEventListener('abort', () => { entry.callers -= 1; }, { once: true });
  }
  return pending.promise;
}

/**
 * Generate initials from a pseudo (for avatar fallback).
 * @returns 1-2 uppercase letters
 */
export function initialsFromPseudo(pseudo: string): string {
  const parts = pseudo.trim().split(/\s+/);
  if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
  return pseudo.slice(0, 2).toUpperCase();
}
