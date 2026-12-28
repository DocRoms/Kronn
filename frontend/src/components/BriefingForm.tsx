/**
 * 0.8.4 (#285) — the project briefing as a plain form: no agent, no token. The
 * backend writes the answers to `docs/briefing.md`, which every audit step
 * reads. Five questions are required; everything else is optional and folded
 * (KT-2720).
 */
import { withOptionalField } from '../lib/withOptionalField';
import { refusalWithFallback } from '../lib/userError';
import { useEffect, useRef, useState } from 'react';
import { useT } from '../lib/I18nContext';
import { projects as projectsApi } from '../lib/api';
import { X } from 'lucide-react';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useDirtyForm } from '../hooks/useDirtyForm';
import type {
  AgentType, BriefingDefaults, BriefingDocLocation, BriefingFact, BriefingProjectAnswers, CrossAuditEstimate, LinkedRepo, ModelTier, ProjectRule,
  SavedBriefing,
} from '../types/generated';
import { AGENT_LABELS } from '../lib/constants';
import { Button } from './ui/Button';
import { Field } from './ui/Field';
import { FormFooter } from './ui/FormFooter';
import { IconButton } from './ui/IconButton';
import { BriefingChoices } from './BriefingChoices';
import { formatUsd } from '../lib/audit-cost';
import { BriefingExistingDocs } from './BriefingExistingDocs';
import { BriefingProjectRules } from './BriefingProjectRules';
import { ProjectLinkedRepos } from './ProjectLinkedRepos';
import type { SavedDocs } from './briefingDocs';
import {
  BRIEFING_ENVIRONMENTS,
  BRIEFING_EXTERNAL_DOCS,
  BRIEFING_PROJECT_CARDS,
  BRIEFING_ROLES,
  FACT_NOTE_MAX,
  cleanFactNotes,
  emptyProjectAnswers,
  projectUnanswered,
  trackerTakesKey,
  type BriefingChoiceCard,
} from './briefingProjectCards';
import './BriefingForm.css';

/** The five answers an audit needs, in the order they are asked. */
const REQUIRED_QUESTIONS = [
  { key: 'purpose', rows: 2, label: 'briefing.q1Purpose', placeholder: 'briefing.q1Placeholder' },
  { key: 'team', rows: 2, label: 'briefing.q2Team', placeholder: 'briefing.q2Placeholder' },
  { key: 'maturity', rows: 2, label: 'briefing.q3Maturity', placeholder: 'briefing.q3Placeholder' },
  { key: 'dependencies', rows: 3, label: 'briefing.q4Dependencies', placeholder: 'briefing.q4Placeholder' },
  { key: 'traps', rows: 3, label: 'briefing.q5Traps', placeholder: 'briefing.q5Placeholder' },
] as const;
type RequiredKey = typeof REQUIRED_QUESTIONS[number]['key'];

/** What the backend stores for a question the user skipped. */
const NOT_PROVIDED = 'Not provided';

/** KT-1183 — agents a cross-agent audit may use: audit-capable, no named connection. */
const CROSS_AUDIT_AGENTS: AgentType[] = [
  'ClaudeCode', 'Codex', 'OpenCode', 'GeminiCli', 'Kiro', 'CopilotCli', 'Ollama', 'LiteLlm', 'Nvidia',
];

