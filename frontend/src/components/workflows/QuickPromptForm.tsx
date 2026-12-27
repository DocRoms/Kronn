import { useState, useRef, useEffect, useId } from 'react';
import { useDirtyForm } from '../../hooks/useDirtyForm';
import { useT } from '../../lib/I18nContext';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { invalidQuickName, MAX_NAME } from './quickName';
import { SaveError } from '../SaveError';
import { MarkdownEditor, type MarkdownEditorControls } from '../MarkdownComposerTools';
import { config as configApi, mcps as mcpsApi } from '../../lib/api';
import { AgentSwitchPicker } from '../AgentSwitchPicker';
import type { AgentSwitchTarget } from '../AgentSwitchPicker';
import { SearchableSelect } from '../SearchableSelect';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { SearchField } from '../ui/SearchField';
import { useApi } from '../../hooks/useApi';
import { PromptVariableControlEditor } from './PromptVariableControlEditor';
import type {
  QuickPrompt,
  PromptVariable,
  CreateQuickPromptRequest,
  Project,
  Skill,
  AgentProfile,
  Directive,
  ModelTier,
  ModelTiersConfig,
} from '../../types/generated';
import { Braces, Plus, Save, X } from 'lucide-react';
import { ContextPicker } from '../ContextPicker';

