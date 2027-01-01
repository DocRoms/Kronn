import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import fr from '../../lib/i18n/locales/fr';
import { link, listing, resource, skill } from './repositoryResourceFixtures';
import type { RepositoryBundle } from '../../types/generated';

// vitest blanks CSS modules (`css: false`), so read the stylesheets as text.
const stylesheet = (name: string) => readFileSync(join(import.meta.dirname, '..', name), 'utf-8');
const panelCss = stylesheet('ProjectRepositoryResourcesPanel.css');
const sheetsCss = stylesheet('RepositoryResourceSheets.css');
const foldCss = stylesheet('FilterFold.css');

const repositoryResources = vi.hoisted(() => vi.fn());
const repositoryResourceComparison = vi.hoisted(() => vi.fn());
const publishRepositoryResource = vi.hoisted(() => vi.fn());
const importRepositoryResource = vi.hoisted(() => vi.fn());
const approveRepositoryResource = vi.hoisted(() => vi.fn());
const useNativeSkill = vi.hoisted(() => vi.fn());
const copyNativeSkill = vi.hoisted(() => vi.fn());
const setDefaultSkills = vi.hoisted(() => vi.fn());
const quickExecsList = vi.hoisted(() => vi.fn());
const quickExecsDelete = vi.hoisted(() => vi.fn());
const repositoryBundleContent = vi.hoisted(() => vi.fn());
const publishRepositoryBundle = vi.hoisted(() => vi.fn());
const saveRepositorySettings = vi.hoisted(() => vi.fn());

vi.mock('../../lib/api', () => ({
  projects: {
    repositoryResources,
    repositoryResourceComparison,
    publishRepositoryResource,
    importRepositoryResource,
    approveRepositoryResource,
    useNativeSkill,
    copyNativeSkill,
    setDefaultSkills,
    repositoryBundleContent,
    publishRepositoryBundle,
    saveRepositorySettings,
  },
  quickExecs: { list: quickExecsList, delete: quickExecsDelete },
  quickApis: { list: vi.fn(), delete: vi.fn() },
  quickPrompts: { list: vi.fn(), delete: vi.fn() },
  workflows: { get: vi.fn(), delete: vi.fn() },
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    // "key" alone, or "key:arg|arg" so a test can see what a sentence was given.
    t: (key: string, ...args: Array<string | number>) => (args.length > 0 ? `${key}:${args.join('|')}` : key),
  }),
}));

// The dialog has its own tests: here, what the panel opens it with.
vi.mock('../ArtifactImportDialog', () => ({
  ArtifactImportDialog: ({ initialBundle, initialProjectId }: { initialBundle?: { content: string; filename: string; origin: unknown; update_copy?: string }; initialProjectId?: string }) => (
    <div role="dialog" data-testid="artifact-import" data-project={initialProjectId} data-update={initialBundle?.update_copy} data-file={initialBundle?.filename}
      data-origin={JSON.stringify(initialBundle?.origin)}>{initialBundle?.content}</div>
  ),
}));

import { ProjectRepositoryResourcesPanel } from '../ProjectRepositoryResourcesPanel';
import { ApiRequestError } from '../../lib/apiRequestError';

const R = 'projects.repositoryResources.';
const rowOf = (name: string) => screen.getByRole('button', { name }).closest('[role="row"]') as HTMLElement;
const actionIn = (row: HTMLElement, action: string) => within(row).getByRole('button', { name: `${R}action.${action}` });
const openTab = (tab: string) => fireEvent.click(screen.getByRole('tab', { name: new RegExp(`tab\\.${tab}`) }));
// The "available in Kronn, not in this project" catalog is folded until opened.
const named = (key: string) => new RegExp(`${R}${key}`.replace(/\./g, '\\.'));
const catalogToggle = () => screen.getByRole('button', { name: named('skills.available') });
const openCatalog = () => fireEvent.click(catalogToggle());

async function show(data = listing(), props: Partial<Parameters<typeof ProjectRepositoryResourcesPanel>[0]> = {}) {
  repositoryResources.mockResolvedValue(data);
  const view = render(<ProjectRepositoryResourcesPanel projectId="project-1" {...props} />);
  await screen.findByRole('tablist');
  return view;
}

