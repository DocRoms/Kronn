import { describe, it, expect } from 'vitest';
import { formatRateLimitRestart, parseRateLimitWait } from '../rateLimitWait';

// KT-2117 — the backend writes the redispatch instant (RFC 3339, UTC); the card
// shows it in the viewer's own time zone and locale.
describe('rate-limit wait restart', () => {
  it('reads the redispatch instant from the queued reason', () => {
    const wait = parseRateLimitWait('rate_limit_wait: redispatch at 2026-12-05T14:41:00Z');
    expect(wait?.at?.toISOString()).toBe('2026-12-05T14:41:00.000Z');
    expect(parseRateLimitWait('task_worker_queued: 2/2')).toBeNull();
    expect(parseRateLimitWait(null)).toBeNull();
  });

  it('keeps the text of a marker written before the instant was', () => {
    const wait = parseRateLimitWait('rate_limit_wait: redispatch at 15:41 UTC');
    expect(wait).toEqual({ at: null, restart: '15:41 UTC' });
  });

  it('shows the time in the viewer time zone, not UTC', () => {
    const at = new Date('2026-12-05T14:41:00Z');
    const now = new Date('2026-12-05T14:30:00Z');
    expect(formatRateLimitRestart(at, 'fr', now, 'Europe/Paris')).toBe('15:41');
    expect(formatRateLimitRestart(at, 'en-US', now, 'America/New_York')).toBe('09:41 AM');
    expect(formatRateLimitRestart(at, 'fr', now, 'Europe/Paris')).not.toContain('UTC');
  });

  it('adds the date, in the locale order, when the restart is on another local day', () => {
    // 23:30 UTC is already the next day in Paris: the date says so.
    const at = new Date('2026-12-05T23:30:00Z');
    const now = new Date('2026-12-05T22:00:00Z');
    const paris = formatRateLimitRestart(at, 'fr', now, 'Europe/Paris');
    expect(paris).toContain('6');
    expect(paris).toContain('00:30');
    const newYork = formatRateLimitRestart(at, 'en-US', now, 'America/New_York');
    expect(newYork).toBe('06:30 PM');
    const later = formatRateLimitRestart(new Date('2026-12-07T08:05:00Z'), 'en-US', now, 'UTC');
    expect(later).toMatch(/^Dec 7, 08:05 AM$/);
  });
});
