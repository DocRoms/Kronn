// KT-2103 E — the one-time card after the old per-agent switch became
// exceptions: it asks for the default level and lists what the migration
// kept. Choosing a level removes nothing; each row goes only when removed.
import { History } from 'lucide-react';
import { trust as trustApi, trustAgents, type TrustAgentScope } from '../../lib/api';
import type { AgentMigrationRow, TrustScopeView } from '../../types/generated';
import { migrationRowAccess, migrationRows, showMigrationCard } from '../../lib/accessRows';
import { AGENT_LABELS } from '../../lib/constants';
import { useT } from '../../lib/I18nContext';
import { useAccessRaise } from '../../hooks/useAccessRaise';
import { AccessRaiseDialog } from '../AccessLevel';
import { Button } from '../ui/Button';
import { AgentAccessSummary } from './AgentAccessLine';
import './AccessSettings.css';

/** The scope a migration row was written in: the DELETE route of that scope. */
const rowScope = (row: AgentMigrationRow): TrustAgentScope =>
  row.scope === 'instance' || !row.scope_id ? { scope: 'instance' } : { scope: row.scope, id: row.scope_id };

/** The instance rows keep the agent's name as their id; the others add their scope. */
const rowKey = (row: AgentMigrationRow) =>
  row.scope === 'instance' ? row.agent : `${row.agent}-${row.scope}-${row.scope_id ?? ''}`;

export function AccessMigrationCard({
  view, onError,
}: {
  /** The instance scope, with its per-agent rows. */
  view: TrustScopeView | null;
  onError: (message: string) => void;
}) {
  const { t } = useT();
  const raise = useAccessRaise({ report: onError });
  if (!view || !showMigrationCard(view)) return null;
  const current = view.effective.level;
  const busy = raise.busy;

  // The server judges each write: removing a row that lifts the agent where a
  // wider scope holds it higher, or pinning the level in force, asks for the
  // raise confirmation; anything else is written at once.

  return (
    <section className="access-migration" aria-labelledby="access-migration-title" data-testid="access-migration-card">
      <div className="access-migration-head">
        <History size={16} aria-hidden="true" />
        <h4 id="access-migration-title" className="access-migration-title">{t('access.migration.title')}</h4>
      </div>
      <p className="access-migration-text">{t('access.migration.intro')}</p>
      <p className="access-migration-text">{t('access.migration.pick')}</p>
      <div>
        <Button
          size="sm"
          variant="neutral"
          disabled={busy}
          onClick={() => void raise.submit({
            level: current,
            agent: null,
            send: gates => trustApi.setInstance({ level: current, ...gates }),
          })}
          data-testid="access-migration-keep-level"
        >
          {t('access.migration.keepLevel', t(`trust.level.${current}`))}
        </Button>
      </div>
      <ul className="access-migration-rows">
        {migrationRows(view).map(row => {
          const name = AGENT_LABELS[row.agent] ?? row.agent;
          const key = rowKey(row);
          return (
            <li key={key} className="access-migration-row" data-testid={`access-migration-row-${key}`}>
              <span className="access-migration-agent">{name}</span>
              <AgentAccessSummary row={migrationRowAccess(row)} />
              <Button
                size="sm"
                variant="neutral"
                disabled={busy}
                onClick={() => void raise.submit({
                  level: null,
                  agent: row.agent,
                  send: gates => trustAgents.clear(rowScope(row), row.agent, gates),
                })}
                data-testid={`access-migration-remove-${key}`}
                aria-label={t('access.migration.removeNamed', name)}
              >
                {t('access.migration.remove')}
              </Button>
            </li>
          );
        })}
      </ul>
      <p className="access-migration-note">{t('access.migration.keep')}</p>
      {raise.pending && raise.overview && (
        <AccessRaiseDialog
          raise={raise.pending}
          overview={raise.overview}
          proof={raise.proof}
          proofError={raise.proofError}
          onProof={raise.setProof}
          onConfirm={() => void raise.confirm()}
          onCancel={raise.cancel}
        />
      )}
    </section>
  );
}
