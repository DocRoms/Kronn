import { Fragment, memo, useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { discussionPath, planningTaskPath } from '../lib/routes';
import { newTabClickProps } from '../lib/newTabNavigation';
import {
  Archive,
  Bot,
  Check,
  ChevronRight,
  Circle,
  Clock3,
  Filter,
  Folder,
  GitBranch,
  History,
  Link2,
  Loader2,
  LockOpen,
  Play,
  Plus,
  RotateCcw,
  Target,
  X,
} from 'lucide-react';
import { discussions as discussionApi, orchestration, planning, type CampaignView } from '../lib/api';
import { listAllPlanningTasks } from '../lib/planningPages';
import { useT } from '../lib/I18nContext';
import { useIsMobile } from '../hooks/useMediaQuery';
import { userError } from '../lib/userError';
import { CopyIdPill } from '../components/CopyIdPill';
import { DetailHeader, type DetailHeaderDetails } from '../components/ui/DetailHeader';
import { DetailSidePanel } from '../components/detailPanels';
import { useDetailPanel } from '../components/useDetailPanel';
import { Button } from '../components/ui/Button';
import { IconButton } from '../components/ui/IconButton';
import { Menu } from '../components/ui/Menu';
import { TaskLaunchDialog } from '../components/TaskLaunchDialog';
import { StatusBadge } from '../components/ui/StatusBadge';
import type { StatusTone } from '../components/ui/statusTones';
import { ContextHelp } from '../components/ContextHelp';
import { CollectionShell } from '../components/CollectionShell';
import { CollectionFavoritesHeader } from '../components/CollectionFavoritesHeader';
import { CollectionRowActions } from '../components/CollectionRowActions';
import { CollectionSidebarFooter } from '../components/CollectionSidebarFooter';
import { TaskDescription } from '../components/TaskDescription';
import { usePersistentIdSet } from '../hooks/usePersistentIdSet';
import type { ToastFn } from '../hooks/useToast';
import type {
  Discussion,
  DiscussionWorkspace,
  PlanningTaskDetail,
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
  onNavigateDiscussion: (discussionId: string, options?: { gitWorkspaceId?: string }) => void;
}

interface TaskCounts {
  total: number;
  byProject: Record<string, number>;
  unassigned: number;
}

const PRIORITIES: PlanningTaskPriority[] = ['critical', 'high', 'normal', 'low'];
const ACTIVE_STATUSES: PlanningTaskStatus[] = ['idea', 'todo', 'in_progress', 'blocked'];
const PLANNING_COLLAPSED_STORAGE_KEY = 'kronn:planningCollapsedSections';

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
  const { t } = useT();
  const isMobile = useIsMobile();
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [tasks, setTasks] = useState<PlanningTaskSummary[]>([]);
  // The backend's counts for the whole filtered set. `tasks` is only the loaded
  // page, so a group cannot count its own rows: a project's count here is the
  // one the project tab and `task_list` report.
  const [counts, setCounts] = useState<TaskCounts>({ total: 0, byProject: {}, unassigned: 0 });
  const [search, setSearch] = useState('');
  const [status, setStatus] = useState<PlanningTaskStatus | ''>('');
  const [priorityFilter, setPriorityFilter] = useState<PlanningTaskPriority | ''>('');
  const [projectId, setProjectId] = useState('');
  const [withDiscussion, setWithDiscussion] = useState<'' | 'yes' | 'no'>('');
  const [tag, setTag] = useState('');
  const [quickTitle, setQuickTitle] = useState('');
  const [quickPriority, setQuickPriority] = useState<PlanningTaskPriority>('normal');
  const [createModalOpen, setCreateModalOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const [ownSelectedId, setOwnSelectedId] = useState<string | null>(initialSelectedTaskId ?? null);
  const selectedId = selectedTaskId !== undefined ? selectedTaskId : ownSelectedId;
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
  const [filtersOpen, setFiltersOpen] = useState(false);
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
  const taskIds = useMemo(() => tasks.map(task => task.id), [tasks]);
  // The Planning endpoint returns one filtered, paginated page. Its IDs are
  // useful for rendering but cannot prove that an omitted favorite is stale.
  const { ids: favoriteIds, toggle: toggleFavorite } = usePersistentIdSet(
    'kronn:collection-favorites:planning',
    taskIds,
    tasksLoaded,
    false,
  );
  const activeFilterCount = [status, priorityFilter, projectId, withDiscussion, tag]
    .filter(Boolean).length;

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
        search: search.trim() || undefined,
        status: status || undefined,
        priority: priorityFilter || undefined,
        projectId: projectId || undefined,
        tag: tag || undefined,
        withDiscussion: withDiscussion === '' ? undefined : withDiscussion === 'yes',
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
  const activeTasks = tasks.filter(task => ACTIVE_STATUSES.includes(task.status));
  const completedTasks = tasks.filter(task => task.status === 'done');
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

  const selectTask = (taskId: string) => {
    setSelectedId(taskId);
  };

  const createQuickTask = async () => {
    const title = quickTitle.trim();
    if (!title || creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    try {
      const created = await planning.create({ title, priority: quickPriority, status: 'idea' });
      setTasks(previous => [...previous, created]);
      refreshTasks();
      setQuickTitle('');
      setCreateModalOpen(false);
      toast(t('planning.created'), 'success');
    } catch (cause) {
      toast(userError(cause), 'error');
    } finally {
      creatingRef.current = false;
      setCreating(false);
    }
  };

  const closeCreateModal = () => {
    if (!creatingRef.current) setCreateModalOpen(false);
  };

  const handleCreateModalKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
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

  // KT-1901 — the header's status step and the form's Save make the same call.
  const saveDetail = async (taskId: string, patch: Parameters<typeof planning.update>[1]) => {
    setSaving(true);
    try {
      await updateTask(taskId, patch);
      toast(t('planning.saved'), 'success');
    } catch (cause) {
      toast(userError(cause), 'error');
    } finally {
      setSaving(false);
    }
  };

  // KT-1901 — the plan panel's launch dialog, fed the way that panel feeds it.
  const linkControlId = useId();
  const [launch, setLaunch] = useState<TaskLaunch | null>(null);
  const [launchLoading, setLaunchLoading] = useState(false);
  const launchDiscussion = launch ? discussions.find(item => item.id === launch.discussionId) : undefined;
  const handToAgent = async (task: PlanningTaskDetail, discussionId: string) => {
    setLaunchLoading(true);
    try {
      const [campaign, workspaces] = await Promise.all([
        orchestration.discussionCampaign(discussionId),
        discussionApi.workspaces(discussionId),
      ]);
      setLaunch({ taskId: task.id, taskReference: task.reference, discussionId, campaign, workspaces });
    } catch (cause) {
      toast(userError(cause), 'error');
    } finally {
      setLaunchLoading(false);
    }
  };

  const archiveSelectedTasks = async (selected: PlanningTaskSummary[]) => {
    if (selected.length === 0 || !confirm(t('collection.archiveConfirm', selected.length))) return;
    try {
      const archived = await Promise.all(selected.map(task => planning.update(task.id, { status: 'archived' })));
      const archivedIds = new Set(archived.map(task => task.id));
      setTasks(previous => previous.map(task => archived.find(item => item.id === task.id) ?? task));
      refreshTasks();
      if (selectedId && archivedIds.has(selectedId)) setSelectedId(null);
      toast(t('collection.archiveSuccess', selected.length), 'success');
    } catch (cause) {
      toast(t('collection.deleteError', userError(cause)), 'error');
      throw cause;
    }
  };

  return (
    <div className="planning-page">
      <div className="planning-shell">
        <CollectionShell<PlanningTaskSummary>
          ariaLabel={t('planning.title')}
          getItemPath={task => planningTaskPath(task.id)}
          title={<><Target size={17} /> {t('planning.title')}</>}
          titleCount={tasks.length}
          headerActions={<>
            {/* KT-1899 — the list's one solid action until a task opens and its header takes over. */}
            <IconButton
              ref={createTriggerRef}
              className="collection-shell-icon collection-shell-primary-action"
              variant={selectedId ? 'neutral' : 'primary'}
              onClick={() => setCreateModalOpen(true)}
              label={t('planning.quickCreate')}
              icon={<Plus size={16} />}
            />
            <ContextHelp title={t('contextHelp.planning.title')}>
              <p>{t('contextHelp.planning.intro')}</p>
              <ul>
                <li>{t('contextHelp.planning.global')}</li>
                <li>{t('contextHelp.planning.discussions')}</li>
                <li>{t('contextHelp.planning.priority')}</li>
                <li>{t('contextHelp.planning.orchestration')}</li>
              </ul>
              <p className="kr-context-help-agent-note">{t('contextHelp.planning.mcp')}</p>
            </ContextHelp>
          </>}
          items={tasks}
          getId={task => task.id}
          getLabel={task => `${task.title} ${task.reference} ${task.tags.join(' ')}`}
          // The backend search also matches the description; filtering again on
          // the label would hide rows the counts still include.
          filterQuery={false}
          persistence={{
            query: search,
            onQueryChange: setSearch,
            favoritesOnly: false,
            onFavoritesOnlyChange: () => {},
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
            onSelect: archiveSelectedTasks,
          }]}
          isMobile={isMobile}
          sidebarOpen={sidebarOpen}
          onSidebarOpenChange={setSidebarOpen}
          globalSearchShortcut
          showSearchClear
          labels={{
            search: t('planning.search'),
            favorites: t('collection.favorites'),
            clearFilters: t('collection.clearFilters'),
            moreActions: t('collection.moreActions'),
            openCollection: t('collection.openCollection'),
            closeCollection: t('collection.closeCollection'),
            selectItem: t('collection.selectItem'),
            selectMultiple: t('collection.selectMultiple'),
            cancelSelection: t('collection.cancelSelection'),
            selectedCount: count => t('collection.selectedCount', count),
          }}
          slots={{
            sidebarHeaderEnd: <button
              type="button"
              className="collection-shell-search-action collection-shell-search-action-icon"
              data-active={filtersOpen || activeFilterCount > 0}
              onClick={() => setFiltersOpen(value => !value)}
              aria-expanded={filtersOpen}
              aria-controls={filtersOpen ? 'planning-search-options' : undefined}
              aria-label={t('planning.filters')}
              title={t('planning.filters')}
            >
              <Filter size={14} aria-hidden="true" />
            </button>,
            afterSidebarHeader: <>
              {filtersOpen && <div id="planning-search-options" className="collection-shell-search-options planning-filters">
                <select value={status} onChange={event => setStatus(event.target.value as PlanningTaskStatus | '')} aria-label={t('planning.allStatuses')}>
                  <option value="">{t('planning.allStatuses')}</option>
                  {(['idea', 'todo', 'in_progress', 'blocked', 'done', 'archived'] as PlanningTaskStatus[]).map(value => <option key={value} value={value}>{t(`planning.status.${value}`)}</option>)}
                </select>
                <select value={projectId} onChange={event => setProjectId(event.target.value)} aria-label={t('planning.allProjects')}>
                  <option value="">{t('planning.allProjects')}</option>
                  {projects.map(project => <option key={project.id} value={project.id}>{project.name}</option>)}
                </select>
                <select value={priorityFilter} onChange={event => setPriorityFilter(event.target.value as PlanningTaskPriority | '')} aria-label={t('planning.allPriorities')}>
                  <option value="">{t('planning.allPriorities')}</option>
                  {PRIORITIES.map(value => <option key={value} value={value}>{t(`planning.priority.${value}`)}</option>)}
                </select>
                <select value={withDiscussion} onChange={event => setWithDiscussion(event.target.value as typeof withDiscussion)} aria-label={t('planning.allLinks')}>
                  <option value="">{t('planning.allLinks')}</option><option value="yes">{t('planning.withDiscussion')}</option><option value="no">{t('planning.withoutDiscussion')}</option>
                </select>
                {tags.length > 0 && <select value={tag} onChange={event => setTag(event.target.value)} aria-label={t('planning.allTags')}>
                  <option value="">{t('planning.allTags')}</option>{tags.map(value => <option key={value} value={value}>{value}</option>)}
                </select>}
              </div>}
              <div className="planning-sidebar-summary">
                <span><strong>{activeTasks.length}</strong>{t('planning.activeCount')}</span>
                <span><strong>{completedTasks.length}</strong>{t('planning.doneCount')}</span>
              </div>
            </>,
            renderList: ({
              visibleItems,
              canMultiSelect,
              isMultiSelected,
              toggleMultiSelection,
              getRowProps,
            }) => {
              const favorites = canMultiSelect
                ? []
                : visibleItems.filter(task => favoriteIds.has(task.id));
              const recent = canMultiSelect
                ? []
                : visibleItems
                  .filter(task => !favoriteIds.has(task.id))
                  .sort(byMostRecentlyUpdated)
                  .slice(0, 10);
              const projectNames = new Map(projects.map(project => [project.id, project.name]));
              const projectIds = new Set(visibleItems.flatMap(task => task.project_ids));
              const projectGroups = [...projectIds]
                .map(id => ({
                  id,
                  label: projectNames.get(id) ?? id.slice(0, 8),
                  tasks: visibleItems.filter(task => task.project_ids.includes(id)),
                  count: counts.byProject[id],
                }))
                .sort((left, right) => left.label.localeCompare(right.label));
              const generalTasks = visibleItems.filter(task => task.project_ids.length === 0);
              const collapsedInCurrentMode = (section: string) => (
                !canMultiSelect && isSectionCollapsed(section)
              );

              const row = (task: PlanningTaskSummary, keyPrefix: string) => {
                const rowProps = getRowProps(task);
                const multiSelected = isMultiSelected(task);
                return <div className="disc-swipe-wrap planning-sidebar-row" key={`${keyPrefix}-${task.id}`}>
                  <div className="disc-item" data-active={task.id === selectedId} data-selected={multiSelected} data-status={task.status}>
                    {canMultiSelect && <input
                      type="checkbox"
                      aria-label={`${task.title} ${t('collection.selectItem')}`}
                      checked={multiSelected}
                      onChange={() => toggleMultiSelection(task.id)}
                    />}
                    <button type="button" {...rowProps} className={`${rowProps.className} disc-item-open`}>
                      <span className="disc-item-content">
                        {task.parent_reference && <span className="planning-sidebar-parent">{task.parent_reference} · {task.parent_title}</span>}
                        <span className="disc-item-title"><span className="disc-item-title-text">{task.title}</span></span>
                        <span className="disc-item-meta">
                          <span className="planning-ref">{task.reference}</span>
                          {!task.awaiting_merge && <span className="planning-status" data-status={task.status}>{t(`planning.status.${task.status}`)}</span>}
                          {task.total_subtasks > 0 && <span>{task.completed_subtasks}/{task.total_subtasks}</span>}
                        </span>
                        {task.awaiting_merge && (
                          <span
                            className="planning-status planning-sidebar-awaiting"
                            data-status="awaiting_merge"
                            title={awaitingMergeTitle(task.awaiting_merge)}
                          >
                            {t('planning.status.awaitingMerge', shortBranch(task.awaiting_merge.branch))}
                          </span>
                        )}
                      </span>
                    </button>
                    {!canMultiSelect && <CollectionRowActions
                      itemName={task.title}
                      favorite={{
                        active: favoriteIds.has(task.id),
                        onToggle: () => toggleFavorite(task.id),
                        activeLabel: t('wf.unpin'),
                        inactiveLabel: t('wf.pin'),
                      }}
                      menuLabel={t('collection.moreActions')}
                      copyId={task.id}
                      copyLabel={t('disc.copyId')}
                      actions={task.status === 'archived' ? [] : [{
                        id: 'archive',
                        label: t('disc.archive'),
                        icon: <Archive size={12} />,
                        onSelect: () => archiveSelectedTasks([task]),
                      }]}
                    />}
                  </div>
                </div>;
              };

              const group = (key: string, label: string, groupTasks: PlanningTaskSummary[], count?: number) => {
                if (groupTasks.length === 0) return null;
                const collapsed = collapsedInCurrentMode(key);
                return <div key={key} data-planning-group={key}>
                  <button
                    type="button"
                    className="disc-group-btn"
                    data-no-border="true"
                    onClick={() => toggleSection(key)}
                    aria-expanded={!collapsed}
                  >
                    <ChevronRight size={10} className="disc-chevron" data-expanded={!collapsed} />
                    <Target size={10} />
                    <span>{label}</span><span className="disc-group-count">{count ?? groupTasks.length}</span>
                  </button>
                  {!collapsed && groupTasks.map(task => row(task, key))}
                </div>;
              };

              return <div className="disc-sidebar-list planning-sidebar-list">
                {tasksTruncated && <div className="disc-empty" role="status">{t('planning.truncated', tasks.length, counts.total)}</div>}
                {favorites.length > 0 && <div className="disc-sidebar-section disc-sidebar-favorites" data-expanded={!isSectionCollapsed('favorites')}>
                  <CollectionFavoritesHeader
                    label={t('disc.favorites')}
                    count={favorites.length}
                    expanded={!isSectionCollapsed('favorites')}
                    onToggle={() => toggleSection('favorites')}
                  />
                  {!isSectionCollapsed('favorites') && favorites.map(task => row(task, 'favorite'))}
                </div>}

                {recent.length > 0 && <div className="disc-sidebar-section disc-sidebar-recent" data-expanded={!isSectionCollapsed('recent')}>
                  <button type="button" className="disc-group-btn" data-no-border="true" onClick={() => toggleSection('recent')} aria-expanded={!isSectionCollapsed('recent')}>
                    <ChevronRight size={10} className="disc-chevron" data-expanded={!isSectionCollapsed('recent')} />
                    <Clock3 size={10} />
                    <span>{t('disc.recent')}</span><span className="disc-group-count">{recent.length}</span>
                  </button>
                  {!isSectionCollapsed('recent') && recent.map(task => row(task, 'recent'))}
                </div>}

                {visibleItems.length > 0 && <div className="disc-sidebar-section disc-sidebar-projects" data-expanded={!collapsedInCurrentMode('projects')}>
                  <button type="button" className="disc-group-btn" data-no-border="true" onClick={() => toggleSection('projects')} aria-expanded={!collapsedInCurrentMode('projects')}>
                    <ChevronRight size={10} className="disc-chevron" data-expanded={!collapsedInCurrentMode('projects')} />
                    <Folder size={10} />
                    <span>{t('projects.title')}</span><span className="disc-group-count">{counts.total}</span>
                  </button>
                  {!collapsedInCurrentMode('projects') && <div className="disc-project-tree">
                    {group('general', t('disc.general'), generalTasks, counts.unassigned)}
                    {projectGroups.map(project => group(`project:${project.id}`, project.label, project.tasks, project.count))}
                  </div>}
                </div>}

                {visibleItems.length === 0 && (tasksSettled
                  ? <div className="disc-empty"><Target size={24} /> {t(search.trim() || activeFilterCount > 0 ? 'planning.emptyBacklogFiltered' : 'planning.emptyBacklog')}</div>
                  : <LoadingState message={t('common.loading')} />)}
              </div>;
            },
            sidebarFooter: <CollectionSidebarFooter
              label={t('planning.sidebar.hint')}
              navigateLabel={t('disc.sidebar.navigate')}
              searchLabel={t('disc.sidebar.searchShortcut')}
            />,
            renderDetail: () => {
              if (!selectedId) {
                return <div className="collection-shell-detail-empty-hint">{t('planning.selectHint')}</div>;
              }
              return (
                <aside className="planning-detail" aria-label={t('planning.taskActions')}>
                  {/* KT-1898 — the shared detail header; no cross: Escape leaves the task.
                      A task has no delete in the API yet, so it has no « … » menu. */}
                  {detail && (
                    <TaskDetailHeader
                      task={detail}
                      discussions={discussions}
                      busy={saving}
                      launching={launchLoading}
                      linkControlId={linkControlId}
                      details={sidePanel.details}
                      onClose={() => setSelectedId(null)}
                      onStep={patch => void saveDetail(detail.id, patch)}
                      onHandToAgent={discussionId => void handToAgent(detail, discussionId)}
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
                      onSave={patch => saveDetail(detail.id, patch)}
                    />
                  )}
                </aside>
              );
            },
          }}
        />
      </div>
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
          >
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
            <form onSubmit={event => { event.preventDefault(); void createQuickTask(); }}>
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
                    selectTask(task.id);
                    setCreateModalOpen(false);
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
        projectId={launchDiscussion?.project_id ?? null}
        taskReference={launch?.taskReference ?? ''}
        defaultAgent={launchDiscussion?.agent ?? 'Codex'}
        defaultBranch={launch?.workspaces[0]?.branch ?? 'main'}
        workspaces={launch?.workspaces ?? []}
        campaign={launch?.campaign ?? null}
        onClose={() => setLaunch(null)}
        onLaunched={() => {
          const taskId = launch?.taskId;
          setLaunch(null);
          toast(t('planning.handedToAgent'), 'success');
          refreshTasks();
          if (taskId) void planning.get(taskId).then(setDetail).catch(() => undefined);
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
  archived: REOPEN,
};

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
  details?: DetailHeaderDetails;
}

/** KT-1901 — the task's header: its status step, and "Hand to an agent"
 *  through a linked discussion, the only place a task runs from. */
function TaskDetailHeader({
  task, discussions, busy, launching, linkControlId, onClose, onStep, onHandToAgent, details,
}: TaskDetailHeaderProps) {
  const { t } = useT();
  const reasonId = useId();
  const step = TASK_STATUS_STEP[task.status];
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
  onSave: (patch: Parameters<typeof planning.update>[1]) => Promise<void>;
  onToggleDod: (dodId: string, completed: boolean, evidence?: string) => Promise<void>;
  onCreateSubtask: (title: string) => Promise<void>;
  onAddBlocker: (blockerTaskId: string) => Promise<void>;
  onRemoveBlocker: (blockerTaskId: string) => Promise<void>;
  onLinkDiscussion: (discussionId: string) => Promise<void>;
  onOpenTask: (taskId: string) => void;
  /** Opens a discussion; with a workspace, its Git panel on that workspace. */
  onNavigateDiscussion: (discussionId: string, options?: { gitWorkspaceId?: string }) => void;
}

const TASK_STATUS_TONE: Record<PlanningTaskStatus, StatusTone> = {
  idea: 'neutral', todo: 'neutral', in_progress: 'info', blocked: 'warning', done: 'success', archived: 'neutral',
};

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
  // The header changes the status on its own: follow it, or Save would send the old one back.
  const [shown, setShown] = useState({ status: task.status, reason: task.blocked_reason });
  if (shown.status !== task.status || shown.reason !== task.blocked_reason) {
    setShown({ status: task.status, reason: task.blocked_reason });
    setStatus(task.status);
    setBlockedReason(task.blocked_reason ?? '');
  }

  return (
    <div className="planning-detail-form">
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
      <input className="planning-detail-title" value={title} onChange={event => setTitle(event.target.value)} />
      <div className="planning-detail-row">
        <select value={status} onChange={event => setStatus(event.target.value as PlanningTaskStatus)}>
          {(['idea', 'todo', 'in_progress', 'blocked', 'done', 'archived'] as PlanningTaskStatus[])
            .map(value => <option value={value} key={value}>{t(`planning.status.${value}`)}</option>)}
        </select>
        <select value={priority} onChange={event => setPriority(event.target.value as PlanningTaskPriority)}>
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
      <label>
        <span>{t('planning.tags')}</span>
        <input value={tags} onChange={event => setTags(event.target.value)} />
      </label>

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
                if (item.id) {
                  void onToggleDod(item.id, completed);
                } else {
                  void onSave({ definition_of_done });
                }
              }}
            >
              {item.completed ? <Check size={13} /> : <Circle size={13} />}
            </button>
            <input
              value={item.sentence}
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
              onChange={event => setLinks(items => items.map((candidate, candidateIndex) =>
                candidateIndex === index ? { ...candidate, label: event.target.value } : candidate
              ))}
            />
            <input
              value={link.url}
              placeholder="https://…"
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
            onChange={event => setSubtaskTitle(event.target.value)}
            onKeyDown={event => {
              if (event.key !== 'Enter' || !subtaskTitle.trim() || creatingSubtask) return;
              setCreatingSubtask(true);
              void onCreateSubtask(subtaskTitle.trim())
                .then(() => setSubtaskTitle(''))
                .catch(() => undefined)
                .finally(() => setCreatingSubtask(false));
            }}
            placeholder={t('planning.addSubtask')}
          />
          {creatingSubtask && <Loader2 size={13} className="spin" />}
        </div>
      </section>

      {task.discussion_ids.length > 0 && (
        <section className="planning-detail-links">
          <h3>{t('planning.linkedDiscussions')}</h3>
          {task.discussion_ids.map(id => (
            <button type="button" key={id} {...newTabClickProps(discussionPath(id))} onClick={() => onNavigateDiscussion(id)}>
              <Link2 size={12} />
              {discussions.find(discussion => discussion.id === id)?.title ?? id}
              <ChevronRight size={12} />
            </button>
          ))}
        </section>
      )}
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
            .catch(() => undefined)
            .finally(() => setLinking(false));
        }}
      >
        <option value="">{t('planning.linkDiscussion')}</option>
        {discussions.filter(discussion => !task.discussion_ids.includes(discussion.id)).map(discussion => (
          <option key={discussion.id} value={discussion.id}>{discussion.title}</option>
        ))}
      </select>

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
                  .catch(() => undefined)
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
          />
          <button
            type="button"
            disabled={!blockerReference.trim() || linking}
            onClick={() => {
              setLinking(true);
              void onAddBlocker(blockerReference.trim())
                .then(() => setBlockerReference(''))
                .catch(() => undefined)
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
        disabled={saving || !title.trim()}
        onClick={() => void onSave({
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
        })}
      >
        {t('common.save')}
      </Button>
      <button
        type="button"
        className="planning-archive"
        onClick={() => void onSave({ status: 'archived' })}
      >
        <Archive size={13} /> {t('planning.archive')}
      </button>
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

/** KT-1900 — the task's events, newest first, in its side panel: one compact
 *  row each, what happened, then who and when in muted text. */
function TaskActivity({ task }: { task: PlanningTaskDetail }) {
  const { t } = useT();
  if (task.events.length === 0) {
    return <p className="planning-detail-events-empty" data-testid="task-activity-empty">{t('planning.noActivity')}</p>;
  }
  return (
    <ol className="planning-detail-events" data-testid="task-activity">
      {task.events.map(event => (
        <li key={event.id} data-action={event.action}>
          <span className="planning-detail-event-label">{taskEventLabel(event.action, t)}</span>
          <small className="planning-detail-event-meta">
            {event.actor_kind === 'agent'
              ? event.actor_id ?? t('planning.agentActor')
              : t('planning.humanActor')}
            {' · '}
            <time dateTime={event.created_at}>{new Date(event.created_at).toLocaleString()}</time>
          </small>
        </li>
      ))}
    </ol>
  );
}

// Memoized so the Dashboard's polls do not re-render the whole page (KT-1148).
export const PlanningPage = memo(PlanningPageView);
