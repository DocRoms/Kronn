// KT-2332 review — the code dialog's prompt keeps the words it names, never the
// request body; closing it is a choice on every path, downloads included; the
// answer that opens Docker from Kronn's card says which scope it opens.
import { describe, it, expect, vi, afterEach } from 'vitest';
import { waitFor } from '@testing-library/react';
import { config, discussions } from '../api';
import { exportAndDownload } from '../exportDownload';
import { currentStrongPrompt, isStrongDeclined, isStrongExhausted, StrongConfirmDeclined } from '../strongConfirm';
import { getUILocale, loadLocale, setUILocale } from '../i18n';
import { localizedRefusal, userError } from '../userError';

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
const asked = () => json({
  success: false, error: 'this action needs the strong confirmation', error_code: 'strong_confirmation_required',
}, 403);

afterEach(() => {
  currentStrongPrompt()?.answer(null);
  vi.unstubAllGlobals();
});

describe('the strong-confirmation prompt', () => {
  it('keeps no passphrase from the body it was asked for', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => asked()));
    const pending = config.setRecovery('correct horse battery staple', 'old-secret-phrase');

    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    const prompt = currentStrongPrompt()!;
    const kept = JSON.stringify(prompt);
    expect(kept).not.toContain('correct horse battery staple');
    expect(kept).not.toContain('old-secret-phrase');
    expect(prompt).not.toHaveProperty('body');
    expect(prompt.path).toBe('/api/config/recovery/set');

    prompt.answer(null);
    await expect(pending).rejects.toBeInstanceOf(StrongConfirmDeclined);
  });

  it.each([
    ['project', 'strongConfirm.do.dockerElevationProject'],
    ['discussion', 'strongConfirm.do.dockerElevationDiscussion'],
    ['allow-mcp-discussion', 'strongConfirm.do.mcpDiscussionTool'],
  ])('names the scope an elevation answer « %s » opens', async (choice, key) => {
    vi.stubGlobal('fetch', vi.fn(async () => asked()));
    const pending = discussions.answerQuestion('d1', 'q1', {
      selected_option_ids: [choice], item_answers: [], text: null, idempotency_key: `k-${choice}`,
    });

    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    expect(currentStrongPrompt()!.action).toMatchObject({ key, reason: 'reach' });
    currentStrongPrompt()!.answer(null);
    await expect(pending).rejects.toSatisfy(isStrongDeclined);
  });
});

describe('a download whose code dialog is closed', () => {
  it('rejects as declined instead of answering the refusal', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => asked()));
    const pending = config.exportData();

    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer(null);
    await expect(pending).rejects.toBeInstanceOf(StrongConfirmDeclined);
  });

  it('shows no error toast', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => asked()));
    const toast = vi.fn();
    const done = exportAndDownload(() => config.exportData(), toast, (key: string) => key);

    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer(null);
    await done;
    expect(toast).not.toHaveBeenCalled();
  });
});

// KT-2332 — a screen that shows a declined call anyway shows no server English.
describe('a declined call worded anyway', () => {
  it.each([
    ['en', 'Cancelled: nothing was changed.'],
    ['fr', "Action annulée : rien n'a été modifié."],
    ['es', 'Acción cancelada: no se ha cambiado nada.'],
    ['zh', '已取消：未做任何更改。'],
  ] as const)('reads in the interface language (%s), never the refusal the server sent', async (locale, text) => {
    const before = getUILocale();
    await loadLocale(locale);
    setUILocale(locale);
    try {
      vi.stubGlobal('fetch', vi.fn(async () => asked()));
      const pending = config.setRecovery('a passphrase long enough');
      await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
      currentStrongPrompt()!.answer(null);
      const declined = await pending.catch((error: unknown) => error);

      expect(isStrongDeclined(declined)).toBe(true);
      expect((declined as Error).message).toBe(text);
      expect(userError(declined)).toBe(text);
      expect(localizedRefusal(declined, key => key)).toBe(text);
      expect((declined as StrongConfirmDeclined).code).toBe('strong_confirmation_required');
    } finally {
      setUILocale(before);
    }
  });
});

