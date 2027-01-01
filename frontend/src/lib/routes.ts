/**
 * Canonical addresses of the dashboard pages.
 *
 * Single source of truth for the route table, the navigation hook and the nav
 * bar: a path is never spelled out anywhere else. A page key is the stable
 * internal identifier (tour steps, `data-tour-id`); its path is what the user
 * sees, so the two are allowed to differ (`mcps` lives at `/plugins`).
 */

import type { BundleCopyUpdate, RepositoryBundleOrigin } from '../types/generated';

export type DashboardPage =
  | 'projects'
  | 'discussions'
  | 'planning'
  | 'workflows'
  | 'pages'
  | 'library'
  | 'mcps'
  | 'settings';

export const DEFAULT_PAGE: DashboardPage = 'projects';

export const PAGE_PATHS: Record<DashboardPage, string> = {
  projects: '/projects',
  discussions: '/discussions',
  planning: '/planning',
  workflows: '/workflows',
  pages: '/pages',
  // Not `/assets`: the built interface keeps its own files there.
  library: '/library',
  mcps: '/plugins',
  settings: '/config',
};

const PAGE_BY_PATH = Object.entries(PAGE_PATHS) as [DashboardPage, string][];

/** The views of a project's workspace. */
export type ProjectView = 'overview' | 'discussions' | 'tasks' | 'audit' | 'docs' | 'code' | 'docker' | 'git' | 'assets' | 'resources';

export const PROJECT_VIEWS: readonly ProjectView[] = [
  'overview', 'discussions', 'tasks', 'audit', 'docs', 'code', 'docker', 'git', 'assets', 'resources',
];

/**
 * What an address names inside a project: a view and, for the code view, a
 * file and line, for the docs view, a folder. With no view the workspace opens
 * on the view the reader used last.
 */
export interface ProjectLocation {
  view?: ProjectView | null;
  file?: string | null;
  line?: number | null;
  folder?: string | null;
}

/** The address of one project, open in its master/detail workspace, optionally on one of its views. */
export function projectPath(projectId: string, { view, file, line, folder }: ProjectLocation = {}): string {
  const path = `${PAGE_PATHS.projects}/${encodeURIComponent(projectId)}`;
  if (!view) return path;
  const query = new URLSearchParams();
  if (view === 'code' && file) {
    query.set('file', file);
    if (line && line > 0) query.set('line', String(line));
  }
  if (view === 'docs' && folder) query.set('folder', folder);
  const search = query.toString();
  return `${path}/${view}${search ? `?${search}` : ''}`;
}

/** What a project address names, or null when it names no (known) view. */
export function projectLocation(view: string | undefined, search: URLSearchParams): ProjectLocation | null {
  if (!view || !PROJECT_VIEWS.includes(view as ProjectView)) return null;
  const line = Number(search.get('line'));
  return {
    view: view as ProjectView,
    file: view === 'code' ? search.get('file') || null : null,
    line: view === 'code' && Number.isInteger(line) && line > 0 ? line : null,
    folder: view === 'docs' ? search.get('folder') || null : null,
  };
}

/** The address of one planning task, open in its detail pane. */
export function planningTaskPath(taskId: string): string {
  return `${PAGE_PATHS.planning}/${encodeURIComponent(taskId)}`;
}

/** The address of one Page (Artifact) open on the Artifacts page. */
export function livePagePath(pageId: string): string {
  return `${PAGE_PATHS.pages}/${encodeURIComponent(pageId)}`;
}

/** The address of one plugin config, open in its detail panel. */
export function pluginPath(configId: string): string {
  return `${PAGE_PATHS.mcps}/${encodeURIComponent(configId)}`;
}

/** KT-2333 — the Plugins page filtered on the project this parameter names. */
export const PLUGINS_PROJECT_PARAM = 'project';

/** KT-2451 — a room's « Accès › Niveau » control, where an agent held below
 *  Accès complet is raised: an agent line's link scrolls to it. */
export const ACCESS_LEVEL_ANCHOR = 'access-panel-level';

/** The Plugins page, filtered on a project when one is given. */
export function pluginsPath(projectId?: string | null): string {
  return projectId
    ? `${PAGE_PATHS.mcps}?${PLUGINS_PROJECT_PARAM}=${encodeURIComponent(projectId)}`
    : PAGE_PATHS.mcps;
}

