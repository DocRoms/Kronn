import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { Check, ChevronLeft, ChevronRight, Filter, ListChecks, Loader2, Menu, MoreHorizontal, Plus, X } from 'lucide-react';
import { CollectionRow, type CollectionRowBinding, type CollectionRowModel } from './CollectionRow';
import { CollectionSectionView, type CollectionSection } from './CollectionSection';
import { Field } from './ui/Field';
import { IconButton } from './ui/IconButton';
import { SearchField } from './ui/SearchField';
import { Select } from './ui/Select';
import { Switch } from './ui/Switch';
import { useT } from '../lib/I18nContext';
import './CollectionShell.css';

export type CollectionItemId = string;

export interface CollectionFilterOption {
  value: string;
  label: string;
  /** How many rows this choice would show, after the label. */
  count?: number;
}

/** KT-1894 — one filter of a list, drawn in the Filter popover and, while it
 *  is set, as a removable chip. With `options` it is a choice (a select);
 *  without, an on/off switch whose "on" value is `'1'`. */
export interface CollectionFilterGroup<TItem> {
  id: string;
  label: string;
  options?: readonly CollectionFilterOption[];
  /** The value that filters nothing, `''` by default; `anyLabel` names it
   *  as the select's first option. */
  defaultValue?: string;
  anyLabel?: string;
  /** Applied by the shell while the value is not `''`. Without it the page
   *  applies the filter itself (a server query, shared counts). */
  matches?: (item: TItem, value: string) => boolean;
  tourId?: string;
}

/** KT-1894 — one way to order a list, chosen in the "…" menu. The page sorts
 *  its `items` by `persistence.sort`. */
export interface CollectionSortOption {
  value: string;
  label: string;
}

/** State owned by the surface embedding a collection shell. This keeps URL or
 * local-storage persistence out of the shared primitive (`useCollectionView`
 * keeps the filters and the sort across reloads). */
export interface CollectionPersistence {
  query: string;
  onQueryChange: (query: string) => void;
  favoritesOnly: boolean;
  onFavoritesOnlyChange: (favoritesOnly: boolean) => void;
  /** KT-1894 — the value of each filter, by id; absent means its default. */
  filterValues?: Readonly<Record<string, string>>;
  onFilterValueChange?: (filterId: string, value: string) => void;
  sort?: string;
  onSortChange?: (sort: string) => void;
  sortReversed?: boolean;
  onSortReversedChange?: (reversed: boolean) => void;
  /** KT-1892 — ids of the collapsed sections. Without them the shell keeps
   *  the state for the session only. */
  collapsedSections?: ReadonlySet<string>;
  onToggleSection?: (sectionId: string) => void;
}

/** KT-1892 — the `+` of the list bar. */
export interface CollectionCreateAction {
  label: string;
  onSelect: () => void;
  tourId?: string;
  /** KT-1899 — solid only while it is the screen's one primary action
   *  (typically while nothing is open); neutral otherwise. */
  primary?: boolean;
}

/** KT-1892 — a page entry of the bar's "…" menu. */
export interface CollectionMenuAction {
  id: string;
  label: string;
  icon?: React.ReactNode;
  onSelect: () => void;
  disabled?: boolean;
  /** Tooltip, when the label alone does not say enough. */
  hint?: string;
  /** A count shown after the label (unread messages). */
  count?: number;
  /** KT-1893 — a setting of the list, not an action: the entries of one
   *  `group` are drawn under its heading, before "select" ("Sort by"). */
  group?: string;
  /** A setting's state: a `menuitemradio`, or a `menuitemcheckbox` with `toggle`. */
  checked?: boolean;
  toggle?: boolean;
}

/** Context handed to `sections`. */
export interface CollectionSectionsContext<TItem> {
  visibleItems: TItem[];
  /** Bulk selection is on: shortcut sections would list a row twice. */
  selectionMode: boolean;
}

export interface CollectionAction<TItem> {
  id: string;
  label: string;
  icon?: React.ReactNode;
  danger?: boolean;
  /** Absent only for a link action (see `href`) — a plain action always
   *  provides one. */
  onSelect?: (items: TItem[]) => void | Promise<void>;
  disabled?: (items: TItem[]) => boolean;
  /** Renders the action as a real link instead of a button — lets a user
   *  right-click / open-in-new-tab (e.g. a mosaic view). Returning `null`
   *  falls back to a disabled button for the current selection; `onSelect`
   *  is never called for a link action. */
  href?: (items: TItem[]) => string | null;
  /** Tooltip shown while the action is disabled — a different one than
   *  `label` (e.g. "pick at least two"). Falls back to `label`. */
  disabledTitle?: (items: TItem[]) => string;
}

