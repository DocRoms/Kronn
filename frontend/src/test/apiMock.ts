// Shared API mock factory for frontend tests.
//
// Motivation: before this helper, each test file redeclared its own
// `vi.mock('../../lib/api', () => ({ ... }))` listing only the slices it
// needed. When a shared code path (e.g. I18nContext importing
// `config.getUiLanguage`) gained a new dependency, every indirect test
// broke because none of the inline mocks exposed the new method.
//
// Usage:
//   import { vi } from 'vitest';
//   import { buildApiMock } from '../../test/apiMock';
//
//   vi.mock('../../lib/api', () => buildApiMock({
//     // Override only what your test asserts on:
//     discussions: { list: vi.fn().mockResolvedValue([myDisc]) },
//   }));
//
// Every method returns a sensible empty-shape value so components render
// in their "no data" state without NPE / type errors.
//
// NOTE: the full list of namespaces is validated by the completeness test
// in `apiMock.complete.test.ts` — when you add a new namespace to
// `lib/api.ts`, that test will fail until the default mock covers it.

import { vi } from 'vitest';
import type { RtkVersionInfo } from '../types/generated';

type AnyFn = (...args: unknown[]) => unknown;
type PartialDeep<T> = { [K in keyof T]?: T[K] extends object ? PartialDeep<T[K]> : T[K] };

const resolve = <T>(value: T) => vi.fn().mockResolvedValue(value);

/** All top-level namespaces exposed by `lib/api.ts`. Kept in sync by the
 *  completeness test. */
export const API_NAMESPACES = [
  'activity',
  'setup',
  'media',
  'config',
  'contacts',
  'projects',
  'agents',
  'mcps',
  'discussions',
  'assistantConversations',
  'discussionActions',
  'planning',
  'workflows',
  'pages',
  'quickPrompts',
  'quickApis',
  'quickExecs',
  'executionVariables',
  'skills',
  'profiles',
  'directives',
  'stats',
  'ollama',
  'comfyui',
  'mediaWorkflows',
  'nvidia',
  'externalApi',
  'exportsApi',
  'debugApi',
  'themes',
  'docs',
  'autoTriggersApi',
  'rtk',
  'usage',
  'userContext',
  'version',
  'apiCallLogs',
  'orchestration',
  'learnings',
  'publicationCredentials',
  'health',
  // KT-190 — joined-CLI token telemetry coverage.
  'telemetry',
  // KT-243 — shared RunStatusCard/SharedRun read model.
  'runsApi',
  'assets',
  'diskApi',
  'modelCatalogApi',
  'trust',
  // KT-2103 — per-agent access exceptions (hand-written client block).
  'trustAgents',
] as const;

/** Flat top-level helpers (non-namespace exports). */
export const API_TOP_LEVEL_FNS = [
  'setAuthToken',
  'getAuthToken',
  'authHeaders',
  'setApiBase',
  'getApiBase',
  'fetchHealth',
  'measuredRatio',
  'isTrustRoute',
] as const;

interface DefaultMock {
  setAuthToken: AnyFn;
  getAuthToken: AnyFn;
  authHeaders: AnyFn;
  setApiBase: AnyFn;
  getApiBase: AnyFn;
  fetchHealth: AnyFn;
  health: Record<string, AnyFn>;
  activity: Record<string, AnyFn>;
  setup: Record<string, AnyFn>;
  config: Record<string, AnyFn>;
  contacts: Record<string, AnyFn>;
  projects: Record<string, AnyFn>;
  agents: Record<string, AnyFn>;
  mcps: Record<string, AnyFn>;
  discussions: Record<string, AnyFn>;
  assistantConversations: Record<string, AnyFn>;
  discussionActions: Record<string, AnyFn>;
  planning: Record<string, AnyFn>;
  workflows: Record<string, AnyFn>;
  pages: Record<string, AnyFn>;
  quickPrompts: Record<string, AnyFn>;
  quickApis: Record<string, AnyFn>;
  quickExecs: Record<string, AnyFn>;
  executionVariables: Record<string, AnyFn>;
  skills: Record<string, AnyFn>;
  profiles: Record<string, AnyFn>;
  directives: Record<string, AnyFn>;
  stats: Record<string, AnyFn>;
  ollama: Record<string, AnyFn>;
  comfyui: Record<string, AnyFn>;
  mediaWorkflows: Record<string, AnyFn>;
  nvidia: Record<string, AnyFn>;
  externalApi: Record<string, AnyFn>;
  exportsApi: Record<string, AnyFn>;
  media: Record<string, AnyFn>;
  debugApi: Record<string, AnyFn>;
  themes: Record<string, AnyFn>;
  docs: Record<string, AnyFn>;
  autoTriggersApi: Record<string, AnyFn>;
  rtk: Record<string, AnyFn>;
  usage: Record<string, AnyFn>;
  userContext: Record<string, AnyFn>;
  version: Record<string, AnyFn>;
  apiCallLogs: Record<string, AnyFn>;
  orchestration: Record<string, AnyFn>;
  learnings: Record<string, AnyFn>;
  publicationCredentials: Record<string, AnyFn>;
  telemetry: Record<string, AnyFn>;
  runsApi: Record<string, AnyFn>;
  assets: Record<string, AnyFn>;
  diskApi: Record<string, AnyFn>;
  modelCatalogApi: Record<string, AnyFn>;
  trust: Record<string, AnyFn>;
  trustAgents: Record<string, AnyFn>;
  measuredRatio: AnyFn;
  isTrustRoute: AnyFn;
}