/** The project a Plugins address asks the list to be filtered on. */
export function pluginsProjectFromSearch(search: string): string | null {
  const value = new URLSearchParams(search).get(PLUGINS_PROJECT_PARAM);
  return value && value.trim() ? value : null;
}

/** The model tiers an agent runs on. */
export type ModelTierName = 'economy' | 'default' | 'reasoning';

/** What a navigation to Configuration asks it to do once, on arrival. */
export interface SettingsIntent {
  /** Unfold this agent's card and point at this tier's model picker (a model error). */
  modelTier?: { agentType: string; tier: ModelTierName };
}

/**
 * KT-1923 — Settings is five sub-pages, one address each under `/config`,
 * with language-neutral segments; a section is the hash
 * (`/config/agents#settings-usage`). `/config` alone opens the first one.
 */
export type SettingsSubPage = 'you' | 'agents' | 'work' | 'security' | 'system';

export const SETTINGS_SUB_PAGES: readonly SettingsSubPage[] = ['you', 'agents', 'work', 'security', 'system'];

export const DEFAULT_SETTINGS_SUB_PAGE: SettingsSubPage = 'you';

/** The route segment of a sub-page, for the route table. */
export const SETTINGS_SUB_PAGE_ROUTE = '/:settingsSubPage';

/** The address of a sub-page of Settings, optionally on one of its anchors. */
export function settingsSubPagePath(page: SettingsSubPage, anchor?: string | null): string {
  const path = `${PAGE_PATHS.settings}/${page}`;
  return anchor ? `${path}#${encodeURIComponent(anchor)}` : path;
}

/** The sub-page a `:settingsSubPage` route segment names, or null when it names none. */
export function settingsSubPageFromSegment(segment: string | undefined): SettingsSubPage | null {
  return SETTINGS_SUB_PAGES.find(page => page === segment) ?? null;
}

/**
 * A name the search finds in a section: the i18n key of a field's label, of a
 * group heading or of the card's own heading; with `also`, the keys of the
 * hint its label draws, whose words find it too (it is shown by its label).
 */
export type SettingsFieldDef = string | { label: string; also: readonly string[] };

/** A part of a section that stays folded until opened (the debug log viewer). */
export interface SettingsFoldDef {
  /** Its anchor, and the id its fold control keeps open. */
  id: string;
  /** The names drawn inside it, for the search. */
  fields: readonly SettingsFieldDef[];
}

/** One section of Settings: where it lives, what it is called, what it holds. */
export interface SettingsSectionDef {
  /** Its anchor, the id of its element (`settings-…`). */
  id: string;
  page: SettingsSubPage;
  /** The i18n key of its name, in the list, the section links and the search. */
  title: string;
  /** The names it draws (field labels, group and card headings), for the search. */
  fields: readonly SettingsFieldDef[];
  /** Folded until opened: its fold is its id. */
  folded?: boolean;
  /** Folded parts inside it. */
  folds?: readonly SettingsFoldDef[];
  /** The anchors inside it an address may name (a group, a field). */
  anchors?: readonly string[];
  /** The anchor prefixes of the rows it draws per item (`agent-config-<agent>`). */
  anchorPrefixes?: readonly string[];
  /** Shown only once an API plugin has a config (the API call log). */
  requiresConfiguredApi?: boolean;
}

/**
 * The sections of Settings, sub-page by sub-page, in their order: the single
 * source of the list, the section links, the redirects of the old anchors and
 * the search. No setting is named in storage by any of this.
 */
