/**
 * KT-1892 — the discussion row is drawn by the shell's CollectionRow. This
 * file keeps the gesture contract the former SwipeableDiscItem pinned:
 *  - pointerDown → pointerMove → pointerUp drives the gesture
 *  - delta clamping: sign(delta) * min(|delta| * 0.7, 120)
 *  - past 80 px: archive (right) / delete (left); under it, snap back
 *  - a tap (|offset| < 5) opens the discussion
 *  - pointerCancel aborts; setPointerCapture is called on the target
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ locale: 'fr', setLocale: () => {}, t: (k: string) => k, tp: (k: string, n: number) => `${k}:${n}` }),
}));
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});

import { DiscussionSidebar } from '../DiscussionSidebar';
import type { Discussion } from '../../types/generated';

const skel = {
  id: 'disc-alpha', project_id: null, title: 'DiscAlpha', agent: 'ClaudeCode' as const,
  language: 'fr', participants: [], archived: false, pinned: false,
  workspace_mode: 'Direct', created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z', awaiting_agent: false,
} satisfies Partial<Discussion>;

function disc(p: Partial<Discussion> = {}): Discussion {
  return { ...skel, messages: [], message_count: 0, non_system_message_count: 0, ...p } as Discussion;
}

const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join('|')})` : key;

function renderItem(options: { disc?: Discussion } = {}) {
  const onSelect = vi.fn();
  const onArchive = vi.fn();
  const onDelete = vi.fn();
  const onTogglePin = vi.fn();
  render(
    <DiscussionSidebar
      discussions={[options.disc ?? disc()]}
      projects={[]}
      activeId={null}
      sendingMap={{}}
      lastSeenMsgCount={{}}
      contacts={[]}
      contactsOnline={{}}
      wsConnected
      isMobile={false}
      onSelect={onSelect}
      onArchive={onArchive}
      onUnarchive={vi.fn()}
      onDelete={onDelete}
      onTogglePin={onTogglePin}
      onNewDiscussion={vi.fn()}
      onClose={vi.fn()}
      onContactAdd={vi.fn()}
      onContactDelete={vi.fn()}
      toast={vi.fn()}
      t={t}
      collapsedGroups={new Set()}
      onToggleGroup={vi.fn()}
    />,
  );
  // The open button's name carries the em dash and the message count; the
  // star and "…" also name the row, so they never match this query. A pinned
  // row is also listed in Favoris: the last one is the tree's.
  const row = screen.getAllByRole('button', { name: /^DiscAlpha — / }).at(-1) as HTMLElement;
  return { onSelect, onArchive, onDelete, onTogglePin, row };
}

/** Read the live translateX(...) value off the inline style. */
function offsetOf(row: HTMLElement): number {
  const transformed = row.closest('.collection-row-inner') as HTMLElement | null;
  const m = /translateX\((-?\d+(?:\.\d+)?)px\)/.exec(transformed?.style.transform ?? '');
  return m ? Number(m[1]) : NaN;
}

beforeEach(() => {
  if (!('setPointerCapture' in Element.prototype)) {
    // @ts-expect-error — augmenting the prototype for the test env
    Element.prototype.setPointerCapture = function () {};
  }
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('discussion row — open in a new tab', () => {
  it('opens a Ctrl-click or a middle click in a new tab, without selecting here or starting a swipe', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const capture = vi.spyOn(Element.prototype, 'setPointerCapture');
    const { row, onSelect } = renderItem();

    fireEvent.pointerDown(row, { clientX: 100, pointerId: 1, ctrlKey: true });
    fireEvent.pointerUp(row, { clientX: 100, pointerId: 1, ctrlKey: true });
    fireEvent.click(row, { ctrlKey: true });
    expect(capture).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    expect(open).toHaveBeenCalledWith(expect.stringMatching(/\/discussions\/disc-alpha$/), '_blank', 'noopener,noreferrer');

    fireEvent.pointerDown(row, { clientX: 100, pointerId: 2, button: 1 });
    fireEvent.pointerUp(row, { clientX: 100, pointerId: 2, button: 1 });
    fireEvent(row, new MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 1 }));
    expect(onSelect).not.toHaveBeenCalled();
    expect(open).toHaveBeenCalledTimes(2);

    fireEvent.click(row);
    expect(onSelect).toHaveBeenCalledTimes(1);
    open.mockRestore();
    capture.mockRestore();
  });
});

