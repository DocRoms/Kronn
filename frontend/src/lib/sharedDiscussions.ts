// KT-2371 — small rules of shared discussions the page applies.
import type { Contact } from '../types/generated';
import { AGENT_LABELS } from './constants';

/** Whether a discussion invite on the bus comes from a contact: this side's
 *  own share comes back on the bus too, and is no news to this side. */
export function isContactInvite(contacts: readonly Contact[], fromInviteCode: string): boolean {
  return contacts.some(contact => contact.invite_code === fromInviteCode);
}

/** The contacts' names, for a toast, in the order given. */
export function contactNames(contacts: readonly Contact[], ids: readonly string[]): string {
  return ids.map(id => contacts.find(contact => contact.id === id)?.pseudo ?? id).join(', ');
}

/** The agent a list row names, as people read it (« Claude Code »). */
export function readableAgentName(agent: string): string {
  return AGENT_LABELS[agent] ?? agent;
}
