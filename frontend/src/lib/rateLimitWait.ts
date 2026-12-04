// KT-2117 — how long a task worker waits for its own agent when the provider announces
// a rate-limit reset, before moving to another agent. 0 turns the wait off.

/** Mirrored from `MAX_RATE_LIMIT_WAIT_MIN_LIMIT` and `DEFAULT_RATE_LIMIT_WAIT_MAX_MIN`. */
export const MIN_RATE_LIMIT_WAIT_MIN = 0;
export const MAX_RATE_LIMIT_WAIT_MIN = 60;
export const DEFAULT_RATE_LIMIT_WAIT_MIN = 15;

export function validRateLimitWait(minutes: number): boolean {
  return Number.isInteger(minutes) && minutes >= MIN_RATE_LIMIT_WAIT_MIN && minutes <= MAX_RATE_LIMIT_WAIT_MIN;
}

// While it waits, the backend leaves `rate_limit_wait: redispatch at <time>` as the
// queued execution's progress reason (`RATE_LIMIT_WAIT_PREFIX`).
const WAIT_REASON = /^rate_limit_wait:\s*redispatch at (.+)$/;

/** When a worker waiting for its agent's announced reset restarts, or `null` for any other reason. */
export function parseRateLimitWait(reason: string | null | undefined): { restart: string } | null {
  const match = reason ? WAIT_REASON.exec(reason.trim()) : null;
  return match ? { restart: match[1].trim() } : null;
}
