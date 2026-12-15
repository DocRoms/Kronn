import { AlertTriangle, Download, Link2 } from 'lucide-react';
import type { Discussion } from '../types/generated';
import { AgentIdentity } from './ui/AgentIdentity';
import type { AgentIdentityModel } from './ui/agentIdentityKinds';
import { formatRelativeTime } from '../lib/relativeTime';
import { sourceAgentShortLabel, unseenBasis } from '../lib/discussionUiUtils';
import { gravatarUrl } from '../lib/gravatar';
import { useT } from '../lib/I18nContext';

export interface DiscussionRowMetaProps {
  disc: Discussion;
  agentName: string;
  agentModel: AgentIdentityModel;
  /** The agent and its model in words: the tooltip of the agent name. */
  agentText: string;
  /** Project of the row, shown in the shortcut sections only. */
  contextLabel?: string;
  sourceAgents?: readonly { source_agent: string; diverged: boolean }[] | null;
  importedBy?: { pseudo: string | null; avatarEmail: string | null } | null;
  /** KT-2371 — the room's native agent is off: no agent is named, as in its header. */
  noAgent?: boolean;
  t: (key: string, ...args: (string | number)[]) => string;
}

/** KT-1892 — the one meta line of a discussion row: project, messages, agent,
 *  last activity, then the bound CLIs and the import provenance. */
export function DiscussionRowMeta({
  disc, agentName, agentModel, agentText, contextLabel, sourceAgents, importedBy, noAgent = false, t,
}: DiscussionRowMetaProps) {
  const { locale, tp } = useT();
  const when = formatRelativeTime(disc.updated_at, locale);
  // The count leaves out System rows (tool calls, summaries): see unseenBasis.
  const messages = unseenBasis(disc);
  return <>
    <span className="disc-row-meta-text">
      {contextLabel && <>{contextLabel}{' · '}</>}
      {tp('disc.row.messageCount', messages)}
      {' · '}
      {noAgent
        ? <span className="disc-item-agent" data-testid="disc-row-no-agent">{agentText}</span>
        : <span className="disc-item-agent" title={agentText}><AgentIdentity size="compact" name={agentName} model={agentModel} /></span>}
      {when && <>{' · '}<span className="disc-item-relative-time" title={new Date(disc.updated_at).toLocaleString(locale)}>{when}</span></>}
    </span>
    {((sourceAgents?.length ?? 0) > 0 || importedBy) && (
      <span className="disc-source-badges">
        {(sourceAgents ?? []).map(({ source_agent, diverged }) => (
          <span
            key={source_agent}
            data-testid="disc-source-badge"
            className="disc-source-badge disc-source-badge--compact"
            role="img"
            title={diverged ? t('disc.source.divergedHint', source_agent) : t('disc.source.boundHint', source_agent)}
            aria-label={t('disc.source.boundBadge', source_agent)}
            data-diverged={diverged}
          >
            {diverged ? <AlertTriangle size={8} /> : <Link2 size={8} />}
            <span aria-hidden="true">{sourceAgentShortLabel(source_agent)}</span>
          </span>
        ))}
        {importedBy && (
          <span
            data-testid="disc-import-badge"
            className="disc-source-badge disc-source-badge--compact"
            role="img"
            title={importedBy.pseudo ? t('disc.import.byHint', importedBy.pseudo) : t('disc.import.anonymousHint')}
            aria-label={importedBy.pseudo ? t('disc.import.byBadge', importedBy.pseudo) : t('disc.import.anonymousBadge')}
          >
            {importedBy.avatarEmail
              ? <img src={gravatarUrl(importedBy.avatarEmail, 16)} alt="" width={10} height={10} />
              : <Download size={8} />}
            <span aria-hidden="true">IM</span>
          </span>
        )}
      </span>
    )}
  </>;
}
