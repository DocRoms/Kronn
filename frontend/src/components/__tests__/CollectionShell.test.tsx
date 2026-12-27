import { describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { useState } from 'react';
import { Archive, Trash2 } from 'lucide-react';
import { CollectionShell, type CollectionAction } from '../CollectionShell';
import { useObjectPins } from '../../hooks/useObjectPins';
import { useCollectionSidebarOpen } from '../../hooks/usePersistentSidebarOpen';
import { useWidePanel } from '../../lib/widePanel';
import { expectOnePrimary } from '../../test/onePrimary';

type Item = { id: string; name: string; favorite: boolean; archived?: boolean };
const items: Item[] = [{ id: 'one', name: 'One', favorite: true }, { id: 'two', name: 'Two', favorite: false, archived: true }];
const labels = { search: 'Search', favorites: 'Favorites', moreActions: 'More actions', openCollection: 'Open collection', closeCollection: 'Close collection', selectItem: 'selected' };
vi.mock('../../lib/I18nContext', () => {
  const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join('|')}` : key);
  return { useT: () => ({ t, tp: t, locale: 'en' }) };
});

const collectionShellCss = readFileSync(resolve(process.cwd(), 'src/components/CollectionShell.css'), 'utf8');

const EMPTY = { firstUse: { title: 'Nothing yet' }, noResult: { title: 'Nothing found' } };

const archiveAction: CollectionAction<Item> = { id: 'archive', label: 'Archive selected', icon: <Archive />, onSelect: () => {} };

/** Opens "…" and toggles its Select entry. */
function chooseSelect() {
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
  fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
}

const savePin = vi.fn<(id: string, pinned: boolean) => Promise<void>>(() => Promise.resolve());

function Fixture({ mobile = false, ariaLabel = 'Test collection', persistentFavorites = false, withPaths = false }: { mobile?: boolean; ariaLabel?: string; persistentFavorites?: boolean; withPaths?: boolean }) {
  const [query, setQuery] = useState('');
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [filterValues, setFilterValues] = useState<Record<string, string>>({});
  const [selectedId, setSelectedId] = useState<string | null>('one');
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [sidebarOpen, setSidebarOpen] = useState(true);
  // KT-1896 — the pages' mechanism: the object's pin, written through its API.
  const pins = useObjectPins<Item>({ items, getId: item => item.id, isPinned: () => false, save: savePin, onError: () => {} });
  return <CollectionShell<Item> empty={EMPTY}
    ariaLabel={ariaLabel} title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
    getItemPath={withPaths ? item => `/things/${item.id}` : undefined}
    isFavorite={item => persistentFavorites ? pins.isFavorite(item) : item.favorite}
    onToggleFavorite={persistentFavorites ? item => void pins.toggle(item) : undefined}
    filters={[{ id: 'archived', label: 'Archived', matches: item => !!item.archived }]}
    persistence={{
      query, onQueryChange: setQuery, favoritesOnly, onFavoritesOnlyChange: setFavoritesOnly,
      filterValues, onFilterValueChange: (id, value) => setFilterValues(current => ({ ...current, [id]: value })),
    }}
    selectedId={selectedId} onSelect={setSelectedId} selectedIds={selectedIds} onSelectedIdsChange={setSelectedIds}
    actions={[{ ...archiveAction, onSelect: selected => setSelectedId(selected.map(item => item.id).join(',')) }]}
    isMobile={mobile} sidebarOpen={sidebarOpen} onSidebarOpenChange={setSidebarOpen} labels={labels}
    slots={{ renderDetail: item => <p>Detail: {item?.name ?? 'none'}</p> }}
  />;
}

describe('CollectionShell', () => {
  it('opens a row in a new tab on a modified click, and keeps the plain click for selection', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    render(<Fixture withPaths />);

    fireEvent.click(screen.getByRole('button', { name: 'Two' }), { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/things/two`, '_blank', 'noopener,noreferrer');
    expect(screen.getByText('Detail: One')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Two' }));
    expect(screen.getByText('Detail: Two')).toBeInTheDocument();
    expect(open).toHaveBeenCalledTimes(1);
    open.mockRestore();
  });


  it('defines the canonical separated gradient surface for right-pane headers', () => {
    const rule = collectionShellCss.match(/\.collection-detail-header\s*\{([^}]*)\}/)?.[1] ?? '';

    expect(rule).toContain('border-bottom: 1px solid var(--kr-border-light)');
    expect(rule).toContain('linear-gradient(135deg');
    expect(rule).toContain('var(--kr-accent) 7%');
    expect(rule).toContain('var(--kr-bg-card)');
  });

  it('supports the shared keyboard, multi-selection, persistence, and Escape contract', async () => {
    const ariaLabel = 'Test collection';
    render(<Fixture ariaLabel={ariaLabel} persistentFavorites />);

    const sidebar = screen.getByRole('complementary', { name: ariaLabel });
    fireEvent.keyDown(sidebar, { key: '/' });
    expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveFocus();
    fireEvent.keyDown(sidebar, { key: 'ArrowDown' });
    expect(screen.getByRole('button', { name: 'One' })).toHaveFocus();

    fireEvent.click(screen.getByRole('button', { name: 'Favorites · One' }));
    expect(savePin).toHaveBeenCalledWith('one', true);
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    expect(screen.queryByRole('button', { name: 'Two' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'collection.clearFilters' }));
    expect(screen.getByRole('button', { name: 'Two' })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();

    const trigger = screen.getByRole('button', { name: 'More actions' });
    fireEvent.click(trigger);
    expect(screen.getByRole('menu', { name: 'More actions' })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('keeps its « … » menu and its filters above the window\'s bottom, scrolling inside (KT-2394)', () => {
    // 568×320: both open 147px down, under the drawer's one row.
    const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({ top: 147, bottom: 181, left: 0, right: 240, width: 240, height: 34, x: 0, y: 147, toJSON: () => ({}) });
    const height = Object.getOwnPropertyDescriptor(window, 'innerHeight');
    Object.defineProperty(window, 'innerHeight', { configurable: true, value: 320 });
    try {
      render(<Fixture />);
      fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
      expect(screen.getByRole('menu', { name: 'More actions' }).style.maxHeight).toBe('165px');
      fireEvent.keyDown(window, { key: 'Escape' });
      fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
      expect(screen.getByRole('dialog', { name: 'collection.filters' }).style.maxHeight).toBe('165px');
      expect(collectionShellCss).toMatch(/\.collection-shell-menu, \.collection-shell-filter-panel \{ overflow-y: auto; overscroll-behavior: contain; \}/);
    } finally {
      if (height) Object.defineProperty(window, 'innerHeight', height);
      rect.mockRestore();
    }
  });

  it('filters, favorites, and renders the shared empty state', () => {
    render(<Fixture />);
    expect(screen.getByRole('list')).toBeInTheDocument();
    expect(screen.getAllByRole('listitem')).toHaveLength(2);
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    expect(screen.getByRole('button', { name: 'One' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Two' })).toBeNull();
    fireEvent.change(screen.getByRole('searchbox', { name: 'Search' }), { target: { value: 'none' } });
    expect(screen.getByText('Nothing found')).toBeInTheDocument();
    // The search and the filters each have their own way out.
    fireEvent.click(screen.getByRole('button', { name: 'ui.searchField.clear' }));
    expect(screen.getByRole('button', { name: 'One' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'collection.clearFilters' }));
    expect(screen.getByRole('button', { name: 'Two' })).toBeInTheDocument();
    // A declared toggle filter: only the archived row.
    fireEvent.click(screen.getByRole('switch', { name: 'Archived' }));
    expect(screen.queryByRole('button', { name: 'One' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Two' })).toBeInTheDocument();
  });

  it('offers Select as a toggle of the "…" menu and restores menu-trigger focus after Escape', async () => {
    render(<Fixture />);
    expect(screen.queryByRole('checkbox')).toBeNull();
    const trigger = screen.getByRole('button', { name: 'More actions' });
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-haspopup', 'menu');
    const select = screen.getByRole('menuitemcheckbox', { name: 'collection.select' });
    expect(select).toHaveAttribute('aria-checked', 'false');
    await waitFor(() => expect(select).toHaveFocus());
    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(trigger).toHaveFocus());
  });

  it('renders the canonical title row, enters bulk mode from the ellipsis, and collapses on desktop', async () => {
    function HeaderFixture() {
      const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
      const [sidebarOpen, setSidebarOpen] = useState(true);
      const [result, setResult] = useState('');
      return <>
        <output>{result}</output>
        <CollectionShell<Item> empty={EMPTY}
          ariaLabel="Managed collection" title="Projects" titleCount={items.length}
          items={items} getId={item => item.id} getLabel={item => item.name}
          persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
          selectedId="one" onSelect={() => {}} selectedIds={selectedIds} onSelectedIdsChange={setSelectedIds}
          actions={[{ id: 'delete', label: 'Delete selection', icon: <Trash2 />, onSelect: selected => setResult(selected.map(item => item.id).join(',')) }]}
          sidebarOpen={sidebarOpen} onSidebarOpenChange={setSidebarOpen}
          labels={labels}
          slots={{ renderDetail: () => null }}
        />
      </>;
    }
    render(<HeaderFixture />);
    expect(screen.getByText('Projects')).toHaveTextContent('Projects · 2');
    chooseSelect();
    fireEvent.click(screen.getByRole('checkbox', { name: 'One selected' }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'Two selected' }));
    expect(within(screen.getByRole('group', { name: 'collection.selection.label' })).getByRole('status')).toHaveTextContent('collection.selectedCount:2');
    fireEvent.click(screen.getByRole('button', { name: 'Delete selection' }));
    await waitFor(() => expect(screen.getByText('one,two', { selector: 'output' })).toBeInTheDocument());
    expect(screen.queryByRole('checkbox')).toBeNull();
    const collapse = screen.getByRole('button', { name: 'Close collection' });
    expect(collapse).toHaveClass('collection-shell-collapse-button');
    fireEvent.click(collapse);
    expect(screen.queryByRole('complementary', { name: 'Managed collection' })).toBeNull();
    const rail = screen.getByRole('button', { name: 'Open collection' });
    expect(rail).toHaveClass('collection-shell-sidebar-rail');
    await waitFor(() => expect(rail).toHaveFocus());
    fireEvent.click(rail);
    expect(screen.getByRole('complementary', { name: 'Managed collection' })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Close collection' })).toHaveFocus());
  });

  it('folds to its rail while a side panel is widened, can be shown anyway, and comes back when it narrows', () => {
    function WidePanel({ wide }: { wide: boolean }) {
      useWidePanel('test-panel', wide);
      return null;
    }
    const { rerender } = render(<><Fixture /><WidePanel wide={false} /></>);
    expect(screen.getByRole('complementary', { name: 'Test collection' })).toBeInTheDocument();

    rerender(<><Fixture /><WidePanel wide /></>);
    expect(screen.queryByRole('complementary', { name: 'Test collection' })).toBeNull();
    expect(screen.getByText('Detail: One')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Open collection' }));
    expect(screen.getByRole('complementary', { name: 'Test collection' })).toBeInTheDocument();

    rerender(<><Fixture /><WidePanel wide={false} /></>);
    rerender(<><Fixture /><WidePanel wide /></>);
    expect(screen.queryByRole('complementary', { name: 'Test collection' })).toBeNull();
    rerender(<><Fixture /><WidePanel wide={false} /></>);
    expect(screen.getByRole('complementary', { name: 'Test collection' })).toBeInTheDocument();
  });

  it('keeps its scrolled content inside the list: a hidden label far down never stretches the page', () => {
    for (const scroller of ['collection-shell-list', 'collection-shell-sections']) {
      const rule = [...collectionShellCss.matchAll(new RegExp(`\\.${scroller}\\s*\\{([^}]*)\\}`, 'g'))]
        .map(match => match[1]).find(body => /overflow-y:\s*auto/.test(body)) ?? '';
      expect(rule, scroller).toMatch(/position:\s*relative/);
    }
  });

  it('keeps the list beside a widened panel on a phone, where panels cover the screen', () => {
    function WidePanel() {
      useWidePanel('test-panel', true);
      return null;
    }
    render(<><Fixture mobile /><WidePanel /></>);
    expect(screen.getByRole('complementary', { name: 'Test collection' })).toBeInTheDocument();
  });

  it('draws every list bar as the page actions, then "…", then the collapse control (KT-1866)', () => {
    const { container } = render(<CollectionShell<Item> empty={EMPTY}
      ariaLabel="Ordered collection" title="Projects" items={items} getId={item => item.id} getLabel={item => item.name}
      persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
      selectedId={null} onSelect={() => {}} selectedIds={new Set()} onSelectedIdsChange={() => {}} actions={[archiveAction]}
      headerActions={<button type="button" aria-label="Create">+</button>}
      onSidebarOpenChange={() => {}}
      labels={labels}
      slots={{ renderDetail: () => null }}
    />);
    const bar = container.querySelector('.collection-shell-title-actions') as HTMLElement;
    expect(Array.from(bar.querySelectorAll('button'), button => button.getAttribute('aria-label')))
      .toEqual(['Create', 'More actions', 'Close collection']);
  });

  it('uses the same full-height rail when the caller composes the detail beside a sidebar-only shell', async () => {
    function SidebarOnlyFixture() {
      const [sidebarOpen, setSidebarOpen] = useState(true);
      return <div className="host-layout">
        <CollectionShell<Item> empty={EMPTY}
          sidebarOnly
          ariaLabel="Sidebar-only collection"
          title="Pages"
          items={items}
          getId={item => item.id}
          getLabel={item => item.name}
          persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
          selectedId="one"
          onSelect={() => {}}
          sidebarOpen={sidebarOpen}
          onSidebarOpenChange={setSidebarOpen}
          labels={labels}
          slots={{ renderDetail: () => null }}
        />
        <main>External detail</main>
      </div>;
    }

    render(<SidebarOnlyFixture />);
    fireEvent.click(screen.getByRole('button', { name: 'Close collection' }));
    expect(screen.queryByRole('complementary', { name: 'Sidebar-only collection' })).toBeNull();
    const rail = screen.getByRole('button', { name: 'Open collection' });
    expect(rail).toHaveClass('collection-shell-sidebar-rail');
    await waitFor(() => expect(rail).toHaveFocus());
    fireEvent.click(rail);
    expect(screen.getByRole('complementary', { name: 'Sidebar-only collection' })).toBeInTheDocument();
  });

  it('removes deleted ids from an active bulk selection after the list refreshes', () => {
    function RefreshingFixture() {
      const [currentItems, setCurrentItems] = useState(items);
      const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set(['one', 'two', 'deleted']));
      return <>
        <button type="button" onClick={() => setCurrentItems([items[0]])}>Refresh</button>
        <output>{[...selectedIds].sort().join(',')}</output>
        <CollectionShell<Item> empty={EMPTY}
          ariaLabel="Refreshing collection" title="Things" items={currentItems} getId={item => item.id} getLabel={item => item.name}
          persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
          selectedId={null} onSelect={() => {}} selectedIds={selectedIds} onSelectedIdsChange={setSelectedIds} labels={labels}
          slots={{ renderDetail: () => null }}
        />
      </>;
    }
    render(<RefreshingFixture />);
    expect(screen.getByText('one,two')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(screen.getByText('one', { selector: 'output' })).toBeInTheDocument();
  });

  it('restores menu-trigger focus after a menu action or outside pointer dismissal', async () => {
    const refresh = vi.fn();
    render(<CollectionShell<Item> empty={EMPTY}
      ariaLabel="Menu collection" title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
      persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
      selectedId="one" onSelect={() => {}}
      menuActions={[{ id: 'refresh', label: 'Refresh', onSelect: refresh }]}
      labels={labels} slots={{ renderDetail: () => null }}
    />);
    const trigger = screen.getByRole('button', { name: 'More actions' });
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-controls');
    fireEvent.click(screen.getByRole('menuitem', { name: 'Refresh' }));
    expect(refresh).toHaveBeenCalledOnce();
    expect(screen.queryByRole('menu')).toBeNull();

    fireEvent.click(trigger);
    fireEvent.pointerDown(document.body);
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.queryByRole('menuitem', { name: 'Refresh' })).toBeNull();
  });

  it('moves through enabled "…" menu items with Arrow keys, Home, and End', async () => {
    render(<CollectionShell<Item> empty={EMPTY}
      ariaLabel="Menu collection" title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
      persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
      selectedId="one" onSelect={() => {}}
      menuActions={[
        { id: 'first', label: 'First action', onSelect: () => {} },
        { id: 'disabled', label: 'Disabled action', disabled: true, onSelect: () => {} },
        { id: 'last', label: 'Last action', onSelect: () => {} },
      ]}
      labels={labels} slots={{ renderDetail: () => null }}
    />);
    fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
    const menu = screen.getByRole('menu', { name: 'More actions' });
    expect(screen.getByRole('menuitem', { name: 'First action' })).toHaveFocus();
    fireEvent.keyDown(menu, { key: 'End' });
    expect(screen.getByRole('menuitem', { name: 'Last action' })).toHaveFocus();
    fireEvent.keyDown(menu, { key: 'ArrowDown' });
    expect(screen.getByRole('menuitem', { name: 'First action' })).toHaveFocus();
    fireEvent.keyDown(menu, { key: 'Home' });
    expect(screen.getByRole('menuitem', { name: 'First action' })).toHaveFocus();
  });

  it('supports the shared slash and arrow-key sidebar shortcuts', () => {
    render(<Fixture />);
    const sidebar = screen.getByRole('complementary', { name: 'Test collection' });
    fireEvent.keyDown(sidebar, { key: '/' });
    expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveFocus();
    fireEvent.keyDown(sidebar, { key: 'ArrowDown' });
    expect(screen.getByRole('button', { name: 'One' })).toHaveFocus();
    fireEvent.keyDown(sidebar, { key: 'ArrowDown' });
    expect(screen.getByRole('button', { name: 'Two' })).toHaveFocus();
  });

  it('draws the design-system search field with its inline clear and the compact actions', () => {
    function SearchFixture() {
      const [query, setQuery] = useState('draft');
      return <CollectionShell<Item> empty={EMPTY}
        ariaLabel="Search collection" title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
        persistence={{ query, onQueryChange: setQuery, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
        selectedId={null} onSelect={() => {}} labels={labels}
        slots={{
          sidebarHeaderEnd: <button type="button" className="collection-shell-search-action">Filters</button>,
          renderDetail: () => null,
        }}
      />;
    }
    render(<SearchFixture />);
    const search = screen.getByRole('searchbox', { name: 'Search' });
    expect(search).toHaveClass('ui-search-field-input');
    expect(search.closest('.ui-search-field')).toHaveClass('collection-shell-search');
    expect(search).toHaveAttribute('aria-keyshortcuts', '/');
    expect(search.closest('.collection-shell-header')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Filters' }).parentElement).toHaveClass('collection-shell-search-actions');
    fireEvent.click(screen.getByRole('button', { name: 'ui.searchField.clear' }));
    expect(search).toHaveValue('');
    expect(screen.queryByRole('button', { name: 'ui.searchField.clear' })).toBeNull();
  });

  it('closes the mobile sidebar after selecting an item and restores focus to its opener', async () => {
    render(<Fixture mobile />);
    fireEvent.click(screen.getByRole('button', { name: 'Two' }));
    expect(screen.queryByRole('complementary', { name: 'Test collection' })).toBeNull();
    const opener = screen.getByRole('button', { name: 'Open collection' });
    await waitFor(() => expect(opener).toHaveFocus());
    fireEvent.click(opener);
    expect(screen.getByRole('complementary', { name: 'Test collection' })).toBeInTheDocument();
  });

  it('lets an open action menu consume Escape before closing the mobile sidebar', async () => {
    render(<Fixture mobile />);
    const trigger = screen.getByRole('button', { name: 'More actions' });
    fireEvent.click(trigger);

    expect(screen.getByRole('menu', { name: 'More actions' })).toBeInTheDocument();
    fireEvent.keyDown(window, { key: 'Escape' });

    await waitFor(() => expect(trigger).toHaveFocus());
    expect(screen.queryByRole('menu', { name: 'More actions' })).toBeNull();
    expect(screen.getByRole('complementary', { name: 'Test collection' })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: 'Escape' });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Open collection' })).toHaveFocus());
  });

  it('closes an open mobile sidebar on Escape and restores focus to its opener', async () => {
    render(<Fixture mobile />);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('complementary', { name: 'Test collection' })).toBeNull();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Open collection' })).toHaveFocus());
  });

  it('keeps explicit accent focus indicators for the search and every shared button control', () => {
    expect(collectionShellCss).toMatch(/\.collection-shell\s*\{[^}]*position:\s*relative/);
    expect(collectionShellCss).toMatch(/\.collection-shell-titlebar \.collection-shell-icon\s*\{[^}]*border:\s*1px solid var\(--kr-border\)/);
    // KT-1899 — the list's "+" takes its fill from Button's primary variant only.
    expect(collectionShellCss).not.toMatch(/\.collection-shell-(create|primary-action)[^{]*\{[^}]*background/);
    expect(collectionShellCss).toMatch(/\.collection-shell-header\s*\{[^}]*padding:\s*10px 12px 8px[^}]*background:\s*var\(--kr-bg-surface\)/);
    // KT-1894 — the field is the design system's SearchField: the shell only sizes it.
    expect(collectionShellCss).toMatch(/\.collection-shell-search\s*\{\s*flex:\s*1;\s*\}/);
    expect(collectionShellCss).not.toMatch(/\.collection-shell-search[\s:,.{][^}]*(border|background|outline)/);
    expect(collectionShellCss).toMatch(/\.collection-shell-filter-chip-remove:focus-visible\s*\{[^}]*outline:\s*2px solid var\(--kr-accent\)/);
    expect(collectionShellCss).toMatch(/\.collection-shell-clear:focus-visible[^{]*\{[^}]*outline:\s*2px solid var\(--kr-accent\)/);
    expect(collectionShellCss).toMatch(/\.collection-shell-open:focus-visible[^{]*\{[^}]*outline:\s*2px solid var\(--kr-accent\)/);
    expect(collectionShellCss).toMatch(/\.collection-shell-collapse-button:focus-visible\s*\{[^}]*outline:\s*2px solid var\(--kr-accent\)/);
    expect(collectionShellCss).toMatch(/\.collection-shell-sidebar-rail:focus-visible\s*\{[^}]*outline:\s*2px solid var\(--kr-accent\)/);
  });

  it('draws its rows from data, with the footer slot, and skips folded rows in keyboard navigation (KT-1893)', () => {
    function SectionFixture() {
      const [query, setQuery] = useState('');
      const [favoritesOnly, setFavoritesOnly] = useState(false);
      const [selectedId, setSelectedId] = useState<string | null>('one');
      return <CollectionShell<Item> empty={EMPTY}
        ariaLabel="Sectioned collection" title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
        persistence={{ query, onQueryChange: setQuery, favoritesOnly, onFavoritesOnlyChange: setFavoritesOnly, collapsedSections: new Set(['folded']) }}
        selectedId={selectedId} onSelect={setSelectedId} labels={labels}
        sections={({ visibleItems }) => [
          { id: 'open', label: 'Open', items: visibleItems.slice(0, 1) },
          { id: 'folded', label: 'Folded', items: visibleItems.slice(1) },
        ]}
        slots={{ renderDetail: item => <p>Detail: {item?.name ?? 'none'}</p>, sidebarFooter: <div>Custom footer</div> }}
      />;
    }
    render(<SectionFixture />);
    expect(screen.getByText('Custom footer')).toBeInTheDocument();
    const one = screen.getByRole('button', { name: 'One' });
    expect(one).toHaveAttribute('aria-current', 'true');
    expect(screen.queryByRole('button', { name: 'Two' })).toBeNull();
    const sidebar = screen.getByRole('complementary', { name: 'Sectioned collection' });
    fireEvent.keyDown(sidebar, { key: 'End' });
    expect(one).toHaveFocus();
  });

  it('can retain a page-wide slash shortcut when requested', () => {
    function GlobalShortcutFixture() {
      const [query, setQuery] = useState('');
      const [favoritesOnly, setFavoritesOnly] = useState(false);
      return <CollectionShell<Item> empty={EMPTY}
        ariaLabel="Global shortcut collection" title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
        persistence={{ query, onQueryChange: setQuery, favoritesOnly, onFavoritesOnlyChange: setFavoritesOnly }}
        selectedId={null} onSelect={() => {}} globalSearchShortcut labels={labels}
        slots={{ renderDetail: () => null }}
      />;
    }
    render(<GlobalShortcutFixture />);
    fireEvent.keyDown(window, { key: '/' });
    expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveFocus();
  });

  describe('one selection mode (KT-1895)', () => {
    type Run = (items: Item[]) => void | Promise<void>;
    const five: Item[] = ['a', 'b', 'c', 'd', 'e'].map(id => ({ id, name: `Item ${id.toUpperCase()}`, favorite: false }));
    function SelectionFixture({ onDelete = () => {}, onArchive = () => {} }: { onDelete?: Run; onArchive?: Run }) {
      const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
      return <CollectionShell<Item> empty={EMPTY}
        ariaLabel="Selectable" title="Things" items={five} getId={item => item.id} getLabel={item => item.name}
        persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
        selectedId={null} onSelect={() => {}} selectedIds={selectedIds} onSelectedIdsChange={setSelectedIds}
        actions={[
          {
            id: 'mosaic', label: 'Mosaic', icon: <Archive />,
            disabled: selected => selected.length < 2, disabledTitle: () => 'Pick at least two',
            choices: () => [{ id: 'auto', label: 'Auto layout', onSelect: () => {} }],
          },
          { id: 'archive', label: 'Archive', icon: <Archive />, onSelect: onArchive, confirm: selected => ({ title: `Archive ${selected.length}?`, confirmLabel: `Archive ${selected.length}` }) },
          { id: 'delete', label: 'Delete', icon: <Trash2 />, danger: true, onSelect: onDelete, confirm: selected => ({ title: `Delete ${selected.length}?`, confirmLabel: `Delete ${selected.length}`, message: 'For good.' }) },
        ]}
        labels={labels} slots={{ renderDetail: () => null }}
      />;
    }
    const box = (name: string) => screen.getByRole('checkbox', { name: `${name} selected` });

    it('enters from "…" > Select on the first box, and Escape or Cancel leaves on the "…" button', async () => {
      render(<SelectionFixture />);
      const trigger = screen.getByRole('button', { name: 'More actions' });
      chooseSelect();
      await waitFor(() => expect(box('Item A')).toHaveFocus());
      const bar = screen.getByRole('group', { name: 'collection.selection.label' });
      expect(within(bar).getByRole('status')).toHaveTextContent('collection.selectedCount:0');
      fireEvent.click(box('Item B'));
      expect(within(bar).getByRole('status')).toHaveTextContent('collection.selectedCount:1');

      fireEvent.keyDown(box('Item B'), { key: 'Escape' });
      expect(screen.queryByRole('checkbox')).toBeNull();
      expect(screen.queryByRole('group', { name: 'collection.selection.label' })).toBeNull();
      await waitFor(() => expect(trigger).toHaveFocus());

      chooseSelect();
      expect(box('Item B')).not.toBeChecked();
      fireEvent.click(screen.getByRole('button', { name: 'collection.selection.cancel' }));
      expect(screen.queryByRole('checkbox')).toBeNull();
      await waitFor(() => expect(trigger).toHaveFocus());

      // The menu entry is a toggle: checked while selecting, and it leaves too.
      chooseSelect();
      fireEvent.click(trigger);
      expect(screen.getByRole('menuitemcheckbox', { name: 'collection.select' })).toHaveAttribute('aria-checked', 'true');
      fireEvent.click(screen.getByRole('menuitemcheckbox', { name: 'collection.select' }));
      expect(screen.queryByRole('checkbox')).toBeNull();
    });

    it('selects a range with Shift+click, on a box or a row', () => {
      render(<SelectionFixture />);
      chooseSelect();
      fireEvent.click(box('Item B'));
      fireEvent.click(box('Item D'), { shiftKey: true });
      expect(['Item A', 'Item B', 'Item C', 'Item D', 'Item E'].map(name => (box(name) as HTMLInputElement).checked))
        .toEqual([false, true, true, true, false]);
      // A plain click on a row toggles it; Shift on a row extends from it.
      fireEvent.click(screen.getByRole('button', { name: 'Item A' }));
      expect(box('Item A')).toBeChecked();
      fireEvent.click(screen.getByRole('button', { name: 'Item E' }), { shiftKey: true });
      expect(['Item A', 'Item B', 'Item C', 'Item D', 'Item E'].map(name => (box(name) as HTMLInputElement).checked))
        .toEqual([true, true, true, true, true]);
    });

    it('asks a destructive action in a ConfirmDialog naming the count and the first titles', async () => {
      const onDelete = vi.fn();
      render(<SelectionFixture onDelete={onDelete} />);
      chooseSelect();
      for (const name of ['Item A', 'Item B', 'Item C', 'Item D', 'Item E']) fireEvent.click(box(name));
      fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
      const dialog = screen.getByRole('alertdialog', { name: 'Delete 5?' });
      expect(dialog).toHaveAccessibleDescription(
        'collection.confirm.itemName:Item A, collection.confirm.itemName:Item B, collection.confirm.itemName:Item C, and collection.confirm.more:2\nFor good.',
      );
      expect(onDelete).not.toHaveBeenCalled();
      // Cancel: nothing runs, the selection stays.
      fireEvent.click(within(dialog).getByRole('button', { name: 'ui.confirm.cancel' }));
      expect(screen.queryByRole('alertdialog')).toBeNull();
      expect(box('Item E')).toBeChecked();

      fireEvent.click(screen.getByRole('button', { name: 'Delete' }));
      const confirm = within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Delete 5' });
      act(() => { confirm.click(); confirm.click(); });
      await waitFor(() => expect(onDelete).toHaveBeenCalledWith(five));
      expect(onDelete).toHaveBeenCalledOnce();
      await waitFor(() => expect(screen.queryByRole('checkbox')).toBeNull());
    });

    it('confirms an archive too, and keeps the selection when the action fails', async () => {
      const onArchive = vi.fn().mockRejectedValue(new Error('refused'));
      render(<SelectionFixture onArchive={onArchive} />);
      chooseSelect();
      fireEvent.click(box('Item A'));
      fireEvent.click(screen.getByRole('button', { name: 'Archive' }));
      const dialog = screen.getByRole('alertdialog', { name: 'Archive 1?' });
      expect(dialog).toHaveAccessibleDescription('collection.confirm.itemName:Item A');
      fireEvent.click(within(dialog).getByRole('button', { name: 'Archive 1' }));
      await waitFor(() => expect(onArchive).toHaveBeenCalledOnce());
      await waitFor(() => expect(screen.getByRole('button', { name: 'Archive' })).not.toHaveAttribute('aria-disabled'));
      expect(box('Item A')).toBeChecked();
    });

    it('keeps a disabled action focusable with its reason, and draws choices as a menu', () => {
      render(<SelectionFixture />);
      chooseSelect();
      const mosaic = screen.getByRole('button', { name: 'Mosaic' });
      expect(mosaic).toHaveAttribute('aria-disabled', 'true');
      fireEvent.mouseEnter(mosaic.parentElement!);
      expect(screen.getByRole('tooltip')).toHaveTextContent('Pick at least two');
      fireEvent.click(box('Item A'));
      fireEvent.click(box('Item B'));
      const menuTrigger = screen.getByRole('button', { name: 'Mosaic' });
      expect(menuTrigger).toHaveAttribute('aria-haspopup', 'menu');
      fireEvent.click(menuTrigger);
      expect(screen.getByRole('menuitem', { name: 'Auto layout' })).toBeInTheDocument();
    });
  });
});

// KT-1897 — the shell draws the three empty cases with EmptyState, each with its action.
describe('CollectionShell — empty states (KT-1897)', () => {
  function EmptyFixture({ list = items, initialSelected = null, loadState, onRetryLoad, onCreate = () => {}, onClear }: {
    list?: Item[]; initialSelected?: string | null; loadState?: 'loading' | 'failed'; onRetryLoad?: () => void; onCreate?: () => void; onClear?: () => void;
  }) {
    const [query, setQuery] = useState('');
    const [favoritesOnly, setFavoritesOnly] = useState(false);
    const [selectedId, setSelectedId] = useState<string | null>(initialSelected);
    return <CollectionShell<Item>
      ariaLabel="Things" title="Things" items={list} getId={item => item.id} getLabel={item => item.name}
      isFavorite={item => item.favorite}
      persistence={{ query, onQueryChange: setQuery, favoritesOnly, onFavoritesOnlyChange: setFavoritesOnly }}
      selectedId={selectedId} onSelect={setSelectedId} labels={labels}
      createAction={{ label: 'New thing', onSelect: onCreate }}
      loadState={loadState}
      onRetryLoad={onRetryLoad}
      empty={{
        firstUse: { title: 'No thing yet', description: 'A thing holds things.' },
        noResult: { title: 'No thing matches', ...(onClear ? { onClear } : {}) },
        nothingSelected: { title: 'No thing open', description: 'Open one, or add one.' },
      }}
      slots={{ renderDetail: item => item ? <p>Detail: {item.name}</p> : <p>Overview</p> }}
    />;
  }
  const sidebar = () => screen.getByRole('complementary', { name: 'Things' });
  const detail = () => document.querySelector('.collection-shell-detail') as HTMLElement;

  it('offers the create action on an empty store, the detail\'s being the one solid button', () => {
    const onCreate = vi.fn();
    render(<EmptyFixture list={[]} onCreate={onCreate} />);
    const first = within(sidebar()).getByText('No thing yet').closest('.ui-empty-state') as HTMLElement;
    expect(first).toHaveAttribute('data-kind', 'firstUse');
    expect(first).toHaveTextContent('A thing holds things.');
    const listCreate = within(first).getByRole('button', { name: 'New thing' });
    expect(listCreate).toHaveAttribute('data-variant', 'neutral');
    fireEvent.click(listCreate);
    expect(onCreate).toHaveBeenCalledTimes(1);
    expect(within(detail()).getByText('No thing open').closest('.ui-empty-state')).toHaveAttribute('data-kind', 'nothingSelected');
    fireEvent.click(expectOnePrimary('New thing'));
    expect(onCreate).toHaveBeenCalledTimes(2);
  });

  it('clears the search and the filters from a query with no match, then gives the focus to the search', () => {
    const onClear = vi.fn();
    render(<EmptyFixture onClear={onClear} />);
    fireEvent.click(screen.getByRole('button', { name: 'collection.filters' }));
    fireEvent.click(screen.getByRole('switch', { name: 'collection.favoritesOnly' }));
    const search = screen.getByRole('searchbox', { name: 'Search' });
    fireEvent.change(search, { target: { value: 'zzz' } });
    const none = within(sidebar()).getByText('No thing matches').closest('.ui-empty-state') as HTMLElement;
    expect(none).toHaveAttribute('data-kind', 'noResult');
    // A store with items never reads as a first use.
    expect(screen.queryByText('No thing yet')).toBeNull();
    fireEvent.click(within(none).getByRole('button', { name: 'collection.clearFilters' }));
    expect(search).toHaveValue('');
    expect(search).toHaveFocus();
    expect(onClear).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('button', { name: 'One' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Two' })).toBeInTheDocument();
    expect(document.querySelector('.ui-empty-state[data-kind="noResult"]')).toBeNull();
  });

  it('shows the nothing-selected state with the create action above the page\'s own detail, and leaves it once a row opens', () => {
    const onCreate = vi.fn();
    render(<EmptyFixture onCreate={onCreate} />);
    const state = within(detail()).getByText('No thing open').closest('.ui-empty-state') as HTMLElement;
    expect(state).toHaveTextContent('Open one, or add one.');
    // The page's own content for no selection (an overview) still follows it.
    expect(state.nextElementSibling).toHaveTextContent('Overview');
    fireEvent.click(expectOnePrimary('New thing'));
    expect(onCreate).toHaveBeenCalledTimes(1);
    expect(within(sidebar()).getByRole('button', { name: 'New thing' })).toHaveAttribute('data-variant', 'neutral');
    fireEvent.click(screen.getByRole('button', { name: 'One' }));
    expect(screen.queryByText('No thing open')).toBeNull();
    expect(screen.getByText('Detail: One')).toBeInTheDocument();
  });

  it('shows a loader while loading and no empty state once the load failed', () => {
    const { rerender } = render(<EmptyFixture list={[]} loadState="loading" />);
    expect(within(sidebar()).getByText('common.loading')).toBeInTheDocument();
    expect(document.querySelector('.ui-empty-state')).toBeNull();
    expect(within(detail()).getByText('Overview')).toBeInTheDocument();
    const onRetryLoad = vi.fn();
    rerender(<EmptyFixture list={[]} loadState="failed" onRetryLoad={onRetryLoad} />);
    expect(screen.queryByText('common.loading')).toBeNull();
    expect(document.querySelector('.ui-empty-state')).toBeNull();
    expect(within(sidebar()).getByRole('alert')).toHaveTextContent('common.loadFailed.title');
    fireEvent.click(within(sidebar()).getByRole('button', { name: 'disc.loadRetry' }));
    expect(onRetryLoad).toHaveBeenCalledTimes(1);
  });
});

// KT-2320 — the shell as the pages hold it: on a phone the list is a drawer
// over the item, so an address that names one opens on it.
describe('CollectionShell — a phone opens on the item an address names', () => {
  function RoutedFixture({ selectedId, sidebarOnly = false }: { selectedId: string | null; sidebarOnly?: boolean }) {
    const [sidebarOpen, setSidebarOpen] = useCollectionSidebarOpen(true, selectedId);
    return <CollectionShell<Item> empty={EMPTY} sidebarOnly={sidebarOnly}
      ariaLabel="Routed collection" title="Things" items={items} getId={item => item.id} getLabel={item => item.name}
      persistence={{ query: '', onQueryChange: () => {}, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
      selectedId={selectedId} onSelect={() => {}}
      isMobile sidebarOpen={sidebarOpen} onSidebarOpenChange={setSidebarOpen} labels={labels}
      slots={{ renderDetail: item => <p>Detail: {item?.name ?? 'none'}</p> }}
    />;
  }
  const list = () => screen.queryByRole('complementary', { name: 'Routed collection' });

  it('opens a deep link on its item, the list closed behind the opener', () => {
    render(<RoutedFixture selectedId="two" />);
    expect(list()).toBeNull();
    expect(screen.getByText('Detail: Two')).toBeInTheDocument();
    const opener = screen.getByRole('button', { name: 'Open collection' });
    expect(opener).toHaveClass('collection-shell-open');
    fireEvent.click(opener);
    expect(list()).toBeInTheDocument();
  });

  it('opens the bare address on the list, the only way to pick an item on a phone', () => {
    render(<RoutedFixture selectedId={null} />);
    expect(list()).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Open collection' })).toBeNull();
  });

  it('closes the open list when a link or Back names another item', () => {
    const view = render(<RoutedFixture selectedId="one" />);
    fireEvent.click(screen.getByRole('button', { name: 'Open collection' }));
    view.rerender(<RoutedFixture selectedId="one" />);
    expect(list()).toBeInTheDocument();

    view.rerender(<RoutedFixture selectedId="two" />);
    expect(list()).toBeNull();
    expect(screen.getByText('Detail: Two')).toBeInTheDocument();
  });

  it('gives a sidebar-only page the same opener on a phone, not the desktop rail', () => {
    render(<RoutedFixture selectedId="one" sidebarOnly />);
    expect(list()).toBeNull();
    const opener = screen.getByRole('button', { name: 'Open collection' });
    expect(opener).toHaveClass('collection-shell-open');
    expect(opener).toHaveAttribute('data-sidebar-only', 'true');
    expect(opener).not.toHaveClass('collection-shell-sidebar-rail');
    fireEvent.click(opener);
    expect(list()).toBeInTheDocument();
  });
});

// Owner feedback 2026-12-05: Automation's list was 20 px narrower than the
// others, each page having its own width. The shell now owns the one width.
describe('CollectionShell — one list width on every collection page', () => {
  const pageCss = (name: string) => readFileSync(resolve(process.cwd(), `src/pages/${name}`), 'utf8');

  it('sets the list width once, in the shell', () => {
    expect(collectionShellCss).toMatch(/\.collection-shell-sidebar \{ width: var\(--kr-collection-list-w\); min-width: var\(--kr-collection-list-w-min\); max-width: var\(--kr-collection-list-w-max\);/);
  });

  it('lets no collection page set its own list width', () => {
    const sidebarRule = /(?:disc-sidebar|automation-sidebar|live-pages-list)\s*\{[^}]*\bwidth:\s*\d+px/;
    for (const file of ['DiscussionsPage.css', 'WorkflowsPage.css', 'PagesPage.css']) {
      // The phone drawer is the one exception: it takes the full width.
      const desktop = pageCss(file).split('@media')[0];
      expect(desktop, file).not.toMatch(sidebarRule);
    }
  });
});
