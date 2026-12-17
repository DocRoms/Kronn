// KT-2103 — one agent's access, read-only: the level in force and where it
// comes from. It is changed in the one control, Settings › Accès par défaut.
import { agentLevel, agentOrigin, fullOnly } from '../../lib/accessRows';
import { useT } from '../../lib/I18nContext';
import { accessLevelTone } from '../../hooks/useAccessLevel';
import type { AgentAccessView, AgentType, TrustScopeView } from '../../types/generated';
import { TRUST_SETTINGS_SECTION, TrustSectionLink } from '../TrustLevel';
import { StatusBadge } from '../ui/StatusBadge';
import './AccessSettings.css';

/** The level badge and its origin. A migrated row never reads « Accès complet »:
 *  it only lifts confinement. */
export function AgentAccessSummary({ row }: { row: AgentAccessView }) {
  const { t } = useT();
  return (
    <>
      <StatusBadge tone={row.migrated ? 'warning' : accessLevelTone(row.level)}>
        {row.migrated ? t('access.agent.migrated') : t(`trust.level.${row.level}`)}
      </StatusBadge>
      <span className="agent-access-origin" data-testid={`agent-access-origin-${row.agent}`}>{agentOrigin(t, row)}</span>
    </>
  );
}

export function AgentAccessLine({
  agent, agentName, view, forcedInContainer = false,
}: {
  agent: AgentType;
  agentName: string;
  /** The instance scope, with its per-agent rows. */
  view: TrustScopeView | null;
  /** Codex under Docker runs unconfined whatever the level. */
  forcedInContainer?: boolean;
}) {
  const { t } = useT();
  const row = agentLevel(view, agent);
  if (!row) return null;
  return (
    <div className="agent-access-line" data-testid={`agent-access-line-${agent}`} data-level={row.level} data-migrated={row.migrated || undefined}>
      <span className="agent-access-label">{t('access.title')}</span>
      <AgentAccessSummary row={row} />
      <TrustSectionLink
        section={TRUST_SETTINGS_SECTION}
        aria-label={t('access.agent.menu', agentName)}
        data-testid={`agent-access-change-${agent}`}
      >
        {t('access.agent.change')}
      </TrustSectionLink>
      {forcedInContainer && (
        <p className="agent-access-note" data-testid={`agent-access-forced-${agent}`}>{t('config.fullAccessForcedInContainer')}</p>
      )}
      {fullOnly(row) && (
        <p className="agent-access-note" data-testid={`agent-access-full-only-${agent}`}>{t('access.agent.fullOnly', agentName)}</p>
      )}
    </div>
  );
}