describe('discussion row — pointer/swipe gesture', () => {
  it('invokes setPointerCapture on pointerDown', () => {
    const spy = vi.spyOn(Element.prototype, 'setPointerCapture');
    const { row } = renderItem();
    fireEvent.pointerDown(row, { clientX: 100, pointerId: 1 });
    expect(spy).toHaveBeenCalledWith(1);
    spy.mockRestore();
  });

  it('clamps the move delta to sign(delta) * min(|delta| * 0.7, 120)', () => {
    const { row } = renderItem();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 40, pointerId: 1 });
    expect(offsetOf(row)).toBeCloseTo(28, 5);
    fireEvent.pointerMove(row, { clientX: 500, pointerId: 1 });
    expect(offsetOf(row)).toBe(120);
    fireEvent.pointerMove(row, { clientX: -500, pointerId: 1 });
    expect(offsetOf(row)).toBe(-120);
  });

  it('right swipe past threshold fires onArchive (not delete/select)', () => {
    const { row, onArchive, onDelete, onSelect } = renderItem();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 200, pointerId: 1 });
    fireEvent.pointerUp(row, { clientX: 200, pointerId: 1 });
    expect(onArchive).toHaveBeenCalledWith('disc-alpha');
    expect(onDelete).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    expect(offsetOf(row)).toBe(0);
  });

  it('left swipe past threshold fires onDelete (not archive/select)', () => {
    const { row, onArchive, onDelete, onSelect } = renderItem();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: -200, pointerId: 1 });
    fireEvent.pointerUp(row, { clientX: -200, pointerId: 1 });
    expect(onDelete).toHaveBeenCalledWith('disc-alpha');
    expect(onArchive).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    expect(offsetOf(row)).toBe(0);
  });

  it('swipe not far enough snaps back and fires nothing', () => {
    const { row, onArchive, onDelete, onSelect } = renderItem();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 60, pointerId: 1 });
    expect(offsetOf(row)).toBeCloseTo(42, 5);
    fireEvent.pointerUp(row, { clientX: 60, pointerId: 1 });
    expect(onArchive).not.toHaveBeenCalled();
    expect(onDelete).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    expect(offsetOf(row)).toBe(0);
  });

  it('a tap (no/tiny movement) opens the discussion with the unseen basis', () => {
    const { row, onSelect, onArchive, onDelete } = renderItem({
      disc: disc({ non_system_message_count: 4, message_count: 9 }),
    });
    fireEvent.pointerDown(row, { clientX: 100, pointerId: 1 });
    fireEvent.pointerUp(row, { clientX: 100, pointerId: 1 });
    // The click the browser sends after the gesture must not open it twice.
    fireEvent.click(row);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onSelect).toHaveBeenCalledWith('disc-alpha', 4);
    expect(onArchive).not.toHaveBeenCalled();
    expect(onDelete).not.toHaveBeenCalled();
  });

  it('pointerUp or pointerMove without a prior pointerDown is a no-op', () => {
    const { row, onSelect, onArchive, onDelete } = renderItem();
    fireEvent.pointerMove(row, { clientX: 300, pointerId: 1 });
    expect(offsetOf(row)).toBe(0);
    fireEvent.pointerUp(row, { clientX: 100, pointerId: 1 });
    expect(onSelect).not.toHaveBeenCalled();
    expect(onArchive).not.toHaveBeenCalled();
    expect(onDelete).not.toHaveBeenCalled();
  });

  it('pointerCancel aborts the gesture and resets the offset', () => {
    const { row, onArchive, onDelete, onSelect } = renderItem();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 200, pointerId: 1 });
    fireEvent.pointerCancel(row, { clientX: 200, pointerId: 1 });
    expect(onArchive).not.toHaveBeenCalled();
    expect(onDelete).not.toHaveBeenCalled();
    expect(onSelect).not.toHaveBeenCalled();
    expect(offsetOf(row)).toBe(0);
    fireEvent.pointerUp(row, { clientX: 200, pointerId: 1 });
    expect(onArchive).not.toHaveBeenCalled();
  });

  it('names the action while dragging: archive to the right, delete to the left', () => {
    const { row } = renderItem();
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 200, pointerId: 1 });
    expect(screen.getByText('disc.archive')).toBeInTheDocument();
    fireEvent.pointerMove(row, { clientX: -200, pointerId: 1 });
    expect(screen.getByText('disc.delete')).toBeInTheDocument();
  });

  it('swipes an archived discussion back out of the archives', async () => {
    const onUnarchive = vi.fn();
    render(
      <DiscussionSidebar
        discussions={[disc({ archived: true })]} projects={[]} activeId={null} sendingMap={{}}
        lastSeenMsgCount={{}} contacts={[]} contactsOnline={{}} wsConnected isMobile={false}
        onSelect={vi.fn()} onArchive={vi.fn()} onUnarchive={onUnarchive} onDelete={vi.fn()}
        onTogglePin={vi.fn()} onNewDiscussion={vi.fn()} onClose={vi.fn()} onContactAdd={vi.fn()}
        onContactDelete={vi.fn()} toast={vi.fn()} t={t} collapsedGroups={new Set()} onToggleGroup={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /disc\.archived/ }));
    const row = screen.getByRole('button', { name: /^DiscAlpha — / });
    fireEvent.pointerDown(row, { clientX: 0, pointerId: 1 });
    fireEvent.pointerMove(row, { clientX: 200, pointerId: 1 });
    expect(screen.getByText('disc.unarchive')).toBeInTheDocument();
    fireEvent.pointerUp(row, { clientX: 200, pointerId: 1 });
    expect(onUnarchive).toHaveBeenCalledWith('disc-alpha');
  });
});

