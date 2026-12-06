import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import type { AgentProfile, Directive, ProjectUsedSkill, Skill } from '../../types/generated';

// KT-1924 — Project › AI & automation › « Consignes qui s'appliquent »:
// read-only, each skill with its origin, the default profile, the directives,
// and « Gérer » to the management place filtered on the project.

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: Array<string | number>) => (args.length > 0 ? `${key}:${args.join('|')}` : key),
  }),
}));

const api = vi.hoisted(() => ({
  skills: { list: vi.fn() },
  profiles: { list: vi.fn() },
  directives: { list: vi.fn() },
  projects: { usedSkills: vi.fn() },
}));
vi.mock('../../lib/api', () => api);

import { ProjectInstructionsPanel } from '../ProjectInstructionsPanel';
import { appliedSkills } from '../../lib/agentInstructions';

const skill = (over: Partial<Skill> & Pick<Skill, 'id' | 'name'>): Skill => ({
  description: '', icon: '🧩', category: 'Domain', content: '', is_builtin: false, token_estimate: 1, ...over,
});
const CATALOG: Skill[] = [
  skill({ id: 'review', name: 'Review' }),
  skill({ id: 'custom-alpha-only', name: 'Alpha only', project_id: 'p-alpha' }),
  skill({ id: 'custom-beta-only', name: 'Beta only', project_id: 'p-beta' }),
  skill({ id: 'published', name: 'Published' }),
  skill({ id: 'unused', name: 'Unused' }),
];
const USED: ProjectUsedSkill[] = [
  { project_id: 'p-alpha', slug: 'published', name: 'Published', root: '.agents/skills', relative_path: '.agents/skills/published/SKILL.md', referenced: false, published: true, skill_id: 'published' },
  { project_id: 'p-alpha', slug: 'migrate', name: 'Migrate', root: '.claude/skills', relative_path: '.claude/skills/migrate/SKILL.md', referenced: true, published: false },
  { project_id: 'p-beta', slug: 'elsewhere', name: 'Elsewhere', root: '.agents/skills', relative_path: '.agents/skills/elsewhere/SKILL.md', referenced: true, published: false },
] as ProjectUsedSkill[];
const PROJECT = { id: 'p-alpha', name: 'Alpha', default_skill_ids: ['review'], default_profile_id: 'kai' };

beforeEach(() => {
  api.skills.list.mockResolvedValue(CATALOG);
  api.projects.usedSkills.mockResolvedValue(USED);
  api.profiles.list.mockResolvedValue([{ id: 'kai', name: 'Architect', persona_name: 'Kai', avatar: '🏗️' } as AgentProfile]);
  api.directives.list.mockResolvedValue([{ id: 'terse', name: 'Terse', icon: '✂️' } as Directive]);
});
afterEach(cleanup);

describe('appliedSkills', () => {
  it('lists each skill that applies once, with its origin, and leaves out the others', () => {
    const applied = appliedSkills(PROJECT, CATALOG, USED);
    expect(applied.map(entry => [entry.skill.name, entry.origin, entry.root ?? null])).toEqual([
      ['Alpha only', 'scoped', null],
      ['Migrate', 'repository', '.claude/skills'],
      ['Published', 'repository', '.agents/skills'],
      ['Review', 'default', null],
    ]);
  });
});

describe('ProjectInstructionsPanel', () => {
  it('shows the skills with their origin, the default profile and the directives, read-only', async () => {
    render(<ProjectInstructionsPanel project={PROJECT} />);
    const skills = await screen.findByText(/Review/).then(node => node.closest('section') as HTMLElement);
    expect(within(skills).getByText('projects.instructions.originDefault')).toBeInTheDocument();
    expect(within(skills).getByText('projects.instructions.originScoped')).toBeInTheDocument();
    expect(within(skills).getByText('automation.skill.originRepository:.claude/skills')).toBeInTheDocument();
    expect(within(skills).queryByText(/Beta only|Elsewhere|Unused/)).toBeNull();
    const panel = screen.getByTestId('project-instructions');
    expect(within(panel).getByText(/Kai/)).toBeInTheDocument();
    expect(within(panel).getByText(/Terse/)).toBeInTheDocument();
    // Nothing to edit here.
    expect(within(panel).queryAllByRole('button')).toHaveLength(0);
    expect(within(panel).queryAllByRole('checkbox')).toHaveLength(0);
  });

  it('says when no skill applies and no profile is the default', async () => {
    render(<ProjectInstructionsPanel project={{ id: 'p-none', name: 'None', default_skill_ids: [], default_profile_id: null }} />);
    expect(await screen.findByText('projects.instructions.noSkill')).toBeInTheDocument();
    expect(screen.getByText('projects.instructions.noProfile')).toBeInTheDocument();
  });

  it('opens the management place filtered on the project', async () => {
    const onManage = vi.fn();
    render(<ProjectInstructionsPanel project={PROJECT} onManage={onManage} />);
    const manage = screen.getByRole('link', { name: /instructions.manage/ });
    expect(manage).toHaveAttribute('href', '/workflows/skills?project=p-alpha');
    fireEvent.click(manage);
    expect(onManage).toHaveBeenCalledTimes(1);
    await screen.findByText(/Review/);
  });

  it('says so when the catalog cannot be read', async () => {
    api.skills.list.mockRejectedValue(new Error('down'));
    render(<ProjectInstructionsPanel project={PROJECT} />);
    expect(await screen.findByRole('alert')).toHaveTextContent('common.error');
  });
});
