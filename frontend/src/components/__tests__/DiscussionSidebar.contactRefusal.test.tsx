// KT-2370 — a refused contact add says, in the interface's language, what THIS
// user does next; never a raw code, never the peer's English reason alone.
import { assert, describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});
import { render, fireEvent, act, screen } from '@testing-library/react';
import { DiscussionSidebar } from '../DiscussionSidebar';
import { ApiRequestError } from '../../lib/apiRequestError';
import { dictionaries } from '../../lib/i18n/testing';

const noop = () => {};

function translator(lang: keyof typeof dictionaries) {
  const words = dictionaries[lang] as Record<string, string>;
  return (key: string, ...args: (string | number)[]) =>
    (words[key] ?? key).replace(/\{(\d+)\}/g, (_, i: string) => String(args[Number(i)] ?? ''));
}

function refused(code: string, error: string, params: Record<string, string> = {}) {
  return new ApiRequestError(error, code, { success: false, error, error_code: code, error_params: params });
}

async function addWith(lang: keyof typeof dictionaries, failure: unknown) {
  const toast = vi.fn();
  render(
    <DiscussionSidebar
      discussions={[]} projects={[]} activeId={null} sendingMap={{}} lastSeenMsgCount={{}}
      contacts={[]} contactsOnline={{}} wsConnected isMobile={false}
      onSelect={noop} onArchive={noop} onUnarchive={noop} onDelete={noop} onTogglePin={noop}
      onNewDiscussion={noop} onClose={noop}
      onContactAdd={vi.fn().mockRejectedValue(failure)}
      onContactDelete={vi.fn().mockResolvedValue(undefined)}
      toast={toast} t={translator(lang)} lang={lang}
      collapsedGroups={new Set<string>()} onToggleGroup={noop}
    />,
  );
  const words = dictionaries[lang] as Record<string, string>;
  const buttonName = words['contacts.add'];
  assert.isDefined(buttonName);
  act(() => { fireEvent.click(screen.getByRole('button', { name: buttonName })); });
  const input = document.querySelector('.disc-contact-add-input') as HTMLInputElement;
  act(() => { fireEvent.change(input, { target: { value: 'kronn:Bob@127.0.0.1:3141#ab' } }); });
  await act(async () => { fireEvent.keyDown(input, { key: 'Enter' }); });
  return toast.mock.calls[0];
}

describe('DiscussionSidebar — a refused contact add', () => {
  beforeEach(() => vi.clearAllMocks());

  it.each(['fr', 'en', 'es', 'zh'] as const)('names the unreachable address and what to do (%s)', async lang => {
    const [text, tone] = await addWith(lang, refused(
      'contact_peer_unreachable',
      'Pairing not completed: the peer is unreachable (connection refused).',
      { address: '127.0.0.1:3141' },
    ));
    expect(tone).toBe('error');
    expect(text).toBe(translator(lang)('refusal.contactPeerUnreachable', '127.0.0.1:3141'));
    expect(text).not.toContain('contact_peer_unreachable');
    expect(text).toContain('127.0.0.1:3141');
  });

  it('words the peer refusal for this user, not in the peer English', async () => {
    const [text] = await addWith('fr', refused(
      'contact_peer_refused',
      'The peer refused the pairing: Pairing refused by the other Kronn',
    ));
    expect(text).toBe(dictionaries.fr['refusal.contactPeerRefused' as keyof typeof dictionaries.fr]);
    expect(text).not.toContain('Pairing refused');
  });

  it('keeps the backend words, after a localized lead, for an uncoded failure', async () => {
    const [text] = await addWith('fr', new Error('network down'));
    expect(text).toBe(`${dictionaries.fr['contacts.addError' as keyof typeof dictionaries.fr]}: network down`);
  });
});
