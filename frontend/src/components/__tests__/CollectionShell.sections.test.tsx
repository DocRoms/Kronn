// KT-1892 — the shell draws the row, the sections and the list bar from data:
// a page passes getters and menu items, never JSX for a row or a section.
import { describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { useState } from 'react';
import { CollectionShell, type CollectionShellProps } from '../CollectionShell';
import type { CollectionSection } from '../CollectionSection';

type Item = { id: string; name: string; favorite?: boolean; group: 'a' | 'b' };
const items: Item[] = Array.from({ length: 7 }, (_, i) => ({ id: `i${i}`, name: `Item ${i}`, group: i < 5 ? 'a' : 'b', favorite: i === 0 }));
const labels = {
  search: 'Search', favorites: 'Favorites', clearFilters: 'Clear', moreActions: 'More actions',
  openCollection: 'Open', closeCollection: 'Close', selectItem: 'selected', selectMultiple: 'Select several',
  rowActions: 'Actions', addFavorite: 'Add to favorites', removeFavorite: 'Remove from favorites',
  showMore: (count: number) => `Show ${count} more`,
};

function Fixture(props: Partial<CollectionShellProps<Item>> & { onToggleSection?: (id: string) => void; collapsed?: string[] }) {
  const [query, setQuery] = useState('');
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const { onToggleSection, collapsed, ...rest } = props;
  return <CollectionShell<Item>
    ariaLabel="Things" title="Things" titleCount={items.length} items={items}
    getId={item => item.id} getLabel={item => item.name}
    persistence={{
      query, onQueryChange: setQuery, favoritesOnly, onFavoritesOnlyChange: setFavoritesOnly,
      collapsedSections: collapsed ? new Set(collapsed) : undefined, onToggleSection,
    }}
    selectedId={selectedId} onSelect={setSelectedId} selectedIds={selectedIds} onSelectedIdsChange={setSelectedIds}
    labels={labels}
    slots={{ renderDetail: () => null, renderEmpty: () => <>Nothing</> }}
    sidebarOnly
    {...rest}
  />;
}

const groups = ({ visibleItems }: { visibleItems: Item[] }): CollectionSection<Item>[] => [
  { id: 'a', label: 'Group A', items: visibleItems.filter(item => item.group === 'a'), limit: 3, limitStep: 1 },
  { id: 'b', label: 'Group B', items: visibleItems.filter(item => item.group === 'b') },
];

describe('CollectionShell — list bar', () => {
  it('draws title and count, then the page action, "+", "…" and the collapse control, in that order', () => {
    const onCreate = vi.fn();
    render(<Fixture
      headerActions={<button type="button">Page action</button>}
      createAction={{ label: 'New thing', onSelect: onCreate, tourId: 'new-thing', primary: true }}
      onSidebarOpenChange={() => {}}
    />);
    const bar = document.querySelector('.collection-shell-titlebar') as HTMLElement;
    expect(bar).toHaveTextContent(/^Things · 7/);
    const names = within(bar).getAllByRole('button').map(button => button.getAttribute('aria-label') ?? button.textContent);
    expect(names).toEqual(['Page action', 'New thing', 'More actions', 'Close']);
    const create = screen.getByRole('button', { name: 'New thing' });
    expect(create).toHaveAttribute('data-variant', 'primary');
    expect(create).toHaveAttribute('data-tour-id', 'new-thing');
    fireEvent.click(create);
    expect(onCreate).toHaveBeenCalledTimes(1);
    // KT-1899 — without `primary` the "+" leaves the screen's solid action to the detail.
    cleanup();
    render(<Fixture createAction={{ label: 'New thing', onSelect: onCreate }} />);
    expect(screen.getByRole('button', { name: 'New thing' })).toHaveAttribute('data-variant', 'neutral');
  });

  it('lists "select several" first, then the page entries after a separator, with an announced count', () => {
    const onImport = vi.fn();
    render(<Fixture menuActions={[
      { id: 'import', label: 'Import', onSelect: onImport },
      { id: 'read', label: 'Mark all read', hint: '3 unread messages', count: 3, onSelect: vi.fn() },
      { id: 'off', label: 'Unavailable', disabled: true, onSelect: vi.fn() },
    ]} />);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    const menu = screen.getByRole('menu', { name: 'More actions' });
    expect(within(menu).getAllByRole('menuitem').map(item => item.getAttribute('aria-label') ?? item.textContent))
      .toEqual(['Select several', 'Import', 'Mark all read', 'Unavailable']);
    expect(within(menu).getByRole('separator')).toBeInTheDocument();
    const read = within(menu).getByRole('menuitem', { name: 'Mark all read' });
    expect(read).toHaveAttribute('title', '3 unread messages');
    expect(read).toHaveTextContent('3');
    expect(within(menu).getByRole('menuitem', { name: 'Unavailable' })).toBeDisabled();
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Import' }));
    expect(onImport).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('draws the filter as an icon button next to the search field, active and expanded on demand', () => {
    const onFilter = vi.fn();
    render(<Fixture filterAction={{ label: 'Advanced search', onSelect: onFilter, active: true, expanded: false, testId: 'advanced' }} />);
    const filter = screen.getByRole('button', { name: 'Advanced search' });
    expect(filter).toBe(screen.getByTestId('advanced'));
    expect(filter).toHaveAttribute('data-active', 'true');
    expect(filter).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(filter);
    expect(onFilter).toHaveBeenCalledTimes(1);
  });

  it('swaps the search field and the list for a search panel', () => {
    render(<Fixture row={{}} searchPanel={<div>Search results</div>} />);
    expect(screen.getByText('Search results')).toBeInTheDocument();
    expect(screen.queryByRole('textbox', { name: 'Search' })).toBeNull();
    expect(screen.queryByText('Item 0')).toBeNull();
  });
});

describe('CollectionShell — sections', () => {
  it('counts each section and reveals capped rows step by step', () => {
    render(<Fixture row={{}} sections={groups} />);
    const a = document.querySelector('[data-section-id="a"]') as HTMLElement;
    expect(within(a).getByRole('button', { name: /Group A/ })).toHaveTextContent('5');
    expect(a.querySelectorAll('.collection-row')).toHaveLength(3);
    fireEvent.click(within(a).getByRole('button', { name: 'Show 1 more' }));
    expect(a.querySelectorAll('.collection-row')).toHaveLength(4);
    fireEvent.click(within(a).getByRole('button', { name: 'Show 1 more' }));
    expect(a.querySelectorAll('.collection-row')).toHaveLength(5);
    expect(within(a).queryByRole('button', { name: /more/ })).toBeNull();
  });

  it('collapses through the persistence it is given', () => {
    const onToggleSection = vi.fn();
    render(<Fixture row={{}} sections={groups} collapsed={['b']} onToggleSection={onToggleSection} />);
    const toggle = screen.getByRole('button', { name: /Group B/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Item 5')).toBeNull();
    fireEvent.click(toggle);
    expect(onToggleSection).toHaveBeenCalledWith('b');
  });

  it('keeps its own collapsed state when the page persists none', () => {
    render(<Fixture row={{}} sections={groups} />);
    const toggle = screen.getByRole('button', { name: /Group B/ });
    expect(screen.getByText('Item 5')).toBeInTheDocument();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Item 5')).toBeNull();
  });

  it('lets a page control a section, nest sections, nest one under a row, and add tools and a menu', () => {
    const onToggle = vi.fn();
    const onTool = vi.fn();
    const onRemove = vi.fn();
    render(<Fixture row={{}} sections={() => [{
      id: 'outer', label: 'Outer', collapsed: false, onToggle,
      status: { tone: 'success', label: 'Connected' },
      tools: [{ id: 'add', label: 'Add', icon: <span />, onSelect: onTool, expanded: false }],
      actionsLabel: 'Outer actions', actions: [{ id: 'x', label: 'Do it', onSelect: vi.fn() }],
      destructiveAction: { id: 'rm', label: 'Remove', onSelect: onRemove },
      sections: [{ id: 'inner', label: 'Inner', collapsible: false, items: [items[0]] }],
      items: [items[1]],
      rowSections: new Map([['i1', { id: 'under', label: 'Under i1', items: [items[2]] }]]),
    }]} />);
    fireEvent.click(screen.getByRole('button', { name: /^Outer/, expanded: true }));
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('status', { name: 'Connected' })).toBeInTheDocument();
    // A plain heading: nothing to toggle.
    expect(screen.queryByRole('button', { name: /Inner/ })).toBeNull();
    expect(document.querySelector('[data-section-id="inner"]')).toHaveAttribute('data-depth', '1');
    const under = document.querySelector('[data-section-id="under"]') as HTMLElement;
    expect(under.closest('li')?.previousElementSibling).toHaveAttribute('data-row-id', 'i1');
    fireEvent.click(screen.getByRole('button', { name: 'Add' }));
    expect(onTool).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: 'Outer actions' }));
    const entries = screen.getAllByRole('menuitem');
    expect(entries.map(entry => entry.textContent)).toEqual(['Do it', 'Remove']);
    fireEvent.click(entries[1]);
    expect(onRemove).toHaveBeenCalledTimes(1);
  });

  it('shows the empty state when no item is left', () => {
    render(<Fixture row={{}} sections={() => []} items={[]} />);
    expect(screen.getByText('Nothing')).toBeInTheDocument();
  });
});

describe('CollectionShell — CollectionRow', () => {
  it('draws title, meta, status, star and "…" from getters, and opens on Enter', () => {
    const onArchive = vi.fn();
    const onSelect = vi.fn();
    const onToggleFavorite = vi.fn();
    render(<Fixture
      onSelect={onSelect}
      isFavorite={item => !!item.favorite}
      onToggleFavorite={onToggleFavorite}
      row={{
        getAccessibleLabel: item => `${item.name} — group ${item.group}`,
        getMeta: item => `Group ${item.group}`,
        getStatus: item => (item.id === 'i0' ? { tone: 'warning', label: 'Waiting', hint: 'A decision waits', testId: 'status' } : null),
        getBadges: (_item, state) => (state.selected ? [] : [{ id: 'unread', text: '2', label: '2 unread' }]),
        rowActions: item => [{ id: 'archive', label: 'Archive', onSelect: () => onArchive(item.id) }],
        destructiveRowAction: () => ({ id: 'delete', label: 'Delete', onSelect: vi.fn() }),
      }}
    />);
    const open = screen.getByRole('button', { name: 'Item 0 — group a' });
    const row = open.closest('.collection-row') as HTMLElement;
    expect(within(row).getByText('Group a')).toBeInTheDocument();
    expect(screen.getByTestId('status')).toHaveTextContent('Waiting');
    expect(screen.getByTestId('status')).toHaveAttribute('title', 'A decision waits');
    expect(within(row).getByRole('img', { name: '2 unread' })).toBeInTheDocument();

    // A native button: Enter clicks it.
    fireEvent.click(open);
    expect(onSelect).toHaveBeenCalledWith('i0');

    fireEvent.click(within(row).getByRole('button', { name: 'Remove from favorites · Item 0' }));
    expect(onToggleFavorite).toHaveBeenCalledWith(items[0]);

    const menu = within(row).getByRole('button', { name: 'Actions · Item 0' });
    fireEvent.keyDown(menu, { key: 'ArrowDown' });
    const entries = screen.getAllByRole('menuitem');
    expect(entries.map(entry => entry.textContent)).toEqual(['Archive', 'Delete']);
    expect(entries[1]).toHaveAttribute('data-destructive', 'true');
    fireEvent.click(entries[0]);
    expect(onArchive).toHaveBeenCalledWith('i0');
  });

  it('marks the selected row and hides the row actions while several are selected', () => {
    render(<Fixture selectedId="i1" row={{ rowActions: () => [{ id: 'x', label: 'X', onSelect: vi.fn() }] }} />);
    expect(document.querySelector('[data-row-id="i1"]')).toHaveAttribute('data-selected', 'true');
    expect(screen.getByRole('button', { name: 'Item 1' })).toHaveAttribute('aria-current', 'true');
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Select several' }));
    expect(screen.queryByRole('button', { name: 'Actions · Item 1' })).toBeNull();
    // In selection mode the row toggles its checkbox instead of opening.
    fireEvent.click(screen.getByRole('button', { name: 'Item 2' }));
    expect(screen.getByRole('checkbox', { name: 'Item 2 selected' })).toBeChecked();
    expect(document.querySelector('[data-row-id="i2"]')).toHaveAttribute('data-multi-selected', 'true');
  });

  it('moves between rows with the arrow keys', () => {
    render(<Fixture row={{}} sections={groups} />);
    const sidebar = screen.getByRole('complementary', { name: 'Things' });
    fireEvent.keyDown(sidebar, { key: 'ArrowDown' });
    expect(screen.getByRole('button', { name: 'Item 0' })).toHaveFocus();
    fireEvent.keyDown(sidebar, { key: 'ArrowDown' });
    expect(screen.getByRole('button', { name: 'Item 1' })).toHaveFocus();
  });
});

describe('CollectionShell — list settings (KT-1893)', () => {
  it('draws a grouped choice as menuitemradio under its heading, before "select", and a toggle as menuitemcheckbox', () => {
    const onKind = vi.fn();
    const onReverse = vi.fn();
    render(<Fixture menuActions={[
      { id: 'export', label: 'Export', onSelect: () => {} },
      { id: 'by-name', group: 'Sort by', label: 'Name', checked: true, onSelect: () => {} },
      { id: 'by-kind', group: 'Sort by', label: 'Kind', checked: false, onSelect: onKind },
      { id: 'reverse', group: 'Sort by', label: 'Reverse', toggle: true, checked: false, onSelect: onReverse },
    ]} />);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    const menu = screen.getByRole('menu');
    const group = within(menu).getByRole('group', { name: 'Sort by' });
    expect(within(group).getByRole('menuitemradio', { name: 'Name' })).toHaveAttribute('aria-checked', 'true');
    expect(within(group).getByRole('menuitemradio', { name: 'Kind' })).toHaveAttribute('aria-checked', 'false');
    expect(within(group).getByRole('menuitemcheckbox', { name: 'Reverse' })).toHaveAttribute('aria-checked', 'false');
    // Settings, then "select", then the page's actions.
    const order = Array.from(menu.querySelectorAll('[role^="menuitem"]'), item => item.textContent);
    expect(order).toEqual(['Name', 'Kind', 'Reverse', 'Select several', 'Export']);
    // The arrows walk the settings with the actions.
    expect(within(group).getByRole('menuitemradio', { name: 'Name' })).toHaveFocus();
    fireEvent.keyDown(menu, { key: 'ArrowDown' });
    expect(within(group).getByRole('menuitemradio', { name: 'Kind' })).toHaveFocus();
    fireEvent.click(within(group).getByRole('menuitemradio', { name: 'Kind' }));
    expect(onKind).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('draws the filter panel under the search field, and hands the "+" button to the page', () => {
    const triggerRef = { current: null as HTMLButtonElement | null };
    render(<Fixture
      createAction={{ label: 'New thing', onSelect: () => {} }}
      createActionRef={triggerRef}
      filterAction={{ label: 'Filter', onSelect: () => {}, expanded: true, active: true, controls: 'panel-id' }}
      filterPanel={<div id="panel-id" data-testid="panel">Filters</div>}
    />);
    const header = screen.getByRole('textbox', { name: 'Search' }).closest('.collection-shell-header');
    expect(header?.nextElementSibling).toBe(screen.getByTestId('panel'));
    expect(screen.getByRole('button', { name: 'Filter' })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('button', { name: 'Filter' })).toHaveAttribute('aria-controls', 'panel-id');
    expect(triggerRef.current).toBe(screen.getByRole('button', { name: 'New thing' }));
  });
});

describe('CollectionShell — a title per section (KT-1893)', () => {
  it('lets a section name a row its own way, the label still naming its controls', () => {
    render(<Fixture
      row={{
        getTitle: (item, state) => (state.sectionId === 'b' ? `Run of ${item.name}` : item.name),
        getTitleHint: (item, state) => (state.sectionId === 'b' ? item.name : undefined),
        rowActions: () => [{ id: 'noop', label: 'Noop', onSelect: () => {} }],
      }}
      sections={groups}
    />);
    const groupB = document.querySelector('[data-section-id="b"]') as HTMLElement;
    const title = within(groupB).getByText('Run of Item 5');
    expect(title.closest('.collection-row-title-text')).toHaveAttribute('title', 'Item 5');
    expect(within(groupB).getByRole('button', { name: 'Actions · Item 5' })).toBeInTheDocument();
    const groupA = document.querySelector('[data-section-id="a"]') as HTMLElement;
    expect(within(groupA).getByText('Item 0').closest('.collection-row-title-text')).not.toHaveAttribute('title');
  });
});
