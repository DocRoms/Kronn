// KT-1924 — agent instructions (skills, profiles, directives) are managed in
// one place: Automation › « Consignes des agents ». What every surface needs to
// reach it, and the pins of the kinds the backend keeps none for, live here.
import { automationPath, type AutomationTab } from './routes';
import { repositorySkillsOf } from './automationSkills';
import type { AgentProfile, Directive, Project, ProjectUsedSkill, Skill } from '../types/generated';

/** The three tabs of « Consignes des agents », in their order. */
export const INSTRUCTION_KINDS = ['skills', 'profiles', 'directives'] as const satisfies readonly AutomationTab[];
export type InstructionKind = typeof INSTRUCTION_KINDS[number];

export function isInstructionKind(tab: string | null | undefined): tab is InstructionKind {
  return (INSTRUCTION_KINDS as readonly string[]).includes(tab ?? '');
}

/** The query parameter that opens the management place filtered on a project. */
export const INSTRUCTIONS_PROJECT_PARAM = 'project';

/** The management place, on one kind's tab, optionally filtered on a project. */
export function instructionsPath(kind: InstructionKind = 'skills', projectId?: string | null): string {
  const path = automationPath({ tab: kind, resourceId: null });
  return projectId ? `${path}?${INSTRUCTIONS_PROJECT_PARAM}=${encodeURIComponent(projectId)}` : path;
}

/** The project an address under `/workflows` asks the list to be filtered on. */
export function instructionsProjectFromSearch(search: string): string | null {
  const value = new URLSearchParams(search).get(INSTRUCTIONS_PROJECT_PARAM);
  return value && value.trim() ? value : null;
}

/** Where a pin is kept for each kind: the backend has none for these, the
 *  star must still do what it does on every other row (KT-914). */
export const INSTRUCTION_FAVORITES_STORAGE_KEYS = {
  skills: 'kronn:automationSkillFavorites',
  profiles: 'kronn:automationProfileFavorites',
  directives: 'kronn:automationDirectiveFavorites',
} as const satisfies Record<InstructionKind, string>;

export function readInstructionFavorites(kind: InstructionKind): Set<string> {
  try {
    const parsed = JSON.parse(localStorage.getItem(INSTRUCTION_FAVORITES_STORAGE_KEYS[kind]) ?? '[]') as unknown;
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((value): value is string => typeof value === 'string'));
  } catch {
    return new Set();
  }
}

export function writeInstructionFavorites(kind: InstructionKind, ids: ReadonlySet<string>): void {
  try {
    localStorage.setItem(INSTRUCTION_FAVORITES_STORAGE_KEYS[kind], JSON.stringify([...ids]));
  } catch {
    // localStorage may be unavailable in private/restricted browser modes.
  }
}

/** A profile comes with Kronn or was written by the user. */
export function profileOrigin(profile: Pick<AgentProfile, 'is_builtin'>): 'kronn' | 'personal' {
  return profile.is_builtin ? 'kronn' : 'personal';
}

/** A directive comes with Kronn, from a third party (it names its source), or
 *  was written by the user. */
export function directiveOrigin(directive: Pick<Directive, 'is_builtin' | 'source_url'>): 'kronn' | 'personal' | 'external' {
  return directive.source_url ? 'external' : directive.is_builtin ? 'kronn' : 'personal';
}

/** The projects whose new discussions start with this profile. */
export function projectsDefaultingToProfile<P extends Pick<Project, 'id' | 'default_profile_id'>>(
  profileId: string,
  projects: readonly P[],
): P[] {
  return projects.filter(project => project.default_profile_id === profileId);
}

/** The ids of `conflicts` typed in a form: comma separated, trimmed, no blanks. */
export function parseConflicts(text: string): string[] {
  return [...new Set(text.split(',').map(part => part.trim()).filter(Boolean))];
}

/** Where a skill that applies to a project comes from. */
export type AppliedSkillOrigin = 'default' | 'scoped' | 'repository';

export interface AppliedSkill {
  skill: Skill;
  origin: AppliedSkillOrigin;
  /** The folder a repository skill is read from. */
  root?: string;
}

/** The skills that apply to `project`, each once, with where it comes from:
 *  attached by default, scoped to the project, or held by its repository. */
export function appliedSkills(
  project: Pick<Project, 'id' | 'default_skill_ids'>,
  catalog: readonly Skill[],
  usedSkills: readonly ProjectUsedSkill[],
): AppliedSkill[] {
  const own = usedSkills.filter(used => used.project_id === project.id);
  const published = new Map(own.filter(used => used.skill_id).map(used => [used.skill_id as string, used.root]));
  const defaults = new Set(project.default_skill_ids ?? []);
  const fromCatalog = catalog.flatMap((skill): AppliedSkill[] => {
    if (defaults.has(skill.id)) return [{ skill, origin: 'default' }];
    if (skill.project_id === project.id) return [{ skill, origin: 'scoped' }];
    const root = published.get(skill.id);
    return root !== undefined ? [{ skill, origin: 'repository', root }] : [];
  });
  // `repositorySkillsOf` keeps the order of the project's repository-only entries.
  const repositoryOnly = own.filter(used => !used.skill_id);
  const fromRepository = repositorySkillsOf(usedSkills, project.id)
    .map((skill, index) => {
      const root = repositoryOnly[index]?.root;
      return { skill, origin: 'repository' as const, ...(root === undefined ? {} : { root }) };
    });
  return [...fromCatalog, ...fromRepository].sort((a, b) => a.skill.name.localeCompare(b.skill.name));
}
