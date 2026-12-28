import { useState } from 'react';
import { useT } from '../lib/I18nContext';
import { AGENT_LABELS, MODEL_TIER_ICONS } from '../lib/constants';
import { auditAgentKind, type AuditAgentGroup } from '../hooks/useAuditAgentChoices';
import type { AgentType, ModelTier } from '../types/generated';
import { Notice } from './ui/Notice';

const TIERS: ModelTier[] = ['reasoning', 'default', 'economy'];

/** The agent the next audit runs with, on one line; it opens on the choice. */
export function AuditAgentPicker({ choices, line, selected, selectedTier, connectionId, tierModel, onSelect }: {
  choices: AuditAgentGroup[];
  /** Agent, tier and model in words; null while none is chosen. */
  line: string | null;
  selected: AgentType | null;
  selectedTier: ModelTier;
  connectionId: string | null;
  tierModel: (tier: ModelTier) => string;
  onSelect: (agent: AgentType, tier: ModelTier, connectionId: string | null) => void;
}) {
  const { t } = useT();
  // Open while nothing is chosen. A choice never closes it: the level comes next.
  const [pinned, setPinned] = useState<boolean | null>(null);
  const open = pinned ?? line === null;
  const pick = (agent: AgentType, tier: ModelTier, connection: string | null) => {
    setPinned(true);
    onSelect(agent, tier, connection);
  };
  if (choices.length === 0) return <p className="audit-tl-meta">{t('disc.noAgent')}</p>;
  const kind = selected ? auditAgentKind(selected) : 'cli';
  return (
    <>
      <details className="audit-tl-fold audit-tl-agent" open={open} data-testid="audit-timeline-agent">
        <summary onClick={event => { event.preventDefault(); setPinned(!open); }}>
          <span>{line ? t('auditTimeline.agent.line', line) : t('auditTimeline.agent.none')}</span>
          <span className="audit-tl-agent-change">{t('auditTimeline.agent.change')}</span>
        </summary>
        <div className="audit-tl-fold-body">
          <p className="audit-tl-hint">{t('auditTimeline.agent.why')}</p>
          {choices.map(group => (
            <div key={group.kind} className="audit-tl-agent-group">
              <h4>{t(`auditTimeline.agent.group.${group.kind}`)}</h4>
              <div className="audit-tl-agent-grid">
                {group.items.map(choice => {
                  const on = selected === choice.agent && (choice.connection?.id ?? null) === connectionId;
                  return (
                    <button
                      key={choice.key}
                      type="button"
                      className={`audit-tl-choice${on ? ' is-on' : ''}`}
                      aria-pressed={on}
                      disabled={!choice.usable}
                      onClick={() => pick(choice.agent, selectedTier, choice.connection?.id ?? null)}
                    >
                      <span className="audit-tl-choice-head">
                        <span>{choice.label}</span>
                        {choice.kind === 'cli' && choice.usable && <span className="audit-tl-tag is-reco">{t('auditTimeline.agent.reco')}</span>}
                      </span>
                      <span className="audit-tl-choice-hint">
                        {!choice.usable ? t(choice.kind === 'cli' ? 'auditTimeline.agent.notInstalled' : 'auditTimeline.agent.notConfigured')
                          : choice.connection ? (AGENT_LABELS[choice.agent] ?? t('auditTimeline.agent.http'))
                            : choice.kind === 'cli' ? t('auditTimeline.agent.installed')
                              : choice.kind === 'http' ? t('auditTimeline.agent.http') : t('auditTimeline.agent.local')}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
          <div className="audit-tl-agent-group">
            <h4>{t('auditTimeline.agent.level')}</h4>
            <div className="audit-tl-agent-grid">
              {TIERS.map(tier => (
                <button
                  key={tier}
                  type="button"
                  className={`audit-tl-choice audit-tl-tier${selectedTier === tier ? ' is-on' : ''}`}
                  aria-pressed={selectedTier === tier}
                  disabled={!selected}
                  onClick={() => selected && pick(selected, tier, connectionId)}
                >
                  <span className="audit-tl-choice-head">
                    <span><span aria-hidden="true">{MODEL_TIER_ICONS[tier]}</span> {t(`disc.tier.${tier}`)}</span>
                    {tier === 'reasoning' && <span className="audit-tl-tag is-reco">{t('auditTimeline.agent.recommended')}</span>}
                  </span>
                  {tierModel(tier) && <span className="audit-tl-choice-hint audit-tl-mono">{tierModel(tier)}</span>}
                </button>
              ))}
            </div>
          </div>
        </div>
      </details>
      {selected && (kind !== 'cli' || selectedTier !== 'reasoning') && (
        <Notice
          tone="warning"
          testId="audit-timeline-agent-warning"
          action={selectedTier !== 'reasoning'
            ? { label: t('auditTimeline.agent.backToReco'), onClick: () => onSelect(selected, 'reasoning', connectionId) }
            : undefined}
        >
          {kind === 'http' && <p>{t('auditTimeline.agent.warnHttp')}</p>}
          {kind === 'local' && <p>{t('auditTimeline.agent.warnLocal')}</p>}
          {selectedTier !== 'reasoning' && <p>{t('auditTimeline.agent.warnTier')}</p>}
        </Notice>
      )}
    </>
  );
}
