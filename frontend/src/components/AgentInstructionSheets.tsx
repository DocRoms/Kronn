// KT-1924 — the profile and directive tabs of Automation › « Consignes des
// agents »: one detail and one form (create and edit) for each kind, next to
// the skill's (SkillSheet, SkillForm). Profiles and directives have no project
// scope in storage: they are available everywhere.
import { useId, useState, type ReactNode } from 'react';
import { ExternalLink, FileText as FileTextIcon, Pencil, Save, Sparkles, Star, UserCircle, X } from 'lucide-react';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useDirtyForm, type DirtyForm } from '../hooks/useDirtyForm';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import { SaveError } from './SaveError';
import {
  INSTRUCTION_KINDS,
  isInstructionKind,
  directiveOrigin,
  parseConflicts,
  profileOrigin,
  projectsDefaultingToProfile,
  type InstructionKind,
} from '../lib/agentInstructions';
import { AGENT_LABELS, ALL_AGENT_TYPES } from '../lib/constants';
import type { AgentLaunchState } from '../lib/agentLaunch';
import { directiveNameOf, directiveText, profileText } from '../lib/builtinInstructions';
import type {
  AgentProfile,
  AgentType,
  CreateDirectiveRequest,
  CreateProfileRequest,
  Directive,
  DirectiveCategory,
  ProfileCategory,
  Project,
} from '../types/generated';
import { ConfirmDeleteButton } from './ConfirmDeleteButton';
import { CopyIdPill } from './CopyIdPill';
import { FileText } from './RepositoryResourceContent';
import { Tabs } from './ui/Tabs';
import './RepositoryResourceSheets.css';
import './SkillSheet.css';

const ORIGIN_LABEL = {
  kronn: 'config.originKronn',
  personal: 'config.originPersonal',
  external: 'config.originExternal',
} as const;

const TAB_ICONS = { skills: Sparkles, profiles: UserCircle, directives: FileTextIcon } as const;
const TAB_LABELS = { skills: 'wf.tabSkills', profiles: 'wf.tabProfiles', directives: 'wf.tabDirectives' } as const;

/** The three tabs of « Consignes des agents », over the detail pane: the
 *  shared Tabs (KT-1880), the list beside them follows the tab picked. */
export function InstructionTabs({ active, counts, onSelect }: {
  active: InstructionKind;
  counts: Record<InstructionKind, number>;
  onSelect: (kind: InstructionKind) => void;
}) {
  const { t } = useT();
  return (
    <div className="instruction-tabs" data-testid="instruction-tabs">
      <h2 className="instruction-tabs-title">{t('instructions.title')}</h2>
      <Tabs
        label={t('instructions.title')}
        size="sm"
        value={active}
        onChange={id => { if (isInstructionKind(id)) onSelect(id); }}
        tabs={INSTRUCTION_KINDS.map(kind => {
          const Icon = TAB_ICONS[kind];
          return { id: kind, label: t(TAB_LABELS[kind]), icon: <Icon size={12} />, badge: counts[kind] };
        })}
      />
    </div>
  );
}

function Favorite({ name, pinned, onTogglePinned }: { name: string; pinned: boolean; onTogglePinned: () => void }) {
  const { t } = useT();
  return (
    <button
      type="button"
      className="wf-icon-btn qp-card-tool-btn"
      data-active={pinned}
      onClick={onTogglePinned}
      title={pinned ? t('wf.unpin') : t('wf.pin')}
      aria-pressed={pinned}
      aria-label={`${pinned ? t('wf.unpin') : t('wf.pin')} · ${name}`}
    >
      <Star size={14} fill={pinned ? 'currentColor' : 'none'} />
    </button>
  );
}

interface SheetFrameProps {
  id: string;
  icon: ReactNode;
  name: string;
  pinned: boolean;
  onTogglePinned: () => void;
  testId: string;
  children: ReactNode;
}

function SheetFrame({ id, icon, name, pinned, onTogglePinned, testId, children }: SheetFrameProps) {
  const { t } = useT();
  return (
    <article className="skill-sheet" data-testid={testId} aria-label={name}>
      <header className="qp-card collection-detail-header skill-sheet-header" data-detail="true">
        <div className="qp-card-header">
          <div className="qp-card-identity">
            <span className="qp-card-icon" aria-hidden="true">{icon}</span>
            <h2 className="qp-card-name">{name}</h2>
          </div>
          <div className="qp-card-head-controls">
            <Favorite name={name} pinned={pinned} onTogglePinned={onTogglePinned} />
            <CopyIdPill id={id} title={t('automation.copyId', name)} />
          </div>
        </div>
      </header>
      <div className="skill-sheet-body">{children}</div>
    </article>
  );
}

