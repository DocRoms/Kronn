import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { Pagination } from './Pagination';
import { pagesShown } from './pagesShown';

vi.mock('../../lib/I18nContext', () => {
  const say = (key: string, ...args: (string | number)[]) => [key, ...args].join(' ');
  const value = { t: say, tp: say, locale: 'en' };
  return { useT: () => value };
});

describe('pagesShown', () => {
  it('keeps both ends, the neighbours, and never hides a single page', () => {
    expect(pagesShown(1, 1)).toEqual([1]);
    expect(pagesShown(1, 3)).toEqual([1, 2, 3]);
    expect(pagesShown(4, 9)).toEqual([1, 2, 3, 4, 5, null, 9]);
    expect(pagesShown(6, 12)).toEqual([1, null, 5, 6, 7, null, 12]);
    expect(pagesShown(12, 12)).toEqual([1, null, 11, 12]);
  });
});

describe('Pagination', () => {
  it('says which items are shown and goes to any page', () => {
    const onPage = vi.fn();
    render(<Pagination label="Files" page={2} pageSize={50} total={312} onPage={onPage} />);
    expect(screen.getByRole('status')).toHaveTextContent('ui.pagination.range 312 51 100');
    expect(screen.getByRole('button', { name: 'ui.pagination.page 2' })).toHaveAttribute('aria-current', 'page');
    fireEvent.click(screen.getByRole('button', { name: 'ui.pagination.page 2' }));
    expect(onPage).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'ui.pagination.page 7' }));
    fireEvent.click(screen.getByRole('button', { name: 'ui.pagination.next' }));
    fireEvent.click(screen.getByRole('button', { name: 'ui.pagination.previous' }));
    expect(onPage.mock.calls).toEqual([[7], [3], [1]]);
  });

  it('stops at both ends', () => {
    const { rerender } = render(<Pagination label="Files" page={1} pageSize={10} total={20} onPage={vi.fn()} />);
    expect(screen.getByRole('button', { name: 'ui.pagination.previous' })).toBeDisabled();
    rerender(<Pagination label="Files" page={2} pageSize={10} total={20} onPage={vi.fn()} />);
    expect(screen.getByRole('button', { name: 'ui.pagination.next' })).toBeDisabled();
  });

  it('keeps the count on a single page, and shows nothing for an empty list', () => {
    const onPageSize = vi.fn();
    const { rerender, container } = render(
      <Pagination label="Files" page={1} pageSize={50} total={3} onPage={vi.fn()} onPageSize={onPageSize} />,
    );
    expect(screen.queryByRole('navigation')).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('3 1 3');
    fireEvent.change(screen.getByLabelText('ui.pagination.size'), { target: { value: '100' } });
    expect(onPageSize).toHaveBeenCalledWith(100);
    rerender(<Pagination label="Files" page={1} pageSize={50} total={0} onPage={vi.fn()} />);
    expect(container).toBeEmptyDOMElement();
  });
});
