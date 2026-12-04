import '../pages/Dashboard.css';
import '../pages/DiscussionsPage.css';
import { useState, useMemo, useDeferredValue, useEffect, useRef, useCallback, type ReactNode } from 'react';
import { useT } from '../lib/I18nContext';
import { getProjectGroup, isHiddenPath, isValidationDisc } from '../lib/constants';
import { useIsMobile } from '../hooks/useMediaQuery';
import { ProjectCard } from './ProjectCard';
import { CollectionSidebarFooter } from './CollectionSidebarFooter';
import { CollectionShell, type CollectionFilter, type CollectionMenuAction, type CollectionSectionsContext } from './CollectionShell';
import type { CollectionRowBadge, CollectionRowMarker, CollectionRowModel, CollectionRowStatus } from './CollectionRow';
import type { CollectionSection } from './CollectionSection';
import { IconButton } from './ui/IconButton';
import { projects as projectsApi } from '../lib/api';
import { usePersistentIdSet } from '../hooks/usePersistentIdSet';
import { projectPath, type ProjectLocation } from '../lib/routes';
import type { Project, AgentDetection, AuditProgress, DriftCheckResponse, Discussion, Skill, McpConfigDisplay, ModelTiersConfig, WorkflowSummary } from '../types/generated';
import {
  Folder, AlertTriangle, ShieldCheck, Loader2, FileCode, Clock, Copy, EyeOff, Search, Star, Trash2, Container,
} from 'lucide-react';
import { MatrixText } from './MatrixText';
import { DetectRepositoriesDialog } from './DetectRepositoriesDialog';

type ProjectFilter = 'visible' | 'attention' | 'validated' | 'docker' | 'missing' | 'hidden' | 'all';
type ProjectSort = 'name' | 'updated' | 'status' | 'techDebt';
type ProjectSidebarSection = 'favorites' | 'recent' | 'all';

const PROJECT_COLLAPSED_SECTIONS_KEY = 'kronn:project-sidebar-collapsed-sections';
const PROJECT_SIDEBAR_SECTIONS = new Set<ProjectSidebarSection>(['favorites', 'recent', 'all']);

function readCollapsedProjectSections(): Set<ProjectSidebarSection> {
  try {
    const parsed = JSON.parse(localStorage.getItem(PROJECT_COLLAPSED_SECTIONS_KEY) ?? '[]');
    return new Set(Array.isArray(parsed)
      ? parsed.filter((value): value is ProjectSidebarSection => PROJECT_SIDEBAR_SECTIONS.has(value as ProjectSidebarSection))
      : []);
  } catch {
    return new Set();
  }
}

const PROJECT_STATUS_RANK: Record<Project['audit_status'], number> = {
  NoTemplate: 0,
  TemplateInstalled: 1,
  Bootstrapped: 2,
  Audited: 3,
  Validated: 4,
};

export interface ProjectListProps {
  projects: Project[];
  /** Keeps the master/detail shell mounted while the initial fleet request is pending. */
  loading?: boolean;
  /** Fleet-wide live audits (Dashboard poll) — lets each card adopt an
   *  audit launched outside the UI (MCP bridge, CLI). */
  activeAudits?: AuditProgress[];
  discussions: Discussion[];
  discussionsByProject: Record<string, Discussion[]>;
  driftByProject: Record<string, DriftCheckResponse>;
  agents: AgentDetection[];
  allSkills: Skill[];
  mcpConfigs: McpConfigDisplay[];
  workflows: WorkflowSummary[];
  configLanguage: string | null;
  modelTiers?: ModelTiersConfig | null;
  toast: (msg: string, type: 'success' | 'error' | 'warning' | 'info') => void;
  onNavigate: (page: string) => void;
  onSetDiscPrefill: (prefill: { projectId: string; title: string; prompt: string; locked?: boolean }) => void;
  /** Opens the discussion and runs its agent: lands on the Discussions page. */
  onAutoRunDiscussion: (discId: string) => void;
  /** Opens the discussion: lands on the Discussions page. */
  onOpenDiscussion: (discId: string) => void;
  onRefetch: () => void;
  onRefetchDiscussions: () => void;
  onRefetchSkills: () => void;
  onRefetchDrift: (projectId: string) => void;
  onAddProject?: () => void;
  /** False until the project list request has completed; protects restored
   * favorites from an initial empty loading state. */
  favoritesReady?: boolean;
  expandedId: string | null;
  onSetExpandedId: (id: string | null) => void;
  /** What the address names inside the open project (its view, a file, a folder). */
  projectLocation?: ProjectLocation | null;
  /** Reports a view picked in the open project, so the address follows. */
  onProjectLocationChange?: (location: ProjectLocation, options?: { replace?: boolean }) => void;
}