/**
 * Keeps transient bulk selection safe when a collection refreshes or deletes
 * an item for consumers that opt into the selectedIds/onSelectedIdsChange
 * contract, so those consumers cannot send an invisible/deleted item to a
 * bulk action.
 */
function pruneCollectionSelection(
  selectedIds: ReadonlySet<CollectionItemId>,
  availableIds: ReadonlySet<CollectionItemId>,
): Set<CollectionItemId> {
  return new Set([...selectedIds].filter(id => availableIds.has(id)));
}

function sameCollectionSelection(
  left: ReadonlySet<CollectionItemId>,
  right: ReadonlySet<CollectionItemId>,
): boolean {
  return left.size === right.size && [...left].every(id => right.has(id));
}

export interface CollectionShellSlots<TItem> {
  renderDetail: (item: TItem | null) => React.ReactNode;
  renderEmpty?: () => React.ReactNode;
  sidebarHeaderEnd?: React.ReactNode;
  /** Rendered below the list, inside the sidebar (hints, shortcuts…). */
  sidebarFooter?: React.ReactNode;
  /** Extra items in the shared "…" menu, alongside the built-in "select
   *  multiple" one (e.g. "mark all read", "import"). The menu closes itself
   *  on any click inside it (bubbling), so an item only needs its own
   *  `onClick` for its actual action. Arrow keys walk every `menuitem`,
   *  `menuitemradio` and `menuitemcheckbox` button of the menu. */
  moreActionsMenuExtra?: () => React.ReactNode;
  /** Extra custom content in the selection-mode title-actions row, rendered
   *  before the mapped `actions` — for a control that doesn't fit the plain
   *  button/link action shape (e.g. a layout-picker popover). */
  selectionActionsExtra?: (context: { items: TItem[] }) => React.ReactNode;
}

export interface CollectionShellProps<TItem> {
  ariaLabel: string;
  items: TItem[];
  getId: (item: TItem) => CollectionItemId;
  getLabel: (item: TItem) => string;
  /** The address an item opens at: a modified or middle click on its row
   *  opens it in a new tab. */
  getItemPath?: (item: TItem) => string | null;
  /** With it, "Favourites only" is the first filter of the popover. */
  isFavorite?: (item: TItem) => boolean;
  onToggleFavorite?: (item: TItem) => void;
  /** KT-1894 — the list's filters: the only way to declare one. */
  filters?: readonly CollectionFilterGroup<TItem>[];
  /** KT-1894 — the list's sorts, a "Sort by" group of the "…" menu. */
  sorts?: readonly CollectionSortOption[];
  /** A page-applied filter (the filters it applies itself, a scope). */
  itemFilter?: (item: TItem) => boolean;
  /** Set false when the query goes to a server search that already narrows
   * `items` while typing. */
  filterQuery?: boolean;
  /** The text a query is matched in; the label by default. */
  getSearchText?: (item: TItem) => string;
  /** A line under the search field while it holds text (what Enter does). */
  searchHint?: string;
  persistence: CollectionPersistence;
  selectedId: CollectionItemId | null;
  onSelect: (id: CollectionItemId) => void;
  selectedIds?: ReadonlySet<CollectionItemId>;
  onSelectedIdsChange?: (ids: Set<CollectionItemId>) => void;
  actions?: CollectionAction<TItem>[];
  /** Enables the canonical Discussions-style sidebar title row. */
  title?: React.ReactNode;
  titleCount?: number;
  /** KT-1892 — at most one page action, drawn left of `+` ("Detect
   *  repositories", "Test all"). The function form also receives
   *  `enterSelectionMode` (pair with `hideSelectMultipleMenu`). */
  headerActions?: React.ReactNode | ((context: { enterSelectionMode: () => void }) => React.ReactNode);
  /** Suppresses the built-in "…" → "select multiple" menu item — for a
   *  surface whose `headerActions` already exposes its own direct entry
   *  point via `enterSelectionMode`, so multi-select isn't offered twice. */
  hideSelectMultipleMenu?: boolean;
  slots: CollectionShellSlots<TItem>;
  /** KT-1892 — the row the shell draws from data. */
  row?: CollectionRowModel<TItem>;
  /** KT-1892 — the list as sections (favourites, recent, all, page groups),
   *  built from the filtered items. Without it the rows are one flat list. */
  sections?: (context: CollectionSectionsContext<TItem>) => CollectionSection<TItem>[];
  /** KT-1892 — the bar's `+`, right of the page action. */
  createAction?: CollectionCreateAction;
  /** KT-1893 — the `+` button, for a dialog that gives focus back to it on
   *  close. A prop of its own: a ref inside `createAction` would make every
   *  read of that object a ref access during render. */
  createActionRef?: React.Ref<HTMLButtonElement>;
  /** KT-1892 — page entries of the bar's "…" menu, after "select". */
  menuActions?: CollectionMenuAction[];
  /** KT-1894 — `data-tour-id` of the Filter button. */
  filterTourId?: string;
  /** KT-1894 — results of a search the page runs itself (Discussions'
   *  message search), drawn as the list's first section. */
  searchResults?: React.ReactNode;
  isMobile?: boolean;
  /** For surfaces whose detail pane is already composed by the caller. */
  sidebarOnly?: boolean;
  /** Domain CSS hook for a sidebar that keeps pre-existing visual treatment. */
  sidebarClassName?: string;
  /** Enables the established page-wide `/` shortcut in addition to the
   * sidebar-local shortcut. */
  globalSearchShortcut?: boolean;
  /** Disables slash/roving-row shortcuts while an alternate sidebar mode is
   * active. */
  shortcutsEnabled?: boolean;
  sidebarOpen?: boolean;
  onSidebarOpenChange?: (open: boolean) => void;
  onSearchSubmit?: () => void;
  labels: {
    search: string;
    favorites: string;
    moreActions: string;
    openCollection: string;
    closeCollection: string;
    selectItem: string;
    selectMultiple?: string;
    cancelSelection?: string;
    selectedCount?: (count: number) => string;
    /** KT-1892 — name of a row's "…" menu, followed by the row's title. */
    rowActions?: string;
    addFavorite?: string;
    removeFavorite?: string;
    /** KT-1892 — a section's "show more" button; `count` rows will appear. */
    showMore?: (count: number) => string;
  };
}

