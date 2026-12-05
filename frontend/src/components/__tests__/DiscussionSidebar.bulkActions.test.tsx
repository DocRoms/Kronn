import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';

vi.mock('../../lib/api', () => buildApiMock({ discussions: { searchMessages: vi.fn().mockResolvedValue([]) } }));

import { projects as projectsApi } from '../../lib/api';
import { DiscussionSidebar } from '../DiscussionSidebar';
import { DiscussionsDeleteRefused } from '../../lib/discussionDelete';
import type { Discussion } from '../../types/generated';

const makeDiscussion = (id: string): Discussion => ({
  id,
  project_id: null,
  title: `Discussion ${id}`,
  agent: 'Codex',
  language: 'fr',
  participants: ['Codex'],
  messages: [],
  message_count: 0,
  non_system_message_count: 0,
  tier: 'default',
  summary_strategy: 'OnDemand',
  introspection_call_count: 0,
  archived: false,
  pinned: false,
  pin_first_message: false,
  workspace_mode: 'Direct',
  created_at: '2026-07-25T10:00:00Z',
  updated_at: '2026-07-25T10:00:00Z',
  awaiting_agent: false,
});

const makeProps = () => ({
  discussions: [makeDiscussion('disc-a'), makeDiscussion('disc-b')],
  projects: [],
  activeId: null,
  sendingMap: {},
  lastSeenMsgCount: {},
  contacts: [],
  contactsOnline: {},
  wsConnected: true,
  isMobile: false,
  onSelect: vi.fn(),
  onArchive: vi.fn(),
  onUnarchive: vi.fn(),
  onDelete: vi.fn(),
  onBulkArchive: vi.fn().mockResolvedValue(undefined),
  onBulkDelete: vi.fn().mockResolvedValue(undefined),
  onCompareSelected: vi.fn().mockResolvedValue(undefined),
  onTogglePin: vi.fn(),
  onNewDiscussion: vi.fn(),
  onClose: vi.fn(),
  onContactAdd: vi.fn().mockResolvedValue(undefined),
  onContactDelete: vi.fn().mockResolvedValue(undefined),
  toast: vi.fn(),
  t: (key: string, ...args: (string | number)[]) =>
    args.length > 0 ? `${key}:${args.join(',')}` : key,
  collapsedGroups: new Set<string>(),
  onToggleGroup: vi.fn(),
});

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(projectsApi.discSources).mockResolvedValue([]);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('DiscussionSidebar — bulk selection', () => {
  it('uses the shared collection collapse control on desktop', () => {
    const props = { ...makeProps(), onCollapse: vi.fn() };
    render(<DiscussionSidebar {...props} />);
    const collapse = screen.getByRole('button', { name: 'disc.closeSidebar' });
    expect(collapse).toHaveClass('collection-shell-collapse-button');
    fireEvent.click(collapse);
    expect(props.onCollapse).toHaveBeenCalledOnce();
  });

  it('orders the list bar as new, more actions, then collapse, like the other pages (KT-1866)', () => {
    for (const isMobile of [false, true]) {
      const view = render(<DiscussionSidebar {...makeProps()} isMobile={isMobile} onCollapse={vi.fn()} />);
      const bar = view.container.querySelector('.collection-shell-title-actions') as HTMLElement;
      const labels = Array.from(bar.querySelectorAll('button'), button => button.getAttribute('aria-label'));
      expect(labels).toEqual(['disc.new', 'disc.sidebar.moreActions', 'disc.closeSidebar']);
      view.unmount();
    }
  });

  it('closes the mobile sidebar with Escape, but first the message matches when they are open', async () => {
    const onClose = vi.fn();
    render(<DiscussionSidebar {...makeProps()} isMobile onClose={onClose} onOpenGlobalSearchResult={vi.fn()} />);
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'disc' } });
    fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Enter' });
    await screen.findByTestId('global-search-panel');
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(screen.queryByTestId('global-search-panel')).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(document.body, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('covers the narrow sidebar rail, empty list, selection, and open actions on the real sidebar', () => {
    const onClose = vi.fn();
    const props = { ...makeProps(), isMobile: true, onClose };
    const view = render(<DiscussionSidebar {...props} discussions={[]} />);

    expect(screen.getByRole('complementary', { name: 'nav.discussions' })).toHaveClass('collection-shell-sidebar');
    expect(screen.getByText('disc.empty')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'disc.closeSidebar' }));
    expect(onClose).toHaveBeenCalledOnce();

    view.rerender(<DiscussionSidebar {...props} />);
    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    expect(screen.getByRole('menu', { name: 'disc.sidebar.moreActions' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    expect(screen.getByText('disc.bulk.selected:1')).toBeInTheDocument();
  });

  it('opens a free comparison only after at least two discussions are selected', async () => {
    const props = makeProps();
    render(<DiscussionSidebar {...props} />);

    expect(screen.getByRole('complementary', { name: 'nav.discussions' })).toHaveClass('collection-shell-sidebar');
    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    const compare = screen.getByRole('button', { name: 'disc.bulk.compare' });
    expect(compare).toBeDisabled();

    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    expect(compare).toBeDisabled();
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-b/ }));
    expect(compare).toBeEnabled();
    fireEvent.click(compare);

    await waitFor(() => {
      expect(props.onCompareSelected).toHaveBeenCalledWith(['disc-a', 'disc-b']);
    });
    expect(screen.queryByText('disc.bulk.selected:2')).not.toBeInTheDocument();
  });

  it('opens the selected mosaic in a separate tab without clearing selection or launching a comparison', () => {
    const props = makeProps();
    render(<DiscussionSidebar {...props} />);
    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    expect(screen.getByRole('button', { name: 'disc.mosaic.open' })).toBeDisabled();
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    expect(screen.getByRole('button', { name: 'disc.mosaic.open' })).toBeDisabled();
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-b/ }));
    const link = screen.getByRole('link', { name: 'disc.mosaic.open' });
    expect(link).toHaveAttribute('target', '_blank');
    expect(link).toHaveAttribute('rel', 'noopener noreferrer');
    expect(link.getAttribute('href')).toBe(`${window.location.origin}/standalone/discussions/mosaic?discussion=disc-a&discussion=disc-b&layout=auto`);
    link.addEventListener('click', event => event.preventDefault());
    fireEvent.click(link);
    expect(screen.getByText('disc.bulk.selected:2')).toBeInTheDocument();
    expect(props.onCompareSelected).not.toHaveBeenCalled();
    expect(props.onSelect).not.toHaveBeenCalled();
  });

  it('disables mosaic selection above twelve discussions', () => {
    render(<DiscussionSidebar {...makeProps()} discussions={Array.from({ length: 13 }, (_, i) => makeDiscussion(`d-${i}`))} />);
    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    for (let i = 0; i < 13; i++) fireEvent.click(screen.getByRole('checkbox', { name: new RegExp(`Discussion d-${i}(?:$| )`) }));
    expect(screen.getByRole('button', { name: 'disc.mosaic.open' })).toBeDisabled();
    expect(screen.queryByRole('link', { name: 'disc.mosaic.open' })).toBeNull();
  });

  it('selects rows without opening them and archives the selection after one confirmation', async () => {
    const props = makeProps();
    const confirmStub = vi.fn(() => true);
    vi.stubGlobal('confirm', confirmStub);
    render(<DiscussionSidebar {...props} />);

    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-b/ }));

    expect(props.onSelect).not.toHaveBeenCalled();
    expect(screen.getByText('disc.bulk.selected:2')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'disc.bulk.archive' }));

    await waitFor(() => {
      expect(props.onBulkArchive).toHaveBeenCalledWith(['disc-a', 'disc-b']);
    });
    expect(confirmStub).toHaveBeenCalledTimes(1);
    expect(confirmStub).toHaveBeenCalledWith('disc.bulk.confirmArchive:2');
    expect(screen.queryByText('disc.bulk.selected:2')).not.toBeInTheDocument();
  });

  it('keeps the selection when bulk deletion is cancelled', () => {
    const props = makeProps();
    const confirmStub = vi.fn(() => false);
    vi.stubGlobal('confirm', confirmStub);
    render(<DiscussionSidebar {...props} />);

    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    fireEvent.click(screen.getByRole('button', { name: 'disc.bulk.delete' }));

    expect(confirmStub).toHaveBeenCalledTimes(1);
    expect(confirmStub).toHaveBeenCalledWith('disc.bulk.confirmDelete:1');
    expect(props.onBulkDelete).not.toHaveBeenCalled();
    expect(screen.getByText('disc.bulk.selected:1')).toBeInTheDocument();
  });

  // KT-2084 — each discussion the server refused is named with its reason.
  it('reports each refused discussion with its reason and keeps the selection', async () => {
    const props = makeProps();
    props.onBulkDelete.mockRejectedValue(new DiscussionsDeleteRefused([
      { id: 'disc-b', reason: 'a task worker runs in it: cancel it first' },
    ]));
    vi.stubGlobal('confirm', vi.fn(() => true));
    render(<DiscussionSidebar {...props} />);

    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-b/ }));
    fireEvent.click(screen.getByRole('button', { name: 'disc.bulk.delete' }));

    await waitFor(() => expect(props.toast).toHaveBeenCalledWith(
      'disc.bulk.deleteRefused:1',
      'error',
      { copyable: 'Discussion disc-b: a task worker runs in it: cancel it first' },
    ));
    expect(props.onBulkDelete).toHaveBeenCalledWith(['disc-a', 'disc-b']);
    expect(screen.getByText('disc.bulk.selected:2')).toBeInTheDocument();
  });

  it('prunes a deleted discussion from the live bulk selection after a refresh', async () => {
    const props = makeProps();
    const confirmStub = vi.fn(() => true);
    vi.stubGlobal('confirm', confirmStub);
    const { rerender } = render(<DiscussionSidebar {...props} />);

    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.bulk.start' }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-b/ }));
    expect(screen.getByText('disc.bulk.selected:1')).toBeInTheDocument();

    await act(async () => {
      rerender(<DiscussionSidebar {...props} discussions={[makeDiscussion('disc-a')]} />);
    });

    await waitFor(() => expect(screen.getByText('disc.bulk.selected:0')).toBeInTheDocument());
    expect(screen.getByRole('button', { name: 'disc.bulk.archive' })).toBeDisabled();

    fireEvent.click(screen.getByRole('checkbox', { name: /Discussion disc-a/ }));
    fireEvent.click(screen.getByRole('button', { name: 'disc.bulk.archive' }));
    await waitFor(() => expect(props.onBulkArchive).toHaveBeenCalledWith(['disc-a']));
    expect(confirmStub).toHaveBeenCalledWith('disc.bulk.confirmArchive:1');
  });

  it('moves focus into the header disclosure and restores it on Escape', async () => {
    const props = makeProps();
    render(<DiscussionSidebar {...props} />);

    const trigger = screen.getByRole('button', { name: 'disc.sidebar.moreActions' });
    fireEvent.click(trigger);

    const action = screen.getByRole('menuitem', { name: 'disc.bulk.start' });
    await waitFor(() => expect(action).toHaveFocus());
    expect(screen.getByRole('menu', { name: 'disc.sidebar.moreActions' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.queryByRole('menu', { name: 'disc.sidebar.moreActions' })).toBeNull();
  });
});
