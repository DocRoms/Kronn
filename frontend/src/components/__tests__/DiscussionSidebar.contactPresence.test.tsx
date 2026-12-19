// DiscussionSidebar — a contact's dot is green only for an accepted contact
// with a live link, and a contact to re-pair says what to do (KT-2369).

import { describe, it, expect, vi } from 'vitest';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});
import { render } from '@testing-library/react';
import { DiscussionSidebar } from '../DiscussionSidebar';
import type { Contact } from '../../types/generated';

const noop = () => {};

const contact = (id: string, pseudo: string, status: string): Contact => ({
  id,
  pseudo,
  avatar_email: null,
  kronn_url: 'http://127.0.0.1:3141',
  invite_code: `kronn:${pseudo}@127.0.0.1:3141`,
  status,
  created_at: '2026-12-01T00:00:00Z',
  updated_at: '2026-12-01T00:00:00Z',
});

const props = {
  discussions: [],
  projects: [],
  activeId: null,
  sendingMap: {},
  lastSeenMsgCount: {},
  contacts: [contact('c-bob', 'Bob', 'needs_repair'), contact('c-eve', 'Eve', 'accepted')],
  // A stale « online » for a contact that refuses the link must not show green.
  contactsOnline: { 'c-bob': true, 'c-eve': true },
  wsConnected: true,
  isMobile: false,
  onSelect: noop,
  onArchive: noop,
  onUnarchive: noop,
  onDelete: noop,
  onTogglePin: noop,
  onNewDiscussion: noop,
  onClose: noop,
  onContactAdd: vi.fn().mockResolvedValue(undefined),
  onContactDelete: vi.fn().mockResolvedValue(undefined),
  onContactRepair: vi.fn().mockResolvedValue('code'),
  toast: vi.fn(),
  t: (key: string) => key,
  collapsedGroups: new Set<string>(),
  onToggleGroup: noop,
};

function dotOf(container: HTMLElement, pseudo: string) {
  const row = Array.from(container.querySelectorAll('.disc-contact-row'))
    .find(r => r.textContent?.includes(pseudo));
  return row?.querySelector('.disc-contact-dot');
}

describe('DiscussionSidebar — contact presence (KT-2369)', () => {
  it('never shows a contact to re-pair as online, and tells what to do', () => {
    const { container, getByTestId } = render(<DiscussionSidebar {...props} />);
    expect(dotOf(container, 'Bob')?.getAttribute('data-online')).toBe('false');
    expect(dotOf(container, 'Eve')?.getAttribute('data-online')).toBe('true');
    expect(getByTestId('contact-repair-hint-c-bob')).toHaveTextContent('contacts.needsRepairHint');
  });
});