describe('ProjectRepositoryResourcesPanel', () => {
  beforeEach(() => {
    [repositoryResources, repositoryResourceComparison, publishRepositoryResource, importRepositoryResource,
      approveRepositoryResource, useNativeSkill, copyNativeSkill, setDefaultSkills, quickExecsList,
      quickExecsDelete].forEach(mock => mock.mockReset());
    repositoryResourceComparison.mockResolvedValue({ files: [], file_diffs: [], field_diff: [] });
    publishRepositoryResource.mockResolvedValue({});
    importRepositoryResource.mockResolvedValue({});
    localStorage.removeItem('kronn:projectRepositoryResourcesTab');
    localStorage.removeItem('kronn:projectRepositoryCatalogOpen:project-1');
    localStorage.removeItem('kronn:projectRepositoryCatalogOpen:project-2');
  });

  describe('skill folders and the kronn/ explanation', () => {
    it('lists the native skill folders, then a folded "Share with the repository" block', async () => {
      await show(listing({
        kronn_exists: false,
        skill_roots: [
          { path: '.agents/skills', skill_count: 3 },
          { path: '.github/skills', skill_count: 1 },
        ],
      }));

      const roots = screen.getByTestId('project-skill-roots');
      expect(within(roots).getByText('.agents/skills/')).toBeInTheDocument();
      expect(within(roots).getByText('.github/skills/')).toBeInTheDocument();
      expect(within(roots).getByText(`${R}skillRoots.count:3`)).toBeInTheDocument();
      const share = screen.getByTestId('repository-share');
      expect(share.tagName).toBe('DETAILS');
      expect(share).not.toHaveAttribute('open');
      expect(within(share).getByText(`${R}share.title`)).toBeInTheDocument();
      expect(within(share).getByText(`${R}share.missing`)).toBeInTheDocument();
    });

    it('says what kronn/ is for once unfolded: versioning, cloning, approval, sub-folders', async () => {
      await show(listing({ kronn_exists: false }));

      expect(screen.getByText(`${R}skillRoots.none`)).toBeInTheDocument();
      const share = screen.getByTestId('repository-share');
      for (const sentence of ['purpose', 'approval', 'subprojects']) {
        expect(within(share).getByText(`${R}share.${sentence}`)).toBeInTheDocument();
      }
    });

    it('is not offered once kronn/ exists, nor where the repository cannot be written', async () => {
      const view = await show(listing({ kronn_exists: true }));
      expect(screen.queryByTestId('repository-share')).not.toBeInTheDocument();
      view.unmount();

      await show(listing({ kronn_exists: false, can_write_repository: false, can_write_repository_reason: 'kronn_path_is_file' }));
      expect(screen.queryByTestId('repository-share')).not.toBeInTheDocument();
    });

    it('words the explanation in French with the four points the team asked for', () => {
      const body = [fr[`${R}share.purpose`], fr[`${R}share.approval`], fr[`${R}share.subprojects`]].join(' ');
      expect(fr[`${R}share.title`]).toBe('Partager avec le dépôt (kronn/)');
      expect(body).toMatch(/versionner dans le dépôt les skills, actions rapides CLI et workflows/);
      expect(body).toMatch(/clonant/);
      expect(body).toMatch(/approbation/);
      expect(body).toMatch(/sous-projets/);
    });

    it('keeps the block discreet: muted, current text size, no box', () => {
      expect(panelCss).toMatch(/\.rr-share \{[^}]*color: var\(--kr-text-muted\)[^}]*font-size: var\(--kr-fs-sm\)/);
      expect(panelCss).not.toMatch(/\.rr-share[^{]*\{[^}]*font-size: (1[2-9]|2\d)px/);
      expect(panelCss).not.toMatch(/\.rr-share \{[^}]*border:/);
      expect(panelCss).toMatch(/\.project-repository-resources \{[^}]*font-size: var\(--kr-fs-sm\)/);
    });
  });

  describe('catalog grid', () => {
    const everyState = listing({
      resources: [
        resource({ id: 'k', name: 'Only Kronn', kind: 'quick_prompt', status: 'kronn_only', repository_paths: ['kronn/prompts/only-kronn.md'] }),
        resource({ id: 'repository:quick_exec:r', name: 'Only Repo', kind: 'quick_exec', status: 'repository_only', repository_paths: ['kronn/quick-execs/only-repo.yaml'] }),
        resource({ id: 'rn', name: 'Repo Newer', kind: 'workflow', status: 'repository_newer' }),
        resource({ id: 'kn', name: 'Kronn Newer', kind: 'workflow', status: 'kronn_newer' }),
        resource({ id: 'cf', name: 'Two Versions', kind: 'quick_api', status: 'conflict' }),
        resource({ id: 'ap', name: 'Needs Approval', kind: 'quick_exec', status: 'approval_required' }),
        resource({ id: 'ok', name: 'Same', kind: 'quick_prompt', status: 'up_to_date', repository_paths: ['kronn/prompts/same.md'] }),
      ],
    });

    it('shows Dépôt | Synchro | Kronn | Action with one primary action per state', async () => {
      await show(everyState);
      openTab('automation');

      for (const column of ['repository', 'sync', 'kronn', 'action']) {
        expect(screen.getByRole('columnheader', { name: `${R}columns.${column}` })).toBeInTheDocument();
      }
      const expected: Record<string, string> = {
        'Only Kronn': 'publish',
        'Only Repo': 'import',
        'Repo Newer': 'update_kronn',
        'Kronn Newer': 'update_repository',
        'Two Versions': 'compare',
        'Needs Approval': 'approve',
      };
      for (const [name, action] of Object.entries(expected)) {
        const row = rowOf(name);
        expect(within(row).getByText(`${R}status.${row.dataset['state']}`)).toBeInTheDocument();
        expect(actionIn(row, action)).toBeInTheDocument();
        expect(row.querySelectorAll('.rr-action')).toHaveLength(1);
      }
    });

    it('offers no button when everything is identical, only a discreet "Voir"', async () => {
      await show(everyState);
      openTab('automation');

      const row = rowOf('Same');
      expect(within(row).getByText(`${R}status.up_to_date`)).toBeInTheDocument();
      expect(row.querySelector('.rr-action')).toBeNull();
      expect(actionIn(row, 'view')).toBeInTheDocument();
    });

    it('prints the full path, keeps it in the tooltip and offers to copy it', async () => {
      await show(everyState);
      openTab('automation');

      const path = within(rowOf('Same')).getByTitle('kronn/prompts/same.md');
      expect(path).toHaveTextContent('kronn/prompts/same.md');
      expect(rowOf('Same').querySelector('.rr-origin')).toHaveTextContent('kronn/');
      expect(within(rowOf('Same')).getByRole('button', { name: `${R}copyPath` })).toBeInTheDocument();
    });

    it('shows the target path of a missing file, dotted, with "will be created"', async () => {
      await show(everyState);
      openTab('automation');

      const row = rowOf('Only Kronn');
      expect(within(row).getByTitle('kronn/prompts/only-kronn.md').closest('.rr-path')).toHaveAttribute('data-pending');
      expect(within(row).getByText(`${R}willBeCreated`)).toBeInTheDocument();
      expect(within(row).queryByRole('button', { name: `${R}copyPath` })).not.toBeInTheDocument();
    });

    it('groups automations by kind and remembers the sub-tab', async () => {
      const first = await show(listing({
        skills_present: [skill({ id: 'rust', name: 'Rust', status: 'up_to_date', repository_paths: ['kronn/skills/rust/SKILL.md'] })],
        skills_available: [skill({ id: 'custom-review', name: 'Review', provenance: 'kronn', status: 'kronn_only' })],
        resources: [
          resource({ id: 'wf', name: 'Nightly', kind: 'workflow', status: 'up_to_date' }),
          resource({ id: 'qp', name: 'Review ticket', kind: 'quick_prompt', status: 'up_to_date' }),
          resource({ id: 'art', name: 'Dashboard', kind: 'artifact', status: 'up_to_date', repository_paths: ['kronn/artifacts/dashboard/index.html'] }),
        ],
      }));

      expect(screen.getByText('Rust')).toBeInTheDocument();
      expect(screen.queryByText('Review')).not.toBeInTheDocument();
      openCatalog();
      expect(screen.getByText('Review')).toBeInTheDocument();
      expect(screen.getByRole('tab', { name: new RegExp(`tab\\.skills 1`) })).toHaveAttribute('aria-selected', 'true');
      openTab('automation');
      expect(screen.getByText('Nightly')).toBeInTheDocument();
      expect(document.querySelector('[data-resource-kind="workflow"]')).toBeInTheDocument();
      expect(document.querySelector('[data-resource-kind="quick_prompt"]')).toBeInTheDocument();
      expect(screen.getByRole('tab', { name: new RegExp('tab\\.automation 2') })).toBeInTheDocument();
      openTab('artifacts');
      expect(screen.getByText('Dashboard')).toBeInTheDocument();
      first.unmount();

      await show(listing({ resources: [resource({ id: 'art', name: 'Dashboard', kind: 'artifact', status: 'up_to_date' })] }));
      expect(screen.getByRole('tab', { name: new RegExp('tab\\.artifacts 1') })).toHaveAttribute('aria-selected', 'true');
    });

    it('filters by where a resource lives and searches the name and the path', async () => {
      await show(everyState);
      openTab('automation');

      fireEvent.click(screen.getByRole('button', { name: new RegExp(`${R}filter.kronn`) }));
      expect(screen.getByText('Only Kronn')).toBeInTheDocument();
      expect(screen.queryByText('Only Repo')).not.toBeInTheDocument();
      expect(screen.queryByText('Same')).not.toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: new RegExp(`${R}filter.both`) }));
      expect(screen.getByText('Same')).toBeInTheDocument();
      expect(screen.queryByText('Only Kronn')).not.toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: new RegExp(`${R}filter.all`) }));
      fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'quick-execs/only-repo' } });
      expect(screen.getByText('Only Repo')).toBeInTheDocument();
      expect(screen.queryByText('Same')).not.toBeInTheDocument();
      fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'no such thing' } });
      expect(screen.getByText(`${R}emptyFiltered`)).toBeInTheDocument();
    });
  });

  describe('"À traiter" block', () => {
    it('is hidden when nothing needs a decision', async () => {
      const onAttentionChange = vi.fn();
      await show(listing({
        resources: [
          resource({ id: 'ok', name: 'Same', kind: 'quick_prompt', status: 'up_to_date' }),
          resource({ id: 'k', name: 'Private', kind: 'quick_prompt', status: 'kronn_only' }),
        ],
      }), { onAttentionChange });

      expect(screen.queryByTestId('repository-attention')).not.toBeInTheDocument();
      await waitFor(() => expect(onAttentionChange).toHaveBeenCalledWith(0));
    });

    it('sorts by urgency, states each case in a sentence and counts per sub-tab', async () => {
      const onAttentionChange = vi.fn();
      await show(listing({
        skills_present: [
          skill({ id: 'repository:lint', name: 'Lint', provenance: 'repository', status: 'native_skill', repository_paths: ['.claude/skills/lint/SKILL.md'] }),
        ],
        resources: [
          resource({ id: 'n', name: 'Fresh', kind: 'quick_exec', status: 'repository_only' }),
          resource({ id: 'l', name: 'Late', kind: 'workflow', status: 'kronn_newer' }),
          resource({ id: 'a', name: 'Waiting', kind: 'quick_exec', status: 'approval_required' }),
          resource({ id: 'c', name: 'Clash', kind: 'workflow', status: 'conflict' }),
        ],
      }), { onAttentionChange });
      openTab('automation');

      const block = screen.getByTestId('repository-attention');
      const items = within(block).getAllByRole('listitem');
      expect(items.map(item => item.dataset['reason'])).toEqual(['conflict', 'approval', 'late', 'new']);
      expect(items[0]).toHaveTextContent(`${R}attention.conflict:Clash`);
      expect(within(items[0]).getByRole('button', { name: `${R}action.compare` })).toBeInTheDocument();
      expect(within(items[1]).getByRole('button', { name: `${R}action.approve` })).toBeInTheDocument();
      expect(within(items[2]).getByRole('button', { name: `${R}action.update_repository` })).toBeInTheDocument();
      expect(items[2]).toHaveTextContent(`${R}attention.kronnNewer:Late`);
      expect(within(screen.getByRole('tab', { name: /tab\.skills/ })).getByTitle(`${R}tab.todo:1`)).toBeInTheDocument();
      expect(within(screen.getByRole('tab', { name: /tab\.automation/ })).getByTitle(`${R}tab.todo:4`)).toBeInTheDocument();
      await waitFor(() => expect(onAttentionChange).toHaveBeenLastCalledWith(5));
    });

    it('is proper to each sub-tab: the automations never show the skills to process', async () => {
      await show(listing({
        skills_present: [
          skill({ id: 'repository:lint', name: 'Lint', provenance: 'repository', status: 'native_skill', repository_paths: ['.claude/skills/lint/SKILL.md'] }),
        ],
        resources: [resource({ id: 'l', name: 'Late', kind: 'workflow', status: 'kronn_newer' })],
      }));

      const skillsBlock = within(screen.getByTestId('repository-attention'));
      expect(skillsBlock.getByText(`${R}attention.nativeSkill:Lint`)).toBeInTheDocument();
      expect(skillsBlock.queryByText(/Late/)).not.toBeInTheDocument();

      openTab('automation');
      const automationBlock = within(screen.getByTestId('repository-attention'));
      expect(automationBlock.getByText(`${R}attention.kronnNewer:Late`)).toBeInTheDocument();
      expect(automationBlock.queryByText(/Lint/)).not.toBeInTheDocument();

      openTab('artifacts');
      expect(screen.queryByTestId('repository-attention')).not.toBeInTheDocument();
    });

    it('never lists suggested or unattached skills, and shows a count only above zero', async () => {
      const onAttentionChange = vi.fn();
      await show(listing({
        skills_present: [
          skill({ id: 'devops', name: 'DevOps', provenance: 'kronn', status: 'kronn_only', suggested: true, suggested_reason: 'Dockerfile', is_builtin: true }),
          skill({ id: 'typescript', name: 'TypeScript', provenance: 'repository', status: 'repository_only', repository_paths: ['.claude/skills/typescript/SKILL.md'] }),
        ],
        skills_available: [skill({ id: 'rust', name: 'Rust', provenance: 'kronn', status: 'kronn_only' })],
      }), { onAttentionChange });

      expect(screen.queryByTestId('repository-attention')).not.toBeInTheDocument();
      expect(within(screen.getByRole('tab', { name: /tab\.skills/ })).queryByTitle(/tab\.todo/)).not.toBeInTheDocument();
      await waitFor(() => expect(onAttentionChange).toHaveBeenLastCalledWith(0));
    });

    it('runs the same flow as the row action', async () => {
      await show(listing({ resources: [resource({ id: 'l', name: 'Late', kind: 'workflow', status: 'repository_newer' })] }));
      openTab('automation');

      fireEvent.click(within(screen.getByTestId('repository-attention')).getByRole('button', { name: `${R}action.update_kronn` }));

      expect(await screen.findByRole('dialog')).toHaveAttribute('data-testid', 'repository-transfer');
    });
  });

  describe('transfers announce their effect first', () => {
    it('writes to the repository only after the exact files and the commit to make are shown', async () => {
      await show(listing({
        kronn_exists: false,
        resources: [resource({
          id: 'qp-1', name: 'Review ticket', kind: 'quick_prompt', status: 'kronn_only',
          repository_paths: ['kronn/prompts/review-ticket.md'],
          write_preview: ['kronn/INDEX.md', 'kronn/prompts/review-ticket.md'],
        })],
      }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Review ticket'), 'publish'));
      const dialog = await screen.findByRole('dialog');
      expect(within(dialog).getByText(`${R}effect.write:kronn/INDEX.md, kronn/prompts/review-ticket.md`)).toBeInTheDocument();
      expect(within(dialog).getByText(`${R}effect.createsFolder`)).toBeInTheDocument();
      expect(within(dialog).getByText(`${R}effect.commitTodo`)).toBeInTheDocument();
      expect(within(dialog).getByText(`${R}effect.lossNone`)).toBeInTheDocument();
      expect(publishRepositoryResource).not.toHaveBeenCalled();

      repositoryResources.mockResolvedValue(listing({
        resources: [resource({ id: 'qp-1', name: 'Review ticket', kind: 'quick_prompt', status: 'up_to_date' })],
      }));
      fireEvent.click(within(dialog).getByRole('button', { name: `${R}action.publish` }));
      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'quick_prompt', id: 'qp-1', overwrite_repository_changes: false,
      }));
      await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    });

    it('cancels without calling the API, on Cancel and on Escape', async () => {
      await show(listing({ resources: [resource({ id: 'a', name: 'Fresh', kind: 'quick_exec', status: 'repository_only' })] }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Fresh'), 'import'));
      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'common.cancel' }));
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

      fireEvent.click(actionIn(rowOf('Fresh'), 'import'));
      await screen.findByRole('dialog');
      fireEvent.keyDown(document.body, { key: 'Escape' });
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
      expect(importRepositoryResource).not.toHaveBeenCalled();
    });

    it('says which connections a resource loaded from the repository still needs', async () => {
      repositoryResources.mockResolvedValue(listing({
        resources: [resource({ id: 'repository:quick_api:issues', name: 'Issues', slug: 'issues', kind: 'quick_api', status: 'repository_only' })],
      }));
      importRepositoryResource.mockImplementation(async (_id, _request, onNotes) => {
        onNotes?.([{
          reason: 'missing', kind: 'plugin_connection', owner_kind: 'quick_api', owner_id: 'qa-1', owner: 'Issues',
          step: null, part: null, shadow_id: null, connection_id: 'mcp-github/write', connection_label: null, plugin_name: 'GitHub',
          agent: null, expected_agent: null, decision_model: null, message: 'English sentence',
        }]);
        return {};
      });
      render(<ProjectRepositoryResourcesPanel projectId="project-1" />);
      await screen.findByRole('tablist');
      openTab('automation');
      fireEvent.click(actionIn(rowOf('Issues'), 'import'));
      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: `${R}action.import` }));
      expect(await screen.findByTestId('import-connection-followups')).toHaveTextContent('mcp-github/write');
    });

    it('loads a repository definition into Kronn, then asks for its approval as a separate step', async () => {
      const imported = listing({
        resources: [resource({ id: 'repository:quick_exec:lint', name: 'Lint', slug: 'lint', kind: 'quick_exec', status: 'repository_only' })],
      });
      const awaiting = listing({
        resources: [resource({ id: 'qe-1', name: 'Lint', slug: 'lint', kind: 'quick_exec', status: 'approval_required' })],
      });
      const approved = listing({
        resources: [resource({ id: 'qe-1', name: 'Lint', slug: 'lint', kind: 'quick_exec', status: 'up_to_date', approved: true })],
      });
      repositoryResources
        .mockResolvedValueOnce(imported)
        .mockResolvedValueOnce(awaiting)
        .mockResolvedValueOnce(approved);
      approveRepositoryResource.mockResolvedValue({});
      quickExecsList.mockResolvedValue([{ id: 'qe-1', command: 'npm', args: ['run', 'lint'] }]);

      render(<ProjectRepositoryResourcesPanel projectId="project-1" />);
      await screen.findByRole('tablist');
      openTab('automation');
      fireEvent.click(actionIn(rowOf('Lint'), 'import'));
      const dialog = await screen.findByRole('dialog');
      expect(within(dialog).getByText(`${R}effect.needsApproval`)).toBeInTheDocument();
      fireEvent.click(within(dialog).getByRole('button', { name: `${R}action.import` }));
      await waitFor(() => expect(importRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'quick_exec', slug: 'lint', overwrite_kronn_changes: false,
      }, expect.any(Function)));

      await waitFor(() => expect(within(screen.getByTestId('repository-attention'))
        .getByRole('button', { name: `${R}action.approve` })).toBeInTheDocument());
      expect(approveRepositoryResource).not.toHaveBeenCalled();
    });
  });

  describe('Comparer et choisir', () => {
    const conflict = () => listing({
      resources: [resource({
        id: 'wf-1', name: 'Nightly', slug: 'nightly', kind: 'workflow', status: 'conflict',
        repository_paths: ['kronn/workflows/nightly.yaml'],
        repository_updated_at: '2026-09-01T10:00:00Z', repository_updated_by: 'Ada',
        kronn_updated_at: '2026-09-02T08:00:00Z',
      })],
    });
    const NIGHTLY_DIFF = '--- repository\n+++ Kronn\n@@ -1,2 +1,2 @@\n name: nightly\n-cron: 0 3 * * *\n+cron: 0 4 * * *\n';
    const nightlyComparison = () => ({
      files: [{
        path: 'kronn/workflows/nightly.yaml',
        repository: 'name: nightly\ncron: 0 3 * * *\n',
        kronn: 'name: nightly\ncron: 0 4 * * *\n',
        truncated: false,
      }],
      diff: NIGHTLY_DIFF,
      file_diffs: [{ path: 'kronn/workflows/nightly.yaml', diff: NIGHTLY_DIFF }],
      field_diff: [{ field: 'trigger.schedule', repository: '0 3 * * *', kronn: '0 4 * * *' }],
    });

    async function openCompare(data = conflict()) {
      repositoryResourceComparison.mockResolvedValue(nightlyComparison());
      await show(data);
      openTab('automation');
      fireEvent.click(actionIn(rowOf('Nightly'), 'compare'));
      const dialog = within(await screen.findByRole('dialog'));
      await waitFor(() => expect(screen.queryByTestId('repository-compare-loading')).not.toBeInTheDocument());
      return dialog;
    }

    it('shows both sides, what differs by field, then the text, and closes on Escape', async () => {
      const dialog = await openCompare();

      expect(dialog.getByText('kronn/workflows/nightly.yaml', { selector: 'dd code' })).toBeInTheDocument();
      expect(dialog.getByText('Ada')).toBeInTheDocument();
      expect(dialog.getByText('trigger.schedule')).toBeInTheDocument();
      expect(dialog.getByText('0 3 * * *', { selector: 'td code' })).toBeInTheDocument();
      expect(dialog.getByText('0 4 * * *', { selector: 'td code' })).toBeInTheDocument();
      expect(dialog.getByText('-cron: 0 3 * * *')).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.side` }));
      expect(document.querySelector('.rr-diff[data-mode="side"]')).toBeInTheDocument();

      fireEvent.keyDown(document.body, { key: 'Escape' });
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });

    it('asks for the differences only when the sheet opens, once, for that resource', async () => {
      repositoryResourceComparison.mockResolvedValue(nightlyComparison());
      await show(conflict());
      openTab('automation');
      expect(repositoryResourceComparison).not.toHaveBeenCalled();

      fireEvent.click(actionIn(rowOf('Nightly'), 'compare'));
      await screen.findByRole('dialog');
      await waitFor(() => expect(screen.queryByTestId('repository-compare-loading')).not.toBeInTheDocument());

      expect(repositoryResourceComparison).toHaveBeenCalledTimes(1);
      expect(repositoryResourceComparison).toHaveBeenCalledWith('project-1', 'workflow', 'wf-1');
    });

    it('shows a loading state, and holds both "keep" buttons, until the differences arrive', async () => {
      let resolve: (value: ReturnType<typeof nightlyComparison>) => void = () => {};
      repositoryResourceComparison.mockReturnValue(new Promise(done => { resolve = done; }));
      await show(conflict());
      openTab('automation');
      fireEvent.click(actionIn(rowOf('Nightly'), 'compare'));

      const dialog = within(await screen.findByRole('dialog'));
      expect(screen.getByTestId('repository-compare-loading')).toBeInTheDocument();
      expect(dialog.getByText(`${R}compare.loading`)).toBeInTheDocument();
      expect(dialog.queryByText('-cron: 0 3 * * *')).not.toBeInTheDocument();
      expect(dialog.queryByText(`${R}compare.noDiff`)).not.toBeInTheDocument();
      expect(dialog.getByRole('button', { name: `${R}compare.keepRepository` })).toBeDisabled();
      expect(dialog.getByRole('button', { name: `${R}compare.keepKronn` })).toBeDisabled();

      resolve(nightlyComparison());
      expect(await dialog.findByText('-cron: 0 3 * * *')).toBeInTheDocument();
      expect(screen.queryByTestId('repository-compare-loading')).not.toBeInTheDocument();
      expect(dialog.getByRole('button', { name: `${R}compare.keepRepository` })).toBeEnabled();
      expect(dialog.getByRole('button', { name: `${R}compare.keepKronn` })).toBeEnabled();
    });

    it('says when the differences could not be loaded and tries again on request', async () => {
      repositoryResourceComparison.mockRejectedValueOnce(new Error('boom'));
      repositoryResourceComparison.mockResolvedValueOnce(nightlyComparison());
      await show(conflict());
      openTab('automation');
      fireEvent.click(actionIn(rowOf('Nightly'), 'compare'));

      const dialog = within(await screen.findByRole('dialog'));
      expect(await dialog.findByRole('alert')).toHaveTextContent(`${R}compare.loadFailed`);
      expect(dialog.queryByText(`${R}compare.noDiff`)).not.toBeInTheDocument();

      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.retry` }));
      expect(await dialog.findByText('-cron: 0 3 * * *')).toBeInTheDocument();
      expect(dialog.queryByRole('alert')).not.toBeInTheDocument();
      expect(repositoryResourceComparison).toHaveBeenCalledTimes(2);
    });

    it('asks for the content of a row whose two sides agree, and has no diff to offer', async () => {
      const same = 'name: same\n';
      repositoryResourceComparison.mockResolvedValue({
        files: [{ path: 'kronn/prompts/same.md', repository: same, kronn: same, truncated: false }],
        file_diffs: [],
        field_diff: [],
      });
      await show(listing({ resources: [resource({ id: 'ok', name: 'Same', kind: 'quick_prompt', status: 'up_to_date' })] }));
      openTab('automation');
      expect(repositoryResourceComparison).not.toHaveBeenCalled();

      fireEvent.click(rowOf('Same'));
      const dialog = within(await screen.findByRole('dialog'));

      expect(await dialog.findByText(`${R}compare.noDiff`)).toBeInTheDocument();
      expect(repositoryResourceComparison).toHaveBeenCalledTimes(1);
      expect(repositoryResourceComparison).toHaveBeenCalledWith('project-1', 'quick_prompt', 'ok');
    });

    it('keeping the repository overwrites Kronn and says so beforehand', async () => {
      const dialog = await openCompare();

      expect(dialog.getByText(new RegExp(`${R}compare.keepRepositoryEffect`))).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.keepRepository` }));

      await waitFor(() => expect(importRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'workflow', slug: 'nightly', overwrite_kronn_changes: true,
      }, expect.any(Function)));
      expect(publishRepositoryResource).not.toHaveBeenCalled();
    });

    it('keeping Kronn overwrites the named repository file', async () => {
      const dialog = await openCompare();

      expect(dialog.getByText(new RegExp(`${R}compare.keepKronnEffect:kronn/workflows/nightly.yaml`))).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.keepKronn` }));

      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'workflow', id: 'wf-1', overwrite_repository_changes: true,
      }));
    });

    it('asks whether the files keep the values they hold before writing them (KT-1820)', async () => {
      const held = resource({ id: 'page-1', name: 'Board', kind: 'artifact', status: 'kronn_newer', values_to_choose: true });
      await show(listing({ resources: [held] }));
      openTab('artifact');
      fireEvent.click((await screen.findAllByRole('button', { name: `${R}action.update_repository` }))[0]!);
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByText('refusal.resourceValuesToChoose')).toBeInTheDocument();
      expect(publishRepositoryResource).not.toHaveBeenCalled();
      fireEvent.click(dialog.getByRole('button', { name: `${R}values.remove` }));
      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'artifact', id: 'page-1', overwrite_repository_changes: false, carry_values: false,
      }));
    });

    it('merging by hand changes nothing and refreshes on demand', async () => {
      const dialog = await openCompare();

      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.merge` }));
      expect(dialog.getByText(`${R}compare.mergeSteps:kronn/workflows/nightly.yaml`)).toBeInTheDocument();
      const calls = repositoryResources.mock.calls.length;
      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.refresh` }));
      await waitFor(() => expect(repositoryResources.mock.calls.length).toBe(calls + 1));
      expect(importRepositoryResource).not.toHaveBeenCalled();
      expect(publishRepositoryResource).not.toHaveBeenCalled();
    });

    it('turns "keep Kronn" off when the repository cannot be written', async () => {
      const dialog = await openCompare({ ...conflict(), can_write_repository: false });

      expect(dialog.getByRole('button', { name: `${R}compare.keepKronn` })).toBeDisabled();
      expect(dialog.getByRole('button', { name: `${R}compare.keepRepository` })).toBeEnabled();
    });

    it('opens the same sheet from a click on any row', async () => {
      await show(listing({ resources: [resource({ id: 'ok', name: 'Same', kind: 'quick_prompt', status: 'up_to_date' })] }));
      openTab('automation');

      fireEvent.click(rowOf('Same'));
      expect(await screen.findByRole('dialog')).toHaveAttribute('data-testid', 'repository-compare');
      fireEvent.keyDown(document.body, { key: 'Escape' });
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });
  });

  describe('Relire et approuver', () => {
    const awaiting = () => listing({
      resources: [resource({
        id: 'qe-1', name: 'Lint', slug: 'lint', kind: 'quick_exec', status: 'approval_required',
        repository_paths: ['kronn/quick-execs/lint.yaml'],
        repository_updated_at: '2026-09-01T10:00:00Z', repository_updated_by: 'Ada',
        required_secrets: [{ name: 'GITHUB_TOKEN', configured: false }, { name: 'NPM_TOKEN', configured: true }],
      })],
    });

    it('shows what will run, the keys and their state, and approves this version only', async () => {
      quickExecsList.mockResolvedValue([{ id: 'qe-1', command: 'npm', args: ['run', 'lint'] }]);
      approveRepositoryResource.mockResolvedValue({});
      const onAddKey = vi.fn();
      await show(awaiting(), { onAddKey });
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Lint'), 'approve'));
      const dialog = within(await screen.findByRole('dialog'));
      expect(await dialog.findByText('npm')).toBeInTheDocument();
      expect(dialog.getByText('run')).toBeInTheDocument();
      expect(dialog.getByText(`${R}execution.folder.project`)).toBeInTheDocument();
      expect(dialog.getByText('Ada')).toBeInTheDocument();
      expect(dialog.getByText(`${R}approve.keyMissing`)).toBeInTheDocument();
      expect(dialog.getByText(`${R}approve.keyConfigured`)).toBeInTheDocument();
      expect(dialog.getAllByRole('button', { name: `${R}approve.addKey` })).toHaveLength(1);

      fireEvent.click(dialog.getByRole('button', { name: `${R}approve.addKey` }));
      expect(onAddKey).toHaveBeenCalledTimes(1);

      fireEvent.click(dialog.getByRole('button', { name: `${R}approve.confirm` }));
      await waitFor(() => expect(approveRepositoryResource).toHaveBeenCalledWith('project-1', { kind: 'quick_exec', id: 'qe-1' }));
    });

    it('refuses only after a confirmation, removing the Kronn copy and nothing else', async () => {
      quickExecsList.mockResolvedValue([]);
      quickExecsDelete.mockResolvedValue(undefined);
      await show(awaiting());
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Lint'), 'approve'));
      const dialog = within(await screen.findByRole('dialog'));
      fireEvent.click(dialog.getByRole('button', { name: `${R}approve.reject` }));
      expect(quickExecsDelete).not.toHaveBeenCalled();
      expect(dialog.getByText(`${R}approve.rejectConfirm:Lint`)).toBeInTheDocument();

      fireEvent.click(dialog.getByRole('button', { name: `${R}approve.rejectAction` }));
      await waitFor(() => expect(quickExecsDelete).toHaveBeenCalledWith('qe-1'));
      expect(publishRepositoryResource).not.toHaveBeenCalled();
    });

    it('never offers a bulk approval', async () => {
      await show(awaiting());

      expect(screen.queryByRole('button', { name: /approveAll|approve\.all/i })).not.toBeInTheDocument();
    });
  });

  describe('Tout aligner', () => {
    const mixed = () => listing({
      resources: [
        resource({ id: 'a', name: 'Alpha private', slug: 'alpha', kind: 'quick_prompt', status: 'kronn_only' }),
        resource({ id: 'repository:quick_prompt:bravo', name: 'Bravo repo', slug: 'bravo', kind: 'quick_prompt', status: 'repository_only' }),
        resource({ id: 'c', name: 'Charlie late', slug: 'charlie', kind: 'workflow', status: 'repository_newer' }),
        resource({ id: 'd', name: 'Delta ahead', slug: 'delta', kind: 'workflow', status: 'kronn_newer' }),
        resource({ id: 'e', name: 'Echo clash', slug: 'echo', kind: 'quick_api', status: 'conflict' }),
        resource({ id: 'f', name: 'Foxtrot waiting', slug: 'foxtrot', kind: 'quick_exec', status: 'approval_required' }),
      ],
    });

    it('recaps the late items in two lists, all ticked, and moves only the ticked lines', async () => {
      await show(mixed());
      openTab('automation');
      fireEvent.click(screen.getByRole('button', { name: `${R}alignAll:2` }));

      const dialog = within(await screen.findByRole('dialog'));
      const toKronn = within(dialog.getByRole('heading', { name: `${R}align.to_kronn` }).closest('section') as HTMLElement);
      const toRepository = within(dialog.getByRole('heading', { name: `${R}align.to_repository` }).closest('section') as HTMLElement);
      expect(toKronn.getAllByRole('checkbox')).toHaveLength(1);
      expect(toRepository.getAllByRole('checkbox')).toHaveLength(1);
      expect(dialog.queryByText(/Alpha private|Bravo repo|Echo clash|Foxtrot waiting/)).not.toBeInTheDocument();
      expect(dialog.getByText(`${R}align.excluded:2`)).toBeInTheDocument();
      dialog.getAllByRole('checkbox').forEach(box => expect(box).toBeChecked());

      fireEvent.click(toRepository.getByRole('checkbox', { name: /Delta ahead/ }));
      fireEvent.click(dialog.getByRole('button', { name: `${R}align.confirm:1` }));

      await waitFor(() => expect(importRepositoryResource).toHaveBeenCalledTimes(1));
      expect(importRepositoryResource).toHaveBeenCalledWith('project-1', { kind: 'workflow', slug: 'charlie', overwrite_kronn_changes: false }, expect.any(Function));
      expect(publishRepositoryResource).not.toHaveBeenCalled();
    });

    it('moves both directions when both are ticked', async () => {
      await show(mixed());
      openTab('automation');
      fireEvent.click(screen.getByRole('button', { name: `${R}alignAll:2` }));

      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: `${R}align.confirm:2` }));

      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledTimes(1));
      expect(publishRepositoryResource).toHaveBeenCalledWith('project-1', { kind: 'workflow', id: 'd', overwrite_repository_changes: false });
      expect(importRepositoryResource).toHaveBeenCalledWith('project-1', { kind: 'workflow', slug: 'charlie', overwrite_kronn_changes: false }, expect.any(Function));
    });

    it('is not shown at all when nothing is behind, so it never reads as a global state', async () => {
      await show(listing({
        skills_available: [skill({ id: 'rust', name: 'Rust', provenance: 'kronn', status: 'kronn_only' })],
        resources: [
          ...Array.from({ length: 79 }, (_, index) => resource({ id: `qe-${index}`, name: `Automation ${index}`, kind: 'quick_exec', status: 'kronn_only' })),
          resource({ id: 'same', name: 'Same', kind: 'workflow', status: 'up_to_date' }),
        ],
      }));
      openTab('automation');

      expect(screen.queryByTestId('align-all')).not.toBeInTheDocument();
      expect(screen.queryByRole('button', { name: /alignAll/ })).not.toBeInTheDocument();
      expect(document.querySelector('.rr-bulk')).toBeNull();
    });

    it('appears for what is really late only, never for attach suggestions', async () => {
      await show(listing({
        skills_present: [skill({ id: 'devops', name: 'DevOps', provenance: 'kronn', status: 'kronn_only', suggested: true, suggested_reason: 'Dockerfile' })],
        resources: [resource({ id: 'l', name: 'Late', kind: 'workflow', status: 'repository_newer' })],
      }));

      expect(screen.queryByTestId('align-all')).not.toBeInTheDocument();
      openTab('automation');
      expect(screen.getByTestId('repository-attention')).toBeInTheDocument();
      expect(screen.getByTestId('align-all')).toHaveTextContent(`${R}alignAll:1`);
    });

    it('counts only the items of the sub-tab being looked at', async () => {
      await show(listing({
        skills_present: [skill({ id: 'kept', name: 'Kept', status: 'repository_newer', repository_paths: ['kronn/skills/kept/SKILL.md'] })],
        resources: [resource({ id: 'l', name: 'Late', kind: 'workflow', status: 'kronn_newer' })],
      }));

      expect(screen.getByTestId('align-all')).toHaveTextContent(`${R}alignAll:1`);
      openTab('automation');
      expect(screen.getByTestId('align-all')).toHaveTextContent(`${R}alignAll:1`);
      openTab('artifacts');
      expect(screen.queryByTestId('align-all')).not.toBeInTheDocument();
    });

    it('is turned off, not hidden, when the only late items are repository writes that cannot happen', async () => {
      await show(listing({
        can_write_repository: false,
        can_write_repository_reason: 'repository_read_only',
        resources: [resource({ id: 'd', name: 'Delta ahead', kind: 'workflow', status: 'kronn_newer' })],
      }));
      openTab('automation');

      const button = screen.getByTestId('align-all');
      expect(button).toBeDisabled();
      expect(button).toHaveAttribute('title', `${R}banner.writeDisabled.title`);
    });

    it('turns off the "repository will be updated" part when the repository cannot be written', async () => {
      await show({ ...mixed(), can_write_repository: false });
      openTab('automation');

      expect(screen.getByRole('button', { name: `${R}alignAll:1` })).toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: `${R}alignAll:1` }));
      const dialog = within(await screen.findByRole('dialog'));
      const toRepository = within(dialog.getByRole('heading', { name: `${R}align.to_repository` }).closest('section') as HTMLElement);
      expect(toRepository.getByRole('checkbox', { name: /Delta ahead/ })).toBeDisabled();
      expect(toRepository.getByRole('checkbox', { name: /Delta ahead/ })).not.toBeChecked();
      expect(dialog.getByRole('button', { name: `${R}align.confirm:1` })).toBeEnabled();
    });

    it('opens in the middle of the screen, outside the card, with checkboxes of one size', () => {
      expect(sheetsCss).toMatch(/\.rr-modal-backdrop \{[^}]*align-items: center; justify-content: center/);
      expect(panelCss).toMatch(/\.rr-cell-select input\[type='checkbox'\],\s*\.rr-align-list input\[type='checkbox'\] \{[^}]*width: 16px; height: 16px/);
    });

    it('renders its dialog at the document root so no ancestor can pin it to a corner', async () => {
      const view = await show(mixed());
      openTab('automation');
      fireEvent.click(screen.getByRole('button', { name: `${R}alignAll:2` }));

      const dialog = await screen.findByRole('dialog');
      expect(view.container.contains(dialog)).toBe(false);
      expect(dialog.closest('.rr-modal-backdrop')?.parentElement).toBe(document.body);
    });
  });

  describe('banners', () => {
    it('counts the files changed and not committed, with a link to the Git tab', async () => {
      const onOpenGit = vi.fn();
      await show(listing({ uncommitted_managed_paths: ['kronn/a.md', 'kronn/b.md'] }), { onOpenGit });

      const banner = screen.getByText(`${R}banner.uncommitted:2`).closest('[role="status"]') as HTMLElement;
      fireEvent.click(within(banner).getByRole('button', { name: `${R}banner.openGit` }));
      expect(onOpenGit).toHaveBeenCalledTimes(1);
    });

    it('explains an unavailable write without an error and turns off only the writing actions', async () => {
      await show(listing({
        kronn_exists: false,
        can_write_repository: false,
        can_write_repository_reason: 'kronn_path_is_file',
        resources: [
          resource({ id: 'a', name: 'Private', kind: 'quick_prompt', status: 'kronn_only' }),
          resource({ id: 'repository:quick_prompt:b', name: 'Shared', kind: 'quick_prompt', status: 'repository_only' }),
        ],
      }));
      openTab('automation');

      const banner = document.querySelector('[data-banner="write-disabled"]') as HTMLElement;
      expect(within(banner).getByText(`${R}banner.writeDisabled.title`)).toBeInTheDocument();
      expect(within(banner).getByText(`${R}banner.writeDisabled.reason.kronn_path_is_file`)).toBeInTheDocument();
      expect(banner).not.toHaveTextContent(/exists and is not a directory/);
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
      expect(screen.queryByTestId('repository-share')).not.toBeInTheDocument();
      expect(actionIn(rowOf('Private'), 'publish')).toBeDisabled();
      expect(actionIn(rowOf('Shared'), 'import')).toBeEnabled();
    });

    it('keeps the list on screen when an action fails', async () => {
      publishRepositoryResource.mockRejectedValue(new Error('Invalid path'));
      await show(listing({ resources: [resource({ id: 'a', name: 'Private', kind: 'quick_prompt', status: 'kronn_only' })] }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Private'), 'publish'));
      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: `${R}action.publish` }));

      expect(await screen.findByRole('alert')).toHaveTextContent('Invalid path');
      expect(screen.getByRole('button', { name: 'Private' })).toBeInTheDocument();
    });
  });

  describe('skills', () => {
    const lint = (extra = {}) => skill({
      id: 'repository:lint', name: 'Lint', provenance: 'repository', status: 'native_skill',
      repository_paths: ['.claude/skills/lint/SKILL.md'], ...extra,
    });

    it('uses a native skill in Kronn by reference after announcing it', async () => {
      useNativeSkill.mockResolvedValue({});
      await show(listing({ skills_present: [lint()] }));

      fireEvent.click(actionIn(rowOf('Lint'), 'use_native'));
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByText(`${R}effect.usePath:.claude/skills/lint/SKILL.md`)).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}action.use_native` }));

      await waitFor(() => expect(useNativeSkill).toHaveBeenCalledWith('project-1', { relative_path: '.claude/skills/lint/SKILL.md' }));
    });

    it('does not pick silently between copies that differ', async () => {
      useNativeSkill.mockResolvedValue({});
      await show(listing({
        skills_present: [lint({
          repository_paths: ['.claude/skills/lint/SKILL.md', '.agents/skills/lint/SKILL.md'],
          repository_paths_diverge: true,
        })],
      }));

      expect(within(rowOf('Lint')).getByText(`${R}originDiverge:.claude, .agents`)).toBeInTheDocument();
      fireEvent.click(actionIn(rowOf('Lint'), 'use_native'));
      const dialog = within(await screen.findByRole('dialog'));
      const confirm = dialog.getByRole('button', { name: `${R}action.use_native` });
      expect(confirm).toBeDisabled();
      fireEvent.click(dialog.getByRole('radio', { name: '.agents/skills/lint/SKILL.md' }));
      expect(confirm).toBeEnabled();
      fireEvent.click(confirm);

      await waitFor(() => expect(useNativeSkill).toHaveBeenCalledWith('project-1', { relative_path: '.agents/skills/lint/SKILL.md' }));
    });

    it('copies a native skill into Kronn from the row menu', async () => {
      copyNativeSkill.mockResolvedValue({});
      await show(listing({ skills_present: [lint()] }));

      fireEvent.click(within(rowOf('Lint')).getByRole('button', { name: `${R}moreActions:Lint` }));
      fireEvent.click(screen.getByRole('menuitem', { name: `${R}action.copy_native` }));
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByText(`${R}effect.copyPath:.claude/skills/lint/SKILL.md`)).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}action.copy_native` }));

      await waitFor(() => expect(copyNativeSkill).toHaveBeenCalledWith('project-1', { relative_path: '.claude/skills/lint/SKILL.md' }));
    });

    it('attaches a catalog skill by resending the skills already attached', async () => {
      setDefaultSkills.mockResolvedValue(true);
      await show(listing({
        skills_present: [skill({ id: 'kept', name: 'Kept', status: 'up_to_date', repository_paths: ['kronn/skills/kept/SKILL.md'] })],
        skills_available: [skill({ id: 'rust', name: 'Rust', provenance: 'kronn', status: 'kronn_only' })],
      }));

      openCatalog();
      const row = rowOf('Rust');
      expect(within(row).getByText(`${R}scope.catalog`)).toBeInTheDocument();
      fireEvent.click(actionIn(row, 'attach'));
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByText(`${R}effect.attach:Rust`)).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}action.attach` }));

      await waitFor(() => expect(setDefaultSkills).toHaveBeenCalledWith('project-1', ['kept', 'rust']));
    });

    it('shows a skill followed by reference as read-only with nothing left to do', async () => {
      await show(listing({ skills_present: [lint({ referenced: true })] }));

      const row = rowOf('Lint');
      expect(within(row).getByText(`${R}scope.referenced`)).toBeInTheDocument();
      expect(row.querySelector('.rr-action')).toBeNull();
    });
  });

  describe('multiple selection and the kronn/ preview', () => {
    it('previews the files selected for the first write and writes them as a group', async () => {
      await show(listing({
        kronn_exists: false,
        resources: [resource({
          id: 'qp-1', name: 'Review ticket', kind: 'quick_prompt', status: 'kronn_only',
          repository_paths: ['kronn/prompts/review-ticket.md'],
          write_preview: ['kronn/prompts/review-ticket.md'],
        })],
      }));
      openTab('automation');

      expect(screen.getByTestId('repository-share')).toBeInTheDocument();
      const checkbox = screen.getByRole('checkbox', { name: `${R}include:Review ticket` });
      expect(checkbox).not.toBeChecked();
      expect(checkbox).toBeEnabled();
      const preview = screen.getByTestId('repository-preview');
      expect(preview.tagName).toBe('DETAILS');
      expect(preview).not.toHaveAttribute('open');
      const root = preview.querySelector('.project-repository-tree-root') as HTMLElement;
      const scaffold = screen.getByText('INDEX.md · kronn.toml · kronn.lock').closest('.project-repository-tree-entry') as HTMLElement;
      const prompt = within(preview).getByText('prompts/review-ticket.md').closest('.project-repository-tree-entry') as HTMLElement;
      expect(root).toHaveAttribute('data-excluded', 'true');
      expect(scaffold).toHaveAttribute('data-excluded', 'true');
      expect(prompt).toHaveAttribute('data-excluded', 'true');

      fireEvent.click(checkbox);
      await waitFor(() => {
        expect(root).not.toHaveAttribute('data-excluded');
        expect(root.querySelector('.project-repository-tree-marker')).toHaveTextContent('+');
        expect(scaffold.querySelector('.project-repository-tree-marker')).toHaveTextContent('+');
        expect(prompt.querySelector('.project-repository-tree-marker')).toHaveTextContent('+');
      });

      fireEvent.click(screen.getByRole('button', { name: `${R}publishSelected:1` }));
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByText(`${R}effect.write:kronn/prompts/review-ticket.md`)).toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}publishSelected:1` }));
      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'quick_prompt', id: 'qp-1', overwrite_repository_changes: false,
      }));
    });

    it('keeps published resources ticked and locked', async () => {
      await show(listing({
        resources: [resource({ id: 'wf-1', name: 'Daily report', kind: 'workflow', status: 'up_to_date' })],
      }));
      openTab('automation');

      const box = within(rowOf('Daily report')).getByRole('checkbox');
      expect(box).toBeChecked();
      expect(box).toBeDisabled();
    });
  });

  describe('every state, as the recette showed them', () => {
    const devops = () => skill({
      id: 'devops', name: 'DevOps', provenance: 'kronn', status: 'kronn_only', is_builtin: true,
      suggested: true, suggested_reason: 'Dockerfile',
    });
    const matrix = () => listing({
      skills_present: [
        skill({ id: 'repository:lint', name: 'Native lint', provenance: 'repository', status: 'native_skill', repository_paths: ['.agents/skills/lint/SKILL.md'] }),
        devops(),
        skill({ id: 'custom-mine', name: 'Mine attached', provenance: 'kronn', status: 'kronn_only', publication_path: 'kronn/skills/mine/SKILL.md' }),
        skill({ id: 'typescript', name: 'In a folder', provenance: 'repository', status: 'repository_only', repository_paths: ['.claude/skills/typescript/SKILL.md'] }),
        skill({ id: 'same', name: 'Same skill', status: 'up_to_date', repository_paths: ['kronn/skills/same/SKILL.md'] }),
      ],
      skills_available: [skill({ id: 'rust', name: 'Unrelated', provenance: 'kronn', status: 'kronn_only' })],
      resources: [
        resource({ id: 'k', name: 'Only Kronn', kind: 'quick_prompt', status: 'kronn_only', repository_paths: ['kronn/prompts/only-kronn.md'] }),
        resource({ id: 'repository:quick_exec:r', name: 'Only Repo', kind: 'quick_exec', status: 'repository_only', repository_paths: ['kronn/quick-execs/only-repo.yaml'] }),
        resource({ id: 'rn', name: 'Repo Newer', kind: 'workflow', status: 'repository_newer' }),
        resource({ id: 'kn', name: 'Kronn Newer', kind: 'workflow', status: 'kronn_newer' }),
        resource({ id: 'cf', name: 'Two Versions', kind: 'quick_api', status: 'conflict' }),
        resource({ id: 'ap', name: 'Needs Approval', kind: 'quick_exec', status: 'approval_required' }),
        resource({ id: 'ok', name: 'Identical', kind: 'quick_prompt', status: 'up_to_date', repository_paths: ['kronn/prompts/identical.md'] }),
      ],
    });

    it('calls a stack-suggested skill "Kronn only · suggested", never "in the repository"', async () => {
      await show(matrix());

      const row = rowOf('DevOps');
      expect(within(row).getByText(`${R}status.kronn_only`)).toBeInTheDocument();
      expect(within(row).getByText(new RegExp(`${R}scope.suggested`))).toBeInTheDocument();
      expect(within(row).getByText(`${R}suggestedBecause:Dockerfile`)).toBeInTheDocument();
      expect(within(row).queryByText('—')).not.toBeInTheDocument();
      expect(row.querySelector('.rr-path')).toBeNull();
      expect(actionIn(row, 'attach')).toBeInTheDocument();
      expect(within(row).getByRole('checkbox')).toBeDisabled();
      expect(screen.queryByText(new RegExp(`attention\\.repositoryOnly:DevOps|attention\\.notAttached`))).not.toBeInTheDocument();
    });

    it('lists the suggestions apart and counts only what is really in the project', async () => {
      await show(matrix());

      const suggested = document.querySelector('[role="rowgroup"][aria-label="' + R + 'skills.suggested"]') as HTMLElement;
      expect(within(suggested).getByText('DevOps')).toBeInTheDocument();
      expect(within(suggested).queryByText('Mine attached')).not.toBeInTheDocument();
      expect(screen.getByRole('tab', { name: /tab\.skills 4/ })).toBeInTheDocument();
    });

    it('prints no path and no dash line for an unrelated catalog skill', async () => {
      await show(matrix());

      openCatalog();
      const row = rowOf('Unrelated');
      expect(within(row).queryByText('—')).not.toBeInTheDocument();
      expect(row.querySelector('.rr-path')).toBeNull();
      expect(row.querySelector('.rr-cell-repository')?.children).toHaveLength(1);
      expect(row).not.toHaveTextContent('SKILL.md');
      expect(row).not.toHaveTextContent(`${R}notInRepository`);
      expect(within(row).getByText(`${R}status.catalog`)).toBeInTheDocument();
    });

    it('leaves one primary action per state and none on the identical ones', async () => {
      await show(matrix());
      openCatalog();
      const expectSkill: Record<string, string | null> = {
        'Native lint': 'use_native',
        DevOps: 'attach',
        'Mine attached': 'publish',
        'In a folder': 'attach',
        'Same skill': null,
        Unrelated: 'attach',
      };
      for (const [name, action] of Object.entries(expectSkill)) {
        const row = rowOf(name);
        if (action === null) {
          expect(row.querySelector('.rr-action')).toBeNull();
          expect(actionIn(row, 'view')).toBeInTheDocument();
        } else {
          expect(actionIn(row, action)).toBeInTheDocument();
          expect(row.querySelectorAll('.rr-action')).toHaveLength(1);
        }
      }
      openTab('automation');
      const expectAutomation: Record<string, string> = {
        'Only Kronn': 'publish', 'Only Repo': 'import', 'Repo Newer': 'update_kronn',
        'Kronn Newer': 'update_repository', 'Two Versions': 'compare', 'Needs Approval': 'approve',
      };
      for (const [name, action] of Object.entries(expectAutomation)) {
        expect(actionIn(rowOf(name), action)).toBeInTheDocument();
      }
    });

    it('only puts what needs a decision in "À traiter", skills and automations apart', async () => {
      await show(matrix());

      const skills = within(screen.getByTestId('repository-attention')).getAllByRole('listitem');
      expect(skills).toHaveLength(1);
      expect(skills[0]).toHaveTextContent(`${R}attention.nativeSkill:Native lint`);

      openTab('automation');
      const automations = within(screen.getByTestId('repository-attention')).getAllByRole('listitem');
      expect(automations.map(item => item.dataset['reason'])).toEqual(['conflict', 'approval', 'late', 'late', 'new']);
    });

    it('shows the todo count as a warning badge next to a plainer count, only when above zero', async () => {
      await show(matrix());

      const skillsTab = screen.getByRole('tab', { name: /tab\.skills/ });
      const count = skillsTab.querySelector('.rr-count') as HTMLElement;
      const todo = skillsTab.querySelector('.rr-todo') as HTMLElement;
      expect(count).toHaveTextContent('4');
      expect(todo).toHaveTextContent('1');
      expect(todo).not.toBe(count);
      openTab('artifacts');
      expect(screen.getByRole('tab', { name: /tab\.artifacts/ }).querySelector('.rr-todo')).toBeNull();
      expect(panelCss).toMatch(/\.project-repository-resources-tabs \.rr-todo \{[^}]*var\(--kr-warning\)/);
      expect(panelCss).toMatch(/\.project-repository-resources-tabs \.rr-count \{[^}]*var\(--kr-bg-hover\)/);
    });
  });

  describe('the catalog of Kronn skills that are not in this project', () => {
    const withCatalog = () => listing({
      skills_present: [skill({ id: 'kept', name: 'Kept', status: 'up_to_date', repository_paths: ['kronn/skills/kept/SKILL.md'] })],
      skills_available: Array.from({ length: 34 }, (_, index) => skill({
        id: `catalog-${index}`, name: `Catalog skill ${index}`, provenance: 'kronn', status: 'kronn_only',
        description: `Does thing number ${index}`,
      })),
    });

    it('is folded by default: one header line with its count, and none of the 34 rows', async () => {
      await show(withCatalog());

      const toggle = catalogToggle();
      expect(toggle).toHaveAttribute('aria-expanded', 'false');
      expect(toggle).toHaveTextContent('34');
      expect(toggle).toBeEnabled();
      expect(screen.queryByText('Catalog skill 0')).not.toBeInTheDocument();
      expect(screen.getByText('Kept')).toBeInTheDocument();
      expect(document.querySelectorAll('[role="row"][data-state="catalog"]')).toHaveLength(0);
    });

    it('unfolds on a click and folds again on the next', async () => {
      await show(withCatalog());

      openCatalog();
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'true');
      expect(screen.getByText('Catalog skill 0')).toBeInTheDocument();
      expect(document.querySelectorAll('[role="row"][data-state="catalog"]')).toHaveLength(34);
      openCatalog();
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'false');
      expect(screen.queryByText('Catalog skill 0')).not.toBeInTheDocument();
    });

    it('remembers the choice for this project and for no other', async () => {
      const first = await show(withCatalog());
      openCatalog();
      expect(localStorage.getItem('kronn:projectRepositoryCatalogOpen:project-1')).toBe('open');
      first.unmount();

      const again = await show(withCatalog());
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'true');
      again.unmount();

      repositoryResources.mockResolvedValue(withCatalog());
      const other = render(<ProjectRepositoryResourcesPanel projectId="project-2" />);
      await screen.findByRole('tablist');
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'false');
      other.unmount();

      await show(withCatalog());
      openCatalog();
      expect(localStorage.getItem('kronn:projectRepositoryCatalogOpen:project-1')).toBeNull();
    });

    it('opens by itself as soon as something is searched, and finds the folded skill', async () => {
      await show(withCatalog());

      fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'skill 7' } });
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'true');
      expect(screen.getByText('Catalog skill 7')).toBeInTheDocument();
      expect(screen.queryByText('Catalog skill 8')).not.toBeInTheDocument();
      fireEvent.change(screen.getByRole('searchbox'), { target: { value: '' } });
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'false');
      expect(screen.queryByText('Catalog skill 7')).not.toBeInTheDocument();
    });

    it('opens with the "Kronn only" filter, and stays out of the way of the other filters', async () => {
      await show(withCatalog());

      fireEvent.click(screen.getByRole('button', { name: named('filter.kronn') }));
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'true');
      expect(screen.getByText('Catalog skill 33')).toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: named('filter.repository') }));
      expect(screen.queryByRole('button', { name: named('skills.available') })).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: named('filter.all') }));
      expect(catalogToggle()).toHaveAttribute('aria-expanded', 'false');
    });

    it('offers no header when there is nothing in the catalog', async () => {
      await show(listing({ skills_present: [skill({ id: 'kept', name: 'Kept', status: 'up_to_date', repository_paths: ['kronn/skills/kept/SKILL.md'] })] }));

      expect(screen.queryByRole('button', { name: named('skills.available') })).not.toBeInTheDocument();
    });

    it('keeps a row on one line of description, the whole text in its tooltip', async () => {
      await show(withCatalog());

      openCatalog();
      const description = rowOf('Catalog skill 3').querySelector('.rr-description') as HTMLElement;
      expect(description).toHaveAttribute('title', 'Does thing number 3');
      expect(panelCss).toMatch(/\.rr-description \{[^}]*-webkit-line-clamp: 1/);
    });

    it('words a provided skill as "provided by Kronn", not as already integrated in the project', () => {
      expect(fr[`${R}builtin`]).toBe('fourni par Kronn');
      expect(Object.values(fr).filter(text => /intégré/.test(text) && /catalogue/i.test(text))).toEqual([]);
    });
  });

  describe('suggestions', () => {
    const suggestion = (id: string, name: string, reason: string) => skill({
      id, name, provenance: 'kronn', status: 'kronn_only', is_builtin: true, suggested: true, suggested_reason: reason,
    });

    it('say where they come from, once, under their heading', async () => {
      await show(listing({ skills_present: [suggestion('devops', 'DevOps', 'Dockerfile')] }));

      const group = document.querySelector('[role="rowgroup"][aria-label="' + R + 'skills.suggested"]') as HTMLElement;
      expect(within(group).getByText(`${R}skills.suggestedHint`)).toBeInTheDocument();
      expect(within(group).getByText(`${R}suggestedBecause:Dockerfile`)).toBeInTheDocument();
      expect(within(group).getByText(named('builtin'))).toBeInTheDocument();
    });

    it('run the detection again from the panel: the listing is read once more, ticked files stay ticked', async () => {
      await show(listing({
        skills_present: [suggestion('devops', 'DevOps', 'Dockerfile')],
        resources: [resource({ id: 'qp', name: 'Mine', kind: 'quick_prompt', status: 'kronn_only' })],
      }));
      openTab('automation');
      fireEvent.click(screen.getByRole('checkbox', { name: `${R}include:Mine` }));
      openTab('skills');
      repositoryResources.mockResolvedValue(listing({
        skills_present: [suggestion('devops', 'DevOps', 'Dockerfile'), suggestion('typescript', 'TypeScript', 'tsconfig.json')],
        resources: [resource({ id: 'qp', name: 'Mine', kind: 'quick_prompt', status: 'kronn_only' })],
      }));

      expect(screen.queryByText('TypeScript')).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: `${R}skills.redetect` }));

      expect(await screen.findByText('TypeScript')).toBeInTheDocument();
      expect(repositoryResources).toHaveBeenCalledTimes(2);
      openTab('automation');
      expect(screen.getByRole('checkbox', { name: `${R}include:Mine` })).toBeChecked();
    });

    it('offer the detection only where there are suggestions', async () => {
      await show(listing({ skills_present: [skill({ id: 'kept', name: 'Kept', status: 'up_to_date', repository_paths: ['kronn/skills/kept/SKILL.md'] })] }));

      expect(screen.queryByRole('button', { name: `${R}skills.redetect` })).not.toBeInTheDocument();
    });
  });

  describe('the repository path never overlaps its note', () => {
    const LONG = 'kronn/workflows/pr-1897-v3-3-pack-context-review-of-the-whole-branch.yaml';
    const longRows = () => listing({
      resources: [
        resource({ id: 'w1', name: 'PR #1897 — v3.3 pack-context', kind: 'workflow', status: 'kronn_only', repository_paths: [LONG] }),
        resource({ id: 'w2', name: 'Written already', kind: 'workflow', status: 'up_to_date', repository_paths: [LONG.replace('1897', '1898')] }),
      ],
    });

    it('keeps the start and the end of the name as separate parts, the whole path in the tooltip', async () => {
      await show(longRows());
      openTab('automation');

      const path = within(rowOf('PR #1897 — v3.3 pack-context')).getByTitle(LONG);
      expect(path.querySelector('.rr-path-head')?.textContent?.startsWith('kronn/workflows/')).toBe(true);
      expect(path.querySelector('.rr-path-tail')?.textContent?.endsWith('branch.yaml')).toBe(true);
      expect(path).toHaveTextContent(LONG);
    });

    it('puts "will be created" on the same line as the path, as its own item', async () => {
      await show(longRows());
      openTab('automation');

      const line = within(rowOf('PR #1897 — v3.3 pack-context')).getByText(`${R}willBeCreated`).closest('.rr-path') as HTMLElement;
      expect(line.querySelector('code')).not.toContainElement(line.querySelector('.rr-path-note') as HTMLElement);
      expect(line.children).toHaveLength(2);
      const written = rowOf('Written already').querySelector('.rr-path') as HTMLElement;
      expect(written.children).toHaveLength(2);
    });

    it('lets only the head shrink, ellipsizing its end, and never lets the note or the tail wrap', () => {
      expect(panelCss).toMatch(/\.rr-path-head \{[^}]*flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap/);
      expect(panelCss).toMatch(/\.rr-path-tail \{[^}]*flex: none; white-space: nowrap/);
      expect(panelCss).toMatch(/\.rr-path-note \{[^}]*flex: none[^}]*white-space: nowrap/);
      expect(panelCss).toMatch(/\.rr-path > code \{[^}]*flex: 0 1 auto; min-width: 0; overflow: hidden/);
    });

    it('gives the path the full width of the row at 400 px, the sync pill going below it', () => {
      const rules = panelCss.slice(panelCss.indexOf('@media (max-width: 640px)'));
      expect(rules).toMatch(/grid-template-areas: 'select repository repository' 'select sync kronn' 'action action action'/);
    });
  });

  describe('sync pills', () => {
    it('are neutral and dashed when something exists on one side only', () => {
      expect(panelCss).toMatch(/\.rr-pill\[data-state='repository_only'\],\s*\.rr-pill\[data-state='kronn_only'\],\s*\.rr-pill\[data-state='native_skill'\],\s*\.rr-pill\[data-state='catalog'\] \{[^}]*border-style: dashed[^}]*var\(--kr-text-muted\)/);
    });

    it('keep blue for "newer", yellow for two versions and pink for approval', () => {
      expect(panelCss).toMatch(/\[data-state='repository_newer'\],\s*\.rr-pill\[data-state='kronn_newer'\] \{[^}]*var\(--kr-info\)/);
      expect(panelCss).toMatch(/\.rr-pill\[data-state='conflict'\] \{[^}]*var\(--kr-warning\)/);
      expect(panelCss).toMatch(/\.rr-pill\[data-state='approval_required'\] \{[^}]*var\(--kr-pink\)/);
    });

    it('are readable: 11 px at least', () => {
      expect(panelCss).toMatch(/\.rr-pill \{[^}]*font-size: var\(--kr-fs-sm\)/);
      expect(panelCss).not.toMatch(/\.rr-pill \{[^}]*--kr-fs-(2xs|xs)/);
    });
  });

  describe('write-blocked notice', () => {
    it.each([
      ['kronn_path_is_file'],
      ['repository_read_only'],
      ['repository_unreadable'],
      ['repository_outside_mounts'],
    ] as const)('words %s from its code, never from a raw error', async reason => {
      await show(listing({ can_write_repository: false, can_write_repository_reason: reason }));

      const banner = document.querySelector('[data-banner="write-disabled"]') as HTMLElement;
      expect(within(banner).getByText(`${R}banner.writeDisabled.reason.${reason}`)).toBeInTheDocument();
      expect(banner).not.toHaveTextContent(/exists and is not a directory|cannot inspect/);
    });

    it('titles it at the size of the other section titles', () => {
      expect(panelCss).toMatch(/\.project-repository-resources-banner strong \{[^}]*font-size: 12px/);
      expect(panelCss).toMatch(/\.project-repository-resources h3 \{[^}]*font-size: 12px/);
    });
  });

  describe('the content of a resource in its sheet', () => {
    const SKILL_FILE = '.agents/skills/block-migration/SKILL.md';
    const SKILL_TEXT = '---\nname: block-migration\ndescription: Migrate a block.\n---\n\n# Migrate a block\n\nMove the markup first.\n';
    const installed = () => listing({
      skills_present: [skill({
        id: 'block-migration', name: 'Block migration', status: 'up_to_date',
        repository_paths: [SKILL_FILE], repository_updated_at: '2026-09-01T10:00:00Z',
      })],
    });
    const sameOnBothSides = () => ({
      files: [{ path: SKILL_FILE, repository: SKILL_TEXT, kronn: SKILL_TEXT, truncated: false }],
      file_diffs: [],
      field_diff: [],
    });
    const openInstalled = () => (
      fireEvent.click(within(rowOf('Block migration')).getByRole('button', { name: `${R}action.view` }))
    );

    it('shows the installed skill itself under its details, read from Kronn since both sides agree', async () => {
      repositoryResourceComparison.mockResolvedValue(sameOnBothSides());
      await show(installed());

      openInstalled();
      const dialog = within(await screen.findByRole('dialog'));

      expect(await dialog.findByRole('heading', { name: 'Migrate a block' })).toBeInTheDocument();
      expect(dialog.getByText(SKILL_FILE, { selector: '.rr-diff-path' })).toBeInTheDocument();
      expect(dialog.getByRole('button', { name: `${R}content.mode.kronn` })).toHaveAttribute('aria-pressed', 'true');
      expect(dialog.getByRole('button', { name: `${R}content.mode.diff` })).toBeDisabled();
      // The details it already showed are still there, above the content.
      expect(dialog.getByTestId('fingerprint-repository')).toBeInTheDocument();
      const details = dialog.getByRole('region', { name: `${R}columns.repository` });
      const content = dialog.getByTestId('resource-content');
      expect(details.compareDocumentPosition(content) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(repositoryResourceComparison).toHaveBeenCalledWith('project-1', 'skill', 'block-migration');
    });

    it('reads a skill as source on request, and keeps the source across the modes', async () => {
      repositoryResourceComparison.mockResolvedValue(sameOnBothSides());
      await show(installed());
      openInstalled();
      const dialog = within(await screen.findByRole('dialog'));
      await dialog.findByTestId('content-rendered');

      fireEvent.click(dialog.getByRole('button', { name: `${R}content.source` }));
      expect(dialog.getByTestId('content-source')).toHaveTextContent('description: Migrate a block.');
      fireEvent.click(dialog.getByRole('button', { name: `${R}content.mode.repository` }));
      expect(dialog.getByTestId('content-source')).toHaveTextContent('# Migrate a block');
    });

    it('loads the content when the sheet opens, once, and never with the listing', async () => {
      repositoryResourceComparison.mockResolvedValue(sameOnBothSides());
      await show(installed());
      expect(repositoryResourceComparison).not.toHaveBeenCalled();
      expect(JSON.stringify(await repositoryResources.mock.results[0].value)).not.toContain('Move the markup first');

      openInstalled();
      await screen.findByRole('dialog');
      await waitFor(() => expect(screen.getByTestId('resource-content')).toBeInTheDocument());

      expect(repositoryResourceComparison).toHaveBeenCalledTimes(1);
    });

    it('waits behind a loading state, then shows the content and the modes', async () => {
      let resolve: (value: ReturnType<typeof sameOnBothSides>) => void = () => {};
      repositoryResourceComparison.mockReturnValue(new Promise(done => { resolve = done; }));
      await show(installed());

      openInstalled();
      const dialog = within(await screen.findByRole('dialog'));
      expect(screen.getByTestId('repository-compare-loading')).toBeInTheDocument();
      expect(dialog.getByText(`${R}compare.loading`)).toBeInTheDocument();
      expect(dialog.queryByTestId('resource-content')).not.toBeInTheDocument();

      resolve(sameOnBothSides());
      expect(await dialog.findByTestId('resource-content')).toBeInTheDocument();
      expect(screen.queryByTestId('repository-compare-loading')).not.toBeInTheDocument();
    });

    it('says when the content could not be loaded and loads it again on "Try again"', async () => {
      repositoryResourceComparison.mockRejectedValueOnce(new Error('boom'));
      repositoryResourceComparison.mockResolvedValueOnce(sameOnBothSides());
      await show(installed());

      openInstalled();
      const dialog = within(await screen.findByRole('dialog'));
      expect(await dialog.findByRole('alert')).toHaveTextContent(`${R}compare.loadFailed`);
      expect(dialog.queryByTestId('resource-content')).not.toBeInTheDocument();

      fireEvent.click(dialog.getByRole('button', { name: `${R}compare.retry` }));
      expect(await dialog.findByRole('heading', { name: 'Migrate a block' })).toBeInTheDocument();
      expect(dialog.queryByRole('alert')).not.toBeInTheDocument();
      expect(repositoryResourceComparison).toHaveBeenCalledTimes(2);
    });

    it('opens a conflict on the diff, and the repository side stays one click away', async () => {
      repositoryResourceComparison.mockResolvedValue({
        files: [{
          path: 'kronn/workflows/nightly.yaml', repository: 'cron: 0 3 * * *\n', kronn: 'cron: 0 4 * * *\n', truncated: false,
        }],
        file_diffs: [{ path: 'kronn/workflows/nightly.yaml', diff: '@@ -1 +1 @@\n-cron: 0 3 * * *\n+cron: 0 4 * * *\n' }],
        field_diff: [],
      });
      await show(listing({
        resources: [resource({ id: 'wf-1', name: 'Nightly', slug: 'nightly', kind: 'workflow', status: 'conflict' })],
      }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Nightly'), 'compare'));
      const dialog = within(await screen.findByRole('dialog'));
      expect(await dialog.findByText('-cron: 0 3 * * *')).toBeInTheDocument();
      expect(dialog.getByRole('button', { name: `${R}content.mode.diff` })).toHaveAttribute('aria-pressed', 'true');

      fireEvent.click(dialog.getByRole('button', { name: `${R}content.mode.repository` }));
      expect(dialog.getByTestId('content-source')).toHaveTextContent('cron: 0 3 * * *');
      expect(dialog.getByRole('button', { name: `${R}compare.keepKronn` })).toBeInTheDocument();
    });

    it('says which side is newer beside the diff, from the state the listing already carries', async () => {
      repositoryResourceComparison.mockResolvedValue({
        files: [{ path: SKILL_FILE, repository: 'new text\n', kronn: 'old text\n', truncated: false }],
        file_diffs: [{ path: SKILL_FILE, diff: '@@ -1 +1 @@\n-old text\n+new text\n' }],
        field_diff: [],
      });
      await show(listing({
        skills_present: [skill({
          id: 'block-migration', name: 'Block migration', status: 'repository_newer',
          repository_paths: [SKILL_FILE], repository_updated_at: '2026-09-02T10:00:00Z', kronn_updated_at: '2026-09-01T10:00:00Z',
        })],
      }));

      fireEvent.click(rowOf('Block migration'));
      const dialog = within(await screen.findByRole('dialog'));

      expect(await dialog.findByTestId('content-newer')).toHaveTextContent(`${R}content.newer.repository`);
    });

    it('opens an attached skill that only Kronn holds, with the repository mode off and why', async () => {
      repositoryResourceComparison.mockResolvedValue({
        files: [{ path: '.agents/skills/custom-review/SKILL.md', kronn: '# Review\n', truncated: false }],
        file_diffs: [],
        field_diff: [],
      });
      await show(listing({
        skills_present: [skill({ id: 'custom-review', name: 'Review', provenance: 'kronn', status: 'kronn_only' })],
      }));

      fireEvent.click(rowOf('Review'));
      const dialog = within(await screen.findByRole('dialog'));

      const repository = await dialog.findByRole('button', { name: `${R}content.mode.repository` });
      expect(repository).toBeDisabled();
      expect(repository.closest('span')).toHaveAttribute('title', `${R}content.disabled.absent_repository`);
      expect(dialog.getByRole('button', { name: `${R}content.mode.kronn` })).toHaveAttribute('aria-pressed', 'true');
    });

    it('asks for the content of a skill found in a repository folder, which Kronn does not hold', async () => {
      repositoryResourceComparison.mockResolvedValue({
        files: [{ path: '.claude/skills/lint/SKILL.md', repository: '# Lint\n', truncated: false }],
        file_diffs: [],
        field_diff: [],
      });
      await show(listing({
        skills_present: [skill({
          id: 'repository:lint', name: 'Lint', provenance: 'repository', status: 'native_skill',
          repository_paths: ['.claude/skills/lint/SKILL.md'],
        })],
      }));

      fireEvent.click(rowOf('Lint'));
      const dialog = within(await screen.findByRole('dialog'));

      expect(await dialog.findByRole('button', { name: `${R}content.mode.repository` })).toHaveAttribute('aria-pressed', 'true');
      expect(repositoryResourceComparison).toHaveBeenCalledWith('project-1', 'skill', 'repository:lint');
      expect(dialog.getByRole('button', { name: `${R}content.mode.kronn` })).toBeDisabled();
    });

    describe('a skill the Kronn catalog provides and this project does not have', () => {
      const CATALOG_TEXT = '---\nname: rust\ndescription: Write idiomatic Rust.\n---\n\n# Idiomatic Rust\n\nPrefer iterators.\n';
      const fromKronnOnly = (id: string) => ({
        files: [{ path: `.agents/skills/${id}/SKILL.md`, kronn: CATALOG_TEXT, truncated: false }],
        file_diffs: [],
        field_diff: [],
      });
      const withCatalogSkills = () => listing({
        skills_present: [skill({ id: 'kept', name: 'Kept', status: 'up_to_date', repository_paths: ['.agents/skills/kept/SKILL.md'] })],
        skills_available: [
          skill({ id: 'rust', name: 'Rust', provenance: 'kronn', status: 'kronn_only', is_builtin: true }),
          skill({ id: 'custom-review', name: 'House review', provenance: 'kronn', status: 'kronn_only' }),
        ],
      });

      it.each([
        ['a built-in one', 'Rust', 'rust'],
        ['one written by the user', 'House review', 'custom-review'],
      ])('opens %s in the sheet: the SKILL.md rendered, Kronn selected, the repository mode off and why', async (_kind, name, id) => {
        repositoryResourceComparison.mockResolvedValue(fromKronnOnly(id));
        await show(withCatalogSkills());
        openCatalog();
        expect(repositoryResourceComparison).not.toHaveBeenCalled();

        fireEvent.click(rowOf(name));
        const dialog = within(await screen.findByRole('dialog'));

        expect(await dialog.findByRole('heading', { name: 'Idiomatic Rust' })).toBeInTheDocument();
        expect(repositoryResourceComparison).toHaveBeenCalledWith('project-1', 'skill', id);
        const repository = dialog.getByRole('button', { name: `${R}content.mode.repository` });
        expect(repository).toBeDisabled();
        expect(repository.closest('span')).toHaveAttribute('title', `${R}content.disabled.absent_repository`);
        expect(dialog.getByRole('button', { name: `${R}content.mode.kronn` })).toHaveAttribute('aria-pressed', 'true');
        expect(dialog.getByRole('button', { name: `${R}content.mode.diff` })).toBeDisabled();
        // Read as source on request, like any skill.
        fireEvent.click(dialog.getByRole('button', { name: `${R}content.source` }));
        expect(dialog.getByTestId('content-source')).toHaveTextContent('description: Write idiomatic Rust.');
      });

      it('opens from the name, the row menu and the row itself, not only from one of them', async () => {
        repositoryResourceComparison.mockResolvedValue(fromKronnOnly('rust'));
        await show(withCatalogSkills());
        openCatalog();

        fireEvent.click(within(rowOf('Rust')).getByRole('button', { name: 'Rust' }));
        expect(await screen.findByRole('dialog')).toBeInTheDocument();
        fireEvent.keyDown(document, { key: 'Escape' });
        await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());

        fireEvent.click(within(rowOf('Rust')).getByRole('button', { name: `${R}moreActions:Rust` }));
        fireEvent.click(screen.getByRole('menuitem', { name: `${R}action.view` }));
        expect(await screen.findByRole('dialog')).toBeInTheDocument();
      });

      it('keeps "Attach to the project" in the sheet and runs it as from the row', async () => {
        repositoryResourceComparison.mockResolvedValue(fromKronnOnly('rust'));
        setDefaultSkills.mockResolvedValue(true);
        await show(withCatalogSkills());
        openCatalog();

        fireEvent.click(rowOf('Rust'));
        const sheet = within(await screen.findByRole('dialog'));
        await sheet.findByTestId('resource-content');
        fireEvent.click(sheet.getByRole('button', { name: `${R}action.attach` }));

        const confirm = within(await screen.findByRole('dialog'));
        expect(confirm.getByText(`${R}effect.attach:Rust`)).toBeInTheDocument();
        fireEvent.click(confirm.getByRole('button', { name: `${R}action.attach` }));
        await waitFor(() => expect(setDefaultSkills).toHaveBeenCalledWith('project-1', ['kept', 'rust']));
      });

      it('still attaches from the row without opening the sheet', async () => {
        setDefaultSkills.mockResolvedValue(true);
        await show(withCatalogSkills());
        openCatalog();

        fireEvent.click(actionIn(rowOf('Rust'), 'attach'));

        expect(await screen.findByText(`${R}effect.attach:Rust`)).toBeInTheDocument();
        expect(repositoryResourceComparison).not.toHaveBeenCalled();
      });

      it('says when its content could not be loaded and tries again', async () => {
        repositoryResourceComparison.mockRejectedValueOnce(new Error('boom'));
        repositoryResourceComparison.mockResolvedValueOnce(fromKronnOnly('rust'));
        await show(withCatalogSkills());
        openCatalog();

        fireEvent.click(rowOf('Rust'));
        const dialog = within(await screen.findByRole('dialog'));
        expect(await dialog.findByRole('alert')).toHaveTextContent(`${R}compare.loadFailed`);
        fireEvent.click(dialog.getByRole('button', { name: `${R}compare.retry` }));

        expect(await dialog.findByRole('heading', { name: 'Idiomatic Rust' })).toBeInTheDocument();
      });
    });

    it('puts the mode picker across the full width of the sheet at 400 px, and the sheet full screen', () => {
      const rules = sheetsCss.slice(sheetsCss.indexOf('@media (max-width: 640px)'));
      expect(rules).toMatch(/\.rr-modal[^{]*\{[^}]*width: 100%; height: 100%/);
      expect(rules).toMatch(/\.rr-content-modes \{[^}]*display: grid; grid-template-columns: repeat\(3, minmax\(0, 1fr\)\)/);
      expect(rules).toMatch(/\.rr-content-mode \.rr-chip[^{]*\{[^}]*width: 100%/);
      expect(rules).toMatch(/\.rr-modal \.rr-chip[^}]*min-height: 44px/);
    });

    it('lets the pointer reach the reason behind a disabled mode', () => {
      expect(sheetsCss).toMatch(/\.rr-content-mode \.rr-chip:disabled \{[^}]*pointer-events: none/);
    });
  });

  describe('fingerprints on the sheets', () => {
    it('shows the eight-character fingerprint of both sides when comparing', async () => {
      repositoryResourceComparison.mockResolvedValue({ file_diffs: [], field_diff: [] });
      await show(listing({
        resources: [resource({
          id: 'wf-1', name: 'Nightly', slug: 'nightly', kind: 'workflow', status: 'conflict',
          repository_fingerprint: '1a2b3c4d', kronn_fingerprint: '9f8e7d6c',
        })],
      }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Nightly'), 'compare'));
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByTestId('fingerprint-repository')).toHaveTextContent('1a2b3c4d');
      expect(dialog.getByTestId('fingerprint-kronn')).toHaveTextContent('9f8e7d6c');
    });

    it('shows them when approving, and a dash for a side without a file', async () => {
      quickExecsList.mockResolvedValue([]);
      await show(listing({
        resources: [resource({
          id: 'qe-1', name: 'Lint', slug: 'lint', kind: 'quick_exec', status: 'approval_required',
          kronn_fingerprint: '0badc0de',
        })],
      }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Lint'), 'approve'));
      const dialog = within(await screen.findByRole('dialog'));
      expect(dialog.getByTestId('fingerprint-kronn')).toHaveTextContent('0badc0de');
      expect(dialog.getByTestId('fingerprint-repository')).toHaveTextContent('—');
    });
  });

  describe('selection checkboxes', () => {
    const rule = /\.rr-cell-select input\[type='checkbox'\],\s*\.rr-align-list input\[type='checkbox'\] \{([^}]*)\}/;

    it('are drawn as a plain box, with a border and a transparent fill, in both themes', () => {
      const declarations = rule.exec(panelCss)?.[1] ?? '';
      expect(declarations).toMatch(/appearance: none/);
      expect(declarations).toMatch(/border: 1\.5px solid var\(--kr-text-muted\)/);
      expect(declarations).toMatch(/background: transparent/);
      expect(panelCss).not.toMatch(/\.rr-cell-select input[^{]*\{[^}]*accent-color/);
    });

    it('draw the tick with a border, so a locked ticked box is never a solid grey block', () => {
      expect(panelCss).toMatch(/input\[type='checkbox'\]:checked::after \{[^}]*content: ''[^}]*border: solid var\(--kr-accent-ink\)/);
      expect(panelCss).toMatch(/input\[type='checkbox'\]:disabled:checked::after \{[^}]*border-color: var\(--kr-text-faint\)/);
      expect(panelCss).not.toMatch(/input\[type='checkbox'\][^{]*\{[^}]*background: var\(--kr-(bg-hover|bg-input|text)/);
    });

    it('stay selection boxes: published rows locked and ticked, others free to tick', async () => {
      await show(listing({
        resources: [
          resource({ id: 'a', name: 'Private', kind: 'quick_prompt', status: 'kronn_only' }),
          resource({ id: 'b', name: 'Written', kind: 'quick_prompt', status: 'up_to_date' }),
        ],
      }));
      openTab('automation');

      expect(within(rowOf('Private')).getByRole('checkbox')).toBeEnabled();
      expect(within(rowOf('Written')).getByRole('checkbox')).toBeDisabled();
      expect(within(rowOf('Written')).getByRole('checkbox')).toBeChecked();
    });
  });

  describe('type filter of the Automation sub-tab (KT-904)', () => {
    afterEach(() => { vi.unstubAllGlobals(); });

    const library = listing({
      resources: [
        resource({ id: 'k', name: 'Only Kronn', kind: 'quick_prompt', status: 'kronn_only', repository_paths: ['kronn/prompts/only-kronn.md'] }),
        resource({ id: 'ok', name: 'Same', kind: 'quick_prompt', status: 'up_to_date', repository_paths: ['kronn/prompts/same.md'] }),
        resource({ id: 'cf', name: 'Two Versions', kind: 'quick_api', status: 'conflict' }),
        resource({ id: 'repository:quick_exec:r', name: 'Only Repo', kind: 'quick_exec', status: 'repository_only', repository_paths: ['kronn/quick-execs/only-repo.yaml'] }),
        resource({ id: 'ap', name: 'Needs Approval', kind: 'quick_exec', status: 'approval_required' }),
        resource({ id: 'rn', name: 'Repo Newer', kind: 'workflow', status: 'repository_newer' }),
        resource({ id: 'kn', name: 'Kronn Newer', kind: 'workflow', status: 'kronn_newer' }),
      ],
    });
    const typeGroup = () => screen.getByRole('group', { name: `${R}types` });
    const typeChip = (type: string) => within(typeGroup()).getByRole('button', { name: named(`type.${type}`) });
    const locationChip = (option: string) => screen.getByRole('button', { name: named(`filter.${option}`) });
    const count = (chip: HTMLElement) => Number(chip.querySelector('span')?.textContent);
    const shown = () => ['Only Kronn', 'Same', 'Two Versions', 'Only Repo', 'Needs Approval', 'Repo Newer', 'Kronn Newer']
      .filter(name => screen.queryByRole('button', { name }));

    it('offers All / QP / QA / QE / Workflow with their counts on the Automation sub-tab only', async () => {
      await show(library);
      expect(screen.queryByRole('group', { name: `${R}types` })).toBeNull();
      openTab('automation');

      const chips = within(typeGroup()).getAllByRole('button');
      expect(chips.map(chip => chip.dataset['typeFilter'])).toEqual(['all', 'quick_prompt', 'quick_api', 'quick_exec', 'workflow']);
      expect(chips.map(count)).toEqual([7, 2, 1, 2, 2]);
      expect(chips[0]).toHaveAttribute('aria-pressed', 'true');
      // A short label with the full name on hover, in the same chip as the rest of the tab.
      expect(chips[1]).toHaveClass('rr-chip');
      expect(chips[1]).toHaveAttribute('title', `${R}kind.quick_prompt`);

      openTab('artifacts');
      expect(screen.queryByRole('group', { name: `${R}types` })).toBeNull();
    });

    it('narrows the list to the chosen type and back', async () => {
      await show(library);
      openTab('automation');

      fireEvent.click(typeChip('quick_prompt'));
      expect(typeChip('quick_prompt')).toHaveAttribute('aria-pressed', 'true');
      expect(shown()).toEqual(['Only Kronn', 'Same']);
      expect(document.querySelector('[data-resource-kind="workflow"]')).toBeNull();
      expect(document.querySelector('[data-resource-kind="quick_prompt"]')).toBeInTheDocument();

      fireEvent.click(typeChip('workflow'));
      expect(shown()).toEqual(['Repo Newer', 'Kronn Newer']);

      fireEvent.click(typeChip('all'));
      expect(shown()).toHaveLength(7);
    });

    it('stacks with the location filter and the search, each chip counting what the others leave', async () => {
      await show(library);
      openTab('automation');

      fireEvent.click(typeChip('quick_exec'));
      expect(shown()).toEqual(['Only Repo', 'Needs Approval']);
      // Location chips now count within the QE only: two in all, one in the repository only, one in both.
      expect(['all', 'repository', 'kronn', 'both'].map(option => count(locationChip(option)))).toEqual([2, 1, 0, 1]);

      fireEvent.click(locationChip('repository'));
      expect(shown()).toEqual(['Only Repo']);
      // Type chips count within the repository-only rows: one QE, nothing else.
      expect(['all', 'quick_prompt', 'quick_api', 'quick_exec', 'workflow'].map(type => count(typeChip(type)))).toEqual([1, 0, 0, 1, 0]);

      fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'no such thing' } });
      expect(shown()).toEqual([]);
      expect(screen.getByText(`${R}emptyFiltered`)).toBeInTheDocument();
      fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'only-repo' } });
      expect(shown()).toEqual(['Only Repo']);

      // Lifting the location filter keeps the type and the search in force.
      fireEvent.click(locationChip('all'));
      expect(shown()).toEqual(['Only Repo']);
      fireEvent.click(typeChip('all'));
      fireEvent.change(screen.getByRole('searchbox'), { target: { value: '' } });
      expect(shown()).toHaveLength(7);
    });

    it('starts each tab with every type again', async () => {
      await show(library);
      openTab('automation');
      fireEvent.click(typeChip('workflow'));
      openTab('skills');
      openTab('automation');
      expect(typeChip('all')).toHaveAttribute('aria-pressed', 'true');
      expect(shown()).toHaveLength(7);
    });

    it('folds the type and location chips behind "Filtres (n)" at 400 px, next to a search that stays', async () => {
      vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: true, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
      await show(library);
      openTab('automation');

      expect(screen.queryByRole('group', { name: `${R}types` })).toBeNull();
      expect(screen.queryByRole('group', { name: `${R}filters` })).toBeNull();
      expect(screen.getByRole('searchbox')).toBeInTheDocument();
      const fold = screen.getByRole('button', { name: 'collection.filters' });
      expect(fold).toHaveAttribute('aria-expanded', 'false');

      fireEvent.click(fold);
      expect(fold).toHaveAttribute('aria-expanded', 'true');
      fireEvent.click(typeChip('quick_prompt'));
      fireEvent.click(locationChip('kronn'));
      expect(shown()).toEqual(['Only Kronn']);
      expect(screen.getByRole('button', { name: 'collection.filters (2)' })).toBe(fold);

      fireEvent.keyDown(fold, { key: 'Escape' });
      expect(fold).toHaveAttribute('aria-expanded', 'false');
      expect(screen.queryByRole('group', { name: `${R}types` })).toBeNull();
      // Folded, the filters still apply.
      expect(shown()).toEqual(['Only Kronn']);
    });
  });

  describe('400 px layout', () => {
    const mobile = (css: string) => css.slice(css.indexOf('@media (max-width: 640px)'));

    it('stacks a row on two levels with full-width controls of at least 44 px', () => {
      const rules = mobile(panelCss);
      expect(rules).toContain('grid-template-areas');
      expect(rules).toMatch(/\.rr-cell-action \.rr-action[^}]*min-height: 44px/);
      expect(rules).toMatch(/\.rr-cell-action \{ grid-area: action/);
      expect(rules).toMatch(/\.rr-head \{ display: none/);
    });

    it('keeps the search field at its own height instead of stretching it along the stacked toolbar', () => {
      const rules = mobile(panelCss);
      expect(rules).toMatch(/\.rr-toolbar \{ flex-direction: column; align-items: stretch; \}/);
      // A 200px flex-basis is a 200px tall field once the toolbar is a column.
      expect(rules).toMatch(/\.rr-search \{[^}]*flex: 0 0 auto[^}]*align-self: stretch[^}]*min-height: 44px/);
      expect(panelCss).toMatch(/\.rr-search \{[^}]*flex: 1 1 200px/);
      expect(rules.indexOf('.rr-search {')).toBeGreaterThan(rules.indexOf('.rr-toolbar {'));
    });

    it('opens the sheet full screen with 44 px controls', () => {
      const rules = mobile(sheetsCss);
      expect(rules).toMatch(/\.rr-modal[^{]*\{[^}]*width: 100%; height: 100%/);
      expect(rules).toMatch(/\.rr-modal \.rr-button[^}]*min-height: 44px/);
    });

    it('folds its filters into a full-width, 44 px button instead of stretching the toolbar', () => {
      expect(foldCss).toMatch(/\.kr-filter-fold-toggle \{[^}]*width: 100%[^}]*min-height: 44px/);
      expect(foldCss).toMatch(/\.kr-filter-fold \{[^}]*width: 100%[^}]*min-width: 0/);
      expect(foldCss).toMatch(/\.kr-filter-fold-label \{[^}]*text-overflow: ellipsis/);
    });

    it('uses design tokens only', () => {
      for (const css of [panelCss, sheetsCss, foldCss]) {
        expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(|var\(--(?!kr-)/);
      }
    });
  });

  describe('linked resources', () => {
    const ghost = { id: 'ghost', name: 'ghost', kind: 'quick_exec' as const };
    /** Nightly triage uses Review, Fetch, Board and a Quick Exec that no longer exists. */
    const linked = (status: 'kronn_only' | 'repository_only' = 'kronn_only') => {
      const idOf = (kind: string, id: string) => (status === 'repository_only' ? `repository:${kind}:${id}` : id);
      const make = (kind: 'quick_prompt' | 'quick_api' | 'artifact', id: string, name: string) => (
        resource({ id: idOf(kind, id), name, slug: id, kind, status })
      );
      const review = make('quick_prompt', 'review', 'Review');
      const fetch = make('quick_api', 'fetch', 'Fetch');
      const board = make('artifact', 'board', 'Board');
      const nightly = resource({
        id: idOf('workflow', 'nightly-triage'), name: 'Nightly triage', slug: 'nightly-triage', kind: 'workflow', status,
        uses: [link(review), link(fetch), link(board), link(ghost, true)],
      });
      const usedByNightly = [link(nightly)];
      return listing({
        resources: [
          nightly,
          { ...review, used_by: usedByNightly },
          { ...fetch, used_by: usedByNightly },
          { ...board, used_by: usedByNightly },
        ],
      });
    };
    const tick = (name: string) => fireEvent.click(screen.getByRole('checkbox', { name: `${R}include:${name}` }));
    const ticked = (name: string) => expect(screen.getByRole('checkbox', { name: `${R}include:${name}` })).toBeChecked();
    const badge = (row: HTMLElement, text: string) => within(row).getByText(text).closest('.rr-links-badge');

    it('shows a discreet count of linked items on the row, and warns when a reference leads nowhere', async () => {
      await show(linked());
      openTab('automation');

      const nightly = badge(rowOf('Nightly triage'), `${R}links.count:4`);
      expect(nightly).toHaveAttribute('data-missing', 'true');
      expect(nightly).toHaveAttribute('title', `${R}links.summary:4|0`);
      const review = badge(rowOf('Review'), `${R}links.count:1`);
      expect(review).not.toHaveAttribute('data-missing');
      expect(review).toHaveAttribute('title', `${R}links.summary:0|1`);
    });

    it('shows no count on a resource nothing is linked to', async () => {
      await show(listing({ resources: [resource({ id: 'solo', name: 'Solo', kind: 'quick_prompt', status: 'kronn_only' })] }));
      openTab('automation');

      expect(within(rowOf('Solo')).queryByText(/links\.count/)).not.toBeInTheDocument();
    });

    it('lists "Uses" and "Used by" in the sheet, opens a linked resource on click and marks a missing one', async () => {
      await show(linked());
      openTab('automation');

      fireEvent.click(within(rowOf('Nightly triage')).getByRole('button', { name: 'Nightly triage' }));
      const sheet = within(await screen.findByTestId('resource-links'));
      const listOf = (scope: typeof sheet, side: string) => within(
        scope.getByRole('heading', { name: new RegExp(`${R}links\\.${side}`) }).parentElement as HTMLElement,
      );
      const uses = listOf(sheet, 'uses');
      expect(uses.getAllByRole('listitem')).toHaveLength(4);
      ['Review', 'Fetch', 'Board'].forEach(name => expect(uses.getByRole('button', { name })).toBeInTheDocument());
      expect(uses.queryByRole('button', { name: 'ghost' })).not.toBeInTheDocument();
      expect(uses.getByText('ghost')).toBeInTheDocument();
      expect(uses.getByText(`${R}links.missing`)).toBeInTheDocument();
      expect(listOf(sheet, 'usedBy').getByText(`${R}links.none`)).toBeInTheDocument();

      fireEvent.click(uses.getByRole('button', { name: 'Review' }));
      expect(await screen.findByRole('dialog', { name: 'Review' })).toBeInTheDocument();
      const reviewUsedBy = listOf(within(screen.getByTestId('resource-links')), 'usedBy');

      fireEvent.click(reviewUsedBy.getByRole('button', { name: 'Nightly triage' }));
      expect(await screen.findByRole('dialog', { name: 'Nightly triage' })).toBeInTheDocument();
    });

    it('shows the links while the differences load, and loads those of the resource a link opens', async () => {
      const review = resource({ id: 'qp-review', name: 'Review', slug: 'review', kind: 'quick_prompt', status: 'conflict' });
      const nightly = resource({
        id: 'wf-1', name: 'Nightly triage', slug: 'nightly-triage', kind: 'workflow', status: 'conflict', uses: [link(review)],
      });
      let resolveNightly: (value: unknown) => void = () => {};
      repositoryResourceComparison.mockReturnValueOnce(new Promise(done => { resolveNightly = done; }));
      repositoryResourceComparison.mockResolvedValueOnce({
        file_diffs: [], field_diff: [{ field: 'prompt_template', repository: 'old prompt', kronn: 'new prompt' }],
      });
      await show(listing({ resources: [nightly, { ...review, used_by: [link(nightly)] }] }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Nightly triage'), 'compare'));
      const links = within(await screen.findByTestId('resource-links'));
      expect(screen.getByTestId('repository-compare-loading')).toBeInTheDocument();
      expect(repositoryResourceComparison).toHaveBeenLastCalledWith('project-1', 'workflow', 'wf-1');

      fireEvent.click(links.getByRole('button', { name: 'Review' }));
      expect(await screen.findByText('prompt_template')).toBeInTheDocument();
      expect(repositoryResourceComparison).toHaveBeenLastCalledWith('project-1', 'quick_prompt', 'qp-review');

      // The answer the first sheet was still waiting for must not land on this one.
      await act(async () => {
        resolveNightly({ file_diffs: [], field_diff: [{ field: 'trigger.schedule', repository: 'a', kronn: 'b' }] });
      });
      expect(screen.queryByText('trigger.schedule')).not.toBeInTheDocument();
      expect(screen.getByText('prompt_template')).toBeInTheDocument();
    });

    it('ticks everything a workflow needs when it is ticked, and says how many came along', async () => {
      await show(linked());
      openTab('automation');

      tick('Nightly triage');

      expect(screen.getByTestId('link-note')).toHaveTextContent(`${R}links.added:3`);
      ticked('Nightly triage');
      ticked('Review');
      ticked('Fetch');
      expect(screen.getByRole('button', { name: `${R}publishSelected:4` })).toBeInTheDocument();
      openTab('artifacts');
      ticked('Board');
    });

    it('refuses to untick what a ticked workflow still needs and names the workflow', async () => {
      await show(linked());
      openTab('automation');
      tick('Nightly triage');

      tick('Review');

      ticked('Review');
      expect(screen.getByTestId('link-note')).toHaveAttribute('data-tone', 'warning');
      expect(screen.getByTestId('link-note')).toHaveTextContent(
        `${R}links.blocked:Review|${R}links.requiredBy:Nightly triage`,
      );
      expect(screen.getByRole('button', { name: `${R}publishSelected:4` })).toBeInTheDocument();

      // Once the workflow is unticked, its dependencies are free again.
      tick('Nightly triage');
      tick('Review');
      expect(screen.getByRole('checkbox', { name: `${R}include:Review` })).not.toBeChecked();
      expect(screen.getByRole('button', { name: `${R}publishSelected:2` })).toBeInTheDocument();
    });

    it('writes the ticked group together: the workflow and everything it needs', async () => {
      await show(linked());
      openTab('automation');
      tick('Nightly triage');

      fireEvent.click(screen.getByRole('button', { name: `${R}publishSelected:4` }));
      const dialog = within(await screen.findByRole('dialog'));
      fireEvent.click(dialog.getByRole('button', { name: `${R}publishSelected:4` }));

      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledTimes(4));
      const written = publishRepositoryResource.mock.calls.map(([, request]) => `${request.kind}:${request.id}`).sort();
      expect(written).toEqual(['artifact:board', 'quick_api:fetch', 'quick_prompt:review', 'workflow:nightly-triage']);
    });

    it('announces the dependencies of a single write and includes them by default', async () => {
      await show(linked());
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Nightly triage'), 'publish'));
      const dialog = within(await screen.findByRole('dialog'));

      const announced = within(dialog.getByTestId('transfer-linked'));
      expect(announced.getByText(`${R}links.transfer.introRepository:3|Nightly triage`)).toBeInTheDocument();
      ['Review', 'Fetch', 'Board'].forEach(name => expect(announced.getByText(name)).toBeInTheDocument());
      expect(announced.getByRole('checkbox', { name: `${R}links.transfer.include:3` })).toBeChecked();
      expect(announced.queryByRole('alert')).not.toBeInTheDocument();
      expect(announced.getByText(`${R}links.transfer.missing:1|ghost`)).toBeInTheDocument();
      expect(dialog.getByText(`${R}effect.linkedIncluded:3`)).toBeInTheDocument();

      fireEvent.click(dialog.getByRole('button', { name: `${R}action.publish` }));
      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledTimes(4));
      const written = publishRepositoryResource.mock.calls.map(([, request]) => request.id);
      expect(written.at(-1)).toBe('nightly-triage');
      expect(written.slice(0, 3).sort()).toEqual(['board', 'fetch', 'review']);
    });

    it('lets a single write continue without them, warning that it will only partly work', async () => {
      await show(linked());
      openTab('automation');
      fireEvent.click(actionIn(rowOf('Nightly triage'), 'publish'));
      const dialog = within(await screen.findByRole('dialog'));

      fireEvent.click(dialog.getByRole('checkbox', { name: `${R}links.transfer.include:3` }));

      expect(dialog.getByRole('alert')).toHaveTextContent(`${R}links.transfer.partial:Nightly triage`);
      expect(dialog.queryByText(`${R}effect.linkedIncluded:3`)).not.toBeInTheDocument();
      fireEvent.click(dialog.getByRole('button', { name: `${R}action.publish` }));
      await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledTimes(1));
      expect(publishRepositoryResource).toHaveBeenCalledWith('project-1', {
        kind: 'workflow', id: 'nightly-triage', overwrite_repository_changes: false,
      });
    });

    it('announces the dependencies of a single load into Kronn and loads them first by default', async () => {
      await show(linked('repository_only'));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Nightly triage'), 'import'));
      const dialog = within(await screen.findByRole('dialog'));
      const announced = within(dialog.getByTestId('transfer-linked'));
      expect(announced.getByText(`${R}links.transfer.introKronn:3|Nightly triage`)).toBeInTheDocument();
      expect(announced.getByRole('checkbox', { name: `${R}links.transfer.include:3` })).toBeChecked();

      fireEvent.click(dialog.getByRole('button', { name: `${R}action.import` }));
      await waitFor(() => expect(importRepositoryResource).toHaveBeenCalledTimes(4));
      const loaded = importRepositoryResource.mock.calls.map(([, request]) => request.slug);
      expect(loaded.at(-1)).toBe('nightly-triage');
      expect(loaded.slice(0, 3).sort()).toEqual(['board', 'fetch', 'review']);
      expect(publishRepositoryResource).not.toHaveBeenCalled();
    });

    it('announces nothing for a resource with no dependencies', async () => {
      await show(listing({ resources: [resource({ id: 'solo', name: 'Solo', kind: 'quick_prompt', status: 'kronn_only' })] }));
      openTab('automation');

      fireEvent.click(actionIn(rowOf('Solo'), 'publish'));
      const dialog = await screen.findByRole('dialog');

      expect(within(dialog).queryByTestId('transfer-linked')).not.toBeInTheDocument();
    });

    describe('Tout aligner', () => {
      const late = () => {
        const child = resource({ id: 'q', name: 'Child prompt', slug: 'child', kind: 'quick_prompt', status: 'kronn_newer' });
        const parent = resource({ id: 'w', name: 'Parent flow', slug: 'parent', kind: 'workflow', status: 'kronn_newer', uses: [link(child)] });
        const remote = resource({ id: 'r', name: 'Remote prompt', slug: 'remote', kind: 'quick_prompt', status: 'repository_newer' });
        return listing({ resources: [parent, { ...child, used_by: [link(parent)] }, remote] });
      };
      const openAlign = async (data: ReturnType<typeof listing>) => {
        await show(data);
        openTab('automation');
        fireEvent.click(screen.getByTestId('align-all'));
        return within(await screen.findByRole('dialog'));
      };
      const line = (dialog: ReturnType<typeof within>, name: RegExp) => dialog.getByRole('checkbox', { name });

      it('keeps a line ticked while a ticked line needs it, and says who', async () => {
        const dialog = await openAlign(late());

        fireEvent.click(line(dialog, /Child prompt/));

        expect(line(dialog, /Child prompt/)).toBeChecked();
        expect(dialog.getByTestId('align-link-note')).toHaveAttribute('data-tone', 'warning');
        expect(dialog.getByTestId('align-link-note')).toHaveTextContent(
          `${R}links.blocked:Child prompt|${R}links.requiredBy:Parent flow`,
        );
        expect(dialog.getByRole('button', { name: `${R}align.confirm:3` })).toBeInTheDocument();
      });

      it('ticks what a line needs when it is ticked back, and moves the whole group', async () => {
        const dialog = await openAlign(late());
        fireEvent.click(line(dialog, /Parent flow/));
        fireEvent.click(line(dialog, /Child prompt/));
        expect(line(dialog, /Parent flow/)).not.toBeChecked();
        expect(line(dialog, /Child prompt/)).not.toBeChecked();
        expect(dialog.getByRole('button', { name: `${R}align.confirm:1` })).toBeInTheDocument();

        fireEvent.click(line(dialog, /Parent flow/));

        expect(line(dialog, /Child prompt/)).toBeChecked();
        expect(dialog.getByTestId('align-link-note')).toHaveTextContent(`${R}links.added:1`);
        fireEvent.click(dialog.getByRole('button', { name: `${R}align.confirm:3` }));
        await waitFor(() => expect(publishRepositoryResource).toHaveBeenCalledTimes(2));
        expect(importRepositoryResource).toHaveBeenCalledWith('project-1', { kind: 'quick_prompt', slug: 'remote', overwrite_kronn_changes: false }, expect.any(Function));
        expect(publishRepositoryResource.mock.calls.map(([, request]) => request.id).sort()).toEqual(['q', 'w']);
      });

      it('unticks two lines that need each other together', async () => {
        const first = resource({ id: 'a', name: 'Alpha flow', slug: 'alpha', kind: 'workflow', status: 'kronn_newer' });
        const second = resource({ id: 'b', name: 'Beta flow', slug: 'beta', kind: 'workflow', status: 'kronn_newer' });
        const dialog = await openAlign(listing({
          resources: [
            { ...first, uses: [link(second)], used_by: [link(second)] },
            { ...second, uses: [link(first)], used_by: [link(first)] },
          ],
        }));

        fireEvent.click(line(dialog, /Beta flow/));

        expect(line(dialog, /Alpha flow/)).not.toBeChecked();
        expect(line(dialog, /Beta flow/)).not.toBeChecked();
        expect(dialog.getByTestId('align-link-note')).toHaveTextContent(`${R}links.removed:1`);

        fireEvent.click(line(dialog, /Alpha flow/));
        expect(line(dialog, /Beta flow/)).toBeChecked();
      });
    });

    describe('a loop between two resources', () => {
      it('ticks both when one is ticked and unticks both together', async () => {
        const first = resource({ id: 'a', name: 'Alpha flow', slug: 'alpha', kind: 'workflow', status: 'kronn_only' });
        const second = resource({ id: 'b', name: 'Beta flow', slug: 'beta', kind: 'workflow', status: 'kronn_only' });
        await show(listing({
          resources: [
            { ...first, uses: [link(second)], used_by: [link(second)] },
            { ...second, uses: [link(first)], used_by: [link(first)] },
          ],
        }));
        openTab('automation');

        tick('Alpha flow');
        ticked('Alpha flow');
        ticked('Beta flow');
        expect(screen.getByRole('button', { name: `${R}publishSelected:2` })).toBeInTheDocument();

        tick('Beta flow');
        expect(screen.getByRole('checkbox', { name: `${R}include:Alpha flow` })).not.toBeChecked();
        expect(screen.getByRole('checkbox', { name: `${R}include:Beta flow` })).not.toBeChecked();
        expect(screen.getByTestId('link-note')).toHaveTextContent(`${R}links.removed:1`);
      });
    });
  });
});

