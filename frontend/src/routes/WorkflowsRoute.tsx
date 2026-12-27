import { useCallback, useEffect, useMemo, useLayoutEffect, useRef } from 'react';
import { useLocation, useParams } from 'react-router';
import { useKronnNavigate } from '../hooks/useKronnNavigate';
import { useIsMobile } from '../hooks/useMediaQuery';
import { readAutomationLastVisit } from '../lib/automationNavigation';
import { isUsable } from '../lib/constants';
import { useDashboardContext } from '../lib/dashboardContext';
import {
  automationEditorFromPath, automationPath, automationTabFromPath, sameAutomationSelection,
  type AutomationIntent, type AutomationSelection, type SelectionReason,
} from '../lib/routes';
import { WorkflowsPage } from '../pages/WorkflowsPage';
import type { AgentType } from '../types/generated';
import { useLocationIntent } from './useLocationIntent';

type AutomationParams = {
  workflowId?: string; runId?: string; qpId?: string; qaId?: string; qeId?: string; skillId?: string;
  profileId?: string; directiveId?: string;
};

export function WorkflowsRoute() {
  const ctx = useDashboardContext();
  const nav = useKronnNavigate();
  // The address owns the tab and the resource open in it; the page reports
  // every change and follows what it is then given.
  const location = useLocation();
  const { pathname } = location;
  const params = useParams<AutomationParams>();
  const tab = automationTabFromPath(pathname);
  const resourceId = params.workflowId ?? params.qpId ?? params.qaId ?? params.qeId ?? params.skillId
    ?? params.profileId ?? params.directiveId ?? null;
  const runId = params.runId ?? null;
  // `/workflows/new` and `/workflows/<id>/edit`: the workflow wizard has the pane.
  const editor = automationEditorFromPath(pathname);
  const [intent, consumeIntent] = useLocationIntent<AutomationIntent>();
  // A bare `/workflows` reopens the last visit, replacing the current entry.
  // An explicit address (tab, resource, wizard) and Back/Forward are followed
  // as they are. With a preset, the wizard opens on the workflows list.
  const bare = tab === 'workflows' && !resourceId && !editor;
  // An arrival intent (a preset, a bundle to import) is taken on the list.
  const arriving = Boolean(intent?.preset || intent?.importBundle);
  // KT-2320 — on a phone an address that names no workflow opens the list.
  const isMobile = useIsMobile();
  const restored = useMemo(
    () => (bare && !arriving && !isMobile ? readAutomationLastVisit() : null),
    [bare, arriving, isMobile],
  );
  const selection = useMemo<AutomationSelection>(() => {
    if (restored) return { tab: restored.tab, resourceId: restored.resourceId, runId: null };
    return editor ? { tab, resourceId, runId, editor } : { tab, resourceId, runId };
  }, [restored, tab, resourceId, runId, editor]);
  useEffect(() => {
    if (restored && automationPath(restored) !== pathname) nav.toAutomation(restored, { replace: true });
  }, [restored, pathname, nav]);
  // A pick is a step Back can undo; what the page adjusts on its own
  // (`restore`) replaces the entry instead. The address is read through a ref:
  // the page lists this callback in an effect's dependencies.
  const addressed = useRef(selection);
  useLayoutEffect(() => { addressed.current = selection; }, [selection]);
  const handleSelectionChange = useCallback((next: AutomationSelection, reason: SelectionReason) => {
    if (sameAutomationSelection(next, addressed.current)) return;
    nav.toAutomation(next, { replace: reason === 'restore' });
  }, [nav]);
  // The page is memoized: every prop below keeps its identity across the
  // Dashboard's polls (the arrays are keyed on content, the callbacks are
  // stable), so a poll no longer re-renders Automation (KT-1148).
  const { agents, markBatchSending, refetchDiscussions } = ctx;
  const usableAgentKey = agents.filter(isUsable).map(a => a.agent_type).join('\n');
  const installedAgentTypes = useMemo(
    () => (usableAgentKey ? usableAgentKey.split('\n') : []) as AgentType[],
    [usableAgentKey],
  );
  // Why an agent cannot start (not installed / turned off), keyed on content like the list above.
  const agentStateKey = JSON.stringify(agents.map(a => [a.agent_type, a.installed, a.runtime_available, a.enabled]));
  const agentStates = useMemo(
    () => (JSON.parse(agentStateKey) as [string, boolean, boolean, boolean][])
      .map(([agent_type, installed, runtime_available, enabled]) => ({ agent_type, installed, runtime_available, enabled })),
    [agentStateKey],
  );
  const navigateToBatch = useCallback(
    (batchRunId: string) => nav.toDiscussions({ focusBatch: { id: batchRunId, mode: 'batch' } }),
    [nav],
  );
  const navigateDiscussion = useCallback(
    (discussionId: string) => nav.toDiscussion(discussionId, { autoRun: true }),
    [nav],
  );
  const navigateMcp = useCallback(() => nav.toPage('mcps'), [nav]);
  const navigateSettings = useCallback(() => nav.toPage('settings'), [nav]);
  const navigateSettingsAnchor = useCallback((anchorId: string) => nav.toSettingsSection(anchorId), [nav]);
  const batchLaunched = useCallback((discussionIds: string[], batchRunId: string, mode: 'batch' | 'compare' = 'batch') => {
    markBatchSending(discussionIds);
    // Land on the first child and focus its batch group in the sidebar:
    // the Discussions page expands and scrolls to it once the refetch
    // below has brought the new discussions in.
    if (discussionIds.length > 0) {
      nav.toDiscussion(discussionIds[0], { focusBatch: { id: batchRunId, mode } });
    }
    refetchDiscussions();
  }, [nav, markBatchSending, refetchDiscussions]);
  return (
    <WorkflowsPage
      projects={ctx.projects}
      installedAgentTypes={installedAgentTypes}
      agentStates={agentStates}
      {...(ctx.agentAccess == null ? {} : { agentAccess: ctx.agentAccess })}
      {...(ctx.configLanguage == null ? {} : { configLanguage: ctx.configLanguage })}
      toast={ctx.toast}
      selection={selection}
      onSelectionChange={handleSelectionChange}
      addressToken={location}
      pendingPreset={intent?.preset ?? null}
      onPendingPresetConsumed={consumeIntent}
      pendingBundleImport={intent?.importBundle ?? null}
      onPendingBundleImportConsumed={consumeIntent}
      highlightQuickPromptId={intent?.highlightQuickPrompt && tab === 'quickPrompts' ? resourceId : null}
      onHighlightConsumed={consumeIntent}
      onNavigateToBatch={navigateToBatch}
      onNavigateDiscussion={navigateDiscussion}
      onNavigatePage={nav.toLivePage}
      onNavigateMcp={navigateMcp}
      onNavigateSettings={navigateSettings}
      onNavigateSettingsAnchor={navigateSettingsAnchor}
      onBatchLaunched={batchLaunched}
    />
  );
}
