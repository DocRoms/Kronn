// KT-1900 — the one registry of the side panels each detail declares. The
// panel holds what describes the object (properties, history, links); what
// the user works on stays in the centre, so a panel never repeats a centre
// tab. A detail with nothing to describe declares none and shows no Details.
import type { ReactNode } from 'react';
import { SidePanelShell, type SidePanelShellProps } from './SidePanelShell';
import { detailPanelDomId } from './useDetailPanel';

/** Every detail's panels, in rail order. Kept unexported: a component file
 *  exporting an object breaks Fast Refresh (react/only-export-components). */
const DETAIL_PANELS = {
  discussion: ['settings', 'access', 'plan', 'assets', 'notes', 'git', 'terminal'],
  workflow: ['details', 'versions'],
  project: ['properties', 'audits'],
  task: ['activity'],
  artifact: ['sync', 'details'],
  quickPrompt: ['versions'],
  // Their centre already shows everything that describes them.
  plugin: [],
  quickApi: [],
  quickExec: [],
} as const satisfies Record<string, readonly string[]>;

export type DetailKind = keyof typeof DETAIL_PANELS;
export type DetailPanelId<K extends DetailKind> = (typeof DETAIL_PANELS)[K][number];

/** One panel: its rail entry and what it draws. */
export interface DetailPanel {
  label: string;
  /** The rail entry's tooltip; defaults to the label. */
  description?: string;
  icon: ReactNode;
  badge?: ReactNode;
  render: () => ReactNode;
}

/** Each declared panel, or null when the object does not offer it now. */
export type DetailPanels<K extends DetailKind> = { [P in DetailPanelId<K>]: DetailPanel | null };

export interface DetailSidePanelProps<K extends DetailKind>
  extends Omit<SidePanelShellProps, 'items' | 'children' | 'activeId' | 'onSelect'> {
  kind: K;
  panels: DetailPanels<K>;
  activeId: DetailPanelId<K>;
  onSelect: (id: DetailPanelId<K>) => void;
}

/** The detail's side panel: the shared shell, its rail built from the registry. */
export function DetailSidePanel<K extends DetailKind>({
  kind, panels, activeId, onSelect, id, testId, ...shell
}: DetailSidePanelProps<K>) {
  const ids = DETAIL_PANELS[kind] as readonly DetailPanelId<K>[];
  const offered = ids.filter(panelId => panels[panelId]);
  const active = panels[activeId];
  return (
    <SidePanelShell
      {...shell}
      id={id ?? detailPanelDomId(kind)}
      testId={testId ?? `detail-panel-${kind}`}
      items={offered.map(panelId => {
        const panel = panels[panelId] as DetailPanel;
        return {
          id: panelId,
          label: panel.label,
          icon: panel.icon,
          ...(panel.description === undefined ? {} : { description: panel.description }),
          ...(panel.badge === undefined ? {} : { badge: panel.badge }),
        };
      })}
      activeId={activeId}
      onSelect={panelId => onSelect(panelId as DetailPanelId<K>)}
    >
      {active?.render()}
    </SidePanelShell>
  );
}
