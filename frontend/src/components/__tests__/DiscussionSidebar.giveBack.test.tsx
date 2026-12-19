// DiscussionSidebar — a deleted contact's discussions, offered back (KT-2370).
//
// A contact paired again under a deleted contact's invite code gets none of
// its discussions by itself: its row offers them back, and only a click asks
// for it (the page then lists them and asks for the code).

import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});
import { render, fireEvent } from '@testing-library/react';
import { DiscussionSidebar } from '../DiscussionSidebar';
import type { Contact, FormerRooms } from '../../types/generated';

const noop = () => {};

const contact = (id: string, pseudo: string): Contact => ({
  id,
  pseudo,
  avatar_email: null,
  kronn_url: 'http://127.0.0.1:3140',
  invite_code: `kronn:${pseudo}@127.0.0.1:3140`,
  status: 'accepted',
  created_at: '2026-12-01T00:00:00Z',
  updated_at: '2026-12-01T00:00:00Z',
});

const offers: FormerRooms[] = [{
  contact_id: 'c-bob',
  rooms: [
    { discussion_id: 'd1', title: 'Design review' },
    { discussion_id: 'd2', title: 'Chat — Bob' },
  ],
}];

const baseProps = {
  discussions: [],
  projects: [],
  activeId: null,
  sendingMap: {},
  lastSeenMsgCount: {},
  contacts: [contact('c-bob', 'Bob'), contact('c-carol', 'Carol')],
  contactsOnline: {},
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
  toast: vi.fn(),
  t: (key: string) => key,
  collapsedGroups: new Set<string>(),
  onToggleGroup: noop,
};

describe('DiscussionSidebar — former discussions offered back', () => {
  beforeEach(() => vi.clearAllMocks());

  it('offers them on that contact only, and gives nothing until asked', () => {
    const onGiveBack = vi.fn();
    const { getByTestId, queryByTestId } = render(
      <DiscussionSidebar {...baseProps} formerRooms={offers} onGiveBack={onGiveBack} />,
    );

    expect(queryByTestId('contact-giveback-c-carol')).toBeNull();
    const offer = getByTestId('contact-giveback-c-bob');
    expect(onGiveBack).not.toHaveBeenCalled();

    fireEvent.click(offer);
    expect(onGiveBack).toHaveBeenCalledWith(expect.objectContaining({ id: 'c-bob' }));
  });

  it('shows nothing when no discussion waits', () => {
    const { queryByTestId } = render(
      <DiscussionSidebar {...baseProps} formerRooms={[]} onGiveBack={vi.fn()} />,
    );
    expect(queryByTestId('contact-giveback-c-bob')).toBeNull();
  });

  it('names no agent on a room whose native agent is off', () => {
    const room = {
      id: 'd-chat', project_id: null, title: 'Chat — Alice', agent: 'ClaudeCode',
      language: 'fr', participants: [], messages: [], message_count: 0,
      non_system_message_count: 0, archived: false, pinned: false,
      workspace_mode: 'Direct', tier: 'default', pin_first_message: false,
      summary_strategy: 'OnDemand', introspection_call_count: 0,
      shared_id: 's1', shared_with: ['c-bob'],
      created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
      no_agent: true,
    };
    const { getByTestId } = render(
      <DiscussionSidebar
        {...baseProps}
        discussions={[room] as unknown as typeof baseProps.discussions}
      />,
    );
    expect(getByTestId('disc-row-no-agent')).toHaveTextContent('disc.sidebar.noAgent');
  });
});
