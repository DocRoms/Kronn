import { memo, useRef, useState, type MouseEvent, type PointerEvent, type ReactNode } from 'react';
import { newTabClickProps } from '../lib/newTabNavigation';
import { FavoriteToggle } from './FavoriteToggle';
import { MatrixText } from './MatrixText';
import { Menu, type MenuItem } from './ui/Menu';
import { StatusBadge } from './ui/StatusBadge';
import type { StatusTone } from './ui/statusTones';
import './CollectionRow.css';

/** What a row getter knows about where the row is drawn. */
export interface CollectionRowState {
  selected: boolean;
  /** The section the row sits in: a row listed in two sections can say more in one. */
  sectionId: string | null;
}

/** A small icon before the title (a worktree, a shared room). */
export interface CollectionRowMarker {
  id: string;
  icon: ReactNode;
  /** Absent for a decorative icon. */
  label?: string;
}

/** Descriptive badges wrap below the metadata. Only short counts share the title. */
export interface CollectionRowBadge {
  id: string;
  text: string;
  kind?: 'count' | 'label';
  icon?: ReactNode;
  /** Accessible name and tooltip. */
  label: string;
  tone?: 'accent' | 'warning' | 'danger' | 'neutral';
  testId?: string;
}

export interface CollectionRowStatus {
  tone: StatusTone;
  label: string;
  /** Tooltip with the longer explanation. */
  hint?: string;
  icon?: ReactNode;
  testId?: string;
}

/** A swipe past the threshold runs the action; its label shows while dragging. */
export interface CollectionSwipeAction<TItem> {
  label: (item: TItem) => string;
  tone: 'info' | 'danger';
  onSwipe: (item: TItem) => void;
}

/** KT-1892 — the data a page gives for its rows; the shell draws them. Getters
 *  must be stable (useCallback): rows are memoised on them. */
export interface CollectionRowModel<TItem> {
  /** Name of the row's open button, when the title alone is not enough. */
  getAccessibleLabel?: (item: TItem) => string;
  /** KT-1893 — the title a section shows instead of `getLabel` (a run's
   *  Artifact named by its model); the label still names the row's controls. */
  getTitle?: (item: TItem, state: CollectionRowState) => string;
  getTitleHint?: (item: TItem, state: CollectionRowState) => string | undefined;
  getMarkers?: (item: TItem) => readonly CollectionRowMarker[];
  getBadges?: (item: TItem, state: CollectionRowState) => readonly CollectionRowBadge[];
  /** The one line under the title. */
  getMeta?: (item: TItem, state: CollectionRowState) => ReactNode;
  getStatus?: (item: TItem) => CollectionRowStatus | null;
  /** An interactive indicator placed before the star (a storage weight). */
  getAccessory?: (item: TItem) => ReactNode;
  /** The row's "…" menu. */
  rowActions?: (item: TItem) => readonly MenuItem[];
  /** The one destructive entry, last in the "…" menu. */
  destructiveRowAction?: (item: TItem) => MenuItem | null;
  swipe?: { right?: CollectionSwipeAction<TItem>; left?: CollectionSwipeAction<TItem> };
  /** KT-1893 — false for a row bulk selection cannot take (a built-in skill):
   *  it shows no box and opens as usual while selecting. */
  isSelectable?: (item: TItem) => boolean;
}

/** The model plus the shell-level getters every row reads. */
export interface CollectionRowBinding<TItem> extends CollectionRowModel<TItem> {
  getLabel: (item: TItem) => string;
  getItemPath: ((item: TItem) => string | null) | undefined;
  isFavorite: ((item: TItem) => boolean) | undefined;
  onToggleFavorite: ((item: TItem) => void) | undefined;
}

export interface CollectionRowViewProps<TItem> {
  item: TItem;
  id: string;
  binding: CollectionRowBinding<TItem>;
  selected: boolean;
  /** KT-1895 — selection mode: the row shows its checkbox, a click toggles
   *  it (Shift extends a range), its own actions step aside. */
  selecting: boolean;
  multiSelected: boolean;
  sectionId: string | null;
  onActivate: (item: TItem) => void;
  onToggleMulti: (id: string, range: boolean) => void;
  rowActionsLabel: string;
  selectItemLabel: string;
  addFavoriteLabel: string;
  removeFavoriteLabel: string;
}

