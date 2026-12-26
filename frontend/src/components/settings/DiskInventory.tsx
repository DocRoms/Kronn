// KT-1197. Keep Git registrations separate from the purge table. Only reuse
// sizes already measured by DiskSection, never walk a linked checkout here.
import { useState } from 'react';
import { AlertTriangle, GitBranch } from 'lucide-react';
import { diskApi, type DiskReport } from '../../lib/api';
import type { DiskWorktree, DiskWorktrees } from '../../types/generated';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { Button } from '../ui/Button';
import { Select } from '../ui/Select';

type Translate = (key: string, ...args: (string | number)[]) => string;
interface Props {
  report: DiskReport;
  t: Translate;
  idleLabel: (seconds: number | null, t: Translate) => string;
  sizeLabel: (bytes: number, partial: boolean, format: (bytes: number) => string) => string;
}

const GIB = 1024 ** 3;

const mergedLabel = (merged: boolean, t: Translate) =>
  t(merged ? 'settings.disk.git.merged' : 'settings.disk.git.unmerged');

/** Projects past a worktree limit, before Kronn starts refusing Claude workers. */
function overLimits(report: DiskReport) {
  const { worktree_warn_count: count, worktree_warn_gib: gib } = report.policy;
  return report.volumes.flatMap(volume => {
    const bytes = report.entries
      .filter(entry => entry.project_id === volume.project_id && (entry.kind === 'worktree' || entry.kind === 'cache'))
      .reduce((sum, entry) => sum + (entry.unique_bytes ?? entry.bytes), 0);
    const over = (count > 0 && volume.registered_worktrees > count) || (gib > 0 && bytes > gib * GIB);
    return over ? [{ ...volume, bytes }] : [];
  });
}

function source(row: DiskWorktree, t: Translate) {
  if (row.main) return t('settings.disk.git.main');
  const { origin } = row;
  if (!origin) return t('settings.disk.git.unknown');
  return t(`settings.disk.git.${origin.kind}`, origin.title, origin.id.slice(0, 8));
}

function flags(row: DiskWorktree, t: Translate) {
  const { origin } = row;
  const managed = origin?.kind === 'run' || origin?.managed;
  return [
    (row.external || managed === false) && t('settings.disk.git.external'),
    managed && t('settings.disk.git.managed'),
    row.locked && t('settings.disk.git.locked'),
    row.unavailable && t('settings.disk.git.unavailable'),
    typeof row.merged === 'boolean' && mergedLabel(row.merged, t),
    typeof row.unsaved === 'boolean' && t(row.unsaved ? 'settings.disk.git.unsaved' : 'settings.disk.git.saved'),
  ].filter(Boolean).join(' · ');
}

