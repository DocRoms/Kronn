import { Fragment, memo, useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { discussionPath, planningTaskPath } from '../lib/routes';
import { newTabClickProps } from '../lib/newTabNavigation';
import {
  Archive,
  ArchiveRestore,
  Bot,
  Check,
  ChevronRight,
  Circle,
  Clock3,
  Copy,
  Folder,
  GitBranch,
  History,
  Link2,
  Loader2,
  LockOpen,
  Play,
  Plus,
  RotateCcw,
  Star,
  Target,
  X,
} from 'lucide-react';
import { discussions as discussionApi, orchestration, planning, type CampaignView, type RoomTaskProject } from '../lib/api';
import { campaignForTask } from '../lib/roomCampaigns';
import { listAllPlanningTasks } from '../lib/planningPages';
import { guardOpenForms } from '../lib/unsavedForms';
import { useDirtyForm } from '../hooks/useDirtyForm';
import { useT } from '../lib/I18nContext';
import { useIsMobile } from '../hooks/useMediaQuery';
import { useCollectionSidebarOpen } from '../hooks/usePersistentSidebarOpen';
import { userError } from '../lib/userError';
import { CopyIdPill } from '../components/CopyIdPill';
import { DetailHeader, type DetailHeaderDetails } from '../components/ui/DetailHeader';
import { DetailSidePanel } from '../components/detailPanels';
import { useDetailPanel } from '../components/useDetailPanel';
import { Button } from '../components/ui/Button';
import { Dialog } from '../components/ui/Dialog';
import { Menu } from '../components/ui/Menu';
import { TaskLaunchDialog } from '../components/TaskLaunchDialog';
import { StatusBadge } from '../components/ui/StatusBadge';
import type { StatusTone } from '../components/ui/statusTones';
import { ContextHelp } from '../components/ContextHelp';
import { CollectionShell, type CollectionActionConfirm, type CollectionFilterGroup, type CollectionSectionsContext } from '../components/CollectionShell';
import { useConfirm } from '../components/ui/useConfirm';
import { useCollectionView } from '../hooks/useCollectionView';
import type { CollectionRowModel } from '../components/CollectionRow';
import type { CollectionSection } from '../components/CollectionSection';
import type { MenuItem } from '../components/ui/Menu';
import { CollectionSidebarFooter } from '../components/CollectionSidebarFooter';
import { TaskDescription } from '../components/TaskDescription';
import { LiveExecutionLink } from '../components/LiveExecutionLink';
import { useObjectPins } from '../hooks/useObjectPins';
import type { ToastFn } from '../hooks/useToast';
import type {
  Discussion,
  DiscussionWorkspace,
  JsonValue,
  PlanningTaskDetail,
  PlanningTaskEvent,
  PlanningTaskPriority,
  PlanningTaskStatus,
  PlanningTaskSummary,
  Project,
} from '../types/generated';
import { DodEvidencePrompt } from '../components/DodEvidencePrompt';
import './DiscussionsPage.css';
import './PlanningPage.css';
import { LoadingState } from '../components/LoadingState';
import { awaitingMergeTitle, shortBranch } from '../lib/awaitingMerge';
import { SMART_SECTIONS_MIN_ITEMS } from '../lib/constants';

interface Props {
  /** The task to open on mount, when the page keeps its own selection. */
  initialSelectedTaskId?: string | null;
  /**
   * The open task, when the caller owns the selection (the address does):
   * the page reports every change through `onSelectedTaskChange` and follows
   * whatever it is then given. Leave undefined to let the page keep its own.
   */
  selectedTaskId?: string | null;
  onSelectedTaskChange?: (taskId: string | null) => void;
  projects: Project[];
  discussions: Discussion[];
  toast: ToastFn;
  /** Opens a discussion; with a workspace, its Git panel on that workspace. */
  onNavigateDiscussion: (discussionId: string, options?: { gitWorkspaceId?: string; planTaskId?: string }) => void;
}

interface TaskCounts {
  total: number;
  byProject: Record<string, number>;
  unassigned: number;
}

const PRIORITIES: PlanningTaskPriority[] = ['critical', 'high', 'normal', 'low'];
const PLANNING_COLLAPSED_STORAGE_KEY = 'kronn:planningCollapsedSections';
const getTaskSummaryId = (task: PlanningTaskSummary) => task.id;
const isPinnedTask = (task: PlanningTaskSummary) => task.pinned;
// One tone per status, for the list row and the detail header alike: blocked
// keeps the error colour it always had.
const TASK_STATUS_TONE: Record<PlanningTaskStatus, StatusTone> = {
  idea: 'neutral', todo: 'neutral', in_progress: 'info', blocked: 'danger', done: 'success', archived: 'neutral',
};

function readCollapsedPlanningSections(): Set<string> {
  try {
    const parsed = JSON.parse(localStorage.getItem(PLANNING_COLLAPSED_STORAGE_KEY) ?? '[]') as unknown;
    return Array.isArray(parsed)
      ? new Set(parsed.filter((section): section is string => typeof section === 'string'))
      : new Set();
  } catch {
    return new Set();
  }
}

function byMostRecentlyUpdated(
  left: Pick<PlanningTaskSummary, 'updated_at'>,
  right: Pick<PlanningTaskSummary, 'updated_at'>,
): number {
  return Date.parse(right.updated_at) - Date.parse(left.updated_at);
}

function titleTokens(value: string): Set<string> {
  return new Set(
    value.normalize('NFD')
      .replace(/\p{Diacritic}/gu, '')
      .toLowerCase()
      .split(/[^\p{Letter}\p{Number}]+/u)
      .filter(token => token.length > 2),
  );
}

function PlanningPageView({
  initialSelectedTaskId,
  selectedTaskId,
  onSelectedTaskChange,
  projects,
  discussions,
  toast,
  onNavigateDiscussion,
}: Props) {
  const { t, tp } = useT();
  const isMobile = useIsMobile();
  const [tasks, setTasks] = useState<PlanningTaskSummary[]>([]);
  // The backend's counts for the whole filtered set. `tasks` is only the loaded
  // page, so a group cannot count its own rows: a project's count here is the
  // one the project tab and `task_list` report.
  const [counts, setCounts] = useState<TaskCounts>({ total: 0, byProject: {}, unassigned: 0 });
  const [search, setSearch] = useState('');
  // KT-1894 — the filters survive a reload; the server applies them.
  const planningView = useCollectionView('planning');
  const status = (planningView.view.filters['status'] ?? '') as PlanningTaskStatus | '';
  const priorityFilter = (planningView.view.filters['priority'] ?? '') as PlanningTaskPriority | '';
  const projectId = planningView.view.filters['project'] ?? '';
  const withDiscussion = (planningView.view.filters['link'] ?? '') as '' | 'yes' | 'no';
  const tag = planningView.view.filters['tag'] ?? '';
  const [quickTitle, setQuickTitle] = useState('');
  const [quickPriority, setQuickPriority] = useState<PlanningTaskPriority>('normal');
  const [createModalOpen, setCreateModalOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [ownSelectedId, setOwnSelectedId] = useState<string | null>(initialSelectedTaskId ?? null);
  const selectedId = selectedTaskId !== undefined ? selectedTaskId : ownSelectedId;
  const [sidebarOpen, setSidebarOpen] = useCollectionSidebarOpen(isMobile, selectedId);
  const setSelectedId = useCallback((taskId: string | null) => {
    setOwnSelectedId(taskId);
    onSelectedTaskChange?.(taskId);
  }, [onSelectedTaskChange]);
  const [loadedDetail, setDetail] = useState<PlanningTaskDetail | null>(null);
  // The pane shows the selected task only once it is loaded: a selection made
  // elsewhere (Back, a link) must not show the previous task's detail.
  const detail = loadedDetail && loadedDetail.id === selectedId ? loadedDetail : null;
  const detailLoading = selectedId !== null && detail === null;
  // KT-1900 — the task's history sits in the side panel; the centre is the form.
  const sidePanel = useDetailPanel('task', 'activity', 'task-details-btn');
  const [saving, setSaving] = useState(false);
  const [tasksLoaded, setTasksLoaded] = useState(false);
  // The page ceiling was hit: the sidebar lists a prefix of `counts.total`.
  const [tasksTruncated, setTasksTruncated] = useState(false);
  // Settled on the first answer, failed or not: the loader never outlives it.
  const [tasksSettled, setTasksSettled] = useState(false);
  const scheduledFetchRef = useRef<(() => Promise<void>) | null>(null);
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(readCollapsedPlanningSections);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const createTriggerRef = useRef<HTMLButtonElement>(null);
  const createTitleRef = useRef<HTMLInputElement>(null);
  const createModalRef = useRef<HTMLElement>(null);
  const createWasOpenRef = useRef(false);
  const creatingRef = useRef(false);

  useEffect(() => {
    try {
      localStorage.setItem(PLANNING_COLLAPSED_STORAGE_KEY, JSON.stringify([...collapsedSections]));
    } catch {
      // localStorage may be unavailable in private/restricted browser modes.
    }
  }, [collapsedSections]);

  const isSectionCollapsed = useCallback(
    (section: string) => !search.trim() && collapsedSections.has(section),
    [collapsedSections, search],
  );

  const toggleSection = useCallback((section: string) => {
    setCollapsedSections(previous => {
      const next = new Set(previous);
      if (next.has(section)) next.delete(section);
      else next.add(section);
      return next;
    });
  }, []);

  // Every page of the filtered set, so a group lists exactly the rows its count
  // announces. A newer query supersedes an older one still paging.
  const fetchSeqRef = useRef(0);
  const fetchTasks = useCallback(async () => {
    const seq = ++fetchSeqRef.current;
    try {
      const result = await listAllPlanningTasks({
        ...(search.trim() ? { search: search.trim() } : {}),
        ...(status ? { status } : {}),
        ...(priorityFilter ? { priority: priorityFilter } : {}),
        ...(projectId ? { projectId } : {}),
        ...(tag ? { tag } : {}),
        ...(withDiscussion === '' ? {} : { withDiscussion: withDiscussion === 'yes' }),
      }, () => seq !== fetchSeqRef.current);
      if (!result) return;
      setTasks(result.items);
      setTasksTruncated(result.truncated);
      setCounts({
        total: result.total,
        byProject: result.project_totals,
        unassigned: result.unassigned_total,
      });
      setTasksLoaded(true);
    } catch (cause) {
      if (seq === fetchSeqRef.current) toast(userError(cause), 'error');
    } finally {
      if (seq === fetchSeqRef.current) setTasksSettled(true);
    }
  }, [priorityFilter, projectId, search, status, tag, toast, withDiscussion]);

  // A mutation that can move a task in or out of a group (creation, subtask,
  // project or discussion link, archive) re-reads the rows and the counts
  // together; the local edit it follows only bridges the round trip. It settles
  // after an await, so it reads the fetch of the filters in force when it
  // settles, never the closure it was created with: an old one would reload
  // filters the user has since changed and win the request sequence.
  const latestFetchRef = useRef(fetchTasks);
  useEffect(() => { latestFetchRef.current = fetchTasks; }, [fetchTasks]);
  const refreshTasks = useCallback(() => { void latestFetchRef.current(); }, []);

  // The debounce is for typing in the filters; the first load starts at once.
  // A re-run for the same query (StrictMode's double mount) fetches nothing.
  useEffect(() => {
    const previous = scheduledFetchRef.current;
    if (previous === fetchTasks) return;
    scheduledFetchRef.current = fetchTasks;
    if (previous === null) {
      void fetchTasks();
      return;
    }
    const timer = setTimeout(() => { void fetchTasks(); }, 180);
    return () => clearTimeout(timer);
  }, [fetchTasks]);

  useEffect(() => {
    if (!selectedId) return;
    let cancelled = false;
    planning.get(selectedId)
      .then(item => {
        if (!cancelled) setDetail(item);
      })
      .catch(cause => {
        if (cancelled) return;
        setSelectedId(null);
        toast(userError(cause), 'error');
      });
    return () => { cancelled = true; };
  }, [selectedId, setSelectedId, toast]);

  useEffect(() => {
    if (createModalOpen) {
      createWasOpenRef.current = true;
      createTitleRef.current?.focus();
      return;
    }
    if (createWasOpenRef.current) {
      createWasOpenRef.current = false;
      createTriggerRef.current?.focus();
    }
  }, [createModalOpen]);

  const tags = useMemo(
    () => [...new Set(tasks.flatMap(task => task.tags))].sort((a, b) => a.localeCompare(b)),
    [tasks],
  );
  const duplicateCandidates = useMemo(() => {
    const query = titleTokens(quickTitle);
    if (query.size === 0) return [];
    return tasks
      .map(task => {
        const candidate = titleTokens(task.title);
        const overlap = [...query].filter(token => candidate.has(token)).length;
        const union = new Set([...query, ...candidate]).size;
        return { task, score: union > 0 ? overlap / union : 0 };
      })
      .filter(item => item.score >= 0.5)
      .sort((a, b) => b.score - a.score)
      .slice(0, 3)
      .map(item => item.task);
  }, [quickTitle, tasks]);

  const selectTask = (taskId: string | null) => guardOpenForms(() => setSelectedId(taskId));

  const createQuickTask = async (): Promise<boolean> => {
    const title = quickTitle.trim();
    if (!title || creatingRef.current) return false;
    creatingRef.current = true;
    setCreating(true);
    try {
      const created = await planning.create({ title, priority: quickPriority, status: 'idea' });
      setTasks(previous => [...previous, created]);
      refreshTasks();
      createForm.release();
      setQuickTitle('');
      setCreateModalOpen(false);
      // KT-2329 — the new task opens, as every collection opens what it just created.
      setSelectedId(created.id);
      toast(t('planning.created'), 'success');
      return true;
    } catch (cause) {
      toast(userError(cause), 'error');
      return false;
    } finally {
      creatingRef.current = false;
      setCreating(false);
    }
  };

  const createForm = useDirtyForm({
    current: { quickTitle, quickPriority },
    save: quickTitle.trim() && !creating ? createQuickTask : undefined,
    enabled: createModalOpen,
  });
  const leaveCreateModal = () => {
    setQuickTitle('');
    setCreateModalOpen(false);
  };
  const closeCreateModal = () => {
    if (!creatingRef.current) createForm.guard(leaveCreateModal);
  };

  const handleCreateModalKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
    // A question asked above the dialog bubbles here through React: it is not this dialog's key.
    if (!event.currentTarget.contains(event.target as Node)) return;
    if (event.key === 'Escape') {
      event.preventDefault();
      closeCreateModal();
      return;
    }
    if (event.key !== 'Tab') return;
    const focusable = [...(createModalRef.current?.querySelectorAll<HTMLElement>(
      'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
    ) ?? [])];
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  };

  const updateTask = async (
    taskId: string,
    patch: Parameters<typeof planning.update>[1],
  ) => {
    const updated = await planning.update(taskId, patch);
    setTasks(previous => previous.map(item => item.id === taskId ? updated : item));
    if (selectedId === taskId) setDetail(updated);
    refreshTasks();
    return updated;
  };

  // KT-1896 — the favourite is the task's `pinned`, written through its API.
  const { isFavorite: isFavoriteTask, toggle: toggleFavoriteTask } = useObjectPins<PlanningTaskSummary>({
    items: tasks,
    getId: getTaskSummaryId,
    isPinned: isPinnedTask,
    save: (taskId, pinned) => updateTask(taskId, { pinned }),
    onError: error => toast(t('collection.favoriteError', userError(error)), 'error'),
  });

  // KT-1901 — the header's status step and the form's Save make the same call.
  const saveDetail = async (taskId: string, patch: Parameters<typeof planning.update>[1]): Promise<boolean> => {
    setSaving(true);
    try {
      await updateTask(taskId, patch);
      toast(t('planning.saved'), 'success');
      return true;
    } catch (cause) {
      toast(userError(cause), 'error');
      return false;
    } finally {
      setSaving(false);
    }
  };

  // KT-1901 — the plan panel's launch dialog, fed the way that panel feeds it.
  const linkControlId = useId();
  const [launch, setLaunch] = useState<TaskLaunch | null>(null);
  const [launchLoading, setLaunchLoading] = useState(false);
  const launchDiscussion = launch ? discussions.find(item => item.id === launch.discussionId) : undefined;
  // A room without a project keeps one campaign without one (see the plan panel).
  const roomProjectId = launchDiscussion?.project_id ?? null;
  const launchProjectId = roomProjectId ? launch?.project?.project_id ?? roomProjectId : null;
  const launchElsewhere = roomProjectId !== null && launchProjectId !== roomProjectId;
  // Only the checkouts of the project the task launches in.
  const launchWorkspaces = launchProjectId
    ? (launch?.workspaces ?? []).filter(workspace => workspace.project_id === launchProjectId)
    : launch?.workspaces ?? [];
  const handToAgent = async (task: PlanningTaskDetail, discussionId: string) => {
    setLaunchLoading(true);
    try {
      const [room, workspaces] = await Promise.all([
        orchestration.discussionCampaigns(discussionId),
        discussionApi.workspaces(discussionId),
      ]);
      // KT-2354 — the campaign of the task's own project, or a new one there.
      const { campaign, project } = campaignForTask(room, task.id);
      if (project?.project_id && !project.runs_workers) {
        toast(t('orch.launch.noCodeGrant', project.project_name ?? ''), 'error');
        return;
      }
      setLaunch({ taskId: task.id, taskReference: task.reference, discussionId, campaign, project, workspaces });
    } catch (cause) {
      toast(userError(cause), 'error');
    } finally {
      setLaunchLoading(false);
    }
  };

  const copyTaskId = useCallback((id: string) => {
    void Promise.resolve()
      .then(() => navigator.clipboard.writeText(id))
      .then(() => toast(t('disc.idCopied'), 'success'), () => toast(t('disc.idCopyFailed'), 'error'));
  }, [t, toast]);

  const archiveSelectedTasks = async (selected: PlanningTaskSummary[]) => {
    try {
      const archived = await Promise.all(selected.map(task => planning.update(task.id, { status: 'archived' })));
      const archivedIds = new Set(archived.map(task => task.id));
      setTasks(previous => previous.map(task => archived.find(item => item.id === task.id) ?? task));
      refreshTasks();
      if (selectedId && archivedIds.has(selectedId)) setSelectedId(null);
      toast(tp('collection.archiveSuccess', selected.length), 'success');
    } catch (cause) {
      toast(t('collection.deleteError', userError(cause)), 'error');
      throw cause;
    }
  };

  const getTaskId = useCallback((task: PlanningTaskSummary) => task.id, []);
  const getTaskTitle = useCallback((task: PlanningTaskSummary) => task.title, []);
  const projectNames = useMemo(() => new Map(projects.map(project => [project.id, project.name])), [projects]);
  // KT-1895 — archiving asks first, from the selection bar or a row's menu.
  const archiveConfirm = (selected: PlanningTaskSummary[]): CollectionActionConfirm => ({
    title: tp('planning.bulk.archiveTitle', selected.length),
    confirmLabel: tp('planning.bulk.archiveAction', selected.length),
  });
  const { confirm: askConfirm, dialog: confirmDialog } = useConfirm();
  // KT-2330 — starting a task that still waits on others asks first, naming them.
  const saveTaskPatch = async (task: PlanningTaskDetail, patch: TaskPatch): Promise<boolean> => {
    const waitingOn = task.status === 'in_progress' || patch.status !== 'in_progress' ? [] : openBlockers(task);
    if (waitingOn.length > 0) {
      const names = waitingOn
        .map(blocker => t('planning.startBlocked.blocker', blocker.reference, t(`planning.status.${blocker.status}`)))
        .join(', ');
      const confirmed = await askConfirm({
        title: t('planning.startBlocked.title', task.reference),
        message: t('planning.startBlocked.message', names),
        confirmLabel: t('planning.startBlocked.action', task.reference),
        tone: 'primary',
      });
      if (!confirmed) return false;
    }
    return saveDetail(task.id, patch);
  };
  // KT-2243 — a task that runs is never archived: the dialog says why instead.
  const [unarchivable, setUnarchivable] = useState<PlanningTaskSummary | null>(null);
  const archiveOneTask = async (task: PlanningTaskSummary) => {
    if (runningExecution(task)) {
      setUnarchivable(task);
      return;
    }
    const request = archiveConfirm([task]);
    const message = `${t('collection.confirm.itemName', task.title)} ${t('planning.archiveConfirm.message')}`;
    if (!await askConfirm({ ...request, message, tone: 'primary' })) return;
    await archiveSelectedTasks([task]);
  };
  const archiveRef = useRef(archiveOneTask);
  useEffect(() => { archiveRef.current = archiveOneTask; });

  // KT-1893 — the row as data: reference, parent and subtasks on the meta
  // line, the status (or "awaiting merge") as the row status.
  const row = useMemo<CollectionRowModel<PlanningTaskSummary>>(() => ({
    getMeta: (task, state) => {
      const parts = [task.reference];
      if (task.parent_reference) parts.push(`${task.parent_reference} ${task.parent_title ?? ''}`.trim());
      if (task.total_subtasks > 0) parts.push(`${task.completed_subtasks}/${task.total_subtasks}`);
      // A shortcut section does not say which project the task is in.
      if (state.sectionId === 'favorites' || state.sectionId === 'recent') {
        parts.push(...task.project_ids.map(id => projectNames.get(id) ?? id.slice(0, 8)));
      }
      return parts.join(' · ');
    },
    getStatus: task => (task.awaiting_merge
      ? {
        tone: 'warning',
        label: t('planning.row.awaitingMerge'),
        hint: `${t('planning.status.awaitingMerge', shortBranch(task.awaiting_merge.branch))} — ${awaitingMergeTitle(task.awaiting_merge)}`,
        testId: 'planning-row-status',
      }
      : { tone: TASK_STATUS_TONE[task.status], label: t(`planning.status.${task.status}`), testId: 'planning-row-status' }),
    rowActions: task => {
      const actions: MenuItem[] = [{ id: 'copy-id', label: t('disc.copyId'), icon: <Copy />, onSelect: () => copyTaskId(task.id) }];
      if (task.status !== 'archived') actions.push({ id: 'archive', label: t('disc.archive'), icon: <Archive />, onSelect: () => { void archiveRef.current(task).catch(error => toast(userError(error), 'error')); } });
      return actions;
    },
  }), [copyTaskId, projectNames, t, toast]);

  const sections = ({ visibleItems, selectionMode }: CollectionSectionsContext<PlanningTaskSummary>): CollectionSection<PlanningTaskSummary>[] => {
    // A search unfolds every section; a selection unfolds the projects too.
    const section = (id: string, unfoldInSelection: boolean) => ({
      collapsed: (!unfoldInSelection || !selectionMode) && isSectionCollapsed(id),
      onToggle: () => toggleSection(id),
    });
    // "Favourites only" narrows the rows here, not the server's counts.
    const localCounts = planningView.view.favoritesOnly;
    const favorites = selectionMode ? [] : visibleItems.filter(isFavoriteTask);
    // As in Projects and Discussions: a recent section only on a large backlog (KT-2335).
    const smart = !selectionMode && tasks.length >= SMART_SECTIONS_MIN_ITEMS;
    const recent = !smart ? [] : visibleItems
      .filter(task => !isFavoriteTask(task))
      .sort(byMostRecentlyUpdated)
      .slice(0, 10);
    const projectGroups = [...new Set(visibleItems.flatMap(task => task.project_ids))]
      .map(id => ({ id, label: projectNames.get(id) ?? id.slice(0, 8) }))
      .sort((left, right) => left.label.localeCompare(right.label));
    const generalTasks = visibleItems.filter(task => task.project_ids.length === 0);
    const groups: CollectionSection<PlanningTaskSummary>[] = [];
    if (generalTasks.length > 0) groups.push({
      id: 'general', label: t('disc.general'), icon: <Target size={12} />, items: generalTasks,
      count: localCounts ? generalTasks.length : counts.unassigned, ...section('general', true),
    });
    for (const project of projectGroups) {
      const items = visibleItems.filter(task => task.project_ids.includes(project.id));
      groups.push({
        id: `project:${project.id}`, label: project.label, icon: <Folder size={12} />, items,
        count: localCounts ? items.length : counts.byProject[project.id] ?? items.length, ...section(`project:${project.id}`, true),
      });
    }
    const out: CollectionSection<PlanningTaskSummary>[] = [];
    if (favorites.length > 0) out.push({ id: 'favorites', label: t('disc.favorites'), icon: <Star size={12} />, items: favorites, ...section('favorites', false) });
    if (recent.length > 0) out.push({ id: 'recent', label: t('disc.recent'), icon: <Clock3 size={12} />, items: recent, ...section('recent', false) });
    if (visibleItems.length > 0) out.push({
      id: 'projects', label: t('projects.title'), icon: <Folder size={12} />, count: localCounts ? visibleItems.length : counts.total,
      sections: groups, ...section('projects', true),
    });
    return out;
  };

  // KT-1894 — the server filters the tasks (`fetchTasks`), the counts with them.
  const planningFilters: CollectionFilterGroup<PlanningTaskSummary>[] = [
    {
      id: 'status', label: t('planning.filter.status'), anyLabel: t('planning.allStatuses'),
      options: (['idea', 'todo', 'in_progress', 'blocked', 'done', 'archived'] as PlanningTaskStatus[]).map(value => ({ value, label: t(`planning.status.${value}`) })),
    },
    {
      id: 'project', label: t('planning.filter.project'), anyLabel: t('planning.allProjects'),
      options: projects.map(project => ({ value: project.id, label: project.name })),
    },
    {
      id: 'priority', label: t('planning.filter.priority'), anyLabel: t('planning.allPriorities'),
      options: PRIORITIES.map(value => ({ value, label: t(`planning.priority.${value}`) })),
    },
    {
      id: 'link', label: t('planning.filter.link'), anyLabel: t('planning.allLinks'),
      options: [{ value: 'yes', label: t('planning.withDiscussion') }, { value: 'no', label: t('planning.withoutDiscussion') }],
    },
    ...(tags.length > 0 || tag ? [{
      id: 'tag', label: t('planning.filter.tag'), anyLabel: t('planning.allTags'),
      options: tags.map(value => ({ value, label: value })),
    }] : []),
  ];

  return (
    <div className="planning-page">
      <div className="planning-shell">
        <CollectionShell<PlanningTaskSummary>
          ariaLabel={t('planning.title')}
          getItemPath={task => planningTaskPath(task.id)}
          // One count, like the other lists: the active / done split did not fit the bar.
          title={<><Target size={17} /> {t('planning.title')}</>}
          titleCount={tasks.length}
          headerActions={<ContextHelp title={t('contextHelp.planning.title')}>
            <p>{t('contextHelp.planning.intro')}</p>
            <ul>
              <li>{t('contextHelp.planning.global')}</li>
              <li>{t('contextHelp.planning.discussions')}</li>
              <li>{t('contextHelp.planning.priority')}</li>
              <li>{t('contextHelp.planning.orchestration')}</li>
            </ul>
            <p className="kr-context-help-agent-note">{t('contextHelp.planning.mcp')}</p>
          </ContextHelp>}
          createAction={{
            label: t('planning.quickCreate'), onSelect: () => setCreateModalOpen(true),
          }}
          empty={{
            firstUse: { title: t('planning.empty.title'), description: t('planning.empty.description') },
            noResult: { title: t('planning.emptyBacklogFiltered') },
            nothingSelected: { title: t('planning.selectTitle'), description: t('planning.selectHint') },
          }}
          loadState={!tasksSettled ? 'loading' : !tasksLoaded ? 'failed' : undefined}
          onRetryLoad={() => { setTasksSettled(false); void fetchTasks(); }}
          createActionRef={createTriggerRef}
          filters={planningFilters}
          items={tasks}
          getId={getTaskId}
          getLabel={getTaskTitle}
          // The backend search also matches the reference, the tags and the
          // description; filtering again here would hide rows the counts include.
          filterQuery={false}
          isFavorite={isFavoriteTask}
          onToggleFavorite={task => void toggleFavoriteTask(task)}
          persistence={{
            query: search,
            onQueryChange: setSearch,
            favoritesOnly: planningView.view.favoritesOnly,
            onFavoritesOnlyChange: planningView.setFavoritesOnly,
            filterValues: planningView.view.filters,
            onFilterValueChange: planningView.setFilter,
          }}
          selectedId={selectedId}
          onSelect={id => selectTask(id)}
          selectedIds={selectedIds}
          onSelectedIdsChange={setSelectedIds}
          actions={[{
            id: 'archive',
            label: t('collection.archiveSelected'),
            icon: <Archive size={15} />,
            danger: true,
            disabled: selected => selected.length === 0,
            confirm: archiveConfirm,
            onSelect: archiveSelectedTasks,
          }]}
          row={row}
          sections={sections}
          isMobile={isMobile}
          sidebarOpen={sidebarOpen}
          onSidebarOpenChange={setSidebarOpen}
          globalSearchShortcut
          labels={{
            search: t('planning.search'),
            favorites: t('collection.favorites'),
            moreActions: t('collection.moreActions'),
            openCollection: t('collection.openCollection'),
            closeCollection: t('collection.closeCollection'),
            selectItem: t('collection.selectItem'),
            rowActions: t('collection.moreActions'),
            addFavorite: t('wf.pin'),
            removeFavorite: t('wf.unpin'),
          }}
          slots={{
            // A truncated list says so under its last row, above the shortcuts.
            sidebarFooter: <>
              {tasksTruncated && <p className="planning-truncated" role="status">{t('planning.truncated', tasks.length, counts.total)}</p>}
              <CollectionSidebarFooter
                label={t('planning.sidebar.hint')}
                navigateLabel={t('disc.sidebar.navigate')}
                searchLabel={t('disc.sidebar.searchShortcut')}
              />
            </>,
            renderDetail: () => {
              if (!selectedId) return null;
              return (
                <aside className="planning-detail" aria-label={t('planning.taskActions')}>
                  {/* KT-1898 — the shared detail header; no cross: Escape leaves the task.
                      KT-2243 — its « … » menu ends with Archive: a task is never deleted. */}
                  {detail && (
                    <TaskDetailHeader
                      task={detail}
                      discussions={discussions}
                      busy={saving}
                      launching={launchLoading}
                      linkControlId={linkControlId}
                      details={sidePanel.details}
                      onClose={() => selectTask(null)}
                      onStep={patch => void saveTaskPatch(detail, patch)}
                      onHandToAgent={discussionId => void handToAgent(detail, discussionId)}
                      onArchive={() => { void archiveRef.current(detail).catch(error => toast(userError(error), 'error')); }}
                    />
                  )}
                  {detail && sidePanel.active && (
                    <DetailSidePanel
                      kind="task"
                      title={detail.title}
                      railLabel={t('planning.panel.group')}
                      activeId={sidePanel.active}
                      onSelect={sidePanel.open}
                      onClose={sidePanel.close}
                      closeLabel={t('planning.panel.close')}
                      returnFocusRef={sidePanel.buttonRef}
                      panels={{
                        activity: {
                          label: t('planning.activity'),
                          icon: <History size={18} />,
                          render: () => <TaskActivity task={detail} />,
                        },
                      }}
                    />
                  )}
                  {detailLoading && <div className="planning-state"><LoadingState message={t('common.loading')} /></div>}
                  {detail && (
                    <PlanningDetailForm
                      key={detail.id}
                      task={detail}
                      projects={projects}
                      discussions={discussions}
                      saving={saving}
                      linkControlId={linkControlId}
                      onNavigateDiscussion={onNavigateDiscussion}
                      onOpenTask={selectTask}
                      onToggleDod={async (dodId, completed, evidence) => {
                        try {
                          const refreshed = await planning.updateDod(detail.id, dodId, {
                            completed,
                            ...(evidence ? { evidence } : {}),
                          });
                          setDetail(refreshed);
                          setTasks(previous => previous.map(item => item.id === refreshed.id ? refreshed : item));
                        } catch (cause) {
                          toast(userError(cause), 'error');
                          throw cause;
                        }
                      }}
                      onAddBlocker={async blockerTaskId => {
                        try {
                          const refreshed = await planning.addBlocker(detail.id, {
                            blocker_task_id: blockerTaskId,
                          });
                          setDetail(refreshed);
                          setTasks(previous => previous.map(item => item.id === refreshed.id ? refreshed : item));
                          toast(t('planning.blockerAdded'), 'success');
                        } catch (cause) {
                          toast(userError(cause), 'error');
                          throw cause;
                        }
                      }}
                      onRemoveBlocker={async blockerTaskId => {
                        try {
                          const refreshed = await planning.removeBlocker(detail.id, blockerTaskId);
                          setDetail(refreshed);
                          setTasks(previous => previous.map(item => item.id === refreshed.id ? refreshed : item));
                          toast(t('planning.blockerRemoved'), 'success');
                        } catch (cause) {
                          toast(userError(cause), 'error');
                          throw cause;
                        }
                      }}
                      onLinkDiscussion={async discussionId => {
                        try {
                          await planning.linkDiscussion(detail.id, {
                            discussion_id: discussionId,
                            placement: 'active',
                            is_primary: false,
                          });
                          const refreshed = await planning.get(detail.id);
                          setDetail(refreshed);
                          setTasks(previous => previous.map(item => item.id === refreshed.id ? refreshed : item));
                          refreshTasks();
                          toast(t('planning.discussionLinked'), 'success');
                        } catch (cause) {
                          toast(userError(cause), 'error');
                          throw cause;
                        }
                      }}
                      onCreateSubtask={async title => {
                        try {
                          const created = await planning.create({
                            title,
                            status: 'todo',
                            priority: detail.priority,
                            parent_id: detail.id,
                            project_ids: detail.project_ids,
                          });
                          const refreshed = await planning.get(detail.id);
                          setDetail(refreshed);
                          setTasks(previous => [
                            ...previous.map(item => item.id === refreshed.id ? refreshed : item),
                            created,
                          ]);
                          refreshTasks();
                          toast(t('planning.subtaskCreated'), 'success');
                        } catch (cause) {
                          toast(userError(cause), 'error');
                          throw cause;
                        }
                      }}
                      onSave={patch => saveTaskPatch(detail, patch)}
                    />
                  )}
                </aside>
              );
            },
          }}
        />
      </div>
      {confirmDialog}
      {unarchivable && (
        <Dialog
          open
          role="alertdialog"
          size="sm"
          layer="nested"
          title={t('planning.archiveBlocked.title', unarchivable.reference)}
          description={t('planning.archiveBlocked.message')}
          onClose={() => setUnarchivable(null)}
          footer={<Button variant="neutral" onClick={() => setUnarchivable(null)}>{t('common.close')}</Button>}
        />
      )}
      {createModalOpen && (
        <div
          className="planning-create-modal-backdrop"
          role="presentation"
          onMouseDown={event => {
            if (event.target === event.currentTarget) closeCreateModal();
          }}
        >
          <section
            ref={createModalRef}
            className="planning-create-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="planning-create-modal-title"
            aria-describedby="planning-create-modal-hint"
            onKeyDown={handleCreateModalKeyDown}
            {...createForm.track}
          >
            {createForm.dialog}
            <header className="planning-create-modal-header">
              <div className="planning-create-modal-heading">
                <span className="planning-create-modal-icon" aria-hidden="true"><Target size={16} /></span>
                <span>
                  <strong id="planning-create-modal-title">{t('planning.createTitle')}</strong>
                  <small id="planning-create-modal-hint">{t('planning.createHint')}</small>
                </span>
              </div>
              <button
                type="button"
                className="planning-create-modal-close"
                onClick={closeCreateModal}
                disabled={creating}
                aria-label={t('common.close')}
              >
                <X size={16} />
              </button>
            </header>
            <form onSubmit={event => { event.preventDefault(); void createForm.hold(createQuickTask); }}>
              <div className="planning-create-modal-body">
                <label htmlFor="planning-create-title">{t('planning.taskTitle')}</label>
                <input
                  ref={createTitleRef}
                  id="planning-create-title"
                  value={quickTitle}
                  onChange={event => setQuickTitle(event.target.value)}
                  placeholder={t('planning.newIdea')}
                  maxLength={240}
                  required
                />
                <label htmlFor="planning-create-priority">{t('planning.priorityField')}</label>
                <select
                  id="planning-create-priority"
                  value={quickPriority}
                  onChange={event => setQuickPriority(event.target.value as PlanningTaskPriority)}
                >
                  {PRIORITIES.map(value => <option key={value} value={value}>{t(`planning.priority.${value}`)}</option>)}
                </select>
                {quickTitle.trim() && duplicateCandidates.length > 0 && <div className="planning-duplicates">
                  <span>{t('planning.possibleDuplicates')}</span>
                  {duplicateCandidates.map(task => <button type="button" key={task.id} onClick={() => {
                    createForm.guard(() => {
                      setSelectedId(task.id);
                      leaveCreateModal();
                    });
                  }}>{task.reference} · {task.title}</button>)}
                </div>}
              </div>
              <footer className="planning-create-modal-footer">
                <button type="button" className="btn btn-ghost" onClick={closeCreateModal} disabled={creating}>{t('common.cancel')}</button>
                <Button
                  type="submit"
                  variant="primary"
                  className="planning-create-modal-submit"
                  icon={creating ? <Loader2 className="spin" /> : <Plus />}
                  disabled={!quickTitle.trim() || creating}
                >
                  {t('planning.createAction')}
                </Button>
              </footer>
            </form>
          </section>
        </div>
      )}
      <TaskLaunchDialog
        open={launch !== null}
        discussionId={launch?.discussionId ?? ''}
        projectId={launchProjectId}
        projectName={launchElsewhere ? launch?.project?.project_name ?? null : null}
        taskReference={launch?.taskReference ?? ''}
        defaultAgent={launchDiscussion?.agent ?? 'Codex'}
        {...(launchDiscussion === undefined ? {} : { room: launchDiscussion })}
        defaultBranch={launchElsewhere ? null : launchWorkspaces[0]?.branch ?? 'main'}
        workspaces={launchWorkspaces}
        campaign={launch?.campaign ?? null}
        onClose={() => setLaunch(null)}
        onLaunched={() => {
          const taskId = launch?.taskId;
          setLaunch(null);
          toast(t('planning.handedToAgent'), 'success');
          refreshTasks();
          if (taskId) void planning.get(taskId).then(setDetail).catch(() => /* the refreshed list already shows it */ undefined);
        }}
      />
    </div>
  );
}

interface TaskLaunch {
  taskId: string;
  taskReference: string;
  discussionId: string;
  campaign: CampaignView | null;
  project: RoomTaskProject | null;
  workspaces: DiscussionWorkspace[];
}

type TaskPatch = Parameters<typeof planning.update>[1];

interface TaskStatusStep {
  label: string;
  icon: ReactNode;
  patch: TaskPatch;
  /** A forward step is the screen's primary action; a step back is secondary. */
  primary: boolean;
}

const START: TaskStatusStep = { label: 'planning.action.start', icon: <Play />, patch: { status: 'in_progress' }, primary: true };
const REOPEN: TaskStatusStep = { label: 'planning.action.reopen', icon: <RotateCcw />, patch: { status: 'todo' }, primary: false };

/** KT-1901 — the one status step the header offers for each status. */
const TASK_STATUS_STEP: Record<PlanningTaskStatus, TaskStatusStep> = {
  idea: START,
  todo: START,
  in_progress: { label: 'planning.action.finish', icon: <Check />, patch: { status: 'done' }, primary: true },
  // Same patch as the form's "all blockers are complete" hint.
  blocked: { label: 'planning.unblock', icon: <LockOpen />, patch: { status: 'todo', blocked_reason: null }, primary: false },
  done: REOPEN,
  // Replaced by `restoreStep`, which knows the status the task left.
  archived: REOPEN,
};

const TASK_STATUSES: readonly PlanningTaskStatus[] = ['idea', 'todo', 'in_progress', 'blocked', 'done', 'archived'];

/** KT-2243 — the status an archived task had: the backend records it on the
 *  event that archived it. Todo when that is unknown (an older archive). */
function statusBeforeArchive(task: PlanningTaskDetail): PlanningTaskStatus {
  // Events come newest first.
  const archiving = task.events.find(event => event.action === 'updated'
    && typeof event.changes === 'object' && event.changes !== null && !Array.isArray(event.changes)
    && event.changes['status'] === 'archived');
  const changes = archiving?.changes as { previous_status?: unknown } | undefined;
  const previous = TASK_STATUSES.find(status => status === changes?.previous_status);
  return previous && previous !== 'archived' ? previous : 'todo';
}

/** « Restore »: back to the status the task had before it was archived. */
function restoreStep(task: PlanningTaskDetail): TaskStatusStep {
  return { label: 'planning.action.restore', icon: <ArchiveRestore />, patch: { status: statusBeforeArchive(task) }, primary: false };
}

/** KT-2243 — the execution a task runs, from the worker the plan shows on it. */
function runningExecution(task: PlanningTaskSummary) {
  return task.assignees.find(assignee => assignee.source === 'execution');
}

/** The blockers a task still waits on: those not done or archived. */
function openBlockers(task: PlanningTaskDetail) {
  return task.blockers.filter(blocker => blocker.status !== 'done' && blocker.status !== 'archived');
}

interface TaskDetailHeaderProps {
  task: PlanningTaskDetail;
  discussions: Discussion[];
  busy: boolean;
  launching: boolean;
  /** Id of the form's "Link a discussion" control. */
  linkControlId: string;
  onClose: () => void;
  onStep: (patch: TaskPatch) => void;
  onHandToAgent: (discussionId: string) => void;
  /** Asks, then archives: the « … » menu's last item (KT-2243). */
  onArchive: () => void;
  details?: DetailHeaderDetails;
}

/** KT-1901 — the task's header: its status step, and "Hand to an agent"
 *  through a linked discussion, the only place a task runs from. */
function TaskDetailHeader({
  task, discussions, busy, launching, linkControlId, onClose, onStep, onHandToAgent, onArchive, details,
}: TaskDetailHeaderProps) {
  const { t } = useT();
  const reasonId = useId();
  const step = task.status === 'archived' ? restoreStep(task) : TASK_STATUS_STEP[task.status];
  const stepButton = (
    <Button variant={step.primary ? 'primary' : 'neutral'} icon={step.icon} disabled={busy} onClick={() => onStep(step.patch)}>
      {t(step.label)}
    </Button>
  );

  // A closed task is reopened before anyone works on it again.
  const open = task.status !== 'done' && task.status !== 'archived';
  const linked = task.discussion_ids;
  const unlinked = open && linked.length === 0;
  const handLabel = t('planning.handToAgent');
  let hand: ReactNode = null;
  if (unlinked) {
    // Focusable while unavailable, so the keyboard reaches it and hears why.
    hand = (
      <Button icon={<Bot />} aria-disabled="true" aria-describedby={reasonId}>
        {handLabel}
      </Button>
    );
  } else if (open && linked.length === 1) {
    hand = <Button icon={<Bot />} disabled={launching} onClick={() => onHandToAgent(linked[0])}>{handLabel}</Button>;
  } else if (open) {
    hand = (
      <Menu
        label={handLabel}
        showLabel
        icon={<Bot />}
        variant="neutral"
        items={linked.map(id => ({
          id,
          label: discussions.find(discussion => discussion.id === id)?.title ?? id,
          icon: <Link2 />,
          disabled: launching,
          onSelect: () => onHandToAgent(id),
        }))}
      />
    );
  }

  const focusLinkControl = () => {
    const control = document.getElementById(linkControlId);
    control?.scrollIntoView?.({ block: 'center' });
    control?.focus({ preventScroll: true });
  };

  return (
    <DetailHeader
      className="collection-detail-header"
      icon={<Target size={18} />}
      title={task.title}
      idChip={<CopyIdPill id={task.id} label={task.reference} title={t('planning.copyTaskId', task.reference)} />}
      status={<StatusBadge tone={TASK_STATUS_TONE[task.status]}>{t(`planning.status.${task.status}`)}</StatusBadge>}
      description={unlinked ? <>
        <span id={reasonId}>{t('planning.handToAgentNeedsDiscussion')}</span>
        <Button variant="ghost" size="sm" icon={<Link2 />} onClick={focusLinkControl}>{t('planning.linkDiscussion')}</Button>
      </> : undefined}
      primaryAction={step.primary ? stepButton : undefined}
      secondaryActions={[step.primary ? undefined : stepButton, hand]}
      details={details}
      // An archived task is restored by its status step: nothing left to archive.
      menu={task.status === 'archived' ? undefined : {
        items: [],
        destructiveItem: { id: 'archive', label: t('planning.archive'), icon: <Archive size={14} />, onSelect: onArchive },
        triggerTestId: 'planning-detail-menu-btn',
      }}
      onClose={onClose}
    />
  );
}

interface DetailProps {
  task: PlanningTaskDetail;
  projects: Project[];
  discussions: Discussion[];
  saving: boolean;
  /** Id for the "Link a discussion" control, which the header's shortcut focuses. */
  linkControlId: string;
  onSave: (patch: Parameters<typeof planning.update>[1]) => Promise<boolean>;
  onToggleDod: (dodId: string, completed: boolean, evidence?: string) => Promise<void>;
  onCreateSubtask: (title: string) => Promise<void>;
  onAddBlocker: (blockerTaskId: string) => Promise<void>;
  onRemoveBlocker: (blockerTaskId: string) => Promise<void>;
  onLinkDiscussion: (discussionId: string) => Promise<void>;
  onOpenTask: (taskId: string) => void;
  /** Opens a discussion; with a workspace, its Git panel on that workspace. */
  onNavigateDiscussion: (discussionId: string, options?: { gitWorkspaceId?: string; planTaskId?: string }) => void;
}

/** KT-2330 — only the fields the form changed, so the update and the event it
 *  records name what changed instead of every field. */
function changedFields(task: PlanningTaskDetail, form: TaskPatch): TaskPatch {
  const saved: TaskPatch = {
    title: task.title,
    description: task.description,
    status: task.status,
    priority: task.priority,
    blocked_reason: task.blocked_reason ?? null,
    tags: task.tags,
    project_ids: task.project_ids,
    definition_of_done: task.definition_of_done.map(({ id, sentence, completed, verification }) => ({ id, sentence, completed, verification })),
    links: task.links.map(({ label, url }) => ({ label, url })),
  };
  const same = (left: unknown, right: unknown) => JSON.stringify(left ?? null) === JSON.stringify(right ?? null);
  return Object.fromEntries(
    Object.entries(form).filter(([field, value]) => !same(value, saved[field as keyof TaskPatch])),
  ) as TaskPatch;
}

/** Each unsaved criterion (no id) takes the id of the stored one with its sentence. */
function adoptStoredDodIds<T extends { id: string; sentence: string }>(items: T[], stored: PlanningTaskDetail['definition_of_done']): T[] {
  const held = new Set(items.map(item => item.id).filter(Boolean));
  return items.map(item => {
    if (item.id) return item;
    const match = stored.find(candidate => !held.has(candidate.id) && candidate.sentence === item.sentence.trim());
    if (!match) return item;
    held.add(match.id);
    return { ...item, id: match.id };
  });
}

function PlanningDetailForm({
  task,
  projects,
  discussions,
  saving,
  linkControlId,
  onSave,
  onToggleDod,
  onCreateSubtask,
  onAddBlocker,
  onRemoveBlocker,
  onLinkDiscussion,
  onOpenTask,
  onNavigateDiscussion,
}: DetailProps) {
  const { t } = useT();
  const [title, setTitle] = useState(task.title);
  const [description, setDescription] = useState(task.description);
  const [status, setStatus] = useState(task.status);
  const [priority, setPriority] = useState(task.priority);
  const [blockedReason, setBlockedReason] = useState(task.blocked_reason ?? '');
  const [tags, setTags] = useState(task.tags.join(', '));
  const [projectIds, setProjectIds] = useState(task.project_ids);
  const [definitionOfDone, setDefinitionOfDone] = useState(
    task.definition_of_done.map(item => ({
      id: item.id,
      sentence: item.sentence,
      completed: item.completed,
      verification: item.verification,
    })),
  );
  const [evidenceIndex, setEvidenceIndex] = useState<number | null>(null);
  const [links, setLinks] = useState(
    task.links.map(link => ({ label: link.label, url: link.url })),
  );
  const [subtaskTitle, setSubtaskTitle] = useState('');
  const [creatingSubtask, setCreatingSubtask] = useState(false);
  const [blockerReference, setBlockerReference] = useState('');
  const [linking, setLinking] = useState(false);
  const tagsHintId = useId();
  // The header changes the status on its own: follow it, or Save would send the old one back.
  const [shown, setShown] = useState({ status: task.status, reason: task.blocked_reason });
  if (shown.status !== task.status || shown.reason !== task.blocked_reason) {
    setShown({ status: task.status, reason: task.blocked_reason });
    setStatus(task.status);
    setBlockedReason(task.blocked_reason ?? '');
  }
  // KT-2330 — a criterion the server just stored takes its id, so a tick and the
  // next Save address it instead of sending it again as a new one.
  const [storedDod, setStoredDod] = useState(task.definition_of_done);
  if (storedDod !== task.definition_of_done) {
    setStoredDod(task.definition_of_done);
    setDefinitionOfDone(items => adoptStoredDodIds(items, task.definition_of_done));
  }
  const edits = changedFields(task, {
    title: title.trim(),
    description,
    status,
    priority,
    blocked_reason: blockedReason.trim() || null,
    tags: tags.split(',').map(value => value.trim()).filter(Boolean),
    project_ids: projectIds,
    definition_of_done: definitionOfDone.filter(item => item.sentence.trim()).map(item => ({
      ...item,
      sentence: item.sentence.trim(),
    })),
    links: links.filter(link => link.label.trim() && link.url.trim()).map(link => ({
      label: link.label.trim(),
      url: link.url.trim(),
    })),
  });

  // A subtask or a blocker being typed has its own button: Save does not send it.
  const drafts = [subtaskTitle.trim(), blockerReference.trim()].filter(Boolean);
  const form = useDirtyForm({
    current: { edits, drafts },
    initial: { edits: {}, drafts: [] },
    save: !saving && title.trim() && Object.keys(edits).length > 0 && drafts.length === 0 ? () => onSave(edits) : undefined,
  });

  return (
    <div {...form.track} className="planning-detail-form">
      {form.dialog}
      {task.parent_id && (
        <button
          type="button"
          className="planning-parent-link"
          {...newTabClickProps(planningTaskPath(task.parent_id))}
          onClick={() => onOpenTask(task.parent_id as string)}
        >
          <ChevronRight size={12} />
          {t('planning.parentTask')} · {task.parent_reference} · {task.parent_title}
        </button>
      )}
      <input
        className="planning-detail-title"
        aria-label={t('planning.field.title')}
        value={title}
        onChange={event => setTitle(event.target.value)}
      />
      <div className="planning-detail-row">
        <select aria-label={t('planning.field.status')} value={status} onChange={event => setStatus(event.target.value as PlanningTaskStatus)}>
          {(['idea', 'todo', 'in_progress', 'blocked', 'done', 'archived'] as PlanningTaskStatus[])
            .map(value => <option value={value} key={value}>{t(`planning.status.${value}`)}</option>)}
        </select>
        <select aria-label={t('planning.field.priority')} value={priority} onChange={event => setPriority(event.target.value as PlanningTaskPriority)}>
          {PRIORITIES.map(value => <option value={value} key={value}>{t(`planning.priority.${value}`)}</option>)}
        </select>
      </div>
      {task.total_subtasks > 0
        && task.completed_subtasks === task.total_subtasks
        && status !== 'done'
        && (
          <div className="planning-suggestion">
            <Check size={14} />
            <span>{t('planning.allSubtasksDone')}</span>
            <button type="button" onClick={() => {
              setStatus('done');
              void onSave({ status: 'done' });
            }}>
              {t('planning.completeParent')}
            </button>
          </div>
        )}
      {status === 'blocked'
        && task.blockers.length > 0
        && task.blockers.every(blocker =>
          blocker.status === 'done' || blocker.status === 'archived'
        )
        && (
          <div className="planning-suggestion">
            <Check size={14} />
            {/* KT-1901 — Unblock is the header's status step. */}
            <span>{t('planning.allBlockersDone')}</span>
          </div>
        )}
      <TaskDescription value={description} onChange={setDescription} />
      <LiveExecutionLink taskId={task.id} onOpen={discussionId => onNavigateDiscussion(discussionId, { planTaskId: task.id })} />
      {task.ticket && (
        <section className="planning-task-ticket" data-state={task.ticket.state}>
          <h3>{t('planning.ticket')}</h3>
          {task.ticket.url && task.ticket.key
            ? <a href={task.ticket.url} target="_blank" rel="noreferrer">{task.ticket.key}</a>
            : <p>{t(`planning.ticket.${task.ticket.state === 'uncertain' || task.ticket.state === 'pending' ? task.ticket.state : 'failed'}`)}</p>}
          {task.ticket.url && task.ticket.error && <p>{t('planning.ticket.unconfirmed')}</p>}
          {task.ticket.error && (
            <details>
              <summary>{t('planning.ticket.details')}</summary>
              <code>{task.ticket.error}</code>
            </details>
          )}
        </section>
      )}
      {(task.workspaces?.length ?? 0) > 0 && (
        <section className="planning-task-workspaces">
          <h3>{t('planning.workspaces')}</h3>
          {task.workspaces?.map(workspace => (
            <button
              type="button"
              key={workspace.id}
              {...newTabClickProps(discussionPath(workspace.disc_id))}
              onClick={() => {
                onNavigateDiscussion(workspace.disc_id, { gitWorkspaceId: workspace.id });
              }}
              title={t('planning.workspaceViewFiles')}
            >
              <GitBranch size={12} />
              <span>{workspace.branch}</span>
              <small>
                {workspace.session_agent_type ?? t('git.workspaceManaged')}
                {' · '}
                {t(`planning.workspaceState.${workspace.state}`)}
              </small>
            </button>
          ))}
        </section>
      )}
      {(status === 'blocked' || blockedReason) && (
        <label>
          <span>{t('planning.blockedReason')}</span>
          <textarea rows={2} value={blockedReason} onChange={event => setBlockedReason(event.target.value)} />
        </label>
      )}
      <div className="planning-tags-field">
        <label>
          <span>{t('planning.tags')}</span>
          <input value={tags} aria-describedby={tagsHintId} onChange={event => setTags(event.target.value)} />
        </label>
        {/* KT-2330 — « Ma Todo » shows only the tasks tagged « todo ». */}
        <small id={tagsHintId} className="planning-field-hint">{t('planning.tagsTodoHint')}</small>
      </div>

      <section className="planning-detail-dod">
        <h3>{t('planning.definitionOfDone')}</h3>
        {definitionOfDone.map((item, index) => (
          <Fragment key={index}>
          <div className="planning-edit-row">
            <button
              type="button"
              aria-label={item.completed
                ? t('planning.uncheckDod', item.sentence)
                : t('planning.checkDod', item.sentence)}
              onClick={() => {
                const completed = !item.completed;
                // The server refuses a post-integration tick without its proof.
                if (completed && item.id && item.verification === 'post_integration') {
                  setEvidenceIndex(index);
                  return;
                }
                const definition_of_done = definitionOfDone.map((candidate, candidateIndex) => ({
                  ...candidate,
                  completed: candidateIndex === index ? completed : candidate.completed,
                }));
                setDefinitionOfDone(definition_of_done);
                // A criterion never saved is ticked in the form; Save writes it with the rest.
                if (item.id) void onToggleDod(item.id, completed);
              }}
            >
              {item.completed ? <Check size={13} /> : <Circle size={13} />}
            </button>
            <input
              value={item.sentence}
              placeholder={t('planning.dodPlaceholder')}
              aria-label={t('planning.dodCriterion', index + 1)}
              onChange={event => setDefinitionOfDone(items => items.map((candidate, candidateIndex) =>
                candidateIndex === index ? { ...candidate, sentence: event.target.value } : candidate
              ))}
              data-done={item.completed}
            />
            <button
              type="button"
              aria-label={t('common.delete')}
              onClick={() => setDefinitionOfDone(items => items.filter((_, candidateIndex) => candidateIndex !== index))}
            >
              <X size={12} />
            </button>
          </div>
          {evidenceIndex === index && !item.completed && (
            <DodEvidencePrompt
              sentence={item.sentence}
              busy={saving}
              onCancel={() => setEvidenceIndex(null)}
              onConfirm={async evidence => {
                try {
                  await onToggleDod(item.id, true, evidence);
                } catch {
                  return; // the caller already told the user
                }
                setEvidenceIndex(null);
                setDefinitionOfDone(items => items.map((candidate, candidateIndex) =>
                  candidateIndex === index ? { ...candidate, completed: true } : candidate
                ));
              }}
            />
          )}
          </Fragment>
        ))}
        <button
          type="button"
          className="planning-add-row"
          onClick={() => setDefinitionOfDone(items => [
            ...items,
            { id: '', sentence: '', completed: false, verification: 'worker' },
          ])}
        >
          <Plus size={12} /> {t('planning.addDod')}
        </button>
      </section>

      <section className="planning-detail-links">
        <h3>{t('planning.resourceLinks')}</h3>
        {links.map((link, index) => (
          <div className="planning-edit-row planning-link-row" key={index}>
            <input
              value={link.label}
              placeholder={t('planning.linkLabel')}
              aria-label={t('planning.linkLabel')}
              onChange={event => setLinks(items => items.map((candidate, candidateIndex) =>
                candidateIndex === index ? { ...candidate, label: event.target.value } : candidate
              ))}
            />
            <input
              value={link.url}
              placeholder="https://…"
              aria-label={t('planning.linkUrl')}
              onChange={event => setLinks(items => items.map((candidate, candidateIndex) =>
                candidateIndex === index ? { ...candidate, url: event.target.value } : candidate
              ))}
            />
            <button
              type="button"
              aria-label={t('common.delete')}
              onClick={() => setLinks(items => items.filter((_, candidateIndex) => candidateIndex !== index))}
            >
              <X size={12} />
            </button>
          </div>
        ))}
        <button
          type="button"
          className="planning-add-row"
          onClick={() => setLinks(items => [...items, { label: '', url: '' }])}
        >
          <Plus size={12} /> {t('planning.addLink')}
        </button>
      </section>

      <section className="planning-detail-projects">
        <h3>{t('planning.linkedProjects')}</h3>
        <div className="planning-chip-list">
          {projectIds.map(id => (
            <button type="button" key={id} onClick={() => setProjectIds(ids => ids.filter(value => value !== id))}>
              {projects.find(project => project.id === id)?.name ?? id}
              <X size={10} />
            </button>
          ))}
        </div>
        <select
          aria-label={t('planning.addProject')}
          value=""
          onChange={event => {
            if (event.target.value) setProjectIds(ids => [...new Set([...ids, event.target.value])]);
          }}
        >
          <option value="">{t('planning.addProject')}</option>
          {projects.filter(project => !projectIds.includes(project.id)).map(project => (
            <option key={project.id} value={project.id}>{project.name}</option>
          ))}
        </select>
      </section>

      <section className="planning-detail-subtasks">
        <h3>{t('planning.subtasks')} · {task.completed_subtasks}/{task.total_subtasks}</h3>
        {task.subtasks.map(subtask => (
          <button type="button" key={subtask.id} {...newTabClickProps(planningTaskPath(subtask.id))} onClick={() => onOpenTask(subtask.id)}>
            {subtask.status === 'done' ? <Check size={13} /> : <Circle size={13} />}
            <span data-done={subtask.status === 'done'}>{subtask.title}</span>
            <small>{subtask.reference}</small>
            <ChevronRight size={12} />
          </button>
        ))}
        <div className="planning-subtask-create">
          <Plus size={13} />
          <input
            value={subtaskTitle}
            aria-label={t('planning.addSubtask')}
            onChange={event => setSubtaskTitle(event.target.value)}
            onKeyDown={event => {
              if (event.key !== 'Enter' || !subtaskTitle.trim() || creatingSubtask) return;
              setCreatingSubtask(true);
              void onCreateSubtask(subtaskTitle.trim())
                .then(() => setSubtaskTitle(''))
                .catch(() => /* already reported by the page */ undefined)
                .finally(() => setCreatingSubtask(false));
            }}
            placeholder={t('planning.addSubtask')}
          />
          {creatingSubtask && <Loader2 size={13} className="spin" />}
        </div>
      </section>

      {/* KT-2330 — the link control sits under its heading, like the projects'. */}
      <section className="planning-detail-links planning-detail-discussions">
        <h3>{t('planning.linkedDiscussions')}</h3>
        {task.discussion_ids.map(id => (
          <button type="button" key={id} {...newTabClickProps(discussionPath(id))} onClick={() => onNavigateDiscussion(id)}>
            <Link2 size={12} />
            {discussions.find(discussion => discussion.id === id)?.title ?? id}
            <ChevronRight size={12} />
          </button>
        ))}
        <select
          id={linkControlId}
          aria-label={t('planning.linkDiscussion')}
          value=""
          disabled={linking}
          onChange={event => {
            const discussionId = event.target.value;
            if (!discussionId) return;
            setLinking(true);
            void onLinkDiscussion(discussionId)
              .catch(() => /* already reported by the page */ undefined)
              .finally(() => setLinking(false));
          }}
        >
          <option value="">{t('planning.linkDiscussion')}</option>
          {discussions.filter(discussion => !task.discussion_ids.includes(discussion.id)).map(discussion => (
            <option key={discussion.id} value={discussion.id}>{discussion.title}</option>
          ))}
        </select>
      </section>

      <section className="planning-detail-blockers">
        <h3>{t('planning.blockers')}</h3>
        {task.blockers.map(blocker => (
          <div className="planning-blocker-row" key={blocker.id}>
            <button type="button" {...newTabClickProps(planningTaskPath(blocker.id))} onClick={() => onOpenTask(blocker.id)}>
              <Circle size={12} /> {blocker.reference} · {blocker.title}
              <ChevronRight size={12} />
            </button>
            <button
              type="button"
              className="planning-blocker-remove"
              disabled={linking}
              aria-label={t('planning.removeBlocker', blocker.reference)}
              title={t('planning.removeBlocker', blocker.reference)}
              onClick={() => {
                setLinking(true);
                void onRemoveBlocker(blocker.id)
                  .catch(() => /* already reported by the page */ undefined)
                  .finally(() => setLinking(false));
              }}
            >
              <X size={13} />
            </button>
          </div>
        ))}
        <div className="planning-blocker-create">
          <input
            value={blockerReference}
            onChange={event => setBlockerReference(event.target.value)}
            placeholder="KT-…"
            aria-label={t('planning.blockerReference')}
          />
          <button
            type="button"
            aria-label={t('planning.addBlocker')}
            title={t('planning.addBlocker')}
            disabled={!blockerReference.trim() || linking}
            onClick={() => {
              setLinking(true);
              void onAddBlocker(blockerReference.trim())
                .then(() => setBlockerReference(''))
                .catch(() => /* already reported by the page */ undefined)
                .finally(() => setLinking(false));
            }}
          >
            <Plus size={12} />
          </button>
        </div>
      </section>

      {/* KT-1901 — neutral: the header's status step is the screen's one primary. */}
      <Button
        className="planning-save"
        icon={saving ? <Loader2 className="spin" /> : <Check />}
        disabled={saving || !title.trim() || Object.keys(edits).length === 0}
        onClick={() => void form.hold(() => onSave(edits))}
      >
        {t('common.save')}
      </Button>
      {/* KT-2243 — archiving lives in the header's « … » menu, behind its confirmation. */}
    </div>
  );
}

/** The label of each event a task records (backend db/planning.rs). */
const TASK_EVENT_LABELS: Record<string, string> = {
  created: 'planning.event.created',
  updated: 'planning.event.updated',
  status: 'planning.event.status',
  assigned: 'planning.event.assigned',
  unassigned: 'planning.event.unassigned',
  blocker_added: 'planning.event.blocker_added',
  blocker_removed: 'planning.event.blocker_removed',
  discussion_linked: 'planning.event.discussion_linked',
  discussion_unlinked: 'planning.event.discussion_unlinked',
  dod_updated: 'planning.event.dod_updated',
  dod_carried: 'planning.event.dod_carried',
  dod_verification: 'planning.event.dod_verification',
  integrated_pending_live_check: 'planning.event.integrated_pending_live_check',
  integrated_awaiting_merge: 'planning.event.integrated_awaiting_merge',
  closed: 'planning.event.closed',
};
const IMPORTED_PREFIX = 'imported_source:';

/** An event's label; an action this version does not know reads as words, not as a key. */
function taskEventLabel(action: string, t: (key: string, ...args: (string | number)[]) => string): string {
  if (action.startsWith(IMPORTED_PREFIX)) {
    return t('planning.event.imported', taskEventLabel(action.slice(IMPORTED_PREFIX.length), t));
  }
  const key = TASK_EVENT_LABELS[action];
  if (key) return t(key);
  const words = action.replace(/[_:]+/g, ' ').trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

type TaskField = 'title' | 'status' | 'priority' | 'description' | 'tags' | 'blocked_reason'
  | 'project_ids' | 'definition_of_done' | 'links' | 'parent_id';
const TASK_FIELDS: readonly TaskField[] = [
  'title', 'status', 'priority', 'description', 'tags', 'blocked_reason', 'project_ids', 'definition_of_done', 'links', 'parent_id',
];
/** Fields the log shows with their value; the others by their name alone. */
const VALUED_FIELDS: ReadonlySet<TaskField> = new Set(['title', 'status', 'priority', 'tags', 'blocked_reason']);
/** Actions whose changes hold task fields (backend db/planning.rs). */
const FIELD_ACTIONS = new Set(['created', 'updated', 'status', 'integrated_pending_live_check', 'integrated_awaiting_merge']);
/** Of those, the ones the log spells out. */
const DESCRIBED_ACTIONS = new Set(['updated', 'status']);

interface FieldChange {
  field: TaskField;
  /** Undefined when no older event recorded the field. */
  from?: JsonValue;
  to: JsonValue;
}

const isEmptyValue = (value: JsonValue | undefined) =>
  value === undefined || value === null || value === '' || (Array.isArray(value) && value.length === 0);

/** KT-2330 — what each event changed. An event records the values it set, not
 *  the ones it replaced: the earlier value is the one an older event set. */
function fieldChanges(events: PlanningTaskEvent[]): Map<string, FieldChange[]> {
  const known = new Map<TaskField, JsonValue>();
  const described = new Map<string, FieldChange[]>();
  // Events come newest first.
  for (const event of [...events].reverse()) {
    const action = event.action.startsWith(IMPORTED_PREFIX) ? event.action.slice(IMPORTED_PREFIX.length) : event.action;
    const changes = event.changes;
    if (!FIELD_ACTIONS.has(action) || typeof changes !== 'object' || changes === null || Array.isArray(changes)) continue;
    const listed: FieldChange[] = [];
    for (const field of TASK_FIELDS) {
      if (!(field in changes)) continue;
      const to = changes[field] ?? null;
      const from = known.get(field);
      known.set(field, to);
      // A field no older event recorded was empty, as far as the log knows.
      const unchanged = from === undefined ? isEmptyValue(to) : JSON.stringify(from) === JSON.stringify(to);
      if (!unchanged && DESCRIBED_ACTIONS.has(action)) listed.push({ field, ...(from === undefined ? {} : { from }), to });
    }
    if (listed.length > 0) described.set(event.id, listed);
  }
  return described;
}

function fieldChangeText(change: FieldChange, t: (key: string, ...args: (string | number)[]) => string): string {
  const label = t(`planning.field.${change.field}`);
  if (!VALUED_FIELDS.has(change.field)) return label;
  const shown = (value: JsonValue | undefined): string => {
    if (isEmptyValue(value)) return '—';
    if (change.field === 'status' && TASK_STATUSES.includes(value as PlanningTaskStatus)) return t(`planning.status.${value}`);
    if (change.field === 'priority' && PRIORITIES.includes(value as PlanningTaskPriority)) return t(`planning.priority.${value}`);
    return Array.isArray(value) ? value.join(', ') : String(value);
  };
  return change.from === undefined
    ? t('planning.change.to', label, shown(change.to))
    : t('planning.change.fromTo', label, shown(change.from), shown(change.to));
}

/** KT-1900 — the task's events, newest first, in its side panel: one compact
 *  row each, what happened, then who and when in muted text. */
function TaskActivity({ task }: { task: PlanningTaskDetail }) {
  const { t, locale } = useT();
  const changes = useMemo(() => fieldChanges(task.events), [task.events]);
  if (task.events.length === 0) {
    return <p className="planning-detail-events-empty" data-testid="task-activity-empty">{t('planning.noActivity')}</p>;
  }
  return (
    <ol className="planning-detail-events" data-testid="task-activity">
      {task.events.map(event => (
        <li key={event.id} data-action={event.action}>
          <span className="planning-detail-event-label">{taskEventLabel(event.action, t)}</span>
          {changes.has(event.id) && (
            <ul className="planning-detail-event-changes">
              {changes.get(event.id)?.map(change => <li key={change.field}>{fieldChangeText(change, t)}</li>)}
            </ul>
          )}
          <small className="planning-detail-event-meta">
            {event.actor_kind === 'agent'
              ? event.actor_id ?? t('planning.agentActor')
              : t('planning.humanActor')}
            {' · '}
            <time dateTime={event.created_at}>{new Date(event.created_at).toLocaleString(locale)}</time>
          </small>
        </li>
      ))}
    </ol>
  );
}

// Memoized so the Dashboard's polls do not re-render the whole page (KT-1148).
export const PlanningPage = memo(PlanningPageView);
