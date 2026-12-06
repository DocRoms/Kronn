// KT-1924 — the one picker of skills, profiles and directives, shared by the
// new discussion, the discussion settings, the workflow wizard, the Quick
// Prompt bindings and the composer debate. The skill sections keep the reading
// of KT-923: grouped, searchable, read again on open.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AgentProfile, Directive, Project, ProjectUsedSkill, Skill, SkillCategory } from '../../types/generated';

const { skillsList, usedSkills, skillHistory, securityAll } = vi.hoisted(() => ({
  skillsList: vi.fn(),
  usedSkills: vi.fn(),
  skillHistory: vi.fn(),
  securityAll: vi.fn(),
}));
vi.mock('../../lib/api', () => ({
  skills: { list: skillsList, history: skillHistory, securityAll },
  projects: { usedSkills },
}));
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key) }),
}));

import { ContextPicker } from '../ContextPicker';

const t = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key);

const skill = (id: string, name: string, category: SkillCategory = 'Domain', description = '', over: Partial<Skill> = {}): Skill => ({
  id,
  name,
  description,
  icon: '🔧',
  category,
  content: '',
  is_builtin: true,
  token_estimate: 0,
  ...over,
});

const CATALOG = [
  skill('rust', 'Rust', 'Language', 'Idiomatic Rust'),
  skill('security', 'Security', 'Domain', 'Threat modelling'),
  skill('seo', 'SEO', 'Business'),
  skill('devops', 'DevOps', 'Domain'),
];

const used = (over: Partial<ProjectUsedSkill> = {}): ProjectUsedSkill => ({
  project_id: 'p1',
  slug: 'block-migration',
  name: 'Block migration',
  root: '.agents/skills',
  relative_path: '.agents/skills/block-migration/SKILL.md',
  referenced: true,
  published: false,
  ...over,
});

const project = (id: string, name: string, defaults: string[] = []) => ({
  id, name, default_skill_ids: defaults,
}) as Project;

const PROJECTS = [project('p1', 'front_site', ['devops']), project('p2', 'other')];

const profile = (id: string, persona: string, over: Partial<AgentProfile> = {}): AgentProfile => ({
  id, name: `${persona} role`, persona_name: persona, role: 'Architect', avatar: '🧠', color: '#c8a0ff',
  category: 'Technical', persona_prompt: 'You are…', is_builtin: true, token_estimate: 0, ...over,
} as AgentProfile);

const directive = (id: string, name: string, over: Partial<Directive> = {}): Directive => ({
  id, name, description: '', icon: '📋', category: 'Output', content: '', is_builtin: true, token_estimate: 0, ...over,
} as Directive);

interface Overrides {
  projectId?: string | null;
  selectedIds?: string[];
  onChange?: (ids: string[]) => void;
}

const renderPicker = (over: Overrides = {}) => {
  const onChange = over.onChange ?? vi.fn();
  const build = (next: Overrides) => (
    <ContextPicker
      t={t}
      projectId={next.projectId === undefined ? 'p1' : next.projectId}
      projects={PROJECTS}
      skills={{ catalog: CATALOG, selectedIds: next.selectedIds ?? [], onChange }}
    />
  );
  const view = render(build(over));
  return { ...view, onChange, rerenderWith: (next: Overrides) => view.rerender(build({ ...over, ...next })) };
};

const settled = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const section = (name: string) => document.querySelector(`[data-section="${name}"]`) as HTMLElement;

beforeEach(() => {
  skillsList.mockReset().mockResolvedValue(CATALOG);
  usedSkills.mockReset().mockResolvedValue([used()]);
  skillHistory.mockReset().mockResolvedValue([]);
  securityAll.mockReset().mockResolvedValue([]);
});

