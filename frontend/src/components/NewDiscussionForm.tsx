import { useState, useEffect, useId, useLayoutEffect, useMemo, useRef } from 'react';
import { AppLink } from './AppLink';
import { Button } from './ui/Button';
import { PAGE_PATHS, settingsSectionPath } from '../lib/routes';
import { useAccessLevel } from '../hooks/useAccessLevel';
import { TRUST_SETTINGS_SECTION } from './TrustLevel';
import { newTabClickProps } from '../lib/newTabNavigation';
import '../pages/DiscussionsPage.css';
import { ProfileTooltip } from './ProfileTooltip';
import { MediaGenerateForm } from './MediaGenerateForm';
import { AgentPickerPalette, AgentSwitchPicker, type AgentPickerPaletteRow, type AgentSwitchTarget } from './AgentSwitchPicker';
import { agentPaletteFieldAria } from '../lib/agentPickerPalette';
import { MarkdownEditor } from './MarkdownComposerTools';
import { SearchableSelect } from './SearchableSelect';
import { DiscussionSkillPicker } from './DiscussionSkillPicker';
import { withoutForeignRepositorySkills } from '../lib/discussionSkills';
import { skills as skillsApi, profiles as profilesApi, directives as directivesApi, config as configApi, agents as agentsApi } from '../lib/api';
import { AgentReadinessPanel } from './AgentReadinessPanel';
import { blockingAgents, readinessFixTarget } from '../lib/agentReadiness';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { userError } from '../lib/userError';
import type { ExternalApiConnectionView } from '../lib/api';
import type { Project, AgentDetection, AgentReadiness, AgentType, AgentsConfig, Skill, AgentProfile, Directive, MessageTarget, ModelTier, ModelTierConfig } from '../types/generated';
import { requiresFullAccessToRun } from '../lib/agentFullAccess';
import { AGENT_LABELS, AGENT_MENTIONS, MODEL_TIER_ICONS, isAgentRestricted as isAgentRestrictedUtil, isUsable, isHiddenPath, RTK_APPLICABLE, isRtkActive } from '../lib/constants';
import { resolveCatalogTier, matchesCatalogSearch, catalogTargetSearchTerms } from '../lib/modelCatalogSelection';
import { agentsSettingsLinkLabel, fullAccessRequiredText, serverReasonText } from '../lib/serverReason';
import { useModelCatalogSnapshot } from '../hooks/useModelCatalogSnapshot';
import { MENTION_TIER_CHOICES, nextMentionTierIndex } from '../lib/mentionTierSelection';
import { clearDraft, loadDraft, NEW_DISCUSSION_DRAFT_ID, saveDraft, type DraftRoutingTiers } from '../lib/chat-drafts';
import { externalAgentTargets } from '../lib/externalAgentIdentity';
import { loadDefaultDiscussionProject, saveDefaultDiscussionProject } from '../lib/new-discussion-preferences';
import { findAgentMentionQuery, mentionMatchRank, type AgentMentionQuery } from '../lib/mention-autocomplete';
import { quoteMultilinePaste } from '../lib/quoteMultilinePaste';
import { primaryModifierLabel } from '../lib/platformKeys';
import {
  applyEmojiReplacement,
  findEmojiQuery,
  searchEmojis,
  type EmojiQuery,
  type EmojiSuggestion,
} from '../lib/emoji-autocomplete';
import {
  Folder, ChevronRight, GitBranch,
  MessageSquare, X, AlertTriangle,
  Settings, Check, Zap, UserCircle, FileText, Paperclip, Image,
  Clapperboard,
} from 'lucide-react';

interface LaunchTarget {
  agent: AgentType;
  trigger: string;
  label: string;
  available: boolean;
  connectionId?: string;
  modelTiers?: ModelTierConfig;
}

function launchTargetKey(target: Pick<LaunchTarget, 'agent' | 'connectionId'>): string {
  return target.connectionId ? `${target.agent}:${target.connectionId}` : target.agent;
}

