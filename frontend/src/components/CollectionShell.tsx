import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { Check, ChevronLeft, ChevronRight, Filter, Loader2, Menu, MoreHorizontal, Plus, X } from 'lucide-react';
import { CollectionRow, type CollectionRowBinding, type CollectionRowModel } from './CollectionRow';
import { CollectionSectionView, type CollectionSection } from './CollectionSection';
import { useRoomBelow } from './ui/anchor';
import { Button } from './ui/Button';
import { ConfirmDialog } from './ui/ConfirmDialog';
import { EmptyState } from './ui/EmptyState';
import { LoadFailedNotice } from './LoadFailedNotice';
import { Field } from './ui/Field';
import { IconButton } from './ui/IconButton';
import { LoadingState } from './ui/LoadingState';
import { Menu as ActionMenu, type MenuItem } from './ui/Menu';
import { SearchField } from './ui/SearchField';
import { Select } from './ui/Select';
import { Switch } from './ui/Switch';
import { Tooltip } from './ui/Tooltip';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useT } from '../lib/I18nContext';
import { useListFoldedByWidePanel } from '../lib/widePanel';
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
}

export type CollectionLoadState = 'loading' | 'failed';

/** KT-1897 — the words of an empty state; the shell draws it with EmptyState. */
export interface CollectionEmptyText {
  title: string;
  description?: string;
}

/** KT-1897 — the list's three empty cases. Each action is the shell's: the
 *  first use and the detail create with `createAction`, the no-result clears. */
