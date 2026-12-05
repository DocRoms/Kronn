import { exportAndDownload } from '../lib/exportDownload';
import { Fragment, useState, useEffect, useCallback, useMemo, type ReactNode } from 'react';
import {
  DEFAULT_SETTINGS_SUB_PAGE,
  SETTINGS_SUB_PAGES,
  settingsFoldOf,
  settingsSectionOf,
  type SettingsIntent,
  type SettingsSubPage,
} from '../lib/routes';
import { visibleSettingsSections, type SettingsSearchAgent } from '../lib/settingsSearch';
import { SettingsNav } from '../components/settings/SettingsNav';
import { SettingsFoldContext, type SettingsFoldState } from '../components/settings/settingsFoldContext';
import { SettingsListedSection, SettingsSubPageHead } from '../components/settings/SettingsSection';
import { prefersReducedMotion } from '../components/settings/useSubPageBand';
import { useKonamiCode } from '../hooks/useKonamiCode';
import { version as appVersion } from '../../package.json';
import { ApiCallLogsPage } from './ApiCallLogsPage';
import { config as configApi, skills as skillsApi, directives as directivesApi, autoTriggersApi, health as healthApi } from '../lib/api';
import { useApi } from '../hooks/useApi';
import { useT } from '../lib/I18nContext';
import { UI_LOCALES } from '../lib/i18n';
import type { AgentDetection, AgentsConfig, Project, Skill, Directive } from '../types/generated';
import type { ToastFn } from '../hooks/useToast';
import {
  MessageSquare, Cpu, Zap, AlertTriangle, Save,
  HardDrive, Plus, Trash2, Pencil, Download, Upload, Check,
  RefreshCw, X, Eye, EyeOff,
  Layers, FolderSearch, Filter, FileText,
  Shield, Globe, Copy, Server, Mic, Volume2, HelpCircle, ChevronRight,
  Sun, Moon, Monitor, Terminal, Heart, Key, ExternalLink, Gamepad2,
  Minimize2, Maximize2, Maximize, Settings2, Palette,
} from 'lucide-react';
import { userError } from '../lib/userError';
import { STT_MODELS, getSttModelId, setSttModelId } from '../lib/stt-models';
import { TTS_VOICES, getTtsVoiceId, setTtsVoiceId } from '../lib/tts-models';
import { setAuthToken, type NetworkExposure } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import { isStrongRequired } from '../lib/strongConfirm';

/** The owner closed the authenticator dialog: nothing failed, so nothing is announced. */
const cancelledConfirmation = (error: unknown) =>
  error instanceof ApiRequestError && isStrongRequired(error.code);
import { useTheme, type ThemeMode } from '../lib/ThemeContext';
import { useLayoutDensity } from '../lib/layoutDensity';
import { AgentsSection } from '../components/settings/AgentsSection';
import { DefaultDocsDirSetting } from '../components/DefaultDocsDirSetting';
import { CapabilityOriginBadge, type CapabilityOrigin } from '../components/settings/CapabilityOriginBadge';
import { HostDiscoverySection } from '../components/settings/HostDiscoverySection';
import { TourProgressCta } from '../components/tour/TourProgressCta';
import { clearTourProgress } from '../components/tour/tourProgress';

/** 0.7+ — Render a description paragraph and visually separate the optional
 *  attribution suffix ("Adapted from <url> (<license>).") so the user sees
 *  upstream attribution without having to read the description carefully.
 *  Used for skill cards AND directive cards (Caveman + vendored skills).
 *  No-op when the description doesn't end with the Adapted-from pattern.
 */
const ATTRIBUTION_RE = /\s*Adapted from [^\s]+ \([^)]+\)\.\s*$/;
function AttributedDescription({ text, className }: { text: string; className?: string }) {
  const match = text.match(ATTRIBUTION_RE);
  if (!match) {
    return <div className={className}>{text}</div>;
  }
  const main = text.replace(ATTRIBUTION_RE, '').trim();
  const attribution = match[0].trim();
  return (
    <div className={className}>
      {main && <div>{main}</div>}
      <div
        style={{
          fontStyle: 'italic',
          opacity: 0.7,
          fontSize: '0.92em',
          marginTop: main ? 8 : 0,
        }}
      >
        {attribution}
      </div>
    </div>
  );
}

import { IdentitySection } from '../components/settings/IdentitySection';
import { RecoverySection } from '../components/settings/RecoverySection';
import { TrustSection } from '../components/settings/TrustSection';
import { TrustProofSection } from '../components/settings/TrustProofSection';
import { AntiHallucSection } from '../components/settings/AntiHallucSection';
import { TimezoneSetting } from '../components/settings/TimezoneSetting';
import { PublicationCredentialsSection } from '../components/settings/PublicationCredentialsSection';
import { ContinualLearningSection } from '../components/settings/ContinualLearningSection';
import { ProfilesSection } from '../components/settings/ProfilesSection';
import { UsageSection } from '../components/settings/UsageSection';
import { DbUsageChart } from '../components/settings/DbUsageChart';
import { DiskSection } from '../components/settings/DiskSection';
import { WorktreesSection } from '../components/settings/WorktreesSection';
import { WorkersSection } from '../components/settings/WorkersSection';
import { RunRetentionBanner, RETENTION_FOCUS_TARGET } from '../components/settings/RunRetentionBanner';
import { RunStorageLimits, type RunStorageLimitValues } from '../components/settings/RunStorageLimits';
import { AppLink } from '../components/AppLink';
import { revealWhenSettled } from '../lib/revealWhenSettled';
import { designSystemPath, settingsSectionPath } from '../lib/routes';
import { ContextHelp } from '../components/ContextHelp';
import { DebugSection } from '../components/settings/DebugSection';
import { ExternalContentSection, EXTERNAL_CONTENT_SECTION_ID, type EmbedOriginPrefill } from '../components/settings/ExternalContentSection';
import { UserContextEditor } from '../components/UserContextEditor';
import { MatrixText } from '../components/MatrixText';
import { KronnMark } from '../components/KronnMark';
import './SettingsPage.css';
import { safeGetItem } from '../lib/safeStorage';
import { SkillVariablesBadge } from '../components/SkillVariablesBadge';

const KRONN_REPOSITORY_URL = 'https://github.com/DocRoms/Kronn';
const KRONN_RELEASES_URL = `${KRONN_REPOSITORY_URL}/releases`;
const KRONN_KOFI_URL = 'https://ko-fi.com/docroms';

/** The mark, then the version and the licence it labels.
 *
 *  One inline-flex group rather than three loose inline children, so each
 *  place that shows it decides where the whole block sits without the two
 *  lines drifting apart: the sidebar puts it against its left edge, the page
 *  footer keeps it centred. The em dash that separated them on one line is
 *  gone with the line it lived on. */
function KronnVersionLinks({ sourceLabel, supportLabel }: { sourceLabel: string; supportLabel: string }) {
  return (
    <span className="set-version-card-wrap">
      <span className="set-version-card">
        <KronnMark size={30} />
        <span className="set-version-card-lines">
          <a href={KRONN_RELEASES_URL} target="_blank" rel="noopener noreferrer">
            Kronn v{appVersion}
          </a>
          <a href={KRONN_REPOSITORY_URL} target="_blank" rel="noopener noreferrer">
            {sourceLabel}
          </a>
        </span>
      </span>
      <a className="set-kofi-card" href={KRONN_KOFI_URL} target="_blank" rel="noopener noreferrer">
        <img src="/kofi.svg" width="16" height="16" alt="" aria-hidden="true" />
        {supportLabel}
      </a>
    </span>
  );
}

/** Output languages for agents (sent to backend, not related to UI i18n) */
const LANGUAGES: { code: string; label: string; flag: string }[] = [
  { code: 'fr', label: 'Français', flag: 'FR' },
  { code: 'en', label: 'English', flag: 'EN' },
  { code: 'es', label: 'Español', flag: 'ES' },
  { code: 'zh', label: '中文', flag: 'ZH' },
  { code: 'br', label: 'Brezhoneg', flag: 'BR' },
];

/** KT-1923 — gives the focus to the heading of the section an anchor names
 *  (the anchor itself when it has none), without scrolling: the caller
 *  scrolls. A field anchor (`run-payload-retention`) is focused by
 *  `revealWhenSettled`, not here. */
function focusSectionHeading(target: HTMLElement) {
  if (target.matches('input, select, textarea, button')) return;
  const heading = target.matches('h1, h2, h3, h4')
    ? target
    : target.querySelector<HTMLElement>('h2, h3, h4, .set-section-header-lg, .set-accordion-header') ?? target;
  if (!heading.matches('a[href], button, input, select, textarea, [tabindex]')) heading.setAttribute('tabindex', '-1');
  heading.setAttribute('data-settings-focus', '');
  heading.focus({ preventScroll: true });
}

/** The agent an anchor names a row of (`agent-config-ClaudeCode` → `ClaudeCode`), or null. */
function agentOfAnchor(anchor: string | null | undefined): string | null {
  const prefix = 'agent-config-';
  return anchor?.startsWith(prefix) && anchor.length > prefix.length ? anchor.slice(prefix.length) : null;
}

/** Focuses the heading of an anchor once it is drawn on the visible sub-page;
 *  returns a cancel function (an effect's cleanup). */
function focusSectionHeadingWhenDrawn(anchor: string): () => void {
  let frame = 0;
  const deadline = Date.now() + 3000;
  const attempt = () => {
    const target = document.getElementById(anchor);
    if (target && !target.closest('[hidden]')) { focusSectionHeading(target); return; }
    if (Date.now() < deadline) frame = requestAnimationFrame(attempt);
  };
  attempt();
  return () => cancelAnimationFrame(frame);
}

interface SettingsPageProps {
  agents: AgentDetection[];
  agentAccess: AgentsConfig | null;
  configLanguage: string | null;
  projects?: Project[];
  refetchAgents: () => void;
  refetchAgentAccess: () => void;
  refetchLanguage: () => void;
  refetchProjects: () => void;
  refetchDiscussions: () => void;
  onReset: () => void;
  onNavigateDiscussion?: (discussionId: string) => void;
  toast: ToastFn;
  // 0.8.6 — render the API audit section only if at least one API
  // plugin has a config in this instance. Avoids surfacing a debug
  // panel for users who don't use APIs yet.
  hasConfiguredApi?: boolean;
  /** A site to type into Artifacts → External content (from a blocked embed). */
  embedOriginPrefill?: EmbedOriginPrefill | null;
  /** An agent tier to point at (from a model error), acknowledged via `onModelTierTargetConsumed`. */
  modelTierTarget?: SettingsIntent['modelTier'] | null;
  onModelTierTargetConsumed?: () => void;
  /** One of the page's own anchor links was followed (the page has scrolled
   *  there): the address names that anchor. */
  onAnchorFollowed?: (anchorId: string) => void;
  /** A plain click on the Design system link: its sub-page, in this tab. */
  onOpenDesignSystem?: () => void;
  /** The anchor an arrival on `/config/<sub-page>#<anchor>` brings into view
   *  (the route scrolls to it), renewed by `arrivalToken` on every arrival:
   *  its fold opens and its heading takes the focus. */
  arrivalAnchor?: string | null;
  arrivalToken?: unknown;
  /** KT-1923 — the sub-page shown, when the address holds it. Without it the
   *  page holds its own, from the first. */
  subPage?: SettingsSubPage;
  /** A plain click on another sub-page in the list. */
  onOpenSubPage?: (page: SettingsSubPage) => void;
  /** A plain click on an anchor of another sub-page (a search hit): its
   *  address, as an arrival. Without it the page switches by itself. */
  onOpenAnchor?: (anchor: string) => void;
}

