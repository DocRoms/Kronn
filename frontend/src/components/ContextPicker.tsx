// KT-1924 — the one picker of agent instructions: skills, profiles and
// directives, wherever a discussion, a workflow step, a Quick Prompt or a
// debate carries some. A search, what is picked as removable chips, the version
// pin of a picked custom skill, then what can be picked, kind by kind. The
// skills of the surface's project come first (KT-923); a skill scoped to
// another project is never offered, and one already picked stays shown so it
// can be removed. Picked here, never edited: they are managed in Automation.
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { AlertTriangle, Check, ChevronRight, FileText, Search, UserCircle, X, Zap } from 'lucide-react';
import { projects as projectsApi, skills as skillsApi } from '../lib/api';
import { missingSkillLabel, skillPickerModel } from '../lib/discussionSkills';
import { offeredToProject, skillBaseId, skillPinnedVersion, type AutomationSkillEntry } from '../lib/automationSkills';
import type { AgentProfile, Directive, Project, ProjectUsedSkill, Skill } from '../types/generated';
import { ProfileTooltip } from './ProfileTooltip';
import { directiveNameOf, directiveText, profileText } from '../lib/builtinInstructions';
import SkillVersionPins from './SkillVersionPins';
import { SkillVariablesBadge } from './SkillVariablesBadge';
import { useSkillScanStates } from '../hooks/useSkillScanStates';
import { SkillScanMark } from './security/SkillScanMark';
import './ContextPicker.css';
import { skillIcon } from '../lib/skillIcon';

export type ContextKind = 'skills' | 'profiles' | 'directives';

/** One kind's selection, owned by the surface. */
interface KindBinding<T> {
  catalog: readonly T[];
  selectedIds: readonly string[];
  onChange: (ids: string[]) => void;
}

interface SkillBinding extends KindBinding<Skill> {
  /** Offer a version pin under each picked custom skill (KT-1447). */
  versionPins?: boolean;
  /** What the project's repository holds, when the surface already read it.
   *  Without it the picker reads it on mount. */
  usedSkills?: readonly ProjectUsedSkill[];
  /** The skills offered while nothing is searched (the debate's recommended
   *  ones); a search reaches the whole catalog. Absent: the whole catalog. */
  offeredIds?: readonly string[];
  /**
   * KT-2257 slot: the security state of a skill, drawn on its chip when the
   * surface knows it. Absent: nothing is drawn — never a "safe" mark.
   */
  securityOf?: (skill: Skill) => ReactNode;
}

interface Props {
  t: (key: string, ...args: (string | number)[]) => string;
  /** The surface's project: its skills first, another project's never offered. */
  projectId?: string | null;
  projects?: readonly Project[];
  skills?: SkillBinding | undefined;
  profiles?: KindBinding<AgentProfile> | undefined;
  directives?: KindBinding<Directive> | undefined;
  /** The chip style of the surface the picker sits in. */
  chipClassName?: string;
  testId?: string;
}

/** A picked item, as its chip reads. */
interface PickedChip {
  kind: ContextKind;
  id: string;
  label: string;
  icon: string;
  /** The version a picked custom skill is pinned to. */
  version: number | null;
  /** Why it cannot be used here: nothing answers to the id any more, or it
   *  is another project's skill. Null when it can. */
  unavailable: string | null;
}

const toggled = (ids: readonly string[], id: string, same: (a: string, b: string) => boolean = (a, b) => a === b): string[] => (
  ids.some(current => same(current, id)) ? ids.filter(current => !same(current, id)) : [...ids, id]
);
const sameSkill = (a: string, b: string) => skillBaseId(a) === skillBaseId(b);
// Stable empties: a memo keyed on them does not run again at every render.
const NO_SKILLS: readonly Skill[] = [];
const NO_USED_SKILLS: readonly ProjectUsedSkill[] = [];
const NO_IDS: readonly string[] = [];

function matches(query: string, ...texts: (string | null | undefined)[]): boolean {
  const needle = query.trim().toLowerCase();
  return !needle || texts.some(text => (text ?? '').toLowerCase().includes(needle));
}