export interface CollectionEmptyStates {
  /** Nothing yet: `createAction` as a button, neutral since the detail's is solid. */
  firstUse: CollectionEmptyText;
  /** Nothing matches: « Clear filters » empties the search and the filters;
   *  `onClear` resets a filter the page keeps outside `filters`. */
  noResult: CollectionEmptyText & { onClear?: () => void };
  /** The detail area while nothing is open, `createAction` its one solid
   *  button. A `sidebarOnly` page draws it itself, with the same EmptyState.
   *  A page whose detail has its own no-selection view (an overview) leaves
   *  it out: « nothing open » above a full overview reads as empty (KT-2262). */
  nothingSelected?: CollectionEmptyText;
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

/** KT-1895 — the question a bulk action asks before it runs. */
export interface CollectionActionConfirm {
  /** "Delete 3 projects?" */
  title: string;
  /** The verb and the object: "Delete 3 projects". */
  confirmLabel: string;
  /** What happens, and what does not, after the names of the selection. */
  message?: string;
}

/** KT-1895 — a bulk action of the selection bar: an icon button named by
 *  its label. */
export interface CollectionAction<TItem> {
  id: string;
  label: string;
  icon: React.ReactNode;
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
  /** Asked in a ConfirmDialog, which also names the first titles of the
   *  selection, before `onSelect` runs: every bulk delete and archive. */
  confirm?: (items: TItem[]) => CollectionActionConfirm;
  /** The action is a menu of choices (a mosaic layout) instead of a button. */
  choices?: (items: TItem[]) => readonly MenuItem[];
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
  sidebarHeaderEnd?: React.ReactNode;
  /** Rendered below the list, inside the sidebar (hints, shortcuts…). */
  sidebarFooter?: React.ReactNode;
  /** Extra items in the shared "…" menu, alongside the built-in "Select"
   *  one (e.g. "mark all read", "import"). The menu closes itself
   *  on any click inside it (bubbling), so an item only needs its own
   *  `onClick` for its actual action. Arrow keys walk every `menuitem`,
   *  `menuitemradio` and `menuitemcheckbox` button of the menu. */
  moreActionsMenuExtra?: () => React.ReactNode;
}

export interface CollectionShellProps<TItem> {
  ariaLabel: string;
  items: TItem[];
  getId: (item: TItem) => CollectionItemId;
  getLabel: (item: TItem) => string;
  /** The address an item opens at: a modified or middle click on its row
   *  opens it in a new tab. */
  getItemPath?: ((item: TItem) => string | null) | undefined;
  /** With it, "Favourites only" is the first filter of the popover. */
  isFavorite?: (item: TItem) => boolean;
  onToggleFavorite?: ((item: TItem) => void) | undefined;
  /** KT-1894 — the list's filters: the only way to declare one. */
  filters?: readonly CollectionFilterGroup<TItem>[] | undefined;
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
  searchHint?: string | undefined;
  persistence: CollectionPersistence;
  selectedId: CollectionItemId | null;
  onSelect: (id: CollectionItemId) => void;
  /** KT-1895 — the bulk selection: "…" > Select enters it, the rows show
   *  their checkboxes and a bar under the list holds the count, `actions`
   *  and Cancel. The page owns the set; the shell prunes ids that leave
   *  `items`. */
  selectedIds?: ReadonlySet<CollectionItemId>;
  onSelectedIdsChange?: (ids: Set<CollectionItemId>) => void;
  actions?: CollectionAction<TItem>[];
  /** The list bar's title. */
  title: React.ReactNode;
  titleCount?: number;
  /** KT-1892 — at most one page action, drawn left of `+` ("Detect
   *  repositories", "Test all"). */
  headerActions?: React.ReactNode;
  slots: CollectionShellSlots<TItem>;
  empty: CollectionEmptyStates;
  /** KT-1897 — while loading the list shows a loader; once failed, the error
   *  with Retry (KT-1890), never an empty state. Absent: loaded. */
  loadState?: CollectionLoadState | undefined;
  /** Reads the list again after a failed load. */
  onRetryLoad?: (() => void) | undefined;
  /** KT-1892 — the row the shell draws from data. */
  row?: CollectionRowModel<TItem>;
  /** KT-1892 — the list as sections (favourites, recent, all, page groups),
   *  built from the filtered items. Without it the rows are one flat list. */
  sections?: (context: CollectionSectionsContext<TItem>) => CollectionSection<TItem>[];
  /** KT-1892 — the bar's `+`, right of the page action. */
  createAction?: CollectionCreateAction | undefined;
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
  onSidebarOpenChange?: ((open: boolean) => void) | undefined;
  /** False when the page itself folds the list beside a widened side panel. */
  foldsBesideWidePanel?: boolean;
  onSearchSubmit?: (() => void) | undefined;
  labels: {
    search: string;
    favorites: string;
    moreActions: string;
    openCollection: string;
    closeCollection: string;
    selectItem: string;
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
/** How many titles a bulk confirmation names before "and N more". */
const CONFIRM_NAMED_ITEMS = 3;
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
  title, titleCount, headerActions, slots, empty, loadState, onRetryLoad, row, sections, createAction, createActionRef, menuActions: pageMenuActions = NO_MENU_ACTIONS, filterTourId, searchResults, isMobile = false, sidebarOnly = false, sidebarClassName = '', globalSearchShortcut = false, shortcutsEnabled = true, sidebarOpen: sidebarOpenProp = true, onSidebarOpenChange, foldsBesideWidePanel = true, onSearchSubmit, labels,
}: CollectionShellProps<TItem>) {
  const { t, tp, locale } = useT();
  const [listFoldedByPanel, showListOverPanel] = useListFoldedByWidePanel();
  const sidebarOpen = sidebarOpenProp && (isMobile || !foldsBesideWidePanel || !listFoldedByPanel);
  const sidebarRef = useRef<HTMLElement>(null);
  const searchInputId = useId();
  const searchHintId = useId();
  const menuRef = useRef<HTMLDivElement>(null);
  const menuTriggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const [menuOpen, setMenuOpen] = useState(false);
  const filterPanelId = useId();
  const filterPanelRef = useRef<HTMLDivElement>(null);
  const menuListRef = useRef<HTMLDivElement>(null);
  const filterButtonRef = useRef<HTMLButtonElement>(null);
  const [filtersOpen, setFiltersOpen] = useState(false);
  useRoomBelow(menuListRef, menuOpen);
  useRoomBelow(filterPanelRef, filtersOpen);
  const [selectionMode, setSelectionMode] = useState(false);
  /** The action running, while its `onSelect` has not settled. */
  const [busyActionId, setBusyActionId] = useState<string | null>(null);
  const [pendingConfirm, setPendingConfirm] = useState<{ action: CollectionAction<TItem>; items: TItem[] } | null>(null);
  /** The last box toggled: Shift+click selects from it. */
  const rangeAnchorRef = useRef<CollectionItemId | null>(null);
  const [focusRailOnMount, setFocusRailOnMount] = useState(false);
  const [focusCollapseOnMount, setFocusCollapseOnMount] = useState(false);
  const canSelect = selectedIds != null && onSelectedIdsChange != null && actions.length > 0;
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
  // KT-1897 — the no-result's way out empties the search too, then goes back to it.
  const clearSearchAndFilters = () => {
    persistence.onQueryChange('');
    clearFilters();
    empty.noResult.onClear?.();
    focusSearch();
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
    showListOverPanel();
    onSidebarOpenChange?.(true);
  }, [onSidebarOpenChange, showListOverPanel]);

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

