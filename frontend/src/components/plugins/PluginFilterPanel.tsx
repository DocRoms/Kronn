import { X } from 'lucide-react';
import type { McpPageState } from './useMcpPageState';

/** KT-1893 — the Kind / Project / Health / Local sync filters, opened by the
 *  list's filter button (`CollectionShell`'s `filterPanel`). */
export function PluginFilterPanel({ state }: { state: McpPageState }) {
  const {
    t, projects,
    mcpKindFilter, setMcpKindFilter,
    selectedProjectId, setSelectedProjectId,
    mcpHealthFilter, setMcpHealthFilter, mcpSyncFilter, setMcpSyncFilter,
    activeFilterCount, clearPluginFilters,
  } = state;

  return (
    <div id="mcp-filter-options" className="collection-shell-search-options">
      <div className="mcp-filter-stack">
        <label className="mcp-filter-field">
          <span>{t('mcp.kindFilter.label')}</span>
          <select
            value={mcpKindFilter}
            onChange={event => setMcpKindFilter(event.target.value as typeof mcpKindFilter)}
            aria-label={t('mcp.filterKind')}
          >
            <option value="all">{t('mcp.kindFilter.all')}</option>
            <option value="mcp">{t('mcp.kindFilter.mcp')}</option>
            <option value="api">{t('mcp.kindFilter.api')}</option>
            <option value="cli">{t('mcp.kindFilter.cli')}</option>
          </select>
        </label>
        <label className="mcp-filter-field">
          <span>{t('mcp.filter.project')}</span>
          <select
            value={selectedProjectId}
            onChange={event => setSelectedProjectId(event.target.value)}
            aria-label={t('mcp.filter.project')}
          >
            <option value="__all__">{t('mcp.filter.projectAll')}</option>
            <option value="__none__">{t('disc.noProject')}</option>
            {projects.map(project => <option key={project.id} value={project.id}>{project.name}</option>)}
          </select>
        </label>
        <label className="mcp-filter-field">
          <span>{t('mcp.filter.health')}</span>
          <select
            value={mcpHealthFilter}
            onChange={event => setMcpHealthFilter(event.target.value as typeof mcpHealthFilter)}
            aria-label={t('mcp.filter.health')}
          >
            <option value="all">{t('mcp.filter.healthAll')}</option>
            <option value="error">{t('mcp.health.error')}</option>
            <option value="warning">{t('mcp.health.warning')}</option>
            <option value="ok">{t('mcp.health.ok')}</option>
          </select>
        </label>
        <label className="mcp-filter-field">
          <span>{t('mcp.filter.sync')}</span>
          <select
            value={mcpSyncFilter}
            onChange={event => setMcpSyncFilter(event.target.value as typeof mcpSyncFilter)}
            aria-label={t('mcp.filter.sync')}
          >
            <option value="all">{t('mcp.filter.syncAll')}</option>
            <option value="local">{t('mcp.filter.syncLocal')}</option>
            <option value="none">{t('mcp.filter.syncNone')}</option>
          </select>
        </label>
        {activeFilterCount > 0 && (
          <button type="button" className="mcp-filter-clear" onClick={clearPluginFilters}>
            <X size={11} aria-hidden="true" />{t('collection.clearFilters')}
          </button>
        )}
      </div>
    </div>
  );
}
