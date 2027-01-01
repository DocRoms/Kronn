// KT-1318 — what Kronn keeps on the disk, and how to take it back.
//
// A 1.8 TB disk reached 683 MB free because every parallel task lane builds in
// its own `target/wt-<lane>` (5-30 GB) and nothing ever removed them. This
// panel answers "where did the disk go" (free space, Kronn's usage by kind and
// by task) and offers the purge: orphans by default, a named entry only after a
// confirmation, never an active lane.
import { refusalWithFallback } from '../../lib/userError';
import { useCallback, useState } from 'react';
import { AlertTriangle, Gauge, RefreshCw, Trash2 } from 'lucide-react';
import { config as configApi, diskApi } from '../../lib/api';
import type { DiskEntry, DiskReport, DiskState } from '../../lib/api';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import type { ToastFn } from '../../hooks/useToast';
import { AssetLimitsSetting } from './AssetLimitsSetting';
import { ArtifactHistorySetting } from './ArtifactHistorySetting';
import { DiskInventory } from './DiskInventory';
import { DiskBackups, DiskDatabase } from './DiskDatabase';
import { usePlural } from './usePlural';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { useConfirm } from '../ui/useConfirm';
import '../../pages/SettingsPage.css';
import { isStrongDeclined } from '../../lib/strongConfirm';

interface DiskSectionProps {
  toast: ToastFn;
  t: (key: string, ...args: (string | number)[]) => string;
}

function idleLabel(seconds: number | null, t: DiskSectionProps['t']): string {
  if (seconds === null) return '—';
  if (seconds < 3600) return t('settings.disk.minutes', Math.floor(seconds / 60));
  if (seconds < 86_400) return t('settings.disk.hours', Math.floor(seconds / 3600));
  return t('settings.disk.days', Math.floor(seconds / 86_400));
}

function sizeLabel(bytes: number, partial: boolean, formatBytes: (bytes: number) => string): string {
  return `${partial ? '≥ ' : ''}${formatBytes(bytes)}`;
}

/** What deleting frees: the real (unique) figure when the file system said, else the apparent one. */
function realBytes(unique: number | null, apparent: number): number {
  return unique ?? apparent;
}

/** The confirmation of a per-entry delete: the text depends on why it is offered. */
function confirmKey(entry: DiskEntry): string {
  if (entry.state === 'foreign') return 'settings.disk.confirmForeign';
  if (entry.state === 'stalled') return 'settings.disk.confirmStalled';
  if (entry.state === 'kept') return 'settings.disk.confirmOwnerless';
  return 'settings.disk.confirmEntry';
}

