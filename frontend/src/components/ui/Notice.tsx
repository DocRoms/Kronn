import type { ComponentPropsWithRef, ReactNode } from 'react';
import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { Button } from './Button';
import { IconButton } from './IconButton';
import type { NoticeTone } from './feedbackKinds';
import './Notice.css';

const ICONS: Record<NoticeTone, ReactNode> = {
  info: <Info />,
  warning: <TriangleAlert />,
  danger: <CircleAlert />,
  success: <CircleCheck />,
};

export interface NoticeAction {
  label: string;
  onClick: () => void;
  icon?: ReactNode;
  testId?: string | undefined;
  /** `disabled` while busy, a tooltip, the new-tab handlers of a link-like action. */
  buttonProps?: Omit<ComponentPropsWithRef<'button'>, 'children' | 'onClick' | 'type'>;
}

export interface NoticeProps {
  tone: NoticeTone;
  /** A short first line in bold. */
  title?: ReactNode;
  /** What happened or what to know, in words: the colour never carries it alone. */
  children: ReactNode;
  /** The action that answers the notice ("Retry", "Open the settings"); a
   *  list only when the notice offers a real choice. */
  action?: NoticeAction | NoticeAction[] | undefined;
  /** Makes the notice dismissible: a cross named "Dismiss" calls it. */
  onDismiss?: (() => void) | undefined;
  className?: string | undefined;
  testId?: string;
}

/** KT-1883 — a message inside the page it concerns, in its one notice slot
 *  (under the page header, above the content). The tone is on the icon, the
 *  border and the tint; the text stays in a text colour. A danger notice is an
 *  alert (read at once), the others a polite status. */
export function Notice({ tone, title, children, action, onDismiss, className, testId }: NoticeProps) {
  const { t } = useT();
  const actions = action ? [action].flat() : [];
  return (
    <div
      className={className ? `ui-notice ${className}` : 'ui-notice'}
      data-tone={tone}
      data-testid={testId}
      role={tone === 'danger' ? 'alert' : 'status'}
    >
      <span className="ui-notice-icon" aria-hidden="true">{ICONS[tone]}</span>
      <div className="ui-notice-body">
        {title && <p className="ui-notice-title">{title}</p>}
        <div className="ui-notice-message">{children}</div>
        {actions.length > 0 && (
          <div className="ui-notice-actions">
            {actions.map(item => (
              <Button key={item.label} {...item.buttonProps} size="sm" icon={item.icon} data-testid={item.testId} onClick={item.onClick}>
                {item.label}
              </Button>
            ))}
          </div>
        )}
      </div>
      {onDismiss && (
        <IconButton className="ui-notice-dismiss" size="sm" label={t('ui.notice.dismiss')} icon={<X />} onClick={onDismiss} />
      )}
    </div>
  );
}
