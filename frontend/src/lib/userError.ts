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
import type { ApiResponse } from './api';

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
export function refusalMessage(e: unknown, fallback?: string): string {
  if (e instanceof ApiRequestError && e.body !== undefined && e.message.trim()) {
    return e.message.trim();
  }
  return userError(e, fallback);
}

/** A coded refusal's sentence: its key and the `error_params` it shows, in order.
 *  `count` names the one `tp` counts (shown as `{0}`, the others after it). */
interface CodedSentence { key: string; params: readonly string[]; count?: string }

/** KT-2270 — the refusals the interface words itself, by `error_code`, first sentence whose values came
 *  (English `error` for agents: docs/conventions/server-reason-codes.md); a Rust test checks `batch_*`. */
const CODED_REFUSALS: Readonly<Record<string, readonly CodedSentence[]>> = {
  batch_child_running: [{ key: 'refusal.batchChildRunning', params: ['child'] }],
  batch_changed: [{ key: 'refusal.batchChanged', params: [] }],
  batch_child_worktree_in_use: [{ key: 'refusal.batchChildWorktreeInUse', params: ['child'] }],
  batch_child_unsaved_work: [{ key: 'refusal.batchChildUnsavedWork', params: ['child'] }],
  batch_child_worktree_unreadable: [{ key: 'refusal.batchChildWorktreeUnreadable', params: ['child'] }],
  batch_child_orphan_checkout: [{ key: 'refusal.batchChildOrphanCheckout', params: ['child'] }],
  batch_child_worktree_changed: [{ key: 'refusal.batchChildWorktreeChanged', params: ['child'] }],
  batch_child_task_execution: [
    { key: 'refusal.batchChildTaskExecution', params: ['executions', 'child'], count: 'executions' },
  ],
  batch_child_checkout_held: [
    { key: 'refusal.batchChildCheckoutHeldUntil', params: ['child', 'retry_after'] },
    { key: 'refusal.batchChildCheckoutHeld', params: ['child'] },
  ],
  isolated_base_unresolved: [{ key: 'refusal.isolatedBaseUnresolved', params: [] }],
};

/** The named values a coded refusal's sentence shows (`error_params`), when the body has them. */
export function refusalParams(e: unknown): Record<string, string> {
  const params = e instanceof ApiRequestError
    ? (e.body as Partial<ApiResponse<unknown>> | undefined)?.error_params
    : undefined;
  if (typeof params !== 'object' || params === null || Array.isArray(params)) return {};
  return Object.fromEntries(
    Object.entries(params).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
  );
}

/** The server's own text of a refusal, exactly as received (« Details »), when it sent one. */
export function refusalDetail(e: unknown): string | null {
  if (!(e instanceof ApiRequestError) || e.body === undefined) return null;
  const error = (e.body as Partial<ApiResponse<unknown>>).error;
  return typeof error === 'string' && error.trim() ? error : null;
}

type Translate = (key: string, ...args: (string | number)[]) => string;
type TranslatePlural = (key: string, count: number, ...args: (string | number)[]) => string;

/** A time a refusal names, in the interface's language: the day too when it is not today. */
function refusalTime(iso: string, locale: string): string | undefined {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return undefined;
  const today = at.toDateString() === new Date().toDateString();
  return today
    ? at.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })
    : at.toLocaleString(locale, { dateStyle: 'short', timeStyle: 'short' });
}

/** A refusal in the interface's language when its code is known, else `refusalMessage`.
 *  A server that sends fewer values than every sentence shows (an older one) keeps its own. */
export function localizedRefusal(
  e: unknown,
  t: Translate,
  tp?: TranslatePlural,
  locale = 'en',
): string {
  if (!(e instanceof ApiRequestError) || !e.code || !Object.hasOwn(CODED_REFUSALS, e.code)) {
    return refusalMessage(e);
  }
  const given = refusalParams(e);
  for (const { key, params, count } of CODED_REFUSALS[e.code]) {
    const values = params.map(name => (name === 'retry_after' && given[name] !== undefined
      ? refusalTime(given[name], locale)
      : given[name]));
    if (values.some(value => value === undefined)) continue;
    if (count === undefined) return t(key, ...(values as string[]));
    const counted = Number(given[count]);
    if (!Number.isInteger(counted) || counted < 0) continue;
    const others = params.flatMap((name, index) => (name === count ? [] : [values[index] as string]));
    return tp ? tp(key, counted, ...others) : t(`${key}.other`, counted, ...others);
  }
  return refusalMessage(e);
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