const SWIPE_THRESHOLD = 80;
const SWIPE_REVEAL = 30;

function CollectionRowView<TItem>({
  item, id, binding, selected, selecting, multiSelected, sectionId, onActivate, onToggleMulti,
  rowActionsLabel, selectItemLabel, addFavoriteLabel, removeFavoriteLabel,
}: CollectionRowViewProps<TItem>) {
  const [offsetX, setOffsetX] = useState(0);
  const [swiping, setSwiping] = useState(false);
  const startX = useRef(0);
  const suppressNextClick = useRef(false);

  const state: CollectionRowState = { selected, sectionId };
  const label = binding.getLabel(item);
  const title = binding.getTitle?.(item, state) ?? label;
  const markers = binding.getMarkers?.(item) ?? [];
  const badges = binding.getBadges?.(item, state) ?? [];
  const meta = binding.getMeta?.(item, state);
  const status = binding.getStatus?.(item) ?? null;
  const counts: CollectionRowBadge[] = [];
  const labels: CollectionRowBadge[] = [];
  for (const badge of badges) {
    if (badge.kind === 'count' && badge.text.length <= 4) counts.push(badge);
    else labels.push(badge);
  }
  const swipe = selecting ? undefined : binding.swipe;
  const canSwipe = Boolean(swipe?.right || swipe?.left);
  const pickable = selecting && (binding.isSelectable?.(item) ?? true);

  const onPointerDown = (event: PointerEvent<HTMLButtonElement>) => {
    if (!canSwipe) return;
    // A middle or modified press opens the item in a new tab: no swipe.
    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey) return;
    startX.current = event.clientX;
    setSwiping(true);
    (event.target as HTMLElement).setPointerCapture?.(event.pointerId);
  };
  const onPointerMove = (event: PointerEvent<HTMLButtonElement>) => {
    if (!swiping) return;
    const delta = event.clientX - startX.current;
    setOffsetX(Math.sign(delta) * Math.min(Math.abs(delta) * 0.7, 120));
  };
  const onPointerUp = () => {
    if (!swiping) return;
    setSwiping(false);
    // The browser follows a gesture with a click: this branch owns it.
    suppressNextClick.current = true;
    if (offsetX > SWIPE_THRESHOLD && swipe?.right) swipe.right.onSwipe(item);
    else if (offsetX < -SWIPE_THRESHOLD && swipe?.left) swipe.left.onSwipe(item);
    else if (Math.abs(offsetX) < 5) onActivate(item);
    setOffsetX(0);
  };
  const onClick = (event: MouseEvent<HTMLButtonElement>) => {
    if (suppressNextClick.current) {
      suppressNextClick.current = false;
      return;
    }
    if (pickable) onToggleMulti(id, event.shiftKey);
    else onActivate(item);
  };

  const swipeAction = offsetX > SWIPE_REVEAL ? swipe?.right : offsetX < -SWIPE_REVEAL ? swipe?.left : undefined;
  const swipeRgb = swipeAction?.tone === 'danger' ? '--kr-error-rgb' : '--kr-info-rgb';
  const actions = selecting ? [] : binding.rowActions?.(item) ?? [];
  const destructive = selecting ? null : binding.destructiveRowAction?.(item) ?? null;
  const accessory = selecting ? null : binding.getAccessory?.(item);
  const favorite = !selecting && binding.isFavorite && binding.onToggleFavorite
    ? binding.isFavorite(item)
    : null;

  return (
    <li className="collection-row" data-row-id={id} data-selected={selected} data-multi-selected={multiSelected}>
      {canSwipe && (
        <div
          className="collection-row-swipe"
          aria-hidden="true"
          data-side={offsetX > 0 ? 'right' : 'left'}
          style={{
            background: swipeAction ? `rgba(var(${swipeRgb}), ${Math.min(Math.abs(offsetX) / 120, 0.4)})` : 'transparent',
            transition: swiping ? 'none' : undefined,
          }}
        >
          {swipeAction && <span className="collection-row-swipe-label">{swipeAction.label(item)}</span>}
        </div>
      )}
      <div
        className="collection-row-inner"
        style={canSwipe ? { transform: `translateX(${offsetX}px)`, transition: swiping ? 'none' : undefined } : undefined}
      >
        {pickable && (
          <input
            type="checkbox"
            className="collection-row-check"
            checked={multiSelected}
            // A click (or Space) with Shift extends the selection from the last box.
            onChange={event => onToggleMulti(id, (event.nativeEvent as globalThis.MouseEvent).shiftKey === true)}
            aria-label={`${label} ${selectItemLabel}`}
          />
        )}
        <button
          type="button"
          className="collection-shell-row-button collection-row-open"
          aria-current={!selecting && selected ? 'true' : undefined}
          aria-label={binding.getAccessibleLabel?.(item)}
          {...newTabClickProps(selecting ? null : binding.getItemPath?.(item))}
          onClick={onClick}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={() => { setSwiping(false); setOffsetX(0); }}
        >
          <span className="collection-row-body">
            <span className="collection-row-title">
              <span className="collection-row-name">
                {markers.map(marker => (
                  <span
                    key={marker.id}
                    className="collection-row-marker"
                    data-marker={marker.id}
                    role={marker.label ? 'img' : undefined}
                    aria-label={marker.label}
                    aria-hidden={marker.label ? undefined : true}
                    title={marker.label}
                  >{marker.icon}</span>
                ))}
                <span className="collection-row-title-text" title={binding.getTitleHint?.(item, state)}><MatrixText text={title} /></span>
                {counts.map(badge => (
                  <span
                    key={badge.id}
                    className="collection-row-badge"
                    data-tone={badge.tone ?? 'accent'}
                    data-testid={badge.testId}
                    role="img"
                    aria-label={badge.label}
                    title={badge.label}
                  >{badge.text}</span>
                ))}
              </span>
              {status && (
                <span className="collection-row-status" title={status.hint} data-testid={status.testId}>
                  <StatusBadge size="sm" tone={status.tone} icon={status.icon}>{status.label}</StatusBadge>
                </span>
              )}
            </span>
            {meta != null && meta !== false && <span className="collection-row-meta">{meta}</span>}
            {labels.length > 0 && (
              <span className="collection-row-alerts">
                {labels.map(badge => (
                  <StatusBadge
                    key={badge.id}
                    size="sm"
                    tone={badge.tone === 'accent' ? 'info' : badge.tone ?? 'neutral'}
                    icon={badge.icon}
                    role="img"
                    aria-label={badge.label}
                    title={badge.label}
                    data-testid={badge.testId}
                  >
                    {badge.text}
                  </StatusBadge>
                ))}
              </span>
            )}
          </span>
        </button>
        {(accessory || favorite !== null || actions.length > 0 || destructive) && (
          <span className="collection-row-actions">
            {accessory}
            {favorite !== null && (
              <FavoriteToggle
                active={favorite}
                onToggle={() => binding.onToggleFavorite?.(item)}
                activeLabel={removeFavoriteLabel}
                inactiveLabel={addFavoriteLabel}
                itemName={label}
              />
            )}
            {(actions.length > 0 || destructive) && (
              <Menu
                label={`${rowActionsLabel} · ${label}`}
                items={actions}
                destructiveItem={destructive ?? undefined}
                size="sm"
              />
            )}
          </span>
        )}
      </div>
    </li>
  );
}

/** KT-1892 — the one row of every collection list: title, one meta line, a
 *  status, the favourite star and the "…" menu, with the selected and
 *  multi-selected states. Memoised: a selection redraws two rows, not all. */
export const CollectionRow = memo(CollectionRowView) as typeof CollectionRowView;