// KT-1140 — the project's skills split into Kronn's and the user's, with the
// same groups, labels and badges as the Automation page.
describe('ProjectRepositoryResourcesPanel — Kronn skills apart from the user\'s (KT-1140)', () => {
  const group = (key: string) => screen.getByRole('rowgroup', { name: `skills.group.${key}` });
  const names = (scope: HTMLElement) => within(scope).getAllByRole('row').map(row => row.querySelector('.rr-name-button')?.textContent);
  const badges = (name: string) => Array.from(rowOf(name).querySelectorAll('.skill-group-badge')).map(badge => badge.textContent);

  it('lists the built-in skills under « Skills Kronn » and the custom, project and repository ones under « Mes skills », with their badges', async () => {
    await show(listing({
      skills_present: [
        skill({ id: 'rust', name: 'Rust', is_builtin: true, status: 'up_to_date', repository_paths: ['.agents/skills/rust/SKILL.md'] }),
        skill({ id: 'go', name: 'Go', is_builtin: true, status: 'conflict', repository_paths: ['.agents/skills/go/SKILL.md'] }),
        skill({ id: 'custom-team', name: 'Team review', provenance: 'kronn', status: 'kronn_only', project_owned: true }),
        skill({ id: 'custom-kept', name: 'Kept', status: 'repository_newer', repository_paths: ['.agents/skills/kept/SKILL.md'] }),
        skill({ id: 'repository:project-1:block', name: 'block', provenance: 'repository', status: 'native_skill', referenced: true, repository_paths: ['.agents/skills/block/SKILL.md'] }),
      ],
    }));
    openTab('skills');

    const sections = Array.from(document.querySelectorAll('[role="rowgroup"]')).map(section => section.getAttribute('aria-label'));
    expect(sections.slice(0, 2)).toEqual(['skills.group.kronn', 'skills.group.mine']);
    expect(names(group('kronn'))).toEqual(expect.arrayContaining(['Rust', 'Go']));
    expect(names(group('kronn'))).toHaveLength(2);
    expect(names(group('mine'))).toEqual(expect.arrayContaining(['Team review', 'Kept', 'block']));
    expect(names(group('mine'))).toHaveLength(3);
    expect(screen.queryByRole('rowgroup', { name: `${R}skills.present` })).toBeNull();

    expect(badges('Rust')).toEqual([]);
    expect(badges('Go')).toEqual(['skills.group.badge.unsynced']);
    expect(badges('Team review')).toEqual(['skills.group.badge.project']);
    expect(badges('Kept')).toEqual(['skills.group.badge.unsynced']);
    expect(badges('block')).toEqual(['skills.group.badge.repository']);
  });
});

