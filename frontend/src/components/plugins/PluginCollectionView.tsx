import { Clock, Copy, Download, Plug, Puzzle, RefreshCw, SearchCheck, Star, Trash2, Upload, X } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { pluginPath } from '../../lib/routes';
import type { McpConfigDisplay } from '../../types/generated';
import { CollectionShell, type CollectionMenuAction, type CollectionSectionsContext } from '../CollectionShell';
import type { CollectionRowBadge, CollectionRowModel } from '../CollectionRow';
import type { CollectionSection } from '../CollectionSection';
import { CollectionSidebarFooter } from '../CollectionSidebarFooter';
import { ContextHelp } from '../ContextHelp';
import { MatrixText } from '../MatrixText';
import { Button } from '../ui/Button';
import type { StatusTone } from '../ui/statusTones';
import { PluginDetailPanel } from './PluginDetailPanel';
import { PluginProjectOverview } from './PluginProjectOverview';
import { PluginFilterPanel } from './PluginFilterPanel';
import { PLUGIN_KIND_META } from './pluginKindMeta';
import { latestPluginTest, visibleToPluginProject, type PluginHealthState } from './pluginHealth';
import type { McpPageState } from './useMcpPageState';

const HEALTH_TONE: Record<PluginHealthState, StatusTone> = { ok: 'success', warning: 'warning', error: 'danger' };
const SORTS = [['name', 'automation.sort.name'], ['kind', 'mcp.sortKind'], ['scope', 'mcp.sortScope']] as const;

