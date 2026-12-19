// DiscussionSidebar — a contact's avatar comes from the backend; when Gravatar
// cannot be reached its initials stay and the browser requests nothing (KT-2448).

import { describe, it, expect, vi } from 'vitest';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});
import { render, waitFor } from '@testing-library/react';
import { DiscussionSidebar } from '../DiscussionSidebar';
import { contacts as contactsApi } from '../../lib/api';
import { gravatarHash } from '../../lib/gravatar';
import type { Contact } from '../../types/generated';

const noop = () => {};

const contact = (id: string, pseudo: string, avatarEmail: string | null): Contact => ({
  id,
  pseudo,
  avatar_email: avatarEmail,
  kronn_url: 'http://127.0.0.1:3141',
  invite_code: `kronn:${pseudo}@127.0.0.1:3141`,
  status: 'accepted',
  created_at: '2026-12-01T00:00:00Z',
  updated_at: '2026-12-01T00:00:00Z',
});

const props = {
  discussions: [],
  projects: [],
  activeId: null,
  sendingMap: {},
  lastSeenMsgCount: {},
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
  onContactRepair: vi.fn().mockResolvedValue('code'),
  toast: vi.fn(),
  t: (key: string) => key,
  collapsedGroups: new Set<string>(),
  onToggleGroup: noop,
};

const rowOf = (container: HTMLElement, pseudo: string) =>
  Array.from(container.querySelectorAll('.disc-contact-row')).find(r => r.textContent?.includes(pseudo));

describe('DiscussionSidebar — contact avatar (KT-2448)', () => {
  it('keeps the initials of a contact whose avatar cannot load', async () => {
    const { container } = render(
      <DiscussionSidebar {...props} contacts={[contact('c-grace', 'Grace', 'grace@example.test')]} />,
    );
    await waitFor(() => expect(contactsApi.gravatar).toHaveBeenCalledWith(gravatarHash('grace@example.test'), 20));
    const row = rowOf(container, 'Grace');
    expect(row?.querySelector('.disc-contact-initials')?.textContent).toBe('GR');
    expect(row?.querySelector('img')).toBeNull();
  });

  it('shows the avatar the backend loaded', async () => {
    globalThis.URL.createObjectURL = vi.fn(() => 'blob:contact-linus');
    vi.mocked(contactsApi.gravatar).mockResolvedValueOnce(new Blob(['png'], { type: 'image/png' }));
    const { container } = render(
      <DiscussionSidebar {...props} contacts={[contact('c-linus', 'Linus', 'linus@example.test')]} />,
    );
    await waitFor(() => expect(rowOf(container, 'Linus')?.querySelector('img.disc-contact-avatar')).not.toBeNull());
    const row = rowOf(container, 'Linus');
    expect(row?.querySelector('img.disc-contact-avatar')?.getAttribute('src')).toBe('blob:contact-linus');
    expect(row?.querySelector('.disc-contact-initials')).toBeNull();
  });

  it('asks nothing for a contact without an avatar e-mail', () => {
    vi.mocked(contactsApi.gravatar).mockClear();
    const { container } = render(<DiscussionSidebar {...props} contacts={[contact('c-ken', 'Ken', null)]} />);
    expect(rowOf(container, 'Ken')?.querySelector('.disc-contact-initials')?.textContent).toBe('KE');
    expect(contactsApi.gravatar).not.toHaveBeenCalled();
  });
});