function ContentSection({ title, text }: { title: string; text: string }) {
  const { t } = useT();
  const [view, setView] = useState<'rendered' | 'source'>('rendered');
  return (
    <section className="skill-sheet-section" data-testid="instruction-content">
      <div className="skill-sheet-section-head">
        <h3>{title}</h3>
        <div className="skill-sheet-view" role="group" aria-label={t('projects.repositoryResources.content.viewLabel')}>
          {(['rendered', 'source'] as const).map(option => (
            <button key={option} type="button" className="skill-sheet-chip" aria-pressed={view === option} onClick={() => setView(option)}>
              {t(`projects.repositoryResources.content.${option}`)}
            </button>
          ))}
        </div>
      </div>
      {text.trim()
        ? <FileText text={text} markdown={view === 'rendered'} />
        : <p className="skill-sheet-muted">{t('projects.repositoryResources.content.empty')}</p>}
    </section>
  );
}

interface ProfileSheetProps {
  profile: AgentProfile;
  projects: readonly Project[];
  pinned: boolean;
  onTogglePinned: () => void;
  onEdit: () => void;
  /** Present for a profile the user wrote; a built-in one cannot be deleted. */
  onDelete?: () => Promise<void>;
  /** Makes this profile the default of a project, or lifts it (`null`). */
  onSetDefault: (projectId: string, profileId: string | null) => Promise<void>;
  onError?: (message: string) => void;
  /** The agents this machine can run: a default agent outside them says why it cannot. */
  installedAgents?: readonly AgentType[];
  /** Where each agent stands: missing, turned off, or waiting for its sign-in. */
  agentStates?: readonly AgentLaunchState[];
}

/** A profile, read in place, with « Profil par défaut de ces projets ». */
export function ProfileSheet({ profile, projects, pinned, onTogglePinned, onEdit, onDelete, onSetDefault, onError, installedAgents, agentStates }: ProfileSheetProps) {
  const { t, tp } = useT();
  // The page's project list is not re-read here: what was just set is kept
  // until the next one comes.
  const [overrides, setOverrides] = useState<Record<string, string | null>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const withOverrides = projects.map(project => {
    const override = overrides[project.id];
    return override === undefined || !Object.hasOwn(overrides, project.id)
      ? project
      : { ...project, default_profile_id: override };
  });
  const defaults = new Set(projectsDefaultingToProfile(profile.id, withOverrides).map(project => project.id));
  const origin = profileOrigin(profile);
  const shown = profileText(profile, t);
  const engine = profile.default_engine ? savedEngine(profile.default_engine, installedAgents ?? [], agentStates, t) : null;

  const toggleDefault = async (project: Project) => {
    const next = defaults.has(project.id) ? null : profile.id;
    setBusy(project.id);
    try {
      await onSetDefault(project.id, next);
      setOverrides(current => ({ ...current, [project.id]: next }));
    } catch (error) {
      onError?.(userError(error));
    } finally {
      setBusy(null);
    }
  };

  return (
    <SheetFrame id={profile.id} icon={profile.avatar} name={profile.persona_name || shown.name} pinned={pinned} onTogglePinned={onTogglePinned} testId="profile-sheet">
      <div className="skill-sheet-meta">
        <span className="skill-sheet-badge" data-testid="profile-identity">
          {shown.name}{shown.role ? ` · ${shown.role}` : ''}
        </span>
        <span className="skill-sheet-badge">{t(`profiles.${profile.category.toLowerCase()}`)}</span>
        <span className="skill-sheet-badge" data-origin={origin}>{t(ORIGIN_LABEL[origin])}</span>
        {engine && <span className="skill-sheet-badge" data-testid="profile-default-engine">{installedAgents && !engine.installed ? engine.unusable : engine.label}</span>}
        {profile.token_estimate > 0 && (
          <span className="skill-sheet-badge" title={t('config.tokenCostHint')}>~{profile.token_estimate} tok</span>
        )}
      </div>
      <p className="skill-sheet-muted">{t('instructions.availableEverywhere')}</p>

      <section className="skill-sheet-section" data-testid="profile-default-projects">
        <h3>{t('instructions.profile.defaultOf')}</h3>
        <p className="skill-sheet-muted">{t('profiles.projectDefaultHint')}</p>
        {projects.length === 0 ? (
          <p className="skill-sheet-muted">{t('automation.skill.projectsNone')}</p>
        ) : (
          <ul className="instruction-project-list">
            {withOverrides.map(project => (
              <li key={project.id}>
                <label>
                  <input
                    type="checkbox"
                    checked={defaults.has(project.id)}
                    disabled={busy !== null}
                    onChange={() => void toggleDefault(project)}
                  />
                  <span>{project.name}</span>
                  {project.default_profile_id && project.default_profile_id !== profile.id && (
                    <small className="skill-sheet-muted">{t('instructions.profile.otherDefault')}</small>
                  )}
                </label>
              </li>
            ))}
          </ul>
        )}
      </section>

      <ContentSection title={t('profiles.persona')} text={profile.persona_prompt} />

      <footer className="skill-sheet-actions">
        <p className="skill-sheet-muted">{t(profile.is_builtin ? 'instructions.profile.builtinHint' : 'instructions.editHint')}</p>
        <div className="skill-sheet-buttons">
          <button type="button" className="skill-sheet-action" onClick={onEdit}>
            <Pencil size={12} aria-hidden="true" /> {t('skills.edit')}
          </button>
          {onDelete && (
            <ConfirmDeleteButton
              className="wf-icon-btn qp-card-tool-btn"
              label={t('disc.delete')}
              confirmLabel={t('automation.deleteConfirmAction')}
              itemName={profile.persona_name || shown.name}
              testId={`profile-delete-${profile.id}`}
              impact={() => (defaults.size === 0 ? t('automation.deleteImpactNone') : tp('instructions.profile.deleteImpact', defaults.size))}
              onError={onError}
              onConfirm={onDelete}
            />
          )}
        </div>
      </footer>
    </SheetFrame>
  );
}

