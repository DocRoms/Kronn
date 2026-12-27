import { useT } from '../../lib/I18nContext';
import { DrawerHeader, type DrawerHeaderProps } from './DrawerHeader';
import { OverlayFrame, type OverlayFrameExtras, type OverlayProps } from './overlay';
import './Drawer.css';

export type { OverlaySize as DrawerSize } from './overlay';

/** KT-1900 — the slots of the drawer's own header (`DrawerHeader`). */
export type DrawerHeaderSlots = Omit<DrawerHeaderProps, 'title' | 'titleId' | 'onClose' | 'closeLabel' | 'closeTestId'> & {
  /** Name of the close button; defaults to "Close". */
  closeLabel?: string;
  closeTestId?: string;
};

export interface DrawerProps extends OverlayProps, Omit<OverlayFrameExtras, 'renderHeader'> {
  /** KT-1900 — a `DrawerHeader` (title, badges, actions, then the cross) in
   *  place of the plain title row; the children then draw their own body. */
  header?: DrawerHeaderSlots;
}

/** KT-1881 — a side panel over a scrim, the full height of the window at
 *  its end edge. The same contract as Dialog: role="dialog", aria-modal,
 *  named by its title, focus kept inside, Escape, the cross and the scrim
 *  close it, the focus goes back to the opener. Three widths (480, 640,
 *  960 px); it fills the screen under the first breakpoint.
 *  KT-1900 — `modal={false}`: beside the page, no scrim, not aria-modal. */
export function Drawer({ header, ...props }: DrawerProps) {
  const { t } = useT();
  const renderHeader = header ? (titleId: string) => {
    const { closeLabel, closeTestId, ...slots } = header;
    return (
      <DrawerHeader
        {...slots}
        titleId={titleId}
        title={props.title}
        onClose={props.onClose}
        closeLabel={closeLabel ?? t('ui.overlay.close')}
        {...(closeTestId !== undefined ? { closeTestId } : {})}
      />
    );
  } : undefined;
  return <OverlayFrame kind="drawer" {...props} {...(renderHeader ? { renderHeader } : {})} />;
}
