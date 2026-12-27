/**
 * KT-2152 — a confirmation code that stays valid for a while: a value shows at
 * once, an export still asks to confirm, anything else asks for a new code.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { I18nProvider } from '../../lib/I18nContext';
import { mcps, setAuthToken, setup, trust } from '../../lib/api';
import { closeCodeWindow, codeDuration, liveCodeWindow } from '../../lib/strongCodeWindow';
import { currentStrongPrompt } from '../../lib/strongConfirm';
import type { StrongCodeWorth } from '../../types/generated';
import { CodeWindowBadge } from '../CodeWindowBadge';
import { StrongConfirmDialog } from '../StrongConfirmDialog';

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
const ok = (data: unknown) => json({ success: true, data, error: null });

/** What the fake server accepts. */
let valid: string | null;
let minted: number;
let validSecs: number;
let locked: boolean;
/** What a call to `/trust` answers, when it is not done. */
let trustAnswer: Response | null;
const calls: { method: string; path: string; headers: Record<string, string> }[] = [];

const worth = (method: string, path: string): StrongCodeWorth => ({
  valid_for_secs: validSecs,
  covered: path.endsWith('/reveal') ? 'show' : path.endsWith('/bundles/export') && method === 'POST' ? 'confirm' : null,
});

const server = async (url: string, init: RequestInit = {}) => {
  const path = String(url);
  const method = init.method ?? 'GET';
  const headers = init.headers as Record<string, string>;
  calls.push({ method, path, headers });
  if (path.endsWith('/api/trust/grants')) {
    if (locked) {
      valid = null;
      return json({ success: false, data: null, error: 'locked', error_code: 'confirmation_locked' }, 429);
    }
    minted += 1;
    valid = validSecs > 0 ? `kcw_${minted}` : null;
    return ok({ grant: `kgr_${minted}`, expires_in_secs: 120, ...(valid && { code_window: { token: valid, valid_for_secs: validSecs, approves: false } }) });
  }
  if (path.endsWith('/api/trust/code-window')) { valid = null; return ok(true); }
  if (path.includes('/api/trust')) {
    return locked ? json({ success: false, data: null, error: 'locked', error_code: 'confirmation_locked' }, 429)
      : trustAnswer ?? ok({});
  }
  const { covered } = worth(method, path);
  const passes = headers['X-Kronn-Grant'] !== undefined
    || (valid !== null && headers['X-Kronn-Code-Window'] === valid
      && (covered === 'show' || (covered === 'confirm' && headers['X-Kronn-Code-Window-Confirmed'] === '1')));
  return passes ? ok([]) : json({
    success: false, data: worth(method, path), error: 'needs the code', error_code: 'strong_confirmation_required',
  }, 403);
};

/** `Intl` separates a number from its unit with a no-break space. */
const plain = (text: string | null | undefined) => text?.replace(/[\u00a0\u202f]/g, ' ');

const typeCode = async () => {
  fireEvent.change(await screen.findByTestId('strong-confirm-input'), { target: { value: '123456' } });
  fireEvent.click(screen.getByTestId('strong-confirm-submit'));
};
const exportPlugins = () => mcps.exportBundle({ include_values: true, passphrase: 'p', config_ids: ['c1'] } as never);