interface DirectiveSheetProps {
  directive: Directive;
  /** The directives a conflict may name, to show them by name. */
  catalog?: readonly Directive[];
  pinned: boolean;
  onTogglePinned: () => void;
  /** Present for a directive the user wrote. */
  onEdit?: () => void;
  onDelete?: () => Promise<void>;
  onError?: (message: string) => void;
}

/** A directive, read in place. */
export function DirectiveSheet({ directive, catalog, pinned, onTogglePinned, onEdit, onDelete, onError }: DirectiveSheetProps) {
  const { t } = useT();
  const origin = directiveOrigin(directive);
  const shown = directiveText(directive, t);
  const sourceUrl = directive.source_url && /^https?:\/\//i.test(directive.source_url) ? directive.source_url : null;
  const conflicts = directive.conflicts ?? [];
  return (
    <SheetFrame id={directive.id} icon={directive.icon} name={shown.name} pinned={pinned} onTogglePinned={onTogglePinned} testId="directive-sheet">
      <div className="skill-sheet-meta">
        <span className="skill-sheet-badge">{t(`directives.${directive.category.toLowerCase()}`)}</span>
        <span className="skill-sheet-badge" data-origin={origin}>{t(ORIGIN_LABEL[origin])}</span>
        {directive.token_estimate > 0 && (
          <span className="skill-sheet-badge" title={t('config.tokenCostHint')}>~{directive.token_estimate} tok</span>
        )}
        {sourceUrl && (
          <a className="skill-sheet-link" href={sourceUrl} target="_blank" rel="noopener noreferrer">
            <ExternalLink size={11} aria-hidden="true" /> {t('directives.source')}
          </a>
        )}
      </div>
      {shown.description && <p className="skill-sheet-description">{shown.description}</p>}
      <p className="skill-sheet-muted">{t('instructions.availableEverywhere')}</p>
      {conflicts.length > 0 && (
        <section className="skill-sheet-section" data-testid="directive-conflicts">
          <h3>{t('directives.conflicts')}</h3>
          <ul className="skill-sheet-projects">{conflicts.map(id => <li key={id}>{directiveNameOf(id, catalog, t)}</li>)}</ul>
        </section>
      )}
      <ContentSection title={t('directives.content')} text={directive.content} />
      <footer className="skill-sheet-actions">
        <p className="skill-sheet-muted">{t(directive.is_builtin ? 'instructions.builtinHint' : 'instructions.editHint')}</p>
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
              itemName={shown.name}
              testId={`directive-delete-${directive.id}`}
              impact={() => t('automation.deleteImpactNone')}
              onError={onError}
              onConfirm={onDelete}
            />
          )}
        </div>
      </footer>
    </SheetFrame>
  );
}

