// KT-2371 — the sharing section says what reaches each member right now (a
// live link only is « online »), offers to stop sharing, and offers only
// paired contacts to share with.
import { beforeEach, describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

vi.mock('../../lib/api', () => buildApiMock());
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => (args.length ? `${key}(${args.join('|')})` : key),
    tp: (key: string) => key,
  }),
}));

import { DiscussionSettingsPanel } from '../DiscussionSettingsPanel';
import { discussions as discussionsApi } from '../../lib/api';
import type { Contact, Discussion } from '../../types/generated';

const noop = () => {};

beforeEach(() => {
  vi.mocked(discussionsApi.agentHandoffMode).mockImplementation(() => new Promise(() => {}));
  vi.mocked(discussionsApi.executionVariableRetention).mockImplementation(() => new Promise(() => {}));
});

const contact = (id: string, pseudo: string, status: string): Contact => ({
  id, pseudo, status, avatar_email: null,
  kronn_url: 'http://127.0.0.1:3141', invite_code: `kronn:${pseudo}@127.0.0.1:3141`,
  created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
});

const CONTACTS = [
  contact('c-on', 'Bob', 'accepted'),
  contact('c-off', 'Carol', 'accepted'),
  contact('c-fix', 'Dan', 'needs_repair'),
  contact('c-new', 'Erin', 'accepted'),
  contact('c-wait', 'Fay', 'pending'),
];

function panel(sharedWith: string[], onShare = vi.fn(), onUnshare = vi.fn(), sharePending: string[] = []) {
  const discussion = {
    id: 'd-1', project_id: null, title: 'Shared', agent: 'ClaudeCode', language: 'en',
    participants: [], messages: [], message_count: 0, non_system_message_count: 0,
    tier: 'default', summary_strategy: 'OnDemand', introspection_call_count: 0,
    archived: false, pinned: false, pin_first_message: false, workspace_mode: 'Direct',
    workspace_path: null, created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
    awaiting_agent: false, shared_id: 's-1', shared_with: sharedWith,
  } as unknown as Discussion;
  render(
    <DiscussionSettingsPanel
      discussion={discussion} projects={[]} availableSkills={[]} availableProfiles={[]}
      availableDirectives={[]} mcpConfigs={[]} mcpIncompatibilities={[]}
      contacts={CONTACTS} contactsOnline={{ 'c-on': true, 'c-fix': true }}
      onDiscussionUpdated={noop} onShare={onShare} onUnshare={onUnshare} toast={vi.fn()}
      sharePending={sharePending}
    />,
  );
  return { onShare, onUnshare };
}

describe('DiscussionSettingsPanel — sharing (KT-2371)', () => {
  it('says what reaches each member, never « connected » for a broken link', () => {
    panel(['c-on', 'c-off', 'c-fix', 'deleted-contact:kronn:Gus@127.0.0.1:3142']);
    const section = screen.getByTestId('share-section');
    expect(within(section).queryByText('contacts.wsConnected')).toBeNull();
    expect(screen.getByTestId('share-member-c-on')).toHaveAttribute('data-link', 'online');
    expect(screen.getByTestId('share-member-c-off')).toHaveAttribute('data-link', 'offline');
    // Online by its socket but to re-pair: nothing reaches it, and it says so.
    expect(screen.getByTestId('share-member-c-fix')).toHaveAttribute('data-link', 'repair');
    expect(screen.getByTestId('share-member-c-fix')).toHaveTextContent('disc.shareLink.repair');
    const deleted = screen.getByTestId('share-member-deleted-contact:kronn:Gus@127.0.0.1:3142');
    expect(deleted).toHaveAttribute('data-link', 'deleted');
    expect(deleted).toHaveTextContent('Gus');
    expect(deleted).toHaveTextContent('disc.shareLink.deleted');
  });

  it('offers only paired contacts that are not members yet', () => {
    const { onShare } = panel(['c-on']);
    expect(screen.getByTestId('share-with-c-off')).toBeInTheDocument();
    expect(screen.getByTestId('share-with-c-new')).toBeInTheDocument();
    expect(screen.queryByTestId('share-with-c-on')).toBeNull();
    expect(screen.queryByTestId('share-with-c-fix')).toBeNull();
    expect(screen.queryByTestId('share-with-c-wait')).toBeNull();
    fireEvent.click(screen.getByTestId('share-with-c-new'));
    expect(onShare).toHaveBeenCalledWith(['c-new']);
  });

  // KT-2401 — a share made while the member was offline reaches it when its
  // link comes up; until then the panel says it waits for it.
  it('says a share waits for an offline member until it comes online', () => {
    panel(['c-on', 'c-off', 'c-new'], vi.fn(), vi.fn(), ['c-on', 'c-off']);
    expect(screen.getByTestId('share-member-c-off')).toHaveAttribute('data-link', 'waiting');
    expect(screen.getByTestId('share-member-c-off')).toHaveTextContent('disc.shareLink.waiting');
    // Online: the share is on its way, nothing waits.
    expect(screen.getByTestId('share-member-c-on')).toHaveAttribute('data-link', 'online');
    // Told before, offline now: only its messages wait.
    expect(screen.getByTestId('share-member-c-new')).toHaveAttribute('data-link', 'offline');
  });

  it('stops sharing with one member', () => {
    const { onUnshare } = panel(['c-on', 'c-off']);
    fireEvent.click(screen.getByRole('button', { name: 'disc.unshare(Carol)' }));
    expect(onUnshare).toHaveBeenCalledWith('c-off', 'Carol');
  });

  // KT-2369 — a copy received before 0.15.4 whose sharer cannot be told says
  // so; any other discussion says nothing of it.
  it('says when a received copy has no known host', () => {
    const copy = {
      id: 'd-old', project_id: null, title: 'Old (shared by Bob)', agent: 'ClaudeCode', language: 'en',
      participants: [], messages: [], message_count: 0, non_system_message_count: 0,
      tier: 'default', summary_strategy: 'OnDemand', introspection_call_count: 0,
      archived: false, pinned: false, pin_first_message: false, workspace_mode: 'Direct',
      workspace_path: null, created_at: '2026-12-01T00:00:00Z', updated_at: '2026-12-01T00:00:00Z',
      awaiting_agent: false, shared_id: 's-old', shared_with: [],
    } as unknown as Discussion;
    const props = {
      discussion: copy, projects: [], availableSkills: [], availableProfiles: [],
      availableDirectives: [], mcpConfigs: [], mcpIncompatibilities: [], contacts: CONTACTS,
      contactsOnline: {}, onDiscussionUpdated: noop, onShare: vi.fn(), onUnshare: vi.fn(), toast: vi.fn(),
    };
    const { unmount } = render(<DiscussionSettingsPanel {...props} hostUnknown />);
    expect(screen.getByTestId('share-host-unknown')).toHaveTextContent('disc.hostUnknown');
    unmount();
    render(<DiscussionSettingsPanel {...props} />);
    expect(screen.queryByTestId('share-host-unknown')).toBeNull();
  });
});
