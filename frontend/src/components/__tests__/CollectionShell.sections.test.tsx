// KT-1892 — the shell draws the row, the sections and the list bar from data:
// a page passes getters and menu items, never JSX for a row or a section.
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: Array<string | number>) => (args.length > 0 ? `${key}:${args.join('|')}` : key),
    tp: (key: string, count: number) => `${key}:${count}`,
  }),
}));

import { CollectionShell, type CollectionShellProps } from '../CollectionShell';
import type { CollectionSection } from '../CollectionSection';

type Item = { id: string; name: string; favorite?: boolean; group: 'a' | 'b' };
const items: Item[] = Array.from({ length: 7 }, (_, i) => ({ id: `i${i}`, name: `Item ${i}`, group: i < 5 ? 'a' : 'b', favorite: i === 0 }));
const labels = {
  search: 'Search', favorites: 'Favorites', moreActions: 'More actions',
  openCollection: 'Open', closeCollection: 'Close', selectItem: 'selected',
  rowActions: 'Actions', addFavorite: 'Add to favorites', removeFavorite: 'Remove from favorites',
  showMore: (count: number) => `Show ${count} more`,
};

function Fixture(props: Partial<CollectionShellProps<Item>> & { onToggleSection?: (id: string) => void; collapsed?: string[] }) {
  const [query, setQuery] = useState('');
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [filterValues, setFilterValues] = useState<Record<string, string>>({});
  const [sort, setSort] = useState('name');
  const [sortReversed, setSortReversed] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const { onToggleSection, collapsed, ...rest } = props;
  return <CollectionShell<Item>
    ariaLabel="Things" title="Things" titleCount={items.length} items={items}
    getId={item => item.id} getLabel={item => item.name}
    persistence={{
      query, onQueryChange: setQuery, favoritesOnly, onFavoritesOnlyChange: setFavoritesOnly,
      ...(collapsed ? { collapsedSections: new Set(collapsed) } : {}),
      ...(onToggleSection ? { onToggleSection } : {}),
      filterValues, onFilterValueChange: (id, value) => setFilterValues(current => ({ ...current, [id]: value })),
      sort, onSortChange: setSort, sortReversed, onSortReversedChange: setSortReversed,
    }}
    selectedId={selectedId} onSelect={setSelectedId} selectedIds={selectedIds} onSelectedIdsChange={setSelectedIds}
    actions={[{ id: 'delete', label: 'Delete', icon: <span />, onSelect: () => {} }]}
    labels={labels}
    slots={{ renderDetail: () => null }}
    empty={{ firstUse: { title: 'Nothing yet' }, noResult: { title: 'Nothing matches' } }}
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
      createAction={{ label: 'New thing', onSelect: onCreate, tourId: 'new-thing' }}
      onSidebarOpenChange={() => {}}
    />);
    const bar = document.querySelector('.collection-shell-titlebar') as HTMLElement;
    expect(bar).toHaveTextContent(/^Things · 7/);
    const names = within(bar).getAllByRole('button').map(button => button.getAttribute('aria-label') ?? button.textContent);
    expect(names).toEqual(['Page action', 'New thing', 'More actions', 'Close']);
    const create = screen.getByRole('button', { name: 'New thing' });
    // KT-1897 — the "+" is never solid: the detail's create leads while nothing is open.
    expect(create).toHaveAttribute('data-variant', 'neutral');
    expect(create).toHaveAttribute('data-tour-id', 'new-thing');
    fireEvent.click(create);
    expect(onCreate).toHaveBeenCalledTimes(1);
  });

  it('lists "Select" first, then the page entries after a separator, with an announced count', () => {
    const onImport = vi.fn();
    render(<Fixture menuActions={[
      { id: 'import', label: 'Import', onSelect: onImport },
      { id: 'read', label: 'Mark all read', hint: '3 unread messages', count: 3, onSelect: vi.fn() },
      { id: 'off', label: 'Unavailable', disabled: true, onSelect: vi.fn() },
    ]} />);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    const menu = screen.getByRole('menu', { name: 'More actions' });
    expect(Array.from(menu.querySelectorAll('[role^="menuitem"]'), item => item.getAttribute('aria-label') ?? item.textContent))
      .toEqual(['collection.select', 'Import', 'Mark all read', 'Unavailable']);
    expect(within(menu).getByRole('separator')).toBeInTheDocument();
    const read = within(menu).getByRole('menuitem', { name: 'Mark all read' });
    expect(read).toHaveAttribute('title', '3 unread messages');
    expect(read).toHaveTextContent('3');
    expect(within(menu).getByRole('menuitem', { name: 'Unavailable' })).toBeDisabled();
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Import' }));
    expect(onImport).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
  });

});

