import { Clock, Copy, Download, Loader2, Plug, Puzzle, RefreshCw, SearchCheck, Star, Trash2, Upload } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import { pluginPath } from '../../lib/routes';
import type { McpConfigDisplay } from '../../types/generated';
import { CollectionShell, type CollectionFilterGroup, type CollectionLoadState, type CollectionMenuAction, type CollectionSectionsContext, type CollectionSortOption } from '../CollectionShell';
import type { CollectionRowBadge, CollectionRowModel } from '../CollectionRow';
import type { CollectionSection } from '../CollectionSection';
import { CollectionSidebarFooter } from '../CollectionSidebarFooter';
import { ContextHelp } from '../ContextHelp';
import { MatrixText } from '../MatrixText';
import { IconButton } from '../ui/IconButton';
import type { StatusTone } from '../ui/statusTones';
import { PluginDetailPanel } from './PluginDetailPanel';
import { PluginProjectOverview } from './PluginProjectOverview';
import { PLUGIN_KIND_META } from './pluginKindMeta';
import { envKeyLabel, latestPluginTest, visibleToPluginProject, type PluginHealthState } from './pluginHealth';
import type { McpPageState } from './useMcpPageState';
import { SMART_SECTIONS_MIN_ITEMS } from '../../lib/constants';

const HEALTH_TONE: Record<PluginHealthState, StatusTone> = { ok: 'success', warning: 'warning', error: 'danger' };
const SORT_LABEL_KEYS = { name: 'automation.sort.name', kind: 'mcp.sortKind', scope: 'mcp.sortScope' } as const;