export function DiskSection({ toast, t }: DiskSectionProps) {
  const formatBytes = useFormatBytes();
  const tp = usePlural(t);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const [report, setReport] = useState<DiskReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [launchMin, setLaunchMin] = useState('');
  const [idleHours, setIdleHours] = useState('');
  const [stalledDays, setStalledDays] = useState('');
  const [warnCount, setWarnCount] = useState('');
  const [warnGib, setWarnGib] = useState('');

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const next = await diskApi.report();
      setReport(next);
      setLaunchMin(String(next.policy.launch_min_free_gib));
      setIdleHours(String(next.policy.sweep_idle_hours));
      setStalledDays(String(next.policy.stalled_build_days));
      setWarnCount(String(next.policy.worktree_warn_count));
      setWarnGib(String(next.policy.worktree_warn_gib));
    } catch (cause) {
      setError(refusalWithFallback(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  // Never on mount: sizing the lane build dirs walks a lot of files, and a
  // settings page that costs that to open is its own problem. The report is
  // loaded by the "Measure" button.

  const purgeOrphans = async () => {
    if (busy || !report || report.orphan_count === 0) return;
    const freed = formatBytes(realBytes(report.orphan_unique_bytes, report.orphan_bytes));
    if (!(await confirm({
      title: tp('settings.disk.confirmOrphans', report.orphan_count, freed),
      confirmLabel: t('settings.disk.purgeOrphans', report.orphan_count, freed),
    }))) return;
    setBusy(true);
    try {
      const result = await diskApi.purgeOrphans();
      toast(tp('settings.disk.purged', result.items.filter(i => i.purged).length, formatBytes(result.freed_unique_bytes)), 'success');
      await load();
    } catch (cause) {
      toast(refusalWithFallback(cause), 'error');
    } finally {
      setBusy(false);
    }
  };

  const purgeEntry = async (entry: DiskEntry) => {
    if (busy || !entry.purgeable) return;
    if (!(await confirm({
      title: t(confirmKey(entry), entry.path, formatBytes(realBytes(entry.unique_bytes, entry.bytes))),
      confirmLabel: t('settings.disk.deleteEntry', entry.name),
    }))) return;
    setBusy(true);
    try {
      const result = await diskApi.purgeEntries([entry.path], entry.project_id);
      const item = result.items[0];
      if (item?.purged) {
        toast(tp('settings.disk.purged', 1, formatBytes(item.unique_bytes ?? item.bytes)), 'success');
      } else {
        toast(t('settings.disk.refused', item?.reason ?? ''), 'error');
      }
      await load();
    } catch (cause) {
      toast(refusalWithFallback(cause), 'error');
    } finally {
      setBusy(false);
    }
  };

  const savePolicy = async () => {
    const min = Number(launchMin);
    const hours = Number(idleHours);
    const days = Number(stalledDays);
    const caps = [Number(warnCount), Number(warnGib)] as const;
    if (!Number.isInteger(min) || min < 0 || !Number.isInteger(hours) || hours < 1 || !Number.isInteger(days) || days < 1
      || caps.some(cap => !Number.isInteger(cap) || cap < 0)) {
      toast(t('settings.disk.invalidPolicy'), 'error');
      return;
    }
    try {
      await configApi.setServerConfig({ disk_launch_min_free_gib: min, disk_sweep_idle_hours: hours, disk_stalled_build_days: days,
        disk_worktree_warn_count: caps[0], disk_worktree_warn_gib: caps[1] });
      toast(t('settings.disk.policySaved'), 'success');
      await load();
    } catch (cause) {
      if (isStrongDeclined(cause)) return;
      toast(refusalWithFallback(cause), 'error');
    }
  };

  const stateLabel = (state: DiskState) => t(`settings.disk.state.${state}`);

  return (
    <div id="settings-disk" className="set-card">
      {confirmDialog}
      <div className="set-section">
        <div className="flex-row gap-4 set-section-header-lg">
          <Gauge size={14} className="text-accent" />
          <span className="font-semibold text-lg">{t('settings.disk.title')}</span>
          {report && report.available_bytes !== null && (
            <span className="text-sm text-dim" style={{ marginLeft: 'auto' }} data-testid="disk-free">
              {t('settings.disk.free', formatBytes(report.available_bytes))}
            </span>
          )}
        </div>
        <p className="set-hint">{t('settings.disk.hint')}</p>

        {!report && (
          // KT-1925 — before a report, measuring is the section's one action.
          <Button variant="primary" icon={<RefreshCw size={14} />} onClick={load} disabled={loading} data-testid="disk-measure">
            {loading ? t('settings.disk.measuring') : t('settings.disk.measure')}
          </Button>
        )}
        {error && <p className="set-db-usage-error" role="alert">{error}</p>}

        {report && (
          <>
            {report.under_pressure && (
              <div className="set-expose-warn" data-testid="disk-pressure">
                <AlertTriangle size={13} />
                <span>{t('settings.disk.pressure', report.policy.launch_min_free_gib)}</span>
              </div>
            )}

            <div className="flex-wrap gap-8 mb-8" data-testid="disk-totals">
              {report.totals.map(total => (
                <div key={total.kind}>
                  <div className="text-sm text-dim">{t(`settings.disk.kind.${total.kind}`)}</div>
                  <div className="font-semibold">
                    {total.unique_bytes !== null
                      ? t('settings.disk.real', sizeLabel(total.unique_bytes, total.bytes_are_partial, formatBytes))
                      : t('settings.disk.apparent', sizeLabel(total.bytes, total.bytes_are_partial, formatBytes))}
                  </div>
                  <small className="text-dim">
                    {total.unique_bytes !== null && `${t('settings.disk.apparent', formatBytes(total.bytes))} · `}
                    {tp('settings.disk.entries', total.entries)}
                  </small>
                </div>
              ))}
            </div>

            <p className="set-hint" data-testid="disk-size-rule">
              {report.unique_bytes !== null &&
                `${t('settings.disk.totalReal', formatBytes(report.unique_bytes), formatBytes(report.apparent_bytes))} — `}
              {t('settings.disk.sizeRule')}
            </p>

            {!loading && report.volumes.length > 0 && (
              <DiskInventory report={report} t={t} idleLabel={idleLabel} sizeLabel={sizeLabel} />
            )}

            <div className="flex-row flex-wrap gap-4 mb-8">
              <Button
                variant="danger"
                icon={<Trash2 size={14} />}
                onClick={purgeOrphans}
                disabled={busy || report.orphan_count === 0}
                data-testid="disk-purge-orphans"
              >
                {t('settings.disk.purgeOrphans', report.orphan_count, formatBytes(realBytes(report.orphan_unique_bytes, report.orphan_bytes)))}
              </Button>
              <Button icon={<RefreshCw size={14} />} onClick={load} disabled={loading || busy}>
                {t('settings.disk.refresh')}
              </Button>
              <small className="text-dim">{t('settings.disk.orphanRule', report.policy.sweep_idle_hours)}</small>
            </div>

            <div className="set-db-usage-scroll">
              <table className="set-db-usage-table" data-testid="disk-entries">
                <thead>
                  <tr>
                    <th align="left">{t('settings.disk.col.entry')}</th>
                    <th align="left">{t('settings.disk.col.owner')}</th>
                    <th className="set-db-usage-num">{t('settings.disk.col.size')}</th>
                    <th className="set-db-usage-num">{t('settings.disk.col.idle')}</th>
                    <th align="left">{t('settings.disk.col.state')}</th>
                    <th><span className="dash-sr-only">{t('common.actions')}</span></th>
                  </tr>
                </thead>
                <tbody>
                  {report.entries.map(entry => (
                    <tr key={entry.path} data-testid="disk-entry" data-state={entry.state}>
                      <td title={entry.path}>
                        <span className="text-sm text-dim">{t(`settings.disk.kind.${entry.kind}`)}</span>{' '}
                        {entry.name}
                      </td>
                      <td>{entry.owner ? `${entry.owner.task_ref ?? entry.owner.execution_id.slice(0, 8)} · ${entry.owner.status}` : '—'}</td>
                      <td className="set-db-usage-num" title={t('settings.disk.apparent', formatBytes(entry.bytes))} data-testid="disk-entry-size">
                        {entry.unique_bytes !== null
                          ? t('settings.disk.real', sizeLabel(entry.unique_bytes, entry.bytes_are_partial, formatBytes))
                          : t('settings.disk.apparent', sizeLabel(entry.bytes, entry.bytes_are_partial, formatBytes))}
                      </td>
                      <td className="set-db-usage-num">{idleLabel(entry.idle_seconds, t)}</td>
                      <td title={entry.reason ?? undefined}>{stateLabel(entry.state)}</td>
                      <td className="set-db-usage-action">
                        {entry.purgeable && (
                          <IconButton
                            size="sm"
                            variant="danger"
                            onClick={() => purgeEntry(entry)}
                            disabled={busy}
                            label={t('settings.disk.deleteEntry', entry.name)}
                            icon={<Trash2 size={12} />}
                            data-testid="disk-delete-entry"
                          />
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            <div className="set-disk-policy mt-8" data-testid="disk-policy">
              <label className="text-sm">
                {t('settings.disk.launchMin')}{' '}
                <input
                  className="set-input set-input-sm"
                  type="number"
                  min={0}
                  value={launchMin}
                  onChange={event => setLaunchMin(event.target.value)}
                  aria-label={t('settings.disk.launchMin')}
                />
              </label>
              <label className="text-sm">
                {t('settings.disk.idleHours')}{' '}
                <input
                  className="set-input set-input-sm"
                  type="number"
                  min={1}
                  value={idleHours}
                  onChange={event => setIdleHours(event.target.value)}
                  aria-label={t('settings.disk.idleHours')}
                />
              </label>
              <label className="text-sm">
                {t('settings.disk.stalledDays')}{' '}
                <input
                  className="set-input set-input-sm"
                  type="number"
                  min={1}
                  value={stalledDays}
                  onChange={event => setStalledDays(event.target.value)}
                  aria-label={t('settings.disk.stalledDays')}
                />
              </label>
              <label className="text-sm">
                {t('settings.disk.worktreeWarnCount')}{' '}
                <input
                  className="set-input set-input-sm"
                  type="number"
                  min={0}
                  value={warnCount}
                  onChange={event => setWarnCount(event.target.value)}
                  aria-label={t('settings.disk.worktreeWarnCount')}
                />
              </label>
              <label className="text-sm">
                {t('settings.disk.worktreeWarnGib')}{' '}
                <input
                  className="set-input set-input-sm"
                  type="number"
                  min={0}
                  value={warnGib}
                  onChange={event => setWarnGib(event.target.value)}
                  aria-label={t('settings.disk.worktreeWarnGib')}
                />
              </label>
              <Button variant="primary" onClick={savePolicy}>
                {t('settings.disk.savePolicy')}
              </Button>
            </div>
          </>
        )}
      </div>
      <AssetLimitsSetting toast={toast} t={t} />
      <ArtifactHistorySetting toast={toast} />
      {report?.database && <DiskDatabase database={report.database} busy={busy} reload={load} toast={toast} t={t} />}
      {report?.backups && <DiskBackups backups={report.backups} busy={busy} setBusy={setBusy} reload={load} toast={toast} t={t} />}
    </div>
  );
}