beforeEach(() => {
  valid = null; minted = 0; validSecs = 120; locked = false; trustAnswer = null; calls.length = 0;
  vi.stubGlobal('fetch', vi.fn(server));
  render(<I18nProvider><StrongConfirmDialog /><CodeWindowBadge /></I18nProvider>);
});
afterEach(() => {
  currentStrongPrompt()?.answer(null);
  act(() => closeCodeWindow());
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('a code that stays valid', () => {
  it('says so, then shows the next value with no dialog', async () => {
    const first = mcps.revealSecrets('c1');
    expect(plain((await screen.findByTestId('strong-confirm-worth')).textContent)).toContain('Code valable 2 minutes');
    await typeCode();
    await first;
    expect(plain(screen.getByTestId('code-window-badge').textContent)).toContain('Code encore valable 2 min');

    await mcps.revealSecrets('c2');
    expect(screen.queryByTestId('strong-confirm-dialog')).toBeNull();
    expect(minted).toBe(1);
    // The token goes to the server only when asked, and nowhere else.
    expect(calls.filter(call => call.path.endsWith('/c2/reveal')).map(call => call.headers['X-Kronn-Code-Window']))
      .toEqual([undefined, 'kcw_1']);
    expect(JSON.stringify([{ ...localStorage }, { ...sessionStorage }])).not.toContain('kcw_');
    expect(document.cookie + window.location.href).not.toContain('kcw_');
  });

  it('still asks to confirm an export, without the code', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;

    const declined = exportPlugins().then(() => null, (error: unknown) => error);
    await screen.findByTestId('strong-confirm-dialog');
    expect(screen.queryByTestId('strong-confirm-input')).toBeNull();
    expect(plain(screen.getByTestId('strong-confirm-worth').textContent)).toContain('encore valable 2 minutes');
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    expect(await declined).toBeInstanceOf(Error);

    const done = exportPlugins();
    fireEvent.click(await screen.findByTestId('strong-confirm-submit'));
    await done;
    expect(calls.at(-1)?.headers['X-Kronn-Code-Window-Confirmed']).toBe('1');
    expect(minted).toBe(1);
  });

  it('asks for a new code on any other action', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    const reset = setup.reset();
    expect(plain((await screen.findByTestId('strong-confirm-worth')).textContent)).toContain('à chaque fois');
    expect(screen.queryByText('Régler la durée')).toBeNull();
    await typeCode();
    await reset;
    expect(minted).toBe(2);
  });

  it('is single use by default, and says where to change it', async () => {
    validSecs = 0;
    const first = mcps.revealSecrets('c1');
    expect(plain((await screen.findByTestId('strong-confirm-worth')).textContent)).toContain('Code à usage unique');
    expect(screen.getByText('Régler la durée').getAttribute('href')).toBe('/config/security#settings-authenticator');
    await typeCode();
    await first;
    expect(screen.queryByTestId('code-window-badge')).toBeNull();
  });

  it('asks for the code again, with no reproach, once the server ended it', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    valid = null;
    const next = mcps.revealSecrets('c2');
    await screen.findByTestId('strong-confirm-input');
    expect(screen.queryByTestId('strong-confirm-refused')).toBeNull();
    expect(screen.queryByTestId('code-window-badge')).toBeNull();
    await typeCode();
    await next;
  });

  it('ends with the button and with a change of API token, on the server too', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    fireEvent.click(screen.getByTestId('code-window-end'));
    expect(screen.queryByTestId('code-window-badge')).toBeNull();
    await waitFor(() => expect(valid).toBeNull());
    expect(calls.at(-1)).toMatchObject({ method: 'DELETE', headers: { 'X-Kronn-Code-Window': 'kcw_1' } });

    const again = mcps.revealSecrets('c1');
    await typeCode();
    await again;
    act(() => setAuthToken(null));
    expect(liveCodeWindow()).toBeNull();
  });

  it('forgets the code when too many wrong ones lock the confirmation', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    locked = true;
    const reset = setup.reset().catch(() => undefined);
    await typeCode();
    expect((await screen.findByTestId('strong-confirm-refused')).textContent).not.toBe('');
    expect(screen.queryByTestId('code-window-badge')).toBeNull();
    fireEvent.click(screen.getByTestId('strong-confirm-cancel'));
    await reset;
  });

  it.each([
    ['the authenticator is turned off', () => trust.disableProof('123456')],
    ['a level changes', () => trust.set('room', 'r1', {} as never)],
    ['a level follows the wider one again', () => trust.clear('room', 'r1')],
    ['Kronn is reset', async () => { const done = setup.reset(); await typeCode(); await done; }],
  ])('ends the countdown when %s', async (_, change) => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    expect(screen.getByTestId('code-window-badge')).toBeInTheDocument();
    await act(change as () => Promise<void>);
    expect(screen.queryByTestId('code-window-badge')).toBeNull();
  });

  it('keeps the code through a read or a refused change of level, not through a lockout', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    await trust.overview();
    trustAnswer = json({ success: false, data: null, error: 'wrong', error_code: 'invalid_proof' }, 403);
    await expect(trust.disableProof('000000')).rejects.toThrow('wrong');
    expect(liveCodeWindow()).not.toBeNull();
    locked = true;
    await expect(trust.disableProof('000000')).rejects.toThrow('locked');
    expect(liveCodeWindow()).toBeNull();
  });

  it('gives the code field back when it ends while the dialog is open', async () => {
    const first = mcps.revealSecrets('c1');
    await typeCode();
    await first;
    const done = exportPlugins();
    await screen.findByTestId('strong-confirm-dialog');
    expect(screen.queryByTestId('strong-confirm-input')).toBeNull();
    act(() => closeCodeWindow());
    await typeCode();
    await done;
    expect(minted).toBe(2);
  });
});

it('words a duration in the interface language', () => {
  expect(plain(codeDuration('fr', 102))).toBe('1 minute 42 secondes');
  expect(plain(codeDuration('en', 60))).toBe('1 minute');
  expect(plain(codeDuration('es', 0))).toBe('0 segundos');
});