function escapedMention(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function mentionedLaunchTargets(text: string, targets: LaunchTarget[]): LaunchTarget[] {
  const matches: Array<{ index: number; target: LaunchTarget }> = [];
  for (const target of targets) {
    const pattern = new RegExp(
      `(^|[^\\p{L}\\p{N}_-])${escapedMention(target.trigger)}(?=$|[^\\p{L}\\p{N}_-])`,
      'giu',
    );
    for (const match of text.matchAll(pattern)) {
      matches.push({ index: (match.index ?? 0) + match[1].length, target });
    }
  }
  matches.sort((left, right) => left.index - right.index);
  const seen = new Set<string>();
  return matches.flatMap(({ target }) => {
    const key = launchTargetKey(target);
    if (seen.has(key)) return [];
    seen.add(key);
    return [target];
  });
}

// ─── Public types ────────────────────────────────────────────────────────────

export interface NewDiscConfig {
  title: string;
  agent: AgentType;
  projectId: string | null;
  prompt: string;
  skillIds: string[];
  profileIds: string[];
  directiveIds: string[];
  workspaceMode: 'Direct' | 'Isolated';
  tier: 'economy' | 'default' | 'reasoning';
  /** KT-1994 — an exact model chosen outside the modes (« Personnalisé »); it wins over the tier. */
  model?: string | null;
  branchName: string;
  baseBranch: string;
  pendingFiles?: File[];
  /** Agents explicitly mentioned in the initial prompt. Empty means the
   * legacy single-agent picker owns the launch. */
  targetAgents: AgentType[];
  /** Per-agent reasoning levels selected beside each prompt alias. */
  targetTiers: Partial<Record<AgentType, ModelTier>>;
  /** Connection-qualified initial routing. Present when at least one dynamic
   * HTTP provider is selected; native-only callers keep the legacy fields. */
  initialTargets?: MessageTarget[];
  /** 0.8.6 phase 2 — when `false`, the parent should create the disc
   *  WITHOUT auto-launching an agent (CLI run skipped). The user is
   *  expected to invite agents later via the `[+ Inviter]` header
   *  button. Default `true` preserves the legacy behaviour. */
  launchAgentNow: boolean;
  /** KT-1107 — the pre-launch check of a multi-agent start, shown in the room. */
  readiness?: AgentReadiness[];
}

export interface NewDiscussionFormProps {
  projects: Project[];
  agents: AgentDetection[];
  configLanguage: string | null;
  agentAccess: AgentsConfig | null;
  externalConnections?: ExternalApiConnectionView[];
  /** Media sources: the HTTP connections plus the local ComfyUI when a slot is
   *  set (KT-1381). Defaults to `externalConnections`. */
  mediaConnections?: ExternalApiConnectionView[];
  prefill?: { projectId: string; title: string; prompt: string; locked?: boolean } | null;
  onSubmit: (config: NewDiscConfig) => void;
  onCreateMediaDiscussion?: (config: Pick<NewDiscConfig, 'title' | 'agent' | 'projectId' | 'tier'> & {
    connectionId: string | null;
  }) => Promise<string>;
  onClose: () => void;
  onPrefillConsumed?: () => void;
  onNavigate: (page: string, opts?: { scrollTo?: string }) => void;
  t: (key: string, ...args: (string | number)[]) => string;
}

// ─── Component ───────────────────────────────────────────────────────────────

export function NewDiscussionForm({
  projects,
  agents,
  agentAccess,
  externalConnections = [],
  mediaConnections,
  prefill,
  onSubmit,
  onCreateMediaDiscussion,
  onClose,
  onPrefillConsumed,
  onNavigate,
  t,
}: NewDiscussionFormProps) {
  // ─── Internal state ──────────────────────────────────────────────────────
  const [initialDraft] = useState(() => loadDraft(NEW_DISCUSSION_DRAFT_ID));
  // KT-1107 — bumped by every way out of the form: a pending agent check then launches nothing.
  const readinessSeqRef = useRef(0);
  useEffect(() => {
    const seq = readinessSeqRef;
    return () => { seq.current += 1; };
  }, []);
  const dismiss = () => {
    readinessSeqRef.current += 1;
    onClose();
  };
  const [newDiscTitle, setNewDiscTitle] = useState('');
  const [newDiscAgent, setNewDiscAgent] = useState<AgentType | ''>('');
  const [newDiscConnectionId, setNewDiscConnectionId] = useState<string | null>(null);
  const [agentLaunchMode, setAgentLaunchMode] = useState<'selected' | 'prompt'>('selected');
  const [newDiscProjectId, setNewDiscProjectId] = useState<string>('');
  const [defaultProjectId, setDefaultProjectId] = useState(loadDefaultDiscussionProject);
  const [newDiscPrompt, setNewDiscPrompt] = useState(() => initialDraft?.text ?? '');
  const [newDiscPrefilled, setNewDiscPrefilled] = useState(false);
  const [showAdvancedOptions, setShowAdvancedOptions] = useState(false);
  const [expandedAdvanced, setExpandedAdvanced] = useState<'skills' | 'profiles' | 'directives' | null>(null);

  const [availableSkills, setAvailableSkills] = useState<Skill[]>([]);
  const [newDiscSkillIds, setNewDiscSkillIds] = useState<string[]>([]);
  const [availableProfiles, setAvailableProfiles] = useState<AgentProfile[]>([]);
  const [newDiscProfileIds, setNewDiscProfileIds] = useState<string[]>([]);
  const [newDiscDirectiveIds, setNewDiscDirectiveIds] = useState<string[]>([]);
  const [availableDirectives, setAvailableDirectives] = useState<Directive[]>([]);
  const [newDiscWorkspaceMode, setNewDiscWorkspaceMode] = useState<'Direct' | 'Isolated'>('Direct');
  // Initialised to 'default' for back-compat ; the effect below replaces it
  // with the user's `ServerConfig.default_model_tier` on mount (0.8.6 phase 4).
  // Strict semantic — only applied at form-open time, never retroactively.
  const [newDiscTier, setNewDiscTier] = useState<'economy' | 'default' | 'reasoning'>('default');
  // KT-1994 — an exact model from the picker's other models; a mode clears it.
  const [newDiscModel, setNewDiscModel] = useState<string | null>(null);
  const [promptAgentTiers, setPromptAgentTiers] = useState<DraftRoutingTiers>(() => initialDraft?.routingTiers ?? {});
  const [agentHandoffsEnabled, setAgentHandoffsEnabled] = useState<boolean | null>(null);
  // 0.8.6 phase 2 — disc-first refactor. When `false`, the disc is
  // created without launching a CLI ; the user invites agents later
  // via the `[+ Inviter]` header button. Default `true` keeps the
  // legacy "create + run" flow for the 80% common case.
  const [launchAgentNow, setLaunchAgentNow] = useState(true);
  const [entryMode, setEntryMode] = useState<'conversation' | 'media'>('conversation');
  const [newDiscBranchName, setNewDiscBranchName] = useState('');
  const [newDiscBaseBranch, setNewDiscBaseBranch] = useState('main');
  const [pendingFiles, setPendingFiles] = useState<File[]>([]);
  const newDiscFileInputRef = useRef<HTMLInputElement>(null);
  const newDiscPromptRef = useRef<HTMLTextAreaElement>(null);
  const autocompleteRef = useRef<HTMLDivElement>(null);
  const [mentionMatch, setMentionMatch] = useState<AgentMentionQuery | null>(null);
  const mentionQuery = mentionMatch?.query ?? null;
  const { catalog, catalogError } = useModelCatalogSnapshot(mentionQuery !== null);
  const targetTierResolution = (target: LaunchTarget, tier: ModelTier) =>
    resolveCatalogTier(catalog, target, tier, agentAccess?.model_tiers);
  const [mentionIndex, setMentionIndex] = useState(0);
  const [mentionTierIndex, setMentionTierIndex] = useState<number | null>(null);
  const tierKeyConsumedRef = useRef(false);
  const [emojiMatch, setEmojiMatch] = useState<EmojiQuery | null>(null);
  const [emojiSuggestions, setEmojiSuggestions] = useState<EmojiSuggestion[]>([]);
  const [emojiIndex, setEmojiIndex] = useState(0);
  const previousPromptAgentsRef = useRef('');
  const defaultProjectAppliedRef = useRef(false);

  // ─── Derived ─────────────────────────────────────────────────────────────
  const installedAgentsList = useMemo(() => agents.filter(isUsable), [agents]);
  const selectableProjects = useMemo(
    () => projects.filter(project => !isHiddenPath(project.path)),
    [projects],
  );
  const installedAgentTypes = useMemo(
    () => new Set(installedAgentsList.map(agent => agent.agent_type)),
    [installedAgentsList],
  );
  const launchTargets = useMemo<LaunchTarget[]>(() => [
    ...AGENT_MENTIONS.map(mention => ({
      agent: mention.type,
      trigger: mention.trigger,
      label: mention.label,
      available: installedAgentTypes.has(mention.type),
    })),
    ...externalAgentTargets(externalConnections).map(target => ({
      ...target,
      available: true,
    })),
  ], [externalConnections, installedAgentTypes]);
  const matchingMentionTargets = mentionQuery === null ? [] : launchTargets.filter(target => matchesCatalogSearch(mentionQuery, [
    target.trigger, target.label,
    ...catalogTargetSearchTerms(target, MENTION_TIER_CHOICES.map(tier => targetTierResolution(target, tier))),
  ])).sort((a, b) => mentionMatchRank(a.trigger, mentionQuery) - mentionMatchRank(b.trigger, mentionQuery));
  const availableMentionTargets = matchingMentionTargets.filter(target => target.available);
  // KT-1885 — the prompt names the @ menu and its highlighted row for assistive tech.
  const mentionListId = `${useId()}-mentions`;
  const highlightedMention = availableMentionTargets[mentionIndex];
  const mentionFieldAria = agentPaletteFieldAria(
    mentionListId,
    matchingMentionTargets.length > 0,
    highlightedMention ? launchTargetKey(highlightedMention) : null,
  );
  const availableSwitchTargets = useMemo<AgentSwitchTarget[]>(() =>
    launchTargets
      .filter(target => target.available)
      .map(target => ({
        agent: target.agent,
        connectionId: target.connectionId,
        label: target.label,
        modelTiers: target.modelTiers,
      })),
  [launchTargets]);
  const promptMentionedTargets = useMemo(
    () => mentionedLaunchTargets(newDiscPrompt, launchTargets),
    [launchTargets, newDiscPrompt],
  );
  const promptLaunchTargets = promptMentionedTargets.filter(target => target.available);
  const unavailablePromptTargets = promptMentionedTargets.filter(target => !target.available);
  const selectedLaunchTarget = launchTargets.find(target => (
    target.available
    && target.agent === newDiscAgent
    && (target.connectionId ?? null) === newDiscConnectionId
  )) ?? null;
  const effectiveLaunchAgents: AgentType[] = agentLaunchMode === 'prompt'
    ? promptLaunchTargets.map(target => target.agent)
    : (newDiscAgent ? [newDiscAgent] : []);
  const promptModeReady = agentLaunchMode !== 'prompt'
    || (promptLaunchTargets.length > 0 && unavailablePromptTargets.length === 0);
  // A native agent that is not enabled cannot run (KT-2103: its « Activé »
  // switch, not a level): say so here, before launch, rather than refuse at run time.
  const fullAccessRequiredAgents = effectiveLaunchAgents.filter(agent =>
    requiresFullAccessToRun(agentAccess, agent));
  const launchReady = Boolean(newDiscPrompt.trim())
    && (agentLaunchMode === 'prompt' ? promptModeReady : Boolean(newDiscAgent))
    && fullAccessRequiredAgents.length === 0;
  const mediaSources = mediaConnections ?? externalConnections;
  const hasConfiguredMediaSlot = useMemo(
    () => mediaSources.some(connection =>
      Boolean(connection.image_model?.trim() || connection.video_model?.trim())),
    [mediaSources],
  );

  // KT-2103 — a new discussion starts at the default access.
  const { view: defaultAccess } = useAccessLevel({ scope: 'instance' });
  const isAgentRestricted = (agentType: AgentType): boolean =>
    isAgentRestrictedUtil(agentAccess ?? undefined, agentType, defaultAccess)
    && !requiresFullAccessToRun(agentAccess, agentType);

  // ─── Effects ─────────────────────────────────────────────────────────────

  // Fetch available skills, profiles, directives. Also re-fetch
  // profiles on `kronn:profiles-changed` so a secret-code unlock
  // (e.g. Batman) flips the picker without a reload.
  useEffect(() => {
    const refetchProfiles = () => profilesApi.list()
      .then(setAvailableProfiles)
      .catch(e => console.warn('Failed to load profiles:', e));
    skillsApi.list().then(setAvailableSkills).catch(e => console.warn('Failed to load skills:', e));
    refetchProfiles();
    directivesApi.list().then(setAvailableDirectives).catch(e => console.warn('Failed to load directives:', e));
    window.addEventListener('kronn:profiles-changed', refetchProfiles);
    return () => window.removeEventListener('kronn:profiles-changed', refetchProfiles);
  }, []);

  // Restore the explicitly chosen default once projects are available. The ref
  // makes this a one-shot initial preference: manually choosing "no project"
  // later in the same form must not immediately re-select the stored default.
  useEffect(() => {
    if (defaultProjectAppliedRef.current || prefill || selectableProjects.length === 0) return;
    if (!defaultProjectId) {
      defaultProjectAppliedRef.current = true;
      return;
    }
    const project = selectableProjects.find(candidate => candidate.id === defaultProjectId);
    if (!project) {
      defaultProjectAppliedRef.current = true;
      saveDefaultDiscussionProject(null);
      return;
    }
    const frame = requestAnimationFrame(() => {
      defaultProjectAppliedRef.current = true;
      setNewDiscProjectId(project.id);
      if (project.default_skill_ids?.length) setNewDiscSkillIds(project.default_skill_ids);
    });
    return () => cancelAnimationFrame(frame);
  }, [defaultProjectId, prefill, selectableProjects]);

  // The creation form has no discussion id yet, so it shares the mature draft
  // storage through a reserved id. Empty text removes the record automatically.
  useEffect(() => {
    saveDraft(NEW_DISCUSSION_DRAFT_ID, newDiscPrompt, promptAgentTiers);
  }, [newDiscPrompt, promptAgentTiers]);

  // Auto-select first installed agent if current selection is invalid
  useEffect(() => {
    if (selectedLaunchTarget) return;
    const fallback = launchTargets.find(target => target.available);
    if (!fallback) return;
    setNewDiscAgent(fallback.agent);
    setNewDiscConnectionId(fallback.connectionId ?? null);
  }, [launchTargets, selectedLaunchTarget]);

  // Canonical mentions own routing while they remain in the prompt. Keeping
  // the single-agent picker locked prevents an accidental click from hiding
  // recipients that are still visibly addressed in the brief.
  const promptAgentKey = promptMentionedTargets.map(launchTargetKey).join(',');
  useEffect(() => {
    const previous = previousPromptAgentsRef.current;
    if (promptAgentKey && promptAgentKey !== previous) {
      setAgentLaunchMode('prompt');
    } else if (!promptAgentKey && previous) {
      setAgentLaunchMode('selected');
    }
    previousPromptAgentsRef.current = promptAgentKey;
  }, [promptAgentKey]);

  // 0.8.6 phase 4 — apply the user's saved default model tier ONCE on
  // form mount. The user can still override per-disc by clicking another
  // tier button before submit ; the saved default just changes the
  // initial selection. Strict semantic — re-mounting the form (e.g.
  // re-opening it for a new disc) picks the LATEST default, which is
  // the intuitive behaviour. We skip when the form is prefilled-locked
  // (validation audit / continuation flows) so prefilled tier stays
  // authoritative.
  useEffect(() => {
    if (prefill?.locked) return;
    configApi.getServerConfig()
      .then(cfg => {
        if (cfg?.default_model_tier) {
          setNewDiscTier(cfg.default_model_tier);
        }
        setAgentHandoffsEnabled(cfg?.agent_handoffs_enabled ?? false);
      })
      .catch(() => { /* keep 'default' fallback */ });
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Handle prefill from parent (e.g. "validate audit" button on Projects page)
  useEffect(() => {
    if (prefill) {
      // Lock fields only when explicitly requested (validation audit)
      setNewDiscPrefilled(!!prefill.locked);
      setNewDiscProjectId(prefill.projectId);
      setNewDiscTitle(prefill.title);
      setNewDiscPrompt(prefill.prompt);
      // Auto-select mandatory profiles ONLY for validation audits.
      // Pre-fix this fired on every prefill — including the "New discussion"
      // button on a project card and the "Discuss this file" CTA from the AI
      // doc viewer — which silently pre-selected architect/tech-lead/qa-
      // engineer profiles for unrelated chats. Bound to `locked` because
      // only the validation entry-point sets that flag.
      if (prefill.locked) {
        const validationProfileIds = ['architect', 'tech-lead', 'qa-engineer'];
        setNewDiscProfileIds(validationProfileIds);
      }
      onPrefillConsumed?.();
    }
  }, [prefill, onPrefillConsumed]);

  // ─── Callbacks ───────────────────────────────────────────────────────────

  const handleClose = () => {
    setNewDiscPrefilled(false);
    setNewDiscWorkspaceMode('Direct');
    setNewDiscBranchName('');
    setNewDiscBaseBranch('main');
    dismiss();
  };

  const createMediaDiscussion = async (): Promise<string> => {
    if (!onCreateMediaDiscussion) throw new Error(t('disc.media.unavailable'));
    // Media-only connections deliberately do not appear in `launchTargets`:
    // they cannot receive chat. The legacy column still needs an agent value,
    // so use the same no-agent placeholder choice as ordinary disc-first
    // creation without treating it as a selected chat participant.
    const placeholderAgent = (
      newDiscAgent
      || installedAgentsList[0]?.agent_type
      || 'ClaudeCode'
    ) as AgentType;
    const discussionId = await onCreateMediaDiscussion({
      title: newDiscTitle.trim() || t('disc.media.newDiscussionTitle'),
      agent: placeholderAgent,
      projectId: newDiscProjectId || null,
      tier: newDiscTier,
      connectionId: newDiscConnectionId,
    });
    return discussionId;
  };

  const [creating, setCreating] = useState(false);
  const creatingRef = useRef(false);
  const submittingRef = useRef(false);
  // KT-1107 — a multi-agent start pings its agents first, without any token.
  const [readinessCheck, setReadinessCheck] = useState<{
    key: string;
    agents: AgentType[];
    results: AgentReadiness[] | null;
    error: string | null;
  } | null>(null);
  const uniqueLaunchAgents = [...new Set(effectiveLaunchAgents)];
  const needsReadiness = launchAgentNow && uniqueLaunchAgents.length >= 2;
  // The check holds only for the context it was made in: agents, project and brief.
  const readinessKey = JSON.stringify([entryMode, launchAgentNow, uniqueLaunchAgents, newDiscProjectId, newDiscPrompt]);
  const readinessKeyRef = useRef(readinessKey);
  useLayoutEffect(() => {
    readinessKeyRef.current = readinessKey;
  });
  // A check made for another selection is moot.
  const visibleReadiness = readinessCheck?.key === readinessKey ? readinessCheck : null;

  // The modal footer is fixed outside the scrollable form body. A long agent
  // list used to open blindly below the prompt and disappear behind that
  // footer. Measure the actual room on both sides of the editor and constrain
  // the popover to the larger visible side; its own scroll handles the rest.
  useLayoutEffect(() => {
    if (mentionQuery === null && !emojiMatch) return;
    const popover = autocompleteRef.current;
    const prompt = newDiscPromptRef.current;
    const layout = prompt?.closest('.disc-new-layout');
    const wrap = prompt?.closest('.disc-new-prompt-wrap');
    if (!popover || !layout || !wrap) return;

    const measure = () => {
      const layoutRect = layout.getBoundingClientRect();
      const wrapRect = wrap.getBoundingClientRect();
      const below = Math.max(0, layoutRect.bottom - wrapRect.bottom - 8);
      const above = Math.max(0, wrapRect.top - layoutRect.top - 8);
      const desired = Math.min(320, popover.scrollHeight || 250);
      const placement = below < desired && above > below ? 'above' : 'below';
      const available = placement === 'above' ? above : below;
      popover.dataset.placement = placement;
      popover.style.maxHeight = `${Math.max(
        48,
        Math.min(desired, Math.floor(available)),
      )}px`;
    };

    measure();
    window.addEventListener('resize', measure);
    layout.addEventListener('scroll', measure, { passive: true });
    return () => {
      window.removeEventListener('resize', measure);
      layout.removeEventListener('scroll', measure);
    };
  }, [mentionQuery, emojiMatch, emojiSuggestions.length]);

  const refreshPromptAutocomplete = (text: string, cursor: number) => {
    const mention = findAgentMentionQuery(text, cursor);
    setMentionMatch(mention);
    if (mention) {
      setMentionIndex(0);
      setMentionTierIndex(null);
    }

    const emoji = findEmojiQuery(text, cursor);
    const suggestions = emoji ? searchEmojis(emoji.query) : [];
    setEmojiMatch(suggestions.length > 0 ? emoji : null);
    setEmojiSuggestions(suggestions);
    if (suggestions.length > 0) setEmojiIndex(0);
  };

  const prunePromptAgentTiers = (text: string) => {
    const activeTargets = new Set(
      mentionedLaunchTargets(text, launchTargets).map(launchTargetKey),
    );
    setPromptAgentTiers(previous => Object.fromEntries(
      Object.entries(previous).filter(([target]) => activeTargets.has(target)),
    ));
  };

  const applyMentionSuggestion = (
    trigger: string,
    textarea: HTMLTextAreaElement | null,
    target?: LaunchTarget,
    tier?: ModelTier,
  ) => {
    const range = mentionMatch;
    if (!range) return;
    if (target && targetTierResolution(target, tier ?? promptAgentTiers[launchTargetKey(target)] ?? newDiscTier).unavailable) return;
    const trailing = newDiscPrompt.slice(range.end);
    const spacer = trailing.length === 0 || !/^\s/.test(trailing) ? ' ' : '';
    const next = `${newDiscPrompt.slice(0, range.start)}${trigger}${spacer}${trailing}`;
    const cursor = range.start + trigger.length + spacer.length;
    setNewDiscPrompt(next);
    if (target) {
      const key = launchTargetKey(target);
      setPromptAgentTiers(previous => ({
        ...previous,
        [key]: tier ?? previous[key] ?? newDiscTier,
      }));
    }
    setMentionMatch(null);
    setMentionTierIndex(null);
    requestAnimationFrame(() => {
      textarea?.focus();
      textarea?.setSelectionRange(cursor, cursor);
    });
  };

  const applyEmojiSuggestion = (suggestion: EmojiSuggestion) => {
    if (!emojiMatch) return;
    const { text, cursor } = applyEmojiReplacement(
      newDiscPrompt,
      emojiMatch,
      suggestion.emoji,
    );
    setNewDiscPrompt(text);
    setEmojiMatch(null);
    setEmojiSuggestions([]);
    requestAnimationFrame(() => {
      newDiscPromptRef.current?.focus();
      newDiscPromptRef.current?.setSelectionRange(cursor, cursor);
    });
  };

  const selectProject = (projectId: string) => {
    setNewDiscProjectId(projectId);
    const project = projects.find(candidate => candidate.id === projectId);
    // The previous project's repository skills do not follow to this one.
    setNewDiscSkillIds(previous => withoutForeignRepositorySkills(
      project?.default_skill_ids?.length ? project.default_skill_ids : previous,
      projectId,
    ));
    setNewDiscWorkspaceMode('Direct');
    setNewDiscBranchName('');
    setNewDiscBaseBranch('main');
  };

  const handleCreate = async () => {
    // Media owns its explicit Generate action.  Letting the modal footer use
    // the ordinary discussion path here would create an empty room without a
    // generation, which is neither a conversation nor a recoverable media
    // launch.
    if (entryMode === 'media') return;
    // Submit gate :
    //   - launch mode  → prompt + agent both required (legacy contract)
    //   - no-launch    → prompt OR title required so the empty disc has
    //                    SOMETHING to display in the list. We default
    //                    the title to a placeholder when both blank.
    if (creatingRef.current) return;
    if (launchAgentNow) {
      if (!launchReady) return;
    } else {
      if (!newDiscPrompt.trim() && !newDiscTitle.trim()) return;
    }
    creatingRef.current = true;
    setCreating(true);
    try {
      let readiness: AgentReadiness[] | undefined;
      if (needsReadiness) {
        const seq = ++readinessSeqRef.current;
        const key = readinessKey;
        const agentsToCheck = uniqueLaunchAgents;
        setReadinessCheck({ key, agents: agentsToCheck, results: null, error: null });
        try {
          readiness = await agentsApi.readiness({
            project_id: newDiscProjectId || null,
            agents: agentsToCheck,
            force: false,
          });
        } catch (e) {
          if (seq === readinessSeqRef.current) {
            setReadinessCheck({ key, agents: agentsToCheck, results: null, error: userError(e) });
          }
          return;
        }
        // Launched anyway, cancelled or changed meanwhile: that choice stands.
        if (seq !== readinessSeqRef.current || readinessKeyRef.current !== key) return;
        setReadinessCheck({ key, agents: agentsToCheck, results: readiness, error: null });
        // Nothing starts until the user chooses: fix, remove, or launch anyway.
        if (blockingAgents(readiness).length > 0) return;
      }
      // The form's state now, not the one captured when the check started.
      await submitRef.current(readiness);
    } finally {
      creatingRef.current = false;
      setCreating(false);
    }
  };

  const submitDiscussion = async (readiness?: AgentReadiness[]) => {
    // Media owns its own action: a conversation never starts from that mode.
    if (entryMode === 'media') return;
    if (submittingRef.current) return;
    submittingRef.current = true;
    try {
      // `onSubmit` is typed `=> void` but the parent's implementation may be
      // async — await it through Promise.resolve so failures unblock the
      // button. Without this, if `discussions.create` throws, `creating`
      // stays true forever and the form is wedged until close+reopen.
      const fallbackTitle = launchAgentNow
        ? newDiscPrompt.trim().slice(0, 60)
        : (newDiscPrompt.trim().slice(0, 60) || t('disc.discFirstDefaultTitle'));
      const submittedTargets = agentLaunchMode === 'prompt'
        ? promptLaunchTargets
        : (selectedLaunchTarget?.connectionId ? [selectedLaunchTarget] : []);
      const primaryTarget = agentLaunchMode === 'prompt'
        ? promptLaunchTargets[0]
        : selectedLaunchTarget;
      const primaryAgent = (
        primaryTarget?.agent
        || newDiscAgent
        || installedAgentsList[0]?.agent_type
        || 'ClaudeCode'
      ) as AgentType;
      const targetTiers = Object.fromEntries(
        promptLaunchTargets.map(target => [
          target.agent,
          promptAgentTiers[launchTargetKey(target)] ?? newDiscTier,
        ]),
      ) as Partial<Record<AgentType, ModelTier>>;
      const primaryTier = primaryTarget
        ? promptAgentTiers[launchTargetKey(primaryTarget)] ?? newDiscTier
        : newDiscTier;
      const initialTargets = submittedTargets.map((target, index): MessageTarget => ({
        kind: index === 0 ? 'discussion_agent' : 'agent',
        agent_type: target.agent,
        connection_id: target.connectionId ?? null,
        tier: agentLaunchMode === 'prompt'
          ? promptAgentTiers[launchTargetKey(target)] ?? newDiscTier
          : newDiscTier,
      }));
      await Promise.resolve(onSubmit({
        title: newDiscTitle.trim() || fallbackTitle,
        // Even when `launchAgentNow=false`, the backend `CreateDiscussionRequest`
        // still requires an agent_type field (legacy `discussions.agent`
        // column NOT NULL). We send the currently-selected agent as a
        // placeholder ; the parent skips `runAgent` so no CLI runs.
        // The new `discussion_sessions` table is the source of truth for
        // actual participants from 0.8.6 onward.
        agent: primaryAgent,
        projectId: newDiscProjectId || null,
        prompt: newDiscPrompt.trim(),
        skillIds: newDiscSkillIds,
        profileIds: newDiscProfileIds,
        directiveIds: newDiscDirectiveIds,
        workspaceMode: newDiscWorkspaceMode,
        tier: agentLaunchMode === 'prompt' ? primaryTier : newDiscTier,
        ...(agentLaunchMode === 'selected' && newDiscModel ? { model: newDiscModel } : {}),
        branchName: newDiscBranchName,
        baseBranch: newDiscBaseBranch,
        pendingFiles: pendingFiles.length > 0 ? pendingFiles : undefined,
        targetAgents: agentLaunchMode === 'prompt'
          ? promptLaunchTargets.map(target => target.agent)
          : (selectedLaunchTarget?.connectionId ? [selectedLaunchTarget.agent] : []),
        targetTiers: agentLaunchMode === 'prompt' ? targetTiers : {},
        ...(initialTargets.some(target => target.connection_id)
          ? { initialTargets }
          : {}),
        launchAgentNow,
        ...(readiness ? { readiness } : {}),
      }));
      clearDraft(NEW_DISCUSSION_DRAFT_ID);
    } catch (e) {
      // Parent (`handleCreateDiscussion` in DiscussionsPage) already toasts
      // its own errors. We swallow here only to keep the form unwedged.
      console.warn('[NewDiscussionForm] onSubmit rejected:', e);
    } finally {
      submittingRef.current = false;
    }
  };

  const submitRef = useRef(submitDiscussion);
  useLayoutEffect(() => {
    submitRef.current = submitDiscussion;
  });

  const launchAnyway = useAsyncGuard(async () => {
    const results = visibleReadiness?.results ?? undefined;
    readinessSeqRef.current += 1;
    setCreating(true);
    try {
      await submitDiscussion(results);
    } finally {
      setCreating(creatingRef.current);
    }
  });

  const recheckReadiness = useAsyncGuard(async () => {
    if (!visibleReadiness) return;
    const seq = ++readinessSeqRef.current;
    const { key, agents: agentsToCheck } = visibleReadiness;
    setReadinessCheck({ key, agents: agentsToCheck, results: null, error: null });
    try {
      const results = await agentsApi.readiness({
        project_id: newDiscProjectId || null,
        agents: agentsToCheck,
        force: true,
      });
      if (seq === readinessSeqRef.current) {
        setReadinessCheck({ key, agents: agentsToCheck, results, error: null });
      }
    } catch (e) {
      if (seq === readinessSeqRef.current) {
        setReadinessCheck({ key, agents: agentsToCheck, results: null, error: userError(e) });
      }
    }
  });

  const cancelReadiness = () => {
    readinessSeqRef.current += 1;
    setReadinessCheck(null);
  };

  const fixReadiness = (result: AgentReadiness) => {
    cancelReadiness();
    const target = readinessFixTarget(result);
    dismiss();
    onNavigate(target.page, target.scrollTo ? { scrollTo: target.scrollTo } : undefined);
  };

  // Removing an agent drops its mention; the changed selection closes the check.
  const removeReadinessAgent = (agent: AgentType) => {
    const target = promptLaunchTargets.find(candidate => candidate.agent === agent);
    if (!target) return;
    const pattern = new RegExp(
      `(^|[^\\p{L}\\p{N}_-])${escapedMention(target.trigger)}(?=$|[^\\p{L}\\p{N}_-])\\s?`,
      'giu',
    );
    const next = newDiscPrompt.replace(pattern, '$1');
    setNewDiscPrompt(next);
    prunePromptAgentTiers(next);
  };

  // ─── Render ──────────────────────────────────────────────────────────────

  return (
    <div
      className="disc-new-overlay"
      onClick={e => { if (e.target === e.currentTarget) handleClose(); }}
      onKeyDown={e => { if (e.key === 'Escape') handleClose(); }}
      role="dialog"
      aria-modal="true"
      tabIndex={-1}
    >
      <div
        className="disc-new-card"
        onKeyDown={e => {
          if (e.key === 'Escape') { e.stopPropagation(); handleClose(); }
          // Pre-fix: no `preventDefault` here, so Ctrl+Enter inside the
          // prompt textarea inserted a newline AND triggered submit. The
          // submitted prompt ended with a stray "\n" — visible in agent
          // transcripts as a blank line at the bottom of the first
          // message. Suppress the default keypress so only the submit
          // path fires.
          if (entryMode === 'conversation' && e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.nativeEvent.isComposing && newDiscPrompt.trim()) {
            e.preventDefault();
            handleCreate();
          }
        }}
      >
        <div className="disc-new-header">
          <div className="disc-new-heading">
            <span className="disc-new-heading-icon" aria-hidden="true">
              <MessageSquare size={16} />
            </span>
            <span>
              <span className="disc-new-title">{t('disc.newTitle')}</span>
              <span className="disc-new-subtitle">{t('disc.newSubtitle')}</span>
            </span>
          </div>
          <button className="disc-icon-btn" onClick={handleClose} aria-label="Close"><X size={14} /></button>
        </div>

        <div className="disc-new-layout">
          <section className="disc-new-section disc-new-brief" aria-labelledby="disc-new-brief-title">
            <div className="disc-new-section-heading">
              <span className="disc-new-section-icon" aria-hidden="true"><FileText size={14} /></span>
              <span>
                <strong id="disc-new-brief-title">{t('disc.brief')}</strong>
                <small>{t('disc.briefHint')}</small>
              </span>
            </div>

            {hasConfiguredMediaSlot && (
              <div className="disc-new-entry-modes" role="radiogroup" aria-label={t('disc.entryMode')}>
                <button
                  type="button"
                  role="radio"
                  aria-checked={entryMode === 'conversation'}
                  className="disc-new-entry-mode"
                  data-active={entryMode === 'conversation'}
                  onClick={() => setEntryMode('conversation')}
                >
                  <MessageSquare size={14} /> {t('disc.entryMode.conversation')}
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={entryMode === 'media'}
                  className="disc-new-entry-mode"
                  data-active={entryMode === 'media'}
                  onClick={() => setEntryMode('media')}
                  data-testid="new-disc-media-mode"
                >
                  <Clapperboard size={14} /> {t('disc.entryMode.media')}
                </button>
              </div>
            )}

            {entryMode === 'conversation' && <label className="disc-form-label">{t('disc.prompt')}</label>}
            <div className="disc-new-prompt-wrap">
              {entryMode === 'media' ? (
                <MediaGenerateForm
                  connections={mediaSources}
                  onCreateDiscussion={createMediaDiscussion}
                  onLaunched={() => handleClose()}
                  t={t}
                />
              ) : <>
              {mentionQuery !== null && (() => {
                const matching = matchingMentionTargets;
                const available = availableMentionTargets;
                const unavailable = matching.filter(target => !target.available);
                if (matching.length === 0) return null;
                // KT-1885 — the shared agent picker's palette: its rows, tier
                // choices and availability badges; the prompt keeps the keys.
                return (
                  <AgentPickerPalette
                    id={mentionListId}
                    listRef={autocompleteRef}
                    className="disc-mention-popover disc-new-autocomplete"
                    ariaLabel={t('disc.mentionAgents')}
                    placement="below"
                    style={{ maxHeight: 250 }}
                    status={catalogError ? t('modelCatalog.loadError') : undefined}
                    t={t}
                    rows={[
                      ...available.map((target, index): AgentPickerPaletteRow => {
                        const currentTier = promptAgentTiers[launchTargetKey(target)] ?? newDiscTier;
                        const current = targetTierResolution(target, currentTier);
                        return {
                          key: launchTargetKey(target),
                          agent: target.agent,
                          label: target.trigger,
                          detail: target.label,
                          group: t('disc.routingAvailableAgents'),
                          availability: current.unavailable
                            ? { state: 'unavailable', label: t('modelCatalog.unavailable'), title: serverReasonText(t, current.refusalSource) || undefined }
                            : null,
                          highlighted: index === mentionIndex,
                          onHover: () => {
                            setMentionIndex(index);
                            setMentionTierIndex(null);
                          },
                          onSelect: () => applyMentionSuggestion(target.trigger, newDiscPromptRef.current, target),
                          tiers: {
                            targetLabel: target.trigger,
                            currentTier,
                            keyboardTier: index === mentionIndex && mentionTierIndex !== null ? MENTION_TIER_CHOICES[mentionTierIndex] : undefined,
                            ariaLabel: t('disc.modelTier'),
                            resolve: tier => targetTierResolution(target, tier),
                            tierLabel: tier => t(`disc.tier.${tier}`),
                            modelLabel: tier => targetTierResolution(target, tier).model || t('disc.defaultAgentModel'),
                            titleFor: tier => t('disc.routingInvokeTier', t(`disc.tier.${tier}`),
                              targetTierResolution(target, tier).model || t('disc.defaultAgentModel')),
                            defaultLabel: t('disc.defaultAgentModel'),
                            onSelect: tier => {
                              if (tier) applyMentionSuggestion(target.trigger, newDiscPromptRef.current, target, tier);
                            },
                          },
                        };
                      }),
                      ...unavailable.map((target): AgentPickerPaletteRow => ({
                        key: launchTargetKey(target),
                        agent: target.agent,
                        label: target.trigger,
                        group: t('disc.routingDisabledAgent'),
                        availability: { state: 'disabled', label: t('disc.promptAgentUnavailable') },
                      })),
                    ]}
                  />
                );
              })()}

              {emojiMatch && emojiSuggestions.length > 0 && (
                <div
                  ref={autocompleteRef}
                  className="disc-mention-popover disc-emoji-popover disc-new-autocomplete"
                  role="listbox"
                  aria-label={t('disc.emojiShortcodes')}
                  data-placement="below"
                  style={{ maxHeight: 250 }}
                >
                  {emojiSuggestions.map((suggestion, index) => (
                    <button
                      key={suggestion.shortcode}
                      type="button"
                      role="option"
                      aria-selected={index === emojiIndex}
                      className="disc-mention-item disc-emoji-item"
                      data-highlighted={index === emojiIndex}
                      onMouseEnter={() => setEmojiIndex(index)}
                      onMouseDown={event => {
                        event.preventDefault();
                        applyEmojiSuggestion(suggestion);
                      }}
                    >
                      <span className="disc-emoji-glyph" aria-hidden="true">{suggestion.emoji}</span>
                      <span className="font-semibold text-accent">:{suggestion.shortcode}:</span>
                    </button>
                  ))}
                </div>
              )}

              <MarkdownEditor
                content={newDiscPrompt}
                embedded
                helpTitle={t('disc.composerHelpTitle')}
                helpContent={(
                  <>
                    <div className="md-composer-help-topic">
                      <strong>{t('disc.composerMentions')}</strong>
                      <p>{t('disc.mentionAgentsHelp')}</p>
                    </div>
                  </>
                )}
              >
                <textarea
                  id="disc-new-prompt"
                  ref={newDiscPromptRef}
                  className="disc-textarea-styled"
                  data-locked={newDiscPrefilled}
                  placeholder={t('disc.promptPlaceholder')}
                  value={newDiscPrompt}
                  aria-label={t('disc.prompt')}
                  {...mentionFieldAria}
                  onChange={e => {
                    if (newDiscPrefilled) return;
                    setNewDiscPrompt(e.target.value);
                    prunePromptAgentTiers(e.target.value);
                    refreshPromptAutocomplete(e.target.value, e.target.selectionStart ?? e.target.value.length);
                  }}
                  onClick={e => refreshPromptAutocomplete(e.currentTarget.value, e.currentTarget.selectionStart ?? e.currentTarget.value.length)}
                  onKeyUp={e => {
                    if (
                      tierKeyConsumedRef.current
                      && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')
                    ) {
                      tierKeyConsumedRef.current = false;
                      return;
                    }
                    if ((mentionQuery !== null || emojiMatch) && ['ArrowUp', 'ArrowDown'].includes(e.key)) return;
                    if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'].includes(e.key)) {
                      refreshPromptAutocomplete(e.currentTarget.value, e.currentTarget.selectionStart ?? e.currentTarget.value.length);
                    }
                  }}
                  onKeyDown={e => {
                    if (emojiMatch && emojiSuggestions.length > 0) {
                      if (e.key === 'ArrowDown') { e.preventDefault(); setEmojiIndex(index => Math.min(index + 1, emojiSuggestions.length - 1)); return; }
                      if (e.key === 'ArrowUp') { e.preventDefault(); setEmojiIndex(index => Math.max(index - 1, 0)); return; }
                      if (e.key === 'Tab' || e.key === 'Enter') { e.preventDefault(); applyEmojiSuggestion(emojiSuggestions[emojiIndex]); return; }
                      if (e.key === 'Escape') { e.preventDefault(); setEmojiMatch(null); setEmojiSuggestions([]); return; }
                    }
                    if (mentionQuery !== null) {
                      const matching = availableMentionTargets;
                      if (e.key === 'ArrowDown') { e.preventDefault(); setMentionIndex(index => Math.max(0, Math.min(index + 1, matching.length - 1))); setMentionTierIndex(null); return; }
                      if (e.key === 'ArrowUp') { e.preventDefault(); setMentionIndex(index => Math.max(index - 1, 0)); setMentionTierIndex(null); return; }
                      const highlighted = matching[mentionIndex];
                      if (highlighted && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
                        e.preventDefault();
                        tierKeyConsumedRef.current = true;
                        const step = e.key === 'ArrowRight' ? 1 : -1;
                        setMentionTierIndex(current => nextMentionTierIndex(current,
                          promptAgentTiers[launchTargetKey(highlighted)] ?? newDiscTier, step,
                          tier => targetTierResolution(highlighted, tier)));
                        return;
                      }
                      if ((e.key === 'Tab' || e.key === 'Enter') && highlighted) {
                        e.preventDefault();
                        applyMentionSuggestion(
                          highlighted.trigger,
                          e.currentTarget,
                          highlighted,
                          mentionTierIndex === null
                            ? undefined
                            : MENTION_TIER_CHOICES[mentionTierIndex],
                        );
                        return;
                      }
                      if (e.key === 'Escape') { e.preventDefault(); setMentionMatch(null); setMentionTierIndex(null); return; }
                    }
                  }}
                  onPaste={e => {
                    // Match the in-disc composer: clipboard files must become
                    // pending attachments before the discussion exists. The
                    // parent uploads and pins them to the initial message once
                    // creation succeeds.
                    const files = Array.from(e.clipboardData.items)
                      .filter(item => item.kind === 'file')
                      .map(item => item.getAsFile())
                      .filter((file): file is File => file !== null);
                    if (files.length > 0) {
                      e.preventDefault();
                      setPendingFiles(previous => [...previous, ...files]);
                      return;
                    }
                    const textarea = e.currentTarget;
                    const start = textarea.selectionStart ?? 0;
                    const lineStart = textarea.value.lastIndexOf('\n', start - 1) + 1;
                    const quoted = quoteMultilinePaste(
                      textarea.value.slice(lineStart, start),
                      e.clipboardData.getData('text'),
                    );
                    if (quoted === null) return;
                    e.preventDefault();
                    textarea.setRangeText(quoted, start, textarea.selectionEnd ?? start, 'end');
                    textarea.dispatchEvent(new Event('input', { bubbles: true }));
                  }}
                  readOnly={newDiscPrefilled}
                  rows={7}
                  autoFocus={!newDiscPrefilled}
                />
              </MarkdownEditor>
              </>}
            </div>

            <label className="disc-form-label" style={{ marginTop: 12 }}>{t('disc.title')}</label>
            <input
              className="disc-input-styled"
              data-locked={newDiscPrefilled}
              placeholder={t('disc.titlePlaceholder')}
              value={newDiscTitle}
              aria-label={t('disc.title')}
              onChange={e => {
                if (newDiscPrefilled) return;
                const val = e.target.value;
                setNewDiscTitle(val);
                if (newDiscWorkspaceMode === 'Isolated') {
                  const slug = val.trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
                  setNewDiscBranchName(slug || `disc-${Date.now()}`);
                }
              }}
              readOnly={newDiscPrefilled}
            />

            {/* Context files */}
            <div className="disc-new-files-row">
              <input
                type="file"
                multiple
                style={{ display: 'none' }}
                ref={newDiscFileInputRef}
                aria-label={t('disc.attachFiles')}
                onChange={e => {
                  const files = Array.from(e.target.files ?? []);
                  if (files.length > 0) {
                    setPendingFiles(prev => [...prev, ...files]);
                  }
                  e.target.value = '';
                }}
              />
              <button
                type="button"
                className="disc-new-attach-btn"
                onClick={() => newDiscFileInputRef.current?.click()}
              >
                <Paperclip size={12} /> {pendingFiles.length > 0 ? `${pendingFiles.length} ${t('disc.attachFile')}` : t('disc.attachFile')}
              </button>
              {pendingFiles.length > 0 && (
                <div className="disc-new-files-list">
                  {pendingFiles.map((f, i) => (
                    <span key={i} className="disc-context-file-badge">
                      {f.type.startsWith('image/') ? <Image size={10} /> : <FileText size={10} />}
                      <span className="disc-context-file-name">{f.name}</span>
                      <button type="button" className="disc-context-file-remove" onClick={() => setPendingFiles(prev => prev.filter((_, j) => j !== i))}>
                        <X size={9} />
                      </button>
                    </span>
                  ))}
                </div>
              )}
            </div>

            {/* Warnings for validation discussion */}
            {newDiscPrefilled && (
              <div className="disc-audit-warn">
                <p className="disc-audit-warn-title">
                  <AlertTriangle size={11} /> {t('disc.auditWarn')}
                </p>
                <p className="disc-audit-warn-hint">
                  {t('disc.auditHint')}
                </p>
              </div>
            )}
          </section>

          <section className="disc-new-section disc-new-configuration" aria-labelledby="disc-new-config-title">
            <div className="disc-new-section-heading">
              <span className="disc-new-section-icon" aria-hidden="true"><Settings size={14} /></span>
              <span>
                <strong id="disc-new-config-title">{t('disc.configuration')}</strong>
                <small>{t('disc.configurationHint')}</small>
              </span>
            </div>

        {/* No-RTK cost warning: when launching an RTK-capable agent that has no
            active RTK hook, shell output isn't compressed → more tokens burned.
            Red, pinned at the top. Skipped for non-RTK agents (Kiro/Copilot/
            Vibe/Ollama) and when RTK is active. */}
        {entryMode === 'conversation' && launchAgentNow && effectiveLaunchAgents.some(agent => RTK_APPLICABLE.has(agent)) && (() => {
          const warnedAgent = effectiveLaunchAgents.find(agent => {
            if (!RTK_APPLICABLE.has(agent)) return false;
            const detection = agents.find(candidate => candidate.agent_type === agent);
            return !detection || !isRtkActive(detection);
          });
          if (!warnedAgent) return null;
          const sel = agents.find(a => a.agent_type === warnedAgent);
          if (sel && isRtkActive(sel)) return null;
          return (
            <div className="disc-rtk-warn" data-testid="disc-rtk-warn" role="alert">
              <AlertTriangle size={12} style={{ color: 'var(--kr-error)', flexShrink: 0 }} />
              <span className="disc-restricted-warn-text">
                {t('disc.rtkWarn')}
                {' — '}
                <AppLink className="kr-inline-link" to={PAGE_PATHS.settings} onNavigate={() => { onClose(); onNavigate('settings'); }}>{t('disc.rtkWarnLink')}</AppLink>
              </span>
            </div>
          );
        })()}

        <div className="disc-new-grid">
          <div className="disc-project-picker">
            <label className="disc-form-label">{t('disc.project')}</label>
            <SearchableSelect
              value={newDiscProjectId}
              options={selectableProjects.map(project => ({
                value: project.id,
                label: project.name,
                keywords: project.path,
                description: project.path,
              }))}
              onChange={selectProject}
              label={t('disc.project')}
              placeholder={t('disc.searchProjects')}
              emptyLabel={t('disc.noMatchingProjects')}
              clearLabel={t('disc.noProject')}
              disabled={newDiscPrefilled}
              testId="new-disc-project-picker"
            />
            {newDiscProjectId && !newDiscPrefilled && (
              <label className="disc-project-default">
                <input
                  type="checkbox"
                  checked={defaultProjectId === newDiscProjectId}
                  onChange={event => {
                    const next = event.target.checked ? newDiscProjectId : '';
                    saveDefaultDiscussionProject(next || null);
                    setDefaultProjectId(next);
                  }}
                />
                <span>{t('disc.defaultProject')}</span>
              </label>
            )}
          </div>
          {entryMode === 'conversation' && <div>
            <label className="disc-form-label disc-launch-control">
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                <input
                  type="checkbox"
                  checked={launchAgentNow}
                  onChange={e => setLaunchAgentNow(e.target.checked)}
                  aria-label={t('disc.launchAgentNow')}
                  style={{ margin: 0 }}
                />
                {t('disc.launchAgentNow')}
                {/* 0.8.6 phase 2 — tooltip via native `title` keeps the
                    info discoverable without inflating the form. Copy is
                    23 words, validated user-side 2026-05-20. */}
                <span
                  className="disc-form-info-icon"
                  title={t('disc.launchAgentNowHint')}
                  aria-label={t('disc.launchAgentNowHint')}
                  style={{ cursor: 'help', opacity: 0.7, fontSize: '0.85em' }}
                >
                  ⓘ
                </span>
              </span>
            </label>
            {launchAgentNow ? (
              <div
                className="disc-new-agent-model-picker"
                data-mode={agentLaunchMode}
                data-testid="new-disc-agent-picker"
              >
                {agentLaunchMode === 'prompt' ? (
                  <div className="disc-new-prompt-routing">
                    <button
                      type="button"
                      className="disc-new-prompt-routing-main"
                      title={t('disc.agentFromPromptHint')}
                      disabled
                      aria-disabled="true"
                    >
                      <span aria-hidden="true">@</span>
                      <span>
                        <strong>{t('disc.agentFromPrompt')}</strong>
                        <small>{t('disc.agentFromPromptHint')}</small>
                      </span>
                    </button>
                  </div>
                ) : newDiscAgent ? (
                  <AgentSwitchPicker
                    currentAgent={newDiscAgent}
                    currentConnectionId={newDiscConnectionId}
                    currentTargetLabel={selectedLaunchTarget?.label}
                    currentTier={newDiscTier}
                    availableAgents={installedAgentsList.map(agent => agent.agent_type)}
                    availableTargets={availableSwitchTargets}
                    modelTiers={agentAccess?.model_tiers}
                    defaultModelLabel={t('disc.defaultAgentModel')}
                    tierLabels={{
                      economy: t('disc.tier.economy'),
                      default: t('disc.tier.default'),
                      reasoning: t('disc.tier.reasoning'),
                    }}
                    title={t('disc.agentAndMode')}
                    ariaLabel={t('disc.agentAndMode')}
                    onTargetSelectionChange={async (target, tier) => {
                      setAgentLaunchMode('selected');
                      setNewDiscAgent(target.agent);
                      setNewDiscConnectionId(target.connectionId ?? null);
                      setNewDiscTier(tier);
                      setNewDiscModel(null);
                    }}
                    customModel={{
                      model: newDiscModel,
                      onSelect: async (target, model) => {
                        setAgentLaunchMode('selected');
                        setNewDiscAgent(target.agent);
                        setNewDiscConnectionId(target.connectionId ?? null);
                        setNewDiscModel(model);
                      },
                    }}
                  />
                ) : (
                  <span className="disc-form-hint">{t('disc.noAgent')}</span>
                )}
              </div>
            ) : (
              <div className="disc-form-hint" style={{ fontSize: '0.85em', opacity: 0.7, padding: '6px 0' }}>
                {t('disc.discFirstHint')}
              </div>
            )}
          </div>}
        </div>

        {entryMode === 'conversation' && launchAgentNow && agentLaunchMode === 'prompt' && (
          <div className="disc-prompt-agent-summary" data-testid="prompt-agent-summary">
            <span className="disc-form-hint">{t('disc.promptAgentsDetected')}</span>
            <div className="disc-prompt-agent-chips">
              {promptMentionedTargets.length === 0 ? (
                <span className="disc-form-hint" data-state="missing">
                  {t('disc.promptAgentsMissing')}
                </span>
              ) : promptMentionedTargets.map(target => {
                const selectedTier = promptAgentTiers[launchTargetKey(target)] ?? newDiscTier;
                const resolved = targetTierResolution(target, selectedTier);
                const selectedModel = resolved.model || t('disc.defaultAgentModel');
                return (
                  <span
                    key={launchTargetKey(target)}
                    className="disc-prompt-agent-chip"
                    data-available={target.available}
                    title={target.available
                      ? t('disc.routingInvokeTier', t(`disc.tier.${selectedTier}`), selectedModel)
                      : t('disc.promptAgentUnavailable')}
                  >
                    <span>{target.trigger}</span>
                    {target.available && (
                      <span className="disc-prompt-agent-tier">
                        <span aria-hidden="true">{MODEL_TIER_ICONS[selectedTier]}</span>
                        {t(`disc.tier.${selectedTier}`)}
                      </span>
                    )}
                    {resolved.unavailable && <span>{t('modelCatalog.unavailable')}</span>}
                    {resolved.provenance && <span>{t(`modelCatalog.provenance.${resolved.provenance}`)}</span>}
                  </span>
                );
              })}
            </div>
            {unavailablePromptTargets.length > 0 && (
              <span className="disc-form-error" role="alert">
                {t(
                  'disc.promptAgentsUnavailable',
                  unavailablePromptTargets
                    .map(target => target.label)
                    .join(', '),
                )}
              </span>
            )}
            {promptLaunchTargets.length > 1 && unavailablePromptTargets.length === 0 && (
              <div
                className="disc-prompt-multi-agent-mode"
                data-collaboration={agentHandoffsEnabled === true ? 'enabled' : 'disabled'}
                data-testid="prompt-multi-agent-mode"
              >
                <MessageSquare size={14} aria-hidden="true" />
                <span>
                  <strong>{t('disc.multiAgentIndependentTitle')}</strong>
                  {' '}{t('disc.multiAgentIndependentHint', promptLaunchTargets.length)}
                  {agentHandoffsEnabled !== null && (
                    <small>
                      {agentHandoffsEnabled
                        ? t('disc.multiAgentCollaborationEnabled')
                        : t('disc.multiAgentCollaborationDisabled')}
                      {' '}
                      <button
                        type="button"
                        {...newTabClickProps(settingsSectionPath('settings-agent-handoffs'))}
                        onClick={() => {
                          dismiss();
                          onNavigate('settings', { scrollTo: 'settings-agent-handoffs' });
                        }}
                      >
                        {t('disc.multiAgentCollaborationSettings')}
                      </button>
                    </small>
                  )}
                </span>
              </div>
            )}
          </div>
        )}

        {launchAgentNow && fullAccessRequiredAgents.length > 0 && (
          <div className="disc-restricted-warn" role="alert" data-testid="full-access-required">
            <AlertTriangle size={11} style={{ color: 'var(--kr-warning)', flexShrink: 0 }} />
            <span className="disc-restricted-warn-text">
              {fullAccessRequiredText(
                t,
                fullAccessRequiredAgents.map(agent => AGENT_LABELS[agent] ?? agent).join(', '),
              )}
              {' — '}
              <AppLink
                className="disc-inline-link kr-inline-link"
                to={PAGE_PATHS.settings}
                onNavigate={() => { dismiss(); onNavigate('settings'); }}
              >{agentsSettingsLinkLabel(t)}</AppLink>
            </span>
          </div>
        )}

        {effectiveLaunchAgents.some(agent => isAgentRestricted(agent)) && (
          <div className="disc-restricted-warn">
            <AlertTriangle size={11} style={{ color: 'var(--kr-warning)', flexShrink: 0 }} />
            <span className="disc-restricted-warn-text">
              {t(
                'access.restricted.agent',
                effectiveLaunchAgents
                  .filter(agent => isAgentRestricted(agent))
                  .map(agent => AGENT_LABELS[agent] ?? agent)
                  .join(', '),
              )}
              {' — '}
              <AppLink
                className="kr-inline-link"
                to={settingsSectionPath(TRUST_SETTINGS_SECTION)}
                onNavigate={() => { dismiss(); onNavigate('settings', { scrollTo: TRUST_SETTINGS_SECTION }); }}
              >{t('access.restricted.link')}</AppLink>
            </span>
          </div>
        )}

        {/* Workspace mode toggle — always shown when a project is selected.
            Previously hidden when `repo_url` was null/empty (non-git projects),
            but that made the option silently disappear for users who couldn't
            tell why. Now always visible: for non-git projects, Isolated mode
            is disabled with a hint explaining the requirement. */}
        {(() => {
          const selectedProj = projects.find(p => p.id === newDiscProjectId);
          if (!newDiscProjectId) return null; // no project → no workspace choice
          const hasRepo = Boolean(selectedProj?.repo_url);
          return (
            <div style={{ marginBottom: 12 }}>
              <label className="disc-form-label">{t('disc.workspaceLabel')}</label>
              <div className="disc-workspace-toggle">
                <button
                  type="button"
                  className="disc-workspace-btn"
                  data-active={newDiscWorkspaceMode === 'Direct'}
                  data-mode="direct"
                  onClick={() => { setNewDiscWorkspaceMode('Direct'); setNewDiscBranchName(''); }}
                >
                  <Folder size={12} />
                  <div>
                    <div className="disc-workspace-btn-title">{t('disc.workspaceDirect')}</div>
                    <div className="disc-workspace-btn-desc">{t('disc.workspaceDirectDesc')}</div>
                  </div>
                </button>
                <button
                  type="button"
                  disabled={!hasRepo}
                  onClick={() => {
                    if (!hasRepo) return;
                    setNewDiscWorkspaceMode('Isolated');
                    if (!newDiscBranchName) {
                      const title = newDiscTitle.trim();
                      const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
                      setNewDiscBranchName(slug || `disc-${Date.now()}`);
                    }
                  }}
                  className="disc-workspace-btn"
                  data-active={newDiscWorkspaceMode === 'Isolated'}
                  data-mode="isolated"
                  title={hasRepo ? undefined : t('disc.workspaceIsolatedNeedsRepo')}
                  style={!hasRepo ? { opacity: 0.5, cursor: 'not-allowed' } : undefined}
                >
                  <GitBranch size={12} />
                  <div>
                    <div className="disc-workspace-btn-title">{t('disc.workspaceIsolated')}</div>
                    <div className="disc-workspace-btn-desc">
                      {hasRepo ? t('disc.workspaceIsolatedDesc') : t('disc.workspaceIsolatedNeedsRepo')}
                    </div>
                  </div>
                </button>
              </div>
              {newDiscWorkspaceMode === 'Isolated' && hasRepo && (
                <div className="disc-workspace-branch-grid">
                  <div>
                    <label className="disc-form-label" data-size="xs">{t('disc.branchName')}</label>
                    <input
                      className="disc-input-styled"
                      value={newDiscBranchName}
                      onChange={e => setNewDiscBranchName(e.target.value)}
                      placeholder="feature/my-branch"
                      aria-label={t('disc.branchName')}
                    />
                  </div>
                  <div>
                    <label className="disc-form-label" data-size="xs">{t('disc.baseBranch')}</label>
                    <input
                      className="disc-input-styled"
                      value={newDiscBaseBranch}
                      onChange={e => setNewDiscBaseBranch(e.target.value)}
                      placeholder="main"
                      aria-label={t('disc.baseBranch')}
                    />
                  </div>
                </div>
              )}
            </div>
          );
        })()}

        {/* Advanced options (collapsible) */}
        {(availableSkills.length > 0 || availableProfiles.length > 0 || availableDirectives.length > 0) && (
          <div style={{ marginBottom: 12 }}>
            <button
              type="button"
              className="disc-advanced-toggle"
              onClick={() => setShowAdvancedOptions(prev => !prev)}
              aria-expanded={showAdvancedOptions}
              aria-label={t('disc.advancedOptions')}
            >
              <ChevronRight size={11} className="disc-chevron" data-expanded={showAdvancedOptions} />
              <Settings size={10} />
              {t('disc.advancedOptions')}
              {(newDiscSkillIds.length > 0 || newDiscProfileIds.length > 0 || newDiscDirectiveIds.length > 0) && (
                <span className="disc-advanced-count">
                  ({newDiscSkillIds.length + newDiscProfileIds.length + newDiscDirectiveIds.length})
                </span>
              )}
            </button>

            {showAdvancedOptions && (
              <div className="disc-advanced-panel">

                {/* Skills accordion */}
                {availableSkills.length > 0 && (
                  <div className="disc-advanced-section">
                    <button type="button" className="disc-advanced-section-toggle" onClick={() => setExpandedAdvanced(prev => prev === 'skills' ? null : 'skills')}>
                      <ChevronRight size={9} className="disc-chevron" data-expanded={expandedAdvanced === 'skills'} />
                      <Zap size={10} />
                      <span>{t('skills.selectSkills')}</span>
                      {newDiscSkillIds.length > 0 && <span className="disc-advanced-count">{newDiscSkillIds.length}</span>}
                    </button>
                    {expandedAdvanced === 'skills' && (
                      <DiscussionSkillPicker
                        projectId={newDiscProjectId || null}
                        projects={projects}
                        catalog={availableSkills}
                        selectedIds={newDiscSkillIds}
                        onToggle={skillId => setNewDiscSkillIds(prev => (
                          prev.includes(skillId) ? prev.filter(id => id !== skillId) : [...prev, skillId]
                        ))}
                        t={t}
                        chipClassName="disc-chip"
                      />
                    )}
                  </div>
                )}

                {/* Profiles accordion */}
                {availableProfiles.length > 0 && (
                  <div className="disc-advanced-section" data-tour-id="disc-form-profiles">
                    <button
                      type="button"
                      className="disc-advanced-section-toggle"
                      data-tour-id="disc-form-profiles-toggle"
                      onClick={() => setExpandedAdvanced(prev => prev === 'profiles' ? null : 'profiles')}
                    >
                      <ChevronRight size={9} className="disc-chevron" data-expanded={expandedAdvanced === 'profiles'} />
                      <UserCircle size={10} />
                      <span>{t('profiles.select')}</span>
                      {newDiscProfileIds.length > 0 && <span className="disc-advanced-count">{newDiscProfileIds.length}</span>}
                    </button>
                    {expandedAdvanced === 'profiles' && (
                      <div className="disc-advanced-chips">
                        <button type="button" className="disc-chip" data-active={newDiscProfileIds.length === 0} data-color="purple" onClick={() => setNewDiscProfileIds([])}>
                          {t('profiles.none')}
                        </button>
                        {availableProfiles.map((profile, idx) => {
                          const selected = newDiscProfileIds.includes(profile.id);
                          return (
                            <ProfileTooltip key={profile.id} profile={profile}>
                              <button
                                type="button"
                                className="disc-chip"
                                data-active={selected}
                                data-color="purple"
                                // First chip gets a stable tour id so the
                                // guided tour can anchor on a real element.
                                {...(idx === 0 ? { 'data-tour-id': 'disc-form-profile-chip' } : {})}
                                onClick={() => setNewDiscProfileIds(prev => selected ? prev.filter(id => id !== profile.id) : [...prev, profile.id])}
                                style={selected && profile.color ? { borderColor: profile.color, background: `${profile.color}15`, color: profile.color } : undefined}
                              >
                                {selected && <Check size={9} />} {profile.avatar} {profile.persona_name || profile.name}
                              </button>
                            </ProfileTooltip>
                          );
                        })}
                      </div>
                    )}
                  </div>
                )}

                {/* Directives accordion */}
                {availableDirectives.length > 0 && (
                  <div className="disc-advanced-section">
                    <button type="button" className="disc-advanced-section-toggle" onClick={() => setExpandedAdvanced(prev => prev === 'directives' ? null : 'directives')}>
                      <ChevronRight size={9} className="disc-chevron" data-expanded={expandedAdvanced === 'directives'} />
                      <FileText size={10} />
                      <span>{t('directives.title')}</span>
                      {newDiscDirectiveIds.length > 0 && <span className="disc-advanced-count">{newDiscDirectiveIds.length}</span>}
                    </button>
                    {expandedAdvanced === 'directives' && (
                      <div className="disc-advanced-chips">
                        {availableDirectives.map(directive => {
                          const selected = newDiscDirectiveIds.includes(directive.id);
                          return (
                            <button key={directive.id} type="button" className="disc-chip" data-active={selected} data-color="warning"
                              onClick={() => setNewDiscDirectiveIds(prev => selected ? prev.filter(id => id !== directive.id) : [...prev, directive.id])}
                              title={directive.description || directive.name}
                            >
                              {selected && <Check size={9} />} {directive.icon} {directive.name}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                )}
              </div>
            )}
          </div>
        )}
          </section>
        </div>

        {entryMode === 'conversation' && visibleReadiness && (
          <AgentReadinessPanel
            agents={visibleReadiness.agents}
            results={visibleReadiness.results}
            error={visibleReadiness.error}
            onFix={fixReadiness}
            onRemove={removeReadinessAgent}
            onLaunchAnyway={launchAnyway}
            onRecheck={recheckReadiness}
            onCancel={cancelReadiness}
            t={t}
          />
        )}

        {entryMode === 'conversation' && (
          <div className="disc-new-footer">
            <span className="disc-new-footer-hint">{t('disc.createHint')}</span>
            {/* KT-1899 — the new discussion dialog's one primary action. */}
            <Button
              variant="primary"
              size="lg"
              className="disc-create-btn"
              icon={<MessageSquare size={14} />}
              onClick={handleCreate}
              // 0.8.6 phase 2 — disc-first mode allows submitting WITHOUT a
              // prompt (just a title) since the agent will be invited later.
              // Launch mode keeps the legacy gates.
              disabled={
                creating ||
                (launchAgentNow
                  ? !launchReady
                  : !newDiscPrompt.trim() && !newDiscTitle.trim())
              }
            >
              {launchAgentNow ? t('disc.start') : t('disc.createEmpty')}
              <span className="disc-create-shortcut">{t('disc.createShortcut', primaryModifierLabel())}</span>
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}