describe('ContextPicker — skills with a project', () => {
  it('lists what the project uses first, with where a repository skill lives', async () => {
    renderPicker();
    await settled();

    const skills = section('skills');
    expect(within(skills).getByText('disc.skillsUsedByProject')).toBeInTheDocument();
    const chip = within(skills).getByRole('button', { name: /Block migration/ });
    expect(chip).toHaveTextContent('automation.skill.originRepository:.agents/skills');
    expect(within(skills).getByRole('button', { name: /DevOps/ })).toBeInTheDocument();
  });

  it('folds the rest of the catalog behind "Voir les skills disponibles (N)", by category', async () => {
    renderPicker();
    await settled();

    const toggle = screen.getByRole('button', { name: 'automation.skill.availableToggle:3' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Rust')).not.toBeInTheDocument();

    fireEvent.click(toggle);
    const groups = [...document.querySelectorAll('.skill-picker-group')].map(group => group.getAttribute('data-category'));
    expect(groups).toEqual(['Language', 'Domain', 'Business']);
    expect(screen.getByRole('button', { name: /Rust/ })).toBeInTheDocument();
  });

  it('shows what is picked as removable chips, above the options', async () => {
    const { onChange } = renderPicker({ selectedIds: ['rust', 'repository:p1:block-migration'] });
    await settled();

    const picked = section('picked');
    expect(within(picked).getByText('contextPicker.picked')).toBeInTheDocument();
    const rust = within(picked).getByRole('button', { name: 'contextPicker.remove:Rust' });
    expect(picked.compareDocumentPosition(section('skills')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(rust);
    expect(onChange).toHaveBeenCalledWith(['repository:p1:block-migration']);
  });

  it('selects a repository skill under its stable id', async () => {
    const { onChange } = renderPicker();
    await settled();

    fireEvent.click(within(section('skills')).getByRole('button', { name: /Block migration/ }));
    expect(onChange).toHaveBeenCalledWith(['repository:p1:block-migration']);
  });

  it('a search on the name or the description opens what matches, folded skills included', async () => {
    renderPicker();
    await settled();
    const search = screen.getByRole('searchbox', { name: 'contextPicker.search' });

    fireEvent.change(search, { target: { value: 'threat' } });
    expect(screen.getByRole('button', { name: /Security/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Block migration/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Rust/ })).not.toBeInTheDocument();

    fireEvent.change(search, { target: { value: 'nothing-like-this' } });
    expect(screen.getByRole('status')).toHaveTextContent('contextPicker.noMatch:nothing-like-this');
  });

  it('follows the project the surface moves to', async () => {
    usedSkills.mockResolvedValue([used(), used({ project_id: 'p2', slug: 'hero', name: 'Hero banner' })]);
    const { rerenderWith } = renderPicker();
    await settled();
    expect(screen.getByRole('button', { name: /Block migration/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Hero banner/ })).not.toBeInTheDocument();

    rerenderWith({ projectId: 'p2' });
    expect(screen.getByRole('button', { name: /Hero banner/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Block migration/ })).not.toBeInTheDocument();
  });

  it('reads the lists again each time it opens', async () => {
    const first = renderPicker();
    await settled();
    expect(usedSkills).toHaveBeenCalledTimes(1);
    first.unmount();

    usedSkills.mockResolvedValue([used({ slug: 'hero', name: 'Hero banner' })]);
    renderPicker();
    await settled();
    expect(usedSkills).toHaveBeenCalledTimes(2);
    expect(skillsList).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('button', { name: /Hero banner/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Block migration/ })).not.toBeInTheDocument();
  });

  it('keeps a picked skill that vanished visible, flagged, and lets it be removed', async () => {
    usedSkills.mockResolvedValue([]);
    const { onChange } = renderPicker({ selectedIds: ['repository:p1:block-migration'] });
    await settled();

    const gone = within(section('picked')).getByRole('button', { name: /block-migration/ });
    expect(gone).toHaveAttribute('data-missing', 'true');
    expect(gone).toHaveAttribute('title', 'disc.skillUnavailable');
    fireEvent.click(gone);
    expect(onChange).toHaveBeenCalledWith([]);
  });

  it('flags no picked skill before the catalog has arrived, even with the used skills handed over (the wizard)', async () => {
    let answer: (skills: Skill[]) => void = () => {};
    skillsList.mockReturnValue(new Promise<Skill[]>(resolve => { answer = resolve; }));
    render(
      <ContextPicker
        t={t}
        projectId="p1"
        projects={PROJECTS}
        skills={{ catalog: [], usedSkills: [], selectedIds: ['rust'], onChange: vi.fn() }}
      />,
    );
    await settled();
    const pending = within(section('picked')).getByRole('button', { name: /rust/i });
    expect(pending).not.toHaveAttribute('data-missing', 'true');
    expect(pending).not.toHaveAttribute('title', 'disc.skillUnavailable');

    await act(async () => { answer(CATALOG); });
    const known = within(section('picked')).getByRole('button', { name: /Rust/ });
    expect(known).not.toHaveAttribute('data-missing', 'true');
  });

  it('never offers another project\'s skill, and flags one already picked (the wizard\'s project filter)', async () => {
    const scoped = skill('custom-p2', 'P2 only', 'Domain', '', { project_id: 'p2', is_builtin: false });
    skillsList.mockResolvedValue([...CATALOG, scoped]);
    renderPicker({ selectedIds: ['custom-p2'] });
    await settled();

    const foreign = within(section('picked')).getByRole('button', { name: /P2 only/ });
    expect(foreign).toHaveAttribute('data-missing', 'true');
    expect(foreign).toHaveAttribute('title', 'skills.otherProject');
    fireEvent.click(screen.getByRole('button', { name: 'automation.skill.availableToggle:3' }));
    expect(within(section('skills')).queryByRole('button', { name: /P2 only/ })).not.toBeInTheDocument();
  });

  it('keeps the lists in hand when a read fails', async () => {
    usedSkills.mockRejectedValue(new Error('offline'));
    skillsList.mockRejectedValue(new Error('offline'));
    renderPicker();
    await settled();

    expect(screen.getByRole('button', { name: /DevOps/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'automation.skill.availableToggle:3' }));
    expect(screen.getByRole('button', { name: /Rust/ })).toBeInTheDocument();
  });
});

describe('ContextPicker — skills without a project', () => {
  it('shows the catalog by category, unfolded', async () => {
    renderPicker({ projectId: null });
    await settled();

    expect(screen.queryByText('disc.skillsUsedByProject')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /availableToggle/ })).not.toBeInTheDocument();
    const groups = [...document.querySelectorAll('.skill-picker-group')].map(group => group.getAttribute('data-category'));
    expect(groups).toEqual(['Language', 'Domain', 'Business']);
    await waitFor(() => expect(screen.getByRole('button', { name: /Rust/ })).toBeInTheDocument());
    expect(screen.queryByRole('button', { name: /Block migration/ })).not.toBeInTheDocument();
  });

  it('offers only the recommended skills until a search reaches the rest (the debate)', async () => {
    render(
      <ContextPicker
        t={t}
        skills={{ catalog: CATALOG, offeredIds: ['security'], selectedIds: [], onChange: vi.fn() }}
      />,
    );
    await settled();
    expect(screen.getByRole('button', { name: /Security/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Rust/ })).not.toBeInTheDocument();

    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'rust' } });
    expect(screen.getByRole('button', { name: /Rust/ })).toBeInTheDocument();
  });

  it('shows the debate\'s offered skills directly with a project, the discussion\'s own included, unfolded', async () => {
    render(
      <ContextPicker
        t={t}
        projectId="p1"
        projects={PROJECTS}
        skills={{ catalog: CATALOG, offeredIds: ['security', 'rust'], selectedIds: [], onChange: vi.fn() }}
      />,
    );
    await settled();
    expect(screen.queryByRole('button', { name: /automation\.skill\.availableToggle/ })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Security/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Rust/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /SEO/ })).not.toBeInTheDocument();
  });
});