  const selectedItems = useMemo(() => (
    selectionMode ? items.filter(item => selectedIds?.has(getId(item))) : []
  ), [getId, items, selectedIds, selectionMode]);

  // KT-1895 — entering moves the focus to the first box; leaving gives it
  // back to the "…" button the mode was entered from.
  const enterSelectionMode = useCallback(() => {
    rangeAnchorRef.current = null;
    setSelectionMode(true);
    requestAnimationFrame(() => sidebarRef.current?.querySelector<HTMLInputElement>('.collection-row-check')?.focus());
  }, []);
  const leaveSelectionMode = useCallback(() => {
    setSelectionMode(false);
    rangeAnchorRef.current = null;
    onSelectedIdsChange?.(new Set());
    requestAnimationFrame(() => menuTriggerRef.current?.focus());
  }, [onSelectedIdsChange]);

  const executeAction = useAsyncGuard(async (action: CollectionAction<TItem>, targets: TItem[]) => {
    if (!action.onSelect) return;
    setBusyActionId(action.id);
    try {
      await action.onSelect(targets);
      leaveSelectionMode();
    } catch {
      // Consumers own domain error reporting. Keep selection active so the
      // user can retry instead of also leaking an unhandled promise.
    } finally {
      setBusyActionId(null);
    }
  });

  const runAction = (action: CollectionAction<TItem>) => {
    if (busyActionId != null || action.disabled?.(selectedItems) || !action.onSelect) return;
    if (action.confirm) setPendingConfirm({ action, items: selectedItems });
    else void executeAction(action, selectedItems);
  };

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
    // Escape first leaves a selection (the sidebar handler prevents it).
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
      selecting={selectionMode}
      multiSelected={selectionMode && (selectedIds?.has(id) ?? false)}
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