export function PluginCollectionView({ state, loadState }: { state: McpPageState; loadState?: CollectionLoadState | undefined }) {
  const { tp } = useT();
  const {
    t, toast, isMobile, configs,
    totalConfigs, visibleConfigs, matchingConfigs, isConfigFavorite, toggleConfigFavorite,
    mcpSearch, setMcpSearch, selectedConfigId, setSelectedConfigId,
    selectedConfigIds, setSelectedConfigIds, handleDeleteSelectedMcpConfigs,
    sidebarOpen, setSidebarOpen,
    isBuiltinConfig, driftBySlug, securityByConfig, healthFor,
    collapsedMcpGroups, setCollapsedMcpGroups,
    showBuiltinFallback, refetchMcps,
    pluginView, projects,
    mcpSort, mcpSortReversed, mcpKindFilter, mcpHealthFilter, mcpSyncFilter,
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
      // KT-2257 — what was found, or what could not be scanned, is a badge; "no signal" stays in
      // the detail. The tools drift is its own badge, whatever the report says.
      const security = securityByConfig[config.id];
      const report = security?.report;
      if (report?.state === 'blocked' || report?.state === 'flagged') badges.push({ id: 'scan', tone: report.state === 'blocked' ? 'danger' : 'warning', text: t(`scan.short.${report.state}`), label: t(`scan.state.${report.state}`), testId: `mcp-scan-badge-${config.id}` });
      else if (report?.state === 'unscanned' && report.incomplete_reasons.length > 0) badges.push({ id: 'scan', tone: 'neutral', text: t('scan.short.incomplete'), label: t('scan.state.unscanned'), testId: `mcp-scan-badge-${config.id}` });
      if (security?.tools?.drifted) badges.push({ id: 'tools-drift', tone: 'warning', text: t('scan.tools.driftedShort'), label: t('scan.tools.driftedLabel'), testId: `mcp-tools-drift-badge-${config.id}` });
      const drift = driftBySlug[config.server_id]?.[0];
      if (drift) badges.push({
        id: 'endpoint', tone: 'warning', text: t('mcp.drift.short'), testId: `mcp-endpoint-drift-${config.server_id}`,
        label: tp(drift.successes > 0 ? 'mcp.drift.sometimes' : 'mcp.drift.never', drift.failures, drift.endpoint_path, `HTTP ${drift.http_status}`),
      });
      return badges;
    },
    getMeta: config => {
      const scopes = [
        config.is_global ? t('mcp.globalAll') : null,
        config.include_general ? t('disc.general') : null,
        config.project_ids.length > 0
          ? tp('mcp.projectCount', config.project_ids.length)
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
      // KT-2355 — a launch to fix or to approve runs nowhere: that is the row's status.
      if (config.env_invalid != null) return { tone: 'danger', label: t('mcp.envInvalid.short'), hint: t('mcp.envInvalid.title', envKeyLabel(config.env_invalid)), testId: `mcp-env-invalid-badge-${config.id}` };
      if (config.launch_review) return { tone: 'warning', label: t('mcp.launchApproval.short'), hint: t('mcp.launchApproval.title'), testId: `mcp-launch-unapproved-badge-${config.id}` };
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
    const favorites = selectionMode ? [] : visibleItems.filter(isConfigFavorite);
    // As in Projects and Discussions: a recent section only on a large catalogue (KT-2335).
    const smart = !selectionMode && totalConfigs >= SMART_SECTIONS_MIN_ITEMS;
    const recent = !smart ? [] : visibleItems
      .filter(config => !isConfigFavorite(config))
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

  // KT-1894 — the Kind / Project / Health / Local sync filters; the page
  // applies them (`visibleConfigs`), the Project one also scopes "Test all".
  const filters: CollectionFilterGroup<McpConfigDisplay>[] = [
    {
      id: 'kind', label: t('mcp.kindFilter.label'), anyLabel: t('mcp.kindFilter.all'),
      options: (['mcp', 'api', 'cli'] as const).map(value => ({ value, label: t(`mcp.kindFilter.${value}`) })),
    },
    {
      id: 'project', label: t('mcp.filter.project'), anyLabel: t('mcp.filter.projectAll'),
      options: [{ value: '__none__', label: t('disc.noProject') }, ...projects.map(project => ({ value: project.id, label: project.name }))],
    },
    {
      id: 'health', label: t('mcp.filter.health'), anyLabel: t('mcp.filter.healthAll'),
      options: (['error', 'warning', 'ok'] as const).map(value => ({ value, label: t(`mcp.health.${value}`) })),
    },
    {
      id: 'sync', label: t('mcp.filter.sync'), anyLabel: t('mcp.filter.syncAll'),
      options: [{ value: 'local', label: t('mcp.filter.syncLocal') }, { value: 'none', label: t('mcp.filter.syncNone') }],
    },
  ];
  // A saved project that no longer exists reads as "all" (`selectedProjectId`).
  const filterValues: Record<string, string> = {};
  if (mcpKindFilter !== 'all') filterValues['kind'] = mcpKindFilter;
  if (selectedProjectId !== '__all__') filterValues['project'] = selectedProjectId;
  if (mcpHealthFilter !== 'all') filterValues['health'] = mcpHealthFilter;
  if (mcpSyncFilter !== 'all') filterValues['sync'] = mcpSyncFilter;
  const sorts: CollectionSortOption[] = (['name', 'kind', 'scope'] as const).map(value => ({ value, label: t(SORT_LABEL_KEYS[value]) }));
  const menuActions: CollectionMenuAction[] = [];
  if (totalConfigs > 0) menuActions.push({ id: 'export', label: t('mcp.portability.exportTitle'), icon: <Download size={14} />, onSelect: () => setPortabilityMode('export') });
  menuActions.push({ id: 'import', label: t('mcp.portability.importTitle'), icon: <Upload size={14} />, onSelect: () => setPortabilityMode('import') });
  menuActions.push({
    id: 'rescan', label: t('mcp.rescan'), hint: t('mcp.rescanTitle'), disabled: syncing,
    icon: <RefreshCw size={14} className={syncing ? 'spin' : undefined} />,
    onSelect: () => { setSelectedConfigId(null); void handlePreviewRescan(); },
  });

  const matchingIds = new Set(matchingConfigs.map(config => config.id));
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
        {/* An icon like its neighbours: a labelled button left the title no room. */}
        <IconButton
          label={t(testing ? 'mcp.testingProject' : selectedProjectId === '__all__' ? 'mcp.testAll' : 'mcp.testProject')}
          icon={testing ? <Loader2 className="spin" /> : <SearchCheck />}
          variant="neutral"
          disabled={testing || testTargets.length === 0}
          onClick={() => handleTestProject(selectedProjectId, testTargets)}
          data-testid="mcp-list-test-all"
        />
      </>}
      createAction={{
        label: t('mcp.addTitle'),
        tourId: 'add-plugin-btn',
        onSelect: () => { setShowAddMcp(true); setAddMcpSelected(null); setAddMcpSearch(''); },
      }}
      // KT-2262 — no nothing-selected state: with nothing open the detail is the overview.
      empty={{
        firstUse: { title: t('mcp.empty.title'), description: t('mcp.empty.description') },
        noResult: { title: t('mcp.filter.empty') },
      }}
      loadState={loadState}
      onRetryLoad={refetchMcps}
      createActionRef={addMcpTriggerRef}
      menuActions={menuActions}
      filters={filters}
      sorts={sorts}
      items={visibleConfigs}
      getId={config => config.id}
      getLabel={config => config.label}
      // The page searches the plugin, its server and its projects; a selected
      // row a search hides stays selected (the shell prunes on `items`).
      itemFilter={config => matchingIds.has(config.id)}
      filterQuery={false}
      isFavorite={isConfigFavorite}
      onToggleFavorite={config => void toggleConfigFavorite(config)}
      persistence={{
        query: mcpSearch, onQueryChange: setMcpSearch,
        favoritesOnly: pluginView.view.favoritesOnly, onFavoritesOnlyChange: pluginView.setFavoritesOnly,
        filterValues, onFilterValueChange: pluginView.setFilter,
        sort: mcpSort, onSortChange: pluginView.setSort,
        sortReversed: mcpSortReversed, onSortReversedChange: pluginView.setSortReversed,
      }}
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
        confirm: selected => ({
          title: tp('mcp.bulk.deleteTitle', selected.length),
          confirmLabel: tp('mcp.bulk.deleteAction', selected.length),
          message: t('collection.confirm.irreversible'),
        }),
        onSelect: handleDeleteSelectedMcpConfigs,
      }]}
      row={row}
      sections={sections}
      isMobile={isMobile}
      sidebarOpen={sidebarOpen}
      onSidebarOpenChange={setSidebarOpen}
      globalSearchShortcut
      labels={{
        search: t('mcp.search'), favorites: t('collection.favorites'),
        moreActions: t('collection.moreActions'), openCollection: t('collection.openCollection'), closeCollection: t('collection.closeCollection'),
        selectItem: t('collection.selectItem'),
        rowActions: t('collection.moreActions'), addFavorite: t('disc.pin'), removeFavorite: t('disc.unpin'),
      }}
      slots={{
        sidebarFooter: <CollectionSidebarFooter label={t('mcp.sidebar.hint')} navigateLabel={t('disc.sidebar.navigate')} searchLabel={t('disc.sidebar.searchShortcut')} />,
        // KT-1898 (variant A) — a plugin opens in the centre like every detail;
        // the overview shows when none is selected.
        renderDetail: config => <div className="mcp-project-detail-layout">
          {config ? <PluginDetailPanel key={config.id} cfg={config} state={state} />
            // KT-1890 — its counts would read as « no plugin » before the list is known.
            : loadState ? null : <PluginProjectOverview state={state} />}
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
