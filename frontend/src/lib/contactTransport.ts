import type { Contact, ContactTransport } from '../types/generated';

/** KT-2369 — a contact as the list gives it: with how its link travels, when
 *  the server said (a contact just added has not been listed yet). */
export type ListedContact = Contact & { transport?: ContactTransport };

/** The address in a contact's code (`host:port`), as the person reads it. */
export function contactAddress(kronnUrl: string): string {
  return kronnUrl.replace(/^https?:\/\//, '').replace(/\/+$/, '');
}
