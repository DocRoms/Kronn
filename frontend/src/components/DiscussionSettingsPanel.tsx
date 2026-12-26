import { useEffect, useMemo, useState } from 'react';
import type { ReactNode } from 'react';
import {
  AlertTriangle,
  ChevronRight,
  Cpu,
  FileText,
  GitFork,
  Info,
  Search,
  Server,
  Share2,
  Settings,
  UserCircle,
  Users2,
  Wrench,
  X,
  Zap,
} from 'lucide-react';
import { discussions as discussionsApi } from '../lib/api';
import { FallbackOverride } from './settings/FallbackOverride';
import { TEXT_MODES } from '../lib/fallbackChain';
import {
  AGENT_LABELS,
  agentSupportsIntrospection,
  isHiddenPath,
} from '../lib/constants';
import { useT } from '../lib/I18nContext';
import { localizedRefusal } from '../lib/userError';
import type { ToastFn } from '../hooks/useToast';
import type {
  AgentFallback,
  AgentProfile,
  AgentType,
  Contact,
  Directive,
  Discussion,
  DiscussionAgentHandoffMode,
  DiscussionExecutionVariableRetention,
  McpConfigDisplay,
  McpIncompatibility,
  ModeOverride,
  Project,
  Skill,
} from '../types/generated';
import { ContextPicker } from './ContextPicker';
import { DiscussionDetailsSection } from './DiscussionDetailsSection';
import { SidePanelHeaderSlot } from './SidePanelHeaderSlot';
import './DiscussionToolPanel.css';
import './DiscussionSettingsPanel.css';

interface Props {
  discussion: Discussion;
  projects: Project[];
  availableSkills: Skill[];
  availableProfiles: AgentProfile[];
  availableDirectives: Directive[];
  mcpConfigs: McpConfigDisplay[];
  mcpIncompatibilities: McpIncompatibility[];
  contacts: Contact[];
  /** KT-2371 — which contacts have a live, authenticated link right now. */
  contactsOnline?: Record<string, boolean>;
  /** Omitted when a surrounding panel (the side-panel shell) owns the close button. */
  onClose?: () => void;
  /** The test-mode CTA the details section carries. */
  onRequestTestMode?: () => void;
  onDiscussionUpdated: () => void;
  onShare: (contactIds: string[]) => void | Promise<void>;
  /** KT-2371 — stop sharing with one member. */
  onUnshare?: (contactId: string, name: string) => void | Promise<void>;
  /** KT-2371 — the room was received from a contact: only its host shares it further. */
  received?: boolean;
  /** KT-2369 — a copy received before hosts were recorded: its host cannot be told. */
  hostUnknown?: boolean;
  /** KT-2401 — the members this share has not reached yet. */
  sharePending?: readonly string[];
  /** KT-2402 — no agent answers here: the agent's settings do not apply. */
  noAgent?: boolean;
  toast: ToastFn;
}

/** KT-2371 — what a member of a shared discussion receives right now; KT-2401:
 *  `waiting`, offline and not told of the discussion yet. */
type ShareLink = 'online' | 'offline' | 'waiting' | 'pending' | 'repair' | 'deleted';

/** KT-2370 — a deleted contact stays in its discussions as a marker naming it. */
const DELETED_MEMBER = /^deleted-contact:kronns?:([^@]+)@/;

const NO_PRESENCE: Record<string, boolean> = {};
const NO_PENDING: readonly string[] = [];

const noop = () => {};

type ConfigSection = 'instructions' | null;

