import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { newTabClickProps, type NewTabClickProps } from '../lib/newTabNavigation';
import { Check, ChevronLeft, ChevronRight, Filter, ListChecks, Loader2, Menu, MoreHorizontal, Plus, Search, Star, X } from 'lucide-react';
import { CollectionRow, type CollectionRowBinding, type CollectionRowModel } from './CollectionRow';
import { CollectionSectionView, type CollectionSection } from './CollectionSection';
import { IconButton } from './ui/IconButton';
import './CollectionShell.css';

export type CollectionItemId = string;

export interface CollectionFilter<TItem> {
  id: string;
  label: string;
  matches: (item: TItem) => boolean;
}

/** State owned by the surface embedding a collection shell. This keeps URL or
 * local-storage persistence out of the shared primitive. */
export interface CollectionPersistence {
  query: string;
  onQueryChange: (query: string) => void;
  activeFilterId?: string | null;
  onActiveFilterIdChange?: (filterId: string | null) => void;
  favoritesOnly: boolean;
  onFavoritesOnlyChange: (favoritesOnly: boolean) => void;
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

/** KT-1892 — the filter button beside the search field. */
export interface CollectionFilterAction {
  label: string;
  onSelect: () => void;
  /** The filters in force: the button reads as active. */
  active?: boolean;
  /** The panel it opens is showing. */
  expanded?: boolean;
  /** KT-1893 — id of that panel, named while it shows. */
  controls?: string;
  testId?: string;
  tourId?: string;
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

/** Props for a custom row's native focusable control. The caller owns any
 * list-item wrapper; the shell deliberately does not override the control's
 * native button role. */
export interface CollectionRowProps extends NewTabClickProps {
  className: string;
  'aria-current'?: 'true';
  onClick: () => void;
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

export interface CollectionSearchContext {
  value: string;
  inputId: string;
  onChange: (query: string) => void;
  onSubmit?: () => void;
  clear: () => void;
}

/** Context handed to `renderList` — the already-filtered items plus the
 * selection helpers a caller needs to keep custom (grouped, nested) markup
 * wired to the shell's shared query/favorites/selection state. */
export interface CollectionListContext<TItem> {
  visibleItems: TItem[];
  selectItem: (item: TItem) => void;
  isSelected: (item: TItem) => boolean;
  canMultiSelect: boolean;
  isMultiSelected: (item: TItem) => boolean;
  toggleMultiSelection: (id: CollectionItemId) => void;
  /** Props for the one focusable control representing an item in a custom
   * list. Spread these onto the row button so grouped/nested renderers keep
   * the shell's activation, current-item state, and roving keyboard target. */
  getRowProps: (item: TItem) => CollectionRowProps;
}

export interface CollectionShellSlots<TItem> {
  /** @deprecated KT-1892: pass `row` data instead; removed once every page has migrated. */
  renderItem?: (item: TItem, state: { selected: boolean; multiSelected: boolean }) => React.ReactNode;
  renderDetail: (item: TItem | null) => React.ReactNode;
  renderEmpty?: () => React.ReactNode;
  sidebarHeaderEnd?: React.ReactNode;
  /** @deprecated KT-1892: the shell draws the list bar (`title`, `createAction`, `menuActions`). */
  beforeSidebarHeader?: React.ReactNode;
  /** @deprecated KT-1892: filters go through `filters` and `filterAction`. */
  afterSidebarHeader?: React.ReactNode;
  /** @deprecated KT-1892: the shell draws the search field; see `filterAction` and `searchPanel`. */
  renderSearch?: (context: CollectionSearchContext) => React.ReactNode;
  /** @deprecated KT-1892: pass `sections` and `row` data instead. */
  renderList?: (context: CollectionListContext<TItem>) => React.ReactNode;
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
  isFavorite?: (item: TItem) => boolean;
  onToggleFavorite?: (item: TItem) => void;
  filters?: CollectionFilter<TItem>[];
  /** A domain-owned filter whose control is rendered in a slot. */
  itemFilter?: (item: TItem) => boolean;
  /** Set false when the query is submitted to a remote search instead of
   * narrowing the local collection on every keystroke. */
  filterQuery?: boolean;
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
  /** KT-1892 — the filter button beside the search field. */
  filterAction?: CollectionFilterAction;
  /** KT-1892 — a search the page runs itself (Discussions' message search):
   *  while set, it takes the place of the search field, the list and the footer. */
  searchPanel?: React.ReactNode;
  /** KT-1893 — the panel the filter button opens, drawn under the search
   *  field until KT-1894 gives the shell its own filters. */
  filterPanel?: React.ReactNode;
  isMobile?: boolean;
  /** For surfaces whose detail pane is already composed by the caller. */
  sidebarOnly?: boolean;
  /** Domain CSS hook for a sidebar that keeps pre-existing visual treatment. */
  sidebarClassName?: string;
  /** Enables the established page-wide `/` shortcut in addition to the
   * sidebar-local shortcut. */
  globalSearchShortcut?: boolean;
  /** Shows a clear affordance that changes only the search query. */
  showSearchClear?: boolean;
  /** Disables slash/roving-row shortcuts while an alternate sidebar mode is
   * active. */
  shortcutsEnabled?: boolean;
  /** Hide the generic chip bar when a surface owns its filtering controls. */
  showControls?: boolean;
  sidebarOpen?: boolean;
  onSidebarOpenChange?: (open: boolean) => void;
  onSearchSubmit?: () => void;
  labels: {
    search: string;
    favorites: string;
    clearFilters: string;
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

/**
 * Typed, domain-neutral master/detail primitive. Callers provide their item
 * rendering and persistence policy while this component owns the shared
 * filtering, selection, responsive sidebar and context-menu behaviour.
 */
export function CollectionShell<TItem>({
  ariaLabel, items, getId, getLabel, getItemPath, isFavorite, onToggleFavorite, filters = [], itemFilter, filterQuery = true,
  persistence, selectedId, onSelect, selectedIds, onSelectedIdsChange, actions = [],
  title, titleCount, headerActions, hideSelectMultipleMenu = false, slots, row, sections, createAction, createActionRef, menuActions = [], filterAction, searchPanel, filterPanel, isMobile = false, sidebarOnly = false, sidebarClassName = '', globalSearchShortcut = false, showSearchClear = false, shortcutsEnabled = true, showControls = true, sidebarOpen = true, onSidebarOpenChange, onSearchSubmit, labels,
}: CollectionShellProps<TItem>) {
  const searchInputId = useId();
  const menuRef = useRef<HTMLDivElement>(null);
  const menuTriggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const [menuOpen, setMenuOpen] = useState(false);
  const [selectionMode, setSelectionMode] = useState(false);
  const [actionBusy, setActionBusy] = useState(false);
  const [focusRailOnMount, setFocusRailOnMount] = useState(false);
  const [focusCollapseOnMount, setFocusCollapseOnMount] = useState(false);
  const canMultiSelect = selectedIds != null && onSelectedIdsChange != null;
  const managedSelection = title != null && canMultiSelect;
  const multiSelectionVisible = canMultiSelect && (!managedSelection || selectionMode);
  const activeFilter = filters.find(filter => filter.id === persistence.activeFilterId);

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
    return items.filter(item => {
      if (itemFilter && !itemFilter(item)) return false;
      if (persistence.favoritesOnly && !isFavorite?.(item)) return false;
      if (activeFilter && !activeFilter.matches(item)) return false;
      return !filterQuery || !query || getLabel(item).toLocaleLowerCase().includes(query);
    });
  }, [activeFilter, filterQuery, getLabel, isFavorite, itemFilter, items, persistence.favoritesOnly, persistence.query]);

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
      if (event.key === 'Escape' && !menuOpen) collapseSidebar();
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

