import { useState, type ReactNode } from 'react';
import { ExternalLink, Pencil, Star } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import SkillHistoryDrawer from './SkillHistoryDrawer';
import { projectsUsingSkill, skillOrigin, type RepositorySkillOrigin } from '../lib/automationSkills';
import { catalogSkillTraits } from '../lib/skillGroups';
import type { Project, ProjectRepositoryResourceStatus, Skill } from '../types/generated';
import { ConfirmDeleteButton } from './ConfirmDeleteButton';
import { CopyIdPill } from './CopyIdPill';
import { FileText } from './RepositoryResourceContent';
import { SkillGroupBadges } from './SkillGroupBadges';
import './RepositoryResourceSheets.css';
import './SkillSheet.css';
import { SkillVariablesBadge } from './SkillVariablesBadge';
import { Switch } from './ui/Switch';
import { skillIcon } from '../lib/skillIcon';

type TextView = 'rendered' | 'source';

const ORIGIN_LABEL = {
  kronn: 'config.originKronn',
  personal: 'config.originPersonal',
  external: 'config.originExternal',
} as const;

interface FavoriteProps {
  pinned: boolean;
  onTogglePinned: () => void;
}

function SkillFavorite({ skill, pinned, onTogglePinned }: FavoriteProps & { skill: Skill }) {
  const { t } = useT();
  return (
    <button
      type="button"
      className="wf-icon-btn qp-card-tool-btn"
      data-active={pinned}
      onClick={onTogglePinned}
      title={pinned ? t('wf.unpin') : t('wf.pin')}
      aria-pressed={pinned}
      aria-label={`${pinned ? t('wf.unpin') : t('wf.pin')} · ${skill.name}`}
    >
      <Star size={14} fill={pinned ? 'currentColor' : 'none'} />
    </button>
  );
}

function SkillBadges({ skill, repository }: { skill: Skill; repository?: Pick<RepositorySkillOrigin, 'root'> }) {
  const { t } = useT();
  return (
    <>
      {repository ? (
        // A skill only the repository holds has no catalog category: its origin says where it lives.
        <span className="skill-sheet-badge" data-origin="repository" data-testid="skill-origin">
          {t('automation.skill.originRepository', repository.root)}
        </span>
      ) : (
        <>
          <span className="skill-sheet-badge" data-testid="skill-category">{t(`skills.${skill.category.toLowerCase()}`)}</span>
          <span className="skill-sheet-badge" data-origin={skillOrigin(skill)}>{t(ORIGIN_LABEL[skillOrigin(skill)])}</span>
        </>
      )}
      <SkillVariablesBadge skill={skill} />
      {skill.token_estimate > 0 && (
        <span className="skill-sheet-badge" title={t('config.tokenCostHint')}>~{skill.token_estimate} tok</span>
      )}
    </>
  );
}

interface CardProps extends FavoriteProps {
  skill: Skill;
  projectCount: number;
  /** Set for a skill only a repository holds. */
  repository?: Pick<RepositorySkillOrigin, 'root'>;
  /** Its sync state on each project using it. */
  syncStates?: readonly ProjectRepositoryResourceStatus[];
  onOpen: () => void;
}

/** A skill in the main column while none is open: same card as the other
 *  types, opening its sheet. */
export function SkillCard({ skill, pinned, onTogglePinned, projectCount, repository, syncStates, onOpen }: CardProps) {
  const { t, tp } = useT();
  return (
    <div className="qp-card skill-card" data-kind="skill">
      <div className="qp-card-header">
        <button
          type="button"
          className="qp-card-identity skill-card-open"
          onClick={onOpen}
          aria-label={t('automation.openResource', skill.name)}
        >
          <span className="qp-card-icon" aria-hidden="true">{skillIcon(skill.icon)}</span>
          <span className="qp-card-name">{skill.name}</span>
        </button>
        <div className="qp-card-head-controls">
          <SkillFavorite skill={skill} pinned={pinned} onTogglePinned={onTogglePinned} />
          <CopyIdPill id={skill.id} title={t('automation.copyId', skill.name)} />
        </div>
      </div>
      {skill.description && <p className="qp-card-desc">{skill.description}</p>}
      <div className="qp-card-meta">
        <SkillBadges skill={skill} {...(repository === undefined ? {} : { repository })} />
        <SkillGroupBadges traits={catalogSkillTraits(skill, repository, syncStates)} />
        <span className="skill-card-projects">{tp('automation.skill.projectCount', projectCount)}</span>
      </div>
    </div>
  );
}