export function DiscussionSettingsPanel({
  discussion,
  projects,
  availableSkills,
  availableProfiles,
  availableDirectives,
  mcpConfigs,
  mcpIncompatibilities,
  contacts,
  contactsOnline = NO_PRESENCE,
  onClose,
  onRequestTestMode,
  onDiscussionUpdated,
  onShare,
  onUnshare,
  received = false,
  hostUnknown = false,
  sharePending = NO_PENDING,
  noAgent = false,
  toast,
}: Props) {
  const { t, tp } = useT();
  // KT-2371 — each member with what reaches it, and the paired contacts it can
  // still be shared with.
  const sharedWith = discussion.shared_with;
  const withdrawn = received && !hostUnknown && !sharedWith?.length;
  const shareMembers = useMemo(() => (sharedWith ?? []).map(id => {
    const contact = contacts.find(c => c.id === id);
    const link: ShareLink = !contact ? 'deleted'
      : contact.status === 'needs_repair' || contact.status === 'refused' ? 'repair'
      : contact.status !== 'accepted' ? 'pending'
      : contactsOnline[contact.id] ? 'online'
      : sharePending.includes(contact.id) ? 'waiting' : 'offline';
    const name = contact?.pseudo ?? DELETED_MEMBER.exec(id)?.[1] ?? t('disc.deletedContact');
    return { id, name, link };
  }), [sharedWith, contacts, contactsOnline, sharePending, t]);
  const shareCandidates = useMemo(
    () => (received ? [] : contacts.filter(c => c.status === 'accepted' && !(sharedWith ?? []).includes(c.id))),
    [contacts, sharedWith, received],
  );
  const [expandedSection, setExpandedSection] = useState<ConfigSection>(null);
  const [mcpSearch, setMcpSearch] = useState('');
  const [handoffMode, setHandoffMode] = useState<DiscussionAgentHandoffMode | null>(null);
  const [variableRetention, setVariableRetention] = useState<DiscussionExecutionVariableRetention | null>(null);
  // KT-1693 — what this discussion overrides, per mode; a mode that is absent follows the agent's default.
  const [fallbackOverrides, setFallbackOverrides] = useState<ModeOverride[]>([]);

  useEffect(() => {
    let active = true;
    discussionsApi.fallback(discussion.id)
      .then(result => {
        if (active) setFallbackOverrides(result?.overrides ?? []);
      })
      .catch(() => {
        if (active) setFallbackOverrides([]);
      });
    return () => { active = false; };
  }, [discussion.id]);

  useEffect(() => {
    let active = true;
    discussionsApi.agentHandoffMode(discussion.id)
      .then(mode => {
        if (active) setHandoffMode(mode);
      })
      .catch(() => {
        if (active) setHandoffMode(null);
      });
    return () => { active = false; };
  }, [discussion.id]);

  useEffect(() => {
    let active = true;
    discussionsApi.executionVariableRetention(discussion.id)
      .then(policy => {
        if (active) setVariableRetention(policy);
      })
      .catch(() => {
        if (active) setVariableRetention(null);
      });
    return () => { active = false; };
  }, [discussion.id]);

  const discussionMcps = useMemo(() => {
    const projectId = discussion.project_id;
    return projectId
      ? mcpConfigs.filter(config => config.is_global || config.project_ids.includes(projectId))
      : mcpConfigs.filter(config => config.include_general);
  }, [discussion.project_id, mcpConfigs]);

  const filteredMcps = useMemo(() => {
    const query = mcpSearch.trim().toLowerCase();
    if (!query) return discussionMcps;
    return discussionMcps.filter(config => (
      config.label.toLowerCase().includes(query)
      || config.server_name.toLowerCase().includes(query)
    ));
  }, [discussionMcps, mcpSearch]);

  const isApiOnly = (['Vibe'] as AgentType[]).includes(discussion.agent);
  const profileCount = discussion.profile_ids?.length ?? 0;
  const skillCount = discussion.skill_ids?.length ?? 0;
  const directiveCount = discussion.directive_ids?.length ?? 0;

  const updateDiscussion = async (patch: Parameters<typeof discussionsApi.update>[1]) => {
    try {
      await discussionsApi.update(discussion.id, patch);
      onDiscussionUpdated();
    } catch (cause) {
      toast(localizedRefusal(cause, t, tp), 'error');
    }
  };

  const setAgentCollaborationMode = async (mode: 'default' | 'disabled' | 'unlimited') => {
    const previous = handoffMode;
    if (!previous) return;
    setHandoffMode({
      ...previous,
      disabled: mode === 'disabled',
      unlimited_override: mode === 'unlimited',
      effective_enabled: previous.global_enabled && mode !== 'disabled',
      paid_limit: mode === 'unlimited' ? null : previous.paid_limit,
    });
    try {
      await discussionsApi.update(discussion.id, {
        agent_handoffs_disabled: mode === 'disabled',
        agent_handoffs_unlimited: mode === 'unlimited',
      });
      setHandoffMode(await discussionsApi.agentHandoffMode(discussion.id));
      onDiscussionUpdated();
    } catch (cause) {
      setHandoffMode(previous);
      toast(localizedRefusal(cause, t, tp), 'error');
    }
  };

  const agentCollaborationControl = (
    <div className="disc-settings-handoff" data-enabled={handoffMode?.effective_enabled === true}>
      <div className="disc-settings-handoff-copy">
        <GitFork size={13} aria-hidden="true" />
        <span>
          <strong>{t('disc.agentHandoffTitle')}</strong>
          <small>
            {handoffMode?.global_enabled
              ? handoffMode.disabled
                ? t('disc.agentHandoffDiscussionOff')
                : handoffMode.paid_limit === null
                  ? t('disc.agentHandoffHintUnlimited')
                  : t('disc.agentHandoffHint', handoffMode.paid_limit)
              : t('disc.agentHandoffGlobalOff')}
          </small>
        </span>
      </div>
      <div
        className="disc-settings-handoff-modes"
        role="radiogroup"
        aria-label={t('disc.agentHandoffModeLabel')}
      >
        {(['default', 'disabled', 'unlimited'] as const).map(mode => {
          const active = mode === 'disabled'
            ? handoffMode?.disabled === true
            : mode === 'unlimited'
              ? handoffMode?.unlimited_override === true && handoffMode.disabled === false
              : handoffMode?.disabled === false && handoffMode.unlimited_override === false;
          return (
            <button
              key={mode}
              type="button"
              role="radio"
              aria-checked={active}
              data-active={active}
              disabled={!handoffMode?.global_enabled}
              onClick={() => void setAgentCollaborationMode(mode)}
            >
              {t(`disc.agentHandoffMode.${mode}`)}
            </button>
          );
        })}
      </div>
      {handoffMode?.effective_enabled && (
        <div className="disc-settings-handoff-chain-note" role="note">
          <Info size={12} aria-hidden="true" />
          <span>
            {handoffMode.paid_limit === null
              ? t('disc.agentHandoffChainUnlimited')
              : t('disc.agentHandoffChainLimited', handoffMode.paid_limit)}
          </span>
        </div>
      )}
      <div className="disc-settings-handoff-cli-note" role="note">
        <Info size={12} aria-hidden="true" />
        <span>{t('disc.agentHandoffCliUnaffected')}</span>
      </div>
      {handoffMode?.effective_enabled && handoffMode.paid_limit === null && (
        <div className="disc-settings-handoff-warning" role="alert">
          <AlertTriangle size={12} aria-hidden="true" />
          {t('disc.agentHandoffUnlimitedWarning')}
        </div>
      )}
    </div>
  );

  return (
    <aside
      className="disc-tool-panel disc-settings-panel"
      id="disc-settings-panel"
      aria-label={t('disc.settingsPanel')}
    >
      <SidePanelHeaderSlot standalone={(
        <header className="disc-tool-panel-header">
          <div className="disc-tool-panel-title">
            <Settings size={15} />
            <span>{t('disc.settingsPanel')}</span>
          </div>
          {onClose && (
            <button
              type="button"
              className="disc-tool-panel-icon"
              onClick={onClose}
              aria-label={t('common.close')}
            >
              <X size={16} />
            </button>
          )}
        </header>
      )} />

      <div className="disc-tool-panel-body disc-settings-body">
        {/* KT-2371 (D13) — sharing first: it decides who reads the room. */}
        {(withdrawn || shareMembers.length > 0 || contacts.length > 0) && (
          <section className="disc-settings-section" data-testid="share-section">
            <div className="disc-settings-section-head">
              <h3>{t('disc.sharing')}</h3>
            </div>
            {shareMembers.length > 0 && (
              <>
                <div className="disc-settings-share-label">
                  <Users2 size={11} aria-hidden="true" /> {t('disc.shareMembers')}
                </div>
                <ul className="disc-settings-share-members">
                  {shareMembers.map(member => (
                    <li
                      key={member.id}
                      className="disc-settings-share-member"
                      data-link={member.link}
                      data-testid={`share-member-${member.id}`}
                    >
                      <span className="disc-settings-share-dot" aria-hidden="true" />
                      <span className="disc-settings-share-name">{member.name}</span>
                      <small>{t(`disc.shareLink.${member.link}`)}</small>
                      {onUnshare && (
                        <button
                          type="button"
                          className="disc-settings-share-remove"
                          title={t('disc.unshare', member.name)}
                          aria-label={t('disc.unshare', member.name)}
                          data-testid={`unshare-${member.id}`}
                          onClick={() => { void onUnshare(member.id, member.name); }}
                        >
                          <X size={12} />
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              </>
            )}
            {shareCandidates.length > 0 ? (
              <>
                <div className="disc-settings-share-label">{t('disc.shareCandidates')}</div>
                <div className="disc-settings-contact-list">
                  {shareCandidates.map(contact => (
                    <button
                      key={contact.id}
                      type="button"
                      className="disc-settings-contact"
                      data-testid={`share-with-${contact.id}`}
                      onClick={() => { void onShare([contact.id]); }}
                    >
                      <Share2 size={12} />
                      <span>{contact.pseudo}</span>
                      <small>{t('disc.shareWith')}</small>
                    </button>
                  ))}
                </div>
              </>
            ) : shareMembers.length === 0 && (
              <p className="disc-settings-share-empty">{withdrawn ? t('disc.shareWithdrawn') : t('disc.shareNoContact')}</p>
            )}
            {hostUnknown && (
              <p className="disc-settings-share-empty" data-testid="share-host-unknown">{t('disc.hostUnknown')}</p>
            )}
          </section>
        )}

        <section className="disc-settings-overview" aria-label={t('disc.settingsOverview')}>
          <div className="disc-settings-agent">
            <Cpu size={13} />
            {noAgent ? (
              <span>{t('disc.settings.noAgent')}</span>
            ) : (
              <>
                <span>{t('disc.agent')}</span>
                <strong>{AGENT_LABELS[discussion.agent] ?? discussion.agent}</strong>
              </>
            )}
          </div>
          {/* KT-2402 — with no agent, nothing below applies: it is the agent's. */}
          {!noAgent && <div className="disc-settings-stats">
            <span title={tp('disc.introspectionPillTooltip', discussion.introspection_call_count ?? 0)}>
              <Wrench size={11} /> {discussion.introspection_call_count ?? 0}
            </span>
            <span title={t('profiles.select')}><UserCircle size={11} /> {profileCount}</span>
            <span title={t('skills.selectSkills')}><Zap size={11} /> {skillCount}</span>
            <span title={t('directives.title')}><FileText size={11} /> {directiveCount}</span>
            <span title={t('disc.mcps')}><Server size={11} /> {discussionMcps.length}</span>
          </div>}
          {!noAgent && agentCollaborationControl}
        </section>

        {/* KT-1693 — the fallback of the discussion's agent, per mode, right under the agent it belongs to. */}
        {!noAgent && <section className="disc-settings-section" data-testid="disc-fallback-section">
          <h3>{t('fallback.discussionTitle')}</h3>
          <small className="disc-settings-hint">{t('fallback.discussionHint')}</small>
          {TEXT_MODES.map(mode => (
            <FallbackOverride
              key={mode}
              testId={`disc-fallback-${mode}`}
              origin={discussion.agent}
              mode={mode}
              value={fallbackOverrides.find(entry => entry.mode === mode)?.chain ?? null}
              onChange={async (next: AgentFallback[] | null) => {
                const saved = await discussionsApi.setFallback(discussion.id, mode, next);
                setFallbackOverrides(saved?.overrides ?? []);
              }}
            />
          ))}
        </section>}

        <DiscussionDetailsSection
          discussion={discussion}
          projects={projects}
          onRequestTestMode={onRequestTestMode ?? noop}
          onDiscussionUpdated={onDiscussionUpdated}
          toast={toast}
          t={t}
        />

        <section className="disc-settings-section">
          <h3>{t('disc.settingsContext')}</h3>
          <label className="disc-settings-field">
            <span>{t('disc.project')}</span>
            <select
              className="disc-popover-select"
              value={discussion.project_id ?? ''}
              onChange={event => {
                void updateDiscussion({ project_id: event.target.value || '' });
              }}
            >
              <option value="">{t('disc.general')}</option>
              {projects.filter(project => !isHiddenPath(project.path)).map(project => (
                <option key={project.id} value={project.id}>{project.name}</option>
              ))}
            </select>
          </label>

          {!noAgent && (availableProfiles.length > 0 || availableSkills.length > 0 || availableDirectives.length > 0 || discussion.project_id) && (
            <ConfigAccordion
              icon={<Zap size={12} />}
              title={t('contextPicker.title')}
              count={profileCount + skillCount + directiveCount}
              expanded={expandedSection === 'instructions'}
              onToggle={() => setExpandedSection(current => current === 'instructions' ? null : 'instructions')}
              bare
            >
              {/* KT-1924 — the shared picker; each pick is saved at once. */}
              <ContextPicker
                t={t}
                projectId={discussion.project_id}
                projects={projects}
                chipClassName="disc-toggle-pill"
                skills={{
                  catalog: availableSkills,
                  selectedIds: discussion.skill_ids ?? [],
                  onChange: ids => { void updateDiscussion({ skill_ids: ids }); },
                }}
                profiles={availableProfiles.length > 0 ? {
                  catalog: availableProfiles,
                  selectedIds: discussion.profile_ids ?? [],
                  onChange: ids => { void updateDiscussion({ profile_ids: ids }); },
                } : undefined}
                directives={availableDirectives.length > 0 ? {
                  catalog: availableDirectives,
                  selectedIds: discussion.directive_ids ?? [],
                  onChange: ids => { void updateDiscussion({ directive_ids: ids }); },
                } : undefined}
              />
            </ConfigAccordion>
          )}

          {!noAgent && <div className="disc-settings-field">
            <span>{t('disc.modelTier')}</span>
            <div className="disc-settings-options">
              {(['economy', 'default', 'reasoning'] as const).map(tier => (
                <button
                  key={tier}
                  type="button"
                  className="disc-toggle-pill"
                  data-active={(discussion.tier ?? 'default') === tier}
                  data-tier={tier}
                  onClick={() => void updateDiscussion({ tier })}
                >
                  {tier === 'economy' ? '⚡' : tier === 'reasoning' ? '🧠' : '⚙️'} {t(`disc.tier.${tier}`)}
                </button>
              ))}
            </div>
          </div>}

          {!noAgent && <div className="disc-settings-field">
            <span>{t('disc.summaryStrategyLabel')}</span>
            <div className="disc-settings-options">
              {(['OnDemand', 'Off'] as const).map(strategy => (
                <button
                  key={strategy}
                  type="button"
                  className="disc-toggle-pill"
                  data-active={(discussion.summary_strategy ?? 'OnDemand') === strategy}
                  title={t(`disc.summaryStrategy.${strategy}.hint`)}
                  onClick={() => void updateDiscussion({ summary_strategy: strategy })}
                >
                  {t(`disc.summaryStrategy.${strategy}.label`)}
                </button>
              ))}
            </div>
            {!agentSupportsIntrospection(discussion.agent) && (
              <div className="disc-popover-note" role="note" data-testid="introspection-unsupported-note">
                ⚠️ {t('disc.introspectionUnsupportedNote', AGENT_LABELS[discussion.agent] ?? discussion.agent)}
              </div>
            )}
          </div>}

          <label className="disc-settings-field">
            <span>{t('disc.executionVariableRetention')}</span>
            <select
              className="disc-popover-select"
              aria-label={t('disc.executionVariableRetention')}
              value={variableRetention?.override_days == null ? 'inherit' : String(variableRetention.override_days)}
              disabled={!variableRetention}
              onChange={async event => {
                if (!variableRetention) return;
                const previous = variableRetention;
                const overrideDays = event.target.value === 'inherit'
                  ? null
                  : Number(event.target.value);
                setVariableRetention({
                  ...previous,
                  override_days: overrideDays,
                  effective_days: overrideDays ?? previous.global_days,
                });
                try {
                  await discussionsApi.update(discussion.id, {
                    execution_variable_retention_days: overrideDays,
                  });
                  onDiscussionUpdated();
                } catch (cause) {
                  setVariableRetention(previous);
                  toast(localizedRefusal(cause, t, tp), 'error');
                }
              }}
            >
              <option value="inherit">{tp('disc.executionVariableRetention.inherit', variableRetention?.global_days ?? 30)}</option>
              <option value="0">{t('disc.executionVariableRetention.activeRun')}</option>
              <option value="7">{tp('disc.executionVariableRetention.days', 7)}</option>
              <option value="30">{tp('disc.executionVariableRetention.days', 30)}</option>
              <option value="60">{tp('disc.executionVariableRetention.days', 60)}</option>
              <option value="90">{tp('disc.executionVariableRetention.days', 90)}</option>
            </select>
            <small>{t('disc.executionVariableRetentionHint')}</small>
          </label>

        </section>

        {!noAgent && <section className="disc-settings-section">
          <div className="disc-settings-section-head">
            <h3>{t('disc.mcps')}</h3>
            <span>{discussionMcps.length}</span>
          </div>
          {discussionMcps.length > 6 && (
            <label className="disc-settings-search">
              <Search size={12} />
              <input
                value={mcpSearch}
                onChange={event => setMcpSearch(event.target.value)}
                placeholder={t('disc.mcpSearch')}
              />
            </label>
          )}
          {isApiOnly && <div className="disc-mcp-api-notice">{t('disc.apiOnlyNotice')}</div>}
          <div className="disc-settings-mcp-list">
            {filteredMcps.length === 0 ? (
              <div className="disc-mcp-empty">{t('disc.noMcps')}</div>
            ) : filteredMcps.map(config => {
              const incompatibility = mcpIncompatibilities.find(item => (
                item.server_id === config.server_id && item.agent === discussion.agent
              ));
              return (
                <div
                  key={config.id}
                  className="disc-settings-mcp"
                  data-unavailable={Boolean(incompatibility) || isApiOnly}
                  title={incompatibility?.reason}
                >
                  <Server size={12} />
                  <span>{config.label}</span>
                  {incompatibility && <em>{t('disc.mcpIncompatible')}</em>}
                  <code>{config.server_name}</code>
                </div>
              );
            })}
          </div>
        </section>}
      </div>
    </aside>
  );
}

function ConfigAccordion({
  icon,
  title,
  count,
  expanded,
  onToggle,
  children,
  bare = false,
}: {
  icon: ReactNode;
  title: string;
  count: number;
  expanded: boolean;
  onToggle: () => void;
  children: ReactNode;
  /** The content lays itself out (no chip wall around it). */
  bare?: boolean;
}) {
  return (
    <div className="disc-settings-accordion">
      <button type="button" onClick={onToggle} aria-expanded={expanded}>
        <ChevronRight size={10} className="disc-chevron" data-expanded={expanded} />
        {icon}
        <span>{title}</span>
        {count > 0 && <strong>{count}</strong>}
      </button>
      {expanded && (bare ? children : <div className="disc-settings-chips">{children}</div>)}
    </div>
  );
}
