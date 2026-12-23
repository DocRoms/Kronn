// KT-2569 — how often Kronn reads the CI result of the pull requests a room's
// plan links. 0 turns it off.

/** Mirrored from `MAX_PULL_REQUEST_CI_POLL_MIN` and `DEFAULT_PULL_REQUEST_CI_POLL_MIN`. */
export const MIN_CI_POLL_MIN = 0;
export const MAX_CI_POLL_MIN = 60;
export const DEFAULT_CI_POLL_MIN = 3;

export function validCiPoll(text: string): boolean {
  const minutes = Number(text);
  return text.trim() !== '' && Number.isInteger(minutes) && minutes >= MIN_CI_POLL_MIN && minutes <= MAX_CI_POLL_MIN;
}