describe('KT-2202 — bundles committed in the repository', () => {
  const bundle = (overrides: Partial<RepositoryBundle> & Pick<RepositoryBundle, 'path' | 'kind' | 'name'>): RepositoryBundle => ({
    slug: overrides.path.split('/').slice(-2)[0],
    status: 'repository_only',
    repository_fingerprint: 'sha:1',
    uncommitted: false,
    ...overrides,
  });
  const nightly = bundle({ path: 'automations/nightly/nightly.kronn-workflow.json', kind: 'workflow', name: 'Nightly' });
  const board = bundle({ path: 'docs/board/board.kronn-artifact.json', kind: 'artifact', name: 'Board' });
  const bundleRow = (name: string) => within(screen.getByTestId('repository-bundles')).getByText(name).closest('[role="row"]') as HTMLElement;

  beforeEach(() => {
    repositoryBundleContent.mockReset();
    publishRepositoryBundle.mockReset();
    localStorage.removeItem('kronn:projectRepositoryResourcesTab');
  });

  it('lists a workflow bundle under Automation and an Artifact bundle under Artifacts, each counted on its tab', async () => {
    await show(listing({ bundles: [nightly, board] }));
    openTab('automation');
    expect(screen.getByRole('tab', { name: /tab\.automation/ })).toHaveTextContent('1');
    expect(within(bundleRow('Nightly')).getByText(`${R}status.repository_only`)).toBeInTheDocument();
    expect(screen.queryByText('Board')).not.toBeInTheDocument();
    openTab('artifacts');
    expect(within(screen.getByTestId('repository-bundles')).getByTitle(board.path)).toHaveTextContent(board.path);
    expect(screen.queryByText('Nightly')).not.toBeInTheDocument();
    expect(screen.queryByText(`${R}emptyArtifacts`)).not.toBeInTheDocument();
  });

  it('loads an Artifact bundle into the import dialog with the bundle it came from', async () => {
    repositoryBundleContent.mockResolvedValue({ path: board.path, content: '{"kind":"kronn.artifact"}' });
    await show(listing({ bundles: [board] }));
    openTab('artifacts');
    fireEvent.click(screen.getByRole('button', { name: `${R}bundles.importNamed:Board` }));
    const dialog = await screen.findByTestId('artifact-import');
    expect(repositoryBundleContent).toHaveBeenCalledWith('project-1', board.path);
    expect(dialog).toHaveTextContent('{"kind":"kronn.artifact"}');
    expect(dialog).toHaveAttribute('data-file', 'board.kronn-artifact.json');
    expect(dialog).toHaveAttribute('data-project', 'project-1');
    expect(JSON.parse(dialog.getAttribute('data-origin') ?? '')).toEqual({ project_id: 'project-1', path: board.path });
  });

  it('hands a workflow bundle to Automation, which owns the workflow import', async () => {
    const onImportWorkflowBundle = vi.fn();
    await show(listing({ bundles: [nightly] }), { onImportWorkflowBundle });
    openTab('automation');
    fireEvent.click(screen.getByRole('button', { name: `${R}bundles.importNamed:Nightly` }));
    expect(onImportWorkflowBundle).toHaveBeenCalledWith({ project_id: 'project-1', path: nightly.path });
    expect(repositoryBundleContent).not.toHaveBeenCalled();
  });

  it('opens the copy of an imported bundle, whatever side moved since', async () => {
    const onOpenBundleCopy = vi.fn();
    const imported = { ...nightly, status: 'repository_newer' as const, target_id: 'wf-9', imported_at: '2026-12-01T10:00:00Z' };
    await show(listing({ bundles: [imported], can_write_repository: false }), { onOpenBundleCopy });
    openTab('automation');
    const row = bundleRow('Nightly');
    expect(within(row).getByText(`${R}status.repository_newer`)).toBeInTheDocument();
    expect(within(row).queryByRole('button', { name: /importNamed/ })).not.toBeInTheDocument();
    fireEvent.click(within(row).getByRole('button', { name: `${R}bundles.open` }));
    expect(onOpenBundleCopy).toHaveBeenCalledWith(imported);
  });

  it('offers to update a workflow copy whose bundle moved, and asks first when Kronn changed it too', async () => {
    const onImportWorkflowBundle = vi.fn();
    const newer = { ...nightly, status: 'repository_newer' as const, target_id: 'wf-9' };
    const both = { ...nightly, path: 'a/both/both.kronn-workflow.json', slug: 'both', name: 'Both', status: 'conflict' as const, target_id: 'wf-8' };
    const same = { ...nightly, path: 'a/same/same.kronn-workflow.json', slug: 'same', name: 'Same', status: 'up_to_date' as const, target_id: 'wf-7' };
    await show(listing({ bundles: [newer, both, same] }), { onImportWorkflowBundle });
    openTab('automation');

    expect(within(bundleRow('Same')).queryByRole('button', { name: /updateNamed/ })).not.toBeInTheDocument();
    await act(async () => { fireEvent.click(within(bundleRow('Nightly')).getByRole('button', { name: `${R}bundles.updateNamed:Nightly` })); });
    expect(onImportWorkflowBundle).toHaveBeenLastCalledWith({ project_id: 'project-1', path: nightly.path, update_copy: 'if_unchanged' });

    const row = bundleRow('Both');
    fireEvent.click(within(row).getByRole('button', { name: `${R}bundles.updateNamed:Both` }));
    expect(onImportWorkflowBundle).toHaveBeenCalledTimes(1);
    expect(within(row).getByText(`${R}bundles.overwriteQuestion`)).toBeInTheDocument();
    fireEvent.click(within(row).getByRole('button', { name: 'imp.cancel' }));
    expect(within(row).queryByText(`${R}bundles.overwriteQuestion`)).not.toBeInTheDocument();
    expect(onImportWorkflowBundle).toHaveBeenCalledTimes(1);
    fireEvent.click(within(row).getByRole('button', { name: `${R}bundles.updateNamed:Both` }));
    fireEvent.click(within(row).getByRole('button', { name: `${R}bundles.overwrite` }));
    expect(onImportWorkflowBundle).toHaveBeenLastCalledWith({ project_id: 'project-1', path: both.path, update_copy: 'overwrite' });
  });

  it('writes what changed in Kronn over the bundle, and says what was masked and what is left to commit', async () => {
    const ours = { ...board, status: 'kronn_newer' as const, target_id: 'page-1' };
    const both = { ...board, path: 'x/both/kronn-artifact.json', name: 'Both', status: 'conflict' as const, target_id: 'page-2' };
    const written = { ...board, path: 'x/done/kronn-artifact.json', name: 'Done', status: 'up_to_date' as const, target_id: 'page-3', uncommitted: true };
    publishRepositoryBundle.mockResolvedValue({ path: ours.path, masked: 2 });
    await show(listing({ bundles: [ours, both, written] }));
    openTab('artifacts');
    expect(within(bundleRow('Done')).getByText(`${R}bundles.uncommitted`)).toBeInTheDocument();
    expect(within(bundleRow('Done')).queryByRole('button', { name: /publishNamed/ })).not.toBeInTheDocument();
    fireEvent.click(within(bundleRow('Board')).getByRole('button', { name: `${R}bundles.publishNamed:Board` }));
    await waitFor(() => expect(publishRepositoryBundle).toHaveBeenCalledWith('project-1', { path: ours.path }));
    expect(await screen.findByText(new RegExp(`${R}bundles.masked`))).toBeInTheDocument();

    fireEvent.click(within(bundleRow('Both')).getByRole('button', { name: `${R}bundles.publishNamed:Both` }));
    expect(publishRepositoryBundle).toHaveBeenCalledTimes(1);
    expect(within(bundleRow('Both')).getByText(`${R}bundles.publishQuestion`)).toBeInTheDocument();
    fireEvent.click(within(bundleRow('Both')).getByRole('button', { name: `${R}bundles.overwrite` }));
    await waitFor(() => expect(publishRepositoryBundle).toHaveBeenLastCalledWith('project-1', { path: both.path, replace: both.repository_fingerprint }));
  });

  it('offers no writing where Kronn may not write', async () => {
    await show(listing({ bundles: [{ ...board, status: 'kronn_newer' as const, target_id: 'page-1' }], can_write_repository: false }));
    openTab('artifacts');
    expect(screen.queryByRole('button', { name: /publishNamed/ })).not.toBeInTheDocument();
  });

  it('opens the update of an Artifact in its dialog (#953)', async () => {
    repositoryBundleContent.mockResolvedValueOnce({ path: board.path, content: '{}' });
    await show(listing({ bundles: [{ ...board, status: 'repository_newer' as const, target_id: 'page-1' }] }));
    openTab('artifacts');
    fireEvent.click(within(bundleRow('Board')).getByRole('button', { name: `${R}bundles.updateNamed:Board` }));
    expect(await screen.findByTestId('artifact-import')).toHaveAttribute('data-update', 'if_unchanged');
    expect(repositoryBundleContent).toHaveBeenCalledWith('project-1', board.path);
  });

  it('narrows bundles with the search and the location chips', async () => {
    const loaded = { ...board, path: 'x/loaded/loaded.kronn-artifact.json', slug: 'loaded', name: 'Loaded', status: 'up_to_date' as const, target_id: 'page-1' };
    await show(listing({ bundles: [board, loaded] }));
    openTab('artifacts');
    fireEvent.click(screen.getByRole('button', { name: named('filter.repository') }));
    expect(screen.getByText('Board')).toBeInTheDocument();
    expect(screen.queryByText('Loaded')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: named('filter.both') }));
    expect(screen.getByText('Loaded')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: named('filter.all') }));
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'board' } });
    expect(screen.getByText('Board')).toBeInTheDocument();
    expect(screen.queryByText('Loaded')).not.toBeInTheDocument();
  });
});