interface BriefingFormProps {
  projectId: string;
  onClose: () => void;
  /**
   * Called after the form is saved. Receives the spawned discussion id
   * when the post-save AI review fires successfully (so the parent can
   * navigate to it). `null` means the form was saved but no discussion
   * could be spawned (e.g. agent unavailable, network glitch) — the
   * parent should still refresh the project list to reflect the new
   * briefing notes, but stay on the dashboard.
   *
   * 0.8.4 UX fix — pre-fix there were 2 independent buttons (form +
   * AI). Now it's a single flow: form → save → spawn review disc →
   * navigate. The user can no longer accidentally fork the briefing
   * state into "form filled but no AI clarification" + "AI started
   * with no form data".
   */
  onSaved: (discussionId: string | null) => void;
  /**
   * Selected agent for the post-save AI review discussion. Picked from
   * the same dropdown as the audit launch row so the user doesn't have
   * to specify it again here.
   */
  agent: AgentType;
  /** Reasoning level selected alongside the briefing/audit agent. */
  tier: ModelTier;
  /** KT-977 — `false` saves the answers only: no review discussion is created. */
  review?: boolean;
  /** The label of the action; « Save » by default. */
  submitLabel?: string;
  /** Toast emitter — same shape as the rest of the dashboard. The
   * required (non-optional) kind matches Dashboard's stricter signature. */
  toast: (msg: string, kind: 'success' | 'error' | 'info' | 'warning') => void;
  /** KT-999 — the project's linked repos; the section shows when given. */
  linkedRepos?: LinkedRepo[];
  /** Refetch the project after the linked repos changed. */
  onLinkedReposChange?: () => void;
}

