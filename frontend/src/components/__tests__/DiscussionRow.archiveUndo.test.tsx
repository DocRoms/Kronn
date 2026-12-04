// KT-1875 — archiving, by the menu or by an 80 px swipe, says so in a toast
// whose Undo restores the discussion; the swipe never paints archive in red.
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ locale: 'fr', setLocale: () => {}, t: (k: string) => k, tp: (k: string, n: number) => `${k}:${n}` }),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import { DiscussionSidebar } from '../DiscussionSidebar';
import { useToast } from '../../hooks/useToast';
import { archiveDiscussionWithUndo } from '../../lib/archiveDiscussion';
import type { Discussion } from '../../types/generated';

const disc = {
  id: 'disc-alpha', project_id: null, title: 'DiscAlpha', agent: 'ClaudeCode',
  language: 'fr', participants: [], archived: false, pinned: false,
  workspace_mode: 'Direct', created_at: '2026-01-01T00:00:00Z', awaiting_agent: false,
  updated_at: '2026-01-01T00:00:00Z', messages: [], message_count: 0, non_system_message_count: 0,
} as unknown as Discussion;

const t = (key: string) => key;
const noop = () => {};

function Harness({ update, onArchived, onRestored }: {
  update: (id: string, patch: { archived: boolean }) => Promise<unknown>;
  onArchived: () => void;
  onRestored: () => void;
}) {
  const { toast, ToastContainer } = useToast();
  return (
    <>
      <DiscussionSidebar
        discussions={[disc]} projects={[]} activeId={null} sendingMap={{}} lastSeenMsgCount={{}}
        contacts={[]} contactsOnline={{}} wsConnected isMobile={false}
        onSelect={noop} onUnarchive={noop} onDelete={noop} onTogglePin={noop} onNewDiscussion={noop}
        onClose={noop} onContactAdd={async () => {}} onContactDelete={async () => {}}
        onArchive={id => void archiveDiscussionWithUndo(id, { update, toast, t, onArchived, onRestored })}
        toast={toast} t={t} collapsedGroups={new Set()} onToggleGroup={noop}
      />
      <ToastContainer />
    </>
  );
}

function setup() {
  const update = vi.fn().mockResolvedValue(undefined);
  const onArchived = vi.fn();
  const onRestored = vi.fn();
  render(<Harness update={update} onArchived={onArchived} onRestored={onRestored} />);
  const row = screen.getByRole('button', { name: /^DiscAlpha — / });
  return { update, onArchived, onRestored, row };
}

async function undoRestores(update: ReturnType<typeof vi.fn>, onArchived: ReturnType<typeof vi.fn>, onRestored: ReturnType<typeof vi.fn>) {
  const toast = await screen.findByText('disc.archivedToast');
  expect(update).toHaveBeenCalledWith('disc-alpha', { archived: true });
  expect(onArchived).toHaveBeenCalledTimes(1);
  const card = toast.closest('.kr-toast') as HTMLElement;
  await act(async () => {
    fireEvent.click(within(card).getByRole('button', { name: 'disc.archiveUndo' }));
  });
  expect(update).toHaveBeenLastCalledWith('disc-alpha', { archived: false });
  expect(onRestored).toHaveBeenCalledTimes(1);
  expect(screen.queryByText('disc.archivedToast')).toBeNull();
}

beforeEach(() => {
  if (!('setPointerCapture' in Element.prototype)) {
    // @ts-expect-error — happy-dom has no pointer capture
    Element.prototype.setPointerCapture = function () {};
  }
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('archiving a discussion offers Undo', () => {
  it('from the row menu', async () => {
    const { update, onArchived, onRestored } = setup();
    fireEvent.click(screen.getByRole('button', { name: 'disc.actions · DiscAlpha' }));
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: 'disc.archive' }));
    });
    await undoRestores(update, onArchived, onRestored);
  });

  it('from a swipe past the threshold', async () => {
    const { update, onArchived, onRestored, row } = setup();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 200, pointerId: 1 });
    const background = (row.closest('.collection-row') as HTMLElement)
      .querySelector('.collection-row-swipe') as HTMLElement;
    expect(background.style.background).toContain('--kr-info-rgb');
    expect(background.style.background).not.toContain('--kr-error');
    await act(async () => {
      fireEvent.pointerUp(row, { clientX: 200, pointerId: 1 });
    });
    await undoRestores(update, onArchived, onRestored);
  });

  it('keeps archive out of the destructive entry: delete alone is last and red', () => {
    setup();
    fireEvent.click(screen.getByRole('button', { name: 'disc.actions · DiscAlpha' }));
    expect(screen.getByRole('menuitem', { name: 'disc.archive' })).not.toHaveAttribute('data-destructive');
    const items = screen.getAllByRole('menuitem');
    expect(items.at(-1)).toHaveAccessibleName('disc.delete');
    expect(items.at(-1)).toHaveAttribute('data-destructive', 'true');
  });
});
