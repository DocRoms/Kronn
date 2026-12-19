// KT-1924 — Project › AI & automation › « Consignes qui s'appliquent »: the
// skills that apply to the project with where each comes from, its default
// profile and the directives, read-only. They are managed in one place,
// Automation › « Consignes des agents », which « Gérer » opens filtered on the
// project.
import { useEffect, useState } from 'react';
import { ArrowRight, FileText, Sparkles, UserCircle } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { directives as directivesApi, profiles as profilesApi, projects as projectsApi, skills as skillsApi } from '../lib/api';
import { appliedSkills, instructionsPath, type AppliedSkill } from '../lib/agentInstructions';
import type { AgentProfile, Directive, Project, ProjectUsedSkill } from '../types/generated';
import { AppLink } from './AppLink';
import { LoadingState } from './ui/LoadingState';
import './ProjectInstructionsPanel.css';
import { skillIcon } from '../lib/skillIcon';
import { directiveText, profileText } from '../lib/builtinInstructions';

interface Props {
  project: Pick<Project, 'id' | 'name' | 'default_skill_ids' | 'default_profile_id'>;
  /** A plain click on « Gérer »: the management place, in this tab. */
  onManage?: () => void;
}

interface Loaded {
  skills: AppliedSkill[];
  profile: AgentProfile | null;
  directives: Directive[];
}

export function ProjectInstructionsPanel({ project, onManage }: Props) {
  const { t } = useT();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [failed, setFailed] = useState(false);
  const defaultSkillKey = (project.default_skill_ids ?? []).join('\n');

  useEffect(() => {
    let live = true;
    const read = <T,>(call: () => Promise<T>, fallback: T): Promise<T> => Promise.resolve().then(call).catch(() => fallback);
    void Promise.all([
      Promise.resolve().then(() => skillsApi.list()),
      read(() => projectsApi.usedSkills(), [] as ProjectUsedSkill[]),
      read(() => profilesApi.list(), [] as AgentProfile[]),
      read(() => directivesApi.list(), [] as Directive[]),
    ]).then(([catalog, used, profiles, directives]) => {
      if (!live) return;
      setFailed(false);
      setLoaded({
        skills: appliedSkills(project, catalog, used),
        profile: profiles.find(profile => profile.id === project.default_profile_id) ?? null,
        directives: [...directives].sort((a, b) => a.name.localeCompare(b.name)),
      });
    }, () => { if (live) setFailed(true); });
    return () => { live = false; };
    // The project's own fields are what the read depends on.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project.id, project.default_profile_id, defaultSkillKey]);

  const originLabel = (entry: AppliedSkill) => (
    entry.origin === 'default'
      ? t('projects.instructions.originDefault')
      : entry.origin === 'scoped'
        ? t('projects.instructions.originScoped')
        : t('automation.skill.originRepository', entry.root ?? '.agents/skills')
  );

  return (
    <section className="project-instructions" data-testid="project-instructions" aria-label={t('projects.instructions.applying')}>
      <header className="project-instructions-head">
        <p>{t('projects.instructions.hint')}</p>
        <AppLink
          to={instructionsPath('skills', project.id)}
          onNavigate={onManage}
          className="project-instructions-manage"
          data-testid="project-instructions-manage"
        >
          {t('instructions.manage')} <ArrowRight size={12} aria-hidden="true" />
        </AppLink>
      </header>

      {failed ? (
        <p className="project-instructions-empty" role="alert">{t('common.error')}</p>
      ) : !loaded ? (
        <LoadingState size="sm" message={t('common.loading')} />
      ) : (
        <>
          <section className="project-instructions-group" data-kind="skills">
            <h3><Sparkles size={13} aria-hidden="true" /> {t('wf.tabSkills')} <span>{loaded.skills.length}</span></h3>
            {loaded.skills.length === 0 ? (
              <p className="project-instructions-empty">{t('projects.instructions.noSkill')}</p>
            ) : (
              <ul>
                {loaded.skills.map(entry => (
                  <li key={entry.skill.id} data-origin={entry.origin}>
                    <span className="project-instructions-name">{skillIcon(entry.skill.icon)} {entry.skill.name}</span>
                    <span className="project-instructions-origin">{originLabel(entry)}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>

          <section className="project-instructions-group" data-kind="profiles">
            <h3><UserCircle size={13} aria-hidden="true" /> {t('wf.tabProfiles')}</h3>
            {loaded.profile ? (
              <ul>
                <li data-origin="default">
                  <span className="project-instructions-name">{loaded.profile.avatar} {loaded.profile.persona_name || profileText(loaded.profile, t).name}</span>
                  <span className="project-instructions-origin">{t('projects.instructions.originDefault')}</span>
                </li>
              </ul>
            ) : (
              <p className="project-instructions-empty">{t('projects.instructions.noProfile')}</p>
            )}
          </section>

          <section className="project-instructions-group" data-kind="directives">
            <h3><FileText size={13} aria-hidden="true" /> {t('wf.tabDirectives')} <span>{loaded.directives.length}</span></h3>
            <p className="project-instructions-empty">{t('instructions.availableEverywhere')}</p>
            {loaded.directives.length > 0 && (
              <ul>
                {loaded.directives.map(directive => (
                  <li key={directive.id}>
                    <span className="project-instructions-name">{directive.icon} {directiveText(directive, t).name}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>
        </>
      )}
    </section>
  );
}
