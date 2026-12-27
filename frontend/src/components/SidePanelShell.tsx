// One side panel for every detail (KT-1900): a `Drawer` beside the page at
// the window's end edge, full screen and modal under the first breakpoint. ONE
// header (KT-1884, a `DrawerHeader`): the view's way back if it has one, the
// subject's title, the active view's name and meta under it, the view's own
// actions, a « ⋯ » menu and the close button; then a vertical rail of named
// views (none for a single view). A view draws no header of its own: it hands
// its leading control, meta and actions to this one (`SidePanelHeaderSlot`).
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, MutableRefObject, ReactNode, RefObject } from 'react';
import { useWidePanel } from '../lib/widePanel';
import { useIsMobile } from '../hooks/useMediaQuery';
import { BREAKPOINTS } from '../styles/designTokens';
import { Drawer } from './ui/Drawer';
import { Menu, type MenuItem } from './ui/Menu';
import { SidePanelHeaderContext } from './sidePanelHeaderContext';
import './SidePanelShell.css';

/** The width the open, non-modal panel takes from the page (Dashboard.css reads it). */
const DOCKED_WIDTH_VAR = '--side-panel-docked-w';
/** KT-2247 — dispatched on window by a shell that opens: the one already open closes. */
export const SIDE_PANEL_OPENED_EVENT = 'kronn:side-panel-opened';
// The shell that last set the docked width: one closing after its replacement opened leaves it.
let dockedWidthOwner: object | null = null;

export interface SidePanelRailItem {
  id: string;
  /** Short name shown under the icon. */
  label: string;
  /** Tooltip; defaults to `label`. The accessible name stays the visible label. */
  description?: string;
  icon: ReactNode;
  badge?: ReactNode;
}

export interface SidePanelMenuAction {
  id: string;
  label: string;
  icon: ReactNode;
  onSelect: () => void;
  danger?: boolean;
  disabled?: boolean;
}

export interface SidePanelShellProps {
  id?: string;
  testId?: string;
  title: ReactNode;
  railLabel: string;
  items: SidePanelRailItem[];
  activeId: string;
  onSelect: (id: string) => void;
  onClose: () => void;
  closeLabel: string;
  closeTestId?: string;
  menuLabel?: string;
  menuActions?: SidePanelMenuAction[];
  /** Id given to the tab panel, for `aria-controls`. */
  bodyId?: string;
  /** Prefix of each rail tab's id and test id (`${tabIdPrefix}${item.id}`). */
  tabIdPrefix?: string;
  tabTestIdPrefix?: string;
  /** The page's own ref on the panel. */
  panelRef?: MutableRefObject<HTMLElement | null>;
  /** Where the focus goes back on close when the opener left the DOM
   *  (the detail's « Details » button). */
  returnFocusRef?: RefObject<HTMLElement | null>;
  /** Beside the page, a complementary landmark rather than a dialog (a panel
   *  that stays open while the page is used). Full screen, it stays a dialog. */
  landmark?: boolean;
  className?: string;
  children: ReactNode;
}

