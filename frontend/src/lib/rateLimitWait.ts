// KT-2117 — how long a task worker waits for its own agent when the provider announces
// a rate-limit reset, before moving to another agent. 0 turns the wait off.

/** Mirrored from `MAX_RATE_LIMIT_WAIT_MIN_LIMIT` and `DEFAULT_RATE_LIMIT_WAIT_MAX_MIN`. */
export const MIN_RATE_LIMIT_WAIT_MIN = 0;
export const MAX_RATE_LIMIT_WAIT_MIN = 60;
export const DEFAULT_RATE_LIMIT_WAIT_MIN = 15;

export function validRateLimitWait(minutes: number): boolean {
  return Number.isInteger(minutes) && minutes >= MIN_RATE_LIMIT_WAIT_MIN && minutes <= MAX_RATE_LIMIT_WAIT_MIN;
}

// While it waits, the backend leaves `rate_limit_wait: redispatch at <RFC 3339 instant>`
// as the queued execution's progress reason (`RATE_LIMIT_WAIT_PREFIX`). A marker
// written before that carries a `15:41 UTC` stamp instead: shown as it reads.
const WAIT_REASON = /^rate_limit_wait:\s*redispatch at (.+)$/;

/** When a worker waiting for its agent's announced reset restarts, or `null` for any other reason. */
export function parseRateLimitWait(
  reason: string | null | undefined,
): { at: Date | null; restart: string } | null {
  const match = reason ? WAIT_REASON.exec(reason.trim()) : null;
  if (!match) return null;
  const restart = match[1].trim();
  const at = /^\d{4}-\d{2}-\d{2}T/.test(restart) ? new Date(restart) : null;
  return { at: at && !Number.isNaN(at.getTime()) ? at : null, restart };
}

/**
 * The restart in the viewer's time zone and locale: the time alone on the same
 * local day, with the date otherwise. `timeZone` is the browser's unless given.
 */
export function formatRateLimitRestart(
  at: Date,
  locale: string,
  now: Date = new Date(),
  timeZone?: string,
): string {
  const day = (date: Date) => date.toLocaleDateString('en-CA', { timeZone });
  const time: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', timeZone };
  return day(at) === day(now)
    ? at.toLocaleTimeString(locale, time)
    : at.toLocaleString(locale, { ...time, month: 'short', day: 'numeric' });
}