export function DiskInventory({ report, t, idleLabel, sizeLabel }: Props) {
  const [project, setProject] = useState(report.volumes[0].project_id);
  const [view, setView] = useState<DiskWorktrees | null>(null);
  const [readAt, setReadAt] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const formatBytes = useFormatBytes();

  const load = async () => {
    setLoading(true);
    setError(false);
    setView(null);
    try {
      setView(await diskApi.worktrees(project));
      setReadAt(Math.floor(Date.now() / 1000));
    } catch {
      setError(true);
    } finally {
      setLoading(false);
    }
  };

  const measured = new Map(report.entries.filter(entry => entry.kind === 'worktree').map(entry => [entry.path, entry]));
  const age = (at: number | null | undefined) =>
    at ? idleLabel(Math.max(0, readAt - at), t) : '—';
  return (
    <section className="set-disk-inventory" aria-label={t('settings.disk.git.title')}>
      <div className="flex-row flex-wrap gap-8">
        <GitBranch size={15} className="text-accent" />
        <strong>{t('settings.disk.git.title')}</strong>
        <Select
          size="sm"
          aria-label={t('settings.disk.git.project')}
          options={report.volumes.map(v => ({ value: v.project_id, label: v.project_name }))}
          value={project}
          disabled={loading}
          onChange={id => { setProject(id); setView(null); setError(false); }}
        />
        <Button onClick={load} disabled={loading} data-testid="disk-inventory-load">
          {loading ? t('settings.disk.measuring') : view ? t('settings.disk.refresh') : t('settings.disk.git.show')}
        </Button>
      </div>
      {overLimits(report).map(volume => (
        <div key={volume.project_id} className="set-expose-warn" role="status">
          <AlertTriangle size={14} />
          {t('settings.disk.git.overLimit', volume.project_name, volume.registered_worktrees, formatBytes(volume.bytes))}
        </div>
      ))}
      {error && <p role="alert" className="set-db-usage-error">{t('settings.disk.git.failed')}</p>}
      {view && (
        <>
          <div className="flex-wrap gap-8 text-sm" role="status">
            <strong>{t('settings.disk.git.count', view.count, view.max_count)}</strong>
            <span>{t('settings.disk.git.paths', view.path_bytes, view.max_path_bytes)}</span>
            {view.count > view.max_count && <strong>{t('settings.disk.git.excess', view.count - view.max_count)}</strong>}
          </div>
          {view.partial && <div role="alert">{t('settings.disk.git.partial')}</div>}
          <div className={view.applies && view.over_limit ? 'set-expose-warn' : 'text-sm text-dim'}>
            {view.applies && view.over_limit && <AlertTriangle size={14} />}
            {t('settings.disk.git.rule', view.max_count, view.max_path_bytes)}
          </div>
          {view.entries.length > 0 && (
            <div className="set-db-usage-scroll">
              <table className="set-db-usage-table">
                <thead>
                  <tr>
                    <th align="left">{t('settings.disk.git.path')}</th>
                    <th align="left">{t('settings.disk.git.origin')}</th>
                    <th className="set-db-usage-num">{t('settings.disk.col.size')}</th>
                    <th className="set-db-usage-num">{t('settings.disk.col.idle')}</th>
                    <th className="set-db-usage-num">{t('settings.disk.git.lastCommit')}</th>
                  </tr>
                </thead>
                <tbody>
                  {view.entries.map(row => {
                    const entry = measured.get(row.path);
                    return (
                      <tr key={row.path}>
                        <td>
                          <strong>{row.branch ?? t('settings.disk.git.detached')}</strong>
                          <div className="text-dim text-sm">{row.path}</div>
                        </td>
                        <td>
                          <span title={row.origin?.id}>{source(row, t)}</span>
                          <div className="text-dim text-sm">{flags(row, t)}</div>
                        </td>
                        <td className="set-db-usage-num">{entry ? sizeLabel(entry.bytes, entry.bytes_are_partial, formatBytes) : '—'}</td>
                        <td className="set-db-usage-num">{idleLabel(entry?.idle_seconds ?? null, t)}</td>
                        <td className="set-db-usage-num">{age(row.committed_at)}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
          {view.refs.length > 0 && (
            <details data-testid="disk-inventory-refs">
              <summary>{t('settings.disk.git.refs', view.refs.length)}</summary>
              <p className="text-sm text-dim">{t('settings.disk.git.refsRule')}</p>
              <div className="set-db-usage-scroll">
                <table className="set-db-usage-table">
                  <thead>
                    <tr>
                      <th align="left">{t('settings.disk.git.ref')}</th>
                      <th align="left">{t('settings.disk.git.origin')}</th>
                      <th className="set-db-usage-num">{t('settings.disk.git.lastCommit')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {view.refs.map(ref => (
                      <tr key={ref.name}>
                        <td>{ref.name}</td>
                        <td>
                          {ref.backup ? t('settings.disk.git.backup') : ref.task ?? t('settings.disk.git.unknown')}
                          <div className="text-dim text-sm">{mergedLabel(ref.merged, t)}</div>
                        </td>
                        <td className="set-db-usage-num">{age(ref.committed_at)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </details>
          )}
        </>
      )}
    </section>
  );
}
