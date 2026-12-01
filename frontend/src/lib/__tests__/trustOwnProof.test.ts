// KT-2103 — the trust routes take their code in the body, from the access
// dialog: their `strong_confirmation_required` reaches that dialog, never the
// global one (whose grant they would not read).
import { afterEach, describe, expect, it, vi } from 'vitest';
import { isTrustRoute, trust, trustAgents } from '../api';
import { ApiRequestError } from '../apiRequestError';
import { currentStrongPrompt } from '../strongConfirm';

const json = (body: unknown, status: number) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

const codeRefused = () => json({
  success: false, data: null, error: 'missing, wrong or already used', error_code: 'strong_confirmation_required',
}, 403);

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('a trust write refused for its code', () => {
  it('throws the refusal to its caller, with no global prompt and no grant', async () => {
    const fetchMock = vi.fn().mockImplementation(() => Promise.resolve(codeRefused()));
    vi.stubGlobal('fetch', fetchMock);
    const gates = { acknowledged_risks: true, acknowledged_vault_unprotected: false, proof: '000000' };

    const refusal = await trust.set('room', 'r1', { level: 'full', ...gates }).catch(error => error);
    expect(refusal).toBeInstanceOf(ApiRequestError);
    expect((refusal as ApiRequestError).code).toBe('strong_confirmation_required');
    await expect(trustAgents.clear({ scope: 'room', id: 'r1' }, 'Codex', gates)).rejects.toBeInstanceOf(ApiRequestError);

    expect(currentStrongPrompt()).toBeNull();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(fetchMock.mock.calls.every(([url]) => !String(url).includes('/api/trust/grants'))).toBe(true);
    // The DELETE carries the gates as its body.
    const [, init] = fetchMock.mock.calls[1];
    expect(init.method).toBe('DELETE');
    expect(JSON.parse(init.body as string)).toEqual(gates);
  });
});

describe('the trust routes left to their own dialog', () => {
  it('are /trust and the routes under it, never a sibling path', () => {
    for (const path of ['/trust', '/trust/instance', '/trust/rooms/r1', '/trust?scope=room']) {
      expect(isTrustRoute(path), path).toBe(true);
    }
    for (const path of ['/trusted-hosts', '/trustee', '/projects/trust', '/']) {
      expect(isTrustRoute(path), path).toBe(false);
    }
  });
});
