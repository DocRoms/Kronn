import { useCallback, useEffect, useMemo, useState } from 'react';
import { AlertTriangle, ArrowRightLeft, ChevronDown, ChevronRight, GitBranch, Loader2, Package, RefreshCw, Search, Workflow, Zap, FolderTree, Lock } from 'lucide-react';
import { projects as projectsApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import {
  readProjectRepositoryCatalogOpen,
  readProjectRepositoryResourcesTab,
  rememberProjectRepositoryCatalogOpen,
  rememberProjectRepositoryResourcesTab,
  type ProjectRepositoryResourcesTab,
} from '../lib/projectRepositoryResourcesTab';
import { removeFromKronn } from '../lib/repositoryResourceExecution';
import { transferSide, type TransferKind, type TransferPlan } from '../lib/repositoryResourceEffects';
import {
  linkedToggleNote,
  rowGraph,
  toggleLinked,
  transferLinks,
  type LinkNote,
} from '../lib/repositoryResourceLinks';
import {
  alignExcludedCount,
  alignLines,
  allRows,
  attachedSkillIds,
  attentionItems,
  AUTOMATION_TYPE_FILTERS,
  buildRows,
  matchesAutomationType,
  matchesBundle,
  matchesPresence,
  matchesQuery,
  writesRepository,
  type AlignLine,
  type AttentionItem,
  type AutomationTypeFilter,
  type PresenceFilter,
  type RepositoryRows,
  type ResourceRow,
} from '../lib/repositoryResourceRows';
import { migratableSkillCount, SKILLS_TARGET_ROOT } from '../lib/skillMigration';
import { groupSkills, resourceRowSkillTraits, skillGroupLabelKey } from '../lib/skillGroups';
import { isLocalizedRefusal, storedLocaleRefusal, userError } from '../lib/userError';
import type {
  BundleCopyUpdate,
  ConnectionImportNote,
  ProjectRepositoryResourceKind,
  ProjectRepositoryResourceStatus,
  ProjectRepositoryResources,
  ProjectRepositorySettings,
  RepositoryBundle,
} from '../types/generated';
import type { BundleImportIntent } from '../lib/routes';
import { ArtifactImportDialog, type ArtifactImportBundle } from './ArtifactImportDialog';
import { ConnectionImportFollowUps } from './ConnectionImportRows';
import { FilterFold } from './FilterFold';
import { RepositoryBundleTable } from './RepositoryBundleTable';
import { RepositoryResourceAlign } from './RepositoryResourceAlign';
import { RepositoryResourceApprove } from './RepositoryResourceApprove';
import { RepositoryResourceCompare } from './RepositoryResourceCompare';
import { RepositoryResourceRow, type RowMenuAction } from './RepositoryResourceRow';
import { RepositoryResourceTransfer, type TransferChoice } from './RepositoryResourceTransfer';
import { RepositoryPublishSettings } from './RepositoryPublishSettings';
import { RepositorySkillMigration } from './RepositorySkillMigration';
import { Button } from './ui/Button';
import { Dialog } from './ui/Dialog';
import './ProjectRepositoryResourcesPanel.css';
import { isStrongDeclined } from '../lib/strongConfirm';

interface Props {
  projectId: string;
  /** Called with the number of items waiting for a decision, once known. */
  onAttentionChange?: (count: number) => void;
  onOpenGit?: () => void;
  onAddKey?: () => void;
  /** KT-2202 — a workflow bundle opens in Automation's import drawer, to be
   *  loaded or, with `update_copy`, to rewrite its copy. */
  onImportWorkflowBundle?: (bundle: BundleImportIntent) => void;
  /** KT-2202 — the copy an import made of a bundle. */
  onOpenBundleCopy?: (bundle: RepositoryBundle) => void;
}

const AUTOMATION_KINDS: ProjectRepositoryResourceKind[] = [
  'workflow',
  'quick_prompt',
  'quick_exec',
  'quick_api',
];

const TAB_ICON = { skills: Zap, automation: Workflow, artifacts: Package } as const;
const FILTERS: PresenceFilter[] = ['all', 'repository', 'kronn', 'both'];
const ATTENTION_VISIBLE = 5;

/** Turned on, publishing on save writes what was waiting: the list follows it for a while. */
const CATCH_UP_MS = 3000;
const CATCH_UP_READS = 8;

const STATUS_MARKER: Record<ProjectRepositoryResourceStatus, string> = {
  kronn_only: '+',
  up_to_date: '',
  repository_only: '~',
  repository_newer: '~',
  kronn_newer: '~',
  conflict: '!',
  approval_required: '',
  native_skill: '',
};

const ATTENTION_SENTENCE: Partial<Record<ResourceRow['state'], string>> = {
  conflict: 'conflict',
  approval_required: 'approval',
  repository_newer: 'repositoryNewer',
  kronn_newer: 'kronnNewer',
  repository_only: 'repositoryOnly',
  native_skill: 'nativeSkill',
};

/** Whether a row's file is already part of kronn/ — the preview tree's "included" set. */
const includedByDefault = (row: ResourceRow) => (
  row.state !== 'kronn_only'
  && row.state !== 'native_skill'
  && row.state !== 'catalog'
  && !(row.attachOnly && !row.paths.includes(row.targetPath))
);

type Sheet = { type: 'compare' | 'approve'; key: string };

/** Rows a person can tick: the ones that exist only in Kronn and can be written. */
const canTick = (row?: ResourceRow): boolean => row?.state === 'kronn_only' && !row.suggested;

/** What a person calls an export: its folder, or its file when it is a single one. */
function bundleName(path: string): string {
  const [file = path, folder] = path.split('/').reverse();
  return file.startsWith('kronn-') && folder ? folder : file;
}

export function ProjectRepositoryResourcesPanel({ projectId, onAttentionChange, onOpenGit, onAddKey, onImportWorkflowBundle, onOpenBundleCopy }: Props) {
  const { t, tp } = useT();
  const [data, setData] = useState<ProjectRepositoryResources | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [activeTab, setActiveTab] = useState<ProjectRepositoryResourcesTab>(
    readProjectRepositoryResourcesTab,
  );
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  // What the last imports left to connect, until the next action.
  const [left, setLeft] = useState<{ projectId: string; notes: ConnectionImportNote[] } | null>(null);
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState<PresenceFilter>('all');
  const [typeFilter, setTypeFilter] = useState<AutomationTypeFilter>('all');
  const [attentionOpen, setAttentionOpen] = useState(false);
  const [transfer, setTransfer] = useState<TransferPlan | null>(null);
  const [sheet, setSheet] = useState<Sheet | null>(null);
  const [alignOpen, setAlignOpen] = useState(false);
  const [migrationOpen, setMigrationOpen] = useState(false);
  const [linkNote, setLinkNote] = useState<LinkNote | null>(null);
  const [bundleBusy, setBundleBusy] = useState<string | null>(null);
  // What the last bundle written left out, for the person who commits it.
  const [bundleMasked, setBundleMasked] = useState<{ projectId: string; name: string; count: number } | null>(null);
  const [artifactBundle, setArtifactBundle] = useState<ArtifactImportBundle | null>(null);
  // Folded by default, and remembered per project once someone opens it.
  const [catalogOpenByProject, setCatalogOpenByProject] = useState<Record<string, boolean>>({});
  const catalogOpenStored = catalogOpenByProject[projectId] ?? readProjectRepositoryCatalogOpen(projectId);

  const applyResult = useCallback((result: ProjectRepositoryResources) => {
    setData(result);
    setLinkNote(null);
    const rows = buildRows(result);
    setSelected(new Set(
      [...rows.skills, ...rows.automation, ...rows.artifacts]
        .filter(includedByDefault)
        .map(row => row.key),
    ));
  }, []);

  useEffect(() => {
    let active = true;
    setData(null);
    setLoadError(null);
    setActionError(null);
    projectsApi.repositoryResources(projectId).then(result => {
      if (!active) return;
      applyResult(result);
    }).catch(reason => {
      if (active) setLoadError(userError(reason));
    });
    return () => { active = false; };
  }, [projectId, applyResult]);

  const rows: RepositoryRows | null = useMemo(() => (data ? buildRows(data) : null), [data]);
  const graph = useMemo(() => rowGraph(rows ? allRows(rows) : []), [rows]);
  const openableKeys = useMemo(() => new Set(graph.keys()), [graph]);
  const attentionAll: AttentionItem[] = useMemo(() => (rows ? attentionItems(rows) : []), [rows]);
  const attentionTotal = attentionAll.length;
  const loaded = data !== null;

  useEffect(() => {
    if (loaded) onAttentionChange?.(attentionTotal);
  }, [loaded, attentionTotal, onAttentionChange]);

  const canWrite = data?.can_write_repository !== false;
  const kronnExists = Boolean(data?.kronn_exists);

  const runTask = useAsyncGuard(async (
    targetProjectId: string,
    busy: string,
    task: () => Promise<unknown>,
  ) => {
    setBusyKey(busy);
    setActionError(null);
    setLeft(null);
    try {
      await task();
      applyResult(await projectsApi.repositoryResources(targetProjectId));
      return true;
    } catch (reason) {
      if (!isStrongDeclined(reason)) setActionError(isLocalizedRefusal(reason) ? storedLocaleRefusal(reason) : userError(reason));
      try {
        applyResult(await projectsApi.repositoryResources(targetProjectId));
      } catch {
        // The failure above is the one worth showing.
      }
      return false;
    } finally {
      setBusyKey(null);
    }
  });

  const refresh = useAsyncGuard(async (targetProjectId: string) => {
    setActionError(null);
    try {
      applyResult(await projectsApi.repositoryResources(targetProjectId));
    } catch (reason) {
      setActionError(isLocalizedRefusal(reason) ? storedLocaleRefusal(reason) : userError(reason));
    }
  });

  const [valuesOf, setValuesOf] = useState<{ row: ResourceRow; overwrite: boolean } | null>(null);
  const [readsLeft, setReadsLeft] = useState(0);
  const catchingUp = readsLeft > 0 && Boolean(data?.resources.some(item => item.status === 'kronn_newer' && !item.publish_on_save_error));
  useEffect(() => {
    if (!catchingUp) return;
    let active = true;
    // What is ticked stays ticked: only the list is read again.
    const timer = setTimeout(() => {
      projectsApi.repositoryResources(projectId).then(result => {
        if (active) setData(result);
      }).catch(() => {
        // The list stays as it was: the refresh button says what is wrong.
      }).finally(() => { if (active) setReadsLeft(left => left - 1); });
    }, CATCH_UP_MS);
    return () => { active = false; clearTimeout(timer); };
  }, [catchingUp, readsLeft, projectId]);
  const saveSettings = async (next: ProjectRepositorySettings) => {
    const saved = await projectsApi.saveRepositorySettings(projectId, next);
    setData(current => current && { ...current, settings: saved });
    setReadsLeft(saved.publish_on_save ? CATCH_UP_READS : 0);
    setData(await projectsApi.repositoryResources(projectId));
  };

  // The suggestions come from the files found in the repository each time the
  // listing is read, so reading it again is what runs the detection again.
  const redetect = useAsyncGuard(async (targetProjectId: string) => {
    setBusyKey('detect');
    setActionError(null);
    try {
      setData(await projectsApi.repositoryResources(targetProjectId));
    } catch (reason) {
      setActionError(isLocalizedRefusal(reason) ? storedLocaleRefusal(reason) : userError(reason));
    } finally {
      setBusyKey(null);
    }
  });

  // KT-2202 — the bundle is read from the repository, then the same import as
  // a chosen file: an Artifact in its dialog, a workflow in Automation's drawer.
  const importBundle = useAsyncGuard(async (bundle: RepositoryBundle, mode?: BundleCopyUpdate) => {
    const origin = { project_id: projectId, path: bundle.path };
    const update = mode === undefined ? {} : { update_copy: mode };
    if (bundle.kind === 'workflow') {
      onImportWorkflowBundle?.({ ...origin, ...update });
      return;
    }
    setBundleBusy(bundle.path);
    setActionError(null);
    try {
      const { content } = await projectsApi.repositoryBundleContent(projectId, bundle.path);
      setArtifactBundle({ content, filename: bundleName(bundle.path), origin, ...update });
    } catch (reason) {
      setActionError(isLocalizedRefusal(reason) ? storedLocaleRefusal(reason) : userError(reason));
    } finally {
      setBundleBusy(null);
    }
  });

  const toggleCatalog = () => {
    const next = !catalogOpenStored;
    setCatalogOpenByProject(current => ({ ...current, [projectId]: next }));
    rememberProjectRepositoryCatalogOpen(projectId, next);
  };

  const selectTab = (tab: ProjectRepositoryResourcesTab) => {
    setActiveTab(tab);
    setFilter('all');
    setTypeFilter('all');
    setLinkNote(null);
    rememberProjectRepositoryResourcesTab(tab);
  };
  // Ticking a resource ticks what it needs, and one that a ticked resource
  // still needs cannot be unticked: the selection always works as a whole.
  const toggleSelected = (key: string) => {
    const result = toggleLinked(graph, selected, key, dep => canTick(graph.get(dep)));
    setSelected(result.checked);
    setLinkNote(linkedToggleNote(t, tp, graph, key, result));
  };

  const tree = useMemo(() => {
    if (!data) return [];
    return [
      ...data.resources.flatMap(resource => resource.repository_paths.map(path => ({
        key: `${resource.kind}:${resource.id}`,
        id: resource.id,
        path,
        status: resource.status as ProjectRepositoryResourceStatus | undefined,
      }))),
      ...data.skills_present.filter(skill => !skill.suggested).map(skill => ({
        key: `skill:${skill.id}`,
        id: skill.id,
        path: skill.publication_path,
        status: skill.status,
      })),
    ];
  }, [data]);

  if (loadError) return <div className="project-repository-resources-error"><AlertTriangle size={15} /> {t('projects.repositoryResources.error')}: {loadError}</div>;
  if (!data || !rows) return <div className="project-repository-resources-loading"><Loader2 size={15} className="animate-spin" /> {t('projects.repositoryResources.loading')}</div>;

  const addNotes = (notes: ConnectionImportNote[]) => setLeft(current => ({ projectId, notes: [...(current?.notes ?? []), ...notes] }));
  const transferTask = (plan: TransferPlan, nativePath?: string) => async () => {
    const [row] = plan.rows;
    switch (plan.kind) {
      case 'publish':
      case 'update_repository':
        // What the resource needs goes first, so it is never written alone.
        for (const item of [...(plan.linked ?? []), row]) {
          await projectsApi.publishRepositoryResource(projectId, {
            kind: item.kind, id: item.id, overwrite_repository_changes: false,
          });
        }
        break;
      case 'import':
      case 'update_kronn':
        for (const item of [...(plan.linked ?? []), row]) {
          await projectsApi.importRepositoryResource(projectId, {
            kind: item.kind, slug: item.slug, overwrite_kronn_changes: false,
          }, addNotes);
        }
        break;
      case 'use_native':
        await projectsApi.useNativeSkill(projectId, { relative_path: nativePath ?? row.paths[0] });
        break;
      case 'copy_native':
        await projectsApi.copyNativeSkill(projectId, { relative_path: nativePath ?? row.paths[0] });
        break;
      case 'attach':
        await projectsApi.setDefaultSkills(projectId, [...attachedSkillIds(data), row.id]);
        break;
      case 'publish_selected':
        for (const item of plan.rows) {
          await projectsApi.publishRepositoryResource(projectId, {
            kind: item.kind, id: item.id, overwrite_repository_changes: false,
          });
        }
        break;
    }
  };

  const confirmTransfer = async (plan: TransferPlan, choice: TransferChoice) => {
    const side = transferSide(plan.kind);
    const linked = side && choice.includeLinked ? transferLinks(graph, plan.rows[0], side).pending : [];
    await runTask(
      projectId,
      `${plan.kind}:${plan.rows[0].key}`,
      transferTask({ ...plan, linked }, choice.nativePath),
    );
    setTransfer(null);
  };

  const startAction = (row: ResourceRow) => {
    if (row.primary === 'compare' || row.primary === 'approve') {
      setSheet({ type: row.primary, key: row.key });
    } else if (row.primary === 'view') {
      setSheet({ type: 'compare', key: row.key });
    } else if (row.valuesToChoose && writesRepository(row.primary)) {
      setValuesOf({ row, overwrite: false });
    } else {
      setTransfer({ kind: row.primary as TransferKind, rows: [row] });
    }
  };

  const onMenu = (row: ResourceRow, action: RowMenuAction) => {
    if (action === 'copy_native') setTransfer({ kind: 'copy_native', rows: [row] });
    else setSheet({ type: 'compare', key: row.key });
  };

  /** KT-1820 — publishes it once it is said whether its files keep the values they hold. */
  const publishValues = async (carry: boolean) => {
    if (!valuesOf) return;
    const { row, overwrite } = valuesOf;
    const done = await runTask(projectId, `values:${row.key}`, async () => {
      await projectsApi.publishRepositoryResource(projectId, {
        kind: row.kind, id: row.id, overwrite_repository_changes: overwrite, carry_values: carry,
      });
    });
    setValuesOf(null);
    if (done) setSheet(null);
  };

  const keepSide = async (row: ResourceRow, side: 'repository' | 'kronn') => {
    if (side === 'kronn' && row.valuesToChoose) {
      setValuesOf({ row, overwrite: true });
      return;
    }
    const done = await runTask(projectId, `keep:${row.key}`, async () => {
      if (side === 'repository') {
        await projectsApi.importRepositoryResource(projectId, {
          kind: row.kind, slug: row.slug, overwrite_kronn_changes: true,
        }, addNotes);
      } else {
        await projectsApi.publishRepositoryResource(projectId, {
          kind: row.kind, id: row.id, overwrite_repository_changes: true,
        });
      }
    });
    if (done) setSheet(null);
  };

  const publishBundle = async (bundle: RepositoryBundle, overwrite: boolean) => {
    setBundleMasked(null);
    await runTask(projectId, `bundle:${bundle.path}`, async () => {
      const { masked } = await projectsApi.publishRepositoryBundle(projectId, {
        path: bundle.path, ...(overwrite ? { replace: bundle.repository_fingerprint } : {}),
      });
      if (masked > 0) setBundleMasked({ projectId, name: bundle.name, count: masked });
    });
  };

  const approve = async (row: ResourceRow) => {
    const done = await runTask(projectId, `approve:${row.key}`, () => (
      projectsApi.approveRepositoryResource(projectId, { kind: row.kind, id: row.id })
    ));
    if (done) setSheet(null);
  };

  const reject = async (row: ResourceRow) => {
    const done = await runTask(projectId, `reject:${row.key}`, () => removeFromKronn(row.kind, row.id));
    if (done) setSheet(null);
  };

  const alignAll = async (lines: AlignLine[]) => {
    await runTask(projectId, 'align', async () => {
      for (const { row, direction } of lines) {
        if (direction === 'to_kronn') {
          await projectsApi.importRepositoryResource(projectId, {
            kind: row.kind, slug: row.slug, overwrite_kronn_changes: false,
          }, addNotes);
        } else {
          await projectsApi.publishRepositoryResource(projectId, {
            kind: row.kind, id: row.id, overwrite_repository_changes: false,
          });
        }
      }
    });
    setAlignOpen(false);
  };

  const nativeSkillRoots = data.skill_roots ?? [];
  const migratableSkills = migratableSkillCount(nativeSkillRoots);
  const uncommitted = data.uncommitted_managed_paths ?? [];
  const repositoryScaffoldIncluded = Boolean(data.kronn_exists || selected.size > 0);
  const attention = attentionAll.filter(item => item.row.group === activeTab);
  const allLines = alignLines(rows, activeTab);
  const lineCount = allLines.filter(line => line.direction === 'to_kronn' || canWrite).length;
  const excludedCount = alignExcludedCount(rows, activeTab);
  const selectedForPublication = [...rows.skills, ...rows.automation, ...rows.artifacts]
    .filter(row => row.state === 'kronn_only' && !row.suggested && selected.has(row.key));
  // Every listed row opens its sheet, the catalog skills ("available in Kronn,
  // not in this project") included.
  const sheetRow = sheet ? allRows(rows).find(row => row.key === sheet.key) : undefined;
  const attentionByTab = (tab: ProjectRepositoryResourcesTab) => attentionAll.filter(item => item.row.group === tab).length;
  const visibleAttention = attentionOpen ? attention : attention.slice(0, ATTENTION_VISIBLE);
  const transferKindSide = transfer ? transferSide(transfer.kind) : null;

  const bundles = data.bundles ?? [];
  const tabs: Array<{ id: ProjectRepositoryResourcesTab; count: number }> = [
    { id: 'skills', count: rows.skills.filter(row => !row.suggested).length },
    { id: 'automation', count: rows.automation.length + bundles.filter(bundle => bundle.kind === 'workflow').length },
    { id: 'artifacts', count: rows.artifacts.length + bundles.filter(bundle => bundle.kind === 'artifact').length },
  ];

  const tabBundles = bundles.filter(bundle => matchesBundle(bundle, activeTab, '', 'all', 'all'));
  const bundlesMatching = (presence: PresenceFilter, type: AutomationTypeFilter) => (
    bundles.filter(bundle => matchesBundle(bundle, activeTab, query, presence, type))
  );
  const shownBundles = bundlesMatching(filter, typeFilter);
  const tabRows = activeTab === 'skills'
    ? [...rows.skills, ...rows.catalog]
    : activeTab === 'automation' ? rows.automation : rows.artifacts;
  const searched = tabRows.filter(row => matchesQuery(row, query));
  // Type and location narrow the same rows: each chip counts what choosing it
  // would show given the other one, and the search.
  const visibleRows = searched.filter(row => matchesPresence(row, filter) && matchesAutomationType(row, typeFilter));
  const activeFilterCount = Number(filter !== 'all') + Number(typeFilter !== 'all');
  const visibleSet = new Set(visibleRows.map(row => row.key));
  // A search or the "Kronn only" filter must find what is folded away.
  const searching = query.trim() !== '' || filter === 'kronn';
  const catalogOpen = searching || catalogOpenStored;
  const showBulk = selectedForPublication.length > 0 || allLines.length > 0;

  const sections: Array<{ id: string; title: string; kind?: string; rows: ResourceRow[] }> = [];
  if (activeTab === 'skills') {
    sections.push(
      // Kronn's built-in skills apart from the user's, as on the Automation page.
      ...groupSkills(rows.skills.filter(row => !row.suggested && visibleSet.has(row.key)), resourceRowSkillTraits)
        .map(({ group, items }) => ({ id: `present:${group}`, title: t(skillGroupLabelKey(group)), rows: items })),
      { id: 'suggested', title: t('projects.repositoryResources.skills.suggested'), rows: rows.skills.filter(row => row.suggested && visibleSet.has(row.key)) },
      { id: 'available', title: t('projects.repositoryResources.skills.available'), rows: rows.catalog.filter(row => visibleSet.has(row.key)) },
    );
  } else if (activeTab === 'automation') {
    AUTOMATION_KINDS.forEach(kind => {
      sections.push({
        id: kind,
        kind,
        title: t(`projects.repositoryResources.kind.${kind}`),
        rows: rows.automation.filter(row => row.kind === kind && visibleSet.has(row.key)),
      });
    });
  } else {
    sections.push({ id: 'artifacts', title: t('projects.repositoryResources.kind.artifact'), rows: rows.artifacts.filter(row => visibleSet.has(row.key)) });
  }

  const emptyKey = activeTab === 'skills'
    ? 'projects.repositoryResources.emptySkills'
    : activeTab === 'automation'
      ? 'projects.repositoryResources.emptyAutomation'
      : 'projects.repositoryResources.emptyArtifacts';

  return (
    <section className="project-repository-resources" data-project-view="resources">
      <div className="project-repository-resources-tabs" role="tablist" aria-label={t('projects.repositoryResources.tabs')}>
        {tabs.map(({ id, count }) => {
          const Icon = TAB_ICON[id];
          const todo = attentionByTab(id);
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={activeTab === id}
              data-active={activeTab === id}
              onClick={() => selectTab(id)}
            >
              <Icon size={14} aria-hidden="true" />
              {t(`projects.repositoryResources.tab.${id}`)}
              <span className="rr-count">{count}</span>
              {todo > 0 && (
                <span
                  className="rr-todo"
                  role="status"
                  title={t('projects.repositoryResources.tab.todo', todo)}
                  aria-label={t('projects.repositoryResources.tab.todo', todo)}
                >
                  <AlertTriangle size={10} aria-hidden="true" />
                  {todo}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {!data.kronn_exists && canWrite && (
        <details className="rr-share" data-testid="repository-share">
          <summary>
            <FolderTree size={12} aria-hidden="true" />
            <span>{t('projects.repositoryResources.share.title')}</span>
            <small>{t('projects.repositoryResources.share.missing')}</small>
          </summary>
          <div className="rr-share-body">
            <p>{t('projects.repositoryResources.share.purpose')}</p>
            <p>{t('projects.repositoryResources.share.approval')}</p>
            <p>{t('projects.repositoryResources.share.subprojects')}</p>
          </div>
        </details>
      )}
      <ConnectionImportFollowUps notes={left?.projectId === projectId ? left.notes : []} t={t} />
      <RepositoryPublishSettings
        key={`${projectId}:${data.settings.base_folder}`}
        settings={data.settings}
        onSave={saveSettings}
      />
      {!canWrite && (
        <div className="project-repository-resources-banner" data-tone="secondary" role="status" data-banner="write-disabled">
          <Lock size={14} aria-hidden="true" />
          <div>
            <strong>{t('projects.repositoryResources.banner.writeDisabled.title')}</strong>
            <p>{t('projects.repositoryResources.banner.writeDisabled.body')}</p>
            {data.can_write_repository_reason && (
              <p>{t(`projects.repositoryResources.banner.writeDisabled.reason.${data.can_write_repository_reason}`)}</p>
            )}
          </div>
        </div>
      )}
      {uncommitted.length > 0 && (
        <div className="project-repository-resources-banner" role="status" data-banner="uncommitted">
          <GitBranch size={16} aria-hidden="true" />
          <span>{tp('projects.repositoryResources.banner.uncommitted', uncommitted.length)}</span>
          {onOpenGit && (
            <button type="button" className="rr-link" onClick={onOpenGit}>
              {t('projects.repositoryResources.banner.openGit')}
            </button>
          )}
        </div>
      )}
      {bundleMasked?.projectId === projectId && (
        <div className="project-repository-resources-banner" role="status" data-banner="masked">
          <AlertTriangle size={16} aria-hidden="true" />
          <span>{tp('projects.repositoryResources.bundles.masked', bundleMasked.count, bundleMasked.name)}</span>
        </div>
      )}
      {actionError && (
        <div className="project-repository-resources-banner" data-tone="error" role="alert">
          <AlertTriangle size={16} aria-hidden="true" />
          <span>{actionError}</span>
        </div>
      )}

      {attention.length > 0 && (
        <section className="rr-attention" aria-label={t('projects.repositoryResources.attention.title')} data-testid="repository-attention">
          <h3>
            {t('projects.repositoryResources.attention.title')} <span>{attention.length}</span>
          </h3>
          <ul>
            {visibleAttention.map(({ row, reason }) => (
              <li key={row.key} data-reason={reason}>
                <span>
                  {t(`projects.repositoryResources.attention.${ATTENTION_SENTENCE[row.state]}`, row.name)}
                  {row.valuesToChoose ? ` ${t('refusal.resourceValuesToChoose')}`
                    : row.publishOnSaveError && ` ${t('projects.repositoryResources.settings.onSaveFailed', row.publishOnSaveError)}`}
                </span>
                <button
                  type="button"
                  className="rr-action"
                  data-action={row.primary}
                  disabled={busyKey !== null || (writesRepository(row.primary) && !canWrite)}
                  onClick={() => startAction(row)}
                >
                  {t(`projects.repositoryResources.action.${row.primary}`)}
                </button>
              </li>
            ))}
          </ul>
          {attention.length > ATTENTION_VISIBLE && (
            <button type="button" className="rr-link" onClick={() => setAttentionOpen(open => !open)}>
              {attentionOpen
                ? t('projects.repositoryResources.attention.less')
                : t('projects.repositoryResources.attention.more', attention.length - ATTENTION_VISIBLE)}
            </button>
          )}
        </section>
      )}

      <div className="project-repository-resources-columns">
        <div className="project-repository-resources-list" role="tabpanel">
          {activeTab === 'skills' && (
            <div className="project-repository-skill-roots" data-testid="project-skill-roots">
              <strong>{t('projects.repositoryResources.skillRoots.title')}</strong>
              {nativeSkillRoots.length === 0 ? (
                <span>{t('projects.repositoryResources.skillRoots.none')}</span>
              ) : (
                <ul>
                  {nativeSkillRoots.map(root => (
                    <li key={root.path}>
                      <code>{root.path}/</code>
                      <span>{tp('projects.repositoryResources.skillRoots.count', root.skill_count)}</span>
                    </li>
                  ))}
                </ul>
              )}
              {migratableSkills > 0 && (
                <div className="rr-migrate-offer" data-testid="skill-migration-offer">
                  <span>{t('projects.repositoryResources.skillMigration.offer', SKILLS_TARGET_ROOT)}</span>
                  <button
                    type="button"
                    className="rr-button"
                    disabled={busyKey !== null || !canWrite}
                    title={canWrite ? undefined : t('projects.repositoryResources.banner.writeDisabled.title')}
                    onClick={() => setMigrationOpen(true)}
                  >
                    <ArrowRightLeft size={14} aria-hidden="true" />
                    {t('projects.repositoryResources.skillMigration.button', migratableSkills)}
                  </button>
                </div>
              )}
            </div>
          )}

          <div className="rr-toolbar">
            <label className="rr-search">
              <Search size={14} aria-hidden="true" />
              <input
                type="search"
                value={query}
                placeholder={t('projects.repositoryResources.search')}
                aria-label={t('projects.repositoryResources.search')}
                onChange={event => setQuery(event.target.value)}
              />
            </label>
            <FilterFold label={t('collection.filters')} activeCount={activeFilterCount}>
              {activeTab === 'automation' && (
                <div className="rr-filters" role="group" aria-label={t('projects.repositoryResources.types')} data-testid="automation-type-filters">
                  {AUTOMATION_TYPE_FILTERS.map(option => (
                    <button
                      key={option}
                      type="button"
                      className="rr-chip"
                      data-type-filter={option}
                      title={option === 'all' ? undefined : t(`projects.repositoryResources.kind.${option}`)}
                      aria-pressed={typeFilter === option}
                      onClick={() => setTypeFilter(option)}
                    >
                      {t(`projects.repositoryResources.type.${option}`)}
                      <span>{searched.filter(row => matchesPresence(row, filter) && matchesAutomationType(row, option)).length + bundlesMatching(filter, option).length}</span>
                    </button>
                  ))}
                </div>
              )}
              <div className="rr-filters" role="group" aria-label={t('projects.repositoryResources.filters')}>
                {FILTERS.map(option => (
                  <button
                    key={option}
                    type="button"
                    className="rr-chip"
                    aria-pressed={filter === option}
                    onClick={() => setFilter(option)}
                  >
                    {t(`projects.repositoryResources.filter.${option}`)}
                    <span>{searched.filter(row => matchesPresence(row, option) && matchesAutomationType(row, typeFilter)).length + bundlesMatching(option, typeFilter).length}</span>
                  </button>
                ))}
              </div>
            </FilterFold>
            {showBulk && (
              <div className="rr-bulk">
                {selectedForPublication.length > 0 && (
                  <button
                    type="button"
                    className="rr-button"
                    disabled={busyKey !== null || !canWrite}
                    title={canWrite ? undefined : t('projects.repositoryResources.banner.writeDisabled.title')}
                    onClick={() => setTransfer({ kind: 'publish_selected', rows: selectedForPublication })}
                  >
                    {busyKey?.startsWith('publish_selected') && <Loader2 size={14} className="animate-spin" aria-hidden="true" />}
                    {t('projects.repositoryResources.publishSelected', selectedForPublication.length)}
                  </button>
                )}
                {allLines.length > 0 && (
                  <button
                    type="button"
                    className="rr-button"
                    data-testid="align-all"
                    disabled={busyKey !== null || lineCount === 0}
                    title={lineCount === 0
                      ? t('projects.repositoryResources.banner.writeDisabled.title')
                      : undefined}
                    onClick={() => setAlignOpen(true)}
                  >
                    <ArrowRightLeft size={14} aria-hidden="true" />
                    {t('projects.repositoryResources.alignAll', lineCount)}
                  </button>
                )}
              </div>
            )}
          </div>

          {linkNote && (
            <p className="rr-link-note" data-tone={linkNote.tone} role="status" data-testid="link-note">
              {linkNote.text}
            </p>
          )}

          {tabRows.length === 0 && tabBundles.length === 0 ? (
            <p>{t(emptyKey)}</p>
          ) : visibleRows.length === 0 && shownBundles.length === 0 ? (
            <p>{t('projects.repositoryResources.emptyFiltered')}</p>
          ) : visibleRows.length > 0 && (
            <div className="rr-table" role="table" aria-label={t(`projects.repositoryResources.tab.${activeTab}`)}>
              <div className="rr-head" role="row">
                <span role="columnheader" aria-hidden="true" />
                <span role="columnheader">{t('projects.repositoryResources.columns.repository')}</span>
                <span role="columnheader">{t('projects.repositoryResources.columns.sync')}</span>
                <span role="columnheader">{t('projects.repositoryResources.columns.kronn')}</span>
                <span role="columnheader">{t('projects.repositoryResources.columns.action')}</span>
              </div>
              {sections.filter(section => section.rows.length > 0).map(section => {
                const folds = section.id === 'available';
                const open = !folds || catalogOpen;
                return (
                  <div key={section.id} role="rowgroup" aria-label={section.title} data-resource-kind={section.kind}>
                    {(activeTab !== 'artifacts') && (
                      <h3 role="presentation" data-folds={folds || undefined}>
                        {folds ? (
                          <button
                            type="button"
                            className="rr-section-toggle"
                            aria-expanded={open}
                            disabled={searching}
                            onClick={toggleCatalog}
                          >
                            {open ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
                            <span>{section.title}</span>
                            <span className="rr-section-count">{section.rows.length}</span>
                          </button>
                        ) : (
                          <>{section.title} <span>{section.rows.length}</span></>
                        )}
                      </h3>
                    )}
                    {section.id === 'suggested' && (
                      <div className="rr-section-hint" role="presentation">
                        <span>{t('projects.repositoryResources.skills.suggestedHint')}</span>
                        <button
                          type="button"
                          className="rr-link"
                          disabled={busyKey !== null}
                          onClick={() => { void redetect(projectId); }}
                        >
                          {busyKey === 'detect' && <Loader2 size={12} className="animate-spin" aria-hidden="true" />}
                          {busyKey !== 'detect' && <RefreshCw size={12} aria-hidden="true" />}
                          {t('projects.repositoryResources.skills.redetect')}
                        </button>
                      </div>
                    )}
                    {open && section.rows.map(row => (
                      <RepositoryResourceRow
                        key={row.key}
                        row={row}
                        checked={selected.has(row.key)}
                        busy={busyKey?.endsWith(row.key) ?? false}
                        canWrite={canWrite}
                        onToggle={() => toggleSelected(row.key)}
                        onOpen={() => setSheet({ type: 'compare', key: row.key })}
                        onPrimary={() => startAction(row)}
                        onMenu={action => onMenu(row, action)}
                      />
                    ))}
                  </div>
                );
              })}
            </div>
          )}
          {shownBundles.length > 0 && (
            <RepositoryBundleTable
              bundles={shownBundles}
              busyPath={bundleBusy ?? (busyKey?.startsWith('bundle:') ? busyKey.slice('bundle:'.length) : null)}
              onImport={bundle => { void importBundle(bundle); }}
              onUpdate={(bundle, mode) => { void importBundle(bundle, mode); }}
              {...(canWrite ? { onPublish: (bundle: RepositoryBundle, overwrite: boolean) => { void publishBundle(bundle, overwrite); } } : {})}
              onOpenCopy={bundle => onOpenBundleCopy?.(bundle)}
            />
          )}
        </div>

        <details className="project-repository-resources-tree" data-testid="repository-preview">
          <summary>{t('projects.repositoryResources.preview')}</summary>
          <div
            className="project-repository-tree-root"
            data-excluded={!repositoryScaffoldIncluded || undefined}
          >
            <span className="project-repository-tree-marker">
              {!data.kronn_exists && repositoryScaffoldIncluded ? '+' : ''}
            </span>
            <span>kronn/</span>
          </div>
          <div
            className="project-repository-tree-entry project-repository-tree-scaffold"
            data-excluded={!repositoryScaffoldIncluded || undefined}
          >
            <span className="project-repository-tree-marker">
              {!data.kronn_exists && repositoryScaffoldIncluded ? '+' : ''}
            </span>
            <span>INDEX.md · kronn.toml · kronn.lock</span>
          </div>
          {tree.map(item => {
            const included = selected.has(item.key);
            const relative = item.path.replace(/^kronn\//, '');
            return (
              <div key={`${item.id}:${item.path}`} className="project-repository-tree-entry" data-excluded={!included || undefined}>
                <span className="project-repository-tree-marker" data-status={item.status}>
                  {included && item.status ? STATUS_MARKER[item.status] : ''}
                </span>
                <span>{relative}</span>
              </div>
            );
          })}
          <div className="project-repository-resources-legend">
            <span>+ {t('projects.repositoryResources.legend.added')}</span>
            <span>~ {t('projects.repositoryResources.legend.modified')}</span>
            <span>! {t('projects.repositoryResources.legend.conflict')}</span>
            <span className="project-repository-resources-excluded">{t('projects.repositoryResources.legend.excluded')}</span>
          </div>
        </details>
      </div>

      {transfer && (
        <RepositoryResourceTransfer
          plan={transfer}
          {...(transferKindSide ? { links: transferLinks(graph, transfer.rows[0], transferKindSide) } : {})}
          kronnExists={kronnExists}
          busy={busyKey !== null}
          onConfirm={choice => { void confirmTransfer(transfer, choice); }}
          onCancel={() => setTransfer(null)}
        />
      )}
      {sheet?.type === 'compare' && sheetRow && (
        <RepositoryResourceCompare
          projectId={projectId}
          row={sheetRow}
          openable={openableKeys}
          canWrite={canWrite}
          busy={busyKey !== null}
          onKeepRepository={() => { void keepSide(sheetRow, 'repository'); }}
          onKeepKronn={() => { void keepSide(sheetRow, 'kronn'); }}
          onRefresh={() => { void refresh(projectId); }}
          onPrimary={() => { setSheet(null); startAction(sheetRow); }}
          onOpenLink={key => setSheet({ type: 'compare', key })}
          onClose={() => setSheet(null)}
        />
      )}
      {sheet?.type === 'approve' && sheetRow && (
        <RepositoryResourceApprove
          row={sheetRow}
          busy={busyKey !== null}
          onApprove={() => { void approve(sheetRow); }}
          onReject={() => { void reject(sheetRow); }}
          {...(onAddKey === undefined ? {} : { onAddKey })}
          onClose={() => setSheet(null)}
        />
      )}
      {valuesOf && (
        <Dialog open onClose={() => setValuesOf(null)} title={valuesOf.row.name} size="sm" data-testid="repository-values"
          footer={<>
            <Button disabled={busyKey !== null} onClick={() => setValuesOf(null)}>{t('common.cancel')}</Button>
            <Button disabled={busyKey !== null} onClick={() => { void publishValues(true); }}>{t('projects.repositoryResources.values.keep')}</Button>
            <Button variant="primary" disabled={busyKey !== null} onClick={() => { void publishValues(false); }}>{t('projects.repositoryResources.values.remove')}</Button>
          </>}>
          <p>{t('refusal.resourceValuesToChoose')}</p>
        </Dialog>
      )}
      {migrationOpen && (
        <RepositorySkillMigration
          projectId={projectId}
          canWrite={canWrite}
          {...(onOpenGit === undefined ? {} : { onOpenGit })}
          onClose={migrated => {
            setMigrationOpen(false);
            if (migrated) void refresh(projectId);
          }}
        />
      )}
      {artifactBundle && (
        <ArtifactImportDialog
          initialProjectId={projectId}
          initialBundle={artifactBundle}
          onClose={() => setArtifactBundle(null)}
          onImported={() => { setArtifactBundle(null); void refresh(projectId); }}
        />
      )}
      {alignOpen && (
        <RepositoryResourceAlign
          lines={allLines}
          graph={graph}
          excludedCount={excludedCount}
          canWrite={canWrite}
          kronnExists={kronnExists}
          busy={busyKey !== null}
          onConfirm={lines => { void alignAll(lines); }}
          onCancel={() => setAlignOpen(false)}
        />
      )}
    </section>
  );
}