interface CollectionSidebarCollapseButtonProps {
  isMobile?: boolean;
  label: string;
  onCollapse: () => void;
  focusOnMount?: boolean;
}

/** The single close/collapse control used by every collection sidebar. */
export function CollectionSidebarCollapseButton({
  isMobile = false,
  label,
  onCollapse,
  focusOnMount = false,
}: CollectionSidebarCollapseButtonProps) {
  return <button
    type="button"
    className="collection-shell-collapse-button"
    onClick={onCollapse}
    aria-label={label}
    title={label}
    autoFocus={focusOnMount}
  >
    {isMobile ? <X size={16} /> : <ChevronLeft size={16} />}
  </button>;
}

interface CollectionSidebarRailProps {
  label: string;
  onOpen: () => void;
  className?: string;
  focusOnMount?: boolean;
}

/** Discussions-style full-height desktop rail, kept keyboard accessible. */
export function CollectionSidebarRail({
  label,
  onOpen,
  className = '',
  focusOnMount = false,
}: CollectionSidebarRailProps) {
  return <button
    type="button"
    className={`collection-shell-sidebar-rail ${className}`.trim()}
    onClick={onOpen}
    aria-label={label}
    title={label}
    autoFocus={focusOnMount}
  >
    <ChevronRight size={16} />
  </button>;
}

const NO_FILTERS: readonly never[] = [];
const NO_SORTS: readonly CollectionSortOption[] = [];
const NO_MENU_ACTIONS: CollectionMenuAction[] = [];

/** KT-1894 — a filter in force, under the search field: its name, and a ✕. */
function FilterChip({ label, removeLabel, onRemove }: { label: string; removeLabel: string; onRemove: () => void }) {
  return <span className="collection-shell-filter-chip">
    <span>{label}</span>
    <button type="button" className="collection-shell-filter-chip-remove" aria-label={removeLabel} title={removeLabel} onClick={onRemove}>
      <X size={11} aria-hidden="true" />
    </button>
  </span>;
}

/**
 * Typed, domain-neutral master/detail primitive. Callers provide their item
 * rendering and persistence policy while this component owns the shared
 * filtering, selection, responsive sidebar and context-menu behaviour.
 */
