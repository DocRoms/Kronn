import { useT } from '../lib/I18nContext';
import { auditAgentKind } from '../hooks/useAuditAgentChoices';
import type { AgentType, ModelTier, ModelTiersConfig } from '../types/generated';
import { AgentSwitchPicker, type AgentSwitchTarget } from './AgentSwitchPicker';
import { Notice } from './ui/Notice';

/** The agent, level or exact model the next audit runs with: the shared picker, among the agents able to audit. */
export function AuditAgentPicker({ targets, selected, selectedTier, connectionId, connectionLabel, model, modelTiers, onSelect }: {
  targets: AgentSwitchTarget[];
  selected: AgentType | null;
  selectedTier: ModelTier;
  connectionId: string | null;
  /** The named connection's own name, for one the targets no longer list. */
  connectionLabel?: string | undefined;
  /** The exact model chosen instead of the level's. */
  model: string | null;
  modelTiers?: ModelTiersConfig | null | undefined;
  onSelect: (agent: AgentType, tier: ModelTier, connectionId: string | null, model: string | null) => void;
}) {
  const { t } = useT();
  const shown = selected ?? targets[0]?.agent;
  if (targets.length === 0 || !shown) return <p className="audit-tl-meta">{t('disc.noAgent')}</p>;
  const kind = selected ? auditAgentKind(selected) : 'cli';
  const lowerTier = !model && selectedTier !== 'reasoning';
  return (
    <>
      <div className="audit-tl-agent" data-testid="audit-timeline-agent">
        <span className="audit-tl-meta">{t('auditTimeline.agent.label')}</span>
        <AgentSwitchPicker
          currentAgent={shown}
          currentConnectionId={connectionId}
          currentTargetLabel={connectionLabel}
          currentTier={selected ? selectedTier : null}
          availableAgents={targets.map(target => target.agent)}
          availableTargets={targets}
          modelTiers={modelTiers}
          defaultModelLabel={t('disc.defaultAgentModel')}
          tierLabels={{
            economy: t('disc.tier.economy'),
            default: t('disc.tier.default'),
            reasoning: t('disc.tier.reasoning'),
          }}
          title={t('disc.agentAndMode')}
          ariaLabel={t('disc.agentAndMode')}
          {...(selected ? {} : { displayName: t('auditTimeline.agent.none') })}
          onTargetSelectionChange={async (target, tier) => onSelect(target.agent, tier, target.connectionId ?? null, null)}
          customModel={{
            model,
            onSelect: async (target, exact) => onSelect(target.agent, selectedTier, target.connectionId ?? null, exact),
          }}
        />
      </div>
      <p className="audit-tl-hint">{t('auditTimeline.agent.why')}</p>
      {selected && (kind !== 'cli' || lowerTier) && (
        <Notice
          tone="warning"
          testId="audit-timeline-agent-warning"
          action={lowerTier
            ? { label: t('auditTimeline.agent.backToReco'), onClick: () => onSelect(selected, 'reasoning', connectionId, null) }
            : undefined}
        >
          {kind === 'http' && <p>{t('auditTimeline.agent.warnHttp')}</p>}
          {kind === 'local' && <p>{t('auditTimeline.agent.warnLocal')}</p>}
          {lowerTier && <p>{t('auditTimeline.agent.warnTier')}</p>}
        </Notice>
      )}
    </>
  );
}
