import { Fragment, type ReactNode } from 'react';
import { ChevronRight } from 'lucide-react';
import { IconButton } from './ui/IconButton';
import { Menu, type MenuItem } from './ui/Menu';
import type { StatusTone } from './ui/statusTones';
import './ui/visuallyHidden.css';
import './CollectionSection.css';

/** An icon button in a section header (join, add). */
export interface CollectionSectionTool {
  id: string;
  label: string;
  icon: ReactNode;
  onSelect: () => void;
  /** The section body the tool opens is showing. */
  expanded?: boolean;
}

/** KT-1892 — a group of rows the shell draws: favourites, recent, all, or a
 *  page group (a project, a status). Collapsible and counted; the collapsed
 *  state goes through the shell's `persistence` unless the page controls it. */
export interface CollectionSection<TItem> {
  /** Stable key, also the persisted key of its collapsed state. */
  id: string;
  label: string;
  icon?: ReactNode;
  /** Shown after the label. Defaults to the number of items. */
  count?: number | string;
  /** Accessible name of the count when the bare number is not enough. */
  countLabel?: string;
  /** Short state after the count (a run's progress). */
  meta?: string;
  metaTone?: StatusTone;
  /** Accent pill (unread), hidden at zero. */
  badge?: number;
  badgeLabel?: string;
  hint?: string;
  /** False draws a plain heading. Default true. */
  collapsible?: boolean;
  /** Controlled state, for a page whose rule is not a plain toggle. */
  collapsed?: boolean;
  onToggle?: () => void;
  items?: readonly TItem[];
  /** Rows shown before a "show more" button. */
  limit?: number;
  /** Rows each "show more" adds. Default: all the rest. */
  limitStep?: number;
  /** Nested sections, drawn before the rows. */
  sections?: readonly CollectionSection<TItem>[];
  /** A nested section drawn right under the row of that id. */
  rowSections?: ReadonlyMap<string, CollectionSection<TItem>>;
  /** The section's "…" menu. */
  actionsLabel?: string;
  actions?: readonly MenuItem[];
  destructiveAction?: MenuItem;
  tools?: readonly CollectionSectionTool[];
  /** A named dot after the heading (a connection). */
  status?: { tone: StatusTone; label: string };
  /** Content that is not a list of items (contact rows, forms). */
  body?: ReactNode;
}

export interface CollectionSectionViewProps<TItem> {
  section: CollectionSection<TItem>;
  depth: number;
  getId: (item: TItem) => string;
  isCollapsed: (section: CollectionSection<TItem>) => boolean;
  onToggle: (section: CollectionSection<TItem>) => void;
  revealed: (sectionId: string) => number;
  onReveal: (sectionId: string, count: number) => void;
  showMoreLabel: (count: number) => string;
  renderRow: (item: TItem, sectionId: string) => ReactNode;
}

/** A short visible value read out as a longer phrase (a bare count is ambiguous). */
function Spoken({ className, text, spoken }: { className: string; text: number | string; spoken?: string }) {
  if (!spoken) return <span className={className}>{text}</span>;
  return <>
    <span className={className} aria-hidden="true" title={spoken}>{text}</span>
    <span className="ui-visually-hidden">{spoken}</span>
  </>;
}

export function CollectionSectionView<TItem>(props: CollectionSectionViewProps<TItem>) {
  const { section, depth, getId, isCollapsed, onToggle, revealed, onReveal, showMoreLabel, renderRow } = props;
  const collapsible = section.collapsible !== false;
  const collapsed = collapsible && isCollapsed(section);
  const items = section.items ?? [];
  const shown = section.limit == null ? items.length : Math.max(section.limit, revealed(section.id));
  const visible = items.slice(0, shown);
  const hidden = items.length - visible.length;
  const step = Math.min(section.limitStep ?? hidden, hidden);
  // An empty string hides the count (a section whose meta already counts).
  const count = section.count ?? (section.items ? items.length : undefined);
  const heading = <>
    {collapsible && <ChevronRight size={12} className="collection-section-chevron" data-expanded={!collapsed} aria-hidden="true" />}
    {section.icon && <span className="collection-section-icon" aria-hidden="true">{section.icon}</span>}
    <span className="collection-section-label">{section.label}</span>
    {count != null && count !== '' && (
      <Spoken
        className="collection-section-count"
        text={count}
        {...(section.countLabel ? { spoken: section.countLabel } : {})}
      />
    )}
    {section.meta && <span className="collection-section-meta" data-tone={section.metaTone ?? 'neutral'}>{section.meta}</span>}
    {(section.badge ?? 0) > 0 && (
      <Spoken
        className="collection-section-badge"
        text={section.badge ?? 0}
        {...(section.badgeLabel ? { spoken: section.badgeLabel } : {})}
      />
    )}
  </>;

  return (
    <div
      className="collection-section"
      data-section-id={section.id}
      data-depth={depth}
      data-expanded={!collapsed}
    >
      <div className="collection-section-header">
        {collapsible
          ? <button type="button" className="collection-section-toggle" aria-expanded={!collapsed} title={section.hint} onClick={() => onToggle(section)}>{heading}</button>
          : <div className="collection-section-toggle" title={section.hint}>{heading}</div>}
        {section.status && (
          <span className="collection-section-status" role="status" aria-label={section.status.label} title={section.status.label} data-tone={section.status.tone} />
        )}
        {section.tools?.map(tool => (
          <IconButton
            key={tool.id}
            label={tool.label}
            icon={tool.icon}
            size="sm"
            aria-expanded={tool.expanded}
            onClick={tool.onSelect}
          />
        ))}
        {((section.actions?.length ?? 0) > 0 || section.destructiveAction) && (
          <Menu
            label={section.actionsLabel ?? section.label}
            items={section.actions ?? []}
            destructiveItem={section.destructiveAction}
            size="sm"
          />
        )}
      </div>
      {!collapsed && <>
        {section.body}
        {section.sections?.map(child => <CollectionSectionView key={child.id} {...props} section={child} depth={depth + 1} />)}
        {visible.length > 0 && (
          <ul className="collection-section-rows">
            {visible.map(item => {
              const id = getId(item);
              const nested = section.rowSections?.get(id);
              return <Fragment key={id}>
                {renderRow(item, section.id)}
                {nested && <li className="collection-section-nested"><CollectionSectionView {...props} section={nested} depth={depth + 1} /></li>}
              </Fragment>;
            })}
          </ul>
        )}
        {hidden > 0 && (
          <button type="button" className="collection-section-more" onClick={() => onReveal(section.id, shown + step)}>
            {showMoreLabel(step)}
          </button>
        )}
      </>}
    </div>
  );
}