interface FormShellProps {
  title: string;
  hint: string;
  saving: boolean;
  canSave: boolean;
  saveLabel: string;
  error: { cause: unknown } | null;
  onSave: () => void;
  onCancel: () => void;
  form: DirtyForm;
  testId: string;
  children: ReactNode;
}

function FormShell({ title, hint, saving, canSave, saveLabel, error, onSave, onCancel, form, testId, children }: FormShellProps) {
  const { t } = useT();
  const cancel = () => form.guard(onCancel);
  return (
    <section {...form.track} className="qp-form qe-form" aria-label={title} data-testid={testId}>
      {form.dialog}
      <div className="qp-form-header">
        <div>
          <h2>{title}</h2>
          <p>{hint}</p>
        </div>
        <button className="wf-icon-btn" type="button" onClick={cancel} aria-label={t('common.close')}>
          <X size={15} />
        </button>
      </div>
      <div className="qe-form-grid">{children}</div>
      <SaveError failure={error} />
      <div className="qp-form-actions">
        <button className="wf-create-btn" type="button" onClick={onSave} disabled={!canSave || saving}>
          <Save size={13} /> {saveLabel}
        </button>
        <button className="wf-create-btn wf-create-btn-secondary" type="button" onClick={cancel}>{t('common.cancel')}</button>
      </div>
    </section>
  );
}

const PROFILE_CATEGORIES: ProfileCategory[] = ['Technical', 'Business', 'Meta'];
const DIRECTIVE_CATEGORIES: DirectiveCategory[] = ['Output', 'Language'];

interface ProfileFormProps {
  editProfile?: AgentProfile;
  /** The agents this machine can run: the default agent is picked among them. */
  installedAgents?: readonly AgentType[];
  /** Where each agent stands, to say why a saved default cannot run. */
  agentStates?: readonly AgentLaunchState[];
  onSave: (request: CreateProfileRequest) => Promise<void> | void;
  /** A built-in profile keeps its persona: only its first name changes. */
  onSavePersonaName?: (personaName: string) => Promise<void> | void;
  onCancel: () => void;
}

/** The agent a saved default names, whatever its spelling (a built-in's « claude-code »). */
function engineAgent(value: string): AgentType | undefined {
  const bare = value.replace(/[-_\s]/g, '').toLowerCase();
  return ALL_AGENT_TYPES.find(agent => agent.toLowerCase() === bare);
}

/** A saved default agent as people read it (KT-2326): its label, never the stored spelling,
 *  and, when this machine cannot run it, why: missing, turned off, or not signed in. */
function savedEngine(value: string, installedAgents: readonly AgentType[], agentStates: readonly AgentLaunchState[] | undefined, t: ReturnType<typeof useT>['t']) {
  const agent = engineAgent(value);
  const label = agent ? AGENT_LABELS[agent] ?? agent : value;
  const state = agent === undefined ? undefined : agentStates?.find(candidate => candidate.agent_type === agent);
  const why = !state ? 'profiles.engineUnavailable'
    : !state.installed && !state.runtime_available ? 'profiles.engineNotInstalled'
      : !state.enabled ? 'profiles.engineNotEnabled'
        : 'profiles.engineNotSignedIn';
  return { agent, label, installed: agent !== undefined && installedAgents.includes(agent), unusable: t(why, label) };
}

