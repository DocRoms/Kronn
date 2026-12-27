import {
  useCallback, useEffect, useId, useLayoutEffect, useRef, useState,
  type KeyboardEvent, type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { Check, MoreHorizontal } from 'lucide-react';
import { placeFocus, registerLayer } from '../../hooks/useDialogFocus';
import { newTabClickProps } from '../../lib/newTabNavigation';
import { useAnchoredStyle } from './anchor';
import { Button, type ButtonSize, type ButtonVariant } from './Button';
import { IconButton, type NonEmptyLabel } from './IconButton';
import './Menu.css';

export interface MenuItem {
  id: string;
  label: string;
  /** An icon before the label, hidden from assistive technology. */
  icon?: ReactNode;
  onSelect: () => void;
  disabled?: boolean;
  /** Why the item is as it is (a disabled item's reason), shown as its tooltip. */
  hint?: string;
  /** An app address: a Ctrl/Cmd/Shift or middle click opens it in a new tab
   *  instead of choosing the item, as on a link. */
  newTabPath?: string | null;
  /** A setting turned on or off: a checkbox item (`menuitemcheckbox`) with
   *  this state, ticked when true. */
  checked?: boolean;
  /** The heading of the group the item belongs to. Consecutive items with
   *  the same heading form one labelled group. */
  group?: string;
  /** `data-testid` of the item. */
  testId?: string;
}

export interface MenuProps<L extends string = string> {
  /** Name of the trigger, required: what the menu acts on ("Actions on this task"). */
  label: NonEmptyLabel<L>;
  items: readonly MenuItem[];
  /** The destructive action. A menu has at most one, and it is always the
   *  last entry, after a separator, in the danger colour: the API leaves no
   *  other place for it. */
  destructiveItem?: MenuItem | undefined;
  /** Trigger icon (default: three dots). */
  icon?: ReactNode;
  /** A trigger with the label written out, instead of an icon only. */
  showLabel?: boolean;
  /** Which edge of the trigger the menu lines up with (default end). */
  align?: 'start' | 'end';
  size?: ButtonSize;
  variant?: ButtonVariant;
  /** `data-testid` of the trigger. */
  triggerTestId?: string | undefined;
}

/** KT-1880 — a menu button (WAI-ARIA menu pattern). Enter, Space or Arrow
 *  Down opens it on the first item, Arrow Up on the last; the arrows, Home and
 *  End move between items, a letter jumps to the next item starting with it;
 *  Enter or Space chooses; Escape and Tab close it and give focus back to the
 *  trigger, Escape on the trigger too (a menu with no enabled item keeps the
 *  focus there). A click outside closes it. */
export function Menu<L extends string>({
  label, items, destructiveItem, icon, showLabel = false, align = 'end', size = 'md', variant = 'ghost', triggerTestId,
}: MenuProps<L>) {
  const base = useId();
  const triggerId = `${base}-trigger`;
  const menuId = `${base}-menu`;
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const setItemRef = useCallback((index: number, el: HTMLButtonElement | null) => {
    itemRefs.current[index] = el;
  }, []);
  const [open, setOpen] = useState(false);
  /** Index in `entries` of the item to focus; -1 when there is none. */
  const [focus, setFocus] = useState(-1);
  const { style, placed } = useAnchoredStyle(triggerRef, menuRef, open, 'bottom', align);

  const entries = destructiveItem ? [...items, destructiveItem] : [...items];
  // Runs of items under one heading; an item without one stands alone.
  const groups: Array<{ heading: string | undefined; from: number; to: number }> = [];
  items.forEach((item, i) => {
    const last = groups[groups.length - 1];
    if (last && item.group !== undefined && last.heading === item.group) last.to = i + 1;
    else groups.push({ heading: item.group, from: i, to: i + 1 });
  });
  if (destructiveItem) groups.push({ heading: undefined, from: items.length, to: items.length + 1 });
  const enabled = entries.map((entry, i) => (entry.disabled ? -1 : i)).filter(i => i >= 0);

  const openAt = (at: 'first' | 'last') => {
    setFocus(enabled.length === 0 ? -1 : at === 'first' ? enabled[0] : enabled[enabled.length - 1]);
    setOpen(true);
  };
  const close = useCallback((returnFocus: boolean) => {
    setOpen(false);
    // Placed, not moved by the user: the trigger's tooltip costs no Escape.
    if (returnFocus) placeFocus(triggerRef.current);
  }, []);

  // Focus the asked item once the menu is placed: before that it is hidden to
  // be measured, and a browser refuses focus on a hidden element. Then scroll
  // it into view, inside the max-height the placement may have set.
  useLayoutEffect(() => {
    if (!open || !placed || focus < 0) return;
    const item = itemRefs.current[focus];
    item?.focus({ preventScroll: true });
    item?.scrollIntoView?.({ block: 'nearest' });
  }, [open, placed, focus]);

  // KT-2014 — on the stack of open layers: a press in this menu, opened from
  // an anchored layer, is not a press outside that layer.
  useEffect(() => {
    const node = menuRef.current;
    if (!open || !node) return;
    return registerLayer(node);
  }, [open]);

  // A press outside the trigger and the menu closes it, focus stays where it lands.
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      close(false);
    };
    document.addEventListener('pointerdown', onPointerDown);
    return () => document.removeEventListener('pointerdown', onPointerDown);
  }, [open, close]);

  const onTriggerKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key === 'ArrowDown') { e.preventDefault(); openAt('first'); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); openAt('last'); }
    // KT-2014 — a menu with no enabled item leaves focus on its trigger:
    // Escape there closes it, and only it (a dialog around stays open).
    else if (e.key === 'Escape' && open && !e.nativeEvent.isComposing) {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  };

  const onMenuKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const current = itemRefs.current.findIndex(el => el === document.activeElement);
    const pos = enabled.indexOf(current);
    const move = (to: number) => { e.preventDefault(); if (enabled.length) setFocus(enabled[to]); };
    switch (e.key) {
      case 'ArrowDown': move(pos < 0 ? 0 : (pos + 1) % enabled.length); break;
      case 'ArrowUp': move(pos < 0 ? enabled.length - 1 : (pos - 1 + enabled.length) % enabled.length); break;
      case 'Home': move(0); break;
      case 'End': move(enabled.length - 1); break;
      case 'Escape':
      case 'Tab':
        e.preventDefault();
        e.stopPropagation();
        close(true);
        break;
      default:
        if (e.key.length === 1 && /\S/.test(e.key) && !e.ctrlKey && !e.metaKey && !e.altKey) {
          const key = e.key.toLocaleLowerCase();
          const order = [...enabled.slice(pos + 1), ...enabled.slice(0, pos + 1)];
          const hit = order.find(i => entries[i].label.toLocaleLowerCase().startsWith(key));
          if (hit !== undefined) { e.preventDefault(); setFocus(hit); }
        }
    }
  };

  const choose = (entry: MenuItem) => {
    close(true);
    entry.onSelect();
  };

  const triggerProps = {
    id: triggerId,
    ref: triggerRef,
    size,
    variant,
    'aria-haspopup': 'menu' as const,
    'aria-expanded': open,
    'aria-controls': open ? menuId : undefined,
    onClick: () => (open ? close(false) : openAt('first')),
    onKeyDown: onTriggerKeyDown,
    'data-testid': triggerTestId,
  };

  return (
    <>
      {showLabel
        ? <Button {...triggerProps} icon={icon}>{label}</Button>
        : <IconButton {...triggerProps} label={label} icon={icon ?? <MoreHorizontal />} />}
      {open && createPortal(
        <div
          ref={menuRef}
          id={menuId}
          role="menu"
          aria-labelledby={triggerId}
          className="ui-menu"
          style={style}
          onKeyDown={onMenuKeyDown}
        >
          {groups.map(({ heading, from, to }) => {
            const rows = entries.slice(from, to).map((entry, offset) => (
              <MenuEntry
                key={entry.id}
                entry={entry}
                index={from + offset}
                destructive={destructiveItem !== undefined && from + offset === entries.length - 1}
                separated={items.length > 0}
                setRef={setItemRef}
                onChoose={choose}
              />
            ));
            if (heading === undefined) return rows;
            const headingId = `${base}-group-${from}`;
            return (
              <div key={headingId} role="group" aria-labelledby={headingId} className="ui-menu-group">
                <div id={headingId} role="presentation" className="ui-menu-group-heading">{heading}</div>
                {rows}
              </div>
            );
          })}
        </div>,
        document.body,
      )}
    </>
  );
}