/** Extract {{variable}} names from a template string (includes {{var}} and {{#var}}) */
function extractVars(template: string): string[] {
  const matches = template.match(/\{\{#?(\w+)\}\}/g) ?? [];
  const names = matches.map(m => m.replace(/\{\{#?|\}\}/g, ''));
  // Deduplicate, exclude closing tags {{/var}}
  return [...new Set(names)];
}

// Keep the labels and input settings of variables still present in the prompt.
function variablesIn(template: string, previous: PromptVariable[]): PromptVariable[] {
  const existing = new Map(previous.map(variable => [variable.name, variable]));
  return extractVars(template).map(name => existing.get(name) ?? {
    name, label: name, placeholder: '', description: null, required: true,
    source: 'user_input', source_ref: null, allow_manual_override: false,
  });
}

// Mounted only on demand and keyed by project. Late replies can't populate a
// different project's list. The endpoint returns names only.
function EnvironmentNames({ projectId, onPick }: { projectId: string; onPick: (name: string) => void }) {
  const { t } = useT();
  const [query, setQuery] = useState('');
  const { data, loading, error, refetch } = useApi(() => mcpsApi.projectEnvironmentNames(projectId), [projectId]);
  const names = [...new Set(data)].sort().filter(name => name.toLowerCase().includes(query.trim().toLowerCase()));
  return (
    <div className="qp-environment" data-testid="qp-environment-variables">
      <SearchField autoFocus size="sm" label={t('qp.searchEnvironment')} placeholder={t('qp.searchEnvironment')}
        value={query} onChange={setQuery} />
      {loading ? <span role="status">{t('common.loading')}</span> : error ? (
        <Button size="sm" onClick={refetch}>{t('qp.retryEnvironment')}</Button>
      ) : names.length === 0 ? <span role="status">{t('qp.noEnvironment')}</span> : (
        <>
          <span>{t('qp.environmentVariablesHint')}</span>
          <div className="qp-environment-list">
            {names.map(name => (
              <Button key={name} size="sm" variant="ghost" onClick={() => onPick(name)}>{name}</Button>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

interface Props {
  busy?: boolean;
  editPrompt?: QuickPrompt;
  projects: Project[];
  /** 0.8.5 — full skills catalog, used by the multi-select picker. Empty array hides the section. */
  skills?: Skill[];
  /** 0.8.5 — full profiles catalog. Empty array hides the section. */
  profiles?: AgentProfile[];
  /** 0.8.5 — full directives catalog. Empty array hides the section. */
  directives?: Directive[];
  agentChoices?: AgentSwitchTarget[];
  modelTiers?: ModelTiersConfig | null;
  onSave: (req: CreateQuickPromptRequest) => Promise<void>;
  onCancel: () => void;
}

export function QuickPromptForm({
  busy = false,
  editPrompt,
  projects,
  skills = [],
  profiles = [],
  directives = [],
  agentChoices = [],
  modelTiers,
  onSave,
  onCancel,
}: Props) {
  const { t } = useT();
  const [name, setName] = useState(editPrompt?.name ?? '');
  const [icon, setIcon] = useState(editPrompt?.icon ?? '');
  const [description, setDescription] = useState(editPrompt?.description ?? '');
  const [template, setTemplate] = useState(editPrompt?.prompt_template ?? '');
  const [variables, setVariables] = useState(() => variablesIn(template, editPrompt?.variables ?? []));
  // The detail header owns the persisted selection. Only a new prompt
  // needs draft choices. A slow config response must respect a manual pick.
  const [choice, setChoice] = useState<AgentSwitchTarget>({ agent: 'ClaudeCode' });
  const [selectedTier, setSelectedTier] = useState<ModelTier>();
  const [defaultTier, setDefaultTier] = useState<ModelTier>('default');
  const [projectId, setProjectId] = useState(editPrompt?.project_id ?? '');
  const [environmentOpen, setEnvironmentOpen] = useState(false);
  const environmentButton = useRef<HTMLButtonElement>(null);
  const editor = useRef<MarkdownEditorControls>(null);
  const id = useId();
  // 0.8.5 — three binding axes mirroring the Discussion form.
  const [skillIds, setSkillIds] = useState<string[]>(editPrompt?.skill_ids ?? []);
  const [profileIds, setProfileIds] = useState<string[]>(editPrompt?.profile_ids ?? []);
  const [directiveIds, setDirectiveIds] = useState<string[]>(editPrompt?.directive_ids ?? []);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<{ cause: unknown } | null>(null);
  const invalidName = invalidQuickName(name);
  // Race-free guard: `disabled={saving}` is closure-stale between two
  // synchronous clicks, so a fast double-click on Save creates the
  // QuickPrompt twice (`quickPromptsApi.create` is not idempotent).
  const savingRef = useRef(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (editPrompt) return;
    configApi.getServerConfig()
      .then(cfg => {
        if (cfg?.default_model_tier) setDefaultTier(cfg.default_model_tier);
      })
      .catch(() => { /* keep 'default' fallback */ });
  }, [editPrompt]);

  const updateTemplate = (text: string) => {
    setTemplate(text);
    setVariables(previous => variablesIn(text, previous));
  };

  const addVariable = () => {
    const names = new Set(variables.map(variable => variable.name));
    let index = 1;
    while (names.has('var' + index)) index++;
    insertVariable('var' + index);
  };

  const insertVariable = (name: string) => {
    const el = textareaRef.current;
    if (!el) return;
    const insert = '{{' + name + '}}';
    const pos = el.selectionStart;
    updateTemplate(template.slice(0, pos) + insert + template.slice(el.selectionEnd));
    setEnvironmentOpen(false);
    editor.current?.setPreview(false);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(pos + insert.length, pos + insert.length);
    });
  };

  const handleSave = async (): Promise<boolean> => {
    if (busy || savingRef.current || invalidName || !template.trim()) return false;
    savingRef.current = true;
    setSaving(true);
    setFailure(null);
    try {
      await onSave({
        name,
        icon: icon || null,
        prompt_template: template,
        variables,
        agent: editPrompt?.agent ?? choice.agent,
        connection_id: editPrompt ? editPrompt.connection_id ?? null : choice.connectionId ?? null,
        project_id: projectId || null,
        skill_ids: skillIds,
        profile_ids: profileIds,
        directive_ids: directiveIds,
        tier: editPrompt ? editPrompt.tier ?? 'default' : selectedTier ?? defaultTier,
        agent_settings: editPrompt?.agent_settings ?? null,
        description,
      });
      return true;
    } catch (cause) {
      if (!isStrongDeclined(cause)) setFailure({ cause });
      return false;
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const bindingCount = skillIds.length + profileIds.length + directiveIds.length;
  const effectiveAgentChoices = agentChoices.length > 0 ? agentChoices : [choice];

  const form = useDirtyForm({
    current: { name, icon, description, template, variables, choice, selectedTier, projectId, skillIds, profileIds, directiveIds },
    save: busy || saving || invalidName || !template.trim() ? undefined : handleSave,
  });
  const cancel = () => form.guard(onCancel);

  return (
    <div {...form.track} className="qp-form qp-editor">
      {form.dialog}
      {!editPrompt && (
        <div className="qp-editor-header">
          <h3 className="font-semibold">{t('qp.new')}</h3>
          <AgentSwitchPicker
            currentAgent={choice.agent}
            availableAgents={effectiveAgentChoices.map(choice => choice.agent)}
            currentConnectionId={choice.connectionId}
            currentTargetLabel={choice.label}
            availableTargets={effectiveAgentChoices}
            currentTier={selectedTier ?? defaultTier}
            onTargetSelectionChange={async (choice, nextTier) => {
              setChoice(choice);
              setSelectedTier(nextTier);
            }}
            tierLabels={{
              economy: t('disc.tier.economy'),
              default: t('disc.tier.default'),
              reasoning: t('disc.tier.reasoning'),
            }}
            modelTiers={modelTiers}
            defaultModelLabel={t('config.defaultModel')}
            title={t('disc.switchAgentAndTier')}
            ariaLabel={t('disc.switchAgentAndTier')}
          />
          <IconButton label={t('common.close')} icon={<X />} onClick={cancel} />
        </div>
      )}
      <div className="qp-editor-fields">
        <label className="qp-editor-icon">
          <span className="wf-label">{t('qe.icon')}</span>
          <input className="wf-input" value={icon} onChange={e => setIcon(e.target.value)} placeholder="⚡" maxLength={2} />
        </label>
        <label>
          <span className="wf-label">{t('qp.name')}</span>
          <input className="wf-input" value={name} aria-invalid={!!name && invalidName} onChange={e => setName(e.target.value)} placeholder={t('qp.namePlaceholder')} />
        </label>
        <div className="qp-editor-project">
          <label className="wf-label">{t('disc.project')}</label>
          <SearchableSelect
            value={projectId}
            options={projects.map(project => ({
              value: project.id,
              label: project.name,
              keywords: project.path,
              description: project.path,
            }))}
            onChange={next => { setProjectId(next); setEnvironmentOpen(false); }}
            label={t('disc.project')}
            placeholder={t('disc.searchProjects')}
            emptyLabel={t('disc.noMatchingProjects')}
            clearLabel={t('disc.noProject')}
            testId="qp-project-picker"
          />
        </div>
      </div>

      <div className="qp-editor-toolbar" onKeyDown={event => {
        if (event.key === 'Escape' && environmentOpen) {
          event.stopPropagation();
          setEnvironmentOpen(false);
          environmentButton.current?.focus();
        }
      }}>
        <label className="wf-label" htmlFor={id}>{t('qp.prompt')}</label>
        <Button size="sm" icon={<Plus />} onClick={addVariable}>
          {t('qp.addVariable')}
        </Button>
        {projectId && (
          <Button size="sm" icon={<Braces />} ref={environmentButton} aria-expanded={environmentOpen}
            data-testid="qp-environment-toggle" onClick={() => setEnvironmentOpen(open => !open)}>
            {t('qp.environmentVariables')}
          </Button>
        )}
        {projectId && environmentOpen && (
          <EnvironmentNames key={projectId} projectId={projectId} onPick={name => insertVariable('env.' + name)} />
        )}
      </div>
      <div className="wf-markdown-prompt-field mb-4">
        <MarkdownEditor content={template} controlRef={editor} helpContent={t('qp.syntaxHint')}>
          <textarea
            id={id}
            ref={textareaRef}
            className="wf-textarea"
            rows={10}
            value={template}
            onChange={e => updateTemplate(e.target.value)}
            placeholder={t('qp.promptPlaceholder')}
          />
        </MarkdownEditor>
      </div>

      <label className="wf-label" htmlFor={id + '-description'}>{t('qp.descriptionLabel')}</label>
      <textarea
        id={id + '-description'}
        className="wf-textarea mb-4"
        rows={2}
        value={description}
        onChange={e => setDescription(e.target.value)}
        placeholder={t('qp.descriptionPlaceholder')}
      />

      {(skills.length + profiles.length + directives.length > 0) && (
        <details className="qp-bindings mb-4" data-testid="qp-bindings">
          <summary>
            {t('qp.bindingsLabel')}
            {bindingCount > 0 && <span className="disc-advanced-count">{bindingCount}</span>}
          </summary>

          {/* KT-1924 — the shared picker, with the version pin of a picked custom skill. */}
          <ContextPicker
            t={t}
            projectId={projectId || null}
            projects={projects}
            chipClassName="disc-chip"
            testId="qp-bindings-picker"
            skills={skills.length > 0 ? {
              catalog: skills,
              versionPins: true,
              selectedIds: skillIds,
              onChange: setSkillIds,
            } : undefined}
            profiles={profiles.length > 0 ? {
              catalog: profiles,
              selectedIds: profileIds,
              onChange: setProfileIds,
            } : undefined}
            directives={directives.length > 0 ? {
              catalog: directives,
              selectedIds: directiveIds,
              onChange: setDirectiveIds,
            } : undefined}
          />
        </details>
      )}

      {/* Variables — each can now have an optional description + a
          required flag. Required is ON by default (legacy behaviour). */}
      {variables.length > 0 && (
        <div className="qp-vars mb-4">
          <label className="wf-label">{t('qp.variables')}</label>
          {variables.map((v, i) => (
            <div key={v.name} className="qp-var-row">
              <div className="flex-row gap-4">
                <code className="qp-var-name">{`{{${v.name}}}`}</code>
                <input
                  className="wf-input flex-1"
                  value={v.label}
                  onChange={e => setVariables(prev => prev.map((pv, j) => j === i ? { ...pv, label: e.target.value } : pv))}
                  aria-label={v.name + ' · ' + t('qp.varLabel')}
                  placeholder={t('qp.varLabel')}
                />
                <input
                  className="wf-input flex-1"
                  value={v.placeholder}
                  onChange={e => setVariables(prev => prev.map((pv, j) => j === i ? { ...pv, placeholder: e.target.value } : pv))}
                  aria-label={v.name + ' · ' + t('qp.varPlaceholder')}
                  placeholder={t('qp.varPlaceholder')}
                />
                <label className="flex-row gap-2">
                  <input
                    type="checkbox"
                    checked={v.required ?? true}
                    onChange={e => setVariables(prev => prev.map((pv, j) => j === i ? { ...pv, required: e.target.checked } : pv))}
                  />
                  {t('qp.varRequired')}
                </label>
              </div>
              <input
                className="wf-input"
                value={v.description ?? ''}
                onChange={e => setVariables(prev => prev.map((pv, j) => j === i ? { ...pv, description: e.target.value || null } : pv))}
                aria-label={v.name + ' · ' + t('qp.varDescriptionPlaceholder')}
                placeholder={t('qp.varDescriptionPlaceholder')}
              />
              <PromptVariableControlEditor
                variable={v}
                onChange={variable => setVariables(previous => previous.map((item, index) => index === i ? variable : item))}
              />
            </div>
          ))}
        </div>
      )}

      <SaveError {...(name && invalidName ? { message: t('refusal.quickNameInvalid', MAX_NAME) } : {})} failure={failure} />
      {(!name || !template.trim()) && (
        <p className="text-xs text-ghost mb-2">
          {t('qp.saveBlockedHint')} :{' '}
          {[!name && t('qp.fieldName'), !template.trim() && t('qp.fieldPrompt')].filter(Boolean).join(', ')}
        </p>
      )}
      <div className="qp-form-actions">
        <Button
          variant={editPrompt ? 'neutral' : 'primary'}
          icon={<Save />}
          onClick={() => void form.save()}
          disabled={busy || saving || invalidName || !template.trim()}
          title={(!name || !template.trim()) ? t('qp.saveBlockedHint') : undefined}
        >
          {saving ? t('common.loading') : t('qp.save')}
        </Button>
        {editPrompt && <Button variant="ghost" onClick={cancel}>{t('common.close')}</Button>}
      </div>
    </div>
  );
}