describe('ContextPicker — version pins', () => {
  it('shows the pinned version on the chip and offers the pin of a picked custom skill', async () => {
    const custom = skill('custom-review', 'Review', 'Domain', '', { is_builtin: false });
    skillsList.mockResolvedValue([...CATALOG, custom]);
    skillHistory.mockResolvedValue([
      { version_index: 1, current: false }, { version_index: 2, current: true },
    ]);
    const onChange = vi.fn();
    render(
      <ContextPicker
        t={t}
        skills={{ catalog: [...CATALOG, custom], versionPins: true, selectedIds: ['custom-review@1'], onChange }}
      />,
    );
    await settled();

    const chip = within(section('picked')).getByRole('button', { name: 'contextPicker.remove:Review' });
    expect(chip).toHaveTextContent('contextPicker.version:1');
    expect(screen.getByTestId('skill-version-pin-custom-review')).toBeInTheDocument();
    // Ticking it again from the options removes it whatever version it is pinned to.
    fireEvent.click(within(section('skills')).getByRole('button', { name: /Review/ }));
    expect(onChange).toHaveBeenCalledWith([]);
  });

  it('draws no pin where the surface does not offer them', async () => {
    const custom = skill('custom-review', 'Review', 'Domain', '', { is_builtin: false });
    render(<ContextPicker t={t} skills={{ catalog: [custom], selectedIds: ['custom-review'], onChange: vi.fn() }} />);
    await settled();
    expect(screen.queryByTestId('skill-version-pins')).not.toBeInTheDocument();
  });
});

