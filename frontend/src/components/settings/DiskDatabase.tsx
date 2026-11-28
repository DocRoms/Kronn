// KT-2142 — the database part of the disk report: what fills the base, what
// retention cannot reach and why, and "Compact now".
import { useEffect, useState } from 'react';
import { Database, Minimize2 } from 'lucide-react';
import { diskApi } from '../../lib/api';
import { useConfirm } from '../ui/useConfirm';
import type { DatabaseDiskReport, RetentionHold, RetentionProgress } from '../../types/generated';
import { formatBytes } from '../../lib/weightFormat';
import type { ToastFn } from '../../hooks/useToast';
import { useT } from '../../lib/I18nContext';
import { pluralForm } from '../../lib/i18n/plural';

type T = (key: string, ...args: (string | number)[]) => string;
type TP = (key: string, count: number, ...args: (string | number)[]) => string;

/** How often the report is read again while a pass runs. */
const PROGRESS_POLL_MS = 3_000;

/** `tp` over the `t` the section receives, so both read the same dictionary. */
function usePlural(t: T): TP {
  const { locale } = useT();
  return (key, count, ...args) => t(`${key}.${pluralForm(locale, count)}`, count, ...args);
}

function durationLabel(seconds: number, t: T): string {
  if (seconds < 60) return t('settings.disk.seconds', Math.max(1, Math.round(seconds)));
  if (seconds < 3600) return t('settings.disk.minutes', Math.ceil(seconds / 60));
  return t('settings.disk.hours', Math.ceil(seconds / 3600));
}

function holdLabel(hold: RetentionHold, t: T): string {
  if (hold.reason.startsWith('referenced:')) {
    return t('settings.disk.db.hold.referenced', hold.reason.slice('referenced:'.length));
  }
  return t(`settings.disk.db.hold.${hold.reason}`);
}

interface DatabaseProps {
  database: DatabaseDiskReport;
  busy: boolean;
  reload: () => Promise<void>;
  toast: ToastFn;
  t: T;
}

