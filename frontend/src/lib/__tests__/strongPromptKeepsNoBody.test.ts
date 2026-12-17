// KT-2332 review — the code dialog's prompt keeps the words it names, never the
// request body; closing it is a choice on every path, downloads included; the
// answer that opens Docker from Kronn's card says which scope it opens.
import { describe, it, expect, vi, afterEach } from 'vitest';
import { waitFor } from '@testing-library/react';
import { config, discussions } from '../api';
import { exportAndDownload } from '../exportDownload';
import { currentStrongPrompt, isStrongDeclined, StrongConfirmDeclined } from '../strongConfirm';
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
