import { useCallback, useLayoutEffect, useMemo, useRef } from 'react';
import { useParams, useSearchParams } from 'react-router';
import { ProjectList } from '../components/ProjectList';
import { useKronnNavigate } from '../hooks/useKronnNavigate';
import { useDashboardContext } from '../lib/dashboardContext';
import { projectLocation, type DashboardPage, type ProjectLocation } from '../lib/routes';
import type { BundleImportIntent } from '../lib/routes';

/** The bundle a navigation target names, `null` when it is malformed. */
function bundleOriginOf(json: string): BundleImportIntent | null {
  try {
    const value = JSON.parse(json) as Partial<BundleImportIntent> | null;
    if (typeof value?.project_id !== 'string' || typeof value.path !== 'string') return null;
    const update = value.update_copy === 'if_unchanged' || value.update_copy === 'overwrite'
      ? { update_copy: value.update_copy } : {};
    return { project_id: value.project_id, path: value.path, ...update };
  } catch {
    return null;
  }
}

export function ProjectsRoute() {
  const ctx = useDashboardContext();
  const nav = useKronnNavigate();
  // The address owns the open project: `/projects/<id>` is the selection.
  const { projectId, projectView } = useParams<{ projectId?: string; projectView?: string }>();
  const expandedId = projectId ?? null;
  // `/projects/<id>/<view>[?file=…&line=…|?folder=…]`: the view open in the
  // workspace, and what it shows. A bare `/projects/<id>` opens on the view
  // the reader used last.
  const [search] = useSearchParams();
  const location = useMemo(() => projectLocation(projectView, search), [projectView, search]);
  // Picking a project is a step Back can undo. Landing on the bare list, the
  // page opens its first project on its own: that one replaces the address
  // instead, so Back does not bounce the reader between the two.
  const addressed = useRef(expandedId);
  useLayoutEffect(() => { addressed.current = expandedId; }, [expandedId]);
  const selectProject = useCallback((id: string | null) => {
    if (id === addressed.current) return;
    if (id) nav.toProject(id, { replace: addressed.current === null });
    else nav.toPage('projects');
  }, [nav]);
  // Picking a view is a step Back can undo; naming what the view opened on
  // its own is not.
  const followLocation = useCallback((next: ProjectLocation, options?: { replace?: boolean }) => {
    if (addressed.current) nav.toProject(addressed.current, { ...next, ...options });
  }, [nav]);
  return (
    <ProjectList
      projects={ctx.projects}
      loading={ctx.projectsLoading}
      activeAudits={ctx.activeAudits}
      discussions={ctx.allDiscussions}
      discussionsByProject={ctx.discussionsByProject}
      driftByProject={ctx.driftByProject}
      failedDrift={ctx.failedDrift}
      agents={ctx.agents}
      allSkills={ctx.allSkills}
      mcpConfigs={ctx.mcpOverview.configs}
      workflows={ctx.workflowList}
      configLanguage={ctx.configLanguage}
      modelTiers={ctx.agentAccess?.model_tiers ?? null}
      toast={ctx.toast}
      onAddProject={ctx.openAddProject}
      loadFailed={ctx.projectsLoadState === 'failed'}
      onNavigate={(target) => {
        if (target.startsWith('mcps:')) {
          nav.toPlugin(target.slice('mcps:'.length));
        } else if (target.startsWith('mcps-project:')) {
          nav.toPlugins(target.slice('mcps-project:'.length));
        } else if (target.startsWith('planning:')) {
          nav.toPlanningTask(target.slice('planning:'.length));
        } else if (target.startsWith('import-workflow-bundle:')) {
          // KT-2202 — a workflow bundle opens in Automation's import drawer.
          const origin = bundleOriginOf(target.slice('import-workflow-bundle:'.length));
          if (origin) nav.toAutomation({ tab: 'workflows', resourceId: null, runId: null }, { intent: { importBundle: origin } });
        } else if (target.startsWith('workflow:')) {
          nav.toAutomation({ tab: 'workflows', resourceId: target.slice('workflow:'.length), runId: null });
        } else if (target.startsWith('live-page:')) {
          nav.toLivePage(target.slice('live-page:'.length));
        } else if (target.startsWith('instructions:')) {
          // KT-1924 — « Gérer »: Automation › « Consignes des agents », on the project.
          nav.toInstructions('skills', target.slice('instructions:'.length));
        } else {
          nav.toPage(target as DashboardPage);
        }
      }}
      onSetDiscPrefill={ctx.setDiscPrefill}
      onAutoRunDiscussion={(discussionId) => nav.toDiscussion(discussionId, { autoRun: true })}
      onOpenDiscussion={nav.toDiscussion}
      onRefetch={ctx.refetchProjects}
      onRefetchDiscussions={ctx.refetchDiscussions}
      onRefetchSkills={ctx.refetchSkills}
      onRefetchDrift={ctx.refetchDrift}
      expandedId={expandedId}
      onSetExpandedId={selectProject}
      projectLocation={location}
      onProjectLocationChange={followLocation}
    />
  );
}