export function BriefingForm({
  projectId, onClose, onSaved, agent, tier, review = true, submitLabel, toast, linkedRepos, onLinkedReposChange,
}: BriefingFormProps) {
  const { t, locale, tp } = useT();
  const [form, setForm] = useState({
    purpose: '',
    team: '',
    maturity: '',
    dependencies: '',
    traps: '',
    additional: '',
  });
  // KT-1167 — persisted in the briefing; read at the end of a Full audit.
  const [tdToTasks, setTdToTasks] = useState(false);
  // KT-1183 — experimental, never on by default.
  const [crossAudit, setCrossAudit] = useState(false);
  const [crossAgents, setCrossAgents] = useState<AgentType[]>([]);
  const [estimate, setEstimate] = useState<CrossAuditEstimate | null>(null);
  const crossCountOk = crossAgents.length >= 2 && crossAgents.length <= 3;

  useEffect(() => {
    if (!crossAudit || !crossCountOk) return;
    let live = true;
    projectsApi.crossAuditEstimate(projectId, crossAgents.length)
      .then(e => { if (live) setEstimate(e); })
      .catch(() => { if (live) setEstimate(null); });
    return () => { live = false; };
  }, [crossAudit, crossCountOk, crossAgents.length, projectId]);

  const toggleCrossAgent = (agent: AgentType) =>
    setCrossAgents(list => (list.includes(agent)
      ? list.filter(a => a !== agent)
      : list.length >= 3 ? list : [...list, agent]));

  const estimateText = (e: CrossAuditEstimate): string => {
    if (!e.estimated && e.measured_cost_usd_micros != null) {
      return t('briefing.crossAudit.measured', formatUsd(e.measured_cost_usd_micros, locale));
    }
    if (e.low_cost_usd_micros != null && e.high_cost_usd_micros != null) {
      return t('briefing.crossAudit.estimateCost', formatUsd(e.low_cost_usd_micros, locale),
        formatUsd(e.high_cost_usd_micros, locale), e.low_factor, e.high_factor);
    }
    if (e.low_tokens != null && e.high_tokens != null) {
      return t('briefing.crossAudit.estimateTokens', e.low_tokens.toLocaleString(locale),
        e.high_tokens.toLocaleString(locale), e.low_factor, e.high_factor);
    }
    return t('briefing.crossAudit.estimateFactor', e.low_factor, e.high_factor);
  };
  const [submitting, setSubmitting] = useState(false);
  const [project, setProject] = useState<BriefingProjectAnswers>(emptyProjectAnswers);
  const [docs, setDocs] = useState<BriefingDocLocation[]>([]);
  const [rules, setRules] = useState<ProjectRule[]>([]);
  const [rulesSeed, setRulesSeed] = useState<{ key: number; rules: ProjectRule[] }>({ key: 0, rules: [] });
  const seedRules = (next: ProjectRule[]) => setRulesSeed(s => ({ key: s.key + 1, rules: next }));
  // KT-1196 — the saved briefing pre-fills the form. When it arrives after a
  // real change, only the still-empty sections are filled and a notice offers the rest.
  const [savedDocs, setSavedDocs] = useState<SavedDocs>('loading');
  const [prefilled, setPrefilled] = useState(false);
  const [lateSaved, setLateSaved] = useState<SavedBriefing | null>(null);
  const [incoming, setIncoming] = useState<{ saved: SavedBriefing; late: boolean } | null>(null);
  const touched = useRef(false);
  const formRef = useRef<HTMLFormElement>(null);

  useEffect(() => {
    let live = true;
    projectsApi.savedBriefing(projectId)
      .then(saved => {
        if (!live) return;
        // A saved briefing without the section kept no location.
        setSavedDocs(saved ? saved.existing_docs?.locations ?? [] : null);
        if (saved) setIncoming({ saved, late: touched.current });
      })
      .catch(e => {
        console.warn('[BriefingForm] saved briefing unavailable:', e);
        if (live) setSavedDocs(null);
      });
    return () => { live = false; };
  }, [projectId]);

  const applySaved = (saved: SavedBriefing) => {
    setForm({
      purpose: saved.purpose,
      team: saved.team,
      maturity: saved.maturity,
      dependencies: saved.dependencies,
      traps: saved.traps,
      additional: saved.additional,
    });
    setProject({ ...emptyProjectAnswers(), ...(saved.project ?? {}) });
    setTdToTasks(saved.td_to_tasks);
    setCrossAudit(saved.cross_audit_agents.length > 0);
    setCrossAgents(saved.cross_audit_agents);
    seedRules(saved.project_rules?.rules ?? []);
    setLateSaved(null);
    setPrefilled(true);
  };
  const fillUnanswered = (saved: SavedBriefing) => {
    setForm(f => ({
      purpose: f.purpose.trim() ? f.purpose : saved.purpose,
      team: f.team.trim() ? f.team : saved.team,
      maturity: f.maturity.trim() ? f.maturity : saved.maturity,
      dependencies: f.dependencies.trim() ? f.dependencies : saved.dependencies,
      traps: f.traps.trim() ? f.traps : saved.traps,
      additional: f.additional.trim() ? f.additional : saved.additional,
    }));
    setProject(p => (projectUnanswered(p) ? { ...emptyProjectAnswers(), ...(saved.project ?? {}) } : p));
    setTdToTasks(v => v || saved.td_to_tasks);
    setCrossAgents(list => (list.length > 0 ? list : saved.cross_audit_agents));
    setCrossAudit(on => on || saved.cross_audit_agents.length > 0);
    // Rows without text count as empty: the saved rules replace them.
    const savedRules = saved.project_rules?.rules ?? [];
    if (rules.length === 0 && savedRules.length > 0) seedRules(savedRules);
    setLateSaved(saved);
  };
  if (incoming) {
    setIncoming(null);
    if (incoming.late) fillUnanswered(incoming.saved);
    else applySaved(incoming.saved);
  }
  const markChanged = () => { touched.current = true; };

  const setNote = (fact: BriefingFact, value: string) =>
    setProject(p => ({ ...p, notes: { ...(p.notes ?? {}), [fact]: value } }));
  const noteInput = (fact: BriefingFact, label: string) => (
    <input
      className="briefing-card-input briefing-card-note"
      aria-label={t('briefing.project.noteFor', label)}
      placeholder={t('briefing.project.notePlaceholder')}
      value={project.notes?.[fact] ?? ''}
      maxLength={FACT_NOTE_MAX}
      onChange={e => setNote(fact, e.target.value)}
      data-note={fact}
    />
  );
  // KT-1192 — pre-filled by the backend: override, existing folder, global default, docs.
  const [docsDir, setDocsDir] = useState('');
  const [docsDirLoaded, setDocsDirLoaded] = useState(false);
  const [docsDirExists, setDocsDirExists] = useState(false);
  const [defaults, setDefaults] = useState<BriefingDefaults | null>(null);
  // KT-1192 — human docs in the folder: nothing moves without this choice.
  const [existingChoice, setExistingChoice] = useState<'other' | 'legacy' | null>(null);

  useEffect(() => {
    let live = true;
    Promise.resolve()
      .then(() => projectsApi.briefingDefaults(projectId))
      .then(value => {
        if (!live) return;
        setDocsDir(value.docs_dir);
        setDocsDirExists(value.folder_exists);
        setDefaults(value);
        setDocsDirLoaded(true);
      })
      .catch(() => { if (live) setDocsDirLoaded(true); });
    return () => { live = false; };
  }, [projectId]);

  const update = (key: keyof typeof form, value: string) => setForm(f => ({ ...f, [key]: value }));
  const choose = (key: BriefingChoiceCard['key'], id: string) =>
    setProject(p => ({ ...p, [key]: id }));
  const toggleEnv = (kind: BriefingProjectAnswers['environments'][number]['kind']) =>
    setProject(p => ({
      ...p,
      environments: p.environments.some(e => e.kind === kind)
        ? p.environments.filter(e => e.kind !== kind)
        : [...p.environments, { kind, url: '' }],
    }));
  const setEnvUrl = (kind: string, url: string) =>
    setProject(p => ({ ...p, environments: p.environments.map(e => (e.kind === kind ? { ...e, url } : e)) }));
  const toggleDoc = (kind: NonNullable<BriefingProjectAnswers['external_docs']>[number]['kind']) =>
    setProject(p => {
      const docs = p.external_docs ?? [];
      return {
        ...p,
        external_docs: docs.some(d => d.kind === kind)
          ? docs.filter(d => d.kind !== kind)
          : [...docs, { kind, url: '' }],
      };
    });
  const setDocUrl = (kind: string, url: string) =>
    setProject(p => ({
      ...p,
      external_docs: (p.external_docs ?? []).map(d => (d.kind === kind ? { ...d, url } : d)),
    }));
  const toggleRole = (role: BriefingProjectAnswers['people'][number]['role']) =>
    setProject(p => ({
      ...p,
      people: p.people.some(x => x.role === role)
        ? p.people.filter(x => x.role !== role)
        : [...p.people, { role, name: '', contact: '' }],
    }));
  const setPerson = (role: string, field: 'name' | 'contact', value: string) =>
    setProject(p => ({ ...p, people: p.people.map(x => (x.role === role ? { ...x, [field]: value } : x)) }));

  const normalizedDir = docsDir.trim().replace(/\/+$/, '');
  const folder = defaults && normalizedDir === defaults.docs_dir ? defaults.folder : null;
  const humanDocs = folder?.kind === 'human_docs' ? folder : null;
  const moveToLegacy = !!humanDocs && existingChoice === 'legacy';
  /** The human docs block the save until a choice keeps them safe. */
  const existingBlocked = !!humanDocs && !moveToLegacy;

  const [showMissing, setShowMissing] = useState(false);
  const missing = REQUIRED_QUESTIONS.filter(q => !form[q.key].trim()).map(q => q.key);
  const dirty = useDirtyForm({
    current: { form, project, docs, rules, tdToTasks, crossAudit, crossAgents, docsDir, existingChoice },
  });

  /** Saves what is typed. `skipBlanks` keeps every answer and marks only the
   *  empty questions as not provided (KT-1192, KT-2720). */
  const send = useAsyncGuard(async (skipBlanks: boolean) => {
    if (!skipBlanks && missing.length > 0) {
      setShowMissing(true);
      formRef.current?.querySelector<HTMLElement>(`[name="briefing-${missing[0]}"]`)?.focus();
      return;
    }
    if (crossAudit && !crossCountOk) {
      toast(t('briefing.crossAudit.pickAgents'), 'error');
      return;
    }
    if (existingBlocked) {
      toast(t('briefing.existingChoiceRequired'), 'error');
      return;
    }
    const answer = (key: RequiredKey) => (form[key].trim() ? form[key] : NOT_PROVIDED);
    setSubmitting(true);
    try {
      const projectAnswers = withOptionalField<BriefingProjectAnswers, 'notes'>({
        ...project,
        tracker_key: trackerTakesKey(project.tracker) ? project.tracker_key.trim() : '',
        forge_repo: project.forge === 'unknown' ? '' : project.forge_repo.trim(),
        people: project.people.filter(p => p.name.trim() || p.contact.trim()),
      }, 'notes', cleanFactNotes(project));
      await dirty.hold(() => projectsApi.saveBriefing(projectId, {
        purpose: answer('purpose'),
        team: answer('team'),
        maturity: answer('maturity'),
        dependencies: answer('dependencies'),
        traps: answer('traps'),
        additional: form.additional,
        project: projectAnswers,
        td_to_tasks: tdToTasks,
        existing_docs: { locations: docs },
        project_rules: { rules },
        cross_audit_agents: crossAudit ? crossAgents : [],
        ...(docsDir.trim() ? { docs_dir: docsDir.trim() } : {}),
        ...(moveToLegacy ? { move_existing_to_legacy: true } : {}),
      }));
      dirty.release();
      let discId: string | null = null;
      if (!review || skipBlanks) {
        toast(t('briefing.savedOnlyToast'), 'success');
      } else {
        // The answers are saved whatever happens here: without the review
        // discussion, the audit still reads them.
        try {
          const { discussion_id } = await projectsApi.startBriefing(projectId, agent, tier);
          discId = discussion_id;
          toast(t('briefing.savedToast'), 'success');
        } catch (spawnErr) {
          console.warn('Briefing review disc could not spawn:', spawnErr);
          toast(t('briefing.savedButNoDiscToast'), 'warning');
        }
      }
      onSaved(discId);
      onClose();
    } catch (err) {
      toast(refusalWithFallback(err, t, String(err)), 'error');
    } finally {
      setSubmitting(false);
    }
  });
  const close = () => dirty.guard(onClose);

  return (
    <form
      {...dirty.track}
      ref={formRef}
      noValidate
      onSubmit={e => { e.preventDefault(); void send(false); }}
      className="briefing-form"
      onChangeCapture={() => { markChanged(); dirty.track.onChangeCapture(); }}
      onClickCapture={e => {
        // Choice buttons change a value; a click that only focuses a field does not.
        if ((e.target as HTMLElement).closest('[role="radio"], [role="checkbox"]')) markChanged();
        dirty.track.onClickCapture();
      }}
    >
      {dirty.dialog}
      <div className="briefing-form-header">
        <h3>{t('briefing.formTitle')}</h3>
        <IconButton size="sm" label={t('common.close')} icon={<X />} onClick={close} />
      </div>
      <p className="briefing-form-intro">{t('briefing.formIntro')}</p>
      {prefilled && <p className="briefing-form-intro" data-testid="briefing-prefilled">{t('briefing.prefilled')}</p>}
      {lateSaved && (
        <div className="briefing-form-notice" role="status" data-testid="briefing-late-prefill">
          <span>{t('briefing.prefillLate')}</span>
          <Button size="sm" onClick={() => applySaved(lateSaved)}>{t('briefing.loadSaved')}</Button>
        </div>
      )}

      {REQUIRED_QUESTIONS.map(q => (
        <Field
          key={q.key}
          label={t(q.label)}
          required
          error={showMissing && !form[q.key].trim() ? t('briefing.answerMissing') : undefined}
        >
          <textarea
            name={`briefing-${q.key}`}
            rows={q.rows}
            value={form[q.key]}
            onChange={e => update(q.key, e.target.value)}
            placeholder={t(q.placeholder)}
          />
        </Field>
      ))}

      {humanDocs && (
        <fieldset className="briefing-card" data-testid="briefing-existing-docs">
          <legend className="briefing-form-q">{tp('briefing.existingHuman', humanDocs.files, `${normalizedDir}/`)}</legend>
          <label className="briefing-form-option">
            <input
              type="radio"
              name="briefing-existing"
              checked={existingChoice === 'other'}
              onChange={() => setExistingChoice('other')}
              data-testid="briefing-existing-other"
            />
            <span className="briefing-form-option-hint">{t('briefing.existingOther')}</span>
          </label>
          <label className="briefing-form-option">
            <input
              type="radio"
              name="briefing-existing"
              checked={existingChoice === 'legacy'}
              disabled={humanDocs.legacy_exists}
              onChange={() => setExistingChoice('legacy')}
              data-testid="briefing-existing-legacy"
            />
            <span className="briefing-form-option-hint">
              {t('briefing.existingLegacy', `${normalizedDir}/`)}
              {' — '}
              {humanDocs.legacy_exists
                ? t('briefing.existingLegacyExists', `${normalizedDir}/legacy/`)
                : tp('briefing.existingWarning', humanDocs.files, `${normalizedDir}/legacy/`)}
              {humanDocs.site_generator && <> {t('briefing.existingSite', humanDocs.site_generator)}</>}
            </span>
          </label>
        </fieldset>
      )}

      <details className="briefing-more" data-testid="briefing-more">
        <summary>{t('briefing.more')}</summary>
        <div className="briefing-more-body">
          <Field label={t('briefing.q6Additional')} optional>
            <textarea
              rows={2}
              value={form.additional}
              onChange={e => update('additional', e.target.value)}
              placeholder={t('briefing.q6Placeholder')}
            />
          </Field>

          <div data-testid="briefing-docs-dir">
            <Field
              label={t('briefing.docsDir')}
              optional
              disabled={!docsDirLoaded}
              help={(
                <span data-testid="briefing-docs-dir-state">
                  {docsDirExists && docsDir.trim()
                    ? t('briefing.docsDirExists', `${normalizedDir}/`)
                    : t('briefing.docsDirHint')}
                  {folder?.kind === 'kronn_managed' && <> {t('briefing.folderKronn')}</>}
                </span>
              )}
            >
              <input
                value={docsDir}
                placeholder={t('projects.docsLocation.placeholder')}
                maxLength={255}
                onChange={e => setDocsDir(e.target.value)}
                data-testid="briefing-docs-dir-input"
              />
            </Field>
          </div>

          <section className="briefing-project" aria-labelledby="briefing-project-title">
            <h4 id="briefing-project-title" className="briefing-form-q">{t('briefing.project.title')}</h4>
            <p className="briefing-form-intro">{t('briefing.project.intro')}</p>

            {BRIEFING_PROJECT_CARDS.map(card => (
              <fieldset key={card.key} className="briefing-card" data-card={card.key}>
                <legend className="briefing-form-q">{t(card.questionKey)}</legend>
                <BriefingChoices
                  label={t(card.questionKey)}
                  value={project[card.key]}
                  options={card.options.map(option => ({ id: option.id, label: option.literal ?? t(option.labelKey ?? '') }))}
                  onChoose={id => choose(card.key, id)}
                />
                {card.key === 'tracker' && trackerTakesKey(project.tracker) && (
                  <input
                    className="briefing-card-input"
                    aria-label={t('briefing.project.trackerKey')}
                    placeholder={t('briefing.project.trackerKeyPlaceholder')}
                    value={project.tracker_key}
                    maxLength={64}
                    onChange={e => setProject(p => ({ ...p, tracker_key: e.target.value }))}
                  />
                )}
                {card.key === 'tracker' && trackerTakesKey(project.tracker)
                  && noteInput('tracker_key', t('briefing.project.trackerKey'))}
                {card.key === 'forge' && project.forge !== 'unknown' && (
                  <input
                    className="briefing-card-input"
                    aria-label={t('briefing.project.forgeRepo')}
                    placeholder={t('briefing.project.forgeRepoPlaceholder')}
                    value={project.forge_repo}
                    maxLength={140}
                    onChange={e => setProject(p => ({ ...p, forge_repo: e.target.value }))}
                  />
                )}
                {card.key === 'forge' && project.forge !== 'unknown'
                  && noteInput('forge_repo', t('briefing.project.forgeRepo'))}
                {noteInput(card.fact, t(card.questionKey))}
              </fieldset>
            ))}

            <fieldset className="briefing-card" data-card="external_docs">
              <legend className="briefing-form-q">{t('briefing.project.docsQ')}</legend>
              <div className="briefing-card-options" role="group" aria-label={t('briefing.project.docsQ')}>
                {BRIEFING_EXTERNAL_DOCS.map(doc => {
                  const selected = (project.external_docs ?? []).some(d => d.kind === doc.id);
                  return (
                    <button
                      key={doc.id}
                      type="button"
                      role="checkbox"
                      aria-checked={selected}
                      className={`briefing-card-option${selected ? ' is-selected' : ''}`}
                      onClick={() => toggleDoc(doc.id)}
                    >
                      {t(doc.labelKey)}
                    </button>
                  );
                })}
              </div>
              {(project.external_docs ?? []).map(doc => (
                <input
                  key={doc.kind}
                  className="briefing-card-input"
                  type="url"
                  aria-label={`${t(BRIEFING_EXTERNAL_DOCS.find(d => d.id === doc.kind)?.labelKey ?? '')} — URL`}
                  placeholder={t('briefing.project.docsUrlPlaceholder')}
                  value={doc.url}
                  maxLength={200}
                  onChange={e => setDocUrl(doc.kind, e.target.value)}
                />
              ))}
              {noteInput('external_docs', t('briefing.project.docsQ'))}
            </fieldset>

            <fieldset className="briefing-card" data-card="environments">
              <legend className="briefing-form-q">{t('briefing.project.envQ')}</legend>
              <div className="briefing-card-options" role="group" aria-label={t('briefing.project.envQ')}>
                {BRIEFING_ENVIRONMENTS.map(env => {
                  const selected = project.environments.some(e => e.kind === env.id);
                  return (
                    <button
                      key={env.id}
                      type="button"
                      role="checkbox"
                      aria-checked={selected}
                      className={`briefing-card-option${selected ? ' is-selected' : ''}`}
                      onClick={() => toggleEnv(env.id)}
                    >
                      {t(env.labelKey)}
                    </button>
                  );
                })}
              </div>
              {project.environments.map(env => (
                <input
                  key={env.kind}
                  className="briefing-card-input"
                  type="url"
                  aria-label={`${t(BRIEFING_ENVIRONMENTS.find(e => e.id === env.kind)?.labelKey ?? '')} — URL`}
                  placeholder={t('briefing.project.envUrlPlaceholder')}
                  value={env.url}
                  maxLength={200}
                  onChange={e => setEnvUrl(env.kind, e.target.value)}
                />
              ))}
              {noteInput('environments', t('briefing.project.envQ'))}
            </fieldset>

            <fieldset className="briefing-card" data-card="people">
              <legend className="briefing-form-q">{t('briefing.project.peopleQ')}</legend>
              <div className="briefing-card-options" role="group" aria-label={t('briefing.project.peopleQ')}>
                {BRIEFING_ROLES.map(role => {
                  const selected = project.people.some(p => p.role === role.id);
                  return (
                    <button
                      key={role.id}
                      type="button"
                      role="checkbox"
                      aria-checked={selected}
                      className={`briefing-card-option${selected ? ' is-selected' : ''}`}
                      onClick={() => toggleRole(role.id)}
                    >
                      {t(role.labelKey)}
                    </button>
                  );
                })}
              </div>
              {project.people.map(person => {
                const roleLabel = t(BRIEFING_ROLES.find(r => r.id === person.role)?.labelKey ?? '');
                return (
                  <div key={person.role} className="briefing-card-person">
                    <input
                      className="briefing-card-input"
                      aria-label={`${roleLabel} — ${t('briefing.project.personName')}`}
                      placeholder={t('briefing.project.personName')}
                      value={person.name}
                      maxLength={80}
                      onChange={e => setPerson(person.role, 'name', e.target.value)}
                    />
                    <input
                      className="briefing-card-input"
                      aria-label={`${roleLabel} — ${t('briefing.project.personContact')}`}
                      placeholder={t('briefing.project.personContact')}
                      value={person.contact}
                      maxLength={120}
                      onChange={e => setPerson(person.role, 'contact', e.target.value)}
                    />
                  </div>
                );
              })}
              {noteInput('people', t('briefing.project.peopleQ'))}
              <p className="briefing-form-intro">{t('briefing.project.peoplePrivacy')}</p>
            </fieldset>
          </section>

          <BriefingExistingDocs projectId={projectId} onChange={setDocs} saved={savedDocs} />

          <BriefingProjectRules key={rulesSeed.key} initial={rulesSeed.rules} onChange={setRules} />

          {linkedRepos && (
            <section className="briefing-project" aria-labelledby="briefing-linked-title" data-testid="briefing-linked-repos">
              <h4 id="briefing-linked-title" className="briefing-form-q">{t('briefing.linked.title')}</h4>
              <p className="briefing-form-intro">{t('briefing.linked.intro')}</p>
              <ProjectLinkedRepos
                projectId={projectId}
                currentRepos={linkedRepos}
                onUpdate={onLinkedReposChange ?? (() => {})}
                inlineSuggestions
              />
            </section>
          )}

          <label className="briefing-form-option">
            <input
              type="checkbox"
              checked={tdToTasks}
              onChange={e => setTdToTasks(e.target.checked)}
              data-testid="briefing-td-to-tasks"
            />
            <span>
              <span className="briefing-form-q">{t('briefing.tdToTasks')}</span>
              <span className="briefing-form-option-hint">{t('briefing.tdToTasksHint')}</span>
            </span>
          </label>

          <label className="briefing-form-option">
            <input
              type="checkbox"
              checked={crossAudit}
              onChange={e => setCrossAudit(e.target.checked)}
              data-testid="briefing-cross-audit"
            />
            <span>
              <span className="briefing-form-q">
                {t('briefing.crossAudit.label')}{' '}
                <span className="briefing-experimental">{t('briefing.crossAudit.experimental')}</span>
              </span>
              <span className="briefing-form-option-hint">{t('briefing.crossAudit.hint')}</span>
            </span>
          </label>
          {crossAudit && (
            <fieldset className="briefing-card" data-card="cross-audit">
              <legend className="briefing-form-q">{t('briefing.crossAudit.agentsQ')}</legend>
              <div className="briefing-card-options" role="group" aria-label={t('briefing.crossAudit.agentsQ')}>
                {CROSS_AUDIT_AGENTS.map(agent => {
                  const selected = crossAgents.includes(agent);
                  return (
                    <button
                      key={agent}
                      type="button"
                      role="checkbox"
                      aria-checked={selected}
                      className={`briefing-card-option${selected ? ' is-selected' : ''}`}
                      onClick={() => toggleCrossAgent(agent)}
                      data-testid={`briefing-cross-agent-${agent}`}
                    >
                      {AGENT_LABELS[agent] ?? agent}
                    </button>
                  );
                })}
              </div>
              <p className="briefing-form-intro" data-testid="briefing-cross-estimate">
                {!crossCountOk
                  ? t('briefing.crossAudit.pickAgents')
                  : estimate && estimate.agents === crossAgents.length
                    ? estimateText(estimate)
                    : t('briefing.crossAudit.estimateLoading')}
              </p>
              <p className="briefing-form-option-hint">{t('briefing.crossAudit.scope')}</p>
            </fieldset>
          )}

        </div>
      </details>

      {!prefilled && missing.length > 0 && (
        <div className="briefing-form-skip">
          <Button
            variant="ghost"
            onClick={() => void send(true)}
            disabled={submitting || !docsDirLoaded}
            data-testid="briefing-use-defaults"
          >
            {t('briefing.useDefaults')}
          </Button>
          <span className="briefing-form-option-hint">{t('briefing.useDefaultsHint')}</span>
        </div>
      )}
      <FormFooter
        submitLabel={submitting ? t('common.saving') : submitLabel ?? t(review ? 'briefing.saveAndReviewBtn' : 'briefing.saveOnlyBtn')}
        onCancel={close}
        busy={submitting}
        pinned={false}
      />
    </form>
  );
}