/** One form to create a profile or edit it, every field of it. */
export function ProfileForm({ editProfile, installedAgents = [], agentStates, onSave, onSavePersonaName, onCancel }: ProfileFormProps) {
  const { t } = useT();
  const builtin = Boolean(editProfile?.is_builtin);
  // A built-in's name and role are read-only: shown in the UI language (KT-2328), never sent back.
  const builtinText = editProfile && builtin ? profileText(editProfile, t) : null;
  const [name, setName] = useState(editProfile?.name ?? '');
  const [personaName, setPersonaName] = useState(editProfile?.persona_name ?? '');
  const [role, setRole] = useState(editProfile?.role ?? '');
  const [avatar, setAvatar] = useState(editProfile?.avatar ?? '🤖');
  const [color, setColor] = useState(editProfile?.color ?? '#c8a0ff');
  const [category, setCategory] = useState<ProfileCategory>(editProfile?.category ?? 'Technical');
  const [persona, setPersona] = useState(editProfile?.persona_prompt ?? '');
  const [defaultEngine, setDefaultEngine] = useState(editProfile?.default_engine ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{ cause: unknown } | null>(null);
  const canSave = builtin ? true : Boolean(name.trim() && persona.trim());
  // The saved value keeps its spelling; one naming an agent this machine
  // cannot run stays shown, with why.
  const saved = savedEngine(defaultEngine, installedAgents, agentStates, t);
  const savedAgent = defaultEngine ? saved.agent : undefined;
  const engineId = useId();

  const save = useAsyncGuard(async (): Promise<boolean> => {
    if (!canSave) return false;
    setSaving(true);
    setError(null);
    try {
      if (builtin) {
        await onSavePersonaName?.(personaName.trim());
      } else {
        await onSave({
          name: name.trim(),
          persona_name: personaName.trim(),
          role: role.trim(),
          avatar: avatar.trim() || '🤖',
          color,
          category,
          persona_prompt: persona,
          default_engine: defaultEngine.trim() || null,
        });
      }
      return true;
    } catch (failure) {
      setError({ cause: failure });
      return false;
    } finally {
      setSaving(false);
    }
  });

  const form = useDirtyForm({
    current: { name, personaName, role, avatar, color, category, persona, defaultEngine },
    save: canSave ? async () => (await save()) === true : undefined,
  });

  return (
    <FormShell
      title={editProfile ? t('instructions.profile.editTitle') : t('instructions.profile.newTitle')}
      hint={builtin ? t('instructions.profile.builtinHint') : t('instructions.profile.formHint')}
      saving={saving}
      canSave={canSave}
      saveLabel={editProfile ? t('skills.saveChanges') : t('profiles.createCustom')}
      error={error}
      onSave={() => void form.save()}
      onCancel={onCancel}
      form={form}
      testId="profile-form"
    >
      <label>
        <span>{t('profiles.avatar')}</span>
        <input className="wf-input" value={avatar} onChange={event => setAvatar(event.target.value)} maxLength={8} disabled={builtin} />
      </label>
      <label className="qe-form-wide">
        <span>{t('profiles.name')} *</span>
        <input className="wf-input" value={builtinText?.name ?? name} onChange={event => setName(event.target.value)} disabled={builtin} autoFocus={!builtin} />
      </label>
      <label>
        <span>{t('profiles.personaName')}</span>
        <input className="wf-input" value={personaName} onChange={event => setPersonaName(event.target.value)} autoFocus={builtin} />
      </label>
      <label className="qe-form-wide">
        <span>{t('profiles.role')}</span>
        <input className="wf-input" value={builtinText?.role ?? role} onChange={event => setRole(event.target.value)} disabled={builtin} />
      </label>
      <label>
        <span>{t('profiles.category')}</span>
        <select className="wf-select" value={category} onChange={event => setCategory(event.target.value as ProfileCategory)} disabled={builtin}>
          {PROFILE_CATEGORIES.map(value => <option key={value} value={value}>{t(`profiles.${value.toLowerCase()}`)}</option>)}
        </select>
      </label>
      <label>
        <span>{t('profiles.color')}</span>
        <span className="profile-form-color">
          <input type="color" value={color} onChange={event => setColor(event.target.value)} disabled={builtin} />
          <code>{color}</code>
        </span>
      </label>
      <label>
        <span id={`${engineId}-label`}>{t('profiles.defaultEngine')}</span>
        <select
          className="wf-select"
          value={defaultEngine}
          onChange={event => setDefaultEngine(event.target.value)}
          disabled={builtin}
          aria-labelledby={`${engineId}-label`}
          aria-describedby={installedAgents.length === 0 && !builtin ? `${engineId}-hint` : undefined}
        >
          <option value="">{t('profiles.noDefaultEngine')}</option>
          {defaultEngine && !saved.installed && (
            <option value={defaultEngine}>{saved.unusable}</option>
          )}
          {installedAgents.map(agent => (
            <option key={agent} value={agent === savedAgent ? defaultEngine : agent}>{AGENT_LABELS[agent] ?? agent}</option>
          ))}
        </select>
        {installedAgents.length === 0 && !builtin && (
          <small id={`${engineId}-hint`} className="skill-sheet-muted" data-testid="profile-no-installed-agent">{t('profiles.noInstalledAgent')}</small>
        )}
      </label>
      <label className="qe-form-wide">
        <span>{t('profiles.persona')} *</span>
        <textarea className="wf-textarea qe-args" value={persona} onChange={event => setPersona(event.target.value)} disabled={builtin} />
      </label>
    </FormShell>
  );
}

interface DirectiveFormProps {
  editDirective?: Directive;
  onSave: (request: CreateDirectiveRequest) => Promise<void> | void;
  onCancel: () => void;
}

/** One form to create a directive or edit it. */
export function DirectiveForm({ editDirective, onSave, onCancel }: DirectiveFormProps) {
  const { t } = useT();
  const [name, setName] = useState(editDirective?.name ?? '');
  const [icon, setIcon] = useState(editDirective?.icon ?? '📋');
  const [description, setDescription] = useState(editDirective?.description ?? '');
  const [category, setCategory] = useState<DirectiveCategory>(editDirective?.category ?? 'Output');
  const [conflicts, setConflicts] = useState((editDirective?.conflicts ?? []).join(', '));
  const [content, setContent] = useState(editDirective?.content ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<{ cause: unknown } | null>(null);
  const canSave = Boolean(name.trim() && content.trim());

  const save = useAsyncGuard(async (): Promise<boolean> => {
    if (!canSave) return false;
    setSaving(true);
    setError(null);
    try {
      const parsed = parseConflicts(conflicts);
      await onSave({
        name: name.trim(),
        icon: icon.trim() || '📋',
        description: description.trim(),
        category,
        content,
        ...(parsed.length > 0 ? { conflicts: parsed } : {}),
      });
      return true;
    } catch (failure) {
      setError({ cause: failure });
      return false;
    } finally {
      setSaving(false);
    }
  });

  const form = useDirtyForm({
    current: { name, icon, description, category, conflicts, content },
    save: canSave ? async () => (await save()) === true : undefined,
  });

  return (
    <FormShell
      title={editDirective ? t('instructions.directive.editTitle') : t('instructions.directive.newTitle')}
      hint={t('instructions.directive.formHint')}
      saving={saving}
      canSave={canSave}
      saveLabel={editDirective ? t('skills.saveChanges') : t('directives.createCustom')}
      error={error}
      onSave={() => void form.save()}
      onCancel={onCancel}
      form={form}
      testId="directive-form"
    >
      <label>
        <span>{t('directives.icon')}</span>
        <input className="wf-input" value={icon} onChange={event => setIcon(event.target.value)} maxLength={8} />
      </label>
      <label className="qe-form-wide">
        <span>{t('directives.name')} *</span>
        <input className="wf-input" value={name} onChange={event => setName(event.target.value)} autoFocus />
      </label>
      <label className="qe-form-wide">
        <span>{t('directives.description')}</span>
        <input className="wf-input" value={description} onChange={event => setDescription(event.target.value)} placeholder={t('directives.descriptionPlaceholder')} />
      </label>
      <label>
        <span>{t('directives.category')}</span>
        <select className="wf-select" value={category} onChange={event => setCategory(event.target.value as DirectiveCategory)}>
          {DIRECTIVE_CATEGORIES.map(value => <option key={value} value={value}>{t(`directives.${value.toLowerCase()}`)}</option>)}
        </select>
      </label>
      <label>
        <span>{t('directives.conflicts')}</span>
        <input className="wf-input" value={conflicts} onChange={event => setConflicts(event.target.value)} placeholder={t('instructions.directive.conflictsPlaceholder')} />
      </label>
      <label className="qe-form-wide">
        <span>{t('directives.content')} *</span>
        <textarea className="wf-textarea qe-args" value={content} onChange={event => setContent(event.target.value)} />
      </label>
    </FormShell>
  );
}