  // Stable between selection changes: rows are memoised on it. A range runs
  // from the last box toggled to this one, in the order the rows are drawn.
  const toggleMultiSelection = useCallback((id: CollectionItemId, range: boolean) => {
    if (!selectedIds || !onSelectedIdsChange) return;
    const next = new Set(selectedIds);
    const anchor = rangeAnchorRef.current;
    rangeAnchorRef.current = id;
    if (range && anchor != null && anchor !== id) {
      const boxes = sidebarRef.current?.querySelectorAll<HTMLElement>('.collection-row-check') ?? [];
      const order = [...new Set(Array.from(boxes, box => box.closest<HTMLElement>('[data-row-id]')?.dataset['rowId'] ?? ''))];
      const from = order.indexOf(anchor);
      const to = order.indexOf(id);
      if (from >= 0 && to >= 0) {
        for (const rowId of order.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(rowId);
        onSelectedIdsChange(next);
        return;
      }
    }
    if (next.has(id)) next.delete(id);
    else next.add(id);
    onSelectedIdsChange(next);
  }, [onSelectedIdsChange, selectedIds]);

  const onSidebarKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
    // KT-1895 — Escape leaves the selection, once a menu, the filters or the
    // confirmation it opened are closed (they take their own Escape).
    if (event.key === 'Escape' && selectionMode && !menuOpen && !filtersOpen && !pendingConfirm && !event.defaultPrevented) {
      event.preventDefault();
      leaveSelectionMode();
      return;
    }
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

  // KT-1895 — a bulk action in the selection bar: an icon button (a menu for
  // choices, a link for an address). A disabled one stays focusable and says
  // why in its tooltip.
  const renderSelectionAction = (action: CollectionAction<TItem>) => {
    const disabled = busyActionId != null || (action.disabled?.(selectedItems) ?? false);
    if (!disabled && action.choices) {
      return <ActionMenu key={action.id} label={action.label} icon={action.icon} items={action.choices(selectedItems)} size="sm" variant="neutral" />;
    }
    const url = !disabled && action.href ? action.href(selectedItems) : null;
    if (url) {
      return <Tooltip key={action.id} content={action.label} describe={false}>
        <a className="ui-icon-button" data-variant="neutral" data-size="sm" href={url} target="_blank" rel="noopener noreferrer" aria-label={action.label}>
          <span className="ui-button-icon" aria-hidden="true">{action.icon}</span>
        </a>
      </Tooltip>;
    }
    const hint = disabled ? action.disabledTitle?.(selectedItems) : undefined;
    const button = <IconButton
      key={action.id}
      label={action.label}
      icon={busyActionId === action.id ? <Loader2 className="spin" /> : action.icon}
      size="sm"
      variant={action.danger ? 'danger' : 'neutral'}
      aria-disabled={disabled || undefined}
      tooltip={hint == null}
      onClick={() => { if (!disabled) runAction(action); }}
    />;
    return hint == null ? button : <Tooltip key={action.id} content={hint}>{button}</Tooltip>;
  };

  // KT-1895 — the confirmation names the count (its title) and the first titles.
  const confirmRequest = pendingConfirm?.action.confirm?.(pendingConfirm.items);
  const confirmMessage = (() => {
    if (!pendingConfirm || !confirmRequest) return undefined;
    const shown = pendingConfirm.items.slice(0, CONFIRM_NAMED_ITEMS).map(item => t('collection.confirm.itemName', getLabel(item)));
    const rest = pendingConfirm.items.length - shown.length;
    if (rest > 0) shown.push(tp('collection.confirm.more', rest));
    const names = new Intl.ListFormat(locale, { style: 'long', type: 'conjunction' }).format(shown);
    return confirmRequest.message ? `${names}\n${confirmRequest.message}` : names;
  })();

  // KT-1897 — an empty list says why: still loading, nothing yet, or nothing
  // matching. A failed load says so instead.
  const emptyList = visibleItems.length > 0 ? null
    : loadState === 'failed' ? onRetryLoad && <LoadFailedNotice onRetry={onRetryLoad} />
      : loadState === 'loading' ? <LoadingState size="sm" message={t('common.loading')} />
      : items.length > 0 || persistence.query.trim() !== '' || activeFilterCount > 0
        ? <EmptyState kind="noResult" title={empty.noResult.title} description={empty.noResult.description} clearLabel={t('collection.clearFilters')} onClear={clearSearchAndFilters} />
        : createAction && <EmptyState
          kind="firstUse"
          title={empty.firstUse.title}
          description={empty.firstUse.description}
          action={{ label: createAction.label, onClick: createAction.onSelect, icon: <Plus />, primary: false }}
        />;

  const sidebar = (
    <aside ref={sidebarRef} className={`collection-shell-sidebar ${sidebarClassName}`.trim()} data-mobile={isMobile} data-selecting={selectionMode || undefined} aria-label={ariaLabel} onKeyDown={onSidebarKeyDown}>
      <div className="collection-shell-titlebar">
        <strong className="collection-shell-title">
          {title}{titleCount != null && <span className="collection-shell-title-count"> · {titleCount}</span>}
        </strong>
        <div className="collection-shell-title-actions">
          {headerActions}
          {createAction && <IconButton
            label={createAction.label}
            icon={<Plus />}
            variant="neutral"
            className="collection-shell-create"
            data-tour-id={createAction.tourId}
            ref={createActionRef}
            onClick={createAction.onSelect}
          />}
          {(canSelect || menuActions.length > 0) && <div className="collection-shell-title-menu" ref={menuRef}>
            <button ref={menuTriggerRef} type="button" className="collection-shell-icon" onClick={() => setMenuOpen(open => !open)} aria-label={labels.moreActions} aria-haspopup="menu" aria-expanded={menuOpen} aria-controls={menuOpen ? menuId : undefined}><MoreHorizontal size={17} /></button>
            {menuOpen && <div id={menuId} ref={menuListRef} className="collection-shell-menu" role="menu" aria-label={labels.moreActions} onKeyDown={onMenuKeyDown} onClick={() => closeMenu(false)}>
              {menuGroups.map(([group, entries]) => <div key={group} role="group" aria-label={group} className="collection-shell-menu-group">
                <span className="collection-shell-menu-group-title" aria-hidden="true">{group}</span>
                {entries.map(renderMenuAction)}
              </div>)}
              {slots.moreActionsMenuExtra?.()}
              {canSelect && <button type="button" role="menuitemcheckbox" aria-checked={selectionMode} onClick={selectionMode ? leaveSelectionMode : enterSelectionMode}>
                <span className="collection-shell-menu-check" aria-hidden="true">{selectionMode && <Check size={12} />}</span>
                <span>{t('collection.select')}</span>
              </button>}
              {plainMenuActions.length > 0 && canSelect && <div role="separator" className="collection-shell-menu-separator" />}
              {plainMenuActions.map(renderMenuAction)}
            </div>}
          </div>}
          {onSidebarOpenChange && <CollectionSidebarCollapseButton
            isMobile={isMobile}
            label={labels.closeCollection}
            onCollapse={collapseSidebar}
            focusOnMount={focusCollapseOnMount}
          />}
        </div>
      </div>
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
          {(slots.sidebarHeaderEnd || hasFilters) && <div className="collection-shell-search-actions">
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
        {sections({ visibleItems, selectionMode }).map(section => <CollectionSectionView<TItem>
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
        {emptyList}
      </div> : <>
        {searchResults}
        {visibleItems.length > 0 && <ul className="collection-shell-list">
          {visibleItems.map(item => renderRow(item, null))}
        </ul>}
        {emptyList}
      </>}
      {selectionMode && <div className="collection-shell-selection-bar" role="group" aria-label={t('collection.selection.label')}>
        <span className="collection-shell-selection-count" role="status">{tp('collection.selectedCount', selectedItems.length)}</span>
        <span className="collection-shell-selection-actions">
          {actions.map(renderSelectionAction)}
          <Button size="sm" variant="ghost" disabled={busyActionId != null} onClick={leaveSelectionMode}>{t('collection.selection.cancel')}</Button>
        </span>
      </div>}
      {slots.sidebarFooter}
      {pendingConfirm && confirmRequest && <ConfirmDialog
        open
        title={confirmRequest.title}
        message={confirmMessage}
        confirmLabel={confirmRequest.confirmLabel}
        tone={pendingConfirm.action.danger ? 'danger' : 'primary'}
        onCancel={() => setPendingConfirm(null)}
        onConfirm={() => {
          setPendingConfirm(null);
          void executeAction(pendingConfirm.action, pendingConfirm.items);
        }}
      />}
    </aside>
  );

  // On a phone the closed list is the drawer's opener, never the desktop rail.
  const mobileOpener = <button type="button" className="collection-shell-open" data-sidebar-only={sidebarOnly || undefined} onClick={openSidebar} aria-label={labels.openCollection} autoFocus={focusRailOnMount}><Menu size={18} /></button>;
  if (sidebarOnly) return sidebarOpen
    ? sidebar
    : isMobile ? mobileOpener : <CollectionSidebarRail label={labels.openCollection} onOpen={openSidebar} focusOnMount={focusRailOnMount} />;

  return <section className="collection-shell" data-mobile={isMobile}>
    {sidebarOpen
      ? sidebar
      : !isMobile && <CollectionSidebarRail label={labels.openCollection} onOpen={openSidebar} focusOnMount={focusRailOnMount} />}
    <div className="collection-shell-detail">
      {!sidebarOpen && isMobile && mobileOpener}
      {selectedId == null && !loadState && empty.nothingSelected && <EmptyState
        kind="nothingSelected"
        title={empty.nothingSelected.title}
        description={empty.nothingSelected.description}
        action={createAction && { label: createAction.label, onClick: createAction.onSelect, icon: <Plus /> }}
      />}
      {slots.renderDetail(selectedId == null ? null : items.find(item => getId(item) === selectedId) ?? null)}
    </div>
  </section>;
}
