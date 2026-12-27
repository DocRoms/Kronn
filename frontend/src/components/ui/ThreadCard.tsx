import {
  useEffect, useId, useRef, useState,
  type ComponentPropsWithRef, type FocusEvent, type KeyboardEvent, type ReactNode, type Ref,
} from 'react';
import { ChevronDown, Loader2 } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { Button } from './Button';
import { StatusBadge } from './StatusBadge';
import type { StatusTone } from './statusTones';
import './ThreadCard.css';

/** pending: a human is awaited; resolved: decided or done; refused: declined,
 *  cancelled. A read-only card has none. */
export type ThreadCardState = 'pending' | 'resolved' | 'refused';

const STATE_TONES: Record<ThreadCardState, StatusTone> = { pending: 'warning', resolved: 'neutral', refused: 'neutral' };

export interface ThreadCardAction {
  label: string;
  onClick: () => void;
  icon?: ReactNode;
  disabled?: boolean;
  /** Running: held, marked busy, a spinner instead of the icon. */
  busy?: boolean;
  /** A secondary action only: neutral (default), ghost or danger. */
  variant?: 'neutral' | 'ghost' | 'danger';
  testId?: string;
  /** A tooltip, a description, a ref, the new-tab handlers of a link-like action. */
  buttonProps?: Omit<ComponentPropsWithRef<'button'>, 'children' | 'onClick' | 'type' | 'disabled'>;
}

export interface ThreadCardProps {
  /** What the card is (`question`, `action`…), on `data-kind`. */
  kind: string;
  icon?: ReactNode;
  /** The card's name: its heading, and the card's accessible name. */
  title: ReactNode;
  state?: ThreadCardState | undefined;
  /** The badge's words; the state's own name by default. */
  stateLabel?: string | undefined;
  /** Instead of the badge's dot: a spinner while running, a cross when failed. */
  stateIcon?: ReactNode;
  /** After the badge: the lot it blocks, the project it targets. */
  meta?: ReactNode;
  /** The one line a folded card shows: the answer, the reason, the result. */
  summary?: ReactNode;
  /** A read-only card that folds like a resolved one. */
  foldable?: boolean;
  /** A folded card opens unfolded. */
  defaultExpanded?: boolean;
  /** Controlled fold, for a body that must not work while folded (polling). */
  expanded?: boolean | undefined;
  onExpandedChange?: (expanded: boolean) => void;
  /** The secondary actions, in order, left of the primary. */
  actions?: readonly ThreadCardAction[];
  /** The one main action, last on the right; Ctrl/Cmd+Enter in a field of the body runs it. */
  primary?: ThreadCardAction | undefined;
  /** Before the actions in the footer: an error, what was sent. */
  footerNote?: ReactNode;
  children?: ReactNode;
  as?: 'section' | 'article';
  /** The caller's finer state (`answered`, `declined`…), on `data-detail`. */
  detail?: string;
  className?: string;
  testId?: string;
  ref?: Ref<HTMLElement>;
}

const FIELD = 'input, textarea, select';

/** KT-1903 — the one shell of a card in a discussion thread: icon, title and
 *  state badge; a free body; secondary actions then the primary, on the right.
 *  A resolved or refused card folds to one line that unfolds it. */