export const SETTINGS_SECTIONS: readonly SettingsSectionDef[] = [
  // Vous
  {
    id: 'settings-identity', page: 'you', title: 'settings.identity',
    fields: [
      'settings.identityProfileTitle', 'settings.pseudo', 'settings.avatarEmail', 'settings.bio',
      'settings.identityContextTitle', 'settings.identityNetworkTitle', 'settings.exposeProxyOrigin', 'settings.frontendOrigins',
      'settings.desktopPort',
    ],
  },
  {
    id: 'settings-appearance', page: 'you', title: 'config.preferences',
    fields: ['config.appearance', 'config.themeLabel', 'config.layoutDensity', 'config.menu', 'nav.projects', 'nav.discussions', 'nav.planning', 'nav.workflows', 'nav.pages', 'nav.library', 'nav.mcps', 'nav.config', 'config.languages', 'config.uiLanguage', 'config.outputLanguage'],
    anchors: ['settings-languages', 'settings-menu'],
  },
  { id: 'settings-voice', page: 'you', title: 'settings.voice', fields: ['settings.sttLabel', 'settings.ttsLabel'] },
  { id: 'settings-user-context', page: 'you', title: 'userContext.title', fields: ['userContext.newNameAria'] },
  // Agents et modèles
  {
    id: 'settings-agent-config', page: 'agents', title: 'config.agents',
    fields: [
      'config.maxAgents', 'settings.globalTimeout', 'settings.localGlobalTimeout', 'settings.stallTimeout',
      'config.agentDefaultsTitle', 'config.defaultTierLabel', 'config.defaultSummaryLabel', 'config.agentHandoffTitle',
      'config.agentFleetTitle', 'agents.concurrency', 'config.discoverKeys',
      'config.modeCliTitle', 'config.agentsToInstallTitle', 'config.externalApiTitle', 'config.extApi.addConnection',
    ],
    anchors: ['settings-agent-handoffs'],
    anchorPrefixes: ['agent-config-'],
  },
  {
    id: 'settings-local-models', page: 'agents', title: 'settings.sections.localModels',
    fields: ['agents.concurrency', 'agents.tools', 'ollama.decisionSlot', 'ollama.contextOverride'],
  },
  {
    id: 'settings-media', page: 'agents', title: 'settings.sections.media',
    fields: [
      'comfyui.title', 'comfyui.settings.endpoint', 'comfyui.settings.installDir', 'comfyui.settings.steps', 'comfyui.settings.cfg',
      'comfyui.settings.denoise', 'comfyui.settings.sampler', 'comfyui.settings.scheduler', 'comfyui.settings.localLimit', 'media.references.limit',
      'comfyui.workflows.title',
    ],
  },
  { id: 'settings-compression', page: 'agents', title: 'settings.sections.compression', fields: ['config.rtk.title'] },
  {
    id: 'settings-catalogue', page: 'agents', title: 'settings.sections.catalogue', folded: true,
    fields: [
      'modelCatalog.title', 'modelCatalog.target', 'modelCatalog.modelId', 'modelCatalog.displayName', 'modelCatalog.tier',
      'modelCatalog.reasoningModes',
    ],
  },
  {
    id: 'settings-usage', page: 'agents', title: 'settings.sections.usage', folded: true,
    fields: ['usage.title', 'usage.period', 'usage.filter.agent', 'usage.filter.model', 'telemetryCoverage.title'],
  },
  {
    id: 'settings-capabilities', page: 'agents', title: 'config.capabilities',
    fields: ['skills.title', 'profiles.title', 'directives.title', 'config.externalMcps'],
    anchors: ['settings-host-mcps'],
  },
  // Travail
  {
    id: 'settings-scan', page: 'work', title: 'config.scan',
    fields: ['config.scanDepth', 'config.scanPaths', 'config.defaultDocsDir', 'config.scanIgnore'],
  },
  {
    id: 'settings-workers', page: 'work', title: 'config.workers.title',
    fields: [
      'config.workers.reviewRounds', 'config.workers.backgroundPriority', 'config.workers.userConfig', 'config.workers.maxConcurrent', 'config.workers.buildSlots',
      'config.workers.validationCeiling', 'config.workers.heavyOutput', 'config.workers.bashDefault', 'config.workers.bashMax', 'config.workers.rateLimitWait', 'config.workers.ciPoll', 'config.workers.osJunk',
      'config.workers.managedRoots', 'config.workers.commitName', 'config.workers.commitEmail', 'laneWarm.seedAlignment', 'laneWarm.compilerEnv', 'laneWarm.command', 'laneWarm.timeout',
    ],
  },
  {
    id: 'settings-worktrees', page: 'work', title: 'settings.worktrees.title',
    fields: ['settings.worktrees.copy', 'settings.worktrees.adopt', 'settings.worktrees.confirm'],
  },
  {
    id: 'settings-sourcing', page: 'work', title: 'config.sourcing',
    fields: ['settings.sourcingTitle', 'settings.antiHalluc', 'settings.citationLines'], anchors: ['settings-sourcing-spec'],
  },
  {
    id: 'settings-continual-learning', page: 'work', title: 'config.learning',
    fields: ['settings.clTitle', 'settings.clToggleLabel', 'settings.clRiskTitle'],
  },
  {
    id: 'settings-artifacts', page: 'work', title: 'config.artifacts',
    fields: ['settings.embeds.originLabel'], anchors: ['settings-embed-origin'],
  },
  // Sécurité
  {
    id: 'settings-recovery', page: 'security', title: 'settings.recovery.title',
    fields: ['settings.recovery.setLabel', 'settings.recovery.replaceLabel'],
  },
  {
    id: 'settings-authenticator', page: 'security', title: 'trust.proof.nav',
    fields: ['trust.proof.step1', 'trust.proof.adminSecret', 'trust.proof.firstCode', 'trust.proof.actionCode', 'trust.validity.title'],
  },
  { id: 'settings-trust', page: 'security', title: 'trust.nav', fields: ['trust.section.title', 'trust.audit.title'] },
  {
    id: 'settings-server', page: 'security', title: 'config.server',
    fields: ['config.authToken', 'config.domain', 'config.timezone'],
  },
  { id: 'credentials', page: 'security', title: 'settings.credentials.title', fields: [
    'settings.credentials.authorityLabel', 'settings.credentials.newLabel', 'settings.credentials.newRole',
  ] },
  // Système
  {
    id: 'settings-database', page: 'system', title: 'config.database',
    fields: [
      'config.dbUsage.title',
      { label: 'config.executionVariableRetention', also: ['config.executionVariableRetentionHint'] },
      { label: 'config.runPayloadRetention', also: ['config.runPayloadRetentionHint'] },
      { label: 'config.runPayloadKeepLast', also: ['config.runPayloadScheduledHint'] },
      'config.runPayloadScheduledDays',
      { label: 'config.runStepOutputMax', also: ['config.runStepOutputMaxHint'] },
      { label: 'config.workflowRevisionsKept', also: ['config.workflowRevisionsKeptHint'] },
      'config.export', 'config.dbBackup', 'config.import',
    ],
    anchors: ['run-payload-retention'],
  },
  {
    id: 'settings-disk', page: 'system', title: 'settings.disk.title',
    fields: ['settings.disk.launchMin', 'settings.disk.idleHours', 'settings.disk.stalledDays', 'settings.library.file', 'settings.library.space', 'settings.library.pageFile', 'settings.library.page', 'settings.library.pageState', 'settings.library.free', 'settings.pageHistory.kept'],
  },
  {
    id: 'settings-api-audit', page: 'system', title: 'apiCallLogs.title', folded: true, requiresConfiguredApi: true,
    fields: ['apiCallLogs.filterSource', 'apiCallLogs.filterStatus', 'apiCallLogs.filterPlugin', 'apiCallLogs.autoRefresh'],
  },
  {
    id: 'settings-debug', page: 'system', title: 'settings.debugSection',
    fields: ['settings.debugMode', 'settings.discussionNotes', 'settings.discWeightTitle', 'settings.discWeightAmber', 'settings.discWeightRed'],
    folds: [{ id: 'settings-debug-logs', fields: ['settings.debugLogsTitle'] }],
  },
  { id: 'settings-general', page: 'system', title: 'config.general', fields: ['tour.replay', 'config.reset'] },
];

