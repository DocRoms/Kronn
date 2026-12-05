// KT-1892 — inventory of what a Discussions row and its list offered before the
// shell drew them, and where each one is now. A feature that disappears fails here.
//
//   row "…" menu   stop agent (running), copy ID, export, archive | unarchive, delete (last, destructive)
//   row star       pin / unpin (Favoris)
//   row swipe      right archive | unarchive, left delete   → DiscussionRow.swipe.test.tsx
//   archive Undo   toast after menu or swipe                → DiscussionRow.archiveUndo.test.tsx
//   row status     agent running > decision pending > queued
//   row badges     unread count (hidden on the open row), markers, source and import badges
//   sections       Favoris, projects (one per project), contacts with join / add tools
//   run "…" menu   workflow, review, compare, retry, copy run ID, delete → DiscussionSidebar.grouping.test.tsx
//   list bar       "+" new, "…" select several / import / mark all read, filter → the Filter popover, collapse
//   rename         the discussion header (ChatHeader, `disc.editTitle`): a detail action, not a list one
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, within, cleanup, waitFor } from '@testing-library/react';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ locale: 'fr', setLocale: () => {}, t: (k: string) => k, tp: (k: string, n: number) => `${k}:${n}` }),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import { DiscussionSidebar } from '../DiscussionSidebar';
import type { Contact, Discussion, Project } from '../../types/generated';

const mkDisc = (over: Partial<Discussion> & { id: string }): Discussion => ({
  project_id: null, title: `Discussion ${over.id}`, agent: 'ClaudeCode', language: 'fr',
  participants: ['ClaudeCode'], messages: [], message_count: 0, non_system_message_count: 0,
  archived: false, pinned: false, workspace_mode: 'Direct',
  created_at: '2026-05-15T10:00:00Z', updated_at: '2026-05-15T10:00:00Z', awaiting_agent: false,
  ...over,
} as Discussion);

const project = { id: 'p1', name: 'Kronn', path: '/repos/Kronn', repo_url: null } as Project;
const contact = { id: 'c1', pseudo: 'Romu', avatar_email: null, status: 'accepted' } as unknown as Contact;
const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key);

function setup(over: Partial<Parameters<typeof DiscussionSidebar>[0]> = {}) {
  const props = {
    discussions: [
      mkDisc({ id: 'idle', title: 'Idle room', project_id: 'p1', non_system_message_count: 3, message_count: 3 }),
      mkDisc({ id: 'busy', title: 'Busy room', project_id: 'p1', agent_running: true }),
      { ...mkDisc({ id: 'ask', title: 'Asking room' }), pending_question_count: 2 } as Discussion,
      mkDisc({ id: 'wait', title: 'Waiting room', awaiting_agent: true }),
      mkDisc({ id: 'old', title: 'Old room', archived: true }),
    ],
    projects: [project],
    activeId: null as string | null,
    sendingMap: {},
    lastSeenMsgCount: { idle: 1 },
    contacts: [contact],
    contactsOnline: { c1: true },
    wsConnected: true,
    isMobile: false,
    onSelect: vi.fn(),
    onArchive: vi.fn(),
    onUnarchive: vi.fn(),
    onDelete: vi.fn(),
    onExport: vi.fn(),
    onStopDiscussion: vi.fn(),
    onTogglePin: vi.fn(),
    onNewDiscussion: vi.fn(),
    onImportDiscussion: vi.fn().mockResolvedValue(undefined),
    onMarkAllRead: vi.fn(),
    onClose: vi.fn(),
    onCollapse: vi.fn(),
    onContactAdd: vi.fn().mockResolvedValue(undefined),
    onJoinByCode: vi.fn().mockResolvedValue(undefined),
    onContactDelete: vi.fn().mockResolvedValue(undefined),
    toast: vi.fn(),
    t,
    collapsedGroups: new Set<string>(),
    onToggleGroup: vi.fn(),
    ...over,
  };
  render(<DiscussionSidebar {...props} />);
  return props;
}

const rowOf = (id: string) => document.querySelector(`[data-row-id="${id}"]`) as HTMLElement;
const openRowMenu = (id: string, title: string) => {
  fireEvent.click(within(rowOf(id)).getByRole('button', { name: `disc.actions · ${title}` }));
  return screen.getAllByRole('menuitem').map(item => item.textContent);
};