// KT-2332 — every code try refused: the call says so in the interface's language,
// never with the server's English about a header.
describe('a call whose code tries all run out', () => {
  const refusing = () => vi.fn(async (url: string) => (String(url).includes('/api/trust/grants')
    ? json({ success: false, error: 'send the current code in the X-Kronn-Confirm header', error_code: 'strong_confirmation_required' }, 403)
    : asked()));
  const answerFive = async () => {
    for (let tries = 0; tries < 5; tries += 1) {
      await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
      currentStrongPrompt()!.answer('000000');
      await Promise.resolve();
    }
  };

  it.each([
    ['en', 'Too many wrong codes: nothing was changed. Wait a few minutes, or use a backup code, then try again.'],
    ['fr', "Trop de codes incorrects : rien n'a été modifié. Patientez quelques minutes, ou utilisez un code de secours, puis réessayez."],
    ['es', 'Demasiados códigos incorrectos: no se ha cambiado nada. Espera unos minutos, o usa un código de recuperación, y vuelve a intentarlo.'],
    ['zh', '错误代码过多：未做任何更改。请等待几分钟，或使用恢复代码，然后重试。'],
  ] as const)('reads in the interface language (%s)', async (locale, text) => {
    const before = getUILocale();
    await loadLocale(locale);
    setUILocale(locale);
    try {
      vi.stubGlobal('fetch', refusing());
      const pending = config.setRecovery('a passphrase long enough').catch((error: unknown) => error);
      await answerFive();
      const refused = await pending;

      expect(isStrongExhausted(refused)).toBe(true);
      expect(isStrongDeclined(refused)).toBe(false);
      expect(userError(refused)).toBe(text);
      expect(localizedRefusal(refused, key => key)).toBe(text);
      expect(currentStrongPrompt()).toBeNull();
    } finally {
      setUILocale(before);
    }
  });

  it('rejects a download the same way', async () => {
    vi.stubGlobal('fetch', refusing());
    const pending = config.exportData().catch((error: unknown) => error);
    await answerFive();
    expect(isStrongExhausted(await pending)).toBe(true);
  });
});

// KT-2332 — the server's lock after repeated wrong codes (429 `confirmation_locked`)
// is a refusal a backup code answers, on every path that asks for a code.
describe('the lock after repeated wrong codes', () => {
  const locked = () => json({
    success: false, error: 'too many wrong codes: the confirmation is locked for 300 more seconds', error_code: 'confirmation_locked',
  }, 429);
  const granted = () => json({ success: true, data: { grant: 'kgr_test' } });

  it('asks a code again on a locked grant, worded by its code', async () => {
    let grants = 0;
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (!String(url).includes('/api/trust/grants')) return grants > 1 ? json({ success: true, data: null }) : asked();
      grants += 1;
      return grants === 1 ? locked() : granted();
    }));
    const pending = config.setRecovery('a passphrase long enough');
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    currentStrongPrompt()!.answer('000000');
    await waitFor(() => expect(currentStrongPrompt()?.messageCode).toBe('confirmation_locked'));
    currentStrongPrompt()!.answer('backup-code-1');
    await expect(pending).resolves.toBeNull();
  });

  it.each([
    ['a call', () => config.setRecovery('a passphrase long enough')],
    ['a download', () => config.exportData()],
  ])('asks a backup code at once when %s itself answers with the lock', async (_, call) => {
    let calls = 0;
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (String(url).includes('/api/trust/grants')) return granted();
      calls += 1;
      return calls === 1 ? locked() : json({ success: true, data: null });
    }));
    const pending = (call as () => Promise<unknown>)().catch((error: unknown) => error);
    await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
    // No code was sent, yet a normal one cannot lift the lock: the first dialog says so.
    expect(currentStrongPrompt()!.messageCode).toBe('confirmation_locked');
    currentStrongPrompt()!.answer('backup-code-1');
    expect(isStrongExhausted(await pending)).toBe(false);
    expect(calls).toBe(2);
  });

  it('ends a download whose grants are taken but whose call is refused each time as tries run out', async () => {
    vi.stubGlobal('fetch', vi.fn(async (url: string) => (String(url).includes('/api/trust/grants') ? granted() : asked())));
    const pending = config.exportData().catch((error: unknown) => error);
    for (let tries = 0; tries < 5; tries += 1) {
      await waitFor(() => expect(currentStrongPrompt()).not.toBeNull());
      currentStrongPrompt()!.answer('123456');
      await Promise.resolve();
    }
    expect(isStrongExhausted(await pending)).toBe(true);
    expect(currentStrongPrompt()).toBeNull();
  });
});
