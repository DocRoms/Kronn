// Transforms raw error objects/strings into user-friendly messages.
//
// Before: toast(String(e), 'error')  →  "TypeError: Cannot read property 'x' of undefined"
// After:  toast(userError(e), 'error')  →  "Une erreur est survenue. Réessayez."
//
// The function tries to extract a meaningful message from the error:
// 1. If it's an ApiResponse error string from the backend (e.g. "DB error: ..."), keep it
// 2. If it's a network error, translate to plain language
// 3. If it's gibberish (stack trace, TypeError), fall back to generic message

import { ApiRequestError } from './apiRequestError';

/** Known backend error prefixes that are already human-readable. */
const BACKEND_PREFIXES = [
  'Project path',
  'Directory does not exist',
  'A project with this path',
  'Invalid',
  'Workflow',
  'Quick prompt',
  // KT-1017 — inline-code refusals are long and carry the fix: keep them whole.
  'Quick Exec',
  'Step Exec',
  'Recovery failed',
  'Discussion',
  'Unsupported',
  'Message too long',
  // KT-1529 — the refusal names the limit, the model and the fix: keep it whole.
  'Prompt too long',
  'partial_pending',
  // 0.8.6 — `api()` throws `Error("Server error (HTTP 422) — <body>")`
  // when axum's Json extractor rejects a payload (missing field, null
  // where non-Option, type mismatch). Pre-fix the `at line N column M`
  // substring tripped the "looks like stack trace" guard and the user
  // saw a generic "Une erreur est survenue. Réessayez." Keep these
  // verbatim so debugging is possible from the toast alone.
  'Server error (HTTP',
  // KT-263 — AI doc folder refusals name the path that broke containment.
  'AI doc folder',
];

/** Extract a user-friendly error message from any thrown value. */
export function userError(e: unknown, fallback?: string): string {
  const raw = extractMessage(e);
  if (!raw) return fallback ?? genericError();

  // Backend ApiResponse errors are already readable
  if (BACKEND_PREFIXES.some(p => raw.startsWith(p))) return raw;

  // Network errors
  if (raw.includes('Failed to fetch') || raw.includes('NetworkError') || raw.includes('ERR_CONNECTION')) {
    return 'Impossible de contacter le serveur. Vérifiez votre connexion.';
  }
  if (raw.includes('timeout') || raw.includes('Timeout')) {
    return "La requête a pris trop de temps. Réessayez.";
  }
  if (raw.includes('413') || raw.includes('too large')) {
    return 'Le fichier est trop volumineux.';
  }
  if (raw.includes('401') || raw.includes('Unauthorized')) {
    return "Session expirée. Rechargez la page.";
  }

  // If it looks like a backend message (short, no stack trace), keep it
  if (raw.length < 200 && !raw.includes('\n') && !raw.includes('at ')) {
    return raw;
  }

  // Gibberish — generic fallback
  return fallback ?? genericError();
}

/**
 * KT-2209 — a refusal the backend worded for the person (an API response
 * with `success: false`, below HTTP 500), shown whole however long it is:
 * `userError` would replace a long one, or one with "at " in a path, by the
 * generic message, and retrying would fail the same way.
 */
export function refusalMessage(e: unknown): string {
  if (e instanceof ApiRequestError && e.body !== undefined && e.message.trim()) {
    return e.message.trim();
  }
  return userError(e);
}

function genericError(): string {
  return 'Une erreur est survenue. Réessayez.';
}

function extractMessage(e: unknown): string {
  if (!e) return '';
  if (typeof e === 'string') return e.trim();
  if (e instanceof Error) return e.message.trim();
  if (typeof e === 'object' && e !== null) {
    const obj = e as Record<string, unknown>;
    if (typeof obj.message === 'string') return obj.message.trim();
    if (typeof obj.error === 'string') return obj.error.trim();
  }
  try { return String(e).trim(); } catch { return ''; }
}
