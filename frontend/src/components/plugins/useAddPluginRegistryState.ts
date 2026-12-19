import { useState, useRef, useEffect, useCallback } from 'react';
import { mcps as mcpsApi } from '../../lib/api';
import type { McpOverview, McpDefinition, McpMissingRuntime } from '../../types/generated';
import { pluginKind, type PluginKind } from '../../lib/pluginKind';
import { hasAgentScope } from './mcpPageHelpers';

interface UseAddPluginRegistryStateArgs {
  mcpOverview: McpOverview;
  mcpRegistry: McpDefinition[];
}

/** Add-MCP modal's registry-browsing state: the type/category filters,
 *  the selected registry tile, and the per-plugin env form for a
 *  registry pick (as opposed to the Custom API form, which owns its
 *  own state in `useCustomApiFormState`). Split out of the monolithic
 *  `useMcpPageState` (KT-830) to stay under the page's per-file line
 *  budget. */
export function useAddPluginRegistryState({ mcpOverview, mcpRegistry }: UseAddPluginRegistryStateArgs) {
  const [showAddMcp, setShowAddMcp] = useState(false);
  const [addMcpSearch, setAddMcpSearch] = useState('');
  // 0.8.6 phase 4 — top-level type filter (audit feedback 2026-05-22).
  // Lets the user narrow the discovery dropdown to a specific TRANSPORT
  // kind (MCP / API / CLI). Defaults to 'all' so the existing behaviour
  // (every plugin visible) is preserved when nothing is selected. The
  // category-by-tag grouping below continues to apply within the
  // filtered subset.
  const [addMcpKindFilter, setAddMcpKindFilter] = useState<'all' | PluginKind>('all');
  const [selectedCategory, setSelectedCategory] = useState<string | null>(null);
  const [addMcpSelected, setAddMcpSelectedState] = useState<string | null>(null);
  const [addMcpLabel, setAddMcpLabel] = useState('');
  const [addMcpEnv, setAddMcpEnv] = useState<Record<string, string>>({});
  const [addMcpGlobal, setAddMcpGlobal] = useState(false);
  // KT-831 — the add flow now proposes specific projects too (not just the
  // all-projects/nothing binary). Keep the selection while all-projects is
  // enabled so switching modes never mutates a hidden project list.
  const [addMcpProjectIds, setAddMcpProjectIds] = useState<string[]>([]);
  // Off by default: discussions without a project are a wider scope than the
  // user ticked (KT-2333). The edit forms load the config's own value.
  const [addMcpIncludeGeneral, setAddMcpIncludeGeneral] = useState(false);
  const [addMcpHostSync, setAddMcpHostSync] = useState(false);
  // A scope is ticked for one plugin: picking another, or going back, starts
  // from nothing again (KT-2333).
  const setAddMcpSelected = useCallback((next: string | null) => {
    setAddMcpSelectedState(next);
    setAddMcpGlobal(false);
    setAddMcpProjectIds([]);
    setAddMcpIncludeGeneral(false);
    setAddMcpHostSync(false);
  }, []);
  const [addVisibleFields, setAddVisibleFields] = useState<Set<string>>(new Set());
  const addMcpRef = useRef<HTMLDivElement>(null);
  const addMcpTriggerRef = useRef<HTMLButtonElement>(null);
  const addMcpWasOpenRef = useRef(false);
  const [missingRuntimes, setMissingRuntimes] = useState<McpMissingRuntime[]>([]);

  // Read on each opening: the user may have installed a program meanwhile.
  useEffect(() => {
    if (!showAddMcp) return;
    let live = true;
    mcpsApi.missingRuntimes()
      .then(list => { if (live) setMissingRuntimes(list); })
      .catch(() => { if (live) setMissingRuntimes([]); });
    return () => { live = false; };
  }, [showAddMcp]);

  useEffect(() => {
    if (showAddMcp) {
      addMcpWasOpenRef.current = true;
      return;
    }
    if (addMcpWasOpenRef.current) {
      addMcpWasOpenRef.current = false;
      addMcpTriggerRef.current?.focus();
    }
  }, [showAddMcp]);

  const { configs } = mcpOverview;
  const configuredServerIds = new Set(configs.map(c => c.server_id));
  const availableRegistry = mcpRegistry.filter(m =>
    // Pinned separately at the top of the grid — keep it out of the
    // categorized list to avoid duplicating it under "Other".
    m.id !== 'api-custom' &&
    (!addMcpSearch || m.name.toLowerCase().includes(addMcpSearch.toLowerCase()) || m.tags.some(tag => tag.toLowerCase().includes(addMcpSearch.toLowerCase()))) &&
    // 0.8.6 phase 4 — type filter. `'all'` lets every plugin through,
    // otherwise we narrow to exactly that PluginKind. `'mcp'` is the
    // permissive default that ALSO matches `hybrid` (a hybrid plugin
    // is still primarily an MCP transport from the user's standpoint).
    (
      addMcpKindFilter === 'all'
        ? true
        : addMcpKindFilter === 'mcp'
          ? (pluginKind(m) === 'mcp' || pluginKind(m) === 'hybrid')
          : pluginKind(m) === addMcpKindFilter
    )
  );
  const selectedDef = mcpRegistry.find(m => m.id === addMcpSelected);
  const selectedMissingTools = missingRuntimes.find(m => m.server_id === addMcpSelected)?.tools ?? [];
  const addSupportsHostSync = !!selectedDef && pluginKind(selectedDef) !== 'api';
  // Host sync alone is a choice too: the plugin then serves the local CLIs only.
  const addScopeChosen = hasAgentScope(addMcpGlobal, addMcpIncludeGeneral, addMcpProjectIds)
    || (addSupportsHostSync && addMcpHostSync);
  // Whether the pinned Custom API tile should be visible. Hide it when the
  // user searches for something that doesn't match "custom" / "api" so the
  // tile doesn't fight for attention when they're clearly looking for
  // GitHub etc.
  const customApiVisible = !addMcpSearch
    || 'custom api'.includes(addMcpSearch.toLowerCase())
    || addMcpSearch.toLowerCase().includes('custom')
    || addMcpSearch.toLowerCase().includes('api');

  return {
    showAddMcp, setShowAddMcp, addMcpSearch, setAddMcpSearch,
    addMcpKindFilter, setAddMcpKindFilter, selectedCategory, setSelectedCategory,
    addMcpSelected, setAddMcpSelected, addMcpLabel, setAddMcpLabel,
    addMcpEnv, setAddMcpEnv, addMcpGlobal, setAddMcpGlobal,
    addMcpProjectIds, setAddMcpProjectIds,
    addMcpIncludeGeneral, setAddMcpIncludeGeneral,
    addMcpHostSync, setAddMcpHostSync, addVisibleFields, setAddVisibleFields,
    addMcpRef, addMcpTriggerRef,

    configuredServerIds, availableRegistry, selectedDef, selectedMissingTools, customApiVisible,
    addSupportsHostSync, addScopeChosen,
  };
}