export function ProjectList({
  projects,
  loading = false,
  activeAudits = [],
  discussionsByProject,
  driftByProject,
  agents,
  allSkills,
  mcpConfigs,
  workflows,
  configLanguage,
  modelTiers,
  toast,
  onNavigate,
  onSetDiscPrefill,
  onAutoRunDiscussion,
  onOpenDiscussion,
  onRefetch,
  onRefetchDiscussions,
  onRefetchSkills,
  onRefetchDrift,
  onAddProject,
  favoritesReady = true,
  expandedId,
  onSetExpandedId,
  projectLocation,
  onProjectLocationChange,
}: ProjectListProps) {
  const { t, tp } = useT();
  const isMobile = useIsMobile();

  const [detectOpen, setDetectOpen] = useState(false);
  const [projectSearch, setProjectSearch] = useState('');
  const [projectFilter, setProjectFilter] = useState<ProjectFilter>('visible');
  const [projectSort, setProjectSort] = useState<ProjectSort>('name');
  const [projectSortReversed, setProjectSortReversed] = useState(false);
  const [filterOptionsOpen, setFilterOptionsOpen] = useState(false);
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [collapsedSections, setCollapsedSections] = useState(readCollapsedProjectSections);
  const projectIds = useMemo(() => projects.map(project => project.id), [projects]);
  const { ids: favoriteIds, toggle: toggleFavorite } = usePersistentIdSet('kronn:collection-favorites:projects', projectIds, favoritesReady);
  const shellRootRef = useRef<HTMLDivElement | null>(null);
  const [dockerRunningIds, setDockerRunningIds] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (projects.length === 0) {
      return undefined;
    }
    let cancelled = false;
    const refresh = async () => {
      try {
        const summary = await projectsApi.dockerRunning();
        if (!cancelled) setDockerRunningIds(new Set(summary.project_ids));
      } catch {
        // Docker is optional. Keep the last known snapshot when its daemon is
        // briefly unavailable instead of flashing every project to "down".
      }
    };
    void refresh();
    const timer = window.setInterval(() => void refresh(), 15_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [projects.length]);

  const handleDockerRunningChange = useCallback((projectId: string, running: boolean) => {
    setDockerRunningIds(current => {
      const next = new Set(current);
      if (running) next.add(projectId);
      else next.delete(projectId);
      return next;
    });
  }, []);

  useEffect(() => {
    try {
      localStorage.setItem(PROJECT_COLLAPSED_SECTIONS_KEY, JSON.stringify([...collapsedSections]));
    } catch {
      // Section collapsing remains usable in memory when storage is unavailable.
    }
  }, [collapsedSections]);

  const toggleSection = useCallback((section: ProjectSidebarSection) => {
    setCollapsedSections(current => {
      const next = new Set(current);
      if (next.has(section)) next.delete(section);
      else next.add(section);
      return next;
    });
  }, []);

  // Search input vs derived filter — useDeferredValue lets the keystroke
  // commit immediately on the input, while the heavy filter / sort /
  // grouping pipeline runs at lower priority on the deferred value. On a
  // 250-projects seed, before fix: 787 ms / +6867 DOM nodes per keystroke
  // (the cap=20 dropped to "show all matches" on any non-empty search,
  // mounting ~200 ProjectCard subtrees synchronously).
  const deferredSearch = useDeferredValue(projectSearch);
  const searchLower = deferredSearch.toLowerCase();

  const visibleProjects = useMemo(() => projects.filter(p => !isHiddenPath(p.path)), [projects]);
  const hiddenProjects = useMemo(() => projects.filter(p => isHiddenPath(p.path)), [projects]);
  // Projects whose directory no longer resolves on disk (e.g. after a
  // cross-OS DB import). `path_exists === false` is explicit — `undefined`
  // (legacy payload) is treated as present, never flagged.
  const missingPathProjects = useMemo(
    () => projects.filter(p => p.path_exists === false && !isHiddenPath(p.path)),
    [projects],
  );

  // Shared collection-shell filters — a single source of truth handed both
  // to CollectionShell (renders them as toggle buttons) and to the local
  // `filteredProjects` computation below (auto-select + result count),
  // since the shell doesn't expose its internally-filtered set.
  const projectFilters = useMemo<CollectionFilter<Project>[]>(() => {
    const all: CollectionFilter<Project>[] = [
      { id: 'visible', label: t('projects.master.filter.visible'), matches: p => !isHiddenPath(p.path) },
      {
        id: 'attention', label: t('projects.master.filter.attention'), matches: p =>
          !isHiddenPath(p.path) && (
            p.path_exists === false
            || p.audit_status !== 'Validated'
            || (p.tech_debt_count ?? 0) > 0
            || p.needs_docs_migration
            || (driftByProject[p.id]?.stale_sections.length ?? 0) > 0
          ),
      },
      { id: 'validated', label: t('projects.master.filter.validated'), matches: p => !isHiddenPath(p.path) && p.audit_status === 'Validated' },
      { id: 'docker', label: t('projects.master.filter.dockerRunning'), matches: p => dockerRunningIds.has(p.id) },
      { id: 'missing', label: t('projects.master.filter.missing'), matches: p => p.path_exists === false && !isHiddenPath(p.path) },
      { id: 'hidden', label: t('projects.master.filter.hidden'), matches: p => isHiddenPath(p.path) },
      { id: 'all', label: t('projects.master.filter.all'), matches: () => true },
    ];
    return all.filter(filter =>
      (filter.id !== 'missing' || missingPathProjects.length > 0)
      && (filter.id !== 'hidden' || hiddenProjects.length > 0)
    );
  }, [t, driftByProject, missingPathProjects.length, hiddenProjects.length, dockerRunningIds]);

  const filteredProjects = useMemo(() => {
    const activeFilter = projectFilters.find(filter => filter.id === projectFilter);
    let list = activeFilter ? projects.filter(activeFilter.matches) : projects;
    if (deferredSearch) list = list.filter(p => p.name.toLowerCase().includes(searchLower) || p.path.toLowerCase().includes(searchLower));
    return list;
  }, [projects, projectFilters, projectFilter, deferredSearch, searchLower]);

  const projGroup = useCallback(
    (p: Project) => getProjectGroup(p, t('projects.group.local'), t('projects.group.other')),
    [t],
  );

  // Every project, sorted: the shell filters them, so a selection survives a search.
  const sortedProjects = useMemo(() => [...projects].sort((a, b) => {
    let result: number;
    if (projectSort === 'name') {
      const groupA = projGroup(a);
      const groupB = projGroup(b);
      result = groupA === groupB ? a.name.localeCompare(b.name) : groupA.localeCompare(groupB);
    } else if (projectSort === 'updated') {
      result = new Date(b.updated_at).getTime() - new Date(a.updated_at).getTime();
    } else if (projectSort === 'status') {
      result = PROJECT_STATUS_RANK[a.audit_status] - PROJECT_STATUS_RANK[b.audit_status];
    } else {
      result = (b.tech_debt_count ?? 0) - (a.tech_debt_count ?? 0);
    }
    if (result === 0) result = a.name.localeCompare(b.name);
    return projectSortReversed ? -result : result;
  }), [projects, projectSort, projectSortReversed, projGroup]);
  const firstFiltered = useMemo(() => {
    const ids = new Set(filteredProjects.map(project => project.id));
    return sortedProjects.find(project => ids.has(project.id)) ?? null;
  }, [filteredProjects, sortedProjects]);
  const matchesSearch = useCallback((project: Project) => (
    !searchLower || project.name.toLowerCase().includes(searchLower) || project.path.toLowerCase().includes(searchLower)
  ), [searchLower]);

  const selectedProject = expandedId
    ? filteredProjects.find(project => project.id === expandedId) ?? (!isMobile ? firstFiltered : null)
    : (!isMobile ? firstFiltered : null);

  useEffect(() => {
    if (!isMobile && selectedProject && selectedProject.id !== expandedId) {
      onSetExpandedId(selectedProject.id);
    }
  }, [expandedId, isMobile, onSetExpandedId, selectedProject]);

  const showsProject = !loading && selectedProject !== null;

  const selectProject = (projectId: string) => {
    onSetExpandedId(projectId);
    requestAnimationFrame(() => {
      shellRootRef.current?.querySelector('.collection-shell-detail')?.scrollTo({ top: 0, behavior: 'smooth' });
    });
  };

  const deleteSelectedProjects = async (selected: Project[]) => {
    if (selected.length === 0 || !confirm(t('collection.deleteConfirm', selected.length))) return;
    try {
      await Promise.all(selected.map(project => projectsApi.delete(project.id)));
      if (expandedId && selected.some(project => project.id === expandedId)) onSetExpandedId(null);
      onRefetch();
      toast(t('collection.deleteSuccess', selected.length), 'success');
    } catch (cause) {
      toast(t('collection.deleteError', String(cause)), 'error');
      throw cause;
    }
  };

  const copyId = useCallback((id: string) => {
    void Promise.resolve()
      .then(() => navigator.clipboard.writeText(id))
      .then(() => toast(t('disc.idCopied'), 'success'), () => toast(t('disc.idCopyFailed'), 'error'));
  }, [t, toast]);

  // Every former row feature: the audit state is the status, Docker and a
  // hidden path are markers, a missing path, tech debt and stale docs are badges.
  const row: CollectionRowModel<Project> = {
    getMarkers: project => {
      const markers: CollectionRowMarker[] = [];
      if (dockerRunningIds.has(project.id)) markers.push({ id: 'docker', icon: <Container size={11} />, label: t('projects.master.dockerUp') });
      if (isHiddenPath(project.path)) markers.push({ id: 'hidden', icon: <EyeOff size={11} />, label: t('projects.row.hidden') });
      return markers;
    },
    getBadges: project => {
      const badges: CollectionRowBadge[] = [];
      if (project.path_exists === false) badges.push({ id: 'missing', tone: 'warning', text: t('projects.master.pathMissing'), label: t('projects.master.pathMissing') });
      const debt = project.tech_debt_count ?? 0;
      if (debt > 0) badges.push({ id: 'debt', tone: 'warning', text: tp('projects.row.techDebt', debt), label: t('projects.techDebtBadge', debt) });
      const stale = driftByProject[project.id]?.stale_sections.length ?? 0;
      if (stale > 0) badges.push({ id: 'stale', tone: 'warning', text: tp('projects.row.stale', stale), label: tp('projects.row.stale', stale) });
      return badges;
    },
    getMeta: project => {
      const discussions = (discussionsByProject[project.id] ?? []).length;
      const plugins = mcpConfigs.filter(config => config.is_global || config.project_ids.includes(project.id)).length;
      const projectWorkflows = workflows.filter(workflow => workflow.project_id === project.id).length;
      return <>
        <span title={project.path}>{project.path}</span>
        {' · '}{tp('projects.row.discussions', discussions)}
        {' · '}{tp('projects.row.plugins', plugins)}
        {' · '}{tp('projects.row.workflows', projectWorkflows)}
      </>;
    },
    getStatus: project => auditStatus(project),
    rowActions: project => [{ id: 'copy-id', label: t('disc.copyId'), icon: <Copy />, onSelect: () => copyId(project.id) }],
    destructiveRowAction: project => ({ id: 'delete', label: t('disc.delete'), icon: <Trash2 />, onSelect: () => { void deleteSelectedProjects([project]).catch(() => {}); } }),
  };

  function auditStatus(project: Project): CollectionRowStatus {
    const validating = project.audit_status === 'Audited'
      && (discussionsByProject[project.id] ?? []).some(discussion => isValidationDisc(discussion.title) && !discussion.archived);
    if (activeAudits.some(audit => audit.project_id === project.id)) return { tone: 'info', label: t('projects.master.status.auditRunning'), icon: <Loader2 className="spin" /> };
    if (validating) return { tone: 'info', label: t('projects.status.validating'), icon: <Loader2 className="spin" /> };
    if (project.audit_status === 'Validated') return { tone: 'success', label: t('projects.master.status.validated'), icon: <ShieldCheck /> };
    if (project.audit_status === 'Audited') return { tone: 'warning', label: t('projects.master.status.toValidate'), icon: <ShieldCheck /> };
    if (project.audit_status === 'Bootstrapped') return { tone: 'info', label: t('projects.status.bootstrapped'), icon: <FileCode /> };
    return { tone: 'neutral', label: t('projects.master.status.toPrepare'), icon: <FileCode /> };
  }

  const sections = ({ visibleItems, selectionMode }: CollectionSectionsContext<Project>): CollectionSection<Project>[] => {
    if (loading) return [];
    // A search or a selection shows every row, whatever was folded.
    const unfolded = selectionMode || projectSearch.trim() !== '';
    const section = (id: ProjectSidebarSection, label: string, icon: ReactNode, items: Project[]): CollectionSection<Project> => ({
      id, label, icon, items,
      collapsed: !unfolded && collapsedSections.has(id),
      onToggle: () => toggleSection(id),
    });
    const favorites = selectionMode ? [] : visibleItems.filter(project => favoriteIds.has(project.id));
    const recent = selectionMode ? [] : visibleItems
      .filter(project => !favoriteIds.has(project.id))
      .sort((a, b) => new Date(b.updated_at).getTime() - new Date(a.updated_at).getTime())
      .slice(0, 10);
    // "All" keeps every project, shortcuts included: it is the canonical list.
    return [
      section('favorites', t('disc.favorites'), <Star size={12} />, favorites),
      section('recent', t('disc.recent'), <Clock size={12} />, recent),
      section('all', t('projects.master.filter.all'), <Folder size={12} />, visibleItems),
    ].filter(entry => (entry.items?.length ?? 0) > 0);
  };

  const sortGroup = t('automation.sort.label');
  const menuActions: CollectionMenuAction[] = [
    ...(['name', 'updated', 'status', 'techDebt'] as const).map(value => ({
      id: `sort-${value}`, group: sortGroup, label: t(`projects.master.sort.${value}`), checked: projectSort === value, onSelect: () => setProjectSort(value),
    })),
    {
      id: 'sort-reverse', group: sortGroup, toggle: true, checked: projectSortReversed,
      label: t('projects.master.sort.direction'), onSelect: () => setProjectSortReversed(value => !value),
    },
  ];

  return (
    <div className="project-page">
      {detectOpen && (
        <DetectRepositoriesDialog onClose={() => setDetectOpen(false)} onAdded={onRefetch} toast={toast} />
      )}
      {missingPathProjects.length > 0 && (
        <div className="dash-missing-banner" role="status" data-testid="missing-path-banner">
          <AlertTriangle size={15} className="dash-missing-banner-icon" />
          <span className="dash-missing-banner-text">
            {missingPathProjects.length > 1
              ? t('projects.missingBanner.plural', missingPathProjects.length)
              : t('projects.missingBanner.one')}
          </span>
          <button
            className="dash-missing-banner-btn"
            onClick={() => setProjectFilter(current => current === 'missing' ? 'visible' : 'missing')}
            aria-pressed={projectFilter === 'missing'}
          >
            {projectFilter === 'missing' ? t('projects.missingBanner.showAll') : t('projects.missingBanner.showOnly')}
          </button>
        </div>
      )}

      <div ref={shellRootRef} className="project-shell">
        <CollectionShell<Project>
          ariaLabel={t('projects.title')}
          title={<MatrixText text={t('projects.title')} />}
          titleCount={visibleProjects.length}
          items={sortedProjects}
          getId={project => project.id}
          getItemPath={project => projectPath(project.id)}
          getLabel={project => project.name}
          // The search reads the name and the path; the selection survives it.
          itemFilter={matchesSearch}
          filterQuery={false}
          isFavorite={project => favoriteIds.has(project.id)}
          onToggleFavorite={project => toggleFavorite(project.id)}
          filters={projectFilters}
          persistence={{
            query: projectSearch,
            onQueryChange: setProjectSearch,
            activeFilterId: projectFilter,
            onActiveFilterIdChange: id => setProjectFilter((id ?? 'all') as ProjectFilter),
            favoritesOnly,
            onFavoritesOnlyChange: setFavoritesOnly,
          }}
          selectedId={selectedProject?.id ?? null}
          onSelect={selectProject}
          selectedIds={selectedIds}
          onSelectedIdsChange={setSelectedIds}
          headerActions={onAddProject && (
            // KT-1684 — the old global Scan: it lists what it found and adds only what is kept.
            // An icon like its neighbours: a labelled button left the title no room.
            <IconButton
              label={t('projects.detect.title')}
              icon={<Search />}
              variant="neutral"
              data-tour-id="scan-btn"
              data-testid="detect-repos-btn"
              onClick={() => setDetectOpen(true)}
            />
          )}
          createAction={onAddProject ? {
            label: t('projects.bootstrap'), onSelect: onAddProject, tourId: 'new-project-btn',
            // KT-1899 — the screen's one solid action while no project is open; an open project's detail takes it over.
            primary: !showsProject,
          } : undefined}
          menuActions={menuActions}
          filterAction={{
            label: t('projects.master.filter'),
            onSelect: () => setFilterOptionsOpen(open => !open),
            active: favoritesOnly || projectFilter !== 'visible',
            expanded: filterOptionsOpen,
          }}
          filterPanel={filterOptionsOpen ? <div id="project-filter-options" className="collection-shell-search-options collection-shell-controls">
            <button type="button" className="collection-shell-filter" data-active={favoritesOnly} aria-pressed={favoritesOnly} onClick={() => setFavoritesOnly(value => !value)}><Star size={14} />{t('collection.favorites')}</button>
            {projectFilters.map(filter => <button key={filter.id} type="button" className="collection-shell-filter" data-active={filter.id === projectFilter} aria-pressed={filter.id === projectFilter} onClick={() => setProjectFilter(filter.id === projectFilter ? 'all' : filter.id as ProjectFilter)}>{filter.label}</button>)}
            {(favoritesOnly || projectFilter !== 'all') && <button type="button" className="collection-shell-clear" onClick={() => { setFavoritesOnly(false); setProjectFilter('all'); }}>{t('collection.clearFilters')}</button>}
          </div> : null}
          row={row}
          sections={sections}
          actions={[{
            id: 'delete',
            label: t('collection.deleteSelected'),
            icon: <Trash2 size={15} />,
            danger: true,
            disabled: selected => selected.length === 0,
            onSelect: deleteSelectedProjects,
          }]}
          isMobile={isMobile}
          sidebarOpen={sidebarOpen}
          onSidebarOpenChange={setSidebarOpen}
          globalSearchShortcut
          showSearchClear
          showControls={false}
          labels={{
            search: t('projects.search'),
            favorites: t('collection.favorites'),
            clearFilters: t('collection.clearFilters'),
            moreActions: t('collection.moreActions'),
            openCollection: t('collection.openCollection'),
            closeCollection: t('collection.closeCollection'),
            selectItem: t('collection.selectItem'),
            selectMultiple: t('collection.selectMultiple'),
            cancelSelection: t('collection.cancelSelection'),
            selectedCount: count => t('collection.selectedCount', count),
            rowActions: t('collection.moreActions'),
            addFavorite: t('wf.pin'),
            removeFavorite: t('wf.unpin'),
          }}
          slots={{
            renderDetail: () => (
              loading ? (
                <div className="project-detail-loading" role="status">
                  <Loader2 size={18} className="spin" />
                  <span>{t('projects.loading')}</span>
                </div>
              ) : selectedProject ? (
                <ProjectCard
                  key={selectedProject.id}
                  detailMode
                  project={selectedProject}
                  dockerRunning={dockerRunningIds.has(selectedProject.id)}
                  onDockerRunningChange={handleDockerRunningChange}
                  externalAuditLive={activeAudits.some(audit => audit.project_id === selectedProject.id)}
                  isOpen
                  onToggleOpen={() => {}}
                  discussions={discussionsByProject[selectedProject.id] ?? []}
                  driftStatus={driftByProject[selectedProject.id]}
                  agents={agents}
                  allSkills={allSkills}
                  mcpConfigs={mcpConfigs}
                  workflows={workflows}
                  configLanguage={configLanguage}
                  modelTiers={modelTiers}
                  toast={toast}
                  onNavigate={onNavigate}
                  onSetDiscPrefill={onSetDiscPrefill}
                  onAutoRunDiscussion={onAutoRunDiscussion}
                  onOpenDiscussion={onOpenDiscussion}
                  onRefetch={onRefetch}
                  onRefetchDiscussions={onRefetchDiscussions}
                  onRefetchSkills={onRefetchSkills}
                  onRefetchDrift={onRefetchDrift}
                  location={projectLocation}
                  onLocationChange={onProjectLocationChange}
                />
              ) : (
                <div className="project-detail-empty">
                  <Folder size={32} />
                  <p>{t('projects.master.select')}</p>
                </div>
              )
            ),
            renderEmpty: () => (loading
              ? <div className="project-sidebar-loading" aria-hidden="true"><Loader2 size={16} className="spin" /></div>
              : <div className="project-list-empty">
                <Folder size={30} />
                <p className="dash-empty-text">{projects.length > 0 ? t('projects.emptySearch') : t('projects.emptyHint')}</p>
              </div>),
            sidebarFooter: <CollectionSidebarFooter
              label={t('projects.sidebar.hint')}
              navigateLabel={t('disc.sidebar.navigate')}
              searchLabel={t('disc.sidebar.searchShortcut')}
            />,
          }}
        />
      </div>
    </div>
  );
}