export function ContextPicker({ t, projectId = null, projects = [], skills, profiles, directives, chipClassName = 'disc-chip', testId = 'context-picker' }: Props) {
  const [query, setQuery] = useState('');
  const [availableOpen, setAvailableOpen] = useState(false);
  const [readCatalog, setReadCatalog] = useState<readonly Skill[] | null>(null);
  const [readUsed, setReadUsed] = useState<readonly ProjectUsedSkill[] | null>(null);
  const [loaded, setLoaded] = useState(false);
  const latest = useRef(0);
  const wantsSkills = Boolean(skills);
  const providedUsed = skills?.usedSkills;
  // KT-2268 — without a surface's own securityOf, the chips show the scan state.
  const scanStates = useSkillScanStates(wantsSkills && !skills?.securityOf);

  // Read when it opens, and when the project changes: a skill just attached,
  // published or used elsewhere is here the next time (KT-923).
  useEffect(() => {
    if (!wantsSkills) return;
    const request = ++latest.current;
    const read = <T,>(call: () => Promise<T>): Promise<T | null> => Promise.resolve().then(call).catch(() => /* keeps what the surface handed over */ null);
    void Promise.all([
      read(() => skillsApi.list()),
      providedUsed ? Promise.resolve(null) : read(() => projectsApi.usedSkills()),
    ]).then(([catalog, used]) => {
      if (request !== latest.current) return;
      // A failed read keeps what the surface handed over.
      if (Array.isArray(catalog)) setReadCatalog(catalog);
      if (Array.isArray(used)) setReadUsed(used);
      setLoaded(true);
    });
    return () => { latest.current += 1; };
  }, [projectId, wantsSkills, providedUsed]);

  // An empty answer never hides the catalog the surface handed over.
  const surfaceCatalog = skills?.catalog;
  const skillCatalog = useMemo(
    () => (readCatalog && readCatalog.length > 0 ? readCatalog : surfaceCatalog ?? NO_SKILLS),
    [readCatalog, surfaceCatalog],
  );
  const usedSkills = providedUsed ?? readUsed ?? NO_USED_SKILLS;
  // A surface that does not hold the project list still filters on its id:
  // its default skills are then simply unknown.
  const project = useMemo(
    () => (projectId
      ? projects.find(candidate => candidate.id === projectId) ?? { id: projectId, name: projectId, default_skill_ids: [] }
      : null),
    [projectId, projects],
  );
  const pickedSkillIds = skills?.selectedIds ?? NO_IDS;
  const searchingNow = query.trim().length > 0;
  const offeredIds = skills?.offeredIds;
  const offeredCatalog = useMemo(
    () => (offeredIds && !searchingNow ? skillCatalog.filter(skill => offeredIds.includes(skill.id)) : skillCatalog),
    [offeredIds, searchingNow, skillCatalog],
  );
  const skillModel = useMemo(
    () => skillPickerModel({
      catalog: offeredCatalog,
      project,
      usedSkills,
      selectedIds: pickedSkillIds.map(skillBaseId),
      query,
      loaded: loaded || Boolean(providedUsed),
    }),
    [offeredCatalog, project, usedSkills, pickedSkillIds, query, loaded, providedUsed],
  );

  const searching = searchingNow;
  const tickedSkills = new Set(pickedSkillIds.map(skillBaseId));
  // A short offered list (the debate's) is never folded: it shows directly,
  // as the debate offer always did.
  const foldAvailable = skillModel.foldAvailable && !offeredIds;
  const availableShown = !foldAvailable || searching || availableOpen;

  // What is picked, every kind together, in the order it was picked.
  const picked: PickedChip[] = [
    ...pickedSkillIds.map(id => {
      const base = skillBaseId(id);
      const skill = skillCatalog.find(candidate => candidate.id === base)
        ?? skillModel.used.concat(skillModel.ticked).find(entry => entry.id === base)?.skill;
      // A repository skill is another project's when its id names another project.
      const offered = skill
        ? offeredToProject(skill, projectId) && (!base.startsWith('repository:') || base.startsWith(`repository:${projectId}:`))
        : false;
      // Never "unavailable" before a catalog is there to say so: the picker's
      // own read, or what the surface handed over (a non-empty catalog and the
      // skills its projects use).
      const known = loaded || (Boolean(providedUsed) && (surfaceCatalog?.length ?? 0) > 0);
      return {
        kind: 'skills' as const,
        id,
        label: skill?.name ?? missingSkillLabel(base),
        icon: skill ? skillIcon(skill.icon) : '',
        version: skillPinnedVersion(id),
        unavailable: !known ? null : !skill ? t('disc.skillUnavailable') : !offered ? t('skills.otherProject') : null,
      };
    }),
    ...(profiles?.selectedIds ?? []).map(id => {
      const profile = profiles?.catalog.find(candidate => candidate.id === id);
      return {
        kind: 'profiles' as const, id,
        label: profile ? (profile.persona_name || profileText(profile, t).name) : id,
        icon: profile?.avatar ?? '', version: null,
        unavailable: !profile && (profiles?.catalog.length ?? 0) > 0 ? t('contextPicker.unavailable') : null,
      };
    }),
    ...(directives?.selectedIds ?? []).map(id => {
      const directive = directives?.catalog.find(candidate => candidate.id === id);
      return {
        kind: 'directives' as const, id,
        label: directive ? directiveText(directive, t).name : id,
        icon: directive?.icon ?? '', version: null,
        unavailable: !directive && (directives?.catalog.length ?? 0) > 0 ? t('contextPicker.unavailable') : null,
      };
    }),
  ];

  const unpick = (chip: PickedChip) => {
    if (chip.kind === 'skills' && skills) skills.onChange(skills.selectedIds.filter(id => !sameSkill(id, chip.id)));
    if (chip.kind === 'profiles' && profiles) profiles.onChange(profiles.selectedIds.filter(id => id !== chip.id));
    if (chip.kind === 'directives' && directives) directives.onChange(directives.selectedIds.filter(id => id !== chip.id));
  };

  const skillChip = (entry: AutomationSkillEntry) => {
    const active = tickedSkills.has(entry.id);
    const origin = entry.repository ? t('automation.skill.originRepository', entry.repository.root) : null;
    const security = skills?.securityOf
      ? skills.securityOf(entry.skill)
      : <SkillScanMark state={scanStates.get(entry.skill.id)} />;
    return (
      <button
        key={entry.id}
        type="button"
        className={chipClassName}
        data-active={active}
        data-color="accent"
        data-kind="skills"
        data-origin={entry.repository ? 'repository' : undefined}
        aria-pressed={active}
        onClick={() => skills?.onChange(toggled(skills.selectedIds, entry.id, sameSkill))}
        title={[entry.skill.description || entry.skill.name, origin].filter(Boolean).join(' — ')}
      >
        {active && <Check size={9} aria-hidden="true" />}
        {skillIcon(entry.skill.icon)} {entry.skill.name}
        <SkillVariablesBadge skill={entry.skill} />
        {origin && <small className="skill-picker-origin">{origin}</small>}
        {security}
      </button>
    );
  };

  const profileOptions = (profiles?.catalog ?? []).filter(profile => {
    const shown = profileText(profile, t);
    return matches(query, shown.name, shown.role, profile.name, profile.persona_name, profile.role);
  });
  const directiveOptions = (directives?.catalog ?? []).filter(directive => {
    const shown = directiveText(directive, t);
    return matches(query, shown.name, shown.description, directive.name, directive.description, directive.id);
  });
  const skillOptionsCount = skillModel.used.length + skillModel.ticked.length + skillModel.availableCount;
  const nothingShown = searching
    && (!skills || skillOptionsCount === 0)
    && profileOptions.length === 0
    && directiveOptions.length === 0;
  const pickedShown = picked.filter(chip => !searching || matches(query, chip.label, chip.id));
  const kindIcon = { skills: <Zap size={9} aria-hidden="true" />, profiles: <UserCircle size={9} aria-hidden="true" />, directives: <FileText size={9} aria-hidden="true" /> };

  return (
    <div className="skill-picker context-picker" data-testid={testId}>
      <label className="skill-picker-search">
        <Search size={11} aria-hidden="true" />
        <input
          type="search"
          value={query}
          onChange={event => setQuery(event.target.value)}
          placeholder={t('contextPicker.search')}
          aria-label={t('contextPicker.search')}
        />
      </label>

      {pickedShown.length > 0 && (
        <section className="skill-picker-section" data-section="picked" aria-label={t('contextPicker.picked')}>
          <h4 className="skill-picker-heading">{t('contextPicker.picked')} <span>{picked.length}</span></h4>
          <div className="skill-picker-chips">
            {pickedShown.map(chip => (
              <button
                key={`${chip.kind}:${chip.id}`}
                type="button"
                className={chipClassName}
                data-active="true"
                data-kind={chip.kind}
                data-color={chip.kind === 'skills' ? 'accent' : chip.kind === 'profiles' ? 'purple' : 'warning'}
                data-missing={chip.unavailable ? true : undefined}
                aria-label={t('contextPicker.remove', chip.label)}
                title={chip.unavailable ?? t('contextPicker.remove', chip.label)}
                onClick={() => unpick(chip)}
              >
                {chip.unavailable ? <AlertTriangle size={9} aria-hidden="true" /> : kindIcon[chip.kind]}
                {chip.icon} {chip.label}
                {chip.version != null && <small className="context-picker-version">{t('contextPicker.version', chip.version)}</small>}
                <X size={9} aria-hidden="true" />
              </button>
            ))}
          </div>
          {skills?.versionPins && (
            <SkillVersionPins ids={skills.selectedIds} catalog={skillCatalog} onChange={skills.onChange} />
          )}
        </section>
      )}

      {skills && skillOptionsCount > 0 && (
        <section className="skill-picker-section" data-section="skills" aria-label={t('skills.title')}>
          {skillModel.used.length > 0 && (
            <>
              <h4 className="skill-picker-heading">{t('disc.skillsUsedByProject')} <span>{skillModel.used.length}</span></h4>
              <div className="skill-picker-chips">{skillModel.used.map(skillChip)}</div>
            </>
          )}
          {skillModel.ticked.length > 0 && (
            <div className="skill-picker-chips">{skillModel.ticked.map(skillChip)}</div>
          )}
          {skillModel.availableCount > 0 && (
            <>
              {foldAvailable ? (
                <button
                  type="button"
                  className="skill-picker-fold"
                  aria-expanded={availableShown}
                  onClick={() => setAvailableOpen(open => !open)}
                >
                  <ChevronRight size={10} className="disc-chevron" data-expanded={availableShown} aria-hidden="true" />
                  {t('automation.skill.availableToggle', skillModel.availableCount)}
                </button>
              ) : (
                <h4 className="skill-picker-heading">{t('skills.title')} <span>{skillModel.availableCount}</span></h4>
              )}
              {availableShown && skillModel.available.map(group => (
                <div key={group.category} className="skill-picker-group" data-category={group.category}>
                  <h5 className="skill-picker-category">
                    {t(`skills.${group.category.toLowerCase()}`)} <span>{group.entries.length}</span>
                  </h5>
                  <div className="skill-picker-chips">{group.entries.map(skillChip)}</div>
                </div>
              ))}
            </>
          )}
        </section>
      )}

      {profiles && profileOptions.length > 0 && (
        <section className="skill-picker-section" data-section="profiles" aria-label={t('profiles.title')}>
          <h4 className="skill-picker-heading">{t('profiles.title')} <span>{profileOptions.length}</span></h4>
          <div className="skill-picker-chips">
            {profileOptions.map(profile => {
              const active = profiles.selectedIds.includes(profile.id);
              return (
                <ProfileTooltip key={profile.id} profile={profile}>
                  <button
                    type="button"
                    className={chipClassName}
                    data-active={active}
                    data-color="purple"
                    data-kind="profiles"
                    aria-pressed={active}
                    onClick={() => profiles.onChange(toggled(profiles.selectedIds, profile.id))}
                    style={active && profile.color ? { borderColor: profile.color, color: profile.color } : undefined}
                  >
                    {active && <Check size={9} aria-hidden="true" />} {profile.avatar} {profile.persona_name || profileText(profile, t).name}
                  </button>
                </ProfileTooltip>
              );
            })}
          </div>
        </section>
      )}

      {directives && directiveOptions.length > 0 && (
        <section className="skill-picker-section" data-section="directives" aria-label={t('directives.title')}>
          <h4 className="skill-picker-heading">{t('directives.title')} <span>{directiveOptions.length}</span></h4>
          <div className="skill-picker-chips">
            {directiveOptions.map(directive => {
              const active = directives.selectedIds.includes(directive.id);
              const conflicts = (directive.conflicts ?? []).filter(id => directives.selectedIds.includes(id));
              const shown = directiveText(directive, t);
              return (
                <button
                  key={directive.id}
                  type="button"
                  className={chipClassName}
                  data-active={active}
                  data-color="warning"
                  data-kind="directives"
                  data-conflict={!active && conflicts.length > 0 ? true : undefined}
                  aria-pressed={active}
                  onClick={() => directives.onChange(toggled(directives.selectedIds, directive.id))}
                  title={conflicts.length > 0 && !active
                    ? `${t('directives.conflictWarning')} ${conflicts.map(id => directiveNameOf(id, directives.catalog, t)).join(', ')}`
                    : shown.description || shown.name}
                >
                  {active && <Check size={9} aria-hidden="true" />} {directive.icon} {shown.name}
                </button>
              );
            })}
          </div>
        </section>
      )}

      {nothingShown && (
        <p className="skill-picker-empty" role="status">{t('contextPicker.noMatch', query.trim())}</p>
      )}
    </div>
  );
}