/**
 * Build a default export-shape matching `lib/api.ts`. Every method is a
 * `vi.fn()` returning the empty/neutral value for its shape (empty arrays,
 * null strings, zero numbers). `overrides` is shallow-merged so callers
 * only need to specify what their test asserts on.
 */
export function buildApiMock(overrides: PartialDeep<DefaultMock> = {}): DefaultMock {
  const base: DefaultMock = {
    setAuthToken: vi.fn(),
    getAuthToken: vi.fn().mockReturnValue(null),
    authHeaders: vi.fn().mockReturnValue({}),
    setApiBase: vi.fn(),
    getApiBase: vi.fn().mockReturnValue(''),
    fetchHealth: vi.fn().mockResolvedValue({ ok: true }),

    health: {
      get: resolve({ ok: true, version: '0.0.0', host_os: 'linux', in_docker: false }),
    },

    activity: {
      resumeWorker: resolve(true),
      overview: resolve({ rows: [], stall_after_secs: 900, generated_at: '2026-01-01T00:00:00Z', unavailable_sources: [] }),
    },

    setup: {
      getStatus: resolve({ is_first_run: false, current_step: 'done', agents_detected: [], repos_detected: [], scan_paths_set: true }),
    },

    config: {
      getTokens: resolve({ keys: [], active: {} }),
      saveApiKey: resolve({}),
      deleteApiKey: resolve(undefined),
      getLanguage: resolve('fr'),
      saveLanguage: resolve(undefined),
      getUiLanguage: resolve('fr'),
      saveUiLanguage: resolve(undefined),
      getSttModel: resolve(null),
      saveSttModel: resolve(undefined),
      getTtsVoices: resolve({}),
      saveTtsVoice: resolve(undefined),
      getScanPaths: resolve([]),
      getScanIgnore: resolve([]),
      getScanDepth: resolve(2),
      getDefaultDocsDir: resolve(null),
      getFirstBuildEnvSecs: resolve(null),
      saveDefaultDocsDir: resolve(null),
      getWorkers: resolve({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, bash_default_timeout_min: 15, bash_max_timeout_min: 60, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] }),
      saveWorkers: resolve({ default_max_review_rounds: 5, review_rounds_unlimited: false, max_concurrent_task_workers: 2, background_priority: true, agents_read_user_config: true, heavy_output_kb: 256, bash_default_timeout_min: 15, bash_max_timeout_min: 60, os_junk_patterns: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '._*'], managed_worktree_roots: [] }),
      getAgentAccess: resolve({ agents: {} }),
      getAgentAccessEffective: resolve([]),
      getAgentFallback: resolve({ chains: [], cooldowns: [], media: [] }),
      setAgentFallback: resolve({ chains: [], cooldowns: [], media: [] }),
      setConnectionFallback: resolve({ chains: [], cooldowns: [], media: [] }),
      getModelTiers: resolve({ tiers: {} }),
      getGlobalContext: resolve(''),
      saveGlobalContext: resolve(undefined),
      getGlobalContextMode: resolve('always'),
      saveGlobalContextMode: resolve(undefined),
      getServerConfig: resolve({ pseudo: null, avatar_email: null, host: 'localhost', port: 3140, default_model_tier: 'default', default_summary_strategy: 'Off', citation_line_numbers: false, agent_handoffs_enabled: false, agent_handoff_paid_limit: 1, agent_handoff_paid_unlimited: false, agent_handoff_blocked_agents: [], execution_variable_retention_days: 30, lane_seeds_copy_enabled: true, lane_seeds_adopt_suggested: false, lane_seeds_strong_confirm: true, strong_code_valid_secs: 0, timezone: null, timezone_effective: 'UTC', timezone_detected: 'UTC' }),
      setServerConfig: resolve(undefined),
      getNetworkExposure: resolve({ exposed: false, restart_required: false, in_docker: false, kronn_bind: null, port: 3140, reachable_ips: [], auth_token_set: false, tls_terminated_by_proxy: false, tls_declared_by_env: false, public_origin: null, plain_http_blocked: false }),
      setNetworkExposure: resolve({ exposed: false, restart_required: false, in_docker: false, kronn_bind: null, port: 3140, reachable_ips: [], auth_token_set: false, tls_terminated_by_proxy: false, tls_declared_by_env: false, public_origin: null, plain_http_blocked: false }),
      getRecoveryStatus: resolve({ configured: false, matches_key: false, key_locked: false, key_copies_kept: true, config_holds_key: false, clear_credentials: [], set_aside_files: [] }),
      deleteSetAsideFile: resolve(undefined),
      reencryptImported: resolve({ rewritten: 0, already_current: 0, untouched: 0 }),
      setRecovery: resolve({ recovery_code: 'KRECOV1.mock.mock' }),
      restoreRecovery: resolve(undefined),
      dbBackup: resolve({ backup_path: '/tmp/test-backup.db', size_bytes: 0, taken_at: '2026-05-09T00:00:00Z' }),
      getContinualLearningEnabled: resolve(false),
      saveContinualLearningEnabled: resolve(undefined),
    },

    contacts: {
      list: resolve([]),
      add: resolve({ contact: null, error: null }),
      delete: resolve(undefined),
      formerRooms: resolve([]),
      giveBack: resolve([]),
      networkInfo: resolve({ tailscale_ip: null, advertised_host: null, port: 3140, detected_ips: [] }),
      gravatar: resolve(null),
    },

    projects: {
      list: resolve([]),
      get: resolve(null),
      gitBranches: resolve({ current_branch: 'main', default_branch: 'main', branches: [] }),
      agentFiles: resolve({ policy: 'repo' }),
      setAgentFiles: resolve({ policy: 'repo' }),
  validationsAccess: resolve({ access: 'sandbox', trust_docker: false }),
  setValidationsAccess: resolve({ access: 'sandbox', trust_docker: false }),
  setValidationsTrustDocker: resolve({ access: 'sandbox', trust_docker: false }),
      commitPolicy: resolve({
        settings: { signoff: 'auto' },
        detected: { name: 'Dev', email: 'dev@corp.example', identity_source: 'repository', signoff: false, signoff_source: 'default' },
        effective: { name: 'Dev', email: 'dev@corp.example', identity_source: 'repository', signoff: false, signoff_source: 'default' },
        global_identity: false,
      }),
      workspace: resolve(null),
      setWorkspace: resolve(true),
      laneWarmRustRoots: resolve([]),
      laneSeeds: resolve({ seeds: [], source: 'none', copy_enabled: true, adopt_suggested: false, adopted_seeds: [], needs_confirmation: [], secret_findings: [], profile_file_written: false }),
      setLaneSeeds: resolve({ seeds: [], source: 'project', needs_confirmation: [], secret_findings: [], profile_file_written: false }),
      laneSeedCandidates: resolve([]),
      docsLocation: resolve({ override_dir: null, default_dir: null, effective_dir: 'docs', source: 'detected', refused: null }),
      setDocsLocation: resolve({ override_dir: null, default_dir: null, effective_dir: 'docs', source: 'detected', refused: null }),
      scan: resolve([]),
      newFolder: resolve(null),
      hideScanned: resolve(undefined),
      create: resolve({}),
      addFolder: resolve({}),
      update: resolve({}),
      delete: resolve(undefined),
      repositoryResources: resolve({
        kronn_exists: false,
        settings: { base_folder: 'kronn', publish_on_save: false },
        skill_roots: [],
        skills_present: [],
        skills_available: [],
        resources: [],
      }),
      usedSkills: resolve([]),
      linkedReposCandidates: resolve([]),
      linkedReposDocs: resolve([]),
      setLinkedRepos: resolve(true),
      dockerStatus: resolve({
        compose_present: false,
        compose_file: null,
        docker_available: false,
        daemon_available: false,
        services: [],
        checked_at: '2026-01-01T00:00:00Z',
        error: null,
      }),
      dockerAction: resolve({
        compose_present: false,
        compose_file: null,
        docker_available: false,
        daemon_available: false,
        services: [],
        checked_at: '2026-01-01T00:00:00Z',
        error: null,
      }),
      installTemplate: resolve({}),
      templateMergePlan: resolve(null),
      templateMergeStart: resolve(null),
      templateMergeAccept: resolve(null),
      templateMergeDiscard: resolve(undefined),
      templateReinstallPlan: resolve(null),
      templateReinstall: resolve(null),
      auditInfo: resolve({ files: [], todos: [] }),
      contextAudit: resolve({
        project_id: '',
        audit: { files: [], per_agent: [], proposal: [], findings: [], no_convention_found: true },
        rendered: '',
        drift: null,
      }),
      acceptContextBaseline: resolve({
        project_id: '',
        audit: { files: [], per_agent: [], proposal: [], findings: [], no_convention_found: true },
        rendered: '',
        drift: {
          grown: [], new_files: [], newly_broken_routes: [], unused_files: [], paid_agent_growth: [],
        },
      }),
      auditEvidence: resolve({
        project_id: '', status: 'NoTemplate', kind: 'no_documentation',
        state_file: 'docs/.kronn.json', runtime_workspace: '.kronn/',
        audit_runs: 0, interrupted_runs: 0, interruption_rate_percent: 0,
        resumable_after_step: null, state_in_history: null,
      }),
      attestDocumentation: resolve({
        project_id: '', status: 'Audited', kind: 'human_attestation',
        state_file: 'docs/.kronn.json', runtime_workspace: '.kronn/',
        audit_runs: 0, interrupted_runs: 0, interruption_rate_percent: 0,
        resumable_after_step: null, state_in_history: null,
      }),
      validateAudit: resolve('NoTemplate'),
      // KT-1122 — null = verdict unknown: banners offer nothing until a test sets one.
      validationState: resolve(null),
      cancelAudit: resolve('NoTemplate'),
      acceptAuditStep: resolve({ step: 1, accepted_by: 'operator', accepted_at: '2026-10-11T00:00:00Z', remaining_failed: [] }),
      auditRunsCleanup: resolve(0),
      checkDrift: resolve({ stale_steps: [], checksums_outdated: false }),
      acknowledgeDrift: resolve({ audit_date: null, stale_sections: [], fresh_sections: [], total_sections: 0, sources_state: 'unknown', broken_citations: 0 }),
      // Code view: source browsing.
      listSourceFiles: resolve({ entries: [], truncated: false }),
      readSourceFile: resolve({ path: '', content: '' }),
      searchSourceFiles: resolve([]),
      getSourceExclusions: resolve([]),
      setSourceExclusions: resolve([]),
      gitBlame: resolve({ path: '', lines: [] }),
      gitCommitDetail: resolve(null),
      getBriefing: resolve(null),
      savedBriefing: resolve(null),
      startBriefing: resolve({ discussion_id: '' }),
      saveBriefing: resolve({}),
      crossAuditEstimate: resolve({ agents: 2, cross_checked_steps: ['docs/inconsistencies-security.md'], low_factor: 2, high_factor: 4, max_cross_checked: 30, estimated: true }),
      briefingDocs: resolve([]),
      checkBriefingDoc: resolve({ path: '', kind: 'docs', is_dir: true, last_commit: null }),
      briefingDefaults: resolve({ docs_dir: 'docs', docs_dir_source: 'default', folder_exists: false, folder: { kind: 'missing' } }),
      convertTdTasks: resolve({ created: 0, already_linked: 0, skipped: 0, themes: [], items: [] }),
      auditTds: resolve({
        items: [], counts: { pending: 0, confirmed: 0, accepted_decision: 0, deferred: 0, rejected: 0 },
        by_severity: [], gate: { blocking_total: 0, blocking_settled: 0, met: false, open_disputes: 0 },
        validated: false, audit_date: null, validation_discussion_id: null, dispute_discussion_id: null,
      }),
      decideTds: resolve({ results: [], gate: { blocking_total: 0, blocking_settled: 0, met: false, open_disputes: 0 } }),
      createTdTask: resolve({ created: 0, already_linked: 0, skipped: 0, themes: [], items: [] }),
      tdTalk: resolve({ validation_discussion_id: null, discussion_id: null, messages: [] }),
      startTdTalk: resolve({ discussion_id: 'td-disc', created: true }),
      listAiFiles: resolve([]),
      readAiFile: resolve({ path: '', content: '' }),
      searchAiFiles: resolve([]),
      githubConnection: resolve({
        project_id: '', mode: 'not_connected', state: 'not_connected', machine_token_available: false,
        machine_token_source: null, on_github: false, scope: null, connected_on_upgrade: false, updated_at: null,
      }),
      setGithubConnection: resolve(null),
      refreshGithubScope: resolve(null),
      gitStatus: resolve({
        branch: 'main',
        default_branch: 'main',
        is_default_branch: true,
        files: [],
        committed_files: [],
        ahead: 0,
        behind: 0,
        has_upstream: false,
        upstream: null,
        provider: 'unknown',
        remote_url: null,
        pull_requests_url: null,
        last_tag: null,
        pr_url: null,
        languages: [],
        languages_checked_at: null,
        languages_cached: false,
      }),
      dependencyUpdates: resolve({
        managers: [],
        total_outdated: 0,
        total_major: 0,
        checked_at: '2026-07-24T00:00:00Z',
        cached: false,
      }),
      createPr: resolve({ url: '' }),
      bootstrap: resolve({}),
      migrateDocs: resolve({ status: 'NotApplicable' }),
      remapPath: resolve(undefined),
      cloneAndRemap: resolve({ project_id: '', new_path: '' }),
      antiHalluStatus: resolve({ present: false, file_exists: false }),
      injectAntiHallu: resolve({ status: 'ok', result: 'noop' }),
      syncRedirectors: resolve({ status: 'ok', created: [], already_present: [], failed: [] }),
      partialAudit: resolve({}),
      exportZip: resolve(new Blob()),
      importZip: resolve({ imported: 0 }),
      // 0.8.3 — ProjectCard polls this at mount to detect if an audit
      // is running on the project (independent of localStorage
      // checkpoint). Default `null` = no audit; tests override per-case
      // to simulate "audit running on this project".
      auditStatus: resolve(null),
      // 0.8.3 (#311) — ProjectCard polls this at mount. Default `null`
      // = no resumable interrupted run, so the button stays "Lancer".
      // Tests can override per-case to simulate an interrupted audit.
      auditResumable: resolve(null),
      // Default: no audit run yet.
      auditLatest: resolve({ latest: null, latest_completed: null, steps_to_redo: [], lease_orphaned: false }),
      // 0.8.4 (#298) — recap chip strip. Default empty history; tests
      // override to seed the chip list.
      auditHistory: resolve([]),
      auditTimeline: resolve({
        runs: [], steps: [], recorded_audits: [], recorded_validated_at: null,
        latest_validation: null, lease_orphaned: false,
      }),
      restoreAuditState: resolve({
        project_id: '', status: 'Audited', kind: 'kronn_audit',
        state_file: 'docs/.kronn.json', runtime_workspace: '.kronn/',
        audit_runs: 0, interrupted_runs: 0, interruption_rate_percent: 0,
        resumable_after_step: null, state_in_history: null,
      }),
      auditRunSteps: resolve([]),
      auditRunCost: resolve(null),
    auditSteps: resolve([]),
      // 0.8.4 (#294) — cross-agent memory bindings. Default "no
      // imported discs" so sidebar tests that don't care about the
      // badge see it stay hidden.
      discSources: resolve([]),
      // KT-74 — same default for portable-import provenance: no import, no badge.
      discImports: resolve([]),
      discSourceDetail: resolve({ current: null, history: [] }),
      auditStatusAll: resolve([]),
      fullAuditStream: vi.fn(),
      partialAuditStream: vi.fn(),
      // KT-1168 — « Revalider l'audit »: nothing to do by default.
      revalidationPlan: resolve({ sources_state: 'unknown', sections: [], agent_steps: [], reanchor_count: 0, human_count: 0, unanchored: [], unanchored_docs: [], relevance: { sections: 0, anchors_intact: 0, outdated: 0, no_longer_relevant: 0, unanchored: 0, untouched_stale: 0, missing_references: 0, prose_missing: 0, anchored_intact_pct: null } }),
      revalidateAuditStream: vi.fn(),
      acknowledgeCitations: resolve({}),
      // KT-1079 — nothing to reconfirm by default.
      docProvenance: resolve({ docs: [], to_reconfirm: 0, outside_kronn: [] }),
      confirmDocProvenance: resolve({ docs: [], to_reconfirm: 0, outside_kronn: [] }),
      validateCurrentDocs: resolve({ validated: true, broken: [], reanchored: 0, docs: 0 }),
    },

    agents: {
      detect: resolve([]),
      listAll: resolve([]),
      versionCheck: resolve([]),
      reachability: resolve([]),
    },

    mcps: {
      overview: resolve({ servers: [], configs: [], customized_contexts: [], incompatibilities: [] }),
      projectEnvironmentNames: resolve([]),
      registry: resolve([]),
      missingRuntimes: resolve([]),
      listCatalog: resolve([]),
      listConfigs: resolve([]),
      previewBundle: resolve({
        plugins: [],
        value_count: 0,
        sensitive_value_count: 0,
        confirmation_phrase: 'EXPORTER LES SECRETS',
        minimum_passphrase_length: 12,
      }),
      exportBundle: resolve({
        filename: 'plugins.kronn-plugins.json',
        blob: new Blob([], { type: 'application/json' }),
      }),
      importBundle: resolve({
        bundle_id: '',
        already_imported: false,
        imported_config_ids: [],
        skipped_plugins: 0,
        includes_values: false,
        warnings: [],
        conflicts: [],
      }),
      createConfig: resolve({}),
      updateConfig: resolve({}),
      updateCustomSpec: resolve({ server: {}, orphan_env_keys: [] }),
      cleanupOrphanEnv: resolve({ configs_updated: 0, total_keys_removed: 0 }),
      importPluginFile: resolve({}),
      deleteConfig: resolve(undefined),
      link: resolve(undefined),
      unlink: resolve(undefined),
      listContexts: resolve([]),
      getContext: resolve({ slug: '', content: '' }),
      updateContext: resolve(undefined),
    },

    discussions: {
      list: resolve([]),
      get: resolve(null),
      // KT-2103 — the room's access section and header chip read it.
      scope: resolve(null),
      revisions: resolve([]),
      create: resolve({}),
      updateHtml: resolve({}),
      split: resolve({ seen: '', html_before: 0, html_after: 0, files: [], datasets: [] }),
      delete: resolve(undefined),
      update: resolve(undefined),
      nativeAgentMode: resolve({ disabled: false }),
      agentHandoffMode: resolve({ global_enabled: false, disabled: false, unlimited_override: false, effective_enabled: false, paid_limit: 1 }),
      executionVariableRetention: resolve({ global_days: 30, override_days: null, effective_days: 30 }),
      fallback: resolve({}),
      setFallback: resolve({}),
      workspaces: resolve([]),
      archive: resolve(undefined),
      unarchive: resolve(undefined),
      stop: resolve({ cancelled: false }),
      stopDispatch: resolve({
        cancelled: false,
        dispatch_id: '',
        still_awaiting: false,
      }),
      dismissPartial: resolve({ recovered: false }),
      createPr: resolve({ url: '' }),
      listContextFiles: resolve([]),
      deleteContextFile: resolve(undefined),
      uploadContextFile: resolve({}),
      retryAgentDispatch: resolve({
        dispatch_id: '', trigger_message_id: '', agent_type: 'ClaudeCode', duplicate: false,
      }),
      exportDiscussion: resolve({
        filename: 'discussion.kronn-discussion.json',
        blob: new Blob([], { type: 'application/json' }),
      }),
      importDiscussion: resolve({
        discussion_id: '',
        source_discussion_id: '',
        already_imported: false,
        imported_messages: 0,
        imported_attachments: 0,
        imported_revision_events: 0,
        imported_tasks: 0,
        imported_task_events: 0,
        warnings: [],
        conflicts: [],
      }),
      sendMessageStream: vi.fn(),
      runAgent: vi.fn(),
    },

    planning: {
      list: resolve({ items: [], next_cursor: null, total: 0, project_totals: {}, unassigned_total: 0 }),
      get: resolve(null),
      create: resolve({}),
      update: resolve({}),
      linkDiscussion: resolve({
        discussion_id: '',
        primary_objective: null,
        active: [],
        later: [],
        completed_active: 0,
        total_active: 0,
        stats: { ready: 0, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
      }),
      addBlocker: resolve({}),
      assign: resolve({}),
      unassign: resolve({}),
      discussionPlan: resolve({
        discussion_id: '',
        primary_objective: null,
        active: [],
        later: [],
        completed_active: 0,
        total_active: 0,
        stats: { ready: 0, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
      }),
      changes: resolve([]),
    },

    exportsApi: {
      preview: resolve({ choices: [], opened: [], not_listed: 0, kept: [], approval: '', enrolled: false, filename: 'export.json', content: '{}', data: [] }),
      acceptFormats: resolve(0),
      kept: resolve({ filename: 'export.json', blob: new Blob([]) }),
    },

    workflows: {
      runGateChoices: resolve([]),
      promoteShadow: resolve({}),
      stepShadows: resolve([]),
      makeStepArtifact: resolve({ page_id: 'page-made', created: true }),
      stepArtifactMosaic: resolve({ page_ids: [], created: 0 }),
      stepArtifactCount: resolve({ count: 0 }),
      list: resolve([]),
      get: resolve(null),
      unsafeSteps: resolve([]),
      safetyCheck: resolve([]),
      cronPreview: resolve({ timezone: 'UTC', inherited: true, next: [] }),
      execLineCheck: resolve({ unmodelled_program: null, covered: [] }),
      execScriptStatus: resolve([]),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(undefined),
      trigger: resolve({}),
      triggerStream: vi.fn(),
      listRuns: resolve([]),
      countRuns: resolve(0),
      getRun: resolve(null),
      deleteRun: resolve(undefined),
      deleteAllRuns: resolve(undefined),
      createTestWorktree: resolve({ worktree_path: '/test', branch_name: 'branch', head_sha: 'abc' }),
      deleteTestWorktree: resolve(undefined),
      changes: resolve({ workflow_id: '', revision: '', resources: [], reenable: [], scheduled: false }),
      reenableReviewed: resolve([]),
      cancelRun: resolve({ run_cancelled: false, child_discs_cancelled: 0 }),
      resumeRun: resolve({ run_id: '', new_status: 'Running' }),
      activeRuns: resolve([]),
      quotaAgentRequirements: resolve({
        current: 'ClaudeCode', requires_room: false, requires_claude: false, requires_tools: false, requires_http: false,
      }),
      switchQuotaAgent: resolve({ run_id: '', step_name: '', agent: 'ClaudeCode' }),
      testBatchStep: resolve({ eligible_items: [], sample_rendered_prompts: [], warnings: [] }),
      suggestions: resolve([]),
      listBatchRunSummaries: resolve([]),
      deleteBatchRun: resolve(undefined),
      testApiCall: resolve({ success: true, duration_ms: 0, envelope: null, error: null }),
      testCollectApiData: resolve({ success: true, duration_ms: 0, envelope: null, error: null }),
      previewTransformData: resolve({ value: null, error: null }),
      testStepStream: vi.fn(),
    },

    pages: {
      resources: resolve([]),
      history: resolve({ revisions: 1, bytes: 10, kept: null, default_kept: 0, removable: { revisions: 0, bytes: 0, before: 0 } }),
      allHistory: resolve({ pages: 2, revisions: 7, bytes: 1000, kept: 0, removable_pages: 0, removable: { revisions: 0, bytes: 0, before: 0, seen: '' } }),
      runFolders: resolve([]),
      defaultTodo: resolve(null),
      deleteRunFolder: resolve({ count: 0 }),
      capability: resolve({ activated: false, activated_at: null }),
      list: resolve([]),
      get: resolve(null),
      workflows: resolve([]),
      create: resolve({}),
      update: resolve({}),
      updateHtml: resolve({}),
      split: resolve({ seen: '', html_before: 0, html_after: 0, files: [], datasets: [] }),
      publish: resolve({}),
    },

    quickPrompts: {
      list: resolve([]),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(undefined),
      // 0.8.5 — empty defaults for the version history + metrics drawer.
      history: resolve([]),
      metrics: resolve([]),
      deleteVersion: resolve(true),
    },

    quickApis: {
      list: resolve([]),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(undefined),
      runQa: resolve({ success: true, duration_ms: 0, envelope: null, error: null }),
      exportQa: vi.fn(),
      importQa: resolve({}),
    },

    quickExecs: {
      list: resolve([]),
      pendingApprovals: resolve([]),
      activate: resolve({}),
      refuseActivation: resolve(true),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(undefined),
      run: resolve({ success: true, duration_ms: 0, data: null, stdout: '', stderr: '', error: null }),
      export: vi.fn(),
      import: resolve({}),
    },

    executionVariables: {
      preview: resolve({ run_kind: 'preview', run_id: 'preview-run', metadata: { id: 'preview-snapshot', resolved_at: '2026-01-01T00:00:00Z', expires_at: '2026-01-01T00:10:00Z', purged: false, provenance: [] } }),
      metadata: resolve({
        run_kind: 'quick_prompt',
        run_id: '',
        resolved_at: null,
        snapshot_id: null,
        retention_expires_at: null,
        variables: [],
      }),
      reveal: resolve(''),
      extend: resolve(undefined),
    },

    rtk: {
      version: resolve({
        available: false, installed: null, latest_known: null, checked_at: null,
        check_error: null, update_available: false, update_command: '', host: null,
        ccusage: { installed: null, latest: null, checked_at: null, check_error: null, update_available: false, update_command: null },
      } satisfies RtkVersionInfo),
      activate: resolve({ success: true, stdout: '', stderr: '' }),
      deactivate: resolve({ success: true, stdout: '', stderr: '' }),
      savings: resolve({ available: false, total_tokens_saved: 0, ratio_percent: 0, sample_count: 0 }),
    },

    usage: {
      http: resolve([]),
      get: resolve({
        period_kind: 'daily',
        rows: [],
        totals: { input_tokens: 0, output_tokens: 0, cache_creation_tokens: 0, cache_read_tokens: 0, total_tokens: 0, total_cost: 0 },
        agents_detected: [],
      }),
    },

    skills: {
      list: resolve([]),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(true),
      history: resolve([]),
      restoreVersion: resolve({}),
    },

    profiles: {
      list: resolve([]),
      get: resolve(null),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(true),
      updatePersonaName: resolve({}),
    },

    directives: {
      list: resolve([]),
      create: resolve({}),
      update: resolve({}),
      delete: resolve(true),
    },

    stats: {
      getTokens: resolve({ total_tokens: 0, by_provider: [], by_project: [] }),
      getAgentUsage: resolve([]),
    },

    mediaWorkflows: {
      list: resolve([]), get: resolve(null), save: resolve(null), approve: resolve(null), remove: resolve(undefined), inspect: resolve(null), history: resolve([]),
    },
    comfyui: {
      status: resolve({ state: 'not_found', endpoint: 'http://127.0.0.1:8188', version: null, models: [], image_model: null, video_model: null, video_blocker: null, install_command: null, download_url: 'https://www.comfy.org/download', suggestions: [], install_dir: '/home/user/ComfyUI-Installs', configured_endpoint: null, configured_install_dir: null, image_settings: {}, video_settings: {}, family_defaults: [], samplers: [], schedulers: [] }),
      setSlots: resolve({}),
      setSettings: resolve({}),
      setModelFamily: resolve({}),
      source: resolve(null),
      pull: vi.fn(),
    },

    ollama: {
      health: resolve({ status: 'not_installed', version: null, endpoint: 'http://localhost:11434', models_count: 0, hint: null, mlx_capable: false }),
      models: resolve({ models: [] }),
      registry: resolve({ models: [], suggestions: [] }),
      setContextOverride: resolve({ model: '', num_ctx: null, warnings: [] }),
    },

    nvidia: {
      // AgentsSection loads the catalogue on mount (it feeds both the header
      // status line and the model datalist), so every settings test needs this
      // namespace or the mount throws.
      models: resolve({ models: [], endpoint: 'https://integrate.api.nvidia.com', has_key: false }),
      probe: resolve({ model: '', verdict: 'Usable', detail: '' }),
    },

    media: {
      // KT-540 — media generation. Nothing queued and nothing billed: the
      // neutral state any discussion test mounts into.
      generate: resolve({ job_id: '', status: 'pending', model: '' }),
      job: resolve(null),
      cancel: resolve(null),
      costs: resolve({ entries: [], image_total_usd: 0, video_total_usd: 0, total_usd: 0 }),
      // No past generation means no estimate — never a fabricated zero.
      estimate: resolve({ model: '', estimated_usd: null, samples: 0 }),
      localLimit: resolve({ limit: 24 }),
      setLocalLimit: resolve({ limit: 24 }),
      batch: resolve(null),
      answerOffer: resolve(true),
      offer: resolve(null),
      resumeBatch: resolve(null),
    },
    externalApi: {
      // KT-339 — unified External API connections. Empty list = the neutral
      // "no connections yet" state so any settings test mounts clean.
      list: resolve([]),
      create: resolve({
        id: '', display_name: '', mention_alias: '', endpoint: null,
        credential_slug: '', origin_preset: 'other',
        economy_model: null, default_model: null, reasoning_model: null,
        created_at: '2026-08-28T00:00:00Z', updated_at: '2026-08-28T00:00:00Z',
        has_credential: false,
      }),
      update: resolve({
        id: '', display_name: '', mention_alias: '', endpoint: null,
        credential_slug: '', origin_preset: 'other',
        economy_model: null, default_model: null, reasoning_model: null,
        created_at: '2026-08-28T00:00:00Z', updated_at: '2026-08-28T00:00:00Z',
        has_credential: false,
      }),
      remove: resolve(null),
      test: resolve({ ok: false, status: 'transport_error', models: [], hint: null }),
      testProgress: resolve({ done: 0, total: 0 }),
    },

    debugApi: {
      getLogs: resolve({ lines: [], buffered: 0, capacity: 2000, debug_mode: false }),
      clearLogs: resolve(undefined),
    },

    themes: {
      unlock: resolve({ theme: 'matrix' }),
    },

    docs: {
      generatePdf: resolve({ path: '/tmp/x.pdf', download_url: '/api/docs/file/x/x.pdf', size_bytes: 1234 }),
      generateDocx: resolve({ path: '/tmp/x.docx', download_url: '/api/docs/file/x/x.docx', size_bytes: 1234 }),
      generateXlsx: resolve({ path: '/tmp/x.xlsx', download_url: '/api/docs/file/x/x.xlsx', size_bytes: 1234 }),
      generateCsv: resolve({ path: '/tmp/x.csv', download_url: '/api/docs/file/x/x.csv', size_bytes: 1234 }),
      generatePptx: resolve({ path: '/tmp/x.pptx', download_url: '/api/docs/file/x/x.pptx', size_bytes: 1234 }),
    },

    autoTriggersApi: {
      listDisabled: resolve([]),
      toggle: resolve(false),
    },

    userContext: {
      list: resolve([]),
      get: resolve({ name: '', size: 0, content: '' }),
      put: resolve({ name: '', size: 0, content: '' }),
      delete: resolve(undefined),
    },

    version: {
      // Default mock = "no update available" so the update notice stays
      // hidden in tests that don't explicitly opt in. Tests that want
      // to render the banner can override with `up_to_date: false`.
      check: resolve({ current: '0.7.1', latest: null, release_url: null, up_to_date: true }),
    },

    apiCallLogs: {
      // 0.8.6 (#24) — unified API call audit log surface.
      list: resolve([]),
      get: resolve(null),
      purge: resolve(0),
      // The Plugins page asks which endpoints keep failing.
      drift: resolve([]),
    },

    orchestration: {
      // 0.11.0 (KT-323) — task campaigns. An empty candidate list with nothing
      // in flight is the neutral default: the panel renders nothing, so a
      // component that merely mounts does not have to care about it.
      campaign: resolve({
        run: { id: 'run-mock', status: 'Running' },
        candidates: [],
        principal_attention: {
          active_executions: 0,
          cli_executions: 0,
          awaiting_review: 0,
          awaiting_human: 0,
          ready_tasks: 0,
          actions: [],
        },
      }),
      workerCatalogue: resolve({ workers: [] }),
      discussionCampaign: resolve(null),
      discussionCampaigns: resolve({ campaigns: [], tasks: [], project_names: {} }),
      createCampaign: resolve({
        run: { id: 'run-mock', status: 'active' },
        candidates: [],
        principal_attention: {
          active_executions: 0,
          cli_executions: 0,
          awaiting_review: 0,
          awaiting_human: 0,
          ready_tasks: 0,
          actions: [],
        },
      }),
      discussionLinks: resolve([]),
      execution: resolve(null),
      executionObservability: resolve(null),
      cancelExecution: resolve({}),
      reassignExecution: resolve({}),
      reviewExecution: resolve({}),
      launch: resolve({ execution: { id: 'exec-mock' }, worker_selection_reason: '' }),
      control: resolve({
        run: { id: 'run-mock', status: 'Paused' },
        candidates: [],
        principal_attention: {
          active_executions: 0,
          cli_executions: 0,
          awaiting_review: 0,
          awaiting_human: 0,
          ready_tasks: 0,
          actions: [],
        },
      }),
    },

    // KT-619 — publication credentials. Empty list by default so a settings
    // screen mounts clean and locked: no credential means nothing publishes,
    // which is also the real state of a fresh install.
    publicationCredentials: {
      list: vi.fn().mockResolvedValue([]),
      enrol: vi.fn().mockResolvedValue({ credential: null, secret: '' }),
      revoke: vi.fn().mockResolvedValue(true),
      rotate: vi.fn().mockResolvedValue(''),
    },
    learnings: {
      // 0.10.0 — Continual Learning. Neutral defaults so components mount clean:
      // pending → 0 (badge hidden), list/forDiscussion → empty.
      propose: resolve({ accepted: true, warnings: [], evidence_checks: [], learning: null }),
      list: resolve([]),
      pending: resolve({ count: 0 }),
      validate: resolve({}),
      reject: resolve(undefined),
      forDiscussion: resolve([]),
    },
    // KT-190 — empty by default: a component must mount without inventing a
    // coverage figure, and "no sessions" is the honest neutral state.
    telemetry: {
      coverage: resolve([]),
    },
    assistantConversations: {
      list: resolve([]),
      update: resolve(null),
    },
    discussionActions: {
      list: resolve([]),
      get: resolve(null),
      cancel: resolve(null),
      launch: resolve(null),
    },
    // KT-243 — empty by default: a card with no runId/model mounts clean.
    runsApi: {
      list: resolve([]),
      get: resolve(null),
    },
    assets: {
      limits: resolve({ file_mb: 250, scope_mb: 5000, min_free_mb: 2000, page_file_mb: 50, page_mb: 200, page_state_mb: 1 }),
      setLimits: resolve({ file_mb: 250, scope_mb: 5000, min_free_mb: 2000, page_file_mb: 50, page_mb: 200, page_state_mb: 1 }),
      list: resolve({ assets: [], total: 0, page: 1 }),
      tags: resolve([]),
      selection: resolve({ ids: [], bytes: 0, in_discussions: 0, exported: 0, other_spaces: 0 }),
      removeAll: resolve({ deleted: [], gone: [], failed: [] }),
      details: resolve(null),
      usage: resolve({ project_id: null, files: 0, bytes: 0, limits: { file_mb: 250, scope_mb: 5000, min_free_mb: 2000, page_file_mb: 50, page_mb: 200, page_state_mb: 1 } }),
      update: resolve(null),
      copy: resolve(null),
      remove: resolve(undefined),
      older: resolve({ files: 0, bytes: 0, missing: 0 }),
      importOlder: resolve({ added: 0, refused: 0 }),
      content: resolve(new Blob()),
      upload: resolve(null),
    },
    diskApi: {
      report: resolve(null),
      purgeOrphans: resolve(null),
      purgeEntries: resolve(null),
    },
    modelCatalogApi: {
      list: resolve({ targets: [] }),
      refresh: resolve(null),
      createManual: resolve(null),
      updateManual: resolve(null),
      deleteManual: resolve(undefined),
    },
    trust: {
      overview: resolve(null),
      audit: resolve([]),
      instance: resolve(null),
      setInstance: resolve(null),
      get: resolve(null),
      set: resolve(null),
      clear: resolve(null),
      proof: resolve(null),
      enrolProof: resolve(null),
      confirmProof: resolve(null),
      renewRecoveryCodes: resolve(null),
      disableProof: resolve(null),
    },
    trustAgents: {
      set: resolve(null),
      clear: resolve(null),
    },
    measuredRatio: vi.fn(() => null),
    isTrustRoute: vi.fn((path: unknown) => typeof path === 'string' && (path === '/trust' || path.startsWith('/trust/') || path.startsWith('/trust?'))),
  };

  // Shallow-merge overrides onto base (namespace by namespace).
  const out = { ...base } as unknown as Record<string, unknown>;
  const baseRec = base as unknown as Record<string, unknown>;
  for (const [key, value] of Object.entries(overrides)) {
    const baseValue = baseRec[key];
    if (value && typeof value === 'object' && baseValue && typeof baseValue === 'object') {
      out[key] = { ...(baseValue as Record<string, unknown>), ...(value as Record<string, unknown>) };
    } else {
      out[key] = value;
    }
  }
  return out as unknown as DefaultMock;
}