export function CollectionShell<TItem>({
  ariaLabel, items, getId, getLabel, getItemPath, isFavorite, onToggleFavorite, filters = NO_FILTERS, sorts = NO_SORTS, itemFilter, filterQuery = true, getSearchText, searchHint,
  persistence, selectedId, onSelect, selectedIds, onSelectedIdsChange, actions = [],
  title, titleCount, headerActions, hideSelectMultipleMenu = false, slots, row, sections, createAction, createActionRef, menuActions: pageMenuActions = NO_MENU_ACTIONS, filterTourId, searchResults, isMobile = false, sidebarOnly = false, sidebarClassName = '', globalSearchShortcut = false, shortcutsEnabled = true, sidebarOpen = true, onSidebarOpenChange, onSearchSubmit, labels,
}: CollectionShellProps<TItem>) {
  const { t } = useT();
  const searchInputId = useId();
  const searchHintId = useId();
  const menuRef = useRef<HTMLDivElement>(null);
  const menuTriggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const [menuOpen, setMenuOpen] = useState(false);
  const filterPanelId = useId();
  const filterPanelRef = useRef<HTMLDivElement>(null);
  const filterButtonRef = useRef<HTMLButtonElement>(null);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [selectionMode, setSelectionMode] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [focusRailOnMount, setFocusRailOnMount] = useState(false);
  const [focusCollapseOnMount, setFocusCollapseOnMount] = useState(false);
  const canMultiSelect = selectedIds != null && onSelectedIdsChange != null;
  const managedSelection = title != null && canMultiSelect;
  const multiSelectionVisible = canMultiSelect && (!managedSelection || selectionMode);
  const filterValues = persistence.filterValues;
  const filterValue = useCallback((filter: CollectionFilterGroup<TItem>) => (
    filterValues?.[filter.id] ?? filter.defaultValue ?? ''
  ), [filterValues]);
  const activeFilters = filters.filter(filter => filterValue(filter) !== (filter.defaultValue ?? ''));
  const favoritesFilterOn = isFavorite != null && persistence.favoritesOnly;
  const activeFilterCount = activeFilters.length + (favoritesFilterOn ? 1 : 0);
  const hasFilters = isFavorite != null || filters.length > 0;
  const setFilterValue = persistence.onFilterValueChange;
  const clearFilters = () => {
    persistence.onFavoritesOnlyChange(false);
    for (const filter of activeFilters) setFilterValue?.(filter.id, filter.defaultValue ?? '');
  };
  // A removed chip takes its button away: the focus goes to the Filter button.
  const thenFocusFilters = (apply: () => void) => () => {
    apply();
    filterButtonRef.current?.focus();
  };

  useEffect(() => {
    if (!selectedIds || !onSelectedIdsChange) return;
    const availableIds = new Set(items.map(getId));
    const next = pruneCollectionSelection(selectedIds, availableIds);
    if (!sameCollectionSelection(selectedIds, next)) onSelectedIdsChange(next);
  }, [getId, items, onSelectedIdsChange, selectedIds]);

  const closeMenu = useCallback((restoreTriggerFocus = false) => {
    setMenuOpen(false);
    if (restoreTriggerFocus) requestAnimationFrame(() => menuTriggerRef.current?.focus());
  }, []);
  const focusSearch = useCallback(() => {
    document.getElementById(searchInputId)?.focus();
  }, [searchInputId]);
  const collapseSidebar = useCallback(() => {
    setFocusRailOnMount(true);
    setFocusCollapseOnMount(false);
    onSidebarOpenChange?.(false);
  }, [onSidebarOpenChange]);
  const openSidebar = useCallback(() => {
    setFocusRailOnMount(false);
    setFocusCollapseOnMount(true);
    onSidebarOpenChange?.(true);
  }, [onSidebarOpenChange]);

  const visibleItems = useMemo(() => {
    const query = persistence.query.trim().toLocaleLowerCase();
    const applied = filters.flatMap(filter => {
      const { matches } = filter;
      const value = filterValue(filter);
      return matches && value !== '' ? [(item: TItem) => matches(item, value)] : [];
    });
    const searchText = getSearchText ?? getLabel;
    return items.filter(item => {
      if (itemFilter && !itemFilter(item)) return false;
      if (favoritesFilterOn && !isFavorite?.(item)) return false;
      if (!applied.every(matches => matches(item))) return false;
      return !filterQuery || !query || searchText(item).toLocaleLowerCase().includes(query);
    });
  }, [favoritesFilterOn, filterQuery, filterValue, filters, getLabel, getSearchText, isFavorite, itemFilter, items, persistence.query]);

  const actionItems = useMemo(() => {
    if (!multiSelectionVisible || (selectedIds?.size ?? 0) === 0) return selectedId == null
      ? []
      : items.filter(item => getId(item) === selectedId);
    return items.filter(item => selectedIds?.has(getId(item)));
  }, [getId, items, multiSelectionVisible, selectedId, selectedIds]);

  const leaveSelectionMode = useCallback(() => {
    setSelectionMode(false);
    onSelectedIdsChange?.(new Set());
  }, [onSelectedIdsChange]);

  const runAction = useCallback(async (action: CollectionAction<TItem>) => {
    if (actionBusy || action.disabled?.(actionItems) || !action.onSelect) return;
    setActionBusy(true);
    try {
      await action.onSelect(actionItems);
      if (managedSelection) leaveSelectionMode();
    } catch {
      // Consumers own domain error reporting. Keep selection active so the
      // user can retry instead of also leaking an unhandled promise.
    } finally {
      setActionBusy(false);
    }
  }, [actionBusy, actionItems, leaveSelectionMode, managedSelection]);

  useEffect(() => {
    if (!menuOpen) return;
    menuRef.current?.querySelector<HTMLButtonElement>('[role^="menuitem"]:not([disabled])')?.focus();
    const close = (event: PointerEvent) => {
      if (!menuRef.current?.contains(event.target as Node)) closeMenu(true);
    };
    const closeFromKeyboard = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      closeMenu(true);
    };
    window.addEventListener('pointerdown', close);
    window.addEventListener('keydown', closeFromKeyboard);
    return () => {
      window.removeEventListener('pointerdown', close);
      window.removeEventListener('keydown', closeFromKeyboard);
    };
  }, [closeMenu, menuOpen]);

  // KT-1894 — the Filter popover: a click outside or Escape closes it, and
  // Escape gives the focus back to its button.
  useEffect(() => {
    if (!filtersOpen) return;
    filterPanelRef.current?.querySelector<HTMLElement>('input, select, button')?.focus();
    const close = (event: PointerEvent) => {
      const target = event.target as Node;
      if (!filterPanelRef.current?.contains(target) && !filterButtonRef.current?.contains(target)) setFiltersOpen(false);
    };
    // Capture, and stopped: Escape here means "close the popover", not "close
    // the drawer" or "clear the search".
    const closeFromKeyboard = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      setFiltersOpen(false);
      filterButtonRef.current?.focus();
    };
    window.addEventListener('pointerdown', close);
    window.addEventListener('keydown', closeFromKeyboard, true);
    return () => {
      window.removeEventListener('pointerdown', close);
      window.removeEventListener('keydown', closeFromKeyboard, true);
    };
  }, [filtersOpen]);

  useEffect(() => {
    if (!globalSearchShortcut || !shortcutsEnabled) return;
    const handleGlobalSearchShortcut = (event: KeyboardEvent) => {
      const target = event.target;
      if (event.key !== '/' || (target instanceof HTMLElement && target.matches('input, textarea, select, [contenteditable="true"]'))) return;
      event.preventDefault();
      focusSearch();
    };
    window.addEventListener('keydown', handleGlobalSearchShortcut);
    return () => window.removeEventListener('keydown', handleGlobalSearchShortcut);
  }, [focusSearch, globalSearchShortcut, shortcutsEnabled]);

  useEffect(() => {
    // A menu or an alternate sidebar mode owns Escape while it is open.
    if (!isMobile || !sidebarOpen || !shortcutsEnabled) return;
    const closeMobileSidebar = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !menuOpen && !event.defaultPrevented) collapseSidebar();
    };
    window.addEventListener('keydown', closeMobileSidebar);
    return () => window.removeEventListener('keydown', closeMobileSidebar);
  }, [collapseSidebar, isMobile, menuOpen, shortcutsEnabled, sidebarOpen]);

  // Stable: memoised rows receive it.
  const selectItem = useCallback((item: TItem) => {
    onSelect(getId(item));
    if (isMobile) collapseSidebar();
  }, [collapseSidebar, getId, isMobile, onSelect]);

  // KT-1892 — section state: collapse through `persistence` when the page
  // keeps it, else for the session; "show more" for the session only.
  const [localCollapsed, setLocalCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [revealedRows, setRevealedRows] = useState<Record<string, number>>({});
  const collapsedSections = persistence.collapsedSections ?? localCollapsed;
  const onToggleSection = persistence.onToggleSection;
  const isSectionCollapsed = useCallback((section: CollectionSection<TItem>) => (
    section.collapsed ?? collapsedSections.has(section.id)
  ), [collapsedSections]);
  const toggleSection = useCallback((section: CollectionSection<TItem>) => {
    if (section.onToggle) section.onToggle();
    else if (onToggleSection) onToggleSection(section.id);
    else setLocalCollapsed(previous => {
      const next = new Set(previous);
      if (next.has(section.id)) next.delete(section.id);
      else next.add(section.id);
      return next;
    });
  }, [onToggleSection]);
  const revealed = useCallback((sectionId: string) => revealedRows[sectionId] ?? 0, [revealedRows]);
  const reveal = useCallback((sectionId: string, count: number) => {
    setRevealedRows(previous => ({ ...previous, [sectionId]: count }));
  }, []);

  const rowBinding = useMemo<CollectionRowBinding<TItem>>(() => ({
    ...row, getLabel, getItemPath, isFavorite, onToggleFavorite,
  }), [getItemPath, getLabel, isFavorite, onToggleFavorite, row]);
  const renderRow = (item: TItem, sectionId: string | null) => {
    const id = getId(item);
    return <CollectionRow<TItem>
      key={id}
      item={item}
      id={id}
      binding={rowBinding}
      selected={selectedId === id}
      multiSelectMode={multiSelectionVisible}
      selecting={managedSelection && selectionMode}
      multiSelected={multiSelectionVisible && (selectedIds?.has(id) ?? false)}
      sectionId={sectionId}
      onActivate={selectItem}
      onToggleMulti={toggleMultiSelection}
      rowActionsLabel={labels.rowActions ?? labels.moreActions}
      selectItemLabel={labels.selectItem}
      addFavoriteLabel={labels.addFavorite ?? labels.favorites}
      removeFavoriteLabel={labels.removeFavorite ?? labels.favorites}
    />;
  };
  const showMoreLabel = labels.showMore ?? ((count: number) => `+${count}`);

  // Stable between selection changes: rows are memoised on it.
  const toggleMultiSelection = useCallback((id: CollectionItemId) => {
    if (!selectedIds || !onSelectedIdsChange) return;
    const next = new Set(selectedIds);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    onSelectedIdsChange(next);
  }, [onSelectedIdsChange, selectedIds]);

  const onSidebarKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
    if (!shortcutsEnabled) return;
    const target = event.target as HTMLElement;
    const textControl = target.matches('input, textarea, select, [contenteditable="true"]');
    if (event.key === '/' && !textControl) {
      event.preventDefault();
      focusSearch();
      return;
    }
    if (textControl || !['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const rows = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('.collection-shell-row-button'))
      .filter(row => !row.disabled && !row.closest('[hidden], [aria-hidden="true"]')
        && window.getComputedStyle(row).display !== 'none'
        && window.getComputedStyle(row).visibility !== 'hidden');
    if (rows.length === 0) return;
    const current = rows.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0
      : event.key === 'End' ? rows.length - 1
        : current < 0 ? (event.key === 'ArrowDown' ? 0 : rows.length - 1)
          : (current + (event.key === 'ArrowDown' ? 1 : -1) + rows.length) % rows.length;
    event.preventDefault();
    rows[next]?.focus();
  };

  const onMenuKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    // The sidebar walks its rows with the same keys: not from inside the menu.
    event.stopPropagation();
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]'))
      .filter(item => !item.disabled);
    if (items.length === 0) return;
    const current = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0
      : event.key === 'End' ? items.length - 1
        : current < 0 ? (event.key === 'ArrowDown' ? 0 : items.length - 1)
          : (current + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
    event.preventDefault();
    items[next]?.focus();
  };

  // KT-1894 — "Sort by": the page's grouped settings first (Group by), then
  // the sort, then "select", then the page's actions.
  const sortLabel = t('collection.sort.label');
  const sortActions: CollectionMenuAction[] = sorts.length === 0 ? [] : [
    ...sorts.map(sort => ({
      id: `sort-${sort.value}`, group: sortLabel, label: sort.label,
      checked: persistence.sort === sort.value, onSelect: () => persistence.onSortChange?.(sort.value),
    })),
    {
      id: 'sort-reverse', group: sortLabel, toggle: true, checked: persistence.sortReversed ?? false,
      label: t('collection.sort.reverse'), onSelect: () => persistence.onSortReversedChange?.(!persistence.sortReversed),
    },
  ];
  const menuActions = sortActions.length === 0 ? pageMenuActions : [...pageMenuActions, ...sortActions];
  const plainMenuActions = menuActions.filter(action => action.group == null);
  const groupedMenuActions = new Map<string, CollectionMenuAction[]>();
  for (const action of menuActions) {
    if (action.group != null) groupedMenuActions.set(action.group, [...(groupedMenuActions.get(action.group) ?? []), action]);
  }
  const menuGroups = [...groupedMenuActions];
  const renderMenuAction = (action: CollectionMenuAction) => {
    const setting = action.checked !== undefined;
    return <button
      key={action.id}
      type="button"
      role={!setting ? 'menuitem' : action.toggle ? 'menuitemcheckbox' : 'menuitemradio'}
      aria-checked={setting ? action.checked : undefined}
      disabled={action.disabled}
      title={action.hint}
      aria-label={action.count != null ? action.label : undefined}
      onClick={action.onSelect}
    >
      {setting ? <span className="collection-shell-menu-check" aria-hidden="true">{action.checked && <Check size={12} />}</span> : action.icon}
      <span>{action.label}</span>
      {action.count != null && <strong className="collection-shell-menu-count" aria-hidden="true">{action.count}</strong>}
    </button>;
  };

  const sidebar = (
    <aside className={`collection-shell-sidebar ${sidebarClassName}`.trim()} data-mobile={isMobile} aria-label={ariaLabel} onKeyDown={onSidebarKeyDown}>
      {title != null && <div className="collection-shell-titlebar" data-selection-mode={selectionMode}>
        <strong className="collection-shell-title">
          {selectionMode
            ? (labels.selectedCount?.(selectedIds?.size ?? 0) ?? `${selectedIds?.size ?? 0} ${labels.selectItem}`)
            : <>{title}{titleCount != null && <span className="collection-shell-title-count"> · {titleCount}</span>}</>}
        </strong>
        <div className="collection-shell-title-actions">
          {selectionMode ? <>
            {slots.selectionActionsExtra?.({ items: actionItems })}
            {actions.map(action => {
              const isDisabled = actionBusy || action.disabled?.(actionItems);
              const title = isDisabled ? (action.disabledTitle?.(actionItems) ?? action.label) : action.label;
              if (action.href) {
                const url = !isDisabled ? action.href(actionItems) : null;
                return url
                  ? <a key={action.id} className="collection-shell-icon" href={url} target="_blank" rel="noopener noreferrer" aria-label={action.label} title={title}>{action.icon ?? action.label}</a>
                  : <button key={action.id} type="button" className="collection-shell-icon" disabled aria-label={action.label} title={title}>{action.icon ?? action.label}</button>;
              }
              return <button
                key={action.id}
                type="button"
                className="collection-shell-icon"
                data-danger={action.danger || undefined}
                disabled={isDisabled}
                onClick={() => void runAction(action)}
                aria-label={action.label}
                title={title}
              >{actionBusy ? <Loader2 size={15} className="spin" /> : action.icon ?? action.label}</button>;
            })}
            <button type="button" className="collection-shell-icon" disabled={actionBusy} onClick={leaveSelectionMode} aria-label={labels.cancelSelection ?? labels.closeCollection} title={labels.cancelSelection ?? labels.closeCollection}><X size={16} /></button>
          </> : <>
            {typeof headerActions === 'function' ? headerActions({ enterSelectionMode: () => setSelectionMode(true) }) : headerActions}
            {createAction && <IconButton
              label={createAction.label}
              icon={<Plus />}
              variant={createAction.primary ? 'primary' : 'neutral'}
              className="collection-shell-create"
              data-tour-id={createAction.tourId}
              ref={createActionRef}
              onClick={createAction.onSelect}
            />}
            {((canMultiSelect && !hideSelectMultipleMenu) || menuActions.length > 0) && <div className="collection-shell-title-menu" ref={menuRef}>
              <button ref={menuTriggerRef} type="button" className="collection-shell-icon" onClick={() => setMenuOpen(open => !open)} aria-label={labels.moreActions} aria-haspopup="menu" aria-expanded={menuOpen} aria-controls={menuOpen ? menuId : undefined}><MoreHorizontal size={17} /></button>
              {menuOpen && <div id={menuId} className="collection-shell-menu" role="menu" aria-label={labels.moreActions} onKeyDown={onMenuKeyDown} onClick={() => closeMenu(false)}>
                {menuGroups.map(([group, entries]) => <div key={group} role="group" aria-label={group} className="collection-shell-menu-group">
                  <span className="collection-shell-menu-group-title" aria-hidden="true">{group}</span>
                  {entries.map(renderMenuAction)}
                </div>)}
                {slots.moreActionsMenuExtra?.()}
                {canMultiSelect && !hideSelectMultipleMenu && <button type="button" role="menuitem" onClick={() => setSelectionMode(true)}><ListChecks size={14} />{labels.selectMultiple ?? labels.selectItem}</button>}
                {plainMenuActions.length > 0 && canMultiSelect && !hideSelectMultipleMenu && <div role="separator" className="collection-shell-menu-separator" />}
                {plainMenuActions.map(renderMenuAction)}
              </div>}
            </div>}
            {onSidebarOpenChange && <CollectionSidebarCollapseButton
              isMobile={isMobile}
              label={labels.closeCollection}
              onCollapse={collapseSidebar}
              focusOnMount={focusCollapseOnMount}
            />}
          </>}
        </div>
      </div>}
      <header className="collection-shell-header">
        <div className="collection-shell-search-row">
          <SearchField
            id={searchInputId}
            className="collection-shell-search"
            size="sm"
            label={labels.search}
            placeholder={labels.search}
            value={persistence.query}
            onChange={persistence.onQueryChange}
            onKeyDown={event => { if (event.key === 'Enter') onSearchSubmit?.(); }}
            aria-keyshortcuts="/"
            aria-describedby={searchHint && persistence.query ? searchHintId : undefined}
          />
          {(slots.sidebarHeaderEnd || hasFilters || (title == null && isMobile)) && <div className="collection-shell-search-actions">
            {hasFilters && <IconButton
              ref={filterButtonRef}
              label={t('collection.filters')}
              icon={<Filter />}
              variant="neutral"
              className="collection-shell-filter-action"
              data-active={activeFilterCount > 0 || undefined}
              aria-haspopup="dialog"
              aria-expanded={filtersOpen}
              aria-controls={filtersOpen ? filterPanelId : undefined}
              data-tour-id={filterTourId}
              onClick={() => setFiltersOpen(open => !open)}
            />}
            {slots.sidebarHeaderEnd}
            {title == null && isMobile && <button type="button" className="collection-shell-icon" onClick={collapseSidebar} aria-label={labels.closeCollection}><X size={17} /></button>}
          </div>}
        </div>
        {searchHint && persistence.query && <p id={searchHintId} className="collection-shell-search-hint">{searchHint}</p>}
        {filtersOpen && <div id={filterPanelId} ref={filterPanelRef} className="collection-shell-filter-panel" role="dialog" aria-label={t('collection.filters')}>
          {isFavorite && <Switch label={t('collection.favoritesOnly')} checked={persistence.favoritesOnly} onChange={persistence.onFavoritesOnlyChange} />}
          {filters.map(filter => filter.options
            ? <Field key={filter.id} label={filter.label}>
              <Select
                size="sm"
                value={filterValue(filter)}
                onChange={value => setFilterValue?.(filter.id, value)}
                options={[
                  ...(filter.anyLabel != null ? [{ value: '', label: filter.anyLabel }] : []),
                  ...filter.options.map(option => ({ value: option.value, label: option.count != null ? `${option.label} (${option.count})` : option.label })),
                ]}
                data-filter-id={filter.id}
                data-tour-id={filter.tourId}
              />
            </Field>
            : <Switch key={filter.id} label={filter.label} checked={filterValue(filter) === '1'} onChange={on => setFilterValue?.(filter.id, on ? '1' : '')} data-filter-id={filter.id} />)}
        </div>}
        {activeFilterCount > 0 && <div className="collection-shell-filter-chips" role="group" aria-label={t('collection.activeFilters')}>
          {favoritesFilterOn && <FilterChip label={t('collection.favoritesOnly')} removeLabel={t('collection.removeFilter', t('collection.favoritesOnly'))} onRemove={thenFocusFilters(() => persistence.onFavoritesOnlyChange(false))} />}
          {activeFilters.map(filter => {
            const value = filterValue(filter);
            const option = filter.options?.find(entry => entry.value === value);
            const label = filter.options ? t('collection.filterChip', filter.label, option?.label ?? value) : filter.label;
            return <FilterChip key={filter.id} label={label} removeLabel={t('collection.removeFilter', label)} onRemove={thenFocusFilters(() => setFilterValue?.(filter.id, filter.defaultValue ?? ''))} />;
          })}
          <button type="button" className="collection-shell-clear" onClick={thenFocusFilters(clearFilters)}>{t('collection.clearFilters')}</button>
        </div>}
      </header>
      {sections ? <div className="collection-shell-sections">
        {searchResults}
        {sections({ visibleItems, selectionMode: multiSelectionVisible }).map(section => <CollectionSectionView<TItem>
          key={section.id}
          section={section}
          depth={0}
          getId={getId}
          isCollapsed={isSectionCollapsed}
          onToggle={toggleSection}
          revealed={revealed}
          onReveal={reveal}
          showMoreLabel={showMoreLabel}
          renderRow={renderRow}
        />)}
        {visibleItems.length === 0 && slots.renderEmpty && <div className="collection-shell-empty">{slots.renderEmpty()}</div>}
      </div> : <>
        {searchResults}
        <ul className="collection-shell-list">
          {visibleItems.map(item => renderRow(item, null))}
          {visibleItems.length === 0 && <li className="collection-shell-empty">{slots.renderEmpty?.()}</li>}
        </ul>
      </>}
      {slots.sidebarFooter}
    </aside>
  );

  if (sidebarOnly) return sidebarOpen
    ? sidebar
    : <CollectionSidebarRail label={labels.openCollection} onOpen={openSidebar} focusOnMount={focusRailOnMount} />;

  return <section className="collection-shell" data-mobile={isMobile}>
    {sidebarOpen
      ? sidebar
      : !isMobile && <CollectionSidebarRail label={labels.openCollection} onOpen={openSidebar} focusOnMount={focusRailOnMount} />}
    <div className="collection-shell-detail">
      {!sidebarOpen && isMobile && <button type="button" className="collection-shell-open" onClick={openSidebar} aria-label={labels.openCollection} autoFocus={focusRailOnMount}><Menu size={18} /></button>}
      {title == null && actions.length > 0 && <div className="collection-shell-actions" ref={menuRef}>
        <button ref={menuTriggerRef} type="button" className="collection-shell-icon" onClick={() => setMenuOpen(open => !open)} aria-label={labels.moreActions} aria-haspopup="menu" aria-expanded={menuOpen} aria-controls={menuOpen ? menuId : undefined}><MoreHorizontal size={17} /></button>
        {menuOpen && <div id={menuId} className="collection-shell-menu" role="menu" aria-label={labels.moreActions} onKeyDown={onMenuKeyDown}>{actions.map(action => <button key={action.id} type="button" role="menuitem" disabled={action.disabled?.(actionItems)} onClick={() => { void runAction(action); closeMenu(true); }}>{action.label}</button>)}</div>}
      </div>}
      {slots.renderDetail(selectedId == null ? null : items.find(item => getId(item) === selectedId) ?? null)}
    </div>
  </section>;
}
