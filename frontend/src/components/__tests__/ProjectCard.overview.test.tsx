import { ApiRequestError } from '../../lib/apiRequestError';
import type { ComponentProps } from 'react';
import { beforeEach, describe, it, expect, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import { clearCachedResources } from '../../hooks/useCachedResource';

vi.mock('../../lib/api', () => buildApiMock({
  projects: {
    gitStatus: vi.fn().mockResolvedValue({
      branch: 'main',
      default_branch: 'main',
      is_default_branch: true,
      files: [{ path: 'src/wip.ts', status: 'modified', staged: false }],
      committed_files: [],
      ahead: 0,
      behind: 0,
      has_upstream: true,
      upstream: 'origin/main',
      provider: 'github',
      remote_url: 'https://github.com/team/demo',
      pull_requests_url: 'https://github.com/team/demo/pulls',
      last_tag: 'v0.9.0',
      pr_url: null,
      languages: [
        { language: 'Rust', bytes: 700 },
        { language: 'TypeScript', bytes: 300 },
      ],
      languages_checked_at: '2026-07-24T20:15:00Z',
      languages_cached: true,
    }),
    dependencyUpdates: vi.fn().mockResolvedValue({
      managers: [
        {
          manager: 'JS / TS',
          manifest: 'package.json',
          status: 'UpdatesAvailable',
          outdated: 2,
          major: 1,
          packages: [
            { name: 'react', current: '18.3.1', latest: '19.1.0', major: true },
            { name: 'vite', current: '6.0.0', latest: '6.1.0', major: false },
          ],
        },
        {
          manager: 'Composer',
          manifest: 'application/composer.json',
          status: 'Unavailable',
          outdated: 0,
          major: 0,
          packages: [],
        },
        {
          manager: 'Gradle',
          manifest: 'settings.gradle',
          status: 'Unsupported',
          outdated: 0,
          major: 0,
          packages: [],
        },
      ],
      total_outdated: 2,
      total_major: 1,
      checked_at: '2026-07-24T10:00:00Z',
      cached: false,
      monitoring_interval_days: 7,
      next_check_at: '2026-07-31T10:00:00Z',
    }),
    setDependencyMonitoring: vi.fn().mockResolvedValue({ interval_days: 30 }),
  },
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    locale: 'fr',
    t: (key: string, ...args: (string | number)[]) =>
      args.reduce<string>(
        (label, arg, index) => label.replace(`{${index}}`, String(arg)),
        key,
      ),
  }),
}));
vi.mock('../../hooks/useMediaQuery', () => ({ useIsMobile: () => false }));
vi.mock('../ProjectCodePanel', () => ({
  ProjectCodePanel: ({ projectId, initialPath, onPathChange }: {
    projectId: string; initialPath?: string | null; onPathChange?: (path: string) => void;
  }) => (
    <div data-testid="project-code-panel">
      {projectId}:{initialPath ?? 'root'}
      <button type="button" onClick={() => onPathChange?.('src/other.ts')}>open other</button>
    </div>
  ),
}));
vi.mock('../ProjectDockerPanel', () => ({
  ProjectDockerPanel: ({ projectId, onOpenConfig }: {
    projectId: string;
    onOpenConfig: (path: string) => void;
  }) => (
    <div data-testid="project-docker-panel">
      {projectId}
      <button type="button" onClick={() => onOpenConfig('compose.yaml')}>open compose</button>
    </div>
  ),
}));

import { ProjectCard } from '../ProjectCard';
import { expectOnePrimary } from '../../test/onePrimary';
import { visibleSolidButtons } from '../../lib/solidButtons';
import { planning as planningApi, projects as projectsApi } from '../../lib/api';
import type { Discussion, Project } from '../../types/generated';

const noop = () => {};