export function PluginCollectionView({ state }: { state: McpPageState }) {
  const { tp } = useT();
  const {
    t, toast, isMobile, configs,
    totalConfigs, visibleConfigs, matchingConfigs, favoriteConfigIds, toggleConfigFavorite,
    mcpSearch, setMcpSearch, selectedConfigId, setSelectedConfigId,
    selectedConfigIds, setSelectedConfigIds, handleDeleteSelectedMcpConfigs,
    sidebarOpen, setSidebarOpen,
    isBuiltinConfig, driftBySlug, healthFor,
    collapsedMcpGroups, setCollapsedMcpGroups,
    showBuiltinFallback,
    activeFilterCount, clearPluginFilters, filtersOpen, setFiltersOpen,
    mcpSort, setMcpSort, mcpSortReversed, setMcpSortReversed,
    selectedProjectId, testingProjectId, handleTestProject,
    setPortabilityMode, syncing, handlePreviewRescan,
    setShowAddMcp, setAddMcpSelected, setAddMcpSearch, addMcpTriggerRef,
  } = state;

  const copyId = (id: string) => {
    void Promise.resolve()
      .then(() => navigator.clipboard.writeText(id))
      .then(() => toast(t('disc.idCopied'), 'success'), () => toast(t('disc.idCopyFailed'), 'error'));
  };

  // Every former row feature: the health dot is the status, the warnings are badges.
  const row: CollectionRowModel<McpConfigDisplay> = {
    getAccessibleLabel: config => `${config.label} — ${t('mcp.openDetails')}`,
    getBadges: config => {
      const badges: CollectionRowBadge[] = [];
      if (isBuiltinConfig(config)) badges.push({ id: 'builtin', text: t('mcp.builtin.tileBadge'), label: t('mcp.builtin.tooltip') });
      if (config.secrets_broken) badges.push({ id: 'secrets', tone: 'warning', text: t('mcp.secretsBrokenShort'), label: t('mcp.secretsBroken') });
      if (config.auth_failure) badges.push({ id: 'token', tone: 'warning', text: t('mcp.authFailure.short'), label: t(`mcp.authFailure.title.${config.auth_failure.kind}`), testId: `mcp-token-refused-badge-${config.id}` });
      if (config.registry_drift) badges.push({ id: 'registry', tone: 'warning', text: t(config.registry_drift.orphaned ? 'mcp.registryOrphanShort' : 'mcp.registryDriftShort'), label: t('mcp.registryDrift') });
      const drift = driftBySlug[config.server_id]?.[0];
      if (drift) badges.push({
        id: 'endpoint', tone: 'warning', text: t('mcp.drift.short'), testId: `mcp-endpoint-drift-${config.server_id}`,
        label: t(drift.successes > 0 ? 'mcp.drift.sometimes' : 'mcp.drift.never', drift.failures, drift.endpoint_path, `HTTP ${drift.http_status}`),
      });
      return badges;
    },
    getMeta: config => {
      const scopes = [
        config.is_global ? t('mcp.globalAll') : null,
        config.include_general ? t('disc.general') : null,
        config.project_ids.length > 0
          ? `${config.project_ids.length} ${config.project_ids.length > 1 ? t('mcp.projectPlural') : t('mcp.project')}`
          : null,
      ].filter((label): label is string => Boolean(label));
      const kind = PLUGIN_KIND_META[config.effective_kind];
      const sync = config.host_sync === 'None'
        ? { label: t('mcp.hostScope.kronnOnly'), hint: t('mcp.hostScope.kronnOnlyHint') }
        : { label: t('mcp.hostScope.localCli'), hint: t('mcp.hostScope.localCliHint') };
      return <>
        <span>{config.server_name !== config.label ? `${config.server_name} · ` : ''}{scopes.length > 0 ? scopes.join(' · ') : t('mcp.scopeOrphanShort')}</span>
        {' · '}<span title={t(kind.rowTooltip)}>{t(kind.rowLabel)}</span>
        {config.effective_kind !== 'api' && <>{' · '}<span title={sync.hint}>{sync.label}</span></>}
        {config.env_keys.length > 0 && <>{' · '}{tp('mcp.row.keys', config.env_keys.length)}</>}
      </>;
    },
    getStatus: config => {
      const health = healthFor(config);
      return { tone: HEALTH_TONE[health], label: t(`mcp.health.${health}`), testId: 'mcp-row-health' };
    },
    rowActions: config => [{ id: 'copy-id', label: t('disc.copyId'), icon: <Copy />, onSelect: () => copyId(config.id) }],
  };

  const toggleGroup = (group: string) => setCollapsedMcpGroups(current => {
    const next = new Set(current);
    if (next.has(group)) next.delete(group); else next.add(group);
    return next;
  });
  const sections = ({ visibleItems, selectionMode }: CollectionSectionsContext<McpConfigDisplay>): CollectionSection<McpConfigDisplay>[] => {
    // A search or a selection shows every row, whatever was folded.
    const unfolded = selectionMode || mcpSearch.trim() !== '';
    const favorites = selectionMode ? [] : visibleItems.filter(config => favoriteConfigIds.has(config.id));
    const recent = selectionMode ? [] : visibleItems
      .filter(config => !favoriteConfigIds.has(config.id))
      .map(config => ({ config, testedAt: latestPluginTest(config) }))
      .filter((item): item is { config: McpConfigDisplay; testedAt: string } => item.testedAt !== null)
      .sort((left, right) => right.testedAt.localeCompare(left.testedAt))
      .slice(0, 5)
      .map(item => item.config);
    // A plugin is listed once (KT-907): the shortcuts take theirs out of the full list.
    const shortcutIds = new Set([...favorites, ...recent].map(config => config.id));
    const section = (id: string, label: string, icon: React.ReactNode, items: McpConfigDisplay[]): CollectionSection<McpConfigDisplay> => ({
      id, label, icon, items,
      collapsed: !unfolded && collapsedMcpGroups.has(id),
      onToggle: () => toggleGroup(id),
    });
    return [
      section('favorites', t('disc.favorites'), <Star size={12} />, favorites),
      section('recent', t('mcp.recentlyTested'), <Clock size={12} />, recent),
      section('all', t('mcp.allPlugins'), <Puzzle size={12} />, visibleItems.filter(config => !shortcutIds.has(config.id))),
    ].filter(entry => (entry.items?.length ?? 0) > 0);
  };

  const menuActions: CollectionMenuAction[] = [];
  if (totalConfigs > 1) {
    const sortGroup = t('automation.sort.label');
    for (const [value, labelKey] of SORTS) {
      menuActions.push({ id: `sort-${value}`, group: sortGroup, label: t(labelKey), checked: mcpSort === value, onSelect: () => setMcpSort(value) });
    }
    menuActions.push({
      id: 'sort-reverse', group: sortGroup, toggle: true, checked: mcpSortReversed,
      label: t(mcpSortReversed ? 'automation.sort.restoreDirection' : 'automation.sort.reverseDirection'),
      onSelect: () => setMcpSortReversed(value => !value),
    });
  }
  if (totalConfigs > 0) menuActions.push({ id: 'export', label: t('mcp.portability.exportTitle'), icon: <Download size={14} />, onSelect: () => setPortabilityMode('export') });
  menuActions.push({ id: 'import', label: t('mcp.portability.importTitle'), icon: <Upload size={14} />, onSelect: () => setPortabilityMode('import') });
  menuActions.push({
    id: 'rescan', label: t('mcp.rescan'), hint: t('mcp.rescanTitle'), disabled: syncing,
    icon: <RefreshCw size={14} className={syncing ? 'spin' : undefined} />,
    onSelect: () => { setSelectedConfigId(null); void handlePreviewRescan(); },
  });

  const matchingIds = new Set(matchingConfigs.map(config => config.id));
  // Filters stay reachable while one is set, even once the list is down to one plugin.
  const filtersAvailable = totalConfigs > 1 || activeFilterCount > 0;
  const testTargets = configs.filter(config => visibleToPluginProject(config, selectedProjectId));
  const testing = testingProjectId === selectedProjectId;

  return <div className="mcp-plugin-shell">
    <CollectionShell<McpConfigDisplay>
      ariaLabel={t('mcp.title')}
      getItemPath={config => pluginPath(config.id)}
      title={<><Puzzle size={17} /> <MatrixText text={t('mcp.title')} /></>}
      titleCount={totalConfigs}
      headerActions={<>
        <ContextHelp title={t('contextHelp.plugins.title')}>
          <p>{t('contextHelp.plugins.intro')}</p>
          <ul><li>{t('contextHelp.plugins.mcp')}</li><li>{t('contextHelp.plugins.api')}</li><li>{t('contextHelp.plugins.cli')}</li></ul>
          <p className="kr-context-help-agent-note">{t('contextHelp.plugins.agents')}</p>
        </ContextHelp>
        <Button
          size="sm"
          icon={<SearchCheck size={13} />}
          disabled={testing || testTargets.length === 0}
          onClick={() => handleTestProject(selectedProjectId, testTargets)}
          data-testid="mcp-list-test-all"
        >
          {t(testing ? 'mcp.testingProject' : selectedProjectId === '__all__' ? 'mcp.testAll' : 'mcp.testProject')}
        </Button>
      </>}
      createAction={{
        label: t('mcp.addTitle'),
        tourId: 'add-plugin-btn',
        onSelect: () => { setShowAddMcp(true); setAddMcpSelected(null); setAddMcpSearch(''); },
        // KT-1899 — Add is the overview's one solid action; an open plugin's Test takes over.
        primary: !selectedConfigId,
      }}
      createActionRef={addMcpTriggerRef}
      menuActions={menuActions}
      filterAction={filtersAvailable ? {
        label: t('mcp.filters'),
        onSelect: () => setFiltersOpen(open => !open),
        active: activeFilterCount > 0,
        expanded: filtersOpen,
      } : undefined}
      filterPanel={filtersAvailable && filtersOpen ? <PluginFilterPanel state={state} /> : null}
      items={visibleConfigs}
      getId={config => config.id}
      getLabel={config => config.label}
      // The page searches the plugin, its server and its projects; a selected
      // row a search hides stays selected (the shell prunes on `items`).
      itemFilter={config => matchingIds.has(config.id)}
      filterQuery={false}
      isFavorite={config => favoriteConfigIds.has(config.id)}
      onToggleFavorite={config => toggleConfigFavorite(config.id)}
      persistence={{ query: mcpSearch, onQueryChange: setMcpSearch, favoritesOnly: false, onFavoritesOnlyChange: () => {} }}
      selectedId={selectedConfigId}
      onSelect={setSelectedConfigId}
      selectedIds={selectedConfigIds}
      onSelectedIdsChange={setSelectedConfigIds}
      actions={[{
        id: 'delete',
        label: t('collection.deleteSelected'),
        icon: <Trash2 size={15} />,
        danger: true,
        disabled: selected => selected.length === 0,
        onSelect: handleDeleteSelectedMcpConfigs,
      }]}
      row={row}
      sections={sections}
      isMobile={isMobile}
      sidebarOpen={sidebarOpen}
      onSidebarOpenChange={setSidebarOpen}
      globalSearchShortcut
      showSearchClear
      showControls={false}
      labels={{
        search: t('mcp.search'), favorites: t('collection.favorites'), clearFilters: t('collection.clearFilters'),
        moreActions: t('collection.moreActions'), openCollection: t('collection.openCollection'), closeCollection: t('collection.closeCollection'),
        selectItem: t('collection.selectItem'), selectMultiple: t('collection.selectMultiple'), cancelSelection: t('collection.cancelSelection'),
        selectedCount: count => t('collection.selectedCount', count),
        rowActions: t('collection.moreActions'), addFavorite: t('disc.pin'), removeFavorite: t('disc.unpin'),
      }}
      slots={{
        sidebarFooter: <CollectionSidebarFooter label={t('mcp.sidebar.hint')} navigateLabel={t('disc.sidebar.navigate')} searchLabel={t('disc.sidebar.searchShortcut')} />,
        // KT-1898 (variant A) — a plugin opens in the centre like every detail;
        // the overview shows when none is selected.
        renderDetail: config => <div className="mcp-project-detail-layout">
          {config ? <PluginDetailPanel key={config.id} cfg={config} state={state} /> : <PluginProjectOverview state={state} />}
        </div>,
        renderEmpty: () => <div className="mcp-filter-empty">
          {t(totalConfigs > 0 ? 'mcp.filter.empty' : 'mcp.emptyList')}
          {activeFilterCount > 0 && <button type="button" className="mcp-filter-clear" onClick={clearPluginFilters}><X size={11} aria-hidden="true" />{t('collection.clearFilters')}</button>}
        </div>,
      }}
    />
    {showBuiltinFallback && <article className="mcp-installed-card mcp-installed-card-static" data-kind="mcp" data-testid="mcp-kronn-internal-card" title={t('mcp.builtin.tooltip')}>
      <div className="mcp-plugin-card-header">
        <span className="mcp-plugin-card-icon"><Plug size={16} /></span>
        <div className="mcp-plugin-card-identity"><span className="mcp-installed-name">{t('mcp.builtin.tileTitle')}</span><span className="mcp-plugin-card-server">{t('mcp.builtin.tileCat')}</span></div>
        <span className="mcp-origin-badge mcp-origin-official">{t('mcp.builtin.tileBadge')}</span>
      </div>
    </article>}
  </div>;
}
