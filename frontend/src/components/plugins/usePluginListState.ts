import { useState, useEffect, useCallback } from 'react';
import type { ToastFn } from '../../hooks/useToast';
import { mcps as mcpsApi, apiCallLogs, type EndpointDrift } from '../../lib/api';
import { useAsyncGuard } from '../../hooks/useAsyncGuard';
import { useObjectPins } from '../../hooks/useObjectPins';
import { usePersistentSidebarOpen } from '../../hooks/usePersistentSidebarOpen';
import { useCollectionView, type CollectionView } from '../../hooks/useCollectionView';
import { ApiRequestError } from '../../lib/apiRequestError';
import { localizedRefusal } from '../../lib/userError';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { deleteEach } from '../../lib/deleteEach';
import type { SelectionReason } from '../../lib/routes';
import type { ApiAccessPolicy, McpConfigDisplay, McpDefinition, McpOverview, McpProbeResponse, McpSecurityStatus, McpRescanReport, HostSyncMode, PluginInterface, PluginKind, Project } from '../../types/generated';
import { compactPluginCredentials } from '../../lib/pluginCredentials';
import { hasAgentScope, slugify } from './mcpPageHelpers';
import { configHealth, isAvailableLocally, visibleToPluginProject, type PluginHealthState } from './pluginHealth';
import { useT } from '../../lib/I18nContext';

const MCP_COLLAPSED_GROUPS_STORAGE_KEY = 'kronn:mcpCollapsedGroups';
const getConfigId = (config: McpConfigDisplay) => config.id;
const isPinnedConfig = (config: McpConfigDisplay) => config.pinned;
export const PLUGIN_SORTS = ['name', 'kind', 'scope'] as const;
export type PluginSort = typeof PLUGIN_SORTS[number];
/** KT-1894 — before the shared list view, Plugins kept its sort direction and
 *  its project filter under keys of their own: read once, then removed. */
const LEGACY_SORT_KEY = 'kronn:mcpSort';
const LEGACY_PROJECT_KEY = 'kronn:mcpSelectedProject';
const PLUGIN_LEGACY_KEYS = [LEGACY_SORT_KEY, LEGACY_PROJECT_KEY] as const;

export function readLegacyPluginView(): Partial<CollectionView> | null {
  try {
    const sort = localStorage.getItem(LEGACY_SORT_KEY);
    const project = localStorage.getItem(LEGACY_PROJECT_KEY);
    if (sort === null && project === null) return null;
    return {
      sortReversed: sort === 'za',
      filters: project && project !== '__all__' ? { project } : {},
    };
  } catch {
    return null;
  }
}

function readCollapsedMcpGroups(): Set<string> {
  try {
    const parsed = JSON.parse(localStorage.getItem(MCP_COLLAPSED_GROUPS_STORAGE_KEY) ?? '[]') as unknown;
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((group): group is string => typeof group === 'string'));
  } catch {
    return new Set();
  }
}

interface UsePluginListStateArgs {
  projects: Project[];
  mcpOverview: McpOverview;
  mcpRegistry: McpDefinition[];
  refetchMcps: () => void;
  overviewLoaded: boolean;
  initialSelectedConfigId?: string | null;
  /** Owned selection: see `McpPageProps`. */
  selectedConfigId?: string | null;
  onSelectedConfigChange?: (configId: string | null, reason: SelectionReason) => void;
  arrivalProjectId?: string | null;
  onArrivalProjectApplied?: () => void;
  t: (key: string, ...args: (string | number)[]) => string;
  toast: ToastFn;
  isMobile: boolean;
}

/** Plugin list + inline detail panel state: search/sort/filter, sidebar,
 *  selection, drift/probe results, per-config CRUD handlers (scope
 *  toggles, host sync, label rename, secrets edit, context files,
 *  delete) and the derived `visibleConfigs` list. Split out of the
 *  monolithic `useMcpPageState` (KT-830) to stay under the page's
 *  per-file line budget — this is the "liste + fiche" half. */
