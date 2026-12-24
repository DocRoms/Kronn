import type { useTaskWorkers } from '../hooks/useTaskWorkers';
import { useT } from '../lib/I18nContext';

interface Props {
  workers: ReturnType<typeof useTaskWorkers>;
  session: number | null;
  onChange: (id: number | null) => void;
  disabled: boolean;
}

/** Worker reasons the interface words itself (KT-2328); another shows the server's English detail. */
const WORKER_REASON_KEYS: Readonly<Record<string, string>> = {
  not_configured: 'orch.workerReason.notConfigured',
};

export function TaskWorkerRoute({ workers, session, onChange, disabled }: Props) {
  const { t } = useT();
  const code = workers.reasonCode;
  const reason = code && Object.hasOwn(WORKER_REASON_KEYS, code)
    ? t(WORKER_REASON_KEYS[code], workers.reasonAgent ?? '') : workers.reason;
  if (workers.loading) return <span role="status">{t('common.loading')}</span>;
  const missing = session !== null && !workers.target;
  const choose = workers.sessions.length > 0 || (missing && workers.native);
  if (!choose && workers.target && !workers.sweepReason) return null;
  return (
    <div className="orch-worker-route">
      {choose && (
        <label>
          <span>{t('orch.config.session')}</span>
          <select
            disabled={disabled}
            value={missing ? 'missing' : session ?? ''}
            onChange={event => onChange(event.target.value ? Number(event.target.value) : null)}
          >
            {missing && <option disabled value="missing">{t('orch.config.sessionGone')}</option>}
            <option disabled={!workers.native} value="">
              {workers.native ? t('orch.config.direct') : t('orch.config.pickSession')}
            </option>
            {workers.sessions.map(({ worker, label, declared_model }) => (
              <option key={worker.cli_session_id} value={worker.cli_session_id ?? ''}>
                {label.endsWith('#' + worker.cli_session_id) ? label : `${label} · #${worker.cli_session_id}`}
                {declared_model ? ` · ${declared_model}` : ''}
              </option>
            ))}
          </select>
        </label>
      )}
      {workers.needsModel && <span role="status">{t('orch.config.chooseModel')}</span>}
      {workers.sweepReason && <span role="status">{workers.sweepReason}</span>}
      {!choose && !workers.needsModel && !workers.sweepReason && (
        <span role="status">
          {workers.error || (missing ? t('orch.config.sessionGone') : workers.needsCli
            ? t('orch.config.joinCli') : reason || t('orch.config.noWorker'))}
        </span>
      )}
      <button type="button" className="btn btn-ghost btn-sm" disabled={disabled} onClick={workers.refresh}>
        {t('orch.config.refreshWorkers')}
      </button>
    </div>
  );
}