// KT-1894 — one search, filter and sort model: typing filters, Enter submits,
// filters and sorts are declared as props and drawn the same way everywhere.
describe('CollectionShell — search, filters and sort (KT-1894)', () => {
  const groupFilter = {
    id: 'group', label: 'Group', anyLabel: 'Any group',
    options: [{ value: 'a', label: 'A', count: 5 }, { value: 'b', label: 'B', count: 2 }],
    matches: (item: Item, value: string) => item.group === value,
  };
  const firstOnly = { id: 'first', label: 'First only', matches: (item: Item) => item.id === 'i0' };

  it('filters the rows as the user types, and Enter submits with its hint announced', () => {
    const onSearchSubmit = vi.fn();
    render(<Fixture row={{}} onSearchSubmit={onSearchSubmit} searchHint="Enter also searches messages" />);
    const search = screen.getByRole('searchbox', { name: 'Search' });
    expect(search).toHaveAttribute('aria-keyshortcuts', '/');
    expect(screen.queryByText('Enter also searches messages')).toBeNull();
    fireEvent.change(search, { target: { value: 'item 3' } });
    expect(screen.getByRole('button', { name: 'Item 3' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Item 2' })).toBeNull();
    const hint = screen.getByText('Enter also searches messages');
    expect(search).toHaveAttribute('aria-describedby', hint.id);
    fireEvent.keyDown(search, { key: 'Enter' });
    expect(onSearchSubmit).toHaveBeenCalledTimes(1);
  });

  it('draws the search results above the sections', () => {
    render(<Fixture row={{}} sections={groups} searchResults={<section data-testid="results">Message matches</section>} />);
    const sections = document.querySelector('.collection-shell-sections') as HTMLElement;
    expect(sections.firstElementChild).toBe(screen.getByTestId('results'));
    expect(screen.getByRole('button', { name: 'Item 0' })).toBeInTheDocument();
  });

  it('opens one Filter popover with "favourites only", a choice and a toggle, and applies them', async () => {
    render(<Fixture row={{}} isFavorite={item => !!item.favorite} filters={[groupFilter, firstOnly]} />);
    const button = screen.getByRole('button', { name: 'collection.filters' });
    expect(button).toHaveAttribute('aria-haspopup', 'dialog');
    expect(button).toHaveAttribute('aria-expanded', 'false');
    expect(button).not.toHaveAttribute('data-active');
    fireEvent.click(button);
    const dialog = screen.getByRole('dialog', { name: 'collection.filters' });
    expect(button).toHaveAttribute('aria-expanded', 'true');
    expect(button).toHaveAttribute('aria-controls', dialog.id);
    const favorites = within(dialog).getByRole('switch', { name: 'collection.favoritesOnly' });
    await waitFor(() => expect(favorites).toHaveFocus());
    const group = within(dialog).getByRole('combobox', { name: 'Group' });
    expect(Array.from((group as HTMLSelectElement).options, option => option.textContent)).toEqual(['Any group', 'A (5)', 'B (2)']);
    fireEvent.change(group, { target: { value: 'b' } });
    expect(screen.queryByRole('button', { name: 'Item 0' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Item 5' })).toBeInTheDocument();
    expect(button).toHaveAttribute('data-active', 'true');
    fireEvent.change(group, { target: { value: '' } });
    fireEvent.click(within(dialog).getByRole('switch', { name: 'First only' }));
    expect(screen.getByRole('button', { name: 'Item 0' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Item 1' })).toBeNull();
    // Escape closes the popover, not the list, and gives the focus back.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(button).toHaveFocus();
  });

  it('shows the filters in force as removable chips, and "Clear" removes them all', () => {
    render(<Fixture row={{}} isFavorite={item => !!item.favorite} filters={[groupFilter, firstOnly]} />);
    const button = screen.getByRole('button', { name: 'collection.filters' });
    fireEvent.click(button);
    fireEvent.change(screen.getByRole('combobox', { name: 'Group' }), { target: { value: 'a' } });
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    fireEvent.click(screen.getByRole('switch', { name: 'First only' }));
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole('dialog')).toBeNull();

    const chips = screen.getByRole('group', { name: 'collection.activeFilters' });
    expect(within(chips).getByText('collection.favoritesOnly')).toBeInTheDocument();
    expect(within(chips).getByText('collection.filterChip:Group|A')).toBeInTheDocument();
    expect(within(chips).getByText('First only')).toBeInTheDocument();
    // A removed chip hands the focus to the Filter button.
    fireEvent.click(within(chips).getByRole('button', { name: 'collection.removeFilter:collection.filterChip:Group|A' }));
    expect(within(chips).queryByText('collection.filterChip:Group|A')).toBeNull();
    expect(button).toHaveFocus();
    fireEvent.click(within(chips).getByRole('button', { name: 'collection.clearFilters' }));
    expect(screen.queryByRole('group', { name: 'collection.activeFilters' })).toBeNull();
    expect(screen.getAllByRole('button', { name: /^Item \d$/ })).toHaveLength(7);
    expect(button).toHaveFocus();
  });

  it('draws no Filter button for a list with neither favourites nor filters', () => {
    render(<Fixture row={{}} />);
    expect(screen.queryByRole('button', { name: 'collection.filters' })).toBeNull();
  });

  it('puts the declared sorts in "…" after the page\'s grouped settings', () => {
    render(<Fixture
      row={{}}
      sorts={[{ value: 'name', label: 'Name' }, { value: 'kind', label: 'Kind' }]}
      menuActions={[{ id: 'by-kind', group: 'Group by', label: 'Kind', checked: true, onSelect: () => {} }]}
    />);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    const menu = screen.getByRole('menu');
    const groupNames = within(menu).getAllByRole('group').map(group => group.getAttribute('aria-label'));
    expect(groupNames).toEqual(['Group by', 'collection.sort.label']);
    const sort = within(menu).getByRole('group', { name: 'collection.sort.label' });
    expect(within(sort).getByRole('menuitemradio', { name: 'Name' })).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(within(sort).getByRole('menuitemradio', { name: 'Kind' }));
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    const reopened = within(screen.getByRole('menu')).getByRole('group', { name: 'collection.sort.label' });
    expect(within(reopened).getByRole('menuitemradio', { name: 'Kind' })).toHaveAttribute('aria-checked', 'true');
    const reverse = within(reopened).getByRole('menuitemcheckbox', { name: 'collection.sort.reverse' });
    expect(reverse).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(reverse);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    expect(screen.getByRole('menuitemcheckbox', { name: 'collection.sort.reverse' })).toHaveAttribute('aria-checked', 'true');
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
    const onCreate = vi.fn();
    render(<Fixture row={{}} sections={() => []} items={[]} createAction={{ label: 'New thing', onSelect: onCreate }} />);
    expect(document.querySelector('.ui-empty-state')).toHaveAttribute('data-kind', 'firstUse');
    expect(screen.getByText('Nothing yet')).toBeInTheDocument();
    fireEvent.click(within(document.querySelector('.ui-empty-state') as HTMLElement).getByRole('button', { name: 'New thing' }));
    expect(onCreate).toHaveBeenCalledTimes(1);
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
        getBadges: (_item, state) => (state.selected ? [] : [
          { id: 'unread', kind: 'count', text: '2', label: '2 unread' },
          { id: 'auth', text: 'Requires authentication', label: 'Sign in to resume' },
        ]),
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

    const title = row.querySelector('.collection-row-title');
    expect(title).toContainElement(within(row).getByRole('img', { name: '2 unread' }));
    const auth = within(row).getByRole('img', { name: 'Sign in to resume' });
    expect(row.querySelector('.collection-row-alerts')).toContainElement(auth);
    expect(auth).toHaveTextContent('Requires authentication');
    expect(auth).toHaveAttribute('data-size', 'sm');
    expect(title).toContainElement(screen.getByTestId('status'));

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
    fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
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
    expect(order).toEqual(['Name', 'Kind', 'Reverse', 'collection.select', 'Export']);
    // The arrows walk the settings with the actions.
    expect(within(group).getByRole('menuitemradio', { name: 'Name' })).toHaveFocus();
    fireEvent.keyDown(menu, { key: 'ArrowDown' });
    expect(within(group).getByRole('menuitemradio', { name: 'Kind' })).toHaveFocus();
    fireEvent.click(within(group).getByRole('menuitemradio', { name: 'Kind' }));
    expect(onKind).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('hands the "+" button to the page', () => {
    const triggerRef = { current: null as HTMLButtonElement | null };
    render(<Fixture createAction={{ label: 'New thing', onSelect: () => {} }} createActionRef={triggerRef} />);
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
