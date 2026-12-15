import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DefaultTodoStatus } from '../../types/generated';

vi.mock('../../lib/api', () => ({ pages: { defaultTodo: vi.fn(), installDefaultTodo: vi.fn() } }));
vi.mock('../../lib/I18nContext', () => ({ useT: () => ({ t: (key: string) => key }) }));

import { pages as pagesApi } from '../../lib/api';
import { DefaultTodoOffer } from '../DefaultTodoOffer';

function status(overrides: Partial<DefaultTodoStatus> = {}): DefaultTodoStatus {
  return { state: 'installed', page_id: 'page-1', workflow_ids: [], own_page_id: null, update_available: false, ...overrides };
}

beforeEach(() => {
  vi.mocked(pagesApi.defaultTodo).mockReset();
  vi.mocked(pagesApi.installDefaultTodo).mockReset();
  localStorage.clear();
});

describe('DefaultTodoOffer', () => {
  it('offers nothing while Kronn’s board is there', async () => {
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status());
    const { container } = render(<DefaultTodoOffer refreshKey={0} onInstalled={vi.fn()} />);
    await waitFor(() => expect(pagesApi.defaultTodo).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it('reinstalls a deleted board on request and opens it', async () => {
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status({ state: 'removed', page_id: null }));
    vi.mocked(pagesApi.installDefaultTodo).mockResolvedValue(status({ page_id: 'page-2' }));
    const onInstalled = vi.fn();
    render(<DefaultTodoOffer refreshKey={0} onInstalled={onInstalled} />);
    fireEvent.click(await screen.findByText('pages.defaultTodo.reinstall'));
    await waitFor(() => expect(onInstalled).toHaveBeenCalledWith('page-2'));
    expect(pagesApi.installDefaultTodo).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('default-todo-offer')).toBeNull();
  });

  it('proposes to add Kronn’s board next to a todo of one’s own', async () => {
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status({ state: 'kept_existing', page_id: null, own_page_id: 'mine' }));
    render(<DefaultTodoOffer refreshKey={0} onInstalled={vi.fn()} />);
    expect(await screen.findByText('pages.defaultTodo.kept')).toBeInTheDocument();
    expect(screen.getByText('pages.defaultTodo.installAlongside')).toBeInTheDocument();
    expect(pagesApi.installDefaultTodo).not.toHaveBeenCalled();
  });

  // KT-2344 — a board the person edited is never replaced on its own: they are told, and choose.
  it('tells that a newer board exists when the installed one was edited, and applies it once confirmed', async () => {
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status({ update_available: true, update_version: 'v2' }));
    vi.mocked(pagesApi.installDefaultTodo).mockResolvedValue(status());
    const onInstalled = vi.fn();
    render(<DefaultTodoOffer refreshKey={0} onInstalled={onInstalled} />);
    expect(await screen.findByText('pages.defaultTodo.updateAvailable')).toBeInTheDocument();
    // S7 — the history note is on screen, not in a tooltip.
    expect(screen.getByText('pages.defaultTodo.applyUpdateHint')).toBeVisible();
    expect(pagesApi.installDefaultTodo).not.toHaveBeenCalled();
    // Replacing the person's board is confirmed first; cancelling changes nothing.
    fireEvent.click(screen.getByText('pages.defaultTodo.applyUpdate'));
    let dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('pages.defaultTodo.confirmApply');
    fireEvent.click(within(dialog).getByText('ui.confirm.cancel'));
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
    expect(pagesApi.installDefaultTodo).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText('pages.defaultTodo.applyUpdate'));
    dialog = await screen.findByRole('alertdialog');
    fireEvent.click(within(dialog).getByText('pages.defaultTodo.applyUpdate'));
    await waitFor(() => expect(onInstalled).toHaveBeenCalledWith('page-1'));
    expect(screen.queryByTestId('default-todo-update')).toBeNull();
  });

  // S7 — « Garder la mienne » hides the notice until Kronn ships another board.
  it('keeps the person’s board over this version, and asks again for the next one', async () => {
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status({ update_available: true, update_version: 'v2' }));
    const { rerender } = render(<DefaultTodoOffer refreshKey={0} onInstalled={vi.fn()} />);
    fireEvent.click(await screen.findByText('pages.defaultTodo.keepMine'));
    expect(screen.queryByTestId('default-todo-update')).toBeNull();
    expect(pagesApi.installDefaultTodo).not.toHaveBeenCalled();
    rerender(<DefaultTodoOffer refreshKey={1} onInstalled={vi.fn()} />);
    await waitFor(() => expect(pagesApi.defaultTodo).toHaveBeenCalledTimes(2));
    expect(screen.queryByTestId('default-todo-update')).toBeNull();

    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status({ update_available: true, update_version: 'v3' }));
    rerender(<DefaultTodoOffer refreshKey={2} onInstalled={vi.fn()} />);
    expect(await screen.findByTestId('default-todo-update')).toBeInTheDocument();
  });

  it('shows why a reinstall was refused', async () => {
    vi.mocked(pagesApi.defaultTodo).mockResolvedValue(status({ state: 'removed', page_id: null }));
    vi.mocked(pagesApi.installDefaultTodo).mockRejectedValue(new Error('already installed'));
    render(<DefaultTodoOffer refreshKey={0} onInstalled={vi.fn()} />);
    fireEvent.click(await screen.findByText('pages.defaultTodo.reinstall'));
    expect(await screen.findByRole('alert')).toHaveTextContent('already installed');
  });
});