describe('the publication settings', () => {
  it('saves the folder, then shows a refused one on the field', async () => {
    repositoryResources.mockResolvedValue(listing());
    saveRepositorySettings.mockReset().mockResolvedValueOnce({ base_folder: 'kronn', publish_on_save: false }).mockRejectedValueOnce(new ApiRequestError('no', 'validation'));
    render(<ProjectRepositoryResourcesPanel projectId="p1" />);
    const field = await screen.findByLabelText('projects.repositoryResources.settings.folder');
    const save = screen.getByRole('button', { name: 'common.save', hidden: true });
    expect(save).toBeDisabled();
    fireEvent.change(field, { target: { value: 'team' } });
    fireEvent.click(save);
    await waitFor(() => expect(saveRepositorySettings).toHaveBeenCalledWith('p1', { base_folder: 'team', publish_on_save: false }));
    await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(save);
    expect(await screen.findByText('projects.repositoryResources.settings.folderRefused')).toBeInTheDocument();
  });

  it('turns publishing on save on and says why a resource was left alone', async () => {
    const settings = { base_folder: 'kronn', publish_on_save: false };
    repositoryResources.mockResolvedValue(listing({
      settings,
      resources: [resource({ id: 'w1', kind: 'workflow', name: 'Deploy', status: 'kronn_newer', publish_on_save_error: 'INDEX.md was edited' })],
    }));
    saveRepositorySettings.mockReset().mockImplementation((_id, saved) => Promise.resolve(saved));
    render(<ProjectRepositoryResourcesPanel projectId="p1" />);
    fireEvent.click(await screen.findByRole('switch', { hidden: true }));
    await waitFor(() => expect(saveRepositorySettings).toHaveBeenCalledWith('p1', { ...settings, publish_on_save: true }));
    fireEvent.click(screen.getByRole('tab', { name: /tab.automation/ }));
    expect(await screen.findByText(/onSaveFailed:INDEX.md was edited/)).toBeInTheDocument();
  });

  it('follows what it publishes and keeps what is ticked', async () => {
    const waiting = resource({ id: 'w1', kind: 'workflow', name: 'Deploy', status: 'kronn_newer' });
    const local = resource({ id: 'w2', kind: 'workflow', name: 'Local', status: 'kronn_only' });
    repositoryResources.mockResolvedValue(listing({ resources: [waiting, local] }));
    saveRepositorySettings.mockReset().mockImplementation((_id, saved) => Promise.resolve(saved));
    render(<ProjectRepositoryResourcesPanel projectId="p1" />);
    fireEvent.click(await screen.findByRole('tab', { name: /tab.automation/ }));
    const box = screen.getAllByRole('checkbox').find(item => !(item as HTMLInputElement).checked && !(item as HTMLInputElement).disabled)!;
    fireEvent.click(box);
    expect(screen.getByText(/attention.kronnNewer/)).toBeInTheDocument();
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      fireEvent.click(screen.getByRole('switch', { hidden: true }));
      await waitFor(() => expect(repositoryResources).toHaveBeenCalledTimes(2));
      repositoryResources.mockResolvedValue(listing({ resources: [{ ...waiting, status: 'up_to_date' }, local] }));
      await act(() => vi.advanceTimersByTimeAsync(3100));
      await waitFor(() => expect(screen.queryByText(/attention.kronnNewer/)).toBeNull());
      const calls = repositoryResources.mock.calls.length;
      await act(() => vi.advanceTimersByTimeAsync(10_000));
      expect(repositoryResources).toHaveBeenCalledTimes(calls);
      expect(screen.getByText(/publishSelected:1/)).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });
});
