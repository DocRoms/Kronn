/**
 * KT-2332 round 5 — the locked screen sets a new API token with the owner's
 * code when an authenticator is enrolled: the regenerate call is refused with
 * `strong_confirmation_required`, the dialog takes the code, the code buys a
 * grant for that one call, and the call is sent again with it. The backend
 * replays this exact sequence while auth is locked
 * (`strong_confirm_gate::a_locked_auth_regenerates_the_token_with_the_owners_code`).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

import { I18nProvider } from '../../lib/I18nContext';
import { currentStrongPrompt } from '../../lib/strongConfirm';
import { AuthLockedScreen } from '../AuthLockedScreen';
import { StrongConfirmDialog } from '../StrongConfirmDialog';

const REGENERATE = '/api/config/auth-token/regenerate';
const GRANT = 'kgr_locked_screen';

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

const fetchMock = vi.fn<(url: string, init?: RequestInit) => Promise<Response>>();

/** What the screen sent, in order (the provider's language read aside). */
const sent = () =>
  fetchMock.mock.calls
    .filter(([url]) => !String(url).endsWith('/api/config/ui-language'))
    .map(([url, init]) => {
      const headers = (init?.headers ?? {}) as Record<string, string>;
      return {
        call: `${init?.method ?? 'GET'} ${new URL(String(url), 'http://localhost').pathname}`,
        code: headers['X-Kronn-Confirm'],
        grant: headers['X-Kronn-Grant'],
        body: init?.body ? JSON.parse(String(init.body)) : undefined,
      };
    });

beforeEach(async () => {
  fetchMock.mockReset();
  // The locked backend: the token row is unreadable, an authenticator is enrolled.
  fetchMock.mockImplementation(async (url, init) => {
    const path = new URL(String(url), 'http://localhost').pathname;
    const headers = (init?.headers ?? {}) as Record<string, string>;
    if (path === '/api/config/recovery/status') {
      return json({ success: true, data: { key_locked: false }, error: null });
    }
    if (path === '/api/trust/grants') {
      return json({ success: true, data: { grant: GRANT, expires_in_secs: 120 }, error: null });
    }
    if (path === REGENERATE && headers['X-Kronn-Grant'] === GRANT) {
      return json({ success: true, data: 'new-token-r5', error: null });
    }
    if (path === REGENERATE) {
      return json({
        success: false,
        data: null,
        error: 'this action needs the strong confirmation',
        error_code: 'strong_confirmation_required',
      }, 403);
    }
    return json({ success: false, data: null, error: `unexpected ${path}` }, 404);
  });
  vi.stubGlobal('fetch', fetchMock);
  render(
    <I18nProvider>
      <AuthLockedScreen onRestored={vi.fn()} />
      <StrongConfirmDialog />
    </I18nProvider>,
  );
  // The screen has read the recovery status.
  await screen.findByTestId('auth-locked-new-token-btn');
});

afterEach(() => {
  currentStrongPrompt()?.answer(null);
  cleanup();
  vi.unstubAllGlobals();
});

describe('the locked screen with an authenticator enrolled', () => {
  it('sets a new token with the code typed in the dialog, through a grant', async () => {
    fireEvent.click(await screen.findByTestId('auth-locked-new-token-btn'));
    fireEvent.change(await screen.findByTestId('strong-confirm-input'), { target: { value: '123456' } });
    fireEvent.click(screen.getByTestId('strong-confirm-submit'));

    await waitFor(() => expect(screen.getByTestId('auth-locked-new-token').textContent).toBe('new-token-r5'));
    expect(sent()).toEqual([
      { call: 'GET /api/config/recovery/status', code: undefined, grant: undefined, body: undefined },
      { call: `POST ${REGENERATE}`, code: undefined, grant: undefined, body: undefined },
      {
        call: 'POST /api/trust/grants',
        code: undefined,
        grant: undefined,
        body: { method: 'POST', path: REGENERATE, code: '123456' },
      },
      { call: `POST ${REGENERATE}`, code: undefined, grant: GRANT, body: undefined },
    ]);
    expect(screen.queryByTestId('auth-locked-message')).toBeNull();
  });

  it('says nothing when the owner closes the code dialog', async () => {
    fireEvent.click(await screen.findByTestId('auth-locked-new-token-btn'));
    fireEvent.click(await screen.findByTestId('strong-confirm-cancel'));

    await waitFor(() => expect(screen.queryByTestId('strong-confirm-dialog')).toBeNull());
    // The call has ended: the button is free again.
    await waitFor(() =>
      expect((screen.getByTestId('auth-locked-new-token-btn') as HTMLButtonElement).disabled).toBe(false));
    expect(screen.queryByTestId('auth-locked-message')).toBeNull();
    expect(sent().filter(request => request.call === 'POST /api/trust/grants')).toEqual([]);
  });
});