/** Anchors that named a section under another id before (`#artifacts`). */
const SETTINGS_ANCHOR_ALIASES: Readonly<Record<string, string>> = {
  artifacts: 'settings-artifacts',
};

/** The sections of one sub-page, in their order. */
export function settingsSectionsOf(page: SettingsSubPage): SettingsSectionDef[] {
  return SETTINGS_SECTIONS.filter(section => section.page === page);
}

/** The section an anchor of Settings lies in (the section itself, a group or a field of it), or null. */
export function settingsSectionOf(anchor: string | null | undefined): SettingsSectionDef | null {
  if (!anchor) return null;
  const id = SETTINGS_ANCHOR_ALIASES[anchor] ?? anchor;
  return SETTINGS_SECTIONS.find(section => section.id === id
    || section.anchors?.includes(id)
    || section.folds?.some(fold => fold.id === id)
    || section.anchorPrefixes?.some(prefix => id.startsWith(prefix) && id.length > prefix.length)) ?? null;
}

/** The fold an anchor opens when an address or a search hit lands on it, or null. */
export function settingsFoldOf(anchor: string | null | undefined): string | null {
  const section = settingsSectionOf(anchor);
  if (!section || !anchor) return null;
  const id = SETTINGS_ANCHOR_ALIASES[anchor] ?? anchor;
  const fold = section.folds?.find(candidate => candidate.id === id);
  if (fold) return fold.id;
  return section.folded ? section.id : null;
}