describe('discussion row — anatomy', () => {
  it('keeps worktree and shared-room markers outside the title text', () => {
    renderItem({ disc: disc({ workspace_mode: 'Isolated', shared_id: 'shared-1', participants: ['Codex', 'ClaudeCode'] }) });
    const titleText = document.querySelector('.collection-row-title-text')!;
    const marker = screen.getByLabelText('disc.workspaceIsolated');
    expect(titleText.contains(marker)).toBe(false);
    expect(screen.getByLabelText('disc.sidebar.sharedDiscussion')).toBeInTheDocument();
    expect(screen.queryByLabelText('disc.sidebar.multiAgentDiscussion')).toBeNull();
  });

  it('labels a local discussion with several agents without calling it shared', () => {
    renderItem({ disc: disc({ participants: ['Codex', 'ClaudeCode'], shared_id: null }) });
    expect(screen.getByLabelText('disc.sidebar.multiAgentDiscussion')).toBeInTheDocument();
    expect(screen.queryByLabelText('disc.sidebar.sharedDiscussion')).toBeNull();
  });

  it('counts the non-System messages on screen and in the name', () => {
    // Real shape: 2 user-facing messages + 50 tool/refusal/summary System rows.
    const { row } = renderItem({ disc: disc({ message_count: 52, non_system_message_count: 2 }) });
    expect(row).toHaveTextContent('disc.row.messageCount:2');
    expect(row).not.toHaveTextContent('disc.row.messageCount:52');
    expect(row.getAttribute('aria-label')).toContain('disc.row.messageCount:2');
  });

  it('keeps the star and the "…" outside the open button and toggles the favourite (KT-464)', () => {
    const { row, onTogglePin } = renderItem();
    const favorite = screen.getByRole('button', { name: 'disc.pin · DiscAlpha' });
    const actions = screen.getByRole('button', { name: 'disc.actions · DiscAlpha' });
    expect(row.contains(favorite)).toBe(false);
    expect(row.contains(actions)).toBe(false);
    expect(favorite).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(favorite);
    expect(onTogglePin).toHaveBeenCalledWith('disc-alpha', true);
    // The "…" menu does not repeat the favourite.
    fireEvent.click(actions);
    expect(screen.queryByRole('menuitem', { name: /pin/i })).toBeNull();
  });

  it('reflects a pinned discussion and offers to unpin it', () => {
    const { onTogglePin } = renderItem({ disc: disc({ pinned: true }) });
    const favorite = screen.getAllByRole('button', { name: 'disc.unpin · DiscAlpha' })[0];
    expect(favorite).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(favorite);
    expect(onTogglePin).toHaveBeenCalledWith('disc-alpha', false);
  });
});
