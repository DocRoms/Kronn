import type { ApiRequestError } from '../lib/apiRequestError';
import { localizedRefusal, refusalDetail } from '../lib/userError';
import './AgentInstallRefusal.css';

/** Why an agent was not installed, and what its installer said (KT-2674). */
export function AgentInstallRefusal({ error, t }: {
  error: ApiRequestError;
  t: (key: string, ...args: (string | number)[]) => string;
}) {
  const detail = error.code === 'agent_install_failed' ? refusalDetail(error) : null;
  return (
    <div className="agent-install-refusal">
      {localizedRefusal(error, t)}
      {detail && (
        <details>
          <summary>{t('common.details')}</summary>
          <pre>{detail}</pre>
        </details>
      )}
    </div>
  );
}