describe('ContextPicker — profiles and directives', () => {
  const PROFILES = [profile('architect', 'Leo'), profile('qa', 'Mia', { role: 'QA lead' })];
  const DIRECTIVES = [
    directive('terse', 'Terse', { conflicts: ['verbose'] }),
    directive('verbose', 'Verbose'),
  ];

  it('picks and removes a profile and a directive, every kind in one search', () => {
    const onProfiles = vi.fn();
    const onDirectives = vi.fn();
    render(
      <ContextPicker
        t={t}
        profiles={{ catalog: PROFILES, selectedIds: ['qa'], onChange: onProfiles }}
        directives={{ catalog: DIRECTIVES, selectedIds: ['verbose'], onChange: onDirectives }}
      />,
    );

    fireEvent.click(within(section('profiles')).getByRole('button', { name: /Leo/ }));
    expect(onProfiles).toHaveBeenCalledWith(['qa', 'architect']);
    fireEvent.click(within(section('picked')).getByRole('button', { name: 'contextPicker.remove:Mia' }));
    expect(onProfiles).toHaveBeenLastCalledWith([]);

    // A directive in conflict with one picked says so.
    const terse = within(section('directives')).getByRole('button', { name: /Terse/ });
    expect(terse).toHaveAttribute('data-conflict', 'true');
    fireEvent.click(terse);
    expect(onDirectives).toHaveBeenCalledWith(['verbose', 'terse']);

    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'qa lead' } });
    expect(within(section('profiles')).getByRole('button', { name: /Mia/ })).toBeInTheDocument();
    expect(section('directives')).toBeNull();
  });

  it('reads no skill list when the surface picks no skill', () => {
    render(<ContextPicker t={t} directives={{ catalog: DIRECTIVES, selectedIds: [], onChange: vi.fn() }} />);
    expect(skillsList).not.toHaveBeenCalled();
    expect(section('skills')).toBeNull();
  });
});

describe('ContextPicker — security slot (KT-2257)', () => {
  it('draws what the surface hands for a skill, and nothing otherwise', async () => {
    render(
      <ContextPicker
        t={t}
        skills={{
          catalog: CATALOG, selectedIds: [], onChange: vi.fn(),
          securityOf: item => (item.id === 'rust' ? <span data-testid="security-rust">state</span> : null),
        }}
      />,
    );
    await settled();
    expect(within(screen.getByRole('button', { name: /Rust/ })).getByTestId('security-rust')).toBeInTheDocument();
    expect(screen.queryByText(/safe/i)).not.toBeInTheDocument();
  });
});

// KT-2268 — a skill chip shows the KT-2257 scan state; « no signal » draws
// nothing, so no chip ever reads as safe.
describe('ContextPicker — skill scan state', () => {
  const status = (skillId: string, state: 'blocked' | 'flagged' | 'no_signal' | 'unscanned') => ({
    skill_id: skillId, subject: skillId, hash: 'h', report: { state, findings: [], complete: state !== 'unscanned', incomplete_reasons: [] },
  });

  it('marks blocked, flagged and unscanned chips, and nothing for no signal', async () => {
    securityAll.mockResolvedValue([
      status('rust', 'blocked'), status('security', 'flagged'), status('seo', 'unscanned'), status('devops', 'no_signal'),
    ]);
    renderPicker({ projectId: null });
    await settled();
    const fold = screen.queryByRole('button', { name: /automation.skill.availableToggle/ });
    if (fold) fireEvent.click(fold);

    const mark = (name: RegExp) => within(screen.getByRole('button', { name })).queryByTestId('skill-scan-mark');
    expect(mark(/Rust/)).toHaveAttribute('data-state', 'blocked');
    expect(mark(/Rust/)).toHaveAccessibleName('scan.state.blocked');
    expect(mark(/Security/)).toHaveAttribute('data-state', 'flagged');
    expect(mark(/SEO/)).toHaveAttribute('data-state', 'unscanned');
    expect(mark(/DevOps/)).toBeNull();
  });

  it('draws the surface\'s own securityOf instead, without reading the scan', async () => {
    render(
      <ContextPicker
        t={t}
        projectId={null}
        skills={{ catalog: CATALOG, selectedIds: [], onChange: vi.fn(), securityOf: skill => <i data-testid="own-mark">{skill.id}</i> }}
      />,
    );
    await settled();
    const fold = screen.queryByRole('button', { name: /automation.skill.availableToggle/ });
    if (fold) fireEvent.click(fold);

    expect(screen.getAllByTestId('own-mark').length).toBeGreaterThan(0);
    expect(screen.queryByTestId('skill-scan-mark')).toBeNull();
    expect(securityAll).not.toHaveBeenCalled();
  });
});