export function SettingsPage({
  agents,
  agentAccess,
  configLanguage,
  refetchAgents,
  refetchAgentAccess,
  refetchLanguage,
  refetchProjects,
  refetchDiscussions,
  onReset,
  onNavigateDiscussion,
  toast,
  hasConfiguredApi = false,
  embedOriginPrefill = null,
  modelTierTarget = null,
  onAnchorFollowed,
  onOpenDesignSystem,
  arrivalAnchor = null,
  arrivalToken,
  onModelTierTargetConsumed,
  subPage,
  onOpenSubPage,
  onOpenAnchor,
}: SettingsPageProps) {
  const { t, locale, setLocale } = useT();
  const { theme, setTheme, unlockedThemes, unlockTheme } = useTheme();
  const { density, setDensity } = useLayoutDensity();

  // Shared failure path for settings mutations — pre-fix these catches were
  // console.warn-only, so a failed save/delete looked like a success (the
  // silent-error UX audit, 2026-07). Log for diagnostics + visible toast.
  const toastActionFailed = useCallback((err: unknown) => {
    console.warn('Settings action failed:', err);
    toast(t('common.actionFailed', userError(err)), 'error');
  }, [toast, t]);

  // Secret-code state — local to the appearance card. The code is never
  // stored (UX: if the user refreshes, they can re-enter — keeps codes
  // from hanging around in memory or localStorage between sessions).
  const [secretCode, setSecretCode] = useState('');
  const [secretSubmitting, setSecretSubmitting] = useState(false);

  // 0.7+ — "See more" toggle for skill / directive content (mirror of the
  // Profile persona_prompt expand pattern). One id at a time, otherwise
  // the page becomes a scroll wall of full markdown bodies.
  const [expandedSkillId, setExpandedSkillId] = useState<string | null>(null);
  const [expandedDirectiveId, setExpandedDirectiveId] = useState<string | null>(null);

  // The Secret Code row is hidden by default — it reveals itself when
  // the user enters the Konami code (↑↑↓↓←→←→BA) anywhere on the page.
  // Persisted across sessions so the reveal "sticks" on a given device.
  // Tampering doesn't matter: the input just fronts /api/themes/unlock,
  // which a curious user could hit with curl anyway.
  const [secretRevealed, setSecretRevealed] = useState(() => {
    try { return localStorage.getItem('kronn:secretInputRevealed') === '1'; }
    catch { return false; }
  });
  const handleKonamiReveal = useCallback(() => {
    setSecretRevealed(prev => {
      if (prev) return prev;
      try { localStorage.setItem('kronn:secretInputRevealed', '1'); } catch { /* noop */ }
      toast(t('config.konamiReveal'), 'info');
      return true;
    });
  }, [toast, t]);
  useKonamiCode(handleKonamiReveal);
  const handleUnlockSubmit = async () => {
    const code = secretCode.trim();
    if (!code) return;
    setSecretSubmitting(true);
    try {
      const unlocks = await unlockTheme(code);
      setSecretCode('');

      // Apply last theme in the bundle (if any) so the user sees the
      // result immediately. For bundles (e.g. kronnBatman → gotham +
      // batman profile) this picks gotham which is thematically tied
      // to the profile.
      const themeUnlock = unlocks.find(u => u.kind === 'theme');
      if (themeUnlock) {
        setTheme(themeUnlock.name as ThemeMode);
      }

      // Tell every consumer of the profile list to refetch — Batman is
      // now visible via GET /api/profiles. NewDiscussionForm, ChatHeader,
      // WorkflowWizard, and ProfilesSection all listen to this event.
      const profileUnlocks = unlocks.filter(u => u.kind === 'profile');
      if (profileUnlocks.length > 0) {
        window.dispatchEvent(new CustomEvent('kronn:profiles-changed'));
      }

      // Toast — one per unlocked item so the user knows what's new.
      // Profiles get a playful message, themes the existing one.
      for (const u of unlocks) {
        if (u.kind === 'profile' && u.name === 'batman') {
          toast(t('config.batmanRecruited'), 'success');
        } else if (u.kind === 'theme') {
          toast(t('config.secretUnlocked', u.name), 'success');
        }
      }
    } catch {
      // Generic toast — do not hint whether codes exist or not.
      toast(t('config.secretInvalid'), 'error');
    } finally {
      setSecretSubmitting(false);
    }
  };

  // Internal state
  const [, setForceRender] = useState(0);
  const [scanDepth, setScanDepth] = useState(4);
  const [scanPaths, setScanPaths] = useState<string[]>([]);
  const [scanIgnore, setScanIgnore] = useState<string[]>([]);
  const [newScanPath, setNewScanPath] = useState('');
  const [newIgnorePattern, setNewIgnorePattern] = useState('');
  // KT-1923 — five sub-pages. Each is drawn on its first visit and kept
  // afterwards, hidden while another is shown: an edit in progress (a skill
  // being written, a path being typed) is still there on the way back.
  const [ownSubPage, setOwnSubPage] = useState<SettingsSubPage>(subPage ?? DEFAULT_SETTINGS_SUB_PAGE);
  const current = subPage ?? ownSubPage;
  const [visited, setVisited] = useState<ReadonlySet<SettingsSubPage>>(() => new Set([current]));
  if (!visited.has(current)) setVisited(new Set([...visited, current]));

  // The folds the reader opened, and the ones an address or a search hit opened.
  const [openFolds, setOpenFolds] = useState<ReadonlySet<string>>(() => {
    const fold = settingsFoldOf(arrivalAnchor);
    return new Set(fold ? [fold] : []);
  });
  const foldState = useMemo<SettingsFoldState>(() => ({
    isOpen: id => openFolds.has(id),
    setOpen: (id, open) => setOpenFolds(previous => {
      if (previous.has(id) === open) return previous;
      const next = new Set(previous);
      if (open) next.add(id); else next.delete(id);
      return next;
    }),
  }), [openFolds]);
  const openFoldOf = useCallback((anchor: string) => {
    const fold = settingsFoldOf(anchor);
    if (fold) setOpenFolds(previous => (previous.has(fold) ? previous : new Set([...previous, fold])));
  }, []);

  // Each arrival on an anchor (an address, Back, a link from another page)
  // opens the fold it lands on and gives its heading the focus; the route
  // brings it into view.
  // An anchor on an agent's row (`agent-config-<agent>`) opens its card.
  const [agentReveal, setAgentReveal] = useState<{ agentType: string; token: number } | null>(() => {
    const agentType = agentOfAnchor(arrivalAnchor);
    return agentType ? { agentType, token: 0 } : null;
  });
  const revealAgentOf = useCallback((anchor: string | null) => {
    const agentType = agentOfAnchor(anchor);
    if (agentType) setAgentReveal(previous => ({ agentType, token: (previous?.token ?? 0) + 1 }));
  }, []);
  const [takenArrival, setTakenArrival] = useState({ anchor: arrivalAnchor, token: arrivalToken });
  if (takenArrival.anchor !== arrivalAnchor || takenArrival.token !== arrivalToken) {
    setTakenArrival({ anchor: arrivalAnchor, token: arrivalToken });
    const fold = settingsFoldOf(arrivalAnchor);
    if (fold && !openFolds.has(fold)) setOpenFolds(new Set([...openFolds, fold]));
    revealAgentOf(arrivalAnchor);
  }
  useEffect(() => {
    if (!arrivalAnchor) return undefined;
    return focusSectionHeadingWhenDrawn(arrivalAnchor);
  }, [arrivalAnchor, arrivalToken]);

  // A jump inside Settings (a section link, a search hit): the sub-page that
  // holds the anchor, its fold opened, the anchor in view, the focus on its heading.
  const [jump, setJump] = useState<{ anchor: string; count: number } | null>(null);
  useEffect(() => {
    if (!jump) return undefined;
    const target = document.getElementById(jump.anchor);
    target?.scrollIntoView?.({ behavior: prefersReducedMotion() ? 'auto' : 'smooth', block: 'start' });
    return focusSectionHeadingWhenDrawn(jump.anchor);
  }, [jump]);
  const goTo = useCallback((anchor: string) => {
    const section = settingsSectionOf(anchor);
    if (!section) return;
    openFoldOf(anchor);
    revealAgentOf(anchor);
    if (section.page !== current) {
      if (onOpenAnchor) { onOpenAnchor(anchor); return; }
      setOwnSubPage(section.page);
    }
    setJump(previous => ({ anchor, count: (previous?.count ?? 0) + 1 }));
    onAnchorFollowed?.(anchor);
  }, [current, onAnchorFollowed, onOpenAnchor, openFoldOf, revealAgentOf]);
  const selectSubPage = (page: SettingsSubPage) => {
    if (page === current) return;
    if (onOpenSubPage) onOpenSubPage(page); else setOwnSubPage(page);
  };

  // The retention banner on this page: the setting is centred and focused
  // once ready, and the address names it (`/config/system#run-payload-retention`,
  // the same address another page's banner links to).
  const focusRetentionSetting = useCallback(() => {
    revealWhenSettled(RETENTION_FOCUS_TARGET);
    onAnchorFollowed?.(RETENTION_FOCUS_TARGET);
  }, [onAnchorFollowed]);
  const [configAccordion, setConfigAccordion] = useState<Set<string>>(() => new Set());
  const [capabilityOriginFilter, setCapabilityOriginFilter] = useState<CapabilityOrigin | 'all'>('all');
  const [capabilityTypeFilter, setCapabilityTypeFilter] = useState<'all' | 'skill' | 'profile' | 'directive'>('all');
  const toggleAccordion = (id: string) => setConfigAccordion(prev => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id); else next.add(id);
    return next;
  });
  const [availableSkills, setAvailableSkills] = useState<Skill[]>([]);
  // Operator opt-out list for skill auto-activation. Populated at mount
  // and kept in sync after each toggle — ChatInput listens to the same
  // window event so it picks up the change without a page reload.
  const [disabledAutoSkills, setDisabledAutoSkills] = useState<Set<string>>(new Set());
  useEffect(() => {
    autoTriggersApi.listDisabled()
      .then(ids => setDisabledAutoSkills(new Set(ids)))
      .catch(e => console.warn('load disabled auto-skills:', e));
  }, []);
  const toggleAutoTrigger = async (skillId: string) => {
    try {
      const nowDisabled = await autoTriggersApi.toggle(skillId);
      setDisabledAutoSkills(prev => {
        const next = new Set(prev);
        if (nowDisabled) next.add(skillId); else next.delete(skillId);
        return next;
      });
      window.dispatchEvent(new CustomEvent('kronn:auto-trigger-changed'));
    } catch (e) {
      console.warn('toggle auto-trigger failed:', e);
      toast(t('skills.autoToggleFailed'), 'error');
    }
  };
  const [showCreateSkill, setShowCreateSkill] = useState(false);
  // Non-null when editing an existing custom skill — same form, different submit
  // target. Cleared when the form closes.
  const [editingSkillId, setEditingSkillId] = useState<string | null>(null);
  const [newSkillName, setNewSkillName] = useState('');
  const [newSkillDesc, setNewSkillDesc] = useState('');
  const [newSkillIcon, setNewSkillIcon] = useState('Star');
  const [newSkillCategory, setNewSkillCategory] = useState<'Language' | 'Domain' | 'Business'>('Language');
  const [newSkillContent, setNewSkillContent] = useState('');
  const [availableDirectives, setAvailableDirectives] = useState<Directive[]>([]);
  const [showCreateDirective, setShowCreateDirective] = useState(false);
  const [newDirectiveName, setNewDirectiveName] = useState('');
  const [newDirectiveDesc, setNewDirectiveDesc] = useState('');
  const [newDirectiveIcon, setNewDirectiveIcon] = useState('📋');
  const [newDirectiveCategory, setNewDirectiveCategory] = useState<'Output' | 'Language'>('Output');
  const [newDirectiveContent, setNewDirectiveContent] = useState('');
  const [newDirectiveConflicts, setNewDirectiveConflicts] = useState('');

  const [serverDomain, setServerDomain] = useState('');
  const [serverMaxAgents, setServerMaxAgents] = useState(5);
  const [serverStallTimeout, setServerStallTimeout] = useState(5);
  const [serverGlobalTimeout, setServerGlobalTimeout] = useState(30);
  const [serverLocalGlobalTimeout, setServerLocalGlobalTimeout] = useState(240);
  const [executionVariableRetentionDays, setExecutionVariableRetentionDays] = useState(30);
  // null until the server answered: the select never shows a guessed value.
  const [runPayloadRetentionDays, setRunPayloadRetentionDays] = useState<number | null>(null);
  const [runStorageLimits, setRunStorageLimits] = useState<RunStorageLimitValues | null>(null);
  const [serverDebugMode, setServerDebugMode] = useState(false);
  const [discussionNotesEnabled, setDiscussionNotesEnabled] = useState(true);
  // True after the user just toggled debug_mode. Shows a "restart required"
  // callout because `tracing_subscriber`'s `EnvFilter` is frozen at startup
  // and the new level only kicks in on the next backend restart.
  const [debugModeNeedsRestart, setDebugModeNeedsRestart] = useState(false);
  const [authToken, setAuthTokenState] = useState<string | null>(() => (
    safeGetItem('kronn_auth_token')
  ));
  const [authVisible, setAuthVisible] = useState(false);
  // The server says whether a token is in force; the stored copy only shows it.
  const [exposure, setExposure] = useState<NetworkExposure | null | undefined>(undefined);
  useEffect(() => {
    Promise.resolve()
      .then(() => configApi.getNetworkExposure())
      .then(loaded => setExposure(loaded ?? null))
      .catch(() => setExposure(null));
  }, []);
  // null while loading; a failed read falls back to the stored copy.
  const tokenSet = exposure ? exposure.auth_token_set === true : exposure === null ? !!authToken : null;
  const adoptToken = (token: string) => {
    setAuthTokenState(token);
    setAuthToken(token);
    setExposure(current => current && { ...current, auth_token_set: true });
  };
  const replaceToken = async () => {
    if (!confirm(t('config.authRegenConfirm'))) return;
    try {
      adoptToken(await configApi.regenerateAuthToken());
      toast(t('config.authRegenerated'), 'success');
    } catch (error) { if (!cancelledConfirmation(error)) toast(t('config.authRegenError'), 'error'); }
  };

  // Internal API calls
  const { data: dbInfo, refetch: refetchDbInfo } = useApi(() => configApi.dbInfo(), []);
  // Under Docker, agent installs land in the container (not the host) → gate
  // the Install button in AgentsSection. Defaults to false (native/Tauri) when
  // health hasn't resolved or the fetch fails — never block install on doubt.
  const { data: healthInfo } = useApi(() => healthApi.get(), []);
  const inDocker = healthInfo?.in_docker ?? false;
  const { error: serverConfigError } = useApi(() => configApi.getServerConfig().then(cfg => {
    if (cfg) {
      setServerDomain(cfg.domain ?? '');
      setServerMaxAgents(cfg.max_concurrent_agents);
      setServerStallTimeout(cfg.agent_stall_timeout_min ?? 5);
      setServerGlobalTimeout(cfg.agent_global_timeout_min ?? 30);
      setServerLocalGlobalTimeout(cfg.local_agent_global_timeout_min ?? 240);
      setServerDebugMode(cfg.debug_mode ?? false);
      setDiscussionNotesEnabled(cfg.discussion_notes_enabled ?? true);
      setExecutionVariableRetentionDays(cfg.execution_variable_retention_days ?? 30);
      setRunPayloadRetentionDays(cfg.run_payload_retention_days ?? 0);
      setRunStorageLimits({
        keepLastRuns: cfg.run_payload_keep_last_runs ?? 50,
        scheduledDays: cfg.run_payload_scheduled_days ?? 30,
        stepOutputMaxKib: cfg.run_step_output_max_kib ?? 256,
      });
    }
    return cfg;
  }), []);

  useApi(() => configApi.getScanDepth().then(d => { if (d != null) setScanDepth(d); return d; }), []);
  useApi(() => configApi.getScanPaths().then(p => { if (p) setScanPaths(p); return p; }), []);
  useApi(() => configApi.getScanIgnore().then(p => { if (p) setScanIgnore(p); return p; }), []);

  useEffect(() => {
    skillsApi.list().then(setAvailableSkills).catch(() => {});
    directivesApi.list().then(setAvailableDirectives).catch(() => {});
  }, []);

  const filteredSkills = availableSkills.filter(skill => {
    const origin: CapabilityOrigin = skill.external ? 'external' : skill.is_builtin ? 'kronn' : 'personal';
    return capabilityOriginFilter === 'all' || capabilityOriginFilter === origin;
  });
  const filteredDirectives = availableDirectives.filter(directive => {
    const origin: CapabilityOrigin = directive.source_url ? 'external' : directive.is_builtin ? 'kronn' : 'personal';
    return capabilityOriginFilter === 'all' || capabilityOriginFilter === origin;
  });

  // KT-1923 — each section of Settings by its anchor; the sub-pages place
  // them in the order of `SETTINGS_SECTIONS`. The parts of the agents section
  // that are sections of their own are placed by it, right after it.
  const sectionNodes: Partial<Record<string, ReactNode>> = {
    'settings-identity': (
      <IdentitySection toast={toast} t={t} onExposureChange={setExposure} />
    ),

    'settings-agent-config': (
    <AgentsSection
      agents={agents}
      agentAccess={agentAccess}
      configLanguage={configLanguage}
      refetchAgents={refetchAgents}
      refetchAgentAccess={refetchAgentAccess}
      toast={toast}
      t={t}
      inDocker={inDocker}
      modelTierTarget={modelTierTarget}
      onModelTierTargetConsumed={onModelTierTargetConsumed}
      revealAgent={agentReveal}
      sections={parts => (
    <>

      <div id="settings-agent-config" className="set-card set-agent-config-card">
        <div className="set-section">
          <div className="flex-row gap-4 set-section-header-lg" data-tour-id="settings-agents">
            <Cpu size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.agents')}</span>
            <span className="set-accordion-count">{agents.length}</span>
          </div>
          <p className="set-hint">{t('config.agentsHint')}</p>
          <div className="set-agent-runtime-settings mb-8">
            <div>
              <div className="flex-row gap-3 mb-3">
                <Cpu size={12} className="text-tertiary" />
                <span className="label" style={{ marginBottom: 0 }}>{t('config.maxAgents')}</span>
              </div>
              <div className="flex-row gap-6">
                <input
                  type="range"
                  min={1}
                  max={20}
                  value={serverMaxAgents}
                  aria-label={t('config.maxAgents')}
                  onChange={async e => {
                    const v = Number(e.target.value);
                    const prev = serverMaxAgents;
                    setServerMaxAgents(v);
                    try { await configApi.setServerConfig({ max_concurrent_agents: v }); }
                    catch (err) { setServerMaxAgents(prev); toastActionFailed(err); }
                  }}
                  className="set-range"
                />
                <span className="text-base font-semibold text-accent" style={{ minWidth: 24, textAlign: 'center' }}>{serverMaxAgents}</span>
              </div>
              <div className="set-hint-xs">{t('config.maxAgentsHint')}</div>
            </div>

            <div className="mt-8">
              <div className="flex-row gap-4 mb-4">
                <span className="label" style={{ marginBottom: 0 }}>{t('settings.globalTimeout')}</span>
              </div>
              <div className="flex-row gap-6">
                <input
                  type="range" min={1} max={240} step={1}
                  value={serverGlobalTimeout}
                  aria-label={t('settings.globalTimeout')}
                  onChange={async (e) => {
                    const v = Number(e.target.value);
                    const prev = serverGlobalTimeout;
                    setServerGlobalTimeout(v);
                    try { await configApi.setServerConfig({ agent_global_timeout_min: v }); }
                    catch (err) { setServerGlobalTimeout(prev); toastActionFailed(err); }
                  }}
                  className="set-range"
                />
                <span className="text-base font-semibold text-accent" style={{ minWidth: 48, textAlign: 'center' }}>{serverGlobalTimeout} min</span>
              </div>
              <div className="set-hint-xs">{t('settings.globalTimeoutHint')}</div>
              {serverGlobalTimeout > 30 && (
                <div className="set-warning-callout">
                  <AlertTriangle size={12} className="text-warning flex-shrink-0" />
                  <span className="text-xs" style={{ color: 'var(--kr-warning-amber)', lineHeight: 1.4 }}>
                    {t('settings.globalTimeoutWarning')}
                  </span>
                </div>
              )}
            </div>

            <div className="mt-8">
              <div className="flex-row gap-4 mb-4">
                <span className="label" style={{ marginBottom: 0 }}>{t('settings.localGlobalTimeout')}</span>
              </div>
              <div className="flex-row gap-6">
                <input
                  type="range" min={1} max={240} step={1}
                  value={serverLocalGlobalTimeout}
                  aria-label={t('settings.localGlobalTimeout')}
                  onChange={async (e) => {
                    const v = Number(e.target.value);
                    const prev = serverLocalGlobalTimeout;
                    setServerLocalGlobalTimeout(v);
                    try { await configApi.setServerConfig({ local_agent_global_timeout_min: v }); }
                    catch (err) { setServerLocalGlobalTimeout(prev); toastActionFailed(err); }
                  }}
                  className="set-range"
                />
                <span className="text-base font-semibold text-accent" style={{ minWidth: 48, textAlign: 'center' }}>{serverLocalGlobalTimeout} min</span>
              </div>
              <div className="set-hint-xs">{t('settings.localGlobalTimeoutHint')}</div>
            </div>

            <div className="mt-8">
              <div className="flex-row gap-4 mb-4">
                <span className="label" style={{ marginBottom: 0 }}>{t('settings.stallTimeout')}</span>
              </div>
              <div className="flex-row gap-6">
                <input
                  type="range" min={1} max={120} step={1}
                  value={serverStallTimeout}
                  aria-label={t('settings.stallTimeout')}
                  onChange={async (e) => {
                    const v = Number(e.target.value);
                    const prev = serverStallTimeout;
                    setServerStallTimeout(v);
                    try { await configApi.setServerConfig({ agent_stall_timeout_min: v }); }
                    catch (err) { setServerStallTimeout(prev); toastActionFailed(err); }
                  }}
                  className="set-range"
                />
                <span className="text-base font-semibold text-accent" style={{ minWidth: 48, textAlign: 'center' }}>{serverStallTimeout} min</span>
              </div>
              <div className="set-hint-xs">{t('settings.stallTimeoutHint')}</div>
              {serverStallTimeout > serverGlobalTimeout && (
                <div className="set-warning-callout">
                  <AlertTriangle size={12} className="text-warning flex-shrink-0" />
                  <span className="text-xs" style={{ color: 'var(--kr-warning-amber)', lineHeight: 1.4 }}>
                    {t('settings.timeoutMismatchWarning')}
                  </span>
                </div>
              )}
              {serverStallTimeout > 10 && (
                <div className="set-warning-callout">
                  <AlertTriangle size={12} className="text-warning flex-shrink-0" />
                  <span className="text-xs" style={{ color: 'var(--kr-warning-amber)', lineHeight: 1.4 }}>
                    {t('settings.stallTimeoutWarning')}
                  </span>
                </div>
              )}
            </div>
          </div>
          {parts.agents}
        </div>
      </div>

      <SettingsListedSection
        id="settings-local-models"
        title={t('settings.sections.localModels')}
        description={t('config.modeLocalHint')}
      >
        {parts.localModels}
      </SettingsListedSection>
      <SettingsListedSection
        id="settings-media"
        title={t('settings.sections.media')}
        description={t('settings.sections.mediaHint')}
      >
        {parts.media}
      </SettingsListedSection>
      <div id="settings-compression" className="set-listed-section">{parts.compression}</div>
      <SettingsListedSection id="settings-catalogue" folded title={t('settings.sections.catalogue')}>
        {parts.catalogue}
      </SettingsListedSection>
      <SettingsListedSection id="settings-usage" folded title={t('settings.sections.usage')}>
        <UsageSection onNavigateDiscussion={onNavigateDiscussion} />
      </SettingsListedSection>
    </>
      )}
    />
    ),

    'settings-sourcing': <AntiHallucSection toast={toast} t={t} />,
    // KT-619 — who may publish an important card (KT-1923: under Security).
    credentials: <PublicationCredentialsSection toast={toast} t={t} />,
    'settings-continual-learning': <ContinualLearningSection toast={toast} t={t} />,

    'settings-capabilities': (
      // Capabilities shared by agents: MCPs, skills, profiles and directives.
      <div id="settings-capabilities" className="set-card set-capabilities-card">
        <div className="set-section set-capabilities-intro">
          <div className="flex-row gap-4 set-section-header-lg">
            <Zap size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.capabilities')}</span>
            <ContextHelp title={t('config.capabilityHelpTitle')}>
              <ul>
                <li>{t('config.capabilityHelpSkill')}</li>
                <li>{t('config.capabilityHelpProfile')}</li>
                <li>{t('config.capabilityHelpDirective')}</li>
              </ul>
              <p>{t('config.capabilityHelpOrigin')}</p>
              <p className="kr-context-help-agent-note">{t('config.capabilityHelpScope')}</p>
            </ContextHelp>
          </div>
          <p className="set-hint">{t('config.capabilitiesHint')}</p>
        </div>

        <div className="set-capabilities-group" data-kind="agent">
          <div className="set-capabilities-group-head">
            <div className="set-capabilities-group-icon"><Layers size={15} /></div>
            <div>
              <div className="set-capabilities-group-title">{t('config.agentSkillsGroup')}</div>
              <p className="set-capabilities-group-hint">{t('config.agentSkillsGroupHint')}</p>
            </div>
          </div>

          <div className="set-capability-filters">
            <div className="set-capability-filter-group" role="group" aria-label={t('config.capabilityOriginFilter')}>
              <span className="set-capability-filter-label">{t('config.capabilityOriginFilter')}</span>
              {(['all', 'kronn', 'personal', 'external'] as const).map(origin => (
                <button
                  key={origin}
                  type="button"
                  className="set-capability-filter-btn"
                  data-active={capabilityOriginFilter === origin}
                  onClick={() => setCapabilityOriginFilter(origin)}
                >
                  {t(`config.capabilityOrigin.${origin}`)}
                </button>
              ))}
            </div>
            <div className="set-capability-filter-group" role="group" aria-label={t('config.capabilityTypeFilter')}>
              <span className="set-capability-filter-label">{t('config.capabilityTypeFilter')}</span>
              {(['all', 'skill', 'profile', 'directive'] as const).map(type => (
                <button
                  key={type}
                  type="button"
                  className="set-capability-filter-btn"
                  data-active={capabilityTypeFilter === type}
                  onClick={() => setCapabilityTypeFilter(type)}
                >
                  {t(`config.capabilityType.${type}`)}
                </button>
              ))}
            </div>
          </div>

        {/* Skills accordion */}
        {(capabilityTypeFilter === 'all' || capabilityTypeFilter === 'skill') && (
        <div className="set-accordion-section" id="settings-skills">
          <button className="set-accordion-header" onClick={() => toggleAccordion('skills')} aria-expanded={configAccordion.has('skills')}>
            <ChevronRight size={12} className="set-accordion-chevron" data-expanded={configAccordion.has('skills')} />
            <Zap size={14} className="text-accent" />
            <span className="font-semibold text-base">{t('skills.title')}</span>
            <span className="set-accordion-count">{filteredSkills.length}</span>
          </button>
          {configAccordion.has('skills') && (
          <div className="set-accordion-body">
          <div className="set-section">

          <div className="flex-wrap mb-8" style={{ gap: 10 }}>
            {filteredSkills.length === 0 && (
              <div className="set-capability-empty">{t('config.capabilityFilterEmpty')}</div>
            )}
            {filteredSkills.map(skill => (
              <div
                key={skill.id}
                className="set-item-card"
                data-origin={skill.external ? 'external' : skill.is_builtin ? 'kronn' : 'personal'}
              >
                <div className="set-capability-card-head">
                  <div className="set-capability-card-title">
                    <span className="set-capability-card-symbol"><Zap size={13} /></span>
                    <span>{skill.name}</span>
                  </div>
                  <CapabilityOriginBadge
                    origin={skill.external ? 'external' : skill.is_builtin ? 'kronn' : 'personal'}
                    t={t}
                  />
                </div>
                <div className="set-capability-card-meta">
                  <span className="set-cat-badge" data-cat={skill.category}>
                    {t(`skills.${skill.category.toLowerCase()}`)}
                  </span>
                  <SkillVariablesBadge skill={skill} />
                  {skill.token_estimate > 0 && (
                    <span className="set-token-cost-badge" title={t('config.tokenCostHint')}>
                      ~{skill.token_estimate} tok
                    </span>
                  )}
                </div>
                {skill.description && (
                  <AttributedDescription
                    text={skill.description}
                    className="text-sm text-muted mb-3"
                  />
                )}
                {/* 0.7+ — "See more" expands the full SKILL.md body (the
                    procedures + rituals the agent actually loads). Mirror
                    of the Profile persona_prompt see-more so the user can
                    audit what each skill ships, including vendored ones. */}
                {skill.content && skill.content.trim().length > 100 && (
                  <div className="mb-3">
                    <div
                      className="text-xs text-muted"
                      style={{
                        lineHeight: 1.45,
                        whiteSpace: 'pre-wrap',
                        ...(expandedSkillId !== skill.id ? {
                          overflow: 'hidden',
                          display: '-webkit-box',
                          WebkitLineClamp: 2 as const,
                          WebkitBoxOrient: 'vertical' as const,
                        } : {
                          maxHeight: 360,
                          overflowY: 'auto' as const,
                          padding: '8px 10px',
                          background: 'var(--kr-bg-subtle)',
                          borderRadius: 6,
                          border: '1px solid var(--kr-border-faint)',
                          fontFamily: 'var(--kr-font-mono)',
                          fontSize: 11,
                        }),
                      }}
                    >
                      {skill.content}
                    </div>
                    <button
                      className="set-see-more-btn"
                      onClick={() => setExpandedSkillId(expandedSkillId === skill.id ? null : skill.id)}
                    >
                      {expandedSkillId === skill.id ? t('common.seeLess') : t('common.seeMore')}
                    </button>
                  </div>
                )}
                {/* 0.7+ — External skill attribution (vendored from third-party).
                    Mirror of the Caveman directive's "Source" link in the
                    directives section: makes the upstream project visible
                    even when the user doesn't read the description suffix. */}
                {skill.external && skill.source_url && (
                  <a
                    href={skill.source_url}
                    target="_blank"
                    rel="noreferrer"
                    className="text-xs"
                    style={{
                      display: 'inline-flex', alignItems: 'center', gap: 4,
                      color: 'var(--kr-accent)', textDecoration: 'none',
                      marginBottom: 12,
                    }}
                  >
                    <ExternalLink size={10} /> {t('skills.source')}
                  </a>
                )}
                {/* Auto-activation toggle — only relevant when the skill
                    declares `auto_triggers` in its YAML frontmatter.
                    Displayed as a compact switch-row so it doesn't
                    crowd the card. */}
                {skill.auto_triggers && (
                  <div className="flex-row gap-2 mb-3" style={{ alignItems: 'center' }}>
                    <button
                      type="button"
                      className="set-choice-btn"
                      style={{ padding: '2px 8px', fontSize: 'var(--kr-fs-xs)' }}
                      data-active={!disabledAutoSkills.has(skill.id)}
                      onClick={() => toggleAutoTrigger(skill.id)}
                      title={t('skills.autoTriggerHint')}
                    >
                      <Zap size={9} />
                      {disabledAutoSkills.has(skill.id)
                        ? t('skills.autoTriggerOff')
                        : t('skills.autoTriggerOn')}
                    </button>
                  </div>
                )}
                {!skill.is_builtin && (
                  <div className="flex-row gap-2">
                    <button
                      className="set-icon-btn"
                      style={{ padding: '2px 6px' }}
                      title={t('skills.editCustom')}
                      aria-label={t('skills.editCustom')}
                      onClick={() => {
                        // Strip the frontmatter before populating the textarea —
                        // the backend re-generates it from the form fields on save.
                        // Without stripping, each edit round would nest a new
                        // frontmatter block inside the content body.
                        const body = skill.content.replace(/^---\s*\n[\s\S]*?\n---\s*\n?/, '');
                        setEditingSkillId(skill.id);
                        setNewSkillName(skill.name);
                        setNewSkillDesc(skill.description);
                        setNewSkillIcon(skill.icon);
                        setNewSkillCategory(skill.category);
                        setNewSkillContent(body);
                        setShowCreateSkill(true);
                      }}
                    >
                      <Pencil size={10} />
                    </button>
                    <button
                      className="set-icon-btn text-error"
                      style={{ padding: '2px 6px', borderColor: 'rgba(var(--kr-error-rgb), 0.2)' }}
                      aria-label={t('common.delete')}
                      onClick={async () => {
                        if (!confirm(t('skills.deleteConfirm'))) return;
                        try {
                          await skillsApi.delete(skill.id);
                          setAvailableSkills(prev => prev.filter(s => s.id !== skill.id));
                          toast(t('skills.remove'), 'success');
                        } catch (err) { toastActionFailed(err); }
                      }}
                    >
                      <Trash2 size={10} />
                    </button>
                  </div>
                )}
              </div>
            ))}
          </div>

          {!showCreateSkill ? (
            <button
              className="set-action-btn"
              onClick={() => setShowCreateSkill(true)}
            >
              <Plus size={12} /> {t('skills.createCustom')}
            </button>
          ) : (
            <div className="set-create-form">
              <div className="set-grid-2">
                <div>
                  <label className="set-form-label">{t('skills.name')}</label>
                  <input className="set-input" value={newSkillName} onChange={e => setNewSkillName(e.target.value)} placeholder="My Skill" aria-label={t('skills.name')} />
                </div>
                <div>
                  <label className="set-form-label">{t('skills.category')}</label>
                  <select
                    className="set-input cursor-pointer"
                    value={newSkillCategory}
                    aria-label={t('skills.category')}
                    onChange={e => setNewSkillCategory(e.target.value as 'Language' | 'Domain' | 'Business')}
                  >
                    <option value="Language">{t('skills.language')}</option>
                    <option value="Business">{t('skills.business')}</option>
                    <option value="Domain">{t('skills.domain')}</option>
                  </select>
                </div>
              </div>
              <div className="mb-5">
                <label className="set-form-label">{t('skills.description')}</label>
                <input className="set-input" value={newSkillDesc} onChange={e => setNewSkillDesc(e.target.value)} placeholder={t('skills.descriptionPlaceholder')} aria-label={t('skills.description')} />
              </div>
              <div className="mb-5">
                <label className="set-form-label">{t('skills.icon')}</label>
                <input className="set-input" value={newSkillIcon} onChange={e => setNewSkillIcon(e.target.value)} placeholder="Star, Code, Shield..." aria-label={t('skills.icon')} />
              </div>
              <div className="mb-5">
                <label className="set-form-label">{t('skills.content')}</label>
                <textarea
                  className="set-textarea"
                  value={newSkillContent}
                  onChange={e => setNewSkillContent(e.target.value)}
                  placeholder="System prompt instructions for this skill..."
                  aria-label={t('skills.content')}
                />
              </div>
              <div className="flex-row gap-4">
                <button
                  className="set-action-btn"
                  style={{ opacity: newSkillName && newSkillContent ? 1 : 0.4 }}
                  disabled={!newSkillName || !newSkillContent}
                  onClick={async () => {
                    try {
                      const payload = {
                        name: newSkillName,
                        description: newSkillDesc,
                        icon: newSkillIcon,
                        category: newSkillCategory,
                        content: newSkillContent,
                      };
                      if (editingSkillId) {
                        // Backend update = delete + recreate. ID may shift if
                        // name slug changed — replace in-place by filtering
                        // out the old ID before appending the new record.
                        const updated = await skillsApi.update(editingSkillId, payload);
                        setAvailableSkills(prev => [
                          ...prev.filter(s => s.id !== editingSkillId),
                          updated,
                        ]);
                        toast(t('skills.saveChanges'), 'success');
                      } else {
                        const created = await skillsApi.create(payload);
                        setAvailableSkills(prev => [...prev, created]);
                        toast(t('skills.add'), 'success');
                      }
                      setShowCreateSkill(false);
                      setEditingSkillId(null);
                      setNewSkillName(''); setNewSkillDesc(''); setNewSkillIcon('Star'); setNewSkillContent('');
                    } catch (err) { toastActionFailed(err); }
                  }}
                >
                  <Check size={12} /> {editingSkillId ? t('skills.saveChanges') : t('skills.add')}
                </button>
                <button
                  className="set-icon-btn"
                  aria-label={t('common.cancel')}
                  onClick={() => {
                    setShowCreateSkill(false);
                    setEditingSkillId(null);
                    setNewSkillName(''); setNewSkillDesc(''); setNewSkillIcon('Star'); setNewSkillContent('');
                  }}
                >
                  <X size={12} />
                </button>
              </div>
            </div>
          )}

          </div>
          </div>
          )}
        </div>
        )}

        {/* Profiles accordion */}
        {(capabilityTypeFilter === 'all' || capabilityTypeFilter === 'profile') && (
        <div className="set-accordion-section" id="settings-profiles">
          <button className="set-accordion-header" onClick={() => toggleAccordion('profiles')} aria-expanded={configAccordion.has('profiles')}>
            <ChevronRight size={12} className="set-accordion-chevron" data-expanded={configAccordion.has('profiles')} />
            <Layers size={14} style={{ color: 'var(--kr-purple)' }} />
            <span className="font-semibold text-base">{t('profiles.title')}</span>
          </button>
          {configAccordion.has('profiles') && (
            <div className="set-accordion-body">
              <ProfilesSection originFilter={capabilityOriginFilter} toast={toast} t={t} />
            </div>
          )}
        </div>
        )}

        {/* Directives accordion */}
        {(capabilityTypeFilter === 'all' || capabilityTypeFilter === 'directive') && (
        <div className="set-accordion-section" id="settings-directives">
          <button className="set-accordion-header" onClick={() => toggleAccordion('directives')} aria-expanded={configAccordion.has('directives')}>
            <ChevronRight size={12} className="set-accordion-chevron" data-expanded={configAccordion.has('directives')} />
            <FileText size={14} style={{ color: 'var(--kr-warning-amber)' }} />
            <span className="font-semibold text-base">{t('directives.title')}</span>
            <span className="set-accordion-count">{filteredDirectives.length}</span>
          </button>
          {configAccordion.has('directives') && (
          <div className="set-accordion-body">
          <div className="set-section">
          <div className="flex-wrap mb-8" style={{ gap: 10 }}>
            {filteredDirectives.length === 0 && (
              <div className="set-capability-empty">{t('config.capabilityFilterEmpty')}</div>
            )}
            {filteredDirectives.map(directive => (
              <div
                key={directive.id}
                className="set-item-card"
                data-origin={directive.source_url ? 'external' : directive.is_builtin ? 'kronn' : 'personal'}
              >
                <div className="set-capability-card-head">
                  <div className="set-capability-card-title">
                    <span className="set-capability-card-symbol">{directive.icon}</span>
                    <span>{directive.name}</span>
                  </div>
                  <CapabilityOriginBadge
                    origin={directive.source_url ? 'external' : directive.is_builtin ? 'kronn' : 'personal'}
                    t={t}
                  />
                </div>
                <div className="set-capability-card-meta">
                  <span className="set-cat-badge" data-cat={directive.category}>
                    {t(`directives.${directive.category.toLowerCase()}`)}
                  </span>
                  {directive.token_estimate > 0 && (
                    <span className="set-token-cost-badge" title={t('config.tokenCostHint')}>
                      ~{directive.token_estimate} tok
                    </span>
                  )}
                </div>
                {directive.description && (
                  <AttributedDescription
                    text={directive.description}
                    className="text-sm text-muted mb-2"
                  />
                )}
                {/* See-more for the directive body (the actual prompt content). */}
                {directive.content && directive.content.trim().length > 100 && (
                  <div className="mb-2">
                    <div
                      className="text-xs text-muted"
                      style={{
                        lineHeight: 1.45,
                        whiteSpace: 'pre-wrap',
                        ...(expandedDirectiveId !== directive.id ? {
                          overflow: 'hidden',
                          display: '-webkit-box',
                          WebkitLineClamp: 2 as const,
                          WebkitBoxOrient: 'vertical' as const,
                        } : {
                          maxHeight: 360,
                          overflowY: 'auto' as const,
                          padding: '8px 10px',
                          background: 'var(--kr-bg-subtle)',
                          borderRadius: 6,
                          border: '1px solid var(--kr-border-faint)',
                          fontFamily: 'var(--kr-font-mono)',
                          fontSize: 11,
                        }),
                      }}
                    >
                      {directive.content}
                    </div>
                    <button
                      className="set-see-more-btn"
                      onClick={() => setExpandedDirectiveId(expandedDirectiveId === directive.id ? null : directive.id)}
                    >
                      {expandedDirectiveId === directive.id ? t('common.seeLess') : t('common.seeMore')}
                    </button>
                  </div>
                )}
                {directive.source_url && (
                  <a
                    href={directive.source_url}
                    target="_blank"
                    rel="noreferrer"
                    className="text-xs"
                    style={{
                      display: 'inline-flex', alignItems: 'center', gap: 4,
                      color: 'var(--kr-accent)', textDecoration: 'none',
                      marginBottom: 8,
                    }}
                  >
                    <ExternalLink size={10} /> {t('directives.source')}
                  </a>
                )}
                {(directive.conflicts ?? []).length > 0 && (
                  <div className="text-2xs mb-2" style={{ color: 'var(--kr-error)' }}>
                    ⚠ {t('directives.conflicts')}: {(directive.conflicts ?? []).join(', ')}
                  </div>
                )}
                {!directive.is_builtin && (
                  <button
                    className="set-icon-btn text-error"
                    style={{ padding: '2px 6px', borderColor: 'rgba(var(--kr-error-rgb), 0.2)' }}
                    aria-label={t('common.delete')}
                    onClick={async () => {
                      if (!confirm(t('directives.deleteConfirm'))) return;
                      try {
                        await directivesApi.delete(directive.id);
                        setAvailableDirectives(prev => prev.filter(d => d.id !== directive.id));
                        toast(t('directives.remove'), 'success');
                      } catch (err) { toastActionFailed(err); }
                    }}
                  >
                    <Trash2 size={10} />
                  </button>
                )}
              </div>
            ))}
          </div>

          {/* Create custom directive form */}
          {!showCreateDirective ? (
            <button
              className="set-action-btn"
              onClick={() => setShowCreateDirective(true)}
            >
              <Plus size={12} /> {t('directives.createCustom')}
            </button>
          ) : (
            <div className="set-create-form">
              <div className="set-grid-2">
                <div>
                  <label className="set-form-label">{t('directives.name')}</label>
                  <input className="set-input" value={newDirectiveName} onChange={e => setNewDirectiveName(e.target.value)} placeholder="My Directive" aria-label={t('directives.name')} />
                </div>
                <div>
                  <label className="set-form-label">{t('directives.category')}</label>
                  <select
                    className="set-input cursor-pointer"
                    value={newDirectiveCategory}
                    aria-label={t('directives.category')}
                    onChange={e => setNewDirectiveCategory(e.target.value as 'Output' | 'Language')}
                  >
                    <option value="Output">{t('directives.output')}</option>
                    <option value="Language">{t('directives.language')}</option>
                  </select>
                </div>
              </div>
              <div className="mb-5">
                <label className="set-form-label">{t('directives.description')}</label>
                <input className="set-input" value={newDirectiveDesc} onChange={e => setNewDirectiveDesc(e.target.value)} placeholder={t('directives.descriptionPlaceholder')} aria-label={t('directives.description')} />
              </div>
              <div className="set-grid-2">
                <div>
                  <label className="set-form-label">{t('directives.icon')}</label>
                  <input className="set-input" value={newDirectiveIcon} onChange={e => setNewDirectiveIcon(e.target.value)} placeholder="📋, 🔇, 📊..." aria-label={t('directives.icon')} />
                </div>
                <div>
                  <label className="set-form-label">{t('directives.conflicts')}</label>
                  <input className="set-input" value={newDirectiveConflicts} onChange={e => setNewDirectiveConflicts(e.target.value)} placeholder="token-saver, verbose..." aria-label={t('directives.conflicts')} />
                </div>
              </div>
              <div className="mb-5">
                <label className="set-form-label">{t('directives.content')}</label>
                <textarea
                  className="set-textarea"
                  value={newDirectiveContent}
                  onChange={e => setNewDirectiveContent(e.target.value)}
                  placeholder="Instructions for agent output behavior..."
                  aria-label={t('directives.content')}
                />
              </div>
              <div className="flex-row gap-4">
                <button
                  className="set-action-btn"
                  style={{ opacity: newDirectiveName && newDirectiveContent ? 1 : 0.4 }}
                  disabled={!newDirectiveName || !newDirectiveContent}
                  onClick={async () => {
                    try {
                      const conflicts = newDirectiveConflicts.split(',').map(s => s.trim()).filter(Boolean);
                      const created = await directivesApi.create({
                        name: newDirectiveName,
                        description: newDirectiveDesc,
                        icon: newDirectiveIcon,
                        category: newDirectiveCategory,
                        content: newDirectiveContent,
                        conflicts: conflicts.length > 0 ? conflicts : undefined,
                      });
                      setAvailableDirectives(prev => [...prev, created]);
                      setShowCreateDirective(false);
                      setNewDirectiveName(''); setNewDirectiveIcon('📋'); setNewDirectiveContent(''); setNewDirectiveConflicts('');
                      toast(t('directives.add'), 'success');
                    } catch (err) { toastActionFailed(err); }
                  }}
                >
                  <Check size={12} /> {t('directives.createCustom')}
                </button>
                <button
                  className="set-icon-btn"
                  aria-label={t('common.cancel')}
                  onClick={() => { setShowCreateDirective(false); setNewDirectiveName(''); setNewDirectiveIcon('📋'); setNewDirectiveContent(''); setNewDirectiveConflicts(''); }}
                >
                  <X size={12} />
                </button>
              </div>
            </div>
          )}
          </div>
          </div>
          )}
        </div>
        )}

        </div>

        <div className="set-capabilities-group" data-kind="mcp">
          <div className="set-capabilities-group-head">
            <div className="set-capabilities-group-icon"><Server size={15} /></div>
            <div>
              <div className="set-capabilities-group-title">{t('config.mcpGroup')}</div>
              <p className="set-capabilities-group-hint">{t('config.mcpGroupHint')}</p>
            </div>
          </div>

          {/* Host MCP discovery accordion (Phase 1: read-only scan of CLI home configs) */}
          {/* Note: per-config `host_sync` edition lives ONLY in the McpPage drawer
              ("Portée CLI locale" section). Single-source-of-edit principle —
              no duplicate radio in Config to avoid "which one wins?" confusion. */}
          <div className="set-accordion-section" id="settings-host-mcps">
            <button className="set-accordion-header" onClick={() => toggleAccordion('host-mcps')} aria-expanded={configAccordion.has('host-mcps')}>
              <ChevronRight size={12} className="set-accordion-chevron" data-expanded={configAccordion.has('host-mcps')} />
              <Server size={14} className="text-accent" />
              <span className="font-semibold text-base">{t('config.externalMcps')}</span>
            </button>
            {configAccordion.has('host-mcps') && (
              <div className="set-accordion-body">
                <HostDiscoverySection t={t} />
              </div>
            )}
          </div>
        </div>

      </div>
    ),

    'settings-appearance': (
      // Interface preferences: appearance + UI/output languages.
      <div id="settings-appearance" className="set-card set-preferences-card">
        <div className="set-section">
          <div className="flex-row gap-4 set-section-header-lg">
            <Settings2 size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.preferences')}</span>
          </div>
          <p className="set-hint">{t('config.preferencesHint')}</p>

          <div className="set-preferences-stack">
            <section className="set-preferences-panel" data-kind="appearance">
              <div className="set-preferences-panel-head">
                <div className="set-preferences-panel-icon"><Sun size={16} /></div>
                <div>
                  <h3>{t('config.appearance')}</h3>
                  <p>{t('config.appearanceHint')}</p>
                  {/* KT-1878 — the tokens behind the look, in the current theme;
                      KT-1987 — on their own sub-page, loaded on its first visit. */}
                  <AppLink
                    to={designSystemPath()}
                    className="set-design-system-link"
                    data-testid="design-system-link"
                    onNavigate={onOpenDesignSystem}
                  >
                    <Palette size={13} aria-hidden="true" />
                    {t('designSystem.link')}
                  </AppLink>
                </div>
              </div>
              <div className="set-preferences-controls-grid">
                <div className="set-preferences-control">
                  <div className="set-preferences-control-title">
                    <Sun size={13} />
                    <strong>{t('config.themeLabel')}</strong>
                  </div>
                  <p>{t('config.themeHint')}</p>
                  <div className="set-preferences-choices">
                    {(() => {
                      const base: { mode: ThemeMode; label: string; icon: React.ReactNode }[] = [
                        { mode: 'system', label: t('config.themeSystem'), icon: <Monitor size={14} /> },
                        { mode: 'light', label: t('config.themeLight'), icon: <Sun size={14} /> },
                        { mode: 'dark', label: t('config.themeDark'), icon: <Moon size={14} /> },
                      ];
                      const secretMeta: Record<string, { label: string; icon: React.ReactNode }> = {
                        arcade: { label: t('config.themeArcade'), icon: <Gamepad2 size={14} /> },
                        matrix: { label: t('config.themeMatrix'), icon: <Terminal size={14} /> },
                        sakura: { label: t('config.themeSakura'), icon: <Heart size={14} /> },
                        gotham: { label: t('config.themeGotham'), icon: <span style={{ fontSize: 14, lineHeight: 1 }}>🦇</span> },
                        euronews: { label: t('config.themeEuronews'), icon: <Globe size={14} /> },
                      };
                      const secret = unlockedThemes
                        .filter(m => secretMeta[m])
                        .map(m => ({ mode: m, ...secretMeta[m] }));
                      return [...base, ...secret].map(opt => (
                        <button
                          key={opt.mode}
                          className="set-choice-btn"
                          data-active={theme === opt.mode}
                          onClick={() => setTheme(opt.mode)}
                        >
                          {opt.icon} {opt.label}
                        </button>
                      ));
                    })()}
                  </div>
                </div>

                <div className="set-preferences-control">
                  <div className="set-preferences-control-title">
                    <Maximize2 size={13} />
                    <strong>{t('config.layoutDensity')}</strong>
                  </div>
                  <p>{t('config.layoutDensityHint')}</p>
                  <div className="set-preferences-choices">
                    {([
                      { mode: 'small' as const, label: t('config.densitySmall'), icon: <Minimize2 size={14} /> },
                      { mode: 'medium' as const, label: t('config.densityMedium'), icon: <Maximize2 size={14} /> },
                      { mode: 'large' as const, label: t('config.densityLarge'), icon: <Maximize size={14} /> },
                    ]).map(opt => (
                      <button
                        key={opt.mode}
                        className="set-choice-btn"
                        data-active={density === opt.mode}
                        onClick={() => setDensity(opt.mode)}
                        data-testid={`density-${opt.mode}`}
                      >
                        {opt.icon} {opt.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            </section>

            <section id="settings-languages" className="set-preferences-panel" data-kind="languages">
              <div className="set-preferences-panel-head">
                <div className="set-preferences-panel-icon"><Globe size={16} /></div>
                <div>
                  <h3>{t('config.languages')}</h3>
                  <p>{t('config.languagesHint')}</p>
                </div>
              </div>
              <div className="set-preferences-controls-grid">
                <div className="set-preferences-control">
                  <div className="set-preferences-control-title">
                    <Monitor size={13} />
                    <strong>{t('config.uiLanguage')}</strong>
                  </div>
                  <p>{t('config.uiLanguageHint')}</p>
                  <div className="set-preferences-choices">
                    {UI_LOCALES.map(l => (
                      <button
                        key={l.code}
                        className="set-choice-btn"
                        data-active={locale === l.code}
                        onClick={() => setLocale(l.code)}
                      >
                        {l.flag} {l.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="set-preferences-control">
                  <div className="set-preferences-control-title">
                    <MessageSquare size={13} />
                    <strong>{t('config.outputLanguage')}</strong>
                    <ContextHelp title={t('config.outputLanguageInfoTitle')} align="end">
                      <p>{t('config.outputLanguageInfoNewDiscussions')}</p>
                      <p>{t('config.outputLanguageInfoCli')}</p>
                    </ContextHelp>
                  </div>
                  <p>{t('config.outputLanguageHint')}</p>
                  <div className="set-preferences-choices">
                    {LANGUAGES.map(l => (
                      <button
                        key={l.code}
                        className="set-choice-btn"
                        data-active={(configLanguage ?? 'fr') === l.code}
                        onClick={async () => {
                          try { await configApi.saveLanguage(l.code); refetchLanguage(); }
                          catch { console.warn('Failed to save language'); }
                        }}
                      >
                        {l.flag} {l.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            </section>

            {secretRevealed && (
              <section className="set-preferences-panel" data-kind="secret">
                <div className="set-preferences-panel-head">
                  <div className="set-preferences-panel-icon"><Key size={16} /></div>
                  <div>
                    <h3>{t('config.secretSectionLabel')}</h3>
                    <p>{t('config.secretSectionHint')}</p>
                  </div>
                </div>
                <div className="set-preferences-secret-control">
                  <input
                    type="password"
                    className="input"
                    placeholder={t('config.secretPlaceholder')}
                    aria-label={t('config.secretLabel')}
                    value={secretCode}
                    onChange={e => setSecretCode(e.target.value)}
                    onKeyDown={e => { if (e.key === 'Enter') handleUnlockSubmit(); }}
                    disabled={secretSubmitting}
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <button
                    type="button"
                    className="set-choice-btn"
                    onClick={handleUnlockSubmit}
                    disabled={secretSubmitting || !secretCode.trim()}
                  >
                    {t('config.secretSubmit')}
                  </button>
                </div>
              </section>
            )}
          </div>
        </div>
      </div>
    ),

    'settings-voice': (
      // Voice (STT model selection)
      <div id="settings-voice" className="set-card">
        <div className="set-section">
          <div className="flex-row gap-6 set-section-header-lg">
            <Mic size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('settings.voice')}</span>
          </div>

          <div className="mb-8">
            <div className="flex-row gap-4 mb-4">
              <Mic size={12} className="text-muted" />
              <span className="label">{t('settings.sttLabel')}</span>
            </div>
            <p className="set-hint-sm">
              {t('settings.sttDesc')}
            </p>
            <div className="flex-col gap-3">
              {STT_MODELS.map(m => {
                const active = getSttModelId() === m.id;
                return (
                  <button
                    key={m.id}
                    onClick={() => { setSttModelId(m.id); /* force re-render */ setForceRender(x => x + 1); }}
                    className="set-radio-option"
                    data-active={active}
                  >
                    <div className="set-radio-dot" data-active={active} />
                    <div className="flex-1">
                      <div className={`text-md font-semibold ${active ? 'text-primary' : 'text-secondary'}`}>
                        {m.label}
                        <span className="text-xs font-normal text-muted" style={{ marginLeft: 8 }}>{m.size}</span>
                      </div>
                      <div className="text-sm text-faint mt-2">{m.description}</div>
                    </div>
                    {active && <Check size={14} className="text-accent flex-shrink-0" />}
                  </button>
                );
              })}
            </div>
          </div>

          <div>
            <div className="flex-row gap-4 mb-4">
              <Volume2 size={12} className="text-muted" />
              <span className="label">{t('settings.ttsLabel')}</span>
            </div>
            <p className="set-hint">
              {t('settings.ttsDesc')}
            </p>
            {Object.entries(TTS_VOICES).map(([lang, lv]) => (
              <div key={lang} className="mb-6">
                <div className="set-tts-lang-title">
                  {lv.label}
                </div>
                <div className="flex-wrap gap-3">
                  {lv.voices.map(v => {
                    const active = getTtsVoiceId(lang) === v.id;
                    return (
                      <button
                        key={v.id}
                        onClick={() => { setTtsVoiceId(lang, v.id); setForceRender(x => x + 1); }}
                        className="set-voice-btn"
                        data-active={active}
                      >
                        <span className="set-gender-badge" data-gender={v.gender}>
                          {v.gender === 'F' ? 'F' : 'M'}
                        </span>
                        {v.label}
                        {active && <Check size={12} className="text-accent" />}
                      </button>
                    );
                  })}
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>
    ),

    // Artifacts: sites Live Pages may embed content from
    [EXTERNAL_CONTENT_SECTION_ID]: <ExternalContentSection prefill={embedOriginPrefill} toast={toast} />,

    'settings-scan': (
      // Scan (depth + paths + ignore)
      <div id="settings-scan" className="set-card">
        <div className="set-section">
          <div className="flex-row gap-4 set-section-header-lg">
            <FolderSearch size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.scanPaths')}</span>
            <span className="text-sm text-dim" style={{ marginLeft: 'auto' }}>
              {scanPaths.length} {scanPaths.length > 1 ? t('config.pathsPlural') : t('config.path')}
            </span>
          </div>

          {/* Scan Depth */}
          <div className="mb-8">
            <div className="flex-row gap-4 mb-3">
              <Layers size={12} className="text-muted" />
              <span className="label">{t('config.scanDepth')}</span>
              <span className="text-base font-semibold text-accent" style={{ minWidth: 24, textAlign: 'center', marginLeft: 'auto' }}>
                {scanDepth}
              </span>
            </div>
            <p className="text-sm text-faint mb-4">
              {t('config.scanDepthHint')}
            </p>
            <div className="flex-row gap-6">
              <span className="text-sm text-dim">2</span>
              <input
                type="range"
                min={2}
                max={10}
                value={scanDepth}
                aria-label={t('config.scanDepth')}
                onChange={async (e) => {
                  const v = Number(e.target.value);
                  const prev = scanDepth;
                  setScanDepth(v);
                  try { await configApi.setScanDepth(v); }
                  catch (err) { setScanDepth(prev); toastActionFailed(err); }
                }}
                className="set-range"
              />
              <span className="text-sm text-dim">10</span>
            </div>
          </div>

          {/* Scan Paths */}
          <div className="mb-8 set-inner-divider">
            <div className="flex-row gap-4 mb-3">
              <FolderSearch size={12} className="text-muted" />
              <span className="label">{t('config.scanPaths')}</span>
            </div>
            <p className="text-sm text-faint mb-4">
              {t('config.scanPathsHint')}
            </p>
            {scanPaths.map((p, i) => (
              <div key={i} className="flex-row gap-4 py-2">
                <code className="set-code text-sm flex-1 truncate">{p}</code>
                <button
                  className="set-icon-btn"
                  style={{ padding: '2px 4px' }}
                  aria-label={t('common.delete')}
                  onClick={async () => {
                    const updated = scanPaths.filter((_, j) => j !== i);
                    setScanPaths(updated);
                    try { await configApi.setScanPaths(updated); } catch (err) { setScanPaths(cur => (cur === updated ? scanPaths : cur)); toastActionFailed(err); }
                  }}
                >
                  <Trash2 size={10} className="text-error" style={{ opacity: 0.5 }} />
                </button>
              </div>
            ))}
            <div className="flex-row gap-3 mt-4">
              <input
                type="text"
                className="set-input set-input-sm flex-1"
                placeholder={t('config.scanPathPlaceholder')}
                aria-label={t('config.scanPathPlaceholder')}
                value={newScanPath}
                onChange={e => setNewScanPath(e.target.value)}
                onKeyDown={async (e) => {
                  if (e.key === 'Enter' && newScanPath.trim()) {
                    if (scanPaths.includes(newScanPath.trim())) return;
                    const updated = [...scanPaths, newScanPath.trim()];
                    setScanPaths(updated);
                    setNewScanPath('');
                    try { await configApi.setScanPaths(updated); } catch (err) { setScanPaths(cur => (cur === updated ? scanPaths : cur)); toastActionFailed(err); }
                  }
                }}
              />
              <button
                className="set-icon-btn text-accent"
                style={{ padding: '4px 8px' }}
                aria-label={t('common.add')}
                onClick={async () => {
                  if (!newScanPath.trim()) return;
                  if (scanPaths.includes(newScanPath.trim())) return;
                  const updated = [...scanPaths, newScanPath.trim()];
                  setScanPaths(updated);
                  setNewScanPath('');
                  try { await configApi.setScanPaths(updated); } catch (err) { setScanPaths(cur => (cur === updated ? scanPaths : cur)); toastActionFailed(err); }
                }}
              >
                <Plus size={12} />
              </button>
            </div>
          </div>

          {/* Default AI doc folder (KT-263) */}
          <DefaultDocsDirSetting t={t} />

          {/* Scan Ignore */}
          <div className="set-inner-divider">
            <div className="flex-row gap-4 mb-3">
              <Filter size={12} className="text-muted" />
              <span className="label">{t('config.scanIgnore')}</span>
              <span className="text-sm text-dim" style={{ marginLeft: 'auto' }}>
                {scanIgnore.length} {scanIgnore.length > 1 ? t('config.patternsPlural') : t('config.pattern')}
              </span>
            </div>
            <p className="text-sm text-faint mb-4">
              {t('config.scanIgnoreHint')}
            </p>
            <div className="flex-wrap gap-3 mb-4">
              {scanIgnore.map((p, i) => (
                <div key={i} className="set-ignore-chip">
                  <span className="text-secondary">{p}</span>
                  <button
                    className="set-ignore-chip-x"
                    aria-label={t('common.delete')}
                    onClick={async () => {
                      const updated = scanIgnore.filter((_, j) => j !== i);
                      setScanIgnore(updated);
                      try { await configApi.setScanIgnore(updated); } catch (err) { setScanIgnore(cur => (cur === updated ? scanIgnore : cur)); toastActionFailed(err); }
                    }}
                  >
                    <X size={9} className="text-error" style={{ opacity: 0.5 }} />
                  </button>
                </div>
              ))}
            </div>
            <div className="flex-row gap-3">
              <input
                type="text"
                className="set-input set-input-sm flex-1"
                placeholder={t('config.scanIgnorePlaceholder')}
                aria-label={t('config.scanIgnorePlaceholder')}
                value={newIgnorePattern}
                onChange={e => setNewIgnorePattern(e.target.value)}
                onKeyDown={async (e) => {
                  if (e.key === 'Enter' && newIgnorePattern.trim()) {
                    const updated = [...scanIgnore, newIgnorePattern.trim()];
                    setScanIgnore(updated);
                    setNewIgnorePattern('');
                    try { await configApi.setScanIgnore(updated); } catch (err) { setScanIgnore(cur => (cur === updated ? scanIgnore : cur)); toastActionFailed(err); }
                  }
                }}
              />
              <button
                className="set-icon-btn text-accent"
                style={{ padding: '4px 8px' }}
                aria-label={t('common.add')}
                onClick={async () => {
                  if (!newIgnorePattern.trim()) return;
                  const updated = [...scanIgnore, newIgnorePattern.trim()];
                  setScanIgnore(updated);
                  setNewIgnorePattern('');
                  try { await configApi.setScanIgnore(updated); } catch (err) { setScanIgnore(cur => (cur === updated ? scanIgnore : cur)); toastActionFailed(err); }
                }}
              >
                <Plus size={12} />
              </button>
            </div>
          </div>
        </div>
      </div>
    ),

    // Workers (KT-1345): the default review-round limit
    'settings-workers': <WorkersSection t={t} />,

    'settings-user-context': (
      // User context — cross-project markdown notes injected into every agent.
      // Lives in ~/.kronn/user-context/ on disk; this editor is the
      // terminal-free entry point for operators to manage them.
      <div id="settings-user-context" className="set-card">
        <div className="set-section">
          <UserContextEditor />
        </div>
      </div>
    ),

    // P2 — recovery passphrase for the MCP-secrets encryption key.
    'settings-recovery': <RecoverySection toast={toast} t={t} />,
    'settings-authenticator': <TrustProofSection toast={toast} />,
    'settings-trust': <TrustSection toast={toast} />,

    'settings-server': (
      <div id="settings-server" className="set-card">
        <div className="set-section">
          <div className="flex-row gap-4 set-section-header-lg">
            <Server size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.server')}</span>
          </div>

          {/* Network access token */}
          <div className="mb-8" data-testid="settings-auth-token">
            <div className="flex-row gap-3 mb-3">
              <Shield size={12} className="text-tertiary" />
              <span className="label" style={{ marginBottom: 0 }}>{t('config.authToken')}</span>
              {tokenSet !== null && (
                <span className="set-auth-badge" data-on={tokenSet ? 'true' : exposure?.exposed ? 'false' : 'idle'} data-testid="settings-auth-badge">
                  {tokenSet ? t('config.authEnabled') : t('config.authDisabled')}
                </span>
              )}
            </div>
            {tokenSet === true && (
              <>
                {authToken ? (
                  <div className="flex-row gap-3">
                    <code className="set-code flex-1 text-xs truncate">
                      {authVisible ? authToken : '••••••••••••••••••••'}
                    </code>
                    <button className="set-icon-btn" aria-label={authVisible ? 'Hide token' : 'Show token'} onClick={() => setAuthVisible(!authVisible)}>
                      {authVisible ? <EyeOff size={11} /> : <Eye size={11} />}
                    </button>
                    <button className="set-icon-btn" aria-label={t('disc.copy')} onClick={() => { navigator.clipboard.writeText(authToken); toast(t('config.authCopied'), 'success'); }}>
                      <Copy size={11} />
                    </button>
                    <button className="set-icon-btn" aria-label={t('config.regenerate')} onClick={() => void replaceToken()} data-testid="settings-auth-replace">
                      <RefreshCw size={11} />
                    </button>
                  </div>
                ) : (
                  <button type="button" className="btn btn-ghost" onClick={() => void replaceToken()} data-testid="settings-auth-replace">
                    <RefreshCw size={12} /> {t('config.regenerate')}
                  </button>
                )}
                <div className="set-hint-xs">
                  {t('config.authHint')}
                </div>
              </>
            )}
            {tokenSet === false && (
              <div>
                <button type="button" className="btn btn-ghost" onClick={async () => {
                  try {
                    const newToken = await configApi.regenerateAuthToken();
                    adoptToken(newToken);
                    setAuthVisible(true);
                    void navigator.clipboard?.writeText(newToken).catch(() => undefined);
                    toast(t('config.authActivated'), 'success');
                  } catch (error) { if (!cancelledConfirmation(error)) toast(t('config.authRegenError'), 'error'); }
                }} data-testid="settings-auth-create">
                  <Shield size={12} /> {t('config.authActivate')}
                </button>
                <div className="set-hint-xs">
                  {t('config.authDisabledHint')}
                </div>
              </div>
            )}
          </div>

          {/* Domain */}
          <div className="mb-8">
            <div className="flex-row gap-3 mb-3">
              <Globe size={12} className="text-tertiary" />
              <span className="label" style={{ marginBottom: 0 }}>{t('config.domain')}</span>
            </div>
            <div className="flex-row gap-3">
              <input
                className="set-domain-input"
                value={serverDomain}
                onChange={e => setServerDomain(e.target.value)}
                placeholder="kronn.local"
                aria-label={t('config.domain')}
              />
              <button className="set-icon-btn" aria-label={t('config.domainSave')} onClick={async () => {
                try {
                  await configApi.setServerConfig({ domain: serverDomain });
                  toast(t('config.domainSaved'), 'success');
                } catch { toast(t('config.domainError'), 'error'); }
              }}>
                <Save size={11} />
              </button>
            </div>
            <div className="set-hint-xs">
              {t('config.domainHint')}
            </div>
          </div>

          <TimezoneSetting toast={toast} t={t} />

        </div>
      </div>
    ),

    'settings-debug': (
      // Debug — its own card so it's easy to find when diagnosing cross-platform
      // issues. Toggling the switch persists `debug_mode` in config.toml
      // (takes effect at next backend restart). The live viewer reads the
      // in-memory ringbuffer fed by every `tracing` event — no file on disk.
      <DebugSection
        serverDebugMode={serverDebugMode}
        setServerDebugMode={setServerDebugMode}
        debugModeNeedsRestart={debugModeNeedsRestart}
        setDebugModeNeedsRestart={setDebugModeNeedsRestart}
        discussionNotesEnabled={discussionNotesEnabled}
        setDiscussionNotesEnabled={setDiscussionNotesEnabled}
        toast={toast}
        t={t}
      />
    ),

    // 0.8.6 — API audit log panel (filters + table + drawer). Only once at
    // least one API plugin has a config (computed upstream in Dashboard from
    // mcpOverview); KT-1923: folded until opened.
    'settings-api-audit': hasConfiguredApi ? (
      <SettingsListedSection id="settings-api-audit" folded title={t('apiCallLogs.title')}>
        <ApiCallLogsPage />
      </SettingsListedSection>
    ) : null,

    // KT-1438 — what a task worktree is seeded with besides the tracked files
    'settings-worktrees': <WorktreesSection toast={toast} t={t} />,

    // KT-1318 — what Kronn keeps on the disk, and its purge
    'settings-disk': <DiskSection toast={toast} t={t} />,

    'settings-database': (
      <div id="settings-database" className="set-card">
        <div className="set-section">
          <div className="flex-row gap-4 set-section-header-lg">
            <HardDrive size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.database')}</span>
            {dbInfo && (
              <span className="text-sm text-dim" style={{ marginLeft: 'auto' }}>
                {dbInfo.size_bytes < 1024 * 1024
                  ? `${(dbInfo.size_bytes / 1024).toFixed(1)} Ko`
                  : `${(dbInfo.size_bytes / (1024 * 1024)).toFixed(1)} Mo`}
              </span>
            )}
          </div>

          {dbInfo && (
            <div className="flex-wrap gap-8 mb-8">
              {[
                { label: t('config.dbProjects'), value: dbInfo.project_count },
                { label: t('config.dbDiscussions'), value: dbInfo.discussion_count },
                { label: t('config.dbMessages'), value: dbInfo.message_count },
                { label: t('config.dbMcps'), value: dbInfo.mcp_count },
                { label: t('config.dbWorkflows'), value: dbInfo.workflow_count },
                { label: t('config.dbSkills'), value: dbInfo.custom_skill_count },
                { label: t('config.dbProfiles'), value: dbInfo.custom_profile_count },
                { label: t('config.dbDirectives'), value: dbInfo.custom_directive_count },
              ].filter(({ value }) => value > 0).map(({ label, value }) => (
                <div key={label} className="set-db-stat">
                  <div className="set-db-stat-value">{value}</div>
                  <div className="set-db-stat-label">{label}</div>
                </div>
              ))}
            </div>
          )}

          {runPayloadRetentionDays !== null && (
            <RunRetentionBanner retentionDays={runPayloadRetentionDays} onOpenSetting={focusRetentionSetting} />
          )}

          <DbUsageChart />

          <label className="set-db-retention">
            <span className="set-form-label">{t('config.executionVariableRetention')}</span>
            <select
              className="set-input set-input-sm cursor-pointer"
              value={executionVariableRetentionDays}
              aria-label={t('config.executionVariableRetention')}
              onChange={async event => {
                const value = Number(event.target.value);
                const previous = executionVariableRetentionDays;
                setExecutionVariableRetentionDays(value);
                try {
                  await configApi.setServerConfig({ execution_variable_retention_days: value });
                } catch (error) {
                  setExecutionVariableRetentionDays(previous);
                  toastActionFailed(error);
                }
              }}
            >
              <option value={0}>{t('config.executionVariableRetention.activeRun')}</option>
              <option value={7}>{t('config.executionVariableRetention.days', 7)}</option>
              <option value={30}>{t('config.executionVariableRetention.days', 30)}</option>
              <option value={60}>{t('config.executionVariableRetention.days', 60)}</option>
              <option value={90}>{t('config.executionVariableRetention.days', 90)}</option>
              <option value={365}>{t('config.executionVariableRetention.days', 365)}</option>
            </select>
            <small>{t('config.executionVariableRetentionHint')}</small>
          </label>

          <label className="set-db-retention">
            <span className="set-form-label">{t('config.runPayloadRetention')}</span>
            <select
              className="set-input set-input-sm cursor-pointer"
              id={RETENTION_FOCUS_TARGET}
              value={runPayloadRetentionDays ?? ''}
              disabled={runPayloadRetentionDays === null}
              aria-label={t('config.runPayloadRetention')}
              onChange={async event => {
                const value = Number(event.target.value);
                const previous = runPayloadRetentionDays;
                setRunPayloadRetentionDays(value);
                try {
                  await configApi.setServerConfig({ run_payload_retention_days: value });
                } catch (error) {
                  setRunPayloadRetentionDays(previous);
                  toastActionFailed(error);
                }
              }}
            >
              {runPayloadRetentionDays === null && <option value="" />}
              <option value={7}>{t('config.executionVariableRetention.days', 7)}</option>
              <option value={30}>{t('config.runPayloadRetention.suggested', 30)}</option>
              <option value={90}>{t('config.executionVariableRetention.days', 90)}</option>
              <option value={365}>{t('config.executionVariableRetention.days', 365)}</option>
              <option value={0}>{t('config.runPayloadRetention.forever')}</option>
            </select>
            {runPayloadRetentionDays === null && serverConfigError && (
              <small className="text-error" role="alert">{t('config.runPayloadRetentionLoadError')}</small>
            )}
            <small>{t('config.runPayloadRetentionHint')}</small>
          </label>
          <RunStorageLimits values={runStorageLimits} onChange={setRunStorageLimits} t={t} onError={toastActionFailed} />

          <div className="set-export-warning">
            <AlertTriangle size={14} />
            <span>
              {t('config.exportApiWarning')}{' '}
              {/* KT-1923 — the server settings are on the Security sub-page. */}
              <AppLink to={settingsSectionPath('settings-server')} onNavigate={() => goTo('settings-server')}>
                {t('config.exportApiWarningLink')}
              </AppLink>
            </span>
          </div>
          <div className="flex-row gap-4">
            <button
              className="set-action-btn"
              onClick={() => exportAndDownload(configApi.exportData, toast, t)}
            >
              <Download size={12} /> {t('config.export')}
            </button>
            {/* DB snapshot — calls the SQLite online-backup API on the
             *  live DB (consistent even while the backend is running).
             *  Writes to <data_dir>/backups/kronn-YYYYMMDD-HHMMSS.db.
             *  Different from Export above: backup is a 1:1 .db copy
             *  the operator can `cp` aside or restore via `kronn
             *  stop && cp ... ~/.config/kronn/kronn.db && kronn start`.
             *  Export is a structured ZIP without secrets, for
             *  cross-host migration. */}
            <button
              className="set-action-btn"
              data-testid="db-backup-btn"
              onClick={async () => {
                try {
                  const result = await configApi.dbBackup();
                  toast(t('config.dbBackupSuccess', result.backup_path), 'success');
                } catch (err) {
                  console.warn('DB backup failed:', err);
                  toast(t('config.dbBackupError'), 'error');
                }
              }}
            >
              <HardDrive size={12} /> {t('config.dbBackup')}
            </button>
            <button
              className="set-action-btn"
              onClick={() => {
                const input = document.createElement('input');
                input.type = 'file';
                input.accept = '.zip,.json';
                input.onchange = async () => {
                  const file = input.files?.[0];
                  if (!file) return;
                  // Validate JSON files (legacy) — ZIP files are validated server-side
                  if (file.name.endsWith('.json')) {
                    try {
                      const text = await file.text();
                      const data = JSON.parse(text);
                      if (!data.version || !data.projects || !data.discussions) {
                        toast(t('config.importInvalid'), 'error');
                        return;
                      }
                    } catch {
                      toast(t('config.importInvalid'), 'error');
                      return;
                    }
                  }
                  if (!confirm(t('config.importConfirm'))) return;
                  try {
                    const result = await configApi.importData(file);
                    refetchProjects();
                    refetchDiscussions();
                    refetchDbInfo();
                    // Show post-import warnings
                    if (result.warnings.length > 0) {
                      for (const w of result.warnings) {
                        toast(w, 'info');
                      }
                    }
                    if (result.invalid_paths.length > 0) {
                      toast(t('config.importPathWarning', result.invalid_paths.length), 'info');
                    }
                    toast(t('config.importSuccess'), 'success');
                  } catch {
                    toast(t('config.importError'), 'error');
                  }
                };
                input.click();
              }}
            >
              <Upload size={12} /> {t('config.import')}
            </button>
          </div>
        </div>
      </div>
    ),

    'settings-general': (
      <div id="settings-general" className="set-card mt-8">
        <div className="set-section">
          <div className="flex-row gap-4 set-section-header-lg">
            <Settings2 size={14} className="text-accent" />
            <span className="font-semibold text-lg">{t('config.general')}</span>
          </div>
          <p className="text-muted text-md mb-8 set-general-config-path">
            {t('config.configFile')} : <code className="set-code">~/.config/kronn/config.toml</code>
          </p>
          <div className="set-inner-divider" style={{ paddingTop: 16 }}>
            <button className="set-action-btn" onClick={() => {
              clearTourProgress();
              window.location.reload();
            }}>
              <HelpCircle size={12} /> {t('tour.replay')}
            </button>
          </div>
          <div className="set-inner-divider" style={{ paddingTop: 16 }}>
            <p className="set-hint">
              {t('config.resetHint')}
            </p>
            <button className="set-danger-btn" onClick={() => {
              if (!confirm(t('config.resetConfirm'))) return;
              onReset();
            }}>
              <Trash2 size={12} /> {t('config.reset')}
            </button>
          </div>
        </div>
      </div>
    ),
  };

  const searchAgents: SettingsSearchAgent[] = agents.map(agent => ({
    agent_type: agent.agent_type,
    name: agent.name,
    configurable: agent.installed || agent.runtime_available,
  }));

  return (
    <SettingsFoldContext.Provider value={foldState}>
    <div className="settings-page">
      <div className="set-layout">
        {/* The title sits in the list column, so the content starts at the top
            instead of below a full-width title band. */}
        <header className="set-page-header">
          <div>
            <div className="set-page-eyebrow">
              <Settings2 size={13} />
              {t('config.controlCenter')}
            </div>
            <h1 className="set-h1"><MatrixText text={t('config.pageTitle')} /></h1>
            <p className="set-meta">{t('config.subtitle')}</p>
          </div>
          <div className="set-page-summary" aria-label={t('config.summary')}>
            <span className="set-summary-chip">
              <Cpu size={13} />
              {t('config.agentSummary', agents.filter(agent => agent.installed && agent.enabled).length, agents.length)}
            </span>
            <span className="set-summary-chip">
              <FolderSearch size={13} />
              {t(scanPaths.length === 1 ? 'config.scanSummaryOne' : 'config.scanSummary', scanPaths.length)}
            </span>
          </div>
        </header>

        {/* KT-1923 — the list: the search, the five sub-pages, the design system apart. */}
        <SettingsNav
          current={current}
          hasConfiguredApi={hasConfiguredApi}
          agents={searchAgents}
          livePages={serverDebugMode ? ['system'] : []}
          onSubPage={selectSubPage}
          onHit={hit => goTo(hit.anchor)}
          onOpenDesignSystem={onOpenDesignSystem}
          footer={(
            <>
              <div className="set-nav-version" data-testid="settings-nav-version">
                <KronnVersionLinks sourceLabel={t('config.sourceCodeLicense')} supportLabel={t('config.supportKronn')} />
              </div>
              <div className="set-nav-tour-progress">
                <TourProgressCta />
              </div>
            </>
          )}
        />

        <div className="set-mobile-tour-progress">
          <TourProgressCta />
        </div>

        <div className="set-content">
          {SETTINGS_SUB_PAGES.filter(page => visited.has(page)).map(page => {
            const sections = visibleSettingsSections(page, hasConfiguredApi);
            return (
              <div
                key={page}
                className="set-subpage"
                data-subpage={page}
                data-testid={`settings-subpage-content-${page}`}
                // KT-1899 — each section is its own screen: at most one solid action in each.
                data-solid-scope="children"
                hidden={page !== current}
              >
                <SettingsSubPageHead page={page} sections={sections} active={page === current} onSection={goTo} />
                {sections.map(section => <Fragment key={section.id}>{sectionNodes[section.id]}</Fragment>)}
              </div>
            );
          })}
        </div>
      </div>
      <div className="set-footer">
        <KronnVersionLinks sourceLabel={t('config.sourceCodeLicense')} supportLabel={t('config.supportKronn')} />
      </div>
    </div>
    </SettingsFoldContext.Provider>
  );
}