export function SidePanelShell({
  id,
  testId,
  title,
  railLabel,
  items,
  activeId,
  onSelect,
  onClose,
  closeLabel,
  closeTestId,
  menuLabel,
  menuActions = [],
  bodyId,
  tabIdPrefix,
  tabTestIdPrefix,
  panelRef,
  returnFocusRef,
  landmark = false,
  className,
  children,
}: SidePanelShellProps) {
  const autoId = useId();
  const prefix = tabIdPrefix ?? `side-panel-tab-${autoId}-`;
  const panelBodyId = bodyId ?? `side-panel-body-${autoId}`;
  const tabRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const localRef = useRef<HTMLElement | null>(null);
  const asideRef = panelRef ?? localRef;
  const activeTabRef = useRef<HTMLButtonElement | null>(null);
  // Full screen under the first breakpoint: modal there, beside the page above it.
  const modal = useIsMobile(BREAKPOINTS.sm);
  const [leadingTarget, setLeadingTarget] = useState<HTMLElement | null>(null);
  const [metaTarget, setMetaTarget] = useState<HTMLElement | null>(null);
  const [actionsTarget, setActionsTarget] = useState<HTMLElement | null>(null);
  const headerTargets = useMemo(
    () => ({ leading: leadingTarget, meta: metaTarget, actions: actionsTarget }),
    [leadingTarget, metaTarget, actionsTarget],
  );

  // A normal drawer can leave as little room as a widened one on a tablet.
  // Fold the collection to its rail until it fits again or the reader reopens it.
  const [crowded, setCrowded] = useState(false);
  useWidePanel(autoId, !modal && crowded);

  // Beside the page the panel takes its own column: the app shell pads its end
  // edge by this width, so nothing of the page lies under it (modal: nothing).
  useLayoutEffect(() => {
    const node = asideRef.current;
    if (!node || modal) return undefined;
    const root = document.documentElement;
    const owner = {};
    const measure = () => {
      dockedWidthOwner = owner;
      const width = node.getBoundingClientRect().width;
      root.style.setProperty(DOCKED_WIDTH_VAR, `${width}px`);
      setCrowded(width > 0 && window.innerWidth - width < BREAKPOINTS.sm);
    };
    measure();
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(measure);
    observer?.observe(node);
    window.addEventListener('resize', measure);
    return () => {
      window.removeEventListener('resize', measure);
      observer?.disconnect();
      if (dockedWidthOwner !== owner) return;
      dockedWidthOwner = null;
      root.style.removeProperty(DOCKED_WIDTH_VAR);
    };
  }, [asideRef, modal]);

  // KT-2247 — one slot at the end edge: the shell that opens replaces the one
  // already there (« Détails » and « Activité » never stack).
  const closeRef = useRef(onClose);
  useLayoutEffect(() => { closeRef.current = onClose; });
  useEffect(() => {
    window.dispatchEvent(new Event(SIDE_PANEL_OPENED_EVENT));
    const onOtherOpened = () => closeRef.current();
    window.addEventListener(SIDE_PANEL_OPENED_EVENT, onOtherOpened);
    return () => window.removeEventListener(SIDE_PANEL_OPENED_EVENT, onOtherOpened);
  }, []);

  const onRailKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const current = items.findIndex(item => item.id === activeId);
    let next = -1;
    if (event.key === 'ArrowDown') next = (current + 1) % items.length;
    else if (event.key === 'ArrowUp') next = (current - 1 + items.length) % items.length;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = items.length - 1;
    if (next < 0) return;
    event.preventDefault();
    onSelect(items[next].id);
    tabRefs.current[next]?.focus();
  };

  // The menu is the shared one: it renders in <body>, above the panel and
  // whatever the active view draws, so its entries are never under a header.
  const toItem = (action: SidePanelMenuAction): MenuItem => ({
    id: action.id,
    label: action.label,
    icon: action.icon,
    ...(action.disabled === undefined ? {} : { disabled: action.disabled }),
    onSelect: action.onSelect,
  });
  const destructive = menuActions.find(action => action.danger);
  const activeItem = items.find(item => item.id === activeId);

  // One view needs no rail: the header already names it.
  const railed = items.length > 1;

  return (
    <Drawer
      open
      modal={modal}
      {...(id === undefined ? {} : { id })}
      panelRef={asideRef}
      className={['side-panel-shell', className].filter(Boolean).join(' ')}
      {...(testId === undefined ? {} : { 'data-testid': testId })}
      title={title}
      onClose={onClose}
      // The active tab, or without a rail the panel's first control.
      {...(railed ? { initialFocus: activeTabRef } : {})}
      {...(returnFocusRef ? { returnFocus: returnFocusRef } : {})}
      landmark={landmark}
      header={{
        compact: true,
        className: 'side-panel-shell-header',
        leading: <span ref={setLeadingTarget} className="side-panel-shell-view-leading" />,
        description: (
          <>
            {activeItem && <span className="side-panel-shell-view">{activeItem.label}</span>}
            <span ref={setMetaTarget} className="side-panel-shell-meta" />
          </>
        ),
        actions: (
          <>
            <span ref={setActionsTarget} className="side-panel-shell-view-actions" />
            {menuActions.length > 0 && menuLabel && (
              <Menu
                label={menuLabel}
                size="sm"
                triggerTestId="side-panel-menu-btn"
                items={menuActions.filter(action => action !== destructive).map(toItem)}
                {...(destructive ? { destructiveItem: toItem(destructive) } : {})}
              />
            )}
          </>
        ),
        closeLabel,
        ...(closeTestId === undefined ? {} : { closeTestId }),
      }}
    >
      <div className="side-panel-shell-main" data-rail={railed}>
        {railed && <div
          className="side-panel-shell-rail"
          role="tablist"
          aria-orientation="vertical"
          aria-label={railLabel}
          onKeyDown={onRailKeyDown}
        >
          {items.map((item, index) => {
            const active = item.id === activeId;
            return (
              <button
                key={item.id}
                ref={node => {
                  tabRefs.current[index] = node;
                  if (active) activeTabRef.current = node;
                }}
                type="button"
                role="tab"
                id={`${prefix}${item.id}`}
                data-testid={tabTestIdPrefix ? `${tabTestIdPrefix}${item.id}` : undefined}
                data-panel={item.id}
                data-active={active}
                aria-selected={active}
                aria-controls={panelBodyId}
                title={item.description ?? item.label}
                tabIndex={active ? 0 : -1}
                className="side-panel-shell-tab"
                onClick={() => onSelect(item.id)}
              >
                <span className="side-panel-shell-tab-icon" aria-hidden="true">
                  {item.icon}
                  {item.badge != null && <span className="side-panel-shell-badge">{item.badge}</span>}
                </span>
                <span className="side-panel-shell-tab-label">{item.label}</span>
              </button>
            );
          })}
        </div>}
        <div
          className="side-panel-shell-body"
          id={panelBodyId}
          role={railed ? 'tabpanel' : undefined}
          aria-labelledby={railed ? `${prefix}${activeId}` : undefined}
        >
          <SidePanelHeaderContext.Provider value={headerTargets}>
            {children}
          </SidePanelHeaderContext.Provider>
        </div>
      </div>
    </Drawer>
  );
}
