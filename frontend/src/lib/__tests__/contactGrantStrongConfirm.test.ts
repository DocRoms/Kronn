// KT-2369 (D19) — with an authenticator enrolled, a pairing code, a contact
// added and a discussion shared ask for the code; the dialog names the action
// and says why, in every language. Taking access back is not a grant.
import { describe, it, expect } from 'vitest';
import { describeStrongAction, strongActionText } from '../strongActions';
import { dictionaries } from '../i18n/testing';

const GRANTS = [
  ['POST', '/api/contacts/pairing-offer', 'strongConfirm.do.pairingOffer'],
  ['POST', '/api/contacts', 'strongConfirm.do.contactAdd'],
  ['POST', '/api/discussions/d1/share', 'strongConfirm.do.discussionShare'],
  ['POST', '/api/contacts/c1/give-back', 'strongConfirm.do.contactGiveBack'],
  ['POST', '/api/contacts/c1/chat', 'strongConfirm.do.contactChat'],
] as const;

describe('contact grants in the strong-confirmation dialog', () => {
  it.each(GRANTS)('%s %s is named and explained', (method, path, key) => {
    const action = describeStrongAction(method, path);
    expect(action).toMatchObject({ key, reason: 'contact' });
    for (const dict of Object.values(dictionaries)) {
      const words = dict as Record<string, string>;
      const t = (k: string) => words[k] ?? k;
      const text = strongActionText(t, action);
      expect(text.action).toBe(words[key]);
      expect(text.why).toBe(words['strongConfirm.why.contact']);
      expect(text.why).not.toBe('strongConfirm.why.contact');
    }
  });

  it('a revocation or a ping is not a contact grant', () => {
    for (const [method, path] of [
      ['DELETE', '/api/contacts/c1'],
      ['GET', '/api/contacts/c1/ping'],
      ['DELETE', '/api/discussions/d1/share/c1'],
      ['POST', '/api/contacts/pair'],
    ] as const) {
      expect(describeStrongAction(method, path).reason).not.toBe('contact');
    }
  });
});