const PROJECT: Project = {
  id: 'p-overview',
  name: 'Demo',
  path: '/repos/demo',
  repo_url: 'git@github.com:team/demo.git',
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0,
  tech_debt_count: 0,
  needs_docs_migration: false,
  path_exists: true,
  write_access: { status: 'Writable' },
  mcp_sync_report: null,
  pinned: false, created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

describe('ProjectCard — repository overview', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clearCachedResources();
    localStorage.removeItem('kronn:projectDetailView');
    sessionStorage.clear();
  });

  it('reports the file the reader opens in the code view, so the address follows it', () => {
    const onLocationChange = vi.fn();
    const card = (location: ComponentProps<typeof ProjectCard>['location']) => (
      <ProjectCard
        project={PROJECT}
        dockerRunning
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
        {...(location === undefined ? {} : { location })}
        onLocationChange={onLocationChange}
      />
    );
    const view = render(card({ view: 'code', file: 'README.md', line: 4 }));
    expect(screen.getByTestId('project-code-panel')).toHaveTextContent('README.md');

    fireEvent.click(screen.getByRole('button', { name: 'open other' }));

    // Reported without the line of the link that brought the reader here.
    expect(onLocationChange).toHaveBeenCalledExactlyOnceWith({ view: 'code', file: 'src/other.ts', line: null });

    view.rerender(card({ view: 'code', file: 'src/other.ts', line: null }));
    expect(screen.getByTestId('project-code-panel')).toHaveTextContent('src/other.ts');
  });

  it('separates audit and docs, keeps the active tab, and consumes an audit deep-link', async () => {
    const renderCard = (project: Project, extra: Partial<ComponentProps<typeof ProjectCard>> = {}) => render(
      <ProjectCard
        {...extra}
        project={project}
        dockerRunning
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    const first = renderCard(PROJECT);
    expect(document.querySelector('.project-detail-header')).toHaveClass('collection-detail-header');
    // KT-1900 — the audit chips sit behind « Details », in the side panel.
    expect(screen.queryByText('projects.master.dockerUp')).toBeNull();
    fireEvent.click(screen.getByTestId('project-details-toggle'));
    expect(screen.getByTestId('project-details-toggle')).toHaveAttribute('aria-expanded', 'true');
    expect(within(screen.getByTestId('detail-panel-project')).getByText('projects.master.dockerUp')).toBeInTheDocument();
    const auditTab = screen.getByRole('button', { name: 'projects.master.tab.audit' });
    const docsTab = screen.getByRole('button', { name: 'projects.master.tab.docs' });
    const detailBody = document.querySelector('.dash-card-body');

    fireEvent.click(auditTab);
    expect(auditTab).toHaveAttribute('data-active', 'true');
    expect(detailBody).toHaveAttribute('data-detail-view', 'audit');
    const auditSection = document.querySelector('[data-project-view="audit"]');
    expect(auditSection).toBeInTheDocument();
    expect(auditSection?.querySelector('.dash-collapsible-header')).not.toBeInTheDocument();
    expect(auditSection?.querySelector('[data-testid="audit-timeline"]')).toBeInTheDocument();

    fireEvent.click(docsTab);
    expect(docsTab).toHaveAttribute('data-active', 'true');
    expect(detailBody).toHaveAttribute('data-detail-view', 'docs');
    const docsSection = document.querySelector('[data-project-view="docs"]');
    expect(docsSection).toBeInTheDocument();
    expect(docsSection?.querySelector('.dash-collapsible-header')).not.toBeInTheDocument();
    expect(docsSection?.querySelector('.aidoc-loading, .aidoc-root, .aidoc-empty'))
      .toBeInTheDocument();

    const resourcesTab = screen.getByRole('button', {
      name: 'projects.master.tab.resources',
    });
    fireEvent.click(resourcesTab);
    expect(resourcesTab).toHaveAttribute('data-active', 'true');
    expect(detailBody).toHaveAttribute('data-detail-view', 'resources');
    expect(await screen.findByText('projects.repositoryResources.share.title')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'projects.master.tab.overview' }));
    fireEvent.click(screen.getByRole('button', { name: 'projects.master.overview.tile.workflows.none' }));
    expect(await screen.findByRole('tab', { name: /projects\.repositoryResources\.tab\.automation/ }))
      .toHaveAttribute('aria-selected', 'true');

    fireEvent.click(screen.getByRole('button', { name: 'projects.master.tab.overview' }));
    fireEvent.click(screen.getByRole('button', { name: 'projects.master.overview.tile.skills.none' }));
    // KT-1924 — the skills count opens on the skills that apply, with their origin;
    // the repository's view keeps its Skills tab selected for the next visit.
    expect(await screen.findByRole('tab', { name: 'projects.instructions.applying' }))
      .toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('project-instructions')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('tab', { name: 'projects.instructions.inRepository' }));
    expect(await screen.findByRole('tab', { name: /projects\.repositoryResources\.tab\.skills/ }))
      .toHaveAttribute('aria-selected', 'true');

    fireEvent.click(screen.getByRole('button', { name: 'projects.master.tab.code' }));
    expect(screen.getByRole('button', { name: 'projects.master.tab.code' }))
      .toHaveAttribute('data-active', 'true');

    fireEvent.click(screen.getByRole('button', { name: 'projects.master.tab.docker' }));
    expect(detailBody).toHaveAttribute('data-detail-view', 'docker');
    expect(screen.getByTestId('project-docker-panel')).toHaveTextContent(PROJECT.id);

    fireEvent.click(screen.getByRole('button', { name: 'open compose' }));
    expect(detailBody).toHaveAttribute('data-detail-view', 'code');
    expect(screen.getByTestId('project-code-panel')).toHaveTextContent('compose.yaml');
    first.unmount();

    const second = renderCard({ ...PROJECT, id: 'p-second', name: 'Second project' });
    expect(screen.getByRole('button', { name: 'projects.master.tab.code' }))
      .toHaveAttribute('data-active', 'true');
    second.unmount();

    localStorage.setItem('kronn:projectDetailView', 'removed-tab');
    const third = renderCard({ ...PROJECT, id: 'p-third', name: 'Third project' });
    expect(screen.getByRole('button', { name: 'projects.master.tab.overview' }))
      .toHaveAttribute('data-active', 'true');
    third.unmount();

    // A view named by the address wins over the remembered one.
    renderCard({ ...PROJECT, id: 'p-deep', name: 'Deep-linked project' }, { location: { view: 'audit' } });
    await waitFor(() => expect(screen.getByRole('button', { name: 'projects.master.tab.audit' }))
      .toHaveAttribute('data-active', 'true'));
  });

  it('keeps linked MCPs, linked repositories, and project deletion in Overview', async () => {
    const onNavigate = vi.fn();
    const onRefetch = vi.fn();
    const toast = vi.fn();
    const project = {
      ...PROJECT,
      linked_repos: [{
        id: 'repo-1',
        name: 'Backend',
        kind: 'api' as const,
        location: '/repos/backend',
        description: 'API',
      }],
    };

    render(
      <ProjectCard
        project={project}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[{
          id: 'mcp-1',
          server_id: 'github',
          server_name: 'GitHub',
          label: 'GitHub',
          is_global: false,
          project_ids: [PROJECT.id],
        } as never]}
        workflows={[]}
        configLanguage="fr"
        toast={toast}
        onNavigate={onNavigate}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={onRefetch}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    expect(screen.getByTestId('project-overview-linked-repos')).toHaveTextContent('Backend');
    // One plugin: the counted form, not the « none » one.
    const mcpShortcut = screen.getByRole('button', { name: 'projects.master.overview.tile.plugins' });
    expect(mcpShortcut).toHaveAttribute('data-testid', 'project-linked-mcps');
    fireEvent.click(mcpShortcut);
    // KT-2333 — the Plugins page filtered on this project, not the whole list.
    expect(onNavigate).toHaveBeenCalledWith(`mcps-project:${PROJECT.id}`);

    // KT-1898 — no delete zone at the bottom of the overview any more: Delete is the header menu's last item.
    expect(screen.queryByRole('button', { name: /projects\.delete/ })).toBeNull();
    fireEvent.click(screen.getByTestId('project-detail-menu'));
    const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
    expect(items.map(item => item.textContent)).toEqual(['disc.newTitle', 'projects.master.deleteMenu']);
    expect(items[1]).toHaveAttribute('data-destructive', 'true');
    fireEvent.click(items[1]);
    const dialog = screen.getByRole('alertdialog', { name: /projects\.master\.deleteTitle/ });
    // The hard delete still waits for the typed name.
    expect(within(dialog).getByRole('button', { name: 'projects.deleteHard' })).toBeDisabled();
    const soft = within(dialog).getByRole('button', { name: 'projects.deleteSoft' });
    // KT-1070 — a failure is told and leaves the dialog usable.
    vi.mocked(projectsApi.delete).mockRejectedValueOnce(new Error('refused'));
    fireEvent.click(soft);
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining('collection.deleteError'), 'error'));
    expect(onRefetch).not.toHaveBeenCalled();
    expect(dialog).toBeInTheDocument();
    vi.mocked(projectsApi.delete).mockClear();
    act(() => { soft.click(); soft.click(); });
    await waitFor(() => expect(projectsApi.delete).toHaveBeenCalledWith(PROJECT.id, false));
    expect(projectsApi.delete).toHaveBeenCalledTimes(1);
    expect(onRefetch).toHaveBeenCalled();
  });

  it('makes a project outside the write perimeter explicit', () => {
    render(
      <ProjectCard
        project={{
          ...PROJECT,
          write_access: {
            status: 'ReadOnly',
            reason: 'outside_rw_perimeter',
            writable_roots: ['/repos'],
          },
        }}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );
    expect(screen.getByTestId(`write-access-banner-${PROJECT.id}`)).toBeInTheDocument();
    expect(screen.getByText('projects.writeAccess.readOnlyTitle')).toBeInTheDocument();
    expect(screen.getByText('projects.writeAccess.copyMove')).toBeInTheDocument();
    expect(screen.getByText('projects.writeAccess.copyExtra')).toBeInTheDocument();
  });

  it.each(['NameClash', 'MissingBridge'] as const)('marks a partial sync (%s) as a warning', status => {
    render(
      <ProjectCard
        project={{
          ...PROJECT,
          mcp_sync_report: {
            status,
            detail: 'Two plugins share each of these names, so neither was written: db',
            synced_at: '2026-01-01T00:00:00Z',
          },
        }}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );
    fireEvent.click(screen.getByTestId('project-details-toggle'));
    const panel = screen.getByTestId('detail-panel-project');
    const chip = within(panel).getByText(`projects.mcpSync.${status}`).closest('.project-status-chip');
    expect(chip).toHaveAttribute('data-tone', 'warning');
    expect(chip).toHaveAttribute('title', status === 'MissingBridge'
      ? 'mcp.missingBridge.hint' : expect.stringContaining(': db'));
  });

  it('offers to restore audit evidence found on another branch (KT-993)', async () => {
    const evidence = {
      project_id: PROJECT.id,
      status: 'TemplateInstalled' as const,
      kind: 'missing_evidence' as const,
      state_file: 'docs/.kronn.json',
      runtime_workspace: '.kronn/',
      audit_runs: 0,
      interrupted_runs: 0,
      interruption_rate_percent: 0,
      resumable_after_step: null,
    };
    vi.mocked(projectsApi.auditEvidence).mockResolvedValueOnce({
      ...evidence,
      state_in_history: {
        commit: 'bd89288124aabbccddeeff00112233445566778899',
        committed_at: '2026-08-25T10:00:00+02:00',
        branches: ['poc/outbrain', 'pr1932'],
        path: 'docs/.kronn.json',
      },
    });
    vi.mocked(projectsApi.restoreAuditState).mockResolvedValueOnce({
      ...evidence, status: 'Audited', kind: 'human_attestation', state_in_history: null,
    });
    const confirm = vi.fn().mockReturnValue(true);
    vi.stubGlobal('confirm', confirm);
    const toast = vi.fn();
    const onRefetch = vi.fn();

    render(
      <ProjectCard
        project={{ ...PROJECT, audit_status: 'TemplateInstalled' }}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={toast}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={onRefetch}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    const found = await screen.findByTestId('project-audit-state-history');
    expect(found).toHaveTextContent('bd89288124');
    expect(found).toHaveTextContent('2026-08-25');
    expect(found).toHaveTextContent('poc/outbrain, pr1932');
    const restore = within(found).getByRole('button', { name: /projects.contextAudit.history.restore/ });
    fireEvent.click(restore);
    fireEvent.click(restore);
    await waitFor(() => expect(projectsApi.restoreAuditState).toHaveBeenCalledTimes(1));
    expect(projectsApi.restoreAuditState).toHaveBeenCalledWith(
      PROJECT.id, 'bd89288124aabbccddeeff00112233445566778899');
    expect(confirm).toHaveBeenCalledWith('projects.contextAudit.history.restoreConfirm');
    await waitFor(() => expect(screen.queryByTestId('project-audit-state-history')).toBeNull());
    expect(onRefetch).toHaveBeenCalled();
    expect(toast).toHaveBeenCalledWith('projects.contextAudit.history.restored', 'success');
    vi.unstubAllGlobals();
  });

  it('summarizes context drift and reveals technical audit details on demand', async () => {
    vi.mocked(projectsApi.auditEvidence).mockResolvedValueOnce({
      project_id: PROJECT.id,
      status: 'TemplateInstalled',
      kind: 'missing_evidence',
      state_file: 'docs/.kronn.json',
      runtime_workspace: '.kronn/',
      audit_runs: 2,
      interrupted_runs: 1,
      interruption_rate_percent: 50,
      resumable_after_step: 4,
      state_in_history: null,
    });
    vi.mocked(projectsApi.contextAudit).mockResolvedValueOnce({
      project_id: PROJECT.id,
      audit: { files: [], per_agent: [], proposal: [], findings: [], no_convention_found: false },
      rendered: '',
      drift: {
        grown: [['AGENTS.md', 420]],
        new_files: [],
        newly_broken_routes: ['docs/missing.md'],
        unused_files: ['frontend/AGENTS.md'],
        paid_agent_growth: [{
          agent: 'Codex', previous_bytes: 1000, current_bytes: 1420, delta_bytes: 420,
        }],
      },
    });
    vi.mocked(projectsApi.attestDocumentation).mockResolvedValueOnce({
      project_id: PROJECT.id,
      status: 'Audited',
      kind: 'human_attestation',
      state_file: 'docs/.kronn.json',
      runtime_workspace: '.kronn/',
      audit_runs: 2,
      interrupted_runs: 1,
      interruption_rate_percent: 50,
      resumable_after_step: 4,
      state_in_history: null,
    });
    vi.mocked(projectsApi.acceptContextBaseline)
      .mockRejectedValueOnce(new ApiRequestError('write failure', 'audit_baseline'))
      .mockResolvedValueOnce({
        project_id: PROJECT.id,
        audit: { files: [], per_agent: [], proposal: [], findings: [], no_convention_found: false },
        rendered: '',
        drift: {
          grown: [], new_files: [], newly_broken_routes: [], unused_files: [], paid_agent_growth: [],
        },
      });
    const confirm = vi.fn().mockReturnValue(true);
    vi.stubGlobal('confirm', confirm);
    const toast = vi.fn();
    const onRefetch = vi.fn();

    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={toast}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={onRefetch}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    expect(await screen.findByText('projects.contextAudit.evidence.missing_evidence'))
      .toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.growthSummary')).toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.growthHelp')).toBeInTheDocument();
    expect(screen.queryByText('projects.contextAudit.whyHelp')).not.toBeInTheDocument();
    const contextHelp = screen.getByRole('button', { name: 'projects.contextAudit.whyTitle' });
    expect(contextHelp).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(contextHelp);
    expect(contextHelp).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('projects.contextAudit.whyHelp')).toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.brokenSummary')).toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.orphanSummary')).toBeInTheDocument();
    expect(screen.queryByText('projects.contextAudit.paidGrowth')).not.toBeInTheDocument();

    const details = screen.getByRole('button', { name: 'projects.contextAudit.showDetails' });
    expect(details).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(details);
    expect(screen.getByRole('button', { name: 'projects.contextAudit.hideDetails' }))
      .toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('projects.contextAudit.paidGrowth')).toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.brokenRoute')).toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.orphanFile')).toBeInTheDocument();
    expect(screen.getByText('projects.contextAudit.resume')).toBeInTheDocument();

    const acceptBaseline = screen.getByRole('button', { name: 'projects.contextAudit.acceptBaseline' });
    expect(acceptBaseline).toHaveClass('project-context-audit-accept');
    expect(acceptBaseline).toHaveAttribute('title', 'projects.contextAudit.acceptBaselineHelp');
    fireEvent.click(acceptBaseline);
    await waitFor(() => expect(toast).toHaveBeenCalledWith('refusal.auditBaseline', 'error'));
    expect(screen.getByText('projects.contextAudit.growthSummary')).toBeInTheDocument();
    fireEvent.click(acceptBaseline);
    await waitFor(() => expect(projectsApi.acceptContextBaseline).toHaveBeenCalledWith(PROJECT.id));
    expect(await screen.findByText('projects.contextAudit.stable')).toBeInTheDocument();
    expect(toast).toHaveBeenCalledWith('projects.contextAudit.baselineAccepted', 'success');

    fireEvent.click(screen.getByRole('button', { name: 'projects.contextAudit.attest' }));
    await waitFor(() => expect(projectsApi.attestDocumentation).toHaveBeenCalledWith(PROJECT.id));
    expect(confirm).toHaveBeenCalledWith('projects.contextAudit.attestConfirm');
    expect(await screen.findByText('projects.contextAudit.evidence.human_attestation'))
      .toBeInTheDocument();
    expect(onRefetch).toHaveBeenCalled();
    expect(toast).toHaveBeenCalledWith('projects.contextAudit.attested', 'success');
    vi.unstubAllGlobals();
  });

  it('shows repository and dependency health, then allows a forced refresh', async () => {
    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    await waitFor(() => expect(projectsApi.gitStatus).toHaveBeenCalledWith('p-overview', false, undefined, undefined, true));
    await waitFor(() => expect(projectsApi.gitStatus).toHaveBeenCalledWith('p-overview'));
    await waitFor(() => expect(projectsApi.dependencyUpdates).toHaveBeenCalledWith('p-overview', false));
    expect(await screen.findByText('v0.9.0')).toBeInTheDocument();
    expect(screen.getByText('projects.master.overview.upToDate')).toBeInTheDocument();
    expect(screen.getByText('projects.master.overview.localChanges')).toBeInTheDocument();
    expect(screen.getByText('Rust')).toBeInTheDocument();
    expect(screen.getByText('70.0 %')).toBeInTheDocument();
    expect(screen.getByText('projects.master.overview.languagesCachedShort')).toBeInTheDocument();
    expect(screen.getByText('JS / TS')).toBeInTheDocument();
    expect(screen.getByText('Composer')).toBeInTheDocument();
    expect(screen.getByText('Gradle')).toBeInTheDocument();
    expect(screen.getByText(/react 18\.3\.1 → 19\.1\.0/)).toBeInTheDocument();
    expect(screen.getByText('projects.master.overview.dependencyToolUnavailable')).toBeInTheDocument();
    expect(screen.getByText('projects.master.overview.dependencyUnsupported')).toBeInTheDocument();
    expect(document.querySelectorAll('.project-overview-dependency-major').length).toBeGreaterThan(0);
    expect(document.querySelector('.project-overview-dependency-package-major'))
      .toHaveTextContent(/react 18\.3\.1 → 19\.1\.0/);
    expect(screen.getByText(/projects\.master\.overview\.dependenciesCheckedAt/))
      .toBeInTheDocument();
    expect(screen.getByText(/projects\.master\.overview\.dependenciesNextCheckAt/))
      .toBeInTheDocument();

    expect(screen.getByRole('link', { name: /projects\.master\.overview\.openRepository/ }))
      .toHaveAttribute('href', 'https://github.com/team/demo');
    expect(screen.getByRole('link', { name: /projects\.master\.overview\.pullRequests/ }))
      .toHaveAttribute('href', 'https://github.com/team/demo/pulls');

    const languageRefresh = screen.getByRole('button', {
      name: 'projects.master.overview.languagesRefresh',
    });
    fireEvent.click(languageRefresh);
    fireEvent.click(languageRefresh);
    await waitFor(() => expect(projectsApi.gitStatus).toHaveBeenCalledWith('p-overview', true));
    expect(projectsApi.gitStatus).toHaveBeenCalledTimes(3);

    const refreshButton = screen.getByRole('button', {
      name: 'projects.master.overview.dependenciesRefresh',
    });
    fireEvent.click(refreshButton);
    fireEvent.click(refreshButton);
    await waitFor(() =>
      expect(projectsApi.dependencyUpdates).toHaveBeenCalledWith('p-overview', true),
    );
    expect(projectsApi.dependencyUpdates).toHaveBeenCalledTimes(2);

    fireEvent.change(
      screen.getByLabelText('projects.master.overview.dependenciesSchedule'),
      { target: { value: '30' } },
    );
    await waitFor(() =>
      expect(projectsApi.setDependencyMonitoring).toHaveBeenCalledWith('p-overview', 30),
    );
    await waitFor(() => expect(projectsApi.dependencyUpdates).toHaveBeenCalledTimes(3));
  });

  it('puts discussion/task counts in tabs and paginates recent discussions', async () => {
    const discussions = Array.from({ length: 65 }, (_, index) => ({
      id: `disc-${index}`,
      project_id: PROJECT.id,
      title: `Discussion ${index}`,
      agent: 'Codex',
      messages: [],
      message_count: index,
      non_system_message_count: index,
      archived: false,
      updated_at: new Date(2026, 0, index + 1).toISOString(),
    })) as unknown as Discussion[];
    vi.mocked(planningApi.list).mockResolvedValueOnce({
      items: [{}],
      next_cursor: null,
      total: 4,
    } as never);

    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={discussions}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    const discussionsTab = screen.getByRole('button', {
      name: /projects\.master\.tab\.discussions 65/,
    });
    await waitFor(() => {
      expect(screen.getByRole('button', { name: /projects\.master\.tab\.tasks 4/ }))
        .toBeInTheDocument();
    });
    // The tab reads `total` alone: it must not pay for the grouped counts.
    expect(planningApi.list).toHaveBeenCalledWith({
      projectId: PROJECT.id, limit: 1, withCounts: false,
    });

    fireEvent.click(discussionsTab);
    expect(screen.getByText('Discussion 64')).toBeInTheDocument();
    expect(screen.getByText('Discussion 55')).toBeInTheDocument();
    expect(screen.queryByText('Discussion 54')).not.toBeInTheDocument();

    const amount = screen.getByLabelText('projects.master.discussions.loadAmountLabel');
    expect(screen.getByRole('option', { name: '10' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: '50' })).toBeInTheDocument();
    expect(screen.getByRole('option', {
      name: 'projects.master.discussions.loadAll',
    })).toBeInTheDocument();

    fireEvent.change(amount, { target: { value: '50' } });
    fireEvent.click(screen.getByText('projects.master.discussions.loadPrefix'));
    expect(screen.getByText('Discussion 5')).toBeInTheDocument();
    expect(screen.queryByText('Discussion 4')).not.toBeInTheDocument();

    fireEvent.click(amount);
    expect(screen.queryByText('Discussion 4')).not.toBeInTheDocument();

    fireEvent.change(amount, { target: { value: 'all' } });
    fireEvent.click(screen.getByText('projects.master.discussions.loadSuffix'));
    expect(screen.getByText('Discussion 0')).toBeInTheDocument();
    expect(screen.queryByText('projects.master.tab.discussions', { selector: '.dash-section-title' }))
      .not.toBeInTheDocument();
  });

  it('opens a project task directly in global planning', async () => {
    vi.mocked(planningApi.list).mockResolvedValue({
      items: [{
        id: 'task-42',
        reference: 'KT-42',
        parent_id: null,
        parent_reference: null,
        parent_title: null,
        title: 'Review release',
        status: 'todo',
        priority: 'high',
        rank: 1024,
        completed_subtasks: 0,
        total_subtasks: 0,
        project_ids: [PROJECT.id],
        discussion_ids: [],
        tags: [],
        blocker_count: 0,
        assignees: [],
        pinned: false, created_at: '2026-07-25T00:00:00Z',
        updated_at: '2026-07-25T00:00:00Z',
      }],
      next_cursor: null,
      total: 1,
      project_totals: {},
      unassigned_total: 0,
    });
    const onNavigate = vi.fn();

    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={onNavigate}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    fireEvent.click(await screen.findByRole('button', {
      name: /projects\.master\.tab\.tasks 1/,
    }));
    fireEvent.click(await screen.findByRole('button', {
      name: 'projects.tasks.openTask',
    }));

    expect(onNavigate).toHaveBeenCalledWith('planning:task-42');
  });

  it('opens a detail tab or an overview shortcut in a new tab on Ctrl-click, without switching view', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );
    const detailBody = document.querySelector('.dash-card-body');
    expect(detailBody).toHaveAttribute('data-detail-view', 'overview');

    const gitTab = screen.getByRole('button', { name: 'projects.master.tab.git' });
    fireEvent.click(gitTab, { ctrlKey: true });
    expect(open).toHaveBeenLastCalledWith(
      `${window.location.origin}/projects/p-overview/git`, '_blank', 'noopener,noreferrer',
    );
    expect(gitTab).toHaveAttribute('data-active', 'false');

    const tiles = screen.getByTestId('project-overview-tiles');
    fireEvent.click(within(tiles).getByRole('button', { name: 'projects.master.overview.tile.discussions.none' }), { ctrlKey: true });
    expect(open).toHaveBeenLastCalledWith(
      `${window.location.origin}/projects/p-overview/discussions`, '_blank', 'noopener,noreferrer',
    );
    expect(open).toHaveBeenCalledTimes(2);
    expect(detailBody).toHaveAttribute('data-detail-view', 'overview');
    open.mockRestore();
  });

  describe('KT-2321 — the overview header and tiles', () => {
    const renderOverview = (extra: Partial<ComponentProps<typeof ProjectCard>> = {}) => render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
        {...extra}
      />,
    );
    const tileLabels = () => within(screen.getByTestId('project-overview-tiles'))
      .getAllByRole('button')
      .map(tile => tile.textContent);

    it('cuts a long path from its start and keeps it whole in a tooltip and a copy button', async () => {
      const longPath = '/private/tmp/claude-502/-Users-demo/scratchpad/agents/client-workspaces/long-path-check/demo-shop';
      const writeText = vi.fn().mockResolvedValue(undefined);
      const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
      Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
      try {
        renderOverview({ project: { ...PROJECT, path: longPath } });
        const header = document.querySelector('.project-detail-header') as HTMLElement;
        const path = within(header).getByTestId('project-detail-path');
        expect(path).toHaveAttribute('title', longPath);
        expect(path).toHaveTextContent(longPath);
        // The box cuts from the start (rtl); the isolated ltr run keeps the slashes in place.
        expect(path).toHaveClass('project-detail-path-text');
        expect(path.firstElementChild).toHaveAttribute('dir', 'ltr');
        fireEvent.click(within(header).getByRole('button', { name: 'projects.master.copyPath' }));
        await waitFor(() => expect(writeText).toHaveBeenCalledWith(longPath));
      } finally {
        if (original) Object.defineProperty(navigator, 'clipboard', original);
        else delete (navigator as { clipboard?: unknown }).clipboard;
      }
    });

    it('reads every tile as a count and its noun, « none » at zero, with no browse-only tile', async () => {
      vi.mocked(planningApi.list).mockResolvedValueOnce({ items: [], next_cursor: null, total: 0 } as never);
      renderOverview({
        driftStatus: { audit_date: null, stale_sections: [], fresh_sections: [], total_sections: 0 } as never,
      });
      await waitFor(() => expect(tileLabels()).toContain('projects.master.overview.tile.tasks.none'));
      expect(tileLabels()).toEqual([
        'projects.master.overview.tile.discussions.none',
        'projects.master.overview.tile.tasks.none',
        'projects.master.overview.tile.plugins.none',
        'projects.master.overview.tile.workflows.none',
        'projects.master.overview.tile.skills.none',
        'projects.master.overview.tile.techDebt.none',
        'projects.master.overview.tile.stale.none',
      ]);
    });

    it('switches each tile to its counted form above zero', async () => {
      vi.mocked(planningApi.list).mockResolvedValueOnce({ items: [{}], next_cursor: null, total: 3 } as never);
      renderOverview({
        project: { ...PROJECT, tech_debt_count: 2, default_skill_ids: ['s1'] },
        discussions: [{ id: 'd1', project_id: PROJECT.id, title: 'One', messages: [], archived: false, updated_at: '2026-01-01T00:00:00Z' }] as unknown as Discussion[],
        mcpConfigs: [{ id: 'm1', server_id: 'fetch', server_name: 'Fetch', label: 'Fetch', is_global: true, project_ids: [] } as never],
        workflows: [{ id: 'w1', project_id: PROJECT.id } as never],
        driftStatus: {
          audit_date: null, fresh_sections: [], total_sections: 1,
          stale_sections: [{ ai_file: 'docs/a.md', audit_step: 1, changed_sources: [] }],
        } as never,
      });
      await waitFor(() => expect(tileLabels()).toContain('projects.master.overview.tile.tasks'));
      expect(tileLabels()).toEqual([
        'projects.master.overview.tile.discussions',
        'projects.master.overview.tile.tasks',
        'projects.master.overview.tile.plugins',
        'projects.master.overview.tile.workflows',
        'projects.master.overview.tile.skills',
        'projects.master.overview.tile.techDebt',
        'projects.master.overview.tile.stale',
      ]);
    });

    it('names the docs instead of claiming none while an audited project’s drift check has not answered', () => {
      const audited = renderOverview({ project: { ...PROJECT, audit_status: 'Audited' } });
      expect(tileLabels()).toContain('projects.master.overview.stale');
      expect(tileLabels()).not.toContain('projects.master.overview.tile.stale.none');
      audited.unmount();
      // A project never audited has no drift to wait for: nothing of it is stale.
      renderOverview();
      expect(tileLabels()).toContain('projects.master.overview.tile.stale.none');
    });
  });

  it('opens a project discussion row in a new tab on Ctrl-click, without opening it here', () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const onOpenDiscussion = vi.fn();
    const discussions = [{
      id: 'disc-new-tab',
      project_id: PROJECT.id,
      title: 'Release notes',
      agent: 'Codex',
      messages: [],
      message_count: 1,
      non_system_message_count: 1,
      archived: false,
      updated_at: '2026-07-25T00:00:00Z',
    }] as unknown as Discussion[];
    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={discussions}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={onOpenDiscussion}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /projects\.master\.tab\.discussions 1/ }));
    fireEvent.click(screen.getByText('Release notes'), { ctrlKey: true });

    expect(open).toHaveBeenCalledWith(
      `${window.location.origin}/discussions/disc-new-tab`, '_blank', 'noopener,noreferrer',
    );
    expect(onOpenDiscussion).not.toHaveBeenCalled();
    open.mockRestore();
  });

  it('KT-1898 — names the project in the page h1 and keeps every header action reachable, Delete last', async () => {
    const onSetDiscPrefill = vi.fn();
    const onNavigate = vi.fn();
    render(
      <ProjectCard
        project={PROJECT}
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={onNavigate}
        onSetDiscPrefill={onSetDiscPrefill}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );
    const header = document.querySelector('.project-detail-header') as HTMLElement;
    expect(within(header).getByRole('heading', { level: 1 })).toHaveTextContent(PROJECT.name);
    // The id chip, the next audit step, the doc state, Details and the menu: all in the header.
    expect(within(header).getByRole('button', { name: /projects\.master\.copyId/ })).toBeInTheDocument();
    expect(within(header).getByTestId('project-audit-next-action')).toBeInTheDocument();
    const summary = within(header).getByTestId('project-doc-state-summary');
    const status = header.querySelector('.ui-header-status')!;
    expect(status).toContainElement(summary);
    expect(status.querySelectorAll('.ui-status-badge')).toHaveLength(2);
    expect(summary.previousElementSibling).toHaveClass('project-detail-status');
    expect(summary.querySelector('.ui-status-badge')).toHaveAttribute('data-tone', 'neutral');
    const primary = within(header).getByTestId('project-audit-next-action');
    expect(primary.nextElementSibling).toBe(within(header).getByTestId('project-details-toggle'));
    expect(within(header).getByTestId('project-details-toggle')).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(within(header).getByTestId('project-detail-menu'));
    const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
    expect(items[items.length - 1]).toHaveTextContent('projects.master.deleteMenu');
    expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
    // « New discussion » left the folded chips for the menu.
    fireEvent.click(items[0]);
    expect(onSetDiscPrefill).toHaveBeenCalledWith({ projectId: PROJECT.id, title: '', prompt: '' });
    expect(onNavigate).toHaveBeenCalledWith('discussions');
  });
  describe('KT-1900 — the side panel « Details » opens', () => {
    const pastRun = {
      id: 'run-old', project_id: PROJECT.id, kind: 'Full', agent_type: 'ClaudeCode',
      started_at: '2026-05-15T10:00:00Z', ended_at: '2026-05-15T10:20:00Z',
      duration_ms: 1_200_000, status: 'Completed', td_total: 3, health_score: 80,
    };
    const renderDetail = () => render(
      <ProjectCard
        project={PROJECT}
        dockerRunning
        detailMode
        isOpen
        onToggleOpen={noop}
        discussions={[]}
        driftStatus={undefined}
        agents={[]}
        allSkills={[]}
        mcpConfigs={[]}
        workflows={[]}
        configLanguage="fr"
        toast={vi.fn()}
        onNavigate={noop}
        onSetDiscPrefill={noop}
        onAutoRunDiscussion={noop}
        onOpenDiscussion={noop}
        onRefetch={noop}
        onRefetchDiscussions={noop}
        onRefetchSkills={noop}
        onRefetchDrift={noop}
      />,
    );

    it('holds the former strip and the former audit drawer; Escape closes it and the focus returns to Details', async () => {
      vi.mocked(projectsApi.auditHistory).mockResolvedValue([pastRun] as never);
      renderDetail();
      const details = screen.getByTestId('project-details-toggle');
      expect(details).toHaveAttribute('aria-controls', 'detail-panel-project');
      expect(screen.queryByTestId('detail-panel-project')).toBeNull();

      fireEvent.click(details);
      expect(details).toHaveAttribute('aria-expanded', 'true');
      const panel = screen.getByTestId('detail-panel-project');
      expect(panel.id).toBe('detail-panel-project');
      expect(panel).toHaveAttribute('role', 'dialog');
      expect(panel).not.toHaveAttribute('aria-modal');
      expect(within(panel).getAllByRole('heading')).toHaveLength(1);
      expect(within(panel).getByRole('heading', { level: 2 })).toHaveTextContent(PROJECT.name);
      // The state the header has no room for: the former KT-1898 strip.
      expect(within(panel).getByRole('tab', { name: 'projects.panel.properties' })).toHaveAttribute('aria-selected', 'true');
      expect(within(panel).getByText('projects.master.dockerUp')).toBeInTheDocument();

      // The past runs the audit drawer listed.
      fireEvent.click(within(panel).getByRole('tab', { name: 'projects.panel.audits' }));
      fireEvent.click(await within(panel).findByTestId('audit-recap-chip-run-old'));
      expect(within(panel).getByTestId('audit-recap-history-count')).toHaveTextContent('1');

      fireEvent.keyDown(window, { key: 'Escape' });
      expect(screen.queryByTestId('detail-panel-project')).toBeNull();
      expect(details).toHaveAttribute('aria-expanded', 'false');
      expect(details).toHaveFocus();
    });

    it('opens on the past audits from the Audit tab\'s « previous audits » button', async () => {
      vi.mocked(projectsApi.auditHistory).mockResolvedValue([pastRun] as never);
      renderDetail();
      fireEvent.click(screen.getByRole('button', { name: 'projects.master.tab.audit' }));
      fireEvent.click(await screen.findByTestId('audit-recap-toggle'));
      const panel = screen.getByTestId('detail-panel-project');
      expect(within(panel).getByRole('tab', { name: 'projects.panel.audits' })).toHaveAttribute('aria-selected', 'true');
      expect(await within(panel).findByTestId('audit-recap-chip-run-old')).toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'projects.panel.close' }));
      expect(screen.queryByTestId('detail-panel-project')).toBeNull();
    });
  });
});

