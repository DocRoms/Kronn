// KT-2372 (D22) — adding a contact asks the other Kronn: the button says it is
// at work and takes no second click until the answer comes back.
import { assert, describe, it, expect, vi } from 'vitest';

vi.mock('../../lib/api', async () => {
  const { buildApiMock } = await import('../../test/apiMock');
  return buildApiMock();
});
import { render, fireEvent, act, screen } from '@testing-library/react';
import { DiscussionSidebar } from '../DiscussionSidebar';
import { dictionaries } from '../../lib/i18n/testing';

const noop = () => {};
const words = dictionaries.fr as Record<string, string>;
const t = (key: string) => words[key] ?? key;

describe('DiscussionSidebar — adding a contact', () => {
  it('shows the pairing at work and refuses a second click until it ends', async () => {
    let answer: () => void = noop;
    const onContactAdd = vi.fn(() => new Promise<void>(resolve => { answer = resolve; }));
    render(
      <DiscussionSidebar
        discussions={[]} projects={[]} activeId={null} sendingMap={{}} lastSeenMsgCount={{}}
        contacts={[]} contactsOnline={{}} wsConnected isMobile={false}
        onSelect={noop} onArchive={noop} onUnarchive={noop} onDelete={noop} onTogglePin={noop}
        onNewDiscussion={noop} onClose={noop}
        onContactAdd={onContactAdd}
        onContactDelete={vi.fn().mockResolvedValue(undefined)}
        toast={vi.fn()} t={t} lang="fr"
        collapsedGroups={new Set<string>()} onToggleGroup={noop}
      />,
    );
    const buttonName = words['contacts.add'];
    assert.isDefined(buttonName);
    act(() => { fireEvent.click(screen.getByRole('button', { name: buttonName })); });
    const input = document.querySelector('.disc-contact-add-input') as HTMLInputElement;
    expect(input.placeholder).toBe(words['contacts.addPlaceholder']);
    const submit = screen.getByTestId('contact-add-submit');
    expect(submit).toBeDisabled();

    act(() => { fireEvent.change(input, { target: { value: 'kronn:Bob@127.0.0.1:3141#ab' } }); });
    expect(submit).not.toBeDisabled();
    await act(async () => { fireEvent.click(submit); });
    expect(submit).toBeDisabled();
    expect(submit).toHaveAttribute('aria-busy', 'true');
    expect(submit).toHaveTextContent(words['contacts.adding']);
    await act(async () => { fireEvent.click(submit); });
    expect(onContactAdd).toHaveBeenCalledTimes(1);

    await act(async () => { answer(); });
    expect(onContactAdd).toHaveBeenCalledWith('kronn:Bob@127.0.0.1:3141#ab');
  });
});