beforeEach(() => {
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: vi.fn().mockResolvedValue(undefined) } });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('Discussions row — everything stays reachable', () => {
  it('row menu: copy ID, export, archive, then delete last', async () => {
    const props = setup();
    expect(openRowMenu('idle', 'Idle room')).toEqual(['disc.copyId', 'disc.portability.export', 'disc.archive', 'disc.delete']);
    expect(screen.getByRole('menuitem', { name: 'disc.delete' })).toHaveAttribute('data-destructive', 'true');
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.portability.export' }));
    expect(props.onExport).toHaveBeenCalledWith('idle');

    openRowMenu('idle', 'Idle room');
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.copyId' }));
    await waitFor(() => expect(navigator.clipboard.writeText).toHaveBeenCalledWith('idle'));
    await waitFor(() => expect(props.toast).toHaveBeenCalledWith('disc.idCopied', 'success'));

    openRowMenu('idle', 'Idle room');
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.delete' }));
    expect(props.onDelete).toHaveBeenCalledWith('idle');
  });

  it('row menu: a running room offers to stop its agent first', () => {
    const props = setup();
    expect(openRowMenu('busy', 'Busy room')[0]).toBe('disc.stopAgent');
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.stopAgent' }));
    expect(props.onStopDiscussion).toHaveBeenCalledWith('busy');
  });

  it('row menu: an archived room is unarchived from it', () => {
    const props = setup();
    fireEvent.click(screen.getByRole('button', { name: /disc\.archived/ }));
    expect(openRowMenu('old', 'Old room')).toContain('disc.unarchive');
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.unarchive' }));
    expect(props.onUnarchive).toHaveBeenCalledWith('old');
  });

  it('row star pins and unpins', () => {
    const props = setup();
    fireEvent.click(within(rowOf('idle')).getByRole('button', { name: 'disc.pin · Idle room' }));
    expect(props.onTogglePin).toHaveBeenCalledWith('idle', true);
  });

  it('row status: running, then a pending decision, then queued', () => {
    setup();
    expect(within(rowOf('busy')).getByTestId('disc-running-status')).toHaveTextContent('disc.row.running');
    const decision = within(rowOf('ask')).getByTestId('disc-question-badge');
    expect(decision).toHaveTextContent('disc.question.pendingTitle');
    expect(decision).toHaveAttribute('title', 'disc.question.bannerPending:2');
    expect(within(rowOf('wait')).getByTestId('disc-queued-status')).toHaveTextContent('disc.row.queued');
    expect(within(rowOf('idle')).queryByTestId(/-status$|question/)).toBeNull();
  });

  it('row badge: the unread count, named, and gone on the open row', () => {
    setup();
    expect(within(rowOf('idle')).getByRole('img', { name: 'disc.row.unread:2' })).toHaveTextContent('2');
    cleanup();
    setup({ activeId: 'idle' });
    expect(within(rowOf('idle')).queryByRole('img', { name: /disc\.row\.unread/ })).toBeNull();
  });

  it('sections: one per project, the no-project group, and contacts with their tools', () => {
    const props = setup();
    expect(document.querySelector('[data-section-id="p1"]')).toHaveTextContent('Kronn');
    expect(document.querySelector('[data-section-id="p1"] [data-row-id="idle"]')).not.toBeNull();
    expect(document.querySelector('[data-section-id="__global__"] [data-row-id="ask"]')).not.toBeNull();
    const contacts = document.querySelector('[data-section-id="__contacts__"]') as HTMLElement;
    expect(within(contacts).getByText('Romu')).toBeInTheDocument();
    expect(within(contacts).getByRole('status', { name: 'contacts.wsConnected' })).toBeInTheDocument();
    fireEvent.click(within(contacts).getByRole('button', { name: 'contacts.joinByCode' }));
    expect(within(contacts).getByRole('textbox', { name: 'contacts.joinPlaceholder' })).toBeInTheDocument();
    fireEvent.click(within(contacts).getByRole('button', { name: 'contacts.add' }));
    expect(within(contacts).getByRole('textbox', { name: 'contacts.addPlaceholder' })).toBeInTheDocument();
    expect(props.onToggleGroup).not.toHaveBeenCalled();
  });

  it('list bar: "+", then "…" with Select, import and mark all read, then collapse', () => {
    const props = setup();
    fireEvent.click(screen.getByRole('button', { name: 'disc.newTitle' }));
    expect(props.onNewDiscussion).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    expect(Array.from(screen.getByRole('menu').querySelectorAll('[role^="menuitem"]'), item => item.getAttribute('aria-label') ?? item.textContent))
      .toEqual(['collection.select', 'disc.portability.import', 'disc.markAllRead']);
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.markAllRead' }));
    expect(props.onMarkAllRead).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    expect(screen.getByRole('dialog', { name: 'collection.filters' })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });

    fireEvent.click(screen.getByRole('button', { name: 'disc.closeSidebar' }));
    expect(props.onCollapse).toHaveBeenCalledTimes(1);
  });

  it('import opens the file picker from the "…" menu', () => {
    setup();
    const input = document.querySelector('input[type="file"]') as HTMLInputElement;
    const click = vi.spyOn(input, 'click');
    fireEvent.click(screen.getByRole('button', { name: 'disc.sidebar.moreActions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.portability.import' }));
    expect(click).toHaveBeenCalledTimes(1);
  });
});