// KT-1899 — one solid button per screen. jsdom applies no stylesheet, so the
// sections the tab hides with CSS are marked hidden before counting.
describe('ProjectCard — one solid action per tab', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clearCachedResources();
    localStorage.removeItem('kronn:projectDetailView');
    sessionStorage.clear();
  });

  const renderTab = (view: 'overview' | 'discussions' | 'audit' | 'docker' | 'docs', project: Project = PROJECT) => render(
    <ProjectCard
      project={project}
      dockerRunning
      detailMode
      isOpen
      onToggleOpen={noop}
      discussions={[]}
      driftStatus={undefined}
      agents={[]}
      allSkills={[]}
      mcpConfigs={[]}
      workflows={[]}
      configLanguage="fr"
      toast={vi.fn()}
      onNavigate={noop}
      onSetDiscPrefill={noop}
      onAutoRunDiscussion={noop}
      onOpenDiscussion={noop}
      onRefetch={noop}
      onRefetchDiscussions={noop}
      onRefetchSkills={noop}
      onRefetchDrift={noop}
      location={{ view }}
      onLocationChange={noop}
    />,
  );

  /** What the reader sees on `view`: the header and that tab's section only. */
  const shownTab = (container: HTMLElement, view: string): HTMLElement => {
    container.querySelectorAll<HTMLElement>(`.project-detail-section:not([data-project-view="${view}"])`).forEach(el => { el.hidden = true; });
    if (view !== 'overview') container.querySelectorAll<HTMLElement>('.project-detail-overview').forEach(el => { el.hidden = true; });
    return container;
  };

  it('overview: the next audit step is the one solid button, a real Button', () => {
    const { container } = renderTab('overview');
    const primary = expectOnePrimary('docState.action.openAudit', shownTab(container, 'overview'));
    expect(primary).toHaveClass('ui-button');
    expect(primary).toHaveAttribute('data-testid', 'project-audit-next-action');
  });

  it('discussions tab: New discussion is the one solid button; the header step turns neutral', () => {
    const { container } = renderTab('discussions');
    expectOnePrimary('disc.newTitle', shownTab(container, 'discussions'));
    expect(screen.getByTestId('project-audit-next-action')).toHaveAttribute('data-variant', 'neutral');
  });

  it('audit tab: launching the audit is the one solid button', async () => {
    const { container } = renderTab('audit');
    await screen.findByTestId('audit-timeline-launch');
    const primary = expectOnePrimary(/.+/, shownTab(container, 'audit'));
    expect(primary).toHaveAttribute('data-testid', 'audit-timeline-launch');
  });

  it('docker tab: the header step leaves the solid place to the panel\'s Start all', () => {
    const { container } = renderTab('docker');
    expect(screen.getByTestId('project-audit-next-action')).toHaveAttribute('data-variant', 'neutral');
    expect(visibleSolidButtons(shownTab(container, 'docker'))).toHaveLength(0);
  });

  it('a tab without its own main action keeps the header step solid', () => {
    const { container } = renderTab('docs');
    expectOnePrimary('docState.action.openAudit', shownTab(container, 'docs'));
  });
});