export function ThreadCard({
  kind, icon, title, state, stateLabel, stateIcon, meta, summary, foldable = false, defaultExpanded = false,
  expanded: controlled, onExpandedChange, actions = [], primary, footerNote, children, as: Tag = 'section',
  detail, className, testId, ref,
}: ThreadCardProps) {
  const { t } = useT();
  const titleId = useId();
  const bodyId = useId();
  const folds = foldable || state === 'resolved' || state === 'refused';
  const [ownExpanded, setOwnExpanded] = useState(defaultExpanded);
  const expanded = controlled ?? ownExpanded;
  const open = !folds || expanded;
  const setExpanded = (next: boolean) => {
    if (controlled === undefined) setOwnExpanded(next);
    onExpandedChange?.(next);
  };

  // Focus inside the card that a resolution removes (the button pressed
  // unmounts) lands on the folded line instead of the page's top.
  const focusInside = useRef(false);
  const disclosureRef = useRef<HTMLButtonElement>(null);
  const shellRef = useRef<HTMLElement | null>(null);
  const previousState = useRef(state);
  useEffect(() => {
    const before = previousState.current;
    previousState.current = state;
    if (before !== 'pending' || state === 'pending' || !focusInside.current) return;
    const active = document.activeElement;
    if (active && active !== document.body) return;
    (disclosureRef.current ?? shellRef.current)?.focus();
  }, [state]);

  const onFocus = () => { focusInside.current = true; };
  // A blur to nowhere (a disabled or removed button) keeps the card's claim.
  const onBlur = (e: FocusEvent<HTMLElement>) => {
    const next = e.relatedTarget as Node | null;
    if (next && !e.currentTarget.contains(next)) focusInside.current = false;
  };

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key !== 'Enter' || !(e.ctrlKey || e.metaKey) || !primary) return;
    if (!(e.target instanceof Element) || !e.target.matches(FIELD)) return;
    e.preventDefault();
    if (!primary.disabled && !primary.busy) primary.onClick();
  };

  const setRefs = (node: HTMLElement | null) => {
    shellRef.current = node;
    if (typeof ref === 'function') ref(node);
    else if (ref) ref.current = node;
  };

  const hasFooter = Boolean(primary || actions.length > 0 || footerNote);
  return (
    <Tag
      ref={setRefs}
      // Focusable by script only: the fallback target when a resolution removes the focus.
      tabIndex={-1}
      className={className ? `ui-thread-card ${className}` : 'ui-thread-card'}
      data-kind={kind}
      data-state={state}
      data-detail={detail}
      data-expanded={folds ? expanded : undefined}
      data-testid={testId}
      aria-labelledby={titleId}
      onFocus={onFocus}
      onBlur={onBlur}
      onKeyDown={onKeyDown}
    >
      <header className="ui-thread-card-head">
        {icon && <span className="ui-thread-card-icon" aria-hidden="true">{icon}</span>}
        <h2 id={titleId} className="ui-thread-card-title">{title}</h2>
        {state && (
          <StatusBadge tone={STATE_TONES[state]} icon={stateIcon} className="ui-thread-card-state">
            {stateLabel ?? t(`ui.threadCard.state.${state}`)}
          </StatusBadge>
        )}
        {meta && <span className="ui-thread-card-meta">{meta}</span>}
        {folds && (
          <button
            ref={disclosureRef}
            type="button"
            className="ui-thread-card-disclosure"
            aria-expanded={expanded}
            aria-controls={bodyId}
            data-testid="thread-card-disclosure"
            onClick={() => setExpanded(!expanded)}
          >
            <span className="ui-thread-card-summary">{summary ?? t('ui.threadCard.details')}</span>
            <ChevronDown className="ui-thread-card-chevron" aria-hidden="true" />
          </button>
        )}
      </header>
      <div id={bodyId} className="ui-thread-card-fold" hidden={!open}>
        {children !== undefined && children !== null && children !== false && (
          <div className="ui-thread-card-body">{children}</div>
        )}
        {hasFooter && (
          <footer className="ui-thread-card-footer">
            {footerNote && <div className="ui-thread-card-note">{footerNote}</div>}
            <div className="ui-thread-card-actions">
              {actions.map(action => <CardButton key={action.label} action={action} variant={action.variant ?? 'neutral'} />)}
              {primary && <CardButton action={primary} variant="neutral" primary />}
            </div>
          </footer>
        )}
      </div>
    </Tag>
  );
}

function CardButton({ action, variant, primary = false }: {
  action: ThreadCardAction;
  variant: 'neutral' | 'ghost' | 'danger';
  primary?: boolean;
}) {
  return (
    <Button
      {...action.buttonProps}
      // KT-1899 — tinted, not solid: the composer's Send is the thread's one solid button.
      className={primary ? 'ui-thread-card-primary' : undefined}
      data-primary={primary || undefined}
      size="sm"
      variant={variant}
      icon={action.busy ? <Loader2 className="spin" /> : action.icon}
      disabled={action.disabled || action.busy}
      aria-busy={action.busy || undefined}
      data-testid={action.testId}
      onClick={action.onClick}
    >
      {action.label}
    </Button>
  );
}