/** What the SKILL.md section shows while there is no text to show. */
export type SkillContentStatus = 'loading' | { error: string };

interface SheetProps extends FavoriteProps {
  skill: Skill;
  projects: readonly Project[];
  /** The projects using the skill, when default skills do not tell it all: a
   *  skill referenced or published from a repository (KT-921). */
  usedBy?: readonly Project[];
  /** Set for a skill only a repository holds: its SKILL.md is read from there. */
  repository?: Pick<RepositorySkillOrigin, 'root'>;
  /** Set while the SKILL.md is being read from the repository, or when it cannot be. */
  contentStatus?: SkillContentStatus;
  /** KT-2257 — the read-only security scan of this skill, shown above its text. */
  security?: ReactNode;
  /** Present for a skill the user wrote; a built-in one cannot be deleted. */
  onDelete?: () => Promise<void>;
  /** Edits a custom skill in place. */
  onEdit?: () => void;
  onError?: (message: string) => void;
  /** Present for a skill the user wrote: its version history can restore one. */
  onRestored?: () => void;
  /** KT-1924 — attaches the skill to a project's defaults, or detaches it.
   *  This sheet is the only place that does. */
  onToggleAttached?: (projectId: string, attached: boolean) => Promise<void>;
  /** KT-1924 — the auto-activation of a skill declaring `auto_triggers`
   *  (moved from Settings). */
  autoActivation?: { enabled: boolean; onToggle: () => void };
}

/** The sheet of a skill, read in place: what it is, who uses it, and its
 *  SKILL.md rendered as safe Markdown (never raw HTML) or as source. There is
 *  no launch and no variable here — a skill is read, not run. */
