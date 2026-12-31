import { ChevronLeft, ChevronRight } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { IconButton } from './IconButton';
import { pagesShown } from './pagesShown';
import { Select } from './Select';
import './visuallyHidden.css';
import './Pagination.css';

export interface PaginationProps {
  /** What is paged ("Files"): the name of the navigation. */
  label: string;
  /** The page shown, from 1. */
  page: number;
  pageSize: number;
  /** How many items there are, all pages together. */
  total: number;
  onPage: (page: number) => void;
  /** With it, the reader picks how many items a page holds. */
  onPageSize?: (size: number) => void;
  pageSizes?: readonly number[];
}

/** KT-2766 — numbered pages of a list: which items are shown, how many there
 *  are, and a way to any page. Nothing shows for an empty list. */
export function Pagination({ label, page, pageSize, total, onPage, onPageSize, pageSizes = [25, 50, 100] }: PaginationProps) {
  const { t, tp } = useT();
  if (total <= 0) return null;
  const last = Math.max(1, Math.ceil(total / pageSize));
  const from = (page - 1) * pageSize + 1;
  return (
    <div className="ui-pagination">
      <span className="ui-pagination-range" role="status">{tp('ui.pagination.range', total, from, Math.min(total, page * pageSize))}</span>
      {last > 1 && (
        <nav className="ui-pagination-pages" aria-label={label}>
          <IconButton label={t('ui.pagination.previous')} icon={<ChevronLeft size={16} />} disabled={page <= 1} onClick={() => onPage(page - 1)} />
          {pagesShown(page, last).map((shown, index) => (shown === null
            ? <span key={`gap-${index}`} className="ui-pagination-gap" aria-hidden="true">…</span>
            : (
              <button
                key={shown}
                type="button"
                className="ui-pagination-page"
                aria-label={t('ui.pagination.page', shown)}
                aria-current={shown === page ? 'page' : undefined}
                onClick={() => { if (shown !== page) onPage(shown); }}
              >
                {shown}
              </button>
            )))}
          <span className="ui-pagination-short" aria-hidden="true">{t('ui.pagination.of', page, last)}</span>
          <IconButton label={t('ui.pagination.next')} icon={<ChevronRight size={16} />} disabled={page >= last} onClick={() => onPage(page + 1)} />
        </nav>
      )}
      {onPageSize && (
        <Select
          size="sm"
          aria-label={t('ui.pagination.size')}
          value={String(pageSize)}
          onChange={value => onPageSize(Number(value))}
          options={pageSizes.map(size => ({ value: String(size), label: t('ui.pagination.perPage', size) }))}
        />
      )}
    </div>
  );
}
