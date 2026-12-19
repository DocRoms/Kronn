import { useCallback, useId, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { CircleHelp, X } from 'lucide-react';
import { placeFocus } from '../hooks/useDialogFocus';
import { useAnchoredLayer } from './ui/useAnchoredLayer';
import './ContextHelp.css';

interface ContextHelpProps {
  title: string;
  children: ReactNode;
  align?: 'start' | 'end';
}

/**
 * Small, reusable explanation panel for product concepts that are difficult to
 * infer from a label alone. It stays opt-in so help does not crowd experienced
 * users, while remaining keyboard accessible and dismissible.
 *
 * KT-2327 — an anchored layer in <body> (`useAnchoredLayer`): a sidebar that
 * clips its overflow no longer cuts it, and it stays in the window by its « ? ».
 */
export function ContextHelp({
  title,
  children,
  align = 'start',
}: ContextHelpProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const titleId = useId();
  const close = useCallback(() => setOpen(false), []);
  const { ref: layerRef, style } = useAnchoredLayer<HTMLElement>({
    anchorRef: triggerRef, open, placement: 'bottom', align, onClose: close,
  });
  const closeAndRestoreFocus = () => {
    close();
    placeFocus(triggerRef.current);
  };

  return (
    <div className="kr-context-help" data-align={align}>
      <button
        ref={triggerRef}
        type="button"
        className="kr-context-help-trigger"
        title={title}
        aria-label={title}
        aria-expanded={open}
        aria-controls={open ? `${titleId}-panel` : undefined}
        onClick={() => setOpen(current => !current)}
      >
        <CircleHelp size={14} />
      </button>
      {open && createPortal(
        <section
          ref={layerRef}
          id={`${titleId}-panel`}
          className="kr-context-help-panel"
          role="dialog"
          aria-labelledby={titleId}
          style={style}
        >
          <header>
            <strong id={titleId}><CircleHelp size={13} /> {title}</strong>
            <button
              type="button"
              onClick={closeAndRestoreFocus}
              aria-label={`× ${title}`}
            >
              <X size={13} />
            </button>
          </header>
          <div className="kr-context-help-content">{children}</div>
        </section>,
        document.body,
      )}
    </div>
  );
}