/**
 * Settings on one of its anchors (a section `settings-…`, or a field such as
 * `run-payload-retention`): the address of its sub-page, the anchor in the
 * hash. An anchor of no known section stays on `/config`, which opens the
 * first sub-page.
 */
export function settingsSectionPath(sectionId: string): string {
  const section = settingsSectionOf(sectionId);
  if (!section) return `${PAGE_PATHS.settings}#${encodeURIComponent(sectionId)}`;
  return settingsSubPagePath(section.page, SETTINGS_ANCHOR_ALIASES[sectionId] ?? sectionId);
}

/** The anchor a hash names (`#settings-usage` → `settings-usage`), or null for none or a malformed one. */
export function anchorOfHash(hash: string): string | null {
  try {
    return decodeURIComponent(hash.slice(1)) || null;
  } catch {
    return null;
  }
}

/**
 * Where a Settings address belongs, or null when it is already there
 * (KT-1923): `/config#settings-usage` and every other anchor of the single
 * page land on their sub-page (`/config/agents#settings-usage`), an anchor
 * asked on another sub-page's address moves to its own, and `/config`, an
 * unknown sub-page or an unknown anchor on `/config` open the first sub-page.
 * `segment` is the `:settingsSubPage` route segment, if any.
 */
export function settingsRedirectPath(pathname: string, hash: string, segment: string | undefined): string | null {
  const anchor = anchorOfHash(hash);
  if (anchor && settingsSectionOf(anchor)) {
    const canonical = settingsSectionPath(anchor);
    return `${pathname.replace(/\/+$/, '')}${hash}` === canonical ? null : canonical;
  }
  return settingsSubPageFromSegment(segment) ? null : settingsSubPagePath(DEFAULT_SETTINGS_SUB_PAGE);
}

/** The Configuration section of the sites Live Pages may embed content from. */
export const EMBED_SETTINGS_SEGMENT = '/artifacts';
export const EMBED_SETTINGS_PATH = `${PAGE_PATHS.settings}${EMBED_SETTINGS_SEGMENT}`;

/** That section, optionally with a site typed in: only typed, never added, the user confirms. */
export function embedSettingsPath(origin?: string | null): string {
  return origin ? `${EMBED_SETTINGS_PATH}?origin=${encodeURIComponent(origin)}` : EMBED_SETTINGS_PATH;
}

/**
 * KT-1987 — the design system, a sub-page of Configuration: the tokens at
 * `/config/design-system`, the components at `/config/design-system/components`.
 * An entry of its index is the anchor of its heading, in the hash.
 */
export type DesignSystemTab = 'tokens' | 'components';

export const DESIGN_SYSTEM_TABS: readonly DesignSystemTab[] = ['tokens', 'components'];

const DESIGN_SYSTEM_SEGMENT = '/design-system';
export const DESIGN_SYSTEM_PATH = `${PAGE_PATHS.settings}${DESIGN_SYSTEM_SEGMENT}`;
/** The route segment of the sub-page, for the route table. */
export const DESIGN_SYSTEM_ROUTE = `${DESIGN_SYSTEM_SEGMENT}/:designSystemTab?`;

/** The path segment of each tab but the first, which is the sub-page itself. */
const DESIGN_SYSTEM_TAB_SEGMENTS: Record<Exclude<DesignSystemTab, 'tokens'>, string> = {
  components: 'components',
};

/** Where the design system opens: a tab and, optionally, one entry of it. */
export interface DesignSystemLocation {
  tab?: DesignSystemTab;
  /** The id of an entry's heading (`ds-tokens`, `ds-text`, `ds-c-menu`…). */
  anchor?: string | null;
}

/** The address of the design system, on a tab and optionally one of its entries. */
export function designSystemPath({ tab = 'tokens', anchor }: DesignSystemLocation = {}): string {
  const path = tab === 'tokens' ? DESIGN_SYSTEM_PATH : `${DESIGN_SYSTEM_PATH}/${DESIGN_SYSTEM_TAB_SEGMENTS[tab]}`;
  return anchor ? `${path}#${encodeURIComponent(anchor)}` : path;
}

