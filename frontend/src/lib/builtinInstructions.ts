import type { AgentProfile, Directive } from '../types/generated';

type Translate = (key: string, ...args: (string | number)[]) => string;

// KT-2328 — the built-in profiles and directives ship their names in English
// (one in French) in backend/src/profiles and backend/src/directives. They are
// read in the UI language by their stable id; a custom one keeps its own text.
export const BUILTIN_PROFILE_IDS = [
  'architect', 'batman', 'data-analyst', 'data-engineer', 'devils-advocate', 'entrepreneur',
  'game-developer', 'mentor', 'product-owner', 'qa-engineer', 'scrum-master', 'seo-growth',
  'sre', 'staff-engineer', 'tech-lead', 'technical-writer', 'translator', 'ux-designer',
] as const;
export const BUILTIN_DIRECTIVE_IDS = [
  'caveman', 'code-only', 'diff-only', 'json-output', 'markdown-report', 'step-by-step',
  'token-saver', 'verbose',
] as const;

const PROFILES: ReadonlySet<string> = new Set(BUILTIN_PROFILE_IDS);
const DIRECTIVES: ReadonlySet<string> = new Set(BUILTIN_DIRECTIVE_IDS);

/** A profile's name and role as the UI shows them. */
export function profileText(profile: Pick<AgentProfile, 'id' | 'name' | 'role' | 'is_builtin'>, t: Translate) {
  if (!profile.is_builtin || !PROFILES.has(profile.id)) return { name: profile.name, role: profile.role };
  return { name: t(`builtin.profile.${profile.id}.name`), role: t(`builtin.profile.${profile.id}.role`) };
}

/** A directive's name and description as the UI shows them. */
export function directiveText(directive: Pick<Directive, 'id' | 'name' | 'description' | 'is_builtin'>, t: Translate) {
  if (!directive.is_builtin || !DIRECTIVES.has(directive.id)) {
    return { name: directive.name, description: directive.description };
  }
  return {
    name: t(`builtin.directive.${directive.id}.name`),
    description: t(`builtin.directive.${directive.id}.description`),
  };
}

/** The name of the directive an id cites (a conflict), its id when none is known. */
export function directiveNameOf(id: string, catalog: readonly Directive[] | undefined, t: Translate): string {
  const directive = catalog?.find(item => item.id === id);
  if (directive) return directiveText(directive, t).name;
  return DIRECTIVES.has(id) ? t(`builtin.directive.${id}.name`) : id;
}
