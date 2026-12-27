import { useLayoutEffect, useMemo, useRef } from 'react';
import { useNavigate } from 'react-router';
import {
  PAGE_PATHS, automationPath, designSystemPath, discussionComparePath, discussionPath, livePagePath, planningTaskPath, pluginPath,
  pluginsPath,
  projectPath, settingsSectionPath, settingsSubPagePath, workflowPath,
  workflowReviewPath,
  type AutomationIntent, type AutomationSelection, type DashboardPage, type DesignSystemLocation, type DiscussionsIntent,
  type ProjectLocation,
  type SettingsIntent,
  type SettingsSubPage,
} from '../lib/routes';
import { instructionsPath, type InstructionKind } from '../lib/agentInstructions';

export interface KronnNavigateOptions {
  /** Replace the current history entry instead of adding one (redirects). */
  replace?: boolean;
}

export interface KronnNavigate {
  toPage: (page: DashboardPage, options?: KronnNavigateOptions) => void;
  /** The Projects page with this project open, optionally on one of its views. */
  toProject: (projectId: string, options?: KronnNavigateOptions & ProjectLocation) => void;
  /** The Discussions page with this discussion open, and what to do on arrival. */
  toDiscussion: (discussionId: string, options?: KronnNavigateOptions & DiscussionsIntent) => void;
  /** The Discussions page on a comparison, by its run. */
  toDiscussionCompare: (runId: string, options?: KronnNavigateOptions) => void;
  /** The Discussions page as it was left, and what to do on arrival. */
  toDiscussions: (intent?: DiscussionsIntent) => void;
  /** The Planning page with this task open. */
  toPlanningTask: (taskId: string, options?: KronnNavigateOptions) => void;
  /** The Automation page on this workflow, optionally revealing one of its runs. */
  toWorkflow: (workflowId: string, runId?: string | null, options?: KronnNavigateOptions) => void;
  /** The Automation page with the approval review open on this workflow. */
  toWorkflowReview: (workflowId: string) => void;
  /** The Automation page on this tab and resource. */
  toAutomation: (selection: AutomationSelection, options?: KronnNavigateOptions & { intent?: AutomationIntent }) => void;
  /** The Automation page as it was left, and what to do on arrival. */
  toWorkflows: (intent?: AutomationIntent) => void;
  /** KT-1924 — Automation › « Consignes des agents » on one kind's tab,
   *  optionally filtered on a project. */
  toInstructions: (kind?: InstructionKind, projectId?: string | null, options?: KronnNavigateOptions) => void;
  /** Configuration, scrolled to one of its anchors (a section or a field), and what to do there on arrival. */
  toSettingsSection: (sectionId: string, intent?: SettingsIntent, options?: KronnNavigateOptions) => void;
  /** KT-1923 — one of the five sub-pages of Settings, at its top. */
  toSettingsSubPage: (page: SettingsSubPage, options?: KronnNavigateOptions) => void;
  /** The design system sub-page of Configuration, on a tab and optionally one of its entries. */
  toDesignSystem: (location?: DesignSystemLocation, options?: KronnNavigateOptions) => void;
  /** The Plugins page with this config open. */
  toPlugin: (configId: string, options?: KronnNavigateOptions) => void;
  /** The Plugins page, filtered on a project when one is given. */
  toPlugins: (projectId?: string | null, options?: KronnNavigateOptions) => void;
  /** The Artifacts page with this Page open. */
  toLivePage: (pageId: string, options?: KronnNavigateOptions) => void;
}

function historyOptions({ replace }: KronnNavigateOptions = {}): KronnNavigateOptions {
  return replace === undefined ? {} : { replace };
}

function intentState({ autoRun, focusBatch, gitWorkspaceId, planTaskId }: DiscussionsIntent): DiscussionsIntent | null {
  const intent: DiscussionsIntent = {};
  if (autoRun) intent.autoRun = true;
  if (focusBatch) intent.focusBatch = focusBatch;
  if (gitWorkspaceId) intent.gitWorkspaceId = gitWorkspaceId;
  if (planTaskId) intent.planTaskId = planTaskId;
  return Object.keys(intent).length > 0 ? intent : null;
}

/**
 * Typed navigation between Kronn addresses. Components go through this hook
 * rather than `useNavigate`, so no path is ever built outside `lib/routes`.
 *
 * The returned object is stable for the component's whole life: it is safe
 * in effect and callback dependency lists. The router's own `navigate` is
 * rebuilt when the matched route changes (the Automation page spans several
 * routes), so it is read through a ref; every path here is absolute, so
 * nothing depends on the route it is called from.
 */
export function useKronnNavigate(): KronnNavigate {
  const latest = useNavigate();
  const navigateRef = useRef(latest);
  useLayoutEffect(() => { navigateRef.current = latest; }, [latest]);
  return useMemo(() => ({
    toPage: (page, options) => {
      void navigateRef.current(PAGE_PATHS[page], historyOptions(options));
    },
    toProject: (projectId, options = {}) => {
      void navigateRef.current(projectPath(projectId, options), historyOptions(options));
    },
    toDiscussion: (discussionId, options = {}) => {
      void navigateRef.current(discussionPath(discussionId), { ...historyOptions(options), state: intentState(options) });
    },
    toDiscussionCompare: (runId, options) => {
      void navigateRef.current(discussionComparePath(runId), historyOptions(options));
    },
    toDiscussions: (intent = {}) => {
      void navigateRef.current(PAGE_PATHS.discussions, { state: intentState(intent) });
    },
    toPlanningTask: (taskId, options) => {
      void navigateRef.current(planningTaskPath(taskId), historyOptions(options));
    },
    toWorkflow: (workflowId, runId, options) => {
      void navigateRef.current(workflowPath(workflowId, runId), historyOptions(options));
    },
    toWorkflowReview: workflowId => {
      void navigateRef.current(workflowReviewPath(workflowId));
    },
    toAutomation: (selection, options) => {
      void navigateRef.current(automationPath(selection), { ...historyOptions(options), state: options?.intent ?? null });
    },
    toWorkflows: (intent = {}) => {
      void navigateRef.current(PAGE_PATHS.workflows, { state: intent.preset ? { preset: intent.preset } : null });
    },
    toInstructions: (kind = 'skills', projectId = null, options) => {
      void navigateRef.current(instructionsPath(kind, projectId), historyOptions(options));
    },
    toSettingsSection: (sectionId, intent = {}, options) => {
      const state: SettingsIntent = {};
      if (intent.modelTier) state.modelTier = intent.modelTier;
      void navigateRef.current(settingsSectionPath(sectionId), {
        ...historyOptions(options),
        state: Object.keys(state).length > 0 ? state : null,
      });
    },
    toSettingsSubPage: (page, options) => {
      void navigateRef.current(settingsSubPagePath(page), historyOptions(options));
    },
    toDesignSystem: (location, options) => {
      void navigateRef.current(designSystemPath(location), historyOptions(options));
    },
    toPlugin: (configId, options) => {
      void navigateRef.current(pluginPath(configId), historyOptions(options));
    },
    toPlugins: (projectId, options) => {
      void navigateRef.current(pluginsPath(projectId), historyOptions(options));
    },
    toLivePage: (pageId, options) => {
      void navigateRef.current(livePagePath(pageId), historyOptions(options));
    },
  }), []);
}