/** The tab a `:designSystemTab` route segment names, or null when it names none. */
export function designSystemTabFromSegment(segment: string | undefined): DesignSystemTab | null {
  if (!segment) return 'tokens';
  const tab = (Object.keys(DESIGN_SYSTEM_TAB_SEGMENTS) as Exclude<DesignSystemTab, 'tokens'>[])
    .find(candidate => DESIGN_SYSTEM_TAB_SEGMENTS[candidate] === segment);
  return tab ?? null;
}

/** The Configuration section that holds the link to the design system. */
export const SETTINGS_APPEARANCE_SECTION_ID = 'settings-appearance';

/** The anchor `/config#…` named the design system by, before it had its own page. */
export const DESIGN_SYSTEM_SECTION_ID = 'design-system';

/**
 * The tab of each anchor of the design system, first match wins: the
 * components part (`ds-components`) and each component entry (`ds-c-<id>`),
 * then the tokens part (`ds-tokens`) and each scale (`ds-<scale>`).
 */
const DESIGN_SYSTEM_ANCHOR_TABS: readonly (readonly [RegExp, DesignSystemTab])[] = [
  [/^ds-components$/, 'components'],
  [/^ds-c-[\w-]+$/, 'components'],
  [/^ds-[\w-]+$/, 'tokens'],
];

/** The tab an entry anchor of the design system belongs to, or null when it is not one. */
export function designSystemAnchorTab(anchor: string): DesignSystemTab | null {
  return DESIGN_SYSTEM_ANCHOR_TABS.find(([pattern]) => pattern.test(anchor))?.[1] ?? null;
}

/**
 * Where an old Configuration anchor of the design system lands now:
 * `/config#design-system` on the sub-page, `/config#ds-c-menu` on the
 * Components tab at the Menu entry, `/config#ds-text` on the Tokens tab at
 * that scale. Null for an anchor of Configuration itself.
 */
export function legacyDesignSystemLocation(anchor: string | null | undefined): DesignSystemLocation | null {
  if (!anchor) return null;
  if (anchor === DESIGN_SYSTEM_SECTION_ID) return { tab: 'tokens', anchor: null };
  const tab = designSystemAnchorTab(anchor);
  return tab ? { tab, anchor } : null;
}

/**
 * KT-1924 — skills, profiles and directives left Configuration for
 * Automation › « Consignes des agents »: their old anchors
 * (`/config/agents#settings-skills`…) land on the tab they name.
 */
const LEGACY_INSTRUCTION_ANCHORS = {
  'settings-skills': 'skills',
  'settings-profiles': 'profiles',
  'settings-directives': 'directives',
} as const satisfies Record<string, AutomationTab>;

/** The « Consignes des agents » tab an old Configuration anchor names, or null. */
export function legacyInstructionTab(anchor: string | null | undefined): 'skills' | 'profiles' | 'directives' | null {
  if (!anchor || !Object.hasOwn(LEGACY_INSTRUCTION_ANCHORS, anchor)) return null;
  return LEGACY_INSTRUCTION_ANCHORS[anchor as keyof typeof LEGACY_INSTRUCTION_ANCHORS];
}

/**
 * Why a page reports a selection. `change`: the reader's pick, a step Back
 * can undo. `restore`: the page's own adjustment — its first report, or
 * dropping a resource the loaded list does not know — which replaces the
 * current entry, so Back does not bounce between the two.
 */
export type SelectionReason = 'change' | 'restore';

/** The tabs of the Automation page. */
export type AutomationTab = 'workflows' | 'quickPrompts' | 'quickApis' | 'quickExecs' | 'skills' | 'profiles' | 'directives';

/** The workflow wizard: creating a new workflow, or editing the one open. */
export type AutomationEditor = 'create' | 'edit';

/**
 * What the Automation page shows: a tab, the resource open in it, for a
 * workflow the run to reveal, and whether the workflow wizard has the pane.
 */
export interface AutomationSelection {
  tab: AutomationTab;
  resourceId: string | null;
  runId?: string | null;
  editor?: AutomationEditor | null;
}

const NEW_WORKFLOW_SEGMENT = 'new';
const EDIT_WORKFLOW_SEGMENT = 'edit';
/** The route segments of the workflow wizard, for the route table. */
export const WORKFLOW_EDITOR_ROUTES = {
  create: `/${NEW_WORKFLOW_SEGMENT}`,
  edit: `/:workflowId/${EDIT_WORKFLOW_SEGMENT}`,
} as const;

/** What a navigation to Automation asks the page to do once, on arrival. */
/** KT-2202 — a repository bundle to open in the import drawer. */
export type BundleImportIntent = RepositoryBundleOrigin & { update_copy?: BundleCopyUpdate };

