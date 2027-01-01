import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const { pages } = vi.hoisted(() => ({
  pages: {
    history: vi.fn(), keepRevisions: vi.fn(), removeRevisions: vi.fn(), allHistory: vi.fn(), keepAllRevisions: vi.fn(),
  },
}));
vi.mock('../../lib/api', async importOriginal => ({ ...await importOriginal<object>(), pages }));

import { I18nProvider } from '../../lib/I18nContext';
import { LivePageHistory, LivePageHistoryBadge } from '../LivePageHistory';
import { useLivePageHistory } from '../../hooks/useLivePageHistory';
import { ArtifactHistorySetting } from '../settings/ArtifactHistorySetting';

const NOTHING = { revisions: 0, bytes: 0, before: 0, seen: '' };
const history = (over: object = {}) => ({
  revisions: 93, bytes: 234_800_000, kept: null, default_kept: 0, removable: NOTHING, ...over,
});
const removed = vi.fn();
const opened = vi.fn();
function Page() {
  const { history: read, change } = useLivePageHistory('p', 'r93');
  return (
    <>
      <LivePageHistoryBadge history={read} onOpen={opened} />
      {read && <LivePageHistory pageId="p" history={read} onChange={change} onRemoved={removed} />}
    </>
  );
}
const show = async () => {
  render(<I18nProvider><Page /></I18nProvider>);
  await screen.findByTestId('live-page-history');
};
const choices = () => screen.getAllByRole<HTMLSelectElement>('combobox');

describe('LivePageHistory', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    pages.history.mockImplementation((_id: string, keep?: number | 'follow') => Promise.resolve(history(
      typeof keep === 'number' ? { removable: { revisions: 93 - keep, bytes: 200_000_000, before: 94 - keep, seen: `s${keep}` } } : {},
    )));
    pages.keepRevisions.mockResolvedValue(history({ revisions: 10, bytes: 20_000_000, kept: 10 }));
    pages.removeRevisions.mockResolvedValue(history({ revisions: 10, bytes: 20_000_000 }));
  });

  it('says how many go before a limit is kept, and does nothing on a no', async () => {
    await show();
    fireEvent.change(choices()[0]!, { target: { value: '10' } });
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('83');
    fireEvent.click(screen.getByRole('button', { name: /annuler|cancel/i }));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument());
    expect(pages.keepRevisions).not.toHaveBeenCalled();
    expect(choices()[0]!.value).toBe('follow');
  });

  it('keeps a limit of its own, then follows the setting again', async () => {
    await show();
    fireEvent.change(choices()[0]!, { target: { value: '10' } });
    await screen.findByRole('alertdialog');
    fireEvent.click(screen.getByRole('button', { name: /^(supprimer|remove) 83/i }));
    await waitFor(() => expect(pages.keepRevisions).toHaveBeenCalledWith('p', 10, 's10'));
    await waitFor(() => expect(choices()[0]!.value).toBe('10'));
    expect(removed).toHaveBeenCalledTimes(1);
    // The server says what following the setting removes now: here nothing, so nothing is asked.
    fireEvent.change(choices()[0]!, { target: { value: 'follow' } });
    await waitFor(() => expect(pages.keepRevisions).toHaveBeenLastCalledWith('p', null, ''));
    expect(pages.history).toHaveBeenLastCalledWith('p', 'follow');
  });

  it('warns in the header only while the history is large', async () => {
    await show();
    fireEvent.click(screen.getByRole('button', { name: /93.*·/ }));
    expect(opened).toHaveBeenCalledTimes(1);
    fireEvent.change(choices()[0]!, { target: { value: '10' } });
    await screen.findByRole('alertdialog');
    fireEvent.click(screen.getByRole('button', { name: /^(supprimer|remove) 83/i }));
    await waitFor(() => expect(screen.queryByRole('button', { name: /·/ })).not.toBeInTheDocument());
  });

  it('removes once exactly what was announced', async () => {
    await show();
    fireEvent.change(choices()[1]!, { target: { value: '5' } });
    fireEvent.click(screen.getByRole('button', { name: /(supprimer|remove)…/i }));
    await screen.findByRole('alertdialog');
    fireEvent.click(screen.getByRole('button', { name: /^(supprimer|remove) 88/i }));
    await waitFor(() => expect(pages.removeRevisions).toHaveBeenCalledWith('p', 89, 's5'));
    expect(pages.keepRevisions).not.toHaveBeenCalled();
  });
});

describe('ArtifactHistorySetting', () => {
  const all = (over: object = {}) => ({
    pages: 55, revisions: 493, bytes: 500_000_000, kept: 0, removable_pages: 0, removable: NOTHING, ...over,
  });

  it('applies to every Artifact once the person agreed', async () => {
    pages.allHistory.mockImplementation((keep?: number) => Promise.resolve(all(
      keep ? { removable_pages: 12, removable: { revisions: 271, bytes: 271_000_000, before: 3, seen: 'all' } } : {},
    )));
    pages.keepAllRevisions.mockResolvedValue(all({ kept: 10, revisions: 222 }));
    render(<I18nProvider><ArtifactHistorySetting toast={vi.fn()} /></I18nProvider>);
    await screen.findByText(/493/);
    fireEvent.change(screen.getByRole('combobox'), { target: { value: '10' } });
    expect(await screen.findByRole('alertdialog')).toHaveTextContent('12');
    fireEvent.click(screen.getByRole('button', { name: /^(supprimer|remove) 271/i }));
    await waitFor(() => expect(pages.keepAllRevisions).toHaveBeenCalledWith(10, 'all'));
    await screen.findByText(/222/);
  });
});