export function SkillSheet({ skill, projects, usedBy, repository, contentStatus, pinned, onTogglePinned, onDelete, onEdit, onError, onRestored, onToggleAttached, autoActivation, security }: SheetProps) {
  const { t, tp } = useT();
  const [view, setView] = useState<TextView>('rendered');
  // What was just attached or detached, until the page's project list follows.
  const [attachedOverrides, setAttachedOverrides] = useState<Record<string, boolean>>({});
  const [attaching, setAttaching] = useState<string | null>(null);
  const attachedTo = (project: Project) => attachedOverrides[project.id]
    ?? (project.default_skill_ids ?? []).includes(skill.id);
  // A skill scoped to one project is offered there only: it attaches there only.
  const attachable = skill.project_id ? projects.filter(project => project.id === skill.project_id) : projects;
  const toggleAttached = async (project: Project) => {
    if (!onToggleAttached) return;
    const next = !attachedTo(project);
    setAttaching(project.id);
    try {
      await onToggleAttached(project.id, next);
      setAttachedOverrides(current => ({ ...current, [project.id]: next }));
    } catch (error) {
      onError?.(error instanceof Error ? error.message : String(error));
    } finally {
      setAttaching(null);
    }
  };
  const users = usedBy ?? projectsUsingSkill(skill.id, projects);
  const sourceUrl = skill.external && skill.source_url && /^https?:\/\//i.test(skill.source_url)
    ? skill.source_url
    : null;

  return (
    <article className="skill-sheet" data-testid="skill-sheet" aria-label={skill.name}>
      <header className="qp-card collection-detail-header skill-sheet-header" data-detail="true">
        <div className="qp-card-header">
          <div className="qp-card-identity">
            <span className="qp-card-icon" aria-hidden="true">{skillIcon(skill.icon)}</span>
            <h2 className="qp-card-name">{skill.name}</h2>
          </div>
          <div className="qp-card-head-controls">
            {!skill.is_builtin && !repository && (
              <SkillHistoryDrawer
                skillId={skill.id}
                skillName={skill.name}
                refreshKey={`${skill.name}\n${skill.description}\n${skill.content}`}
                {...(onRestored === undefined ? {} : { onRestored })}
              />
            )}
            <SkillFavorite skill={skill} pinned={pinned} onTogglePinned={onTogglePinned} />
            <CopyIdPill id={skill.id} title={t('automation.copyId', skill.name)} />
          </div>
        </div>
      </header>
      <div className="skill-sheet-body">
        <div className="skill-sheet-meta">
          <SkillBadges skill={skill} {...(repository === undefined ? {} : { repository })} />
          {skill.project_id && (
            <span className="skill-sheet-badge" data-origin="project" data-testid="skill-project">
              {t('skills.projectBadge', projects.find(project => project.id === skill.project_id)?.name ?? skill.project_id)}
            </span>
          )}
          {sourceUrl && (
            <a className="skill-sheet-link" href={sourceUrl} target="_blank" rel="noopener noreferrer">
              <ExternalLink size={11} aria-hidden="true" /> {t('skills.source')}
            </a>
          )}
        </div>
        {skill.description && <p className="skill-sheet-description" data-testid="skill-description">{skill.description}</p>}

        {security && (
          <section className="skill-sheet-section" data-testid="skill-security">{security}</section>
        )}

        {onToggleAttached && !repository && (
          <section className="skill-sheet-section" data-testid="skill-scope">
            <h3>{t('instructions.skill.scope')}</h3>
            <p className="skill-sheet-muted">
              {skill.project_id
                ? t('instructions.skill.scopeProject', projects.find(project => project.id === skill.project_id)?.name ?? skill.project_id)
                : t('instructions.skill.scopeAll')}
            </p>
            <p className="skill-sheet-muted">{t('skills.projectDefaultsHint')}</p>
            {attachable.length === 0 ? (
              <p className="skill-sheet-muted">{t('automation.skill.projectsNone')}</p>
            ) : (
              <ul className="instruction-project-list">
                {attachable.map(project => (
                  <li key={project.id}>
                    <label>
                      <input
                        type="checkbox"
                        checked={attachedTo(project)}
                        disabled={attaching !== null}
                        onChange={() => void toggleAttached(project)}
                      />
                      <span>{project.name}</span>
                    </label>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )}

        {skill.auto_triggers && autoActivation && (
          <section className="skill-sheet-section" data-testid="skill-auto-activation">
            <Switch
              label={t('instructions.skill.autoActivation')}
              checked={autoActivation.enabled}
              onChange={() => autoActivation.onToggle()}
              description={t('skills.autoTriggerHint')}
            />
          </section>
        )}

        <section className="skill-sheet-section" data-testid="skill-projects">
          <h3>{t('automation.skill.projects')}</h3>
          {users.length === 0 ? (
            <p className="skill-sheet-muted">{t('automation.skill.projectsNone')}</p>
          ) : (
            <ul className="skill-sheet-projects">
              {users.map(project => <li key={project.id}>{project.name}</li>)}
            </ul>
          )}
        </section>

        <section className="skill-sheet-section" data-testid="skill-content">
          <div className="skill-sheet-section-head">
            <h3><code>SKILL.md</code></h3>
            <div className="skill-sheet-view" role="group" aria-label={t('projects.repositoryResources.content.viewLabel')}>
              {(['rendered', 'source'] as const).map(option => (
                <button
                  key={option}
                  type="button"
                  className="skill-sheet-chip"
                  aria-pressed={view === option}
                  onClick={() => setView(option)}
                >
                  {t(`projects.repositoryResources.content.${option}`)}
                </button>
              ))}
            </div>
          </div>
          {contentStatus === 'loading' ? (
            <p className="skill-sheet-muted" role="status">{t('automation.skill.contentLoading')}</p>
          ) : contentStatus ? (
            <p className="skill-sheet-muted" role="alert">{t('automation.skill.contentError', contentStatus.error)}</p>
          ) : skill.content.trim()
            ? <FileText text={skill.content} markdown={view === 'rendered'} />
            : <p className="skill-sheet-muted">{t('projects.repositoryResources.content.empty')}</p>}
        </section>

        <footer className="skill-sheet-actions">
          <p className="skill-sheet-muted">
            {t(repository ? 'automation.skill.repositoryHint' : skill.is_builtin ? 'automation.skill.builtinHint' : 'automation.skill.editHint')}
          </p>
          <div className="skill-sheet-buttons">
            {onEdit && (
              <button type="button" className="skill-sheet-action" onClick={onEdit}>
                <Pencil size={12} aria-hidden="true" /> {t('skills.edit')}
              </button>
            )}
            {onDelete && (
              <ConfirmDeleteButton
                className="wf-icon-btn qp-card-tool-btn"
                label={t('disc.delete')}
                confirmLabel={t('automation.deleteConfirmAction')}
                itemName={skill.name}
                testId={`skill-delete-${skill.id}`}
                impact={() => (users.length === 0
                  ? t('automation.deleteImpactNone')
                  : tp('automation.skill.deleteImpact', users.length))}
                onError={onError}
                onConfirm={onDelete}
              />
            )}
          </div>
        </footer>
      </div>
    </article>
  );
}