export interface AutomationIntent {
  /** Open the creation wizard with this preset, bound to this project. */
  preset?: { presetId: string; projectId: string };
  /** Scroll to the Quick Prompt the address names and flash it (just improved). */
  highlightQuickPrompt?: boolean;
  /** KT-2202 — open the import drawer on this repository bundle, to load it
   *  or, with `update_copy`, to rewrite the copy it was loaded as. */
  importBundle?: BundleImportIntent;
}

// The path segment of each tab but the first, which is the page itself.
const AUTOMATION_SEGMENTS: Record<Exclude<AutomationTab, 'workflows'>, string> = {
  quickPrompts: 'qp',
  quickApis: 'qa',
  quickExecs: 'qe',
  skills: 'skills',
  profiles: 'profiles',
  directives: 'directives',
};

/** The address of an Automation selection. */
export function automationPath({ tab, resourceId, runId, editor }: AutomationSelection): string {
  if (tab === 'workflows') {
    if (editor === 'create') return `${PAGE_PATHS.workflows}/${NEW_WORKFLOW_SEGMENT}`;
    if (!resourceId) return PAGE_PATHS.workflows;
    const path = `${PAGE_PATHS.workflows}/${encodeURIComponent(resourceId)}`;
    if (editor === 'edit') return `${path}/${EDIT_WORKFLOW_SEGMENT}`;
    return runId ? `${path}/runs/${encodeURIComponent(runId)}` : path;
  }
  const path = `${PAGE_PATHS.workflows}/${AUTOMATION_SEGMENTS[tab]}`;
  return resourceId ? `${path}/${encodeURIComponent(resourceId)}` : path;
}

/** The anchor of the wizard's shadow settings, on a workflow's edit address. */
export const SHADOW_SECTION_HASH = 'shadow';

/** The wizard of one workflow, opened on its shadow settings. */
export function workflowShadowSettingsPath(workflowId: string): string {
  return `${automationPath({ tab: 'workflows', resourceId: workflowId, editor: 'edit' })}#${SHADOW_SECTION_HASH}`;
}

/** The Automation page with the approval review open on one workflow (KT-2127). */
export const REVIEW_HASH_PREFIX = '#review=';
export function workflowReviewPath(workflowId: string): string {
  return `${PAGE_PATHS.workflows}${REVIEW_HASH_PREFIX}${encodeURIComponent(workflowId)}`;
}

/** The workflow a review address names, or null. */
export function reviewTargetFromHash(hash: string): string | null {
  return hash.startsWith(REVIEW_HASH_PREFIX) ? decodeURIComponent(hash.slice(REVIEW_HASH_PREFIX.length)) || null : null;
}

/** The address of one workflow, optionally with one of its runs revealed. */
export function workflowPath(workflowId: string, runId?: string | null): string {
  return automationPath({ tab: 'workflows', resourceId: workflowId, runId: runId ?? null });
}

/** The Automation tab a pathname under `/workflows` names. */
export function automationTabFromPath(pathname: string): AutomationTab {
  const segment = pathname.slice(PAGE_PATHS.workflows.length + 1).split('/')[0];
  const tab = (Object.keys(AUTOMATION_SEGMENTS) as Exclude<AutomationTab, 'workflows'>[])
    .find(candidate => AUTOMATION_SEGMENTS[candidate] === segment);
  return tab ?? 'workflows';
}

/** Whether a pathname under `/workflows` is the wizard, and which. */
export function automationEditorFromPath(pathname: string): AutomationEditor | null {
  const segments = pathname.slice(PAGE_PATHS.workflows.length + 1).replace(/\/+$/, '').split('/');
  if (segments.length === 1 && segments[0] === NEW_WORKFLOW_SEGMENT) return 'create';
  if (segments.length === 2 && segments[0] && segments[1] === EDIT_WORKFLOW_SEGMENT) return 'edit';
  return null;
}

export function sameAutomationSelection(a: AutomationSelection, b: AutomationSelection): boolean {
  return a.tab === b.tab && a.resourceId === b.resourceId && (a.runId ?? null) === (b.runId ?? null)
    && (a.editor ?? null) === (b.editor ?? null);
}

/** The query parameter naming the message to reveal inside a discussion. */
export const DISCUSSION_MESSAGE_PARAM = 'message';

