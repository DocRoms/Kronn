import { useCallback, useLayoutEffect, useRef } from 'react';
import { useLocation, useParams } from 'react-router';
import { useKronnNavigate } from '../hooks/useKronnNavigate';
import { isUsable } from '../lib/constants';
import { useDashboardContext } from '../lib/dashboardContext';
import { pluginsProjectFromSearch, type SelectionReason } from '../lib/routes';
import { McpPage } from '../pages/McpPage';

export function PluginsRoute() {
  const ctx = useDashboardContext();
  const nav = useKronnNavigate();
  // The address owns the open config: `/plugins/<id>` is the selection, and
  // picking or closing one is a step Back can undo.
  const { configId } = useParams<{ configId?: string }>();
  const addressed = useRef(configId);
  useLayoutEffect(() => { addressed.current = configId; }, [configId]);
  const selectConfig = useCallback((id: string | null, reason: SelectionReason) => {
    if (id === (addressed.current ?? null)) return;
    if (id) nav.toPlugin(id);
    else nav.toPage('mcps', { replace: reason === 'restore' });
  }, [nav]);
  // `?project=<id>` becomes the list's project filter, then leaves the address
  // so a later reload keeps the filter the reader chose since.
  const arrivalProjectId = pluginsProjectFromSearch(useLocation().search);
  const dropArrivalProject = useCallback(() => {
    const id = addressed.current;
    if (id) nav.toPlugin(id, { replace: true });
    else nav.toPage('mcps', { replace: true });
  }, [nav]);
  return (
    <McpPage
      projects={ctx.projects}
      mcpOverview={ctx.mcpOverview}
      mcpRegistry={ctx.mcpRegistry}
      refetchMcps={ctx.refetchMcps}
      overviewLoaded={ctx.mcpOverviewLoaded}
      loadState={ctx.mcpOverviewLoadState}
      selectedConfigId={configId ?? null}
      onSelectedConfigChange={selectConfig}
      arrivalProjectId={arrivalProjectId}
      onArrivalProjectApplied={dropArrivalProject}
      installedAgentTypes={ctx.agents.filter(isUsable).map(a => a.agent_type)}
      {...(ctx.configLanguage == null ? {} : { configLanguage: ctx.configLanguage })}
    />
  );
}
