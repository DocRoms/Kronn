// KT-1492, KT-2103 — Settings › Accès par défaut: the level every agent takes
// unless set apart (the one AccessLevelControl, with its per-agent list), the
// one-time migration card, and the journal of what a level granted on its own.
import { useCallback, useEffect, useState } from 'react';
import { ShieldAlert } from 'lucide-react';
import { trust as trustApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { formatResourceDate } from '../../lib/formatResourceDate';
import { auditLine, journalEntries } from '../../lib/trustAuditLine';
import { useAccessLevel } from '../../hooks/useAccessLevel';
import type { ToastFn } from '../../hooks/useToast';
import type { TrustAuditEntry, TrustOverview } from '../../types/generated';
import { AccessLevelControl } from '../AccessLevel';
import { TRUST_PROOF_SECTION, TRUST_SETTINGS_SECTION, TrustSectionLink } from '../TrustLevel';
import { AccessMigrationCard } from './AccessMigrationCard';
import { QuickExecBlocksList } from './QuickExecBlocksList';
import './AccessSettings.css';

const CHANGED = 'kronn:trust-changed';

/** KT-1495 — whether Kronn's vault (data directory) is closed to the agent
 *  processes, whatever the trust level: active, turned off, or unavailable here. */
function VaultStatus({ overview }: { overview: TrustOverview | null }) {
  const { t } = useT();
  const sandbox = overview?.sandbox;
  if (!sandbox) return null;
  const state = sandbox.protected ? 'active' : sandbox.protect_vault ? 'unavailable' : 'off';
  if (state === 'unavailable' && !sandbox.available && overview.proof.in_docker) {
    return (
      <div className="trust-vault-note" role="status" data-testid="trust-vault-status" data-state={state}>
        {t('trust.vault.containerUnavailable')}
        {sandbox.reason && (
          <details>
            <summary>{t('scan.technicalDetails')}</summary>
            {sandbox.reason}
          </details>
        )}
      </div>
    );
  }
  return (
    <p className="trust-vault-note" role="status" data-testid="trust-vault-status" data-state={state}>
      {state === 'unavailable' ? t('trust.vault.unavailable', sandbox.reason ?? '') : t(`trust.vault.${state}`)}
    </p>
  );
}

export function TrustSection({ toast }: { toast?: ToastFn }) {
  const { t, locale } = useT();
  const [audit, setAudit] = useState<TrustAuditEntry[]>([]);
  const [overview, setOverview] = useState<TrustOverview | null>(null);
  const { view } = useAccessLevel({ scope: 'instance' });
  const onError = useCallback((message: string) => toast?.(message, 'error'), [toast]);
  const load = useCallback(() => {
    Promise.resolve()
      .then(() => trustApi.audit(50))
      .then(entries => setAudit(journalEntries(entries ?? [])))
      .catch(() => setAudit([]));
    Promise.resolve()
      .then(() => trustApi.overview())
      .then(setOverview)
      .catch(() => setOverview(null));
  }, []);
  useEffect(() => {
    load();
    window.addEventListener(CHANGED, load);
    return () => window.removeEventListener(CHANGED, load);
  }, [load]);

  return (
    <div id={TRUST_SETTINGS_SECTION} className="set-card" data-testid="settings-trust">
      <div className="set-section">
        <div className="flex-row gap-4 set-section-header-lg">
          <ShieldAlert size={14} className="text-accent" />
          <span className="font-semibold text-lg">{t('trust.section.title')}</span>
        </div>
        <p className="set-meta">{t('trust.section.hint')}</p>
        <VaultStatus overview={overview} />
        {overview?.proof.enrolled === false && (
          <>
            <p className="set-meta" data-testid="trust-need-proof">
              {t('access.default.noAuthenticator')}{' '}
              <TrustSectionLink section={TRUST_PROOF_SECTION} data-testid="trust-need-proof-link">
                {t('trust.panel.proofEnrolLink')}
              </TrustSectionLink>
            </p>
            {/* KT-2451 — without an authenticator, a raw loopback request still serves the export. */}
            <p className="access-secrets-warning" data-testid="trust-local-api-secrets">{t('access.default.localApiSecrets')}</p>
          </>
        )}
        <AccessMigrationCard view={view} onError={onError} />
        <div className="access-default-control">
          <AccessLevelControl target={{ scope: 'instance' }} {...(toast === undefined ? {} : { toast })} />
        </div>
        <QuickExecBlocksList />
        <h4 className="access-journal-title">{t('trust.audit.title')}</h4>
        {audit.length === 0 ? (
          <p className="set-meta" data-testid="trust-audit-empty">{t('trust.audit.empty')}</p>
        ) : (
          <ul className="trust-audit" data-testid="trust-audit">
            {audit.map(entry => {
              const line = auditLine(entry, t);
              return (
                <li key={entry.id} data-testid={`trust-audit-${entry.id}`}>
                  <time dateTime={entry.at}>{formatResourceDate(entry.at, locale)}</time>
                  {line ? (
                    <><strong>{line.lead}</strong>{line.rest}</>
                  ) : (
                    // A line written before the journal kept its facts: its English text.
                    <>
                      {entry.event === 'withdrawn' && <em>{t('trust.audit.withdrawn')} · </em>}
                      {entry.event === 'proof' && <em>{t('trust.audit.proof')} · </em>}
                      {entry.event === 'proof_refused' && <em>{t('trust.audit.proofRefused')} · </em>}
                      <strong>{entry.subject}</strong> — {entry.detail}
                    </>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