export function usePluginListState({ projects, mcpOverview, mcpRegistry, refetchMcps, overviewLoaded, initialSelectedConfigId, selectedConfigId: ownedConfigId, onSelectedConfigChange, arrivalProjectId, onArrivalProjectApplied, t, toast, isMobile }: UsePluginListStateArgs) {
  const { tp } = useT();
  const [editingLabelId, setEditingLabelId] = useState<string | null>(null);
  const [editingLabelText, setEditingLabelText] = useState('');

  const [mcpSearch, setMcpSearch] = useState('');
  // KT-1894 — the filters and the sort survive a reload; '' (absent) is "all".
  const pluginView = useCollectionView('plugins', {
    sort: 'name', sorts: PLUGIN_SORTS, migrate: readLegacyPluginView, legacyKeys: PLUGIN_LEGACY_KEYS,
  });
  const { view: pluginViewState, setFilter: setPluginFilter } = pluginView;
  const mcpSort = pluginViewState.sort as PluginSort;
  const mcpSortReversed = pluginViewState.sortReversed;
  const mcpKindFilter = (pluginViewState.filters['kind'] ?? 'all') as 'all' | 'mcp' | 'api' | 'cli';
  const mcpHealthFilter = (pluginViewState.filters['health'] ?? 'all') as 'all' | PluginHealthState;
  const mcpSyncFilter = (pluginViewState.filters['sync'] ?? 'all') as 'all' | 'local' | 'none';
  const storedProjectId = pluginViewState.filters['project'] ?? '__all__';
  const setMcpKindFilter = useCallback((value: 'all' | 'mcp' | 'api' | 'cli') => setPluginFilter('kind', value === 'all' ? '' : value), [setPluginFilter]);
  const setMcpHealthFilter = useCallback((value: 'all' | PluginHealthState) => setPluginFilter('health', value === 'all' ? '' : value), [setPluginFilter]);
  const setMcpSyncFilter = useCallback((value: 'all' | 'local' | 'none') => setPluginFilter('sync', value === 'all' ? '' : value), [setPluginFilter]);
  const setSelectedProjectId = useCallback((value: string) => setPluginFilter('project', value === '__all__' ? '' : value), [setPluginFilter]);
  // KT-2333 — a project's « plugins liés » link: the list shows exactly what it counted.
  useEffect(() => {
    if (!arrivalProjectId) return;
    setSelectedProjectId(arrivalProjectId);
    setMcpKindFilter('all');
    setMcpHealthFilter('all');
    setMcpSyncFilter('all');
    onArrivalProjectApplied?.();
  }, [arrivalProjectId, onArrivalProjectApplied, setSelectedProjectId, setMcpKindFilter, setMcpHealthFilter, setMcpSyncFilter]);
  const [collapsedMcpGroups, setCollapsedMcpGroups] = useState<Set<string>>(readCollapsedMcpGroups);
  const [selectedConfigIds, setSelectedConfigIds] = useState<Set<string>>(new Set());
  // KT-1896 — the favourite is the config's `pinned`, written through its API.
  const { isFavorite: isConfigFavorite, toggle: toggleConfigFavorite } = useObjectPins<McpConfigDisplay>({
    items: mcpOverview.configs,
    getId: getConfigId,
    isPinned: isPinnedConfig,
    save: async (configId, pinned) => {
      await mcpsApi.updateConfig(configId, { pinned });
      refetchMcps();
    },
    onError: error => toast(t('collection.favoriteError', localizedRefusal(error, t)), 'error'),
  });
  useEffect(() => {
    try {
      localStorage.setItem(MCP_COLLAPSED_GROUPS_STORAGE_KEY, JSON.stringify([...collapsedMcpGroups]));
    } catch { /* localStorage may be unavailable in private/restricted browser modes. */ }
  }, [collapsedMcpGroups]);
  const [ownSelectedConfigId, setOwnSelectedConfigId] = useState<string | null>(initialSelectedConfigId ?? null);
  const selectedConfigId = ownedConfigId !== undefined ? ownedConfigId : ownSelectedConfigId;
  const [sidebarOpen, setSidebarOpen] = usePersistentSidebarOpen('kronn:plugins:sidebarCollapsed', isMobile, selectedConfigId);
  const setSelectedConfigId = useCallback((configId: string | null, reason: SelectionReason = 'change') => {
    setOwnSelectedConfigId(configId);
    onSelectedConfigChange?.(configId, reason);
  }, [onSelectedConfigChange]);
  const [syncing, setSyncing] = useState(false);
  const [testingProjectId, setTestingProjectId] = useState<string | null>(null);
  const [rescanPreview, setRescanPreview] = useState<McpRescanReport | null>(null);
  const [portabilityMode, setPortabilityMode] = useState<'export' | 'import' | null>(null);

  // A project deleted since the filter was saved must not leave the list
  // filtered by something the Project select can no longer show. Derived, not
  // reset: `projects` can be momentarily empty while it loads, and the saved
  // choice should survive that.
  const selectedProjectId = storedProjectId === '__all__' || storedProjectId === '__none__'
    || projects.some(project => project.id === storedProjectId)
    ? storedProjectId
    : '__all__';

  // Endpoints that keep failing, grouped by plugin. A spec is written once and
  // never re-checked against the API, so when it drifts nothing says so — this
  // reads the call log Kronn already keeps. Failure to load is not worth an
  // error: the page works without it.
  const [driftBySlug, setDriftBySlug] = useState<Record<string, EndpointDrift[]>>({});
  useEffect(() => {
    let cancelled = false;
    void apiCallLogs.drift()
      .then(rows => {
        if (cancelled) return;
        const grouped: Record<string, EndpointDrift[]> = {};
        for (const row of rows ?? []) {
          (grouped[row.plugin_slug] ??= []).push(row);
        }
        setDriftBySlug(grouped);
      })
      .catch(() => { /* advisory only */ });
    return () => { cancelled = true; };
  }, []);
  const [probeByConfig, setProbeByConfig] = useState<Record<string, McpProbeResponse>>({});
  const [probeTestedAtByConfig, setProbeTestedAtByConfig] = useState<Record<string, string>>({});
  const [probingConfigId, setProbingConfigId] = useState<string | null>(null);

  const handleProbeConfig = useAsyncGuard(async (configId: string) => {
    setProbingConfigId(configId);
    try {
      const result = await mcpsApi.probeConfig(configId);
      setProbeByConfig(previous => ({ ...previous, [configId]: result }));
      setProbeTestedAtByConfig(previous => ({ ...previous, [configId]: new Date().toISOString() }));
      refetchMcps();
    } catch (error) {
      console.warn('Failed to probe plugin:', error);
      toast(t('mcp.probeFailed', localizedRefusal(error, t)), 'error');
    } finally {
      setProbingConfigId(null);
    }
  });

  // KT-1692 — the proactive token check: one connection ("Check") or every
  // connection that has a test endpoint ("Check all").
  const [checkingTokenId, setCheckingTokenId] = useState<string | null>(null);
  const [checkingAllTokens, setCheckingAllTokens] = useState(false);

  const handleCheckToken = useAsyncGuard(async (configId: string) => {
    setCheckingTokenId(configId);
    try {
      const result = await mcpsApi.checkToken(configId);
      refetchMcps();
      toast(t(result.rate_limited ? 'mcp.tokenCheck.recent' : 'mcp.tokenCheck.done'), 'success');
    } catch (error) {
      console.warn('Failed to check the token:', error);
      toast(t('mcp.tokenCheck.failed', localizedRefusal(error, t)), 'error');
    } finally {
      setCheckingTokenId(null);
    }
  });

  // KT-2355 — a human approves the launch the card showed, by its digest: with
  // an authenticator enrolled the call asks for the code first.
  const [approvingLaunchId, setApprovingLaunchId] = useState<string | null>(null);
  const handleApproveLaunch = useAsyncGuard(async (configId: string, digest: string) => {
    setApprovingLaunchId(configId);
    try {
      await mcpsApi.approveLaunch(configId, digest);
      refetchMcps();
      toast(t('mcp.launchApproval.done'), 'success');
    } catch (error) {
      if (!isStrongDeclined(error)) toast(t('mcp.launchApproval.failed', localizedRefusal(error, t)), 'error');
    } finally {
      setApprovingLaunchId(null);
    }
  });

  const handleCheckAllTokens = useAsyncGuard(async () => {
    setCheckingAllTokens(true);
    try {
      const { results } = await mcpsApi.checkTokens();
      refetchMcps();
      const refused = results.filter(result => result.check.outcome === 'refused').length;
      toast(tp('mcp.tokenCheck.allDone', results.length, refused), refused > 0 ? 'error' : 'success');
    } catch (error) {
      console.warn('Failed to check the tokens:', error);
      toast(t('mcp.tokenCheck.failed', localizedRefusal(error, t)), 'error');
    } finally {
      setCheckingAllTokens(false);
    }
  });

  const handleTestProject = useAsyncGuard(async (projectId: string, targets: McpConfigDisplay[]) => {
    setTestingProjectId(projectId);
    try {
      const results = projectId === '__all__'
        ? (await mcpsApi.testAll()).results
        : await Promise.all(targets.map(async config => ({
          config_id: config.id,
          probe: await mcpsApi.probeConfig(config.id),
        })));
      const testedAt = new Date().toISOString();
      setProbeByConfig(previous => ({
        ...previous,
        ...Object.fromEntries(results.map(result => [result.config_id, result.probe])),
      }));
      setProbeTestedAtByConfig(previous => ({
        ...previous,
        ...Object.fromEntries(results.map(result => [result.config_id, testedAt])),
      }));
      refetchMcps();
      toast(tp('mcp.projectTestComplete', results.length), 'success');
    } catch (error) {
      console.warn('Failed to test plugin project:', error);
      toast(t('mcp.projectTestFailed', localizedRefusal(error, t)), 'error');
    } finally {
      setTestingProjectId(null);
    }
  });

  const handlePreviewRescan = useAsyncGuard(async () => {
    setSyncing(true);
    try {
      setRescanPreview(await mcpsApi.refresh(true));
    } catch (error) {
      console.warn('Failed to preview MCP rescan:', error);
      toast(t('mcp.rescanFailed', localizedRefusal(error, t)), 'error');
    } finally {
      setSyncing(false);
    }
  });

  const handleApplyRescan = useAsyncGuard(async () => {
    setSyncing(true);
    try {
      const report = await mcpsApi.refresh(false);
      setRescanPreview(null);
      refetchMcps();
      toast(t(
        'mcp.rescanApplied',
        tp('mcp.rescanApplied.n0', report.configs_created),
        tp('mcp.rescanApplied.n1', report.configs_merged),
        tp('mcp.rescanApplied.n2', report.projects_rewritten ?? 0),
        tp('mcp.rescanApplied.n3', report.configs_deleted),
      ), 'success');
    } catch (error) {
      console.warn('Failed to apply MCP rescan:', error);
      toast(t('mcp.rescanFailed', localizedRefusal(error, t)), 'error');
    } finally {
      setSyncing(false);
    }
  });

  const handleSetPreferredInterface = useAsyncGuard(
    async (configId: string, preferredInterface: PluginInterface) => {
      try {
        await mcpsApi.updateConfig(configId, { preferred_interface: preferredInterface });
        await refetchMcps();
      } catch (e) {
        if (isStrongDeclined(e)) return;
        console.warn('Failed to set preferred plugin interface:', e);
        toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
      }
    },
  );

  const handleSaveLabel = async (configId: string) => {
    if (!editingLabelText.trim()) return;
    try {
      await mcpsApi.updateConfig(configId, { label: editingLabelText.trim() });
      setEditingLabelId(null);
      refetchMcps();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      console.warn('Failed to save label:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
    }
  };

  // Single-plugin deletion lives only in the detail sheet, behind its two-step
  // confirmation; it returns success so the caller closes the sheet after persistence.
  const handleDeleteMcpConfig = async (configId: string): Promise<boolean> => {
    const cfg = mcpOverview.configs.find(c => c.id === configId);
    const label = cfg?.label ?? configId;
    try {
      await mcpsApi.deleteConfig(configId);
      refetchMcps();
      toast(t('mcp.deleteConfigSuccess', label), 'success');
      return true;
    } catch (e) {
      // KT-2332: a declined code deletes nothing and reports nothing; the sheet stays open.
      if (isStrongDeclined(e)) return false;
      console.warn('Failed to delete MCP config:', e);
      toast(t('mcp.deleteConfigError', localizedRefusal(e, t)), 'error');
      return false;
    }
  };

  // Each deletion may ask its own code: a closed code dialog stops the batch,
  // and what is left stays selected (the shell keeps the selection on a throw).
  const handleDeleteSelectedMcpConfigs = async (selected: McpConfigDisplay[]) => {
    const { deleted, failure, codesRanOut, left } = await deleteEach(selected, config => mcpsApi.deleteConfig(config.id));
    if (deleted.length > 0) {
      if (selectedConfigId && deleted.some(config => config.id === selectedConfigId)) setSelectedConfigId(null);
      refetchMcps();
      toast(tp('collection.deleteSuccess', deleted.length), 'success');
    }
    if (failure !== undefined) toast(t('collection.deleteError', localizedRefusal(failure, t)), 'error');
    if (codesRanOut) toast(t('collection.deleteCodesRanOut'), 'error');
    if (left !== undefined) throw left;
  };

  const handleToggleConfigGlobal = async (config: McpConfigDisplay) => {
    const nextGlobal = !config.is_global;
    if (!hasAgentScope(nextGlobal, config.include_general, config.project_ids)) {
      toast(t('mcp.scopeRequired'), 'warning');
      return;
    }
    try {
      await mcpsApi.updateConfig(config.id, { is_global: nextGlobal });
      refetchMcps();
    } catch (e) {
      // KT-2342: a declined code leaves the scope as stored.
      if (isStrongDeclined(e)) return;
      console.warn('Failed to toggle global:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
    }
  };

  const handleToggleConfigGeneral = async (config: McpConfigDisplay) => {
    const nextGeneral = !config.include_general;
    if (!hasAgentScope(config.is_global, nextGeneral, config.project_ids)) {
      toast(t('mcp.scopeRequired'), 'warning');
      return;
    }
    try {
      await mcpsApi.updateConfig(config.id, { include_general: nextGeneral });
      refetchMcps();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      console.warn('Failed to toggle general scope:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
    }
  };

  /** Update host_sync (CLI scope: None/GlobalOnly/MirrorAll). UX#2 — single
   *  source of edit; the SettingsPage section delegates here via deeplink. */
  const handleSaveAccessPolicy = async (serverId: string, policy: ApiAccessPolicy | null): Promise<boolean> => {
    try {
      await mcpsApi.setAccessPolicy(serverId, policy);
      refetchMcps();
      toast(t('mcp.access.saved'), 'success');
      return true;
    } catch (e) {
      if (isStrongDeclined(e)) return false;
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
      return false;
    }
  };

  const handleSetHostSync = async (configId: string, mode: HostSyncMode) => {
    try {
      await mcpsApi.updateConfig(configId, { host_sync: mode });
      refetchMcps();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      console.warn('Failed to set host_sync:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
    }
  };

  const handleToggleConfigProject = async (configId: string, projectId: string, currentlyLinked: boolean) => {
    const config = mcpOverview.configs.find(c => c.id === configId);
    if (!config) return;
    const newIds = currentlyLinked
      ? config.project_ids.filter(id => id !== projectId)
      : [...config.project_ids, projectId];
    if (!hasAgentScope(config.is_global, config.include_general, newIds)) {
      toast(t('mcp.scopeRequired'), 'warning');
      return;
    }
    try {
      await mcpsApi.setConfigProjects(configId, { project_ids: newIds });
      refetchMcps();
    } catch (e) {
      if (isStrongDeclined(e)) return;
      console.warn('Failed to toggle project:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
    }
  };

  // Edit secrets (registry + view-only custom plugin env)
  const [editingEnvId, setEditingEnvId] = useState<string | null>(null);
  const [editingEnv, setEditingEnv] = useState<Record<string, string>>({});
  const [editingEnvLoading, setEditingEnvLoading] = useState(false);
  const [visibleFields, setVisibleFields] = useState<Set<string>>(new Set());
  const [editingEnvError, setEditingEnvError] = useState<string | null>(null);

  const handleStartEditSecrets = async (configId: string): Promise<boolean> => {
    if (editingEnvId === configId) { setEditingEnvId(null); return false; }
    setEditingEnvLoading(true);
    setVisibleFields(new Set());
    setEditingEnvError(null);
    try {
      const entries = await mcpsApi.revealSecrets(configId);
      const env: Record<string, string> = {};
      entries.forEach(e => { env[e.key] = e.masked_value; });
      setEditingEnv(env);
      setEditingEnvId(configId);
      return true;
    } catch (e) {
      // A declined code opens nothing: the values were not unreadable, only not asked for.
      if (isStrongDeclined(e)) return false;
      console.warn('Failed to load secrets:', e);
      if (e instanceof ApiRequestError && (e.code === 'plugin_config_missing' || e.code === 'plugin_key_missing')) {
        toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
        return false;
      }
      // Enter edit mode with empty values so the user can re-enter tokens
      const cfg = mcpOverview.configs.find(c => c.id === configId);
      const env: Record<string, string> = {};
      cfg?.env_keys.forEach(k => { env[k] = ''; });
      setEditingEnv(env);
      setEditingEnvId(configId);
      setEditingEnvError(t('mcp.revealWarning'));
      return true;
    } finally {
      setEditingEnvLoading(false);
    }
  };

  const handleSaveSecrets = async (): Promise<boolean> => {
    if (!editingEnvId) return false;
    setEditingEnvLoading(true);
    try {
      // 0.8.6 — For Custom plugins, filter the env on save to ONLY the
      // env_keys the current spec declares. Orphans from a prior
      // rename get dropped here (the PATCH replaces the env wholesale,
      // so what we don't send disappears). For registry plugins, the
      // spec is immutable and stored env always matches → no-op.
      const cfg = mcpOverview.configs.find(c => c.id === editingEnvId);
      const server = cfg ? mcpOverview.servers.find(s => s.id === cfg.server_id) : null;
      const specKeys = server?.api_spec?.config_keys?.map(ck => ck.env_key) ?? [];
      const isCustom = cfg?.server_id.startsWith('custom-') ?? false;
      const registryDefinition = cfg
        ? mcpRegistry.find(definition => definition.id === cfg.server_id)
        : undefined;
      const envToSend: Record<string, string> = isCustom && specKeys.length > 0
        ? Object.fromEntries(Object.entries(editingEnv).filter(([k]) => specKeys.includes(k)))
        : compactPluginCredentials(registryDefinition, editingEnv);
      await mcpsApi.updateConfig(editingEnvId, { env: envToSend });
      setEditingEnvId(null);
      refetchMcps();
      return true;
    } catch (e) {
      if (isStrongDeclined(e)) return false;
      console.warn('Failed to save secrets:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
      return false;
    } finally {
      setEditingEnvLoading(false);
    }
  };

  const toggleFieldVisibility = (key: string) => {
    setVisibleFields(prev => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key); else next.add(key);
      return next;
    });
  };

  // MCP context editor
  const [contextEditor, setContextEditor] = useState<{ projectId: string; projectName: string; slug: string; content: string } | null>(null);
  const [contextSaving, setContextSaving] = useState(false);

  const handleOpenContext = async (projectId: string, projectName: string, configLabel: string) => {
    // Slugify the label (same algo as backend)
    const slug = slugify(configLabel);
    try {
      const entry = await mcpsApi.getContext(projectId, slug);
      setContextEditor({ projectId, projectName, slug, content: entry.content });
    } catch (error) {
      // Keep the legacy fallback for older servers. A failed read of an existing
      // context must not offer to replace it with an empty template.
      const missing = error instanceof ApiRequestError && (error.code === 'plugin_context_missing'
        || (!error.code && error.body !== undefined));
      if (!missing) {
        toast(t('common.actionFailed', localizedRefusal(error, t)), 'error');
        return;
      }
      // File might not exist yet — create with empty marker
      setContextEditor({ projectId, projectName, slug, content: `# ${configLabel} — Usage Context\n\n> Instructions for AI agents using **${configLabel}** in this project.\n> Edit this file with project-specific rules.\n\n## Rules\n\n` });
    }
  };

  const handleSaveContext = async (): Promise<boolean> => {
    if (!contextEditor) return false;
    setContextSaving(true);
    try {
      await mcpsApi.updateContext(contextEditor.projectId, contextEditor.slug, contextEditor.content);
      setContextEditor(null);
      return true;
    } catch (e) {
      console.warn('Failed to save context:', e);
      toast(t('common.actionFailed', localizedRefusal(e, t)), 'error');
      return false;
    } finally {
      setContextSaving(false);
    }
  };

  // ── Computed ──

  const { servers, configs } = mcpOverview;
  // KT-2257 — the L0 scan of each connection, as the overview reported it.
  const securityByConfig: Record<string, McpSecurityStatus | undefined> = Object.fromEntries(
    (mcpOverview.security ?? []).map(status => [status.config_id, status]),
  );
  const totalConfigs = configs.length;
  const globalConfigs = configs.filter(c => c.is_global);
  const isBuiltinConfig = (config: McpConfigDisplay) => (
    config.server_name.toLowerCase() === 'kronn-internal'
    || config.server_id === 'kronn-internal'
    || config.server_id.endsWith(':kronn-internal')
  );
  const builtinConfig = configs.find(isBuiltinConfig);

  const healthContextFor = (cfg: McpConfigDisplay) => {
    const liveProbe = probeByConfig[cfg.id];
    const liveTestedAt = probeTestedAtByConfig[cfg.id];
    const incomplete = mcpOverview.incomplete_configs.find(item => item.config_id === cfg.id);
    return {
      ...(liveProbe === undefined ? {} : { liveProbe }),
      ...(liveTestedAt === undefined ? {} : { liveTestedAt }),
      ...(incomplete === undefined ? {} : { incomplete }),
      hasEndpointDrift: (driftBySlug[cfg.server_id]?.length ?? 0) > 0,
    };
  };
  const healthFor = (cfg: McpConfigDisplay) => configHealth(cfg, healthContextFor(cfg));

  // KT-828 — the badge/filter classification is computed once server-side
  // (`effective_kind`/`interfaces`) so it can't drift from what the agent
  // actually uses. The API/MCP filters read `interfaces` rather than
  // `effective_kind` directly so a CLI-first plugin that ALSO exposes an
  // API or MCP surface (Fastly: Cli + [Api, Mcp, Cli]) still matches those
  // filters — only the CLI filter is gated on the `cli` kind itself.
  const visibleConfigs = [...configs]
    .filter(cfg => {
      const matchesKind = mcpKindFilter === 'all'
        || (mcpKindFilter === 'mcp' && cfg.interfaces.includes('mcp'))
        || (mcpKindFilter === 'api' && cfg.interfaces.includes('api'))
        || (mcpKindFilter === 'cli' && cfg.effective_kind === 'cli');
      const matchesSync = mcpSyncFilter === 'all' || isAvailableLocally(cfg) === (mcpSyncFilter === 'local');
      return matchesKind
        && visibleToPluginProject(cfg, selectedProjectId)
        && matchesSync
        && (mcpHealthFilter === 'all' || healthFor(cfg) === mcpHealthFilter);
    })
    .sort((a, b) => {
      const aKind = a.effective_kind;
      const bKind = b.effective_kind;
      const byName = a.label.localeCompare(b.label, undefined, {
        sensitivity: 'base',
        numeric: true,
      });
      let result: number;
      if (mcpSort === 'kind') {
        const order: Record<PluginKind, number> = {
          mcp: 0,
          hybrid: 1,
          api: 2,
          cli: 3,
        };
        result = order[aKind] - order[bKind] || byName;
      } else if (mcpSort === 'scope') {
        const aScope = a.is_global ? Number.MAX_SAFE_INTEGER : a.project_ids.length;
        const bScope = b.is_global ? Number.MAX_SAFE_INTEGER : b.project_ids.length;
        result = bScope - aScope || byName;
      } else {
        result = byName;
      }
      return mcpSortReversed ? -result : result;
    });

  const pluginSearchLabel = (config: McpConfigDisplay) => {
    const visibleProjectNames = projects
      .filter(project => visibleToPluginProject(config, project.id))
      .map(project => project.name);
    const noProject = visibleToPluginProject(config, '__none__') ? t('disc.noProject') : '';
    return `${config.label} ${config.server_name} ${visibleProjectNames.join(' ')} ${noProject}`;
  };
  const query = mcpSearch.trim().toLocaleLowerCase();
  const matchingConfigs = visibleConfigs.filter(config => (
    !query || pluginSearchLabel(config).toLocaleLowerCase().includes(query)
  ));

  // The built-in card is not a scoped config: any project / health / sync
  // filter is a question it cannot answer, so it steps aside.
  const builtinMatchesList = (mcpKindFilter === 'all' || mcpKindFilter === 'mcp')
    && selectedProjectId === '__all__' && mcpHealthFilter === 'all' && mcpSyncFilter === 'all'
    && (!mcpSearch || t('mcp.builtin.tileTitle').toLowerCase().includes(mcpSearch.toLowerCase()));

  // Close the open config when the list no longer shows it, but not before
  // the overview loads: until then the list is empty, and `/plugins/<id>`
  // must keep its target. A config the loaded overview does not know replaces
  // the address; one hidden by a filter is a step Back can undo.
  useEffect(() => {
    if (!selectedConfigId || !overviewLoaded) return;
    if (matchingConfigs.some(config => config.id === selectedConfigId)) return;
    const known = mcpOverview.configs.some(config => config.id === selectedConfigId);
    setSelectedConfigId(null, known ? 'change' : 'restore');
  }, [matchingConfigs, mcpOverview.configs, overviewLoaded, selectedConfigId, setSelectedConfigId]);

  return {
    editingLabelId, setEditingLabelId, editingLabelText, setEditingLabelText, handleSaveLabel,

    mcpSearch, setMcpSearch, mcpSort, mcpSortReversed, pluginView,
    mcpKindFilter, setMcpKindFilter, mcpHealthFilter, setMcpHealthFilter, mcpSyncFilter, setMcpSyncFilter,
    sidebarOpen, setSidebarOpen, collapsedMcpGroups, setCollapsedMcpGroups,
    selectedConfigIds, setSelectedConfigIds, isConfigFavorite, toggleConfigFavorite,
    selectedConfigId, setSelectedConfigId, selectedProjectId, setSelectedProjectId,
    syncing, setSyncing, testingProjectId, rescanPreview, setRescanPreview,
    handleTestProject, handlePreviewRescan, handleApplyRescan,
    portabilityMode, setPortabilityMode,

    driftBySlug, securityByConfig, probingConfigId, handleProbeConfig, handleSetPreferredInterface,
    checkingTokenId, checkingAllTokens, handleCheckToken, handleCheckAllTokens,
    approvingLaunchId, handleApproveLaunch,

    handleDeleteMcpConfig, handleDeleteSelectedMcpConfigs,
    handleToggleConfigGlobal, handleToggleConfigGeneral, handleSetHostSync, handleToggleConfigProject,
    handleSaveAccessPolicy,

    editingEnvId, setEditingEnvId, editingEnv, setEditingEnv, editingEnvLoading, visibleFields, setVisibleFields, editingEnvError,
    handleStartEditSecrets, handleSaveSecrets, toggleFieldVisibility,

    contextEditor, setContextEditor, contextSaving, handleOpenContext, handleSaveContext,

    servers, configs, totalConfigs, globalConfigs, isBuiltinConfig, builtinConfig, builtinMatchesList,
    visibleConfigs, matchingConfigs, pluginSearchLabel, healthFor, healthContextFor,
  };
}
