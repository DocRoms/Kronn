import { Fragment, useEffect, useRef, type ReactNode, type Ref } from 'react';
import { ArrowLeft, PanelRightOpen } from 'lucide-react';
import { layerAbove } from '../../hooks/useDialogFocus';
import { useT } from '../../lib/I18nContext';
import { Button } from './Button';
import { HeaderFrame, type HeaderSlots } from './headerFrame';
import { hasSlot } from './headerKinds';
import { IconButton } from './IconButton';
import { Menu, type MenuItem } from './Menu';
import './DetailHeader.css';

export interface DetailHeaderDetails {
  /** Opens (or closes) the detail's side panel. */
  onToggle: () => void;
  /** Whether that panel shows, for `aria-expanded`. */
  expanded: boolean;
  /** Id of the side panel, for `aria-controls`. */
  controls?: string;
  testId?: string;
  buttonRef?: Ref<HTMLButtonElement>;
}

export interface DetailHeaderMenu {
  /** Name of the trigger; defaults to "More actions". */
  label?: string;
  items: readonly MenuItem[];
  /** Delete, required: on every detail it is the menu's last item. */
  destructiveItem: MenuItem;
  triggerTestId?: string;
}

export interface DetailHeaderProps extends HeaderSlots {
  /** Back to the list; drawn under the first breakpoint only. */
  onBack?: (() => void) | undefined;
  /** The object's icon or emoji, in a tile before the title. */
  icon?: ReactNode;
  /** The favourite toggle, right after the title. */
  favorite?: ReactNode;
  /** The copyable id chip, after the favourite. */
  idChip?: ReactNode;
  /** The screen's one primary action. */
  primaryAction?: ReactNode;
  /** At most two neutral actions; the rest goes in the menu. */
  secondaryActions?: readonly [ReactNode?, ReactNode?];
  /** "Details", where the detail has a side panel. */
  details?: DetailHeaderDetails | undefined;
  /** The "…" menu, Delete last. */
  menu?: DetailHeaderMenu | undefined;
  /** Escape leaves the detail: a centre detail draws no cross. */
  onClose?: (() => void) | undefined;
}

function editable(target: EventTarget | null): boolean {
  return target instanceof HTMLElement
    && (target.isContentEditable || target.matches('input, textarea, select, [contenteditable="true"]'));
}

/** "Details": a toggle for the detail's side panel. */
function DetailsToggle({ onToggle, expanded, controls, testId, buttonRef }: DetailHeaderDetails) {
  const { t } = useT();
  return (
    <Button
      ref={buttonRef}
      icon={<PanelRightOpen />}
      aria-expanded={expanded}
      aria-controls={controls}
      title={t(expanded ? 'ui.detail.detailsHide' : 'ui.detail.detailsShow')}
      data-testid={testId}
      onClick={onToggle}
    >
      {t('ui.detail.details')}
    </Button>
  );
}

/** KT-1884 / KT-1898 — the header of the object a list opens, the page's
 *  `h1`. Slots, left to right: back (narrow screens), icon, title, favourite,
 *  id, status; then the primary action, two secondary ones, "Details" and the
 *  "…" menu whose last item is Delete. Under 640 px it wraps: the full title,
 *  then the identity, then every action. */
export function DetailHeader({
  onBack, icon, favorite, idChip, primaryAction, secondaryActions, details, menu, onClose,
  leading, meta, actions, ...slots
}: DetailHeaderProps) {
  const { t } = useT();
  const closeRef = useRef(onClose);
  useEffect(() => { closeRef.current = onClose; });

  const listens = Boolean(onClose);
  useEffect(() => {
    if (!listens) return;
    const onKeyDown = (event: KeyboardEvent) => {
      // A key a field, a menu or a dialog already owns does not leave the detail.
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
      if (editable(event.target) || layerAbove(document.body)) return;
      closeRef.current?.();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [listens]);

  const lead = (onBack || hasSlot(icon) || hasSlot(leading)) ? <>
    {onBack && <IconButton className="ui-detail-header-back" label={t('ui.detail.back')} icon={<ArrowLeft />} onClick={onBack} />}
    {hasSlot(leading) && leading}
    {hasSlot(icon) && <span className="ui-detail-header-icon" aria-hidden="true">{icon}</span>}
  </> : null;

  const identity = (hasSlot(favorite) || hasSlot(idChip) || hasSlot(meta)) ? <>{favorite}{idChip}{meta}</> : null;

  const secondary = (secondaryActions ?? []).filter(hasSlot);
  const hasActions = hasSlot(primaryAction) || secondary.length > 0 || hasSlot(actions) || details || menu;
  const allActions = hasActions ? <>
    {primaryAction}
    {secondary.map((action, i) => <Fragment key={i}>{action}</Fragment>)}
    {actions}
    {details && <DetailsToggle {...details} />}
    {menu && (
      <Menu
        label={menu.label ?? t('ui.detail.more')}
        items={menu.items}
        destructiveItem={menu.destructiveItem}
        variant="neutral"
        triggerTestId={menu.triggerTestId}
      />
    )}
  </> : null;

  return (
    <HeaderFrame
      kind="detail"
      {...slots}
      leading={lead}
      meta={identity}
      actions={allActions}
    />
  );
}