  const listContext: CollectionListContext<TItem> = {
    visibleItems,
    selectItem,
    isSelected: item => selectedId === getId(item),
    canMultiSelect: multiSelectionVisible,
    isMultiSelected: item => multiSelectionVisible && (selectedIds?.has(getId(item)) ?? false),
    toggleMultiSelection,
    getRowProps: item => ({
      ...newTabClickProps(getItemPath?.(item)),
      className: 'collection-shell-row-button',
      'aria-current': selectedId === getId(item) ? 'true' : undefined,
      onClick: () => selectItem(item),
    }),
  };

  const searchContext: CollectionSearchContext = {
    value: persistence.query,
    inputId: searchInputId,
    onChange: persistence.onQueryChange,
    onSubmit: onSearchSubmit,
    clear: () => persistence.onQueryChange(''),
  };

  // Settings (grouped choices) first, then "select", then the page's actions.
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
      {slots.beforeSidebarHeader}
      {searchPanel}
      {searchPanel == null && (slots.renderSearch ? slots.renderSearch(searchContext) : <header className="collection-shell-header">
        <div className="collection-shell-search">
          <Search size={13} className="collection-shell-search-icon" aria-hidden="true" />
          <input id={searchInputId} className="collection-shell-search-input" value={persistence.query} onChange={event => persistence.onQueryChange(event.target.value)} onKeyDown={event => { if (event.key === 'Enter') onSearchSubmit?.(); }} aria-label={labels.search} aria-keyshortcuts="/" placeholder={labels.search} />
          {showSearchClear && persistence.query && <button type="button" className="collection-shell-search-clear" onClick={() => persistence.onQueryChange('')} aria-label={labels.clearFilters} title={labels.clearFilters}><X size={10} /></button>}
        </div>
        {(slots.sidebarHeaderEnd || filterAction || (title == null && isMobile)) && <div className="collection-shell-search-actions">
          {filterAction && <IconButton
            label={filterAction.label}
            icon={<Filter />}
            variant="neutral"
            className="collection-shell-filter-action"
            data-active={filterAction.active || undefined}
            aria-expanded={filterAction.expanded}
            aria-controls={filterAction.expanded ? filterAction.controls : undefined}
            data-testid={filterAction.testId}
            data-tour-id={filterAction.tourId}
            onClick={filterAction.onSelect}
          />}
          {slots.sidebarHeaderEnd}
          {title == null && isMobile && <button type="button" className="collection-shell-icon" onClick={collapseSidebar} aria-label={labels.closeCollection}><X size={17} /></button>}
        </div>}
      </header>)}
      {searchPanel == null && filterPanel}
      {searchPanel == null && slots.afterSidebarHeader}
      {searchPanel == null && showControls && <div className="collection-shell-controls">
        {isFavorite && <button type="button" className="collection-shell-filter" data-active={persistence.favoritesOnly} aria-pressed={persistence.favoritesOnly} onClick={() => persistence.onFavoritesOnlyChange(!persistence.favoritesOnly)}><Star size={14} />{labels.favorites}</button>}
        {filters.map(filter => <button key={filter.id} type="button" className="collection-shell-filter" data-active={filter.id === persistence.activeFilterId} aria-pressed={filter.id === persistence.activeFilterId} onClick={() => persistence.onActiveFilterIdChange?.(filter.id === persistence.activeFilterId ? null : filter.id)}>{filter.label}</button>)}
        {((!showSearchClear && persistence.query) || persistence.favoritesOnly || persistence.activeFilterId) && <button type="button" className="collection-shell-clear" onClick={() => { persistence.onQueryChange(''); persistence.onFavoritesOnlyChange(false); persistence.onActiveFilterIdChange?.(null); }}>{labels.clearFilters}</button>}
      </div>}
      {searchPanel != null ? null : slots.renderList ? slots.renderList(listContext) : sections ? <div className="collection-shell-sections">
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
      </div> : row && !slots.renderItem ? <ul className="collection-shell-list">
        {visibleItems.map(item => renderRow(item, null))}
        {visibleItems.length === 0 && <li className="collection-shell-empty">{slots.renderEmpty?.()}</li>}
      </ul> : <ul className="collection-shell-list">
          {visibleItems.map(item => {
            const id = getId(item);
            const multiSelected = selectedIds?.has(id) ?? false;
            const selected = selectedId === id;
            return <li key={id} className="collection-shell-row" data-selected={selected} data-multi-selected={multiSelected}>
              {multiSelectionVisible && <input type="checkbox" aria-label={`${getLabel(item)} ${labels.selectItem}`} checked={multiSelected} onChange={() => toggleMultiSelection(id)} />}
              <button type="button" {...newTabClickProps(getItemPath?.(item))} className="collection-shell-row-button" aria-current={selected ? 'true' : undefined} onClick={() => selectItem(item)}>{slots.renderItem?.(item, { selected, multiSelected }) ?? getLabel(item)}</button>
              {isFavorite && onToggleFavorite && <button type="button" className="collection-shell-favorite" aria-label={`${labels.favorites} · ${getLabel(item)}`} aria-pressed={isFavorite(item)} onClick={() => onToggleFavorite(item)}><Star size={14} fill={isFavorite(item) ? 'currentColor' : 'none'} /></button>}
            </li>;
          })}
          {visibleItems.length === 0 && <li className="collection-shell-empty">{slots.renderEmpty?.()}</li>}
        </ul>}
      {searchPanel == null && slots.sidebarFooter}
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