/** The address of one discussion, optionally scrolled to one of its messages. */
export function discussionPath(discussionId: string, messageId?: string | null): string {
  const path = `${PAGE_PATHS.discussions}/${encodeURIComponent(discussionId)}`;
  return messageId ? `${path}?${DISCUSSION_MESSAGE_PARAM}=${encodeURIComponent(messageId)}` : path;
}

/** The query parameter naming the decision card to reveal inside a discussion. */
export const DISCUSSION_QUESTION_PARAM = 'question';

export interface DiscussionQuestionAddress { discussionId: string; key: string }

/** The address of a decision card: its latest round under this key. */
export function discussionQuestionPath(discussionId: string, key: string): string {
  return `${discussionPath(discussionId)}?${DISCUSSION_QUESTION_PARAM}=${encodeURIComponent(key)}`;
}

/** The card a link written in a message names, or null for any other link. */
export function questionAddressOf(href: string | undefined): DiscussionQuestionAddress | null {
  if (!href?.startsWith(`${PAGE_PATHS.discussions}/`)) return null;
  const url = new URL(href, 'http://kronn.invalid');
  const key = url.searchParams.get(DISCUSSION_QUESTION_PARAM);
  const segment = url.pathname.slice(PAGE_PATHS.discussions.length + 1);
  if (!key || !segment || segment.includes('/')) return null;
  try {
    return { discussionId: decodeURIComponent(segment), key };
  } catch {
    return null;
  }
}

/** The route segment of a comparison, for the route table. */
export const DISCUSSION_COMPARE_ROUTE = '/compare/:compareRunId';

/** The address of a comparison of discussions (a Compare batch or a free selection), by its run. */
export function discussionComparePath(runId: string): string {
  return `${PAGE_PATHS.discussions}/compare/${encodeURIComponent(runId)}`;
}

/**
 * What a navigation to Discussions asks the page to do once, on arrival.
 * It travels as history state, so a reload or a Back never replays it.
 */
export interface DiscussionsIntent {
  /** Run the agent on the discussion the address names. */
  autoRun?: boolean;
  /** Expand this batch group in the sidebar, as a batch or a comparison. */
  focusBatch?: { id: string; mode: 'batch' | 'compare' };
  /** Open the Git panel of the discussion the address names, on this workspace. */
  gitWorkspaceId?: string;
  /** Open the Plan panel of the discussion the address names, on this task and its execution card. */
  planTaskId?: string;
}

/** The address the app opens on: `/` or the default page itself, not one of its items. */
export function isLandingPath(pathname: string): boolean {
  const normalized = pathname.length > 1 ? pathname.replace(/\/+$/, '') : pathname;
  return normalized === '/' || normalized === PAGE_PATHS[DEFAULT_PAGE];
}

/**
 * The page a pathname belongs to, or `null` when it is not a dashboard
 * address. A page owns its whole subtree (`/projects/abc` is `projects`), but
 * not its look-alikes (`/projectsfoo` is nothing).
 */
export function pathToPage(pathname: string): DashboardPage | null {
  const normalized = pathname.length > 1 ? pathname.replace(/\/+$/, '') : pathname;
  for (const [page, path] of PAGE_BY_PATH) {
    if (normalized === path || normalized.startsWith(`${path}/`)) return page;
  }
  return null;
}

/**
 * Views that stand alone, outside the dashboard shell: a Live Page in its own
 * tab, and the mosaics. `page` takes a `/:pageId` segment; the mosaics carry
 * their members and layout in the query string.
 */
const STANDALONE_ROOT = '/standalone';

export const STANDALONE_PATHS = {
  page: `${STANDALONE_ROOT}/pages`,
  pagesMosaic: `${STANDALONE_ROOT}/pages/mosaic`,
  discussionsMosaic: `${STANDALONE_ROOT}/discussions/mosaic`,
} as const;

export function standalonePagePath(pageId: string): string {
  return `${STANDALONE_PATHS.page}/${encodeURIComponent(pageId)}`;
}

/** Whether a pathname is a whole-window view, outside the dashboard shell. */
export function isStandalonePath(pathname: string): boolean {
  return pathname === STANDALONE_ROOT || pathname.startsWith(`${STANDALONE_ROOT}/`);
}

/** Whether a pathname is an address of this app, dashboard or standalone. */
export function isAppPath(pathname: string): boolean {
  return pathname === '/' || pathToPage(pathname) !== null || isStandalonePath(pathname);
}