export function DiskDatabase({ database, busy, reload, toast, t }: DatabaseProps) {
  const [starting, setStarting] = useState(false);
  const { confirm, dialog } = useConfirm();
  const tp = usePlural(t);
  const [polled, setPolled] = useState<RetentionProgress | null>(null);
  const progress = polled ?? database.progress;
  const { retention } = database;
  const estimate = durationLabel(database.compact_estimate_secs, t);

  // While a pass runs, poll its progress (the report walks the disk); measure again once it ends.
  useEffect(() => {
    if (!progress.running) return;
    const timer = window.setTimeout(() => {
      diskApi.compactProgress()
        .then(next => {
          setPolled(next);
          if (!next.running) {
            setPolled(null);
            void reload();
          }
        })
        .catch(() => setPolled(null));
    }, PROGRESS_POLL_MS);
    return () => window.clearTimeout(timer);
  }, [progress, reload]);

  const compactNow = async () => {
    if (starting || progress.running) return;
    const question = database.incremental_vacuum ? 'settings.disk.db.compactConfirmIncremental' : 'settings.disk.db.compactConfirm';
    const confirmed = await confirm({
      title: t('settings.disk.db.compactTitle'),
      message: t(question, estimate),
      confirmLabel: t('settings.disk.db.compactAction'),
      tone: 'primary',
    });
    if (!confirmed) return;
    setStarting(true);
    try {
      const result = await diskApi.compactNow();
      toast(t(result.started ? 'settings.disk.db.compactStarted' : 'settings.disk.db.compactBusy'), result.started ? 'success' : 'info');
      setPolled(result.progress);
    } catch (cause) {
      toast(cause instanceof Error ? cause.message : String(cause), 'error');
    } finally {
      setStarting(false);
    }
  };

  const limit = (value: number, label: (v: number) => string) => (value === 0 ? t('settings.disk.db.policy.off') : label(value));
  const passCounts = t(
    'settings.disk.db.passCounts',
    tp('settings.disk.db.count.settled', progress.settled),
    tp('settings.disk.db.count.trimmed', progress.compacted),
    tp('settings.disk.db.count.deleted', progress.deleted),
  );

  return (
    <div className="set-section" data-testid="disk-database">
      {dialog}
      <div className="flex-row gap-4 set-section-header-lg">
        <Database size={14} className="text-accent" />
        <span className="font-semibold">{t('settings.disk.db.title')}</span>
      </div>
      <p className="set-hint" data-testid="disk-db-size">
        {t('settings.disk.db.size', formatBytes(database.file_bytes), formatBytes(database.live_bytes), formatBytes(database.free_bytes), formatBytes(database.wal_bytes))}
      </p>
      <p className="set-hint">{t(database.incremental_vacuum ? 'settings.disk.db.incremental' : 'settings.disk.db.notIncremental')}</p>

      <div className="flex-row flex-wrap gap-4 mb-8">
        <button
          className="set-action-btn"
          onClick={compactNow}
          disabled={busy || starting || progress.running}
          data-testid="disk-compact-now"
        >
          <Minimize2 size={14} />
          {t('settings.disk.db.compactNow', estimate)}
        </button>
        <small className="text-dim" data-testid="disk-db-progress">
          {progress.running
            ? t(
                'settings.disk.db.running',
                t(`settings.disk.db.phase.${progress.phase ?? 'settling'}`, durationLabel(progress.estimate_secs ?? 0, t)),
                passCounts,
              )
            : progress.finished_at
              ? t('settings.disk.db.lastPass', passCounts, formatBytes(progress.reclaimed_bytes))
              : null}
        </small>
      </div>
      {progress.error && <p className="set-db-usage-error" role="alert">{t('settings.disk.db.lastError', progress.error)}</p>}
      {progress.note && <p className="set-hint">{t('settings.disk.db.note', progress.note)}</p>}

      <ul className="set-hint set-db-list" data-testid="disk-db-policy">
        <li>
          {retention.payload_days > 0
            ? t('settings.disk.db.policy.window', retention.payload_days)
            : t('settings.disk.db.policy.windowOff')}
        </li>
        <li>
          {t(
            'settings.disk.db.policy.scheduled',
            limit(retention.keep_last_runs, v => String(v)),
            limit(retention.scheduled_days, v => String(v)),
          )}
        </li>
        <li>
          {retention.step_output_max_kib > 0
            ? t('settings.disk.db.policy.cap', formatBytes(retention.step_output_max_kib * 1024))
            : t('settings.disk.db.policy.noCap')}
        </li>
      </ul>

      {database.largest_workflows.length > 0 && (
        <>
          <div className="font-semibold text-sm mb-8">{t('settings.disk.db.largest')}</div>
          <div className="set-db-usage-scroll mb-8">
            <table className="set-db-usage-table" data-testid="disk-db-workflows">
              <thead>
                <tr>
                  <th align="left">{t('settings.disk.db.col.workflow')}</th>
                  <th className="set-db-usage-num">{t('settings.disk.db.col.runs')}</th>
                  <th className="set-db-usage-num">{t('settings.disk.db.col.trimmed')}</th>
                  <th className="set-db-usage-num">{t('settings.disk.db.col.stored')}</th>
                  <th className="set-db-usage-num">{t('settings.disk.db.col.largestRun')}</th>
                </tr>
              </thead>
              <tbody>
                {database.largest_workflows.map(workflow => (
                  <tr key={workflow.workflow_id} data-testid="disk-db-workflow">
                    <td title={workflow.workflow_id}>
                      {workflow.workflow_name ?? workflow.workflow_id}
                      {workflow.scheduled && <span className="text-sm text-dim"> · {t('settings.disk.db.scheduled')}</span>}
                    </td>
                    <td className="set-db-usage-num">{workflow.runs}</td>
                    <td className="set-db-usage-num">{workflow.compacted_runs}</td>
                    <td className="set-db-usage-num">{formatBytes(workflow.bytes)}</td>
                    <td className="set-db-usage-num">{formatBytes(workflow.largest_run_bytes)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}

      {database.holds.length > 0 && (
        <>
          <div className="font-semibold text-sm mb-8">{t('settings.disk.db.holds')}</div>
          <ul className="set-hint set-db-list" data-testid="disk-db-holds">
            {database.holds.map(hold => (
              <li key={hold.reason} data-reason={hold.reason}>
                {holdLabel(hold, t)} — {tp('settings.disk.db.holdRuns', hold.runs, formatBytes(hold.bytes))}
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}
