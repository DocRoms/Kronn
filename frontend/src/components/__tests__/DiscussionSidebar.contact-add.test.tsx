// DiscussionSidebar — contact add double-click race regression.
//
// `handleContactAdd` calls the parent-supplied `onContactAdd` which POSTs
// to /api/contacts. Pre-fix two synchronous Enter presses on the input
// (or two clicks on the submit button) would both call the prop before
// React closed the form, creating duplicate contacts. The ref guard
// short-circuits the second call.

import { describe, it, expect, vi, beforeEach } from 'vitest';

// The sidebar fires a real `projectsApi.discSources()` on mount — unmocked,
// happy-dom performs an actual fetch (ECONNREFUSED in CI) whose late catch
// races the worker teardown (EnvironmentTeardownError). Same shared mock as
// the grouping/sourceBadge suites.
vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});
import { render, fireEvent, act, screen } from '@testing-library/react';
import { DiscussionSidebar } from '../DiscussionSidebar';

const noop = () => {};

const baseProps = {
  discussions: [],
  projects: [],
  activeId: null,
  sendingMap: {},
  lastSeenMsgCount: {},
  contacts: [],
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
  onContactDelete: vi.fn().mockResolvedValue(undefined),
  toast: vi.fn(),
  t: (key: string) => key,
  collapsedGroups: new Set<string>(),
  onToggleGroup: noop,
};

describe('DiscussionSidebar — contact add ref guard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('two synchronous Enter presses fire onContactAdd exactly once', async () => {
    let resolveAdd: (() => void) | undefined;
    const onContactAdd = vi.fn(() => new Promise<void>(r => { resolveAdd = r; }));
    render(<DiscussionSidebar {...baseProps} onContactAdd={onContactAdd} />);

    // The section's "+" tool opens the add-contact form.
    act(() => { fireEvent.click(screen.getByRole('button', { name: 'contacts.add' })); });

    const input = document.querySelector('.disc-contact-add-input') as HTMLInputElement;
    expect(input).not.toBeNull();
    act(() => { fireEvent.change(input, { target: { value: 'TestContact' } }); });

    // Two fast Enter presses on the input.
    await act(async () => {
      fireEvent.keyDown(input, { key: 'Enter' });
      fireEvent.keyDown(input, { key: 'Enter' });
    });

    // Without the ref guard the second Enter would fire a second
    // onContactAdd call. With the guard, only the first invocation wins.
    expect(onContactAdd).toHaveBeenCalledTimes(1);
    expect(onContactAdd).toHaveBeenCalledWith('TestContact');

    // Resolve the in-flight promise so the cleanup is clean.
    await act(async () => { resolveAdd?.(); });
  });

  it('two synchronous submit clicks fire onContactAdd exactly once', async () => {
    let resolveAdd: (() => void) | undefined;
    const onContactAdd = vi.fn(() => new Promise<void>(r => { resolveAdd = r; }));
    render(<DiscussionSidebar {...baseProps} onContactAdd={onContactAdd} />);

    act(() => { fireEvent.click(screen.getByRole('button', { name: 'contacts.add' })); });

    const input = document.querySelector('.disc-contact-add-input') as HTMLInputElement;
    act(() => { fireEvent.change(input, { target: { value: 'PeerAlpha' } }); });

    const submit = document.querySelector('.disc-contact-add-submit') as HTMLButtonElement;
    expect(submit).not.toBeNull();

    await act(async () => {
      fireEvent.click(submit);
      fireEvent.click(submit);
    });

    expect(onContactAdd).toHaveBeenCalledTimes(1);
    await act(async () => { resolveAdd?.(); });
  });
});
