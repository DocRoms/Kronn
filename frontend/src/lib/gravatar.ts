/**
 * Gravatar avatars by SHA-256 (Gravatar migrated from MD5 to SHA-256), loaded
 * through the backend's `/api/gravatar` route.
 */
import { contacts } from './api';
import { sha256Hex } from './sha256';

/** SHA-256 of the trimmed, lowercased address: Gravatar's avatar key. */
export function gravatarHash(email: string): string {
  return sha256Hex(email.trim().toLowerCase());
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
