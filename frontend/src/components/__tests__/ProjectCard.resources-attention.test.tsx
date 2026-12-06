// ProjectCard — the "AI & automation" tab carries the number of items waiting
// for a decision and hands the panel the links it needs (Git tab, keys page).

import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { buildApiMock } from '../../test/apiMock';
import { listing, resource } from './repositoryResourceFixtures';

const repositoryResources = vi.hoisted(() => vi.fn());

vi.mock('../../lib/api', () => buildApiMock({ projects: { repositoryResources } }));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) => (args.length ? `${key} ${args.map(String).join(' ')}` : key),
  }),
}));
vi.mock('../../hooks/useMediaQuery', () => ({ useIsMobile: () => false }));

import { ProjectCard } from '../ProjectCard';
import type { Project } from '../../types/generated';

const noop = () => {};
const PROJECT: Project = {
  id: 'p-1',
  name: 'demo',
  path: '/repos/demo',
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

function renderCard(onNavigate = noop) {
  return render(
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
}

describe('ProjectCard — AI & automation tab', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.setItem('kronn:projectDetailView', 'resources');
  });

  it('shows how many items are waiting for a decision once the tab has loaded', async () => {
    repositoryResources.mockResolvedValue(listing({
      resources: [
        resource({ id: 'a', name: 'Clash', kind: 'workflow', status: 'conflict' }),
        resource({ id: 'b', name: 'Fresh', kind: 'quick_exec', status: 'repository_only' }),
        resource({ id: 'c', name: 'Same', kind: 'quick_prompt', status: 'up_to_date' }),
      ],
    }));
    renderCard();

    const tab = screen.getByRole('button', { name: /projects\.master\.tab\.resources/ });
    await waitFor(() => expect(within(tab).getByText('2')).toHaveClass('project-detail-tab-count'));
    // The badge counts what « Dans le dépôt » holds: the tab lands there.
    expect(screen.getByRole('tab', { name: 'projects.instructions.inRepository' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.queryByTestId('project-instructions')).toBeNull();
  });

  it('opens on the instructions that apply when nothing needs handling, read-only, with « Gérer » to the management place (KT-1924)', async () => {
    const onNavigate = vi.fn();
    repositoryResources.mockResolvedValue(listing({ resources: [] }));
    renderCard(onNavigate);

    const applying = await screen.findByRole('tab', { name: 'projects.instructions.applying' });
    await waitFor(() => expect(repositoryResources).toHaveBeenCalled());
    expect(applying).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('project-instructions')).toBeInTheDocument();
    const manage = screen.getByTestId('project-instructions-manage');
    expect(manage.getAttribute('href')).toMatch(/^\/workflows\/skills\?project=/);
    fireEvent.click(manage);
    expect(onNavigate).toHaveBeenCalledWith(expect.stringMatching(/^instructions:/));

    fireEvent.click(screen.getByRole('tab', { name: 'projects.instructions.inRepository' }));
    expect(screen.queryByTestId('project-instructions')).toBeNull();
    expect(await screen.findByRole('tab', { name: /tab\.automation/ })).toBeInTheDocument();
  });

  it('shows no count when nothing needs a decision', async () => {
    repositoryResources.mockResolvedValue(listing({
      resources: [resource({ id: 'c', name: 'Same', kind: 'quick_prompt', status: 'up_to_date' })],
    }));
    renderCard();

    await screen.findByRole('tablist');
    const tab = screen.getByRole('button', { name: /projects\.master\.tab\.resources/ });
    expect(tab.querySelector('.project-detail-tab-count')).toBeNull();
  });

  it('opens the Git tab from the uncommitted-files banner and the keys page from the approval sheet', async () => {
    const onNavigate = vi.fn();
    repositoryResources.mockResolvedValue(listing({
      uncommitted_managed_paths: ['kronn/a.md'],
      resources: [resource({
        id: 'qe-1', name: 'Lint', kind: 'quick_exec', status: 'approval_required',
        required_secrets: [{ name: 'GITHUB_TOKEN', configured: false }],
      })],
    }));
    renderCard(onNavigate);

    // KT-1924 — something needs handling in the repository: the tab opens on it.
    await waitFor(() => expect(screen.getByRole('tab', { name: 'projects.instructions.inRepository' }))
      .toHaveAttribute('aria-selected', 'true'));
    // "To handle" is per sub-tab: the automation lives under its own tab.
    fireEvent.click(await screen.findByRole('tab', { name: /tab\.automation/ }));
    const toHandle = within(await screen.findByTestId('repository-attention'));
    fireEvent.click(toHandle.getByRole('button', { name: 'projects.repositoryResources.action.approve' }));
    fireEvent.click(await screen.findByRole('button', { name: 'projects.repositoryResources.approve.addKey' }));
    expect(onNavigate).toHaveBeenCalledWith('mcps');
    fireEvent.keyDown(document.body, { key: 'Escape' });

    fireEvent.click(screen.getByRole('button', { name: 'projects.repositoryResources.banner.openGit' }));
    expect(localStorage.getItem('kronn:projectDetailView')).toBe('git');
    expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
  });
});