/** One entry of the menu: an item, or a checkbox item when `checked` is set;
 *  the destructive one comes after a separator. */
function MenuEntry({ entry, index, destructive, separated, setRef, onChoose }: {
  entry: MenuItem;
  index: number;
  destructive: boolean;
  separated: boolean;
  setRef: (index: number, el: HTMLButtonElement | null) => void;
  onChoose: (entry: MenuItem) => void;
}) {
  const checkable = entry.checked !== undefined;
  return (
    <>
      {destructive && separated && <div role="separator" className="ui-menu-separator" />}
      <button
        {...newTabClickProps(entry.newTabPath)}
        ref={el => setRef(index, el)}
        type="button"
        role={checkable ? 'menuitemcheckbox' : 'menuitem'}
        aria-checked={checkable ? entry.checked : undefined}
        tabIndex={-1}
        className="ui-menu-item"
        data-destructive={destructive || undefined}
        disabled={entry.disabled}
        title={entry.hint}
        data-testid={entry.testId}
        onClick={() => onChoose(entry)}
      >
        {checkable && (
          <span className="ui-menu-item-check" aria-hidden="true">{entry.checked && <Check />}</span>
        )}
        {entry.icon && <span className="ui-menu-item-icon" aria-hidden="true">{entry.icon}</span>}
        <span>{entry.label}</span>
      </button>
    </>
  );
}
