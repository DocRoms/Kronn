// KT-2142 / KT-2141 — the database part of the disk report: what fills the
// base, what retention cannot reach and why, "Compact now", and the database
// copies with the leftovers of interrupted ones.
import { refusalWithFallback } from '../../lib/userError';
import { useEffect, useState } from 'react';
import { Archive, Database, Minimize2, Trash2 } from 'lucide-react';
import { diskApi } from '../../lib/api';
import { useConfirm } from '../ui/useConfirm';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import type { BackupFile, BackupInventory, DatabaseDiskReport, RetentionHold, RetentionProgress } from '../../types/generated';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { formatResourceDate } from '../../lib/formatResourceDate';
import type { ToastFn } from '../../hooks/useToast';
import { useT } from '../../lib/I18nContext';
import { usePlural } from './usePlural';

type T = (key: string, ...args: (string | number)[]) => string;

/** How often the report is read again while a pass runs. */
const PROGRESS_POLL_MS = 3_000;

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
  const formatBytes = useFormatBytes();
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
      toast(refusalWithFallback(cause), 'error');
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
        <Button
          icon={<Minimize2 size={14} />}
          onClick={compactNow}
          disabled={busy || starting || progress.running}
          data-testid="disk-compact-now"
        >
          {t('settings.disk.db.compactNow', estimate)}
        </Button>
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
            ? tp('settings.disk.db.policy.window', retention.payload_days)
            : t('settings.disk.db.policy.windowOff')}
        </li>
        <li>
          {t(
            'settings.disk.db.policy.scheduled',
            limit(retention.keep_last_runs, v => tp('settings.disk.db.policy.scheduled.n0', v)),
            limit(retention.scheduled_days, v => tp('settings.disk.db.policy.scheduled.n1', v)),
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

interface BackupsProps {
  backups: BackupInventory;
  busy: boolean;
  setBusy: (busy: boolean) => void;
  reload: () => Promise<void>;
  toast: ToastFn;
  t: T;
}

export function DiskBackups({ backups, busy, setBusy, reload, toast, t }: BackupsProps) {
  const partials = backups.files.filter(file => file.kind === 'partial');
  const { confirm, dialog } = useConfirm();
  const tp = usePlural(t);
  const { locale } = useT();
  const formatBytes = useFormatBytes();
  const dateLabel = (iso: string | null) => formatResourceDate(iso ?? undefined, locale);

  const purge = async (files: BackupFile[], title: string, message: string, confirmLabel: string) => {
    if (busy || files.length === 0) return;
    if (!(await confirm({ title, message, confirmLabel, tone: 'danger' }))) return;
    setBusy(true);
    try {
      const items = await diskApi.purgeBackups(files.map(file => file.path));
      const purged = items.filter(item => item.purged);
      const refused = items.find(item => !item.purged);
      if (purged.length > 0) {
        toast(tp('settings.disk.purged', purged.length, formatBytes(purged.reduce((sum, item) => sum + item.bytes, 0))), 'success');
      }
      if (refused) toast(t('settings.disk.refused', refused.reason ?? ''), 'error');
      await reload();
    } catch (cause) {
      toast(refusalWithFallback(cause), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="set-section" data-testid="disk-backups">
      {dialog}
      <div className="flex-row gap-4 set-section-header-lg">
        <Archive size={14} className="text-accent" />
        <span className="font-semibold">{t('settings.disk.backups.title')}</span>
        <span className="text-sm text-dim" style={{ marginLeft: 'auto' }}>
          {tp('settings.disk.backups.total', backups.files.length, formatBytes(backups.total_bytes))}
        </span>
      </div>
      <p className="set-hint">{t('settings.disk.backups.dir', backups.dir)}</p>
      <p className="set-hint" data-testid="disk-backups-policy">
        {tp('settings.disk.backups.policy', backups.keep, formatBytes(backups.max_bytes), formatBytes(backups.min_free_bytes))}
      </p>
      {backups.last_refusal && (
        <p className="set-db-usage-error" role="alert" data-testid="disk-backups-refused">
          {t('settings.disk.backups.refused', dateLabel(backups.last_refusal.at), backups.last_refusal.reason)}
        </p>
      )}
      {partials.length > 0 && (
        <Button
          variant="danger"
          icon={<Trash2 size={14} />}
          className="mb-8"
          onClick={() => purge(
            partials,
            t('settings.disk.backups.partialsTitle'),
            tp('settings.disk.backups.confirmPartials', partials.length, formatBytes(backups.partial_bytes)),
            tp('settings.disk.backups.deleteLeftovers', partials.length),
          )}
          disabled={busy}
          data-testid="disk-backups-purge-partials"
        >
          {t('settings.disk.backups.purgePartials', partials.length, formatBytes(backups.partial_bytes))}
        </Button>
      )}
      {backups.files.length === 0 ? (
        <p className="set-hint">{t('settings.disk.backups.none')}</p>
      ) : (
        <div className="set-db-usage-scroll">
          <table className="set-db-usage-table" data-testid="disk-backups-files">
            <thead>
              <tr>
                <th align="left">{t('settings.disk.backups.col.file')}</th>
                <th align="left">{t('settings.disk.backups.col.kind')}</th>
                <th className="set-db-usage-num">{t('settings.disk.col.size')}</th>
                <th align="left">{t('settings.disk.backups.col.date')}</th>
                <th><span className="dash-sr-only">{t('common.actions')}</span></th>
              </tr>
            </thead>
            <tbody>
              {backups.files.map(file => (
                <tr key={file.path} data-testid="disk-backup" data-kind={file.kind}>
                  <td className="set-db-usage-file" title={file.path}>{file.name}</td>
                  <td>{t(`settings.disk.backups.kind.${file.kind}`)}</td>
                  <td className="set-db-usage-num">{formatBytes(file.bytes)}</td>
                  <td>{dateLabel(file.modified_at)}</td>
                  <td className="set-db-usage-action">
                    <IconButton
                      size="sm"
                      variant="danger"
                      icon={<Trash2 size={12} />}
                      onClick={() => purge(
                        [file],
                        t('settings.disk.backups.deleteTitle', file.name),
                        t('settings.disk.backups.confirm', file.name, formatBytes(file.bytes)),
                        t('settings.disk.backups.delete', file.name),
                      )}
                      disabled={busy}
                      label={t('settings.disk.backups.delete', file.name)}
                      data-testid="disk-delete-backup"
                    />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
